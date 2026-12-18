use crate::orchestrator::MultiAccountOrchestrator;
use crate::transfers_service::TransfersService;
use clonedrive_core::DriveId;
use clonedrive_sync_engine::DriveChangesPoller;
use futures_core::Stream;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Context as TaskContext;
use tokio::task::JoinHandle;

/// Structured outcome of handling a `logind` `PrepareForSleep(bool)` lifecycle event (`VFS-09`, `TS-15`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SleepEventOutcome {
    /// System is about to suspend (`PrepareForSleep(true)`): transfers paused & SQLite WAL
    /// checkpointed cleanly across all active accounts.
    GoingToSleep {
        accounts_checkpointed: usize,
        transfers_suspended: bool,
    },
    /// System resumed from suspend (`PrepareForSleep(false)`): transfers resumed and immediate
    /// incremental `changes.list` poll executed across active accounts.
    WokeFromSleep {
        accounts_polled: usize,
        changes_detected: usize,
        transfers_resumed: bool,
    },
}

/// Coordinates Linux `org.freedesktop.login1.Manager::PrepareForSleep(bool)` suspend/resume
/// handling across the headless `clonedrived` daemon (`VFS-09`, `TS-15`, `T-D05`, `T7.4`).
#[derive(Debug)]
pub struct SystemLifecycleCoordinator {
    orchestrator: Arc<MultiAccountOrchestrator>,
    transfers: Option<TransfersService>,
    sleeping: AtomicBool,
}

impl SystemLifecycleCoordinator {
    /// Creates a new lifecycle coordinator bound to `orchestrator` and optional `TransfersService`.
    pub fn new(
        orchestrator: Arc<MultiAccountOrchestrator>,
        transfers: Option<TransfersService>,
    ) -> Self {
        Self {
            orchestrator,
            transfers,
            sleeping: AtomicBool::new(false),
        }
    }

    /// Returns `true` while the daemon is in suspended state (`PrepareForSleep(true)`).
    pub fn is_sleeping(&self) -> bool {
        self.sleeping.load(Ordering::Acquire)
    }

    /// Deterministically processes a `PrepareForSleep(going_to_sleep)` transition (`TS-15`):
    /// - `true`: marks transfer engine suspended and flushes SQLite WAL checkpoints cleanly across
    ///   all active accounts so zero dirty metadata is stranded across suspend.
    /// - `false`: clears suspended state, wakes transfer workers, and runs an immediate incremental
    ///   `changes.list` poll across every account's `My Drive` and Shared Drives so cloud changes
    ///   that occurred during sleep are picked up immediately.
    pub async fn handle_prepare_for_sleep(&self, going_to_sleep: bool) -> SleepEventOutcome {
        if going_to_sleep {
            self.sleeping.store(true, Ordering::Release);
            self.orchestrator
                .transfer_engine()
                .set_system_suspended(true);

            let runtimes = self.orchestrator.all_runtimes().await;
            let mut accounts_checkpointed = 0_usize;
            for rt in runtimes {
                if let Ok(db) = rt.state_db.lock() {
                    if let Err(err) = db.checkpoint_wal() {
                        tracing::warn!(
                            account_id = %rt.account_id,
                            error = %err,
                            "WAL checkpoint before sleep returned warning"
                        );
                    } else {
                        accounts_checkpointed += 1;
                    }
                }
            }

            tracing::info!(
                accounts_checkpointed,
                "PrepareForSleep(true): suspended transfers and checkpointed account WALs"
            );
            SleepEventOutcome::GoingToSleep {
                accounts_checkpointed,
                transfers_suspended: self.orchestrator.transfer_engine().is_system_suspended(),
            }
        } else {
            self.sleeping.store(false, Ordering::Release);
            self.orchestrator
                .transfer_engine()
                .set_system_suspended(false);

            let runtimes = self.orchestrator.all_runtimes().await;
            let mut accounts_polled = 0_usize;
            let mut changes_detected = 0_usize;

            for rt in runtimes {
                let _guard = rt.sync_lock.lock().await;
                let mut drive_ids = vec![DriveId::my_drive()];
                if let Ok(db) = rt.state_db.lock()
                    && let Ok(shared_drives) = db.list_shared_drives()
                {
                    for sd in shared_drives {
                        drive_ids.push(sd.drive_id);
                    }
                }

                let poller = DriveChangesPoller::new(rt.drive.clone(), 100);
                let mut account_ok = false;
                for drive_id in &drive_ids {
                    match poller.poll_drive_shared(drive_id, &rt.state_db).await {
                        Ok(outcome) => {
                            account_ok = true;
                            changes_detected =
                                changes_detected.saturating_add(outcome.deltas.len());
                        }
                        Err(err) => {
                            tracing::debug!(
                                account_id = %rt.account_id,
                                drive_id = %drive_id,
                                error = %err,
                                "post-resume changes.list poll skipped/failed"
                            );
                        }
                    }
                }
                if account_ok {
                    accounts_polled += 1;
                }
            }

            self.orchestrator.sync_changed.notify_one();
            if let Some(ref transfers) = self.transfers {
                transfers.wake_all_accounts().await;
            }

            tracing::info!(
                accounts_polled,
                changes_detected,
                "PrepareForSleep(false): resumed transfers and polled incremental changes"
            );
            SleepEventOutcome::WokeFromSleep {
                accounts_polled,
                changes_detected,
                transfers_resumed: !self.orchestrator.transfer_engine().is_system_suspended(),
            }
        }
    }

    /// Subscribes to system D-Bus `org.freedesktop.login1.Manager::PrepareForSleep(bool)` (`VFS-09`).
    ///
    /// Gracefully exits silently if system D-Bus or `systemd-logind` is unavailable (e.g. minimal
    /// containers or headless CI environments).
    pub fn spawn_logind_watcher(self: Arc<Self>) -> JoinHandle<()> {
        tokio::spawn(async move {
            let Ok(conn) = zbus::Connection::system().await else {
                tracing::debug!(
                    "system D-Bus unavailable; skipping logind PrepareForSleep watcher"
                );
                return;
            };
            let Ok(proxy) = zbus::Proxy::new(
                &conn,
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            )
            .await
            else {
                tracing::debug!("org.freedesktop.login1 unavailable; skipping sleep watcher");
                return;
            };
            let Ok(mut stream) = proxy.receive_signal("PrepareForSleep").await else {
                tracing::debug!("failed to subscribe to logind PrepareForSleep signal");
                return;
            };

            tracing::info!("subscribed to org.freedesktop.login1.Manager::PrepareForSleep");
            while let Some(msg) = next_signal(&mut stream).await {
                if let Ok(going_to_sleep) = msg.body().deserialize::<bool>() {
                    let _ = self.handle_prepare_for_sleep(going_to_sleep).await;
                }
            }
        })
    }
}

async fn next_signal(stream: &mut zbus::proxy::SignalStream<'_>) -> Option<zbus::Message> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}
