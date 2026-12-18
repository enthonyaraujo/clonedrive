use crate::orchestrator::{AccountRuntime, MultiAccountOrchestrator};
use clonedrive_core::AccountId;
use clonedrive_ipc::{
    MassDeletionGateDto, SyncConflictDto, SyncRootDto, SyncRunSummaryDto, SyncStatusDto,
};
use clonedrive_storage::{ConflictRecord, MassDeletionGateRecord, SyncMode, SyncRootRecord};
use clonedrive_sync_engine::{MassDeletionPolicy, ReconcileReport, SyncPathGuard, SyncReconciler};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;
use zbus::fdo;
use zbus::object_server::SignalEmitter;

/// D-Bus implementation of `org.clonedrive.Sync1` at `/org/clonedrive/Sync` (`T5.4`).
///
/// Coordinates bidirectional 3-way reconciliation (`SYNC-01`..`SYNC-10`), guided conflict
/// resolution (`SYNC-08`, `T-T03`), and blocking mass-deletion confirmation (`SYNC-09`, `T-D01`)
/// with strictly reactive D-Bus signals (zero idle emissions).
#[derive(Debug, Clone)]
pub struct SyncService {
    pub(crate) orchestrator: Arc<MultiAccountOrchestrator>,
    registration: Arc<tokio::sync::Mutex<()>>,
}

