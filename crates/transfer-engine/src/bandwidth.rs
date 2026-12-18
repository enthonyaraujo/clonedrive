use crate::TransferError;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Asynchronous token-bucket bandwidth limiter supporting live speed limit changes (`XFER-06`).
///
/// A limit of `0` KiB/s disables throttling (unlimited throughput).
#[derive(Debug)]
pub struct BandwidthLimiter {
    limit_kib_s: AtomicU64,
    bucket: Mutex<TokenBucketState>,
}

#[derive(Debug)]
struct TokenBucketState {
    tokens_bytes: f64,
    last_refill: Instant,
}

impl BandwidthLimiter {
    /// Creates a new bandwidth limiter initialized to `limit_kib_s` KiB/s (`0` = unlimited).
    pub fn new(limit_kib_s: u64) -> Self {
        let initial_burst = (limit_kib_s.saturating_mul(1024)) as f64;
        Self {
            limit_kib_s: AtomicU64::new(limit_kib_s),
            bucket: Mutex::new(TokenBucketState {
                tokens_bytes: initial_burst,
                last_refill: Instant::now(),
            }),
        }
    }

    /// Returns the currently configured limit in KiB/s (`0` = unlimited).
    pub fn limit_kib_s(&self) -> u64 {
        self.limit_kib_s.load(Ordering::Relaxed)
    }

    /// Dynamically updates the speed ceiling in KiB/s (`0` = unlimited) without stopping active jobs.
    pub fn set_limit_kib_s(&self, limit_kib_s: u64) {
        self.limit_kib_s.store(limit_kib_s, Ordering::Relaxed);
    }

    /// Waits until `bytes` tokens are available (or immediately returns when unlimited / cancelled).
    pub async fn acquire(
        &self,
        bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<(), TransferError> {
        if bytes == 0 {
            return Ok(());
        }

        let mut remaining = bytes as f64;
        while remaining > 0.0 {
            if cancel.is_cancelled() {
                return Err(TransferError::Cancelled);
            }

            let limit_kib = self.limit_kib_s.load(Ordering::Relaxed);
            if limit_kib == 0 {
                return Ok(());
            }
            let rate_bytes_per_sec = (limit_kib as f64) * 1024.0;
            // Allow at most 1 second of burst so pacing stays smooth and accurate.
            let max_burst = rate_bytes_per_sec.max(64.0 * 1024.0);

            let sleep_for = {
                let mut state = self.bucket.lock().await;
                let now = Instant::now();
                let elapsed = now
                    .saturating_duration_since(state.last_refill)
                    .as_secs_f64();
                state.tokens_bytes =
                    (state.tokens_bytes + elapsed * rate_bytes_per_sec).min(max_burst);
                state.last_refill = now;

                if state.tokens_bytes >= remaining {
                    state.tokens_bytes -= remaining;
                    return Ok(());
                }

                // Consume whatever tokens are currently available and wait for the deficit.
                if state.tokens_bytes > 0.0 {
                    remaining -= state.tokens_bytes;
                    state.tokens_bytes = 0.0;
                }
                let chunk_wait = (remaining.min(max_burst) / rate_bytes_per_sec).max(0.005);
                Duration::from_secs_f64(chunk_wait)
            };

            tokio::select! {
                () = cancel.cancelled() => return Err(TransferError::Cancelled),
                () = tokio::time::sleep(sleep_for) => {}
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn token_bucket_throttles_bytes_and_supports_unlimited_toggle() {
        let cancel = CancellationToken::new();
        // 256 KiB/s -> burst starts at 256 KiB; consuming 384 KiB should pause ~0.4–0.6s
        let limiter = BandwidthLimiter::new(256);
        let started = Instant::now();
        limiter.acquire(256 * 1024, &cancel).await.expect("burst");
        limiter
            .acquire(128 * 1024, &cancel)
            .await
            .expect("throttled");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(350),
            "expected >= 350ms pacing, got {elapsed:?}"
        );

        // Unlimited (`0`) returns instantaneously
        limiter.set_limit_kib_s(0);
        let t0 = Instant::now();
        limiter
            .acquire(10 * 1024 * 1024, &cancel)
            .await
            .expect("unlimited");
        assert!(t0.elapsed() < Duration::from_millis(50));
    }
}
