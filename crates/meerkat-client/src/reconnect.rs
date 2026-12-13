//! Reconnect pacing. Waits are background timer deadlines on the client's own task, never
//! driven by UI frames or polling.

use std::time::Duration;

use tokio::time::Instant;

/// Exponential reconnect backoff: `initial`, doubling, capped at `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    pub initial: Duration,
    pub max: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            initial: Duration::from_millis(250),
            max: Duration::from_secs(15),
        }
    }
}

pub(crate) struct Retry {
    backoff: Backoff,
    next: Duration,
}

impl Retry {
    pub(crate) fn new(backoff: Backoff) -> Self {
        Self {
            backoff,
            next: backoff.initial.min(backoff.max),
        }
    }

    /// Deadline of the next attempt, measured from now.
    pub(crate) fn next_deadline(&mut self) -> Instant {
        let delay = self.next;
        self.next = (self.next * 2).min(self.backoff.max);
        Instant::now() + delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_double_up_to_max() {
        let mut retry = Retry::new(Backoff {
            initial: Duration::from_millis(100),
            max: Duration::from_millis(350),
        });
        let mut delays = Vec::new();
        for _ in 0..4 {
            let start = Instant::now();
            delays.push((retry.next_deadline() - start).as_millis() / 10 * 10);
        }
        assert_eq!(delays, vec![100, 200, 350, 350]);
    }
}
