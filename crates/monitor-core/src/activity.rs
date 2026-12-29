//! Agent activity lifecycle: Asleep, Working, Reviewing. Pure, no IO.

use crate::activity_kind::{derive_kind, ActivityKind, KindState, Observation};
use serde::{Deserialize, Serialize};

/// Default time after the last activity during which an agent counts as awake.
pub const DEFAULT_ACTIVE_WINDOW_MS: u64 = 30_000;

/// How far a record's timestamp may lead the tick clock and still count, so a
/// live record that lands between ticks is seen as activity.
pub const MAX_SKEW_MS: u64 = 10_000;

/// Maximum agents (and activity entries) a snapshot tracks.
pub const MAX_AGENTS: usize = 32;

/// Most new agent names admitted within any [`NEW_NAME_WINDOW_MS`]. Well above
/// the roles one session uses, and under [`MAX_AGENTS`] so one burst of made-up
/// names cannot fill the roster.
pub const MAX_NEW_NAMES: usize = 16;
pub const NEW_NAME_WINDOW_MS: u64 = 60_000;

/// Sliding-window limit on how fast new agent names are admitted.
#[derive(Debug, Default)]
pub struct NameLimiter {
    /// Admission times still inside the window; `None` until a clock is seen.
    admitted: Vec<Option<u64>>,
}

impl NameLimiter {
    /// The clock reads `now_ms`, which never moves back. Names admitted before
    /// there was a clock count from this reading.
    pub fn clock(&mut self, now_ms: u64) {
        for t in &mut self.admitted {
            t.get_or_insert(now_ms);
        }
        self.admitted
            .retain(|t| t.is_some_and(|t| now_ms.saturating_sub(t) < NEW_NAME_WINDOW_MS));
    }

