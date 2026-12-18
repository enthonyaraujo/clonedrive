use crate::orchestrator::{AccountRuntime, MultiAccountOrchestrator};
use crate::transfers_service::TransfersService;
use clonedrive_core::{AccountId, AppConfig, DriveId, FileId, JobId};
use clonedrive_drive_api::GOOGLE_FOLDER_MIME;
use clonedrive_ipc::{CacheUsageDto, OfflinePinResultDto, PinnedItemDto};
use clonedrive_storage::{
    CacheEntryRecord, CacheEvictionPolicy, CleanBlobVerification, RemoteNodeRecord,
    SparseHydrationMap, StatvfsDiskSpaceProvider, TransferDirection, TransferJobRecord,
    TransferJobState, TransferPriority, blob_path_for_file, check_disk_headroom_for_pin,
    enforce_cache_bounds, query_disk_space, verify_clean_blob_or_auto_heal,
};
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use zbus::fdo;
use zbus::object_server::SignalEmitter;

/// D-Bus implementation of `org.clonedrive.Offline1` at `/org/clonedrive/Offline` (`T6.3`).
///
/// Manages selective offline pinning (`VFS-05`) of files and folders (recursive, cycle-safe),
/// background hydration via `TransferPriority::OfflinePin`, bounded LRU cache eviction (`VFS-06`,
/// `PERF-09`), disk free-space guards (`statvfs`), and 100% offline verified reads (`TS-13`).
#[derive(Debug, Clone)]
pub struct OfflineService {
    orchestrator: Arc<MultiAccountOrchestrator>,
    config: Arc<Mutex<AppConfig>>,
    transfers: TransfersService,
}

impl OfflineService {
    /// Creates a new `OfflineService`.
    pub const fn new(
        orchestrator: Arc<MultiAccountOrchestrator>,
        config: Arc<Mutex<AppConfig>>,
        transfers: TransfersService,
    ) -> Self {
        Self {
            orchestrator,
            config,
            transfers,
        }
    }

    async fn resolve_runtime(
        &self,
        account_id_raw: &str,
    ) -> Result<Arc<AccountRuntime>, fdo::Error> {
        let id: AccountId = account_id_raw
            .parse()
            .map_err(|e| fdo::Error::InvalidArgs(format!("invalid account_id: {e}")))?;
        self.orchestrator
            .runtime_for(id)
            .await
            .ok_or_else(|| fdo::Error::Failed(format!("account '{account_id_raw}' is not active")))
    }

    async fn resolve_target_runtimes(
        &self,
        account_id_raw: &str,
    ) -> Result<Vec<Arc<AccountRuntime>>, fdo::Error> {
        if account_id_raw.trim().is_empty() {
            Ok(self.orchestrator.all_runtimes().await)
        } else {
            Ok(vec![self.resolve_runtime(account_id_raw).await?])
        }
    }

    fn cache_policy(&self) -> CacheEvictionPolicy {
        let cfg = self
            .config
            .lock()
            .map(|c| c.cache.clone())
            .unwrap_or_default();
        CacheEvictionPolicy {
            max_cache_bytes: cfg.max_cache_bytes,
            min_free_space_bytes: cfg.min_free_space_bytes,
            low_water_percent: 85,
        }
    }

