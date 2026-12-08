//! Wall clock adapter.

use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use monitor_core::gate::ApprovalDate;

use crate::ports::Clock;

/// Fixed on first use; `Instant` only moves forward.
fn started() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

pub struct SystemClock;

impl Clock for SystemClock {
    /// Milliseconds since the Unix epoch; a clock set before 1970 reads 0.
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }

    /// `Instant` stands still while a Mac sleeps, so a caller that needs real age must also
    /// compare `now_ms`.
    fn monotonic_ms(&self) -> u64 {
        u64::try_from(started().elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn today_local(&self) -> Option<ApprovalDate> {
        let d = jiff::Zoned::now().date();
        ApprovalDate::new(
            u8::try_from(d.day()).ok()?,
            u8::try_from(d.month()).ok()?,
            u16::try_from(d.year()).ok()?,
        )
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

    #[test]
    fn the_monotonic_reading_never_goes_back() {
        let c = SystemClock;
        let mut last = c.monotonic_ms();
        for _ in 0..1000 {
            let now = c.monotonic_ms();
            assert!(now >= last);
            last = now;
        }
    }

    #[test]
    fn today_is_a_plausible_local_date() {
        let d = SystemClock.today_local().unwrap();
        assert!(d.year >= 2024, "{d}");
    }
}
