//! Browser client: follows the `/ws` socket, keeps a `Snapshot` and draws the
//! agent roster and the recent edits as plain DOM. Everything that decides
//! what to show is plain Rust and tested natively; the browser glue is in
//! `web` (wasm32 only).

pub mod code;
pub mod editor;
pub mod gate;
pub mod gpu;
pub mod lane;
pub mod net;
pub mod roster;

#[cfg(target_arch = "wasm32")]
mod web;

use monitor_core::Snapshot;

/// The only DOM operations the client uses. There is deliberately no way to
/// set markup: every string reaches the page as text.
pub trait Dom {
    type Node;
    fn by_id(&self, id: &str) -> Option<Self::Node>;
    fn create(&self, tag: &str) -> Self::Node;
    fn set_text(&self, node: &Self::Node, text: &str);
    /// Names are compile-time constants, so session data can never reach an
    /// attribute name; values come from constants in this crate (roles,
    /// classes), never from session data.
    fn set_attr(&self, node: &Self::Node, name: &'static str, value: &str);
    fn append(&self, parent: &Self::Node, child: Self::Node);
    fn clear(&self, node: &Self::Node);
}

/// Redraw every panel from the snapshot. A missing container is skipped.
pub fn render<D: Dom>(dom: &D, snap: &Snapshot, code: &code::CodePanel) {
    if let Some(list) = dom.by_id(roster::LIST_ID) {
        roster::render(dom, &list, &roster::rows(snap));
    }
    if let Some(panel) = dom.by_id(code::PANEL_ID) {
        code.draw_snapshot(dom, &panel, snap);
    }
    if let Some(container) = dom.by_id(lane::LANE_ID) {
        if lane::no_plan(snap) {
            lane::render_no_plan(dom, &container);
        } else {
            lane::render(dom, &container, &snap.lane);
        }
    }
}

#[cfg(test)]
pub(crate) mod fake;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDom;
    use monitor_core::{AgentState, AgentStatus, Edit, Event};

    const PLANTED: &str = "<script>alert(1)</script><img src=x onerror=alert(2)>";

    #[test]
    fn planted_markup_reaches_the_dom_only_as_text() {
        let mut snap = Snapshot::default();
        snap.apply(&Event::Agent(AgentState {
            id: "a".into(),
            name: PLANTED.into(),
            parent: None,
            status: AgentStatus::Active,
            last_tool: Some(PLANTED.into()),
            kind: Default::default(),
            detail: None,
        }));
        snap.apply(&Event::Edit(Edit {
            source: monitor_core::EditSource::Transcript,
            id: "e".into(),
            path: PLANTED.into(),
            agent: Some(PLANTED.into()),
            old: Default::default(),
            new: format!("</pre>{PLANTED}").into(),
            ts_ms: 0,
        }));
        let dom = FakeDom::with_containers();
        render(&dom, &snap, &code::CodePanel::default());
        let tags = dom.tags();
        assert!(
            tags.iter()
                .all(|t| !["script", "img"].contains(&t.as_str())),
            "{tags:?}"
        );
        let texts = dom.texts();
        assert!(texts.iter().any(|t| t == PLANTED), "name kept verbatim");
        // Highlighting splits a line into spans; they must rebuild it exactly.
        let pane = dom.children_of(1)[1];
        let line = dom.children_of(pane)[0];
        let parts: String = dom
            .children_of(line)
            .iter()
            .skip(2)
            .map(|c| texts[*c].clone())
            .collect();
        assert_eq!(parts, format!("</pre>{PLANTED}"));
    }

    #[test]
    fn a_snapshot_with_no_plan_fills_the_lane_with_the_empty_state_and_a_plan_replaces_it() {
        let mut snap = Snapshot::default();
        let dom = FakeDom::with_containers();
        render(&dom, &snap, &code::CodePanel::default());
        let kids = dom.children_of(2);
        assert_eq!(kids.len(), 1);
        assert_eq!(dom.texts()[kids[0]], lane::NO_PLAN_LANE);
        snap.gate = monitor_core::gate::GateState::ReviewAndApprove;
        render(&dom, &snap, &code::CodePanel::default());
        assert!(dom.children_of(2).is_empty());
    }

    #[test]
    fn missing_containers_are_skipped() {
        struct Empty;
        impl Dom for Empty {
            type Node = ();
            fn by_id(&self, _: &str) -> Option<()> {
                None
            }
            fn create(&self, _: &str) {
                panic!("nothing to draw into")
            }
            fn set_text(&self, _: &(), _: &str) {}
            fn set_attr(&self, _: &(), _: &'static str, _: &str) {}
            fn append(&self, _: &(), _: ()) {}
            fn clear(&self, _: &()) {}
        }
        render(&Empty, &Snapshot::default(), &code::CodePanel::default());
    }

    #[test]
    fn no_source_file_can_set_markup() {
        // Built from parts so this file does not match itself.
        let banned = [
            concat!("inner", "_html"),
            concat!("outer", "_html"),
            concat!("insert_adjacent", "_html"),
        ];
        let mut pending = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for b in banned {
                    assert!(!text.contains(b), "{} uses {b}", path.display());
                }
            }
        }
    }
}
