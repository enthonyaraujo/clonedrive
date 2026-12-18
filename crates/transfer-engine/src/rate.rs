//! Feedback based on delivered bytes. No polling task or timer when idle.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub(crate) struct RateWindow {
    previous: Instant,
    samples: VecDeque<(Instant, u64)>,
}

impl RateWindow {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            previous: now,
            samples: VecDeque::new(),
        }
    }

    pub(crate) fn sample(&mut self, now: Instant, bytes: u64) -> u64 {
        self.samples.push_back((self.previous, bytes));
        self.previous = now;
        // Keep the sample spanning the window boundary, including any stall.
        while self.samples.len() > 24
            || self
                .samples
                .get(1)
                .is_some_and(|(t, _)| now.duration_since(*t) >= Duration::from_secs(2))
        {
            self.samples.pop_front();
        }
        let seconds = now.duration_since(self.samples[0].0).as_secs_f64();
        if seconds < 0.1 {
            return 0;
        }
        (self.samples.iter().map(|(_, n)| *n as f64).sum::<f64>() / seconds).round() as u64
    }
}

const IDLE: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub(crate) struct Capacity {
    start: Instant,
    last: Instant,
    bytes: u64,
    peak: usize,
    limit: usize,
    probe: Option<(usize, f64)>,
    hold: u8,
}

impl Capacity {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            start: now,
            last: now,
            bytes: 0,
            peak: 0,
            limit: 8,
            probe: None,
            hold: 0,
        }
    }

    pub(crate) fn limit(&self, now: Instant) -> usize {
        if now.duration_since(self.last) > IDLE {
            8
        } else {
            self.limit
        }
    }

    // Compare neighboring widths only when the account actually used its budget.
    // Let pending reads drain. Never cancel or restart an in-flight transfer.
    pub(crate) fn observe(&mut self, now: Instant, bytes: u64, used: usize, ceiling: usize) {
        if now.duration_since(self.last) > IDLE {
            *self = Self::new(now);
        }
        self.last = now;
        self.bytes = self.bytes.saturating_add(bytes);
        self.peak = self.peak.max(used);
        let elapsed = now.duration_since(self.start);
        if elapsed < Duration::from_secs(3) {
            return;
        }
        let rate = std::mem::take(&mut self.bytes) as f64 / elapsed.as_secs_f64();
        self.start = now;
        let peak = std::mem::take(&mut self.peak);
        let cap = ceiling.clamp(1, 8);
        self.limit = self.limit.min(cap);
        if cap <= 2 || peak < self.limit || rate < 65536.0 {
            self.probe = None;
            return;
        }
        if let Some((old, baseline)) = self.probe.take() {
            let gained = if self.limit > old {
                rate > baseline * 1.08
            } else {
                rate >= baseline * 0.93
            };
            if !gained {
                self.limit = old;
            }
            self.hold = if gained { 1 } else { 4 };
        } else if self.hold > 0 {
            self.hold -= 1;
        } else {
            self.probe = Some((self.limit, rate));
            if self.limit == cap {
                self.limit -= 1;
            } else {
                self.limit += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throughput_includes_idle_time_and_smooths_bursts() {
        let start = Instant::now();
        let mut rate = RateWindow::new(start);
        assert_eq!(rate.sample(start + Duration::from_secs(1), 1000), 1000);
        assert_eq!(rate.sample(start + Duration::from_millis(1100), 1200), 2000);
        assert_eq!(rate.sample(start + Duration::from_millis(4100), 1200), 400);
    }

    #[test]
    fn capacity_restores_useful_parallelism_and_expires_after_idle() {
        let start = Instant::now();
        let mut cap = Capacity::new(start);
        cap.observe(start + Duration::from_secs(3), 3_000_000, 3, 3);
        assert_eq!(cap.limit, 2);
        cap.observe(start + Duration::from_secs(6), 2_000_000, 2, 3);
        assert_eq!(cap.limit, 3);
        let mut flat = Capacity::new(start);
        flat.observe(start + Duration::from_secs(3), 3_000_000, 3, 3);
        flat.observe(start + Duration::from_secs(6), 3_000_000, 2, 3);
        assert_eq!(flat.limit, 2);
        assert_eq!(flat.limit(start + Duration::from_secs(22)), 8);
    }
}
