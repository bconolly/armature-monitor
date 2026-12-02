//! Per-frame animation state for the crab scene: when each crab woke and when each beam began,
//! turned into curve values by the pure curves in `monitor_core::anim`. No clock, no GPU: the
//! caller passes the time in, so native tests drive it with plain numbers.

use monitor_core::anim::{flow_phase, progress, Curve};
use monitor_core::scene::AgentState;

/// How far one crab's animations have run. Asleep crabs sit still: `hop` 1, `glow` 0.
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

/// The animation values for one frame. Missing entries read as settled, so a frame built without
/// a tracker (and every frame under reduced motion) shows the end state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameAnim {
    pub reduced: bool,
    pub crabs: Vec<CrabAnim>,
    pub beams: Vec<BeamAnim>,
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

    /// Beam `n`, counting writing crabs in scene order.
    pub fn beam(&self, n: usize) -> BeamAnim {
        self.beams.get(n).copied().unwrap_or(SETTLED_BEAM)
    }
}

/// Remembers when each crab last woke and when each writer last began, by scene index.
#[derive(Debug, Default)]
pub struct Tracker {
    awake_since: Vec<Option<f64>>,
    writing_since: Vec<Option<f64>>,
}

fn stamp(slots: &mut Vec<Option<f64>>, on: impl Iterator<Item = bool>, now: f64) {
    let on: Vec<bool> = on.collect();
    slots.resize(on.len(), None);
    for (slot, on) in slots.iter_mut().zip(on) {
        *slot = match (on, *slot) {
            (true, None) => Some(now),
            (true, kept) => kept,
            (false, _) => None,
        };
    }
}

fn since(t: Option<f64>, now: f64) -> f32 {
    t.map_or(0.0, |t| (now - t).max(0.0) as f32)
}

impl Tracker {
    /// Records the states of the crabs now on screen: a crab that has just woken starts its hop
    /// and glow, a crab that has just begun writing starts its beam.
    pub fn update(&mut self, states: &[AgentState], now_ms: f64) {
        stamp(
            &mut self.awake_since,
            states.iter().map(|s| *s != AgentState::Asleep),
            now_ms,
        );
        let writing = states.iter().map(|s| *s == AgentState::Writing);
        // Beams are indexed by writer, so key the clock by crab index and read it back in order.
        stamp(&mut self.writing_since, writing, now_ms);
    }

    pub fn sample(&self, states: &[AgentState], now_ms: f64, reduced: bool) -> FrameAnim {
        let crabs = states
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if *s == AgentState::Asleep {
                    return CrabAnim {
                        hop: 1.0,
                        glow: 0.0,
                    };
                }
                let t = since(self.awake_since.get(i).copied().flatten(), now_ms);
                CrabAnim {
                    hop: progress(Curve::Hop, t, reduced),
                    glow: progress(Curve::Glow, t, reduced),
                }
            })
            .collect();
        let beams = states
            .iter()
            .enumerate()
            .filter(|(_, s)| **s == AgentState::Writing)
            .map(|(i, _)| {
                let t = since(self.writing_since.get(i).copied().flatten(), now_ms);
                BeamAnim {
                    reveal: progress(Curve::Reveal, t, reduced),
                    phase: flow_phase(now_ms as f32, reduced),
                }
            })
            .collect();
        FrameAnim {
            reduced,
            crabs,
            beams,
        }
    }

    /// True while another frame will look different: a curve still running, or a beam flowing.
    /// Never true under reduced motion, so an idle or reduced page schedules no frames.
    pub fn animating(&self, states: &[AgentState], now_ms: f64, reduced: bool) -> bool {
        if reduced {
            return false;
        }
        let a = self.sample(states, now_ms, false);
        a.crabs
            .iter()
            .zip(states)
            .any(|(c, s)| *s != AgentState::Asleep && (c.hop < 1.0 || c.glow < 1.0))
            || !a.beams.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use AgentState::*;

    #[test]
    fn a_woken_crab_hops_and_glows_from_zero_to_one() {
        let mut t = Tracker::default();
        t.update(&[Asleep], 0.0);
        t.update(&[Working], 1000.0);
        let start = t.sample(&[Working], 1000.0, false).crabs[0];
        assert_eq!((start.hop, start.glow), (0.0, 0.0));
        let end = t.sample(&[Working], 1000.0 + 5000.0, false).crabs[0];
        assert_eq!((end.hop, end.glow), (1.0, 1.0));
    }

    #[test]
    fn a_sleeper_is_still_and_unlit_and_rewaking_restarts_the_hop() {
        let mut t = Tracker::default();
        t.update(&[Working], 0.0);
        assert_eq!(
            t.sample(&[Asleep], 9999.0, false).crabs[0],
            CrabAnim {
                hop: 1.0,
                glow: 0.0
            }
        );
        t.update(&[Asleep], 5000.0);
        t.update(&[Working], 6000.0);
        assert_eq!(t.sample(&[Working], 6000.0, false).crabs[0].hop, 0.0);
    }

    #[test]
    fn reduced_motion_is_settled_at_once_and_needs_no_frames() {
        let mut t = Tracker::default();
        t.update(&[Writing], 100.0);
        let a = t.sample(&[Writing], 100.0, true);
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
        assert!(!t.animating(&[Writing], 100.0, true));
    }

    #[test]
    fn frames_continue_while_a_beam_flows_and_stop_when_all_settles() {
        let mut t = Tracker::default();
        t.update(&[Writing, Asleep], 0.0);
        assert!(
            t.animating(&[Writing, Asleep], 60_000.0, false),
            "beams flow forever"
        );
        t.update(&[Working, Working], 60_000.0);
        assert!(
            t.animating(&[Working, Working], 60_000.0, false),
            "crab 1 just woke"
        );
        assert!(!t.animating(&[Working, Working], 70_000.0, false));
        assert!(!t.animating(&[], 0.0, false));
    }

    #[test]
    fn beams_follow_writers_in_scene_order() {
        let mut t = Tracker::default();
        t.update(&[Working, Writing], 0.0);
        t.update(&[Writing, Writing], 1000.0);
        let a = t.sample(&[Writing, Writing], 1000.0, false);
        assert_eq!(a.beams.len(), 2);
        assert_eq!(a.beams[0].reveal, 0.0, "crab 0 began writing just now");
        assert!(
            a.beams[1].reveal > 0.9,
            "crab 1 has been writing for a second"
        );
    }

    proptest! {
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
                t.update(&states, now);
                let a = t.sample(&states, now, reduced);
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
                    prop_assert!(!t.animating(&states, now, true));
                }
            }
        }
    }
}
