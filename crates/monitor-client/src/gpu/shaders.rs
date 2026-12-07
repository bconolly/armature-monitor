//! The WGSL sources as the device hands them to the browser. One definition, so the
//! native test that validates them checks exactly what ships.

/// The crab shader with the accessory shapes appended to it.
pub const CRAB: &str = concat!(
    include_str!("../../shaders/crab.wgsl"),
    include_str!("../../shaders/accessory.wgsl"),
    include_str!("../../shaders/accessory_extra.wgsl")
);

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
        validate("crab+accessories", CRAB);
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