impl SyncService {
    /// Creates a new `SyncService` bound to `orchestrator`.
    pub fn new(orchestrator: Arc<MultiAccountOrchestrator>) -> Self {
        Self {
            orchestrator,
            registration: Arc::default(),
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

    async fn collect_status(&self, account_filter: &str) -> Result<SyncStatusDto, fdo::Error> {
        let runtimes = self.resolve_target_runtimes(account_filter).await?;
        let mut status = SyncStatusDto::default();

        for rt in runtimes {
            let acct_str = rt.account_id.to_string();
            let (roots, tracked_counts, conflicts, gates) = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                let roots = db
                    .list_sync_roots()
                    .map_err(|e| fdo::Error::Failed(format!("failed to list sync roots: {e}")))?;
                let mut counts = Vec::with_capacity(roots.len());
                for r in &roots {
                    let tracked = db
                        .list_sync_states_for_root(&r.root_id)
                        .map_or(0, |rows| u64::try_from(rows.len()).unwrap_or(u64::MAX));
                    counts.push(tracked);
                }
                let conflicts = db
                    .list_conflicts(true)
                    .map_err(|e| fdo::Error::Failed(format!("failed to list conflicts: {e}")))?;
                let gates = db.list_pending_mass_deletion_gates().map_err(|e| {
                    fdo::Error::Failed(format!("failed to list mass-deletion gates: {e}"))
                })?;
                (roots, counts, conflicts, gates)
            };

            for (root, tracked_count) in roots.into_iter().zip(tracked_counts) {
                status.roots_total = status.roots_total.saturating_add(1);
                if root.paused {
                    status.roots_paused = status.roots_paused.saturating_add(1);
                }
                status
                    .roots
                    .push(root_to_dto(&acct_str, root, tracked_count));
            }
            for conflict in conflicts {
                status.unresolved_conflicts = status.unresolved_conflicts.saturating_add(1);
                status.conflicts.push(conflict_to_dto(&acct_str, conflict));
            }
            for gate in gates {
                status.pending_mass_deletions = status.pending_mass_deletions.saturating_add(1);
                status
                    .mass_delete_gates
                    .push(mass_gate_to_dto(&acct_str, gate));
            }
        }

        status.roots.sort_by(|a, b| {
            a.local_path
                .cmp(&b.local_path)
                .then(a.root_id.cmp(&b.root_id))
        });
        status
            .conflicts
            .sort_by_key(|a| std::cmp::Reverse(a.detected_at));
        status
            .mass_delete_gates
            .sort_by_key(|a| std::cmp::Reverse(a.created_at));

        Ok(status)
    }

    pub(crate) async fn emit_sync_state(&self, emitter: &SignalEmitter<'_>) {
        if let Ok(snapshot) = self.collect_status("").await
            && let Err(err) = Self::sync_state_changed(emitter, snapshot).await
        {
            tracing::debug!(error = %err, "failed to emit SyncStateChanged signal");
        }
    }
}

#[zbus::interface(name = "org.clonedrive.Sync1")]
impl SyncService {
    async fn get_sync_status(&self, account_id: &str) -> fdo::Result<SyncStatusDto> {
        self.collect_status(account_id).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn add_sync_root(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        drive_id: &str,
        remote_folder_id: &str,
        local_path: &str,
        mode: &str,
        exclude_rules: Vec<String>,
        selected_subtrees: Vec<String>,
    ) -> fdo::Result<SyncRootDto> {
        let rt = self.resolve_runtime(account_id).await?;
        let _guard = rt.sync_lock.lock().await;
        // Serialize registration across accounts so two workers cannot claim the same files.
        let _registration = self.registration.lock().await;
        let trimmed_path = local_path.trim();
        if trimmed_path.is_empty() {
            return Err(fdo::Error::InvalidArgs(
                "local_path must not be empty".into(),
            ));
        }
        let path_ref = Path::new(trimmed_path);
        if !path_ref.is_absolute() {
            return Err(fdo::Error::InvalidArgs(
                "local_path must be an absolute Linux filesystem path".into(),
            ));
        }

        // Safely create missing sync root directory ONLY if no existing symlink occupies it.
        if fs::symlink_metadata(path_ref).is_err() {
            fs::create_dir_all(path_ref).map_err(|e| {
                fdo::Error::Failed(format!(
                    "failed to create local sync root '{}': {e}",
                    path_ref.display()
                ))
            })?;
        }
        let guard = SyncPathGuard::new(path_ref).map_err(|e| {
            fdo::Error::InvalidArgs(format!("invalid or unsafe local sync root: {e}"))
        })?;
        let candidate = guard.canonical_root();
        for account in self.orchestrator.all_runtimes().await {
            let roots = account
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?
                .list_sync_roots()
                .map_err(|e| fdo::Error::Failed(format!("failed to check sync folders: {e}")))?;
            if roots.iter().any(|root| {
                let other = Path::new(&root.local_path);
                candidate.starts_with(other) || other.starts_with(candidate)
            }) {
                return Err(fdo::Error::InvalidArgs(
                    "Choose a separate folder outside existing sync folders".into(),
                ));
            }
        }
        let canonical_local_path = candidate.to_string_lossy().into_owned();

        let parsed_mode = parse_sync_mode(mode)?;
        let normalized_drive = if drive_id.trim().is_empty() {
            "my_drive".to_owned()
        } else {
            drive_id.trim().to_owned()
        };
        let normalized_remote = if remote_folder_id.trim().is_empty() {
            "root".to_owned()
        } else {
            remote_folder_id.trim().to_owned()
        };
        let clean_excludes = clean_string_list(exclude_rules);
        let clean_subtrees = clean_string_list(selected_subtrees);

        let record = SyncRootRecord {
            root_id: Uuid::new_v4().to_string(),
            drive_id: normalized_drive,
            remote_folder_id: normalized_remote,
            local_path: canonical_local_path,
            mode: parsed_mode,
            paused: false,
            exclude_rules: clean_excludes,
            selected_subtrees: clean_subtrees,
        };

        {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            db.upsert_sync_root(&record)
                .map_err(|e| fdo::Error::Failed(format!("failed to persist sync root: {e}")))?;
            let _ = db.append_sync_audit(
                &record.root_id,
                "root_added",
                Some(&record.remote_folder_id),
                Some(&record.local_path),
                &format!("mode={} drive={}", record.mode.as_str(), record.drive_id),
            );
        }

        let dto = root_to_dto(&rt.account_id.to_string(), record, 0);
        self.orchestrator.sync_changed.notify_one();
        self.emit_sync_state(&emitter).await;
        Ok(dto)
    }

    async fn remove_sync_root(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        root_id: &str,
    ) -> fdo::Result<bool> {
        let rt = self.resolve_runtime(account_id).await?;
        let _guard = rt.sync_lock.lock().await;
        let removed = {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            let existed = db
                .remove_sync_root(root_id)
                .map_err(|e| fdo::Error::Failed(format!("failed to remove sync root: {e}")))?;
            if existed {
                let _ = db.append_sync_audit(
                    root_id,
                    "root_removed",
                    None,
                    None,
                    "unlinked sync root configuration (local and cloud files preserved)",
                );
            }
            existed
        };

        if removed {
            self.orchestrator.sync_changed.notify_one();
            self.emit_sync_state(&emitter).await;
        }
        Ok(removed)
    }

    async fn update_sync_root_config(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        root_id: &str,
        mode: &str,
        exclude_rules: Vec<String>,
        selected_subtrees: Vec<String>,
    ) -> fdo::Result<SyncRootDto> {
        let rt = self.resolve_runtime(account_id).await?;
        let _guard = rt.sync_lock.lock().await;
        let parsed_mode = parse_sync_mode(mode)?;
        let clean_excludes = clean_string_list(exclude_rules);
        let clean_subtrees = clean_string_list(selected_subtrees);

        let (updated, tracked_count) = {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            let found = db
                .update_sync_root_subtrees(root_id, parsed_mode, &clean_subtrees)
                .map_err(|e| fdo::Error::Failed(format!("failed to update sync subtrees: {e}")))?;
            if !found {
                return Err(fdo::Error::Failed(format!(
                    "sync root '{root_id}' was not found"
                )));
            }
            db.update_sync_root_excludes(root_id, &clean_excludes)
                .map_err(|e| fdo::Error::Failed(format!("failed to update exclude rules: {e}")))?;
            let _ = db.append_sync_audit(
                root_id,
                "root_config_updated",
                None,
                None,
                &format!(
                    "mode={} subtrees={} excludes={}",
                    parsed_mode.as_str(),
                    clean_subtrees.len(),
                    clean_excludes.len()
                ),
            );
            let root = db
                .get_sync_root(root_id)
                .map_err(|e| fdo::Error::Failed(format!("failed to read updated root: {e}")))?
                .ok_or_else(|| fdo::Error::Failed(format!("sync root '{root_id}' disappeared")))?;
            let tracked = db
                .list_sync_states_for_root(root_id)
                .map_or(0, |rows| u64::try_from(rows.len()).unwrap_or(u64::MAX));
            (root, tracked)
        };

        let dto = root_to_dto(&rt.account_id.to_string(), updated, tracked_count);
        self.orchestrator.sync_changed.notify_one();
        self.emit_sync_state(&emitter).await;
        Ok(dto)
    }

    async fn set_sync_paused(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        root_id: &str,
        paused: bool,
    ) -> fdo::Result<u64> {
        let runtimes = self.resolve_target_runtimes(account_id).await?;
        let root_opt = if root_id.trim().is_empty() {
            None
        } else {
            Some(root_id.trim())
        };

        let mut affected_total: u64 = 0;
        for rt in runtimes {
            let _guard = rt.sync_lock.lock().await;
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            let affected = db
                .set_sync_root_paused(root_opt, paused)
                .map_err(|e| fdo::Error::Failed(format!("failed to update pause state: {e}")))?;
            if affected > 0 {
                let _ = db.append_sync_audit(
                    root_opt.unwrap_or("*"),
                    if paused {
                        "sync_paused"
                    } else {
                        "sync_resumed"
                    },
                    None,
                    None,
                    &format!("affected_roots={affected}"),
                );
            }
            affected_total =
                affected_total.saturating_add(u64::try_from(affected).unwrap_or(u64::MAX));
        }

        if affected_total > 0 {
            self.orchestrator.sync_changed.notify_one();
            self.emit_sync_state(&emitter).await;
        }
        Ok(affected_total)
    }

    async fn trigger_sync_now(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        root_id: &str,
    ) -> fdo::Result<Vec<SyncRunSummaryDto>> {
        let runtimes = self.resolve_target_runtimes(account_id).await?;
        let target_root = root_id.trim();
        let engine = self.orchestrator.transfer_engine();
        let chunk_size = self.orchestrator.upload_chunk_size_bytes();
        let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), chunk_size);

