//! Per-frame animation state for the crab scene: when each crab woke, when each beam began and
//! who spawned whom, turned into curve values and poses by the pure curves in
//! `monitor_core::anim`. No clock, no GPU: the caller passes the time in, so native tests drive
//! it with plain numbers.

use super::{key_of, CrabSpec};
use monitor_core::anim::{flow_phase, pose, progress, sleeping_pose, Curve, Pose};
use monitor_core::ingest::extract::MAIN_AGENT;
use monitor_core::props::{link_visible, parent_of};
use monitor_core::scene::AgentState;
use monitor_core::ActivityKind;
use std::collections::HashMap;

/// How far one crab's one-shot animations have run. Asleep crabs have `hop` 1 and `glow` 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrabAnim {
    pub hop: f32,
    pub glow: f32,
}

/// How much of a beam is drawn (0 to 1) and where its dashes are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeamAnim {
    pub reveal: f32,
    pub phase: f32,
}

const SETTLED_BEAM: BeamAnim = BeamAnim {
    reveal: 1.0,
    phase: 0.0,
};

/// The link from the crab that spawned another, both by scene order, and where its dashes are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinkAnim {
    pub parent: usize,
    pub child: usize,
    pub phase: f32,
}

/// The animation values for one frame. Missing entries read as settled, so a frame built without
/// a tracker (and every frame under reduced motion) shows the end state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameAnim {
    pub reduced: bool,
    pub crabs: Vec<CrabAnim>,
    /// Where each crab is in its loop, in scene order.
    pub poses: Vec<Pose>,
    pub beams: Vec<BeamAnim>,
    /// Spawns young enough to still show who they came from.
    pub links: Vec<LinkAnim>,
}

impl FrameAnim {
    pub fn settled() -> Self {
        Self::default()
    }

    /// Crab `i` (scene order). `asleep` decides the settled glow.
    pub fn crab(&self, i: usize, asleep: bool) -> CrabAnim {
        self.crabs.get(i).copied().unwrap_or(CrabAnim {
            hop: 1.0,
            glow: if asleep { 0.0 } else { 1.0 },
        })
    }

    /// The pose of crab `i` (scene order).
    pub fn pose(&self, i: usize) -> Pose {
        self.poses.get(i).copied().unwrap_or_default()
    }

    /// Beam `n`, counting writing crabs in scene order.
    pub fn beam(&self, n: usize) -> BeamAnim {
        self.beams.get(n).copied().unwrap_or(SETTLED_BEAM)
    }
}

/// The server ticks every second. Past this with no news the feed has stalled, and looping on
/// would show an agent busy with no evidence of it.
pub const STALE_MS: f64 = 3_500.0;
/// Spreads the loops of different crabs so they do not move as one.
const SPREAD_MS: u64 = 10_000;

/// A crab that came up while the page was watching: when, and the key of the crab that spawned
/// it once that is known.
#[derive(Debug, Clone, Copy)]
struct Spawn {
    at: f64,
    parent: Option<u64>,
}

/// When one crab last woke and last began writing, and its spawn while that is still young.
#[derive(Debug, Clone, Copy, Default)]
struct Clock {
    awake_since: Option<f64>,
    writing_since: Option<f64>,
    spawn: Option<Spawn>,
}

/// Remembers each crab's clocks by its key, so they follow it when the scene reorders.
#[derive(Debug, Default)]
pub struct Tracker {
    clocks: HashMap<u64, Clock>,
    updated_ms: Option<f64>,
}

fn since(t: Option<f64>, now: f64) -> f32 {
    t.map_or(0.0, |t| (now - t).max(0.0) as f32)
}

