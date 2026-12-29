//! Screen-reader announcements for agent state changes. Pure, no IO.
//!
//! Inputs are the names, states and edit paths already on the snapshot, all
//! redacted and capped when the server ingested them, so this module never
//! sees raw transcript text. As the last step before speech, invisible
//! characters are dropped again and the result redacted again, so a source
//! that skipped ingest cannot put either into the live region. Names and paths
//! are cut to [`NAME_CAP`] and [`PATH_CAP`] so one long value cannot flood it.

use crate::redact::redact_line;
use crate::{Activity, ActivityKind, Edit, Snapshot, MAX_AGENTS};

/// Longest name spoken, in characters.
pub const NAME_CAP: usize = 64;
/// Most lines one update returns, the summary line included.
pub const MAX_LINES: usize = 4;
/// Longest file path spoken, in characters.
pub const PATH_CAP: usize = 80;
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
    /// The file a working agent is editing, as [`editing`] gives it.
    pub file: Option<String>,
    /// [`crate::EditSource::label`] of that edit, spoken after the path.
    pub source: Option<&'static str>,
}

/// The path of `agent`'s newest edit, when the agent is Working and that edit
/// is inside the active window, so an old file is not spoken after a sleep.
pub fn editing<'a>(snap: &'a Snapshot, agent: &str) -> Option<&'a str> {
    editing_edit(snap, agent).map(|e| e.path.as_str())
}

/// The label of the edit [`editing`] reports, when it was not a transcript edit.
pub fn editing_source(snap: &Snapshot, agent: &str) -> Option<&'static str> {
    editing_edit(snap, agent)?.source.label()
}

fn editing_edit<'a>(snap: &'a Snapshot, agent: &str) -> Option<&'a Edit> {
    let working = snap
        .activity
        .iter()
        .any(|a| a.name == agent && a.state == Activity::Working);
    let edit = snap
        .recent_edits
        .iter()
        .rfind(|e| e.agent.as_deref() == Some(agent))?;
    let fresh = snap.now_ms?.saturating_sub(edit.ts_ms) <= snap.active_window_ms;
    (working && fresh).then_some(edit)
}

/// What an awake agent is doing, in words, for its label; `None` when it is
/// between tools, which its state already says. `detail` is shown only for the
/// kinds that may carry it, and `file` only for editing.
pub fn label(kind: ActivityKind, detail: Option<&str>, file: Option<&str>) -> Option<String> {
    use ActivityKind::*;
    let (bare, verb) = match kind {
        Idle => return None,
        Thinking => ("thinking", "thinking"),
        Waiting => ("waiting for you", "waiting for you"),
        Reading => ("reading", "reading"),
        Searching => ("searching", "searching for"),
        Running => ("running a command", "running"),
        Editing => ("editing", "editing"),
        Delegating => ("delegating", "delegating"),
        Error => ("tool failed", "tool failed"),
    };
    let object = match kind {
        Editing => file.and_then(spoken_path),
        _ => detail.filter(|_| kind.carries_detail()).map(str::to_owned),
    };
    Some(object.map_or_else(|| bare.into(), |o| format!("{verb} {o}")))
}

/// What is remembered of an agent between updates.
#[derive(Debug)]
struct Seen {
    name: String,
    state: State,
    /// A file has been spoken, or was already open at the baseline, during
    /// this working stint.
    file_said: bool,
}

/// Remembers the last state of each agent.
///
/// A working agent gaining a file counts as one more change ("started
/// editing"), because the server sends the activity before the edit. It happens
/// once per working stint: later files are silent, so an agent hopping between
/// files cannot flood the screen reader.
///
/// The first update only records a baseline and announces nothing, so loading
/// the page does not read out the whole roster. After that an agent not seen
/// before counts as `Asleep`: it is announced when it first appears awake or
/// done, and stays silent when it appears asleep.
#[derive(Debug, Default)]
pub struct Announcer {
    last: Option<Vec<Seen>>,
}

fn clip(name: &str) -> String {
    redact_line(name).chars().take(NAME_CAP).collect()
}

/// The parent folder and file name of `path`, keeping the end when too long.
fn spoken_path(path: &str) -> Option<String> {
    // Redacted again, without invisible characters, before any cut.
    let clean = redact_line(path);
    let from = clean.rmatch_indices('/').nth(1).map_or(0, |(i, _)| i);
    let tail = clean[from..].trim_start_matches('/');
    let len = tail.chars().count();
    if len > PATH_CAP {
        let end: String = tail.chars().skip(len - (PATH_CAP - 1)).collect();
        return Some(format!("…{end}"));
    }
    (!tail.is_empty()).then(|| tail.to_string())
}

