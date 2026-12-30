//! The WGSL sources as the device hands them to the browser. One definition, so the
//! native test that validates them checks exactly what ships.

use monitor_core::anim::{CLAW_REST, SHOULDER};
use monitor_core::palette::{Rgb, PROP_TOKENS};
use monitor_core::props::{ART_RIGHT, ART_TOP};

/// The crab shader with the accessory shapes appended to it, its reach and claw taken from
/// the core so they are written once.
pub fn crab() -> String {
    let (sx, sy) = SHOULDER;
    let (cx, cy) = (CLAW_REST.x, CLAW_REST.y);
    let (rx, ry) = (CLAW_REST.rx, CLAW_REST.ry);
    let constants = format!(
        "const ART_RIGHT: f32 = {ART_RIGHT:?};\nconst ART_TOP: f32 = {ART_TOP:?};\n\
         const SHOULDER: vec2<f32> = vec2<f32>({sx:?}, {sy:?});\n\
         const CLAW_REST: vec2<f32> = vec2<f32>({cx:?}, {cy:?});\n\
         const CLAW_R: vec2<f32> = vec2<f32>({rx:?}, {ry:?});\n"
    );
    [
        constants.as_str(),
        include_str!("../../shaders/common.wgsl"),
        include_str!("../../shaders/crab.wgsl"),
        include_str!("../../shaders/accessory.wgsl"),
        include_str!("../../shaders/accessory_extra.wgsl"),
    ]
    .concat()
}

/// The prop shader, with its colours taken from the palette so they are written once.
pub fn prop() -> String {
    let colours: String = PROP_TOKENS
        .iter()
        .map(|(name, Rgb(r, g, b))| {
            let name = name.replace('-', "_").to_ascii_uppercase();
            format!("const {name}: vec3<f32> = vec3<f32>({r}.0, {g}.0, {b}.0) / 255.0;\n")
        })
        .collect();
    [
        colours.as_str(),
        include_str!("../../shaders/common.wgsl"),
        include_str!("../../shaders/prop.wgsl"),
    ]
    .concat()
}

pub const BEAM: &str = include_str!("../../shaders/beam.wgsl");

pub const SHELF: &str = include_str!("../../shaders/shelf.wgsl");

#[cfg(test)]
mod tests {
    use super::*;

    /// Parses and validates a shader the way a browser's compiler will, so a WGSL slip
    /// fails here and not as a blank canvas.
    fn validate(name: &str, src: &str) {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{name} does not parse: {}", e.emit_to_string(src)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name} does not validate: {e:?}"));
        let entries: Vec<_> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert!(
            entries.contains(&"vs_main") && entries.contains(&"fs_main"),
            "{name} entry points: {entries:?}"
        );
    }

    #[test]
    fn the_crab_shader_with_accessories_parses_and_validates() {
        validate("crab+accessories", &crab());
    }

    #[test]
    fn the_crab_shader_pads_its_quad_by_the_art_margin_the_layout_keeps_clear() {
        let want = format!("const PAD: f32 = {};", monitor_core::props::ART_PAD);
        assert!(crab().contains(&want), "{want}");
    }

    #[test]
    fn the_prop_shader_parses_and_validates_with_the_palette_colours() {
        let src = prop();
        assert!(src.contains("const PROP_RIM: vec3<f32> = vec3<f32>(195.0, 209.0, 220.0)"));
        validate("prop", &src);
    }

    #[test]
    fn the_beam_shader_parses_and_validates() {
        validate("beam", BEAM);
    }

    #[test]
    fn the_shelf_shader_parses_and_validates() {
        validate("shelf", SHELF);
    }
}
