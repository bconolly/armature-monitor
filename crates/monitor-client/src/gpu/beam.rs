//! The lines of the scene, one instance each for the shader: the beam from a writing crab to
//! the code panel, and the link from a crab to one it has just spawned. Pure; only numbers leave this module.

use super::anim::FrameAnim;
use super::MAX_AGENTS;
use monitor_core::palette::{Rgb, SPAWN_LINK};
use monitor_core::persona::Persona;
use monitor_core::props::link;
use monitor_core::scene::{AgentState, Beam, Scene};

/// Floats per beam: line, thickness and animation, colour, dashes (4 each).
pub const FLOATS: usize = 16;
pub const STRIDE: usize = FLOATS * 4;
/// Half the beam's thickness in pixels.
const HALF_WIDTH_PX: f32 = 3.0;
/// Dash length in pixels.
const DASH_PX: f32 = 24.0;
/// The most lines in one frame: a beam and a link for every crab.
pub const MAX_SEGMENTS: usize = 2 * MAX_AGENTS;

/// One beam as the shader reads it. `line` is x0, y0, x1, y1 in clip space; `shape` is the
/// half-thickness vector (clip space), how much of the line is drawn (0 to 1) and the dash
/// phase; `dashes` is the dash count along the full line, 0 for a solid line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub line: [f32; 4],
    pub shape: [f32; 4],
    pub colour: [f32; 4],
    pub dashes: [f32; 4],
}

impl Segment {
    pub fn floats(&self) -> [f32; FLOATS] {
        let mut out = [0.0; FLOATS];
        for (i, part) in [self.line, self.shape, self.colour, self.dashes]
            .iter()
            .enumerate()
        {
            out[i * 4..i * 4 + 4].copy_from_slice(part);
        }
        out
    }
}

pub fn to_bytes(segments: &[Segment]) -> Vec<u8> {
    segments
        .iter()
        .flat_map(|s| s.floats())
        .flat_map(f32::to_ne_bytes)
        .collect()
}

fn channel(c: u8) -> f32 {
    f32::from(c) / 255.0
}

/// How one line is drawn.
struct Stroke {
    colour: Rgb,
    reveal: f32,
    phase: f32,
    dashed: bool,
}

/// `line`, in viewport pixels, as the shader reads it. A line with no length is dropped.
fn segment(line: Beam, (w, h): (f32, f32), stroke: Stroke) -> Option<Segment> {
    let (dx, dy) = (line.to.0 - line.from.0, line.to.1 - line.from.1);
    let len = dx.hypot(dy);
    if len < 1.0 || !len.is_finite() {
        return None;
    }
    let (nx, ny) = (-dy / len * HALF_WIDTH_PX, dx / len * HALF_WIDTH_PX);
    let dashes = if stroke.dashed {
        (len / DASH_PX).round().max(1.0)
    } else {
        0.0
    };
    let Rgb(r, g, b) = stroke.colour;
    let seg = Segment {
        line: [
            line.from.0 / w * 2.0 - 1.0,
            1.0 - line.from.1 / h * 2.0,
            line.to.0 / w * 2.0 - 1.0,
            1.0 - line.to.1 / h * 2.0,
        ],
        shape: [nx / w * 2.0, -ny / h * 2.0, stroke.reveal, stroke.phase],
        colour: [channel(r), channel(g), channel(b), 0.9],
        dashes: [dashes, 0.0, 0.0, 0.0],
    };
    // An absurd viewport can overflow the clip-space maths; such a line is not drawn.
    seg.floats().iter().all(|f| f.is_finite()).then_some(seg)
}

