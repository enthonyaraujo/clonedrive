#![forbid(unsafe_code)]

//! Headless Linux user daemon (`clonedrived`) serving D-Bus IPC and coordinating isolated
//! per-account runtimes independently of the GUI (`LNX-02`, `LNX-03`, `AUTH-06`).

mod automatic_sync;
pub mod files_service;
pub mod fuse_service;
pub mod lifecycle;
pub mod lock;
pub mod notifications;
pub mod offline_service;
pub mod orchestrator;
pub mod service;
pub mod sync_service;
pub mod transfers_service;
pub mod tray;

pub use files_service::FilesService;
pub use fuse_service::FuseService;
pub use lifecycle::{SleepEventOutcome, SystemLifecycleCoordinator};
pub use lock::{LockError, SingleInstanceLock};
pub use notifications::{
    DesktopNotificationEvent, NotificationCenter, NotificationDelivery, NotificationUrgency,
    RenderedNotification, render_notification,
};
pub use offline_service::OfflineService;
pub use orchestrator::{AccountPacer, AccountRuntime, BrowserLaunchHook, MultiAccountOrchestrator};
pub use service::DaemonService;
pub use sync_service::SyncService;
pub use transfers_service::TransfersService;
pub use tray::{TrayHandle, TrayStartOutcome, has_status_notifier_watcher, start_optional_tray};

use anyhow::{Context, Result};
use clonedrive_auth::{CredentialStore, OAuthEndpoints, Oo7CredentialStore};
use clonedrive_core::{AppConfig, AppPaths};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_ipc::{
    BUS_NAME, DAEMON_OBJECT_PATH, FILES_OBJECT_PATH, FUSE_OBJECT_PATH, OFFLINE_OBJECT_PATH,
    SYNC_OBJECT_PATH, TRANSFERS_OBJECT_PATH,
};
use clonedrive_storage::AccountRegistryDb;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::connection::Builder;

/// Options controlling a `clonedrived` runtime invocation.
#[derive(Clone)]
pub struct DaemonOptions {
    /// XDG application paths (defaults to [`AppPaths::resolve`]).
    pub paths: AppPaths,
    /// Session D-Bus service name (defaults to [`BUS_NAME`]).
    pub bus_name: String,
    /// OAuth 2.0 endpoints (defaults to strict HTTPS Google production endpoints).
    pub oauth_endpoints: OAuthEndpoints,
    /// Google Drive API v3 endpoints (defaults to strict HTTPS Google production endpoints).
    pub drive_endpoints: DriveEndpoints,
    /// Encrypted credential store (defaults to fail-closed `oo7` Secret Service).
    pub credential_store: Arc<dyn CredentialStore>,
    /// Optional loopback OAuth timeout override.
    pub loopback_timeout: Option<Duration>,
    /// Optional browser launch hook (used strictly in automated integration tests).
    pub browser_hook: Option<BrowserLaunchHook>,
}

impl fmt::Debug for DaemonOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonOptions")
            .field("paths", &self.paths)
            .field("bus_name", &self.bus_name)
            .field("oauth_endpoints", &self.oauth_endpoints)
            .field("drive_endpoints", &self.drive_endpoints)
            .field("loopback_timeout", &self.loopback_timeout)
            .finish_non_exhaustive()
    }
}

impl DaemonOptions {
    /// Resolves default user-session options backed by `oo7` Secret Service and Google HTTPS.
    pub fn resolve_default() -> Result<Self> {
        Ok(Self {
            paths: AppPaths::resolve().context("failed to resolve Linux XDG paths")?,
            bus_name: BUS_NAME.to_owned(),
            oauth_endpoints: OAuthEndpoints::google_production(),
            drive_endpoints: DriveEndpoints::google_production(),
            credential_store: Arc::new(Oo7CredentialStore::new()),
            loopback_timeout: None,
            browser_hook: None,
        })
    }

