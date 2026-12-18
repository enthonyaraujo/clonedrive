use crate::writer::{DEFAULT_WRITEBACK_DEBOUNCE, FuseWriteBackCoordinator};
use crate::{CloneDriveFuseFs, DEFAULT_BRIDGE_TIMEOUT, FilesystemError, FuseAsyncBridge};
use clonedrive_core::{AccountId, ensure_secure_dir};
use clonedrive_drive_api::DriveClient;
use clonedrive_storage::{AccountStateDb, ActiveHandleRegistry, CacheEvictionPolicy};
use clonedrive_sync_engine::MassDeletionPolicy;
use fuser::{BackgroundSession, Config, MountOption, SessionACL};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::runtime::Handle;

/// Progressive FUSE3 access mode (`ARCHITECTURE.md` §4.5: Phase 07a RO -> Phase 07b RW).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FuseMountMode {
    /// Phase 07a Read-Only streaming (mandatory initial mode).
    #[default]
    ReadOnly,
    /// Phase 07b Safe Write-Back staging (unlocked only after RO + recovery verification).
    ReadWrite,
}

impl FuseMountMode {
    /// Canonical lowercase string identifier (`"ro"` or `"rw"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "ro",
            Self::ReadWrite => "rw",
        }
    }
}

/// Configuration for mounting one isolated per-account virtual FUSE3 drive (`VFS-01`, `T7.1`).
#[derive(Debug, Clone)]
pub struct FuseMountConfig {
    pub account_id: AccountId,
    pub mountpoint: PathBuf,
    pub mode: FuseMountMode,
    pub show_shared_with_me: bool,
    pub metadata_ttl: Duration,
    pub request_timeout: Duration,
    /// Number of dedicated kernel FUSE OS worker threads (decoupled from Tokio).
    pub worker_threads: usize,
    /// Isolated per-account `0700` blobs directory backing sparse on-demand reads (`T7.2`).
    pub blobs_dir: Option<PathBuf>,
    /// Shared active open-handle registry preventing LRU eviction of open FUSE files (`T6.2`, `T7.2`).
    pub active_handles: ActiveHandleRegistry,
    /// Bounded cache eviction policy enforced during on-demand hydration (`PERF-09`).
    pub eviction_policy: CacheEvictionPolicy,
    /// Debounce delay between `release`/`fsync` and async cloud upload in RW mode (`T7.3`).
    pub writeback_debounce: Duration,
    /// Mass-deletion circuit breaker enforced on FUSE `unlink`/`rmdir` (`T-D01`, `SYNC-09`).
    pub mass_deletion_policy: MassDeletionPolicy,
}

impl FuseMountConfig {
    /// Creates a safe Phase 07a Read-Only mount configuration for `account_id`.
    pub fn read_only(account_id: AccountId, mountpoint: PathBuf) -> Self {
        Self {
            account_id,
            mountpoint,
            mode: FuseMountMode::ReadOnly,
            show_shared_with_me: true,
            metadata_ttl: Duration::from_secs(5),
            request_timeout: DEFAULT_BRIDGE_TIMEOUT,
            worker_threads: 4,
            blobs_dir: None,
            active_handles: ActiveHandleRegistry::new(),
            eviction_policy: CacheEvictionPolicy::default(),
            writeback_debounce: DEFAULT_WRITEBACK_DEBOUNCE,
            mass_deletion_policy: MassDeletionPolicy::default(),
        }
    }

    /// Creates a Phase 07b Read-Write staged write-back mount configuration (`T7.3`).
    pub fn read_write(account_id: AccountId, mountpoint: PathBuf) -> Self {
        let mut cfg = Self::read_only(account_id, mountpoint);
        cfg.mode = FuseMountMode::ReadWrite;
        cfg
    }
}

/// Live mounted FUSE3 session handle. Dropping cleanly unmounts the filesystem without root.
pub struct MountedFuseSession {
    account_id: AccountId,
    mountpoint: PathBuf,
    mode: FuseMountMode,
    show_shared_with_me: bool,
    mounted_at: SystemTime,
    session: Option<BackgroundSession>,
}

impl std::fmt::Debug for MountedFuseSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MountedFuseSession")
            .field("account_id", &self.account_id)
            .field("mountpoint", &self.mountpoint)
            .field("mode", &self.mode)
            .field("show_shared_with_me", &self.show_shared_with_me)
            .field("mounted_at", &self.mounted_at)
            .finish_non_exhaustive()
    }
}

impl MountedFuseSession {
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    pub fn mountpoint(&self) -> &Path {
        &self.mountpoint
    }