    /// Takes one slot for a new name, or refuses when the window is full.
    pub fn admit(&mut self, now_ms: Option<u64>) -> bool {
        if let Some(now) = now_ms {
            self.clock(now);
        }
        let free = self.admitted.len() < MAX_NEW_NAMES;
        if free {
            self.admitted.push(now_ms);
        }
        free
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Activity {
    Asleep,
    Working,
    Reviewing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityInput {
    /// A record attributed to the agent, stamped `ts_ms`.
    Seen { ts_ms: u64 },
    /// The clock moved. It can only put an agent to sleep.
    Tick,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentActivity {
    pub name: String,
    pub state: Activity,
    pub last_ms: Option<u64>,
    /// Name of the tool the agent last used, only while it is awake.
    #[serde(default)]
    pub last_tool: Option<String>,
    /// What the agent is doing, only while it is awake.
    #[serde(default)]
    pub kind_state: Option<KindState>,
}

/// Reviewer roles show `Reviewing`, every other role `Working`.
pub fn is_reviewer(name: &str) -> bool {
    name.to_ascii_lowercase().contains("reviewer")
}

/// Whether a time leads the clock by at most [`MAX_SKEW_MS`] and trails it by at
/// most `window_ms`. Nothing is fresh before there is a clock.
fn is_fresh(ts_ms: u64, now_ms: Option<u64>, window_ms: u64) -> bool {
    now_ms.is_some_and(|n| {
        ts_ms.saturating_sub(n) <= MAX_SKEW_MS && n.saturating_sub(ts_ms) <= window_ms
    })
}

/// Next state. `last_ms` already includes this input. Awake only when the last
/// activity is fresh, so replayed history is judged by timestamps and never
/// leaves an agent awake.
pub fn transition(
    state: Activity,
    reviewer: bool,
    last_ms: Option<u64>,
    input: ActivityInput,
    now_ms: Option<u64>,
    window_ms: u64,
) -> Activity {
    let fresh = last_ms.is_some_and(|l| is_fresh(l, now_ms, window_ms));
    if !fresh || (input == ActivityInput::Tick && state == Activity::Asleep) {
        Activity::Asleep
    } else if reviewer {
        Activity::Reviewing
    } else {
        Activity::Working
    }
}

impl AgentActivity {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            state: Activity::Asleep,
            last_ms: None,
            last_tool: None,
            kind_state: None,
        }
    }

    pub fn step(&mut self, input: ActivityInput, now_ms: Option<u64>, window_ms: u64) {
        if let ActivityInput::Seen { ts_ms } = input {
            self.last_ms = Some(self.last_ms.map_or(ts_ms, |l| l.max(ts_ms)));
        }
        self.state = transition(
            self.state,
            is_reviewer(&self.name),
            self.last_ms,
            input,
            now_ms,
            window_ms,
        );
        if self.state == Activity::Asleep {
            self.last_tool = None;
            self.kind_state = None;
        } else if input == ActivityInput::Tick {
            self.kind_state = derive_kind(self.kind_state.as_ref(), None, now_ms);
        }
    }

    /// Takes in what a record stamped `ts_ms` shows. A sleeper has no kind, and a
    /// stale record replayed beside a live one says nothing about now.
    pub fn observe(
        &mut self,
        doing: &Observation,
        ts_ms: u64,
        now_ms: Option<u64>,
        window_ms: u64,
    ) {
        if self.state == Activity::Asleep {
            return;
        }
        let plain = Observation::default();
        let doing = if is_fresh(ts_ms, now_ms, window_ms) {
            doing
        } else if self.kind_state.is_none() {
            // Woken by an earlier time than this one: awake agents always have a kind.
            &plain
        } else {
            return;
        };
        self.kind_state = derive_kind(self.kind_state.as_ref(), Some(doing), now_ms);
    }

    /// The one kind an awake agent shows; `None` when it is asleep.
    pub fn kind(&self) -> Option<ActivityKind> {
        (self.state != Activity::Asleep).then(|| {
            self.kind_state
                .as_ref()
                .map_or_else(Default::default, |k| k.shown.kind)
        })
    }

    pub fn detail(&self) -> Option<&str> {
        Some(self.kind_state.as_ref()?.shown.detail.as_ref()?.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u64 = 30_000;

    #[test]
    fn seen_within_window_wakes_by_role() {
        let seen = ActivityInput::Seen { ts_ms: 1_000 };
        assert_eq!(
            transition(Activity::Asleep, false, Some(1_000), seen, Some(2_000), W),
            Activity::Working
        );
        assert_eq!(
            transition(Activity::Asleep, true, Some(1_000), seen, Some(2_000), W),
            Activity::Reviewing
        );
    }

    #[test]
    fn record_leading_the_clock_by_the_skew_is_awake_beyond_it_asleep() {
        let s = |ts| ActivityInput::Seen { ts_ms: ts };
        assert_eq!(
            transition(
                Activity::Asleep,
                false,
                Some(5 + MAX_SKEW_MS),
                s(0),
                Some(5),
                W
            ),
            Activity::Working
        );
        assert_eq!(
            transition(
                Activity::Asleep,
                false,
                Some(6 + MAX_SKEW_MS),
                s(0),
                Some(5),
                W
            ),
            Activity::Asleep
        );
    }

    #[test]
    fn tick_never_wakes() {
        assert_eq!(
            transition(
                Activity::Asleep,
                false,
                Some(1_000),
                ActivityInput::Tick,
                Some(1_500),
                W
            ),
            Activity::Asleep
        );
    }

    #[test]
    fn tick_after_window_sleeps_and_edge_is_awake() {
        let t = ActivityInput::Tick;
        assert_eq!(
            transition(Activity::Working, false, Some(0), t, Some(W), W),
            Activity::Working
        );
        assert_eq!(
            transition(Activity::Working, false, Some(0), t, Some(W + 1), W),
            Activity::Asleep
        );
    }

    #[test]
    fn stale_or_future_activity_or_no_clock_stays_asleep() {
        let s = |ts| ActivityInput::Seen { ts_ms: ts };
        assert_eq!(
            transition(Activity::Asleep, false, Some(0), s(0), Some(W + 1), W),
            Activity::Asleep
        );
        assert_eq!(
            transition(
                Activity::Asleep,
                false,
                Some(MAX_SKEW_MS + 6),
                s(9),
                Some(5),
                W
            ),
            Activity::Asleep
        );
        assert_eq!(
            transition(Activity::Asleep, false, Some(9), s(9), None, W),
            Activity::Asleep
        );
    }

    #[test]
    fn step_keeps_the_latest_timestamp() {
        let mut a = AgentActivity::new("developer");
        a.step(ActivityInput::Seen { ts_ms: 500 }, Some(600), W);
        a.step(ActivityInput::Seen { ts_ms: 100 }, Some(600), W);
        assert_eq!(a.last_ms, Some(500));
        assert_eq!(a.state, Activity::Working);
    }

    #[test]
    fn reviewer_names() {
        assert!(is_reviewer("code-reviewer") && is_reviewer("Security-Reviewer"));
        assert!(!is_reviewer("developer") && !is_reviewer("main"));
    }

    #[test]
    fn names_admitted_before_the_clock_count_from_its_first_reading() {
        let mut l = NameLimiter::default();
        assert!((0..MAX_NEW_NAMES).all(|_| l.admit(None)));
        assert!(!l.admit(None));
        l.clock(1_000);
        assert!(!l.admit(Some(1_000 + NEW_NAME_WINDOW_MS - 1)));
        assert!(l.admit(Some(1_000 + NEW_NAME_WINDOW_MS)));
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        fn arb_state() -> impl Strategy<Value = Activity> {
            prop_oneof![
                Just(Activity::Asleep),
                Just(Activity::Working),
                Just(Activity::Reviewing)
            ]
        }

        fn arb_input() -> impl Strategy<Value = ActivityInput> {
            prop_oneof![
                Just(ActivityInput::Tick),
                any::<u64>().prop_map(|ts_ms| ActivityInput::Seen { ts_ms })
            ]
        }

        proptest! {
            #[test]
            fn admissions_in_any_window_never_exceed_the_limit(
                gaps in proptest::collection::vec(prop_oneof![4 => 0u64..2_000, 1 => 0u64..200_000], 0..200),
            ) {
                let mut l = NameLimiter::default();
                let (mut now, mut taken) = (0u64, Vec::new());
                for gap in gaps {
                    now += gap;
                    let admitted = l.admit(Some(now));
                    let recent = taken.iter().filter(|t| now - **t < NEW_NAME_WINDOW_MS).count();
                    // Never over the limit, and never refused while there is room.
                    prop_assert_eq!(admitted, recent < MAX_NEW_NAMES);
                    if admitted {
                        taken.push(now);
                    }
                }
            }

            #[test]
            fn yields_only_asleep_or_the_role_state(
                s in arb_state(), rev in any::<bool>(), last in proptest::option::of(any::<u64>()),
                i in arb_input(), now in proptest::option::of(any::<u64>()), w in any::<u64>(),
            ) {
                let out = transition(s, rev, last, i, now, w);
                let awake = if rev { Activity::Reviewing } else { Activity::Working };
                prop_assert!(out == Activity::Asleep || out == awake);
            }

            #[test]
            fn tick_never_wakes(
                rev in any::<bool>(), last in proptest::option::of(any::<u64>()),
                now in proptest::option::of(any::<u64>()), w in any::<u64>(),
            ) {
                prop_assert_eq!(
                    transition(Activity::Asleep, rev, last, ActivityInput::Tick, now, w),
                    Activity::Asleep
                );
            }
        }
    }
}
