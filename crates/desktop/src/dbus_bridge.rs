use clonedrive_ipc::{
    AccountSummary, CacheUsageDto, DaemonStatus, DaemonVersionInfo, DriveNodeDto, FilesProxy,
    FuseMountStatusDto, FuseMountsChanged, FuseMountsChangedStream, FuseProxy, OfflineProxy,
    OfflineStateChanged, OfflineStateChangedStream, PermissionDto, PinnedItemDto, RevisionDto,
    SharedDriveDto, StorageQuotaDto, SyncProxy, SyncStateChanged, SyncStateChangedStream,
    SyncStatusDto, TransferJobDto, TransferProgress, TransferProgressStream,
    TransferQueueSummaryDto, TransfersProxy, connect_daemon_proxy_at, connect_files_proxy_at,
    connect_fuse_proxy_at, connect_offline_proxy_at, connect_sync_proxy_at,
    connect_transfers_proxy_at,
};
use futures_core::Stream;
use secrecy::{ExposeSecret, SecretString};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::Context as TaskContext;
use tokio::sync::mpsc;

/// Commands sent from the UI thread to the background session D-Bus bridge.
#[derive(Debug, Clone)]
pub(crate) enum DaemonCommand {
    Refresh,
    ReloadConfig,
    StartLogin {
        auth_mode: String,
        client_id: String,
        client_secret: SecretString,
    },
    RemoveAccount {
        account_id: String,
        revoke_remote: bool,
        delete_local_state: bool,
    },
    LoadQuota {
        account_id: String,
        refresh: bool,
    },
    LoadSharedDrives {
        account_id: String,
        refresh: bool,
    },
    LoadFolder {
        account_id: String,
        drive_id: String,
        folder_id: String,
        refresh: bool,
    },
    LoadView {
        account_id: String,
        view_kind: String,
        refresh: bool,
    },
    SearchFiles {
        account_id: String,
        query: String,
        local_only: bool,
    },
    CreateFolder {
        account_id: String,
        parent_id: String,
        name: String,
    },
    RenameFile {
        account_id: String,
        file_id: String,
        new_name: String,
    },
    MoveFile {
        account_id: String,
        file_id: String,
        target_parent_id: String,
    },
    CopyFile {
        account_id: String,
        file_id: String,
        target_parent_id: String,
        new_name: String,
    },
    SetStarred {
        account_id: String,
        file_id: String,
        starred: bool,
    },
    TrashFile {
        account_id: String,
        file_id: String,
    },
    RestoreFile {
        account_id: String,
        file_id: String,
    },
    DeletePermanent {
        account_id: String,
        file_id: String,
        confirmed_trash_delete: bool,
    },
    LoadInspector {
        account_id: String,
        file_id: String,
    },
    CreatePermission {
        account_id: String,
        file_id: String,
        role: String,
        perm_type: String,
        email_or_domain: String,
        enforce_expansive_access: bool,
    },
    UpdatePermission {
        account_id: String,
        file_id: String,
        permission_id: String,
        role: String,
    },
    DeletePermission {
        account_id: String,
        file_id: String,
        permission_id: String,
    },
    OpenInBrowser {
        account_id: String,
        file_id: String,
    },
    ExportWorkspace {
        account_id: String,
        file_id: String,
        export_mime: String,
        dest_path: String,
    },
    DownloadFile {
        account_id: String,
        file_id: String,
        dest_path: String,
        acknowledge_abuse: bool,
    },
    ChooseUpload {
        lang: clonedrive_core::Language,
        reply: std::sync::mpsc::Sender<crate::upload_picker::Selection>,
    },
    UploadFile {
        lang: clonedrive_core::Language,
        account_id: String,
        parent_id: String,
        local_path: String,
    },
    ClearFilePrompts,
    // Transfer Engine commands (Stage 04)
    PauseTransfers {
        account_id: String,
        job_id: String,
    },
    ResumeTransfers {
        account_id: String,
        job_id: String,
    },
    CancelTransfer {
        account_id: String,
        job_id: String,
    },
    SetBandwidthLimits {
        upload_kib_s: u64,
        download_kib_s: u64,
    },
    // Bidirectional Sync commands (Stage 05)
    AddSyncRoot {
        account_id: String,
        drive_id: String,
        remote_folder_id: String,
        local_path: String,
        mode: String,
        exclude_rules: Vec<String>,
        selected_subtrees: Vec<String>,
    },
    RemoveSyncRoot {
        account_id: String,
        root_id: String,
    },
    UpdateSyncRootConfig {
        account_id: String,
        root_id: String,
        mode: String,
        exclude_rules: Vec<String>,
        selected_subtrees: Vec<String>,
    },
    SetSyncPaused {
        account_id: String,
        root_id: String,
        paused: bool,
    },
    ResolveConflict {
        account_id: String,
        conflict_id: String,
        resolution: String,
    },
    ConfirmMassDeletion {
        account_id: String,
        gate_id: String,
        confirm_delete: bool,
    },
    // Bounded Cache & Offline Pinning commands (Stage 06)
    LoadOfflineState,
    SetOfflinePin {
        account_id: String,
        file_id: String,
        pinned: bool,
    },
    RefreshPinned {
        account_id: String,
    },
    EvictCacheNow {
        account_id: String,
    },
    // FUSE3 Virtual Drive commands (Stage 07)
    MountFuse {
        account_id: String,
        mountpoint: String,
        read_only: bool,
    },
    UnmountFuse {
        account_id: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum RemovalState {
    #[default]
    Idle,
    Pending,
    Removed,
    Failed,
}

/// Live snapshot shared between the background D-Bus task and the reactive UI.
///
/// Strictly non-secret metadata only.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default)]
pub(crate) struct DaemonSnapshot {
    pub(crate) connected: bool,
    pub(crate) status: Option<DaemonStatus>,
    pub(crate) version: Option<DaemonVersionInfo>,
    pub(crate) accounts: Vec<AccountSummary>,
    pub(crate) removal: RemovalState,
    pub(crate) login_in_progress: bool,
    pub(crate) login_feedback: Option<Result<String, String>>,
    pub(crate) last_error: Option<String>,
    pub(crate) system_prefers_dark: bool,
    // Cloud File Manager state (Stage 03)
    pub(crate) quota: Option<(String, Option<StorageQuotaDto>)>,
    pub(crate) files_account: Option<String>,
    pub(crate) shared_drives: Vec<SharedDriveDto>,
    pub(crate) file_items: Vec<DriveNodeDto>,
    pub(crate) files_revision: u64,
    pub(crate) files_loading: bool,
    pub(crate) files_feedback: Option<Result<String, String>>,
    pub(crate) inspector_file_id: Option<String>,
    pub(crate) selected_permissions: Vec<PermissionDto>,
    pub(crate) selected_revisions: Vec<RevisionDto>,
    pub(crate) pending_abuse_consent: Option<(String, String)>,
    pub(crate) pending_browser_fallback: Option<(String, String)>,
    // Transfer Engine state (Stage 04)
    pub(crate) transfer_summary: TransferQueueSummaryDto,
    pub(crate) transfer_jobs: Vec<TransferJobDto>,
    pub(crate) transfers_feedback: Option<Result<String, String>>,
    // Bidirectional Sync state (Stage 05)
    pub(crate) sync_status: SyncStatusDto,
    pub(crate) sync_feedback: Option<Result<String, String>>,
    // Bounded Cache & Offline Pinning state (Stage 06)
    pub(crate) cache_usage: CacheUsageDto,
    pub(crate) pinned_items: Vec<PinnedItemDto>,
    pub(crate) offline_feedback: Option<Result<String, String>>,
    // FUSE3 Virtual Drive state (Stage 07)
    pub(crate) fuse_mounts: Vec<FuseMountStatusDto>,
    pub(crate) fuse_feedback: Option<Result<String, String>>,
}

impl DaemonSnapshot {
    // The daemon sorts active jobs first. Replace just that prefix when the
    // history is unchanged, or request a full refresh after a missed transition.
    fn apply_transfer_progress(
        &mut self,
        summary: TransferQueueSummaryDto,
        jobs: Vec<TransferJobDto>,
    ) -> bool {
        let total = summary.active_count
            + summary.queued_count
            + summary.paused_count
            + summary.completed_count
            + summary.failed_count
            + summary.cancelled_count;
        if jobs.len() as u64 == total {
            self.transfer_jobs = jobs;
        } else {
            let current = &self.transfer_summary;
            if self.transfer_jobs.len() as u64 != total
                || jobs.len() as u64 != summary.active_count
                || current.active_count != summary.active_count
                || current.queued_count != summary.queued_count
                || current.paused_count != summary.paused_count
                || current.failed_count != summary.failed_count
                || current.cancelled_count != summary.cancelled_count
                || jobs.iter().any(|j| {
                    j.state != "active"
                        || !self.transfer_jobs[..jobs.len()]
                            .iter()
                            .any(|old| old.job_id == j.job_id && old.account_id == j.account_id)
                })
            {
                return false;
            }
            for (old, new) in self.transfer_jobs.iter_mut().zip(jobs) {
                *old = new;
            }
        }
        self.transfer_summary = summary;
        true
    }

    fn select_files_account(&mut self, account: &str) {
        if self.files_account.as_deref() == Some(account) {
            return;
        }
        self.files_account = Some(account.to_owned());
        self.file_items.clear();
        self.shared_drives.clear();
        self.selected_permissions.clear();
        self.selected_revisions.clear();
        self.files_feedback = None;
        self.inspector_file_id = None;
        self.pending_abuse_consent = None;
        self.pending_browser_fallback = None;
    }
}

/// Handle held by the `eframe::App` to inspect daemon snapshots and send commands.
#[derive(Debug)]
pub(crate) struct DbusBridge {
    snapshot: Arc<Mutex<DaemonSnapshot>>,
    command_tx: mpsc::UnboundedSender<DaemonCommand>,
    bus_name: String,
}

impl DbusBridge {
    #[cfg(test)]
    pub(crate) fn test_channel() -> (Self, mpsc::UnboundedReceiver<DaemonCommand>) {
        let (command_tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                snapshot: Arc::default(),
                command_tx,
                bus_name: String::new(),
            },
            rx,
        )
    }

    /// Spawns a single lightweight background thread running a `current_thread` Tokio runtime
    /// that talks to `clonedrived` over session D-Bus and wakes `egui` ONLY on state changes.
    pub(crate) fn spawn(ctx: egui::Context, bus_name: String) -> Self {
        let snapshot = Arc::new(Mutex::new(DaemonSnapshot::default()));
        let (command_tx, command_rx) = mpsc::unbounded_channel();

        let shared = Arc::clone(&snapshot);
        let worker_name = bus_name.clone();
        std::thread::Builder::new()
            .name("clonedrive-dbus-bridge".to_owned())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let Ok(rt) = runtime {
                    rt.block_on(run_dbus_loop(ctx, worker_name, shared, command_rx));
                }
            })
            .ok();

