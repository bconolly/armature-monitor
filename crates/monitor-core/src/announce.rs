//! Screen-reader announcements for agent state changes. Pure, no IO.
//!
//! Inputs are the names and states already on the snapshot. Names were
//! redacted and capped when the server ingested them, so this module never
//! sees raw transcript text; it also cuts each name to [`NAME_CAP`] so one long
//! name cannot flood the live region.

use crate::MAX_AGENTS;

/// Longest name spoken, in characters.
pub const NAME_CAP: usize = 64;
/// Most lines one update returns, the summary line included.
pub const MAX_LINES: usize = 4;
/// Entries read per update; the roster can hold twice [`MAX_AGENTS`].
const MAX_ENTRIES: usize = 2 * MAX_AGENTS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Working,
    Reviewing,
    Asleep,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub state: State,
}

/// Remembers the last state of each agent.
///
/// The first update only records a baseline and announces nothing, so loading
/// the page does not read out the whole roster. After that an agent not seen
/// before counts as `Asleep`: it is announced when it first appears awake or
/// done, and stays silent when it appears asleep.
#[derive(Debug, Default)]
pub struct Announcer {
    last: Option<Vec<Entry>>,
}

fn clip(name: &str) -> String {
    name.chars().take(NAME_CAP).collect()
}

fn line(e: &Entry) -> String {
    let what = match e.state {
        State::Working => "started working",
        State::Reviewing => "started reviewing",
        State::Asleep => "went to sleep",
        State::Done => "is done",
    };
    format!("{} {what}", e.name)
}

/// First `MAX_ENTRIES` entries, one per name, names clipped.
fn normalise(now: &[Entry]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for e in now.iter().take(MAX_ENTRIES) {
        let name = clip(&e.name);
        if !out.iter().any(|o| o.name == name) {
            out.push(Entry {
                name,
                state: e.state,
            });
        }
    }
    out
}

impl Announcer {
    /// Lines to announce for this update, in roster order: one per agent whose
    /// state changed, and when more than `MAX_LINES` changed, the first
    /// `MAX_LINES - 1` plus a count of the rest.
    pub fn observe(&mut self, now: &[Entry]) -> Vec<String> {
        let now = normalise(now);
        let Some(prev) = self.last.replace(now.clone()) else {
            return Vec::new();
        };
        let changed: Vec<&Entry> = now
            .iter()
            .filter(|e| {
                let before = prev
                    .iter()
                    .find(|p| p.name == e.name)
                    .map_or(State::Asleep, |p| p.state);
                before != e.state
            })
            .collect();
        if changed.len() <= MAX_LINES {
            return changed.into_iter().map(line).collect();
        }
        let mut out: Vec<String> = changed[..MAX_LINES - 1].iter().map(|e| line(e)).collect();
        out.push(format!(
            "{} more agents changed state",
            changed.len() - (MAX_LINES - 1)
        ));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn e(name: &str, state: State) -> Entry {
        Entry {
            name: name.into(),
            state,
        }
    }

    #[test]
    fn first_update_is_a_silent_baseline() {
        let mut a = Announcer::default();
        assert!(a.observe(&[e("dev", State::Working)]).is_empty());
    }

    #[test]
    fn same_state_twice_announces_nothing_and_a_change_announces_once() {
        let mut a = Announcer::default();
        a.observe(&[e("dev", State::Asleep)]);
        assert_eq!(
            a.observe(&[e("dev", State::Working)]),
            ["dev started working"]
        );
        assert!(a.observe(&[e("dev", State::Working)]).is_empty());
        assert_eq!(a.observe(&[e("dev", State::Done)]), ["dev is done"]);
    }

    #[test]
    fn a_new_agent_after_the_baseline_counts_as_asleep_before() {
        let mut a = Announcer::default();
        a.observe(&[]);
        assert_eq!(
            a.observe(&[e("rev", State::Reviewing), e("idle", State::Asleep)]),
            ["rev started reviewing"]
        );
    }

    #[test]
    fn a_burst_is_coalesced_into_a_bounded_summary() {
        let mut a = Announcer::default();
        let asleep: Vec<_> = (0..10)
            .map(|i| e(&format!("a{i}"), State::Asleep))
            .collect();
        let awake: Vec<_> = (0..10)
            .map(|i| e(&format!("a{i}"), State::Working))
            .collect();
        a.observe(&asleep);
        let got = a.observe(&awake);
        assert_eq!(got.len(), MAX_LINES);
        assert_eq!(got[0], "a0 started working");
        assert_eq!(got[MAX_LINES - 1], "7 more agents changed state");
    }

    #[test]
    fn long_names_are_clipped_and_duplicates_collapse() {
        let long = "x".repeat(500);
        let mut a = Announcer::default();
        a.observe(&[]);
        let got = a.observe(&[e(&long, State::Working), e(&long, State::Done)]);
        assert_eq!(got.len(), 1);
        assert!(got[0].starts_with(&"x".repeat(NAME_CAP)));
        assert!(got[0].chars().count() < NAME_CAP + 20);
    }

    fn state() -> impl Strategy<Value = State> {
        prop_oneof![
            Just(State::Working),
            Just(State::Reviewing),
            Just(State::Asleep),
            Just(State::Done)
        ]
    }

    fn entries() -> impl Strategy<Value = Vec<Entry>> {
        prop::collection::vec(
            (".{0,100}", state()).prop_map(|(name, state)| Entry { name, state }),
            0..100,
        )
    }

    proptest! {
        #[test]
        fn an_unchanged_roster_never_announces(first in entries()) {
            let mut a = Announcer::default();
            a.observe(&first);
            prop_assert!(a.observe(&first).is_empty());
            prop_assert!(a.observe(&first).is_empty());
        }

        #[test]
        fn total_bounded_and_deterministic(seq in prop::collection::vec(entries(), 0..6)) {
            let (mut a, mut b) = (Announcer::default(), Announcer::default());
            for now in &seq {
                let got = a.observe(now);
                prop_assert!(got.len() <= MAX_LINES);
                prop_assert_eq!(&got, &b.observe(now));
            }
        }

        #[test]
        fn a_changed_state_is_announced_and_none_without_a_change(
            name in "[a-z-]{1,12}", from in state(), to in state()
        ) {
            let mut a = Announcer::default();
            a.observe(&[e(&name, from)]);
            let got = a.observe(&[e(&name, to)]);
            prop_assert_eq!(got.len(), usize::from(from != to));
        }
    }
}
