//! The crab scene's drawing port. `Renderer` is what the page calls each time the state
//! changes; the real adapter (WebGPU through wgpu) is wasm only, a recording fake serves tests.

pub mod accessory;
pub mod accessory_extra;
pub mod anim;
pub mod beam;
pub mod crab;
#[cfg(target_arch = "wasm32")]
pub mod device;
pub mod prop;
pub mod shaders;
pub mod shelf;
mod space;

use crate::roster::rows;
use anim::{FrameAnim, Tracker};
use monitor_core::persona::{persona_for, Persona};
use monitor_core::props::shown_kind;
use monitor_core::scene::{layout, AgentState, Scene};
use monitor_core::{ActivityKind, Snapshot};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// The most crabs drawn. The snapshot holds up to this many agent records and as many
/// activity-only names, so the roster can hold twice this; the cap keeps per-frame work bounded.
pub use monitor_core::MAX_AGENTS;

/// Text of the DOM banner shown when the scene cannot be drawn.
pub const REQUIRED_TEXT: &str = "WebGPU required";

/// Why the scene cannot be drawn. All three show the same banner; they stay apart so a test (or
/// a developer) can tell the failure shapes from one another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// `navigator.gpu` is missing.
    NoWebGpu,
    /// `navigator.gpu` exists but `requestAdapter()` gave nothing (for instance `--disable-gpu`).
    NoAdapter,
    /// An adapter exists but `requestDevice()` was rejected, or the surface could not be made.
    NoDevice,
}

/// One crab to draw: the agent's look, whether it is awake and what it is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrabSpec {
    pub look: Persona,
    pub state: AgentState,
    /// Stays with the agent however the scene is ordered. A hash, so no name leaves the roster.
    pub key: u64,
    pub kind: ActivityKind,
}

/// How long ago `name` last edited. `None` without an edit or a snapshot clock: a beam needs a
/// time to end by.
fn edit_age(snap: &Snapshot, name: &str) -> Option<u64> {
    let now = snap.now_ms?;
    let by_name = snap.recent_edits.iter();
    by_name
        .filter(|e| e.agent.as_deref() == Some(name))
        .map(|e| now.saturating_sub(e.ts_ms))
        .min()
}

fn key_of(name: &str) -> u64 {
    nth_key(name, 0)
}

/// The key of the `n`th crab of one name, so records that share a name keep their own clocks.
fn nth_key(name: &str, n: usize) -> u64 {
    let mut h = DefaultHasher::new();
    name.hash(&mut h);
    if n > 0 {
        n.hash(&mut h);
    }
    h.finish()
}

/// What an awake `name` shows.
fn kind_of(snap: &Snapshot, name: &str) -> ActivityKind {
    let seen = snap.activity.iter().find(|a| a.name == name);
    let signal = seen.and_then(|a| a.kind_state.as_ref());
    shown_kind(signal.map(|k| k.shown.kind), edit_age(snap, name))
}

/// The crabs for a snapshot, at most [`MAX_AGENTS`], in roster order. Names never reach the
/// renderer: only the persona, state, kind and a hash of the name leave here.
pub fn crab_specs(snap: &Snapshot) -> Vec<CrabSpec> {
    let rows = rows(snap);
    rows.iter()
        .enumerate()
        .take(MAX_AGENTS)
        .map(|(i, r)| {
            let kind = match r.state {
                "working" | "reviewing" => Some(kind_of(snap, &r.name)),
                _ => None,
            };
            CrabSpec {
                look: persona_for(&r.name),
                state: match kind {
                    Some(ActivityKind::Editing) => AgentState::Writing,
                    Some(_) => AgentState::Working,
                    None => AgentState::Asleep,
                },
                key: nth_key(
                    &r.name,
                    rows[..i].iter().filter(|o| o.name == r.name).count(),
                ),
                kind: kind.unwrap_or_default(),
            }
        })
        .collect()
}

/// Everything the renderer needs for one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameView {
    pub width: f32,
    pub height: f32,
    pub scene: Scene,
    pub instances: Vec<crab::Instance>,
    /// Beams and spawn links, never more than [`beam::MAX_SEGMENTS`].
    pub beams: Vec<beam::Segment>,
    /// At most one per crab.
    pub props: Vec<prop::Instance>,
    pub shelf: shelf::Quad,
}

impl FrameView {
    /// The settled scene: no animation in progress.
    pub fn build(width: f32, height: f32, specs: &[CrabSpec]) -> Self {
        Self::build_at(width, height, specs, &FrameAnim::settled())
    }

