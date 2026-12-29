use crate::activity::{
    Activity, ActivityInput, AgentActivity, NameLimiter, DEFAULT_ACTIVE_WINDOW_MS, MAX_AGENTS,
    MAX_SKEW_MS,
};
use crate::activity_kind::{ActivityKind, Observation, ToolLink};
use crate::gate::GateState;
use crate::ingest::detail::Detail;
use crate::ingest::extract::MAIN_AGENT;
use crate::lane::LaneSlice;
use crate::redact::Redacted;
use serde::{Deserialize, Serialize};

/// Maximum number of edits retained in a snapshot.
pub const MAX_EDITS: usize = 50;
/// Most hook edits retained. The hook path carries a token agents can read, so it gets half the
/// window and a flood of it cannot push transcript edits out.
pub const MAX_HOOK_EDITS: usize = MAX_EDITS / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    Active,
    Idle,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentState {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub status: AgentStatus,
    pub last_tool: Option<String>,
    #[serde(default)]
    pub kind: ActivityKind,
    #[serde(default)]
    pub detail: Option<Detail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Building,
    Built,
    /// Both reviewers are running: there is no verdict yet.
    Reviewing,
    Reviewed,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRow {
    pub id: String,
    pub state: TaskState,
    pub turn: u8,
    pub owner_accepted: bool,
}

/// Which ingest path reported an edit. Ids are only unique within one source.
/// There is no default: every producer names its own source, and a hook body never supplies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditSource {
    Transcript,
    Hook,
}

impl EditSource {
    /// The words shown beside an edit that did not come from the transcript. A hook body is
    /// posted by whoever holds the hook token, so the page says so rather than showing it as
    /// verified transcript work. `None` for the transcript.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Transcript => None,
            Self::Hook => Some("hook edit"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub source: EditSource,
    pub id: String,
    pub path: String,
    pub agent: Option<String>,
    /// Empty for a denied path.
    pub old: Redacted,
    pub new: Redacted,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// Unknown fields are refused here and on each payload struct, so a misspelt or
// smuggled field is an error rather than silently dropped.
#[serde(
    tag = "kind",
    content = "data",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub enum Event {
    Agent(AgentState),
    Tasks(Vec<TaskRow>),
    Edit(Edit),
    Gate {
        approved: bool,
    },
    /// The gate state, derived from the plan and marker on disk by the server's gate feed.
    #[serde(rename = "gate_state")]
    GateState(GateState),
    /// A record attributed to the agent named `agent`.
    Activity {
        agent: String,
        ts_ms: u64,
        /// What the record shows the agent doing.
        #[serde(default)]
        kind: ActivityKind,
        #[serde(default)]
        detail: Option<Detail>,
        /// The tool this record starts or finishes.
        #[serde(default)]
        tool: Option<ToolLink>,
    },
    /// The agent named `agent` used the tool `name`: a plain identifier, never tool input.
    Tool {
        agent: String,
        name: String,
    },
    /// The clock moved to `now_ms`.
    Tick {
        now_ms: u64,
    },
    /// The task lane built from `plan.md` and `progress.md`; replaces the old one.
    Lane(Vec<LaneSlice>),
}

/// The latest record time accepted when the clock reads `now_ms`.
fn latest_time(now_ms: u64) -> u64 {
    now_ms.saturating_add(MAX_SKEW_MS)
}

impl Event {
    /// The event with a record or edit time held to at most [`MAX_SKEW_MS`]
    /// past the clock, so a far-future time cannot pin an agent or an edit.
    pub fn clamped(self, now_ms: Option<u64>) -> Self {
        let Some(limit) = now_ms.map(latest_time) else {
            return self;
        };
        match self {
            Self::Activity {
                agent,
                ts_ms,
                kind,
                detail,
                tool,
            } => Self::Activity {
                agent,
                ts_ms: ts_ms.min(limit),
                kind,
                detail,
                tool,
            },
            Self::Edit(mut e) => {
                e.ts_ms = e.ts_ms.min(limit);
                Self::Edit(e)
            }
            other => other,
        }
    }
}

/// Live view state. Edit de-dup, by source and id, only sees the retained window of
/// [`MAX_EDITS`] edits, so a repeat of an already evicted edit is re-added.
/// Merge ordering across sources is tested in the hook-ingest task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SnapshotWire")]
pub struct Snapshot {
    // Defaults for absent input fields live on `SnapshotWire`.
    /// One entry per agent name, at most [`MAX_AGENTS`].
    pub agents: Vec<AgentState>,
    /// One entry per agent name, at most [`MAX_AGENTS`].
    pub activity: Vec<AgentActivity>,
    /// Latest clock seen on a tick; never moves back.
    pub now_ms: Option<u64>,
    pub active_window_ms: u64,
    pub tasks: Vec<TaskRow>,
    pub recent_edits: Vec<Edit>,
    pub gate_approved: bool,
    /// What the gate control shows; `Hidden` until the server has derived it.
    pub gate: GateState,
    /// Slices in plan order; empty when there is no readable `plan.md`.
    pub lane: Vec<LaneSlice>,
}

/// Wire shape of [`Snapshot`] on input. It stays strict about unknown fields but
/// still accepts the retired `plan_present` key, which older snapshots carry.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotWire {
    agents: Vec<AgentState>,
    #[serde(default)]
    activity: Vec<AgentActivity>,
    #[serde(default)]
    now_ms: Option<u64>,
    #[serde(default = "default_window")]
    active_window_ms: u64,
    tasks: Vec<TaskRow>,
    #[serde(default)]
    #[allow(dead_code)]
    plan_present: bool,
    recent_edits: Vec<Edit>,
    gate_approved: bool,
    #[serde(default)]
    gate: GateState,
    #[serde(default)]
    lane: Vec<LaneSlice>,
}

impl From<SnapshotWire> for Snapshot {
    fn from(w: SnapshotWire) -> Self {
        Self {
            agents: w.agents,
            activity: w.activity,
            now_ms: w.now_ms,
            active_window_ms: w.active_window_ms,
            tasks: w.tasks,
            recent_edits: w.recent_edits,
            gate_approved: w.gate_approved,
            gate: w.gate,
            lane: w.lane,
        }
    }
}

fn default_window() -> u64 {
    DEFAULT_ACTIVE_WINDOW_MS
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            agents: Vec::new(),
            activity: Vec::new(),
            now_ms: None,
            active_window_ms: DEFAULT_ACTIVE_WINDOW_MS,
            tasks: Vec::new(),
            recent_edits: Vec::new(),
            gate_approved: false,
            gate: GateState::Hidden,
            lane: Vec::new(),
        }
    }
}

