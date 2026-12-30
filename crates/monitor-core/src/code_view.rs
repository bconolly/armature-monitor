//! View model for the code panel: one tab per file, an activity chip on the
//! file an agent is writing, and gutter rows with syntax spans. Pure; no IO.
//!
//! Edit bodies are [`Redacted`](crate::redact::Redacted), so only redacted
//! and truncated text can reach this module. The
//! lines shown here are clipped again before they are highlighted, so the
//! highlighter never sees more than the diff caps allow.

use crate::diff::{diff, Diff, DiffKind, MAX_LINE_LEN};
use crate::highlight::{highlight_line, Span};
use crate::{Activity, Edit, Snapshot};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Most gutter rows drawn for one edit; the rest are counted in `more`.
pub const MAX_ROWS: usize = 400;

/// The agent writing a tab's file. `class` is the whole class attribute, one
/// of a fixed set of compile-time strings, never text taken from the agent
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chip {
    pub agent: String,
    pub class: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub path: String,
    pub active: bool,
    pub chip: Option<Chip>,
    /// [`crate::EditSource::label`] of the newest edit of this file, so a hook edit is marked.
    pub source: Option<&'static str>,
}

/// One gutter row. `sign` is `+`, `-` or a space, so added and removed lines
/// differ without colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: DiffKind,
    pub sign: &'static str,
    pub no: String,
    pub spans: Vec<Span>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeView {
    pub tabs: Vec<Tab>,
    /// Rows for the active tab's latest edit.
    pub rows: Vec<Row>,
    /// Rows left out beyond [`MAX_ROWS`].
    pub more: usize,
}

/// Fixed chip classes (`chip` plus the persona); the colours live in the
/// stylesheet.
pub fn persona_class(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    let has = |s: &str| n.contains(s);
    if has("security") {
        "chip p-security"
    } else if has("code") && has("review") {
        "chip p-code-reviewer"
    } else if has("architect") {
        "chip p-architect"
    } else if has("developer") {
        "chip p-developer"
    } else if has("judge") {
        "chip p-judge"
    } else if has("designer") {
        "chip p-designer"
    } else if has("reader") {
        "chip p-reader"
    } else {
        "chip p-generic"
    }
}

fn working(snap: &Snapshot, agent: &str) -> bool {
    snap.activity
        .iter()
        .any(|a| a.name == agent && a.state == Activity::Working)
}

/// Build the panel from a snapshot; the active tab is the latest edit's file.
pub fn build(snap: &Snapshot) -> CodeView {
    match snap.recent_edits.last() {
        Some(latest) => view_of(snap, &latest.path),
        None => CodeView::default(),
    }
}

/// The panel with `path`'s tab showing its latest edit, as a click on that
/// tab would; an unknown path shows the latest edit's file.
pub fn view_of(snap: &Snapshot, path: &str) -> CodeView {
    view_with(snap, path, rows)
}

/// Rows already built for an edit, so a redraw that did not change the shown
/// edit does not rerun the diff and the highlighter. Keyed by edit id and
/// guarded by a hash of the edit's content, so a reused id never serves stale
/// rows; ids no longer in `recent_edits` are dropped on each build.
#[derive(Default)]
pub struct RowCache {
    map: HashMap<String, (u64, (Vec<Row>, usize))>,
}

impl RowCache {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    fn rows(&mut self, e: &Edit) -> (Vec<Row>, usize) {
        let mut h = DefaultHasher::new();
        (e.old.as_str(), e.new.as_str()).hash(&mut h);
        let key = h.finish();
        match self.map.get(&e.id) {
            Some((k, v)) if *k == key => v.clone(),
            _ => {
                let v = rows(e);
                self.map.insert(e.id.clone(), (key, v.clone()));
                v
            }
        }
    }
}

/// [`build`] through a [`RowCache`]; the result is equal to the uncached one.
pub fn build_cached(snap: &Snapshot, cache: &mut RowCache) -> CodeView {
    match snap.recent_edits.last() {
        Some(latest) => view_of_cached(snap, &latest.path, cache),
        None => CodeView::default(),
    }
}

