//! The agent roster: one row per agent with its state as real text.

use crate::Dom;
use monitor_core::{Activity, AgentStatus, Snapshot};

pub const LIST_ID: &str = "roster";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub state: &'static str,
    /// What an awake agent is doing; asleep and done agents have none.
    pub detail: Option<String>,
}

fn state_text(status: Option<AgentStatus>, activity: Activity) -> &'static str {
    match (status, activity) {
        (Some(AgentStatus::Done), _) => "done",
        (_, Activity::Working) => "working",
        (_, Activity::Reviewing) => "reviewing",
        (_, Activity::Asleep) => "asleep",
    }
}

/// Agents with a record come first, then agents known only from transcript
/// activity, which is all a transcript line gives.
pub fn rows(snap: &Snapshot) -> Vec<Row> {
    let known = snap.agents.iter().map(|a| {
        let activity = snap
            .activity
            .iter()
            .find(|x| x.name == a.name)
            .map_or(Activity::Asleep, |x| x.state);
        let state = state_text(Some(a.status), activity);
        let awake = matches!(state, "working" | "reviewing");
        let detail = a
            .last_tool
            .as_ref()
            .filter(|_| awake)
            .map(|t| format!("using {t}"));
        Row {
            name: a.name.clone(),
            state,
            detail,
        }
    });
    let seen = snap
        .activity
        .iter()
        .filter(|x| !snap.agents.iter().any(|a| a.name == x.name))
        .map(|x| Row {
            name: x.name.clone(),
            state: state_text(None, x.state),
            detail: None,
        });
    known.chain(seen).collect()
}

fn text_child<D: Dom>(dom: &D, parent: &D::Node, tag: &str, text: &str) {
    let n = dom.create(tag);
    dom.set_text(&n, text);
    dom.append(parent, n);
}

pub fn render<D: Dom>(dom: &D, list: &D::Node, rows: &[Row]) {
    dom.clear(list);
    for r in rows {
        let li = dom.create("li");
        text_child(dom, &li, "strong", &r.name);
        text_child(dom, &li, "span", r.state);
        if let Some(d) = &r.detail {
            text_child(dom, &li, "em", d);
        }
        dom.append(list, li);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDom;
    use monitor_core::{Activity, AgentActivity, AgentState, AgentStatus, Event};

    fn agent(name: &str, status: AgentStatus, tool: Option<&str>) -> AgentState {
        AgentState {
            id: name.into(),
            name: name.into(),
            parent: None,
            status,
            last_tool: tool.map(Into::into),
        }
    }

    fn snap_with(agents: Vec<AgentState>, activity: Vec<(&str, Activity)>) -> Snapshot {
        let mut s = Snapshot::default();
        for a in agents {
            s.apply(&Event::Agent(a));
        }
        s.activity = activity
            .into_iter()
            .map(|(n, state)| AgentActivity {
                name: n.into(),
                state,
                last_ms: None,
            })
            .collect();
        s
    }

    #[test]
    fn states_come_from_activity_and_done_wins() {
        let s = snap_with(
            vec![
                agent("dev", AgentStatus::Active, Some("Edit")),
                agent("rev", AgentStatus::Active, None),
                agent("old", AgentStatus::Idle, Some("Read")),
                agent("fin", AgentStatus::Done, Some("Edit")),
                agent("new", AgentStatus::Active, Some("Edit")),
            ],
            vec![
                ("dev", Activity::Working),
                ("rev", Activity::Reviewing),
                ("old", Activity::Asleep),
                ("fin", Activity::Working),
            ],
        );
        let r = rows(&s);
        let got: Vec<_> = r.iter().map(|x| (x.name.as_str(), x.state)).collect();
        assert_eq!(
            got,
            [
                ("dev", "working"),
                ("rev", "reviewing"),
                ("old", "asleep"),
                ("fin", "done"),
                ("new", "asleep"),
            ]
        );
        assert_eq!(r[0].detail.as_deref(), Some("using Edit"));
        assert_eq!(r[1].detail, None);
        assert!(r[2..].iter().all(|x| x.detail.is_none()));
    }

    #[test]
    fn an_agent_seen_only_in_activity_still_gets_a_row_without_a_role_line() {
        // The server learns agents from transcript lines, which carry activity
        // and no agent record, so the roster must not depend on the latter.
        let s = snap_with(
            vec![agent("dev", AgentStatus::Active, None)],
            vec![
                ("dev", Activity::Working),
                ("developer", Activity::Working),
                ("code-reviewer", Activity::Reviewing),
                ("tester", Activity::Asleep),
            ],
        );
        let r = rows(&s);
        let got: Vec<_> = r.iter().map(|x| (x.name.as_str(), x.state)).collect();
        assert_eq!(
            got,
            [
                ("dev", "working"),
                ("developer", "working"),
                ("code-reviewer", "reviewing"),
                ("tester", "asleep"),
            ]
        );
        assert!(r.iter().all(|x| x.detail.is_none()));
    }

    #[test]
    fn rendering_sets_text_and_replaces_the_old_rows() {
        let dom = FakeDom::with_containers();
        let list = 0;
        let rs = [Row {
            name: "dev".into(),
            state: "working",
            detail: Some("using Edit".into()),
        }];
        render(&dom, &list, &rs);
        render(&dom, &list, &rs);
        assert_eq!(dom.children_of(list).len(), 1);
        let li = dom.children_of(list)[0];
        let texts: Vec<_> = dom
            .children_of(li)
            .iter()
            .map(|c| dom.texts()[*c].clone())
            .collect();
        assert_eq!(texts, ["dev", "working", "using Edit"]);
    }
}