impl Snapshot {
    /// Apply an event. Idempotent: agents upsert by name, edits de-dup by
    /// source and id within the retained window (the last [`MAX_EDITS`] edits), and
    /// edits are capped at [`MAX_EDITS`] (oldest dropped).
    pub fn apply(&mut self, e: &Event) {
        match e {
            Event::Agent(a) => self.upsert_agent(a),
            Event::Activity {
                agent,
                ts_ms,
                kind,
                detail,
                tool,
            } => {
                // Only the main agent hands a finished turn back to the owner.
                let kind = match kind {
                    ActivityKind::Waiting if agent != MAIN_AGENT => ActivityKind::Idle,
                    other => *other,
                };
                let doing = Observation {
                    kind,
                    detail: detail.clone(),
                    tool: tool.clone(),
                };
                self.observe(agent, *ts_ms, &doing);
            }
            Event::Tool { agent, name } => {
                // Only an agent already seen and awake shows a tool.
                if let Some(a) = self
                    .activity
                    .iter_mut()
                    .find(|a| a.name == *agent && a.state != Activity::Asleep)
                {
                    a.last_tool = Some(name.clone());
                }
            }
            Event::Tick { now_ms } => {
                let now = self.now_ms.map_or(*now_ms, |n| n.max(*now_ms));
                self.now_ms = Some(now);
                // Times that arrived before there was a clock are held here.
                let limit = latest_time(now);
                for ed in &mut self.recent_edits {
                    ed.ts_ms = ed.ts_ms.min(limit);
                }
                for a in &mut self.activity {
                    a.last_ms = a.last_ms.map(|l| l.min(limit));
                    a.step(ActivityInput::Tick, self.now_ms, self.active_window_ms);
                }
            }
            Event::Tasks(t) => self.tasks = t.clone(),
            Event::Edit(ed) => {
                // Keyed by source too, so one path cannot pre-empt another's edit.
                let held = |x: &Edit| x.source == ed.source && x.id == ed.id;
                if !self.recent_edits.iter().any(held) {
                    self.recent_edits.push(ed.clone());
                    self.trim_edits();
                }
            }
            Event::Gate { approved } => self.gate_approved = *approved,
            Event::GateState(g) => {
                self.gate = *g;
                self.gate_approved = matches!(g, GateState::Approved { .. });
            }
            Event::Lane(l) => self.lane.clone_from(l),
        }
    }

    /// Drops the oldest edit of the source that is over its share. Hook edits come first, so
    /// which edits remain does not depend on how the two sources' events interleave.
    fn trim_edits(&mut self) {
        let hooks = |e: &Edit| e.source == EditSource::Hook;
        let drop_first = |edits: &mut Vec<Edit>, of: &dyn Fn(&Edit) -> bool| {
            if let Some(i) = edits.iter().position(of) {
                edits.remove(i);
            }
        };
        if self.recent_edits.iter().filter(|e| hooks(e)).count() > MAX_HOOK_EDITS {
            drop_first(&mut self.recent_edits, &hooks);
        } else if self.recent_edits.len() > MAX_EDITS {
            drop_first(&mut self.recent_edits, &|e| !hooks(e));
        }
    }

    /// Whether to keep `e`: a record naming an agent not yet tracked needs room
    /// under the cap and a slot from `names`. Everything else is kept.
    pub fn admits(&self, e: &Event, names: &mut NameLimiter) -> bool {
        let Event::Activity { agent, .. } = e else {
            return true;
        };
        if self.activity.iter().any(|a| a.name == *agent) {
            return true;
        }
        // A name `observe` would drop for lack of room must not use up a slot.
        let room = self.activity.len() < MAX_AGENTS
            || self.activity.iter().any(|a| a.state == Activity::Asleep);
        room && names.admit(self.now_ms)
    }

    /// A Done from another spawn of the same name never replaces an Active
    /// entry. At the cap, the oldest Done agent makes room; with none, the newcomer is
    /// dropped so unbounded names cannot exhaust memory.
    fn upsert_agent(&mut self, a: &AgentState) {
        if let Some(existing) = self.agents.iter_mut().find(|x| x.name == a.name) {
            let late_done = a.status == AgentStatus::Done
                && existing.status == AgentStatus::Active
                && existing.id != a.id;
            if !late_done {
                *existing = a.clone();
            }
            return;
        }
        if self.agents.len() >= MAX_AGENTS {
            match self
                .agents
                .iter()
                .position(|x| x.status == AgentStatus::Done)
            {
                Some(i) => {
                    self.agents.remove(i);
                }
                None => return,
            }
        }
        self.agents.push(a.clone());
    }

