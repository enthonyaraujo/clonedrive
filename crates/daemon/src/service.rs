use crate::orchestrator::MultiAccountOrchestrator;
use clonedrive_core::{AccountId, AppConfig};
use clonedrive_ipc::{AccountSummary, DaemonStatus, DaemonVersionInfo, IPC_SCHEMA_VERSION};
use secrecy::SecretString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use zbus::object_server::SignalEmitter;

/// D-Bus implementation of `org.clonedrive.Daemon1`.
///
/// Security invariant (`T-S02`): zero OAuth tokens or client secrets are ever returned in any
/// D-Bus method reply or signal.
#[derive(Debug)]
pub struct DaemonService {
    started_at: Instant,
    paused: Arc<AtomicBool>,
    config_path: PathBuf,
    config: Arc<Mutex<AppConfig>>,
    orchestrator: Arc<MultiAccountOrchestrator>,
}

impl DaemonService {
    /// Creates a new D-Bus daemon service backed by the loaded configuration and multi-account
    /// orchestrator.
    pub fn new(
        config_path: PathBuf,
        config: Arc<Mutex<AppConfig>>,
        orchestrator: Arc<MultiAccountOrchestrator>,
    ) -> Self {
        Self {
            started_at: Instant::now(),
            paused: Arc::new(AtomicBool::new(false)),
            config_path,
            config,
            orchestrator,
        }
    }

    /// Returns a shared handle to the daemon pause flag for tray/lifecycle coordination.
    pub fn paused_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.paused)
    }

    fn snapshot_status(&self) -> DaemonStatus {
        let paused = self.paused.load(Ordering::Relaxed);
        let linked_accounts = self.orchestrator.count_accounts();

        DaemonStatus {
            ipc_schema_version: IPC_SCHEMA_VERSION,
            state: if paused { "paused" } else { "active" }.to_owned(),
            paused,
            uptime_secs: self.started_at.elapsed().as_secs(),
            linked_accounts,
            pid: std::process::id(),
            daemon_version: clonedrive_core::VERSION.to_owned(),
            config_path: self.config_path.display().to_string(),
        }
    }
}

#[zbus::interface(name = "org.clonedrive.Daemon1")]
impl DaemonService {
    /// Lightweight liveness probe returning `"pong"`.
    #[allow(clippy::unused_self)]
    fn ping(&self) -> String {
        "pong".to_owned()
    }

    /// Returns daemon version and IPC schema metadata.
    #[allow(clippy::unused_self)]
    fn get_version(&self) -> DaemonVersionInfo {
        DaemonVersionInfo {
            ipc_schema_version: IPC_SCHEMA_VERSION,
            version: clonedrive_core::VERSION.to_owned(),
            pid: std::process::id(),
            protocol: "session-dbus".to_owned(),
        }
    }

    /// Returns live daemon operational status.
    fn get_status(&self) -> DaemonStatus {
        self.snapshot_status()
    }

    /// Toggles global daemon pause state and broadcasts `StatusChanged` to connected clients.
    async fn set_paused(
        &self,
        paused: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<bool> {
        self.paused.store(paused, Ordering::SeqCst);
        self.orchestrator.sync_changed.notify_one();
        let status = self.snapshot_status();
        tracing::info!(paused, "updated daemon pause state via D-Bus");
        let _ = Self::status_changed(&emitter, status).await;
        Ok(paused)
    }

    /// Reloads `config.toml` from disk and broadcasts `StatusChanged`.
    async fn reload_config(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<bool> {
        let reloaded = AppConfig::load_or_default(&self.config_path)
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;

        {
            let mut guard = self
                .config
                .lock()
                .map_err(|_| zbus::fdo::Error::Failed("config lock poisoned".to_owned()))?;
            *guard = reloaded;
            self.orchestrator.sync_changed.notify_one();
        }

        tracing::info!(
            path = %self.config_path.display(),
            "reloaded daemon configuration via D-Bus"
        );
        let _ = Self::status_changed(&emitter, self.snapshot_status()).await;
        Ok(true)
    }

    /// Lists all registered accounts (strictly non-secret metadata).
    async fn list_accounts(&self) -> zbus::fdo::Result<Vec<AccountSummary>> {
        self.orchestrator
            .list_accounts()
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    /// Queries the live status of a single account by `AccountId` UUID string.
    async fn get_account_status(&self, account_id: &str) -> zbus::fdo::Result<AccountSummary> {
        let parsed: AccountId = account_id
            .parse()
            .map_err(|err| zbus::fdo::Error::InvalidArgs(format!("invalid AccountId: {err}")))?;

        self.orchestrator
            .get_account_status(parsed)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))
    }

    /// Runs the browser OAuth 2.0 + PKCE loopback login flow and stores credentials exclusively in
    /// `oo7` Secret Service. Returns strictly non-secret [`AccountSummary`].
    async fn start_login(
        &self,
        auth_mode: &str,
        client_id: &str,
        client_secret: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<AccountSummary> {
        let secret_opt = if client_secret.trim().is_empty() {
            None
        } else {
            Some(SecretString::from(client_secret.to_owned()))
        };

        let summary = self
            .orchestrator
            .start_login(auth_mode, client_id, secret_opt)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;

        if let Ok(accounts) = self.orchestrator.list_accounts().await {
            let _ = Self::accounts_changed(&emitter, accounts).await;
        }
        let _ = Self::status_changed(&emitter, self.snapshot_status()).await;

        Ok(summary)
    }

    /// Signs out and removes an account, revoking remotely if requested and deleting secrets from
    /// Secret Service (`oo7`).
    async fn remove_account(
        &self,
        account_id: &str,
        revoke_remote: bool,
        delete_local_state: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<bool> {
        let parsed: AccountId = account_id
            .parse()
            .map_err(|err| zbus::fdo::Error::InvalidArgs(format!("invalid AccountId: {err}")))?;

        let removed = self
            .orchestrator
            .remove_account(parsed, revoke_remote, delete_local_state)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;

        if let Ok(accounts) = self.orchestrator.list_accounts().await {
            let _ = Self::accounts_changed(&emitter, accounts).await;
        }
        let _ = Self::status_changed(&emitter, self.snapshot_status()).await;

        Ok(removed)
    }

    /// Emitted whenever daemon operational state changes.
    #[zbus(signal)]
    async fn status_changed(emitter: &SignalEmitter<'_>, status: DaemonStatus) -> zbus::Result<()>;

    /// Emitted whenever linked accounts or account auth states change.
    #[zbus(signal)]
    async fn accounts_changed(
        emitter: &SignalEmitter<'_>,
        accounts: Vec<AccountSummary>,
    ) -> zbus::Result<()>;
}
