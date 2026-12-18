#![forbid(unsafe_code)]

//! Core domain types, XDG path resolution, configuration, i18n, sanitization, and redacted logging
//! for `clonedrive`.

pub mod autostart;
pub mod config;
pub mod error;
pub mod i18n;
pub mod ids;
pub mod logging;
pub mod sanitize;
pub mod xdg;

pub use autostart::{
    AutostartBackend, AutostartManager, AutostartStatus, SYSTEMD_USER_UNIT, XDG_AUTOSTART_FILENAME,
};
pub use config::{
    AppConfig, CacheConfig, DesktopConfig, FuseConfig, LoggingConfig, SyncConfig, ThemePreference,
    TransferConfig,
};
pub use error::CoreError;
pub use i18n::{Language, TextKey, t};
pub use ids::{AccountId, DriveId, FileId, JobId, SyncRootId};
pub use logging::{LogGuard, init_logging, redact_secrets};
pub use sanitize::{disambiguate_filename, sanitize_remote_filename, validate_drive_web_url};
pub use xdg::{AccountPaths, AppPaths, ensure_secure_dir};

/// Crate version matching the workspace manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn workspace_version_is_non_empty() {
        assert_ne!(VERSION, "");
    }
}
