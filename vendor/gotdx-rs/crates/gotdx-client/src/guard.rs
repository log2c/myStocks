use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Closed,
    Open,
    HalfOpen,
}

struct Breaker {
    state: State,
    failures: u32,
    opened_at: Instant,
}

/// Per-command circuit breaker, mirroring Go `client_guard.go`.
pub(crate) struct Guard {
    enabled: bool,
    fail_threshold: u32,
    open_timeout: Duration,
    buckets: Mutex<HashMap<u16, Breaker>>,
}

impl Guard {
    pub fn new(enabled: bool, fail_threshold: u32, open_timeout: Duration) -> Self {
        Self {
            enabled,
            fail_threshold: fail_threshold.max(1),
            open_timeout,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Returns true when a request may proceed. Opens the breaker after the
    /// configured number of consecutive failures and allows one probe after the
    /// cooldown.
    pub fn before(&self, method: u16) -> bool {
        if !self.enabled {
            return true;
        }
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = buckets.entry(method).or_insert_with(|| Breaker {
            state: State::Closed,
            failures: 0,
            opened_at: Instant::now(),
        });
        match bucket.state {
            State::Closed => true,
            State::Open => {
                if bucket.opened_at.elapsed() >= self.open_timeout {
                    bucket.state = State::HalfOpen;
                    true
                } else {
                    false
                }
            }
            State::HalfOpen => false,
        }
    }

    pub fn success(&self, method: u16) {
        if !self.enabled {
            return;
        }
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bucket) = buckets.get_mut(&method) {
            bucket.state = State::Closed;
            bucket.failures = 0;
        }
    }

    pub fn failure(&self, method: u16) {
        if !self.enabled {
            return;
        }
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = buckets.entry(method).or_insert_with(|| Breaker {
            state: State::Closed,
            failures: 0,
            opened_at: Instant::now(),
        });
        match bucket.state {
            State::HalfOpen => {
                bucket.state = State::Open;
                bucket.opened_at = Instant::now();
                bucket.failures = 0;
            }
            State::Closed => {
                bucket.failures += 1;
                if bucket.failures >= self.fail_threshold {
                    bucket.state = State::Open;
                    bucket.opened_at = Instant::now();
                    bucket.failures = 0;
                }
            }
            State::Open => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_and_recovers() {
        let guard = Guard::new(true, 2, Duration::from_millis(10));
        assert!(guard.before(1));
        guard.failure(1);
        assert!(guard.before(1));
        guard.failure(1);
        assert!(!guard.before(1));
        std::thread::sleep(Duration::from_millis(15));
        assert!(guard.before(1));
        assert!(!guard.before(1));
        guard.success(1);
        assert!(guard.before(1));
    }

    #[test]
    fn disabled_guard_always_passes() {
        let guard = Guard::new(false, 1, Duration::ZERO);
        guard.failure(1);
        assert!(guard.before(1));
    }
}
