use anyhow::{Context, Result};
use clonedrive_auth::{
    AccountAuthManager, AccountAuthState, AuthError, AuthMode, CredentialStore,
    DEFAULT_LOOPBACK_TIMEOUT, LoopbackServer, OAuthClientConfig, OAuthEndpoints, OAuthHttpClient,
    OAuthState, PkceChallenge, build_authorization_url, open_google_auth_browser,
};
use clonedrive_core::{AccountId, AccountPaths, AppPaths, TransferConfig};
use clonedrive_drive_api::{
    AccessTokenProvider, AdaptivePacer, DriveClient, DriveEndpoints, PacerConfig,
};
use clonedrive_ipc::AccountSummary;
use clonedrive_storage::{
    AccountRecord, AccountRegistryDb, AccountStateDb, ActiveHandleRegistry,
    recover_storage_state_full,
};
use clonedrive_transfer_engine::{
    AccountTransferContext, NetworkMonitor, TransferEngine, TransferEngineConfig,
};
use secrecy::SecretString;
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{RwLock, Semaphore};
use url::Url;

/// Optional callback hook invoked instead of opening the system browser (strictly for deterministic
/// automated integration tests such as `TS-16`).
pub type BrowserLaunchHook = Arc<dyn Fn(&Url) -> Result<(), AuthError> + Send + Sync>;

/// Per-account isolated API pacer state (zero cross-account contention; expanded in Stage 03).
#[derive(Debug)]
pub struct AccountPacer {
    min_spacing_ms: u64,
    consecutive_rate_limits: std::sync::atomic::AtomicU32,
}

impl AccountPacer {
    /// Creates a new isolated pacer for one account.
    pub const fn new(min_spacing_ms: u64) -> Self {
        Self {
            min_spacing_ms,
            consecutive_rate_limits: std::sync::atomic::AtomicU32::new(0),
        }
    }

    /// Configured minimum pacing interval in milliseconds.
    pub const fn min_spacing_ms(&self) -> u64 {
        self.min_spacing_ms
    }

