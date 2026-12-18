use clonedrive_core::CoreError;
use clonedrive_drive_api::DriveApiError;
use clonedrive_storage::StorageError;
use fuser::Errno;
use std::path::PathBuf;
use thiserror::Error;

/// Typed errors surfaced by the FUSE3 virtual filesystem subsystem (`T7.1`–`T7.4`).
#[derive(Debug, Error)]
pub enum FilesystemError {
    /// Core XDG/path/permission validation error.
    #[error(transparent)]
    Core(#[from] CoreError),

    /// SQLite WAL or cache storage error.
    #[error(transparent)]
    Storage(#[from] StorageError),

    /// Google Drive API error.
    #[error(transparent)]
    DriveApi(#[from] DriveApiError),

    /// Filesystem is mounted read-only (Phase 07a).
    #[error("virtual drive is mounted read-only")]
    ReadOnly,

    /// Requested node or path was not found.
    #[error("file or directory not found: {0}")]
    NotFound(String),

    /// Bounded async request timed out before kernel hang could occur.
    #[error("virtual drive operation timed out after {0:?}")]
    Timeout(std::time::Duration),

    /// Background Tokio bridge channel closed.
    #[error("FUSE async bridge disconnected")]
    BridgeDisconnected,

    /// Invalid or unsafe mountpoint path (e.g. symlink or unmanaged path).
    #[error("invalid mountpoint '{path}': {reason}")]
    InvalidMountpoint { path: PathBuf, reason: String },

    /// Underlying OS I/O error.
    #[error("filesystem I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Mass-deletion circuit breaker halted an `unlink`/`rmdir` batch (`T-D01`, `SYNC-09`).
    #[error(
        "mass deletion circuit breaker tripped ({delete_count} of {total_tracked} files); explicit confirmation required"
    )]
    MassDeletionBlocked {
        delete_count: usize,
        total_tracked: usize,
    },

    /// Generic operational error.
    #[error("{0}")]
    Other(String),
}

impl FilesystemError {
    /// Maps a [`FilesystemError`] to the most accurate POSIX [`Errno`] for kernel FUSE replies.
    pub fn to_errno(&self) -> Errno {
        match self {
            Self::ReadOnly => Errno::EROFS,
            Self::NotFound(_) => Errno::ENOENT,
            Self::Timeout(_) => Errno::ETIMEDOUT,
            Self::InvalidMountpoint { .. } => Errno::EINVAL,
            Self::MassDeletionBlocked { .. } => Errno::EACCES,
            Self::Storage(StorageError::InsufficientDiskSpace { .. }) => Errno::ENOSPC,
            Self::Io { source, .. } => source.raw_os_error().map_or(Errno::EIO, Errno::from_i32),
            Self::BridgeDisconnected
            | Self::Core(_)
            | Self::Storage(_)
            | Self::DriveApi(_)
            | Self::Other(_) => Errno::EIO,
        }
    }
}