/// The beams, tinted with the writing crab's body colour (beams and writing crabs line up one
/// to one in scene order), then the spawn links, dashed even under reduced motion.
pub fn segments(
    scene: &Scene,
    looks: &[Persona],
    width: f32,
    height: f32,
    anim: &FrameAnim,
) -> Vec<Segment> {
    let size = (width.max(1.0), height.max(1.0));
    let writers = scene
        .crabs
        .iter()
        .filter(|c| c.state == AgentState::Writing);
    let beams = writers
        .zip(&scene.beams)
        .enumerate()
        .filter_map(|(n, (crab, beam))| {
            let a = anim.beam(n);
            let stroke = Stroke {
                colour: looks.get(crab.index).map_or(Rgb(184, 196, 207), |p| p.body),
                reveal: a.reveal,
                phase: a.phase,
                dashed: !anim.reduced,
            };
            segment(*beam, size, stroke)
        });
    let links = anim.links.iter().filter_map(|l| {
        let line = link(scene.crabs.get(l.parent)?, scene.crabs.get(l.child)?);
        let stroke = Stroke {
            colour: SPAWN_LINK,
            reveal: 1.0,
            phase: l.phase,
            dashed: true,
        };
        segment(line, size, stroke)
    });
    beams.chain(links).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::anim::{BeamAnim, LinkAnim};
    use monitor_core::palette::SPAWN_LINK;
    use monitor_core::persona::NAMED;
    use monitor_core::props::link;
    use monitor_core::scene::layout;

    fn scene(states: &[AgentState]) -> Scene {
        layout(960.0, 360.0, (960.0, 0.0), states)
    }

    #[test]
    fn one_segment_per_writing_crab_from_its_edge_to_the_panel() {
        let s = scene(&[AgentState::Working, AgentState::Writing, AgentState::Asleep]);
        let v = segments(&s, &NAMED, 960.0, 360.0, &FrameAnim::settled());
        assert_eq!(v.len(), 1);
        let b = s.beams[0];
        assert_eq!(v[0].line[0], b.from.0 / 960.0 * 2.0 - 1.0);
        assert_eq!(v[0].line[3], 1.0 - b.to.1 / 360.0 * 2.0);
        assert_eq!(v[0].shape[2], 1.0, "settled beams are fully drawn");
    }

    #[test]
    fn reduced_motion_gives_a_solid_complete_beam() {
        let s = scene(&[AgentState::Writing]);
        let still = FrameAnim {
            reduced: true,
            ..FrameAnim::default()
        };
        let v = segments(&s, &NAMED, 960.0, 360.0, &still);
        assert_eq!(
            (v[0].dashes[0], v[0].shape[2], v[0].shape[3]),
            (0.0, 1.0, 0.0)
        );
        let moving = FrameAnim {
            beams: vec![BeamAnim {
                reveal: 0.4,
                phase: 0.25,
            }],
            ..FrameAnim::default()
        };
        let v = segments(&s, &NAMED, 960.0, 360.0, &moving);
        assert!(v[0].dashes[0] >= 1.0);
        assert_eq!((v[0].shape[2], v[0].shape[3]), (0.4, 0.25));
    }

    #[test]
    fn no_writers_no_segments_and_bytes_match_the_stride() {
        let s = scene(&[AgentState::Working]);
        assert!(segments(&s, &NAMED, 960.0, 360.0, &FrameAnim::settled()).is_empty());
        let s = scene(&[AgentState::Writing, AgentState::Writing]);
        let v = segments(&s, &NAMED, 960.0, 360.0, &FrameAnim::settled());
        assert_eq!(to_bytes(&v).len(), 2 * STRIDE);
    }

    #[test]
    fn a_link_is_a_dashed_line_between_the_two_crabs_even_when_still() {
        let s = scene(&[AgentState::Working, AgentState::Working]);
        let anim = FrameAnim {
            reduced: true,
            links: vec![LinkAnim {
                parent: 0,
                child: 1,
                phase: 0.0,
            }],
            ..FrameAnim::default()
        };
        let v = segments(&s, &NAMED, 960.0, 360.0, &anim);
        assert_eq!(v.len(), 1);
        let want = link(&s.crabs[0], &s.crabs[1]);
        assert_eq!(v[0].line[0], want.from.0 / 960.0 * 2.0 - 1.0);
        assert_eq!(v[0].line[2], want.to.0 / 960.0 * 2.0 - 1.0);
        assert!(v[0].dashes[0] >= 1.0);
        let Rgb(r, g, b) = SPAWN_LINK;
        assert_eq!(v[0].colour[..3], [r, g, b].map(|c| f32::from(c) / 255.0));
        let gone = FrameAnim {
            links: vec![LinkAnim {
                parent: 7,
                child: 1,
                phase: 0.0,
            }],
            ..FrameAnim::default()
        };
        assert!(segments(&s, &NAMED, 960.0, 360.0, &gone).is_empty());
    }

    proptest::proptest! {
        #[test]
        fn segments_are_finite_for_any_viewport(
            w in proptest::num::f32::ANY, h in proptest::num::f32::ANY, n in 0usize..40,
        ) {
            let s = layout(w, h, (w, 0.0), &vec![AgentState::Writing; n]);
            let v = segments(&s, &NAMED, w, h, &FrameAnim::settled());
            proptest::prop_assert!(v.len() <= n);
            for seg in &v {
                proptest::prop_assert!(seg.floats().iter().all(|f| f.is_finite()));
            }
        }
    }
}