    async fn collect_pinned_items(
        &self,
        account_filter: &str,
    ) -> Result<Vec<PinnedItemDto>, fdo::Error> {
        let runtimes = self.resolve_target_runtimes(account_filter).await?;
        let mut out = Vec::new();
        for rt in runtimes {
            let acct_str = rt.account_id.to_string();
            let rows = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                let pinned = db
                    .list_pinned_cache_entries()
                    .map_err(|e| fdo::Error::Failed(format!("failed to list pinned items: {e}")))?;
                let mut pairs = Vec::with_capacity(pinned.len());
                for entry in pinned {
                    let meta = FileId::new(&entry.file_id)
                        .ok()
                        .and_then(|fid| db.get_remote_node(&fid).ok().flatten());
                    pairs.push((entry, meta));
                }
                pairs
            };

            for (entry, meta) in rows {
                let blob_exists = Path::new(&entry.blob_path).exists();
                let map = SparseHydrationMap::from_bytes(&entry.hydrated_bitmap, entry.size_bytes);
                let hydrated = blob_exists
                    && (entry.size_bytes == 0 || map.is_fully_hydrated())
                    && entry.verified_sha256.is_some();
                let name = meta
                    .as_ref()
                    .map_or_else(|| entry.file_id.clone(), |m| m.name.clone());
                let mime_type = meta.as_ref().map_or_else(
                    || "application/octet-stream".to_owned(),
                    |m| m.mime_type.clone(),
                );
                out.push(PinnedItemDto {
                    account_id: acct_str.clone(),
                    file_id: entry.file_id,
                    name,
                    mime_type,
                    size_bytes: entry.size_bytes,
                    blob_path: entry.blob_path,
                    hydrated,
                    dirty: entry.dirty,
                    verified_sha256: entry.verified_sha256.unwrap_or_default(),
                    last_accessed_at: entry.last_accessed_at,
                });
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name).then(a.file_id.cmp(&b.file_id)));
        Ok(out)
    }

    async fn collect_cache_usage(&self, account_filter: &str) -> Result<CacheUsageDto, fdo::Error> {
        let runtimes = self.resolve_target_runtimes(account_filter).await?;
        let policy = self.cache_policy();
        let mut dto = CacheUsageDto {
            max_cache_bytes: policy.max_cache_bytes,
            min_free_space_bytes: policy.min_free_space_bytes,
            ..CacheUsageDto::default()
        };

        for rt in runtimes {
            if dto.available_disk_bytes == 0
                && let Ok(space) = query_disk_space(rt.paths.blobs_dir())
            {
                dto.available_disk_bytes = space.available_bytes;
            }
            let breakdown = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                db.sum_cache_usage_bytes().map_err(|e| {
                    fdo::Error::Failed(format!("failed to compute cache usage: {e}"))
                })?
            };
            dto.total_bytes = dto.total_bytes.saturating_add(breakdown.total_bytes);
            dto.unpinned_bytes = dto.unpinned_bytes.saturating_add(breakdown.unpinned_bytes);
            dto.pinned_bytes = dto.pinned_bytes.saturating_add(breakdown.pinned_bytes);
            dto.dirty_bytes = dto.dirty_bytes.saturating_add(breakdown.dirty_bytes);
            dto.entry_count = dto
                .entry_count
                .saturating_add(u64::try_from(breakdown.entry_count).unwrap_or(u64::MAX));
            dto.pinned_count = dto
                .pinned_count
                .saturating_add(u64::try_from(breakdown.pinned_count).unwrap_or(u64::MAX));
            dto.dirty_count = dto
                .dirty_count
                .saturating_add(u64::try_from(breakdown.dirty_count).unwrap_or(u64::MAX));
        }

        Ok(dto)
    }

    async fn emit_offline_state(&self, emitter: &SignalEmitter<'_>) {
        if let (Ok(usage), Ok(pinned)) = (
            self.collect_cache_usage("").await,
            self.collect_pinned_items("").await,
        ) && let Err(err) = Self::offline_state_changed(emitter, usage, pinned).await
        {
            tracing::debug!(error = %err, "failed to emit OfflineStateChanged signal");
        }
    }

    /// Resolves `file_id` (and all descendant files iteratively if `file_id` is a folder, with
    /// visited-set cycle guard `T-D02`), hydrating missing metadata from Drive API when online.
    async fn resolve_target_files(
        &self,
        rt: &AccountRuntime,
        file_id: &str,
    ) -> Result<Vec<RemoteNodeRecord>, fdo::Error> {
        let root_fid = FileId::new(file_id)
            .map_err(|e| fdo::Error::InvalidArgs(format!("invalid file_id: {e}")))?;
        let root_node = {
            let cached = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                db.get_remote_node(&root_fid).ok().flatten()
            };
            if let Some(node) = cached {
                node
            } else {
                let remote = rt.drive.files_get(root_fid.as_str()).await.map_err(|e| {
                    fdo::Error::Failed(format!("failed to fetch remote file '{file_id}': {e}"))
                })?;
                let rec = remote.to_storage_record().map_err(|e| {
                    fdo::Error::Failed(format!("failed to convert remote file '{file_id}': {e}"))
                })?;
                if let Ok(db) = rt.state_db.lock() {
                    let _ = db.upsert_remote_node(&rec);
                }
                rec
            }
        };

        if root_node.mime_type != GOOGLE_FOLDER_MIME {
            return Ok(vec![root_node]);
        }

        // Iterative BFS over folder hierarchy with cycle protection (`T-D02`).
        let mut files_out = Vec::new();
        let mut queue = VecDeque::new();
        let mut visited_folders: HashSet<String> = HashSet::new();
        queue.push_back(root_node.file_id.as_str().to_owned());
        visited_folders.insert(root_node.file_id.as_str().to_owned());

        let shared_drive_opt = (root_node.drive_id.as_str() != DriveId::MY_DRIVE)
            .then_some(root_node.drive_id.as_str());

        while let Some(folder_id) = queue.pop_front() {
            let mut children = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                FileId::new(&folder_id)
                    .ok()
                    .and_then(|pfid| {
                        db.list_children(&root_node.drive_id, Some(&pfid), false)
                            .ok()
                    })
                    .unwrap_or_default()
            };

            // If local metadata cache has no children yet for this folder, fetch from Drive API!
            if children.is_empty()
                && let Ok(remote_children) =
                    rt.drive.list_folder(&folder_id, shared_drive_opt).await
            {
                let converted: Vec<RemoteNodeRecord> = remote_children
                    .iter()
                    .filter_map(|df| df.to_storage_record().ok())
                    .collect();
                if let Ok(mut db) = rt.state_db.lock() {
                    let _ = db.upsert_remote_nodes_batch(&converted);
                }
                children = converted;
            }

            for child in children {
                if child.trashed {
                    continue;
                }
                if child.mime_type == GOOGLE_FOLDER_MIME {
                    let cid = child.file_id.as_str().to_owned();
                    if visited_folders.insert(cid.clone()) {
                        queue.push_back(cid);
                    }
                } else if !child.mime_type.starts_with("application/vnd.google-apps.") {
                    files_out.push(child);
                }
            }
        }

        Ok(files_out)
    }
}