        Self {
            snapshot,
            command_tx,
            bus_name,
        }
    }

    /// A failed session connection terminates the worker, so a queued refresh alone cannot retry.
    pub(crate) fn reconnect(&mut self, ctx: &egui::Context) {
        if self.command_tx.is_closed() {
            *self = Self::spawn(ctx.clone(), self.bus_name.clone());
        } else {
            self.send(DaemonCommand::Refresh);
        }
    }

    /// Clones the latest daemon snapshot without blocking on IPC.
    pub(crate) fn snapshot(&self) -> DaemonSnapshot {
        self.snapshot
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Sends an asynchronous command to the D-Bus worker thread.
    pub(crate) fn send(&self, cmd: DaemonCommand) {
        if matches!(cmd, DaemonCommand::RemoveAccount { .. }) {
            // Mark the request before enqueueing, even if the worker is busy syncing.
            if let Ok(mut snapshot) = self.snapshot.lock() {
                if snapshot.removal == RemovalState::Pending {
                    return;
                }
                snapshot.removal = if self.command_tx.send(cmd).is_ok() {
                    RemovalState::Pending
                } else {
                    RemovalState::Failed
                };
            }
        } else {
            let _ = self.command_tx.send(cmd);
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn run_dbus_loop(
    ctx: egui::Context,
    bus_name: String,
    snapshot: Arc<Mutex<DaemonSnapshot>>,
    mut command_rx: mpsc::UnboundedReceiver<DaemonCommand>,
) {
    let connection = match zbus::Connection::session().await {
        Ok(conn) => conn,
        Err(err) => {
            update_snapshot(&snapshot, &ctx, |s| {
                s.connected = false;
                s.last_error = Some(format!("Session D-Bus unavailable: {err}"));
            });
            return;
        }
    };

    if let Some(prefers_dark) = read_portal_prefers_dark(&connection).await {
        update_snapshot(&snapshot, &ctx, |s| {
            s.system_prefers_dark = prefers_dark;
        });
    }

    let Ok(proxy) = connect_daemon_proxy_at(&connection, &bus_name).await else {
        update_snapshot(&snapshot, &ctx, |s| {
            s.connected = false;
            s.last_error = Some("Failed to create D-Bus proxy".to_owned());
        });
        return;
    };
    let files_proxy = connect_files_proxy_at(&connection, &bus_name).await.ok();
    let transfers_proxy = connect_transfers_proxy_at(&connection, &bus_name)
        .await
        .ok();
    let sync_proxy = connect_sync_proxy_at(&connection, &bus_name).await.ok();
    let offline_proxy = connect_offline_proxy_at(&connection, &bus_name).await.ok();
    let fuse_proxy = connect_fuse_proxy_at(&connection, &bus_name).await.ok();

    refresh_from_daemon(
        &proxy,
        transfers_proxy.as_ref(),
        sync_proxy.as_ref(),
        offline_proxy.as_ref(),
        fuse_proxy.as_ref(),
        &snapshot,
        &ctx,
    )
    .await;

    let mut status_stream = proxy.receive_status_changed().await.ok();
    let mut accounts_stream = proxy.receive_accounts_changed().await.ok();
    let mut transfer_stream = if let Some(ref tp) = transfers_proxy {
        tp.receive_transfer_progress().await.ok()
    } else {
        None
    };
    let mut sync_stream = if let Some(ref sp) = sync_proxy {
        sp.receive_sync_state_changed().await.ok()
    } else {
        None
    };
    let mut offline_stream = if let Some(ref op) = offline_proxy {
        op.receive_offline_state_changed().await.ok()
    } else {
        None
    };
    let mut fuse_stream = if let Some(ref fp) = fuse_proxy {
        fp.receive_fuse_mounts_changed().await.ok()
    } else {
        None
    };

    loop {
        tokio::select! {
            cmd = command_rx.recv() => {
                let Some(cmd) = cmd else {
                    break;
                };
                // Files1 returns only after commit. Keep receiving progress and pause
                // commands while the daemon owns the transfer.
                if matches!(&cmd, DaemonCommand::DownloadFile { .. }) {
                    let connection = connection.clone();
                    let bus_name = bus_name.clone();
                    let snapshot = Arc::clone(&snapshot);
                    let ctx = ctx.clone();
                    tokio::spawn(async move {
                        match connect_files_proxy_at(&connection, &bus_name).await {
                            Ok(files) => handle_file_command(&files, cmd, &snapshot, &ctx).await,
                            Err(e) => set_file_err(&snapshot, &ctx, e),
                        }
                    });
                    continue;
                }
                handle_command(
                    &proxy,
                    files_proxy.as_ref(),
                    transfers_proxy.as_ref(),
                    sync_proxy.as_ref(),
                    offline_proxy.as_ref(),
                    fuse_proxy.as_ref(),
                    cmd,
                    &snapshot,
                    &ctx,
                )
                .await;
            }
            signal_opt = async {
                if let Some(ref mut stream) = status_stream {
                    next_status_signal(stream).await
                } else {
                    std::future::pending().await
                }
            } => {
                if let Some(signal) = signal_opt {
                    if let Ok(args) = signal.args() {
                        let new_status = args.status;
                        update_snapshot(&snapshot, &ctx, |s| {
                            s.connected = true;
                            s.status = Some(new_status);
                            s.last_error = None;
                        });
                    }
                } else {
                    status_stream = None;
                }
            }
            acct_signal_opt = async {
                if let Some(ref mut stream) = accounts_stream {
                    next_accounts_signal(stream).await
                } else {
                    std::future::pending().await
                }
            } => {
                if let Some(signal) = acct_signal_opt {
                    if let Ok(args) = signal.args() {
                        let new_accounts = args.accounts;
                        update_snapshot(&snapshot, &ctx, |s| {
                            s.connected = true;
                            s.accounts = new_accounts;
                        });
                    }
                } else {
                    accounts_stream = None;
                }
            }
            xfer_signal_opt = async {
                if let Some(ref mut stream) = transfer_stream {
                    next_transfer_progress_signal(stream).await
                } else {
                    std::future::pending().await
                }
            } => {
                if let Some(signal) = xfer_signal_opt {
                    if let Ok(args) = signal.args() {
                        let new_summary = args.summary;
                        let new_jobs = args.jobs;
                        let mut refresh = false;
                        update_snapshot(&snapshot, &ctx, |s| {
                            s.connected = true;
                            refresh = !s.apply_transfer_progress(new_summary, new_jobs);
                        });
                        if refresh {
                            refresh_transfers(transfers_proxy.as_ref(), &snapshot, &ctx).await;
                        }
                    }
                } else {
                    transfer_stream = None;
                }
            }
            sync_signal_opt = async {
                if let Some(ref mut stream) = sync_stream {
                    next_sync_state_signal(stream).await
                } else {
                    std::future::pending().await
                }
            } => {
                if let Some(signal) = sync_signal_opt {
                    if let Ok(args) = signal.args() {
                        let new_sync = args.status;
                        // Reactive wakeup ONLY on real sync state changes (zero idle signals).
                        update_snapshot(&snapshot, &ctx, |s| {
                            s.connected = true;
                            s.sync_status = new_sync;
                        });
                    }
                } else {
                    sync_stream = None;
                }
            }
            offline_signal_opt = async {
                if let Some(ref mut stream) = offline_stream {
                    next_offline_state_signal(stream).await
                } else {
                    std::future::pending().await
                }
            } => {
                if let Some(signal) = offline_signal_opt {
                    if let Ok(args) = signal.args() {
                        let new_usage = args.usage;
                        let new_pinned = args.pinned_items;
                        update_snapshot(&snapshot, &ctx, |s| {
                            s.connected = true;
                            s.cache_usage = new_usage;
                            s.pinned_items = new_pinned;
                        });
                    }
                } else {
                    offline_stream = None;
                }
            }
            fuse_signal_opt = async {
                if let Some(ref mut stream) = fuse_stream {
                    next_fuse_mounts_signal(stream).await
                } else {
                    std::future::pending().await
                }
            } => {
                if let Some(signal) = fuse_signal_opt {
                    if let Ok(args) = signal.args() {
                        let new_mounts = args.mounts;
                        update_snapshot(&snapshot, &ctx, |s| {
                            s.connected = true;
                            s.fuse_mounts = new_mounts;
                        });
                    }
                } else {
                    fuse_stream = None;
                }
            }
        }
    }
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
async fn handle_command(
    proxy: &clonedrive_ipc::DaemonProxy<'_>,
    files: Option<&FilesProxy<'_>>,
    transfers: Option<&TransfersProxy<'_>>,
    sync: Option<&SyncProxy<'_>>,
    offline: Option<&OfflineProxy<'_>>,
    fuse: Option<&FuseProxy<'_>>,
    cmd: DaemonCommand,
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
) {
    match cmd {
        DaemonCommand::ChooseUpload { lang, reply } => {
            // Keep processing daemon signals while the desktop waits for user input.
            let ctx = ctx.clone();
            tokio::spawn(async move {
                let selection = crate::upload_picker::choose(lang).await;
                if reply.send(selection).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
        DaemonCommand::Refresh => {
            refresh_from_daemon(proxy, transfers, sync, offline, fuse, snapshot, ctx).await;
        }
        DaemonCommand::ReloadConfig => match proxy.reload_config().await {
            Ok(_) => {
                refresh_from_daemon(proxy, transfers, sync, offline, fuse, snapshot, ctx).await;
            }
            Err(err) => update_snapshot(snapshot, ctx, |s| {
                s.connected = false;
                s.last_error = Some(err.to_string());
            }),
        },
        DaemonCommand::StartLogin {
            auth_mode,
            client_id,
            client_secret,
        } => {
            update_snapshot(snapshot, ctx, |s| {
                s.removal = RemovalState::Idle;
                s.login_in_progress = true;
                s.login_feedback = None;
            });
            let result = proxy
                .start_login(&auth_mode, &client_id, client_secret.expose_secret())
                .await;
            match result {
                Ok(acct) => {
                    let msg = format!("{} <{}>", acct.display_name, acct.email);
                    update_snapshot(snapshot, ctx, |s| {
                        s.login_in_progress = false;
                        s.login_feedback = Some(Ok(msg));
                    });
                    refresh_from_daemon(proxy, transfers, sync, offline, fuse, snapshot, ctx).await;
                }
                Err(err) => {
                    update_snapshot(snapshot, ctx, |s| {
                        s.login_in_progress = false;
                        s.login_feedback = Some(Err(err.to_string()));
                    });
                }
            }
        }
        DaemonCommand::RemoveAccount {
            account_id,
            revoke_remote,
            delete_local_state,
        } => {
            let result = proxy
                .remove_account(&account_id, revoke_remote, delete_local_state)
                .await;
            // A failed cache purge may follow a successful unlink. Re-read membership
            // even on error and keep that outcome separate from sign-in feedback.
            refresh_from_daemon(proxy, transfers, sync, offline, fuse, snapshot, ctx).await;
            update_snapshot(snapshot, ctx, |s| {
                s.removal = if matches!(result, Ok(true)) {
                    RemovalState::Removed
                } else {
                    RemovalState::Failed
                };
            });
        }
        DaemonCommand::ClearFilePrompts => {
            update_snapshot(snapshot, ctx, |s| {
                s.pending_abuse_consent = None;
                s.pending_browser_fallback = None;
                s.files_feedback = None;
            });
        }
        DaemonCommand::PauseTransfers { account_id, job_id } => {
            if let Some(tp) = transfers {
                match tp.pause_transfers(&account_id, &job_id).await {
                    Ok(n) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.transfers_feedback = Some(Ok(format!("Paused {n} transfer(s)")));
                        });
                        refresh_transfers(transfers, snapshot, ctx).await;
                    }
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.transfers_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        DaemonCommand::ResumeTransfers { account_id, job_id } => {
            if let Some(tp) = transfers {
                match tp.resume_transfers(&account_id, &job_id).await {
                    Ok(n) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.transfers_feedback = Some(Ok(format!("Resumed {n} transfer(s)")));
                        });
                        refresh_transfers(transfers, snapshot, ctx).await;
                    }
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.transfers_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        DaemonCommand::CancelTransfer { account_id, job_id } => {
            if let Some(tp) = transfers {
                match tp.cancel_transfer(&account_id, &job_id).await {
                    Ok(true) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.transfers_feedback = Some(Ok("Transfer cancelled".to_owned()));
                        });
                        refresh_transfers(transfers, snapshot, ctx).await;
                    }
                    Ok(false) => update_snapshot(snapshot, ctx, |s| {
                        s.transfers_feedback =
                            Some(Err("Transfer could not be cancelled".to_owned()));
                    }),
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.transfers_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        DaemonCommand::SetBandwidthLimits {
            upload_kib_s,
            download_kib_s,
        } => {
            if let Some(tp) = transfers {
                match tp.set_bandwidth_limits(upload_kib_s, download_kib_s).await {
                    Ok(limits) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.transfer_summary.upload_limit_kib_s = limits.upload_limit_kib_s;
                            s.transfer_summary.download_limit_kib_s = limits.download_limit_kib_s;
                            s.transfers_feedback = Some(Ok(format!(
                                "Bandwidth limits updated (UL: {} KiB/s, DL: {} KiB/s)",
                                limits.upload_limit_kib_s, limits.download_limit_kib_s
                            )));
                        });
                    }
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.transfers_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        DaemonCommand::AddSyncRoot {
            account_id,
            drive_id,
            remote_folder_id,
            local_path,
            mode,
            exclude_rules,
            selected_subtrees,
        } => {
            if let Some(sp) = sync {
                match sp
                    .add_sync_root(
                        &account_id,
                        &drive_id,
                        &remote_folder_id,
                        &local_path,
                        &mode,
                        exclude_rules,
                        selected_subtrees,
                    )
                    .await
                {
                    Ok(root) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.sync_feedback =
                                Some(Ok(format!("Added sync folder '{}'", root.local_path)));
                        });
                        refresh_sync(sync, snapshot, ctx).await;
                    }
                    Err(err) => set_sync_err(snapshot, ctx, err),
                }
            } else {
                set_sync_err(snapshot, ctx, "Sync1 D-Bus proxy unavailable");
            }
        }
        DaemonCommand::RemoveSyncRoot {
            account_id,
            root_id,
        } => {
            if let Some(sp) = sync {
                match sp.remove_sync_root(&account_id, &root_id).await {
                    Ok(_) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.sync_feedback = Some(Ok(format!("Unlinked sync root '{root_id}'")));
                        });
                        refresh_sync(sync, snapshot, ctx).await;
                    }
                    Err(err) => set_sync_err(snapshot, ctx, err),
                }
            } else {
                set_sync_err(snapshot, ctx, "Sync1 D-Bus proxy unavailable");
            }
        }
        DaemonCommand::UpdateSyncRootConfig {
            account_id,
            root_id,
            mode,
            exclude_rules,
            selected_subtrees,
        } => {
            if let Some(sp) = sync {
                match sp
                    .update_sync_root_config(
                        &account_id,
                        &root_id,
                        &mode,
                        exclude_rules,
                        selected_subtrees,
                    )
                    .await
                {
                    Ok(root) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.sync_feedback =
                                Some(Ok(format!("Updated sync config for '{}'", root.local_path)));
                        });
                        refresh_sync(sync, snapshot, ctx).await;
                    }
                    Err(err) => set_sync_err(snapshot, ctx, err),
                }
            } else {
                set_sync_err(snapshot, ctx, "Sync1 D-Bus proxy unavailable");
            }
        }
        DaemonCommand::SetSyncPaused {
            account_id,
            root_id,
            paused,
        } => {
            if let Some(sp) = sync {
                match sp.set_sync_paused(&account_id, &root_id, paused).await {
                    Ok(n) => {
                        let verb = if paused { "Paused" } else { "Resumed" };
                        update_snapshot(snapshot, ctx, |s| {
                            s.sync_feedback = Some(Ok(format!("{verb} {n} sync root(s)")));
                        });
                        refresh_sync(sync, snapshot, ctx).await;
                    }
                    Err(err) => set_sync_err(snapshot, ctx, err),
                }
            } else {
                set_sync_err(snapshot, ctx, "Sync1 D-Bus proxy unavailable");
            }
        }
        DaemonCommand::ResolveConflict {
            account_id,
            conflict_id,
            resolution,
        } => {
            if let Some(sp) = sync {
                match sp
                    .resolve_conflict(&account_id, &conflict_id, &resolution)
                    .await
                {
                    Ok(true) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.sync_feedback = Some(Ok(format!("Resolved conflict ({resolution})")));
                        });
                        refresh_sync(sync, snapshot, ctx).await;
                    }
                    Ok(false) => set_sync_err(snapshot, ctx, "Conflict already resolved"),
                    Err(err) => set_sync_err(snapshot, ctx, err),
                }
            } else {
                set_sync_err(snapshot, ctx, "Sync1 D-Bus proxy unavailable");
            }
        }
        DaemonCommand::ConfirmMassDeletion {
            account_id,
            gate_id,
            confirm_delete,
        } => {
            if let Some(sp) = sync {
                match sp
                    .confirm_mass_deletion(&account_id, &gate_id, confirm_delete)
                    .await
                {
                    Ok(summary) => {
                        let msg = if confirm_delete {
                            format!(
                                "Confirmed mass deletion: {} trashed in cloud, {} removed locally",
                                summary.trashed_remote, summary.deleted_local
                            )
                        } else {
                            "Mass deletion cancelled; sync root paused to keep all files safe"
                                .to_owned()
                        };
                        update_snapshot(snapshot, ctx, |s| {
                            s.sync_feedback = Some(Ok(msg));
                        });
                        refresh_sync(sync, snapshot, ctx).await;
                    }
                    Err(err) => set_sync_err(snapshot, ctx, err),
                }
            } else {
                set_sync_err(snapshot, ctx, "Sync1 D-Bus proxy unavailable");
            }
        }
        DaemonCommand::LoadOfflineState => {
            refresh_offline(offline, snapshot, ctx).await;
        }
        DaemonCommand::SetOfflinePin {
            account_id,
            file_id,
            pinned,
        } => {
            if let Some(op) = offline {
                match op.set_offline_pin(&account_id, &file_id, pinned).await {
                    Ok(res) => {
                        let msg = if res.pinned {
                            format!(
                                "Pinned {} file(s) offline ({} hydration job(s) queued)",
                                res.affected_files, res.enqueued_jobs
                            )
                        } else {
                            format!(
                                "Removed offline pin from {} file(s) (cloud untouched)",
                                res.affected_files
                            )
                        };
                        update_snapshot(snapshot, ctx, |s| {
                            s.offline_feedback = Some(Ok(msg.clone()));
                            s.files_feedback = Some(Ok(msg));
                        });
                        refresh_offline(offline, snapshot, ctx).await;
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        update_snapshot(snapshot, ctx, |s| {
                            s.offline_feedback = Some(Err(msg.clone()));
                            s.files_feedback = Some(Err(msg));
                        });
                    }
                }
            }
        }
        DaemonCommand::RefreshPinned { account_id } => {
            if let Some(op) = offline {
                match op.refresh_pinned_items(&account_id).await {
                    Ok(n) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.offline_feedback = Some(Ok(format!(
                                "Checked pinned offline items ({n} update(s) queued)"
                            )));
                        });
                        refresh_offline(offline, snapshot, ctx).await;
                    }
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.offline_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        DaemonCommand::EvictCacheNow { account_id } => {
            if let Some(op) = offline {
                match op.evict_cache_now(&account_id).await {
                    Ok(reclaimed) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.offline_feedback = Some(Ok(format!(
                                "Reclaimed {reclaimed} bytes of unpinned cache (pinned & dirty preserved)"
                            )));
                        });
                        refresh_offline(offline, snapshot, ctx).await;
                    }
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.offline_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        DaemonCommand::MountFuse {
            account_id,
            mountpoint,
            read_only,
        } => {
            if let Some(fp) = fuse {
                match fp.mount_drive(&account_id, &mountpoint, read_only).await {
                    Ok(st) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.fuse_feedback =
                                Some(Ok(format!("Mounted {} ({})", st.mountpoint, st.mode)));
                        });
                        if let Ok(mounts) = fp.list_mounts().await {
                            update_snapshot(snapshot, ctx, |s| s.fuse_mounts = mounts);
                        }
                    }
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.fuse_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        DaemonCommand::UnmountFuse { account_id } => {
            if let Some(fp) = fuse {
                match fp.unmount_drive(&account_id).await {
                    Ok(_) => {
                        update_snapshot(snapshot, ctx, |s| {
                            s.fuse_feedback = Some(Ok("Unmounted virtual drive".to_owned()));
                        });
                        if let Ok(mounts) = fp.list_mounts().await {
                            update_snapshot(snapshot, ctx, |s| s.fuse_mounts = mounts);
                        }
                    }
                    Err(err) => update_snapshot(snapshot, ctx, |s| {
                        s.fuse_feedback = Some(Err(err.to_string()));
                    }),
                }
            }
        }
        file_cmd => {
            let Some(fp) = files else {
                update_snapshot(snapshot, ctx, |s| {
                    if let DaemonCommand::LoadQuota { account_id, .. } = file_cmd {
                        s.quota = Some((account_id, None));
                    } else {
                        s.files_feedback = Some(Err("Files1 D-Bus proxy unavailable".to_owned()));
                    }
                });
                return;
            };
            handle_file_command(fp, file_cmd, snapshot, ctx).await;
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn handle_file_command(
    files: &FilesProxy<'_>,
    cmd: DaemonCommand,
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
) {
    match cmd {
        DaemonCommand::LoadQuota {
            account_id,
            refresh,
        } => {
            let quota = files.get_quota(&account_id, refresh).await.ok();
            update_snapshot(snapshot, ctx, |s| s.quota = Some((account_id, quota)));
        }
        DaemonCommand::LoadSharedDrives {
            account_id,
            refresh,
        } => {
            update_snapshot(snapshot, ctx, |s| s.select_files_account(&account_id));
            match files.list_shared_drives(&account_id, refresh).await {
                Ok(drives) => update_snapshot(snapshot, ctx, |s| s.shared_drives = drives),
                Err(err) => update_snapshot(snapshot, ctx, |s| {
                    s.files_feedback = Some(Err(err.to_string()));
                }),
            }
        }
        DaemonCommand::LoadFolder {
            account_id,
            drive_id,
            folder_id,
            refresh,
        } => {
            update_snapshot(snapshot, ctx, |s| s.files_loading = true);
            match files
                .list_folder(&account_id, &drive_id, &folder_id, refresh)
                .await
            {
                Ok(items) => update_snapshot(snapshot, ctx, |s| {
                    s.files_loading = false;
                    s.file_items = items;
                    s.files_feedback = None;
                }),
                Err(err) => update_snapshot(snapshot, ctx, |s| {
                    s.files_loading = false;
                    s.files_feedback = Some(Err(err.to_string()));
                }),
            }
        }
        DaemonCommand::LoadView {
            account_id,
            view_kind,
            refresh,
        } => {
            update_snapshot(snapshot, ctx, |s| s.files_loading = true);
            match files.list_view(&account_id, &view_kind, refresh).await {
                Ok(items) => update_snapshot(snapshot, ctx, |s| {
                    s.files_loading = false;
                    s.file_items = items;
                    s.files_feedback = None;
                }),
                Err(err) => update_snapshot(snapshot, ctx, |s| {
                    s.files_loading = false;
                    s.files_feedback = Some(Err(err.to_string()));
                }),
            }
        }
        DaemonCommand::SearchFiles {
            account_id,
            query,
            local_only,
        } => {
            update_snapshot(snapshot, ctx, |s| s.files_loading = true);
            match files.search_files(&account_id, &query, local_only).await {
                Ok(items) => update_snapshot(snapshot, ctx, |s| {
                    s.files_loading = false;
                    s.file_items = items;
                }),
                Err(err) => update_snapshot(snapshot, ctx, |s| {
                    s.files_loading = false;
                    s.files_feedback = Some(Err(err.to_string()));
                }),
            }
        }
        DaemonCommand::CreateFolder {
            account_id,
            parent_id,
            name,
        } => match files.create_folder(&account_id, &parent_id, &name).await {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                s.file_items.push(node.clone());
                s.files_feedback = Some(Ok(format!("Created folder '{}'", node.name)));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::RenameFile {
            account_id,
            file_id,
            new_name,
        } => match files.rename_file(&account_id, &file_id, &new_name).await {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                upsert_item(&mut s.file_items, node.clone());
                s.files_feedback = Some(Ok(format!("Renamed to '{}'", node.name)));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::MoveFile {
            account_id,
            file_id,
            target_parent_id,
        } => match files
            .move_file(&account_id, &file_id, &target_parent_id)
            .await
        {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                s.file_items.retain(|it| it.file_id != node.file_id);
                s.files_feedback = Some(Ok(format!("Moved '{}'", node.name)));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::CopyFile {
            account_id,
            file_id,
            target_parent_id,
            new_name,
        } => match files
            .copy_file(&account_id, &file_id, &target_parent_id, &new_name)
            .await
        {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                s.file_items.push(node.clone());
                s.files_feedback = Some(Ok(format!("Copied as '{}'", node.name)));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::SetStarred {
            account_id,
            file_id,
            starred,
        } => match files.set_starred(&account_id, &file_id, starred).await {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                upsert_item(&mut s.file_items, node);
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::TrashFile {
            account_id,
            file_id,
        } => match files.trash_file(&account_id, &file_id).await {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                s.file_items.retain(|it| it.file_id != node.file_id);
                s.files_feedback = Some(Ok(format!("Moved '{}' to Trash", node.name)));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::RestoreFile {
            account_id,
            file_id,
        } => match files.restore_file(&account_id, &file_id).await {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                s.file_items.retain(|it| it.file_id != node.file_id);
                s.files_feedback = Some(Ok(format!("Restored '{}'", node.name)));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::DeletePermanent {
            account_id,
            file_id,
            confirmed_trash_delete,
        } => match files
            .delete_permanent(&account_id, &file_id, confirmed_trash_delete)
            .await
        {
            Ok(_) => update_snapshot(snapshot, ctx, |s| {
                s.file_items.retain(|it| it.file_id != file_id);
                s.files_feedback = Some(Ok("Permanently deleted from Trash".to_owned()));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::LoadInspector {
            account_id,
            file_id,
        } => {
            let perms = files
                .list_permissions(&account_id, &file_id)
                .await
                .unwrap_or_default();
            let revs = files
                .list_revisions(&account_id, &file_id)
                .await
                .unwrap_or_default();
            update_snapshot(snapshot, ctx, |s| {
                s.inspector_file_id = Some(file_id);
                s.selected_permissions = perms;
                s.selected_revisions = revs;
            });
        }
        DaemonCommand::CreatePermission {
            account_id,
            file_id,
            role,
            perm_type,
            email_or_domain,
            enforce_expansive_access,
        } => match files
            .create_permission(
                &account_id,
                &file_id,
                &role,
                &perm_type,
                &email_or_domain,
                enforce_expansive_access,
            )
            .await
        {
            Ok(perm) => update_snapshot(snapshot, ctx, |s| {
                s.selected_permissions.push(perm);
                s.files_feedback = Some(Ok("Permission added".to_owned()));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::UpdatePermission {
            account_id,
            file_id,
            permission_id,
            role,
        } => match files
            .update_permission(&account_id, &file_id, &permission_id, &role)
            .await
        {
            Ok(updated) => update_snapshot(snapshot, ctx, |s| {
                if let Some(slot) = s
                    .selected_permissions
                    .iter_mut()
                    .find(|p| p.permission_id == updated.permission_id)
                {
                    *slot = updated;
                }
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::DeletePermission {
            account_id,
            file_id,
            permission_id,
        } => match files
            .delete_permission(&account_id, &file_id, &permission_id)
            .await
        {
            Ok(_) => update_snapshot(snapshot, ctx, |s| {
                s.selected_permissions
                    .retain(|p| p.permission_id != permission_id);
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::OpenInBrowser {
            account_id,
            file_id,
        } => match files.open_in_browser(&account_id, &file_id).await {
            Ok(url) => update_snapshot(snapshot, ctx, |s| {
                s.files_feedback = Some(Ok(format!("Opened {url}")));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::ExportWorkspace {
            account_id,
            file_id,
            export_mime,
            dest_path,
        } => match files
            .export_workspace_file(&account_id, &file_id, &export_mime, &dest_path)
            .await
        {
            Ok(outcome) if outcome.exported => update_snapshot(snapshot, ctx, |s| {
                s.pending_browser_fallback = None;
                s.files_feedback = Some(Ok(outcome.message));
            }),
            Ok(outcome) => update_snapshot(snapshot, ctx, |s| {
                s.pending_browser_fallback =
                    Some((outcome.fallback_web_url, outcome.message.clone()));
                s.files_feedback = Some(Err(outcome.message));
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        DaemonCommand::DownloadFile {
            account_id,
            file_id,
            dest_path,
            acknowledge_abuse,
        } => {
            let result = files
                .download_file(&account_id, &file_id, &dest_path, acknowledge_abuse)
                .await;
            update_snapshot(snapshot, ctx, |s| {
                if s.files_account
                    .as_ref()
                    .is_some_and(|active| *active != account_id)
                {
                    return;
                }
                s.files_feedback = Some(match result {
                    Ok(dl) if dl.downloaded => {
                        s.pending_abuse_consent = None;
                        Ok(format!("Saved to {}", dl.output_path))
                    }
                    Ok(dl) => {
                        if dl.requires_abuse_consent {
                            s.pending_abuse_consent = Some((file_id, dest_path));
                        }
                        Err(dl.message)
                    }
                    Err(e) => Err(e.to_string()),
                });
            });
        }
        DaemonCommand::UploadFile {
            lang,
            account_id,
            parent_id,
            local_path,
        } => match files
            .upload_file(&account_id, &parent_id, &local_path)
            .await
        {
            Ok(node) => update_snapshot(snapshot, ctx, |s| {
                let message = clonedrive_core::t(lang, clonedrive_core::TextKey::UploadComplete);
                s.files_feedback = Some(Ok(message.replace("{name}", &node.name)));
                s.file_items.push(node);
            }),
            Err(err) => set_file_err(snapshot, ctx, err),
        },
        _ => {}
    }
}

fn upsert_item(items: &mut Vec<DriveNodeDto>, node: DriveNodeDto) {
    if let Some(existing) = items.iter_mut().find(|it| it.file_id == node.file_id) {
        *existing = node;
    } else {
        items.push(node);
    }
}

fn set_file_err(
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
    err: impl std::fmt::Display,
) {
    let msg = err.to_string();
    update_snapshot(snapshot, ctx, |s| {
        s.files_feedback = Some(Err(msg));
    });
}

fn set_sync_err(
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
    err: impl std::fmt::Display,
) {
    let msg = err.to_string();
    update_snapshot(snapshot, ctx, |s| {
        s.sync_feedback = Some(Err(msg));
    });
}

async fn next_status_signal(
    stream: &mut clonedrive_ipc::StatusChangedStream,
) -> Option<clonedrive_ipc::StatusChanged> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

async fn next_accounts_signal(
    stream: &mut clonedrive_ipc::AccountsChangedStream,
) -> Option<clonedrive_ipc::AccountsChanged> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

async fn next_transfer_progress_signal(
    stream: &mut TransferProgressStream,
) -> Option<TransferProgress> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

async fn next_sync_state_signal(stream: &mut SyncStateChangedStream) -> Option<SyncStateChanged> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

async fn refresh_sync(
    sync: Option<&SyncProxy<'_>>,
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
) {
    let Some(sp) = sync else {
        return;
    };
    if let Ok(sync_status) = sp.get_sync_status("").await {
        update_snapshot(snapshot, ctx, |s| {
            s.sync_status = sync_status;
        });
    }
}

async fn refresh_transfers(
    transfers: Option<&TransfersProxy<'_>>,
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
) {
    let Some(tp) = transfers else {
        return;
    };
    if let (Ok(summary), Ok(jobs)) = (
        tp.get_transfer_summary().await,
        tp.list_transfers("", "").await,
    ) {
        update_snapshot(snapshot, ctx, |s| {
            s.transfer_summary = summary;
            s.transfer_jobs = jobs;
        });
    }
}

async fn next_offline_state_signal(
    stream: &mut OfflineStateChangedStream,
) -> Option<OfflineStateChanged> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

async fn refresh_offline(
    offline: Option<&OfflineProxy<'_>>,
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
) {
    let Some(op) = offline else {
        return;
    };
    if let (Ok(usage), Ok(pinned)) = (op.get_cache_usage("").await, op.list_pinned_items("").await)
    {
        update_snapshot(snapshot, ctx, |s| {
            s.cache_usage = usage;
            s.pinned_items = pinned;
        });
    }
}

async fn next_fuse_mounts_signal(
    stream: &mut FuseMountsChangedStream,
) -> Option<FuseMountsChanged> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

#[allow(clippy::too_many_arguments)]
async fn refresh_from_daemon(
    proxy: &clonedrive_ipc::DaemonProxy<'_>,
    transfers: Option<&TransfersProxy<'_>>,
    sync: Option<&SyncProxy<'_>>,
    offline: Option<&OfflineProxy<'_>>,
    fuse: Option<&FuseProxy<'_>>,
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
) {
    match (proxy.get_status().await, proxy.get_version().await) {
        (Ok(status), Ok(version)) => {
            let accounts = match proxy.list_accounts().await {
                Ok(accounts) => accounts,
                Err(error) => {
                    update_snapshot(snapshot, ctx, |s| {
                        s.connected = false;
                        s.last_error = Some(error.to_string());
                    });
                    return;
                }
            };
            let (summary, jobs) = if let Some(tp) = transfers {
                (
                    tp.get_transfer_summary().await.unwrap_or_default(),
                    tp.list_transfers("", "").await.unwrap_or_default(),
                )
            } else {
                (TransferQueueSummaryDto::default(), Vec::new())
            };
            let sync_status = if let Some(sp) = sync {
                sp.get_sync_status("").await.unwrap_or_default()
            } else {
                SyncStatusDto::default()
            };
            let (cache_usage, pinned_items) = if let Some(op) = offline {
                (
                    op.get_cache_usage("").await.unwrap_or_default(),
                    op.list_pinned_items("").await.unwrap_or_default(),
                )
            } else {
                (CacheUsageDto::default(), Vec::new())
            };
            let fuse_mounts = if let Some(fp) = fuse {
                fp.list_mounts().await.unwrap_or_default()
            } else {
                Vec::new()
            };
            update_snapshot(snapshot, ctx, |s| {
                s.connected = true;
                s.status = Some(status);
                s.version = Some(version);
                s.accounts = accounts;
                s.transfer_summary = summary;
                s.transfer_jobs = jobs;
                s.sync_status = sync_status;
                s.cache_usage = cache_usage;
                s.pinned_items = pinned_items;
                s.fuse_mounts = fuse_mounts;
                s.last_error = None;
            });
        }
        (Err(err), _) | (_, Err(err)) => {
            update_snapshot(snapshot, ctx, |s| {
                s.connected = false;
                s.status = None;
                s.version = None;
                s.accounts.clear();
                s.last_error = Some(err.to_string());
            });
        }
    }
}

fn update_snapshot(
    snapshot: &Arc<Mutex<DaemonSnapshot>>,
    ctx: &egui::Context,
    mutate: impl FnOnce(&mut DaemonSnapshot),
) {
    if let Ok(mut guard) = snapshot.lock() {
        mutate(&mut guard);
        guard.files_revision = guard.files_revision.wrapping_add(1);
    }
    ctx.request_repaint();
}

async fn read_portal_prefers_dark(connection: &zbus::Connection) -> Option<bool> {
    if let Ok(reply) = connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.freedesktop.appearance", "color-scheme"),
        )
        .await
        && let Ok(val) = reply.body().deserialize::<zbus::OwnedVariant>()
        && let Ok(scheme) = u32::try_from(val)
    {
        return Some(scheme == 1);
    }

    None
}

#[cfg(test)]
mod account_tests {
    use super::*;

    #[test]
    fn active_progress_preserves_history_and_detects_missed_changes() {
        use crate::transfers_view::build_four_concurrent_transfers_bench as fixture;
        let mut snapshot = DaemonSnapshot::default();
        let (mut summary, mut jobs) = fixture(1, 10);
        let mut past = fixture(10, 10).1.remove(0);
        past.job_id = "history".into();
        jobs.push(past.clone());
        summary.completed_count = 1;
        assert!(snapshot.apply_transfer_progress(summary.clone(), jobs));
        let (_, mut update) = fixture(2, 10);
        assert!(snapshot.apply_transfer_progress(summary.clone(), update.clone()));
        assert_eq!(snapshot.transfer_jobs[..4], update);
        assert_eq!(snapshot.transfer_jobs[4], past);
        update[0].account_id = "other".into();
        assert!(!snapshot.apply_transfer_progress(summary, update));
        assert_eq!(snapshot.transfer_jobs[4], past);
    }

    #[test]
    fn removal_reports_a_closed_worker_and_ignores_duplicate_requests() {
        let (bridge, mut commands) = DbusBridge::test_channel();
        let request = DaemonCommand::RemoveAccount {
            account_id: "example".into(),
            revoke_remote: false,
            delete_local_state: false,
        };
        bridge.send(request.clone());
        bridge.send(request.clone());
        assert_eq!(bridge.snapshot().removal, RemovalState::Pending);
        assert!(commands.try_recv().is_ok());
        assert!(commands.try_recv().is_err());

        let (closed, receiver) = DbusBridge::test_channel();
        drop(receiver);
        closed.send(request);
        assert_eq!(closed.snapshot().removal, RemovalState::Failed);
        assert!(closed.snapshot().login_feedback.is_none());
    }

    #[test]
    fn switching_accounts_clears_private_file_state_and_pending_prompts() {
        let mut snapshot = DaemonSnapshot {
            files_account: Some("first".to_owned()),
            inspector_file_id: Some("selected".to_owned()),
            pending_abuse_consent: Some(("id".to_owned(), "destination".to_owned())),
            pending_browser_fallback: Some(("id".to_owned(), "url".to_owned())),
            files_feedback: Some(Ok("previous account".to_owned())),
            ..Default::default()
        };
        snapshot.select_files_account("first");
        assert!(snapshot.inspector_file_id.is_some());
        snapshot.select_files_account("second");
        assert!(snapshot.inspector_file_id.is_none());
        assert!(snapshot.pending_browser_fallback.is_none());
        assert!(snapshot.pending_abuse_consent.is_none());
        assert!(snapshot.files_feedback.is_none());
    }
}