    /// Current consecutive rate-limit count for this account alone.
    pub fn rate_limit_streak(&self) -> u32 {
        self.consecutive_rate_limits
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Strictly isolated per-account runtime (`T-I03`, `T-I04`, `AUTH-06`).
///
/// Each account owns its own `0700` state/cache directories, `state.sqlite` WAL DB,
/// `AccountAuthManager` (with dedicated `reqwest::Client` and refresh lock), FUSE mount target,
/// and API pacer — zero shared mutable state across accounts.
#[derive(Debug)]
pub struct AccountRuntime {
    pub account_id: AccountId,
    pub paths: AccountPaths,
    pub mount_dir: PathBuf,
    pub state_db: Arc<Mutex<AccountStateDb>>,
    /// Serialize changes to a drive cursor and its local baseline, including manual IPC.
    pub(crate) sync_lock: tokio::sync::Mutex<()>,
    pub auth: Arc<AccountAuthManager>,
    pub drive: DriveClient,
    pub pacer: AccountPacer,
    pub adaptive_pacer: Arc<AdaptivePacer>,
    pub account_semaphore: Arc<Semaphore>,
    pub active_handles: ActiveHandleRegistry,
}

impl AccountRuntime {
    /// Builds an isolated [`AccountTransferContext`] for executing persistent transfer jobs.
    pub fn transfer_context(&self) -> AccountTransferContext {
        AccountTransferContext {
            account_id: self.account_id,
            drive: self.drive.clone(),
            state_db: Arc::clone(&self.state_db),
            pacer: Arc::clone(&self.adaptive_pacer),
            account_semaphore: Arc::clone(&self.account_semaphore),
            quarantine_dir: self.paths.state_dir().join("quarantine"),
        }
    }

    fn open(
        app_paths: &AppPaths,
        account_id: AccountId,
        endpoints: OAuthEndpoints,
        drive_endpoints: DriveEndpoints,
        store: Arc<dyn CredentialStore>,
        transfer_engine: &TransferEngine,
        force_http1_uploads: bool,
    ) -> Result<Self> {
        let account_paths = app_paths
            .ensure_account_dirs(account_id)
            .with_context(|| format!("failed to create 0700 dirs for account {account_id}"))?;

        let mut state_db = AccountStateDb::open(&account_paths.state_db()).with_context(|| {
            format!(
                "failed to open isolated SQLite WAL DB for account {account_id} at {}",
                account_paths.state_db().display()
            )
        })?;

        let report = recover_storage_state_full(
            &mut state_db,
            account_paths.blobs_dir(),
            account_paths.staging_dir(),
            account_paths.quarantine_dir(),
        )
        .with_context(|| format!("storage journal recovery failed for account {account_id}"))?;
        let requeued_jobs = state_db
            .recover_interrupted_transfer_jobs()
            .with_context(|| format!("transfer queue recovery failed for account {account_id}"))?;
        tracing::debug!(
            %account_id,
            preparing_cleaned = report.preparing_cleaned,
            staged_detected = report.staged_detected,
            staged_replayed = report.staged_replayed,
            committed_cleaned = report.committed_cleaned,
            cache_evictions_completed = report.cache_evictions_completed,
            orphan_staging_cleaned = report.orphan_staging_cleaned,
            missing_dirty_incidents = report.missing_dirty_incidents,
            clean_corrupted_healed = report.clean_corrupted_healed,
            dirty_corrupted_quarantined = report.dirty_corrupted_quarantined,
            orphan_dirty_quarantined = report.orphan_dirty_quarantined,
            requeued_jobs,
            "completed isolated account storage, cache, and transfer recovery"
        );

        let auth = Arc::new(
            AccountAuthManager::new(account_id, endpoints, store)
                .context("failed to initialize isolated per-account auth manager")?,
        );
        let token_provider: Arc<dyn AccessTokenProvider> = auth.clone();
        let drive =
            DriveClient::with_http1_option(drive_endpoints, token_provider, force_http1_uploads)
                .context("failed to initialize isolated per-account Drive API client")?;

        let mount_dir = account_mount_dir(app_paths, account_id);

        Ok(Self {
            account_id,
            paths: account_paths,
            mount_dir,
            state_db: Arc::new(Mutex::new(state_db)),
            sync_lock: tokio::sync::Mutex::new(()),
            auth,
            drive,
            pacer: AccountPacer::new(100),
            adaptive_pacer: Arc::new(AdaptivePacer::new(PacerConfig::default())),
            account_semaphore: transfer_engine.new_account_semaphore(),
            active_handles: ActiveHandleRegistry::new(),
        })
    }
}

/// Multi-account orchestrator coordinating strictly isolated per-account runtimes inside
/// `clonedrived` (`AUTH-06`, `T-I03`, `TS-16`).
pub struct MultiAccountOrchestrator {
    app_paths: AppPaths,
    endpoints: OAuthEndpoints,
    drive_endpoints: DriveEndpoints,
    credential_store: Arc<dyn CredentialStore>,
    registry: Arc<Mutex<AccountRegistryDb>>,
    runtimes: RwLock<HashMap<AccountId, Arc<AccountRuntime>>>,
    pub(crate) sync_changed: tokio::sync::Notify,
    loopback_timeout: Duration,
    browser_hook: Option<BrowserLaunchHook>,
    transfer_engine: Arc<TransferEngine>,
    upload_chunk_size_bytes: u64,
    force_http1_uploads: bool,
}

impl fmt::Debug for MultiAccountOrchestrator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MultiAccountOrchestrator")
            .field("app_paths", &self.app_paths)
            .field("endpoints", &self.endpoints)
            .field("drive_endpoints", &self.drive_endpoints)
            .field("loopback_timeout", &self.loopback_timeout)
            .finish_non_exhaustive()
    }
}

impl MultiAccountOrchestrator {
    /// Creates a new multi-account orchestrator with transfer engine defaults.
    pub fn new(
        app_paths: AppPaths,
        endpoints: OAuthEndpoints,
        drive_endpoints: DriveEndpoints,
        credential_store: Arc<dyn CredentialStore>,
        registry: Arc<Mutex<AccountRegistryDb>>,
        loopback_timeout: Option<Duration>,
        browser_hook: Option<BrowserLaunchHook>,
    ) -> Self {
        Self::with_transfer_config(
            app_paths,
            endpoints,
            drive_endpoints,
            credential_store,
            registry,
            loopback_timeout,
            browser_hook,
            &TransferConfig::default(),
        )
    }