#[zbus::interface(name = "org.clonedrive.Offline1")]
impl OfflineService {
    #[allow(clippy::too_many_lines)]
    async fn set_offline_pin(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        file_id: &str,
        pinned: bool,
    ) -> fdo::Result<OfflinePinResultDto> {
        let rt = self.resolve_runtime(account_id).await?;
        let targets = self.resolve_target_files(&rt, file_id).await?;
        let blobs_dir = rt.paths.blobs_dir().to_path_buf();
        let policy = self.cache_policy();

        if !pinned {
            // Unpin ONLY flips `pinned = 0` so blobs become eligible for LRU eviction —
            // NEVER deletes files from Google Drive (`T6.3` mandatory rule)!
            let mut affected: u64 = 0;
            let mut total_bytes: u64 = 0;
            {
                let mut db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                for node in &targets {
                    if db
                        .set_cache_entry_pinned(node.file_id.as_str(), false)
                        .unwrap_or(false)
                    {
                        affected = affected.saturating_add(1);
                        total_bytes = total_bytes.saturating_add(node.size_bytes);
                    }
                }
                let _ = db.append_sync_audit(
                    "cache",
                    "offline_unpinned",
                    Some(file_id),
                    None,
                    &format!("unpinned {affected} file(s); cloud untouched"),
                );
            }
            self.emit_offline_state(&emitter).await;
            return Ok(OfflinePinResultDto {
                file_id: file_id.to_owned(),
                pinned: false,
                affected_files: affected,
                enqueued_jobs: 0,
                total_bytes,
            });
        }

        // Compute additional bytes required to hydrate uncached pinned files and verify free disk space!
        let mut needed_bytes: u64 = 0;
        let mut total_bytes: u64 = 0;
        {
            let db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            for node in &targets {
                total_bytes = total_bytes.saturating_add(node.size_bytes);
                let already_fresh = db
                    .get_cache_entry(node.file_id.as_str())
                    .ok()
                    .flatten()
                    .is_some_and(|e| {
                        Path::new(&e.blob_path).exists()
                            && e.verified_sha256.is_some()
                            && (node.sha256_checksum.is_none()
                                || e.verified_sha256 == node.sha256_checksum)
                    });
                if !already_fresh {
                    needed_bytes = needed_bytes.saturating_add(node.size_bytes);
                }
            }
        }

        // Enforce free-space reserve BEFORE pinning large folders (`T6.3` mandatory rule)!
        check_disk_headroom_for_pin(
            &blobs_dir,
            needed_bytes,
            policy.min_free_space_bytes,
            &StatvfsDiskSpaceProvider,
        )
        .map_err(|e| fdo::Error::Failed(format!("cannot pin offline: {e}")))?;

        let mut enqueued_jobs: u64 = 0;
        let now = unix_now_secs();
        {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            for node in &targets {
                let fid_str = node.file_id.as_str();
                let blob_path = blob_path_for_file(&blobs_dir, fid_str);
                let blob_str = blob_path.to_string_lossy().into_owned();
                let existing = db.get_cache_entry(fid_str).ok().flatten();

                let already_fresh = existing.as_ref().is_some_and(|e| {
                    Path::new(&e.blob_path).exists()
                        && e.verified_sha256.is_some()
                        && (node.sha256_checksum.is_none()
                            || e.verified_sha256 == node.sha256_checksum)
                });

                let entry = CacheEntryRecord {
                    file_id: fid_str.to_owned(),
                    blob_path: blob_str.clone(),
                    size_bytes: existing.as_ref().map_or(node.size_bytes, |e| e.size_bytes),
                    hydrated_bitmap: existing
                        .as_ref()
                        .map_or_else(Vec::new, |e| e.hydrated_bitmap.clone()),
                    pinned: true,
                    dirty: existing.as_ref().is_some_and(|e| e.dirty),
                    evicting: false,
                    dirty_base_rev: existing.as_ref().and_then(|e| e.dirty_base_rev.clone()),
                    last_accessed_at: now,
                    verified_sha256: existing.and_then(|e| e.verified_sha256),
                };
                db.upsert_cache_entry(&entry).map_err(|e| {
                    fdo::Error::Failed(format!("failed to persist pinned entry '{fid_str}': {e}"))
                })?;

                if !already_fresh {
                    let job = TransferJobRecord {
                        job_id: JobId::new(),
                        direction: TransferDirection::Download,
                        file_id: fid_str.to_owned(),
                        local_path: blob_str,
                        remote_parent_id: node.parent_id.as_ref().map(|p| p.as_str().to_owned()),
                        remote_name: Some(node.name.clone()),
                        mime_type: Some(node.mime_type.clone()),
                        is_workspace_doc: false,
                        acknowledge_abuse: false,
                        total_bytes: node.size_bytes,
                        transferred_bytes: 0,
                        chunk_size: self.orchestrator.upload_chunk_size_bytes(),
                        resumable_session_uri: None,
                        expected_sha256: node.sha256_checksum.clone(),
                        expected_md5: node.md5_checksum.clone(),
                        priority: TransferPriority::OfflinePin,
                        state: TransferJobState::Queued,
                        attempt_count: 0,
                        next_retry_at: None,
                        last_error: None,
                        created_at: now,
                        updated_at: now,
                    };
                    db.insert_transfer_job(&job).map_err(|e| {
                        fdo::Error::Failed(format!(
                            "failed to enqueue OfflinePin hydration job for '{fid_str}': {e}"
                        ))
                    })?;
                    enqueued_jobs = enqueued_jobs.saturating_add(1);
                }
            }
            let _ = db.append_sync_audit(
                "cache",
                "offline_pinned",
                Some(file_id),
                None,
                &format!(
                    "pinned {} file(s), enqueued {enqueued_jobs} OfflinePin hydration job(s)",
                    targets.len()
                ),
            );
        }

        if enqueued_jobs > 0 {
            self.transfers.wake_account(rt.account_id);
        }

        self.emit_offline_state(&emitter).await;
        Ok(OfflinePinResultDto {
            file_id: file_id.to_owned(),
            pinned: true,
            affected_files: u64::try_from(targets.len()).unwrap_or(u64::MAX),
            enqueued_jobs,
            total_bytes,
        })
    }

