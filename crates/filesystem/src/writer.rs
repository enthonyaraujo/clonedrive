use crate::FilesystemError;
use clonedrive_core::FileId;
use clonedrive_drive_api::{DriveClient, DriveFile, ResumableChunkOutcome};
use clonedrive_storage::{
    AccountStateDb, CacheEntryRecord, ConflictRecord, DEFAULT_SPARSE_BLOCK_SIZE,
    MassDeleteDirection, MassDeletionGateRecord, SparseHydrationMap, allocated_disk_bytes,
    blob_path_for_file, compute_file_sha256,
};
use clonedrive_sync_engine::{
    MassDeletionPolicy, build_conflict_copy_rel_path, find_intervening_revisions,
};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use uuid::Uuid;

/// Default debounce delay between FUSE `release`/`fsync` and async cloud write-back (`T7.3`).
pub const DEFAULT_WRITEBACK_DEBOUNCE: Duration = Duration::from_secs(3);

/// Resumable upload chunk granularity (256 KiB multiple required by Google Drive API v3).
const UPLOAD_CHUNK_BYTES: usize = 256 * 1024;

/// Prefix for provisional FUSE-created local files awaiting their first cloud upload.
pub const LOCAL_PROVISIONAL_PREFIX: &str = "local_";

/// Returns `true` if `file_id` is a provisional local-only FUSE ID not yet uploaded to Drive.
pub fn is_provisional_file_id(file_id: &str) -> bool {
    file_id.starts_with(LOCAL_PROVISIONAL_PREFIX)
}

/// Generates a new valid provisional local file ID accepted by [`FileId::new`].
pub fn new_provisional_file_id() -> String {
    format!("{LOCAL_PROVISIONAL_PREFIX}{}", Uuid::new_v4().simple())
}

/// Sliding-window mass-deletion circuit breaker for FUSE3 `unlink`/`rmdir` (`T-D01`, `SYNC-09`, `T7.3`).
#[derive(Debug)]
pub struct FuseMassDeletionGuard {
    policy: MassDeletionPolicy,
    recent_deletes: Mutex<Vec<Instant>>,
}

impl FuseMassDeletionGuard {
    /// Creates a new guard using `policy` (`> 50` files or `> 20%` by default).
    pub fn new(policy: MassDeletionPolicy) -> Self {
        Self {
            policy,
            recent_deletes: Mutex::new(Vec::new()),
        }
    }

    /// Checks whether deleting one more file would trip the mass-deletion circuit breaker.
    ///
    /// If tripped, records a durable [`MassDeletionGateRecord`] in SQLite and returns
    /// `Err(FilesystemError::Other(...))` so FUSE refuses further deletions until confirmed.
    pub fn check_and_record_delete(
        &self,
        state_db: &Arc<Mutex<AccountStateDb>>,
    ) -> Result<(), FilesystemError> {
        let now = Instant::now();
        let window = Duration::from_secs(60);
        let pending_count = {
            let mut list = self
                .recent_deletes
                .lock()
                .map_err(|_| FilesystemError::Other("mass-delete lock poisoned".into()))?;
            list.retain(|ts| now.duration_since(*ts) <= window);
            list.len() + 1
        };

        let total_tracked = {
            let db = state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            count_active_remote_nodes(&db)
        };

        let tracked = total_tracked.max(1);
        if self.policy.is_triggered(pending_count, tracked) {
            let gate = MassDeletionGateRecord {
                gate_id: Uuid::new_v4().to_string(),
                root_id: "fuse".to_owned(),
                direction: MassDeleteDirection::LocalToRemote,
                delete_count: pending_count,
                total_tracked: tracked,
                affected_paths: Vec::new(),
                created_at: unix_now_secs(),
                confirmed_at: None,
            };
            if let Ok(mut db) = state_db.lock() {
                let _ = db.insert_mass_deletion_gate(&gate);
                let _ = db.append_sync_audit(
                    "fuse",
                    "fuse_mass_delete_halted",
                    None,
                    None,
                    &format!(
                        "Halted FUSE unlink/rmdir batch ({pending_count} deletes / {tracked} tracked)"
                    ),
                );
            }
            return Err(FilesystemError::MassDeletionBlocked {
                delete_count: pending_count,
                total_tracked: tracked,
            });
        }

        if let Ok(mut list) = self.recent_deletes.lock() {
            list.push(now);
        }
        Ok(())
    }
}

