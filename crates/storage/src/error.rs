use clonedrive_core::CoreError;
use std::path::PathBuf;
use thiserror::Error;

/// Typed errors surfaced by the SQLite WAL & storage journal subsystem.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Core path or permission error.
    #[error(transparent)]
    Core(#[from] CoreError),

    /// SQLite database operation failure.
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Required WAL mode could not be enabled on the database.
    #[error("failed to enable SQLite WAL journal mode (observed '{observed}')")]
    WalModeUnavailable {
        /// Journal mode string returned by SQLite.
        observed: String,
    },

    /// Database schema version is newer than this binary understands.
    #[error("database schema version {found} is newer than supported version {supported}")]
    UnsupportedSchemaVersion {
        /// Version present in SQLite.
        found: u32,
        /// Highest version supported by this binary.
        supported: u32,
    },

    /// Invalid state value persisted in `storage_journal`.
    #[error("invalid storage journal value for {field}: '{value}'")]
    InvalidJournalValue {
        /// Column name.
        field: &'static str,
        /// Unexpected value.
        value: String,
    },

    /// Checksum verification failed during 4-phase staging or integrity validation (`T-T04`, `T-T05`).
    #[error("checksum mismatch for '{file_id}': expected {expected}, got {actual}")]
    ChecksumMismatch {
        file_id: String,
        expected: String,
        actual: String,
    },

    /// Free disk space fell below the configured `min_free_space_bytes` guard (`TS-09`, `T-D04`).
    #[error(
        "insufficient free disk space ({available_bytes} bytes available, {required_bytes} bytes required including reserve)"
    )]
    InsufficientDiskSpace {
        available_bytes: u64,
        required_bytes: u64,
    },

    /// Filesystem I/O error during storage recovery or staging cleanup.
    #[error("storage I/O error at {path}: {source}")]
    Io {
        /// Path involved in the failure.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
}