        let mut summaries = Vec::new();
        let mut matched_any = false;

        for rt in runtimes {
            let _guard = rt.sync_lock.lock().await;
            let roots = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                if target_root.is_empty() {
                    db.list_sync_roots().map_err(|e| {
                        fdo::Error::Failed(format!("failed to list sync roots: {e}"))
                    })?
                } else if let Some(found) = db
                    .get_sync_root(target_root)
                    .map_err(|e| fdo::Error::Failed(format!("failed to load sync root: {e}")))?
                {
                    vec![found]
                } else {
                    Vec::new()
                }
            };

            let ctx = rt.transfer_context();
            for root in roots {
                matched_any = true;
                let report = reconciler
                    .reconcile_root(&engine, &ctx, &root, false)
                    .await
                    .map_err(|e| {
                        fdo::Error::Failed(format!(
                            "sync reconciliation failed for root '{}': {e}",
                            root.root_id
                        ))
                    })?;
                summaries.push(report_to_dto(&root.root_id, report));
            }
        }

        if !target_root.is_empty() && !matched_any {
            return Err(fdo::Error::Failed(format!(
                "sync root '{target_root}' was not found"
            )));
        }

        self.orchestrator.sync_changed.notify_one();
        self.emit_sync_state(&emitter).await;
        Ok(summaries)
    }

    async fn list_conflicts(
        &self,
        account_id: &str,
        unresolved_only: bool,
    ) -> fdo::Result<Vec<SyncConflictDto>> {
        let runtimes = self.resolve_target_runtimes(account_id).await?;
        let mut out = Vec::new();
        for rt in runtimes {
            let acct_str = rt.account_id.to_string();
            let rows = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                db.list_conflicts(unresolved_only)
                    .map_err(|e| fdo::Error::Failed(format!("failed to list conflicts: {e}")))?
            };
            for rec in rows {
                out.push(conflict_to_dto(&acct_str, rec));
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.detected_at));
        Ok(out)
    }

    async fn resolve_conflict(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        conflict_id: &str,
        resolution: &str,
    ) -> fdo::Result<bool> {
        let strategy = resolution.trim().to_ascii_lowercase();
        if !matches!(
            strategy.as_str(),
            "keep_both" | "keep_local" | "keep_remote"
        ) {
            return Err(fdo::Error::InvalidArgs(format!(
                "unsupported conflict resolution '{resolution}'; expected keep_both, keep_local, or keep_remote"
            )));
        }

        let rt = self.resolve_runtime(account_id).await?;
        let _guard = rt.sync_lock.lock().await;
        let (conflict, root_opt) = {
            let db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            let found = db
                .list_conflicts(true)
                .map_err(|e| fdo::Error::Failed(format!("failed to list conflicts: {e}")))?
                .into_iter()
                .find(|c| c.conflict_id == conflict_id);
            let Some(conflict) = found else {
                return Ok(false);
            };
            let root = db
                .get_sync_root(&conflict.root_id)
                .map_err(|e| fdo::Error::Failed(format!("failed to read sync root: {e}")))?;
            (conflict, root)
        };

        // Apply local disk choice strictly inside the canonical sync root (`T-T02`, never follow symlinks).
        if let Some(root) = root_opt {
            apply_conflict_resolution_on_disk(&root, &conflict, &strategy)?;
        }

        let resolved = {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            let ok = db
                .resolve_conflict(conflict_id, &strategy)
                .map_err(|e| fdo::Error::Failed(format!("failed to resolve conflict: {e}")))?;
            if ok {
                let _ = db.append_sync_audit(
                    &conflict.root_id,
                    "conflict_resolved",
                    Some(&conflict.file_id),
                    Some(&conflict.local_path),
                    &format!("conflict_id={conflict_id} strategy={strategy}"),
                );
            }
            ok
        };

        if resolved {
            self.orchestrator.sync_changed.notify_one();
            self.emit_sync_state(&emitter).await;
        }
        Ok(resolved)
    }

    async fn list_mass_delete_gates(
        &self,
        account_id: &str,
    ) -> fdo::Result<Vec<MassDeletionGateDto>> {
        let runtimes = self.resolve_target_runtimes(account_id).await?;
        let mut out = Vec::new();
        for rt in runtimes {
            let acct_str = rt.account_id.to_string();
            let gates = {
                let db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                db.list_pending_mass_deletion_gates().map_err(|e| {
                    fdo::Error::Failed(format!("failed to list mass-deletion gates: {e}"))
                })?
            };
            for gate in gates {
                out.push(mass_gate_to_dto(&acct_str, gate));
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(out)
    }

    async fn confirm_mass_deletion(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        gate_id: &str,
        confirm_delete: bool,
    ) -> fdo::Result<SyncRunSummaryDto> {
        let rt = self.resolve_runtime(account_id).await?;
        let _guard = rt.sync_lock.lock().await;
        let (gate, root) = {
            let db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            let gate = db
                .list_pending_mass_deletion_gates()
                .map_err(|e| {
                    fdo::Error::Failed(format!("failed to list mass-deletion gates: {e}"))
                })?
                .into_iter()
                .find(|g| g.gate_id == gate_id)
                .ok_or_else(|| {
                    fdo::Error::Failed(format!(
                        "pending mass-deletion gate '{gate_id}' was not found"
                    ))
                })?;
            let root = db
                .get_sync_root(&gate.root_id)
                .map_err(|e| fdo::Error::Failed(format!("failed to load sync root: {e}")))?
                .ok_or_else(|| {
                    fdo::Error::Failed(format!("sync root '{}' was not found", gate.root_id))
                })?;
            (gate, root)
        };

        if !confirm_delete {
            {
                let mut db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
                let _ = db.resolve_mass_deletion_gate(gate_id, false).map_err(|e| {
                    fdo::Error::Failed(format!("failed to cancel mass-deletion gate: {e}"))
                })?;
                let _ = db
                    .set_sync_root_paused(Some(&gate.root_id), true)
                    .map_err(|e| fdo::Error::Failed(format!("failed to pause sync root: {e}")))?;
                let _ = db.append_sync_audit(
                    &gate.root_id,
                    "mass_deletion_cancelled",
                    None,
                    None,
                    &format!(
                        "gate_id={gate_id} delete_count={} total_tracked={} action=root_paused",
                        gate.delete_count, gate.total_tracked
                    ),
                );
            }
            self.orchestrator.sync_changed.notify_one();
            self.emit_sync_state(&emitter).await;
            return Ok(SyncRunSummaryDto {
                root_id: gate.root_id,
                skipped_paused: true,
                ..SyncRunSummaryDto::default()
            });
        }

        // Explicitly confirmed by the user (`T-D01`): resolve gate, log audit trail, and execute
        // reconciliation with `allow_mass_deletions = true` (remote deletes still strictly use Trash!).
        {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".into()))?;
            let _ = db.resolve_mass_deletion_gate(gate_id, true).map_err(|e| {
                fdo::Error::Failed(format!("failed to confirm mass-deletion gate: {e}"))
            })?;
            let _ = db.append_sync_audit(
                &gate.root_id,
                "mass_deletion_confirmed",
                None,
                None,
                &format!(
                    "gate_id={gate_id} direction={} delete_count={} total_tracked={}",
                    gate.direction.as_str(),
                    gate.delete_count,
                    gate.total_tracked
                ),
            );
        }

        let engine = self.orchestrator.transfer_engine();
        let chunk_size = self.orchestrator.upload_chunk_size_bytes();
        let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), chunk_size);
        let ctx = rt.transfer_context();
        let mut active_root = root;
        active_root.paused = false;

        let report = reconciler
            .reconcile_root(&engine, &ctx, &active_root, true)
            .await
            .map_err(|e| {
                fdo::Error::Failed(format!(
                    "confirmed mass-deletion reconciliation failed for root '{}': {e}",
                    active_root.root_id
                ))
            })?;

        self.orchestrator.sync_changed.notify_one();
        self.emit_sync_state(&emitter).await;
        Ok(report_to_dto(&active_root.root_id, report))
    }

    #[zbus(signal)]
    pub async fn sync_state_changed(
        emitter: &SignalEmitter<'_>,
        status: SyncStatusDto,
    ) -> zbus::Result<()>;
}

