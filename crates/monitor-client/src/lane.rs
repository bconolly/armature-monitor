//! The task lane: slices in plan order, each task as name, id and state text.

use crate::Dom;
use monitor_core::lane::{LaneSlice, LaneState};

pub const LANE_ID: &str = "lane";

fn text_child<D: Dom>(dom: &D, parent: &D::Node, tag: &str, text: &str) {
    let n = dom.create(tag);
    dom.set_text(&n, text);
    dom.append(parent, n);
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
