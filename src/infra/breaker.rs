//! Minimal lock-free circuit breaker for flaky upstreams (LLM, TTS, OCR).
//!
//! Trade-off: this is per-process state. With N API/worker instances each one opens its
//! breaker independently, which is fine here — the goal is to stop hammering a failing
//! upstream and to fail fast, not to have a globally consistent view.

use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

pub struct CircuitBreaker {
    consecutive_failures: AtomicU32,
    open_until_unix: AtomicI64,
    threshold: u32,
    cooldown_secs: i64,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl CircuitBreaker {
    pub fn new(threshold: u32, cooldown_secs: i64) -> Self {
        Self {
            consecutive_failures: AtomicU32::new(0),
            open_until_unix: AtomicI64::new(0),
            threshold,
            cooldown_secs,
        }
    }

    /// False while the breaker is open. After the cool-down one probe is let through
    /// (half-open); a success closes it, a failure re-opens it.
    pub fn allow(&self) -> bool {
        now() >= self.open_until_unix.load(Ordering::Relaxed)
    }

    pub fn record_success(&self) {
        self.consecutive_failures.store(0, Ordering::Relaxed);
        self.open_until_unix.store(0, Ordering::Relaxed);
    }

    pub fn record_failure(&self) {
        let n = self.consecutive_failures.fetch_add(1, Ordering::Relaxed) + 1;
        if n >= self.threshold {
            self.open_until_unix
                .store(now() + self.cooldown_secs, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_after_threshold_and_closes_on_success() {
        let b = CircuitBreaker::new(3, 60);
        assert!(b.allow());
        b.record_failure();
        b.record_failure();
        assert!(b.allow());
        b.record_failure();
        assert!(!b.allow());
        b.record_success();
        assert!(b.allow());
    }
}
