//! What each persona wears, as numbers for the shader: an id that picks the shape and an accent
//! colour for it. The shapes are drawn in `shaders/accessory.wgsl`. Pure; names never get here.

use super::accessory_extra;
use monitor_core::persona::Accessory;

/// The id the shader switches on. 0 draws nothing: the generic crab. 6 and 7 (Designer, Reader)
/// are drawn by `shaders/accessory_extra.wgsl`.
pub fn id(a: Accessory) -> f32 {
    match a {
        Accessory::None => 0.0,
        Accessory::ScrollAndGlasses => 1.0,
        Accessory::Headset => 2.0,
        Accessory::Magnifier => 3.0,
        Accessory::ShieldAndVisor => 4.0,
        Accessory::WigAndGavel => 5.0,
        Accessory::BeretAndBrush => 6.0,
        Accessory::Book => 7.0,
    }
}

/// The accent colour (RGBA, 0 to 1) of the accessory's main part: parchment, headset plastic,
/// lens glass, shield steel, wig grey.
pub fn accent(a: Accessory) -> [f32; 4] {
    match a {
        Accessory::ScrollAndGlasses => [0.96, 0.9, 0.7, 1.0],
        Accessory::Headset => [0.32, 0.4, 0.52, 1.0],
        Accessory::Magnifier => [0.7, 0.86, 0.96, 1.0],
        Accessory::ShieldAndVisor => [0.74, 0.8, 0.86, 1.0],
        Accessory::WigAndGavel => [0.8, 0.8, 0.88, 1.0],
        _ => accessory_extra::accent(a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::persona::NAMED;

    #[test]
    fn ids_are_distinct_and_the_five_drawn_personas_have_a_shape_and_colour() {
        let ids: std::collections::HashSet<u32> =
            NAMED.iter().map(|p| id(p.accessory) as u32).collect();
        assert_eq!(ids.len(), NAMED.len());
        for p in &NAMED[..5] {
            assert!((1.0..=5.0).contains(&id(p.accessory)));
            assert_eq!(accent(p.accessory)[3], 1.0, "{:?}", p.accessory);
        }
        assert_eq!(id(Accessory::None), 0.0);
    }

    #[test]
    fn accents_are_valid_colours() {
        for p in &NAMED {
            assert!(accent(p.accessory).iter().all(|c| (0.0..=1.0).contains(c)));
        }
    }
}
