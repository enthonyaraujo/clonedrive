use crate::orchestrator::{AccountRuntime, MultiAccountOrchestrator};
use clonedrive_core::{AccountId, AppConfig, FileId, JobId};
use clonedrive_ipc::{
    BandwidthLimitsDto, TRANSFERS_OBJECT_PATH, TransferJobDto, TransferQueueSummaryDto,
};
use clonedrive_storage::{
    CacheEntryRecord, DEFAULT_SPARSE_BLOCK_SIZE, SparseHydrationMap, TransferDirection,
    TransferJobRecord, TransferJobState, TransferPriority, compute_file_sha256,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type LiveSpeeds = Arc<Mutex<HashMap<JobId, (u64, Instant)>>>;
use tokio::sync::{Notify, mpsc};
use zbus::fdo;
use zbus::object_server::SignalEmitter;

/// Minimum spacing between batched `TransferProgress` D-Bus signal emissions (`<= 10 Hz`, `T4.3`).
pub const PROGRESS_SIGNAL_MIN_INTERVAL: Duration = Duration::from_millis(100);

/// D-Bus implementation of `org.clonedrive.Transfers1` at `/org/clonedrive/Transfers`.
///
/// Strictly separates durable SQLite queue management from background streaming transfer execution
/// and coalesces `TransferProgress` signals to `<= 10 Hz` ONLY when transfers are active or
/// changing state (strictly zero D-Bus signals when idle).
#[derive(Debug, Clone)]
pub struct TransfersService {
    orchestrator: Arc<MultiAccountOrchestrator>,
    config_path: PathBuf,
    config: Arc<Mutex<AppConfig>>,
    live_speeds: LiveSpeeds,
    change_notify: Arc<Notify>,
    wake_tx: mpsc::UnboundedSender<AccountId>,
}

impl TransfersService {
    /// Creates a new `TransfersService` and spawns its background queue scheduler.
    pub fn new(
        orchestrator: Arc<MultiAccountOrchestrator>,
        config_path: PathBuf,
        config: Arc<Mutex<AppConfig>>,
    ) -> Self {
        let live_speeds = Arc::new(Mutex::new(HashMap::new()));
        let change_notify = Arc::new(Notify::new());
        let (wake_tx, wake_rx) = mpsc::unbounded_channel();

        spawn_transfer_scheduler(
            Arc::clone(&orchestrator),
            Arc::clone(&live_speeds),
            Arc::clone(&change_notify),
            wake_rx,
        );

        Self {
            orchestrator,
            config_path,
            config,
            live_speeds,
            change_notify,
            wake_tx,
        }
    }

    /// Triggers background execution for any recovered queued jobs across bootstrapped accounts.
    pub async fn wake_all_accounts(&self) {
        for rt in self.orchestrator.all_runtimes().await {
            let _ = self.wake_tx.send(rt.account_id);
        }
    }

    /// Wakes the background transfer scheduler immediately for one account (e.g., after offline pin enqueue).
    pub fn wake_account(&self, account_id: AccountId) {
        let _ = self.wake_tx.send(account_id);
        self.change_notify.notify_one();
    }

    /// Spawns the reactive `<= 10 Hz` batched `TransferProgress` D-Bus signal emitter.
    ///
    /// Sleeps indefinitely when the queue is idle (zero timers, zero D-Bus traffic, zero GUI wakeups).
    pub fn spawn_signal_emitter(
        &self,
        connection: zbus::Connection,
    ) -> tokio::task::JoinHandle<()> {
        let service = self.clone();
        let mut progress_rx = self.orchestrator.transfer_engine().subscribe_progress();
        let live_speeds = Arc::clone(&self.live_speeds);
        let notify = Arc::clone(&self.change_notify);

        tokio::spawn(async move {
            let Ok(obj_path) = zbus::ObjectPath::try_from(TRANSFERS_OBJECT_PATH) else {
                return;
            };
            let Ok(iface_ref) = connection
                .object_server()
                .interface::<_, TransfersService>(&obj_path)
                .await
            else {
                tracing::warn!("TransfersService interface not registered on object server");
                return;
            };

            loop {
                let mut full = false;
                // Strictly reactive wait: sleep with ZERO CPU wakeups while idle.
                tokio::select! {
                    ev = progress_rx.recv() => {
                        match ev {
                            Ok(event) => {
                                full |= event.state != TransferJobState::Active || event.speed_bytes_per_sec == 0;
                                record_live_speed(&live_speeds, event.job_id, event.state, event.speed_bytes_per_sec);
                            },
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => { full = true; }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    () = notify.notified() => { full = true; }
                }

                // Coalesce any burst of events within a 100 ms window (guarantees <= 10 Hz).
                let window_end = tokio::time::Instant::now() + PROGRESS_SIGNAL_MIN_INTERVAL;
                loop {
                    let remaining =
                        window_end.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    tokio::select! {
                        ev = progress_rx.recv() => {
                            match ev {
                                Ok(event) => {
                                full |= event.state != TransferJobState::Active || event.speed_bytes_per_sec == 0;
                                record_live_speed(&live_speeds, event.job_id, event.state, event.speed_bytes_per_sec);
                            },
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => { full = true; }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        }
                        () = notify.notified() => { full = true; }
                        () = tokio::time::sleep(remaining) => break,
                    }
                }

                // Send active rows during steady progress. Every transition
                // and lagged receiver gets a complete snapshot for resynchronization.
                let (summary, jobs) = service
                    .collect_snapshot("", if full { "" } else { "active" })
                    .await;
                let emitter = iface_ref.signal_emitter();
                if let Err(err) = TransfersService::transfer_progress(emitter, summary, jobs).await
                {
                    tracing::debug!(error = %err, "failed to emit TransferProgress signal");
                }
            }
        })
    }

    async fn resolve_runtime(
        &self,
        account_id_raw: &str,
    ) -> Result<Arc<AccountRuntime>, fdo::Error> {
        let id: AccountId = account_id_raw
            .parse()
            .map_err(|e| fdo::Error::InvalidArgs(format!("invalid account_id: {e}")))?;
        self.orchestrator
            .runtime_for(id)
            .await
            .ok_or_else(|| fdo::Error::Failed(format!("account '{account_id_raw}' is not active")))
    }

    async fn collect_snapshot(
        &self,
        account_filter: &str,
        state_filter: &str,
    ) -> (TransferQueueSummaryDto, Vec<TransferJobDto>) {
        let engine = self.orchestrator.transfer_engine();
        let mut summary = TransferQueueSummaryDto {
            upload_limit_kib_s: engine.upload_limit_kib_s(),
            download_limit_kib_s: engine.download_limit_kib_s(),
            network_online: engine.network_is_online(),
            ..TransferQueueSummaryDto::default()
        };

        let speeds = self
            .live_speeds
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        let parsed_filter_account = if account_filter.trim().is_empty() {
            None
        } else {
            account_filter.parse::<AccountId>().ok()
        };
        let state_norm = state_filter.trim().to_ascii_lowercase();
        let mut all_dtos = Vec::new();

        for rt in self.orchestrator.all_runtimes().await {
            if let Some(target_acct) = parsed_filter_account
                && rt.account_id != target_acct
            {
                continue;
            }
            let records = {
                let Ok(db) = rt.state_db.lock() else {
                    continue;
                };
                let filter = TransferJobState::parse(&state_norm).ok();
                if filter.is_some() {
                    for (state, count) in db.transfer_state_counts().unwrap_or_default() {
                        match state {
                            TransferJobState::Active => summary.active_count += count,
                            TransferJobState::Queued => summary.queued_count += count,
                            TransferJobState::Paused => summary.paused_count += count,
                            TransferJobState::Completed => summary.completed_count += count,
                            TransferJobState::Failed => summary.failed_count += count,
                            TransferJobState::Cancelled => summary.cancelled_count += count,
                        }
                    }
                }
                db.list_transfer_jobs(filter).unwrap_or_default()
            };

            for rec in records {
                let speed = if rec.state == TransferJobState::Active {
                    speeds
                        .get(&rec.job_id)
                        .filter(|(_, at)| at.elapsed() < Duration::from_secs(3))
                        .map_or(0, |(speed, _)| *speed)
                } else {
                    0
                };
                if state_norm.is_empty() || state_norm == "all" {
                    match rec.state {
                        TransferJobState::Active => {
                            summary.active_count += 1;
                        }
                        TransferJobState::Queued => summary.queued_count += 1,
                        TransferJobState::Paused => summary.paused_count += 1,
                        TransferJobState::Completed => summary.completed_count += 1,
                        TransferJobState::Failed => summary.failed_count += 1,
                        TransferJobState::Cancelled => summary.cancelled_count += 1,
                    }
                }
                if rec.state == TransferJobState::Active {
                    summary.total_bytes_active =
                        summary.total_bytes_active.saturating_add(rec.total_bytes);
                    summary.transferred_bytes_active = summary
                        .transferred_bytes_active
                        .saturating_add(rec.transferred_bytes);
                    summary.aggregate_speed_bytes_per_sec =
                        summary.aggregate_speed_bytes_per_sec.saturating_add(speed);
                }
                let include = state_norm.is_empty()
                    || state_norm == "all"
                    || rec.state.as_str() == state_norm;
                if include {
                    all_dtos.push(record_to_dto(rt.account_id, &rec, speed));
                }
            }
        }

        // Order active first, then queued/paused by priority desc, then recent updates first.
        all_dtos.sort_by(|a, b| {
            state_rank(&a.state)
                .cmp(&state_rank(&b.state))
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });

        (summary, all_dtos)
    }
}

#[zbus::interface(name = "org.clonedrive.Transfers1")]
impl TransfersService {
    async fn list_transfers(
        &self,
        account_id: &str,
        state_filter: &str,
    ) -> fdo::Result<Vec<TransferJobDto>> {
        let (_summary, jobs) = self.collect_snapshot(account_id, state_filter).await;
        Ok(jobs)
    }

    async fn get_transfer_summary(&self) -> fdo::Result<TransferQueueSummaryDto> {
        let (summary, _jobs) = self.collect_snapshot("", "active").await;
        Ok(summary)
    }

    async fn enqueue_upload(
        &self,
        account_id: &str,
        parent_id: &str,
        local_path: &str,
        priority: i32,
    ) -> fdo::Result<TransferJobDto> {
        let rt = self.resolve_runtime(account_id).await?;
        let path = Path::new(local_path);
        let meta = tokio::fs::metadata(path)
            .await
            .map_err(|e| fdo::Error::InvalidArgs(format!("cannot read local_path: {e}")))?;
        if !meta.is_file() {
            return Err(fdo::Error::InvalidArgs(
                "local_path must point to a regular file".to_owned(),
            ));
        }
        let remote_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("upload.bin")
            .to_owned();
        let parent = if parent_id.trim().is_empty() {
            "root".to_owned()
        } else {
            parent_id.to_owned()
        };

        let now = unix_now_secs();
        let rec = TransferJobRecord {
            job_id: JobId::new(),
            direction: TransferDirection::Upload,
            file_id: String::new(),
            local_path: local_path.to_owned(),
            total_bytes: meta.len(),
            transferred_bytes: 0,
            chunk_size: self.orchestrator.upload_chunk_size_bytes(),
            resumable_session_uri: None,
            expected_sha256: None,
            expected_md5: None,
            remote_parent_id: Some(parent),
            remote_name: Some(remote_name),
            mime_type: Some("application/octet-stream".to_owned()),
            is_workspace_doc: false,
            acknowledge_abuse: false,
            priority: TransferPriority::from_i32(priority),
            state: TransferJobState::Queued,
            attempt_count: 0,
            next_retry_at: None,
            last_error: None,
            created_at: now,
            updated_at: now,
        };

        {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".to_owned()))?;
            db.insert_transfer_job(&rec)
                .map_err(|e| fdo::Error::Failed(format!("failed to persist upload job: {e}")))?;
        }

        let _ = self.wake_tx.send(rt.account_id);
        self.change_notify.notify_one();
        Ok(record_to_dto(rt.account_id, &rec, 0))
    }

    async fn enqueue_download(
        &self,
        account_id: &str,
        file_id: &str,
        dest_path: &str,
        acknowledge_abuse: bool,
        priority: i32,
    ) -> fdo::Result<TransferJobDto> {
        let rt = self.resolve_runtime(account_id).await?;
        if file_id.trim().is_empty() || dest_path.trim().is_empty() {
            return Err(fdo::Error::InvalidArgs(
                "file_id and dest_path must not be empty".to_owned(),
            ));
        }

        // Best-effort metadata lookup to populate size, name, and expected SHA-256/MD5 checksums.
        let cached_meta = {
            let db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".to_owned()))?;
            FileId::new(file_id)
                .ok()
                .and_then(|fid| db.get_remote_node(&fid).ok().flatten())
        };
        let (remote_name, total_bytes, expected_sha256, expected_md5, is_workspace_doc) =
            if let Some(node) = cached_meta {
                let is_ws = node.mime_type.starts_with("application/vnd.google-apps.");
                (
                    Some(node.name),
                    node.size_bytes,
                    node.sha256_checksum,
                    node.md5_checksum,
                    is_ws,
                )
            } else if let Ok(file) = rt.drive.files_get(file_id).await {
                let is_ws = file.mime_type.starts_with("application/vnd.google-apps.");
                (
                    Some(file.name),
                    file.size.unwrap_or(0),
                    file.sha256_checksum,
                    file.md5_checksum,
                    is_ws,
                )
            } else {
                let fallback_name = Path::new(dest_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(ToOwned::to_owned);
                (fallback_name, 0, None, None, false)
            };

        let now = unix_now_secs();
        let rec = TransferJobRecord {
            job_id: JobId::new(),
            direction: TransferDirection::Download,
            file_id: file_id.to_owned(),
            local_path: dest_path.to_owned(),
            total_bytes,
            transferred_bytes: 0,
            chunk_size: self.orchestrator.upload_chunk_size_bytes(),
            resumable_session_uri: None,
            expected_sha256,
            expected_md5,
            remote_parent_id: None,
            remote_name,
            mime_type: None,
            is_workspace_doc,
            acknowledge_abuse,
            priority: TransferPriority::from_i32(priority),
            state: TransferJobState::Queued,
            attempt_count: 0,
            next_retry_at: None,
            last_error: None,
            created_at: now,
            updated_at: now,
        };

        {
            let mut db = rt
                .state_db
                .lock()
                .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".to_owned()))?;
            if let Some(owner) = db
                .open_download_at(dest_path)
                .map_err(|e| fdo::Error::Failed(e.to_string()))?
            {
                if owner.file_id == file_id {
                    return Ok(record_to_dto(rt.account_id, &owner, 0));
                }
                return Err(fdo::Error::Failed(
                    "download destination already in use".into(),
                ));
            }
            db.insert_transfer_job(&rec)
                .map_err(|e| fdo::Error::Failed(format!("failed to persist download job: {e}")))?;
        }

        let _ = self.wake_tx.send(rt.account_id);
        self.change_notify.notify_one();
        Ok(record_to_dto(rt.account_id, &rec, 0))
    }

    async fn pause_transfers(&self, account_id: &str, job_id: &str) -> fdo::Result<u64> {
        let engine = self.orchestrator.transfer_engine();
        let mut paused_total: u64 = 0;

        let runtimes = if account_id.trim().is_empty() {
            self.orchestrator.all_runtimes().await
        } else {
            vec![self.resolve_runtime(account_id).await?]
        };

        if job_id.trim().is_empty() {
            for rt in runtimes {
                let (active_ids, count) = {
                    let mut db = rt.state_db.lock().map_err(|_| {
                        fdo::Error::Failed("account state DB lock poisoned".to_owned())
                    })?;
                    let active_ids: Vec<JobId> = db
                        .list_transfer_jobs(Some(TransferJobState::Active))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|j| j.job_id)
                        .collect();
                    let count = db
                        .pause_all_open_transfers("Paused by user")
                        .map_err(|e| fdo::Error::Failed(format!("failed to pause queue: {e}")))?;
                    (active_ids, count)
                };
                for jid in active_ids {
                    engine.cancel_job(jid);
                }
                paused_total = paused_total.saturating_add(count as u64);
            }
        } else {
            let parsed_job = JobId::parse(job_id)
                .map_err(|e| fdo::Error::InvalidArgs(format!("invalid job_id: {e}")))?;
            for rt in runtimes {
                let found = {
                    let mut db = rt.state_db.lock().map_err(|_| {
                        fdo::Error::Failed("account state DB lock poisoned".to_owned())
                    })?;
                    if let Ok(Some(rec)) = db.get_transfer_job(parsed_job)
                        && matches!(
                            rec.state,
                            TransferJobState::Queued | TransferJobState::Active
                        )
                    {
                        let _ = db.mark_transfer_state(
                            parsed_job,
                            TransferJobState::Paused,
                            Some("Paused by user"),
                            rec.attempt_count,
                            None,
                        );
                        true
                    } else {
                        false
                    }
                };
                if found {
                    engine.cancel_job(parsed_job);
                    paused_total += 1;
                    break;
                }
            }
        }

        if paused_total > 0 {
            self.change_notify.notify_one();
        }
        Ok(paused_total)
    }

    async fn resume_transfers(&self, account_id: &str, job_id: &str) -> fdo::Result<u64> {
        let mut resumed_total: u64 = 0;

        let runtimes = if account_id.trim().is_empty() {
            self.orchestrator.all_runtimes().await
        } else {
            vec![self.resolve_runtime(account_id).await?]
        };

        if job_id.trim().is_empty() {
            for rt in runtimes {
                let count = {
                    let mut db = rt.state_db.lock().map_err(|_| {
                        fdo::Error::Failed("account state DB lock poisoned".to_owned())
                    })?;
                    db.resume_all_paused_transfers()
                        .map_err(|e| fdo::Error::Failed(format!("failed to resume queue: {e}")))?
                };
                if count > 0 {
                    resumed_total = resumed_total.saturating_add(count as u64);
                    let _ = self.wake_tx.send(rt.account_id);
                }
            }
        } else {
            let parsed_job = JobId::parse(job_id)
                .map_err(|e| fdo::Error::InvalidArgs(format!("invalid job_id: {e}")))?;
            for rt in runtimes {
                let resumed = {
                    let mut db = rt.state_db.lock().map_err(|_| {
                        fdo::Error::Failed("account state DB lock poisoned".to_owned())
                    })?;
                    if let Ok(Some(rec)) = db.get_transfer_job(parsed_job)
                        && matches!(
                            rec.state,
                            TransferJobState::Paused | TransferJobState::Failed
                        )
                    {
                        let _ = db.mark_transfer_state(
                            parsed_job,
                            TransferJobState::Queued,
                            None,
                            0,
                            None,
                        );
                        true
                    } else {
                        false
                    }
                };
                if resumed {
                    resumed_total += 1;
                    let _ = self.wake_tx.send(rt.account_id);
                    break;
                }
            }
        }

        if resumed_total > 0 {
            self.change_notify.notify_one();
        }
        Ok(resumed_total)
    }

    async fn cancel_transfer(&self, account_id: &str, job_id: &str) -> fdo::Result<bool> {
        let parsed_job = JobId::parse(job_id)
            .map_err(|e| fdo::Error::InvalidArgs(format!("invalid job_id: {e}")))?;
        let engine = self.orchestrator.transfer_engine();
        let runtimes = if account_id.trim().is_empty() {
            self.orchestrator.all_runtimes().await
        } else {
            vec![self.resolve_runtime(account_id).await?]
        };

        for rt in runtimes {
            let cancelled = {
                let mut db = rt
                    .state_db
                    .lock()
                    .map_err(|_| fdo::Error::Failed("account state DB lock poisoned".to_owned()))?;
                if let Ok(Some(rec)) = db.get_transfer_job(parsed_job)
                    && matches!(
                        rec.state,
                        TransferJobState::Queued
                            | TransferJobState::Active
                            | TransferJobState::Paused
                    )
                {
                    let _ = db.mark_transfer_state(
                        parsed_job,
                        TransferJobState::Cancelled,
                        Some("Cancelled by user"),
                        rec.attempt_count,
                        None,
                    );
                    true
                } else {
                    false
                }
            };
            if cancelled {
                engine.cancel_job(parsed_job);
                if let Ok(mut speeds) = self.live_speeds.lock() {
                    speeds.remove(&parsed_job);
                }
                self.change_notify.notify_one();
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn get_bandwidth_limits(&self) -> BandwidthLimitsDto {
        let engine = self.orchestrator.transfer_engine();
        BandwidthLimitsDto {
            upload_limit_kib_s: engine.upload_limit_kib_s(),
            download_limit_kib_s: engine.download_limit_kib_s(),
        }
    }

    fn set_bandwidth_limits(
        &self,
        upload_limit_kib_s: u64,
        download_limit_kib_s: u64,
    ) -> fdo::Result<BandwidthLimitsDto> {
        let engine = self.orchestrator.transfer_engine();
        engine.set_bandwidth_limits(upload_limit_kib_s, download_limit_kib_s);

        // Persist updated ceilings atomically to `config.toml`.
        {
            let mut cfg = self
                .config
                .lock()
                .map_err(|_| fdo::Error::Failed("config lock poisoned".to_owned()))?;
            cfg.transfers.upload_limit_kib_s = upload_limit_kib_s;
            cfg.transfers.download_limit_kib_s = download_limit_kib_s;
            if let Err(err) = cfg.save_atomic(&self.config_path) {
                tracing::warn!(error = %err, "failed to persist bandwidth limits to config.toml");
            }
        }

        self.change_notify.notify_one();
        Ok(BandwidthLimitsDto {
            upload_limit_kib_s,
            download_limit_kib_s,
        })
    }

    #[zbus(signal)]
    pub async fn transfer_progress(
        emitter: &SignalEmitter<'_>,
        summary: TransferQueueSummaryDto,
        jobs: Vec<TransferJobDto>,
    ) -> zbus::Result<()>;
}

fn claim_available_job(
    rt: &AccountRuntime,
    engine: &clonedrive_transfer_engine::TransferEngine,
    in_flight: &Mutex<HashMap<JobId, AccountId>>,
    done_tx: &mpsc::UnboundedSender<AccountId>,
) -> Option<TransferJobRecord> {
    let account_id = rt.account_id;
    let mut db = rt.state_db.lock().ok()?;
    let mut jobs = in_flight.lock().ok()?;
    let job = db.claim_next_queued_job(unix_now_secs()).ok()??;
    // A fast resume can be queued while the previous writer is flushing.
    // Restore the queue entry before releasing the DB lock. Scheduler jobs
    // wake us on completion. Direct Files1 jobs need a deferred wakeup.
    let owned = jobs.contains_key(&job.job_id);
    if owned || engine.is_running(job.job_id) {
        let _ = db.mark_transfer_state(
            job.job_id,
            TransferJobState::Queued,
            None,
            job.attempt_count,
            None,
        );
        if !owned {
            let wake = done_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let _ = wake.send(account_id);
            });
        }
        return None;
    }
    jobs.insert(job.job_id, account_id);
    Some(job)
}

fn spawn_transfer_scheduler(
    orchestrator: Arc<MultiAccountOrchestrator>,
    live_speeds: LiveSpeeds,
    change_notify: Arc<Notify>,
    mut wake_rx: mpsc::UnboundedReceiver<AccountId>,
) {
    tokio::spawn(async move {
        let in_flight: Arc<Mutex<HashMap<JobId, AccountId>>> = Arc::default();
        let (done_tx, mut done_rx) = mpsc::unbounded_channel::<AccountId>();

        let engine = orchestrator.transfer_engine();
        loop {
            let account_id = tokio::select! {
                biased;
                () = engine.shutting_down() => break,
                Some(id) = wake_rx.recv() => id,
                Some(id) = done_rx.recv() => id,
                else => break,
            };

            let Some(rt) = orchestrator.runtime_for(account_id).await else {
                continue;
            };
            if !engine.network_is_online() {
                continue;
            }

            // Count already claimed jobs too, including tasks that have not yet been polled.
            let claimed_count = in_flight.lock().map_or(0, |jobs| {
                jobs.values().filter(|&&owner| owner == account_id).count()
            });
            let max_slots = engine.download_slots(&rt.transfer_context(), claimed_count);
            for _ in 0..max_slots {
                let Some(job) = claim_available_job(&rt, &engine, &in_flight, &done_tx) else {
                    break;
                };
                let job_id = job.job_id;

                let engine_bg = Arc::clone(&engine);
                let ctx = rt.transfer_context();
                let blobs_dir = rt.paths.blobs_dir().to_path_buf();
                let state_db_bg = Arc::clone(&rt.state_db);
                let job_direction = job.direction;
                let job_file_id = job.file_id.clone();
                let job_local_path = job.local_path.clone();
                let in_flight_bg = Arc::clone(&in_flight);
                let live_speeds_bg = Arc::clone(&live_speeds);
                let notify_bg = Arc::clone(&change_notify);
                let done_tx_bg = done_tx.clone();

                tokio::spawn(async move {
                    let res = engine_bg.execute_job(&ctx, job).await;
                    match res {
                        Ok(_) => {
                            // If a download targeted this account's bounded cache `blobs/` directory
                            // (e.g., background `OfflinePin` hydration), commit verified SHA-256 &
                            // full hydration bitmap into `cache_entries` durably!
                            let dest_path = Path::new(&job_local_path);
                            if job_direction == TransferDirection::Download
                                && dest_path.starts_with(&blobs_dir)
                                && dest_path.exists()
                                && let Ok(sha256) = compute_file_sha256(dest_path)
                            {
                                let size_bytes =
                                    std::fs::metadata(dest_path).map_or(0, |m| m.len());
                                let bitmap = SparseHydrationMap::fully_hydrated(
                                    size_bytes,
                                    DEFAULT_SPARSE_BLOCK_SIZE,
                                )
                                .to_bytes();
                                if let Ok(mut db) = state_db_bg.lock() {
                                    let existing = db.get_cache_entry(&job_file_id).ok().flatten();
                                    let rec = CacheEntryRecord {
                                        file_id: job_file_id.clone(),
                                        blob_path: job_local_path.clone(),
                                        size_bytes,
                                        hydrated_bitmap: bitmap,
                                        pinned: existing.as_ref().is_some_and(|e| e.pinned),
                                        dirty: false,
                                        evicting: false,
                                        dirty_base_rev: existing.and_then(|e| e.dirty_base_rev),
                                        last_accessed_at: unix_now_secs(),
                                        verified_sha256: Some(sha256),
                                    };
                                    let _ = db.upsert_cache_entry(&rec);
                                }
                            }
                        }
                        Err(err) => {
                            tracing::debug!(%job_id, error = %err, "transfer job ended with error/state");
                        }
                    }
                    if let Ok(mut set) = in_flight_bg.lock() {
                        set.remove(&job_id);
                    }
                    if let Ok(mut speeds) = live_speeds_bg.lock() {
                        speeds.remove(&job_id);
                    }
                    notify_bg.notify_one();
                    let _ = done_tx_bg.send(account_id);
                });
            }
        }
    });
}

fn record_live_speed(live_speeds: &LiveSpeeds, job_id: JobId, state: TransferJobState, speed: u64) {
    if let Ok(mut map) = live_speeds.lock() {
        if state == TransferJobState::Active {
            map.insert(job_id, (speed, Instant::now()));
        } else {
            map.remove(&job_id);
        }
    }
}

fn record_to_dto(account_id: AccountId, rec: &TransferJobRecord, speed: u64) -> TransferJobDto {
    let name = rec
        .remote_name
        .clone()
        .or_else(|| {
            Path::new(&rec.local_path)
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| rec.file_id.clone());

    TransferJobDto {
        job_id: rec.job_id.to_string(),
        account_id: account_id.to_string(),
        direction: rec.direction.as_str().to_owned(),
        file_id: rec.file_id.clone(),
        name,
        local_path: rec.local_path.clone(),
        total_bytes: rec.total_bytes,
        transferred_bytes: rec.transferred_bytes,
        speed_bytes_per_sec: speed,
        priority: rec.priority.as_i32(),
        state: rec.state.as_str().to_owned(),
        attempt_count: rec.attempt_count,
        last_error: rec.last_error.clone().unwrap_or_default(),
        created_at: rec.created_at,
        updated_at: rec.updated_at,
    }
}

fn state_rank(state: &str) -> u8 {
    match state {
        "active" => 0,
        "queued" => 1,
        "paused" => 2,
        "failed" => 3,
        "completed" => 4,
        _ => 5,
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
