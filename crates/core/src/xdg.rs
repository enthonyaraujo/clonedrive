use crate::{AccountId, CoreError};
use directories::ProjectDirs;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Mandatory owner-only Unix mode for sensitive state, cache, config, and runtime directories.
pub const SECURE_DIR_MODE: u32 = 0o700;

/// Mandatory owner-only Unix mode for configuration and lock files.
pub const SECURE_FILE_MODE: u32 = 0o600;

/// XDG base directories resolved for `clonedrive`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    config: PathBuf,
    state: PathBuf,
    cache: PathBuf,
    runtime: PathBuf,
}

/// Isolated per-account filesystem directories (`0700`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPaths {
    state: PathBuf,
    cache: PathBuf,
    blobs: PathBuf,
    staging: PathBuf,
    thumbnails: PathBuf,
    quarantine: PathBuf,
}

impl AppPaths {
    /// Resolves Linux XDG Base Directory paths for the current user session.
    pub fn resolve() -> Result<Self, CoreError> {
        let project_dirs = ProjectDirs::from("org", "clonedrive", "clonedrive")
            .ok_or(CoreError::XdgUnavailable)?;

        let config = project_dirs.config_dir().to_path_buf();
        let cache = project_dirs.cache_dir().to_path_buf();
        let state = project_dirs.state_dir().map_or_else(
            || project_dirs.data_local_dir().to_path_buf(),
            Path::to_path_buf,
        );
        let runtime = project_dirs
            .runtime_dir()
            .map_or_else(|| state.join("run"), Path::to_path_buf);

        Ok(Self {
            config,
            state,
            cache,
            runtime,
        })
    }

    /// Constructs `AppPaths` from explicit root directories (useful for isolated tests).
    pub fn from_roots(config: PathBuf, state: PathBuf, cache: PathBuf, runtime: PathBuf) -> Self {
        Self {
            config,
            state,
            cache,
            runtime,
        }
    }

    /// Ensures all base application directories exist with `0700` permissions.
    pub fn ensure_base_dirs(&self) -> Result<(), CoreError> {
        ensure_secure_dir(&self.config)?;
        ensure_secure_dir(&self.state)?;
        ensure_secure_dir(&self.state.join("accounts"))?;
        ensure_secure_dir(&self.cache)?;
        ensure_secure_dir(&self.cache.join("accounts"))?;
        ensure_secure_dir(&self.runtime)?;
        Ok(())
    }

    /// Path to the global `config.toml` file.
    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }

    /// Path to the global accounts registry SQLite database (`accounts.sqlite`).
    pub fn accounts_registry_db(&self) -> PathBuf {
        self.state.join("accounts.sqlite")
    }

    /// Path to the single-instance daemon lock file (`$XDG_RUNTIME_DIR/clonedrive/daemon.lock`).
    pub fn daemon_lock_file(&self) -> PathBuf {
        self.runtime.join("daemon.lock")
    }

    /// Default managed root directory for per-account FUSE3 virtual drives (`~/Google Drive`).
    pub fn default_mount_root(&self) -> PathBuf {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(
                || self.state.join("mounts"),
                |h| PathBuf::from(h).join("Google Drive"),
            )
    }

    /// Base configuration directory (`~/.config/clonedrive`).
    pub fn config_dir(&self) -> &Path {
        &self.config
    }

    /// Base state directory (`~/.local/state/clonedrive`).
    pub fn state_dir(&self) -> &Path {
        &self.state
    }

    /// Base cache directory (`~/.cache/clonedrive`).
    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }

    /// Base runtime directory (`$XDG_RUNTIME_DIR/clonedrive`).
    pub fn runtime_dir(&self) -> &Path {
        &self.runtime
    }

    /// Computes isolated paths for a specific `AccountId`.
    pub fn account_paths(&self, account_id: AccountId) -> AccountPaths {
        let id = account_id.to_string();
        let state = self.state.join("accounts").join(&id);
        let cache = self.cache.join("accounts").join(&id);

        AccountPaths {
            blobs: cache.join("blobs"),
            staging: cache.join("staging"),
            thumbnails: cache.join("thumbnails"),
            quarantine: cache.join("quarantine"),
            state,
            cache,
        }
    }

    /// Creates and enforces `0700` permissions on all directories for `account_id`.
    pub fn ensure_account_dirs(&self, account_id: AccountId) -> Result<AccountPaths, CoreError> {
        self.ensure_base_dirs()?;
        let paths = self.account_paths(account_id);
        paths.ensure_dirs()?;
        Ok(paths)
    }
}

