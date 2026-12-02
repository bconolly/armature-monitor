//! Crab body: turns scene placements and persona colours into per-crab instance data for the
//! shader. Pure; only numbers leave this module, never agent text.

use super::accessory;
use super::anim::{CrabAnim, FrameAnim};
use monitor_core::anim::hop_offset;
use monitor_core::palette::Rgb;
use monitor_core::persona::{persona_for, Persona, INK};
use monitor_core::scene::{AgentState, Placement, Scene};

/// Floats per instance: rect, body, shade, ink, look, accent (4 each).
pub const FLOATS: usize = 24;
/// Bytes per instance, the vertex buffer stride.
pub const STRIDE: usize = FLOATS * 4;

/// One crab as the shader reads it. `rect` is left, top, right, bottom in clip space; `look`
/// is asleep (0 or 1), accessory id, glow (0 to 1) and a spare slot; `accent` colours the
/// accessory.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Instance {
    pub rect: [f32; 4],
    pub body: [f32; 4],
    pub shade: [f32; 4],
    pub ink: [f32; 4],
    pub look: [f32; 4],
    pub accent: [f32; 4],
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

/// Pixel space (y down) to clip space (y up). A zero viewport is treated as one pixel.
fn clip(x: f32, y: f32, w: f32, h: f32) -> (f32, f32) {
    (x / w * 2.0 - 1.0, 1.0 - y / h * 2.0)
}

fn instance(p: &Placement, look: Persona, view: (f32, f32, f32), a: CrabAnim) -> Instance {
    let (w, h, shelf_top) = view;
    let asleep = p.state == AgentState::Asleep;
    // A waking crab starts down on the shelf and hops up to its stage spot.
    let dy = if asleep {
        0.0
    } else {
        hop_offset(a.hop, (shelf_top - p.bottom).max(0.0), p.size)
    };
    let (x0, y0) = clip(p.left, p.top() + dy, w, h);
    let (x1, y1) = clip(p.right(), p.bottom + dy, w, h);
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
            0.0,
        ],
        accent,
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
    let (w, h) = (width.max(1.0), height.max(1.0));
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
            instance(p, look, (w, h, scene.shelf_top), a)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::persona::NAMED;
    use monitor_core::scene::layout;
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
        fn total_on_any_viewport_floats(w in any::<f32>(), h in any::<f32>(),
            agents in prop::collection::vec(state(), 0..=8)) {
            let scene = layout(w, h, (0.0, 0.0), &agents);
            let v = instances(&scene, &NAMED, w, h);
            prop_assert_eq!(v.len(), agents.len());
        }
    }
}
