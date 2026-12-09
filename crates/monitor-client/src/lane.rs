//! The task lane: slices in plan order, each task as name, id and state text.

use crate::Dom;
use monitor_core::lane::{LaneSlice, LaneState};

pub const LANE_ID: &str = "lane";

fn text_child<D: Dom>(dom: &D, parent: &D::Node, tag: &str, text: &str) {
    let n = dom.create(tag);
    dom.set_text(&n, text);
    dom.append(parent, n);
}

/// Said in the banner when the project has no plan: what is off, and what still works.
pub const NO_PLAN_BANNER: &str = "No plan found in docs/plan/, so plan approval and the plan editor are off. Agents and edits still update.";
/// Said in place of the task list: how to get a plan.
pub const NO_PLAN_LANE: &str = "No tasks yet. Ask Claude to write docs/plan/plan.md, for example by running the plan skills. The task lane, the approval gate and the plan editor appear here by themselves once it exists.";

/// There is no plan to show. The server reports no plan as a hidden gate (T22), but it also
/// hides the gate for a plan it cannot approve (a read error) while the lane still has the
/// slices. Only a hidden gate with an empty lane is the empty state, so a real task list is
/// never wiped and the owner is not told to write a plan over one.
pub fn no_plan(snap: &monitor_core::Snapshot) -> bool {
    snap.gate == monitor_core::gate::GateState::Hidden && snap.lane.is_empty()
}

/// The banner text: the link notice first when there is one, then the no-plan notice.
pub fn banner(link: Option<&str>, no_plan: bool) -> Option<String> {
    match (link, no_plan) {
        (None, false) => None,
        (Some(l), false) => Some(l.to_string()),
        (None, true) => Some(NO_PLAN_BANNER.to_string()),
        (Some(l), true) => Some(format!("{l} {NO_PLAN_BANNER}")),
    }
}

/// The empty state, as text, so it is the only child of the container.
pub fn render_no_plan<D: Dom>(dom: &D, container: &D::Node) {
    dom.clear(container);
    text_child(dom, container, "p", NO_PLAN_LANE);
}

/// The class whose `::before` draws the state's symbol; the state text stays beside it.
fn state_class(s: LaneState) -> &'static str {
    match s {
        LaneState::NotStarted => "state st-todo",
        LaneState::Building => "state st-build",
        LaneState::InReview(_) => "state st-review",
        LaneState::Done => "state st-done",
    }
}

