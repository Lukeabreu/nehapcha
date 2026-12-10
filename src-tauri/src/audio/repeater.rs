const RETRY_MS: u64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatSchedule {
    interval_ms: u64,
    next_at_ms: Option<u64>,
}

impl RepeatSchedule {
    pub fn new(interval_seconds: u64) -> Self {
        Self {
            interval_ms: interval_seconds.saturating_mul(1_000),
            next_at_ms: None,
        }
    }

    pub fn start(&mut self, now_ms: u64) {
        self.next_at_ms = (self.interval_ms > 0).then(|| now_ms.saturating_add(self.interval_ms));
    }

    pub fn due(&mut self, now_ms: u64) -> bool {
        let Some(next_at_ms) = self.next_at_ms else {
            return false;
        };
        if now_ms < next_at_ms {
            return false;
        }
        self.next_at_ms = Some(now_ms.saturating_add(self.interval_ms));
        true
    }

    /// A failed repeat is tried again shortly instead of a whole interval later.
    pub fn retry_soon(&mut self, now_ms: u64) {
        if self.interval_ms > 0 {
            self.next_at_ms = Some(now_ms.saturating_add(self.interval_ms.min(RETRY_MS)));
        }
    }

    pub fn is_scheduled(&self) -> bool {
        self.next_at_ms.is_some()
    }

    /// Keeps the pending repeat; turning repetition off cancels it.
    pub fn set_interval(&mut self, interval_seconds: u64) {
        self.interval_ms = interval_seconds.saturating_mul(1_000);
        if self.interval_ms == 0 {
            self.next_at_ms = None;
        }
    }

    pub fn stop(&mut self) {
        self.next_at_ms = None;
    }
}
