//! Persona lookup: the accessory and colour a crab wears for an agent name. Pure; no IO.

use crate::palette::Rgb;

/// Dark ink drawn on a chip and as the crab outline.
pub const INK: Rgb = Rgb(0x14, 0x20, 0x2b);

/// What a crab wears or carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Accessory {
    ScrollAndGlasses,
    Headset,
    Magnifier,
    ShieldAndVisor,
    WigAndGavel,
    BeretAndBrush,
    Book,
    None,
}

/// A crab look (accessory, body colour and its shade) and what it says while busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Persona {
    pub accessory: Accessory,
    pub body: Rgb,
    pub shade: Rgb,
    /// Role line for an awake agent with no tool to name. Fixed text, so nothing from a
    /// transcript can reach it.
    pub role: &'static str,
}

impl Persona {
    /// Text colour on the activity chip, whose fill is [`Persona::body`].
    pub fn chip_text(&self) -> Rgb {
        INK
    }
}

const ARCHITECT: Persona = Persona {
    accessory: Accessory::ScrollAndGlasses,
    body: Rgb(0x58, 0xc9, 0xa8),
    shade: Rgb(0x2f, 0x9d, 0x7c),
    role: "drawing up the design",
};
const DEVELOPER: Persona = Persona {
    accessory: Accessory::Headset,
    body: Rgb(0xd9, 0x96, 0x2b),
    shade: Rgb(0xa8, 0x6d, 0x12),
    role: "writing code",
};
const CODE_REVIEWER: Persona = Persona {
    accessory: Accessory::Magnifier,
    body: Rgb(0x7f, 0xb0, 0x69),
    shade: Rgb(0x4f, 0x8a, 0x3c),
    role: "reading the diff",
};
const SECURITY_REVIEWER: Persona = Persona {
    accessory: Accessory::ShieldAndVisor,
    body: Rgb(0xe0, 0x70, 0x5a),
    shade: Rgb(0xa8, 0x45, 0x2f),
    role: "checking trust edges",
};
const JUDGE: Persona = Persona {
    accessory: Accessory::WigAndGavel,
    body: Rgb(0xf4, 0xef, 0xe6),
    shade: Rgb(0xc9, 0xbf, 0xae),
    role: "weighing the evidence",
};
const DESIGNER: Persona = Persona {
    accessory: Accessory::BeretAndBrush,
    body: Rgb(0xc9, 0xa3, 0xff),
    shade: Rgb(0x8f, 0x6b, 0xd1),
    role: "sketching the screens",
};
const READER: Persona = Persona {
    accessory: Accessory::Book,
    body: Rgb(0x58, 0xa0, 0xc9),
    shade: Rgb(0x2f, 0x7a, 0xa3),
    role: "reading the docs",
};
/// Any agent without a named persona, including the main session.
const GENERIC: Persona = Persona {
    accessory: Accessory::None,
    body: Rgb(0xb8, 0xc4, 0xcf),
    shade: Rgb(0x7f, 0x93, 0xa3),
    role: "on the job",
};

/// The seven named personas, in a fixed order.
pub const NAMED: [Persona; 7] = [
    ARCHITECT,
    DEVELOPER,
    CODE_REVIEWER,
    SECURITY_REVIEWER,
    JUDGE,
    DESIGNER,
    READER,
];

/// Persona for an agent name. Total: unknown names, the empty string and the
/// main session all get the generic crab. Matching ignores case and treats
/// spaces, underscores and hyphens alike, so "Code reviewer" and
/// "code-reviewer" are one agent.
pub fn persona_for(name: &str) -> Persona {
    let key = name
        .trim()
        .chars()
        .map(|c| match c {
            ' ' | '_' => '-',
            c => c.to_ascii_lowercase(),
        })
        .collect::<String>();
    match key.as_str() {
        "architect" => ARCHITECT,
        "developer" => DEVELOPER,
        "code-reviewer" => CODE_REVIEWER,
        "security-reviewer" => SECURITY_REVIEWER,
        "judge" => JUDGE,
        "designer" => DESIGNER,
        "reader" => READER,
        _ => GENERIC,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contrast::contrast_ratio;
    use crate::palette::CODE_BG;
    use proptest::prelude::*;

    #[test]
    fn five_ux_personas_have_their_accessories() {
        assert_eq!(
            persona_for("Architect").accessory,
            Accessory::ScrollAndGlasses
        );
        assert_eq!(persona_for("developer").accessory, Accessory::Headset);
        assert_eq!(persona_for("Code reviewer").accessory, Accessory::Magnifier);
        assert_eq!(
            persona_for("security-reviewer").accessory,
            Accessory::ShieldAndVisor
        );
        assert_eq!(persona_for("Judge").accessory, Accessory::WigAndGavel);
    }

    #[test]
    fn designer_and_reader_are_named() {
        assert_eq!(persona_for("designer").accessory, Accessory::BeretAndBrush);
        assert_eq!(persona_for("Reader").accessory, Accessory::Book);
    }

    #[test]
    fn main_session_and_unknown_names_get_the_generic_crab() {
        for n in [
            "main",
            "main session",
            "",
            "Explore",
            "general-purpose",
            "  ",
        ] {
            assert_eq!(persona_for(n), GENERIC, "{n:?}");
        }
        assert_eq!(GENERIC.accessory, Accessory::None);
    }

    #[test]
    fn named_personas_and_generic_have_distinct_colours_and_accessories() {
        let all: Vec<Persona> = NAMED.iter().copied().chain([GENERIC]).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.body, b.body);
                assert_ne!(a.accessory, b.accessory);
            }
        }
    }

    #[test]
    fn chip_colours_meet_3_to_1() {
        for p in NAMED.iter().chain([&GENERIC]) {
            let text = contrast_ratio(p.chip_text(), p.body);
            let on_panel = contrast_ratio(p.body, CODE_BG);
            assert!(text >= 3.0, "{:?} text {text:.2}", p.accessory);
            assert!(on_panel >= 3.0, "{:?} on panel {on_panel:.2}", p.accessory);
        }
    }

    #[test]
    fn each_persona_has_its_static_role_line() {
        for (name, role) in [
            ("architect", "drawing up the design"),
            ("developer", "writing code"),
            ("code-reviewer", "reading the diff"),
            ("security-reviewer", "checking trust edges"),
            ("judge", "weighing the evidence"),
            ("designer", "sketching the screens"),
            ("reader", "reading the docs"),
            ("main", "on the job"),
            ("Explore", "on the job"),
        ] {
            assert_eq!(persona_for(name).role, role, "{name}");
        }
    }

    proptest! {
        #[test]
        fn every_name_gets_a_non_empty_role_line_from_the_fixed_set(s in any::<String>()) {
            let role = persona_for(&s).role;
            prop_assert!(!role.trim().is_empty());
            prop_assert!(NAMED.iter().chain([&GENERIC]).any(|p| p.role == role));
        }

        #[test]
        fn lookup_is_total_and_unknown_names_are_generic(s in any::<String>()) {
            let p = persona_for(&s);
            if !NAMED.contains(&p) {
                prop_assert_eq!(p, GENERIC);
            }
        }

        #[test]
        fn lookup_ignores_case_and_separators(i in 0usize..7) {
            let names = ["architect", "developer", "code-reviewer", "security-reviewer", "judge", "designer", "reader"];
            let n = names[i];
            prop_assert_eq!(persona_for(n), NAMED[i]);
            prop_assert_eq!(persona_for(&n.to_uppercase().replace('-', " ")), NAMED[i]);
        }
    }
}
