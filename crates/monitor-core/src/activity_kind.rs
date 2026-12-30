//! What an awake agent is doing, derived from its transcript or hook signals. Pure, no IO.

use crate::ingest::detail::Detail;
use crate::ingest::extract::id_fits;
#[cfg(test)]
use crate::ingest::extract::MAX_ID_CHARS;
use serde::{Deserialize, Serialize};

/// Shortest time a kind stays shown, so a tool that returns at once is still seen.
pub const HOLD_MS: u64 = 1_500;
/// An error stays shown longer than other kinds.
pub const ERROR_HOLD_MS: u64 = 4_000;

/// Declared lowest priority first, so the strongest of several signals is the maximum.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ActivityKind {
    #[default]
    Idle,
    Thinking,
    /// The main agent ended its turn. Ranked over thinking because the block that
    /// ends a turn can be a thinking block.
    Waiting,
    Reading,
    Searching,
    Running,
    Editing,
    Delegating,
    Error,
}

impl ActivityKind {
    /// Every kind, lowest priority first.
    pub const ALL: [ActivityKind; 9] = [
        Self::Idle,
        Self::Thinking,
        Self::Waiting,
        Self::Reading,
        Self::Searching,
        Self::Running,
        Self::Editing,
        Self::Delegating,
        Self::Error,
    ];

    pub fn hold_ms(self) -> u64 {
        if self == Self::Error {
            ERROR_HOLD_MS
        } else {
            HOLD_MS
        }
    }

    /// Only these may carry tool input to the browser.
    pub fn carries_detail(self) -> bool {
        matches!(self, Self::Reading | Self::Searching | Self::Running)
    }
}

/// One fact a transcript line or hook body shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal<'a> {
    Thinking,
    ToolUse(&'a str),
    ToolFailed,
    TurnEnded,
}

/// The one kind a line shows. A line with no signal is work between tools.
/// Only the main agent can be waiting for the owner.
pub fn line_kind(main: bool, signals: &[Signal<'_>]) -> ActivityKind {
    signals
        .iter()
        .map(|s| match *s {
            Signal::Thinking => ActivityKind::Thinking,
            Signal::ToolUse(tool) => tool_kind(tool),
            Signal::ToolFailed => ActivityKind::Error,
            Signal::TurnEnded if main => ActivityKind::Waiting,
            Signal::TurnEnded => ActivityKind::Idle,
        })
        .max()
        .unwrap_or_default()
}

fn tool_kind(tool: &str) -> ActivityKind {
    match tool {
        "Read" => ActivityKind::Reading,
        "Grep" | "Glob" => ActivityKind::Searching,
        "Bash" => ActivityKind::Running,
        "Edit" | "Write" | "MultiEdit" => ActivityKind::Editing,
        "Agent" => ActivityKind::Delegating,
        _ => ActivityKind::Idle,
    }
}

/// Ties a tool to its result by the id the record gives. The id is untrusted: it is
/// only ever compared, and is dropped when longer than an id can be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolLink {
    Use(String),
    Result(String),
}

/// A kind and the text shown with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub kind: ActivityKind,
    #[serde(default)]
    pub detail: Option<Detail>,
    /// Read when the signal is taken in, never kept with a shown kind.
    #[serde(skip)]
    pub tool: Option<ToolLink>,
}

/// The shown activity of one awake agent and what waits behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindState {
    pub shown: Observation,
    /// Clock reading the hold counts from; `None` until a tick follows the change.
    pub since_ms: Option<u64>,
    /// What the agent is doing now, shown once the hold ends.
    pub latest: Observation,
    /// An activity that began during a hold and has not been shown yet.
    pub queued: Option<Observation>,
    /// Id of the newest tool whose result has not arrived.
    #[serde(default)]
    pub open: Option<String>,
}

