//! Redaction of secrets and patient-identifier-like values, plus a deny-list
//! for paths that must never be read. This is a security control: when in
//! doubt, redact.
//!
//! Usage contract:
//! - `redact` must be applied to RAW text, before any JSON serialisation.
//!   Escaped forms are only partly handled (`\"password\":\"x\"` is).
//! - `path_denied` is lexical only. It does not resolve symlinks or `..`;
//!   the caller must canonicalise and confine paths first.
//! - Known limits, NOT covered by `redact`: PuTTY `.ppk` key files, a bare
//!   `auth` key (it would also take `author:`), a bare `Basic <b64>` without
//!   its `Authorization` header, other `Authorization` schemes, and Stripe
//!   `pk_` keys (public by design). An unquoted value (a spaced passphrase
//!   such as `password: two words`) shows every word after its first, and ends
//!   early at `;` or `)`. A value built by a call shows its argument unless a
//!   type annotation comes before it (`token = String::from("x")`); a typed
//!   binding without `:` (`var token string = "x"`) or with a type over 128
//!   chars is not read. A multi-line string literal is cut at its first line.
//!   curl's `-U`, a `-u` passed as separate array items, a user with an empty
//!   password (unless the user is itself a token shape) and a comma-setter
//!   `Authorization` value with no scheme are not covered. Nor are: a curl word
//!   joined from several quoted pieces (`-u "name":pw`, `a:b"c d"`, `$'..'`);
//!   a backtick value that runs past its line end (it is cut there, unless a
//!   backslash precedes the break (LF, CRLF or CR), which carries the value over
//!   it, as in a quoted value); a key
//!   set by a call (`.set("token", "x")`), by a chain of subscripts
//!   (`cfg["token"]["value"]`) or by an index that is not a string literal;
//!   compound operators outside `+=`, `-=`, `<<=`, `>>=`, `.=`, `??=`, `||=`
//!   and `&&=` (`^=`, `|=`, `*=`, `/=`, `%=`, `&=`); a chain of `=` bindings
//!   past its ninth link (`token = a = b` hides every link up to there, joined
//!   by a lone `=` only; a value that ends in `=` joins the next link, so
//!   base64 padding before a word is over-redacted). A backtick value is
//!   hidden to its closing run of backticks (a markdown span of the same run
//!   length), and a key in single backticks is read (a key inside a
//!   double-backtick span is not). `Authorization` with a type
//!   annotation (`: string =`) or a compound operator is read for `Basic`. A
//!   YAML continuation at the key's own indent is a sibling, not part of the
//!   value.
//!   Accepted over-redaction (fail closed): a JWT segment longer than 1 KiB
//!   is taken whole; token prefixes need no word boundary (`task_live_` plus
//!   ten letters reads as a Stripe key); a URL tail of digits followed by
//!   `@` in the same token is read as a password (`https://host:8080/a@b`);
//!   with a `:` before the first `/`, a token that outruns 256 chars with no
//!   `@` is redacted from the colon to its end; a password followed by `@`
//!   and a path takes the last `@` (`https://u:p@host/@me` loses the host);
//!   a YAML value that starts on the key line and reaches its line end takes
//!   every deeper line after it (so a terminated quote does too, on the
//!   second pass); YAML tags and anchors over 256 chars in all take the rest
//!   of their line; any `-u name:value` is read as curl's, unless both parts
//!   are numbers; input past the scan bound loses its last 4 KiB; a literal
//!   compared with `==` to a secret key is read as its value.

#[cfg(test)]
mod planted;
mod scan;
mod tokens;
pub(crate) mod visible;

use scan::match_at;
use serde::{Deserialize, Serialize};
pub use visible::{redact_body, redact_line};

/// Text that has been through [`redact_body`]: the only type an edit body can
/// have. The field is private and every way in, deserialising included, runs
/// the redactor. It is a plain string in JSON, and `Debug` shows no content.
///
/// ```
/// let body = monitor_core::redact::Redacted::body("let x = 1;");
/// assert_eq!(body.as_str(), "let x = 1;");
/// ```
///
/// Raw text cannot be wrapped by hand:
///
/// ```compile_fail,E0423
/// use monitor_core::redact::Redacted;
/// let body = Redacted(String::from("let x = 1;"));
/// ```
///
/// nor changed once it is inside:
///
/// ```compile_fail,E0616
/// let mut body = monitor_core::redact::Redacted::body("");
/// body.0.push_str("let x = 1;");
/// ```
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String")]
pub struct Redacted(String);

