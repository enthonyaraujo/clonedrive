use crate::orchestrator::MultiAccountOrchestrator;
use clonedrive_core::{AccountId, AppConfig};
use clonedrive_filesystem::{
    FuseMountConfig, FuseMountMode, MountedFuseSession, is_managed_mountpoint, mount_virtual_drive,
    recover_all_managed_stale_mounts, recover_stale_mountpoint,
};
use clonedrive_ipc::FuseMountStatusDto;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use zbus::fdo;
use zbus::object_server::SignalEmitter;

/// D-Bus implementation of `org.clonedrive.Fuse1` at `/org/clonedrive/Fuse` (`VFS-01`, `T7.1`–`T7.4`).
///
/// Coordinates isolated per-account unprivileged FUSE3 mounts without root (`0700`,
/// `SessionACL::Owner`), strictly enforcing Phase 07a Read-Only mode until Phase 07b (`T7.3`)
/// unlocks safe write-back.
#[derive(Debug, Clone)]
pub struct FuseService {
    orchestrator: Arc<MultiAccountOrchestrator>,
    config: Arc<Mutex<AppConfig>>,
    mounts: Arc<Mutex<HashMap<AccountId, MountedFuseSession>>>,
    allow_read_write: bool,
}

impl FuseService {
    /// Creates a new `FuseService` with Phase 07b Read-Write unlocked (`T7.3`), while still
    /// honoring explicit `read_only = true` mount requests.
    pub fn new(orchestrator: Arc<MultiAccountOrchestrator>, config: Arc<Mutex<AppConfig>>) -> Self {
        Self {
            orchestrator,
            config,
            mounts: Arc::new(Mutex::new(HashMap::new())),
            allow_read_write: true,
        }
    }

    /// Scans and cleans stale/orphaned `CloneDrive` FUSE3 mounts strictly under each account's managed
    /// mount root at daemon startup (`VFS-09`, `TS-08`, `T7.4`).
    pub async fn recover_stale_mounts_on_boot(&self) {
        let runtimes = self.orchestrator.all_runtimes().await;
        let mut managed_roots: Vec<PathBuf> = Vec::new();
        for rt in &runtimes {
            if let Some(parent) = rt.mount_dir.parent() {
                let p = parent.to_path_buf();
                if !managed_roots.contains(&p) {
                    managed_roots.push(p);
                }
            }
        }
        let _ = tokio::task::spawn_blocking(move || {
            for root in managed_roots {
                match recover_all_managed_stale_mounts(&root) {
                    Ok(recovered) if !recovered.is_empty() => {
                        tracing::info!(
                            managed_root = %root.display(),
                            recovered_count = recovered.len(),
                            "recovered stale FUSE3 mounts on daemon boot"
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            managed_root = %root.display(),
                            error = %err,
                            "stale FUSE3 mount boot recovery returned warning"
                        );
                    }
                }
            }
        })
        .await;
    }

    /// Cleanly unmounts all active FUSE3 sessions (called during graceful daemon shutdown).
    pub fn unmount_all(&self) {
        let drained: Vec<MountedFuseSession> = self
            .mounts
            .lock()
            .map(|mut map| map.drain().map(|(_, s)| s).collect())
            .unwrap_or_default();
        for session in drained {
            tracing::info!(
                account_id = %session.account_id(),
                mountpoint = %session.mountpoint().display(),
                "unmounting FUSE3 virtual drive on shutdown"
            );
            session.unmount();
        }
    }

    pub(crate) async fn collect_mounts(&self) -> Vec<FuseMountStatusDto> {
        let runtimes = self.orchestrator.all_runtimes().await;
        let show_shared_default = self
            .config
            .lock()
            .map_or(true, |c| c.fuse.show_shared_with_me);
        let guard = self.mounts.lock().ok();

        let mut out = Vec::with_capacity(runtimes.len());
        for rt in runtimes {
            let dto = if let Some(session) = guard.as_ref().and_then(|m| m.get(&rt.account_id)) {
                FuseMountStatusDto {
                    account_id: rt.account_id.to_string(),
                    mountpoint: session.mountpoint().to_string_lossy().into_owned(),
                    mounted: true,
                    mode: session.mode().as_str().to_owned(),
                    show_shared_with_me: session.show_shared_with_me(),
                    last_error: String::new(),
                }
            } else {
                FuseMountStatusDto {
                    account_id: rt.account_id.to_string(),
                    mountpoint: rt.mount_dir.to_string_lossy().into_owned(),
                    mounted: false,
                    mode: FuseMountMode::ReadOnly.as_str().to_owned(),
                    show_shared_with_me: show_shared_default,
                    last_error: String::new(),
                }
            };
            out.push(dto);
        }
        out.sort_by(|a, b| a.account_id.cmp(&b.account_id));
        out
    }

    async fn emit_mounts_changed(&self, emitter: &SignalEmitter<'_>) {
        let snapshot = self.collect_mounts().await;
        if let Err(err) = Self::fuse_mounts_changed(emitter, snapshot).await {
            tracing::debug!(error = %err, "failed to emit FuseMountsChanged signal");
        }
    }
}