    /// Creates a new multi-account orchestrator configured from persistent [`TransferConfig`].
    #[allow(clippy::too_many_arguments)]
    pub fn with_transfer_config(
        app_paths: AppPaths,
        endpoints: OAuthEndpoints,
        drive_endpoints: DriveEndpoints,
        credential_store: Arc<dyn CredentialStore>,
        registry: Arc<Mutex<AccountRegistryDb>>,
        loopback_timeout: Option<Duration>,
        browser_hook: Option<BrowserLaunchHook>,
        transfer_cfg: &TransferConfig,
    ) -> Self {
        let engine_cfg = TransferEngineConfig {
            global_concurrency: usize::from(transfer_cfg.global_concurrency.max(1)),
            per_account_concurrency: usize::from(transfer_cfg.per_account_concurrency.max(1)),
            upload_limit_kib_s: transfer_cfg.upload_limit_kib_s,
            download_limit_kib_s: transfer_cfg.download_limit_kib_s,
        };
        let network = NetworkMonitor::spawn_network_manager();
        let transfer_engine = Arc::new(TransferEngine::new(engine_cfg, network));
        Self {
            app_paths,
            endpoints,
            drive_endpoints,
            credential_store,
            registry,
            runtimes: RwLock::new(HashMap::new()),
            sync_changed: tokio::sync::Notify::new(),
            loopback_timeout: loopback_timeout.unwrap_or(DEFAULT_LOOPBACK_TIMEOUT),
            browser_hook,
            transfer_engine,
            upload_chunk_size_bytes: transfer_cfg.upload_chunk_size_bytes,
            force_http1_uploads: transfer_cfg.force_http1_uploads,
        }
    }

    /// Returns the shared [`TransferEngine`] coordinating concurrency, bandwidth, and network state.
    pub fn transfer_engine(&self) -> Arc<TransferEngine> {
        Arc::clone(&self.transfer_engine)
    }

    /// Returns the configured upload chunk size in bytes.
    pub const fn upload_chunk_size_bytes(&self) -> u64 {
        self.upload_chunk_size_bytes
    }

    /// Returns a snapshot of all currently active isolated account runtimes.
    pub async fn all_runtimes(&self) -> Vec<Arc<AccountRuntime>> {
        self.runtimes.read().await.values().cloned().collect()
    }

    /// Bootstraps all previously registered accounts from `accounts.sqlite` into isolated runtimes.
    ///
    /// Failures in one account (e.g. missing secret or re-auth required) are strictly isolated and
    /// never prevent other accounts from starting (`T-I03`).
    pub async fn bootstrap_existing_accounts(&self) -> Result<()> {
        let records = {
            let guard = self
                .registry
                .lock()
                .map_err(|_| anyhow::anyhow!("accounts registry lock poisoned"))?;
            guard.list_accounts()?
        };

        for record in records {
            let runtime = Arc::new(AccountRuntime::open(
                &self.app_paths,
                record.account_id,
                self.endpoints.clone(),
                self.drive_endpoints.clone(),
                Arc::clone(&self.credential_store),
                &self.transfer_engine,
                self.force_http1_uploads,
            )?);

            match runtime.auth.hydrate_from_store().await {
                Ok(true) => {}
                Ok(false) => {
                    self.persist_auth_state(
                        record.account_id,
                        "reauth_required",
                        Some("stored credentials missing from Secret Service"),
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        account_id = %record.account_id,
                        error = %err,
                        "Secret Service hydration failed for account; marking reauth_required"
                    );
                    self.persist_auth_state(
                        record.account_id,
                        "reauth_required",
                        Some(&err.to_string()),
                    );
                }
            }

            self.runtimes
                .write()
                .await
                .insert(record.account_id, runtime);
        }

        Ok(())
    }

    /// Returns a cloned handle to an isolated `AccountRuntime` if active.
    pub async fn runtime_for(&self, account_id: AccountId) -> Option<Arc<AccountRuntime>> {
        self.runtimes.read().await.get(&account_id).cloned()
    }

    /// Returns the total count of registered accounts.
    pub fn count_accounts(&self) -> u64 {
        self.registry
            .lock()
            .ok()
            .and_then(|db| db.count_accounts().ok())
            .unwrap_or(0)
    }