fn count_active_remote_nodes(db: &AccountStateDb) -> usize {
    db.connection()
        .query_row(
            "SELECT COUNT(*) FROM remote_nodes WHERE trashed = 0",
            [],
            |row| row.get::<_, i64>(0),
        )
        .ok()
        .and_then(|v| usize::try_from(v.max(0)).ok())
        .unwrap_or(0)
}

/// Coordinates debounced async FUSE3 write-back uploads with full 2-stage TOCTOU conflict defense
/// (`VFS-04`, `VFS-08`, `T-T03`, `TS-05`, `T7.3`).
#[derive(Debug, Clone)]
pub struct FuseWriteBackCoordinator {
    runtime_handle: Handle,
    drive: DriveClient,
    state_db: Arc<Mutex<AccountStateDb>>,
    blobs_dir: PathBuf,
    debounce: Duration,
    pending: Arc<Mutex<HashMap<u64, AbortHandle>>>,
}

impl FuseWriteBackCoordinator {
    /// Creates a new write-back coordinator.
    pub fn new(
        runtime_handle: Handle,
        drive: DriveClient,
        state_db: Arc<Mutex<AccountStateDb>>,
        blobs_dir: PathBuf,
        debounce: Duration,
    ) -> Self {
        Self {
            runtime_handle,
            drive,
            state_db,
            blobs_dir,
            debounce,
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Schedules (or resets) a debounced async upload for `ino`.
    ///
    /// Rapid writes/saves within `self.debounce` coalesce into a single resumable upload.
    pub fn schedule_upload(&self, ino: u64) {
        let pending_map = Arc::clone(&self.pending);
        let drive = self.drive.clone();
        let state_db = Arc::clone(&self.state_db);
        let blobs_dir = self.blobs_dir.clone();
        let debounce = self.debounce;

        let task = self.runtime_handle.spawn(async move {
            if !debounce.is_zero() {
                tokio::time::sleep(debounce).await;
            }
            if let Err(err) = upload_dirty_inode(&drive, &state_db, &blobs_dir, ino).await {
                tracing::warn!(ino, error = %err, "FUSE3 async write-back failed; dirty=1 retained for retry");
            }
            if let Ok(mut map) = pending_map.lock() {
                map.remove(&ino);
            }
        });

        if let Ok(mut map) = self.pending.lock()
            && let Some(prev) = map.insert(ino, task.abort_handle())
        {
            prev.abort();
        }
    }

    /// Cancels any pending debounced upload for `ino` (e.g. when a temp file is unlinked or
    /// absorbed by an editor safe-save `rename`).
    pub fn cancel_pending(&self, ino: u64) {
        if let Ok(mut map) = self.pending.lock()
            && let Some(handle) = map.remove(&ino)
        {
            handle.abort();
        }
    }

    /// Flushes all pending debounced uploads synchronously before unmount/shutdown so no dirty
    /// FUSE writes are stranded.
    pub fn flush_all_blocking(&self) {
        let inos: Vec<u64> = self
            .pending
            .lock()
            .map(|mut map| {
                let keys: Vec<u64> = map.keys().copied().collect();
                for (_, h) in map.drain() {
                    h.abort();
                }
                keys
            })
            .unwrap_or_default();

        if inos.is_empty() {
            return;
        }

        let drive = self.drive.clone();
        let state_db = Arc::clone(&self.state_db);
        let blobs_dir = self.blobs_dir.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
        self.runtime_handle.spawn(async move {
            for ino in inos {
                if let Err(err) = upload_dirty_inode(&drive, &state_db, &blobs_dir, ino).await {
                    tracing::warn!(ino, error = %err, "FUSE3 unmount flush failed");
                }
            }
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(Duration::from_secs(10));
    }
}

/// Uploads one dirty FUSE inode to Google Drive using 256 KiB aligned resumable upload AND
/// mandatory 2-stage TOCTOU conflict defense (`AGENTS.md` §3.7, `T-T03`, `TS-05`).
#[allow(clippy::too_many_lines)]
pub async fn upload_dirty_inode(
    drive: &DriveClient,
    state_db: &Arc<Mutex<AccountStateDb>>,
    blobs_dir: &Path,
    ino: u64,
) -> Result<(), FilesystemError> {
    let snapshot = {
        let db = state_db
            .lock()
            .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
        let Some(inode) = db.get_fuse_inode_by_ino(ino)? else {
            return Ok(());
        };
        let Some(entry) = db.get_cache_entry(&inode.file_id)? else {
            return Ok(());
        };
        if !entry.dirty {
            return Ok(());
        }
        let fid = FileId::new(&inode.file_id)?;
        let Some(node) = db.get_remote_node(&fid)? else {
            return Ok(());
        };
        (inode, entry, node)
    };

    let (inode, entry, node) = snapshot;
    let blob_path = PathBuf::from(&entry.blob_path);
    if !blob_path.exists() {
        return Err(FilesystemError::NotFound(format!(
            "dirty blob missing for {}",
            inode.file_id
        )));
    }
    let local_sha256 = compute_file_sha256(&blob_path)?;
    let total_bytes = fs::metadata(&blob_path)
        .map_err(|source| FilesystemError::Io {
            path: blob_path.clone(),
            source,
        })?
        .len();
    let parent_cloud_id = node
        .parent_id
        .as_ref()
        .map_or("root", FileId::as_str)
        .to_owned();

    // Case 1: Provisional brand-new file created in FUSE -> upload as new cloud file and rebind `ino`.
    if is_provisional_file_id(&inode.file_id) {
        let uploaded = upload_blob_resumable(
            drive,
            &node.name,
            Some(&parent_cloud_id),
            &node.mime_type,
            None,
            &blob_path,
            total_bytes,
        )
        .await?;

        let new_blob_path = blob_path_for_file(blobs_dir, &uploaded.id);
        if blob_path != new_blob_path {
            fs::rename(&blob_path, &new_blob_path).map_err(|source| FilesystemError::Io {
                path: new_blob_path.clone(),
                source,
            })?;
        }
        let new_record = uploaded.to_storage_record()?;
        let bitmap = SparseHydrationMap::fully_hydrated(total_bytes, DEFAULT_SPARSE_BLOCK_SIZE);
        let phys = allocated_disk_bytes(&new_blob_path).unwrap_or(total_bytes);

        let mut db = state_db
            .lock()
            .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
        db.upsert_remote_node(&new_record)?;
        db.rebind_fuse_inode_file_id(ino, &uploaded.id)?;
        db.upsert_cache_entry(&CacheEntryRecord {
            file_id: uploaded.id.clone(),
            blob_path: new_blob_path.to_string_lossy().into_owned(),
            size_bytes: phys.max(total_bytes),
            hydrated_bitmap: bitmap.to_bytes(),
            pinned: entry.pinned,
            dirty: false,
            evicting: false,
            dirty_base_rev: uploaded.head_revision_id.clone(),
            last_accessed_at: unix_now_secs(),
            verified_sha256: Some(local_sha256),
        })?;
        let _ = db.delete_cache_entry(&inode.file_id);
        let _ = db.delete_remote_node(&node.file_id);
        return Ok(());
    }

    // Case 2: Existing cloud file -> mandatory 2-stage TOCTOU conflict defense (`AGENTS.md` §3.7).
    let base_rev = entry
        .dirty_base_rev
        .clone()
        .or_else(|| node.head_revision_id.clone());

    // Stage 1: Pre-flight `headRevisionId` check BEFORE uploading!
    if let Some(ref expected_rev) = base_rev
        && let Ok(live_remote) = drive.files_get(&inode.file_id).await
        && let Some(ref live_rev) = live_remote.head_revision_id
        && live_rev != expected_rev
    {
        let checksum_differs = live_remote
            .sha256_checksum
            .as_deref()
            .is_none_or(|r| !r.eq_ignore_ascii_case(&local_sha256));
        if checksum_differs {
            let tag = format!("fuse-{}", &Uuid::new_v4().simple().to_string()[..8]);
            let conflict_name = build_conflict_copy_rel_path(Path::new(&node.name), &tag)
                .to_string_lossy()
                .into_owned();
            let conflict_file = upload_blob_resumable(
                drive,
                &conflict_name,
                Some(&parent_cloud_id),
                &node.mime_type,
                None,
                &blob_path,
                total_bytes,
            )
            .await?;

            let remote_record = live_remote.to_storage_record()?;
            let conflict_record_node = conflict_file.to_storage_record()?;
            let conflict_id = Uuid::new_v4().to_string();
            let mut db = state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            db.upsert_remote_node(&remote_record)?;
            db.upsert_remote_node(&conflict_record_node)?;
            let _ = db.delete_cache_entry(&inode.file_id);
            let _ = fs::remove_file(&blob_path);
            db.insert_conflict(&ConflictRecord {
                conflict_id: conflict_id.clone(),
                root_id: "fuse".to_owned(),
                file_id: inode.file_id.clone(),
                local_path: node.name.clone(),
                conflict_copy_path: conflict_name.clone(),
                reason: "fuse_preflight_head_revision_diverged".to_owned(),
                local_sha256: live_remote.sha256_checksum.clone(),
                conflict_copy_sha256: Some(local_sha256.clone()),
                local_mtime: None,
                conflict_copy_mtime: Some(unix_now_secs()),
                detected_at: unix_now_secs(),
                resolved_at: None,
                resolution: None,
            })?;
            let _ = db.append_sync_audit(
                "fuse",
                "fuse_conflict_preserved",
                Some(&inode.file_id),
                Some(&conflict_name),
                &format!(
                    "Pre-flight headRevisionId diverged ({expected_rev} -> {live_rev}); preserved FUSE edit as conflict copy {}",
                    conflict_file.id
                ),
            );
            return Ok(());
        }
    }

    // Upload updated bytes to existing cloud file_id
    let uploaded = upload_blob_resumable(
        drive,
        &node.name,
        Some(&parent_cloud_id),
        &node.mime_type,
        Some(&inode.file_id),
        &blob_path,
        total_bytes,
    )
    .await?;

    // Stage 2: Post-upload `revisions.list` TOCTOU lineage verification (`T-T03`, `TS-05`)
    if let (Some(expected_base), Some(uploaded_rev)) =
        (base_rev.as_deref(), uploaded.head_revision_id.as_deref())
        && let Ok(revs) = drive.revisions_list(&inode.file_id).await
    {
        let intervening = find_intervening_revisions(&revs, expected_base, uploaded_rev);
        for inter_rev in intervening {
            let _ = drive
                .revisions_set_keep_forever(&inode.file_id, &inter_rev, true)
                .await;
            let tag = format!("toctou-{inter_rev}");
            let conflict_name = build_conflict_copy_rel_path(Path::new(&node.name), &tag)
                .to_string_lossy()
                .into_owned();
            if let Ok(inter_bytes) = drive
                .revisions_download_bytes(&inode.file_id, &inter_rev)
                .await
            {
                let tmp_rev = blobs_dir.join(format!("toctou_{}.tmp", Uuid::new_v4().simple()));
                if fs::write(&tmp_rev, &inter_bytes).is_ok() {
                    if let Ok(copy_file) = upload_blob_resumable(
                        drive,
                        &conflict_name,
                        Some(&parent_cloud_id),
                        &node.mime_type,
                        None,
                        &tmp_rev,
                        inter_bytes.len() as u64,
                    )
                    .await
                        && let Ok(rec) = copy_file.to_storage_record()
                        && let Ok(db) = state_db.lock()
                    {
                        let _ = db.upsert_remote_node(&rec);
                    }
                    let _ = fs::remove_file(&tmp_rev);
                }
            }
            if let Ok(mut db) = state_db.lock() {
                let _ = db.insert_conflict(&ConflictRecord {
                    conflict_id: Uuid::new_v4().to_string(),
                    root_id: "fuse".to_owned(),
                    file_id: inode.file_id.clone(),
                    local_path: node.name.clone(),
                    conflict_copy_path: conflict_name,
                    reason: format!("fuse_post_upload_toctou_race:{inter_rev}"),
                    local_sha256: Some(local_sha256.clone()),
                    conflict_copy_sha256: None,
                    local_mtime: Some(unix_now_secs()),
                    conflict_copy_mtime: None,
                    detected_at: unix_now_secs(),
                    resolved_at: None,
                    resolution: None,
                });
            }
        }
    }

    // Mark clean & persist verified SHA-256 + updated remote metadata
    let new_record = uploaded.to_storage_record()?;
    let bitmap = SparseHydrationMap::fully_hydrated(total_bytes, DEFAULT_SPARSE_BLOCK_SIZE);
    let phys = allocated_disk_bytes(&blob_path).unwrap_or(total_bytes);
    let mut db = state_db
        .lock()
        .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
    db.upsert_remote_node(&new_record)?;
    db.upsert_cache_entry(&CacheEntryRecord {
        file_id: inode.file_id,
        blob_path: entry.blob_path,
        size_bytes: phys.max(total_bytes),
        hydrated_bitmap: bitmap.to_bytes(),
        pinned: entry.pinned,
        dirty: false,
        evicting: false,
        dirty_base_rev: uploaded.head_revision_id,
        last_accessed_at: unix_now_secs(),
        verified_sha256: Some(local_sha256),
    })?;
    Ok(())
}

async fn upload_blob_resumable(
    drive: &DriveClient,
    name: &str,
    parent_id: Option<&str>,
    mime_type: &str,
    existing_file_id: Option<&str>,
    blob_path: &Path,
    total_bytes: u64,
) -> Result<DriveFile, FilesystemError> {
    let session_uri = drive
        .initiate_resumable_upload(name, parent_id, mime_type, existing_file_id, total_bytes)
        .await?;

    if total_bytes == 0 {
        match drive
            .upload_resumable_chunk(session_uri.as_str(), 0, 0, mime_type, Vec::new())
            .await?
        {
            ResumableChunkOutcome::Completed(file) => return Ok(*file),
            other => {
                return Err(FilesystemError::Other(format!(
                    "unexpected 0-byte resumable upload outcome: {other:?}"
                )));
            }
        }
    }

    let mut file = File::open(blob_path).map_err(|source| FilesystemError::Io {
        path: blob_path.to_path_buf(),
        source,
    })?;
    let mut offset = 0_u64;
    let mut buf = vec![0_u8; UPLOAD_CHUNK_BYTES];

    loop {
        let mut filled = 0_usize;
        while filled < buf.len() {
            let n = file
                .read(&mut buf[filled..])
                .map_err(|source| FilesystemError::Io {
                    path: blob_path.to_path_buf(),
                    source,
                })?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        let chunk = buf[..filled].to_vec();
        match drive
            .upload_resumable_chunk(session_uri.as_str(), offset, total_bytes, mime_type, chunk)
            .await?
        {
            ResumableChunkOutcome::Completed(done) => return Ok(*done),
            ResumableChunkOutcome::Incomplete { next_offset } => {
                offset = next_offset;
            }
            ResumableChunkOutcome::SessionExpired { status } => {
                return Err(FilesystemError::Other(format!(
                    "resumable upload session expired with HTTP {status}"
                )));
            }
        }
    }

    Err(FilesystemError::Other(
        "resumable upload reached EOF without server completion".into(),
    ))
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
