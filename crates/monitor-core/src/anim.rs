//! Animation curves for the crab scene. Pure: time in, numbers out; no clock, no GPU.
//!
//! The one-shot curves run 0 to 1 and end at 1; the loops repeat and return to a resting pose.
//! With reduced motion every curve sits at its end or resting value, so nothing moves and state
//! changes appear at once.

use crate::activity_kind::ActivityKind;

/// Length of one beam dash cycle.
pub const FLOW_PERIOD_MS: f64 = 1400.0;
/// Length of one breath of an awake crab.
pub const IDLE_PERIOD_MS: f64 = 3400.0;
/// A sleeper breathes more slowly.
pub const SLEEP_PERIOD_MS: f64 = 6000.0;
/// How far a breath lifts a crab, in canvas pixels.
pub const BOB_PX: f32 = 3.0;
/// The mockup draws a crab 120 units wide; lengths below are shares of that.
const ART: f32 = 120.0;
/// A waiting crab looks down, moving or not.
const WAIT_GAZE_Y: f32 = 2.0 / ART;
/// How far the hop arc rises above the straight path, as a share of the crab's size.
const HOP_ARC: f32 = 0.12;

/// The shortest gap between two loop frames: under two 60 Hz refreshes, so every other one is
/// drawn despite jitter.
const FRAME_GAP_MS: f64 = 30.0;

/// True when a loop frame at `now_ms` should be drawn. The loops are slow, so about thirty
/// frames a second show them and spare the GPU and the battery.
pub fn frame_due(last_ms: Option<f64>, now_ms: f64) -> bool {
    last_ms.is_none_or(|last| !(0.0..FRAME_GAP_MS).contains(&(now_ms - last)))
}

/// The animations that run once and settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    /// A waking crab rises from the bench to the stage.
    Hop,
    /// The halo of a working crab fades in.
    Glow,
    /// A beam grows from the crab to the code panel.
    Reveal,
}

impl Curve {
    pub const ALL: [Curve; 3] = [Curve::Hop, Curve::Glow, Curve::Reveal];

    pub fn duration_ms(self) -> f32 {
        match self {
            Curve::Hop => 480.0,
            Curve::Glow => 700.0,
            Curve::Reveal => 350.0,
        }
    }
}

/// How far `curve` has run after `elapsed_ms`, from 0 to 1: monotone, clamped, and 1 from the
/// first instant when `reduced` is set. NaN counts as the start; infinities clamp.
pub fn progress(curve: Curve, elapsed_ms: f32, reduced: bool) -> f32 {
    if reduced {
        return 1.0;
    }
    let t = if elapsed_ms.is_nan() { 0.0 } else { elapsed_ms };
    let x = (t / curve.duration_ms()).clamp(0.0, 1.0);
    // Ease out: fast off the bench, soft landing.
    1.0 - (1.0 - x).powi(3)
}

/// Vertical pixel offset (down is positive) of a hopping crab at hop progress `p`: `drop_px`
/// below its stage spot at p = 0, on the spot at p = 1, with a small arc between. Non-finite
/// input gives 0, so a bad number never moves a crab.
pub fn hop_offset(p: f32, drop_px: f32, size_px: f32) -> f32 {
    if !(p.is_finite() && drop_px.is_finite() && size_px.is_finite()) {
        return 0.0;
    }
    let p = p.clamp(0.0, 1.0);
    let y = (1.0 - p) * drop_px - 4.0 * p * (1.0 - p) * HOP_ARC * size_px;
    if y.is_finite() {
        y
    } else {
        0.0
    }
}

/// Position in the repeating beam dash cycle, in [0, 1). Reduced motion holds it at 0.
pub fn flow_phase(now_ms: f64, reduced: bool) -> f32 {
    if reduced {
        return 0.0;
    }
    cycle(now_ms, FLOW_PERIOD_MS)
}

/// How far `now_ms` is into a loop of `period_ms`, in [0, 1). Reduced in `f64` before narrowing,
/// so a tab open for weeks does not step. A non-finite time counts as the start.
fn cycle(now_ms: f64, period_ms: f64) -> f32 {
    if !now_ms.is_finite() {
        return 0.0;
    }
    let p = (now_ms.rem_euclid(period_ms) / period_ms) as f32;
    // Narrowing can round a value just under 1 up to it.
    if p < 1.0 {
        p
    } else {
        0.0
    }
}

