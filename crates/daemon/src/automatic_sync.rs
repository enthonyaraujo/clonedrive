//! Headless reconciliation for configured roots. No GUI process or D-Bus client is required.
use crate::{AccountRuntime, SyncService};
use clonedrive_auth::AccountAuthState;
use clonedrive_core::{AccountId, AppConfig, AutostartManager};
use clonedrive_ipc::SYNC_OBJECT_PATH;
use clonedrive_storage::SyncRootRecord;
use clonedrive_sync_engine::{
    AdaptivePollScheduler, DEFAULT_DEBOUNCE_WINDOW, ExcludeFilter, LocalSyncWatcher,
    MassDeletionPolicy, PollSchedulerConfig, ReconcileReport, SyncReconciler,
};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinSet;
use zbus::object_server::SignalEmitter;

struct Worker {
    account: Weak<AccountRuntime>,
    root: SyncRootRecord,
    wake: watch::Sender<()>,
    interval: u64,
}

#[derive(Clone)]
struct Supervisor {
    service: SyncService,
    connection: zbus::Connection,
    paused: Arc<AtomicBool>,
    config: Arc<Mutex<AppConfig>>,
}

pub(crate) async fn run(
    service: SyncService,
    connection: zbus::Connection,
    paused: Arc<AtomicBool>,
    config: Arc<Mutex<AppConfig>>,
    mut login: Option<AutostartManager>,
    shutdown: impl Future<Output = ()>,
) {
    tokio::pin!(shutdown);
    let supervisor = Supervisor {
        service,
        connection,
        paused,
        config,
    };
    let mut workers = HashMap::new();
    let mut tasks = JoinSet::new();
    let mut available = supervisor.available();
    supervisor.refresh(&mut workers, &mut tasks).await;
    loop {
        // Only the installed user service manages login startup. Never change an explicit opt-out.
        if !workers.is_empty()
            && let Some(manager) = login.take()
            && supervisor
                .config
                .lock()
                .is_ok_and(|c| c.desktop.autostart_enabled)
        {
            tokio::task::spawn_blocking(move || {
                if !manager.status().enabled && manager.set_enabled(true).is_err() {
                    tracing::warn!("could not enable login startup for background sync");
                }
            });
        }
        tokio::select! {
            () = &mut shutdown => break,
            () = supervisor.service.orchestrator.sync_changed.notified() => {
                supervisor.refresh(&mut workers, &mut tasks).await;
            }
            // Network and tray state are shared atomics. Do not touch SQLite or the UI on idle ticks.
            () = tokio::time::sleep(Duration::from_secs(2)), if !workers.is_empty() => {}
            Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                if result.is_err() {
                    tracing::warn!("sync worker stopped unexpectedly");
                    supervisor.refresh(&mut workers, &mut tasks).await;
                }
            }
        }
        let ready = supervisor.available();
        if ready && !available {
            for worker in workers.values() {
                worker.wake.send_replace(());
            }
        }
        available = ready;
    }
    // Let an acknowledged upload commit its baseline before releasing the instance lock.
    // Stay below the systemd unit's 15-second stop deadline on stalled connections.
    supervisor.service.orchestrator.transfer_engine().shutdown();
    drop(workers);
    let drained = tokio::time::timeout(Duration::from_secs(8), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!("sync shutdown deadline reached");
        tasks.shutdown().await;
    }
}

impl Supervisor {
    fn available(&self) -> bool {
        let engine = self.service.orchestrator.transfer_engine();
        !self.paused.load(Ordering::Acquire)
            && !engine.is_system_suspended()
            && engine.network_is_online()
    }

    async fn refresh(
        &self,
        workers: &mut HashMap<(AccountId, String), Worker>,
        tasks: &mut JoinSet<()>,
    ) {
        let mut next = HashMap::new();
        let interval = self
            .config
            .lock()
            .map_or(30, |c| c.sync.poll_interval_secs.clamp(1, 3600));
        for rt in self.service.orchestrator.all_runtimes().await {
            let Some(roots) = rt
                .state_db
                .lock()
                .ok()
                .and_then(|db| db.list_sync_roots().ok())
            else {
                tracing::warn!("cannot read configured sync roots");
                continue;
            };
            for root in roots.into_iter().filter(|r| !r.paused) {
                let key = (rt.account_id, root.root_id.clone());
                let account = Arc::downgrade(&rt);
                let worker = if let Some(w) = workers.remove(&key)
                    && w.root == root
                    && w.interval == interval
                    && w.account.ptr_eq(&account)
                    && !w.wake.is_closed()
                {
                    w
                } else {
                    let (wake, rx) = watch::channel(());
                    tasks.spawn(
                        self.clone()
                            .watch_root(rt.clone(), root.clone(), rx, interval),
                    );
                    Worker {
                        account,
                        root,
                        wake,
                        interval,
                    }
                };
                next.insert(key, worker);
            }
        }
        // Dropping a sender closes its worker without interrupting a file write in progress.
        *workers = next;
    }

