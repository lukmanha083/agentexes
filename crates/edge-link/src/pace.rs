//! When a device syncs (contract C6 §3.3).

/// The least time between two syncs.
const LEAST_MS: u64 = 20_000;

/// When the next sync is due. Times are milliseconds since the start.
pub struct Pace {
    interval_ms: u64,
    failures: u32,
    next: u64,
    /// Before it, not even for a queue that fills.
    earliest: u64,
}

impl Pace {
    /// A sync at once, and then every `interval_ms`.
    #[must_use]
    pub fn new(interval_ms: u64) -> Self {
        Self {
            interval_ms: interval_ms.max(LEAST_MS),
            failures: 0,
            next: 0,
            earliest: 0,
        }
    }

    /// Whether to sync at `now`. A queue that is half full does not wait
    /// for the interval, but for the pause after a failure.
    #[must_use]
    pub fn is_due(&self, now: u64, half_full: bool) -> bool {
        now >= self.next || (half_full && self.failures == 0 && now >= self.earliest)
    }

    /// A sync ended at `now`. After each failure in a row the pause is
    /// twice as long, up to the interval.
    pub fn done(&mut self, now: u64, answered: bool) {
        self.failures = if answered { 0 } else { self.failures + 1 };
        let pause = match self.failures {
            0 => self.interval_ms,
            n => (LEAST_MS << (n - 1).min(16)).min(self.interval_ms),
        };
        self.next = now + pause;
        self.earliest = now + LEAST_MS;
    }
}