/// The value at phase `p` of a loop through `(phase, value)` keys, easing in and out between
/// neighbours. Keys run from phase 0 to 1 in order.
fn keys(p: f32, keys: &[(f32, f32)]) -> f32 {
    for pair in keys.windows(2) {
        let ((a, from), (b, to)) = (pair[0], pair[1]);
        if p <= b {
            let x = ((p - a) / (b - a)).clamp(0.0, 1.0);
            return from + (to - from) * x * x * (3.0 - 2.0 * x);
        }
    }
    keys.last().map_or(0.0, |k| k.1)
}

/// Out to `peak` halfway through the loop and back to `base`.
fn swing(now_ms: f64, period_ms: f64, base: f32, peak: f32) -> f32 {
    let p = cycle(now_ms, period_ms);
    keys(p, &[(0.0, base), (0.5, peak), (1.0, base)])
}

/// What moves on one crab in one frame. Lengths are shares of the crab's width except `bob_px`;
/// angles are degrees, clockwise on screen; x is right and y is down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Vertical offset of the whole crab; negative is up.
    pub bob_px: f32,
    /// How far into the breath, 0 to 1, for a squash of the shell.
    pub breath: f32,
    /// 1 open, near 0 shut.
    pub eyes_open: f32,
    pub gaze_x: f32,
    pub gaze_y: f32,
    pub claw_left: f32,
    pub claw_right: f32,
    /// How far, 0 to 1, the right claw is held up over the head.
    pub raise: f32,
    /// How far, 0 to 1, the right claw is stretched out to point.
    pub point: f32,
    /// Sideways jolt of the whole crab.
    pub shake_x: f32,
    /// Offset and turn of the held prop: the pencil or the bell.
    pub tool_x: f32,
    pub tool_y: f32,
    pub tool_turn: f32,
    /// The prop's own loop, 0 to 1: thinking dots phase, page turn, cursor phase, drawn lines,
    /// spawn link dash phase, alert pop. For a sleeper it is how far the "z" has floated.
    pub prop: f32,
}

impl Pose {
    /// Still, eyes open, claws down.
    pub const REST: Pose = Pose {
        bob_px: 0.0,
        breath: 0.0,
        eyes_open: 1.0,
        gaze_x: 0.0,
        gaze_y: 0.0,
        claw_left: 0.0,
        claw_right: 0.0,
        raise: 0.0,
        point: 0.0,
        shake_x: 0.0,
        tool_x: 0.0,
        tool_y: 0.0,
        tool_turn: 0.0,
        prop: 0.0,
    };

    fn breathing(now_ms: f64, period_ms: f64) -> Pose {
        let breath = swing(now_ms, period_ms, 0.0, 1.0);
        Pose {
            bob_px: -BOB_PX * breath,
            breath,
            ..Pose::REST
        }
    }
}

impl Default for Pose {
    fn default() -> Self {
        Pose::REST
    }
}

/// The right claw as an ellipse in shares of the crab's square: centre and radii, y down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Claw {
    pub x: f32,
    pub y: f32,
    pub rx: f32,
    pub ry: f32,
}

/// Where the right claw is when nothing moves it.
pub const CLAW_REST: Claw = Claw {
    x: 0.86,
    y: 0.27,
    rx: 0.1,
    ry: 0.11,
};
/// The joint both the arm and the claw turn around.
pub const SHOULDER: (f32, f32) = (0.7, 0.5);

/// The claw held up: bigger, and turned by the waiting wave to end up over the head.
const CLAW_RAISED: Claw = Claw {
    x: 1.1,
    y: 0.12,
    rx: 0.14,
    ry: 0.15,
};
/// The claw stretched out sideways, long and narrow like a pointing finger.
const CLAW_POINTED: Claw = Claw {
    x: 1.12,
    y: 0.5,
    rx: 0.2,
    ry: 0.09,
};