    /// Executes the full browser OAuth 2.0 + PKCE loopback login flow and provisions an isolated
    /// per-account runtime (`AUTH-01`, `AUTH-02`, `AUTH-05`, `AUTH-06`).
    pub async fn start_login(
        &self,
        auth_mode_raw: &str,
        client_id: &str,
        client_secret: Option<SecretString>,
    ) -> Result<AccountSummary> {
        let auth_mode = AuthMode::parse(auth_mode_raw)?;
        let client_cfg = OAuthClientConfig::with_endpoints(
            auth_mode,
            client_id,
            client_secret,
            self.endpoints.clone(),
        )?;

        // Fail closed immediately if Secret Service (`oo7`) is unavailable/locked before opening browser.
        self.credential_store
            .health_check()
            .await
            .context("Secret Service health check failed before OAuth login")?;

        let pkce = PkceChallenge::generate();
        let state = OAuthState::generate();
        let loopback = LoopbackServer::bind().await?;
        let redirect_uri = loopback.redirect_uri();
        let auth_url = build_authorization_url(&client_cfg, &redirect_uri, &pkce, &state)?;

        if let Some(ref hook) = self.browser_hook {
            hook(&auth_url)?;
        } else {
            open_google_auth_browser(&auth_url)?;
        }

        let callback = loopback
            .wait_for_callback(&state, self.loopback_timeout)
            .await?;

        let http = OAuthHttpClient::new()?;
        let creds = http
            .exchange_code(&client_cfg, &callback.code, &redirect_uri, &pkce)
            .await?;
        let userinfo = http
            .fetch_userinfo(&self.endpoints, &creds.access_token)
            .await?;

        let record = {
            let guard = self
                .registry
                .lock()
                .map_err(|_| anyhow::anyhow!("accounts registry lock poisoned"))?;
            guard.upsert_account(
                &userinfo.sub,
                &userinfo.email,
                &userinfo.display_name,
                auth_mode.as_str(),
                AccountAuthState::Authenticated.as_str(),
            )?
        };

        let runtime = Arc::new(AccountRuntime::open(
            &self.app_paths,
            record.account_id,
            self.endpoints.clone(),
            self.drive_endpoints.clone(),
            Arc::clone(&self.credential_store),
            &self.transfer_engine,
            self.force_http1_uploads,
        )?);

        runtime.auth.store_credentials(creds).await?;

        let previous = self.runtime_for(record.account_id).await;
        let _guard = if let Some(rt) = &previous {
            Some(rt.sync_lock.lock().await)
        } else {
            None
        };
        let summary = self.build_summary(&record, Some(&runtime)).await;
        self.runtimes
            .write()
            .await
            .insert(record.account_id, runtime);
        self.sync_changed.notify_one();

        tracing::info!(
            account_id = %record.account_id,
            auth_mode = %record.auth_mode,
            "linked Google account into isolated 0700 runtime"
        );

        Ok(summary)
    }

    /// Lists all linked accounts as strictly non-secret [`AccountSummary`] DTOs.
    pub async fn list_accounts(&self) -> Result<Vec<AccountSummary>> {
        let records = {
            let guard = self
                .registry
                .lock()
                .map_err(|_| anyhow::anyhow!("accounts registry lock poisoned"))?;
            guard.list_accounts()?
        };

        let runtimes = self.runtimes.read().await;
        let mut summaries = Vec::with_capacity(records.len());
        for record in &records {
            let rt = runtimes.get(&record.account_id);
            summaries.push(self.build_summary(record, rt.map(Arc::as_ref)).await);
        }
        Ok(summaries)
    }

    /// Queries the live status of a single account by `AccountId`.
    pub async fn get_account_status(&self, account_id: AccountId) -> Result<AccountSummary> {
        let record = {
            let guard = self
                .registry
                .lock()
                .map_err(|_| anyhow::anyhow!("accounts registry lock poisoned"))?;
            guard
                .get_account(account_id)?
                .ok_or_else(|| anyhow::anyhow!("account '{account_id}' not found"))?
        };

        let runtimes = self.runtimes.read().await;
        let rt = runtimes.get(&account_id);
        Ok(self.build_summary(&record, rt.map(Arc::as_ref)).await)
    }

