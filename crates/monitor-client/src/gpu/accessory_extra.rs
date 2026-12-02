//! The Designer's beret and brush and the Reader's book, as numbers for the shader. The shapes
//! live in `shaders/accessory_extra.wgsl`. Also fixes what the generic crab draws: nothing.
//! Pure; names never get here.

use monitor_core::persona::Accessory;

/// What the shader needs to draw one accessory: the id it switches on and the accent colour
/// (RGBA, 0 to 1) of its main part. Id 0 with a zero accent draws nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawSpec {
    pub id: f32,
    pub accent: [f32; 4],
}

/// The draw spec of the accessories this module owns; `None` for the five drawn by
/// `accessory.wgsl`, and the generic crab's spec is the empty one.
pub fn spec(a: Accessory) -> Option<DrawSpec> {
    match a {
        Accessory::BeretAndBrush => Some(DrawSpec {
            id: 6.0,
            // Beret red; the brush tip reuses the crab's ink and body.
            accent: [0.78, 0.22, 0.3, 1.0],
        }),
        Accessory::Book => Some(DrawSpec {
            id: 7.0,
            // Warm page cream, so the book reads against the Reader's blue body.
            accent: [0.92, 0.82, 0.55, 1.0],
        }),
        Accessory::None => Some(DrawSpec {
            id: 0.0,
            accent: [0.0; 4],
        }),
        _ => None,
    }
}

/// Accent for an accessory this module owns, transparent black for any other.
pub fn accent(a: Accessory) -> [f32; 4] {
    spec(a).map_or([0.0; 4], |s| s.accent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::accessory;
    use monitor_core::persona::{persona_for, NAMED};
    use proptest::prelude::*;

    fn any_accessory() -> impl Strategy<Value = Accessory> {
        prop::sample::select(
            NAMED
                .iter()
                .map(|p| p.accessory)
                .chain([Accessory::None])
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn designer_and_reader_have_their_own_ids_and_opaque_accents() {
        let d = spec(Accessory::BeretAndBrush).unwrap();
        let r = spec(Accessory::Book).unwrap();
        assert_eq!((d.id, r.id), (6.0, 7.0));
        assert_eq!((d.accent[3], r.accent[3]), (1.0, 1.0));
        assert_ne!(d.accent, r.accent);
    }

    #[test]
    fn the_five_older_accessories_are_not_owned_here() {
        for p in &NAMED[..5] {
            assert!(spec(p.accessory).is_none(), "{:?}", p.accessory);
        }
    }

    #[test]
    fn generic_crab_draws_no_accessory_and_has_its_own_grey_blue_body() {
        let g = persona_for("");
        assert_eq!(accessory::id(g.accessory), 0.0);
        assert_eq!(accessory::accent(g.accessory), [0.0; 4]);
        // Grey-blue: blue leads red, and the body is unlike every named persona.
        assert!(g.body.2 > g.body.0);
        assert!(NAMED.iter().all(|p| p.body != g.body && p.shade != g.shade));
    }

    #[test]
    fn the_shared_accessory_api_serves_the_new_accessories() {
        for a in [Accessory::BeretAndBrush, Accessory::Book] {
            assert_eq!(accessory::id(a), spec(a).unwrap().id);
            assert_eq!(accessory::accent(a), spec(a).unwrap().accent);
        }
    }

    proptest! {
        #[test]
        fn every_persona_accessory_maps_to_a_finite_in_range_spec(a in any_accessory()) {
            let (id, ac) = (accessory::id(a), accessory::accent(a));
            prop_assert!(id.is_finite() && (0.0..=7.0).contains(&id));
            prop_assert!(ac.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)));
            // An accessory that draws something has an opaque accent.
            if id > 0.0 {
                prop_assert_eq!(ac[3], 1.0);
            }
        }
    }
}
