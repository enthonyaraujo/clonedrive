use crate::conflict::{
    TwoStageUploadOutcome, build_conflict_copy_rel_path, record_divergence_conflict,
    upload_with_two_stage_conflict_defense,
};
use crate::{DriveChangesPoller, ExcludeFilter, SyncError, SyncPathGuard};
use clonedrive_core::{DriveId, FileId, JobId};
use clonedrive_drive_api::{DriveClient, GOOGLE_FOLDER_MIME, UpdateFileRequest};
use clonedrive_storage::{
    MassDeleteDirection, MassDeletionGateRecord, RemoteNodeRecord, SyncMode, SyncNodeStatus,
    SyncRootRecord, SyncStateRecord, TransferDirection, TransferJobRecord, TransferJobState,
    TransferPriority,
};
use clonedrive_transfer_engine::{AccountTransferContext, TransferEngine, hash_file_streaming};
use futures_util::{StreamExt, stream::FuturesUnordered};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Thresholds for the mandatory Mass-Deletion Circuit Breaker (`AGENTS.md` §3.11, `SYNC-09`, `T-D01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MassDeletionPolicy {
    /// Maximum deletions allowed in a single sync pass before halting (default `50`).
    pub max_deletions_per_batch: usize,
    /// Maximum percentage of tracked files deleted in one pass before halting (default `20`%).
    pub max_deletion_percent: usize,
}

impl Default for MassDeletionPolicy {
    fn default() -> Self {
        Self {
            max_deletions_per_batch: 50,
            max_deletion_percent: 20,
        }
    }
}

impl MassDeletionPolicy {
    /// Returns `true` when `delete_count` exceeds `> max_deletions_per_batch` OR `> max_deletion_percent`%
    /// of `total_tracked`, including small roots.
    pub const fn is_triggered(self, delete_count: usize, total_tracked: usize) -> bool {
        if delete_count == 0 {
            return false;
        }
        if delete_count > self.max_deletions_per_batch {
            return true;
        }
        total_tracked > 0
            && delete_count.saturating_mul(100)
                > total_tracked.saturating_mul(self.max_deletion_percent)
    }
}

/// Pure 3-way snapshot of one baseline (`Base`) node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseSnapshotNode {
    pub file_id: String,
    pub relative_path: PathBuf,
    pub local_inode: Option<u64>,
    pub local_dev: Option<u64>,
    pub sha256: String,
    pub head_revision_id: Option<String>,
    pub remote_parent_id: Option<String>,
    pub remote_name: String,
}

/// Pure 3-way snapshot of one observed local file (`Local`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSnapshotNode {
    pub relative_path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
    pub inode: u64,
    pub dev: u64,
}

/// Pure 3-way snapshot of one observed remote non-trashed file (`Remote`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSnapshotNode {
    pub file_id: String,
    pub relative_path: PathBuf,
    pub sha256: String,
    pub head_revision_id: Option<String>,
    pub parent_id: Option<String>,
    pub remote_name: String,
    pub trashed: bool,
}

/// Deterministic action planned by [`plan_three_way_sync`] (`Base × Local × Remote`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    /// Adopt identical content into `Base` without transferring bytes.
    AdoptSynced {
        file_id: String,
        relative_path: PathBuf,
        sha256: String,
        head_revision_id: Option<String>,
    },
    /// Create a brand-new remote file from a local creation.
    UploadCreate { relative_path: PathBuf },
    /// Update an existing remote file using 2-stage TOCTOU protection.
    UploadUpdate {
        file_id: String,
        relative_path: PathBuf,
        base_head_rev: Option<String>,
        local_sha256: String,
    },
    /// Download a new remote file via 4-phase atomic `.part` staging.
    DownloadCreate {
        file_id: String,
        relative_path: PathBuf,
        expected_sha256: String,
    },
    /// Download an updated remote file via 4-phase atomic `.part` staging.
    DownloadUpdate {
        file_id: String,
        relative_path: PathBuf,
        expected_sha256: String,
    },
    /// Rename/move remotely via metadata-only `files.update` (zero media re-upload!).
    RemoteMoveOrRename {
        file_id: String,
        old_relative_path: PathBuf,
        new_relative_path: PathBuf,
        new_name: String,
    },
    /// Rename/move locally via atomic `fs::rename` (zero re-download!).
    LocalMoveOrRename {
        file_id: String,
        old_relative_path: PathBuf,
        new_relative_path: PathBuf,
    },
    /// Propagate local deletion to Google Drive Trash (`trashed=true`, NEVER permanent delete).
    TrashRemote {
        file_id: String,
        relative_path: PathBuf,
    },
    /// Propagate remote deletion/trash to local disk (ONLY when local file is unmodified!).
    DeleteLocal {
        file_id: String,
        relative_path: PathBuf,
    },
    /// Selective sync deselection (`SYNC-02`): remove local copy ONLY — NEVER delete in cloud!
    DeselectLocalOnly {
        file_id: String,
        relative_path: PathBuf,
    },
    /// Both local and remote modified with differing content: preserve BOTH versions deterministically!
    ConflictPreserveBoth {
        file_id: String,
        relative_path: PathBuf,
        local_sha256: String,
        remote_sha256: String,
        conflict_copy_rel: PathBuf,
    },
    /// Local file was modified while remote was deleted/trashed: preserve unsynced local edit (`AGENTS.md` §3.5)!
    ConflictLocalModifiedRemoteDeleted {
        file_id: String,
        relative_path: PathBuf,
        local_sha256: String,
    },
}

/// Circuit breaker alert emitted when a sync plan exceeds [`MassDeletionPolicy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MassDeletionAlert {
    pub direction: MassDeleteDirection,
    pub delete_count: usize,
    pub total_tracked: usize,
    pub affected_paths: Vec<PathBuf>,
}

/// Output of the pure 3-way planner [`plan_three_way_sync`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncPlan {
    pub actions: Vec<SyncAction>,
    pub blocked_mass_deletions: Vec<MassDeletionAlert>,
}

/// Evaluates whether `relative_path` falls inside any selected subtree when `mode == SyncMode::Selective`
/// (`SYNC-02`). Empty `selected_subtrees` in `Selective` mode selects nothing; in `Mirror` mode all paths
/// are selected.
pub fn is_path_selected(
    mode: SyncMode,
    selected_subtrees: &[String],
    relative_path: &Path,
) -> bool {
    if mode == SyncMode::Mirror {
        return true;
    }
    let rel_str = relative_path.to_string_lossy();
    selected_subtrees.iter().any(|prefix| {
        let p = prefix.trim_matches('/');
        !p.is_empty() && (rel_str == p || rel_str.starts_with(&format!("{p}/")))
    })
}

/// Deterministically disambiguates duplicate remote sibling names in the same parent folder
/// (`SYNC-10`, `T-T06`, `TS-04`) using `<stem> (id-<short>).<ext>`.
pub fn disambiguate_remote_siblings(nodes: &[RemoteNodeRecord]) -> HashMap<String, String> {
    let mut by_parent_and_name: HashMap<(String, String), Vec<&RemoteNodeRecord>> = HashMap::new();
    for node in nodes {
        if node.trashed {
            continue;
        }
        let parent_key = node
            .parent_id
            .as_ref()
            .map_or_else(|| "root".to_owned(), |p| p.as_str().to_owned());
        let safe_name =
            SyncPathGuard::sanitize_remote_name_deterministic(&node.name, &node.file_id);
        by_parent_and_name
            .entry((parent_key, safe_name))
            .or_default()
            .push(node);
    }

    let mut assigned = HashMap::new();
    for ((_parent, safe_name), mut siblings) in by_parent_and_name {
        if siblings.len() == 1 {
            assigned.insert(siblings[0].file_id.as_str().to_owned(), safe_name);
        } else {
            siblings.sort_by(|a, b| a.file_id.as_str().cmp(b.file_id.as_str()));
            for sib in siblings {
                let disamb = SyncPathGuard::disambiguate_sibling(&safe_name, &sib.file_id);
                assigned.insert(sib.file_id.as_str().to_owned(), disamb);
            }
        }
    }
    assigned
}

