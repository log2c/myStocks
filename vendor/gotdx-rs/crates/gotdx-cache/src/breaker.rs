use std::time::{Duration, Instant};

use tokio::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerState {
    Closed,
    Open,
    HalfOpen,
}

/// Source circuit breaker used by the cache layer.
pub struct Breaker {
    state: Mutex<(BreakerState, u32, Instant)>,
    fail_threshold: u32,
    open_timeout: Duration,
}

impl Breaker {
    pub fn new(fail_threshold: u32, open_timeout: Duration) -> Self {
        Self {
            state: Mutex::new((BreakerState::Closed, 0, Instant::now())),
            fail_threshold: fail_threshold.max(1),
            open_timeout,
        }
    }

    pub async fn before(&self) -> bool {
        let mut state = self.state.lock().await;
        match state.0 {
            BreakerState::Closed => true,
            BreakerState::Open => {
                if state.2.elapsed() >= self.open_timeout {
                    state.0 = BreakerState::HalfOpen;
                    true
                } else {
                    false
                }
            }
            BreakerState::HalfOpen => false,
        }
    }

    pub async fn success(&self) {
        let mut state = self.state.lock().await;
        state.0 = BreakerState::Closed;
        state.1 = 0;
    }

    pub async fn failure(&self) {
        let mut state = self.state.lock().await;
        match state.0 {
            BreakerState::HalfOpen => {
                state.0 = BreakerState::Open;
                state.2 = Instant::now();
                state.1 = 0;
            }
            BreakerState::Closed => {
                state.1 += 1;
                if state.1 >= self.fail_threshold {
                    state.0 = BreakerState::Open;
                    state.2 = Instant::now();
                    state.1 = 0;
                }
            }
            BreakerState::Open => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn opens_and_recovers() {
        let breaker = Breaker::new(1, Duration::from_millis(10));
        assert!(breaker.before().await);
        breaker.failure().await;
        assert!(!breaker.before().await);
        tokio::time::sleep(Duration::from_millis(15)).await;
        assert!(breaker.before().await);
        breaker.success().await;
        assert!(breaker.before().await);
    }
}