fn parse_sync_mode(raw: &str) -> Result<SyncMode, fdo::Error> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "mirror" => Ok(SyncMode::Mirror),
        "selective" => Ok(SyncMode::Selective),
        other => Err(fdo::Error::InvalidArgs(format!(
            "unsupported sync mode '{other}'; expected 'mirror' or 'selective'"
        ))),
    }
}

fn clean_string_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn apply_conflict_resolution_on_disk(
    root: &SyncRootRecord,
    conflict: &ConflictRecord,
    strategy: &str,
) -> Result<(), fdo::Error> {
    if strategy == "keep_both" || conflict.conflict_copy_path == conflict.local_path {
        return Ok(());
    }

    let guard = SyncPathGuard::new(Path::new(&root.local_path))
        .map_err(|e| fdo::Error::Failed(format!("sync root path guard rejected root: {e}")))?;
    let local_abs = guard
        .resolve_contained_path(Path::new(&conflict.local_path))
        .map_err(|e| fdo::Error::Failed(format!("unsafe conflict local_path: {e}")))?;
    let copy_abs = guard
        .resolve_contained_path(Path::new(&conflict.conflict_copy_path))
        .map_err(|e| fdo::Error::Failed(format!("unsafe conflict copy path: {e}")))?;

    let copy_is_regular = copy_abs.exists()
        && !fs::symlink_metadata(&copy_abs).map_or(true, |m| m.file_type().is_symlink());

    match strategy {
        "keep_local" if copy_is_regular => {
            fs::remove_file(&copy_abs)
                .map_err(|e| fdo::Error::Failed(format!("failed to remove conflict copy: {e}")))?;
        }
        "keep_remote" if copy_is_regular => {
            // Stage safely in same parent directory -> fsync -> atomic rename over local_abs.
            if let Some(parent) = local_abs.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    fdo::Error::Failed(format!("failed to prepare destination dir: {e}"))
                })?;
                let staged = PathBuf::from(format!(
                    "{}.resolve-{}.part",
                    local_abs.display(),
                    Uuid::new_v4()
                ));
                fs::copy(&copy_abs, &staged).map_err(|e| {
                    fdo::Error::Failed(format!("failed to stage conflict copy: {e}"))
                })?;
                if let Ok(file) = fs::File::open(&staged) {
                    let _ = file.sync_all();
                }
                fs::rename(&staged, &local_abs).map_err(|e| {
                    let _ = fs::remove_file(&staged);
                    fdo::Error::Failed(format!("failed to promote conflict copy atomically: {e}"))
                })?;
                if let Ok(dir) = fs::File::open(parent) {
                    let _ = dir.sync_all();
                }
            }
            let _ = fs::remove_file(&copy_abs);
        }
        _ => {}
    }

    Ok(())
}

