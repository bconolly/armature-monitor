//! Crab body: turns scene placements and persona colours into per-crab instance data for the
//! shader. Pure; only numbers leave this module, never agent text.

use super::accessory;
use super::anim::{CrabAnim, FrameAnim};
use super::space::{clip, viewport};
use monitor_core::anim::{hop_offset, right_claw, Pose};
use monitor_core::palette::Rgb;
use monitor_core::persona::{persona_for, Persona, INK};
use monitor_core::scene::{AgentState, Placement, Scene};

/// Floats per instance: rect, body, shade, ink, look, accent, pose, claw (4 each).
pub const FLOATS: usize = 32;
/// Bytes per instance, the vertex buffer stride.
pub const STRIDE: usize = FLOATS * 4;

/// One crab as the shader reads it. `rect` is left, top, right, bottom in clip space; `look`
/// is asleep (0 or 1), accessory id, glow (0 to 1) and how far the eyes are open; `accent`
/// colours the accessory; `pose` is the pupils' offset (shares of the width) and the two claws'
/// turn in radians, clockwise on screen; `claw` is the right claw's centre and radii, its turn
/// already applied, so the shader reads only the left one from `pose`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Instance {
    pub rect: [f32; 4],
    pub body: [f32; 4],
    pub shade: [f32; 4],
    pub ink: [f32; 4],
    pub look: [f32; 4],
    pub accent: [f32; 4],
    pub pose: [f32; 4],
    pub claw: [f32; 4],
}

impl Instance {
    pub fn floats(&self) -> [f32; FLOATS] {
        let mut out = [0.0; FLOATS];
        let parts = [
            self.rect,
            self.body,
            self.shade,
            self.ink,
            self.look,
            self.accent,
            self.pose,
            self.claw,
        ];
        for (i, part) in parts.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(part);
        }
        out
    }
}

/// Native-endian bytes of the instances, ready for a vertex buffer.
pub fn to_bytes(instances: &[Instance]) -> Vec<u8> {
    instances
        .iter()
        .flat_map(|i| i.floats())
        .flat_map(f32::to_ne_bytes)
        .collect()
}

fn channel(c: u8) -> f32 {
    f32::from(c) / 255.0
}

fn colour(c: Rgb) -> [f32; 4] {
    [channel(c.0), channel(c.1), channel(c.2), 1.0]
}

/// Pulls a colour most of the way to its own grey, so a sleeper reads as greyed but keeps a hint.
fn greyed(c: [f32; 4]) -> [f32; 4] {
    let g = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let mix = |v: f32| v + (g - v) * 0.75;
    [mix(c[0]), mix(c[1]), mix(c[2]), 1.0]
}

/// A shell at full breath is this much wider and this much lower, as the mockup draws it.
const BREATH_WIDER: f32 = 0.02;
const BREATH_LOWER: f32 = 0.015;

/// The pose, or the resting one if any number in it could not be drawn.
pub(super) fn drawable(pose: Pose) -> Pose {
    let all = [
        pose.bob_px,
        pose.breath,
        pose.eyes_open,
        pose.gaze_x,
        pose.gaze_y,
        pose.claw_left,
        pose.claw_right,
        pose.raise,
        pose.point,
        pose.shake_x,
        pose.tool_x,
        pose.tool_y,
        pose.tool_turn,
        pose.prop,
    ];
    // Bounded too, so no sum or product below can overflow.
    if all.iter().all(|v| v.abs() <= 360.0) {
        pose
    } else {
        Pose::REST
    }
}

/// How far a crab, and what it holds, is from its spot this frame, in pixels (y down): the
/// shake and the bob, and the hop of a waking crab that starts down on the shelf.
pub(super) fn offset(p: &Placement, shelf_top: f32, a: CrabAnim, pose: Pose) -> (f32, f32) {
    let hop = if p.state == AgentState::Asleep {
        0.0
    } else {
        hop_offset(a.hop, (shelf_top - p.bottom).max(0.0), p.size)
    };
    (pose.shake_x * p.size, hop + pose.bob_px)
}

fn instance(
    p: &Placement,
    look: Persona,
    view: ((f32, f32), f32),
    a: CrabAnim,
    pose: Pose,
) -> Instance {
    let pose = drawable(pose);
    let claw = right_claw(pose);
    let (size, shelf_top) = view;
    let asleep = p.state == AgentState::Asleep;
    let (dx, dy) = offset(p, shelf_top, a, pose);
    // The squash keeps the middle and the base where they are.
    let wide = pose.breath * BREATH_WIDER * p.size / 2.0;
    let low = pose.breath * BREATH_LOWER * p.size;
    let (x0, y0) = clip(p.left + dx - wide, p.top() + dy + low, size);
    let (x1, y1) = clip(p.right() + dx + wide, p.bottom + dy, size);
    let (mut body, mut shade) = (colour(look.body), colour(look.shade));
    let mut accent = accessory::accent(look.accessory);
    if asleep {
        body = greyed(body);
        shade = greyed(shade);
        accent = greyed(accent);
    }
    Instance {
        rect: [x0, y0, x1, y1],
        body,
        shade,
        ink: colour(INK),
        look: [
            if asleep { 1.0 } else { 0.0 },
            accessory::id(look.accessory),
            if asleep { 0.0 } else { a.glow },
            pose.eyes_open,
        ],
        accent,
        pose: [
            pose.gaze_x,
            pose.gaze_y,
            pose.claw_left.to_radians(),
            pose.claw_right.to_radians(),
        ],
        claw: [claw.x, claw.y, claw.rx, claw.ry],
    }
}

