use crate::bandwidth::BandwidthLimiter;
use crate::checksum::{ChecksumExpectation, ComputedChecksums};
use crate::error::{TransferError, is_enospc};
use crate::network::NetworkMonitor;
use crate::pipeline::{Pipeline, Pressure};
use crate::queue::{UPLOAD_CHUNK_ALIGNMENT_BYTES, align_chunk_size};
use crate::rate::{Capacity, RateWindow};
use crate::staging::{AtomicStagingWriter, LocalVersion, local_version};
use clonedrive_core::{AccountId, JobId};
use clonedrive_drive_api::{
    AdaptivePacer, DriveApiError, DriveClient, DriveFile, ResumableChunkOutcome,
    ResumableProbeOutcome, RetryDecision,
};
use clonedrive_storage::{AccountStateDb, TransferDirection, TransferJobRecord, TransferJobState};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio::sync::{Semaphore, broadcast};
use tokio_util::sync::CancellationToken;

/// Real-time progress update emitted by [`TransferEngine`] for D-Bus batching (`<= 10 Hz`, `T4.3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferProgressEvent {
    pub account_id: AccountId,
    pub job_id: JobId,
    pub direction: TransferDirection,
    pub file_id: String,
    pub name: String,
    pub local_path: String,
    pub state: TransferJobState,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub last_error: String,
}

/// Configuration for [`TransferEngine`] concurrency and throttling (`XFER-01`, `XFER-06`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferEngineConfig {
    pub global_concurrency: usize,
    pub per_account_concurrency: usize,
    pub upload_limit_kib_s: u64,
    pub download_limit_kib_s: u64,
}

impl Default for TransferEngineConfig {
    fn default() -> Self {
        Self {
            global_concurrency: 8,
            per_account_concurrency: 8,
            upload_limit_kib_s: 0,
            download_limit_kib_s: 0,
        }
    }
}

/// Execution context for a single isolated account inside [`TransferEngine`].
#[derive(Debug)]
pub struct AccountTransferContext {
    pub account_id: AccountId,
    pub drive: DriveClient,
    pub pacer: Arc<AdaptivePacer>,
    pub state_db: Arc<Mutex<AccountStateDb>>,
    pub quarantine_dir: PathBuf,
    pub account_semaphore: Arc<Semaphore>,
}

/// Persistent, resumable, bounded-concurrency transfer coordinator (`XFER-01`..`XFER-09`).
#[derive(Debug)]
pub struct TransferEngine {
    global_semaphore: Arc<Semaphore>,
    pressure: Pressure,
    capacity: Mutex<HashMap<AccountId, Capacity>>,
    global_concurrency: usize,
    per_account_concurrency: usize,
    upload_limiter: Arc<BandwidthLimiter>,
    download_limiter: Arc<BandwidthLimiter>,
    network: NetworkMonitor,
    system_suspended: Arc<std::sync::atomic::AtomicBool>,
    active_cancels: Mutex<HashMap<JobId, CancellationToken>>,
    shutdown: CancellationToken,
    progress_tx: broadcast::Sender<TransferProgressEvent>,
}

impl TransferEngine {
    /// Creates a new `TransferEngine` with bounded semaphores, live bandwidth limiters, and
    /// `NetworkManager` connectivity monitoring.
    pub fn new(config: TransferEngineConfig, network: NetworkMonitor) -> Self {
        let (progress_tx, _) = broadcast::channel(512);
        Self {
            global_semaphore: Arc::new(Semaphore::new(config.global_concurrency.max(1))),
            pressure: Pressure::default(),
            capacity: Mutex::default(),
            global_concurrency: config.global_concurrency.max(1),
            per_account_concurrency: config.per_account_concurrency.max(1),
            upload_limiter: Arc::new(BandwidthLimiter::new(config.upload_limit_kib_s)),
            download_limiter: Arc::new(BandwidthLimiter::new(config.download_limit_kib_s)),
            network,
            system_suspended: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            active_cancels: Mutex::new(HashMap::new()),
            shutdown: CancellationToken::new(),
            progress_tx,
        }
    }