    pub fn build_at(width: f32, height: f32, specs: &[CrabSpec], anim: &FrameAnim) -> Self {
        let states: Vec<AgentState> = specs.iter().take(MAX_AGENTS).map(|s| s.state).collect();
        let looks: Vec<Persona> = specs.iter().take(MAX_AGENTS).map(|s| s.look).collect();
        let kinds: Vec<ActivityKind> = specs.iter().take(MAX_AGENTS).map(|s| s.kind).collect();
        let scene = layout(width, height, (width, 0.0), &states);
        let props = prop::instances(&scene, &kinds, width, height, anim);
        let instances = crab::instances_at(&scene, &looks, width, height, anim);
        let beams = beam::segments(&scene, &looks, width, height, anim);
        let shelf = shelf::quad(&scene, width, height);
        Self {
            width,
            height,
            scene,
            instances,
            beams,
            props,
            shelf,
        }
    }
}

pub trait Renderer {
    fn frame(&mut self, view: &FrameView);
}

/// Records frames instead of drawing them.
#[derive(Debug, Default)]
pub struct NoopRenderer {
    pub frames: Vec<FrameView>,
}

impl Renderer for NoopRenderer {
    fn frame(&mut self, view: &FrameView) {
        self.frames.push(view.clone());
    }
}

/// The init decision, kept apart from the browser so both no-GPU shapes are tested natively.
/// `api_present` is whether `navigator.gpu` exists; `adapter` and `device` are the two async
/// requests. Nothing is requested when the API is missing. Adapter and device failures (a null
/// adapter, a rejection) are both folded into [`Unavailable`]; the error values are dropped
/// unread, so adapter details are never logged or sent anywhere.
pub async fn acquire<A, D, EA, ED, FA, FD>(
    api_present: bool,
    adapter: impl FnOnce() -> FA,
    device: impl FnOnce(A) -> FD,
) -> Result<D, Unavailable>
where
    FA: std::future::Future<Output = Result<A, EA>>,
    FD: std::future::Future<Output = Result<D, ED>>,
{
    if !api_present {
        return Err(Unavailable::NoWebGpu);
    }
    let adapter = adapter().await.map_err(|_| Unavailable::NoAdapter)?;
    device(adapter).await.map_err(|_| Unavailable::NoDevice)
}

/// Canvas size in pixels; the page scales it with CSS.
pub const CANVAS_W: u32 = 960;
pub const CANVAS_H: u32 = 360;

/// Holds the latest crabs so a renderer that finishes starting after the first snapshot still
/// draws it. Draws on a change, and on each tick while an animation runs.
pub struct Stage<R: Renderer> {
    renderer: Option<R>,
    specs: Vec<CrabSpec>,
    tracker: Tracker,
    now_ms: f64,
    reduced: bool,
    /// Set by the page while its frame loop is scheduled, so only one runs.
    pub looping: bool,
}

impl<R: Renderer> Default for Stage<R> {
    fn default() -> Self {
        Self {
            renderer: None,
            specs: Vec::new(),
            tracker: Tracker::default(),
            now_ms: 0.0,
            reduced: false,
            looping: false,
        }
    }
}

impl<R: Renderer> Stage<R> {
    /// Takes `prefers-reduced-motion`: with it set every animation is at its end value.
    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
    }

    pub fn set_specs(&mut self, specs: Vec<CrabSpec>) {
        self.set_specs_at(specs, self.now_ms);
    }

    pub fn set_specs_at(&mut self, specs: Vec<CrabSpec>, now_ms: f64) {
        self.specs = specs;
        self.now_ms = now_ms;
        self.tracker.update(shown(&self.specs), now_ms);
        self.redraw();
    }

    pub fn attach(&mut self, renderer: R) {
        self.renderer = Some(renderer);
        self.redraw();
    }

    /// Records whether the browser took the page's request for a frame. A refused one leaves
    /// no loop running, so the next change can start one.
    pub fn frame_requested(&mut self, accepted: bool) -> bool {
        self.looping = accepted;
        accepted
    }

    /// Draws the frame for `now_ms`; true while another frame will look different.
    pub fn tick(&mut self, now_ms: f64) -> bool {
        self.now_ms = now_ms;
        self.redraw();
        self.animating()
    }

    pub fn animating(&self) -> bool {
        self.renderer.is_some()
            && self
                .tracker
                .animating(shown(&self.specs), self.now_ms, self.reduced)
    }

    pub fn renderer(&self) -> Option<&R> {
        self.renderer.as_ref()
    }

    fn redraw(&mut self) {
        let anim = self
            .tracker
            .sample(shown(&self.specs), self.now_ms, self.reduced);
        if let Some(r) = self.renderer.as_mut() {
            r.frame(&FrameView::build_at(
                CANVAS_W as f32,
                CANVAS_H as f32,
                &self.specs,
                &anim,
            ));
        }
    }
}

