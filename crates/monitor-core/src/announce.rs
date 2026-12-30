//! Words for what agents are doing: the roster labels and the screen-reader
//! announcements. Pure, no IO; the caller passes the time in.
//!
//! Inputs are the names, kinds, details and edit paths already on the snapshot,
//! all redacted and capped when the server ingested them, so this module never
//! sees raw transcript text. As the last step before speech, invisible
//! characters are dropped again and the result redacted again, so a source
//! that skipped ingest cannot put either into the live region. Names and paths
//! are cut to [`NAME_CAP`] and [`PATH_CAP`] so one long value cannot flood it.
//! An announcement is never given a detail string, so it cannot speak one.

use crate::redact::redact_line;
use crate::{Activity, ActivityKind, Edit, Snapshot, MAX_AGENTS};

/// Longest name spoken, in characters.
pub const NAME_CAP: usize = 64;
/// Most lines one update returns, the summary line included.
pub const MAX_LINES: usize = 4;
/// Longest file path spoken, in characters.
pub const PATH_CAP: usize = 80;
/// Shortest time between two batches of lines.
pub const GAP_MS: u64 = 2_000;
/// An edit line waits this long: the path arrives just after the activity.
pub const SETTLE_MS: u64 = 500;
/// Entries read per update; the roster can hold twice [`MAX_AGENTS`].
const MAX_ENTRIES: usize = 2 * MAX_AGENTS;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// What an awake agent is doing; `None` for a sleeping or finished one.
    pub kind: Option<ActivityKind>,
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
        Editing => file.and_then(|f| spoken_path(f, PATH_CAP)),
        _ => detail.filter(|_| kind.carries_detail()).map(str::to_owned),
    };
    Some(object.map_or_else(|| bare.into(), |o| format!("{verb} {o}")))
}

/// An activity not yet spoken.
#[derive(Debug, Clone, Copy)]
struct Pending {
    kind: ActivityKind,
    since_ms: u64,
}

impl Pending {
    fn ready(self, now_ms: u64) -> bool {
        self.kind != ActivityKind::Editing || now_ms.saturating_sub(self.since_ms) >= SETTLE_MS
    }
}

/// What is remembered of an agent between updates.
#[derive(Debug, Default)]
struct Seen {
    /// The whole name: the clipped one is only for speech.
    name: String,
    kind: Option<ActivityKind>,
    /// The sources of edited files already taken up while awake. Each is news
    /// once: transcript and hook both report an edit, so they alternate.
    edit_sources: Vec<Option<&'static str>>,
    /// The last edit line spoken, until the agent turns to other work.
    edit_line: Option<String>,
    pending: Option<Pending>,
}

fn announced(kind: ActivityKind) -> bool {
    use ActivityKind::{Delegating, Editing, Error, Waiting};
    matches!(kind, Editing | Delegating | Error | Waiting)
}

impl Seen {
    fn baseline(e: &Entry) -> Self {
        Self {
            name: e.name.clone(),
            kind: e.kind,
            edit_sources: e.file.iter().map(|_| e.source).collect(),
            ..Self::default()
        }
    }

    /// Takes in one update, noting what there is now to say.
    fn take(&mut self, e: &Entry, now_ms: u64) {
        use ActivityKind::{Editing, Idle};
        let changed = self.kind != e.kind;
        self.kind = e.kind;
        let Some(kind) = e.kind else {
            self.edit_sources.clear();
            (self.edit_line, self.pending) = (None, None);
            return;
        };
        let quiet_or_editing = matches!(kind, Idle | Editing);
        if !quiet_or_editing {
            self.edit_line = None;
        }
        if changed && announced(kind) {
            self.pend(kind, now_ms);
        }
        // A file can arrive after its kind, or with no editing kind at all.
        if quiet_or_editing && e.file.is_some() && !self.edit_sources.contains(&e.source) {
            self.edit_sources.push(e.source);
            self.pend(Editing, now_ms);
        }
    }

    /// The newest activity wins, except that a failure not yet spoken stays.
    fn pend(&mut self, kind: ActivityKind, now_ms: u64) {
        let keep = self
            .pending
            .is_some_and(|p| p.kind == kind || p.kind == ActivityKind::Error);
        if !keep {
            self.pending = Some(Pending {
                kind,
                since_ms: now_ms,
            });
        }
    }

