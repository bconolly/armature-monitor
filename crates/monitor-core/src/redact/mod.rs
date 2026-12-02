//! Redaction of secrets and patient-identifier-like values, plus a deny-list
//! for paths that must never be read. This is a security control: when in
//! doubt, redact.
//!
//! Usage contract:
//! - `redact` must be applied to RAW text, before any JSON serialisation.
//!   Escaped forms are only partly handled (`\"password\":\"x\"` is).
//! - `path_denied` is lexical only. It does not resolve symlinks or `..`;
//!   the caller must canonicalise and confine paths first.
//! - Known limits, NOT covered by `redact`: PEM private key blocks, JWTs,
//!   URL userinfo (`https://user:pass@host`), `Authorization: Basic ...`,
//!   and secret values placed on the line after their key.

const MAX_BYTES: usize = 16 * 1024;
const MARK: &str = "[REDACTED]";
const TRUNC: &str = "…[truncated]";
/// Cap on identifier-tail scanning so pathological input stays linear-ish.
const IDENT_SCAN_CAP: usize = 64;

/// Replace secret-like and identifier-like substrings with `[REDACTED]`, then
/// truncate to 16 KiB (on a char boundary) with a `…[truncated]` suffix.
/// Redaction runs before truncation so a cut can never leave half a secret.
pub fn redact(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // Boundaries are judged on what was emitted, so a second pass sees the
        // same boundaries as the first.
        let prev = out.chars().next_back();
        if let Some((keep_end, end)) = match_at(&chars, i, prev) {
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
    // Already-truncated output passes through unchanged so redaction is
    // idempotent; the bound `MAX_BYTES + TRUNC.len()` still holds.
    let already_cut = out.len() <= MAX_BYTES + TRUNC.len() && out.ends_with(TRUNC);
    if out.len() > MAX_BYTES && !already_cut {
        let mut cut = MAX_BYTES;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        // A cut inside a digit run can leave a prefix that is itself a match
        // (a 10-digit prefix of a longer run, a partial 4-5-1 group). Every
        // such match ends in a digit, so dropping trailing digits is enough;
        // stepping back over spaces or hyphens too would split a following
        // `key = value` assignment at the cap and break idempotence.
        while cut > 0 && out.as_bytes()[cut - 1].is_ascii_digit() {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str(TRUNC);
    }
    out
}

/// Returns `(keep_end, end)`: `c[i..keep_end]` is kept verbatim and
/// `c[keep_end..end]` is replaced. `end > i` always. `end == keep_end` means
/// the value was already our marker: the whole match is kept as is.
fn match_at(c: &[char], i: usize, prev: Option<char>) -> Option<(usize, usize)> {
    let boundary = !prev.is_some_and(char::is_alphanumeric);
    if boundary {
        if let Some(end) = token_shape(c, i)
            .or_else(|| bearer(c, i))
            .or_else(|| medicare_like(c, i))
        {
            return Some((i, end));
        }
    }
    assignment(c, i)
}

fn starts_with_ci(c: &[char], i: usize, pat: &str) -> bool {
    let mut k = i;
    for p in pat.chars() {
        match c.get(k) {
            Some(ch) if ch.to_ascii_lowercase() == p => k += 1,
            _ => return false,
        }
    }
    true
}

fn starts_with(c: &[char], i: usize, pat: &str) -> bool {
    let mut k = i;
    for p in pat.chars() {
        match c.get(k) {
            Some(&ch) if ch == p => k += 1,
            _ => return false,
        }
    }
    true
}

fn run_len(c: &[char], from: usize, pred: impl Fn(char) -> bool) -> usize {
    c[from.min(c.len())..]
        .iter()
        .take_while(|&&ch| pred(ch))
        .count()
}

/// `sk-`, `ghp_`-family, `github_pat_` and `AKIA`/`ASIA` key shapes.
fn token_shape(c: &[char], i: usize) -> Option<usize> {
    type Pred = fn(char) -> bool;
    let key_char: Pred = |ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';
    let alnum: Pred = |ch| ch.is_ascii_alphanumeric() || ch == '_';
    let upper_digit: Pred = |ch| ch.is_ascii_uppercase() || ch.is_ascii_digit();
    let shapes: [(&str, usize, Pred); 9] = [
        ("sk-", 16, key_char),
        ("ghp_", 20, alnum),
        ("gho_", 20, alnum),
        ("ghs_", 20, alnum),
        ("ghu_", 20, alnum),
        ("ghr_", 20, alnum),
        ("github_pat_", 20, alnum),
        ("AKIA", 16, upper_digit),
        ("ASIA", 16, upper_digit),
    ];
    for (prefix, min, pred) in shapes {
        if starts_with(c, i, prefix) {
            let start = i + prefix.chars().count();
            let n = run_len(c, start, pred);
            if n >= min {
                return Some(start + n);
            }
        }
    }
    None
}

/// `Bearer <20+ token chars>` (case-insensitive scheme).
fn bearer(c: &[char], i: usize) -> Option<usize> {
    if !starts_with_ci(c, i, "bearer") {
        return None;
    }
    let mut j = i + 6;
    let ws = run_len(c, j, |ch| ch == ' ' || ch == '\t');
    if ws == 0 {
        return None;
    }
    j += ws;
    let n = run_len(c, j, |ch| {
        ch.is_ascii_alphanumeric() || "._~+/=-".contains(ch)
    });
    (n >= 20).then_some(j + n)
}

/// Medicare-like: a lone run of 10, 11 or 16 digits (Medicare, IHI), or digit
/// groups `dddd ddddd d` or `dddd dddd dddd dddd` (space or hyphen separated).
fn medicare_like(c: &[char], i: usize) -> Option<usize> {
    let is_digit = |ch: char| ch.is_ascii_digit();
    let n = run_len(c, i, is_digit);
    match n {
        10 | 11 | 16 => Some(i + n),
        4 => grouped(c, i, &[4, 5, 1]).or_else(|| grouped(c, i, &[4, 4, 4, 4])),
        _ => None,
    }
}

/// Digit groups of the given sizes separated by single spaces or hyphens,
/// with no digit directly before or after. Returns the end index.
fn grouped(c: &[char], i: usize, sizes: &[usize]) -> Option<usize> {
    let mut k = i;
    for (g, &size) in sizes.iter().enumerate() {
        if g > 0 {
            if !matches!(c.get(k), Some(' ') | Some('-')) {
                return None;
            }
            k += 1;
        }
        if run_len(c, k, |ch| ch.is_ascii_digit()) != size {
            return None;
        }
        k += size;
    }
    Some(k)
}

/// Length of a run of value characters up to whitespace or a closing delimiter.
fn bare_run(c: &[char], from: usize) -> usize {
    run_len(c, from, |ch| {
        !ch.is_whitespace() && !matches!(ch, ',' | ';' | ')' | '}' | ']' | '"' | '\'')
    })
}

/// `password|passwd|secret|token|api_key|apikey` (also as part of a longer
/// identifier, e.g. `DB_PASSWORD`) followed by `=` or `:`. Keeps the key and
/// separator, redacts the value.
fn assignment(c: &[char], i: usize) -> Option<(usize, usize)> {
    const KEYS: [&str; 6] = ["password", "passwd", "secret", "token", "api_key", "apikey"];
    let key = KEYS.iter().find(|k| starts_with_ci(c, i, k))?;
    let mut j = i + key.len();
    let lim = (j + IDENT_SCAN_CAP).min(c.len());
    while j < lim && (c[j].is_alphanumeric() || c[j] == '_' || c[j] == '-') {
        j += 1;
    }
    if c.get(j) == Some(&'\\') && matches!(c.get(j + 1), Some('"')) {
        j += 2; // closing quote of a key inside an escaped JSON string
    } else if matches!(c.get(j), Some('"') | Some('\'')) {
        j += 1; // closing quote of a JSON-style key
    }
    j += run_len(c, j, |ch| ch == ' ' || ch == '\t');
    match c.get(j) {
        Some(':') | Some('=') => j += 1,
        _ => return None,
    }
    if matches!(c.get(j), Some('=') | Some('>')) {
        j += 1; // `==`, `:=`, `=>`
    }
    j += run_len(c, j, |ch| ch == ' ' || ch == '\t');
    let keep_end = j;
    let first = *c.get(j)?;
    let quoted_end = if first == '\\' && c.get(j + 1) == Some(&'"') {
        // Escaped JSON string value: \"x\". The terminator is `\"` with
        // exactly one backslash; a longer run (`\\\"`) is an escaped quote
        // inside the value. Runs of backslashes are skipped whole.
        let mut k = j + 2;
        loop {
            match c.get(k) {
                None | Some('\n') => break k,
                Some('\\') => {
                    let n = run_len(c, k, |ch| ch == '\\');
                    if n == 1 && c.get(k + 1) == Some(&'"') {
                        break k + 2;
                    }
                    k += n;
                }
                Some(_) => k += 1,
            }
        }
    } else if first == '"' || first == '\'' {
        let mut k = j + 1;
        loop {
            match c.get(k) {
                None | Some('\n') => break k,
                Some('\\') => k += 2,
                Some(&ch) if ch == first => break k + 1,
                Some(_) => k += 1,
            }
        }
        .min(c.len())
    } else {
        // Skip our own marker whole (its `]` would otherwise end the value),
        // so redacting twice gives the same text.
        let mark_len = if starts_with(c, j, MARK) {
            MARK.len()
        } else {
            0
        };
        let end = j + mark_len + bare_run(c, j + mark_len);
        if mark_len > 0 && end == j + mark_len {
            return Some((end, end));
        }
        return (end > j).then_some((keep_end, end));
    };
    // Text glued to a closing quote is part of the value, so a second pass
    // over the marker sees nothing new.
    let end = quoted_end + bare_run(c, quoted_end);
    (end > keep_end).then_some((keep_end, end))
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
pub fn path_denied(path: &str) -> bool {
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
            fn idempotent_with_assignment_at_cap(
                pad in 16_340usize..16_390,
                key in prop::sample::select(vec!["password", "\"key\"", "token", "api_key", "secret"]),
                sep in prop::sample::select(vec![" = ", ": ", "=", " : "]),
                val in prop::sample::select(vec!["\"x\"", "x", "hunter2secret", "'v'"]),
            ) {
                let s = format!("{} {key}{sep}{val}", "a".repeat(pad));
                let once = redact(&s);
                prop_assert_eq!(redact(&once), once);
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
                        !["password", "passwd", "pwd", "token", "secret", "key", "auth", "bearer", "sk", "ghp", "akia", "asia", "github"]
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