/// The crabs that are drawn. Borrows only the list, so the tracker can be updated beside it.
fn shown(specs: &[CrabSpec]) -> &[CrabSpec] {
    &specs[..specs.len().min(MAX_AGENTS)]
}

/// Shows the banner in `host`, as text. The canvas is never created on this path.
pub fn show_unavailable<D: crate::Dom>(dom: &D, host: &D::Node, _why: Unavailable) {
    dom.clear(host);
    let p = dom.create("p");
    dom.set_attr(&p, "role", "alert");
    dom.set_text(&p, REQUIRED_TEXT);
    dom.append(host, p);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeDom;
    use monitor_core::props::{prop_for, Prop};
    use monitor_core::{AgentState as AS, AgentStatus, Event};
    use proptest::prelude::*;
    use std::cell::Cell;
    use std::future::{ready, Future};
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(f: F) -> F::Output {
        let mut f = pin!(f);
        match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("test future must not suspend"),
        }
    }

    #[test]
    fn missing_navigator_gpu_is_unavailable_and_asks_for_nothing() {
        let asked = Cell::new(false);
        let r: Result<(), _> = block_on(acquire(
            false,
            || {
                asked.set(true);
                ready(Ok::<(), ()>(()))
            },
            |()| ready(Ok::<(), ()>(())),
        ));
        assert_eq!(r, Err(Unavailable::NoWebGpu));
        assert!(!asked.get());
    }

    #[test]
    fn null_adapter_with_gpu_present_is_unavailable() {
        let r = block_on(acquire(
            true,
            || ready(Err::<(), _>("no adapter")),
            |()| ready(Ok::<(), ()>(())),
        ));
        assert_eq!(r, Err(Unavailable::NoAdapter));
    }

    #[test]
    fn rejected_device_is_unavailable() {
        let r = block_on(acquire(
            true,
            || ready(Ok::<_, ()>(1)),
            |_| ready(Err::<(), _>("rejected")),
        ));
        assert_eq!(r, Err(Unavailable::NoDevice));
    }

    #[test]
    fn working_gpu_hands_back_the_device() {
        let r = block_on(acquire(
            true,
            || ready(Ok::<_, ()>(2)),
            |a| ready(Ok::<_, ()>(a * 10)),
        ));
        assert_eq!(r, Ok(20));
    }

    #[test]
    fn banner_is_one_alert_with_plain_text_and_no_canvas() {
        let dom = FakeDom::with_containers();
        show_unavailable(&dom, &0, Unavailable::NoAdapter);
        let kids = dom.children_of(0);
        assert_eq!(kids.len(), 1);
        assert_eq!(dom.attr_of(kids[0], "role").as_deref(), Some("alert"));
        assert_eq!(dom.texts()[kids[0]], "WebGPU required");
        assert!(!dom.tags().iter().any(|t| t == "canvas"));
    }

    fn spec(name: &str, state: AgentState) -> CrabSpec {
        CrabSpec {
            look: persona_for(name),
            state,
            key: key_of(name),
            kind: ActivityKind::Idle,
        }
    }

    #[test]
    fn noop_renderer_records_each_frame() {
        let mut r = NoopRenderer::default();
        let spec = spec("developer", AgentState::Working);
        let a = FrameView::build(800.0, 600.0, &[spec]);
        r.frame(&a);
        r.frame(&FrameView::build(800.0, 600.0, &[]));
        assert_eq!(r.frames.len(), 2);
        assert_eq!(r.frames[0], a);
        assert!(r.frames[1].instances.is_empty());
    }

    #[test]
    fn stage_draws_the_latest_crabs_once_a_renderer_attaches() {
        let spec = spec("judge", AgentState::Working);
        let mut stage = Stage::<NoopRenderer>::default();
        stage.set_specs(vec![spec]);
        assert!(stage.renderer().is_none());
        stage.attach(NoopRenderer::default());
        let frames = &stage.renderer().unwrap().frames;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].instances.len(), 1);
        stage.set_specs(vec![spec, spec]);
        assert_eq!(stage.renderer().unwrap().frames.len(), 2);
        assert_eq!(stage.renderer().unwrap().frames[1].instances.len(), 2);
    }

    #[test]
    fn a_refused_frame_request_frees_the_loop_to_start_again() {
        let mut stage = Stage::<NoopRenderer> {
            looping: true,
            ..Stage::default()
        };
        assert!(stage.frame_requested(true) && stage.looping);
        assert!(!stage.frame_requested(false) && !stage.looping);
    }

    fn snap_with_agents(n: usize) -> Snapshot {
        let mut s = Snapshot::default();
        for i in 0..n {
            s.apply(&Event::Agent(AS {
                id: format!("a{i}"),
                name: format!("agent-{i}"),
                parent: None,
                status: AgentStatus::Active,
                last_tool: None,
                kind: Default::default(),
                detail: None,
            }));
        }
        s
    }

    #[test]
    fn agent_count_is_capped_before_layout() {
        let mut s = snap_with_agents(MAX_AGENTS);
        s.activity = (0..MAX_AGENTS)
            .map(|i| monitor_core::AgentActivity {
                name: format!("seen-{i}"),
                state: monitor_core::Activity::Working,
                last_ms: None,
                last_tool: None,
                kind_state: None,
            })
            .collect();
        assert_eq!(rows(&s).len(), 2 * MAX_AGENTS, "roster alone is not capped");
        assert_eq!(crab_specs(&s).len(), MAX_AGENTS);
        let many = vec![spec("", AgentState::Asleep); 500];
        assert_eq!(
            FrameView::build(800.0, 600.0, &many).instances.len(),
            MAX_AGENTS
        );
    }

    fn edit(agent: &str, ts_ms: u64) -> monitor_core::Edit {
        monitor_core::Edit {
            source: monitor_core::EditSource::Transcript,
            id: format!("{agent}{ts_ms}"),
            path: "src/x.rs".into(),
            agent: Some(agent.into()),
            old: Default::default(),
            new: Default::default(),
            ts_ms,
        }
    }

    fn states_of(
        agents: &[(&str, AgentStatus)],
        act: &[(&str, monitor_core::Activity)],
        edits: Vec<monitor_core::Edit>,
        now_ms: Option<u64>,
    ) -> Vec<AgentState> {
        let mut s = Snapshot::default();
        for (n, status) in agents {
            s.apply(&Event::Agent(AS {
                id: (*n).into(),
                name: (*n).into(),
                parent: None,
                status: *status,
                last_tool: None,
                kind: Default::default(),
                detail: None,
            }));
        }
        s.activity = act
            .iter()
            .map(|(n, state)| monitor_core::AgentActivity {
                name: (*n).into(),
                state: *state,
                last_ms: None,
                last_tool: None,
                kind_state: None,
            })
            .collect();
        s.recent_edits = edits;
        s.now_ms = now_ms;
        crab_specs(&s).iter().map(|c| c.state).collect()
    }

    const AGENTS: [(&str, AgentStatus); 6] = [
        ("w", AgentStatus::Active),
        ("r", AgentStatus::Active),
        ("a", AgentStatus::Idle),
        ("d", AgentStatus::Done),
        ("e", AgentStatus::Active),
        ("sleepy", AgentStatus::Idle),
    ];

    fn acts() -> [(&'static str, monitor_core::Activity); 6] {
        use monitor_core::Activity as A;
        [
            ("w", A::Working),
            ("r", A::Reviewing),
            ("a", A::Asleep),
            ("d", A::Working),
            ("e", A::Working),
            ("sleepy", A::Asleep),
        ]
    }

    #[test]
    fn roster_states_map_to_scene_states() {
        use AgentState::*;
        let got = states_of(&AGENTS, &acts(), vec![], Some(100_000));
        assert_eq!(got, [Working, Working, Asleep, Asleep, Working, Asleep]);
    }

    #[test]
    fn an_awake_agent_with_a_fresh_edit_is_writing_and_others_are_not() {
        use AgentState::*;
        let edits = vec![
            edit("e", 98_000),
            edit("d", 99_000),
            edit("sleepy", 99_000),
            edit("w", 10_000),
        ];
        let got = states_of(&AGENTS, &acts(), edits.clone(), Some(100_000));
        assert_eq!(got, [Working, Working, Asleep, Asleep, Writing, Asleep]);
        let late = states_of(&AGENTS, &acts(), edits.clone(), Some(104_001));
        assert_eq!(late[4], Working, "the edit is older than the window");
        let no_clock = states_of(&AGENTS, &acts(), edits, None);
        assert_eq!(no_clock[4], Working);
    }

    #[test]
    fn a_beam_follows_the_editing_kind_and_nothing_else() {
        use ActivityKind::*;
        for kind in ActivityKind::ALL {
            let mut s = snap_with_agents(1);
            s.apply(&Event::Tick { now_ms: 1_000 });
            s.apply(&Event::Activity {
                agent: "agent-0".into(),
                ts_ms: 1_000,
                kind,
                detail: None,
                tool: None,
            });
            s.recent_edits = vec![edit("agent-0", 1_000)];
            let v = FrameView::build(960.0, 360.0, &crab_specs(&s));
            assert_eq!(v.beams.len(), usize::from(kind == Editing), "{kind:?}");
        }
    }

    fn record(s: &mut Snapshot, agent: &str, ts_ms: u64, kind: ActivityKind) {
        s.apply(&Event::Tick { now_ms: ts_ms });
        s.apply(&Event::Activity {
            agent: agent.into(),
            ts_ms,
            kind,
            detail: None,
            tool: None,
        });
    }

    #[test]
    fn a_spawn_seen_in_the_event_stream_is_linked_to_its_parent_until_it_is_six_seconds_old() {
        let mut s = Snapshot::default();
        let mut stage = Stage::<NoopRenderer>::default();
        stage.attach(NoopRenderer::default());
        let mut show = |s: &Snapshot, at: f64| {
            stage.set_specs_at(crab_specs(s), at);
            let frame = stage.renderer().unwrap().frames.last().unwrap();
            (frame.beams.len(), frame.props.len())
        };
        record(&mut s, "main", 1_000, ActivityKind::Delegating);
        assert_eq!(show(&s, 0.0), (0, 1), "the parent and its hatchling");
        record(&mut s, "developer", 2_000, ActivityKind::Running);
        assert_eq!(show(&s, 1_000.0), (1, 2), "the link, and a terminal");
        assert_eq!(show(&s, 6_999.0).0, 1);
        assert_eq!(show(&s, 7_000.0).0, 0);
    }

    #[test]
    fn two_records_with_one_name_still_get_their_own_keys() {
        let mut s = snap_with_agents(2);
        s.agents[1].name = s.agents[0].name.clone();
        let v = crab_specs(&s);
        assert_ne!(v[0].key, v[1].key);
        assert_eq!(
            v[0].key,
            key_of("agent-0"),
            "the first keeps the name's key"
        );
        assert_eq!(v, crab_specs(&s), "keys are stable");
    }

    #[test]
    fn a_crab_carries_its_agents_kind_under_a_key_of_its_own() {
        let mut s = snap_with_agents(2);
        s.apply(&Event::Tick { now_ms: 1_000 });
        let name = s.agents[1].name.clone();
        s.apply(&Event::Activity {
            agent: name,
            ts_ms: 1_000,
            kind: ActivityKind::Running,
            detail: None,
            tool: None,
        });
        let v = crab_specs(&s);
        assert_eq!(v[0].kind, ActivityKind::Idle);
        assert_eq!(v[1].kind, ActivityKind::Running);
        assert_ne!(v[0].key, v[1].key);
        assert_eq!(v, crab_specs(&s), "keys are stable");
    }

    #[test]
    fn one_crab_per_agent_below_the_cap() {
        assert_eq!(crab_specs(&snap_with_agents(5)).len(), 5);
        assert!(crab_specs(&Snapshot::default()).is_empty());
    }

    proptest! {
        /// One prop for every crab that should hold one, of its kind's shape, and one beam for
        /// every editing crab and no other.
        #[test]
        fn a_frame_has_one_prop_per_kind_and_a_beam_only_for_editing(
            kinds in proptest::collection::vec(
                proptest::sample::select(ActivityKind::ALL.to_vec()), 0..12),
        ) {
            let mut s = snap_with_agents(kinds.len());
            for (i, kind) in kinds.iter().enumerate() {
                record(&mut s, &format!("agent-{i}"), 1_000, *kind);
            }
            let v = FrameView::build(960.0, 360.0, &crab_specs(&s));
            // None of these is the main agent, and only that one can be waiting.
            let want: Vec<Prop> = kinds
                .iter()
                .filter(|k| **k != ActivityKind::Waiting)
                .filter_map(|k| prop_for(false, *k))
                .collect();
            let drawn: Vec<f32> = v.props.iter().map(|p| p.look[0]).collect();
            prop_assert_eq!(drawn, want.into_iter().map(super::prop::id).collect::<Vec<_>>());
            let editing = kinds.iter().filter(|k| **k == ActivityKind::Editing).count();
            prop_assert_eq!(v.beams.len(), editing);
        }

        #[test]
        fn frame_never_has_more_than_the_cap(n in 0usize..200) {
            let spec = spec("", AgentState::Working);
            let v = FrameView::build(640.0, 480.0, &vec![spec; n]);
            prop_assert_eq!(v.instances.len(), n.min(MAX_AGENTS));
            prop_assert_eq!(v.scene.crabs.len(), n.min(MAX_AGENTS));
        }
    }
}