/// Next state. `observed` is a new signal, `None` a clock tick; `now_ms` is the last
/// clock reading. There is no state until the first signal.
pub fn derive_kind(
    prev: Option<&KindState>,
    observed: Option<&Observation>,
    now_ms: Option<u64>,
) -> Option<KindState> {
    let mut next = prev.cloned();
    match (next.as_mut(), observed.map(Observation::cleaned)) {
        (Some(state), Some(obs)) => state.observe(obs, now_ms),
        (Some(state), None) => state.tick(now_ms),
        (None, Some(obs)) => next = Some(KindState::first(obs)),
        (None, None) => {}
    }
    next
}

impl Observation {
    fn cleaned(&self) -> Self {
        Self {
            kind: self.kind,
            detail: self.detail.clone().filter(|_| self.kind.carries_detail()),
            tool: self.tool.clone().filter(|t| id_fits(t.id())),
        }
    }
}

impl ToolLink {
    fn id(&self) -> &str {
        match self {
            Self::Use(id) | Self::Result(id) => id,
        }
    }
}

impl KindState {
    fn first(mut obs: Observation) -> Self {
        let open = match obs.tool.take() {
            Some(ToolLink::Use(id)) => Some(id),
            _ => None,
        };
        let latest = if obs.kind == ActivityKind::Error {
            Observation::default()
        } else {
            obs.clone()
        };
        Self {
            shown: obs,
            since_ms: None,
            latest,
            queued: None,
            open,
        }
    }

    /// Keeps track of the newest running tool. `false` when the signal says nothing
    /// about what the agent is doing: it must not end that tool.
    fn follow_tool(&mut self, kind: ActivityKind, tool: Option<ToolLink>) -> bool {
        match tool {
            Some(ToolLink::Use(id)) => self.open = Some(id),
            Some(ToolLink::Result(id)) => {
                if self.open.as_ref().is_none_or(|open| *open == id) {
                    self.open = None;
                } else {
                    // Another tool's failure is still worth showing.
                    return kind == ActivityKind::Error;
                }
            }
            // A line with no signal, while a tool is still running.
            None if kind == ActivityKind::Idle && self.open.is_some() => return false,
            None => self.open = None,
        }
        true
    }

    fn observe(&mut self, mut obs: Observation, now_ms: Option<u64>) {
        if !self.follow_tool(obs.kind, obs.tool.take()) {
            return;
        }
        if obs.kind == ActivityKind::Error {
            // A failed tool leaves the agent between tools once the error has been
            // shown, unless a different tool is still running.
            if self.open.is_none() {
                self.latest = Observation::default();
            }
            if self.shown.kind == ActivityKind::Error {
                self.since_ms = None;
                return;
            }
            self.queued = Some(obs);
        } else {
            self.latest = obs.clone();
            // Resting kinds are only ever current: an old one is not worth showing late.
            let resting = matches!(obs.kind, ActivityKind::Idle | ActivityKind::Waiting);
            let outranked = self.queued.as_ref().is_some_and(|q| q.kind > obs.kind);
            if !resting && !outranked && obs != self.shown {
                self.queued = Some(obs);
            }
        }
        if self.held_long_enough(now_ms) {
            // Stamped by the next tick: the last clock reading may be older than this change,
            // and counting from it would cut the hold short.
            self.advance(None);
        }
    }

    fn tick(&mut self, now_ms: Option<u64>) {
        if self.since_ms.is_none() {
            self.since_ms = now_ms;
        } else if self.held_long_enough(now_ms) {
            self.advance(now_ms);
        }
    }

    fn held_long_enough(&self, now_ms: Option<u64>) -> bool {
        matches!((self.since_ms, now_ms), (Some(since), Some(now))
            if now.saturating_sub(since) >= self.shown.kind.hold_ms())
    }