impl Redacted {
    pub fn body(text: &str) -> Self {
        Self(redact_body(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<&str> for Redacted {
    fn from(text: &str) -> Self {
        Self::body(text)
    }
}

impl From<String> for Redacted {
    fn from(text: String) -> Self {
        Self::body(&text)
    }
}

impl std::fmt::Debug for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Redacted(..)")
    }
}

const MAX_BYTES: usize = 16 * 1024;
/// Extra input beyond the cap that the scan may see, so a secret starting
/// before the cap is matched whole. `redact` bounds its input to the sum.
const SCAN_MARGIN: usize = 4 * 1024;
/// The most input any redaction reads.
pub const MAX_SCANNED_BYTES: usize = MAX_BYTES + SCAN_MARGIN;
pub(crate) const MARK: &str = "[REDACTED]";
const TRUNC: &str = "…[truncated]";
/// Cap on identifier-tail scanning so pathological input stays linear-ish.
const IDENT_SCAN_CAP: usize = 64;

/// Characters that show nothing but reorder or split text: controls, line
/// separators, annotation marks, Unicode's default-ignorable code points
/// (soft hyphen, joiners, bidi marks, fillers, variation selectors, tags) and
/// its other format characters (the Arabic number signs among them).
/// One inside a secret hides part of it from [`redact`]; text that may hold
/// them goes through [`redact_body`] or [`redact_line`], which drop them.
pub fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}'
            | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}' | '\u{8e2}'
            | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// Cuts `text` to the scan bound on a char boundary; the flag says it was cut.
fn bound_input(text: &str) -> (&str, bool) {
    if text.len() <= MAX_SCANNED_BYTES {
        return (text, false);
    }
    (&text[..char_floor(text, MAX_SCANNED_BYTES)], true)
}

/// Passes `redact` may take to reach a fixed point. Two cover every case seen
/// so far (a replacement can expose a new match next to the marker); four is
/// headroom, and the bound keeps the work linear.
const MAX_PASSES: usize = 4;

