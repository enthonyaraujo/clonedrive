use crate::xdg::{SECURE_FILE_MODE, ensure_secure_dir};
use crate::{CoreError, Language};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use uuid::Uuid;

/// Current `config.toml` schema version.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// User-selected GUI theme mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemePreference {
    /// Follow the desktop environment (XDG Settings Portal / system preference).
    #[default]
    Auto,
    /// High-contrast crisp light theme.
    Light,
    /// Low-glare native dark theme.
    Dark,
}

/// Top-level persistent configuration stored at `~/.config/clonedrive/config.toml`.
///
/// Secrets (OAuth tokens, BYOC `client_secret`) are strictly forbidden in this file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Configuration schema version for forward migrations.
    pub schema_version: u32,
    /// Visual theme preference (`auto`, `light`, `dark`).
    pub theme: ThemePreference,
    /// Interface language (`en`, `pt-BR`).
    pub language: Language,
    /// Transfer concurrency and throttling configuration.
    pub transfers: TransferConfig,
    /// Bounded content cache governance configuration.
    pub cache: CacheConfig,
    /// Bidirectional sync defaults and safety gates.
    pub sync: SyncConfig,
    /// FUSE3 virtual filesystem defaults.
    pub fuse: FuseConfig,
    /// Native Linux desktop integration settings (`LNX-02`, `LNX-04`, `LNX-05`).
    pub desktop: DesktopConfig,
    /// Diagnostic logging defaults.
    pub logging: LoggingConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            theme: ThemePreference::Auto,
            language: Language::En,
            transfers: TransferConfig::default(),
            cache: CacheConfig::default(),
            sync: SyncConfig::default(),
            fuse: FuseConfig::default(),
            desktop: DesktopConfig::default(),
            logging: LoggingConfig::default(),
        }
    }
}

/// Transfer queue limits and transport preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferConfig {
    /// Global maximum concurrent transfers across all accounts.
    pub global_concurrency: u16,
    /// Maximum concurrent transfers per account.
    pub per_account_concurrency: u16,
    /// Resumable upload chunk size in bytes (must be a multiple of 256 KiB; default 8 MiB).
    pub upload_chunk_size_bytes: u64,
    /// Optional upload bandwidth limit in KiB/s (`0` = unlimited).
    pub upload_limit_kib_s: u64,
    /// Optional download bandwidth limit in KiB/s (`0` = unlimited).
    pub download_limit_kib_s: u64,
    /// Optional HTTP/1.1 fallback toggle for Drive uploads if HTTP/2 stalls.
    pub force_http1_uploads: bool,
}

impl Default for TransferConfig {
    fn default() -> Self {
        Self {
            global_concurrency: 4,
            per_account_concurrency: 3,
            upload_chunk_size_bytes: 8 * 1024 * 1024,
            upload_limit_kib_s: 0,
            download_limit_kib_s: 0,
            force_http1_uploads: false,
        }
    }
}

/// Bounded local cache limits (`PERF-09`, `T-D04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    /// Maximum unpinned content cache size in bytes (default 5 GiB).
    pub max_cache_bytes: u64,
    /// Minimum free disk space required before writing/hydrating cache blobs (default 1 GiB).
    pub min_free_space_bytes: u64,
    /// Maximum thumbnail cache size in bytes (default 256 MiB).
    pub max_thumbnail_bytes: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            max_cache_bytes: 5 * 1024 * 1024 * 1024,
            min_free_space_bytes: 1024 * 1024 * 1024,
            max_thumbnail_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Bidirectional sync defaults and mass-deletion circuit breaker thresholds (`T-D01`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    /// Adaptive Changes API poll interval in seconds when active.
    pub poll_interval_secs: u64,
    /// Mass-deletion circuit breaker absolute file count threshold (default 50).
    pub mass_delete_max_files: u32,
    /// Mass-deletion circuit breaker percentage threshold (default 20%).
    pub mass_delete_max_percent: u8,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: 30,
            mass_delete_max_files: 50,
            mass_delete_max_percent: 20,
        }
    }
}

/// FUSE3 virtual drive defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FuseConfig {
    /// Whether to expose "Shared with me" inside virtual mounts.
    pub show_shared_with_me: bool,
    /// Debounce window in seconds before uploading staged FUSE writes (Stage 07b).
    pub writeback_debounce_secs: u64,
}

impl Default for FuseConfig {
    fn default() -> Self {
        Self {
            show_shared_with_me: true,
            writeback_debounce_secs: 4,
        }
    }
}

/// Native Linux desktop lifecycle, notifications, and optional SNI tray preferences (`T8.1`, `T8.2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct DesktopConfig {
    /// Start `clonedrived` automatically on desktop login (`systemd --user` or XDG autostart).
    pub autostart_enabled: bool,
    /// Emit native Freedesktop notifications for critical conflicts, auth errors, ENOSPC, and mass deletes.
    pub notifications_enabled: bool,
    /// Emit optional desktop notifications when large transfer batches complete.
    pub notify_batch_complete: bool,
    /// Register an optional `StatusNotifierItem` (SNI) tray icon when a watcher is present.
    pub tray_enabled: bool,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            autostart_enabled: false,
            notifications_enabled: true,
            notify_batch_complete: false,
            tray_enabled: true,
        }
    }
}

/// Structured logging configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    /// Default tracing level filter (`error`, `warn`, `info`, `debug`, `trace`).
    pub level: String,
    /// Enable structured `systemd-journald` forwarding (with secret guard).
    pub journald: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
            journald: true,
        }
    }
}

impl AppConfig {
    /// Loads `config.toml` from `path`, returning `AppConfig::default()` if the file does not exist.
    pub fn load_or_default(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let raw = fs::read_to_string(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;

        toml::from_str(&raw).map_err(|source| CoreError::ConfigParse {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Atomically persists `config.toml` (`tmp -> fsync -> rename`) with `0600` file permissions.
    pub fn save_atomic(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            ensure_secure_dir(parent)?;
        }

        let serialized = toml::to_string_pretty(self)?;
        let tmp_name = format!(".config.{}.tmp", Uuid::new_v4());
        let tmp_path = path.with_file_name(tmp_name);

        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(SECURE_FILE_MODE)
            .open(&tmp_path)
            .map_err(|source| CoreError::Io {
                path: tmp_path.clone(),
                source,
            })?;

        file.write_all(serialized.as_bytes())
            .map_err(|source| CoreError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        file.sync_all().map_err(|source| CoreError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        drop(file);

        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(SECURE_FILE_MODE)).map_err(
            |source| CoreError::Io {
                path: tmp_path.clone(),
                source,
            },
        )?;

        fs::rename(&tmp_path, path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn config_roundtrips_atomically_with_0600_mode() {
        let temp = TempDir::new().expect("tempdir");
        let cfg_path = temp.path().join("cfg").join("config.toml");

        assert_eq!(
            AppConfig::load_or_default(&cfg_path).expect("default"),
            AppConfig::default()
        );

        let cfg = AppConfig {
            theme: ThemePreference::Dark,
            language: Language::PtBr,
            transfers: TransferConfig {
                global_concurrency: 6,
                ..TransferConfig::default()
            },
            cache: CacheConfig {
                max_cache_bytes: 2 * 1024 * 1024 * 1024,
                ..CacheConfig::default()
            },
            ..AppConfig::default()
        };
        cfg.save_atomic(&cfg_path).expect("save atomic");

        let mode = fs::metadata(&cfg_path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        let loaded = AppConfig::load_or_default(&cfg_path).expect("load saved");
        assert_eq!(loaded, cfg);
    }
}