/// Pure, deterministic ID-anchored 3-way reconciliation planner (`Base × Local × Remote`, `SYNC-01`,
/// `SYNC-02`, `SYNC-08`, `SYNC-09`, `SYNC-10`).
///
/// Mathematical guarantees (verified by 10,000-case `proptest` oracle):
/// 1. **Zero unsynced local data loss:** Every locally modified or newly created file is either
///    uploaded, kept intact, or preserved in a conflict copy — NEVER deleted or silently overwritten.
/// 2. **Never decides destructively from `mtime` alone:** All content equality decisions compare SHA-256.
/// 3. **Deselecting a folder in Selective mode NEVER deletes remote cloud data** (`DeselectLocalOnly`).
/// 4. **Mass-deletion circuit breaker:** Batches exceeding `> 50` files or `> 20%` of tracked files are
///    withheld from `plan.actions` and surfaced in `plan.blocked_mass_deletions` unless `allow_mass_deletions`
///    is explicitly set after user confirmation.
#[allow(clippy::too_many_lines)]
pub fn plan_three_way_sync(
    base: &[BaseSnapshotNode],
    local: &[LocalSnapshotNode],
    remote: &[RemoteSnapshotNode],
    mode: SyncMode,
    selected_subtrees: &[String],
    policy: MassDeletionPolicy,
    allow_mass_deletions: bool,
) -> SyncPlan {
    let mut base_by_path: HashMap<&Path, &BaseSnapshotNode> = HashMap::with_capacity(base.len());
    for b in base {
        base_by_path.insert(b.relative_path.as_path(), b);
    }
    let mut local_by_path: HashMap<&Path, &LocalSnapshotNode> = HashMap::with_capacity(local.len());
    for l in local {
        local_by_path.insert(l.relative_path.as_path(), l);
    }
    let mut remote_by_id: HashMap<&str, &RemoteSnapshotNode> = HashMap::with_capacity(remote.len());
    let mut remote_by_path: HashMap<&Path, &RemoteSnapshotNode> =
        HashMap::with_capacity(remote.len());
    for r in remote {
        if !r.trashed {
            remote_by_id.insert(r.file_id.as_str(), r);
            remote_by_path.insert(r.relative_path.as_path(), r);
        }
    }

    // Step 1: Detect local renames/moves by `(inode, dev)` or `sha256` in O(M + U) BEFORE deletions!
    let mut consumed_local_paths: HashSet<&Path> = HashSet::with_capacity(local.len());
    let mut local_moves: HashMap<&str, &LocalSnapshotNode> = HashMap::new();

    let mut untracked_by_inode: HashMap<(u64, u64), Vec<&LocalSnapshotNode>> = HashMap::new();
    let mut untracked_by_sha: HashMap<&str, Vec<&LocalSnapshotNode>> = HashMap::new();
    for l in local {
        if !base_by_path.contains_key(l.relative_path.as_path()) {
            untracked_by_inode
                .entry((l.inode, l.dev))
                .or_default()
                .push(l);
            if !l.sha256.is_empty() {
                untracked_by_sha
                    .entry(l.sha256.as_str())
                    .or_default()
                    .push(l);
            }
        }
    }

    for b in base {
        if local_by_path.contains_key(b.relative_path.as_path()) {
            continue;
        }
        // Only match moves for files still alive remotely
        if !remote_by_id.contains_key(b.file_id.as_str()) {
            continue;
        }
        // Prefer exact `(inode, dev)` match; fall back to exact `sha256` match in slice order
        let matched = b
            .local_inode
            .zip(b.local_dev)
            .and_then(|key| untracked_by_inode.get(&key))
            .and_then(|cands| {
                cands
                    .iter()
                    .copied()
                    .find(|cand| !consumed_local_paths.contains(cand.relative_path.as_path()))
            })
            .or_else(|| {
                if b.sha256.is_empty() {
                    None
                } else {
                    untracked_by_sha.get(b.sha256.as_str()).and_then(|cands| {
                        cands.iter().copied().find(|cand| {
                            !consumed_local_paths.contains(cand.relative_path.as_path())
                        })
                    })
                }
            });

        if let Some(target) = matched {
            consumed_local_paths.insert(target.relative_path.as_path());
            local_moves.insert(b.file_id.as_str(), target);
        }
    }

    let mut raw_actions: Vec<SyncAction> = Vec::new();
    let mut handled_remote_ids: HashSet<&str> = HashSet::with_capacity(base.len());

    // Step 2: Reconcile all ID-anchored `Base` entries
    for b in base {
        handled_remote_ids.insert(b.file_id.as_str());
        let remote_opt = remote_by_id.get(b.file_id.as_str()).copied();

        // Selective sync deselection (`SYNC-02`): if deselected and local copy is UNMODIFIED,
        // remove locally ONLY without touching the cloud! If local copy WAS modified, preserve it!
        let selected = is_path_selected(mode, selected_subtrees, &b.relative_path);
        if !selected {
            if let Some(loc) = local_by_path.get(b.relative_path.as_path()).copied() {
                consumed_local_paths.insert(loc.relative_path.as_path());
                if loc.sha256 == b.sha256 {
                    raw_actions.push(SyncAction::DeselectLocalOnly {
                        file_id: b.file_id.clone(),
                        relative_path: b.relative_path.clone(),
                    });
                } else {
                    // Never discard unsynced local edits even on deselection — upload first!
                    raw_actions.push(SyncAction::UploadUpdate {
                        file_id: b.file_id.clone(),
                        relative_path: b.relative_path.clone(),
                        base_head_rev: b.head_revision_id.clone(),
                        local_sha256: loc.sha256.clone(),
                    });
                }
            }
            continue;
        }

        // Check if this base file was moved/renamed locally
        if let Some(moved_loc) = local_moves.get(b.file_id.as_str()).copied() {
            if let Some(rem) = remote_opt {
                let remote_content_changed = rem.sha256 != b.sha256;
                let local_content_changed = moved_loc.sha256 != b.sha256;
                if !remote_content_changed && !local_content_changed {
                    let new_name = moved_loc
                        .relative_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&b.remote_name)
                        .to_owned();
                    raw_actions.push(SyncAction::RemoteMoveOrRename {
                        file_id: b.file_id.clone(),
                        old_relative_path: b.relative_path.clone(),
                        new_relative_path: moved_loc.relative_path.clone(),
                        new_name,
                    });
                    continue;
                }
            }
            // If content also changed, safely treat moved path as a fresh local upload + let remote stay intact.
            raw_actions.push(SyncAction::UploadCreate {
                relative_path: moved_loc.relative_path.clone(),
            });
            continue;
        }

        let local_opt = local_by_path.get(b.relative_path.as_path()).copied();
        if let Some(loc) = local_opt {
            consumed_local_paths.insert(loc.relative_path.as_path());
        }

        match (local_opt, remote_opt) {
            (Some(loc), Some(rem)) => {
                let local_changed = loc.sha256 != b.sha256;
                let remote_changed = rem.sha256 != b.sha256;
                let remote_moved = rem.relative_path != b.relative_path;

                match (local_changed, remote_changed) {
                    (false, false) => {
                        if remote_moved {
                            raw_actions.push(SyncAction::LocalMoveOrRename {
                                file_id: b.file_id.clone(),
                                old_relative_path: b.relative_path.clone(),
                                new_relative_path: rem.relative_path.clone(),
                            });
                        }
                    }
                    (true, false) => {
                        raw_actions.push(SyncAction::UploadUpdate {
                            file_id: b.file_id.clone(),
                            relative_path: loc.relative_path.clone(),
                            base_head_rev: b.head_revision_id.clone(),
                            local_sha256: loc.sha256.clone(),
                        });
                    }
                    (false, true) => {
                        raw_actions.push(SyncAction::DownloadUpdate {
                            file_id: b.file_id.clone(),
                            relative_path: rem.relative_path.clone(),
                            expected_sha256: rem.sha256.clone(),
                        });
                    }
                    (true, true) => {
                        if loc.sha256 == rem.sha256 {
                            raw_actions.push(SyncAction::AdoptSynced {
                                file_id: b.file_id.clone(),
                                relative_path: loc.relative_path.clone(),
                                sha256: loc.sha256.clone(),
                                head_revision_id: rem.head_revision_id.clone(),
                            });
                        } else {
                            let conflict_copy_rel =
                                build_conflict_copy_rel_path(&loc.relative_path, "local-edit");
                            raw_actions.push(SyncAction::ConflictPreserveBoth {
                                file_id: b.file_id.clone(),
                                relative_path: loc.relative_path.clone(),
                                local_sha256: loc.sha256.clone(),
                                remote_sha256: rem.sha256.clone(),
                                conflict_copy_rel,
                            });
                        }
                    }
                }
            }
            (Some(loc), None) => {
                // Remote deleted or trashed
                let local_changed = loc.sha256 != b.sha256;
                if local_changed {
                    // NEVER delete an unsynced local edit (`AGENTS.md` §3.5)!
                    raw_actions.push(SyncAction::ConflictLocalModifiedRemoteDeleted {
                        file_id: b.file_id.clone(),
                        relative_path: loc.relative_path.clone(),
                        local_sha256: loc.sha256.clone(),
                    });
                } else {
                    raw_actions.push(SyncAction::DeleteLocal {
                        file_id: b.file_id.clone(),
                        relative_path: loc.relative_path.clone(),
                    });
                }
            }
            (None, Some(rem)) => {
                // Local deleted
                let remote_changed = rem.sha256 != b.sha256;
                if remote_changed {
                    // Remote has newer edits since base -> preserve remote edit by downloading it!
                    raw_actions.push(SyncAction::DownloadUpdate {
                        file_id: b.file_id.clone(),
                        relative_path: rem.relative_path.clone(),
                        expected_sha256: rem.sha256.clone(),
                    });
                } else {
                    raw_actions.push(SyncAction::TrashRemote {
                        file_id: b.file_id.clone(),
                        relative_path: b.relative_path.clone(),
                    });
                }
            }
            (None, None) => {
                // Both deleted — clean convergence (nothing to propagate)
            }
        }
    }

    // Step 3: Newly created remote files (not in `Base`)
    for rem in remote {
        if rem.trashed || handled_remote_ids.contains(rem.file_id.as_str()) {
            continue;
        }
        if !is_path_selected(mode, selected_subtrees, &rem.relative_path) {
            continue;
        }
        if let Some(loc) = local_by_path.get(rem.relative_path.as_path()).copied() {
            consumed_local_paths.insert(loc.relative_path.as_path());
            if loc.sha256 == rem.sha256 {
                raw_actions.push(SyncAction::AdoptSynced {
                    file_id: rem.file_id.clone(),
                    relative_path: rem.relative_path.clone(),
                    sha256: rem.sha256.clone(),
                    head_revision_id: rem.head_revision_id.clone(),
                });
            } else {
                let conflict_copy_rel =
                    build_conflict_copy_rel_path(&loc.relative_path, "local-create");
                raw_actions.push(SyncAction::ConflictPreserveBoth {
                    file_id: rem.file_id.clone(),
                    relative_path: loc.relative_path.clone(),
                    local_sha256: loc.sha256.clone(),
                    remote_sha256: rem.sha256.clone(),
                    conflict_copy_rel,
                });
            }
        } else {
            raw_actions.push(SyncAction::DownloadCreate {
                file_id: rem.file_id.clone(),
                relative_path: rem.relative_path.clone(),
                expected_sha256: rem.sha256.clone(),
            });
        }
    }

    // Step 4: Newly created local files (not in `Base` and not matched to any remote creation)
    for loc in local {
        if consumed_local_paths.contains(loc.relative_path.as_path()) {
            continue;
        }
        if remote_by_path.contains_key(loc.relative_path.as_path()) {
            continue;
        }
        if !is_path_selected(mode, selected_subtrees, &loc.relative_path) {
            continue;
        }
        raw_actions.push(SyncAction::UploadCreate {
            relative_path: loc.relative_path.clone(),
        });
    }

    // Step 5: Mass-Deletion Circuit Breaker (`AGENTS.md` §3.11, `SYNC-09`, `T-D01`, `TS-12`)
    let total_tracked = handled_remote_ids.len();
    let local_to_remote_dels: Vec<PathBuf> = raw_actions
        .iter()
        .filter_map(|a| match a {
            SyncAction::TrashRemote { relative_path, .. } => Some(relative_path.clone()),
            _ => None,
        })
        .collect();
    let remote_to_local_dels: Vec<PathBuf> = raw_actions
        .iter()
        .filter_map(|a| match a {
            SyncAction::DeleteLocal { relative_path, .. } => Some(relative_path.clone()),
            _ => None,
        })
        .collect();

    let block_l2r =
        !allow_mass_deletions && policy.is_triggered(local_to_remote_dels.len(), total_tracked);
    let block_r2l =
        !allow_mass_deletions && policy.is_triggered(remote_to_local_dels.len(), total_tracked);

    let mut blocked_mass_deletions = Vec::new();
    if block_l2r {
        blocked_mass_deletions.push(MassDeletionAlert {
            direction: MassDeleteDirection::LocalToRemote,
            delete_count: local_to_remote_dels.len(),
            total_tracked,
            affected_paths: local_to_remote_dels,
        });
    }
    if block_r2l {
        blocked_mass_deletions.push(MassDeletionAlert {
            direction: MassDeleteDirection::RemoteToLocal,
            delete_count: remote_to_local_dels.len(),
            total_tracked,
            affected_paths: remote_to_local_dels,
        });
    }

    let actions = raw_actions
        .into_iter()
        .filter(|a| match a {
            SyncAction::TrashRemote { .. } => !block_l2r,
            SyncAction::DeleteLocal { .. } => !block_r2l,
            _ => true,
        })
        .collect();

    SyncPlan {
        actions,
        blocked_mass_deletions,
    }
}

