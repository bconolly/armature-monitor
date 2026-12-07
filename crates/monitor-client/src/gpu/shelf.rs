//! The bench shelf as the one instance its shader reads. Geometry comes from the core layout.
//! Pure; only numbers leave this module.

use monitor_core::palette::{Rgb, SHELF};
use monitor_core::scene::Scene;

/// Floats in the instance: rect and colour (4 each).
pub const FLOATS: usize = 8;
pub const STRIDE: usize = FLOATS * 4;

/// `rect` is left, top, right, bottom in clip space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    pub rect: [f32; 4],
    pub colour: [f32; 4],
}

impl Quad {
    pub fn floats(&self) -> [f32; FLOATS] {
        let mut out = [0.0; FLOATS];
        out[..4].copy_from_slice(&self.rect);
        out[4..].copy_from_slice(&self.colour);
        out
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.floats()
            .into_iter()
            .flat_map(f32::to_ne_bytes)
            .collect()
    }
}

pub fn quad(scene: &Scene, width: f32, height: f32) -> Quad {
    let (w, h) = (width.max(1.0), height.max(1.0));
    let s = scene.shelf;
    let Rgb(r, g, b) = SHELF;
    Quad {
        rect: [
            s.left / w * 2.0 - 1.0,
            1.0 - s.top / h * 2.0,
            s.right / w * 2.0 - 1.0,
            1.0 - s.bottom / h * 2.0,
        ],
        colour: [r, g, b, 255].map(|c| f32::from(c) / 255.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::scene::layout;
    use proptest::prelude::*;

    #[test]
    fn the_quad_is_the_layout_shelf_in_clip_space() {
        let q = quad(&layout(960.0, 360.0, (960.0, 0.0), &[]), 960.0, 360.0);
        assert_eq!((q.rect[0], q.rect[2]), (-1.0, 1.0));
        assert!((q.rect[1] - -0.6).abs() < 1e-6, "{:?}", q.rect);
        assert!((q.rect[3] - -0.68).abs() < 1e-6, "{:?}", q.rect);
        assert_eq!(q.to_bytes().len(), STRIDE);
    }

    #[test]
    fn an_inset_shelf_keeps_its_edges_and_the_bytes_are_rect_then_colour() {
        let mut scene = layout(960.0, 360.0, (960.0, 0.0), &[]);
        (scene.shelf.left, scene.shelf.right) = (240.0, 720.0);
        let q = quad(&scene, 960.0, 360.0);
        assert_eq!((q.rect[0], q.rect[2]), (-0.5, 0.5));
        let Rgb(r, g, b) = SHELF;
        let colour = [r, g, b].map(|c| f32::from(c) / 255.0);
        assert_eq!(q.colour, [colour[0], colour[1], colour[2], 1.0]);
        let sent: Vec<f32> = q
            .to_bytes()
            .chunks_exact(4)
            .map(|c| f32::from_ne_bytes(c.try_into().unwrap()))
            .collect();
        assert_eq!(sent, [q.rect, q.colour].concat());
    }

    proptest! {
        #[test]
        fn the_quad_is_ordered_and_inside_clip_space(w in 1.0f32..4000.0, h in 1.0f32..4000.0) {
            let q = quad(&layout(w, h, (0.0, 0.0), &[]), w, h);
            prop_assert!(q.rect[0] < q.rect[2] && q.rect[3] < q.rect[1]);
            for f in q.rect {
                prop_assert!((-1.0001..=1.0001).contains(&f), "{:?}", q.rect);
            }
        }
    }
}
