//! The hand-written stylesheet repeats the palette's colours; this keeps the
//! two from drifting apart.

use monitor_core::palette::{TokenKind, CODE_BG, STAGE_BG};

const CSS: &str = include_str!("../../../web/style.css");
const TOKENS: &str = include_str!("../../../web/tokens.css");

/// The value of custom property `name` in tokens.css.
fn token(name: &str) -> Option<String> {
    TOKENS
        .split([';', '{', '}'])
        .filter_map(|d| d.split_once(':'))
        .find(|(n, _)| n.trim() == name)
        .map(|(_, v)| v.trim().to_string())
}

/// `var(--x)` read through tokens.css; any other value is returned as written.
fn resolve(v: &str) -> String {
    let v = v.trim();
    match v.strip_prefix("var(--").and_then(|r| r.strip_suffix(')')) {
        Some(n) => token(&format!("--{n}")).unwrap_or_else(|| panic!("no token --{n}")),
        None => v.to_string(),
    }
}

/// Every `#rgb`, `#rrggbb` or `#rrggbbaa` colour literal in `css`, as long lower-case
/// hex. An id selector such as `#code` is not a colour: it must be all hex digits of
/// those lengths and not run on into a name.
fn hex_literals(css: &str) -> Vec<String> {
    let b = css.as_bytes();
    let mut out = vec![];
    for (i, _) in css.match_indices('#') {
        let end = (i + 1..b.len())
            .find(|&j| !b[j].is_ascii_hexdigit())
            .unwrap_or(b.len());
        let ok_after = b
            .get(end)
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_'));
        if matches!(end - i - 1, 3 | 6 | 8) && ok_after {
            out.push(long_hex(&css[i..end]));
        }
    }
    out
}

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
        .any(|v| long_hex(&resolve(v)) == value)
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

/// Colours live in tokens.css, so editing one there is the only edit and the token tests
/// see it. A literal copy in style.css would drift unseen.
#[test]
fn style_css_holds_no_literal_of_a_token_value() {
    let tokens: Vec<(String, String)> = TOKENS
        .split([';', '{', '}'])
        .filter_map(|d| d.split_once(':'))
        .filter(|(n, v)| n.trim().starts_with("--") && v.trim().starts_with('#'))
        .map(|(n, v)| (n.trim().to_string(), long_hex(v)))
        .collect();
    assert!(tokens.len() > 20, "tokens.css read: {}", tokens.len());
    let literals = hex_literals(CSS);
    let copied: Vec<_> = tokens
        .iter()
        .filter(|(_, v)| literals.contains(v))
        .collect();
    assert!(copied.is_empty(), "use var(--name) for: {copied:?}");
}

#[test]
fn the_literal_scanner_reads_colours_and_not_ids() {
    let css = "#code .x { color: #EEE; background: #162431; } #add-a { x: #58c9a818 } #gate-dialog #abcdefg";
    assert_eq!(hex_literals(css), ["#eeeeee", "#162431", "#58c9a818"]);
}

#[test]
fn var_reads_through_tokens_css() {
    assert!(has_decl(
        "#x { color: var(--tok-plain); }",
        "color",
        "#eeeeee"
    ));
    assert!(!has_decl(
        "#x { color: var(--tok-plain); }",
        "color",
        "#eeeeef"
    ));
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
