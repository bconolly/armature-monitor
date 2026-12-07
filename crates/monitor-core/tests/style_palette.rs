//! The hand-written stylesheet repeats the palette's colours; this keeps the
//! two from drifting apart.

use monitor_core::palette::{TokenKind, CODE_BG, STAGE_BG};

const CSS: &str = include_str!("../../../web/style.css");

/// The declaration block of the first rule whose selector is exactly `sel`.
fn block<'a>(sel: &str) -> &'a str {
    let start = CSS
        .lines()
        .find(|l| l.starts_with(&format!("{sel} {{")))
        .unwrap_or_else(|| panic!("no rule for {sel}"));
    start
}

/// `#rgb` written out as `#rrggbb`, lower case.
fn long_hex(v: &str) -> String {
    let v = v.trim().to_ascii_lowercase();
    match v.strip_prefix('#') {
        Some(d) if d.len() == 3 => {
            format!("#{}", d.chars().flat_map(|c| [c, c]).collect::<String>())
        }
        _ => v,
    }
}

/// True when `rule` declares `prop` as `value`, comparing colours by value.
fn has_decl(rule: &str, prop: &str, value: &str) -> bool {
    let needle = format!("{prop}:");
    rule.split(['{', ';', '}'])
        .filter_map(|d| d.trim().strip_prefix(&needle))
        .any(|v| long_hex(v) == value)
}

#[test]
fn every_token_colour_matches_the_palette() {
    for k in TokenKind::ALL {
        let name = format!("{k:?}").to_ascii_lowercase();
        let rule = block(&format!("#code .tok-{name}"));
        assert!(
            has_decl(rule, "color", &k.colour().hex()),
            "{name}: {rule} vs {}",
            k.colour().hex()
        );
    }
}

#[test]
fn code_and_stage_backgrounds_match_the_palette() {
    let code = block("#code .code");
    assert!(
        has_decl(code, "background", &CODE_BG.hex()),
        "{code} vs {}",
        CODE_BG.hex()
    );
    let stage = block("#stage canvas");
    assert!(
        has_decl(stage, "background", &STAGE_BG.hex()),
        "{stage} vs {}",
        STAGE_BG.hex()
    );
}

#[test]
fn the_matcher_rejects_a_wrong_colour() {
    assert!(has_decl("#x { color: #eee; }", "color", "#eeeeee"));
    assert!(has_decl("#x { color: #eeeeee; }", "color", "#eeeeee"));
    assert!(!has_decl("#x { color: #eeeeef; }", "color", "#eeeeee"));
    assert!(!has_decl("#x { background: #eeeeee; }", "color", "#eeeeee"));
}