    fn advance(&mut self, since_ms: Option<u64>) {
        // After an error the agent returns to what it is doing now, not to what it missed.
        let missed = self.queued.take();
        let next = match missed {
            Some(q) if self.shown.kind != ActivityKind::Error => q,
            _ => self.latest.clone(),
        };
        if next != self.shown {
            self.shown = next;
            self.since_ms = since_ms;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ActivityKind::*;

    fn obs(kind: ActivityKind) -> Observation {
        Observation {
            kind,
            ..Default::default()
        }
    }

    fn detailed(kind: ActivityKind, detail: &str) -> Observation {
        Observation {
            kind,
            detail: Detail::new(detail),
            tool: None,
        }
    }

    fn used(kind: ActivityKind, id: &str) -> Observation {
        Observation {
            tool: Some(ToolLink::Use(id.into())),
            ..obs(kind)
        }
    }

    fn result(kind: ActivityKind, id: &str) -> Observation {
        Observation {
            tool: Some(ToolLink::Result(id.into())),
            ..obs(kind)
        }
    }

    /// Drives `derive_kind` with a fake clock.
    #[derive(Default)]
    struct Fake {
        state: Option<KindState>,
        now: u64,
    }

    impl Fake {
        fn see(&mut self, o: Observation) -> ActivityKind {
            self.state = derive_kind(self.state.as_ref(), Some(&o), Some(self.now));
            self.kind()
        }

        fn tick(&mut self, now: u64) -> ActivityKind {
            self.now = now;
            self.state = derive_kind(self.state.as_ref(), None, Some(now));
            self.kind()
        }

        fn kind(&self) -> ActivityKind {
            self.state.as_ref().expect("a state").shown.kind
        }
    }

    // One test per signal row of the mockup; the asleep row belongs to the lifecycle.

    #[test]
    fn row_working_between_tools_is_idle() {
        assert_eq!(line_kind(true, &[]), Idle);
        assert_eq!(line_kind(false, &[Signal::ToolUse("mcp__a__b")]), Idle);
    }

    #[test]
    fn row_thinking() {
        assert_eq!(line_kind(false, &[Signal::Thinking]), Thinking);
    }

    #[test]
    fn row_reading_or_searching() {
        let cases = [("Read", Reading), ("Grep", Searching), ("Glob", Searching)];
        for (tool, want) in cases {
            assert_eq!(line_kind(true, &[Signal::ToolUse(tool)]), want, "{tool}");
        }
    }

    #[test]
    fn row_running_a_command() {
        assert_eq!(line_kind(true, &[Signal::ToolUse("Bash")]), Running);
    }

    #[test]
    fn row_editing() {
        for tool in ["Edit", "Write", "MultiEdit"] {
            assert_eq!(line_kind(true, &[Signal::ToolUse(tool)]), Editing, "{tool}");
        }
    }

    #[test]
    fn row_delegating() {
        assert_eq!(line_kind(true, &[Signal::ToolUse("Agent")]), Delegating);
    }

    #[test]
    fn row_tool_failed() {
        assert_eq!(line_kind(false, &[Signal::ToolFailed]), Error);
    }

    #[test]
    fn row_waiting_is_only_the_main_agent() {
        assert_eq!(line_kind(true, &[Signal::TurnEnded]), Waiting);
        assert_eq!(line_kind(false, &[Signal::TurnEnded]), Idle);
        assert_eq!(
            line_kind(true, &[Signal::Thinking, Signal::TurnEnded]),
            Waiting
        );
    }

    #[test]
    fn priority_runs_error_delegating_editing_running_searching_reading_thinking() {
        let strongest_first = [
            Signal::ToolFailed,
            Signal::ToolUse("Agent"),
            Signal::ToolUse("Edit"),
            Signal::ToolUse("Bash"),
            Signal::ToolUse("Grep"),
            Signal::ToolUse("Read"),
            Signal::Thinking,
        ];
        let kinds = [
            Error, Delegating, Editing, Running, Searching, Reading, Thinking,
        ];
        for (i, want) in kinds.into_iter().enumerate() {
            let mut weaker = strongest_first[i..].to_vec();
            weaker.reverse();
            assert_eq!(line_kind(true, &weaker), want);
        }
    }

    #[test]
    fn the_first_signal_shows_at_once() {
        assert_eq!(Fake::default().see(obs(Reading)), Reading);
    }

    #[test]
    fn a_quick_result_leaves_the_kind_up_for_the_hold() {
        let mut f = Fake::default();
        f.see(obs(Reading));
        f.tick(1_000);
        assert_eq!(f.see(obs(Idle)), Reading);
        assert_eq!(f.tick(1_000 + HOLD_MS - 1), Reading);
        assert_eq!(f.tick(1_000 + HOLD_MS), Idle);
    }

    #[test]
    fn a_tool_that_begins_and_ends_inside_a_hold_is_still_shown() {
        let mut f = Fake::default();
        f.see(obs(Thinking));
        f.tick(0);
        f.see(obs(Editing));
        f.see(obs(Idle));
        assert_eq!(f.tick(HOLD_MS), Editing);
        assert_eq!(f.tick(2 * HOLD_MS - 1), Editing);
        assert_eq!(f.tick(2 * HOLD_MS), Idle);
    }

    #[test]
    fn the_strongest_activity_waiting_behind_a_hold_is_shown_first() {
        let mut f = Fake::default();
        f.see(obs(Thinking));
        f.tick(0);
        f.see(obs(Editing));
        f.see(obs(Reading));
        assert_eq!(f.tick(HOLD_MS), Editing);
        assert_eq!(f.tick(2 * HOLD_MS), Reading);
    }

    #[test]
    fn a_second_command_inside_the_hold_shows_its_own_detail() {
        let mut f = Fake::default();
        f.see(detailed(Running, "one"));
        f.tick(0);
        f.see(detailed(Running, "two"));
        f.see(obs(Idle));
        f.tick(HOLD_MS);
        let shown = &f.state.as_ref().unwrap().shown;
        assert_eq!(shown, &detailed(Running, "two"));
    }

    #[test]
    fn a_change_after_the_hold_shows_at_once() {
        let mut f = Fake::default();
        f.see(obs(Reading));
        f.tick(0);
        f.tick(10_000);
        assert_eq!(f.see(obs(Running)), Running);
    }

    #[test]
    fn an_error_shows_for_four_seconds_then_returns_to_the_current_kind() {
        let mut f = Fake::default();
        f.see(obs(Running));
        f.tick(0);
        f.tick(HOLD_MS);
        assert_eq!(f.see(obs(Error)), Error);
        f.tick(2_000);
        // Came and went under the error: not the current kind when it ends.
        f.see(obs(Reading));
        assert_eq!(f.see(obs(Editing)), Error);
        assert_eq!(f.tick(2_000 + ERROR_HOLD_MS - 1), Error);
        assert_eq!(f.tick(2_000 + ERROR_HOLD_MS), Editing);
    }

    #[test]
    fn a_further_error_starts_the_four_seconds_again() {
        let mut f = Fake::default();
        f.see(obs(Error));
        f.tick(0);
        f.tick(3_000);
        f.see(obs(Error));
        f.tick(3_500);
        assert_eq!(f.tick(3_500 + ERROR_HOLD_MS - 1), Error);
        assert_eq!(f.tick(3_500 + ERROR_HOLD_MS), Idle);
    }

    #[test]
    fn an_error_behind_a_hold_waits_its_turn() {
        let mut f = Fake::default();
        f.see(obs(Reading));
        f.tick(0);
        assert_eq!(f.see(obs(Error)), Reading);
        assert_eq!(f.tick(HOLD_MS), Error);
    }

    #[test]
    fn only_the_newest_open_tools_result_ends_its_kind() {
        let mut f = Fake::default();
        f.see(used(Reading, "a"));
        f.tick(0);
        f.see(used(Running, "b"));
        f.tick(HOLD_MS);
        f.see(result(Idle, "a"));
        assert_eq!(f.tick(10_000), Running);
        assert_eq!(f.see(result(Idle, "b")), Idle);
    }

    #[test]
    fn a_line_with_no_signal_leaves_a_running_tool_shown() {
        let mut f = Fake::default();
        f.see(used(Running, "b"));
        f.tick(0);
        f.see(obs(Idle));
        assert_eq!(f.tick(10_000), Running);
    }

    #[test]
    fn a_newer_signal_ends_a_running_tool() {
        for newer in [
            obs(Thinking),
            used(Editing, "c"),
            obs(Waiting),
            used(Idle, "c"),
        ] {
            let mut f = Fake::default();
            f.see(used(Running, "b"));
            f.tick(0);
            let want = newer.kind;
            f.see(newer);
            assert_eq!(f.tick(10_000), want);
        }
    }

    #[test]
    fn another_tools_failure_shows_then_returns_to_the_running_one() {
        let mut f = Fake::default();
        f.see(used(Reading, "a"));
        f.see(used(Running, "b"));
        f.tick(0);
        f.tick(HOLD_MS);
        f.tick(2 * HOLD_MS);
        assert_eq!(f.see(result(Error, "a")), Error);
        f.tick(4_000);
        assert_eq!(f.tick(4_000 + ERROR_HOLD_MS), Running);
    }

    #[test]
    fn the_running_tools_own_failure_ends_it() {
        let mut f = Fake::default();
        f.see(used(Running, "b"));
        f.tick(0);
        f.tick(HOLD_MS);
        f.see(result(Error, "b"));
        f.tick(2_000);
        assert_eq!(f.tick(2_000 + ERROR_HOLD_MS), Idle);
    }

    #[test]
    fn an_id_longer_than_the_bound_is_not_kept() {
        let mut f = Fake::default();
        f.see(used(Running, &"x".repeat(MAX_ID_CHARS)));
        assert!(f.state.as_ref().unwrap().open.is_some());
        f.see(used(Running, &"x".repeat(MAX_ID_CHARS + 1)));
        assert_eq!(f.state.as_ref().unwrap().open, None);
    }

    #[test]
    fn all_lists_every_kind_once_in_priority_order() {
        let places: Vec<usize> = ActivityKind::ALL.iter().map(|&k| k as usize).collect();
        assert_eq!(
            places,
            (0..=ActivityKind::Error as usize).collect::<Vec<_>>()
        );
    }

    #[test]
    fn detail_is_dropped_for_kinds_that_may_not_carry_it() {
        for kind in ActivityKind::ALL {
            let mut f = Fake::default();
            f.see(detailed(kind, "x"));
            let got = f.state.unwrap().shown.detail;
            assert_eq!(got.is_some(), kind.carries_detail(), "{kind:?}");
        }
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        fn arb_kind() -> impl Strategy<Value = ActivityKind> {
            prop::sample::select(ActivityKind::ALL.to_vec())
        }

        fn arb_link() -> impl Strategy<Value = Option<ToolLink>> {
            proptest::option::of(prop_oneof![
                "[abc]".prop_map(ToolLink::Use),
                "[abc]".prop_map(ToolLink::Result),
            ])
        }

        fn arb_obs() -> impl Strategy<Value = Observation> {
            (arb_kind(), proptest::option::of("[ab]"), arb_link()).prop_map(|(kind, text, tool)| {
                let detail = text.and_then(|t: String| Detail::new(&t));
                Observation { kind, detail, tool }
            })
        }

        /// A signal, or the clock moving on by some milliseconds.
        fn arb_step() -> impl Strategy<Value = Result<Observation, u64>> {
            prop_oneof![
                arb_obs().prop_map(Ok),
                prop_oneof![0u64..2_000, 0u64..6_000].prop_map(Err),
            ]
        }

        fn arb_signal() -> impl Strategy<Value = Signal<'static>> {
            prop_oneof![
                Just(Signal::Thinking),
                Just(Signal::ToolFailed),
                Just(Signal::TurnEnded),
                prop::sample::select(vec![
                    "Read", "Grep", "Glob", "Bash", "Edit", "Write", "Agent", "other"
                ])
                .prop_map(Signal::ToolUse),
            ]
        }

        proptest! {
            #[test]
            fn priority_does_not_depend_on_the_order_of_signals(
                signals in prop::collection::vec(arb_signal(), 0..8), main in any::<bool>(),
            ) {
                let alone = signals
                    .iter()
                    .map(|s| line_kind(main, std::slice::from_ref(s)))
                    .max()
                    .unwrap_or_default();
                let mut reversed = signals.clone();
                reversed.reverse();
                prop_assert_eq!(line_kind(main, &signals), alone);
                prop_assert_eq!(line_kind(main, &reversed), alone);
            }

            #[test]
            fn any_line_sequence_yields_exactly_one_kind_and_holds_are_never_shortened(
                steps in prop::collection::vec(arb_step(), 1..80),
            ) {
                let mut f = Fake::default();
                // The shown activity and the clock when it appeared.
                let mut up: Option<(Observation, u64)> = None;
                let mut last_error_at = 0;
                for step in steps {
                    match step {
                        Ok(o) => {
                            if o.kind == Error && up.as_ref().is_some_and(|u| u.0.kind == Error) {
                                last_error_at = f.now;
                            }
                            f.see(o);
                        }
                        Err(dt) => {
                            if f.state.is_some() {
                                f.tick(f.now + dt);
                            } else {
                                f.now += dt;
                            }
                        }
                    }
                    let Some(state) = &f.state else { continue };
                    if up.as_ref().is_none_or(|u| u.0 != state.shown) {
                        if let Some((old, at)) = &up {
                            let from = if old.kind == Error { (*at).max(last_error_at) } else { *at };
                            prop_assert!(f.now - from >= old.kind.hold_ms(), "{:?}", old);
                        }
                        up = Some((state.shown.clone(), f.now));
                    }
                }
            }

            #[test]
            fn with_no_new_signal_the_shown_kind_settles_on_the_current_one(
                seen in prop::collection::vec(arb_step(), 0..40), first in arb_obs(),
            ) {
                let mut f = Fake::default();
                f.see(first);
                for step in seen {
                    match step {
                        Ok(o) => f.see(o),
                        Err(dt) => f.tick(f.now + dt),
                    };
                }
                for _ in 0..4 {
                    f.tick(f.now + ERROR_HOLD_MS);
                }
                let s = f.state.unwrap();
                prop_assert_eq!(&s.shown, &s.latest);
                prop_assert_eq!(s.queued, None);
                prop_assert!(s.shown.kind != Error);
            }

            #[test]
            fn a_result_for_another_tool_changes_nothing(
                seen in prop::collection::vec(arb_step(), 0..40), kind in arb_kind(),
            ) {
                let mut f = Fake::default();
                f.see(used(Running, "open"));
                for step in seen {
                    match step {
                        Ok(o) => f.see(o),
                        Err(dt) => f.tick(f.now + dt),
                    };
                }
                let other = result(if kind == Error { Idle } else { kind }, "other");
                let before = f.state.clone();
                if before.as_ref().is_some_and(|s| s.open.is_some()) {
                    f.see(other);
                    prop_assert_eq!(f.state, before);
                }
            }

            #[test]
            fn repeating_a_signal_or_a_tick_changes_nothing(
                seen in prop::collection::vec(arb_step(), 0..40), last in arb_step(),
            ) {
                let mut f = Fake::default();
                for step in seen {
                    match step {
                        Ok(o) => f.see(o),
                        Err(dt) if f.state.is_some() => f.tick(f.now + dt),
                        Err(_) => continue,
                    };
                }
                let now = match &last { Err(dt) => f.now + dt, Ok(_) => f.now };
                let observed = last.ok();
                let once = derive_kind(f.state.as_ref(), observed.as_ref(), Some(now));
                let twice = derive_kind(once.as_ref(), observed.as_ref(), Some(now));
                prop_assert_eq!(once, twice);
            }
        }
    }
}