    /// Give an integration test deterministic PSI input without changing other engines.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn with_test_pressure(mut self, busy: bool) -> Self {
        self.pressure.fixed = Some(busy);
        self
    }

    /// Creates an isolated per-account concurrency semaphore sized to `per_account_concurrency`.
    pub fn new_account_semaphore(&self) -> Arc<Semaphore> {
        Arc::new(Semaphore::new(self.per_account_concurrency))
    }

    fn remaining_slots(&self, ctx: &AccountTransferContext, active: usize) -> usize {
        let used = self
            .per_account_concurrency
            .saturating_sub(ctx.account_semaphore.available_permits());
        let limit = self
            .capacity
            .lock()
            .ok()
            .and_then(|map| map.get(&ctx.account_id).map(|c| c.limit(Instant::now())))
            .unwrap_or(8);
        limit
            .min(self.per_account_concurrency)
            .saturating_sub(active.max(used))
    }

    fn observe_download(&self, ctx: &AccountTransferContext, bytes: u64) {
        if self.download_limit_kib_s() > 0 || ctx.pacer.rate_limit_streak() > 0 {
            return;
        }
        let used = self
            .per_account_concurrency
            .saturating_sub(ctx.account_semaphore.available_permits());
        if let Ok(mut accounts) = self.capacity.lock() {
            let now = Instant::now();
            accounts
                .entry(ctx.account_id)
                .or_insert_with(|| Capacity::new(now))
                .observe(
                    now,
                    bytes,
                    used,
                    self.global_concurrency.min(self.per_account_concurrency),
                );
        }
    }

    /// Limit the number of jobs claimed ahead of execution. If every slot is
    /// busy elsewhere, leave one waiter to ensure the queue wakes up.
    pub fn download_slots(&self, ctx: &AccountTransferContext, active: usize) -> usize {
        if ctx.pacer.rate_limit_streak() > 0 || self.pressure.busy() {
            return usize::from(active == 0);
        }
        ctx.account_semaphore
            .available_permits()
            .min(self.global_semaphore.available_permits())
            .min(self.remaining_slots(ctx, active))
            .max(usize::from(active == 0))
    }

    /// Subscribes to live [`TransferProgressEvent`] updates.
    pub fn subscribe_progress(&self) -> broadcast::Receiver<TransferProgressEvent> {
        self.progress_tx.subscribe()
    }

    /// Returns the live upload bandwidth limit in KiB/s (`0` = unlimited).
    pub fn upload_limit_kib_s(&self) -> u64 {
        self.upload_limiter.limit_kib_s()
    }

    /// Returns the live download bandwidth limit in KiB/s (`0` = unlimited).
    pub fn download_limit_kib_s(&self) -> u64 {
        self.download_limiter.limit_kib_s()
    }

    /// Returns `true` when the `NetworkManager` monitor currently reports online connectivity
    /// and the system is not preparing for suspend.
    pub fn network_is_online(&self) -> bool {
        self.network.is_online()
            && !self
                .system_suspended
                .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Marks the system as preparing for sleep (`PrepareForSleep(true)`) or resumed (`false`)
    /// (`VFS-09`, `TS-15`, `T7.4`).
    pub fn set_system_suspended(&self, suspended: bool) {
        self.system_suspended
            .store(suspended, std::sync::atomic::Ordering::Release);
    }

    /// Returns `true` while the system is suspended (`PrepareForSleep(true)`).
    pub fn is_system_suspended(&self) -> bool {
        self.system_suspended
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Dynamically updates upload and download bandwidth ceilings in KiB/s (`0` = unlimited).
    pub fn set_bandwidth_limits(&self, upload_kib_s: u64, download_kib_s: u64) {
        self.upload_limiter.set_limit_kib_s(upload_kib_s);
        self.download_limiter.set_limit_kib_s(download_kib_s);
        tracing::info!(
            upload_kib_s,
            download_kib_s,
            "updated live transfer bandwidth limits"
        );
    }

    /// Cancels a specific active transfer job safely via its [`CancellationToken`].
    pub fn cancel_job(&self, job_id: JobId) -> bool {
        if let Ok(guard) = self.active_cancels.lock()
            && let Some(token) = guard.get(&job_id)
        {
            token.cancel();
            return true;
        }
        false
    }

    /// A resumed job must wait for its previous writer to release the staging file.
    pub fn is_running(&self, job_id: JobId) -> bool {
        self.active_cancels
            .lock()
            .is_ok_and(|jobs| jobs.contains_key(&job_id))
    }

    /// Signals graceful shutdown to every active transfer worker.
    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// Stops the scheduler from reclaiming interrupted jobs while workers drain.
    pub async fn shutting_down(&self) {
        self.shutdown.cancelled().await;
    }

    /// Called only during shutdown, under the daemon's stop deadline.
    pub async fn wait_for_idle(&self) {
        while self
            .active_cancels
            .lock()
            .is_ok_and(|jobs| !jobs.is_empty())
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Executes a single persistent transfer job (upload or download), acquiring both global and
    /// per-account concurrency permits (`XFER-01`) and respecting cancellation & offline state.
    pub async fn execute_job(
        &self,
        ctx: &AccountTransferContext,
        job: TransferJobRecord,
    ) -> Result<Option<DriveFile>, TransferError> {
        self.run_job(ctx, job, None)
            .await
            .map(|(uploaded, _)| uploaded)
    }

    /// Synchronous callers own the job from insertion. The queue worker must
    /// never be able to claim it a second time while it waits for a permit.
    pub async fn download_now(
        &self,
        ctx: &AccountTransferContext,
        mut job: TransferJobRecord,
    ) -> Result<ComputedChecksums, TransferError> {
        if job.direction != TransferDirection::Download {
            return Err(TransferError::InvalidConfig(
                "expected binary download".into(),
            ));
        }
        let original = local_version(Path::new(&job.local_path))?;
        job.state = TransferJobState::Active;
        {
            let mut db = ctx
                .state_db
                .lock()
                .map_err(|_| TransferError::InvalidConfig("state DB lock poisoned".into()))?;
            if db.open_download_at(&job.local_path)?.is_some() {
                return Err(TransferError::DownloadPending);
            }
            db.insert_transfer_job(&job)?;
        }
        self.run_job(ctx, job, Some(&original))
            .await?
            .1
            .ok_or_else(|| TransferError::InvalidConfig("missing download digest".into()))
    }

    async fn run_job(
        &self,
        ctx: &AccountTransferContext,
        job: TransferJobRecord,
        original: Option<&Option<LocalVersion>>,
    ) -> Result<(Option<DriveFile>, Option<ComputedChecksums>), TransferError> {
        let cancel = self.shutdown.child_token();
        if let Ok(mut guard) = self.active_cancels.lock() {
            guard.insert(job.job_id, cancel.clone());
        }

        // Pause/cancel can arrive after the claim but before token registration.
        if job.state == TransferJobState::Active
            && ctx
                .state_db
                .lock()
                .ok()
                .and_then(|db| db.get_transfer_job(job.job_id).ok().flatten())
                .is_some_and(|current| current.state != TransferJobState::Active)
        {
            self.remove_cancel_token(job.job_id);
            return Err(TransferError::Cancelled);
        }
        let _global_permit = tokio::select! {
            () = cancel.cancelled() => {
                self.remove_cancel_token(job.job_id);
                self.mark_interrupted(ctx, &job, job.attempt_count);
                return Err(TransferError::Cancelled);
            }
            p = self.global_semaphore.clone().acquire_owned() => {
                p.map_err(|_| TransferError::Cancelled)?
            }
        };
        let _acct_permit = tokio::select! {
            () = cancel.cancelled() => {
                self.remove_cancel_token(job.job_id);
                self.mark_interrupted(ctx, &job, job.attempt_count);
                return Err(TransferError::Cancelled);
            }
            p = ctx.account_semaphore.clone().acquire_owned() => {
                p.map_err(|_| TransferError::Cancelled)?
            }
        };

        let result = async {
            let version = local_version(Path::new(&job.local_path))?;
            let identity = version
                .as_ref()
                .map_or_else(|| "absent".to_owned(), LocalVersion::identity);
            if !ctx
                .state_db
                .lock()
                .map_err(|_| TransferError::InvalidConfig("state DB lock poisoned".into()))?
                .check_transfer_version(job.job_id, &identity)?
            {
                return Err(TransferError::InvalidConfig(
                    "local file changed since the transfer started".into(),
                ));
            }
            match job.direction {
                TransferDirection::Upload => self
                    .execute_resumable_upload(ctx, &job, &cancel)
                    .await
                    .map(|file| (Some(file), None)),
                TransferDirection::Download | TransferDirection::Export => self
                    .execute_resumable_download(ctx, &job, &cancel, original.or(Some(&version)))
                    .await
                    .map(|digest| (None, Some(digest))),
            }
        }
        .await;

        if matches!(result, Err(TransferError::Cancelled)) {
            self.mark_interrupted(ctx, &job, job.attempt_count);
        }

        if let Err(ref error) = result
            && let Ok(mut db) = ctx.state_db.lock()
            && db
                .get_transfer_job(job.job_id)
                .ok()
                .flatten()
                .is_some_and(|j| j.state == TransferJobState::Active)
        {
            let _ = db.mark_transfer_state(
                job.job_id,
                TransferJobState::Failed,
                Some(&error.to_string()),
                job.attempt_count,
                None,
            );
        }
        self.remove_cancel_token(job.job_id);
        result
    }

    /// Drains all currently queued eligible jobs for `ctx` in strict priority order
    /// (`FuseOnDemand > Interactive > MirrorSync > OfflinePin`).
    pub async fn drain_account_queue(
        self: &Arc<Self>,
        ctx: Arc<AccountTransferContext>,
    ) -> Result<usize, TransferError> {
        let mut completed = 0_usize;
        loop {
            if !self.network.is_online() {
                if let Ok(mut db) = ctx.state_db.lock() {
                    let _ = db.pause_all_open_transfers("Network offline (NetworkManager)");
                }
                return Err(TransferError::NetworkOffline);
            }

            let next_job = {
                let mut db = ctx
                    .state_db
                    .lock()
                    .map_err(|_| TransferError::InvalidConfig("state DB lock poisoned".into()))?;
                db.claim_next_queued_job(unix_now_secs())?
            };
            let Some(job) = next_job else {
                break;
            };

            match self.execute_job(&ctx, job).await {
                Ok(_) => completed += 1,
                Err(
                    err @ (TransferError::NoSpaceLeft { .. }
                    | TransferError::DailyUploadQuotaExceeded
                    | TransferError::NetworkOffline
                    | TransferError::Cancelled),
                ) => return Err(err),
                Err(_) => {}
            }
        }
        Ok(completed)
    }

    /// Executes a streaming Google Drive Resumable Upload (`XFER-02`, `TS-01`, `TS-06`, `TS-11`):
    /// - 256 KiB aligned chunks (default 8 MiB), reading strictly one chunk at a time (flat RAM).
    /// - Persists `resumable_session_uri` and byte offset in SQLite after every chunk.
    /// - Probes `Content-Range: bytes */<total>` (`308`) on TCP drop and renews on `404`/`410`.
    #[allow(clippy::too_many_lines)]
    async fn execute_resumable_upload(
        &self,
        ctx: &AccountTransferContext,
        job: &TransferJobRecord,
        cancel: &CancellationToken,
    ) -> Result<DriveFile, TransferError> {
        let local_path = Path::new(&job.local_path);
        let meta = tokio::fs::metadata(local_path)
            .await
            .map_err(|source| map_io_err(local_path, source))?;
        let total_bytes = meta.len();
        let chunk_size = align_chunk_size(job.chunk_size.max(UPLOAD_CHUNK_ALIGNMENT_BYTES));
        let remote_name = job.remote_name.clone().unwrap_or_else(|| {
            local_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("upload.bin")
                .to_owned()
        });
        let mime_type = job
            .mime_type
            .clone()
            .unwrap_or_else(|| "application/octet-stream".to_owned());

        let mut session_uri = job.resumable_session_uri.clone();
        let mut probe_pending = session_uri.is_some();
        let mut offset = job.transferred_bytes.min(total_bytes);
        let mut attempt: u32 = job.attempt_count;
        let mut rate = RateWindow::new(Instant::now());

        self.emit_progress(
            ctx.account_id,
            job,
            &remote_name,
            TransferJobState::Active,
            offset,
            total_bytes,
            0,
            "",
        );

        loop {
            if cancel.is_cancelled() {
                if self.shutdown.is_cancelled() {
                    return Err(TransferError::Cancelled);
                }
                self.emit_progress(
                    ctx.account_id,
                    job,
                    &remote_name,
                    TransferJobState::Cancelled,
                    offset,
                    total_bytes,
                    0,
                    "cancelled",
                );
                return Err(TransferError::Cancelled);
            }
            if !self.network.is_online() {
                Self::pause_queue_with_reason(ctx, "Network offline (NetworkManager)");
                self.emit_progress(
                    ctx.account_id,
                    job,
                    &remote_name,
                    TransferJobState::Paused,
                    offset,
                    total_bytes,
                    0,
                    "Network offline",
                );
                return Err(TransferError::NetworkOffline);
            }

            // Step 1: Ensure we have a valid resumable upload session URI (or probe existing URI)
            let uri = if let Some(ref existing_uri) = session_uri {
                existing_uri.clone()
            } else {
                ctx.pacer.wait_turn().await;
                let init_res = ctx
                    .drive
                    .initiate_resumable_upload(
                        &remote_name,
                        job.remote_parent_id.as_deref(),
                        &mime_type,
                        (!job.file_id.is_empty()).then_some(job.file_id.as_str()),
                        total_bytes,
                    )
                    .await;

                match init_res {
                    Ok(url) => {
                        ctx.pacer.record_success();
                        let s = url.to_string();
                        if let Ok(db) = ctx.state_db.lock() {
                            let _ =
                                db.update_transfer_progress(job.job_id, 0, total_bytes, Some(&s));
                        }
                        session_uri = Some(s.clone());
                        offset = 0;
                        s
                    }
                    Err(err) => {
                        self.handle_upload_api_error(
                            ctx,
                            job,
                            &remote_name,
                            offset,
                            total_bytes,
                            &err,
                            &mut attempt,
                            cancel,
                        )
                        .await?;
                        continue;
                    }
                }
            };

            // The server may have accepted a chunk just before shutdown or transport loss.
            if probe_pending {
                ctx.pacer.wait_turn().await;
                match ctx.drive.probe_resumable_upload(&uri, total_bytes).await {
                    Ok(ResumableProbeOutcome::ResumeFrom { next_offset }) => {
                        if next_offset > total_bytes {
                            return Err(TransferError::InvalidConfig(
                                "invalid upload resume offset".into(),
                            ));
                        }
                        probe_pending = false;
                        offset = next_offset;
                        if let Ok(db) = ctx.state_db.lock() {
                            let _ =
                                db.update_transfer_progress(job.job_id, offset, total_bytes, None);
                        }
                    }
                    Ok(ResumableProbeOutcome::AlreadyCompleted(file)) => {
                        if let Ok(mut db) = ctx.state_db.lock() {
                            let _ = db.update_transfer_file_id(job.job_id, &file.id);
                            let _ = db.update_transfer_progress(
                                job.job_id,
                                total_bytes,
                                total_bytes,
                                None,
                            );
                            let _ = db.mark_transfer_state(
                                job.job_id,
                                TransferJobState::Completed,
                                None,
                                attempt,
                                None,
                            );
                        }
                        self.emit_progress(
                            ctx.account_id,
                            job,
                            &remote_name,
                            TransferJobState::Completed,
                            total_bytes,
                            total_bytes,
                            0,
                            "",
                        );
                        return Ok(*file);
                    }
                    Ok(ResumableProbeOutcome::SessionExpired { .. }) => {
                        probe_pending = false;
                        session_uri = None;
                        offset = 0;
                        if let Ok(db) = ctx.state_db.lock() {
                            let _ = db.clear_resumable_session_uri(job.job_id);
                        }
                    }
                    Err(err) => {
                        self.handle_upload_api_error(
                            ctx,
                            job,
                            &remote_name,
                            offset,
                            total_bytes,
                            &err,
                            &mut attempt,
                            cancel,
                        )
                        .await?;
                    }
                }
                continue;
            }

            // Step 2: Read exactly one chunk from disk (`O(chunk_size)` constant RAM!)
            let chunk = if total_bytes == 0 {
                Vec::new()
            } else {
                let to_read = usize::try_from((total_bytes - offset).min(chunk_size))
                    .unwrap_or(UPLOAD_CHUNK_ALIGNMENT_BYTES as usize);
                read_file_slice(local_path, offset, to_read).await?
            };

            // Enforce upload bandwidth ceiling before sending
            self.upload_limiter.acquire(chunk.len(), cancel).await?;
            ctx.pacer.wait_turn().await;

            let chunk_len = chunk.len() as u64;
            let put_res = ctx
                .drive
                .upload_resumable_chunk(&uri, offset, total_bytes, &mime_type, chunk)
                .await;

            match put_res {
                Ok(ResumableChunkOutcome::Incomplete { next_offset }) => {
                    ctx.pacer.record_success();
                    attempt = 0;
                    offset = next_offset;
                    if let Ok(db) = ctx.state_db.lock() {
                        let _ = db.update_transfer_progress(job.job_id, offset, total_bytes, None);
                    }
                    let speed = rate.sample(Instant::now(), chunk_len);
                    self.emit_progress(
                        ctx.account_id,
                        job,
                        &remote_name,
                        TransferJobState::Active,
                        offset,
                        total_bytes,
                        speed,
                        "",
                    );
                }
                Ok(ResumableChunkOutcome::Completed(file)) => {
                    ctx.pacer.record_success();
                    if let Ok(mut db) = ctx.state_db.lock() {
                        let _ = db.update_transfer_file_id(job.job_id, &file.id);
                        let _ =
                            db.update_transfer_progress(job.job_id, total_bytes, total_bytes, None);
                        let _ = db.mark_transfer_state(
                            job.job_id,
                            TransferJobState::Completed,
                            None,
                            attempt,
                            None,
                        );
                    }
                    let speed = rate.sample(Instant::now(), chunk_len);
                    self.emit_progress(
                        ctx.account_id,
                        job,
                        &remote_name,
                        TransferJobState::Completed,
                        total_bytes,
                        total_bytes,
                        speed,
                        "",
                    );
                    return Ok(*file);
                }
                Ok(ResumableChunkOutcome::SessionExpired { status }) => {
                    tracing::warn!(job_id = %job.job_id, status, "resumable upload session expired; restarting cleanly");
                    session_uri = None;
                    offset = 0;
                    if let Ok(db) = ctx.state_db.lock() {
                        let _ = db.clear_resumable_session_uri(job.job_id);
                    }
                }
                Err(DriveApiError::Http(transport_msg)) => {
                    // Mid-chunk TCP drop (`TS-06`): probe server offset via `Content-Range: bytes */<total>`
                    tracing::warn!(job_id = %job.job_id, detail = %transport_msg, "upload chunk transport error; probing 308 offset");
                    let decision = ctx
                        .pacer
                        .record_failure(&DriveApiError::Http(transport_msg.clone()), attempt, true)
                        .await;
                    let RetryDecision::RetryAfter(delay) = decision else {
                        Self::mark_job_state(
                            ctx,
                            job.job_id,
                            TransferJobState::Failed,
                            Some(&transport_msg),
                            attempt,
                            None,
                        );
                        return Err(TransferError::DriveApi(DriveApiError::Http(transport_msg)));
                    };
                    attempt += 1;
                    sleep_cancellable(delay, cancel).await?;

                    probe_pending = true;
                }
                Err(err) => {
                    self.handle_upload_api_error(
                        ctx,
                        job,
                        &remote_name,
                        offset,
                        total_bytes,
                        &err,
                        &mut attempt,
                        cancel,
                    )
                    .await?;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_upload_api_error(
        &self,
        ctx: &AccountTransferContext,
        job: &TransferJobRecord,
        remote_name: &str,
        offset: u64,
        total_bytes: u64,
        err: &DriveApiError,
        attempt: &mut u32,
        cancel: &CancellationToken,
    ) -> Result<(), TransferError> {
        let decision = ctx.pacer.record_failure(err, *attempt, true).await;
        match decision {
            RetryDecision::DailyUploadLimitReached { .. } => {
                let msg =
                    "Daily Google Drive upload quota (~750 GB/day) reached; upload queue paused";
                Self::pause_queue_with_reason(ctx, msg);
                self.emit_progress(
                    ctx.account_id,
                    job,
                    remote_name,
                    TransferJobState::Paused,
                    offset,
                    total_bytes,
                    0,
                    msg,
                );
                Err(TransferError::DailyUploadQuotaExceeded)
            }
            RetryDecision::RetryAfter(delay) => {
                *attempt += 1;
                let next_retry = unix_now_secs() + i64::try_from(delay.as_secs()).unwrap_or(1);
                if let Ok(mut db) = ctx.state_db.lock() {
                    let _ = db.mark_transfer_state(
                        job.job_id,
                        TransferJobState::Active,
                        Some(&err.to_string()),
                        *attempt,
                        Some(next_retry),
                    );
                }
                sleep_cancellable(delay, cancel).await
            }
            RetryDecision::NonRetryable => {
                let msg = err.to_string();
                Self::mark_job_state(
                    ctx,
                    job.job_id,
                    TransferJobState::Failed,
                    Some(&msg),
                    *attempt,
                    None,
                );
                self.emit_progress(
                    ctx.account_id,
                    job,
                    remote_name,
                    TransferJobState::Failed,
                    offset,
                    total_bytes,
                    0,
                    &msg,
                );
                Err(TransferError::DriveApi(DriveApiError::Http(msg)))
            }
        }
    }

    /// Executes a streaming HTTP `Range` download with 4-phase atomic `.part` staging, checksum
    /// verification + quarantine, `ENOSPC` queue pause, and TCP-drop resume (`XFER-03`, `TS-01`, `TS-06`).
    #[allow(clippy::too_many_lines)]
    async fn execute_resumable_download(
        &self,
        ctx: &AccountTransferContext,
        job: &TransferJobRecord,
        cancel: &CancellationToken,
        original: Option<&Option<LocalVersion>>,
    ) -> Result<ComputedChecksums, TransferError> {
        let target_path = Path::new(&job.local_path);
        let display_name = job.remote_name.clone().unwrap_or_else(|| {
            target_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&job.file_id)
                .to_owned()
        });
        let expectation = if job.is_workspace_doc {
            ChecksumExpectation::WorkspaceNoServerChecksum
        } else {
            ChecksumExpectation::Binary {
                expected_sha256: job.expected_sha256.clone(),
                expected_md5: job.expected_md5.clone(),
            }
        };

        let mut writer = {
            let mut db = ctx
                .state_db
                .lock()
                .map_err(|_| TransferError::InvalidConfig("state DB lock poisoned".into()))?;
            AtomicStagingWriter::open_or_resume(
                &mut db,
                &job.file_id,
                target_path,
                None,
                job.expected_sha256.as_deref(),
            )?
        };

        let mut offset = writer.current_offset();
        let parallel = !job.is_workspace_doc
            && job.expected_sha256.as_ref().is_some_and(|v| v.len() == 64)
            && job.total_bytes >= 16 * 1024 * 1024;
        if offset > 0
            && (offset > job.total_bytes
                || (job.expected_sha256.is_none() && job.expected_md5.is_none()))
        {
            let mut db = ctx
                .state_db
                .lock()
                .map_err(|_| TransferError::InvalidConfig("state DB lock poisoned".into()))?;
            writer.abort(&mut db, false)?;
            writer = AtomicStagingWriter::open_or_resume(
                &mut db,
                &job.file_id,
                target_path,
                None,
                job.expected_sha256.as_deref(),
            )?;
            offset = 0;
        }
        if original.is_some_and(|version| version.as_ref() != writer.original_version()) {
            if let Ok(mut db) = ctx.state_db.lock() {
                let _ = writer.abort(&mut db, true);
            }
            return Err(TransferError::InvalidConfig(
                "target changed while waiting for download".into(),
            ));
        }
        let mut pipeline = parallel.then(|| Pipeline::new(offset, job.total_bytes));
        let mut total_bytes = job.total_bytes;
        let mut attempt: u32 = job.attempt_count;
        let mut last_tick = Instant::now();
        let mut rate = RateWindow::new(last_tick);
        let mut bytes_since_tick: u64 = 0;

        self.emit_progress(
            ctx.account_id,
            job,
            &display_name,
            TransferJobState::Active,
            offset,
            total_bytes,
            0,
            "",
        );

        'download: loop {
            if cancel.is_cancelled() {
                writer.flush_partial()?;
                if let Ok(mut db) = ctx.state_db.lock() {
                    db.update_transfer_progress(job.job_id, offset, total_bytes, None)?;
                    writer.abort(&mut db, true)?;
                }
                if self.shutdown.is_cancelled() {
                    return Err(TransferError::Cancelled);
                }
                self.emit_progress(
                    ctx.account_id,
                    job,
                    &display_name,
                    TransferJobState::Cancelled,
                    offset,
                    total_bytes,
                    0,
                    "cancelled",
                );
                return Err(TransferError::Cancelled);
            }
            if !self.network.is_online() {
                let _ = writer.flush_partial();
                if let Ok(mut db) = ctx.state_db.lock() {
                    let _ = writer.abort(&mut db, true);
                    let _ = db.pause_all_open_transfers("Network offline (NetworkManager)");
                }
                self.emit_progress(
                    ctx.account_id,
                    job,
                    &display_name,
                    TransferJobState::Paused,
                    offset,
                    total_bytes,
                    0,
                    "Network offline",
                );
                return Err(TransferError::NetworkOffline);
            }

            if total_bytes > 0 && offset >= total_bytes {
                break;
            }

            let requested = tokio::select! {
                () = cancel.cancelled() => continue,
                result = self.download_window(ctx, job, offset, total_bytes, &mut pipeline) => result,
            };
            let (mut response, mut segments) = match requested {
                Ok(window) => {
                    ctx.pacer.record_success();
                    window
                }
                Err(DriveApiError::AbuseConsentRequired { file_id }) => {
                    if let Ok(mut db) = ctx.state_db.lock() {
                        let _ = writer.abort(&mut db, false);
                        let _ = db.mark_transfer_state(
                            job.job_id,
                            TransferJobState::Failed,
                            Some("cannotDownloadAbusiveFile: explicit consent required"),
                            attempt,
                            None,
                        );
                    }
                    return Err(TransferError::AbuseConsentRequired { file_id });
                }
                Err(err) => {
                    pipeline = None;
                    let decision = ctx.pacer.record_failure(&err, attempt, false).await;
                    if let RetryDecision::RetryAfter(delay) = decision {
                        attempt += 1;
                        sleep_cancellable(delay, cancel).await?;
                        continue;
                    }
                    let msg = err.to_string();
                    if let Ok(mut db) = ctx.state_db.lock() {
                        let _ = writer.abort(&mut db, true);
                        let _ = db.mark_transfer_state(
                            job.job_id,
                            TransferJobState::Failed,
                            Some(&msg),
                            attempt,
                            None,
                        );
                    }
                    self.emit_progress(
                        ctx.account_id,
                        job,
                        &display_name,
                        TransferJobState::Failed,
                        offset,
                        total_bytes,
                        0,
                        &msg,
                    );
                    return Err(TransferError::DriveApi(err));
                }
            };

            let segmented = response.is_none();
            if total_bytes == 0
                && let Some(cl) = response
                    .as_ref()
                    .and_then(reqwest::Response::content_length)
            {
                total_bytes = offset.saturating_add(cl);
            }

            let mut interrupted_mid_stream = false;
            loop {
                if cancel.is_cancelled() || !self.network.is_online() {
                    continue 'download;
                }
                let next = if let Some(resp) = response.as_mut() {
                    tokio::select! {
                        () = cancel.cancelled() => continue,
                        chunk = resp.chunk() => chunk,
                    }
                } else {
                    Ok(segments.next().map(Into::into))
                };
                match next {
                    Ok(Some(chunk)) => {
                        if total_bytes > 0
                            && chunk.len() as u64 > total_bytes.saturating_sub(offset)
                        {
                            if let Ok(mut db) = ctx.state_db.lock() {
                                let _ = writer.abort(&mut db, false);
                            }
                            return Err(TransferError::InvalidConfig(
                                "download exceeds advertised size".into(),
                            ));
                        }
                        if self
                            .download_limiter
                            .acquire(chunk.len(), cancel)
                            .await
                            .is_err()
                        {
                            continue;
                        }
                        let write_started = Instant::now();
                        let chunk_len = chunk.len() as u64;
                        let written = if segmented {
                            // Allow socket tasks to progress while the disk and both digests consume this block.
                            let (returned, result) = tokio::task::spawn_blocking(move || {
                                let result = writer.write_chunk(&chunk);
                                (writer, result)
                            })
                            .await
                            .map_err(|_| {
                                TransferError::InvalidConfig("staging worker stopped".into())
                            })?;
                            writer = returned;
                            if let Some(p) = &mut pipeline {
                                p.observe_write(write_started.elapsed());
                            }
                            result
                        } else {
                            writer.write_chunk(&chunk)
                        };
                        if let Err(err) = written {
                            if err.is_no_space() {
                                if let Ok(mut db) = ctx.state_db.lock() {
                                    let _ = writer.abort(&mut db, false);
                                    let _ = db.pause_all_open_transfers("ENOSPC: local disk full");
                                }
                                self.emit_progress(
                                    ctx.account_id,
                                    job,
                                    &display_name,
                                    TransferJobState::Paused,
                                    offset,
                                    total_bytes,
                                    0,
                                    "ENOSPC: local disk full",
                                );
                                return Err(err);
                            }
                            if let Ok(mut db) = ctx.state_db.lock() {
                                let _ = writer.abort(&mut db, true);
                                let _ = db.mark_transfer_state(
                                    job.job_id,
                                    TransferJobState::Failed,
                                    Some(&err.to_string()),
                                    attempt,
                                    None,
                                );
                            }
                            return Err(err);
                        }
                        offset = writer.current_offset();
                        bytes_since_tick = bytes_since_tick.saturating_add(chunk_len);
                        if last_tick.elapsed() >= Duration::from_millis(100) {
                            if let Ok(db) = ctx.state_db.lock() {
                                let _ = db.update_transfer_progress(
                                    job.job_id,
                                    offset,
                                    total_bytes,
                                    None,
                                );
                            }
                            last_tick = Instant::now();
                            self.observe_download(ctx, bytes_since_tick);
                            let speed =
                                rate.sample(last_tick, std::mem::take(&mut bytes_since_tick));
                            self.emit_progress(
                                ctx.account_id,
                                job,
                                &display_name,
                                TransferJobState::Active,
                                offset,
                                total_bytes,
                                speed,
                                "",
                            );
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        tracing::warn!(job_id = %job.job_id, offset, error = %err, "download stream interrupted; resuming via HTTP Range");
                        interrupted_mid_stream = true;
                        break;
                    }
                }
            }

            if segmented {
                continue;
            }
            if interrupted_mid_stream || (total_bytes > 0 && offset < total_bytes) {
                writer.flush_partial()?;
                if let Ok(db) = ctx.state_db.lock() {
                    let _ = db.update_transfer_progress(job.job_id, offset, total_bytes, None);
                }
                let decision = ctx
                    .pacer
                    .record_failure(
                        &DriveApiError::Http("truncated or interrupted download stream".to_owned()),
                        attempt,
                        false,
                    )
                    .await;
                if let RetryDecision::RetryAfter(delay) = decision {
                    attempt += 1;
                    sleep_cancellable(delay, cancel).await?;
                    continue;
                }
                if let Ok(mut db) = ctx.state_db.lock() {
                    let _ = writer.abort(&mut db, true);
                    let _ = db.mark_transfer_state(
                        job.job_id,
                        TransferJobState::Failed,
                        Some("download stream interrupted repeatedly"),
                        attempt,
                        None,
                    );
                }
                return Err(TransferError::DriveApi(DriveApiError::Http(
                    "download stream interrupted repeatedly".to_owned(),
                )));
            }

            break;
        }

        // 4-phase atomic commit + checksum verification + quarantine on mismatch
        let commit_res = {
            let mut db = ctx
                .state_db
                .lock()
                .map_err(|_| TransferError::InvalidConfig("state DB lock poisoned".into()))?;
            let res = writer.commit(&mut db, &expectation, &ctx.quarantine_dir);
            match &res {
                Ok(_) => {
                    let _ = db.update_transfer_progress(job.job_id, offset, offset, None);
                    let _ = db.mark_transfer_state(
                        job.job_id,
                        TransferJobState::Completed,
                        None,
                        attempt,
                        None,
                    );
                }
                Err(err) => {
                    let _ = db.mark_transfer_state(
                        job.job_id,
                        TransferJobState::Failed,
                        Some(&err.to_string()),
                        attempt,
                        None,
                    );
                }
            }
            res
        };

        match commit_res {
            Ok(digest) => {
                self.emit_progress(
                    ctx.account_id,
                    job,
                    &display_name,
                    TransferJobState::Completed,
                    offset,
                    offset,
                    0,
                    "",
                );
                Ok(digest)
            }
            Err(err) => {
                self.emit_progress(
                    ctx.account_id,
                    job,
                    &display_name,
                    TransferJobState::Failed,
                    offset,
                    total_bytes,
                    0,
                    &err.to_string(),
                );
                Err(err)
            }
        }
    }

    // Borrow a spare slot without waiting. A busy queue, throttling or a
    // server without exact byte ranges always uses the single stream path.
    async fn download_window(
        &self,
        ctx: &AccountTransferContext,
        job: &TransferJobRecord,
        offset: u64,
        total_bytes: u64,
        pipeline: &mut Option<Pipeline>,
    ) -> Result<(Option<reqwest::Response>, std::option::IntoIter<Vec<u8>>), DriveApiError> {
        if let Some(reader) = pipeline
            && let Some(data) = reader
                .read(
                    ctx,
                    job,
                    &self.global_semaphore,
                    &self.pressure,
                    self.download_limit_kib_s() > 0,
                    self.remaining_slots(ctx, 0),
                )
                .await?
        {
            return Ok((None, Some(data).into_iter()));
        }
        *pipeline = None;
        ctx.pacer.wait_turn().await;
        let response = ctx
            .drive
            .open_range_download_stream(&job.file_id, offset, job.acknowledge_abuse)
            .await?;
        if offset > 0 {
            let expected = format!(
                "bytes {offset}-{}/{}",
                total_bytes.saturating_sub(1),
                total_bytes
            );
            if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
                || response
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    != Some(expected.as_str())
            {
                return Err(DriveApiError::Http("invalid resumed byte range".into()));
            }
        }
        Ok((Some(response), None.into_iter()))
    }

    fn remove_cancel_token(&self, job_id: JobId) {
        if let Ok(mut guard) = self.active_cancels.lock() {
            guard.remove(&job_id);
        }
    }

    fn mark_interrupted(
        &self,
        ctx: &AccountTransferContext,
        job: &TransferJobRecord,
        attempt: u32,
    ) {
        let job_id = job.job_id;
        // Once a paused job is queued again, the former active worker no longer owns it.
        if let Ok(mut db) = ctx.state_db.lock()
            && let Ok(Some(current)) = db.get_transfer_job(job_id)
            && (current.state == TransferJobState::Active
                || (current.state == TransferJobState::Queued
                    && job.state == TransferJobState::Queued))
        {
            let (state, reason) = if self.shutdown.is_cancelled() {
                (TransferJobState::Queued, None)
            } else {
                (TransferJobState::Cancelled, Some("cancelled"))
            };
            let _ = db.mark_transfer_state(job_id, state, reason, attempt, None);
        }
    }

    fn pause_queue_with_reason(ctx: &AccountTransferContext, reason: &str) {
        if let Ok(mut db) = ctx.state_db.lock() {
            let _ = db.pause_all_open_transfers(reason);
        }
    }

    fn mark_job_state(
        ctx: &AccountTransferContext,
        job_id: JobId,
        state: TransferJobState,
        last_error: Option<&str>,
        attempt: u32,
        next_retry_at: Option<i64>,
    ) {
        if let Ok(mut db) = ctx.state_db.lock() {
            let _ = db.mark_transfer_state(job_id, state, last_error, attempt, next_retry_at);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_progress(
        &self,
        account_id: AccountId,
        job: &TransferJobRecord,
        name: &str,
        state: TransferJobState,
        transferred_bytes: u64,
        total_bytes: u64,
        speed_bytes_per_sec: u64,
        last_error: &str,
    ) {
        let _ = self.progress_tx.send(TransferProgressEvent {
            account_id,
            job_id: job.job_id,
            direction: job.direction,
            file_id: job.file_id.clone(),
            name: name.to_owned(),
            local_path: job.local_path.clone(),
            state,
            transferred_bytes,
            total_bytes,
            speed_bytes_per_sec,
            last_error: last_error.to_owned(),
        });
    }
}

async fn read_file_slice(path: &Path, offset: u64, len: usize) -> Result<Vec<u8>, TransferError> {
    let mut file = File::open(path)
        .await
        .map_err(|source| map_io_err(path, source))?;
    file.seek(SeekFrom::Start(offset))
        .await
        .map_err(|source| map_io_err(path, source))?;
    let mut buf = vec![0_u8; len];
    let mut filled = 0_usize;
    while filled < len {
        let n = file
            .read(&mut buf[filled..])
            .await
            .map_err(|source| map_io_err(path, source))?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    Ok(buf)
}

async fn sleep_cancellable(
    delay: Duration,
    cancel: &CancellationToken,
) -> Result<(), TransferError> {
    tokio::select! {
        () = cancel.cancelled() => Err(TransferError::Cancelled),
        () = tokio::time::sleep(delay) => Ok(()),
    }
}

fn map_io_err(path: &Path, source: std::io::Error) -> TransferError {
    if is_enospc(&source) {
        TransferError::NoSpaceLeft {
            path: path.to_path_buf(),
        }
    } else {
        TransferError::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
