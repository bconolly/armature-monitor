//! What each crab holds or has over its head, as one instance per prop for the shader. The
//! choice and the place come from `monitor_core::props`. Pure; only numbers leave this module.

use super::anim::FrameAnim;
use super::crab;
use monitor_core::props::{prop_for, prop_square, Prop};
use monitor_core::scene::{AgentState, Scene};
use monitor_core::ActivityKind;

/// Floats per instance: rect, look, shift (4 each).
pub const FLOATS: usize = 12;
pub const STRIDE: usize = FLOATS * 4;

/// One prop as the shader reads it. `rect` is left, top, right, bottom in clip space; `look`
/// is the shape id, its loop position, its turn in radians and a spare slot; `shift` moves a
/// held tool, in prop widths.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Instance {
    pub rect: [f32; 4],
    pub look: [f32; 4],
    pub shift: [f32; 4],
}

impl Instance {
    pub fn floats(&self) -> [f32; FLOATS] {
        let mut out = [0.0; FLOATS];
        for (i, part) in [self.rect, self.look, self.shift].iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(part);
        }
        out
    }
}

pub fn to_bytes(props: &[Instance]) -> Vec<u8> {
    props
        .iter()
        .flat_map(|p| p.floats())
        .flat_map(f32::to_ne_bytes)
        .collect()
}

/// The shape the shader draws; the numbers in `prop.wgsl` match these.
fn id(prop: Prop) -> f32 {
    match prop {
        Prop::Dots => 1.0,
        Prop::Book => 2.0,
        Prop::Lens => 3.0,
        Prop::Terminal => 4.0,
        Prop::Page => 5.0,
        Prop::Hatchling => 6.0,
        Prop::Alert => 7.0,
        Prop::Bell => 8.0,
        Prop::Zed => 9.0,
    }
}

/// One instance per crab that holds something, in scene order. `kinds[placement.index]` is
/// what that crab shows.
pub fn instances(
    scene: &Scene,
    kinds: &[ActivityKind],
    width: f32,
    height: f32,
    anim: &FrameAnim,
) -> Vec<Instance> {
    let (w, h) = (width.max(1.0), height.max(1.0));
    scene
        .crabs
        .iter()
        .enumerate()
        .filter_map(|(n, p)| {
            let asleep = p.state == AgentState::Asleep;
            let kind = kinds.get(p.index).copied().unwrap_or_default();
            let prop = prop_for(asleep, kind)?;
            let at = prop_square(p, prop);
            let pose = crab::drawable(anim.pose(n));
            let (dx, dy) = crab::offset(p, scene.shelf_top, anim.crab(n, asleep), pose);
            let to_prop = p.size / at.size;
            let out = Instance {
                rect: [
                    (at.left + dx) / w * 2.0 - 1.0,
                    1.0 - (at.top + dy) / h * 2.0,
                    (at.right() + dx) / w * 2.0 - 1.0,
                    1.0 - (at.bottom() + dy) / h * 2.0,
                ],
                look: [id(prop), pose.prop, pose.tool_turn.to_radians(), 0.0],
                shift: [pose.tool_x * to_prop, pose.tool_y * to_prop, 0.0, 0.0],
            };
            // An absurd viewport can overflow the maths; such a prop is not drawn.
            out.floats().iter().all(|f| f.is_finite()).then_some(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::anim::{rest_pose, Pose};
    use monitor_core::props::{prop_square, Prop};
    use monitor_core::scene::{layout, AgentState};
    use proptest::prelude::*;
    use ActivityKind::*;

    const KINDS: [ActivityKind; 9] = [
        Idle, Thinking, Waiting, Reading, Searching, Running, Editing, Delegating, Error,
    ];

    fn drawn(state: AgentState, kind: ActivityKind, pose: Pose) -> Vec<Instance> {
        let scene = layout(960.0, 360.0, (960.0, 0.0), &[state]);
        let anim = FrameAnim {
            poses: vec![pose],
            ..FrameAnim::default()
        };
        instances(&scene, &[kind], 960.0, 360.0, &anim)
    }

    #[test]
    fn each_kind_draws_its_own_shape_even_at_rest_and_idle_draws_none() {
        let mut ids = Vec::new();
        for kind in KINDS {
            let v = drawn(AgentState::Working, kind, rest_pose(kind));
            assert_eq!(v.len(), usize::from(kind != Idle), "{kind:?}");
            ids.extend(v.iter().map(|i| i.look[0] as u32));
        }
        let asleep = drawn(AgentState::Asleep, Idle, Pose::REST);
        ids.push(asleep[0].look[0] as u32);
        let distinct: std::collections::BTreeSet<u32> = ids.iter().copied().collect();
        assert_eq!((distinct.len(), ids.len()), (9, 9));
    }

    #[test]
    fn a_prop_sits_where_the_core_rule_puts_it_and_moves_with_its_crab() {
        let scene = layout(960.0, 360.0, (960.0, 0.0), &[AgentState::Working]);
        let at = prop_square(&scene.crabs[0], Prop::Page);
        let still = drawn(AgentState::Working, Editing, Pose::REST)[0];
        assert_eq!(still.rect[0], at.left / 960.0 * 2.0 - 1.0);
        assert_eq!(still.rect[3], 1.0 - at.bottom() / 360.0 * 2.0);
        let moved = drawn(
            AgentState::Working,
            Editing,
            Pose {
                bob_px: -3.0,
                shake_x: 0.1,
                tool_x: 0.052,
                tool_turn: 90.0,
                prop: 0.5,
                ..Pose::REST
            },
        )[0];
        assert!((moved.rect[3] - still.rect[3] - 3.0 / 360.0 * 2.0).abs() < 1e-5);
        let shake = 0.1 * scene.crabs[0].size / 960.0 * 2.0;
        assert!((moved.rect[0] - still.rect[0] - shake).abs() < 1e-5);
        assert_eq!(moved.look[1..3], [0.5, 90.0f32.to_radians()]);
        assert!((moved.shift[0] - 0.1).abs() < 1e-5, "in prop widths");
        assert_eq!(to_bytes(&[moved, still]).len(), 2 * STRIDE);
    }

    proptest! {
        #[test]
        fn props_are_finite_for_any_viewport_and_pose(
            w in any::<f32>(), h in any::<f32>(), v in prop::collection::vec(any::<f32>(), 6),
            kind in prop::sample::select(KINDS.to_vec()), n in 0usize..20,
        ) {
            let scene = layout(w, h, (w, 0.0), &vec![AgentState::Working; n]);
            let pose = Pose {
                bob_px: v[0], shake_x: v[1], tool_x: v[2], tool_y: v[3], tool_turn: v[4],
                prop: v[5], ..Pose::REST
            };
            let anim = FrameAnim { poses: vec![pose; n], ..FrameAnim::default() };
            let props = instances(&scene, &vec![kind; n], w, h, &anim);
            prop_assert!(props.len() <= n);
            for i in props {
                prop_assert!(i.floats().iter().all(|f| f.is_finite()), "{i:?}");
            }
        }
    }
}
