//! Monitor lifetime for one project: which sessions are attached, when to
//! drain and when to stop. Pure; time arrives as milliseconds on each input.

use super::SessionId;
use std::collections::HashSet;

/// Wait after the last session leaves; covers `/clear` (end then start).
pub const GRACE_MS: u64 = 10_000;
/// Stop after this long with no transcript growth and no open page, so a
/// session that crashed without its end hook cannot keep the monitor alive.
pub const IDLE_MS: u64 = 30 * 60 * 1000;
/// Most sessions tracked at once; a further distinct attach is refused.
pub const MAX_ATTACHED: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Attached {
        sessions: HashSet<SessionId>,
        last_activity: u64,
    },
    Draining {
        since: u64,
    },
    /// Terminal.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Attach(SessionId, u64),
    Detach(SessionId, u64),
    /// Transcript growth or an open page.
    Activity(u64),
    Tick(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The server removes its socket, releases the lock and exits.
    Stop,
    /// A 65th distinct session was not added.
    AttachRefused,
}

/// A monitor that starts for a first session.
pub fn start(session: SessionId, now: u64) -> State {
    State::Attached {
        sessions: HashSet::from([session]),
        last_activity: now,
    }
}

/// Pure transition. `Stopped` absorbs everything. Time that moves backwards
/// is treated as no time passing, never as a reason to stop or to panic.
pub fn step(state: State, input: Input) -> (State, Vec<Effect>) {
    match (state, input) {
        (State::Stopped, _) => (State::Stopped, Vec::new()),
        (State::Draining { .. }, Input::Attach(id, now)) => (start(id, now), Vec::new()),
        (State::Draining { since }, Input::Tick(now)) => {
            if now.saturating_sub(since) >= GRACE_MS {
                (State::Stopped, vec![Effect::Stop])
            } else {
                (State::Draining { since }, Vec::new())
            }
        }
        (s @ State::Draining { .. }, _) => (s, Vec::new()),
        (
            State::Attached {
                mut sessions,
                last_activity,
            },
            input,
        ) => {
            let mut effects = Vec::new();
            let mut last = last_activity;
            match input {
                Input::Attach(id, now) => {
                    if sessions.len() >= MAX_ATTACHED && !sessions.contains(&id) {
                        effects.push(Effect::AttachRefused);
                    } else {
                        sessions.insert(id);
                        last = last.max(now);
                    }
                }
                Input::Detach(id, now) => {
                    if sessions.remove(&id) && sessions.is_empty() {
                        return (State::Draining { since: now }, effects);
                    }
                }
                Input::Activity(now) => last = last.max(now),
                Input::Tick(now) => {
                    if now.saturating_sub(last) >= IDLE_MS {
                        return (State::Stopped, vec![Effect::Stop]);
                    }
                }
            }
            (
                State::Attached {
                    sessions,
                    last_activity: last,
                },
                effects,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn id(n: u32) -> SessionId {
        SessionId::parse(&format!("s-{n}")).unwrap()
    }

    fn run(mut s: State, inputs: &[Input]) -> (State, Vec<Effect>) {
        let mut all = Vec::new();
        for i in inputs {
            let (n, e) = step(s, i.clone());
            s = n;
            all.extend(e);
        }
        (s, all)
    }

    fn is_attached(s: &State) -> bool {
        matches!(s, State::Attached { .. })
    }

    fn count(s: &State) -> usize {
        match s {
            State::Attached { sessions, .. } => sessions.len(),
            _ => 0,
        }
    }

    #[test]
    fn last_detach_drains_and_tick_after_grace_stops() {
        let s = start(id(1), 0);
        let (s, e) = step(s, Input::Detach(id(1), 100));
        assert_eq!(s, State::Draining { since: 100 });
        assert!(e.is_empty());
        let (s, e) = step(s, Input::Tick(100 + GRACE_MS - 1));
        assert_eq!(s, State::Draining { since: 100 });
        assert!(e.is_empty());
        let (s, e) = step(s, Input::Tick(100 + GRACE_MS));
        assert_eq!(s, State::Stopped);
        assert_eq!(e, vec![Effect::Stop]);
    }

    #[test]
    fn end_then_start_within_grace_keeps_running() {
        let (s, e) = run(
            start(id(1), 0),
            &[
                Input::Detach(id(1), 1000),
                Input::Attach(id(2), 1000 + GRACE_MS - 1),
                Input::Tick(1000 + GRACE_MS + 5000),
            ],
        );
        assert!(matches!(s, State::Attached { .. }));
        assert!(e.is_empty());
    }

    #[test]
    fn detach_of_unknown_id_changes_nothing() {
        let s = start(id(1), 5);
        let (n, e) = step(s.clone(), Input::Detach(id(9), 50));
        assert_eq!(n, s);
        assert!(e.is_empty());
        let d = State::Draining { since: 3 };
        assert_eq!(step(d.clone(), Input::Detach(id(9), 4)).0, d);
    }

    #[test]
    fn attach_is_idempotent() {
        let s = start(id(1), 0);
        let (a, _) = step(s, Input::Attach(id(2), 1));
        let (b, _) = step(a.clone(), Input::Attach(id(2), 1));
        assert_eq!(a, b);
        assert_eq!(count(&b), 2);
    }

    #[test]
    fn a_second_session_keeps_it_attached_after_the_first_leaves() {
        let (s, _) = run(
            start(id(1), 0),
            &[
                Input::Attach(id(2), 1),
                Input::Detach(id(1), 2),
                Input::Tick(GRACE_MS * 3),
            ],
        );
        assert_eq!(count(&s), 1);
    }

    #[test]
    fn the_65th_distinct_attach_is_refused() {
        let mut s = start(id(0), 0);
        for n in 1..64 {
            s = step(s, Input::Attach(id(n), 0)).0;
        }
        assert_eq!(count(&s), 64);
        let (n, e) = step(s.clone(), Input::Attach(id(64), 0));
        assert_eq!(n, s);
        assert_eq!(e, vec![Effect::AttachRefused]);
        // an already attached id is still idempotent, not refused
        let (n2, e2) = step(s.clone(), Input::Attach(id(3), 0));
        assert_eq!(n2, s);
        assert!(e2.is_empty());
    }

    #[test]
    fn idle_limit_stops_even_while_attached_and_activity_defers_it() {
        let s = start(id(1), 0);
        let (s, e) = step(s, Input::Tick(IDLE_MS - 1));
        assert!(e.is_empty());
        let (s, _) = step(s, Input::Activity(IDLE_MS - 1));
        let (s, e) = step(s, Input::Tick(IDLE_MS + 10));
        assert!(e.is_empty() && matches!(s, State::Attached { .. }));
        let (s, e) = step(s, Input::Tick(IDLE_MS - 1 + IDLE_MS));
        assert_eq!(s, State::Stopped);
        assert_eq!(e, vec![Effect::Stop]);
    }

    #[test]
    fn stopped_ignores_everything() {
        for i in [
            Input::Attach(id(1), 0),
            Input::Detach(id(1), 0),
            Input::Activity(0),
            Input::Tick(u64::MAX),
        ] {
            let (s, e) = step(State::Stopped, i);
            assert_eq!(s, State::Stopped);
            assert!(e.is_empty());
        }
    }

    #[test]
    fn a_clock_that_moves_back_never_panics_or_stops_early() {
        let s = start(id(1), 1_000_000);
        let (s, e) = step(s, Input::Tick(5));
        assert!(e.is_empty() && matches!(s, State::Attached { .. }));
        let d = State::Draining { since: 1_000_000 };
        assert_eq!(step(d.clone(), Input::Tick(0)).0, d);
    }

    fn arb_input() -> impl Strategy<Value = (u8, u32, u64)> {
        (0u8..4, 0u32..80, 0u64..(IDLE_MS * 2))
    }

    fn to_input((k, n, _): (u8, u32, u64), now: u64) -> Input {
        match k {
            0 => Input::Attach(id(n), now),
            1 => Input::Detach(id(n), now),
            2 => Input::Activity(now),
            _ => Input::Tick(now),
        }
    }

    proptest! {
        // Every transition is checked against the stated invariants.
        #[test]
        fn sequences_keep_every_invariant(
            ops in proptest::collection::vec(arb_input(), 0..200),
        ) {
            let mut state = start(id(1000), 0);
            let mut now = 0u64;
            for op in ops {
                now += op.2 % (GRACE_MS * 2);
                let before = state.clone();
                let input = to_input(op, now);
                let (next, effects) = step(state, input.clone());
                // legal transitions and terminal Stopped
                if before == State::Stopped {
                    prop_assert_eq!(&next, &State::Stopped);
                    prop_assert!(effects.is_empty());
                }
                prop_assert_eq!(effects.contains(&Effect::Stop), next == State::Stopped && before != State::Stopped);
                if let State::Attached { sessions, .. } = &next {
                    prop_assert!(sessions.len() <= MAX_ATTACHED);
                    prop_assert!(!sessions.is_empty());
                }
                // never stopped while attached unless the idle limit passed
                if let (State::Attached { last_activity, .. }, State::Stopped) = (&before, &next) {
                    prop_assert!(now.saturating_sub(*last_activity) >= IDLE_MS);
                }
                // a drain stops only after the grace
                if let (State::Draining { since }, State::Stopped) = (&before, &next) {
                    prop_assert!(now.saturating_sub(*since) >= GRACE_MS);
                }
                // Draining is entered only by detaching the last session
                if matches!(next, State::Draining { .. }) && !matches!(before, State::Draining { .. }) {
                    let one = matches!(&before, State::Attached { sessions, .. } if sessions.len() == 1);
                    prop_assert!(one);
                    prop_assert!(matches!(input, Input::Detach(..)));
                }
                // Attach in Draining returns to Attached
                if let (State::Draining { .. }, Input::Attach(..)) = (&before, &input) {
                    prop_assert!(is_attached(&next));
                }
                state = next;
            }
        }

        #[test]
        fn attach_and_detach_track_membership(
            ids in proptest::collection::vec(0u32..70, 0..150),
            detach in proptest::collection::vec(any::<bool>(), 150),
        ) {
            // Keep one anchor attached so the state stays Attached.
            let mut s = start(id(1000), 0);
            let mut want: HashSet<u32> = HashSet::new();
            for (n, d) in ids.into_iter().zip(detach) {
                if d {
                    s = step(s, Input::Detach(id(n), 0)).0;
                    want.remove(&n);
                } else {
                    s = step(s, Input::Attach(id(n), 0)).0;
                    if want.len() < MAX_ATTACHED - 1 { want.insert(n); }
                }
            }
            if let State::Attached { sessions, .. } = &s {
                prop_assert!(sessions.len() <= MAX_ATTACHED);
                for n in &want { prop_assert!(sessions.contains(&id(*n))); }
            } else {
                prop_assert!(false, "anchor keeps it attached");
            }
        }

        #[test]
        fn attach_twice_equals_once(n in 0u32..60, now in 0u64..1_000_000) {
            let s = start(id(1000), 0);
            let once = step(s, Input::Attach(id(n), now)).0;
            let twice = step(once.clone(), Input::Attach(id(n), now)).0;
            prop_assert_eq!(once, twice);
        }

        #[test]
        fn detach_unknown_changes_nothing(n in 0u32..60, now in 0u64..1_000_000) {
            let s = start(id(1000), 0);
            prop_assert_eq!(step(s.clone(), Input::Detach(id(n), now)).0, s);
        }

        #[test]
        fn end_then_start_inside_grace_keeps_running(
            t in 0u64..1_000_000, gap in 0u64..GRACE_MS, after in 0u64..GRACE_MS,
        ) {
            let s = start(id(1), 0);
            let (s, _) = step(s, Input::Detach(id(1), t));
            let (s, _) = step(s, Input::Tick(t + gap / 2));
            let (s, _) = step(s, Input::Attach(id(2), t + gap));
            let (s, e) = step(s, Input::Tick(t + gap + after));
            prop_assert!(is_attached(&s));
            prop_assert!(e.is_empty());
        }
    }
}
