//! WCAG 2.x contrast maths. Pure; no IO.

use crate::palette::Rgb;

/// Relative luminance in 0.0..=1.0.
pub fn relative_luminance(c: Rgb) -> f64 {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// Contrast ratio in 1.0..=21.0; symmetric in its arguments.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const BLACK: Rgb = Rgb(0, 0, 0);
    const WHITE: Rgb = Rgb(255, 255, 255);

    #[test]
    fn black_on_white_is_21() {
        assert!((contrast_ratio(BLACK, WHITE) - 21.0).abs() < 1e-9);
    }

    #[test]
    fn identical_colours_are_1() {
        assert!((contrast_ratio(Rgb(10, 200, 30), Rgb(10, 200, 30)) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn mid_grey_on_white_matches_wcag_reference() {
        // #777777 on white is the well-known 4.48:1 case.
        let r = contrast_ratio(Rgb(0x77, 0x77, 0x77), WHITE);
        assert!((r - 4.478).abs() < 0.01, "{r}");
    }

    fn rgb() -> impl Strategy<Value = Rgb> {
        (any::<u8>(), any::<u8>(), any::<u8>()).prop_map(|(r, g, b)| Rgb(r, g, b))
    }

    proptest! {
        #[test]
        fn contrast_is_symmetric(a in rgb(), b in rgb()) {
            prop_assert_eq!(contrast_ratio(a, b), contrast_ratio(b, a));
        }

        #[test]
        fn contrast_is_within_1_to_21(a in rgb(), b in rgb()) {
            let r = contrast_ratio(a, b);
            prop_assert!((1.0..=21.0 + 1e-9).contains(&r), "{}", r);
        }
    }
}
