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
#[serde(tag = "kind", content = "data")]
pub enum Event {
    Agent(AgentState),
    Tasks(Vec<TaskRow>),
    PlanPresent(bool),
    Edit(Edit),
    Gate { approved: bool },
}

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
    /// `Edit.id`, and edits are capped at [`MAX_EDITS`] (oldest dropped).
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
        assert_eq!(j, r#"{"kind":"Gate","data":{"approved":true}}"#);
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);

        let e = Event::Agent(agent("a", AgentStatus::Active));
        let j = serde_json::to_string(&e).unwrap();
        assert!(j.contains(r#""kind":"Agent""#));
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);

        let e = Event::PlanPresent(true);
        let j = serde_json::to_string(&e).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);
    }
}
