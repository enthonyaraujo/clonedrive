use crate::DriveApiError;
use rand::RngExt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Configuration for a per-account [`AdaptivePacer`] (`AD-API-02`, `XFER-07`, `T-D03`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacerConfig {
    /// Minimum baseline interval between outbound API requests for this account.
    pub min_spacing: Duration,
    /// Initial exponential backoff base delay on `403`/`429`/`5xx`.
    pub base_backoff: Duration,
    /// Upper cap on exponential backoff delay.
    pub max_backoff: Duration,
    /// Maximum retry attempts for transient rate-limit / server errors.
    pub max_retries: u32,
    /// Cooldown window applied when Google's ~750 GB/day upload ceiling is detected.
    pub daily_quota_cooldown: Duration,
}

impl Default for PacerConfig {
    fn default() -> Self {
        Self {
            min_spacing: Duration::from_millis(50),
            base_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(64),
            max_retries: 8,
            daily_quota_cooldown: Duration::from_mins(30),
        }
    }
}

/// Classification produced by [`AdaptivePacer::classify_error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    /// Retryable transient error (`429`, retryable `403`, `5xx`, or transport blip).
    RetryAfter(Duration),
    /// Account hit Google Drive's ~750 GB/day rolling upload ceiling (`TS-11`).
    ///
    /// Callers MUST pause the upload queue cleanly rather than spinning in retry storms.
    DailyUploadLimitReached { cooldown: Duration },
    /// Permanent or non-retryable error (e.g. `400`, `404`, `410`, `cannotDownloadAbusiveFile`).
    NonRetryable,
}

/// Strictly per-account adaptive API pacer implementing baseline spacing, truncated exponential
/// backoff with full jitter, `Retry-After` honoring, shared account-wide back-pressure, and
/// ~750 GB/day upload ceiling detection (`AD-API-02`, `XFER-07`, `T-D03`, `TS-11`).
#[derive(Debug)]
pub struct AdaptivePacer {
    config: PacerConfig,
    gate: Mutex<PacerGateState>,
    consecutive_rate_limits: AtomicU32,
}

#[derive(Debug)]
struct PacerGateState {
    next_allowed_at: Instant,
    cooldown_until: Option<Instant>,
}

impl AdaptivePacer {
    /// Creates a new isolated per-account adaptive pacer.
    pub fn new(config: PacerConfig) -> Self {
        let now = Instant::now();
        Self {
            config,
            gate: Mutex::new(PacerGateState {
                next_allowed_at: now,
                cooldown_until: None,
            }),
            consecutive_rate_limits: AtomicU32::new(0),
        }
    }

    /// Returns the active [`PacerConfig`].
    pub const fn config(&self) -> PacerConfig {
        self.config
    }

    /// Current consecutive rate-limit streak on this account.
    pub fn rate_limit_streak(&self) -> u32 {
        self.consecutive_rate_limits.load(Ordering::Relaxed)
    }

    /// Waits for baseline token spacing AND any active account-wide back-pressure window before
    /// sending an outbound Drive API request.
    pub async fn wait_turn(&self) {
        let wait_until = {
            let mut guard = self.gate.lock().await;
            let now = Instant::now();
            let mut target = guard.next_allowed_at.max(now);
            if let Some(cd) = guard.cooldown_until {
                if cd > target {
                    target = cd;
                } else {
                    guard.cooldown_until = None;
                }
            }
            guard.next_allowed_at = target + self.config.min_spacing;
            target
        };

        let now = Instant::now();
        if wait_until > now {
            tokio::time::sleep_until(wait_until).await;
        }
    }

    /// Resets the consecutive rate-limit counter after a successful response.
    pub fn record_success(&self) {
        self.consecutive_rate_limits.store(0, Ordering::Relaxed);
    }

    /// Classifies `err` on attempt `attempt` (0-indexed) and broadcasts any resulting backoff
    /// delay across all workers sharing this account's pacer.
    pub async fn record_failure(
        &self,
        err: &DriveApiError,
        attempt: u32,
        is_upload: bool,
    ) -> RetryDecision {
        let decision = self.classify_error(err, attempt, is_upload);
        match decision {
            RetryDecision::RetryAfter(delay) => {
                self.consecutive_rate_limits.fetch_add(1, Ordering::Relaxed);
                let mut guard = self.gate.lock().await;
                let until = Instant::now() + delay;
                guard.cooldown_until = Some(match guard.cooldown_until {
                    Some(existing) if existing > until => existing,
                    _ => until,
                });
            }
            RetryDecision::DailyUploadLimitReached { cooldown } => {
                self.consecutive_rate_limits.fetch_add(1, Ordering::Relaxed);
                let mut guard = self.gate.lock().await;
                guard.cooldown_until = Some(Instant::now() + cooldown);
            }
            RetryDecision::NonRetryable => {}
        }
        decision
    }

