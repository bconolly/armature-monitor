//! The page's link to the server as a state machine. Pure: the caller owns the socket, the
//! clock and the random number, and this only says what state the link is in and when to retry.
//!
//! Writes (approve, save) are allowed only in `Live`, and `Live` is reached only by a snapshot,
//! so a page that has just reconnected shows server state before it can act on it. No
//! transition returns a write: the only effect is "retry later".

/// First retry delay.
pub const BASE_MS: u64 = 500;
/// No delay is longer than this.
pub const CAP_MS: u64 = 10_000;
/// Jitter only shortens a delay, by at most this many thousandths, so the cap still holds.
pub const MAX_JITTER_PERMILLE: u32 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// The first socket, before its first snapshot.
    Connecting {
        attempt: u32,
    },
    Live,
    /// The socket dropped. `last_data_ms` is when the last frame arrived, if any ever did.
    Reconnecting {
        attempt: u32,
        last_data_ms: Option<u64>,
    },
}

/// What the caller must do after a transition. There is deliberately no write variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    RetryIn { delay_ms: u64 },
}

/// Delay before retry number `attempt` (1 is the first). Doubles from `BASE_MS`, capped, then
/// shortened by `jitter_permille` (clamped). For a fixed jitter it never decreases with attempt.
pub fn backoff_ms(attempt: u32, jitter_permille: u32) -> u64 {
    let doublings = attempt.saturating_sub(1).min(16);
    let raw = (BASE_MS << doublings).min(CAP_MS);
    let jitter = u64::from(jitter_permille.min(MAX_JITTER_PERMILLE));
    raw - raw * jitter / 1000
}

impl Default for Connection {
    fn default() -> Self {
        Connection::Connecting { attempt: 1 }
    }
}

impl Connection {
    /// A snapshot arrived: the server's state now replaces the page's, so the link is live.
    pub fn snapshot_received(self) -> (Self, Effect) {
        (Connection::Live, Effect::None)
    }

    /// The socket closed or failed to open.
    pub fn closed(self, last_data_ms: Option<u64>, jitter_permille: u32) -> (Self, Effect) {
        let attempt = match self {
            Connection::Reconnecting { attempt, .. } => attempt.saturating_add(1),
            _ => 1,
        };
        let last_data_ms = match self {
            Connection::Reconnecting {
                last_data_ms: kept, ..
            } => kept.or(last_data_ms),
            _ => last_data_ms,
        };
        (
            Connection::Reconnecting {
                attempt,
                last_data_ms,
            },
            Effect::RetryIn {
                delay_ms: backoff_ms(attempt, jitter_permille),
            },
        )
    }

    pub fn writes_enabled(&self) -> bool {
        matches!(self, Connection::Live)
    }

    /// Header text for the state.
    pub fn label(&self) -> String {
        match self {
            Connection::Connecting { .. } => "Connecting...".to_string(),
            Connection::Live => "Connected.".to_string(),
            Connection::Reconnecting { attempt, .. } => format!("Reconnecting (attempt {attempt})"),
        }
    }

    /// Banner text while the link is down, with the time of the last data when there was any.
    pub fn banner(&self) -> Option<String> {
        match self {
            Connection::Reconnecting { last_data_ms, .. } => Some(match last_data_ms {
                Some(ms) => format!(
                    "Connection lost. Showing last known state from {}.",
                    clock(*ms)
                ),
                None => "Connection lost. No data received yet.".to_string(),
            }),
            _ => None,
        }
    }
}