impl Claw {
    /// This claw `share` of the way to `to`.
    fn towards(self, to: Claw, share: f32) -> Claw {
        let share = share.clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * share;
        Claw {
            x: mix(self.x, to.x),
            y: mix(self.y, to.y),
            rx: mix(self.rx, to.rx),
            ry: mix(self.ry, to.ry),
        }
    }
}

/// The right claw in `pose`: raised or stretched out as it says, then turned about the shoulder.
pub fn right_claw(pose: Pose) -> Claw {
    let c = CLAW_REST
        .towards(CLAW_RAISED, pose.raise)
        .towards(CLAW_POINTED, pose.point);
    let (sin, cos) = pose.claw_right.to_radians().sin_cos();
    let (dx, dy) = (c.x - SHOULDER.0, c.y - SHOULDER.1);
    Claw {
        x: SHOULDER.0 + dx * cos - dy * sin,
        y: SHOULDER.1 + dx * sin + dy * cos,
        ..c
    }
}

/// The still pose that shows `kind` when motion is reduced.
pub fn rest_pose(kind: ActivityKind) -> Pose {
    let rest = Pose::REST;
    match kind {
        ActivityKind::Thinking => Pose {
            gaze_x: 1.0 / ART,
            gaze_y: -3.0 / ART,
            ..rest
        },
        ActivityKind::Editing => Pose { prop: 1.0, ..rest },
        ActivityKind::Delegating => Pose {
            claw_right: 8.0,
            point: 1.0,
            ..rest
        },
        ActivityKind::Waiting => Pose {
            claw_right: -20.0,
            raise: 1.0,
            gaze_y: WAIT_GAZE_Y,
            ..rest
        },
        _ => rest,
    }
}

/// An awake crab showing `kind` at `now_ms`: the breathing, blinking, claw-tapping idle loop
/// with the kind's own motion over it.
pub fn pose(kind: ActivityKind, now_ms: f64, reduced: bool) -> Pose {
    if reduced {
        return rest_pose(kind);
    }
    let blink = cycle(now_ms, 4600.0);
    let tap = cycle(now_ms, 4000.0);
    let idle = Pose {
        eyes_open: keys(blink, &[(0.0, 1.0), (0.94, 1.0), (0.97, 0.15), (1.0, 1.0)]),
        claw_right: keys(
            tap,
            &[
                (0.0, 0.0),
                (0.62, 0.0),
                (0.70, -10.0),
                (0.78, 2.0),
                (0.86, -10.0),
                (0.94, 0.0),
                (1.0, 0.0),
            ],
        ),
        ..Pose::breathing(now_ms, IDLE_PERIOD_MS)
    };
    act_out(kind, now_ms, idle)
}

fn act_out(kind: ActivityKind, now_ms: f64, idle: Pose) -> Pose {
    match kind {
        ActivityKind::Idle => idle,
        ActivityKind::Thinking => Pose {
            gaze_x: swing(now_ms, 3000.0, -1.0, 3.0) / ART,
            gaze_y: swing(now_ms, 3000.0, -3.0, -4.0) / ART,
            prop: cycle(now_ms, 1800.0),
            ..idle
        },
        ActivityKind::Reading | ActivityKind::Searching => Pose {
            gaze_x: swing(now_ms, 1600.0, -3.5, 3.5) / ART,
            prop: keys(
                cycle(now_ms, 3000.0),
                &[(0.0, 0.0), (0.6, 0.0), (0.8, 1.0), (1.0, 1.0)],
            ),
            ..idle
        },
        ActivityKind::Running => Pose {
            claw_left: swing(now_ms, 320.0, 0.0, -16.0),
            // Half a stroke behind, so the claws type in turn.
            claw_right: swing(now_ms - 160.0, 320.0, 0.0, 16.0),
            prop: cycle(now_ms, 1000.0),
            ..idle
        },
        ActivityKind::Editing => writing(cycle(now_ms, 1600.0), now_ms, idle),
        ActivityKind::Delegating => Pose {
            claw_right: swing(now_ms, 1400.0, 0.0, 14.0),
            point: 1.0,
            prop: cycle(now_ms, 1000.0),
            ..idle
        },
        ActivityKind::Error => Pose {
            shake_x: keys(
                cycle(now_ms, 3000.0),
                &[
                    (0.0, 0.0),
                    (0.03, -5.0),
                    (0.06, 5.0),
                    (0.09, -4.0),
                    (0.12, 3.0),
                    (0.15, 0.0),
                    (1.0, 0.0),
                ],
            ) / ART,
            prop: swing(now_ms, 1200.0, 0.0, 1.0),
            ..idle
        },
        ActivityKind::Waiting => Pose {
            gaze_y: WAIT_GAZE_Y,
            claw_right: swing(now_ms, 1100.0, -26.0, -8.0),
            raise: 1.0,
            tool_turn: swing(now_ms, 500.0, -10.0, 10.0),
            ..idle
        },
    }
}