/// The settled scene: every crab in its spot, awake crabs lit.
pub fn instances(scene: &Scene, looks: &[Persona], width: f32, height: f32) -> Vec<Instance> {
    instances_at(scene, looks, width, height, &FrameAnim::settled())
}

/// One instance per placement, in scene order. `looks[placement.index]` is the persona; a
/// missing entry falls back to the generic crab.
pub fn instances_at(
    scene: &Scene,
    looks: &[Persona],
    width: f32,
    height: f32,
    anim: &FrameAnim,
) -> Vec<Instance> {
    let size = viewport(width, height);
    scene
        .crabs
        .iter()
        .enumerate()
        .map(|(n, p)| {
            let look = looks
                .get(p.index)
                .copied()
                .unwrap_or_else(|| persona_for(""));
            let a = anim.crab(n, p.state == AgentState::Asleep);
            instance(p, look, (size, scene.shelf_top), a, anim.pose(n))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{CANVAS_H, CANVAS_W};
    use monitor_core::anim::{pose, Pose};
    use monitor_core::persona::NAMED;
    use monitor_core::scene::layout;
    use monitor_core::ActivityKind;
    use proptest::prelude::*;

    fn state() -> impl Strategy<Value = AgentState> {
        prop_oneof![
            Just(AgentState::Asleep),
            Just(AgentState::Working),
            Just(AgentState::Writing)
        ]
    }

    #[test]
    fn rect_maps_pixels_to_clip_space() {
        let scene = layout(800.0, 600.0, (0.0, 0.0), &[AgentState::Working]);
        let p = scene.crabs[0];
        let i = instances(&scene, &[NAMED[1]], 800.0, 600.0)[0];
        assert_eq!(i.rect[0], p.left / 800.0 * 2.0 - 1.0);
        assert_eq!(i.rect[1], 1.0 - p.top() / 600.0 * 2.0);
        assert_eq!(i.rect[2], p.right() / 800.0 * 2.0 - 1.0);
        assert_eq!(i.rect[3], 1.0 - p.bottom / 600.0 * 2.0);
        assert!(i.rect[0] < i.rect[2] && i.rect[3] < i.rect[1]);
    }

    #[test]
    fn colours_come_from_the_persona_and_sleepers_are_greyed() {
        let scene = layout(
            800.0,
            600.0,
            (0.0, 0.0),
            &[AgentState::Working, AgentState::Asleep],
        );
        let looks = [NAMED[3], NAMED[3]];
        let v = instances(&scene, &looks, 800.0, 600.0);
        let awake = v.iter().find(|i| i.look[0] == 0.0).unwrap();
        let asleep = v.iter().find(|i| i.look[0] == 1.0).unwrap();
        assert_eq!(awake.body, colour(NAMED[3].body));
        let spread = |c: [f32; 4]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
        assert!(spread(asleep.body) < spread(awake.body));
    }

    #[test]
    fn a_waking_crab_starts_on_the_shelf_and_a_settled_one_is_in_place() {
        let scene = layout(800.0, 600.0, (0.0, 0.0), &[AgentState::Working]);
        let settled = instances(&scene, &NAMED, 800.0, 600.0)[0];
        let start = FrameAnim {
            crabs: vec![CrabAnim {
                hop: 0.0,
                glow: 0.0,
            }],
            ..FrameAnim::default()
        };
        let hop = instances_at(&scene, &NAMED, 800.0, 600.0, &start)[0];
        let drop_clip = (scene.shelf_top - scene.crabs[0].bottom) / 600.0 * 2.0;
        assert!((settled.rect[3] - hop.rect[3] - drop_clip).abs() < 1e-5);
        assert_eq!((settled.look[2], hop.look[2]), (1.0, 0.0));
        assert_eq!(settled.accent, accessory::accent(NAMED[0].accessory));
    }

    fn posed(pose: Pose) -> Instance {
        let scene = layout(800.0, 600.0, (0.0, 0.0), &[AgentState::Working]);
        let anim = FrameAnim {
            poses: vec![pose],
            ..FrameAnim::default()
        };
        instances_at(&scene, &NAMED, 800.0, 600.0, &anim)[0]
    }

    #[test]
    fn a_pose_moves_the_crab_its_eyes_and_its_claws() {
        let rest = posed(Pose::REST);
        assert_eq!((rest.look[3], rest.pose), (1.0, [0.0; 4]));
        let moved = posed(Pose {
            bob_px: -3.0,
            shake_x: 0.1,
            eyes_open: 0.15,
            gaze_x: 0.02,
            gaze_y: -0.01,
            claw_left: -90.0,
            claw_right: 45.0,
            ..Pose::REST
        });
        assert!(
            (moved.rect[3] - rest.rect[3] - 3.0 / 600.0 * 2.0).abs() < 1e-5,
            "up"
        );
        let width = rest.rect[2] - rest.rect[0];
        assert!(
            (moved.rect[0] - rest.rect[0] - 0.1 * width).abs() < 1e-5,
            "sideways"
        );
        assert_eq!(moved.look[3], 0.15);
        assert_eq!(moved.pose[..2], [0.02, -0.01]);
        assert_eq!(
            moved.pose[2..],
            [(-90.0f32).to_radians(), 45.0f32.to_radians()]
        );
    }

    #[test]
    fn the_right_claw_reaches_the_shader_where_the_core_rule_puts_it() {
        let pose = Pose {
            raise: 1.0,
            claw_right: -20.0,
            ..Pose::REST
        };
        let c = right_claw(pose);
        assert_eq!(posed(pose).claw, [c.x, c.y, c.rx, c.ry]);
    }

    #[test]
    fn a_breath_widens_and_flattens_the_shell_from_its_base() {
        let (rest, full) = (
            posed(Pose::REST),
            posed(Pose {
                breath: 1.0,
                ..Pose::REST
            }),
        );
        let size = |i: Instance| (i.rect[2] - i.rect[0], i.rect[1] - i.rect[3]);
        assert!((size(full).0 / size(rest).0 - 1.02).abs() < 1e-4);
        assert!((size(full).1 / size(rest).1 - 0.985).abs() < 1e-4);
        assert!(
            (full.rect[3] - rest.rect[3]).abs() < 1e-6,
            "the base stays put"
        );
    }

    #[test]
    fn missing_look_falls_back_to_generic() {
        let scene = layout(100.0, 100.0, (0.0, 0.0), &[AgentState::Working]);
        let i = instances(&scene, &[], 100.0, 100.0)[0];
        assert_eq!(i.body, colour(persona_for("").body));
    }

    #[test]
    fn bytes_are_stride_per_instance() {
        let scene = layout(
            100.0,
            100.0,
            (0.0, 0.0),
            &[AgentState::Working, AgentState::Asleep],
        );
        let v = instances(&scene, &[], 100.0, 100.0);
        assert_eq!(to_bytes(&v).len(), 2 * STRIDE);
        let first: Vec<u8> = v[0].floats().iter().flat_map(|f| f.to_ne_bytes()).collect();
        assert_eq!(&to_bytes(&v)[..STRIDE], &first[..]);
    }

    proptest! {
        /// At the height of its bob and at any point of its hop, the canvas holds the top of a
        /// raised claw.
        #[test]
        fn a_raised_claw_stays_on_the_canvas_through_the_bob_and_the_hop(
            n in 1usize..=32, t in any::<f64>(), hop in 0.0f32..=1.0,
        ) {
            let (w, h) = (CANVAS_W as f32, CANVAS_H as f32);
            let scene = layout(w, h, (w, 0.0), &vec![AgentState::Working; n]);
            let pose = pose(ActivityKind::Waiting, t, false);
            let claw = right_claw(pose);
            for c in &scene.crabs {
                let (_, dy) = offset(c, scene.shelf_top, CrabAnim { hop, glow: 0.0 }, pose);
                let top = c.top() + dy + (claw.y - claw.ry) * c.size;
                prop_assert!(top >= 0.0, "{n} crabs, crab {}: {top}", c.index);
            }
        }

        #[test]
        fn instances_are_finite_ordered_and_inside_clip_space(
            w in 1.0f32..4000.0, h in 1.0f32..4000.0,
            agents in prop::collection::vec(state(), 0..=32),
        ) {
            let scene = layout(w, h, (w, 0.0), &agents);
            let v = instances(&scene, &NAMED, w, h);
            prop_assert_eq!(v.len(), agents.len());
            for i in &v {
                for f in i.floats() {
                    prop_assert!(f.is_finite());
                }
                prop_assert!(i.rect[0] < i.rect[2] && i.rect[3] < i.rect[1]);
                for f in i.rect {
                    prop_assert!((-1.0001..=1.0001).contains(&f), "{:?}", i.rect);
                }
                for f in [i.body, i.shade, i.ink].iter().flatten() {
                    prop_assert!((0.0..=1.0).contains(f));
                }
            }
        }

        #[test]
        fn any_pose_gives_finite_instances(v in prop::collection::vec(any::<f32>(), 7)) {
            let i = posed(Pose {
                bob_px: v[0], breath: v[1], eyes_open: v[2], gaze_x: v[3],
                claw_left: v[4], claw_right: v[5], shake_x: v[6],
                ..Pose::REST
            });
            for f in i.floats() {
                prop_assert!(f.is_finite(), "{i:?}");
            }
        }

        #[test]
        fn total_on_any_viewport_floats(w in any::<f32>(), h in any::<f32>(),
            agents in prop::collection::vec(state(), 0..=8)) {
            let scene = layout(w, h, (0.0, 0.0), &agents);
            let v = instances(&scene, &NAMED, w, h);
            prop_assert_eq!(v.len(), agents.len());
        }
    }
}