/// Every string reaches the page as text. Name comes first and id second, and
/// the state is always spelled out, never shown by colour alone.
pub fn render<D: Dom>(dom: &D, container: &D::Node, lane: &[LaneSlice]) {
    dom.clear(container);
    for slice in lane {
        let section = dom.create("section");
        text_child(dom, &section, "h3", &slice.name);
        let list = dom.create("ul");
        for t in &slice.tasks {
            let li = dom.create("li");
            text_child(dom, &li, "strong", &t.name);
            text_child(dom, &li, "code", &t.id);
            let state = dom.create("span");
            dom.set_attr(&state, "class", state_class(t.state));
            dom.set_text(&state, &t.state_text);
            dom.append(&li, state);
            dom.append(&list, li);
        }
        dom.append(&section, list);
        dom.append(container, section);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDom;
    use monitor_core::lane::{build_lane, LaneState, LaneTask};
    use monitor_core::parse_progress;
    use monitor_core::plan::parse_plan;

    fn task(name: &str, id: &str, state: LaneState) -> LaneTask {
        LaneTask {
            name: name.into(),
            id: id.into(),
            state,
            state_text: state.text(),
        }
    }

    fn lane() -> Vec<LaneSlice> {
        vec![
            LaneSlice {
                name: "S1 One".into(),
                tasks: vec![task("Alpha", "T1", LaneState::Done)],
            },
            LaneSlice {
                name: "S2 Two".into(),
                tasks: vec![
                    task("Beta", "T2", LaneState::InReview(2)),
                    task("<b>x</b>", "T3", LaneState::NotStarted),
                ],
            },
        ]
    }

    fn texts_of(dom: &FakeDom, node: usize) -> Vec<String> {
        let t = dom.texts();
        dom.children_of(node)
            .iter()
            .map(|c| t[*c].clone())
            .collect()
    }

    #[test]
    fn no_plan_draws_one_explanation_and_no_list() {
        let dom = FakeDom::with_containers();
        render(&dom, &2, &lane());
        render_no_plan(&dom, &2);
        let kids = dom.children_of(2);
        assert_eq!(kids.len(), 1);
        assert_eq!(dom.tags()[kids[0]], "p");
        assert_eq!(dom.texts()[kids[0]], NO_PLAN_LANE);
        assert!(NO_PLAN_LANE.contains("docs/plan/plan.md"));
        render(&dom, &2, &lane());
        assert_eq!(dom.children_of(2).len(), 2, "a plan brings the lane back");
    }

    #[test]
    fn a_snapshot_with_the_gate_hidden_has_no_plan() {
        let mut snap = monitor_core::Snapshot::default();
        assert!(no_plan(&snap));
        snap.gate = monitor_core::gate::GateState::ReviewAndApprove;
        assert!(!no_plan(&snap));
    }

    #[test]
    fn a_hidden_gate_with_a_real_lane_is_not_no_plan() {
        // The server reports Hidden for every plan read error while the lane still has slices.
        let snap = monitor_core::Snapshot {
            lane: lane(),
            ..Default::default()
        };
        assert_eq!(snap.gate, monitor_core::gate::GateState::Hidden);
        assert!(!no_plan(&snap));
    }

    #[test]
    fn the_banner_joins_the_link_notice_and_the_no_plan_notice() {
        assert_eq!(banner(None, false), None);
        assert_eq!(banner(None, true).as_deref(), Some(NO_PLAN_BANNER));
        assert_eq!(banner(Some("down"), false).as_deref(), Some("down"));
        assert_eq!(
            banner(Some("down"), true).unwrap(),
            format!("down {NO_PLAN_BANNER}")
        );
    }

    proptest::proptest! {
        #[test]
        fn the_banner_always_keeps_the_link_notice_and_names_no_plan_only_when_asked(
            link in proptest::option::of("[a-zA-Z0-9 .,]{1,40}"),
            none in proptest::bool::ANY,
        ) {
            let b = banner(link.as_deref(), none);
            proptest::prop_assert_eq!(b.is_some(), link.is_some() || none);
            if let Some(b) = &b {
                proptest::prop_assert_eq!(b.contains(NO_PLAN_BANNER), none);
                if let Some(l) = &link {
                    proptest::prop_assert!(b.starts_with(l.as_str()));
                }
            }
        }
    }

    #[test]
    fn slices_render_in_order_with_name_first_id_second_and_state_text() {
        let dom = FakeDom::with_containers();
        render(&dom, &2, &lane());
        let sections = dom.children_of(2);
        assert_eq!(sections.len(), 2);
        assert_eq!(texts_of(&dom, sections[0])[0], "S1 One");
        let list = dom.children_of(sections[1])[1];
        let rows: Vec<_> = dom
            .children_of(list)
            .into_iter()
            .map(|li| texts_of(&dom, li))
            .collect();
        assert_eq!(rows[0], ["Beta", "T2", "in review, turn 2"]);
        assert_eq!(rows[1], ["<b>x</b>", "T3", "not started"]);
    }

    #[test]
    fn each_state_carries_its_own_class_for_the_symbol() {
        let dom = FakeDom::with_containers();
        render(&dom, &2, &lane());
        let s2 = dom.children_of(2)[1];
        let list = dom.children_of(s2)[1];
        let classes: Vec<_> = dom
            .children_of(list)
            .into_iter()
            .map(|li| dom.attr_of(dom.children_of(li)[2], "class").unwrap())
            .collect();
        assert_eq!(classes, ["state st-review", "state st-todo"]);
        let s1 = dom.children_of(2)[0];
        let li = dom.children_of(dom.children_of(s1)[1])[0];
        assert_eq!(
            dom.attr_of(dom.children_of(li)[2], "class").as_deref(),
            Some("state st-done")
        );
    }

    #[test]
    fn an_owner_quote_in_progress_md_reaches_the_page_as_a_claim() {
        let plan = parse_plan("| Task id | Slice | Name |\n|-|-|-|\n| T1 | S1 | Alpha |\n");
        let rows = parse_progress("| T1 | done | 1 | owner accepted, msg: \"yes\" |");
        let dom = FakeDom::with_containers();
        render(&dom, &2, &build_lane(&plan, &rows));
        let list = dom.children_of(dom.children_of(2)[0])[1];
        let row = texts_of(&dom, dom.children_of(list)[0]);
        assert_eq!(row, ["Alpha", "T1", "done, owner acceptance claimed"]);
    }

    #[test]
    fn a_redraw_replaces_the_old_lane_and_markup_stays_text() {
        let dom = FakeDom::with_containers();
        render(&dom, &2, &lane());
        render(&dom, &2, &lane()[..1]);
        assert_eq!(dom.children_of(2).len(), 1);
        assert!(dom.tags().iter().all(|t| t != "b"));
        render(&dom, &2, &[]);
        assert!(dom.children_of(2).is_empty());
    }
}