#[zbus::interface(name = "org.clonedrive.Fuse1")]
impl FuseService {
    async fn mount_drive(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
        mountpoint: &str,
        read_only: bool,
    ) -> fdo::Result<FuseMountStatusDto> {
        let acct_id: AccountId = account_id
            .parse()
            .map_err(|e| fdo::Error::InvalidArgs(format!("invalid account_id: {e}")))?;
        let rt = self
            .orchestrator
            .runtime_for(acct_id)
            .await
            .ok_or_else(|| fdo::Error::Failed(format!("account '{account_id}' is not active")))?;

        let mode = if read_only || !self.allow_read_write {
            FuseMountMode::ReadOnly
        } else {
            FuseMountMode::ReadWrite
        };

        let target_dir = if mountpoint.trim().is_empty() {
            rt.mount_dir.clone()
        } else {
            PathBuf::from(mountpoint.trim())
        };
        let (show_shared, max_cache_bytes, min_free_space_bytes) =
            self.config
                .lock()
                .map_or((true, 5 * 1024 * 1024 * 1024, 1024 * 1024 * 1024), |c| {
                    (
                        c.fuse.show_shared_with_me,
                        c.cache.max_cache_bytes,
                        c.cache.min_free_space_bytes,
                    )
                });

        // Return existing status if already mounted for this account
        if let Ok(map) = self.mounts.lock()
            && let Some(existing) = map.get(&acct_id)
        {
            return Ok(FuseMountStatusDto {
                account_id: acct_id.to_string(),
                mountpoint: existing.mountpoint().to_string_lossy().into_owned(),
                mounted: true,
                mode: existing.mode().as_str().to_owned(),
                show_shared_with_me: existing.show_shared_with_me(),
                last_error: String::new(),
            });
        }

        let managed_root = rt.mount_dir.parent().map(std::path::Path::to_path_buf);
        let mut cfg = FuseMountConfig::read_only(acct_id, target_dir);
        cfg.mode = mode;
        cfg.show_shared_with_me = show_shared;
        cfg.blobs_dir = Some(rt.paths.blobs_dir().to_path_buf());
        cfg.active_handles = rt.active_handles.clone();
        cfg.eviction_policy = clonedrive_storage::CacheEvictionPolicy {
            max_cache_bytes,
            min_free_space_bytes,
            low_water_percent: 85,
        };

        let handle = tokio::runtime::Handle::current();
        let drive = rt.drive.clone();
        let state_db = Arc::clone(&rt.state_db);

        // Recover any stale ENOTCONN mount strictly inside CloneDrive's managed root before mounting.
        let session = tokio::task::spawn_blocking(move || {
            if let Some(ref root) = managed_root
                && is_managed_mountpoint(&cfg.mountpoint, root)
            {
                let _ = recover_stale_mountpoint(&cfg.mountpoint, root);
            }
            mount_virtual_drive(cfg, &handle, drive, state_db)
        })
        .await
        .map_err(|e| fdo::Error::Failed(format!("mount task join error: {e}")))?
        .map_err(|e| fdo::Error::Failed(format!("failed to mount FUSE3 virtual drive: {e}")))?;

        let dto = FuseMountStatusDto {
            account_id: acct_id.to_string(),
            mountpoint: session.mountpoint().to_string_lossy().into_owned(),
            mounted: true,
            mode: session.mode().as_str().to_owned(),
            show_shared_with_me: session.show_shared_with_me(),
            last_error: String::new(),
        };

        {
            let mut map = self
                .mounts
                .lock()
                .map_err(|_| fdo::Error::Failed("FUSE mounts lock poisoned".into()))?;
            map.insert(acct_id, session);
        }

        self.emit_mounts_changed(&emitter).await;
        Ok(dto)
    }

    async fn unmount_drive(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        account_id: &str,
    ) -> fdo::Result<bool> {
        let acct_id: AccountId = account_id
            .parse()
            .map_err(|e| fdo::Error::InvalidArgs(format!("invalid account_id: {e}")))?;
        let removed = {
            let mut map = self
                .mounts
                .lock()
                .map_err(|_| fdo::Error::Failed("FUSE mounts lock poisoned".into()))?;
            map.remove(&acct_id)
        };

        let Some(session) = removed else {
            return Ok(false);
        };

        tokio::task::spawn_blocking(move || session.unmount())
            .await
            .map_err(|e| fdo::Error::Failed(format!("unmount join error: {e}")))?;

        self.emit_mounts_changed(&emitter).await;
        Ok(true)
    }

    async fn list_mounts(&self) -> fdo::Result<Vec<FuseMountStatusDto>> {
        Ok(self.collect_mounts().await)
    }

    #[zbus(signal)]
    pub async fn fuse_mounts_changed(
        emitter: &SignalEmitter<'_>,
        mounts: Vec<FuseMountStatusDto>,
    ) -> zbus::Result<()>;
}