fn root_to_dto(account_id: &str, r: SyncRootRecord, tracked_count: u64) -> SyncRootDto {
    SyncRootDto {
        root_id: r.root_id,
        account_id: account_id.to_owned(),
        drive_id: r.drive_id,
        remote_folder_id: r.remote_folder_id,
        local_path: r.local_path,
        mode: r.mode.as_str().to_owned(),
        paused: r.paused,
        exclude_rules: r.exclude_rules,
        selected_subtrees: r.selected_subtrees,
        tracked_count,
    }
}

fn conflict_to_dto(account_id: &str, c: ConflictRecord) -> SyncConflictDto {
    SyncConflictDto {
        conflict_id: c.conflict_id,
        account_id: account_id.to_owned(),
        root_id: c.root_id,
        file_id: c.file_id,
        local_path: c.local_path,
        conflict_copy_path: c.conflict_copy_path,
        reason: c.reason,
        local_sha256: c.local_sha256.unwrap_or_default(),
        conflict_copy_sha256: c.conflict_copy_sha256.unwrap_or_default(),
        local_mtime: c.local_mtime.unwrap_or(0),
        conflict_copy_mtime: c.conflict_copy_mtime.unwrap_or(0),
        detected_at: c.detected_at,
        resolved_at: c.resolved_at.unwrap_or(0),
        resolution: c.resolution.unwrap_or_default(),
    }
}

