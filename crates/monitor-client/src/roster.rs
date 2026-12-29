//! The agent roster: one row per agent with its state as real text.

use crate::Dom;
use monitor_core::announce::{editing, editing_source, label, Announcer, Entry};
use monitor_core::persona::persona_for;
use monitor_core::{Activity, ActivityKind, AgentActivity, AgentStatus, Snapshot};

pub const LIST_ID: &str = "roster";
/// The polite live region. The list above is the per-agent label (name, state
/// and role line as text); this region carries only changes.
pub const LIVE_ID: &str = "announcer";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub state: &'static str,
    /// Role line: what an awake agent is doing. Asleep and done agents have none.
    pub detail: Option<String>,
    /// What an awake agent is doing.
    pub kind: Option<ActivityKind>,
    /// The activity in words, as [`label`] gives it.
    pub activity: Option<String>,
    /// The file being edited, for the announcement; the list does not show it.
    pub file: Option<String>,
    /// Words for an edit that came from a hook rather than the transcript.
    pub source: Option<&'static str>,
}

fn state_text(status: Option<AgentStatus>, activity: Activity) -> &'static str {
    match (status, activity) {
        (Some(AgentStatus::Done), _) => "done",
        (_, Activity::Working) => "working",
        (_, Activity::Reviewing) => "reviewing",
        (_, Activity::Asleep) => "asleep",
    }
}

/// The tool in use if known, else the persona's fixed line.
fn role_line(name: &str, tool: Option<&str>) -> String {
    tool.map_or_else(|| persona_for(name).role.into(), |t| format!("using {t}"))
}

/// What an agent is doing and that in words; `held` is its activity entry.
fn doing(
    held: Option<&AgentActivity>,
    file: Option<&str>,
) -> (Option<ActivityKind>, Option<String>) {
    let kind = held.and_then(AgentActivity::kind);
    let words = held.zip(kind).and_then(|(h, k)| label(k, h.detail(), file));
    (kind, words)
}

/// Agents with a record come first, then agents known only from transcript
/// activity, which is all a transcript line gives.
pub fn rows(snap: &Snapshot) -> Vec<Row> {
    let known = snap.agents.iter().map(|a| {
        let entry = snap.activity.iter().find(|x| x.name == a.name);
        let activity = entry.map_or(Activity::Asleep, |x| x.state);
        let state = state_text(Some(a.status), activity);
        let awake = matches!(state, "working" | "reviewing");
        let held = entry.and_then(|x| x.last_tool.as_deref());
        let detail = awake.then(|| role_line(&a.name, a.last_tool.as_deref().or(held)));
        let file = editing(snap, &a.name).map(String::from);
        let (kind, activity) = doing(entry.filter(|_| awake), file.as_deref());
        Row {
            name: a.name.clone(),
            state,
            detail,
            kind,
            activity,
            file,
            source: editing_source(snap, &a.name),
        }
    });
    let seen = snap
        .activity
        .iter()
        .filter(|x| !snap.agents.iter().any(|a| a.name == x.name))
        .map(|x| {
            let file = editing(snap, &x.name).map(String::from);
            let (kind, activity) = doing(Some(x), file.as_deref());
            Row {
                name: x.name.clone(),
                state: state_text(None, x.state),
                detail: (x.state != Activity::Asleep)
                    .then(|| role_line(&x.name, x.last_tool.as_deref())),
                kind,
                activity,
                file,
                source: editing_source(snap, &x.name),
            }
        });
    known.chain(seen).collect()
}

