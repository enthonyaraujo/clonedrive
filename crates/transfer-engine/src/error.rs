use clonedrive_drive_api::DriveApiError;
use clonedrive_storage::StorageError;
use std::path::PathBuf;
use thiserror::Error;

/// Errors surfaced by the persistent transfer engine (`crates/transfer-engine`).
#[derive(Debug, Error)]
pub enum TransferError {
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),

    #[error("Drive API error: {0}")]
    DriveApi(#[from] DriveApiError),

    #[error("local filesystem is out of space (ENOSPC) at '{path}'")]
    NoSpaceLeft { path: PathBuf },

    #[error(
        "checksum mismatch ({algorithm}) for file '{file_id}': expected {expected}, computed {actual}; quarantined at '{quarantine_path}'"
    )]
    ChecksumMismatch {
        file_id: String,
        algorithm: &'static str,
        expected: String,
        actual: String,
        quarantine_path: PathBuf,
    },

    #[error("a queued, active or paused download already owns this destination")]
    DownloadPending,

    #[error("transfer cancelled by user or shutdown")]
    Cancelled,

    #[error("network offline (NetworkManager); transfer paused cleanly")]
    NetworkOffline,

    #[error("daily Google Drive upload quota (~750 GB/day) reached; upload queue paused")]
    DailyUploadQuotaExceeded,

    #[error("resumable upload session expired (HTTP {status}); restart required")]
    ResumableSessionExpired { status: u16 },

    #[error("explicit user consent required to download malware-flagged file '{file_id}'")]
    AbuseConsentRequired { file_id: String },

    #[error("invalid transfer configuration: {0}")]
    InvalidConfig(String),

    #[error("local I/O error at '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl TransferError {
    /// Returns `true` when the error represents disk exhaustion (`ENOSPC`).
    pub const fn is_no_space(&self) -> bool {
        matches!(self, Self::NoSpaceLeft { .. })
    }
}

/// Checks whether a `std::io::Error` indicates `ENOSPC` (Linux raw OS error `28` or `StorageFull`).
pub fn is_enospc(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::StorageFull || err.raw_os_error() == Some(28)
}