impl Tracker {
    /// Records the crabs now on screen: one that has just woken starts its hop and glow, one
    /// that has just begun writing starts its beam. Crabs no longer on screen are forgotten.
    ///
    /// The server does not say who spawned whom, so it is inferred: an agent other than the
    /// main one that wakes while the page is watching was spawned by the one other crab that is
    /// delegating. The page is watching only if its last look is no older than [`STALE_MS`]:
    /// the first look, the first after a gap and the first after the clock steps back say
    /// nothing about when anyone woke.
    pub fn update(&mut self, specs: &[CrabSpec], now_ms: f64) {
        let last = self.updated_ms.replace(now_ms);
        let watching = last.is_some_and(|t| (0.0..=STALE_MS).contains(&(now_ms - t)));
        let delegating: Vec<bool> = specs
            .iter()
            .map(|s| s.state != AgentState::Asleep && s.kind == ActivityKind::Delegating)
            .collect();
        let main = key_of(MAIN_AGENT);
        let mut clocks = HashMap::with_capacity(specs.len());
        for (n, s) in specs.iter().enumerate() {
            let old = self.clock(s.key);
            let awake = s.state != AgentState::Asleep;
            let start = |on: bool, kept: Option<f64>| on.then(|| kept.unwrap_or(now_ms));
            let woke = awake && old.awake_since.is_none();
            let born = (woke && watching && s.key != main).then_some(Spawn {
                at: now_ms,
                parent: None,
            });
            let spawn = old
                .spawn
                .filter(|_| awake)
                .or(born)
                .filter(|sp| link_visible(now_ms - sp.at))
                .map(|sp| Spawn {
                    parent: sp
                        .parent
                        .or_else(|| parent_of(n, &delegating).map(|p| specs[p].key)),
                    ..sp
                });
            clocks.insert(
                s.key,
                Clock {
                    awake_since: start(awake, old.awake_since),
                    writing_since: start(s.state == AgentState::Writing, old.writing_since),
                    spawn,
                },
            );
        }
        self.clocks = clocks;
    }

    /// The links still young enough to draw. A stalled feed shows none: it can no longer say
    /// how old a spawn is.
    fn links(&self, specs: &[CrabSpec], now_ms: f64, still: bool) -> Vec<LinkAnim> {
        if self.stalled(now_ms) {
            return Vec::new();
        }
        specs
            .iter()
            .enumerate()
            .filter_map(|(child, s)| {
                let spawn = self.clock(s.key).spawn?;
                let parent = specs.iter().position(|p| Some(p.key) == spawn.parent)?;
                link_visible(now_ms - spawn.at).then(|| LinkAnim {
                    parent,
                    child,
                    phase: flow_phase(now_ms, still),
                })
            })
            .collect()
    }

    fn stalled(&self, now_ms: f64) -> bool {
        self.updated_ms.is_some_and(|t| now_ms - t > STALE_MS)
    }

    fn clock(&self, key: u64) -> Clock {
        self.clocks.get(&key).copied().unwrap_or_default()
    }

    /// The frame at `now_ms`. Under reduced motion, or once the feed has stalled, every loop
    /// is at rest.
    pub fn sample(&self, specs: &[CrabSpec], now_ms: f64, reduced: bool) -> FrameAnim {
        let still = reduced || self.stalled(now_ms);
        let crabs = specs
            .iter()
            .map(|s| {
                if s.state == AgentState::Asleep {
                    return CrabAnim {
                        hop: 1.0,
                        glow: 0.0,
                    };
                }
                let t = since(self.clock(s.key).awake_since, now_ms);
                CrabAnim {
                    hop: progress(Curve::Hop, t, reduced),
                    glow: progress(Curve::Glow, t, reduced),
                }
            })
            .collect();
        let poses = specs
            .iter()
            .map(|s| {
                let t = now_ms + (s.key % SPREAD_MS) as f64;
                if s.state == AgentState::Asleep {
                    sleeping_pose(t, still)
                } else {
                    pose(s.kind, t, still)
                }
            })
            .collect();
        let beams = specs
            .iter()
            .filter(|s| s.state == AgentState::Writing)
            .map(|s| {
                let t = since(self.clock(s.key).writing_since, now_ms);
                BeamAnim {
                    reveal: progress(Curve::Reveal, t, reduced),
                    phase: flow_phase(now_ms, still),
                }
            })
            .collect();
        FrameAnim {
            reduced,
            crabs,
            poses,
            beams,
            links: self.links(specs, now_ms, still),
        }
    }