/// Execution report produced by [`SyncReconciler::reconcile_root`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    pub uploaded: usize,
    pub downloaded: usize,
    pub moved_or_renamed: usize,
    pub trashed_remote: usize,
    pub deleted_local: usize,
    pub deselected_local_only: usize,
    pub conflicts_recorded: usize,
    pub mass_delete_gates_created: Vec<String>,
    pub skipped_paused: bool,
}

/// Live bidirectional sync executor coordinating `SyncPathGuard`, `ExcludeFilter`,
/// `DriveChangesPoller`, `plan_three_way_sync`, `TransferEngine`, and 2-stage TOCTOU conflict defense.
#[derive(Debug)]
pub struct SyncReconciler {
    policy: MassDeletionPolicy,
    chunk_size: u64,
}

impl Default for SyncReconciler {
    fn default() -> Self {
        Self {
            policy: MassDeletionPolicy::default(),
            chunk_size: 8 * 1024 * 1024,
        }
    }
}

impl SyncReconciler {
    /// Creates a reconciler with custom mass-deletion thresholds and resumable chunk size.
    pub const fn new(policy: MassDeletionPolicy, chunk_size: u64) -> Self {
        Self { policy, chunk_size }
    }

    /// Executes one full bidirectional 3-way reconciliation cycle for `root`.
    #[allow(clippy::too_many_lines)]
    pub async fn reconcile_root(
        &self,
        engine: &TransferEngine,
        ctx: &AccountTransferContext,
        root: &SyncRootRecord,
        allow_mass_deletions: bool,
    ) -> Result<ReconcileReport, SyncError> {
        if root.paused {
            return Ok(ReconcileReport {
                skipped_paused: true,
                ..ReconcileReport::default()
            });
        }

        // Both the IPC command and the watcher may observe the same delete burst.
        // Return the outstanding decision instead of creating a second gate.
        if !allow_mass_deletions {
            let pending: Vec<_> = ctx
                .state_db
                .lock()
                .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?
                .list_pending_mass_deletion_gates()?
                .into_iter()
                .filter(|g| g.root_id == root.root_id)
                .map(|g| g.gate_id)
                .collect();
            if !pending.is_empty() {
                return Ok(ReconcileReport {
                    mass_delete_gates_created: pending,
                    ..Default::default()
                });
            }
        }

        let local_root_path = Path::new(&root.local_path);
        let guard = SyncPathGuard::new(local_root_path)?;
        if guard.canonical_root() != local_root_path {
            return Err(SyncError::InvalidConfig(
                "sync root location changed".into(),
            ));
        }
        let filter = ExcludeFilter::load_for_sync_root(local_root_path, &root.exclude_rules)?;
        let drive_id = if root.drive_id == "my_drive" {
            DriveId::my_drive()
        } else {
            DriveId::new(&root.drive_id)
                .map_err(|e| SyncError::InvalidConfig(format!("invalid drive_id: {e}")))?
        };

        // 1. Poll incremental Changes API for this root's drive with AdaptivePacer retry on
        //    transient 429/403/5xx errors (`T-D03`, `TS-11`, never holds SQLite mutex across `.await`)
        let poller = DriveChangesPoller::new(ctx.drive.clone(), 100);
        let mut poll_attempt: u32 = 0;
        let remote_root = loop {
            ctx.pacer.wait_turn().await;
            let result: Result<String, SyncError> = async {
                poller.poll_drive_shared(&drive_id, &ctx.state_db).await?;
                // Parent IDs are opaque, even if the selected folder is the "root" alias.
                if root.remote_folder_id != "root" {
                    Ok(root.remote_folder_id.clone())
                } else if drive_id.is_my_drive() {
                    Ok(ctx.drive.my_drive_root_id().await?)
                } else {
                    Ok(root.drive_id.clone())
                }
            }
            .await;
            match result {
                Ok(id) => {
                    ctx.pacer.record_success();
                    break id;
                }
                Err(SyncError::DriveApi(api_err)) => {
                    match ctx
                        .pacer
                        .record_failure(&api_err, poll_attempt, false)
                        .await
                    {
                        clonedrive_drive_api::RetryDecision::RetryAfter(delay) => {
                            poll_attempt += 1;
                            tokio::time::sleep(delay).await;
                        }
                        clonedrive_drive_api::RetryDecision::DailyUploadLimitReached { .. }
                        | clonedrive_drive_api::RetryDecision::NonRetryable => {
                            return Err(SyncError::DriveApi(api_err));
                        }
                    }
                }
                Err(other) => return Err(other),
            }
        };

        // 2. Load Base (`sync_state`) and Remote (`remote_nodes`) snapshots
        let (mut base_records, remote_records) = {
            let db = ctx
                .state_db
                .lock()
                .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
            let b = db.list_sync_states_for_root(&root.root_id)?;
            let r = db.list_remote_nodes_for_drive(drive_id.as_str())?;
            (b, r)
        };

        let (mut remote_snapshots, remote_by_id_map, folder_id_by_rel) =
            build_remote_tree_snapshots(&remote_root, &remote_records);
        // An ignored file is absent from the local scan by design, never a deletion.
        let scan = guard.scan_tree_iterative(&filter)?;
        let symlinks: HashSet<_> = scan.skipped_symlinks.into_iter().collect();
        let excluded = |p: &Path| {
            filter.is_excluded(p, false)
                || p == Path::new(".clonedriveignore")
                || p.ancestors().any(|part| symlinks.contains(part))
        };
        let ignored_ids: HashSet<_> = remote_snapshots
            .iter()
            .filter(|r| excluded(&r.relative_path))
            .map(|r| r.file_id.clone())
            .chain(
                base_records
                    .iter()
                    .filter(|b| excluded(Path::new(&b.relative_path)))
                    .map(|b| b.file_id.clone()),
            )
            .collect();
        base_records.retain(|b| !ignored_ids.contains(&b.file_id));
        remote_snapshots.retain(|r| !ignored_ids.contains(&r.file_id));
        // A missing Drive SHA-256 is unknown, never an empty content digest.
        // Resolve it only from a verified MD5 bound to the same revision and size.
        resolve_md5_snapshots(
            ctx,
            &guard,
            &mut remote_snapshots,
            &remote_by_id_map,
            &base_records,
        )
        .await?;
        let base_by_path: HashMap<PathBuf, &SyncStateRecord> = base_records
            .iter()
            .map(|b| (PathBuf::from(&b.relative_path), b))
            .collect();

        // 3. Scan local tree iteratively (`TS-03`, `T-T02` symlinks skipped) and compute SHA-256
        let mut local_snapshots = Vec::new();
        let mut scanned_times = HashMap::new();
        let workers = engine.download_slots(ctx, 0).min(2);
        let entries = scan
            .entries
            .into_iter()
            .filter(|e| !e.is_dir && !excluded(&e.relative_path));
        let mut snapshots = futures_util::stream::iter(entries)
            .map(|entry| {
                let cached = base_by_path
                    .get(&entry.relative_path)
                    .filter(|b| {
                        b.local_inode == Some(entry.inode)
                            && b.local_dev == Some(entry.dev)
                            && b.base_local_size == Some(entry.size_bytes)
                            && b.base_local_mtime
                                == Some(timestamp_nanos(entry.mtime_secs, entry.mtime_nsec))
                    })
                    .and_then(|b| b.base_local_sha256.clone());
                let guard = &guard;
                async move {
                    if let Some(digest) = cached {
                        return Ok((entry, digest));
                    }
                    let guard = guard.clone();
                    tokio::task::spawn_blocking(move || {
                        let hash = hash_scanned_file(&guard, &entry)?;
                        Ok::<_, SyncError>((entry, hash))
                    })
                    .await
                    .map_err(|_| SyncError::InvalidConfig("checksum worker stopped".into()))?
                }
            })
            .buffered(workers);
        while let Some(snapshot) = snapshots.next().await {
            let (entry, sha256) = snapshot?;
            scanned_times.insert(
                entry.relative_path.clone(),
                timestamp_nanos(entry.mtime_secs, entry.mtime_nsec),
            );
            local_snapshots.push(LocalSnapshotNode {
                relative_path: entry.relative_path,
                sha256,
                size_bytes: entry.size_bytes,
                inode: entry.inode,
                dev: entry.dev,
            });
        }

        let base_snapshots: Vec<BaseSnapshotNode> = base_records
            .iter()
            .map(|b| BaseSnapshotNode {
                file_id: b.file_id.clone(),
                relative_path: PathBuf::from(&b.relative_path),
                local_inode: b.local_inode,
                local_dev: b.local_dev,
                sha256: b.base_local_sha256.clone().unwrap_or_default(),
                head_revision_id: b.base_remote_head_rev.clone(),
                remote_parent_id: b.base_remote_parent_id.clone(),
                remote_name: b.base_remote_name.clone().unwrap_or_default(),
            })
            .collect();

        // 5. Run pure 3-way planner
        let plan = plan_three_way_sync(
            &base_snapshots,
            &local_snapshots,
            &remote_snapshots,
            root.mode,
            &root.selected_subtrees,
            self.policy,
            allow_mass_deletions,
        );

        let mut report = ReconcileReport::default();

        // Persist any blocked mass-deletion circuit-breaker alerts (`T-D01`, `T-R01`)
        for alert in &plan.blocked_mass_deletions {
            let gate_id = Uuid::new_v4().to_string();
            let paths: Vec<String> = alert
                .affected_paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let mut db = ctx
                .state_db
                .lock()
                .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
            db.insert_mass_deletion_gate(&MassDeletionGateRecord {
                gate_id: gate_id.clone(),
                root_id: root.root_id.clone(),
                direction: alert.direction,
                delete_count: alert.delete_count,
                total_tracked: alert.total_tracked,
                affected_paths: paths,
                created_at: unix_now_secs(),
                confirmed_at: None,
            })?;
            db.append_sync_audit(
                &root.root_id,
                "mass_deletion_blocked",
                None,
                None,
                &format!(
                    "Circuit breaker halted {} {} deletions out of {} tracked files (gate {})",
                    alert.delete_count,
                    alert.direction.as_str(),
                    alert.total_tracked,
                    gate_id
                ),
            )?;
            report.mass_delete_gates_created.push(gate_id);
        }

        // 6. Execute approved actions safely
        let mut known_folders = folder_id_by_rel;
        // Prefer short downloads inside each independent run only. Never cross
        // a move, upload, conflict resolution or deletion barrier.
        let mut actions = plan.actions;
        for run in actions.chunk_by_mut(|a, b| download_id(a).is_some() && download_id(b).is_some())
        {
            if run.len() > 1 {
                run.sort_by_key(|action| {
                    download_id(action)
                        .and_then(|id| remote_by_id_map.get(id))
                        .is_none_or(|node| node.size_bytes > 1024 * 1024)
                });
            }
        }
        let mut actions = actions.into_iter().peekable();
        while let Some(action) = actions.next() {
            match action {
                SyncAction::AdoptSynced {
                    file_id,
                    relative_path,
                    sha256,
                    head_revision_id,
                } => {
                    let abs = guard.resolve_contained_path(&relative_path)?;
                    persist_synced_state(
                        ctx,
                        &root.root_id,
                        &file_id,
                        &relative_path,
                        &abs,
                        &sha256,
                        head_revision_id,
                        remote_by_id_map.get(&file_id).copied(),
                    )?;
                }
                SyncAction::UploadCreate { relative_path } => {
                    let abs = guard.resolve_contained_path(&relative_path)?;
                    let _ = guard.open_file_nofollow(&relative_path)?;
                    let parent_id = ensure_remote_parent_folder(
                        &ctx.drive,
                        &remote_root,
                        relative_path.parent(),
                        &mut known_folders,
                    )
                    .await?;
                    let digest = hash_file_streaming(&abs).map_err(|e| SyncError::io(&abs, e))?;
                    let meta = fs::symlink_metadata(&abs).map_err(|e| SyncError::io(&abs, e))?;
                    let remote_name = relative_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("upload.bin")
                        .to_owned();

                    let job = TransferJobRecord {
                        job_id: JobId::new(),
                        direction: TransferDirection::Upload,
                        file_id: String::new(),
                        local_path: abs.to_string_lossy().into_owned(),
                        total_bytes: meta.len(),
                        transferred_bytes: 0,
                        chunk_size: self.chunk_size,
                        resumable_session_uri: None,
                        expected_sha256: Some(digest.sha256_hex.clone()),
                        expected_md5: Some(digest.md5_hex.clone()),
                        remote_parent_id: Some(parent_id.clone()),
                        remote_name: Some(remote_name),
                        mime_type: Some("application/octet-stream".to_owned()),
                        is_workspace_doc: false,
                        acknowledge_abuse: false,
                        priority: TransferPriority::MirrorSync,
                        state: TransferJobState::Queued,
                        attempt_count: 0,
                        next_retry_at: None,
                        last_error: None,
                        created_at: unix_now_secs(),
                        updated_at: unix_now_secs(),
                    };
                    let Some(job) = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?
                        .claim_sync_upload(job)?
                    else {
                        continue;
                    };
                    if let Some(uploaded) = engine.execute_job(ctx, job).await? {
                        persist_synced_state_from_drive_file(
                            ctx,
                            &root.root_id,
                            &uploaded.id,
                            &relative_path,
                            &abs,
                            scanned_times.get(&relative_path).copied(),
                            &digest.sha256_hex,
                            uploaded.head_revision_id.clone(),
                            Some(parent_id),
                            uploaded.name.clone(),
                        )?;
                        report.uploaded += 1;
                    }
                }
                SyncAction::UploadUpdate {
                    file_id,
                    relative_path,
                    base_head_rev,
                    local_sha256,
                } => {
                    let parent_id = ensure_remote_parent_folder(
                        &ctx.drive,
                        &remote_root,
                        relative_path.parent(),
                        &mut known_folders,
                    )
                    .await?;
                    let outcome = upload_with_two_stage_conflict_defense(
                        engine,
                        ctx,
                        &guard,
                        &root.root_id,
                        &file_id,
                        &relative_path,
                        base_head_rev.as_deref(),
                        &local_sha256,
                        &parent_id,
                        self.chunk_size,
                    )
                    .await?;
                    let abs = guard.resolve_contained_path(&relative_path)?;
                    match outcome {
                        TwoStageUploadOutcome::CleanCommit { file } => {
                            persist_synced_state_from_drive_file(
                                ctx,
                                &root.root_id,
                                &file.id,
                                &relative_path,
                                &abs,
                                scanned_times.get(&relative_path).copied(),
                                &local_sha256,
                                file.head_revision_id,
                                Some(parent_id),
                                file.name,
                            )?;
                            report.uploaded += 1;
                        }
                        TwoStageUploadOutcome::PreFlightConflict {
                            remote_head_rev, ..
                        } => {
                            let new_digest =
                                hash_file_streaming(&abs).map_err(|e| SyncError::io(&abs, e))?;
                            persist_synced_state_from_drive_file(
                                ctx,
                                &root.root_id,
                                &file_id,
                                &relative_path,
                                &abs,
                                scanned_times.get(&relative_path).copied(),
                                &new_digest.sha256_hex,
                                Some(remote_head_rev),
                                Some(parent_id),
                                relative_path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("file")
                                    .to_owned(),
                            )?;
                            report.conflicts_recorded += 1;
                        }
                        TwoStageUploadOutcome::PostUploadToctouConflict {
                            uploaded_file,
                            conflict_ids,
                            ..
                        } => {
                            persist_synced_state_from_drive_file(
                                ctx,
                                &root.root_id,
                                &uploaded_file.id,
                                &relative_path,
                                &abs,
                                scanned_times.get(&relative_path).copied(),
                                &local_sha256,
                                uploaded_file.head_revision_id,
                                Some(parent_id),
                                uploaded_file.name,
                            )?;
                            report.uploaded += 1;
                            report.conflicts_recorded += conflict_ids.len();
                        }
                        TwoStageUploadOutcome::AmbiguousUploadPreservedAsCopy { .. } => {
                            report.conflicts_recorded += 1;
                        }
                    }
                }
                first @ (SyncAction::DownloadCreate { .. } | SyncAction::DownloadUpdate { .. }) => {
                    // Only consecutive downloads can overlap. Drain all started work before
                    // any move, conflict, deletion or error leaves this reconciliation pass.
                    let mut pending = FuturesUnordered::new();
                    let mut first_error = None;
                    let mut next = Some(first);
                    let mut busy = HashSet::new();
                    let mut limit = engine.download_slots(ctx, 0).min(3);
                    loop {
                        while first_error.is_none() && pending.len() < limit {
                            let Some(action) = next.take().or_else(|| {
                                actions.next_if(|a| {
                                    matches!(
                                        a,
                                        SyncAction::DownloadCreate { .. }
                                            | SyncAction::DownloadUpdate { .. }
                                    )
                                })
                            }) else {
                                break;
                            };
                            let (SyncAction::DownloadCreate {
                                file_id,
                                relative_path,
                                expected_sha256,
                            }
                            | SyncAction::DownloadUpdate {
                                file_id,
                                relative_path,
                                expected_sha256,
                            }) = action
                            else {
                                unreachable!()
                            };
                            if !busy.insert(relative_path.clone()) {
                                first_error = Some(SyncError::InvalidConfig(
                                    "duplicate download destination".into(),
                                ));
                                break;
                            }
                            let remote = remote_by_id_map.get(&file_id).copied();
                            let scanned = scanned_times.get(&relative_path).copied();
                            let guard = &guard;
                            pending.push(async move {
                                let result = download_mirror_file(
                                    engine,
                                    ctx,
                                    guard,
                                    &root.root_id,
                                    &file_id,
                                    &relative_path,
                                    scanned,
                                    expected_sha256,
                                    remote,
                                )
                                .await;
                                (relative_path, result)
                            });
                        }
                        let Some((path, result)) = pending.next().await else {
                            break;
                        };
                        busy.remove(&path);
                        match result {
                            Ok(_) => {
                                report.downloaded += 1;
                                limit = (limit + 1)
                                    .min(pending.len() + engine.download_slots(ctx, pending.len()))
                                    .min(8);
                            }
                            // A recovered or paused writer owns this destination. The next
                            // automatic pass will adopt its verified result.
                            Err(SyncError::Transfer(
                                clonedrive_transfer_engine::TransferError::DownloadPending,
                            )) => {}
                            Err(e) => {
                                first_error.get_or_insert(e);
                            }
                        }
                    }
                    if let Some(e) = first_error {
                        return Err(e);
                    }
                }
                SyncAction::RemoteMoveOrRename {
                    file_id,
                    old_relative_path: _,
                    new_relative_path,
                    new_name,
                } => {
                    let new_parent_id = ensure_remote_parent_folder(
                        &ctx.drive,
                        &remote_root,
                        new_relative_path.parent(),
                        &mut known_folders,
                    )
                    .await?;
                    let old_parent_id = remote_by_id_map
                        .get(&file_id)
                        .and_then(|r| r.parent_id.as_ref().map(|p| p.as_str().to_owned()));
                    let mut req = UpdateFileRequest {
                        name: Some(new_name.clone()),
                        ..UpdateFileRequest::default()
                    };
                    if old_parent_id.as_deref() != Some(new_parent_id.as_str()) {
                        req.add_parents = vec![new_parent_id.clone()];
                        if let Some(old_p) = old_parent_id {
                            req.remove_parents = vec![old_p];
                        }
                    }
                    let updated = ctx.drive.files_update(&file_id, &req).await?;
                    let abs = guard.resolve_contained_path(&new_relative_path)?;
                    let sha = hash_file_streaming(&abs)
                        .map_err(|e| SyncError::io(&abs, e))?
                        .sha256_hex;
                    persist_synced_state_from_drive_file(
                        ctx,
                        &root.root_id,
                        &file_id,
                        &new_relative_path,
                        &abs,
                        scanned_times.get(&new_relative_path).copied(),
                        &sha,
                        updated.head_revision_id,
                        Some(new_parent_id),
                        updated.name,
                    )?;
                    report.moved_or_renamed += 1;
                }
                SyncAction::LocalMoveOrRename {
                    file_id,
                    old_relative_path,
                    new_relative_path,
                } => {
                    let old_abs = guard.resolve_contained_path(&old_relative_path)?;
                    let new_abs = guard.resolve_contained_path(&new_relative_path)?;
                    if let Some(parent) = new_abs.parent() {
                        fs::create_dir_all(parent).map_err(|e| SyncError::io(parent, e))?;
                    }
                    fs::rename(&old_abs, &new_abs).map_err(|e| SyncError::io(&new_abs, e))?;
                    let sha = hash_file_streaming(&new_abs)
                        .map_err(|e| SyncError::io(&new_abs, e))?
                        .sha256_hex;
                    let rem_rec = remote_by_id_map.get(&file_id).copied();
                    persist_synced_state(
                        ctx,
                        &root.root_id,
                        &file_id,
                        &new_relative_path,
                        &new_abs,
                        &sha,
                        rem_rec.and_then(|r| r.head_revision_id.clone()),
                        rem_rec,
                    )?;
                    report.moved_or_renamed += 1;
                }
                SyncAction::TrashRemote {
                    file_id,
                    relative_path,
                } => {
                    // A save may recreate a file between the scan and this action.
                    let abs = guard.resolve_contained_path(&relative_path)?;
                    if abs.try_exists().map_err(|e| SyncError::io(&abs, e))? {
                        continue;
                    }
                    // Always move to Trash (`trashed=true`), NEVER permanent `files.delete` (`AGENTS.md` §3.10)
                    let _ = ctx.drive.trash_file(&file_id).await?;
                    let mut db = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                    let _ = db.delete_sync_state(&node_key(&root.root_id, &file_id))?;
                    db.append_sync_audit(
                        &root.root_id,
                        "remote_trashed",
                        Some(&file_id),
                        Some(&relative_path.to_string_lossy()),
                        "Propagated local deletion to Google Drive Trash (trashed=true)",
                    )?;
                    report.trashed_remote += 1;
                }
                SyncAction::DeleteLocal {
                    file_id,
                    relative_path,
                } => {
                    if !remove_unchanged_copy(&guard, &relative_path, &file_id, &base_by_path)? {
                        continue;
                    }
                    let mut db = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                    let _ = db.delete_sync_state(&node_key(&root.root_id, &file_id))?;
                    db.append_sync_audit(
                        &root.root_id,
                        "local_deleted",
                        Some(&file_id),
                        Some(&relative_path.to_string_lossy()),
                        "Removed unmodified local file after remote trash/removal",
                    )?;
                    report.deleted_local += 1;
                }
                SyncAction::DeselectLocalOnly {
                    file_id,
                    relative_path,
                } => {
                    // Selective sync deselection: remove local file ONLY; NEVER touch cloud (`SYNC-02`)
                    if !remove_unchanged_copy(&guard, &relative_path, &file_id, &base_by_path)? {
                        continue;
                    }
                    let mut db = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                    let _ = db.delete_sync_state(&node_key(&root.root_id, &file_id))?;
                    db.append_sync_audit(
                        &root.root_id,
                        "selective_deselected_local",
                        Some(&file_id),
                        Some(&relative_path.to_string_lossy()),
                        "Removed local copy of deselected subtree; cloud file preserved intact",
                    )?;
                    report.deselected_local_only += 1;
                }
                SyncAction::ConflictPreserveBoth {
                    file_id,
                    relative_path,
                    local_sha256,
                    remote_sha256,
                    conflict_copy_rel,
                } => {
                    let abs = guard.resolve_contained_path(&relative_path)?;
                    let copy_abs = guard.resolve_contained_path(&conflict_copy_rel)?;
                    if let Some(parent) = copy_abs.parent() {
                        fs::create_dir_all(parent).map_err(|e| SyncError::io(parent, e))?;
                    }
                    fs::copy(&abs, &copy_abs).map_err(|e| SyncError::io(&copy_abs, e))?;

                    let rem_rec = remote_by_id_map.get(&file_id).copied();
                    let actual_remote_sha = download_mirror_file(
                        engine,
                        ctx,
                        &guard,
                        &root.root_id,
                        &file_id,
                        &relative_path,
                        scanned_times.get(&relative_path).copied(),
                        remote_sha256,
                        rem_rec,
                    )
                    .await?;
                    {
                        let mut db = ctx.state_db.lock().map_err(|_| {
                            SyncError::InvalidConfig("state DB lock poisoned".into())
                        })?;
                        let _ = record_divergence_conflict(
                            &mut db,
                            &root.root_id,
                            &file_id,
                            &abs,
                            &copy_abs,
                            "Both local and remote versions changed concurrently; preserved local edit in conflict copy",
                            Some(actual_remote_sha),
                            Some(local_sha256),
                        )?;
                    }
                    report.conflicts_recorded += 1;
                }
                SyncAction::ConflictLocalModifiedRemoteDeleted {
                    file_id,
                    relative_path,
                    local_sha256,
                } => {
                    // NEVER discard unsynced local edits! Re-upload as a new file & record conflict.
                    let abs = guard.resolve_contained_path(&relative_path)?;
                    let parent_id = ensure_remote_parent_folder(
                        &ctx.drive,
                        &remote_root,
                        relative_path.parent(),
                        &mut known_folders,
                    )
                    .await?;
                    let meta = fs::symlink_metadata(&abs).map_err(|e| SyncError::io(&abs, e))?;
                    let remote_name = relative_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("recovered.bin")
                        .to_owned();
                    let job = TransferJobRecord {
                        job_id: JobId::new(),
                        direction: TransferDirection::Upload,
                        file_id: String::new(),
                        local_path: abs.to_string_lossy().into_owned(),
                        total_bytes: meta.len(),
                        transferred_bytes: 0,
                        chunk_size: self.chunk_size,
                        resumable_session_uri: None,
                        expected_sha256: Some(local_sha256.clone()),
                        expected_md5: None,
                        remote_parent_id: Some(parent_id.clone()),
                        remote_name: Some(remote_name),
                        mime_type: Some("application/octet-stream".to_owned()),
                        is_workspace_doc: false,
                        acknowledge_abuse: false,
                        priority: TransferPriority::MirrorSync,
                        state: TransferJobState::Queued,
                        attempt_count: 0,
                        next_retry_at: None,
                        last_error: None,
                        created_at: unix_now_secs(),
                        updated_at: unix_now_secs(),
                    };
                    let Some(job) = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?
                        .claim_sync_upload(job)?
                    else {
                        continue;
                    };
                    if let Some(recreated) = engine.execute_job(ctx, job).await? {
                        {
                            let mut db = ctx.state_db.lock().map_err(|_| {
                                SyncError::InvalidConfig("state DB lock poisoned".into())
                            })?;
                            let _ = db.delete_sync_state(&node_key(&root.root_id, &file_id))?;
                            let _ = record_divergence_conflict(
                                &mut db,
                                &root.root_id,
                                &recreated.id,
                                &abs,
                                &abs,
                                &format!(
                                    "Remote file {file_id} was deleted while local edits existed; preserved local file and re-uploaded as {}",
                                    recreated.id
                                ),
                                Some(local_sha256.clone()),
                                Some(local_sha256.clone()),
                            )?;
                        }
                        persist_synced_state_from_drive_file(
                            ctx,
                            &root.root_id,
                            &recreated.id,
                            &relative_path,
                            &abs,
                            scanned_times.get(&relative_path).copied(),
                            &local_sha256,
                            recreated.head_revision_id,
                            Some(parent_id),
                            recreated.name,
                        )?;
                        report.uploaded += 1;
                        report.conflicts_recorded += 1;
                    }
                }
            }
        }

        Ok(report)
    }
}