    /// Signs out and removes an account, revoking remotely if requested, deleting its Secret
    /// Service item, and optionally purging ONLY that account's isolated local state/cache dirs.
    pub async fn remove_account(
        &self,
        account_id: AccountId,
        revoke_remote: bool,
        delete_local_state: bool,
    ) -> Result<bool> {
        let runtime = self.runtimes.write().await.remove(&account_id);
        self.sync_changed.notify_one();
        if let Some(rt) = runtime {
            let _guard = rt.sync_lock.lock().await;
            rt.auth.logout(revoke_remote).await?;
        } else {
            let _ = self.credential_store.delete(account_id).await;
        }

        let removed = {
            let guard = self
                .registry
                .lock()
                .map_err(|_| anyhow::anyhow!("accounts registry lock poisoned"))?;
            guard.remove_account(account_id)?
        };

        if delete_local_state {
            let acct_paths = self.app_paths.account_paths(account_id);
            if acct_paths.state_dir().exists() {
                fs::remove_dir_all(acct_paths.state_dir()).with_context(|| {
                    format!(
                        "failed to remove isolated state dir {}",
                        acct_paths.state_dir().display()
                    )
                })?;
            }
            if acct_paths.cache_dir().exists() {
                fs::remove_dir_all(acct_paths.cache_dir()).with_context(|| {
                    format!(
                        "failed to remove isolated cache dir {}",
                        acct_paths.cache_dir().display()
                    )
                })?;
            }
        }

        tracing::info!(
            %account_id,
            revoke_remote,
            delete_local_state,
            removed,
            "removed account from orchestrator"
        );
        Ok(removed)
    }

    /// Synchronizes an account's live auth state from its `AccountAuthManager` into `accounts.sqlite`.
    pub async fn sync_account_auth_state(&self, account_id: AccountId) {
        if let Some(rt) = self.runtime_for(account_id).await {
            let state = rt.auth.auth_state().await;
            let err_msg = match &state {
                AccountAuthState::ReauthRequired { reason, .. } => Some(reason.as_str()),
                AccountAuthState::Authenticated | AccountAuthState::SignedOut => None,
            };
            self.persist_auth_state(account_id, state.as_str(), err_msg);
        }
    }

    fn persist_auth_state(
        &self,
        account_id: AccountId,
        auth_state: &str,
        last_error: Option<&str>,
    ) {
        if let Ok(guard) = self.registry.lock() {
            let _ = guard.update_auth_state(account_id, auth_state, last_error);
        }
    }

    async fn build_summary(
        &self,
        record: &AccountRecord,
        runtime: Option<&AccountRuntime>,
    ) -> AccountSummary {
        let (auth_state, last_auth_error) = if let Some(rt) = runtime {
            match rt.auth.auth_state().await {
                AccountAuthState::Authenticated => ("authenticated".to_owned(), String::new()),
                AccountAuthState::ReauthRequired { reason, .. } => {
                    ("reauth_required".to_owned(), reason)
                }
                AccountAuthState::SignedOut => (
                    record.auth_state.clone(),
                    record.last_auth_error.clone().unwrap_or_default(),
                ),
            }
        } else {
            (
                record.auth_state.clone(),
                record.last_auth_error.clone().unwrap_or_default(),
            )
        };

        let acct_paths = self.app_paths.account_paths(record.account_id);
        let mount_dir = account_mount_dir(&self.app_paths, record.account_id);
        let testing_mode_hint =
            AuthMode::parse(&record.auth_mode).is_ok_and(AuthMode::has_testing_expiry_caveat);

        AccountSummary {
            account_id: record.account_id.to_string(),
            email: record.email.clone(),
            display_name: record.display_name.clone(),
            auth_mode: record.auth_mode.clone(),
            auth_state,
            testing_mode_hint,
            last_auth_error,
            state_dir: acct_paths.state_dir().display().to_string(),
            cache_dir: acct_paths.cache_dir().display().to_string(),
            mount_dir: mount_dir.display().to_string(),
        }
    }
}

fn account_mount_dir(app_paths: &AppPaths, account_id: AccountId) -> PathBuf {
    app_paths
        .runtime_dir()
        .join("mounts")
        .join(account_id.to_string())
}