    async fn list_pinned_items(&self, account_id: &str) -> fdo::Result<Vec<PinnedItemDto>> {
        self.collect_pinned_items(account_id).await
    }

    async fn get_cache_usage(&self, account_id: &str) -> fdo::Result<CacheUsageDto> {
        self.collect_cache_usage(account_id).await
    }

    async fn read_offline_verified_path(
        &self,
        account_id: &str,
        file_id: &str,
    ) -> fdo::Result<String> {
        // Strictly ZERO network I/O — reads and verifies SHA-256 directly from local cache!
        let rt = self.resolve_runtime(account_id).await?;
        let quarantine_dir = rt.paths.quarantine_dir().to_path_buf();
        let outcome = {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            verify_clean_blob_or_auto_heal(&mut db, &quarantine_dir, file_id).map_err(|e| {
                fdo::Error::Failed(format!("offline verification failed for '{file_id}': {e}"))
            })?
        };

        match outcome {
            CleanBlobVerification::Intact { blob_path, .. } => {
                Ok(blob_path.to_string_lossy().into_owned())
            }
            CleanBlobVerification::NotCached => Err(fdo::Error::Failed(format!(
                "file '{file_id}' is not hydrated in local cache"
            ))),
            CleanBlobVerification::CorruptAutoHealed { reason } => {
                Err(fdo::Error::Failed(format!(
                    "cached blob '{file_id}' failed integrity check and was evicted ({reason})"
                )))
            }
            CleanBlobVerification::DirtyIntegrityError { reason } => Err(fdo::Error::Failed(
                format!("dirty cached blob '{file_id}' failed integrity check ({reason})"),
            )),
        }
    }