// Recheck content before removing a copy, even when scan metadata hit the hash cache.
fn remove_unchanged_copy(
    guard: &SyncPathGuard,
    path: &Path,
    file_id: &str,
    base: &HashMap<PathBuf, &SyncStateRecord>,
) -> Result<bool, SyncError> {
    use std::io::Read as _;
    let abs = guard.resolve_contained_path(path)?;
    if !abs.try_exists().map_err(|e| SyncError::io(&abs, e))? {
        return Ok(true);
    }
    let expected = base
        .get(path)
        .filter(|row| row.file_id == file_id)
        .and_then(|row| row.base_local_sha256.as_deref());
    let Some(expected) = expected else {
        return Ok(false);
    };
    let mut file = guard.open_file_nofollow(path)?;
    let mut digest = clonedrive_transfer_engine::StreamingDualHasher::new();
    let mut buf = vec![0_u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|e| SyncError::io(path, e))?;
        if n == 0 {
            if digest.finalize().sha256_hex != expected {
                return Ok(false);
            }
            let current = fs::symlink_metadata(&abs).map_err(|e| SyncError::io(&abs, e))?;
            let checked = file.metadata().map_err(|e| SyncError::io(&abs, e))?;
            if current.ino() != checked.ino() || current.dev() != checked.dev() {
                return Ok(false);
            }
            fs::remove_file(&abs).map_err(|e| SyncError::io(&abs, e))?;
            return Ok(true);
        }
        digest.update(&buf[..n]);
    }
}

