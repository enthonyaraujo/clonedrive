use std::path::PathBuf;
use thiserror::Error;

/// Errors surfaced by the Stage 05 bidirectional sync engine (`T5.1`–`T5.3`).
#[derive(Debug, Error)]
pub enum SyncError {
    /// Local filesystem I/O error anchored to a path.
    #[error("filesystem I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Untrusted remote filename or relative path failed traversal/safety validation (`T-T01`).
    #[error("rejected unsafe path component '{input}': {reason}")]
    PathTraversal { input: String, reason: String },

    /// Resolved path escaped the canonicalized sync root (`T-T01`, `T-T02`).
    #[error("path '{path}' escapes sync root '{sync_root}'")]
    OutsideSyncRoot { path: PathBuf, sync_root: PathBuf },

    /// A symlink was encountered where real files/directories are required (`T-T02`, `O_NOFOLLOW`).
    #[error("symlink rejected under sync root (O_NOFOLLOW policy): {path}")]
    SymlinkRejected { path: PathBuf },

    /// An exclusion glob or `.clonedriveignore` rule failed to compile (`SYNC-06`).
    #[error("invalid exclude pattern '{pattern}': {reason}")]
    InvalidFilterPattern { pattern: String, reason: String },

    /// Linux `inotify` watch table exhausted (`ENOSPC`, `SYNC-05`).
    #[error("inotify watch limit exceeded ({detail}); actionable fix: {hint}")]
    WatchLimitExceeded { detail: String, hint: String },

    /// Linux `inotify` kernel event queue overflowed (`IN_Q_OVERFLOW`, `SYNC-05`).
    #[error("inotify event queue overflowed; full safety reconciliation scan required")]
    WatchQueueOverflow,

    /// Generic watcher initialization or runtime error.
    #[error("filesystem watcher error: {0}")]
    Watcher(String),

    /// SQLite storage error.
    #[error("storage error: {0}")]
    Storage(#[from] clonedrive_storage::StorageError),

    /// Google Drive API error.
    #[error("drive API error: {0}")]
    DriveApi(#[from] clonedrive_drive_api::DriveApiError),

    /// Transfer engine error.
    #[error("transfer engine error: {0}")]
    Transfer(#[from] clonedrive_transfer_engine::TransferError),

    /// Mass-deletion circuit breaker halted propagation pending explicit user confirmation (`T-D01`, `SYNC-09`).
    #[error(
        "mass-deletion circuit breaker triggered ({delete_count} deletions / {total_tracked} tracked); explicit user confirmation required"
    )]
    MassDeletionBlocked {
        delete_count: usize,
        total_tracked: usize,
    },

    /// Configuration or argument validation failure.
    #[error("invalid sync configuration: {0}")]
    InvalidConfig(String),
}

impl SyncError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