    /// Pure classification & backoff math for `DriveApiError`.
    pub fn classify_error(
        &self,
        err: &DriveApiError,
        attempt: u32,
        is_upload: bool,
    ) -> RetryDecision {
        match err {
            DriveApiError::Api {
                status,
                reason,
                message,
                retry_after_secs,
            } => {
                let reason_lc = reason.to_ascii_lowercase();
                let msg_lc = message.to_ascii_lowercase();

                if is_upload && is_daily_upload_limit(&reason_lc, &msg_lc) {
                    return RetryDecision::DailyUploadLimitReached {
                        cooldown: self.config.daily_quota_cooldown,
                    };
                }

                let retryable = *status == 429
                    || matches!(*status, 500 | 502 | 503 | 504)
                    || (*status == 403
                        && matches!(
                            reason.as_str(),
                            "rateLimitExceeded"
                                | "userRateLimitExceeded"
                                | "sharingRateLimitExceeded"
                                | "quotaExceeded"
                                | "backendError"
                        ));

                if !retryable || attempt >= self.config.max_retries {
                    return RetryDecision::NonRetryable;
                }

                let jittered = self.compute_full_jitter_backoff(attempt);
                let retry_after = retry_after_secs.map(Duration::from_secs);
                let delay = match retry_after {
                    Some(ra) if ra > jittered => ra.min(self.config.max_backoff),
                    _ => jittered,
                };
                RetryDecision::RetryAfter(delay)
            }
            DriveApiError::Http(_) => {
                if attempt >= self.config.max_retries {
                    RetryDecision::NonRetryable
                } else {
                    RetryDecision::RetryAfter(self.compute_full_jitter_backoff(attempt))
                }
            }
            _ => RetryDecision::NonRetryable,
        }
    }

    fn compute_full_jitter_backoff(&self, attempt: u32) -> Duration {
        let base_ms = u64::try_from(self.config.base_backoff.as_millis())
            .unwrap_or(500)
            .max(1);
        let max_ms = u64::try_from(self.config.max_backoff.as_millis())
            .unwrap_or(64_000)
            .max(base_ms);
        let exp = 1_u64.checked_shl(attempt.min(16)).unwrap_or(u64::MAX);
        let ceiling_ms = base_ms.saturating_mul(exp).min(max_ms);
        let min_floor = (base_ms / 2).max(1).min(ceiling_ms);
        let jittered_ms = rand::rng().random_range(min_floor..=ceiling_ms);
        Duration::from_millis(jittered_ms)
    }
}

fn is_daily_upload_limit(reason_lc: &str, msg_lc: &str) -> bool {
    reason_lc == "uploadlimitexceeded"
        || reason_lc == "dailylimitexceeded"
        || msg_lc.contains("750 gb")
        || msg_lc.contains("750gb")
        || msg_lc.contains("daily upload limit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honors_retry_after_and_detects_750gb_daily_upload_limit() {
        let pacer = AdaptivePacer::new(PacerConfig {
            min_spacing: Duration::from_millis(1),
            base_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_secs(10),
            max_retries: 4,
            daily_quota_cooldown: Duration::from_secs(600),
        });

        let rate_err = DriveApiError::Api {
            status: 429,
            reason: "rateLimitExceeded".to_owned(),
            message: "Slow down".to_owned(),
            retry_after_secs: Some(3),
        };
        match pacer.classify_error(&rate_err, 0, false) {
            RetryDecision::RetryAfter(d) => assert!(d >= Duration::from_secs(3)),
            other => panic!("expected RetryAfter >= 3s, got {other:?}"),
        }

        let daily_err = DriveApiError::Api {
            status: 403,
            reason: "userRateLimitExceeded".to_owned(),
            message: "User rate limit exceeded (750 GB daily upload limit)".to_owned(),
            retry_after_secs: None,
        };
        assert!(matches!(
            pacer.classify_error(&daily_err, 0, true),
            RetryDecision::DailyUploadLimitReached { .. }
        ));
    }
}
