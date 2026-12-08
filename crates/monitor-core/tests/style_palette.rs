//! The hand-written stylesheet repeats the palette's colours; this keeps the
//! two from drifting apart.

use monitor_core::palette::{TokenKind, CODE_BG, STAGE_BG};

const CSS: &str = include_str!("../../../web/style.css");

/// Every line of `css` that opens a rule whose selector is exactly `sel`. Panics when
/// there is none, so a renamed selector cannot pass by matching nothing.
fn rules<'a>(css: &'a str, sel: &str) -> Vec<&'a str> {
    let open = format!("{sel} {{");
    let found: Vec<_> = css.lines().filter(|l| l.starts_with(&open)).collect();
    assert!(!found.is_empty(), "no rule for {sel}");
    found
}

/// True when every rule for `sel` declares `prop` as `value`, so a later rule that
/// overrides the colour is caught as well as a wrong first one.
fn every_rule_declares(css: &str, sel: &str, prop: &str, value: &str) -> bool {
    rules(css, sel).iter().all(|r| has_decl(r, prop, value))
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
        assert!(
            every_rule_declares(
                CSS,
                &format!("#code .tok-{name}"),
                "color",
                &k.colour().hex()
            ),
            "{name}: {:?} vs {}",
            rules(CSS, &format!("#code .tok-{name}")),
            k.colour().hex()
        );
    }
}

#[test]
fn code_and_stage_backgrounds_match_the_palette() {
    assert!(
        every_rule_declares(CSS, "#code .code", "background", &CODE_BG.hex()),
        "{:?} vs {}",
        rules(CSS, "#code .code"),
        CODE_BG.hex()
    );
    assert!(
        every_rule_declares(CSS, "#stage canvas", "background", &STAGE_BG.hex()),
        "{:?} vs {}",
        rules(CSS, "#stage canvas"),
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

#[test]
fn a_later_overriding_rule_is_caught() {
    let ok = "#a .b { color: #eee; }\n";
    assert!(every_rule_declares(ok, "#a .b", "color", "#eeeeee"));
    let overridden = "#a .b { color: #eee; }\n@media (x) {\n}\n#a .b { color: #111; }\n";
    assert!(!every_rule_declares(
        overridden, "#a .b", "color", "#eeeeee"
    ));
}

#[test]
#[should_panic(expected = "no rule for #a .c")]
fn a_missing_selector_panics() {
    rules("#a .b { color: #eee; }\n", "#a .c");
}