impl AccountPaths {
    /// Creates all per-account directories with strict `0700` permissions.
    pub fn ensure_dirs(&self) -> Result<(), CoreError> {
        ensure_secure_dir(&self.state)?;
        ensure_secure_dir(&self.cache)?;
        ensure_secure_dir(&self.blobs)?;
        ensure_secure_dir(&self.staging)?;
        ensure_secure_dir(&self.thumbnails)?;
        ensure_secure_dir(&self.quarantine)?;
        Ok(())
    }

    /// Path to the per-account SQLite WAL database (`state.sqlite`).
    pub fn state_db(&self) -> PathBuf {
        self.state.join("state.sqlite")
    }

    /// Per-account state directory.
    pub fn state_dir(&self) -> &Path {
        &self.state
    }

    /// Per-account cache root directory.
    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }

    /// Per-account hydrated blobs directory (`blobs/`).
    pub fn blobs_dir(&self) -> &Path {
        &self.blobs
    }

    /// Per-account atomic staging directory (`staging/`, same filesystem as `blobs/`).
    pub fn staging_dir(&self) -> &Path {
        &self.staging
    }

    /// Per-account bounded thumbnail cache directory (`thumbnails/`).
    pub fn thumbnails_dir(&self) -> &Path {
        &self.thumbnails
    }

    /// Per-account quarantine directory for corrupt dirty blobs (`quarantine/`).
    pub fn quarantine_dir(&self) -> &Path {
        &self.quarantine
    }
}

/// Creates a directory (including missing parents) and enforces strict `0700` permissions (`T-I04`).
pub fn ensure_secure_dir(path: &Path) -> Result<(), CoreError> {
    if !path.exists() {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(SECURE_DIR_MODE);
        builder.create(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }

    fs::set_permissions(path, fs::Permissions::from_mode(SECURE_DIR_MODE)).map_err(|source| {
        CoreError::Io {
            path: path.to_path_buf(),
            source,
        }
    })?;

    let actual = fs::metadata(path)
        .map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?
        .permissions()
        .mode()
        & 0o777;

    if actual != SECURE_DIR_MODE {
        return Err(CoreError::PermissionViolation {
            path: path.to_path_buf(),
            expected: SECURE_DIR_MODE,
            actual,
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn base_and_account_dirs_enforce_0700_permissions() {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path();

        let paths = AppPaths::from_roots(
            root.join("config"),
            root.join("state"),
            root.join("cache"),
            root.join("runtime"),
        );

        let account_id = AccountId::new();
        let account_paths = paths
            .ensure_account_dirs(account_id)
            .expect("create secure dirs");

        for dir in [
            paths.config_dir(),
            paths.state_dir(),
            paths.cache_dir(),
            paths.runtime_dir(),
            account_paths.state_dir(),
            account_paths.cache_dir(),
            account_paths.blobs_dir(),
            account_paths.staging_dir(),
            account_paths.thumbnails_dir(),
            account_paths.quarantine_dir(),
        ] {
            let mode = fs::metadata(dir).expect("metadata").permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "directory {dir:?} must have 0700 permissions");
        }
    }

    #[test]
    fn ensure_secure_dir_tightens_overly_permissive_existing_dir() {
        let temp = TempDir::new().expect("tempdir");
        let dir = temp.path().join("loose");
        fs::create_dir(&dir).expect("create dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("set 0755");

        ensure_secure_dir(&dir).expect("tighten permissions");
        let mode = fs::metadata(&dir).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}
