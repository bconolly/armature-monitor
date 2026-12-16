//! Parser for the JSON Claude Code writes to a hook's stdin. Hostile input:
//! bounded, panic-free, and it reads only `session_id` and `cwd`.

use super::SessionId;

/// Largest stdin accepted, in bytes.
pub const MAX_HOOK_INPUT_BYTES: usize = 64 * 1024;
/// Longest project path kept (the macOS PATH_MAX).
pub const MAX_PROJECT_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookInput {
    pub session_id: SessionId,
    /// `cwd` when it is an absolute path with no NUL; the caller falls back
    /// to `CLAUDE_PROJECT_DIR` otherwise. Not yet canonicalised.
    pub project: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookInputError {
    TooLarge,
    Malformed,
    BadSessionId,
}

/// Only these two fields are deserialised, so `transcript_path` and every
/// other field never reach the caller. Other types fall through as `None`.
#[derive(serde::Deserialize)]
struct Raw {
    session_id: Option<serde_json::Value>,
    cwd: Option<serde_json::Value>,
}

pub fn parse(bytes: &[u8]) -> Result<HookInput, HookInputError> {
    if bytes.len() > MAX_HOOK_INPUT_BYTES {
        return Err(HookInputError::TooLarge);
    }
    // serde_json's recursion limit turns deep nesting into an error.
    let raw: Raw = serde_json::from_slice(bytes).map_err(|_| HookInputError::Malformed)?;
    let session_id = raw
        .session_id
        .as_ref()
        .and_then(|v| v.as_str())
        .and_then(SessionId::parse)
        .ok_or(HookInputError::BadSessionId)?;
    let project = raw
        .cwd
        .as_ref()
        .and_then(|v| v.as_str())
        .filter(|p| p.len() <= MAX_PROJECT_BYTES)
        .filter(|p| !p.contains('\0') && std::path::Path::new(p).is_absolute())
        .map(str::to_owned);
    Ok(HookInput {
        session_id,
        project,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const SID: &str = "0b1c2d3e-aaaa-4bbb-8ccc-123456789abc";

    fn input(extra: &str) -> String {
        format!(r#"{{"session_id":"{SID}","hook_event_name":"SessionStart"{extra}}}"#)
    }

    #[test]
    fn real_session_start_shape() {
        let j = input(
            r#","transcript_path":"/h/.claude/projects/x/s.jsonl","cwd":"/work/proj","source":"startup""#,
        );
        let h = parse(j.as_bytes()).expect("parses");
        assert_eq!(h.session_id.as_str(), SID);
        assert_eq!(h.project.as_deref(), Some("/work/proj"));
    }

    #[test]
    fn unknown_source_and_reason_values_are_plain() {
        for extra in [
            r#","source":"fork""#,
            r#","source":"from-the-future""#,
            r#","reason":"prompt_input_exit""#,
            r#","reason":"brand_new""#,
            r#","model":"x","effort":3"#,
        ] {
            assert!(parse(input(extra).as_bytes()).is_ok(), "{extra}");
        }
    }

    #[test]
    fn project_needs_an_absolute_path_without_nul() {
        for (cwd, want) in [
            ("/a/b", Some("/a/b")),
            ("rel/path", None),
            ("", None),
            ("/a\\u0000b", None),
        ] {
            let h = parse(input(&format!(r#","cwd":"{cwd}""#).replace("\\\\", "\\")).as_bytes())
                .expect("parses");
            assert_eq!(h.project.as_deref(), want, "{cwd:?}");
        }
        let h = parse(input(r#","cwd":42"#).as_bytes()).expect("parses");
        assert_eq!(h.project, None);
        assert_eq!(parse(input("").as_bytes()).expect("parses").project, None);
    }

    #[test]
    fn overlong_project_is_dropped() {
        let long = format!("/{}", "a".repeat(MAX_PROJECT_BYTES));
        let h = parse(input(&format!(r#","cwd":"{long}""#)).as_bytes()).expect("parses");
        assert_eq!(h.project, None);
    }

    #[test]
    fn refuses_bad_session_ids_and_shapes() {
        let p = |s: &str| parse(s.as_bytes());
        assert_eq!(
            p(r#"{"session_id":"a/b"}"#),
            Err(HookInputError::BadSessionId)
        );
        assert_eq!(p(r#"{"session_id":""}"#), Err(HookInputError::BadSessionId));
        assert_eq!(p(r#"{"session_id":7}"#), Err(HookInputError::BadSessionId));
        assert_eq!(p(r#"{"cwd":"/a"}"#), Err(HookInputError::BadSessionId));
        assert_eq!(p("not json"), Err(HookInputError::Malformed));
        assert_eq!(p("[]"), Err(HookInputError::Malformed));
        assert_eq!(p(""), Err(HookInputError::Malformed));
        assert_eq!(parse(&[0xff]), Err(HookInputError::Malformed));
    }

    #[test]
    fn the_cap_is_64_kib_inclusive() {
        let head = input(r#","pad":""#);
        let fill = MAX_HOOK_INPUT_BYTES - head.len() - 2;
        let at = format!("{head}{}\"}}", "x".repeat(fill));
        assert_eq!(at.len(), MAX_HOOK_INPUT_BYTES);
        assert!(parse(at.as_bytes()).is_ok());
        let over = format!("{head}{}\"}}", "x".repeat(fill + 1));
        assert_eq!(parse(over.as_bytes()), Err(HookInputError::TooLarge));
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        let deep = format!("{}{}", "[".repeat(30_000), "]".repeat(30_000));
        assert_eq!(parse(deep.as_bytes()), Err(HookInputError::Malformed));
    }

    proptest! {
        #[test]
        fn hook_input_parse_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..2000)) {
            let _ = parse(&bytes);
        }

        #[test]
        fn hook_input_over_the_cap_is_refused(extra in 1usize..5000) {
            let bytes = vec![b' '; MAX_HOOK_INPUT_BYTES + extra];
            prop_assert_eq!(parse(&bytes), Err(HookInputError::TooLarge));
        }

        #[test]
        fn transcript_path_is_never_used(
            tp in "/[a-z]{6,20}/zzTP[a-z0-9]{6}",
            sid in "[A-Za-z0-9-]{1,64}",
            cwd in proptest::option::of("/[a-z]{1,20}"),
        ) {
            let j = serde_json::json!({
                "session_id": sid, "transcript_path": tp, "cwd": cwd,
            });
            let h = parse(j.to_string().as_bytes()).expect("parses");
            let shown = format!("{h:?}");
            prop_assert!(!shown.contains("zzTP"));
            prop_assert_eq!(h.project, cwd);
        }

        #[test]
        fn project_is_absolute_and_nul_free(cwd in ".{0,40}") {
            let j = serde_json::json!({ "session_id": "s1", "cwd": cwd });
            let h = parse(j.to_string().as_bytes()).expect("parses");
            if let Some(p) = h.project {
                prop_assert!(p.starts_with('/') && !p.contains('\0'));
                prop_assert_eq!(p, cwd);
            } else {
                prop_assert!(!cwd.starts_with('/') || cwd.contains('\0'));
            }
        }
    }
}