    async fn refresh_pinned_items(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
    ) -> fdo::Result<u64> {
        let runtimes = self.resolve_target_runtimes(account_id).await?;
        let mut re_enqueued: u64 = 0;

        for rt in runtimes {
            let pinned_entries = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                db.list_pinned_cache_entries().unwrap_or_default()
            };

            let mut acct_enqueued: u64 = 0;
            for entry in pinned_entries {
                if entry.dirty {
                    continue;
                }
                let Ok(remote) = rt.drive.files_get(&entry.file_id).await else {
                    continue;
                };
                let Ok(node) = remote.to_storage_record() else {
                    continue;
                };

                let sha_changed = match (&node.sha256_checksum, &entry.verified_sha256) {
                    (Some(r), Some(l)) => !r.eq_ignore_ascii_case(l),
                    (Some(_), None) => true,
                    (None, _) => node.size_bytes != entry.size_bytes,
                };

                if let Ok(mut db) = rt.state_db.lock() {
                    let _ = db.upsert_remote_node(&node);
                    if sha_changed || !Path::new(&entry.blob_path).exists() {
                        let now = unix_now_secs();
                        let job = TransferJobRecord {
                            job_id: JobId::new(),
                            direction: TransferDirection::Download,
                            file_id: entry.file_id.clone(),
                            local_path: entry.blob_path.clone(),
                            remote_parent_id: node
                                .parent_id
                                .as_ref()
                                .map(|p| p.as_str().to_owned()),
                            remote_name: Some(node.name.clone()),
                            mime_type: Some(node.mime_type.clone()),
                            is_workspace_doc: false,
                            acknowledge_abuse: false,
                            total_bytes: node.size_bytes,
                            transferred_bytes: 0,
                            chunk_size: self.orchestrator.upload_chunk_size_bytes(),
                            resumable_session_uri: None,
                            expected_sha256: node.sha256_checksum.clone(),
                            expected_md5: node.md5_checksum.clone(),
                            priority: TransferPriority::OfflinePin,
                            state: TransferJobState::Queued,
                            attempt_count: 0,
                            next_retry_at: None,
                            last_error: None,
                            created_at: now,
                            updated_at: now,
                        };
                        if db.insert_transfer_job(&job).is_ok() {
                            acct_enqueued = acct_enqueued.saturating_add(1);
                            re_enqueued = re_enqueued.saturating_add(1);
                        }
                    }
                }
            }

            if acct_enqueued > 0 {
                self.transfers.wake_account(rt.account_id);
            }
        }

        if re_enqueued > 0 {
            self.emit_offline_state(&emitter).await;
        }
        Ok(re_enqueued)
    }

    async fn evict_cache_now(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
    ) -> fdo::Result<u64> {
        let runtimes = self.resolve_target_runtimes(account_id).await?;
        let base_policy = self.cache_policy();
        let mut total_reclaimed: u64 = 0;

        for rt in runtimes {
            let blobs_dir = rt.paths.blobs_dir().to_path_buf();
            // Manual cleanup evicts clean, unpinned, closed blobs (target 0 unpinned bytes, never touching pinned/dirty/open).
            let manual_policy = CacheEvictionPolicy {
                max_cache_bytes: 0,
                min_free_space_bytes: 0,
                low_water_percent: 1,
            };
            let report = {
                let mut db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                enforce_cache_bounds(
                    &mut db,
                    &blobs_dir,
                    manual_policy,
                    &rt.active_handles,
                    &StatvfsDiskSpaceProvider,
                    0,
                )
                .map_err(|e| fdo::Error::Failed(format!("cache eviction failed: {e}")))?
            };
            let _ = base_policy;
            total_reclaimed = total_reclaimed.saturating_add(report.bytes_reclaimed);
        }

        self.emit_offline_state(&emitter).await;
        Ok(total_reclaimed)
    }

    #[zbus(signal)]
    pub async fn offline_state_changed(
        emitter: &SignalEmitter<'_>,
        usage: CacheUsageDto,
        pinned_items: Vec<PinnedItemDto>,
    ) -> zbus::Result<()>;
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