/// Announces changes of activity, as [`Announcer`] chooses them, in `region`,
/// one child per line. The region is left untouched when there is nothing to
/// say. Only the kind and the edited file go to the announcer, never the detail.
pub fn announce<D: Dom>(
    dom: &D,
    region: &D::Node,
    announcer: &mut Announcer,
    rows: &[Row],
    now_ms: u64,
) {
    let entries: Vec<Entry> = rows
        .iter()
        .map(|r| Entry {
            name: r.name.clone(),
            kind: r.kind,
            file: r.file.clone(),
            source: r.source,
        })
        .collect();
    let lines = announcer.observe(&entries, now_ms);
    if lines.is_empty() {
        return;
    }
    dom.clear(region);
    for l in &lines {
        text_child(dom, region, "p", l);
    }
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
        if let Some(words) = &r.activity {
            text_child(dom, &li, "span", words);
        }
        dom.append(list, li);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDom;
    use monitor_core::announce::{GAP_MS, SETTLE_MS};
    use monitor_core::ingest::detail::Detail;
    use monitor_core::ingest::extract::MAIN_AGENT;
    use monitor_core::{Activity, ActivityKind, AgentActivity, AgentState, AgentStatus, Event};
    use proptest::prelude::*;

    fn agent(name: &str, status: AgentStatus, tool: Option<&str>) -> AgentState {
        AgentState {
            id: name.into(),
            name: name.into(),
            parent: None,
            status,
            last_tool: tool.map(Into::into),
            kind: Default::default(),
            detail: None,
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
                last_tool: None,
                kind_state: None,
            })
            .collect();
        s
    }

    #[test]
    fn an_awake_agent_seen_only_from_its_transcript_shows_its_tool_and_a_sleeper_none() {
        let mut s = snap_with(
            vec![],
            vec![("dev", Activity::Working), ("rev", Activity::Asleep)],
        );
        s.activity[0].last_tool = Some("Edit".into());
        s.activity[1].last_tool = Some("Read".into());
        let r = rows(&s);
        assert_eq!(r[0].detail.as_deref(), Some("using Edit"));
        assert_eq!(r[1].detail, None);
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
        assert_eq!(r[1].detail.as_deref(), Some("on the job"));
        assert!(r[2..].iter().all(|x| x.detail.is_none()));
    }

    #[test]
    fn an_awake_agent_with_no_tool_shows_its_persona_role_line_and_a_sleeper_none() {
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
        let lines: Vec<_> = r.iter().map(|x| x.detail.as_deref()).collect();
        assert_eq!(
            lines,
            [
                Some("on the job"),
                Some("writing code"),
                Some("reading the diff"),
                None,
            ]
        );
    }

    #[test]
    fn an_agent_with_a_record_and_no_tool_shows_its_persona_role_line() {
        let s = snap_with(
            vec![agent("security-reviewer", AgentStatus::Active, None)],
            vec![("security-reviewer", Activity::Reviewing)],
        );
        assert_eq!(rows(&s)[0].detail.as_deref(), Some("checking trust edges"));
    }

    #[test]
    fn an_agent_with_a_record_and_no_tool_shows_the_tool_its_activity_holds() {
        let mut s = snap_with(
            vec![agent("dev", AgentStatus::Active, None)],
            vec![("dev", Activity::Working)],
        );
        s.activity[0].last_tool = Some("Bash".into());
        assert_eq!(rows(&s)[0].detail.as_deref(), Some("using Bash"));
    }

    fn row(name: &str, kind: ActivityKind) -> Row {
        Row {
            name: name.into(),
            state: "working",
            detail: None,
            kind: Some(kind),
            activity: None,
            file: None,
            source: None,
        }
    }

    #[test]
    fn a_hook_edit_is_announced_as_a_hook_edit() {
        use monitor_core::{Edit, EditSource};
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1_000 });
        s.apply(&Event::Activity {
            agent: "dev".into(),
            ts_ms: 1_000,
            kind: Default::default(),
            detail: None,
            tool: None,
        });
        let dom = FakeDom::with_containers();
        let region = dom.by_id(LIVE_ID).unwrap();
        let mut a = Announcer::default();
        announce(&dom, &region, &mut a, &rows(&s), 0);
        s.apply(&Event::Edit(Edit {
            source: EditSource::Hook,
            id: "h1".into(),
            path: "src/a.rs".into(),
            agent: Some("dev".into()),
            old: Default::default(),
            new: Default::default(),
            ts_ms: 1_000,
        }));
        announce(&dom, &region, &mut a, &rows(&s), 1);
        announce(&dom, &region, &mut a, &rows(&s), 1 + SETTLE_MS);
        let said = dom.child_texts(region);
        assert_eq!(said, ["dev started editing src/a.rs (hook edit)"]);
    }

    #[test]
    fn a_row_carries_the_file_its_working_agent_is_editing_and_it_is_announced_as_text() {
        use monitor_core::Edit;
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1_000 });
        for name in ["dev", "known"] {
            s.apply(&Event::Activity {
                agent: name.into(),
                ts_ms: 1_000,
                kind: Default::default(),
                detail: None,
                tool: None,
            });
        }
        s.apply(&Event::Agent(agent("known", AgentStatus::Active, None)));
        let dom = FakeDom::with_containers();
        let region = dom.by_id(LIVE_ID).unwrap();
        let mut a = Announcer::default();
        announce(&dom, &region, &mut a, &rows(&s), 0);
        for (id, name) in [("1", "dev"), ("2", "known")] {
            s.apply(&Event::Edit(Edit {
                source: monitor_core::EditSource::Transcript,
                id: id.into(),
                path: "/work/src/<b>.rs".into(),
                agent: Some(name.into()),
                old: Default::default(),
                new: Default::default(),
                ts_ms: 1_000,
            }));
        }
        let r = rows(&s);
        assert!(r
            .iter()
            .all(|x| x.file.as_deref() == Some("/work/src/<b>.rs")));
        announce(&dom, &region, &mut a, &r, 1);
        announce(&dom, &region, &mut a, &r, 1 + SETTLE_MS);
        let said = dom.child_texts(region);
        assert_eq!(
            said,
            [
                "known started editing src/<b>.rs",
                "dev started editing src/<b>.rs"
            ]
        );
        assert!(dom.tags().iter().all(|t| t != "b"));
    }

    #[test]
    fn the_live_region_changes_only_when_there_is_something_to_say_and_as_text() {
        let dom = FakeDom::with_containers();
        let region = dom.by_id(LIVE_ID).unwrap();
        let mut a = Announcer::default();
        let idle = [row("<b>dev</b>", ActivityKind::Idle)];
        let waiting = [row("<b>dev</b>", ActivityKind::Waiting)];
        announce(&dom, &region, &mut a, &idle, 0);
        assert!(dom.children_of(region).is_empty(), "baseline is silent");
        announce(&dom, &region, &mut a, &waiting, 1);
        let kids = dom.children_of(region);
        assert_eq!(kids.len(), 1);
        assert_eq!(dom.texts()[kids[0]], "<b>dev</b> is waiting for you");
        let before = dom.nodes.borrow().len();
        announce(&dom, &region, &mut a, &waiting, 10 * GAP_MS);
        assert_eq!(dom.nodes.borrow().len(), before, "same kind, no new nodes");
        assert_eq!(dom.children_of(region).len(), 1, "old line kept");
        assert!(dom.tags().iter().all(|t| t != "script" && t != "b"));
    }

    /// Feeds the events `(agent, kind, milliseconds since the last)`, each with a
    /// detail, and returns each line with the time it reached the live region.
    fn heard(events: &[(usize, ActivityKind, u64)]) -> Vec<(u64, String)> {
        let dom = FakeDom::with_containers();
        let region = dom.by_id(LIVE_ID).unwrap();
        let (mut s, mut a) = (Snapshot::default(), Announcer::default());
        let (mut now, mut got, mut nodes) = (1_000, Vec::new(), 0);
        s.apply(&Event::Tick { now_ms: now });
        announce(&dom, &region, &mut a, &rows(&s), now);
        for &(who, kind, step_ms) in events {
            now += step_ms;
            s.apply(&Event::Tick { now_ms: now });
            s.apply(&Event::Activity {
                agent: ["main", "developer"][who].into(),
                ts_ms: now,
                kind,
                detail: Detail::new("cargo test SECRETWORD src/read.rs"),
                tool: None,
            });
            announce(&dom, &region, &mut a, &rows(&s), now);
            if dom.nodes.borrow().len() != nodes {
                nodes = dom.nodes.borrow().len();
                got.extend(dom.child_texts(region).into_iter().map(|l| (now, l)));
            }
        }
        got
    }

    const KINDS: [ActivityKind; 9] = [
        ActivityKind::Idle,
        ActivityKind::Thinking,
        ActivityKind::Waiting,
        ActivityKind::Reading,
        ActivityKind::Searching,
        ActivityKind::Running,
        ActivityKind::Editing,
        ActivityKind::Delegating,
        ActivityKind::Error,
    ];

    /// Each line names one of the two agents and one of the four activities.
    fn assert_spoken_well(got: &[(u64, String)]) {
        let mut last = [None; 2];
        for (at, line) in got {
            let allowed = [
                "main started editing",
                "main started delegating",
                "main: tool failed",
                "main is waiting for you",
                "developer started editing",
                "developer started delegating",
                "developer: tool failed",
            ];
            assert!(allowed.contains(&line.as_str()), "{line}");
            let who = usize::from(line.starts_with("developer"));
            assert!(last[who].is_none_or(|t| at - t >= GAP_MS), "{got:?}");
            last[who] = Some(*at);
        }
    }

    #[test]
    fn a_rapid_event_stream_is_announced_sparingly_and_without_any_detail() {
        // Ten events a second for two minutes, each agent's kind moving on every 2 s.
        let events: Vec<_> = (0..1_200)
            .map(|i| (i % 2, KINDS[(i / 20 + i % 2) % 9], 100))
            .collect();
        let got = heard(&events);
        assert_spoken_well(&got);
        assert!(got.len() >= 8, "{got:?}");
    }

    proptest! {
        #[test]
        fn no_event_stream_speaks_a_detail_or_one_agent_twice_within_the_gap(
            events in prop::collection::vec(
                (0usize..2, prop::sample::select(KINDS.to_vec()), 0u64..2_500), 1..60)
        ) {
            assert_spoken_well(&heard(&events));
        }
    }

    /// The words of each row of the list drawn for `dev` showing `kind`.
    fn drawn(kind: ActivityKind, detail: &str) -> Vec<String> {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1_000 });
        s.apply(&Event::Activity {
            agent: "dev".into(),
            ts_ms: 1_000,
            kind,
            detail: Detail::new(detail),
            tool: None,
        });
        let dom = FakeDom::with_containers();
        render(&dom, &0, &rows(&s));
        dom.child_texts(dom.children_of(0)[0])
    }

    /// Name, state, role line and then the activity words, when there are any.
    fn labelled(words: &str) -> Vec<String> {
        ["dev", "working", &role_line("dev", None), words]
            .iter()
            .filter(|w| !w.is_empty())
            .map(|w| w.to_string())
            .collect()
    }

    #[test]
    fn an_idle_crab_is_labelled_with_its_name_and_state() {
        assert_eq!(drawn(ActivityKind::Idle, "x"), labelled(""));
    }

    #[test]
    fn a_thinking_crab_is_labelled_thinking() {
        assert_eq!(drawn(ActivityKind::Thinking, "x"), labelled("thinking"));
    }

    #[test]
    fn a_reading_crab_is_labelled_with_the_path_as_text() {
        let got = drawn(ActivityKind::Reading, "src/<b>.rs");
        assert_eq!(got, labelled("reading src/<b>.rs"));
    }

    #[test]
    fn a_searching_crab_is_labelled_with_the_pattern() {
        let got = drawn(ActivityKind::Searching, "parse_row");
        assert_eq!(got, labelled("searching for parse_row"));
    }

    #[test]
    fn a_running_crab_is_labelled_with_the_command() {
        let got = drawn(ActivityKind::Running, "cargo test");
        assert_eq!(got, labelled("running cargo test"));
    }

    #[test]
    fn an_editing_crab_is_labelled_editing() {
        assert_eq!(drawn(ActivityKind::Editing, "x"), labelled("editing"));
    }

    #[test]
    fn a_delegating_crab_is_labelled_delegating() {
        assert_eq!(drawn(ActivityKind::Delegating, "x"), labelled("delegating"));
    }

    #[test]
    fn a_crab_whose_tool_failed_is_labelled_so() {
        assert_eq!(drawn(ActivityKind::Error, "x"), labelled("tool failed"));
    }

    #[test]
    fn a_waiting_main_crab_is_labelled_waiting_for_you() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1_000 });
        s.apply(&Event::Activity {
            agent: MAIN_AGENT.into(),
            ts_ms: 1_000,
            kind: ActivityKind::Waiting,
            detail: None,
            tool: None,
        });
        assert_eq!(rows(&s)[0].activity.as_deref(), Some("waiting for you"));
    }

    #[test]
    fn a_sleeping_or_done_crab_has_no_activity_words() {
        let mut s = snap_with(
            vec![agent("fin", AgentStatus::Done, None)],
            vec![("fin", Activity::Working), ("nap", Activity::Asleep)],
        );
        s.activity[1].last_tool = Some("Read".into());
        assert!(rows(&s).iter().all(|r| r.activity.is_none()));
    }

    #[test]
    fn rendering_sets_text_and_replaces_the_old_rows() {
        let dom = FakeDom::with_containers();
        let list = 0;
        let rs = [Row {
            name: "dev".into(),
            state: "working",
            detail: Some("using Edit".into()),
            kind: None,
            activity: None,
            file: None,
            source: None,
        }];
        render(&dom, &list, &rs);
        render(&dom, &list, &rs);
        assert_eq!(dom.children_of(list).len(), 1);
        let li = dom.children_of(list)[0];
        let texts = dom.child_texts(li);
        assert_eq!(texts, ["dev", "working", "using Edit"]);
    }
}