/// [`view_of`] through a [`RowCache`].
pub fn view_of_cached(snap: &Snapshot, path: &str, cache: &mut RowCache) -> CodeView {
    cache
        .map
        .retain(|id, _| snap.recent_edits.iter().any(|e| &e.id == id));
    view_with(snap, path, |e| cache.rows(e))
}

fn view_with(
    snap: &Snapshot,
    path: &str,
    rows_of: impl FnOnce(&Edit) -> (Vec<Row>, usize),
) -> CodeView {
    let edits = &snap.recent_edits;
    let Some(latest) = edits.last() else {
        return CodeView::default();
    };
    let shown = edits.iter().rfind(|e| e.path == path).unwrap_or(latest);
    let mut tabs: Vec<Tab> = Vec::new();
    for e in edits {
        if !tabs.iter().any(|t| t.path == e.path) {
            tabs.push(Tab {
                path: e.path.clone(),
                active: false,
                chip: None,
                source: None,
            });
        }
    }
    for t in &mut tabs {
        t.source = edits
            .iter()
            .rfind(|e| e.path == t.path)
            .and_then(|e| e.source.label());
        t.active = t.path == shown.path;
        t.chip = chip_for(snap, &t.path);
    }
    let (rows, more) = rows_of(shown);
    CodeView { tabs, rows, more }
}

/// The agent that last edited `path`, when that is also its newest edit
/// anywhere and it is Working now.
fn chip_for(snap: &Snapshot, path: &str) -> Option<Chip> {
    let last = snap.recent_edits.iter().rfind(|e| e.path == path)?;
    let agent = last.agent.as_deref()?;
    let newest = snap
        .recent_edits
        .iter()
        .rfind(|e| e.agent.as_deref() == Some(agent))?;
    (newest.path == path && working(snap, agent)).then(|| Chip {
        agent: agent.to_string(),
        class: persona_class(agent),
    })
}

