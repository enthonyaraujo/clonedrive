use clonedrive_core::xdg::{SECURE_FILE_MODE, ensure_secure_dir};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Errors returned when acquiring the single-instance daemon lock.
#[derive(Debug, Error)]
pub enum LockError {
    /// Another `clonedrived` process currently holds the exclusive lock.
    #[error("daemon lock at {path} is already held by another running instance")]
    AlreadyRunning {
        /// Lock file path.
        path: PathBuf,
    },

    /// Failed to ensure secure parent directory permissions.
    #[error(transparent)]
    Core(#[from] clonedrive_core::CoreError),

    /// Filesystem I/O failure while opening or locking the file.
    #[error("failed to acquire daemon lock at {path}: {source}")]
    Io {
        /// Lock file path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
}

/// Exclusive single-instance OS file lock held for the lifetime of `clonedrived`.
///
/// Uses safe `std::fs::File::try_lock` (zero `unsafe` code) and automatically releases when
/// dropped or if the process terminates unexpectedly.
#[derive(Debug)]
pub struct SingleInstanceLock {
    path: PathBuf,
    _file: File,
}

impl SingleInstanceLock {
    /// Acquires an exclusive non-blocking lock on `path` (e.g. `$XDG_RUNTIME_DIR/clonedrive/daemon.lock`).
    pub fn acquire(path: &Path) -> Result<Self, LockError> {
        if let Some(parent) = path.parent() {
            ensure_secure_dir(parent)?;
        }

        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(SECURE_FILE_MODE)
            .open(path)
            .map_err(|source| LockError::Io {
                path: path.to_path_buf(),
                source,
            })?;

        match file.try_lock() {
            Ok(()) => {
                let _ = file.set_len(0);
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.sync_data();
                Ok(Self {
                    path: path.to_path_buf(),
                    _file: file,
                })
            }
            Err(TryLockError::WouldBlock) => Err(LockError::AlreadyRunning {
                path: path.to_path_buf(),
            }),
            Err(TryLockError::Error(source)) => Err(LockError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    /// Returns the lock file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn duplicate_daemon_instance_is_blocked_until_lock_is_dropped() {
        let temp = TempDir::new().expect("tempdir");
        let lock_path = temp.path().join("runtime").join("daemon.lock");

        let first = SingleInstanceLock::acquire(&lock_path).expect("first lock succeeds");
        let second = SingleInstanceLock::acquire(&lock_path);
        assert!(matches!(second, Err(LockError::AlreadyRunning { .. })));

        drop(first);

        let third = SingleInstanceLock::acquire(&lock_path).expect("lock reacquired after drop");
        assert_eq!(third.path(), lock_path);
    }
}