// Legacy second-resolution rows miss the cache once and are safely rehashed.
fn timestamp_nanos(seconds: i64, nanos: i64) -> i64 {
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}

fn download_id(action: &SyncAction) -> Option<&str> {
    match action {
        SyncAction::DownloadCreate { file_id, .. } | SyncAction::DownloadUpdate { file_id, .. } => {
            Some(file_id)
        }
        _ => None,
    }
}

async fn resolve_md5_snapshots(
    ctx: &AccountTransferContext,
    guard: &SyncPathGuard,
    snapshots: &mut [RemoteSnapshotNode],
    remote: &HashMap<String, &RemoteNodeRecord>,
    base: &[SyncStateRecord],
) -> Result<(), SyncError> {
    if !snapshots.iter().any(|s| s.sha256.is_empty()) {
        return Ok(());
    }
    let by_id: HashMap<_, _> = base.iter().map(|b| (b.file_id.as_str(), b)).collect();
    for snapshot in snapshots.iter_mut().filter(|s| s.sha256.is_empty()) {
        let Some(&b) = by_id.get(snapshot.file_id.as_str()) else {
            continue;
        };
        let node = remote[&snapshot.file_id];
        let (Some(md5), Some(sha), Some(revision)) = (
            node.md5_checksum.as_deref(),
            b.base_local_sha256.as_deref(),
            node.head_revision_id.as_deref(),
        ) else {
            continue;
        };
        if revision.is_empty()
            || b.base_remote_head_rev.as_deref() != Some(revision)
            || b.base_local_size != Some(node.size_bytes)
            || b.status != SyncNodeStatus::Synced
            || sha.len() != 64
            || md5.len() != 32
            || !md5.bytes().all(|c| c.is_ascii_hexdigit())
        {
            continue;
        }
        let marker = format!("md5:{}", md5.to_ascii_lowercase());
        if b.base_remote_checksum.as_deref() == Some(sha) {
            // Older profiles recorded only SHA-256. Upgrade once, without fetching media.
            let guard = guard.clone();
            let path = PathBuf::from(&b.relative_path);
            let digest = tokio::task::spawn_blocking(move || {
                let file = guard.open_file_nofollow(&path).ok()?;
                let mut h = clonedrive_transfer_engine::StreamingDualHasher::new();
                h.update_from_reader(file).ok()?;
                Some(h.finalize())
            })
            .await
            .map_err(|_| SyncError::InvalidConfig("checksum worker stopped".into()))?;
            if !digest.is_some_and(|d| {
                d.sha256_hex == sha
                    && d.md5_hex.eq_ignore_ascii_case(md5)
                    && d.bytes_hashed == node.size_bytes
            }) {
                continue;
            }
            let mut upgraded = b.clone();
            upgraded.base_remote_checksum = Some(marker);
            ctx.state_db
                .lock()
                .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?
                .upsert_sync_state(&upgraded)?;
        } else if b.base_remote_checksum.as_deref() != Some(&marker) {
            continue;
        }
        sha.clone_into(&mut snapshot.sha256);
    }
    Ok(())
}

