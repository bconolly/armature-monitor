//! The code panel: file tabs, the activity chip, and the diff with gutter
//! signs and syntax colour. What to show is decided in `monitor_core::code_view`;
//! this module only maps it onto the DOM, and every string goes in as text.

use crate::Dom;
use monitor_core::code_view::{view_of_cached, CodeView, Row, RowCache, Tab};
use monitor_core::diff::DiffKind;
use monitor_core::palette::TokenKind;
use monitor_core::Snapshot;
use std::cell::RefCell;

pub const PANEL_ID: &str = "code";

fn token_class(k: TokenKind) -> &'static str {
    match k {
        TokenKind::Plain => "tok-plain",
        TokenKind::Keyword => "tok-keyword",
        TokenKind::String => "tok-string",
        TokenKind::Comment => "tok-comment",
        TokenKind::Number => "tok-number",
        TokenKind::Punct => "tok-punct",
    }
}

/// The tab to focus after `key` while tab `current` of `len` has focus (APG tablist keys: arrows
/// wrap, Home and End jump). `None` for any other key, so the page leaves it alone.
pub fn next_tab(len: usize, current: usize, key: &str) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        "ArrowRight" => Some((current + 1) % len),
        "ArrowLeft" => Some((current + len - 1) % len),
        "Home" => Some(0),
        "End" => Some(len - 1),
        _ => None,
    }
}

fn row_class(r: &Row, typing: bool) -> &'static str {
    match r.kind {
        DiffKind::Added if typing => "ln add typing",
        DiffKind::Added => "ln add",
        DiffKind::Removed => "ln del",
        DiffKind::Context => "ln",
    }
}

fn with_text<D: Dom>(dom: &D, tag: &str, text: &str) -> D::Node {
    let n = dom.create(tag);
    dom.set_text(&n, text);
    n
}

fn render_tab<D: Dom>(dom: &D, tab: &Tab) -> D::Node {
    let b = dom.create("button");
    dom.set_attr(&b, "role", "tab");
    dom.set_attr(&b, "class", "tab");
    // The path is only ever read back as a value, never used as a selector.
    dom.set_attr(&b, "data-path", &tab.path);
    dom.set_attr(
        &b,
        "aria-selected",
        if tab.active { "true" } else { "false" },
    );
    if !tab.active {
        dom.set_attr(&b, "tabindex", "-1");
    }
    dom.append(&b, with_text(dom, "span", &tab.path));
    if let Some(label) = tab.source {
        // Text, not colour alone: the button's own name then reads "<path> hook edit".
        let mark = with_text(dom, "span", label);
        dom.set_attr(&mark, "class", "src");
        dom.append(&b, mark);
    }
    if let Some(c) = &tab.chip {
        let chip = with_text(dom, "span", &format!("{}: writing", c.agent));
        dom.set_attr(&chip, "class", c.class);
        dom.append(&b, chip);
    }
    b
}

fn render_row<D: Dom>(dom: &D, r: &Row, typing: bool) -> D::Node {
    let line = dom.create("div");
    dom.set_attr(&line, "class", row_class(r, typing));
    dom.append(&line, with_text(dom, "i", &r.no));
    dom.append(&line, with_text(dom, "s", r.sign));
    for s in &r.spans {
        let span = with_text(dom, "span", &s.text);
        dom.set_attr(&span, "class", token_class(s.kind));
        dom.append(&line, span);
    }
    line
}

/// Remembers the last drawn view so a redraw that changes nothing is skipped
/// (the 1 s tick would otherwise reset scroll and focus and replay the
/// typing-in animation) and only rows that are new get the animation.
#[derive(Default)]
pub struct CodePanel {
    last: RefCell<Option<CodeView>>,
    rows: RefCell<RowCache>,
    /// The file the owner chose with a tab. It is kept while that file stays among the recent
    /// edits, so a newer edit elsewhere does not pull the view away; the chip and gutter signs
    /// still describe the file on show. Once the file drops out, the latest edit shows again.
    selected: RefCell<Option<String>>,
}

impl CodePanel {
    /// Build the view for `snap` (diff and highlight are cached per edit id)
    /// and draw it.
    pub fn draw_snapshot<D: Dom>(&self, dom: &D, panel: &D::Node, snap: &Snapshot) {
        let Some(latest) = snap.recent_edits.last() else {
            self.selected.take();
            self.draw(dom, panel, &CodeView::default());
            return;
        };
        let mut selected = self.selected.borrow_mut();
        if selected
            .as_ref()
            .is_some_and(|p| !snap.recent_edits.iter().any(|e| &e.path == p))
        {
            *selected = None;
        }
        let path = selected.as_deref().unwrap_or(&latest.path);
        let view = view_of_cached(snap, path, &mut self.rows.borrow_mut());
        drop(selected);
        self.draw(dom, panel, &view);
    }