fn line(e: &Entry) -> String {
    let name = clip(&e.name);
    let what = match (e.state, e.file.as_deref()) {
        (State::Working, Some(path)) => {
            return match e.source {
                Some(label) => format!("{name} started editing {path} ({label})"),
                None => format!("{name} started editing {path}"),
            }
        }
        (State::Working, None) => "started working",
        (State::Reviewing, _) => "started reviewing",
        (State::Asleep, _) => "went to sleep",
        (State::Done, _) => "is done",
    };
    format!("{name} {what}")
}

/// First `MAX_ENTRIES` entries, one per whole name (the clipped one is only for
/// speech), paths made speakable.
/// Only a working agent keeps a file.
fn normalise(now: &[Entry]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for e in now.iter().take(MAX_ENTRIES) {
        if !out.iter().any(|o| o.name == e.name) {
            let file = e.file.as_deref().filter(|_| e.state == State::Working);
            out.push(Entry {
                name: e.name.clone(),
                state: e.state,
                file: file.and_then(spoken_path),
                source: e.source,
            });
        }
    }
    out
}

impl Announcer {
    /// Lines to announce for this update, in roster order: one per agent whose
    /// state changed or that has just started on its first file, and when more
    /// than `MAX_LINES` did, the first `MAX_LINES - 1` plus a count of the rest.
    pub fn observe(&mut self, now: &[Entry]) -> Vec<String> {
        let now = normalise(now);
        let prev = self.last.take();
        let mut next = Vec::with_capacity(now.len());
        let mut changed: Vec<&Entry> = Vec::new();
        for e in &now {
            let before = prev.iter().flatten().find(|p| p.name == e.name);
            let same = before.map_or(State::Asleep, |p| p.state) == e.state;
            let said = same && before.is_some_and(|p| p.file_said);
            if !same || (e.file.is_some() && !said) {
                changed.push(e);
            }
            next.push(Seen {
                name: e.name.clone(),
                state: e.state,
                file_said: said || e.file.is_some(),
            });
        }
        self.last = Some(next);
        if prev.is_none() {
            return Vec::new();
        }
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
    use crate::redact::visible::tests::{leaks, noisy};
    use proptest::prelude::*;

    fn e(name: &str, state: State) -> Entry {
        Entry {
            name: name.into(),
            state,
            file: None,
            source: None,
        }
    }

    fn editing_file(name: &str, path: &str) -> Entry {
        Entry {
            file: Some(path.into()),
            ..e(name, State::Working)
        }
    }

    /// The path as the server's ingest forwards it for an edit of `raw`.
    fn ingested(raw: &str) -> String {
        let line = serde_json::json!({"type":"assistant","timestamp":"2026-01-01T10:00:00Z",
            "message":{"content":[{"type":"tool_use","id":"t","name":"Edit",
            "input":{"file_path":raw,"old_string":"a","new_string":"b"}}]}});
        crate::ingest::extract::Extractor::new()
            .line(line.to_string().as_bytes())
            .into_iter()
            .find_map(|ev| match ev {
                crate::Event::Edit(x) => Some(x.path),
                _ => None,
            })
            .expect("an edit")
    }

    fn said(path: &str) -> Vec<String> {
        let mut a = Announcer::default();
        a.observe(&[]);
        a.observe(&[editing_file("dev", path)])
    }

    /// Characters that must never reach the live region.
    fn unspeakable(c: char) -> bool {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
    }

    #[test]
    fn a_working_agent_editing_a_file_is_announced_with_its_path() {
        assert_eq!(
            said("/work/src/parser.rs"),
            ["dev started editing src/parser.rs"]
        );
        assert_eq!(said("parser.rs"), ["dev started editing parser.rs"]);
        assert_eq!(said(""), ["dev started working"]);
    }

    #[test]
    fn the_first_file_of_a_working_stint_is_announced_once_and_later_files_are_silent() {
        let mut a = Announcer::default();
        a.observe(&[]);
        assert_eq!(
            a.observe(&[e("dev", State::Working)]),
            ["dev started working"]
        );
        assert_eq!(
            a.observe(&[editing_file("dev", "src/a.rs")]),
            ["dev started editing src/a.rs"]
        );
        for next in ["src/a.rs", "src/b.rs", "src/a.rs"] {
            assert!(a.observe(&[editing_file("dev", next)]).is_empty());
        }
        assert!(a.observe(&[e("dev", State::Working)]).is_empty());
        assert!(a.observe(&[editing_file("dev", "src/c.rs")]).is_empty());
        a.observe(&[e("dev", State::Asleep)]);
        assert_eq!(
            a.observe(&[editing_file("dev", "src/c.rs")]),
            ["dev started editing src/c.rs"]
        );
    }

    #[test]
    fn a_file_already_being_edited_at_page_load_stays_silent() {
        let mut a = Announcer::default();
        a.observe(&[editing_file("dev", "src/a.rs")]);
        assert!(a.observe(&[editing_file("dev", "src/b.rs")]).is_empty());
    }

    #[test]
    fn a_long_path_keeps_its_end_and_is_bounded() {
        let got = said(&format!("/p/{}/{}.rs", "d".repeat(300), "f".repeat(300)));
        let path = got[0].strip_prefix("dev started editing ").unwrap();
        assert_eq!(path.chars().count(), PATH_CAP);
        assert!(path.starts_with('…') && path.ends_with("fff.rs"), "{path}");
        let exact = "a".repeat(PATH_CAP);
        assert_eq!(said(&exact), [format!("dev started editing {exact}")]);
    }

    #[test]
    fn invisible_characters_are_dropped_and_cannot_hide_a_secret() {
        assert_eq!(
            said("/w/s\u{202e}rc/par\u{200b}ser.rs\n"),
            ["dev started editing src/parser.rs"]
        );
        // Even text that skipped ingest is redacted once the character is gone.
        let s = crate::ingest::fake_secret();
        let (head, tail) = s.split_at(3);
        let got = said(&format!("/w/{head}\u{200b}{tail}/lib.rs"));
        assert_eq!(got, ["dev started editing [REDACTED]/lib.rs"]);
    }

    #[test]
    fn invisible_characters_in_a_name_are_dropped() {
        let mut a = Announcer::default();
        a.observe(&[]);
        assert_eq!(
            a.observe(&[e("de\u{202e}v", State::Working)]),
            ["dev started working"]
        );
    }

    #[test]
    fn editing_is_the_newest_recent_edit_of_a_working_agent() {
        use crate::{Edit, Event, Snapshot};
        let edit = |id: &str, path: &str, agent: &str, ts_ms| {
            Event::Edit(Edit {
                source: crate::EditSource::Transcript,
                id: id.into(),
                path: path.into(),
                agent: Some(agent.into()),
                old: Default::default(),
                new: Default::default(),
                ts_ms,
            })
        };
        let seen = |agent: &str, ts_ms| Event::Activity {
            agent: agent.into(),
            ts_ms,
            kind: Default::default(),
            detail: None,
            tool: None,
        };
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 100_000 });
        s.apply(&seen("dev", 100_000));
        assert_eq!(editing(&s, "dev"), None);
        s.apply(&edit("1", "a.rs", "dev", 100_000));
        s.apply(&edit("2", "b.rs", "dev", 100_000));
        s.apply(&edit("3", "c.rs", "other", 100_000));
        assert_eq!(editing(&s, "dev"), Some("b.rs"));
        assert_eq!(editing(&s, "other"), None, "not known to be working");
        s.apply(&seen("code-reviewer", 100_000));
        s.apply(&edit("4", "r.rs", "code-reviewer", 100_000));
        assert_eq!(editing(&s, "code-reviewer"), None, "reviewing, not editing");
        // Awake again long after the last edit: that file is no longer current.
        let later = 100_000 + s.active_window_ms;
        s.apply(&Event::Tick { now_ms: later });
        assert_eq!(editing(&s, "dev"), Some("b.rs"), "the window edge counts");
        s.apply(&seen("dev", later + 1));
        s.apply(&Event::Tick { now_ms: later + 1 });
        assert_eq!(editing(&s, "dev"), None);
    }

    #[test]
    fn a_hook_edit_is_announced_as_one() {
        let mut a = Announcer::default();
        a.observe(&[e("dev", State::Working)]);
        let hooked = Entry {
            source: Some("hook edit"),
            ..editing_file("dev", "src/a.rs")
        };
        assert_eq!(
            a.observe(&[hooked]),
            ["dev started editing src/a.rs (hook edit)"]
        );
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

    #[test]
    fn each_kind_has_its_own_words_with_detail_only_where_allowed() {
        use ActivityKind::*;
        let cases = [
            (Idle, None, None),
            (Thinking, Some("thinking"), Some("thinking")),
            (Waiting, Some("waiting for you"), Some("waiting for you")),
            (Reading, Some("reading"), Some("reading x y")),
            (Searching, Some("searching"), Some("searching for x y")),
            (Running, Some("running a command"), Some("running x y")),
            (Editing, Some("editing"), Some("editing")),
            (Delegating, Some("delegating"), Some("delegating")),
            (Error, Some("tool failed"), Some("tool failed")),
        ];
        for (kind, bare, detailed) in cases {
            assert_eq!(label(kind, None, None).as_deref(), bare, "{kind:?}");
            let got = label(kind, Some("x y"), None);
            assert_eq!(got.as_deref(), detailed, "{kind:?}");
        }
    }

    #[test]
    fn only_the_editing_label_names_the_edited_file() {
        let file = Some("/work/src/parser.rs");
        assert_eq!(
            label(ActivityKind::Editing, None, file).as_deref(),
            Some("editing src/parser.rs")
        );
        assert_eq!(
            label(ActivityKind::Thinking, None, file).as_deref(),
            Some("thinking")
        );
    }

    fn kind() -> impl Strategy<Value = ActivityKind> {
        use ActivityKind::*;
        prop::sample::select(vec![
            Idle, Thinking, Waiting, Reading, Searching, Running, Editing, Delegating, Error,
        ])
    }

    proptest! {
        #[test]
        fn a_label_is_deterministic_and_shows_detail_only_for_kinds_that_carry_it(
            kind in kind(), detail in prop::option::of("Q[0-9]{6}"), file in prop::option::of(".{0,100}")
        ) {
            let got = label(kind, detail.as_deref(), file.as_deref());
            prop_assert_eq!(&got, &label(kind, detail.as_deref(), file.as_deref()));
            prop_assert_eq!(got.is_none(), kind == ActivityKind::Idle);
            if let (Some(text), Some(detail)) = (got, detail) {
                if kind != ActivityKind::Editing || file.is_none() {
                    prop_assert_eq!(text.contains(&detail), kind.carries_detail(), "{}", text);
                }
            }
        }
    }

    #[test]
    fn two_agents_whose_names_differ_only_past_the_cap_are_both_announced() {
        let (one, two) = ("x".repeat(NAME_CAP) + "1", "x".repeat(NAME_CAP) + "2");
        let mut a = Announcer::default();
        a.observe(&[e(&one, State::Asleep), e(&two, State::Asleep)]);
        let got = a.observe(&[e(&one, State::Asleep), e(&two, State::Working)]);
        assert_eq!(got.len(), 1);
        let got = a.observe(&[e(&one, State::Working), e(&two, State::Working)]);
        assert_eq!(got.len(), 1);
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
            (
                ".{0,100}",
                state(),
                prop::option::of(".{0,100}"),
                prop::option::of(Just("hook edit")),
            )
                .prop_map(|(name, state, file, source)| Entry {
                    name,
                    state,
                    file,
                    source,
                }),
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

        #[test]
        fn a_planted_secret_in_a_path_is_only_ever_announced_redacted(
            dir in "[a-z]{0,8}", file in "[a-z]{1,8}", at in 0usize..2,
            split in 0usize..=32, hidden in prop::sample::select(vec!["", "\u{200b}", "\u{202e}", "\u{2066}", "\u{feff}"]),
        ) {
            let s = crate::ingest::fake_secret();
            let (head, tail) = s.split_at(split.min(s.len()));
            let secret = format!("{head}{hidden}{tail}");
            let raw = if at == 0 {
                format!("/w/{dir}/{secret} /{file}.rs")
            } else {
                format!("/w/{dir}/{secret} {file}.rs")
            };
            let got = said(&ingested(&raw));
            prop_assert_eq!(got.len(), 1);
            prop_assert!(!got[0].contains(&"X".repeat(12)), "{:?}", got);
            prop_assert!(got[0].contains("[REDACTED]"), "{:?}", got);
        }

        #[test]
        fn no_shape_beside_a_removed_character_is_announced(text in noisy()) {
            let mut a = Announcer::default();
            a.observe(&[]);
            // Straight in, and as ingest would forward it.
            for path in [text.clone(), ingested(&text)] {
                for line in a.observe(&[editing_file(&text, &path)]) {
                    prop_assert!(!leaks(&line), "{:?}", line);
                }
                a.observe(&[]);
            }
        }

        #[test]
        fn announced_text_is_the_tail_of_the_redacted_path(
            path in "(/[a-zA-Z0-9_.]{1,40}){1,6}"
        ) {
            let redacted = ingested(&path);
            let got = said(&redacted);
            let spoken = got[0].strip_prefix("dev started editing ").unwrap();
            let spoken = spoken.trim_start_matches('…');
            prop_assert!(crate::redact::redact(&redacted).ends_with(spoken), "{} {}", redacted, spoken);
        }

        #[test]
        fn any_name_and_path_are_announced_bounded_and_printable(
            name in any::<String>(), path in any::<String>()
        ) {
            let mut a = Announcer::default();
            a.observe(&[]);
            for line in a.observe(&[editing_file(&name, &path)]) {
                prop_assert!(!line.chars().any(unspeakable), "{:?}", line);
                prop_assert!(line.chars().count() <= NAME_CAP + PATH_CAP + 20);
            }
        }

        #[test]
        fn a_working_stint_speaks_at_most_twice_however_the_files_change(
            files in prop::collection::vec(prop::option::of("[a-c]"), 1..30)
        ) {
            let mut a = Announcer::default();
            a.observe(&[]);
            let total: usize = files
                .into_iter()
                .map(|file| a.observe(&[Entry { file, ..e("dev", State::Working) }]).len())
                .sum();
            prop_assert!((1..=2).contains(&total));
        }
    }
}