/// `HH:MM:SS UTC` for a Unix time in milliseconds.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000 % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Step {
        Snapshot,
        Closed(Option<u64>, u32),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            Just(Step::Snapshot),
            (proptest::option::of(any::<u64>()), 0u32..2000).prop_map(|(t, j)| Step::Closed(t, j)),
        ]
    }

    fn run(c: Connection, s: &Step) -> (Connection, Effect) {
        match s {
            Step::Snapshot => c.snapshot_received(),
            Step::Closed(t, j) => c.closed(*t, *j),
        }
    }

    #[test]
    fn backoff_doubles_from_500_to_the_cap() {
        let got: Vec<u64> = (1..=7).map(|a| backoff_ms(a, 0)).collect();
        assert_eq!(got, [500, 1000, 2000, 4000, 8000, 10_000, 10_000]);
    }

    #[test]
    fn a_drop_while_live_starts_reconnecting_at_attempt_one_and_keeps_the_last_data_time() {
        let (c, e) = Connection::Live.closed(Some(5000), 0);
        assert_eq!(
            c,
            Connection::Reconnecting {
                attempt: 1,
                last_data_ms: Some(5000)
            }
        );
        assert_eq!(e, Effect::RetryIn { delay_ms: 500 });
        assert!(!c.writes_enabled());
        assert_eq!(c.label(), "Reconnecting (attempt 1)");
        assert_eq!(
            c.banner().unwrap(),
            "Connection lost. Showing last known state from 00:00:05 UTC."
        );
    }

    #[test]
    fn only_a_snapshot_makes_the_link_live_again() {
        let (c, _) = Connection::Live.closed(Some(1), 0);
        let (c, _) = c.closed(None, 0);
        assert_eq!(
            c,
            Connection::Reconnecting {
                attempt: 2,
                last_data_ms: Some(1)
            }
        );
        let (c, e) = c.snapshot_received();
        assert_eq!((c, e), (Connection::Live, Effect::None));
        assert!(c.writes_enabled());
        assert_eq!(c.banner(), None);
        // The next outage counts from one again.
        assert_eq!(
            c.closed(Some(9), 0).0,
            Connection::Reconnecting {
                attempt: 1,
                last_data_ms: Some(9)
            }
        );
    }

    #[test]
    fn a_failed_first_connect_retries_and_has_no_data_time() {
        let (c, _) = Connection::default().closed(None, 0);
        assert_eq!(
            c.banner().unwrap(),
            "Connection lost. No data received yet."
        );
        assert!(!Connection::default().writes_enabled());
    }

    #[test]
    fn clock_wraps_at_a_day() {
        assert_eq!(clock(86_400_000 + 3_661_000), "01:01:01 UTC");
    }

    proptest! {
        #[test]
        fn backoff_never_decreases_and_never_exceeds_the_cap(
            a in prop_oneof![3 => 1u32..12, 1 => any::<u32>()],
            j in prop_oneof![3 => 0u32..=MAX_JITTER_PERMILLE, 1 => any::<u32>()],
        ) {
            let now = backoff_ms(a, j);
            let jc = u64::from(j.min(MAX_JITTER_PERMILLE));
            // Jitter shortens the capped delay, so the cap bound shrinks with it.
            prop_assert!(now <= CAP_MS - CAP_MS * jc / 1000);
            prop_assert!(now >= 1);
            prop_assert!(backoff_ms(a.saturating_add(1), j) >= now);
            // A larger jitter never lengthens the delay.
            prop_assert!(backoff_ms(a, j.saturating_add(1)) <= now);
        }

        #[test]
        fn transitions_stay_legal(steps in proptest::collection::vec(step(), 0..60)) {
            let mut c = Connection::default();
            for s in &steps {
                let (next, _) = run(c, s);
                match (s, next) {
                    (Step::Snapshot, n) => prop_assert_eq!(n, Connection::Live),
                    (Step::Closed(..), Connection::Reconnecting { attempt, .. }) => {
                        let before = match c {
                            Connection::Reconnecting { attempt, .. } => attempt,
                            _ => 0,
                        };
                        prop_assert!(attempt >= 1);
                        prop_assert_eq!(attempt, before.saturating_add(1).max(1));
                    }
                    (Step::Closed(..), n) => prop_assert!(false, "closed led to {n:?}"),
                }
                c = next;
            }
        }

        #[test]
        fn writes_are_enabled_only_when_live_and_no_effect_is_a_write(
            steps in proptest::collection::vec(step(), 0..60)
        ) {
            let mut c = Connection::default();
            for s in &steps {
                let (next, effect) = run(c, s);
                prop_assert_eq!(next.writes_enabled(), next == Connection::Live);
                // Effect has two variants, neither a write; a retry delay is within the cap.
                match effect {
                    Effect::None => {}
                    Effect::RetryIn { delay_ms } => prop_assert!(delay_ms <= CAP_MS),
                }
                c = next;
            }
        }
    }
}