    async fn watch_root(
        self,
        rt: Arc<AccountRuntime>,
        root: SyncRootRecord,
        mut wake: watch::Receiver<()>,
        active: u64,
    ) {
        let mut watcher = None;
        let mut scheduler = AdaptivePollScheduler::new(PollSchedulerConfig {
            active_interval: Duration::from_secs(active),
            idle_interval: Duration::from_secs((active * 2).min(60).max(active)),
            ..Default::default()
        });
        let mut delay = Duration::from_millis(750);
        let mut failures = 0_u32;
        loop {
            if watcher.is_none() {
                // The reconciler reloads user exclusions on each pass, including ignore-file edits.
                watcher = LocalSyncWatcher::start(
                    Path::new(&root.local_path),
                    ExcludeFilter::default(),
                    DEFAULT_DEBOUNCE_WINDOW,
                )
                .ok();
                if watcher.is_none() {
                    tracing::warn!(
                        "filesystem watch unavailable, using scheduled sync and retrying"
                    );
                }
            }
            tokio::select! {
                result = wake.changed() => if result.is_err() { return; },
                () = tokio::time::sleep(delay) => {},
                event = async {
                    if let Some((_,rx)) = &mut watcher { rx.recv().await }
                    else { std::future::pending().await }
                }, if failures == 0 => {
                    if event.is_none() { watcher = None; }
                    if let Some((_,rx)) = &mut watcher {
                        while rx.try_recv().is_ok() {}
                    }
                }
            }
            if wake.has_changed().is_err() {
                return;
            }
            let _guard = rt.sync_lock.lock().await;
            if !self.available() || rt.auth.auth_state().await != AccountAuthState::Authenticated {
                delay = Duration::from_secs(5);
                continue;
            }
            let Some(current) = self.service.orchestrator.runtime_for(rt.account_id).await else {
                return;
            };
            if !Arc::ptr_eq(&current, &rt) || wake.has_changed().is_err() {
                return;
            }
            if !root_is_ready(&rt, &root) {
                delay = Duration::from_secs(5);
                continue;
            }
            let engine = self.service.orchestrator.transfer_engine();
            let reconciler = SyncReconciler::new(
                MassDeletionPolicy::default(),
                self.service.orchestrator.upload_chunk_size_bytes(),
            );
            match reconciler
                .reconcile_root(&engine, &rt.transfer_context(), &root, false)
                .await
            {
                Ok(report) => {
                    failures = 0;
                    let changed = report != ReconcileReport::default();
                    scheduler.record_poll_outcome(usize::from(changed));
                    delay = scheduler.next_poll_delay();
                    if changed
                        && let Ok(emitter) = SignalEmitter::new(&self.connection, SYNC_OBJECT_PATH)
                    {
                        self.service.emit_sync_state(&emitter).await;
                    }
                }
                Err(error) => {
                    self.service
                        .orchestrator
                        .sync_account_auth_state(rt.account_id)
                        .await;
                    failures = (failures + 1).min(6);
                    delay = Duration::from_secs(1 << failures);
                    let category = match error {
                        clonedrive_sync_engine::SyncError::DriveApi(_) => "drive",
                        clonedrive_sync_engine::SyncError::Transfer(_) => "transfer",
                        clonedrive_sync_engine::SyncError::Storage(_) => "storage",
                        _ => "local",
                    };
                    tracing::warn!(
                        category,
                        retry_secs = delay.as_secs(),
                        "automatic sync deferred"
                    );
                }
            }
        }
    }
}

fn root_is_ready(rt: &AccountRuntime, root: &SyncRootRecord) -> bool {
    rt.state_db.lock().is_ok_and(|db| {
        db.get_sync_root(&root.root_id)
            .is_ok_and(|r| r.as_ref() == Some(root))
            && db
                .list_pending_mass_deletion_gates()
                .is_ok_and(|gates| !gates.iter().any(|g| g.root_id == root.root_id))
    })
}