    /// True while another frame will look different: any crab on screen loops. Never true
    /// under reduced motion or a stalled feed, so those pages schedule no frames.
    pub fn animating(&self, specs: &[CrabSpec], now_ms: f64, reduced: bool) -> bool {
        !reduced && !specs.is_empty() && !self.stalled(now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::super::key_of;
    use super::*;
    use monitor_core::anim::{rest_pose, FLOW_PERIOD_MS};
    use monitor_core::ingest::extract::MAIN_AGENT;
    use monitor_core::persona::persona_for;
    use monitor_core::props::SPAWN_LINK_MS;
    use proptest::prelude::*;
    use AgentState::*;

    /// Crabs keyed by their place, all idle.
    fn crabs(states: &[AgentState]) -> Vec<CrabSpec> {
        states
            .iter()
            .enumerate()
            .map(|(i, s)| crab(i as u64, *s, ActivityKind::Idle))
            .collect()
    }

    #[test]
    fn crabs_with_different_keys_do_not_bob_as_one() {
        let specs = crabs(&[Working, Working]);
        let frame = Tracker::default().sample(&specs, 1_000.0, false);
        assert_ne!(frame.pose(0).bob_px, frame.pose(1).bob_px);
    }

    /// A delegating parent, key 1, and the crab of key 2 in `state`.
    fn family(state: AgentState) -> [CrabSpec; 2] {
        [
            crab(1, Working, ActivityKind::Delegating),
            crab(2, state, ActivityKind::Idle),
        ]
    }

    fn links(t: &Tracker, specs: &[CrabSpec], now_ms: f64, reduced: bool) -> Vec<(usize, usize)> {
        let frame = t.sample(specs, now_ms, reduced);
        frame.links.iter().map(|l| (l.parent, l.child)).collect()
    }

    #[test]
    fn a_crab_that_wakes_while_another_delegates_is_linked_to_it_for_six_seconds() {
        for before in [&family(Asleep)[..], &family(Asleep)[..1]] {
            let mut t = Tracker::default();
            t.update(before, 0.0);
            let after = family(Working);
            t.update(&after, 1_000.0);
            assert_eq!(links(&t, &after, 1_000.0, false), [(0, 1)]);
            t.update(&after, 6_999.0);
            assert_eq!(
                links(&t, &after, 6_999.0, true),
                [(0, 1)],
                "drawn when still too"
            );
            t.update(&after, 7_000.0);
            assert!(links(&t, &after, 7_000.0, false).is_empty());
        }
    }

    #[test]
    fn a_parent_that_shows_delegating_late_is_still_linked() {
        let mut t = Tracker::default();
        let mut specs = family(Working);
        specs[0].kind = ActivityKind::Thinking;
        t.update(&specs[..1], 0.0);
        t.update(&specs, 1_000.0);
        assert!(links(&t, &specs, 1_000.0, false).is_empty());
        specs[0].kind = ActivityKind::Delegating;
        t.update(&specs, 2_000.0);
        assert_eq!(links(&t, &specs, 2_000.0, false), [(0, 1)]);
    }

    #[test]
    fn a_stalled_feed_shows_no_link() {
        let mut t = Tracker::default();
        t.update(&family(Working)[..1], 0.0);
        let specs = family(Working);
        t.update(&specs, 1_000.0);
        let late = 1_000.0 + STALE_MS + 1.0;
        assert!(links(&t, &specs, late, false).is_empty());
    }

    #[test]
    fn no_link_on_the_first_look_for_the_main_agent_or_for_a_crab_already_awake() {
        let specs = family(Working);
        let mut t = Tracker::default();
        t.update(&specs, 0.0);
        assert!(links(&t, &specs, 0.0, false).is_empty(), "first look");
        t.update(&specs, 1_000.0);
        assert!(
            links(&t, &specs, 1_000.0, false).is_empty(),
            "already awake"
        );

        let mut main = family(Working);
        main[1].key = key_of(MAIN_AGENT);
        let mut t = Tracker::default();
        t.update(&main[..1], 0.0);
        t.update(&main, 1_000.0);
        assert!(
            links(&t, &main, 1_000.0, false).is_empty(),
            "main is never spawned"
        );
    }

    #[test]
    fn a_crab_that_woke_during_a_gap_in_the_feed_is_not_linked() {
        for (gap, want) in [
            (STALE_MS, vec![(0, 1)]),
            (STALE_MS + 1.0, vec![]),
            (20_000.0, vec![]),
        ] {
            let mut t = Tracker::default();
            t.update(&family(Working)[..1], 0.0);
            let specs = family(Working);
            t.update(&specs, gap);
            assert_eq!(links(&t, &specs, gap, false), want, "after {gap} ms");
            t.update(&specs, gap + 1_000.0);
            assert_eq!(links(&t, &specs, gap + 1_000.0, false), want);
        }
    }

    #[test]
    fn a_clock_that_steps_back_starts_no_link_and_the_next_step_is_watched() {
        let mut t = Tracker::default();
        t.update(&family(Asleep), 10_000.0);
        let specs = family(Working);
        t.update(&specs, 9_000.0);
        assert!(links(&t, &specs, 9_000.0, false).is_empty());
        t.update(&family(Asleep), 9_500.0);
        t.update(&specs, 10_000.0);
        assert_eq!(links(&t, &specs, 10_000.0, false), [(0, 1)]);
    }

    fn crab(key: u64, state: AgentState, kind: ActivityKind) -> CrabSpec {
        CrabSpec {
            look: persona_for(""),
            state,
            key,
            kind,
        }
    }

    #[test]
    fn a_woken_crab_hops_and_glows_from_zero_to_one() {
        let mut t = Tracker::default();
        t.update(&crabs(&[Asleep]), 0.0);
        t.update(&crabs(&[Working]), 1000.0);
        let start = t.sample(&crabs(&[Working]), 1000.0, false).crabs[0];
        assert_eq!((start.hop, start.glow), (0.0, 0.0));
        let end = t.sample(&crabs(&[Working]), 1000.0 + 5000.0, false).crabs[0];
        assert_eq!((end.hop, end.glow), (1.0, 1.0));
    }

    #[test]
    fn a_sleeper_is_still_and_unlit_and_rewaking_restarts_the_hop() {
        let mut t = Tracker::default();
        t.update(&crabs(&[Working]), 0.0);
        assert_eq!(
            t.sample(&crabs(&[Asleep]), 9999.0, false).crabs[0],
            CrabAnim {
                hop: 1.0,
                glow: 0.0
            }
        );
        t.update(&crabs(&[Asleep]), 5000.0);
        t.update(&crabs(&[Working]), 6000.0);
        assert_eq!(
            t.sample(&crabs(&[Working]), 6000.0, false).crabs[0].hop,
            0.0
        );
    }

    #[test]
    fn reduced_motion_is_settled_at_once_and_needs_no_frames() {
        let mut t = Tracker::default();
        t.update(&crabs(&[Writing]), 100.0);
        let a = t.sample(&crabs(&[Writing]), 100.0, true);
        assert_eq!(
            a.crabs[0],
            CrabAnim {
                hop: 1.0,
                glow: 1.0
            }
        );
        assert_eq!(
            a.beams[0],
            BeamAnim {
                reveal: 1.0,
                phase: 0.0
            }
        );
        assert!(!t.animating(&crabs(&[Writing]), 100.0, true));
    }

    #[test]
    fn frames_continue_while_crabs_are_on_screen_and_the_feed_is_live() {
        let mut t = Tracker::default();
        for states in [&[Writing, Asleep][..], &[Working, Working], &[Asleep]] {
            t.update(&crabs(states), 60_000.0);
            assert!(t.animating(&crabs(states), 61_000.0, false), "{states:?}");
        }
        t.update(&[], 60_000.0);
        assert!(!t.animating(&[], 60_000.0, false));
    }

    #[test]
    fn a_stalled_feed_rests_every_crab_and_stops_the_loop() {
        let mut t = Tracker::default();
        let on = crabs(&[Writing, Asleep]);
        t.update(&on, 1000.0);
        let late = 1000.0 + STALE_MS + 1.0;
        assert!(!t.animating(&on, late, false));
        let a = t.sample(&on, late, false);
        assert_eq!(a.beams[0], SETTLED_BEAM);
        assert_eq!(a.poses, [Pose::REST, Pose::REST]);
        t.update(&on, late);
        assert!(t.animating(&on, late, false), "the next tick resumes");
    }

    #[test]
    fn each_crab_moves_by_its_state_and_kind() {
        let on = [
            crab(0, Working, ActivityKind::Waiting),
            crab(0, Asleep, ActivityKind::Idle),
        ];
        let mut t = Tracker::default();
        t.update(&on, 700.0);
        let a = t.sample(&on, 700.0, false);
        assert_eq!(a.pose(0), pose(ActivityKind::Waiting, 700.0, false));
        assert_eq!(a.pose(1), sleeping_pose(700.0, false));
        let still = t.sample(&on, 700.0, true);
        assert_eq!(still.pose(0), rest_pose(ActivityKind::Waiting));
        assert_eq!(still.pose(1), Pose::REST);
        assert_eq!(FrameAnim::settled().pose(9), Pose::REST);
    }

    #[test]
    fn a_crab_keeps_its_clock_when_the_scene_reorders() {
        let (old, new) = (
            crab(1, Writing, ActivityKind::Idle),
            crab(2, Writing, ActivityKind::Idle),
        );
        let mut t = Tracker::default();
        t.update(&[old], 0.0);
        t.update(&[new, old], 1000.0);
        let a = t.sample(&[new, old], 1000.0, false);
        assert_eq!(a.crabs[0].hop, 0.0, "the newcomer starts from the bench");
        assert_eq!(a.beams[0].reveal, 0.0);
        assert!(a.crabs[1].hop > 0.9 && a.beams[1].reveal > 0.9, "{a:?}");
    }

    #[test]
    fn dashes_do_not_step_on_a_long_running_tab() {
        let now = 1_900_000.0 * FLOW_PERIOD_MS + 14.0;
        let mut t = Tracker::default();
        let on = crabs(&[Writing]);
        t.update(&on, now);
        assert!((t.sample(&on, now, false).beams[0].phase - 0.01).abs() < 1e-5);
    }

    #[test]
    fn beams_follow_writers_in_scene_order() {
        let mut t = Tracker::default();
        t.update(&crabs(&[Working, Writing]), 0.0);
        t.update(&crabs(&[Writing, Writing]), 1000.0);
        let a = t.sample(&crabs(&[Writing, Writing]), 1000.0, false);
        assert_eq!(a.beams.len(), 2);
        assert_eq!(a.beams[0].reveal, 0.0, "crab 0 began writing just now");
        assert!(
            a.beams[1].reveal > 0.9,
            "crab 1 has been writing for a second"
        );
    }

    proptest! {
        /// Over any history, a link is drawn only to a crab that is awake, came up while the
        /// page watched, is not the main one, and did so under six seconds ago.
        #[test]
        fn a_link_is_drawn_only_while_the_spawn_is_under_six_seconds_old(
            steps in prop::collection::vec(
                (
                    prop::collection::vec((any::<bool>(), any::<bool>()), 0..5),
                    // Mostly live ticks, with gaps well past the stall and steps back.
                    prop_oneof![
                        3 => 0.0..STALE_MS,
                        2 => STALE_MS..60_000.0,
                        1 => -10_000.0..0.0,
                    ],
                ),
                1..10,
            ),
            extra in 0.0f64..8_000.0,
        ) {
            let mut t = Tracker::default();
            let mut now = 0.0;
            // By place: when each crab was born, and whether it was awake last time.
            let mut born = [None::<f64>; 5];
            let mut was_awake = [false; 5];
            for (step, (on, dt)) in steps.iter().enumerate() {
                let before = now;
                now += dt;
                let watched = step > 0 && (0.0..=STALE_MS).contains(&(now - before));
                let specs: Vec<CrabSpec> = on.iter().enumerate().map(|(i, (awake, delegating))| {
                    let kind = if *delegating { ActivityKind::Delegating } else { ActivityKind::Idle };
                    let key = if i == 0 { key_of(MAIN_AGENT) } else { i as u64 };
                    crab(key, if *awake { Working } else { Asleep }, kind)
                }).collect();
                t.update(&specs, now);
                for i in 0..5 {
                    let awake = on.get(i).is_some_and(|c| c.0);
                    if !awake {
                        born[i] = None;
                    } else if !was_awake[i] && watched && i > 0 {
                        born[i] = Some(now);
                    }
                    was_awake[i] = awake;
                }
                let at = now + extra;
                for l in t.sample(&specs, at, false).links {
                    prop_assert!(l.parent != l.child && l.parent < specs.len());
                    let b = born[l.child];
                    prop_assert!(b.is_some_and(|b| at - b < SPAWN_LINK_MS), "born {b:?} at {at}");
                }
            }
        }

        #[test]
        fn samples_are_finite_and_in_range_for_any_history(
            steps in prop::collection::vec((prop::collection::vec(0u8..3, 0..12), 0.0f64..1.0e7), 1..8),
            reduced in any::<bool>(),
        ) {
            let to = |v: &[u8]| -> Vec<AgentState> {
                v.iter().map(|n| [Asleep, Working, Writing][*n as usize]).collect()
            };
            let mut t = Tracker::default();
            let mut now = 0.0;
            for (v, dt) in &steps {
                now += dt;
                let states = to(v);
                let on = crabs(&states);
                t.update(&on, now);
                let a = t.sample(&on, now, reduced);
                prop_assert_eq!(a.poses.len(), on.len());
                prop_assert_eq!(a.crabs.len(), states.len());
                for c in &a.crabs {
                    prop_assert!((0.0..=1.0).contains(&c.hop) && (0.0..=1.0).contains(&c.glow));
                }
                for b in &a.beams {
                    prop_assert!((0.0..=1.0).contains(&b.reveal) && (0.0..1.0).contains(&b.phase));
                }
                if reduced {
                    let end = |s: &AgentState| if *s == Asleep { 0.0 } else { 1.0 };
                    prop_assert!(a.crabs.iter().zip(&states).all(|(c, s)| c.hop == 1.0 && c.glow == end(s)));
                    prop_assert!(!t.animating(&on, now, true));
                }
            }
        }
    }
}