    /// The line now due for this agent, if any.
    fn speak(&mut self, e: &Entry, now_ms: u64) -> Option<String> {
        let kind = self.pending.filter(|p| p.ready(now_ms))?.kind;
        self.pending = None;
        let said = line(kind, &clip(&e.name), e);
        if kind == ActivityKind::Editing {
            if self.edit_line.as_ref() == Some(&said) {
                return None;
            }
            self.edit_line = Some(said.clone());
        }
        Some(said)
    }
}

/// Remembers what each agent was doing and speaks only of changes into
/// editing, delegating, error and waiting.
///
/// Lines go out in batches at least [`GAP_MS`] apart, holding one line per
/// agent, so a burst of updates cannot flood the screen reader and no agent is
/// spoken of twice within that time. A file that changes while its agent stays
/// editing is silent.
///
/// The first update only records a baseline and announces nothing, so loading
/// the page does not read out the whole roster.
#[derive(Debug, Default)]
pub struct Announcer {
    last: Option<Vec<Seen>>,
    spoke_ms: Option<u64>,
}

fn clip(name: &str) -> String {
    redact_line(name).chars().take(NAME_CAP).collect()
}

/// How a line marks an edit that was not from the transcript.
fn source_suffix(label: Option<&str>) -> String {
    label.map_or_else(String::new, |l| format!(" ({l})"))
}

/// The parent folder and file name of `path`, keeping the end when longer than
/// `cap` characters.
fn spoken_path(path: &str, cap: usize) -> Option<String> {
    // Redacted again, without invisible characters, before any cut.
    let clean = redact_line(path);
    let from = clean.rmatch_indices('/').nth(1).map_or(0, |(i, _)| i);
    let tail = clean[from..].trim_start_matches('/');
    let len = tail.chars().count();
    if len > cap {
        let end: String = tail.chars().skip(len - cap.saturating_sub(1)).collect();
        return Some(format!("…{end}"));
    }
    (!tail.is_empty()).then(|| tail.to_string())
}

/// `name` is already clipped and `e` already made speakable.
fn line(kind: ActivityKind, name: &str, e: &Entry) -> String {
    use ActivityKind::{Delegating, Error, Waiting};
    match (kind, e.file.as_deref()) {
        (Delegating, _) => format!("{name} started delegating"),
        (Error, _) => format!("{name}: tool failed"),
        (Waiting, _) => format!("{name} is waiting for you"),
        (_, Some(path)) => {
            let mark = source_suffix(e.source);
            format!("{name} started editing {path}{mark}")
        }
        (_, None) => format!("{name} started editing"),
    }
}

/// First `MAX_ENTRIES` entries, one per name, paths made speakable. Only an
/// awake agent keeps a file.
fn normalise(now: &[Entry]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for e in now.iter().take(MAX_ENTRIES) {
        if !out.iter().any(|o| o.name == e.name) {
            let file = e.file.as_deref().filter(|_| e.kind.is_some());
            out.push(Entry {
                // The mark shares the path's room, so the line stays as short.
                file: file.and_then(|f| {
                    let mark = source_suffix(e.source).chars().count();
                    spoken_path(f, PATH_CAP.saturating_sub(mark))
                }),
                ..e.clone()
            });
        }
    }
    out
}

