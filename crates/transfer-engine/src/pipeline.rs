//! Bounded, ordered read-ahead. Only the owning job writes the contiguous prefix.
use crate::AccountTransferContext;
use clonedrive_drive_api::DriveApiError;
use clonedrive_storage::TransferJobRecord;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::task::AbortOnDropHandle;

const MIB: u64 = 1024 * 1024;
const MAX_STREAMS: usize = 8;
type Read = AbortOnDropHandle<Result<(Option<Vec<u8>>, Duration), DriveApiError>>;

#[derive(Debug, Default)]
pub(crate) struct Pressure {
    cache: Mutex<Option<(Instant, bool)>>,
    #[cfg(feature = "test-support")]
    pub(crate) fixed: Option<bool>,
}

impl Pressure {
    // PSI measures time stalled on a resource. Sample only on demand, never at idle.
    pub(crate) fn busy(&self) -> bool {
        #[cfg(feature = "test-support")]
        if let Some(busy) = self.fixed {
            return busy;
        }
        let Ok(mut cache) = self.cache.lock() else {
            return true;
        };
        if let Some((at, value)) = *cache
            && at.elapsed() < Duration::from_secs(1)
        {
            return value;
        }
        let value =
            [("memory", 1.0), ("io", 10.0), ("cpu", 30.0)]
                .iter()
                .any(|(resource, threshold)| {
                    std::fs::read_to_string(format!("/proc/pressure/{resource}"))
                        .ok()
                        .and_then(|s| {
                            s.split_whitespace()
                                .nth(1)?
                                .strip_prefix("avg10=")?
                                .parse::<f32>()
                                .ok()
                        })
                        .is_some_and(|v| v >= *threshold)
                });
        *cache = Some((Instant::now(), value));
        value
    }
}

pub(crate) struct Pipeline {
    reads: VecDeque<Read>,
    // One request uses the job's existing slot. Never wait for an extra permit.
    extra: Vec<(OwnedSemaphorePermit, OwnedSemaphorePermit)>,
    next: u64,
    block: u64,
    target: usize,
    last_request: Duration,
}

impl Pipeline {
    pub(crate) fn new(offset: u64, total: u64) -> Self {
        Self {
            reads: VecDeque::new(),
            extra: Vec::new(),
            next: offset,
            block: if total <= 24 * MIB { 8 * MIB } else { 4 * MIB },
            target: 3,
            last_request: Duration::ZERO,
        }
    }

    fn stop(&mut self) {
        self.target = 0;
        self.reads.clear();
        self.extra.clear();
    }

    pub(crate) fn observe_write(&mut self, elapsed: Duration) {
        if elapsed > Duration::from_millis(100) || elapsed > self.last_request / 2 {
            self.target = self.target.saturating_sub(1);
        }
    }

    pub(crate) async fn read(
        &mut self,
        ctx: &AccountTransferContext,
        job: &TransferJobRecord,
        global: &Arc<Semaphore>,
        pressure: &Pressure,
        limited: bool,
        spare: usize,
    ) -> Result<Option<Vec<u8>>, DriveApiError> {
        if limited || ctx.pacer.rate_limit_streak() > 0 || pressure.busy() {
            self.target = 0;
        }
        if self.target >= 2 {
            let remaining = job.total_bytes.saturating_sub(self.next);
            let wanted = self.target.min(
                self.reads.len() + usize::try_from(remaining / self.block).unwrap_or(MAX_STREAMS),
            );
            let wanted = wanted.min(1 + self.extra.len() + spare);
            while self.extra.len() + 1 < wanted {
                let (Ok(g), Ok(a)) = (
                    global.clone().try_acquire_owned(),
                    ctx.account_semaphore.clone().try_acquire_owned(),
                ) else {
                    break;
                };
                self.extra.push((g, a));
            }
            let width = wanted.min(self.extra.len() + 1);
            while width >= 2 && self.reads.len() < width {
                let start = self.next;
                self.next += self.block;
                let end = self.next - 1;
                let drive = ctx.drive.clone();
                let pacer = ctx.pacer.clone();
                let id = job.file_id.clone();
                let total = job.total_bytes;
                let consent = job.acknowledge_abuse;
                self.reads
                    .push_back(AbortOnDropHandle::new(tokio::spawn(async move {
                        pacer.wait_turn().await;
                        let start_time = Instant::now();
                        let data = drive
                            .download_segment(&id, start, end, total, consent)
                            .await?;
                        Ok((data, start_time.elapsed()))
                    })));
            }
        }
        let Some(read) = self.reads.pop_front() else {
            self.stop();
            return Ok(None);
        };
        let result = read
            .await
            .map_err(|_| DriveApiError::Http("range worker stopped".into()))?;
        self.extra.truncate(self.reads.len().saturating_sub(1));
        let (data, elapsed) = result?;
        self.last_request = elapsed;
        // A single connection already feeding blocks faster than request pacing
        // can sustain should stream the remainder without more round trips.
        if elapsed < ctx.pacer.config().min_spacing || elapsed > Duration::from_secs(4) {
            self.target = 0;
        } else if self.target >= 2
            && self
                .reads
                .front()
                .is_some_and(AbortOnDropHandle::is_finished)
        {
            // The consumer is already behind the network.
            self.target = self.target.saturating_sub(1).max(2);
        } else if self.target >= 2 {
            let step = if elapsed >= Duration::from_millis(200) {
                self.target
            } else {
                1
            };
            self.target = (self.target + step).min(MAX_STREAMS);
        }
        if data.is_none() {
            self.stop();
        }
        Ok(data)
    }
}