fn clip(s: &str) -> &str {
    let mut end = s.len().min(MAX_LINE_LEN);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn rows(edit: &Edit) -> (Vec<Row>, usize) {
    let Diff { lines, omitted } = diff(edit.old.as_str(), edit.new.as_str());
    let more = omitted.saturating_add(lines.len().saturating_sub(MAX_ROWS));
    let rows = lines
        .into_iter()
        .take(MAX_ROWS)
        .map(|l| Row {
            kind: l.kind,
            sign: match l.kind {
                DiffKind::Added => "+",
                DiffKind::Removed => "-",
                DiffKind::Context => " ",
            },
            no: l
                .new_no
                .or(l.old_no)
                .map(|n| n.to_string())
                .unwrap_or_default(),
            spans: highlight_line(clip(&l.text)),
        })
        .collect();
    (rows, more)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::extract::Extractor;
    use crate::ingest::fake_secret;
    use crate::Event;
    use proptest::prelude::*;
    use serde_json::json;

    fn edit(id: usize, path: &str, agent: Option<&str>, old: &str, new: &str) -> Event {
        Event::Edit(Edit {
            source: crate::EditSource::Transcript,
            id: id.to_string(),
            path: path.into(),
            agent: agent.map(Into::into),
            old: old.into(),
            new: new.into(),
            ts_ms: id as u64,
        })
    }

    fn seen(agent: &str, ts_ms: u64) -> Event {
        Event::Activity {
            agent: agent.into(),
            ts_ms,
            kind: Default::default(),
            detail: None,
            tool: None,
        }
    }

    fn text(r: &Row) -> String {
        r.spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn a_tab_is_labelled_only_when_its_newest_edit_came_from_a_hook() {
        let mut s = Snapshot::default();
        s.apply(&edit(1, "a.rs", None, "", "x"));
        s.apply(&edit(2, "b.rs", None, "", "x"));
        s.apply(&Event::Edit(Edit {
            source: crate::EditSource::Hook,
            id: "h1".into(),
            path: "b.rs".into(),
            agent: None,
            old: "".into(),
            new: "y".into(),
            ts_ms: 3,
        }));
        let labels: Vec<_> = build(&s).tabs.iter().map(|t| t.source).collect();
        assert_eq!(labels, [None, Some("hook edit")]);
    }

    #[test]
    fn one_tab_per_path_and_the_latest_edit_is_active() {
        let mut s = Snapshot::default();
        for (i, p) in ["a.rs", "b.rs", "a.rs"].iter().enumerate() {
            s.apply(&edit(i, p, None, "", "x"));
        }
        let v = build(&s);
        let paths: Vec<_> = v.tabs.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths, ["a.rs", "b.rs"]);
        assert!(v.tabs[0].active && !v.tabs[1].active);
    }

    #[test]
    fn chip_shows_only_while_the_agent_is_working() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1_000 });
        s.apply(&seen("Developer", 1_000));
        s.apply(&edit(1, "a.rs", Some("Developer"), "", "x"));
        let chip = build(&s).tabs[0].chip.clone().expect("working");
        assert_eq!(
            (chip.agent.as_str(), chip.class),
            ("Developer", "chip p-developer")
        );
        s.apply(&Event::Tick {
            now_ms: 1_000 + s.active_window_ms + 1,
        });
        assert_eq!(build(&s).tabs[0].chip, None, "asleep");
    }

    #[test]
    fn a_reused_edit_id_with_new_text_is_not_served_stale() {
        let mut s = Snapshot::default();
        let mut cache = RowCache::default();
        s.apply(&edit(1, "a.rs", None, "", "one"));
        let first = build_cached(&s, &mut cache);
        let mut other = Snapshot::default();
        other.apply(&edit(1, "a.rs", None, "", "two"));
        let second = build_cached(&other, &mut cache);
        assert_ne!(second, first);
        assert_eq!(second, build(&other));
    }

    #[test]
    fn the_cache_drops_ids_that_left_the_recent_edits() {
        let mut s = Snapshot::default();
        let mut cache = RowCache::default();
        for i in 0..600 {
            s.apply(&edit(i, "a.rs", None, "", "x"));
            build_cached(&s, &mut cache);
        }
        assert!(cache.len() <= s.recent_edits.len());
    }

    #[test]
    fn chip_sits_on_the_agents_newest_file_only() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 5 });
        s.apply(&seen("dev", 5));
        s.apply(&edit(1, "a.rs", Some("dev"), "", "x"));
        s.apply(&edit(2, "b.rs", Some("dev"), "", "x"));
        let v = build(&s);
        assert_eq!(v.tabs[0].chip, None);
        assert!(v.tabs[1].chip.is_some());
    }

    #[test]
    fn gutter_signs_and_numbers_follow_the_diff() {
        let mut s = Snapshot::default();
        s.apply(&edit(
            1,
            "a.rs",
            None,
            "let a = 1;\nlet b = 2;",
            "let a = 1;\nlet c = 3;",
        ));
        let v = build(&s);
        let signs: Vec<_> = v.rows.iter().map(|r| r.sign).collect();
        assert_eq!(signs, [" ", "-", "+"]);
        assert_eq!(text(&v.rows[2]), "let c = 3;");
        assert_eq!(v.rows[2].no, "2");
    }

    #[test]
    fn a_chosen_tab_shows_its_own_latest_edit() {
        let mut s = Snapshot::default();
        s.apply(&edit(1, "a.rs", None, "", "one"));
        s.apply(&edit(2, "b.rs", None, "", "two"));
        let v = view_of(&s, "a.rs");
        assert_eq!(text(&v.rows[0]), "one");
        assert!(v.tabs[0].active && !v.tabs[1].active);
        assert_eq!(view_of(&s, "zzz"), build(&s));
    }

    #[test]
    fn a_new_file_has_no_phantom_removed_line() {
        let mut s = Snapshot::default();
        s.apply(&edit(1, "a.rs", None, "", "fn x() {}"));
        let v = build(&s);
        assert_eq!(v.rows.len(), 1);
        assert_eq!(v.rows[0].sign, "+");
    }

    fn signs_of(old: &str, new: &str) -> Vec<&'static str> {
        let mut s = Snapshot::default();
        s.apply(&edit(1, "a.rs", None, old, new));
        build(&s).rows.iter().map(|r| r.sign).collect()
    }

    #[test]
    fn an_edit_with_both_sides_empty_has_no_rows() {
        assert!(signs_of("", "").is_empty());
    }

    #[test]
    fn an_empty_side_never_pairs_with_a_blank_line() {
        assert_eq!(signs_of("a\n", ""), ["-"]);
        assert_eq!(signs_of("", "\nx"), ["+", "+"]);
    }

    #[test]
    fn text_that_redaction_empties_has_no_rows() {
        // Invisible characters are dropped, leaving nothing held.
        assert!(signs_of("\u{200b}", "\u{feff}").is_empty());
        assert_eq!(signs_of("\u{200b}", "x"), ["+"]);
    }

    #[test]
    fn rows_are_capped_and_long_lines_clipped() {
        let mut s = Snapshot::default();
        let body = (0..MAX_ROWS + 7)
            .map(|_| "y")
            .collect::<Vec<_>>()
            .join("\n");
        s.apply(&edit(1, "a.rs", None, "", &body));
        let v = build(&s);
        assert_eq!((v.rows.len(), v.more), (MAX_ROWS, 7));
        let long = "é".repeat(MAX_LINE_LEN);
        s.apply(&edit(2, "b.rs", None, "", &long));
        assert!(text(&build(&s).rows[0]).len() <= MAX_LINE_LEN);
    }

    #[test]
    fn rows_left_out_by_the_diff_are_still_counted() {
        let mut s = Snapshot::default();
        let body = "y\n".repeat(crate::diff::MAX_ROWS_OUT + 9);
        s.apply(&edit(1, "a.rs", None, "", &body));
        let held = s.recent_edits[0].new.as_str().lines().count();
        assert!(held > crate::diff::MAX_ROWS_OUT, "{held}");
        let v = build(&s);
        assert_eq!((v.rows.len(), v.more), (MAX_ROWS, held - MAX_ROWS));
    }

    #[test]
    fn redaction_happens_before_diffing() {
        // Two secrets that differ only in their value. Diffed raw they give a
        // removed and an added line; diffed after redaction they are equal,
        // so the line is context and no secret value is shown.
        let (a, b) = (fake_secret(), fake_secret().replace('X', "Y"));
        let block = json!({"type":"tool_use","id":"t","name":"Edit","input":{
            "file_path":"/p/a.rs","old_string":format!("k = \"{a}\"\nfn f() {{}}"),
            "new_string":format!("k = \"{b}\"\nfn g() {{}}")}});
        let line = json!({"type":"assistant","timestamp":"2026-01-01T10:00:00.000Z","message":{"role":"assistant","content":[block]}});
        let mut s = Snapshot::default();
        for e in Extractor::new().line(line.to_string().as_bytes()) {
            s.apply(&e);
        }
        let v = build(&s);
        assert_eq!(
            v.rows[0].sign, " ",
            "secret line is unchanged after redaction"
        );
        let all: String = v.rows.iter().map(text).collect();
        assert!(
            !all.contains("XXXXXXXX") && !all.contains("YYYYYYYY"),
            "{all}"
        );
    }

    fn event() -> impl Strategy<Value = Event> {
        let agent = prop::sample::select(vec!["dev", "Developer", "judge"]);
        let path = prop::sample::select(vec!["a.rs", "b.rs", "c.rs"]);
        prop_oneof![
            (
                0usize..50,
                path,
                prop::option::of(agent.clone()),
                ".{0,40}",
                ".{0,40}"
            )
                .prop_map(|(i, p, a, o, n)| edit(i, p, a, &o, &n)),
            (agent, 0u64..100_000).prop_map(|(a, t)| seen(a, t)),
            (0u64..100_000).prop_map(|t| Event::Tick { now_ms: t }),
        ]
    }

    proptest! {
        #[test]
        fn cached_view_equals_uncached_for_any_edit_sequence(
            evs in prop::collection::vec(event(), 0..30),
            path in "[a-c]\\.rs",
        ) {
            let mut s = Snapshot::default();
            let mut cache = RowCache::default();
            for e in &evs {
                s.apply(e);
                prop_assert_eq!(build_cached(&s, &mut cache), build(&s));
                prop_assert_eq!(view_of_cached(&s, &path, &mut cache), view_of(&s, &path));
            }
            // Second pass is served from the cache and must not drift.
            prop_assert_eq!(build_cached(&s, &mut cache), build(&s));
        }

        #[test]
        fn tabs_are_distinct_and_the_latest_edit_is_the_active_tab(
            evs in prop::collection::vec(event(), 0..40)
        ) {
            let mut s = Snapshot::default();
            for e in &evs { s.apply(e); }
            let v = build(&s);
            let mut paths: Vec<_> = v.tabs.iter().map(|t| t.path.clone()).collect();
            let n = paths.len();
            paths.sort();
            paths.dedup();
            prop_assert_eq!(paths.len(), n);
            let mut want: Vec<_> = s.recent_edits.iter().map(|e| e.path.clone()).collect();
            want.sort();
            want.dedup();
            prop_assert_eq!(paths, want);
            match s.recent_edits.last() {
                None => prop_assert!(v.tabs.is_empty() && v.rows.is_empty()),
                Some(last) => {
                    let active: Vec<_> = v.tabs.iter().filter(|t| t.active).collect();
                    prop_assert_eq!(active.len(), 1);
                    prop_assert_eq!(&active[0].path, &last.path);
                }
            }
        }

        #[test]
        fn a_chip_exists_only_for_a_working_agent(evs in prop::collection::vec(event(), 0..40)) {
            let mut s = Snapshot::default();
            for e in &evs { s.apply(e); }
            for t in &build(&s).tabs {
                if let Some(c) = &t.chip {
                    prop_assert!(
                        s.activity.iter().any(|a| a.name == c.agent && a.state == Activity::Working),
                        "{c:?}"
                    );
                }
            }
        }

        #[test]
        fn rows_rebuild_the_new_text_and_never_panic(old in ".{0,200}", new in ".{0,200}") {
            let mut s = Snapshot::default();
            s.apply(&edit(1, "a.rs", None, &old, &new));
            let v = build(&s);
            let shown: Vec<String> = v.rows.iter()
                .filter(|r| r.kind != DiffKind::Removed).map(text).collect();
            // The panel only ever sees the redacted body the edit holds.
            let held = s.recent_edits[0].new.as_str();
            let want: Vec<&str> = if held.is_empty() { vec![] } else { held.split('\n').collect() };
            prop_assert_eq!(shown, want);
            for r in &v.rows {
                prop_assert_eq!(r.sign == "+", r.kind == DiffKind::Added);
                prop_assert_eq!(r.sign == "-", r.kind == DiffKind::Removed);
            }
        }

        #[test]
        fn an_empty_old_text_gives_only_added_rows(new in "[a \n]{0,40}") {
            let mut s = Snapshot::default();
            s.apply(&edit(1, "a.rs", None, "", &new));
            prop_assert!(build(&s).rows.iter().all(|r| r.kind == DiffKind::Added));
        }

        #[test]
        fn rows_rebuild_both_sides_with_blank_lines(old in "[a\n]{0,12}", new in "[a\n]{0,12}") {
            let mut s = Snapshot::default();
            s.apply(&edit(1, "a.rs", None, &old, &new));
            let rows = build(&s).rows;
            for (skip, side) in [(DiffKind::Added, &old), (DiffKind::Removed, &new)] {
                let shown: Vec<String> =
                    rows.iter().filter(|r| r.kind != skip).map(text).collect();
                // A trailing newline both texts share (or the only text has) is no row.
                let ends_alike = |s: &str| s.is_empty() || s.ends_with('\n');
                let mut want: Vec<&str> = side.split('\n').collect();
                if side.is_empty() || (ends_alike(&old) && ends_alike(&new)) {
                    want.pop();
                }
                prop_assert_eq!(shown, want);
            }
        }
    }
}