impl Announcer {
    /// Lines to announce at `now_ms`, in roster order: at most one per agent,
    /// and when more than `MAX_LINES` are due, the first `MAX_LINES - 1` plus a
    /// count of the rest. Nothing is returned within [`GAP_MS`] of the last lines.
    pub fn observe(&mut self, now: &[Entry], now_ms: u64) -> Vec<String> {
        let now = normalise(now);
        let Some(mut prev) = self.last.take() else {
            self.last = Some(now.iter().map(Seen::baseline).collect());
            return Vec::new();
        };
        // A clock set back does not hold speech until it catches up.
        let open = self
            .spoke_ms
            .and_then(|t| now_ms.checked_sub(t))
            .is_none_or(|gone| gone >= GAP_MS);
        let mut due = Vec::new();
        let next = now.iter().map(|e| {
            let found = prev.iter().position(|p| p.name == e.name);
            let mut seen = found.map_or_else(
                || Seen {
                    name: e.name.clone(),
                    ..Seen::default()
                },
                |i| prev.swap_remove(i),
            );
            seen.take(e, now_ms);
            if open {
                due.extend(seen.speak(e, now_ms));
            }
            seen
        });
        self.last = Some(next.collect());
        if !due.is_empty() {
            self.spoke_ms = Some(now_ms);
        }
        if due.len() > MAX_LINES {
            let rest = due.len() - (MAX_LINES - 1);
            due.truncate(MAX_LINES - 1);
            due.push(format!("{rest} more agents changed state"));
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact::visible::tests::{leaks, noisy};
    use proptest::prelude::*;

    use ActivityKind::{Delegating, Editing, Error, Idle, Reading, Waiting};

    fn e(name: &str, kind: impl Into<Option<ActivityKind>>) -> Entry {
        Entry {
            name: name.into(),
            kind: kind.into(),
            file: None,
            source: None,
        }
    }

    fn editing_file(name: &str, path: &str) -> Entry {
        Entry {
            file: Some(path.into()),
            ..e(name, Editing)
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

    /// An announcer on a fake clock. Each update is spaced well past the gap,
    /// and looked at again once an edit line has settled.
    #[derive(Default)]
    struct Fake {
        a: Announcer,
        t: u64,
    }

    impl Fake {
        fn observe(&mut self, now: &[Entry]) -> Vec<String> {
            self.t += 10 * GAP_MS;
            let mut got = self.a.observe(now, self.t);
            got.extend(self.a.observe(now, self.t + SETTLE_MS));
            got
        }
    }

    fn said(path: &str) -> Vec<String> {
        let mut a = Fake::default();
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
        assert_eq!(said(""), ["dev started editing"]);
    }

    #[test]
    fn each_change_into_editing_is_announced_once_however_often_the_same_file_repeats() {
        let mut a = Fake::default();
        a.observe(&[]);
        let idle = |path| Entry {
            kind: Some(Idle),
            ..editing_file("dev", path)
        };
        assert_eq!(
            a.observe(&[editing_file("dev", "src/a.rs")]),
            ["dev started editing src/a.rs"]
        );
        // Files hopping while it stays editing, or the same file between tools: silent.
        assert!(a.observe(&[editing_file("dev", "src/b.rs")]).is_empty());
        assert!(a.observe(&[idle("src/a.rs")]).is_empty());
        assert!(a.observe(&[editing_file("dev", "src/a.rs")]).is_empty());
        assert!(a.observe(&[idle("src/b.rs")]).is_empty());
        assert_eq!(
            a.observe(&[editing_file("dev", "src/b.rs")]),
            ["dev started editing src/b.rs"]
        );
        // After other work, the same file is news again.
        assert!(a.observe(&[e("dev", Reading)]).is_empty());
        assert_eq!(
            a.observe(&[editing_file("dev", "src/b.rs")]),
            ["dev started editing src/b.rs"]
        );
        a.observe(&[e("dev", None)]);
        assert_eq!(
            a.observe(&[editing_file("dev", "src/b.rs")]),
            ["dev started editing src/b.rs"]
        );
    }

    #[test]
    fn an_edit_path_that_arrives_just_after_the_kind_is_in_the_one_line() {
        let mut a = Announcer::default();
        a.observe(&[], 0);
        assert!(a.observe(&[e("dev", Editing)], 10).is_empty(), "settling");
        let file = [editing_file("dev", "src/a.rs")];
        assert!(a.observe(&file, 20).is_empty());
        assert_eq!(
            a.observe(&file, 10 + SETTLE_MS),
            ["dev started editing src/a.rs"]
        );
    }

    #[test]
    fn a_burst_across_updates_is_one_batch_no_sooner_than_the_gap() {
        let mut a = Announcer::default();
        a.observe(&[], 0);
        assert_eq!(
            a.observe(&[e("dev", Waiting), e("rev", Idle)], 100),
            ["dev is waiting for you"]
        );
        let now = [e("dev", Delegating), e("rev", Error)];
        assert!(a.observe(&now, 200).is_empty());
        let later = [e("dev", Error), e("rev", Delegating)];
        assert!(a.observe(&later, 100 + GAP_MS - 1).is_empty());
        // One line each, the latest, except that a failure is not talked over.
        assert_eq!(
            a.observe(&later, 100 + GAP_MS),
            ["dev: tool failed", "rev: tool failed"]
        );
        assert!(a.observe(&later, 100 + 3 * GAP_MS).is_empty());
    }

    #[test]
    fn a_line_still_waiting_when_its_agent_falls_asleep_is_dropped() {
        let mut a = Announcer::default();
        a.observe(&[], 0);
        a.observe(&[e("dev", Error)], 1);
        a.observe(&[e("dev", Delegating)], 2);
        a.observe(&[e("dev", None)], 3);
        assert!(a.observe(&[e("dev", None)], 10 * GAP_MS).is_empty());
    }

    #[test]
    fn only_changes_into_the_four_kinds_are_announced() {
        use ActivityKind::{Running, Searching, Thinking};
        for quiet in [Idle, Thinking, Reading, Searching, Running] {
            let mut a = Fake::default();
            a.observe(&[e("dev", None)]);
            assert!(a.observe(&[e("dev", quiet)]).is_empty(), "{quiet:?}");
        }
        for (kind, line) in [
            (Editing, "dev started editing"),
            (Delegating, "dev started delegating"),
            (Error, "dev: tool failed"),
            (Waiting, "dev is waiting for you"),
        ] {
            let mut a = Fake::default();
            a.observe(&[e("dev", Idle)]);
            assert_eq!(a.observe(&[e("dev", kind)]), [line]);
            assert!(a.observe(&[e("dev", kind)]).is_empty());
        }
    }

    #[test]
    fn a_hook_edit_after_an_announced_transcript_edit_is_not_silent() {
        let mut a = Fake::default();
        a.observe(&[]);
        a.observe(&[editing_file("dev", "src/a.rs")]);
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
    fn alternating_transcript_and_hook_edits_say_each_source_once() {
        let mut a = Fake::default();
        a.observe(&[]);
        let plain = editing_file("dev", "src/a.rs");
        let hooked = Entry {
            source: Some("hook edit"),
            ..plain.clone()
        };
        for kind in [Editing, Idle] {
            a.observe(&[e("dev", None)]);
            let of = |x: &Entry| {
                [Entry {
                    kind: Some(kind),
                    ..x.clone()
                }]
            };
            assert_eq!(a.observe(&of(&plain)), ["dev started editing src/a.rs"]);
            assert_eq!(
                a.observe(&of(&hooked)),
                ["dev started editing src/a.rs (hook edit)"]
            );
            for again in [&plain, &hooked, &plain, &hooked] {
                assert!(a.observe(&of(again)).is_empty(), "{kind:?}");
            }
        }
    }

    #[test]
    fn a_file_already_being_edited_at_page_load_stays_silent() {
        let mut a = Fake::default();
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
        let mut a = Fake::default();
        a.observe(&[]);
        assert_eq!(
            a.observe(&[e("de\u{202e}v", Waiting)]),
            ["dev is waiting for you"]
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
        let mut a = Fake::default();
        a.observe(&[e("dev", Idle)]);
        let hooked = Entry {
            kind: Some(Idle),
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
        let mut a = Fake::default();
        assert!(a.observe(&[e("dev", Waiting)]).is_empty());
    }

    #[test]
    fn a_new_agent_after_the_baseline_counts_as_asleep_before() {
        let mut a = Fake::default();
        a.observe(&[]);
        assert_eq!(
            a.observe(&[e("rev", Delegating), e("idle", None)]),
            ["rev started delegating"]
        );
    }

    #[test]
    fn a_burst_is_coalesced_into_a_bounded_summary() {
        let mut a = Fake::default();
        let of = |kind| -> Vec<Entry> { (0..10).map(|i| e(&format!("a{i}"), kind)).collect() };
        a.observe(&of(Idle));
        let got = a.observe(&of(Waiting));
        assert_eq!(got.len(), MAX_LINES);
        assert_eq!(got[0], "a0 is waiting for you");
        assert_eq!(got[MAX_LINES - 1], "7 more agents changed state");
    }

    #[test]
    fn long_names_are_clipped_and_duplicates_collapse() {
        let long = "x".repeat(500);
        let mut a = Fake::default();
        a.observe(&[]);
        let got = a.observe(&[e(&long, Waiting), e(&long, Error)]);
        assert_eq!(got.len(), 1);
        assert!(got[0].starts_with(&"x".repeat(NAME_CAP)));
        assert!(got[0].chars().count() < NAME_CAP + 20);
    }

    #[test]
    fn two_agents_whose_names_differ_only_past_the_cap_are_both_announced() {
        let (one, two) = ("x".repeat(NAME_CAP) + "1", "x".repeat(NAME_CAP) + "2");
        let mut a = Fake::default();
        a.observe(&[e(&one, Idle), e(&two, Idle)]);
        assert_eq!(a.observe(&[e(&one, Idle), e(&two, Waiting)]).len(), 1);
        assert_eq!(a.observe(&[e(&one, Waiting), e(&two, Waiting)]).len(), 1);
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
        prop::sample::select(ActivityKind::ALL.to_vec())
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

    /// Any text, or text long enough to reach the spoken caps.
    fn any_or_long() -> impl Strategy<Value = String> {
        prop_oneof![any::<String>(), "[a-z ]{80,120}"]
    }

    fn held() -> impl Strategy<Value = Option<ActivityKind>> {
        prop::option::of(kind())
    }

    fn entry(name: &'static str) -> impl Strategy<Value = Entry> {
        let source = prop::option::of(Just("hook edit"));
        (name, held(), prop::option::of(".{0,100}"), source).prop_map(
            |(name, kind, file, source)| Entry {
                name,
                kind,
                file,
                source,
            },
        )
    }

    fn entries() -> impl Strategy<Value = Vec<Entry>> {
        prop::collection::vec(entry(".{0,100}"), 0..100)
    }

    proptest! {
        #[test]
        fn an_unchanged_roster_never_announces(first in entries()) {
            let mut a = Fake::default();
            a.observe(&first);
            prop_assert!(a.observe(&first).is_empty());
            prop_assert!(a.observe(&first).is_empty());
        }

        #[test]
        fn total_bounded_and_deterministic(seq in prop::collection::vec(entries(), 0..6)) {
            let (mut a, mut b) = (Fake::default(), Fake::default());
            for now in &seq {
                let got = a.observe(now);
                prop_assert!(got.len() <= MAX_LINES);
                prop_assert_eq!(&got, &b.observe(now));
            }
        }

        #[test]
        fn a_line_follows_only_a_change_into_one_of_the_four_kinds(
            name in "[a-z-]{1,12}", from in held(), to in held()
        ) {
            let mut a = Fake::default();
            a.observe(&[e(&name, from)]);
            let got = a.observe(&[e(&name, to)]);
            let into = from != to && matches!(to, Some(Editing | Delegating | Error | Waiting));
            prop_assert_eq!(got.len(), usize::from(into));
        }

        #[test]
        fn one_agent_is_never_spoken_of_twice_within_the_gap(
            steps in prop::collection::vec(
                (prop::collection::vec(entry("[ab]"), 0..3), 0u64..1_500), 1..60)
        ) {
            let mut a = Announcer::default();
            let (mut now, mut spoke) = (0u64, [None::<u64>; 2]);
            for (entries, dt) in steps {
                now += dt;
                for line in a.observe(&entries, now) {
                    let who = usize::from(line.starts_with('b'));
                    prop_assert!(spoke[who].is_none_or(|t| now - t >= GAP_MS), "{}", line);
                    spoke[who] = Some(now);
                }
            }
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
            let mut a = Fake::default();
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
            name in any_or_long(), path in any_or_long(),
            source in prop::sample::select(vec![None, Some("hook edit")])
        ) {
            let mut a = Fake::default();
            a.observe(&[]);
            for line in a.observe(&[Entry { source, ..editing_file(&name, &path) }]) {
                prop_assert!(!line.chars().any(unspeakable), "{:?}", line);
                prop_assert!(line.chars().count() <= NAME_CAP + PATH_CAP + 20);
            }
        }

        #[test]
        fn an_agent_that_stays_editing_speaks_once_more_than_its_edit_sources_at_most(
            files in prop::collection::vec(
                (prop::option::of("[a-c]"), prop::sample::select(vec![None, Some("hook edit")])),
                1..30)
        ) {
            let mut a = Fake::default();
            a.observe(&[]);
            // One line for turning to editing, and one for each source of a file.
            let sources: std::collections::HashSet<_> = files
                .iter()
                .filter_map(|(file, source)| file.as_ref().map(|_| *source))
                .collect();
            let most = 1 + sources.len().max(1);
            let total: usize = files
                .into_iter()
                .map(|(file, source)| {
                    a.observe(&[Entry { file, source, ..e("dev", Editing) }]).len()
                })
                .sum();
            prop_assert!((1..=most).contains(&total), "{total} of {most}");
        }
    }
}
