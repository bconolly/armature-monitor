//! Animation curves for the crab scene. Pure: time in, a number out; no clock, no GPU.
//!
//! Every curve runs 0 to 1 and ends at 1. With reduced motion a curve is already at its end
//! value at t = 0, so nothing moves and state changes appear at once.

/// Length of one beam dash cycle.
pub const FLOW_PERIOD_MS: f32 = 1400.0;
/// How far the hop arc rises above the straight path, as a share of the crab's size.
const HOP_ARC: f32 = 0.12;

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
pub fn flow_phase(now_ms: f32, reduced: bool) -> f32 {
    if reduced || !now_ms.is_finite() {
        return 0.0;
    }
    let p = now_ms.rem_euclid(FLOW_PERIOD_MS) / FLOW_PERIOD_MS;
    if p < 1.0 {
        p
    } else {
        0.0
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
    fn flow_wraps_and_stands_still_when_reduced() {
        assert_eq!(flow_phase(0.0, false), 0.0);
        assert!((flow_phase(FLOW_PERIOD_MS / 2.0, false) - 0.5).abs() < 1e-6);
        assert_eq!(flow_phase(12345.0, true), 0.0);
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
        fn flow_phase_stays_in_unit_range(t in any::<f32>(), r in any::<bool>()) {
            let p = flow_phase(t, r);
            prop_assert!((0.0..1.0).contains(&p), "{p}");
        }
    }
}