    /// Creates options with custom roots and bus name, keeping production `oo7` & HTTPS defaults.
    pub fn with_paths_and_bus(paths: AppPaths, bus_name: String) -> Self {
        Self {
            paths,
            bus_name,
            oauth_endpoints: OAuthEndpoints::google_production(),
            drive_endpoints: DriveEndpoints::google_production(),
            credential_store: Arc::new(Oo7CredentialStore::new()),
            loopback_timeout: None,
            browser_hook: None,
        }
    }
}

/// Runs `clonedrived` on the user session D-Bus until `shutdown` resolves.
///
/// Acquires the single-instance lock (`$XDG_RUNTIME_DIR/clonedrive/daemon.lock`), ensures
/// `0700` XDG directories exist, opens the SQLite WAL accounts registry, bootstraps isolated
/// per-account runtimes, registers `org.clonedrive.Daemon1`, and shuts down cleanly on exit.
pub async fn run_daemon<F>(options: DaemonOptions, shutdown: F) -> Result<()>
where
    F: Future<Output = ()>,
{
    let (_orchestrator, run_fut) = start_daemon_with_orchestrator(options, shutdown).await?;
    run_fut.await
}

/// Starts `clonedrived`, returning the live [`MultiAccountOrchestrator`] handle alongside the
/// shutdown waiter future (used by integration tests such as `TS-16` to inspect isolated runtimes).
#[allow(clippy::too_many_lines)]
pub async fn start_daemon_with_orchestrator<F>(
    options: DaemonOptions,
    shutdown: F,
) -> Result<(
    Arc<MultiAccountOrchestrator>,
    impl Future<Output = Result<()>>,
)>
where
    F: Future<Output = ()>,
{
    options
        .paths
        .ensure_base_dirs()
        .context("failed to initialize 0700 XDG directories")?;

    let instance_lock = SingleInstanceLock::acquire(&options.paths.daemon_lock_file())
        .with_context(|| {
            format!(
                "another clonedrived instance is already running (lock: {})",
                options.paths.daemon_lock_file().display()
            )
        })?;

    let config_path = options.paths.config_file();
    let config = AppConfig::load_or_default(&config_path).with_context(|| {
        format!(
            "failed to load configuration from {}",
            config_path.display()
        )
    })?;

    let registry_path = options.paths.accounts_registry_db();
    let registry = AccountRegistryDb::open(&registry_path).with_context(|| {
        format!(
            "failed to open SQLite WAL accounts registry at {}",
            registry_path.display()
        )
    })?;

    let transfer_cfg = config.transfers.clone();
    let shared_config = Arc::new(Mutex::new(config));

    let orchestrator = Arc::new(MultiAccountOrchestrator::with_transfer_config(
        options.paths.clone(),
        options.oauth_endpoints,
        options.drive_endpoints,
        options.credential_store,
        Arc::new(Mutex::new(registry)),
        options.loopback_timeout,
        options.browser_hook,
        &transfer_cfg,
    ));

    orchestrator
        .bootstrap_existing_accounts()
        .await
        .context("failed to bootstrap isolated per-account runtimes")?;

    let service = DaemonService::new(
        config_path.clone(),
        Arc::clone(&shared_config),
        Arc::clone(&orchestrator),
    );
    let paused_flag = service.paused_flag();
    let files_service = FilesService::new(Arc::clone(&orchestrator));
    let sync_service = SyncService::new(Arc::clone(&orchestrator));
    let transfers_service = TransfersService::new(
        Arc::clone(&orchestrator),
        config_path,
        Arc::clone(&shared_config),
    );
    let transfers_handle = transfers_service.clone();
    let offline_service = OfflineService::new(
        Arc::clone(&orchestrator),
        Arc::clone(&shared_config),
        transfers_handle.clone(),
    );
    let fuse_service = FuseService::new(Arc::clone(&orchestrator), Arc::clone(&shared_config));
    fuse_service.recover_stale_mounts_on_boot().await;
    let fuse_shutdown_handle = fuse_service.clone();
    let lifecycle_coordinator = Arc::new(SystemLifecycleCoordinator::new(
        Arc::clone(&orchestrator),
        Some(transfers_handle.clone()),
    ));
    let logind_watcher = lifecycle_coordinator.spawn_logind_watcher();

    let bus_name = zbus::names::WellKnownName::try_from(options.bus_name.as_str())
        .with_context(|| format!("invalid session D-Bus name '{}'", options.bus_name))?;
    let object_path = zbus::ObjectPath::try_from(DAEMON_OBJECT_PATH)
        .context("invalid daemon D-Bus object path")?;
    let files_path =
        zbus::ObjectPath::try_from(FILES_OBJECT_PATH).context("invalid files D-Bus object path")?;
    let sync_path =
        zbus::ObjectPath::try_from(SYNC_OBJECT_PATH).context("invalid sync D-Bus object path")?;
    let offline_path = zbus::ObjectPath::try_from(OFFLINE_OBJECT_PATH)
        .context("invalid offline D-Bus object path")?;
    let fuse_path =
        zbus::ObjectPath::try_from(FUSE_OBJECT_PATH).context("invalid fuse D-Bus object path")?;
    let transfers_path = zbus::ObjectPath::try_from(TRANSFERS_OBJECT_PATH)
        .context("invalid transfers D-Bus object path")?;

    let connection = Builder::session()
        .name(bus_name)
        .serve_at(object_path, service)
        .serve_at(files_path, files_service)
        .serve_at(sync_path, sync_service.clone())
        .serve_at(offline_path, offline_service)
        .serve_at(fuse_path, fuse_service)
        .serve_at(transfers_path, transfers_service)
        .build()
        .await
        .context("failed to build session D-Bus connection (is DBUS_SESSION_BUS_ADDRESS set?)")?;

    let progress_task = transfers_handle.spawn_signal_emitter(connection.clone());
    transfers_handle.wake_all_accounts().await;

    let tray_quit = Arc::new(tokio::sync::Notify::new());
    let tray_outcome = start_optional_tray(
        &connection,
        &shared_config,
        &orchestrator,
        Arc::clone(&paused_flag),
        fuse_shutdown_handle.clone(),
        Arc::clone(&tray_quit),
    )
    .await;
    let tray_handle = match tray_outcome {
        TrayStartOutcome::Active(h) => Some(h),
        TrayStartOutcome::Disabled
        | TrayStartOutcome::DegradedNoWatcher
        | TrayStartOutcome::DegradedUnavailable { .. } => None,
    };

    tracing::info!(
        bus_name = %options.bus_name,
        object_path = DAEMON_OBJECT_PATH,
        pid = std::process::id(),
        version = clonedrive_core::VERSION,
        "clonedrived started on session D-Bus"
    );

    let login = (options.bus_name == BUS_NAME
        && options.paths.config_dir() == AppPaths::resolve()?.config_dir())
    .then(clonedrive_core::AutostartManager::resolve_default);
    let orchestrator_shutdown = Arc::clone(&orchestrator);
    let run_fut = async move {
        let _lock_guard = instance_lock;
        automatic_sync::run(
            sync_service,
            connection.clone(),
            paused_flag,
            shared_config,
            login,
            async move {
                tokio::select! {
                    () = shutdown => {}
                    () = tray_quit.notified() => {
                        tracing::info!("quit requested from optional SNI tray menu");
                    }
                }
            },
        )
        .await;
        tracing::info!("shutdown signal received; stopping clonedrived cleanly");
        logind_watcher.abort();
        if let Some(tray) = tray_handle {
            tray.shutdown().await;
        }
        let _ = tokio::task::spawn_blocking(move || fuse_shutdown_handle.unmount_all()).await;
        let engine = orchestrator_shutdown.transfer_engine();
        if tokio::time::timeout(std::time::Duration::from_secs(3), engine.wait_for_idle())
            .await
            .is_err()
        {
            tracing::warn!(
                "transfer shutdown deadline reached, unfinished jobs will recover at startup"
            );
        }
        progress_task.abort();
        let _ = progress_task.await;
        let _ = connection.close().await;
        Ok(())
    };

    Ok((orchestrator, run_fut))
}