    pub const fn mode(&self) -> FuseMountMode {
        self.mode
    }

    pub const fn show_shared_with_me(&self) -> bool {
        self.show_shared_with_me
    }

    /// Cleanly unmounts and joins the FUSE worker threads.
    pub fn unmount(mut self) {
        if let Some(session) = self.session.take()
            && let Err(err) = session.umount_and_join()
        {
            tracing::warn!(
                mountpoint = %self.mountpoint.display(),
                error = %err,
                "FUSE3 umount_and_join returned warning"
            );
        }
    }
}

impl Drop for MountedFuseSession {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            drop(session);
        }
    }
}

/// Mounts an unprivileged FUSE3 virtual drive (`fuser` + `fusermount3`, zero root, `0700`,
/// `SessionACL::Owner` without `allow_other`, dedicated OS worker pool) (`VFS-01`, `T7.1`).
pub fn mount_virtual_drive(
    config: FuseMountConfig,
    runtime_handle: &Handle,
    drive: DriveClient,
    state_db: Arc<Mutex<AccountStateDb>>,
) -> Result<MountedFuseSession, FilesystemError> {
    if !config.mountpoint.is_absolute() {
        return Err(FilesystemError::InvalidMountpoint {
            path: config.mountpoint,
            reason: "mountpoint must be an absolute path".into(),
        });
    }

    // Reject symlinks as mountpoints (`T-T02`)
    if let Ok(sym) = fs::symlink_metadata(&config.mountpoint)
        && sym.file_type().is_symlink()
    {
        return Err(FilesystemError::InvalidMountpoint {
            path: config.mountpoint,
            reason: "refusing to mount over a symlink".into(),
        });
    }

    // Ensure mountpoint and isolated blobs dir exist with strict `0700` owner-only permissions.
    ensure_secure_dir(&config.mountpoint)?;
    let blobs_dir = config.blobs_dir.unwrap_or_else(|| {
        config
            .mountpoint
            .parent()
            .unwrap_or_else(|| Path::new("/tmp"))
            .join(format!(".clonedrive-blobs-{}", config.account_id))
    });
    ensure_secure_dir(&blobs_dir)?;

    let meta = fs::metadata(&config.mountpoint).map_err(|source| FilesystemError::Io {
        path: config.mountpoint.clone(),
        source,
    })?;
    let user_id = meta.uid();
    let group_id = meta.gid();

    let bridge = FuseAsyncBridge::spawn(
        runtime_handle,
        drive.clone(),
        Arc::clone(&state_db),
        config.request_timeout,
    );

    let writer = FuseWriteBackCoordinator::new(
        runtime_handle.clone(),
        drive,
        Arc::clone(&state_db),
        blobs_dir.clone(),
        config.writeback_debounce,
    );

    let fs_impl = CloneDriveFuseFs::new(
        state_db,
        bridge,
        writer,
        blobs_dir,
        config.active_handles,
        config.eviction_policy,
        config.mass_deletion_policy,
        config.mode,
        config.show_shared_with_me,
        config.metadata_ttl,
        user_id,
        group_id,
    );

    let mut fuser_cfg = Config::default();
    fuser_cfg.acl = SessionACL::Owner; // Strictly owner-only; NEVER `allow_other` by default!
    fuser_cfg.n_threads = Some(config.worker_threads.max(1));
    fuser_cfg.clone_fd = true;
    fuser_cfg.mount_options = vec![
        MountOption::FSName(format!("clonedrive:{}", config.account_id)),
        MountOption::Subtype("clonedrive".to_owned()),
        MountOption::NoDev,
        MountOption::NoSuid,
        MountOption::AutoUnmount,
        match config.mode {
            FuseMountMode::ReadOnly => MountOption::RO,
            FuseMountMode::ReadWrite => MountOption::RW,
        },
    ];

    let session =
        fuser::spawn_mount(fs_impl, &config.mountpoint, &fuser_cfg).map_err(|source| {
            FilesystemError::Io {
                path: config.mountpoint.clone(),
                source,
            }
        })?;

    tracing::info!(
        account_id = %config.account_id,
        mountpoint = %config.mountpoint.display(),
        mode = config.mode.as_str(),
        threads = config.worker_threads.max(1),
        "mounted unprivileged FUSE3 virtual drive"
    );

    Ok(MountedFuseSession {
        account_id: config.account_id,
        mountpoint: config.mountpoint,
        mode: config.mode,
        show_shared_with_me: config.show_shared_with_me,
        mounted_at: SystemTime::now(),
        session: Some(session),
    })
}
