//! Wall clock adapter.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::ports::Clock;

pub struct SystemClock;

impl Clock for SystemClock {
    /// Milliseconds since the Unix epoch; a clock set before 1970 reads 0.
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_clock_is_after_2024_and_does_not_go_back() {
        let c = SystemClock;
        let (a, b) = (c.now_ms(), c.now_ms());
        assert!(a > 1_704_067_200_000, "{a}");
        assert!(b >= a);
    }
}
