use serde::{Deserialize, Serialize};

/// Maximum number of edits retained in a snapshot.
pub const MAX_EDITS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    Active,
    Idle,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentState {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub status: AgentStatus,
    pub last_tool: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Building,
    Built,
    Reviewed,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRow {
    pub id: String,
    pub state: TaskState,
    pub turn: u8,
    pub owner_accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub id: String,
    pub path: String,
    pub agent: Option<String>,
    pub old: String,
    pub new: String,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "lowercase")]
pub enum Event {
    Agent(AgentState),
    Tasks(Vec<TaskRow>),
    #[serde(rename = "plan")]
    PlanPresent(bool),
    Edit(Edit),
    Gate {
        approved: bool,
    },
}

/// Live view state. Edit de-dup only sees the retained window of
/// [`MAX_EDITS`] edits, so a repeat of an already evicted edit is re-added.
/// Merge ordering across sources is tested in the hook-ingest task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub agents: Vec<AgentState>,
    pub tasks: Vec<TaskRow>,
    pub plan_present: bool,
    pub recent_edits: Vec<Edit>,
    pub gate_approved: bool,
}

impl Snapshot {
    /// Apply an event. Idempotent: agents upsert by id, edits de-dup by
    /// `Edit.id` within the retained window (the last [`MAX_EDITS`] edits), and
    /// edits are capped at [`MAX_EDITS`] (oldest dropped).
    pub fn apply(&mut self, e: &Event) {
        match e {
            Event::Agent(a) => match self.agents.iter_mut().find(|x| x.id == a.id) {
                Some(existing) => *existing = a.clone(),
                None => self.agents.push(a.clone()),
            },
            Event::Tasks(t) => self.tasks = t.clone(),
            Event::PlanPresent(p) => self.plan_present = *p,
            Event::Edit(ed) => {
                if !self.recent_edits.iter().any(|x| x.id == ed.id) {
                    self.recent_edits.push(ed.clone());
                    if self.recent_edits.len() > MAX_EDITS {
                        let excess = self.recent_edits.len() - MAX_EDITS;
                        self.recent_edits.drain(..excess);
                    }
                }
            }
            Event::Gate { approved } => self.gate_approved = *approved,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, status: AgentStatus) -> AgentState {
        AgentState {
            id: id.into(),
            name: format!("name-{id}"),
            parent: None,
            status,
            last_tool: None,
        }
    }

    fn edit(id: &str) -> Edit {
        Edit {
            id: id.into(),
            path: "a.rs".into(),
            agent: None,
            old: "o".into(),
            new: "n".into(),
            ts_ms: 1,
        }
    }

    #[test]
    fn apply_upserts_agent_by_id() {
        let mut s = Snapshot::default();
        s.apply(&Event::Agent(agent("a", AgentStatus::Active)));
        s.apply(&Event::Agent(agent("b", AgentStatus::Idle)));
        s.apply(&Event::Agent(agent("a", AgentStatus::Done)));
        assert_eq!(s.agents.len(), 2);
        assert_eq!(s.agents[0].status, AgentStatus::Done);
    }

    #[test]
    fn apply_dedupes_edit_by_id() {
        let mut s = Snapshot::default();
        s.apply(&Event::Edit(edit("e1")));
        s.apply(&Event::Edit(edit("e1")));
        assert_eq!(s.recent_edits.len(), 1);
    }

    #[test]
    fn apply_caps_edits_at_50() {
        let mut s = Snapshot::default();
        for i in 0..60 {
            s.apply(&Event::Edit(edit(&format!("e{i}"))));
        }
        assert_eq!(s.recent_edits.len(), 50);
        assert_eq!(s.recent_edits[0].id, "e10");
        assert_eq!(s.recent_edits[49].id, "e59");
    }

    #[test]
    fn apply_sets_tasks_plan_and_gate() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tasks(vec![TaskRow {
            id: "1".into(),
            state: TaskState::Built,
            turn: 2,
            owner_accepted: true,
        }]));
        s.apply(&Event::PlanPresent(true));
        s.apply(&Event::Gate { approved: true });
        assert_eq!(s.tasks.len(), 1);
        assert!(s.plan_present && s.gate_approved);
    }

    #[test]
    fn event_json_roundtrip() {
        let e = Event::Gate { approved: true };
        let j = serde_json::to_string(&e).unwrap();
        assert_eq!(j, r#"{"kind":"gate","data":{"approved":true}}"#);
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);

        let e = Event::Agent(agent("a", AgentStatus::Active));
        let j = serde_json::to_string(&e).unwrap();
        assert!(j.contains(r#""kind":"agent""#));
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);

        let e = Event::PlanPresent(true);
        let j = serde_json::to_string(&e).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);
    }

    #[test]
    fn wire_kind_of_every_variant() {
        let cases = [
            (Event::Agent(agent("a", AgentStatus::Idle)), "agent"),
            (Event::Edit(edit("e")), "edit"),
            (Event::Tasks(vec![]), "tasks"),
            (Event::PlanPresent(false), "plan"),
            (Event::Gate { approved: false }, "gate"),
        ];
        for (ev, kind) in cases {
            let j = serde_json::to_value(&ev).unwrap();
            assert_eq!(j["kind"], kind);
            assert_eq!(serde_json::from_value::<Event>(j).unwrap(), ev);
        }
    }

    #[test]
    fn cap_reached_and_oldest_dropped_with_many_distinct_edits() {
        let mut s = Snapshot::default();
        for i in 0..(MAX_EDITS * 3) {
            s.apply(&Event::Edit(edit(&format!("d{i}"))));
        }
        assert_eq!(s.recent_edits.len(), MAX_EDITS);
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        // Small id pools force collisions so upsert and de-dup paths run.
        fn id() -> impl Strategy<Value = String> {
            (0u8..8).prop_map(|n| format!("i{n}"))
        }

        fn arb_agent() -> impl Strategy<Value = AgentState> {
            (
                id(),
                "[a-z]{0,6}",
                proptest::option::of(id()),
                prop_oneof![
                    Just(AgentStatus::Active),
                    Just(AgentStatus::Idle),
                    Just(AgentStatus::Done)
                ],
                proptest::option::of("[a-z]{0,6}"),
            )
                .prop_map(|(id, name, parent, status, last_tool)| AgentState {
                    id,
                    name,
                    parent,
                    status,
                    last_tool,
                })
        }

        fn arb_task() -> impl Strategy<Value = TaskRow> {
            (
                id(),
                prop_oneof![
                    Just(TaskState::Building),
                    Just(TaskState::Built),
                    Just(TaskState::Reviewed),
                    Just(TaskState::Done)
                ],
                any::<u8>(),
                any::<bool>(),
            )
                .prop_map(|(id, state, turn, owner_accepted)| TaskRow {
                    id,
                    state,
                    turn,
                    owner_accepted,
                })
        }

        fn arb_edit() -> impl Strategy<Value = Edit> {
            // Wide id pool so sequences exceed the cap as well as collide.
            (
                0u16..400,
                "\\PC{0,8}",
                proptest::option::of(id()),
                "\\PC{0,8}",
                "\\PC{0,8}",
                any::<u64>(),
            )
                .prop_map(|(n, path, agent, old, new, ts_ms)| Edit {
                    id: format!("e{n}"),
                    path,
                    agent,
                    old,
                    new,
                    ts_ms,
                })
        }

        // Edits are weighted so sequences reach the cap, not just collide.
        fn arb_event() -> impl Strategy<Value = Event> {
            prop_oneof![
                4 => arb_edit().prop_map(Event::Edit),
                1 => arb_any_event(),
            ]
        }

        fn arb_any_event() -> impl Strategy<Value = Event> {
            prop_oneof![
                arb_agent().prop_map(Event::Agent),
                proptest::collection::vec(arb_task(), 0..4).prop_map(Event::Tasks),
                any::<bool>().prop_map(Event::PlanPresent),
                arb_edit().prop_map(Event::Edit),
                any::<bool>().prop_map(|approved| Event::Gate { approved }),
            ]
        }

        fn arb_snapshot() -> impl Strategy<Value = Snapshot> {
            proptest::collection::vec(arb_event(), 0..300).prop_map(|evs| {
                let mut s = Snapshot::default();
                for e in &evs {
                    s.apply(e);
                }
                s
            })
        }

        proptest! {
            #[test]
            fn apply_is_idempotent(base in arb_snapshot(), e in arb_event()) {
                let mut once = base.clone();
                once.apply(&e);
                let mut twice = once.clone();
                twice.apply(&e);
                prop_assert_eq!(once, twice);
            }

            #[test]
            fn recent_edits_never_exceed_cap(evs in proptest::collection::vec(arb_event(), 0..400)) {
                let mut s = Snapshot::default();
                for e in &evs {
                    s.apply(e);
                    prop_assert!(s.recent_edits.len() <= MAX_EDITS);
                }
            }

            #[test]
            fn event_json_roundtrips_with_adjacent_tagging(e in arb_event()) {
                let j = serde_json::to_value(&e).unwrap();
                let obj = j.as_object().unwrap();
                prop_assert!(obj.contains_key("kind") && obj.contains_key("data"));
                prop_assert_eq!(obj.len(), 2);
                let back: Event = serde_json::from_value(j).unwrap();
                prop_assert_eq!(back, e);
            }

            #[test]
            fn snapshot_json_roundtrips(s in arb_snapshot()) {
                let j = serde_json::to_string(&s).unwrap();
                prop_assert_eq!(serde_json::from_str::<Snapshot>(&j).unwrap(), s);
            }
        }
    }
}
