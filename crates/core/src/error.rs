use std::path::PathBuf;
use thiserror::Error;

/// Typed errors emitted by `clonedrive-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    /// An identifier failed domain validation.
    #[error("invalid {kind} identifier: {reason}")]
    InvalidId {
        /// Domain kind (e.g. `AccountId`, `FileId`, `DriveId`).
        kind: &'static str,
        /// Validation failure reason.
        reason: String,
    },

    /// A remote filename violated path safety rules.
    #[error("unsafe remote filename: {reason}")]
    InvalidFileName {
        /// Why the filename was rejected.
        reason: String,
    },

    /// A URL failed HTTPS / Google Drive allowlist validation.
    #[error("disallowed external URL: {reason}")]
    InvalidUrl {
        /// Validation failure reason.
        reason: String,
    },

    /// XDG base directories could not be resolved from the host environment.
    #[error("unable to resolve Linux XDG directories for clonedrive")]
    XdgUnavailable,

    /// A directory or file failed mandatory Unix permission enforcement (`0700` / `0600`).
    #[error("permission invariant failed for {path}: expected {expected:#o}, got {actual:#o}")]
    PermissionViolation {
        /// Path that failed permission verification.
        path: PathBuf,
        /// Expected Unix mode bits.
        expected: u32,
        /// Observed Unix mode bits.
        actual: u32,
    },

    /// Failed to parse `config.toml`.
    #[error("failed to parse configuration file {path}: {source}")]
    ConfigParse {
        /// Configuration file path.
        path: PathBuf,
        /// Underlying TOML parse error.
        #[source]
        source: toml::de::Error,
    },

    /// Failed to serialize `config.toml`.
    #[error("failed to serialize configuration: {0}")]
    ConfigSerialize(#[from] toml::ser::Error),

    /// Filesystem I/O error with associated path context.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path involved in the I/O operation.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
}
