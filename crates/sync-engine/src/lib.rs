#![forbid(unsafe_code)]

//! ID-anchored 3-way bidirectional sync engine, `inotify` watcher, `.clonedriveignore` filter,
//! path/symlink containment guard, Changes API polling, and conflict preservation (Stage 05).

pub mod changes;
pub mod conflict;
pub mod error;
pub mod filter;
pub mod path_guard;
pub mod reconciler;
pub mod watcher;

pub use changes::{
    AdaptivePollScheduler, DEFAULT_ACTIVE_POLL_INTERVAL, DEFAULT_FULL_RECONCILE_INTERVAL,
    DEFAULT_IDLE_POLL_INTERVAL, DriveChangesPoller, DrivePollOutcome, PollSchedulerConfig,
    PollTrigger, RemoteChangeDelta, RemoteDeltaKind, WEBHOOK_LIMITATION_NOTE, drive_file_to_record,
};
pub use conflict::{
    TwoStageUploadOutcome, build_conflict_copy_rel_path, find_intervening_revisions,
    record_divergence_conflict, upload_with_two_stage_conflict_defense,
};
pub use error::SyncError;
pub use filter::{DEFAULT_EXCLUDE_PATTERNS, ExcludeFilter};
pub use path_guard::{ScanReport, ScannedEntry, SymlinkPolicy, SyncPathGuard};
pub use reconciler::{
    BaseSnapshotNode, LocalSnapshotNode, MassDeletionAlert, MassDeletionPolicy, ReconcileReport,
    RemoteSnapshotNode, SyncAction, SyncPlan, SyncReconciler, disambiguate_remote_siblings,
    is_path_selected, plan_three_way_sync,
};
pub use watcher::{
    DEFAULT_DEBOUNCE_WINDOW, INOTIFY_WATCH_LIMIT_HINT, LocalChangeKind, LocalFsChange,
    LocalSyncWatcher, RescanReason, WatchSignal, classify_debounce_result,
    classify_debounced_events, classify_notify_error, map_notify_error,
};
