//! Redaction of secrets and patient-identifier-like values, plus a deny-list
//! for paths that must never be read. This is a security control: when in
//! doubt, redact.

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
        if let Some((keep_end, end)) = match_at(&chars, i) {
            out.extend(&chars[i..keep_end]);
            out.push_str(MARK);
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    if out.len() > MAX_BYTES {
        let mut cut = MAX_BYTES;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str(TRUNC);
    }
    out
}

/// Returns `(keep_end, end)`: `c[i..keep_end]` is kept verbatim and
/// `c[keep_end..end]` is replaced. `end > keep_end` always.
fn match_at(c: &[char], i: usize) -> Option<(usize, usize)> {
    let boundary = i == 0 || !c[i - 1].is_alphanumeric();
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

/// Medicare-like: a lone run of 10 or 11 digits, or `dddd ddddd d` (space or
/// hyphen separated).
fn medicare_like(c: &[char], i: usize) -> Option<usize> {
    let is_digit = |ch: char| ch.is_ascii_digit();
    let n = run_len(c, i, is_digit);
    match n {
        10 | 11 => Some(i + n),
        4 => {
            let sep = |k: usize| matches!(c.get(k), Some(' ') | Some('-'));
            if !sep(i + 4) || run_len(c, i + 5, is_digit) != 5 || !sep(i + 10) {
                return None;
            }
            (run_len(c, i + 11, is_digit) == 1).then_some(i + 12)
        }
        _ => None,
    }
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
    if matches!(c.get(j), Some('"') | Some('\'')) {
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
    let end = if first == '"' || first == '\'' {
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
        j + run_len(c, j, |ch| {
            !ch.is_whitespace() && !matches!(ch, ',' | ';' | ')' | '}' | ']' | '"' | '\'')
        })
    };
    (end > keep_end).then_some((keep_end, end))
}

/// True for paths that must never be read or surfaced. Accepts `/` and `\\`
/// separators; file-name checks are case-insensitive.
pub fn path_denied(path: &str) -> bool {
    let norm = path.replace('\\', "/").to_lowercase();
    let comps: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    let Some((name, dirs)) = comps.split_last() else {
        return false;
    };
    let secret_dir = |d: &&str| matches!(*d, ".ssh" | ".aws" | ".git");
    if dirs.iter().any(secret_dir) || secret_dir(name) {
        return true;
    }
    name.starts_with(".env")
        || name.starts_with(".dev.vars")
        || name.starts_with("id_rsa")
        || name.starts_with("secrets.")
        || (name.starts_with("credentials") && name.ends_with(".json"))
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".tfstate")
        || name.contains(".tfstate.")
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
        ] {
            assert!(!path_denied(p), "{p}");
        }
    }
}