/// Replace secret-like and identifier-like substrings with `[REDACTED]`, then
/// truncate to 16 KiB (on a char boundary) with a `…[truncated]` suffix.
/// Redaction runs before truncation so a cut can never leave half a secret.
///
/// Input longer than the cap plus a 4 KiB margin is cut first, so the scan
/// never reads more than that; callers should still bound their reads. The
/// scan repeats until its output stops changing, which makes `redact`
/// idempotent even when a replacement creates a new match beside the marker.
pub fn redact(text: &str) -> String {
    let mut cur = pass(text);
    for _ in 0..MAX_PASSES {
        let next = pass(&cur);
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

fn pass(text: &str) -> String {
    let (text, bounded) = bound_input(text);
    // Text we already truncated: scan the body only, so the suffix we added
    // is never mistaken for a value, then put the suffix back.
    let (body, had_suffix) = split_suffix(text);
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < chars.len() {
        // Boundaries are judged on what was emitted, so a second pass sees the
        // same boundaries as the first.
        let prev = out.chars().next_back();
        if let Some((keep_end, end)) = match_at(&chars, i, prev, &[]) {
            out.extend(&chars[i..keep_end]);
            if end > keep_end {
                out.push_str(MARK);
            }
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    if bounded {
        // The end of what was read may hold part of a secret too short to
        // match: drop a margin, however far earlier redactions pulled it in.
        out.truncate(char_floor(&out, out.len().saturating_sub(SCAN_MARGIN)));
    }
    if out.len() > MAX_BYTES || bounded || had_suffix {
        cut_to_cap(&mut out);
    }
    out
}

/// Splits our own truncation suffix off text that is within the output bound.
fn split_suffix(text: &str) -> (&str, bool) {
    match text.strip_suffix(TRUNC) {
        Some(body) if text.len() <= MAX_BYTES + TRUNC.len() => (body, true),
        _ => (text, false),
    }
}

/// The last char boundary of `text` at or before `at`.
fn char_floor(text: &str, at: usize) -> usize {
    let mut cut = at.min(text.len());
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    cut
}

/// Cuts `out` to the cap on a char boundary and appends the suffix.
fn cut_to_cap(out: &mut String) {
    let mut cut = char_floor(out, MAX_BYTES);
    // A cut inside a digit run can leave a prefix that is itself a match
    // (a 10-digit prefix of a longer run, a partial 4-5-1 group). Every
    // such match ends in a digit, so dropping trailing digits is enough;
    // stepping back over spaces or hyphens too would split a following
    // `key = value` assignment at the cap and break idempotence. The PEM,
    // URL userinfo and next-line matchers end on a non-digit, but a cut
    // prefix of their output cannot start a new match: PEM and URL matches
    // are already the marker, and a cut marker is repaired by the next pass.
    while cut > 0 && out.as_bytes()[cut - 1].is_ascii_digit() {
        cut -= 1;
    }
    out.truncate(cut);
    out.push_str(TRUNC);
}

// Deny-list tables. Keep in step with the deny list in Armature's
// settings.json; all entries are lowercase and matched against lowercased
// path components.
/// Directories denied anywhere in the path (also when they are the last component).
const DENY_DIRS: &[&str] = &[
    ".ssh",
    ".aws",
    ".git",
    ".kube",
    ".wrangler",
    "secrets",
    ".secrets",
];
/// Exact file names.
const DENY_NAMES: &[&str] = &[
    "token.json",
    ".git-credentials",
    "kubeconfig",
    ".npmrc",
    ".netrc",
    ".pypirc",
    ".pgpass",
    ".htpasswd",
    ".vault-token",
    ".envrc",
    ".secrets",
];
/// File-name prefixes.
const DENY_PREFIXES: &[&str] = &[
    ".env",
    ".dev.vars",
    "id_rsa",
    "id_dsa",
    "id_ed25519",
    "id_ecdsa",
    "secrets.",
    "kubeconfig",
];
/// File-name prefixes that are denied only when the name ends in `.json`.
const DENY_JSON_PREFIXES: &[&str] = &["credentials", "client_secret"];
/// File-name suffixes.
const DENY_SUFFIXES: &[&str] = &[
    ".pem",
    ".key",
    ".p12",
    ".pfx",
    ".jks",
    ".keystore",
    ".ppk",
    ".kdbx",
    ".tfvars",
    ".tfstate",
];
/// Substrings of the file name (e.g. `terraform.tfstate.backup`).
const DENY_CONTAINS: &[&str] = &[".tfstate."];

/// True for paths that must never be read or surfaced. Accepts `/` and `\\`
/// separators; matching is case-insensitive and ignores trailing dots and
/// spaces on a component (`server.pem.`). Lexical only.
///
/// The whole path is judged, whatever its length, both as it came and with
/// every [`invisible`] character removed, so none can split a denied part.
pub fn path_denied(path: &str) -> bool {
    let shown: String = path.chars().filter(|c| !invisible(*c)).collect();
    parts_denied(path) || parts_denied(&shown)
}

fn parts_denied(path: &str) -> bool {
    let norm = path.replace('\\', "/").to_lowercase();
    let comps: Vec<&str> = norm
        .split('/')
        .map(|s| s.trim_end_matches(['.', ' ']))
        .filter(|s| !s.is_empty())
        .collect();
    let Some((name, dirs)) = comps.split_last() else {
        return false;
    };
    if dirs.iter().chain([name]).any(|d| DENY_DIRS.contains(d)) {
        return true;
    }
    if *name == "config.json" && dirs.last() == Some(&".docker") {
        return true;
    }
    if dirs.last() == Some(&".cargo") && (*name == "credentials" || *name == "credentials.toml") {
        return true;
    }
    DENY_NAMES.contains(name)
        || (name.starts_with("secrets") && name.ends_with(".toml"))
        || DENY_PREFIXES.iter().any(|p| name.starts_with(p))
        || (name.ends_with(".json") && DENY_JSON_PREFIXES.iter().any(|p| name.starts_with(p)))
        || DENY_SUFFIXES.iter().any(|x| name.ends_with(x))
        || DENY_CONTAINS.iter().any(|x| name.contains(x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_api_key_shapes() {
        for s in [
            "key sk-FAKEFAKEFAKEFAKEFAKE0000 end",
            "key ghp_FAKEFAKEFAKEFAKEFAKE0000 end",
            "key AKIAFAKEFAKEFAKE0000 end",
        ] {
            let out = redact(s);
            assert!(out.contains("[REDACTED]"), "{out}");
            assert!(!out.contains("FAKEFAKE"), "{out}");
            assert!(out.starts_with("key ") && out.ends_with(" end"), "{out}");
        }
    }

    #[test]
    fn redacts_assignments() {
        let out = redact("password = \"hunter2\"");
        assert_eq!(out, "password = [REDACTED]");
        assert!(!redact("DB_PASSWORD=hunter2\nnext").contains("hunter2"));
        assert!(redact("DB_PASSWORD=hunter2\nnext").ends_with("\nnext"));
        assert!(!redact("{\"api_key\": \"abc123\"}").contains("abc123"));
        assert!(!redact("TOKEN: 'abc123'").contains("abc123"));
        assert!(!redact("secret=abc").contains("abc"));
    }

    #[test]
    fn redacts_bearer() {
        let out = redact("Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123");
        assert!(!out.contains("abcdefghij"), "{out}");
        assert!(out.contains("[REDACTED]"));
        assert!(!redact("bearer abcdefghijklmnopqrstuvwxyz").contains("abcdefgh"));
    }

    #[test]
    fn redacts_medicare_like_number() {
        assert!(!redact("id 1234567890 here").contains("1234567890"));
        assert!(!redact("id 1234 56789 0 here").contains("56789"));
        assert!(!redact("id 1234-56789-0 here").contains("56789"));
    }

    #[test]
    fn leaves_ordinary_code_alone() {
        let code = "fn add(a: u32, b: u32) -> u32 {\n    a + b // 12345 items\n}\nlet task-name = \"build\";";
        assert_eq!(redact(code), code);
    }

    #[test]
    fn truncates_to_cap() {
        let big = "a".repeat(40_000);
        let out = redact(&big);
        assert!(out.ends_with("…[truncated]"));
        assert!(out.len() <= 16 * 1024 + "…[truncated]".len());
        // multibyte straddling the cap must not panic
        let emoji = "é😀".repeat(20_000);
        let out = redact(&emoji);
        assert!(out.ends_with("…[truncated]"));
    }

    #[test]
    fn handles_non_ascii_without_panic() {
        let out = redact("café 😀 password = \"pässwörd\" naïve sk-FAKEFAKEFAKEFAKEFAKE0000 ✓");
        assert!(!out.contains("pässwörd"));
        assert!(!out.contains("FAKEFAKE"));
        assert!(out.contains("café 😀"));
        assert!(out.ends_with(" ✓"));
    }

    #[test]
    fn path_denied_covers_env_pem_ssh_git() {
        for p in [
            ".env",
            "app/.env.local",
            "x/.dev.vars",
            ".dev.vars.prod",
            "certs/server.pem",
            "a/b/tls.key",
            "home/id_rsa",
            "home/id_rsa.pub",
            "home/.ssh/config",
            ".aws/credentials",
            "a/secrets.yaml",
            "cfg/credentials-prod.json",
            "credentials.json",
            "repo/.git/config",
            "infra/terraform.tfstate",
            r"C:\proj\.ENV",
            r"proj\.ssh\known_hosts",
            "A/SERVER.PEM",
            "a/Secrets.json",
            "a/store.p12",
            "a/store.pfx",
            "a/store.jks",
            "a/app.keystore",
            "a/putty.ppk",
            "a/db.kdbx",
            "a/id_dsa",
            "a/id_ed25519",
            "a/id_ecdsa",
            "a/client_secret_123.json",
            "a/token.json",
            "a/.git-credentials",
            "infra/prod.tfvars",
            "infra/terraform.tfstate.backup",
            "a/kubeconfig",
            "a/.kube/config",
            "a/.npmrc",
            "a/.netrc",
            "a/.pypirc",
            "a/.pgpass",
            "a/.htpasswd",
            "a/.vault-token",
            "a/.envrc",
            "a/.wrangler/state/x",
            "a/.docker/config.json",
            "a/secrets/x.txt",
            "a/.secrets/x.txt",
            "a/.secrets",
            "a/server.pem.",
            "a/server.pem ",
            "a/.ENV. ",
        ] {
            assert!(path_denied(p), "{p}");
        }
    }

    #[test]
    fn path_denied_false_for_src_main_rs() {
        for p in [
            "src/main.rs",
            "crates/x/src/lib.rs",
            "README.md",
            ".gitignore",
            "docs/environment.md",
            "src/keyboard.rs",
            "a/.docker/other.json",
            "a/config.json",
            "a/tokens.rs",
        ] {
            assert!(!path_denied(p), "{p}");
        }
    }

    #[test]
    fn redacts_long_identifier_numbers() {
        assert!(!redact("ihi 8003000000000000 x").contains("8003"));
        assert!(!redact("ihi 8003 0000 0000 0000 x").contains("8003"));
        assert!(!redact("ihi 8003-0000-0000-0000 x").contains("0000"));
    }

    #[test]
    fn redacts_json_forms() {
        let plain = redact("{\"password\":\"x1y2\",\"a\":1}");
        assert!(!plain.contains("x1y2"), "{plain}");
        assert!(plain.contains("\"a\":1"), "{plain}");
        let escaped = redact("\"content\": \"{\\\"password\\\":\\\"x1y2\\\",\\\"a\\\":1}\"");
        assert!(!escaped.contains("x1y2"), "{escaped}");
        assert!(escaped.contains("[REDACTED]"));
    }

    #[test]
    fn truncates_exactly_at_cap_with_multibyte_boundary() {
        // 'é' occupies bytes 16383..16385, straddling the 16384 cap.
        let text = format!("{}é{}", "a".repeat(16_383), "b".repeat(10));
        let out = redact(&text);
        assert!(std::str::from_utf8(out.as_bytes()).is_ok());
        assert!(out.len() <= 16_384 + "…[truncated]".len());
        assert_eq!(out, format!("{}…[truncated]", "a".repeat(16_383)));
        // exactly at the cap: no truncation
        let exact = "a".repeat(16_384);
        assert_eq!(redact(&exact), exact);
    }

    #[test]
    fn path_denied_cargo_credentials_and_secrets_toml() {
        for p in [
            "a/.cargo/credentials",
            "a/.cargo/credentials.toml",
            "a/Secrets.toml",
            "secrets-prod.toml",
            "a/secretsprod.toml",
            "a/SECRETS_x.TOML",
        ] {
            assert!(path_denied(p), "{p}");
        }
        for p in [
            "docs/secrets_policy.md",
            "a/credentials",
            "a/.cargo/config.toml",
            "a/secrets_policy.rs",
        ] {
            assert!(!path_denied(p), "{p}");
        }
    }

    #[test]
    fn path_denied_parity_with_armature_deny_list() {
        let raw = include_str!("../../../monitor-server/tests/fixtures/armature-deny.json");
        let v: serde_json::Value = serde_json::from_str(raw).unwrap();
        let entries = v["deny"].as_array().unwrap();
        assert!(entries.len() > 50);
        for e in entries {
            let e = e.as_str().unwrap();
            let glob = e
                .strip_prefix("Read(")
                .and_then(|x| x.strip_suffix(')'))
                .unwrap();
            let sample = glob.replace("**", "a/b").replace('*', "x");
            assert!(path_denied(&sample), "{e} -> {sample}");
        }
    }

    #[test]
    fn redacts_escaped_value_with_escaped_backslash_and_quote() {
        let t = r#"{\"password\":\"a\\\"b\",\"id\":1}"#;
        let out = redact(t);
        assert!(!out.contains("a\\") && !out.contains("b\\\""), "{out}");
        assert!(out.contains(r#"\"id\":1"#), "{out}");
        // value ending in an escaped backslash, then terminator
        let t2 = r#"{\"password\":\"ab\\\\\",\"id\":2}"#;
        let out2 = redact(t2);
        assert!(!out2.contains("ab"), "{out2}");
        // unterminated: no panic
        let _ = redact(r#"\"password\":\"abc\"#);
        let _ = redact("\\\"password\\\":\\\"é\\\\");
    }

    #[test]
    fn redacting_twice_equals_once() {
        let keyed = redact("passwordsk-1234567890=:");
        assert_eq!(redact(&keyed), keyed);
        let glued = redact("1234567890Bearer abcdefghijklmnopqrstuvwxyz");
        assert_eq!(redact(&glued), glued);
        let once = redact("password:A");
        assert_eq!(once, "password:[REDACTED]");
        assert_eq!(redact(&once), once);
        // a value glued to our marker is still redacted
        assert!(!redact("password:[REDACTED]hunter2").contains("hunter2"));
        let t = format!("{}{}", "a".repeat(16_374), "a\u{b}\0𐀀𐀀");
        let cut = redact(&t);
        assert_eq!(redact(&cut), cut);
    }

    #[test]
    fn unicode_space_after_a_separator_at_the_cap_stays_idempotent() {
        for sp in ["\u{a0}", "\u{3000}", "\u{2003}"] {
            for sep in [":", "=", ": ", " = "] {
                for pad in 16_340..16_400 {
                    let s = format!("{} password{sep}{sp}hunter2", "a".repeat(pad));
                    let once = redact(&s);
                    assert_eq!(redact(&once), once, "{sp:?} {sep:?} {pad}");
                }
            }
        }
    }

    /// Unicode's format characters (general category Cf).
    const FORMAT: [(char, char); 21] = [
        ('\u{ad}', '\u{ad}'),
        ('\u{600}', '\u{605}'),
        ('\u{61c}', '\u{61c}'),
        ('\u{6dd}', '\u{6dd}'),
        ('\u{70f}', '\u{70f}'),
        ('\u{890}', '\u{891}'),
        ('\u{8e2}', '\u{8e2}'),
        ('\u{180e}', '\u{180e}'),
        ('\u{200b}', '\u{200f}'),
        ('\u{202a}', '\u{202e}'),
        ('\u{2060}', '\u{2064}'),
        ('\u{2066}', '\u{206f}'),
        ('\u{feff}', '\u{feff}'),
        ('\u{fff9}', '\u{fffb}'),
        ('\u{110bd}', '\u{110bd}'),
        ('\u{110cd}', '\u{110cd}'),
        ('\u{13430}', '\u{1343f}'),
        ('\u{1bca0}', '\u{1bca3}'),
        ('\u{1d173}', '\u{1d17a}'),
        ('\u{e0001}', '\u{e0001}'),
        ('\u{e0020}', '\u{e007f}'),
    ];

    #[test]
    fn every_format_character_is_invisible_and_cannot_split_a_secret() {
        for c in FORMAT.iter().flat_map(|&(a, b)| a..=b) {
            assert!(invisible(c), "{c:?}");
            let s = ["gh", "p_", "QQQQQQQQQQ", &c.to_string(), "QQQQQQQQQQQQ"].concat();
            assert!(!redact_line(&s).contains("QQQ"), "{c:?}");
            assert!(!redact_body(&s).contains("QQQ"), "{c:?}");
        }
    }

    /// A private key block that redacts to the marker, long enough that what
    /// follows it ends `at` bytes into the input.
    fn shrinking_filler(at: usize) -> String {
        let begin = ["-----BEGIN PRIVATE", " KEY-----\n"].concat();
        let end = ["\n-----END PRIVATE", " KEY-----\n"].concat();
        let body = "a".repeat(at - begin.len() - end.len());
        [begin, body, end].concat()
    }

    /// Prefixes of the shapes that need a minimum body, built at run time.
    fn cuttable() -> Vec<String> {
        vec![
            ["sk", "_live_"].concat(),
            ["whsec", "_"].concat(),
            ["xo", "xb-"].concat(),
            ["hooks.slack", ".com/services/"].concat(),
            ["gh", "p_"].concat(),
            ["ey", "J"].concat(),
            ["Bear", "er "].concat(),
            ["https://u:", ""].concat(),
        ]
    }

    #[test]
    fn a_token_cut_at_the_scan_bound_leaves_no_body_character() {
        for prefix in cuttable() {
            for kept in 1..40 {
                let at = MAX_SCANNED_BYTES - prefix.len() - kept;
                let s = format!("{}{prefix}{}", shrinking_filler(at), "Q".repeat(60));
                let out = redact(&s);
                assert!(!out.contains('Q'), "{prefix} {kept}: {out:?}");
                assert!(out.ends_with(TRUNC), "{out:?}");
                assert_eq!(redact(&out), out);
            }
        }
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        /// Mixes arbitrary text with fragments that exercise every matcher.
        fn spicy() -> impl Strategy<Value = String> {
            let frag = prop::sample::select(vec![
                "password",
                "token",
                "secret",
                "api_key",
                "=",
                ":",
                "\\\"",
                "\"",
                "'",
                "\\",
                "Bearer ",
                "sk-",
                "ghp_",
                "AKIA",
                "1234567890",
                "1234 56789 0",
                " ",
                "\n",
                "é",
                "😀",
                "[REDACTED]",
                "…[truncated]",
            ]);
            prop::collection::vec(prop_oneof![frag.prop_map(String::from), ".{0,12}"], 0..60)
                .prop_map(|v| v.concat())
        }

        #[test]
        fn cut_does_not_create_a_match() {
            // 16_373 + space puts a 10-digit prefix of a 15-digit run at the cap.
            for tail in ["123456789012345", "1234 56789 1234", "1234 56789 12"] {
                let s = format!("{} {tail}", "a".repeat(16_373));
                let once = redact(&s);
                assert_eq!(redact(&once), once, "tail {tail}");
                assert!(!once.contains("1234567890"));
            }
        }

        #[test]
        fn cut_after_assignment_is_idempotent_and_hides_value() {
            for tail in [
                " password = \"x\"",
                " \"key\": \"x\"",
                " token: x",
                " password = hunter2secret",
            ] {
                let s = format!("{}{tail}", "a".repeat(16_372));
                let once = redact(&s);
                assert_eq!(redact(&once), once, "tail {tail}");
                assert!(!once.contains("hunter2secret"));
            }
        }

        #[test]
        fn long_space_and_hyphen_runs_do_not_collapse_output() {
            let s = format!("a{}", " ".repeat(20_000));
            assert!(redact(&s).len() > 16_000);
            let s = format!("a{}", "-".repeat(20_000));
            assert!(redact(&s).len() > 16_000);
        }

        proptest! {
            #[test]
            fn any_cut_token_is_hidden_wherever_the_filler_leaves_it(
                which in 0usize..cuttable().len(),
                kept in 1usize..200,
                gap in "[ a-z\n]{0,40}",
            ) {
                let prefix = &cuttable()[which];
                let at = MAX_SCANNED_BYTES - prefix.len() - kept - gap.len();
                let s = format!("{}{gap}{prefix}{}", shrinking_filler(at), "Q".repeat(240));
                let out = redact(&s);
                prop_assert!(!out.contains('Q'), "{:?}", out);
                prop_assert_eq!(redact(&out), out);
            }

            #[test]
            fn idempotent_with_unicode_space_straddling_the_cap(
                pad in 16_340usize..16_400,
                key in prop::sample::select(vec!["password", "\"token\"", "secret", "x-api-key"]),
                sep in prop::sample::select(vec![":", "=", ": ", " = "]),
                sp in "[\u{a0}\u{3000}\u{2003}]{1,3}",
                val in ".{0,12}",
            ) {
                let s = format!("{} {key}{sep}{sp}{val}", "a".repeat(pad));
                let once = redact(&s);
                prop_assert_eq!(redact(&once), once);
            }

            #[test]
            fn idempotent_with_assignment_at_cap(
                pad in 16_340usize..16_390,
                key in prop::sample::select(vec!["password", "\"key\"", "token", "api_key", "secret"]),
                sep in prop::sample::select(vec![" = ", ": ", "=", " : "]),
                val in prop::sample::select(vec!["\"x\"", "x", "hunter2secret", "'v'", "\u{a0}x", "\u{3000}x"]),
            ) {
                let s = format!("{} {key}{sep}{val}", "a".repeat(pad));
                let once = redact(&s);
                prop_assert_eq!(redact(&once), once);
            }

            #[test]
            fn bound_input_cuts_only_past_the_limit_on_a_char_boundary(s in ".{20000,21000}") {
                let (b, cut) = bound_input(&s);
                prop_assert!(b.len() <= MAX_BYTES + SCAN_MARGIN);
                prop_assert_eq!(cut, s.len() > MAX_BYTES + SCAN_MARGIN);
                prop_assert!(s.starts_with(b));
                // The margin itself is pinned: a cut keeps nearly all of 20 KiB.
                prop_assert!(!cut || b.len() >= 20 * 1024 - 3);
            }

            #[test]
            fn never_panics(s in prop_oneof![any::<String>(), spicy()]) {
                let _ = redact(&s);
            }

            #[test]
            fn idempotent(s in prop_oneof![any::<String>(), spicy()]) {
                let once = redact(&s);
                prop_assert_eq!(redact(&once), once);
            }

            #[test]
            fn idempotent_around_cap(pad in 16_370usize..16_400, tail in ".{0,40}", ch in prop::sample::select(vec!["a", "é", "😀"])) {
                let s = format!("{}{tail}", ch.repeat(pad));
                let once = redact(&s);
                prop_assert_eq!(redact(&once), once);
            }

            #[test]
            fn idempotent_with_digit_tail_at_cap(pad in 16_360usize..16_400, tail in "[0-9 -]{0,40}") {
                let s = format!("{} {tail}", "a".repeat(pad));
                let once = redact(&s);
                prop_assert_eq!(redact(&once), once);
            }

            #[test]
            fn length_at_most_cap_plus_suffix(s in prop_oneof![any::<String>(), spicy(), ".{16000,17000}"]) {
                prop_assert!(redact(&s).len() <= MAX_BYTES + TRUNC.len());
            }

            #[test]
            fn ordinary_code_unchanged(words in prop::collection::vec(
                prop_oneof![
                    prop::sample::select(vec![
                        "fn", "let", "mut", "x", "a_b", "u32", "{", "}", "(", ")", "=", "+",
                        ";", "//", "->", "1", "42", "123", "\n", "    ", "\"build\"", "café",
                    ]).prop_map(String::from),
                    "[a-z_]{1,12}".prop_filter("secret key word", |w| {
                        !["password", "passwd", "pwd", "token", "secret", "key", "auth", "bearer", "sk", "ghp", "akia", "asia", "github", "credential", "private", "access"]
                            .iter()
                            .any(|k| w.contains(k))
                    }),
                    // A trailing comma keeps neighbouring digit words from forming a
                    // grouped identifier shape when joined by spaces.
                    "[0-9]{1,9}".prop_map(|d| format!("{d},")),
                    "[0-9]{4}".prop_map(|d| format!("{d},")),
                    "[(\\[,;:+*<>=-][0-9]{1,9}[)\\],;]",
                ], 0..120)) {
                let code = words.join(" ");
                prop_assert_eq!(redact(&code), code);
            }
        }
    }
}

#[cfg(test)]
mod redacted_props {
    use super::visible::tests::{hidden, leaks, noisy};
    use super::*;
    use proptest::prelude::*;

    /// Secrets beside hidden characters, plain text, and text past the cap.
    fn body_text() -> impl Strategy<Value = String> {
        let part = prop_oneof![
            noisy(),
            hidden().prop_map(String::from),
            prop::sample::select(vec!["\n", "\r\n", "\t", "\"", "\\", MARK, TRUNC])
                .prop_map(String::from),
            ".{0,8}",
        ];
        let pad = prop::option::weighted(0.1, 16_300usize..20_600);
        (pad, prop::collection::vec(part, 0..12))
            .prop_map(|(pad, parts)| "a ".repeat(pad.unwrap_or(0) / 2) + &parts.concat())
    }

    proptest! {
        #[test]
        fn redacted_json_round_trips_as_a_plain_string(text in body_text()) {
            let body = Redacted::body(&text);
            let json = serde_json::to_value(&body).unwrap();
            prop_assert_eq!(&json, &serde_json::Value::String(body.as_str().to_string()));
            prop_assert_eq!(serde_json::from_value::<Redacted>(json).unwrap(), body);
        }

        // Every way in runs the redactor, deserialising included.
        #[test]
        fn every_constructor_redacts(text in body_text()) {
            let want = redact_body(&text);
            let json = serde_json::Value::String(text.clone());
            for body in [
                Redacted::body(&text),
                Redacted::from(text.as_str()),
                Redacted::from(text.clone()),
                serde_json::from_value(json).unwrap(),
            ] {
                prop_assert_eq!(body.as_str(), want.as_str());
                prop_assert_eq!(body.is_empty(), want.is_empty());
            }
        }

        #[test]
        fn a_body_hides_secrets_and_keeps_no_control_but_tab_and_line_ends(text in noisy()) {
            let body = Redacted::body(&text);
            prop_assert!(!leaks(body.as_str()), "{}", body.as_str());
            let bare = body.as_str().replace("\r\n", "");
            prop_assert!(
                bare.chars().all(|c| matches!(c, '\t' | '\n') || !invisible(c)),
                "{:?}", bare
            );
        }
    }
}