/// The pencil's scribble at phase `p`, and the lines it leaves on the page.
fn writing(p: f32, now_ms: f64, idle: Pose) -> Pose {
    let path = |v: [f32; 3]| {
        keys(
            p,
            &[
                (0.0, 0.0),
                (0.25, v[0]),
                (0.5, v[1]),
                (0.75, v[2]),
                (1.0, 0.0),
            ],
        )
    };
    Pose {
        claw_right: 0.0,
        tool_x: path([-4.0, 2.0, -3.0]) / ART,
        tool_y: path([3.0, 6.0, 9.0]) / ART,
        tool_turn: path([-6.0, 3.0, -5.0]),
        prop: keys(
            cycle(now_ms, 3000.0),
            &[(0.0, 0.0), (0.35, 1.0), (1.0, 1.0)],
        ),
        ..idle
    }
}

/// A sleeping crab at `now_ms`: a slower breath and the "z" floating, nothing else.
pub fn sleeping_pose(now_ms: f64, reduced: bool) -> Pose {
    if reduced {
        return Pose::REST;
    }
    Pose {
        prop: swing(now_ms, 3200.0, 0.0, 1.0),
        ..Pose::breathing(now_ms, SLEEP_PERIOD_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn curve() -> impl Strategy<Value = Curve> {
        prop_oneof![Just(Curve::Hop), Just(Curve::Glow), Just(Curve::Reveal)]
    }

    #[test]
    fn a_curve_starts_at_zero_and_ends_at_one() {
        for c in Curve::ALL {
            assert_eq!(progress(c, 0.0, false), 0.0);
            assert_eq!(progress(c, c.duration_ms(), false), 1.0);
        }
    }

    #[test]
    fn hop_offset_starts_on_the_bench_and_lands_in_place() {
        assert_eq!(hop_offset(0.0, 120.0, 80.0), 120.0);
        assert_eq!(hop_offset(1.0, 120.0, 80.0), 0.0);
        assert!(
            hop_offset(0.5, 120.0, 80.0) < 60.0,
            "the arc rises above the straight line"
        );
    }

    #[test]
    fn frames_are_drawn_about_thirty_times_a_second() {
        assert!(frame_due(None, 0.0));
        assert!(!frame_due(Some(100.0), 116.7), "the next display refresh");
        assert!(frame_due(Some(100.0), 133.3), "the one after");
        assert!(frame_due(Some(100.0), 50.0), "a clock that went back");
    }

    #[test]
    fn flow_wraps_and_stands_still_when_reduced() {
        assert_eq!(flow_phase(0.0, false), 0.0);
        assert!((flow_phase(FLOW_PERIOD_MS / 2.0, false) - 0.5).abs() < 1e-6);
        assert_eq!(flow_phase(12345.0, true), 0.0);
    }

    #[test]
    fn flow_does_not_step_on_a_long_running_tab() {
        // A month of uptime: f32 milliseconds would be 256 ms apart here.
        let start = 1_900_000.0 * FLOW_PERIOD_MS;
        let p = flow_phase(start + 14.0, false);
        assert!((p - 0.01).abs() < 1e-5, "{p}");
    }

    #[test]
    fn the_idle_loop_bobs_blinks_and_taps() {
        assert_eq!(pose(ActivityKind::Idle, 0.0, false), Pose::REST);
        let mid = pose(ActivityKind::Idle, IDLE_PERIOD_MS / 2.0, false);
        assert_eq!((mid.bob_px, mid.breath), (-BOB_PX, 1.0));
        let blink = pose(ActivityKind::Idle, 4600.0 * 0.97, false);
        assert!((blink.eyes_open - 0.15).abs() < 1e-5, "{blink:?}");
        let tap = pose(ActivityKind::Idle, 4000.0 * 0.70, false);
        assert!((tap.claw_right + 10.0).abs() < 1e-4, "{tap:?}");
        assert_eq!(tap.claw_left, 0.0);
    }

    #[test]
    fn a_sleeper_breathes_slower_and_floats_its_z() {
        let mid = sleeping_pose(SLEEP_PERIOD_MS / 2.0, false);
        assert_eq!((mid.bob_px, mid.breath), (-BOB_PX, 1.0));
        assert_eq!((mid.claw_right, mid.eyes_open), (0.0, 1.0));
        assert_eq!(sleeping_pose(1600.0, false).prop, 1.0);
        assert_eq!(sleeping_pose(1600.0, true), Pose::REST);
    }

    #[test]
    fn each_kind_moves_as_the_mockup_draws_it() {
        use ActivityKind::*;
        let at = |k, t| pose(k, t, false);
        assert!(at(Thinking, 1500.0).gaze_y < 0.0, "eyes up");
        for k in [Reading, Searching] {
            assert!(at(k, 0.0).gaze_x < 0.0 && at(k, 800.0).gaze_x > 0.0);
            assert_eq!(at(k, 2700.0).prop, 1.0, "page turned");
        }
        let typing = at(Running, 160.0);
        assert!(typing.claw_left < 0.0 && typing.claw_right == 0.0);
        assert!(at(Running, 320.0).claw_right > 0.0);
        let writing = at(Editing, 400.0);
        assert!(writing.tool_x < 0.0 && writing.tool_y > 0.0 && writing.claw_right == 0.0);
        assert!(at(Delegating, 700.0).claw_right > 0.0, "points");
        assert!(at(Error, 90.0).shake_x < 0.0);
        assert_eq!(at(Error, 1000.0).shake_x, 0.0, "the shake is a short burst");
        assert!(at(Waiting, 0.0).claw_right < -20.0, "claw raised");
        assert!(at(Waiting, 0.0).tool_turn < 0.0, "bell rings");
    }

    #[test]
    fn resting_poses_still_tell_waiting_delegating_and_thinking_apart() {
        use ActivityKind::*;
        assert_eq!(rest_pose(Idle), Pose::REST);
        assert!(rest_pose(Waiting).claw_right < 0.0);
        assert!(rest_pose(Delegating).claw_right > 0.0);
        assert!(rest_pose(Thinking).gaze_y < 0.0);
        assert_eq!(rest_pose(Editing).prop, 1.0, "lines are drawn");
    }

    fn kind() -> impl Strategy<Value = ActivityKind> {
        prop::sample::select(ActivityKind::ALL.to_vec())
    }

    /// The shell's right edge, as `crab.wgsl` draws it.
    const SHELL_RIGHT: f32 = 0.84;

    #[test]
    fn a_still_waiting_claw_is_raised_and_a_still_delegating_one_points_out() {
        let up = right_claw(rest_pose(ActivityKind::Waiting));
        assert!(CLAW_REST.y - up.y >= 0.2, "lift {up:?}");
        let out = right_claw(rest_pose(ActivityKind::Delegating));
        assert!(out.x + out.rx - SHELL_RIGHT >= 0.35, "reach {out:?}");
        assert!(out.rx >= 1.8 * out.ry, "a finger, not a ball: {out:?}");
    }

    fn values(p: Pose) -> [f32; 14] {
        [
            p.bob_px,
            p.breath,
            p.eyes_open,
            p.gaze_x,
            p.gaze_y,
            p.claw_left,
            p.claw_right,
            p.raise,
            p.point,
            p.shake_x,
            p.tool_x,
            p.tool_y,
            p.tool_turn,
            p.prop,
        ]
    }

    proptest! {
        #[test]
        fn reduced_motion_is_at_the_end_value_at_t_zero(c in curve(), t in any::<f32>()) {
            prop_assert_eq!(progress(c, 0.0, true), 1.0);
            prop_assert_eq!(progress(c, t, true), 1.0);
        }

        #[test]
        fn progress_is_finite_clamped_and_never_panics(c in curve(), t in any::<f32>(), r in any::<bool>()) {
            let p = progress(c, t, r);
            prop_assert!(p.is_finite() && (0.0..=1.0).contains(&p), "{p}");
        }

        #[test]
        fn progress_is_monotone(c in curve(), a in -1.0e4f32..1.0e4, b in -1.0e4f32..1.0e4) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            prop_assert!(progress(c, lo, false) <= progress(c, hi, false));
        }

        #[test]
        fn hop_offset_is_finite_and_bounded(p in any::<f32>(), drop in any::<f32>(), size in any::<f32>()) {
            let y = hop_offset(p, drop, size);
            prop_assert!(y.is_finite());
            if drop.is_finite() && size.is_finite() && p.is_finite() && drop.abs() < 1.0e6 && size.abs() < 1.0e6 {
                prop_assert!(y.abs() <= drop.abs() + 0.12 * size.abs() + 1.0);
            }
        }

        #[test]
        fn the_idle_bob_repeats_every_period_and_stays_small(t in -1.0e9f64..1.0e9) {
            prop_assert!((3000.0..=5000.0).contains(&IDLE_PERIOD_MS));
            let a = pose(ActivityKind::Idle, t, false).bob_px;
            let b = pose(ActivityKind::Idle, t + IDLE_PERIOD_MS, false).bob_px;
            prop_assert!((a - b).abs() < 1e-3, "{a} {b}");
            prop_assert!(a.abs() <= 6.0, "{a}");
        }

        #[test]
        fn every_pose_curve_rests_under_reduced_motion(k in kind(), t in any::<f64>()) {
            prop_assert_eq!(pose(k, t, true), rest_pose(k));
            prop_assert_eq!(sleeping_pose(t, true), Pose::REST);
        }

        #[test]
        fn every_pose_curve_is_finite_and_small_for_any_time(k in kind(), t in any::<f64>(), r in any::<bool>()) {
            for p in [pose(k, t, r), sleeping_pose(t, r)] {
                for v in values(p) {
                    prop_assert!(v.is_finite() && v.abs() <= 30.0, "{p:?}");
                }
                prop_assert!((0.0..=1.0).contains(&p.eyes_open) && (0.0..=1.0).contains(&p.prop));
            }
        }

        /// Shares of the crab's size, so they hold at every size it is drawn.
        #[test]
        fn a_waiting_claw_stays_raised_and_bigger_clear_of_the_face(t in any::<f64>(), r in any::<bool>()) {
            let c = right_claw(pose(ActivityKind::Waiting, t, r));
            prop_assert!(CLAW_REST.y - c.y >= 0.18, "{c:?}");
            prop_assert!(c.rx * c.ry >= 1.5 * CLAW_REST.rx * CLAW_REST.ry, "{c:?}");
            // Above the eyes, the wig and the beret.
            prop_assert!(c.y + c.ry <= 0.3 || c.x - c.rx >= 0.75, "{c:?}");
        }

        #[test]
        fn a_delegating_claw_stays_pointed_past_the_shell(t in any::<f64>(), r in any::<bool>()) {
            let c = right_claw(pose(ActivityKind::Delegating, t, r));
            prop_assert!(c.x + c.rx - SHELL_RIGHT >= 0.35, "{c:?}");
            prop_assert!(c.x - c.rx >= 0.88, "clear of the headset cup: {c:?}");
            prop_assert!((0.35..=0.7).contains(&c.y), "level with the small crab: {c:?}");
        }

        #[test]
        fn flow_phase_stays_in_unit_range(t in any::<f64>(), r in any::<bool>()) {
            let p = flow_phase(t, r);
            prop_assert!((0.0..1.0).contains(&p), "{p}");
        }
    }
}