    /// Same cap rule as agents, evicting the longest idle Asleep entry.
    fn observe(&mut self, agent: &str, ts_ms: u64, doing: &Observation) {
        let i = match self.activity.iter().position(|x| x.name == agent) {
            Some(i) => i,
            None => {
                if self.activity.len() >= MAX_AGENTS {
                    match self
                        .activity
                        .iter()
                        .enumerate()
                        .filter(|(_, x)| x.state == Activity::Asleep)
                        .min_by_key(|(_, x)| x.last_ms)
                        .map(|(i, _)| i)
                    {
                        Some(i) => {
                            self.activity.remove(i);
                        }
                        None => return,
                    }
                }
                self.activity.push(AgentActivity::new(agent));
                self.activity.len() - 1
            }
        };
        self.activity[i].step(
            ActivityInput::Seen { ts_ms },
            self.now_ms,
            self.active_window_ms,
        );
        self.activity[i].observe(doing, ts_ms, self.now_ms, self.active_window_ms);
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
            kind: Default::default(),
            detail: None,
        }
    }

    #[test]
    fn only_a_hook_edit_carries_a_label() {
        assert_eq!(EditSource::Transcript.label(), None);
        assert_eq!(EditSource::Hook.label(), Some("hook edit"));
    }

    fn edit(id: &str) -> Edit {
        Edit {
            source: EditSource::Transcript,
            id: id.into(),
            path: "a.rs".into(),
            agent: None,
            old: "o".into(),
            new: "n".into(),
            ts_ms: 1,
        }
    }

    #[test]
    fn a_tool_is_shown_only_while_the_agent_is_awake_and_clears_on_sleep() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1_000 });
        let tool = |n: &str| Event::Tool {
            agent: "dev".into(),
            name: n.into(),
        };
        s.apply(&tool("Edit"));
        assert!(
            s.activity.is_empty(),
            "an unseen agent gets no entry from a tool"
        );
        s.apply(&Event::Activity {
            agent: "dev".into(),
            ts_ms: 1_000,
            kind: Default::default(),
            detail: None,
            tool: None,
        });
        s.apply(&tool("Edit"));
        assert_eq!(s.activity[0].last_tool.as_deref(), Some("Edit"));
        s.apply(&tool("Read"));
        assert_eq!(s.activity[0].last_tool.as_deref(), Some("Read"));
        s.apply(&Event::Tick {
            now_ms: 1_000 + s.active_window_ms + 1,
        });
        assert_eq!(s.activity[0].state, Activity::Asleep);
        assert_eq!(s.activity[0].last_tool, None);
        s.apply(&tool("Write"));
        assert_eq!(
            s.activity[0].last_tool, None,
            "an asleep agent shows no tool"
        );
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
    fn a_hook_edit_reusing_a_transcript_id_leaves_the_transcript_edit() {
        let mut s = Snapshot::default();
        let forged = Edit {
            source: EditSource::Hook,
            new: "forged".into(),
            ..edit("toolu_1")
        };
        s.apply(&Event::Edit(forged.clone()));
        s.apply(&Event::Edit(edit("toolu_1")));
        s.apply(&Event::Edit(forged.clone()));
        assert_eq!(s.recent_edits, vec![forged, edit("toolu_1")]);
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
    fn a_flood_of_hook_edits_never_pushes_transcript_edits_out() {
        let mut s = Snapshot::default();
        for i in 0..MAX_HOOK_EDITS {
            s.apply(&Event::Edit(edit(&format!("t{i}"))));
        }
        for i in 0..(MAX_EDITS * 4) {
            s.apply(&Event::Edit(Edit {
                source: EditSource::Hook,
                ..edit(&format!("h{i}"))
            }));
        }
        let of = |src| s.recent_edits.iter().filter(|e| e.source == src).count();
        assert_eq!(of(EditSource::Hook), MAX_HOOK_EDITS);
        assert_eq!(of(EditSource::Transcript), MAX_HOOK_EDITS);
        // The newest hook edits are the ones kept.
        assert!(s.recent_edits.iter().any(|e| e.id == "h199"));
        assert!(s.recent_edits.iter().all(|e| e.id != "h0"));
    }

    #[test]
    fn an_edit_on_the_wire_must_name_its_source() {
        let mut j = serde_json::to_value(edit("e")).unwrap();
        j.as_object_mut().unwrap().remove("source");
        assert!(serde_json::from_value::<Edit>(j).is_err());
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
        s.apply(&Event::Gate { approved: true });
        assert_eq!(s.tasks.len(), 1);
        assert!(s.gate_approved);
    }

    #[test]
    fn a_gate_state_event_sets_the_gate_and_keeps_the_old_flag_in_step() {
        use crate::gate::ApprovalDate;
        let approved = GateState::Approved {
            date: ApprovalDate::new(2, 12, 2026).unwrap(),
        };
        let mut s = Snapshot::default();
        assert_eq!(s.gate, GateState::Hidden);
        s.apply(&Event::GateState(approved));
        assert_eq!(s.gate, approved);
        assert!(s.gate_approved);
        s.apply(&Event::GateState(GateState::PlanChanged));
        assert!(!s.gate_approved && s.gate == GateState::PlanChanged);
        let e = Event::GateState(approved);
        let j = serde_json::to_string(&e).unwrap();
        assert!(j.starts_with(r#"{"kind":"gate_state","data":"#), "{j}");
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);
        let old = r#"{"agents":[],"tasks":[],"plan_present":false,"recent_edits":[],"gate_approved":false}"#;
        assert_eq!(
            serde_json::from_str::<Snapshot>(old).unwrap().gate,
            GateState::Hidden
        );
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

        let e = Event::Tasks(vec![]);
        let j = serde_json::to_string(&e).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);
    }

    #[test]
    fn a_lane_event_replaces_the_lane_and_an_old_snapshot_has_none() {
        use crate::lane::{LaneSlice, LaneState, LaneTask};
        let lane = vec![LaneSlice {
            name: "S1".into(),
            tasks: vec![LaneTask {
                name: "Alpha".into(),
                id: "T1".into(),
                state: LaneState::Done,
                state_text: "done".into(),
            }],
        }];
        let mut s = Snapshot::default();
        s.apply(&Event::Lane(lane.clone()));
        assert_eq!(s.lane, lane);
        s.apply(&Event::Lane(vec![]));
        assert!(s.lane.is_empty());
        let old = r#"{"agents":[],"tasks":[],"plan_present":false,"recent_edits":[],"gate_approved":false}"#;
        let old = serde_json::from_str::<Snapshot>(old).unwrap();
        assert!(old.lane.is_empty() && old.activity.is_empty() && old.now_ms.is_none());
        assert_eq!(old.active_window_ms, DEFAULT_ACTIVE_WINDOW_MS);
        assert_eq!(old.gate, GateState::Hidden);
    }

    #[test]
    fn the_retired_plan_present_key_takes_a_boolean_and_not_null() {
        let old = r#"{"agents":[],"tasks":[],"plan_present":null,"recent_edits":[],"gate_approved":false}"#;
        assert!(serde_json::from_str::<Snapshot>(old).is_err());
    }

    #[test]
    fn wire_kind_of_every_variant() {
        let cases = [
            (Event::Agent(agent("a", AgentStatus::Idle)), "agent"),
            (Event::Edit(edit("e")), "edit"),
            (Event::Tasks(vec![]), "tasks"),
            (Event::Gate { approved: false }, "gate"),
            (Event::GateState(GateState::PlanChanged), "gate_state"),
            (
                Event::Activity {
                    agent: "developer".into(),
                    ts_ms: 5,
                    kind: Default::default(),
                    detail: None,
                    tool: None,
                },
                "activity",
            ),
            (Event::Tick { now_ms: 9 }, "tick"),
            (Event::Lane(vec![]), "lane"),
            (
                Event::Tool {
                    agent: "developer".into(),
                    name: "Edit".into(),
                },
                "tool",
            ),
        ];
        for (ev, kind) in cases {
            let j = serde_json::to_value(&ev).unwrap();
            assert_eq!(j["kind"], kind);
            assert_eq!(serde_json::from_value::<Event>(j).unwrap(), ev);
        }
    }

    #[test]
    fn a_snapshot_and_its_entries_refuse_unknown_fields() {
        let mut s = Snapshot::default();
        s.apply(&Event::Agent(agent("a", AgentStatus::Idle)));
        s.apply(&Event::Activity {
            agent: "dev".into(),
            ts_ms: 1,
            kind: Default::default(),
            detail: None,
            tool: None,
        });
        s.apply(&Event::Edit(edit("e")));
        let good = serde_json::to_value(&s).unwrap();
        assert_eq!(serde_json::from_value::<Snapshot>(good.clone()).unwrap(), s);
        assert_eq!(good["recent_edits"][0]["source"], "Transcript");
        for at in ["", "/agents/0", "/activity/0", "/recent_edits/0"] {
            let mut bad = good.clone();
            bad.pointer_mut(at).unwrap()["extra"] = 1.into();
            assert!(serde_json::from_value::<Snapshot>(bad).is_err(), "{at}");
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

    fn seen(agent: &str, ts_ms: u64) -> Event {
        Event::Activity {
            agent: agent.into(),
            ts_ms,
            kind: Default::default(),
            detail: None,
            tool: None,
        }
    }

    #[test]
    fn activity_then_tick_lifecycle_and_roles() {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms: 1_000 });
        s.apply(&seen("developer", 1_000));
        s.apply(&seen("code-reviewer", 1_000));
        assert_eq!(s.activity[0].state, Activity::Working);
        assert_eq!(s.activity[1].state, Activity::Reviewing);
        s.apply(&Event::Tick {
            now_ms: 1_000 + DEFAULT_ACTIVE_WINDOW_MS + 1,
        });
        assert!(s.activity.iter().all(|a| a.state == Activity::Asleep));
        let now = 1_000 + DEFAULT_ACTIVE_WINDOW_MS + 1;
        // A record leading the clock by the skew is live; beyond it, not.
        s.apply(&seen("developer", now + MAX_SKEW_MS));
        assert_eq!(s.activity[0].state, Activity::Working);
        s.apply(&seen("code-reviewer", now + MAX_SKEW_MS + 1));
        assert_eq!(s.activity[1].state, Activity::Asleep);
        // A tick that reaches a far-future record does not wake it.
        s.apply(&Event::Tick {
            now_ms: now + 500_000,
        });
        assert_eq!(s.activity[1].state, Activity::Asleep);
    }

    #[test]
    fn replayed_history_before_any_tick_is_asleep() {
        let mut s = Snapshot::default();
        s.apply(&seen("developer", 10));
        assert_eq!(s.activity[0].state, Activity::Asleep);
    }

    #[test]
    fn agent_events_upsert_by_name() {
        let mut s = Snapshot::default();
        s.apply(&Event::Agent(agent("a", AgentStatus::Active)));
        let mut again = agent("b", AgentStatus::Idle);
        again.name = "name-a".into();
        s.apply(&Event::Agent(again));
        assert_eq!(s.agents.len(), 1);
        assert_eq!(s.agents[0].id, "b");
    }

    #[test]
    fn a_done_from_an_older_spawn_does_not_replace_the_active_one() {
        let spawn = |id: &str, status| {
            let mut a = agent(id, status);
            a.name = "developer".into();
            Event::Agent(a)
        };
        let mut s = Snapshot::default();
        s.apply(&spawn("old", AgentStatus::Active));
        s.apply(&spawn("new", AgentStatus::Active));
        s.apply(&spawn("old", AgentStatus::Done));
        assert_eq!(
            (s.agents[0].id.as_str(), s.agents[0].status),
            ("new", AgentStatus::Active)
        );
        s.apply(&spawn("new", AgentStatus::Done));
        assert_eq!(s.agents[0].status, AgentStatus::Done);
    }

    #[test]
    fn at_the_cap_the_longest_idle_sleeper_makes_room_not_the_first_inserted() {
        let mut s = Snapshot::default();
        for i in 0..MAX_AGENTS {
            let ts = if i == 7 { 1 } else { 100 + i as u64 };
            s.apply(&seen(&format!("n{i}"), ts));
        }
        s.apply(&seen("new", 500));
        assert!(s.activity.iter().all(|a| a.name != "n7"));
        assert!(s.activity.iter().any(|a| a.name == "n0"));
        assert_eq!(s.activity.len(), MAX_AGENTS);
    }

    #[test]
    fn agent_cap_evicts_oldest_done_else_drops_newcomer() {
        let mut s = Snapshot::default();
        for i in 0..MAX_AGENTS {
            let st = if i == 3 || i == 5 {
                AgentStatus::Done
            } else {
                AgentStatus::Active
            };
            s.apply(&Event::Agent(agent(&i.to_string(), st)));
        }
        s.apply(&Event::Agent(agent("new", AgentStatus::Active)));
        assert_eq!(s.agents.len(), MAX_AGENTS);
        assert!(s.agents.iter().all(|a| a.id != "3"));
        assert!(s.agents.iter().any(|a| a.id == "5" && a.id != "new"));
        assert_eq!(s.agents.last().unwrap().id, "new");
        s.apply(&Event::Agent(agent("5", AgentStatus::Active)));
        s.apply(&Event::Agent(agent("x", AgentStatus::Active)));
        assert_eq!(s.agents.len(), MAX_AGENTS);
        assert!(s.agents.iter().all(|a| a.id != "x"));
    }

    #[test]
    fn activity_cap_holds_for_unbounded_names() {
        let mut s = Snapshot::default();
        for i in 0..(MAX_AGENTS * 3) {
            s.apply(&seen(&format!("n{i}"), 1));
        }
        assert_eq!(s.activity.len(), MAX_AGENTS);
    }

    fn doing(agent: &str, ts_ms: u64, kind: ActivityKind, detail: Option<&str>) -> Event {
        Event::Activity {
            agent: agent.into(),
            ts_ms,
            kind,
            detail: detail.and_then(Detail::new),
            tool: None,
        }
    }

    fn linked(kind: ActivityKind, tool: ToolLink) -> Event {
        Event::Activity {
            agent: "main".into(),
            ts_ms: 1_000,
            kind,
            detail: None,
            tool: Some(tool),
        }
    }

    /// A snapshot on a fake clock at `now_ms`.
    fn at(now_ms: u64) -> Snapshot {
        let mut s = Snapshot::default();
        s.apply(&Event::Tick { now_ms });
        s
    }

    fn kind_of(s: &Snapshot) -> Option<ActivityKind> {
        s.activity[0].kind()
    }

    #[test]
    fn a_kind_is_held_on_the_snapshot_clock() {
        let mut s = at(1_000);
        s.apply(&doing("main", 1_000, ActivityKind::Running, Some("make")));
        s.apply(&Event::Tick { now_ms: 2_000 });
        s.apply(&doing("main", 2_000, ActivityKind::Idle, None));
        assert_eq!(kind_of(&s), Some(ActivityKind::Running));
        assert_eq!(s.activity[0].detail(), Some("make"));
        s.apply(&Event::Tick { now_ms: 3_499 });
        assert_eq!(kind_of(&s), Some(ActivityKind::Running));
        s.apply(&Event::Tick { now_ms: 3_500 });
        assert_eq!(kind_of(&s), Some(ActivityKind::Idle));
        assert_eq!(s.activity[0].detail(), None);
    }

    #[test]
    fn silence_past_the_window_is_asleep_with_no_kind_whatever_came_last() {
        use ActivityKind::*;
        for kind in [
            Idle, Thinking, Waiting, Reading, Searching, Running, Editing, Delegating, Error,
        ] {
            let mut s = at(1_000);
            s.apply(&doing("main", 1_000, kind, None));
            assert_eq!(kind_of(&s), Some(kind));
            s.apply(&Event::Tick {
                now_ms: 1_001 + DEFAULT_ACTIVE_WINDOW_MS,
            });
            assert_eq!(s.activity[0].state, Activity::Asleep);
            assert_eq!(kind_of(&s), None, "{kind:?}");
            assert_eq!(s.activity[0].kind_state, None);
        }
    }

    #[test]
    fn a_parallel_tools_result_leaves_the_newest_one_shown() {
        use ActivityKind::*;
        let mut s = at(1_000);
        s.apply(&linked(Reading, ToolLink::Use("a".into())));
        s.apply(&linked(Running, ToolLink::Use("b".into())));
        s.apply(&linked(Idle, ToolLink::Result("a".into())));
        for now_ms in [2_000, 4_000, 6_000, 8_000] {
            s.apply(&Event::Tick { now_ms });
        }
        assert_eq!(kind_of(&s), Some(Running));
        s.apply(&linked(Idle, ToolLink::Result("b".into())));
        assert_eq!(kind_of(&s), Some(Idle));
    }

    #[test]
    fn a_stale_record_does_not_change_an_awake_agents_kind() {
        let mut s = at(100_000);
        s.apply(&doing("developer", 100_000, ActivityKind::Running, None));
        s.apply(&doing("developer", 1_000, ActivityKind::Error, None));
        s.apply(&Event::Tick { now_ms: 101_000 });
        s.apply(&Event::Tick { now_ms: 110_000 });
        assert_eq!(kind_of(&s), Some(ActivityKind::Running));
    }

    #[test]
    fn an_agent_woken_by_a_stale_record_still_has_one_kind() {
        let mut s = at(1_000);
        // Too far ahead to wake; the next tick holds it to within the skew.
        s.apply(&doing("developer", 90_000, ActivityKind::Running, None));
        s.apply(&Event::Tick { now_ms: 50_000 });
        s.apply(&doing("developer", 0, ActivityKind::Error, None));
        assert_eq!(kind_of(&s), Some(ActivityKind::Idle));
        assert!(s.activity[0].kind_state.is_some());
    }

    #[test]
    fn a_record_stamped_just_before_the_newest_one_still_counts() {
        let mut s = at(100_000);
        s.apply(&doing("developer", 100_000, ActivityKind::Thinking, None));
        s.apply(&doing("developer", 99_000, ActivityKind::Error, None));
        s.apply(&Event::Tick { now_ms: 101_000 });
        s.apply(&Event::Tick { now_ms: 103_000 });
        assert_eq!(kind_of(&s), Some(ActivityKind::Error));
    }

    #[test]
    fn only_the_main_agent_waits_for_the_owner() {
        let mut s = at(1_000);
        s.apply(&doing("main", 1_000, ActivityKind::Waiting, None));
        s.apply(&doing("developer", 1_000, ActivityKind::Waiting, None));
        assert_eq!(s.activity[0].kind(), Some(ActivityKind::Waiting));
        assert_eq!(s.activity[1].kind(), Some(ActivityKind::Idle));
    }

    #[test]
    fn a_roster_entry_round_trips_its_kind_and_detail_and_may_omit_both() {
        let mut a = agent("a", AgentStatus::Active);
        a.kind = ActivityKind::Searching;
        a.detail = Detail::new("fn main");
        let j = serde_json::to_value(&a).unwrap();
        assert_eq!(j["kind"], "Searching");
        assert_eq!(j["detail"], "fn main");
        assert_eq!(serde_json::from_value::<AgentState>(j).unwrap(), a);
        let old = r#"{"id":"a","name":"n","parent":null,"status":"Idle","last_tool":null}"#;
        let old = serde_json::from_str::<AgentState>(old).unwrap();
        assert_eq!((old.kind, old.detail), (ActivityKind::Idle, None));
        let old = r#"{"kind":"activity","data":{"agent":"n","ts_ms":1}}"#;
        assert_eq!(serde_json::from_str::<Event>(old).unwrap(), seen("n", 1));
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        fn name() -> impl Strategy<Value = String> {
            prop_oneof![
                (0u8..6).prop_map(|n| format!("n{n}")),
                Just("code-reviewer".to_string()),
                Just("security-reviewer".to_string()),
            ]
        }

        // Wide name pool so sequences pass the agent cap.
        fn wide_name() -> impl Strategy<Value = String> {
            (0u8..120).prop_map(|n| format!("w{n}"))
        }

        fn arb_kind() -> impl Strategy<Value = ActivityKind> {
            use ActivityKind::*;
            prop::sample::select(vec![
                Idle, Thinking, Waiting, Reading, Searching, Running, Editing, Delegating, Error,
            ])
        }

        fn arb_detail() -> impl Strategy<Value = Option<Detail>> {
            proptest::option::of("[ab]{1,3}").prop_map(|t| t.and_then(|t| Detail::new(&t)))
        }

        fn arb_link() -> impl Strategy<Value = Option<ToolLink>> {
            proptest::option::of(prop_oneof![
                "[abc]".prop_map(ToolLink::Use),
                "[abc]".prop_map(ToolLink::Result),
            ])
        }

        fn arb_activity_event() -> impl Strategy<Value = Event> {
            prop_oneof![
                (
                    prop_oneof![name(), wide_name()],
                    0u64..200_000,
                    arb_kind(),
                    arb_detail(),
                    arb_link(),
                )
                    .prop_map(|(agent, ts_ms, kind, detail, tool)| {
                        Event::Activity {
                            agent,
                            ts_ms,
                            kind,
                            detail,
                            tool,
                        }
                    }),
                (0u64..200_000).prop_map(|now_ms| Event::Tick { now_ms }),
            ]
        }

        /// Few names and times close together, so agents are usually awake.
        fn arb_awake_event() -> impl Strategy<Value = Event> {
            let who = prop::sample::select(vec!["main", "developer", "code-reviewer"]);
            prop_oneof![
                3 => (who, 0u64..20_000, arb_kind(), arb_detail(), arb_link()).prop_map(
                    |(agent, ts_ms, kind, detail, tool)| Event::Activity {
                        agent: agent.into(),
                        ts_ms,
                        kind,
                        detail,
                        tool,
                    }
                ),
                1 => (0u64..20_000).prop_map(|now_ms| Event::Tick { now_ms }),
            ]
        }

        fn awake_snapshot(events: &[Event]) -> Snapshot {
            let mut s = Snapshot::default();
            s.apply(&Event::Tick { now_ms: 10_000 });
            for e in events {
                s.apply(e);
            }
            s
        }

        // Small id pools force collisions so upsert and de-dup paths run.
        fn id() -> impl Strategy<Value = String> {
            (0u8..8).prop_map(|n| format!("i{n}"))
        }

        fn arb_agent() -> impl Strategy<Value = AgentState> {
            (
                id(),
                prop_oneof![name(), wide_name()],
                proptest::option::of(id()),
                prop_oneof![
                    Just(AgentStatus::Active),
                    Just(AgentStatus::Idle),
                    Just(AgentStatus::Done)
                ],
                proptest::option::of("[a-z]{0,6}"),
                arb_kind(),
                arb_detail(),
            )
                .prop_map(|(id, name, parent, status, last_tool, kind, detail)| {
                    AgentState {
                        id,
                        name,
                        parent,
                        status,
                        last_tool,
                        kind,
                        detail,
                    }
                })
        }

        fn arb_task() -> impl Strategy<Value = TaskRow> {
            (
                id(),
                prop_oneof![
                    Just(TaskState::Building),
                    Just(TaskState::Built),
                    Just(TaskState::Reviewing),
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

        fn arb_source() -> impl Strategy<Value = EditSource> {
            prop_oneof![Just(EditSource::Transcript), Just(EditSource::Hook)]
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
                arb_source(),
            )
                .prop_map(|(n, path, agent, old, new, ts_ms, source)| Edit {
                    source,
                    id: format!("e{n}"),
                    path,
                    agent,
                    old: old.into(),
                    new: new.into(),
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
                arb_edit().prop_map(Event::Edit),
                any::<bool>().prop_map(|approved| Event::Gate { approved }),
                arb_activity_event(),
                arb_gate_state().prop_map(Event::GateState),
                (name(), "[A-Za-z]{1,8}").prop_map(|(agent, name)| Event::Tool { agent, name }),
                arb_lane().prop_map(Event::Lane),
            ]
        }

        fn arb_gate_state() -> impl Strategy<Value = GateState> {
            use crate::gate::ApprovalDate;
            let date = ApprovalDate::new(2, 12, 2026).unwrap();
            prop_oneof![
                Just(GateState::Hidden),
                Just(GateState::ReviewAndApprove),
                Just(GateState::Approved { date }),
                Just(GateState::PlanChanged),
                Just(GateState::Unreadable),
            ]
        }

        fn arb_lane() -> impl Strategy<Value = Vec<LaneSlice>> {
            let slice = "[A-Z][0-9]".prop_map(|name| LaneSlice {
                name,
                tasks: vec![],
            });
            proptest::collection::vec(slice, 0..3)
        }

        /// Exhaustive on purpose: a new variant does not compile until its
        /// wire kind is pinned here.
        fn pinned_kind(e: &Event) -> &'static str {
            match e {
                Event::Agent(_) => "agent",
                Event::Tasks(_) => "tasks",
                Event::Edit(_) => "edit",
                Event::Gate { .. } => "gate",
                Event::GateState(_) => "gate_state",
                Event::Activity { .. } => "activity",
                Event::Tool { .. } => "tool",
                Event::Tick { .. } => "tick",
                Event::Lane(_) => "lane",
            }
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

        /// Everything an interleaving may not change: edits and activity as sets.
        fn canonical(mut s: Snapshot) -> Snapshot {
            s.recent_edits
                .sort_by(|a, b| (a.source as u8, &a.id).cmp(&(b.source as u8, &b.id)));
            s.activity.sort_by(|a, b| a.name.cmp(&b.name));
            s
        }

        /// Edits with ids unique within their source, and records for a few agents.
        fn arb_stream(source: EditSource) -> impl Strategy<Value = Vec<Event>> {
            let item = prop_oneof![
                3 => (arb_edit(), 0u64..100_000).prop_map(move |(e, ts_ms)| {
                    Event::Edit(Edit { source, ts_ms, ..e })
                }),
                1 => (name(), 0u64..100_000)
                    .prop_map(|(agent, ts_ms)| Event::Activity { agent, ts_ms, kind: Default::default(), detail: None, tool: None }),
            ];
            proptest::collection::vec(item, 0..120).prop_map(|mut v| {
                let mut n = 0;
                for e in &mut v {
                    if let Event::Edit(x) = e {
                        x.id = format!("u{n}");
                        n += 1;
                    }
                }
                v
            })
        }

        /// A merge of `a` and `b` that keeps each one's own order; `pick` chooses the turns.
        fn interleave(a: &[Event], b: &[Event], pick: &[bool]) -> Vec<Event> {
            let (mut i, mut j) = (0, 0);
            let mut out = Vec::new();
            let mut turns = pick.iter().cycle();
            while i < a.len() || j < b.len() {
                let take_a = j >= b.len() || (i < a.len() && *turns.next().unwrap());
                if take_a {
                    out.push(a[i].clone());
                    i += 1;
                } else {
                    out.push(b[j].clone());
                    j += 1;
                }
            }
            out
        }

        // Holds for distinct edit ids within each source and no Tool events. A transcript id that
        // repeats after it was evicted is re-added (de-dup only sees held edits, see `Snapshot`),
        // so the kept set could then depend on how the hook stream interleaves; a seen-id ring
        // would fix that but would also stop a legitimately re-read edit from reappearing and
        // would make equal-looking snapshots unequal. Tool's `last_tool` is order dependent by
        // nature, so the streams carry none.
        proptest! {
            #[test]
            fn merging_streams_with_distinct_edit_ids_per_source_in_any_interleaving_gives_the_same_snapshot(
                a in arb_stream(EditSource::Transcript),
                b in arb_stream(EditSource::Hook),
                pick1 in proptest::collection::vec(any::<bool>(), 1..32),
                pick2 in proptest::collection::vec(any::<bool>(), 1..32),
            ) {
                let run = |evs: Vec<Event>| {
                    let mut s = Snapshot::default();
                    for e in &evs {
                        s.apply(e);
                    }
                    canonical(s)
                };
                prop_assert_eq!(
                    run(interleave(&a, &b, &pick1)),
                    run(interleave(&a, &b, &pick2))
                );
                prop_assert_eq!(run(interleave(&a, &b, &pick1)), run(interleave(&b, &a, &pick2)));
            }

            #[test]
            fn hook_edits_never_exceed_their_cap_and_never_crowd_out_transcript_edits(
                evs in proptest::collection::vec(arb_edit().prop_map(Event::Edit), 0..400),
            ) {
                let mut s = Snapshot::default();
                for e in &evs {
                    s.apply(e);
                }
                let hooks = s.recent_edits.iter().filter(|e| e.source == EditSource::Hook).count();
                prop_assert!(hooks <= MAX_HOOK_EDITS);
                prop_assert!(s.recent_edits.len() <= MAX_EDITS);
            }

            #[test]
            fn an_edit_never_hides_one_from_another_source(
                base in arb_snapshot(), a in arb_edit(), b in arb_edit(),
            ) {
                let a = Edit { source: EditSource::Transcript, ..a };
                let b = Edit { source: EditSource::Hook, id: a.id.clone(), ..b };
                for (first, second) in [(&a, &b), (&b, &a)] {
                    let mut s = base.clone();
                    s.recent_edits.retain(|e| e.id != a.id);
                    s.apply(&Event::Edit(first.clone()));
                    s.apply(&Event::Edit(second.clone()));
                    let held: Vec<_> = s.recent_edits.iter().filter(|e| e.id == a.id).collect();
                    prop_assert_eq!(held, vec![first, second]);
                }
            }

            #[test]
            fn every_event_has_its_pinned_kind_and_round_trips(e in arb_any_event()) {
                let j = serde_json::to_value(&e).unwrap();
                prop_assert_eq!(&j["kind"], pinned_kind(&e));
                prop_assert_eq!(serde_json::from_value::<Event>(j).unwrap(), e);
            }

            // Lane and gate-date internals belong to their own modules.
            #[test]
            fn an_unknown_field_is_refused(e in arb_any_event(), key in "x_[a-z]{1,8}") {
                let j = serde_json::to_value(&e).unwrap();
                let mut top = j.clone();
                top[key.as_str()] = true.into();
                prop_assert!(serde_json::from_value::<Event>(top).is_err());
                let mut inner = j.clone();
                let data = match &mut inner["data"] {
                    serde_json::Value::Array(a) if !matches!(e, Event::Lane(_)) => a.first_mut(),
                    d => Some(d),
                };
                if let Some(o) = data.and_then(|d| d.as_object_mut()) {
                    o.insert(key.clone(), true.into());
                    prop_assert!(serde_json::from_value::<Event>(inner).is_err(), "{:?}", e);
                }
            }

            #[test]
            fn a_done_with_another_id_never_replaces_an_active_entry(
                base in arb_snapshot(), mut done in arb_agent(), pick in any::<prop::sample::Index>(),
            ) {
                let mut s = base;
                let mut active = done.clone();
                active.status = AgentStatus::Active;
                // One free slot, so there is always an Active entry to attack.
                s.agents.truncate(MAX_AGENTS - 1);
                s.apply(&Event::Agent(active));
                let held: Vec<_> = s
                    .agents
                    .iter()
                    .filter(|a| a.status == AgentStatus::Active)
                    .cloned()
                    .collect();
                let target = pick.get(&held);
                done.name = target.name.clone();
                done.id = format!("{}-older", target.id);
                done.status = AgentStatus::Done;
                let before = s.agents.clone();
                s.apply(&Event::Agent(done));
                prop_assert_eq!(s.agents, before);
            }

            #[test]
            fn the_evicted_entry_is_the_longest_idle_sleeper(
                entries in proptest::collection::vec((any::<bool>(), 0u64..50), MAX_AGENTS),
                ts in 0u64..50,
            ) {
                let activity = entries
                    .iter()
                    .enumerate()
                    .map(|(i, (asleep, last))| AgentActivity {
                        state: if *asleep { Activity::Asleep } else { Activity::Working },
                        last_ms: Some(*last),
                        ..AgentActivity::new(&format!("n{i}"))
                    })
                    .collect::<Vec<_>>();
                let mut s = Snapshot { activity, ..Snapshot::default() };
                let before = s.activity.clone();
                s.apply(&seen("new", ts));
                let gone: Vec<_> = before
                    .iter()
                    .filter(|b| s.activity.iter().all(|a| a.name != b.name))
                    .collect();
                let idlest = before
                    .iter()
                    .filter(|b| b.state == Activity::Asleep)
                    .filter_map(|b| b.last_ms)
                    .min();
                match idlest {
                    None => prop_assert_eq!(s.activity, before),
                    Some(min) => {
                        prop_assert_eq!(gone.len(), 1);
                        prop_assert_eq!(gone[0].state, Activity::Asleep);
                        prop_assert_eq!(gone[0].last_ms, Some(min));
                    }
                }
            }

            #[test]
            fn apply_is_idempotent(base in arb_snapshot(), e in arb_event()) {
                let mut once = base.clone();
                once.apply(&e);
                let mut twice = once.clone();
                twice.apply(&e);
                prop_assert_eq!(once, twice);
            }

            #[test]
            fn apply_is_idempotent_while_agents_are_awake(
                events in proptest::collection::vec(arb_awake_event(), 0..40),
                e in arb_awake_event(),
            ) {
                let mut once = awake_snapshot(&events);
                once.apply(&e);
                let mut twice = once.clone();
                twice.apply(&e);
                prop_assert_eq!(once, twice);
            }

            #[test]
            fn a_record_older_than_the_window_changes_no_kind(
                events in proptest::collection::vec(arb_awake_event(), 0..40),
                age in 1u64..100_000, kind in arb_kind(),
            ) {
                let mut s = awake_snapshot(&events);
                // Far enough on that a record can be older than the window.
                s.apply(&Event::Tick { now_ms: 200_000 });
                s.apply(&seen("developer", 200_000));
                let ts_ms = 200_000 - s.active_window_ms - age.min(100_000);
                let before = s.activity.clone();
                s.apply(&Event::Activity { agent: "developer".into(), ts_ms, kind, detail: None, tool: None });
                prop_assert_eq!(s.activity, before);
            }

            #[test]
            fn awake_implies_activity_within_window_and_one_entry_per_name(
                evs in proptest::collection::vec(arb_event(), 0..300),
            ) {
                let mut s = Snapshot::default();
                for e in &evs {
                    s.apply(e);
                    for a in &s.activity {
                        prop_assert_eq!(a.kind().is_some(), a.state != Activity::Asleep);
                        prop_assert_eq!(a.kind_state.is_some(), a.state != Activity::Asleep);
                        if a.state != Activity::Asleep {
                            let (l, n) = (a.last_ms.unwrap(), s.now_ms.unwrap());
                            prop_assert!(
                                l.saturating_sub(n) <= MAX_SKEW_MS
                                    && n.saturating_sub(l) <= s.active_window_ms
                            );
                            prop_assert_eq!(
                                a.state == Activity::Reviewing,
                                crate::activity::is_reviewer(&a.name)
                            );
                        }
                    }
                    let mut an: Vec<_> = s.activity.iter().map(|a| &a.name).collect();
                    let mut gn: Vec<_> = s.agents.iter().map(|a| &a.name).collect();
                    an.sort();
                    gn.sort();
                    let (al, gl) = (an.len(), gn.len());
                    an.dedup();
                    gn.dedup();
                    prop_assert!(an.len() == al && gn.len() == gl);
                    prop_assert!(al <= MAX_AGENTS && gl <= MAX_AGENTS);
                }
            }

            #[test]
            fn a_snapshot_left_silent_past_the_window_has_no_kind(base in arb_snapshot()) {
                let mut s = base;
                let latest = s.activity.iter().filter_map(|a| a.last_ms).max();
                let now = latest.max(s.now_ms).unwrap_or(0) + s.active_window_ms + 1;
                s.apply(&Event::Tick { now_ms: now });
                prop_assert!(s.activity.iter().all(|a| a.kind().is_none()));
            }

            #[test]
            fn tick_never_wakes_any_agent(base in arb_snapshot(), now in 0u64..400_000) {
                let mut s = base.clone();
                s.apply(&Event::Tick { now_ms: now });
                for (before, after) in base.activity.iter().zip(&s.activity) {
                    if before.state == Activity::Asleep {
                        prop_assert_eq!(after.state, Activity::Asleep);
                    }
                }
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

            // Debug output must not depend on either body at all.
            #[test]
            fn debug_of_an_edit_shows_neither_body(e in arb_edit()) {
                let bare = Edit { old: Default::default(), new: Default::default(), ..e.clone() };
                prop_assert_eq!(format!("{e:?}"), format!("{bare:?}"));
                let (mut with, mut without) = (Snapshot::default(), Snapshot::default());
                with.apply(&Event::Edit(e.clone()));
                without.apply(&Event::Edit(bare.clone()));
                prop_assert_eq!(format!("{with:#?}"), format!("{without:#?}"));
                prop_assert_eq!(
                    format!("{:#?}", Event::Edit(e)),
                    format!("{:#?}", Event::Edit(bare))
                );
            }

            #[test]
            fn snapshot_json_roundtrips(s in arb_snapshot()) {
                let j = serde_json::to_string(&s).unwrap();
                prop_assert_eq!(serde_json::from_str::<Snapshot>(&j).unwrap(), s);
            }
        }
    }
}