fn mass_gate_to_dto(account_id: &str, g: MassDeletionGateRecord) -> MassDeletionGateDto {
    MassDeletionGateDto {
        gate_id: g.gate_id,
        account_id: account_id.to_owned(),
        root_id: g.root_id,
        direction: g.direction.as_str().to_owned(),
        delete_count: u64::try_from(g.delete_count).unwrap_or(u64::MAX),
        total_tracked: u64::try_from(g.total_tracked).unwrap_or(u64::MAX),
        affected_paths: g.affected_paths,
        created_at: g.created_at,
    }
}

fn report_to_dto(root_id: &str, r: ReconcileReport) -> SyncRunSummaryDto {
    SyncRunSummaryDto {
        root_id: root_id.to_owned(),
        uploaded: u64::try_from(r.uploaded).unwrap_or(u64::MAX),
        downloaded: u64::try_from(r.downloaded).unwrap_or(u64::MAX),
        moved_or_renamed: u64::try_from(r.moved_or_renamed).unwrap_or(u64::MAX),
        trashed_remote: u64::try_from(r.trashed_remote).unwrap_or(u64::MAX),
        deleted_local: u64::try_from(r.deleted_local).unwrap_or(u64::MAX),
        deselected_local_only: u64::try_from(r.deselected_local_only).unwrap_or(u64::MAX),
        conflicts_recorded: u64::try_from(r.conflicts_recorded).unwrap_or(u64::MAX),
        blocked_gate_ids: r.mass_delete_gates_created,
        skipped_paused: r.skipped_paused,
    }
}
