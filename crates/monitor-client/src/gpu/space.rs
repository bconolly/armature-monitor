//! What every instance builder needs to hand pixels to a shader: the viewport, the clip-space
//! mapping and the guard against values that cannot be drawn.

/// The viewport in pixels. A zero or meaningless size is treated as one pixel.
pub(super) fn viewport(width: f32, height: f32) -> (f32, f32) {
    (width.max(1.0), height.max(1.0))
}

/// Pixel space (y down) to clip space (y up).
pub(super) fn clip(x: f32, y: f32, (w, h): (f32, f32)) -> (f32, f32) {
    (x / w * 2.0 - 1.0, 1.0 - y / h * 2.0)
}

/// `instance`, unless one of its `floats` cannot be drawn: an absurd viewport can overflow the
/// maths.
pub(super) fn finite_only<T>(instance: T, floats: &[f32]) -> Option<T> {
    floats.iter().all(|f| f.is_finite()).then_some(instance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_map_to_clip_space_over_a_viewport_of_at_least_one_pixel() {
        assert_eq!(viewport(800.0, 600.0), (800.0, 600.0));
        assert_eq!(viewport(0.0, f32::NAN), (1.0, 1.0));
        assert_eq!(clip(0.0, 0.0, (800.0, 600.0)), (-1.0, 1.0));
        assert_eq!(clip(800.0, 450.0, (800.0, 600.0)), (1.0, -0.5));
    }

    #[test]
    fn an_instance_with_a_number_that_cannot_be_drawn_is_dropped() {
        assert_eq!(finite_only('a', &[0.0, -1.5]), Some('a'));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(finite_only('a', &[0.0, bad]), None, "{bad}");
        }
    }
}