// Hash the already guarded descriptor, never reopen an untrusted filename.
fn hash_scanned_file(
    guard: &SyncPathGuard,
    entry: &crate::ScannedEntry,
) -> Result<String, SyncError> {
    use std::fmt::Write as _;
    use std::io::Read;
    let path = &entry.relative_path;
    let mut file = guard.open_file_nofollow(path)?;
    let before = file.metadata().map_err(|e| SyncError::io(path, e))?;
    let mut sha = Sha256::new();
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| SyncError::io(path, e))?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    let current = fs::symlink_metadata(guard.resolve_contained_path(path)?)
        .map_err(|e| SyncError::io(path, e))?;
    if [before, current].iter().any(|m| {
        m.dev() != entry.dev
            || m.ino() != entry.inode
            || m.len() != entry.size_bytes
            || m.mtime() != entry.mtime_secs
            || m.mtime_nsec() != entry.mtime_nsec
    }) {
        return Err(SyncError::InvalidConfig(
            "local file changed during scan".into(),
        ));
    }
    let mut hex = String::with_capacity(64);
    for byte in sha.finalize() {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

#[allow(clippy::too_many_arguments)]
async fn download_mirror_file(
    engine: &TransferEngine,
    ctx: &AccountTransferContext,
    guard: &SyncPathGuard,
    root_id: &str,
    file_id: &str,
    relative: &Path,
    scanned: Option<i64>,
    sha256: String,
    remote: Option<&RemoteNodeRecord>,
) -> Result<String, SyncError> {
    let abs = guard.resolve_contained_path(relative)?;
    let current = match fs::symlink_metadata(&abs) {
        Ok(m) => Some(timestamp_nanos(m.mtime(), m.mtime_nsec())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(SyncError::io(&abs, e)),
    };
    if current != scanned {
        return Err(SyncError::InvalidConfig(
            "local file changed since scan".into(),
        ));
    }
    let job = clonedrive_transfer_engine::new_download_job(
        file_id,
        abs.to_string_lossy(),
        remote.map_or(0, |r| r.size_bytes),
        (!sha256.is_empty()).then_some(sha256),
        remote.and_then(|r| r.md5_checksum.clone()),
        remote.map(|r| r.name.clone()),
        None,
        false,
        false,
        TransferPriority::MirrorSync,
    );
    let digest = engine.download_now(ctx, job).await?;
    persist_synced_state(
        ctx,
        root_id,
        file_id,
        relative,
        &abs,
        &digest.sha256_hex,
        remote.and_then(|r| r.head_revision_id.clone()),
        remote,
    )?;
    Ok(digest.sha256_hex)
}

fn node_key(root_id: &str, file_id: &str) -> String {
    format!("{root_id}:{file_id}")
}

#[allow(clippy::too_many_arguments)]
fn persist_synced_state(
    ctx: &AccountTransferContext,
    root_id: &str,
    file_id: &str,
    relative_path: &Path,
    abs_path: &Path,
    sha256: &str,
    head_revision_id: Option<String>,
    remote: Option<&RemoteNodeRecord>,
) -> Result<(), SyncError> {
    let meta = fs::symlink_metadata(abs_path).map_err(|e| SyncError::io(abs_path, e))?;
    let mut db = ctx
        .state_db
        .lock()
        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
    db.upsert_sync_state(&SyncStateRecord {
        node_key: node_key(root_id, file_id),
        root_id: root_id.to_owned(),
        file_id: file_id.to_owned(),
        relative_path: relative_path.to_string_lossy().into_owned(),
        local_inode: Some(meta.ino()),
        local_dev: Some(meta.dev()),
        base_local_mtime: Some(timestamp_nanos(meta.mtime(), meta.mtime_nsec())),
        base_local_size: Some(meta.len()),
        base_local_sha256: Some(sha256.to_owned()),
        base_remote_head_rev: head_revision_id,
        base_remote_checksum: remote
            .filter(|r| r.sha256_checksum.as_deref().is_none_or(str::is_empty))
            .and_then(|r| r.md5_checksum.as_deref())
            .map(|md5| format!("md5:{}", md5.to_ascii_lowercase()))
            .or_else(|| Some(sha256.to_owned())),
        base_remote_name: remote.map(|r| r.name.clone()),
        base_remote_parent_id: remote
            .and_then(|r| r.parent_id.as_ref().map(|p| p.as_str().to_owned())),
        disambiguated_name: relative_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned),
        status: SyncNodeStatus::Synced,
    })?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn persist_synced_state_from_drive_file(
    ctx: &AccountTransferContext,
    root_id: &str,
    file_id: &str,
    relative_path: &Path,
    abs_path: &Path,
    scanned_mtime: Option<i64>,
    sha256: &str,
    head_revision_id: Option<String>,
    parent_id: Option<String>,
    remote_name: String,
) -> Result<(), SyncError> {
    let meta = fs::symlink_metadata(abs_path).map_err(|e| SyncError::io(abs_path, e))?;
    let mut db = ctx
        .state_db
        .lock()
        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
    db.upsert_sync_state(&SyncStateRecord {
        node_key: node_key(root_id, file_id),
        root_id: root_id.to_owned(),
        file_id: file_id.to_owned(),
        relative_path: relative_path.to_string_lossy().into_owned(),
        local_inode: Some(meta.ino()),
        local_dev: Some(meta.dev()),
        // An edit during upload must invalidate the cached digest on the next scan.
        base_local_mtime: scanned_mtime,
        base_local_size: Some(meta.len()),
        base_local_sha256: Some(sha256.to_owned()),
        base_remote_head_rev: head_revision_id,
        base_remote_checksum: Some(sha256.to_owned()),
        base_remote_name: Some(remote_name),
        base_remote_parent_id: parent_id,
        disambiguated_name: relative_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned),
        status: SyncNodeStatus::Synced,
    })?;
    Ok(())
}

fn build_remote_tree_snapshots<'a>(
    root_folder_id: &str,
    remote_records: &'a [RemoteNodeRecord],
) -> (
    Vec<RemoteSnapshotNode>,
    HashMap<String, &'a RemoteNodeRecord>,
    HashMap<PathBuf, String>,
) {
    let disambiguated = disambiguate_remote_siblings(remote_records);
    let mut children_by_parent: HashMap<&str, Vec<&RemoteNodeRecord>> = HashMap::new();
    let mut by_id: HashMap<String, &'a RemoteNodeRecord> = HashMap::new();

    for rec in remote_records {
        by_id.insert(rec.file_id.as_str().to_owned(), rec);
        if rec.trashed {
            continue;
        }
        let p = rec.parent_id.as_ref().map_or("root", FileId::as_str);
        children_by_parent.entry(p).or_default().push(rec);
    }

    let mut snapshots = Vec::new();
    let mut folder_id_by_rel = HashMap::new();
    folder_id_by_rel.insert(PathBuf::new(), root_folder_id.to_owned());

    // Iterative BFS preventing cycle recursion (`T-D02`) and deep stack overflow (`TS-03`)
    let mut queue: Vec<(String, PathBuf)> = vec![(root_folder_id.to_owned(), PathBuf::new())];
    let mut visited_folders: HashSet<String> = HashSet::new();
    visited_folders.insert(root_folder_id.to_owned());

    while let Some((folder_id, rel_prefix)) = queue.pop() {
        let Some(children) = children_by_parent.get(folder_id.as_str()) else {
            continue;
        };
        for child in children {
            let cid = child.file_id.as_str();
            let seg = disambiguated.get(cid).cloned().unwrap_or_else(|| {
                SyncPathGuard::sanitize_remote_name_deterministic(&child.name, &child.file_id)
            });
            let child_rel = rel_prefix.join(&seg);

            if child.mime_type == GOOGLE_FOLDER_MIME {
                if visited_folders.insert(cid.to_owned()) {
                    folder_id_by_rel.insert(child_rel.clone(), cid.to_owned());
                    queue.push((cid.to_owned(), child_rel));
                }
                continue;
            }
            // Skip Google Workspace native docs without binary content checksums in pure binary mirror
            if child.mime_type.starts_with("application/vnd.google-apps.") {
                continue;
            }
            snapshots.push(RemoteSnapshotNode {
                file_id: cid.to_owned(),
                relative_path: child_rel,
                sha256: child.sha256_checksum.clone().unwrap_or_default(),
                head_revision_id: child.head_revision_id.clone(),
                parent_id: child.parent_id.as_ref().map(|p| p.as_str().to_owned()),
                remote_name: child.name.clone(),
                trashed: child.trashed,
            });
        }
    }

    (snapshots, by_id, folder_id_by_rel)
}

async fn ensure_remote_parent_folder(
    drive: &DriveClient,
    root_folder_id: &str,
    rel_parent: Option<&Path>,
    known_folders: &mut HashMap<PathBuf, String>,
) -> Result<String, SyncError> {
    let Some(rel) = rel_parent.filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(root_folder_id.to_owned());
    };
    if let Some(existing) = known_folders.get(rel) {
        return Ok(existing.clone());
    }

    let mut cur_rel = PathBuf::new();
    let mut cur_parent_id = root_folder_id.to_owned();
    for comp in rel.components() {
        if let std::path::Component::Normal(seg) = comp {
            cur_rel.push(seg);
            if let Some(existing) = known_folders.get(&cur_rel) {
                cur_parent_id.clone_from(existing);
            } else {
                let name = seg.to_string_lossy();
                let created = drive
                    .create_folder(name.into_owned(), Some(cur_parent_id.clone()))
                    .await?;
                cur_parent_id.clone_from(&created.id);
                known_folders.insert(cur_rel.clone(), created.id);
            }
        }
    }
    Ok(cur_parent_id)
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