    /// Choose the file to show; the next `draw_snapshot` applies it.
    pub fn select(&self, path: &str) {
        *self.selected.borrow_mut() = Some(path.to_string());
    }

    pub fn draw<D: Dom>(&self, dom: &D, panel: &D::Node, view: &CodeView) {
        let mut last = self.last.borrow_mut();
        if last.as_ref() == Some(view) {
            return;
        }
        render(dom, panel, view, last.as_ref());
        *last = Some(view.clone());
    }
}

/// Draw `view`; added rows animate unless `prev` already showed the same row.
pub fn render<D: Dom>(dom: &D, panel: &D::Node, view: &CodeView, prev: Option<&CodeView>) {
    dom.clear(panel);
    if view.tabs.is_empty() {
        return;
    }
    let list = dom.create("div");
    dom.set_attr(&list, "role", "tablist");
    for t in &view.tabs {
        dom.append(&list, render_tab(dom, t));
    }
    dom.append(panel, list);
    let pane = dom.create("div");
    dom.set_attr(&pane, "role", "tabpanel");
    dom.set_attr(&pane, "class", "code");
    // A scrolling region must take focus so the keyboard can scroll it.
    dom.set_attr(&pane, "tabindex", "0");
    dom.set_attr(&pane, "aria-label", "Code of the selected file");
    for r in &view.rows {
        let typing = prev.is_none_or(|p| !p.rows.contains(r));
        dom.append(&pane, render_row(dom, r, typing));
    }
    if view.more > 0 {
        let more = with_text(dom, "div", &format!("... {} more lines", view.more));
        dom.set_attr(&more, "class", "ln more");
        dom.append(&pane, more);
    }
    dom.append(panel, pane);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDom;
    use monitor_core::code_view::build;
    use monitor_core::{Edit, Event, Snapshot};

    fn edit(id: &str, path: &str, agent: Option<&str>, old: &str, new: &str) -> Event {
        Event::Edit(Edit {
            source: monitor_core::EditSource::Transcript,
            id: id.into(),
            path: path.into(),
            agent: agent.map(Into::into),
            old: old.into(),
            new: new.into(),
            ts_ms: 0,
        })
    }

    fn drawn(s: &Snapshot) -> FakeDom {
        let dom = FakeDom::with_containers();
        render(&dom, &1, &build(s), None);
        dom
    }

    #[test]
    fn tabs_carry_roles_selection_and_the_chip_text() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1 });
        s.apply(&Event::Activity {
            agent: "Developer".into(),
            ts_ms: 1,
            kind: Default::default(),
            detail: None,
            tool: None,
        });
        s.apply(&edit("1", "a.rs", None, "", "x"));
        s.apply(&edit("2", "b.rs", Some("Developer"), "", "x"));
        let dom = drawn(&s);
        let [list, pane] = dom.children_of(1)[..] else {
            panic!("list and pane")
        };
        assert_eq!(dom.attr_of(list, "role").as_deref(), Some("tablist"));
        assert_eq!(dom.attr_of(pane, "role").as_deref(), Some("tabpanel"));
        let tabs = dom.children_of(list);
        let sel: Vec<_> = tabs
            .iter()
            .map(|t| dom.attr_of(*t, "aria-selected").unwrap())
            .collect();
        assert_eq!(sel, ["false", "true"]);
        assert_eq!(dom.children_of(tabs[0]).len(), 1, "no chip on a.rs");
        let chip = dom.children_of(tabs[1])[1];
        assert_eq!(dom.texts()[chip], "Developer: writing");
        assert_eq!(
            dom.attr_of(chip, "class").as_deref(),
            Some("chip p-developer")
        );
    }

    #[test]
    fn a_hook_edit_tab_shows_the_words_hook_edit_and_a_transcript_tab_does_not() {
        let mut s = Snapshot::default();
        s.apply(&edit("1", "a.rs", None, "", "x"));
        s.apply(&Event::Edit(Edit {
            source: monitor_core::EditSource::Hook,
            id: "h1".into(),
            path: "b.rs".into(),
            agent: None,
            old: "".into(),
            new: "y".into(),
            ts_ms: 0,
        }));
        let dom = drawn(&s);
        let [list, _] = dom.children_of(1)[..] else {
            panic!("list and pane")
        };
        let tabs = dom.children_of(list);
        assert_eq!(dom.children_of(tabs[0]).len(), 1, "no marker on a.rs");
        let mark = dom.children_of(tabs[1])[1];
        assert_eq!(dom.texts()[mark], "hook edit");
        assert_eq!(dom.attr_of(mark, "class").as_deref(), Some("src"));
    }

    #[test]
    fn arrow_home_and_end_move_between_tabs_and_wrap() {
        assert_eq!(next_tab(3, 0, "ArrowRight"), Some(1));
        assert_eq!(next_tab(3, 2, "ArrowRight"), Some(0));
        assert_eq!(next_tab(3, 0, "ArrowLeft"), Some(2));
        assert_eq!(next_tab(3, 1, "Home"), Some(0));
        assert_eq!(next_tab(3, 1, "End"), Some(2));
        assert_eq!(next_tab(3, 1, "a"), None);
        assert_eq!(next_tab(0, 0, "Home"), None);
    }

    fn selected_tabs(dom: &FakeDom) -> Vec<String> {
        dom.children_of(dom.children_of(1)[0])
            .iter()
            .map(|t| dom.attr_of(*t, "aria-selected").unwrap())
            .collect()
    }

    #[test]
    fn a_selected_tab_shows_its_file_and_survives_a_newer_edit() {
        let mut s = Snapshot::default();
        s.apply(&edit("1", "a.rs", None, "", "fn a() {}"));
        s.apply(&edit("2", "b.rs", None, "", "fn b() {}"));
        let (dom, panel) = (FakeDom::with_containers(), CodePanel::default());
        panel.draw_snapshot(&dom, &1, &s);
        assert_eq!(selected_tabs(&dom), ["false", "true"], "latest by default");
        panel.select("a.rs");
        panel.draw_snapshot(&dom, &1, &s);
        assert_eq!(selected_tabs(&dom), ["true", "false"]);
        let pane = dom.children_of(1)[1];
        let line = dom.children_of(pane)[0];
        assert!(dom.texts()[dom.children_of(line)[2]].contains("fn"));
        // A newer edit to another file keeps the owner's choice.
        s.apply(&edit("3", "c.rs", None, "", "let c = 3;"));
        panel.draw_snapshot(&dom, &1, &s);
        assert_eq!(selected_tabs(&dom), ["true", "false", "false"]);
    }

    #[test]
    fn a_selection_that_left_the_recent_edits_falls_back_to_the_latest() {
        let mut s = Snapshot::default();
        s.apply(&edit("1", "a.rs", None, "", "x"));
        s.apply(&edit("2", "b.rs", None, "", "y"));
        let (dom, panel) = (FakeDom::with_containers(), CodePanel::default());
        panel.select("gone.rs");
        panel.draw_snapshot(&dom, &1, &s);
        assert_eq!(selected_tabs(&dom), ["false", "true"]);
    }

    #[test]
    fn tabs_name_their_file_in_data_path() {
        let mut s = Snapshot::default();
        s.apply(&edit("1", "a.rs", None, "", "x"));
        let dom = drawn(&s);
        let tab = dom.children_of(dom.children_of(1)[0])[0];
        assert_eq!(dom.attr_of(tab, "data-path").as_deref(), Some("a.rs"));
    }

    #[test]
    fn the_pane_is_a_focusable_labelled_scroll_region() {
        let mut s = Snapshot::default();
        s.apply(&edit("1", "a.rs", None, "", "x"));
        let dom = drawn(&s);
        let pane = dom.children_of(1)[1];
        assert_eq!(dom.attr_of(pane, "tabindex").as_deref(), Some("0"));
        assert_eq!(
            dom.attr_of(pane, "aria-label").as_deref(),
            Some("Code of the selected file")
        );
    }

    proptest::proptest! {
        #[test]
        fn next_tab_is_always_in_range_and_arrows_cycle(len in 1usize..20, cur in 0usize..40) {
            let cur = cur % len;
            for k in ["ArrowRight", "ArrowLeft", "Home", "End"] {
                proptest::prop_assert!(next_tab(len, cur, k).unwrap() < len);
            }
            let mut i = cur;
            for _ in 0..len { i = next_tab(len, i, "ArrowRight").unwrap(); }
            proptest::prop_assert_eq!(i, cur);
            let back = next_tab(len, next_tab(len, cur, "ArrowRight").unwrap(), "ArrowLeft");
            proptest::prop_assert_eq!(back, Some(cur));
        }
    }

    #[test]
    fn gutter_shows_a_sign_for_added_and_removed_lines() {
        let mut s = Snapshot::default();
        s.apply(&edit(
            "1",
            "a.rs",
            None,
            "let a = 1;\nlet b = 2;",
            "let a = 1;\nlet c = 3;",
        ));
        let dom = drawn(&s);
        let pane = dom.children_of(1)[1];
        let signs: Vec<String> = dom
            .children_of(pane)
            .iter()
            .map(|l| dom.texts()[dom.children_of(*l)[1]].clone())
            .collect();
        assert_eq!(signs, [" ", "-", "+"]);
        let classes: Vec<_> = dom
            .children_of(pane)
            .iter()
            .map(|l| dom.attr_of(*l, "class").unwrap())
            .collect();
        assert_eq!(classes, ["ln", "ln del", "ln add typing"]);
    }

    #[test]
    fn spans_are_coloured_by_class_and_rebuild_the_line() {
        let mut s = Snapshot::default();
        s.apply(&edit("1", "a.rs", None, "", "let n = 1;"));
        let dom = drawn(&s);
        let line = dom.children_of(dom.children_of(1)[1])[0];
        let spans = dom.children_of(line)[2..].to_vec();
        let text: String = spans.iter().map(|c| dom.texts()[*c].clone()).collect();
        assert_eq!(text, "let n = 1;");
        assert_eq!(
            dom.attr_of(spans[0], "class").as_deref(),
            Some("tok-keyword")
        );
    }

    #[test]
    fn redrawing_replaces_and_no_edits_draws_nothing() {
        let mut s = Snapshot::default();
        let dom = drawn(&s);
        assert!(dom.children_of(1).is_empty());
        s.apply(&edit("1", "a.rs", None, "", "x"));
        let dom = FakeDom::with_containers();
        render(&dom, &1, &build(&s), None);
        render(&dom, &1, &build(&s), None);
        assert_eq!(dom.children_of(1).len(), 2);
    }

    fn typing_rows(dom: &FakeDom) -> usize {
        (0..dom.nodes.borrow().len())
            .filter(|i| {
                dom.attr_of(*i, "class")
                    .is_some_and(|c| c.contains("typing"))
            })
            .count()
    }

    /// Typing rows currently in the panel (the fake keeps cleared nodes).
    fn live_typing(dom: &FakeDom) -> usize {
        let Some(&pane) = dom.children_of(1).get(1) else {
            return 0;
        };
        dom.children_of(pane)
            .iter()
            .filter(|r| {
                dom.attr_of(**r, "class")
                    .is_some_and(|c| c.contains("typing"))
            })
            .count()
    }

    #[test]
    fn a_chip_only_change_redraws_without_typing() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1 });
        s.apply(&edit("1", "a.rs", Some("Developer"), "", "one"));
        let before = build(&s);
        s.apply(&Event::Activity {
            agent: "Developer".into(),
            ts_ms: 1,
            kind: Default::default(),
            detail: None,
            tool: None,
        });
        let after = build(&s);
        assert_ne!(before.tabs, after.tabs, "the chip changed");
        assert_eq!(before.rows, after.rows, "the rows did not");
        let (dom, panel) = (FakeDom::with_containers(), CodePanel::default());
        panel.draw(&dom, &1, &before);
        assert_eq!(live_typing(&dom), 1, "first draw animates");
        panel.draw(&dom, &1, &after);
        assert_eq!(live_typing(&dom), 0, "unchanged rows do not replay typing");
    }

    #[test]
    fn a_tick_redraw_does_not_replay_typing_and_only_new_rows_animate() {
        let mut s = Snapshot::default();
        s.apply(&edit("1", "a.rs", None, "", "one"));
        let (dom, panel) = (FakeDom::with_containers(), CodePanel::default());
        panel.draw(&dom, &1, &build(&s));
        assert_eq!(typing_rows(&dom), 1, "first draw animates");
        let nodes = dom.nodes.borrow().len();
        s.apply(&Event::Tick { now_ms: 1_000 });
        panel.draw(&dom, &1, &build(&s));
        assert_eq!(
            dom.nodes.borrow().len(),
            nodes,
            "unchanged view is not redrawn"
        );
        s.apply(&edit("2", "a.rs", None, "one", "one\ntwo"));
        panel.draw(&dom, &1, &build(&s));
        // Only the new line animates; "one" is context now.
        assert_eq!(typing_rows(&dom), 2);
    }
}
