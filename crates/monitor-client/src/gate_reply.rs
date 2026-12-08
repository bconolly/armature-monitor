//! What the two gate routes send back, as the page reads it. Total on any status and body; a
//! reply that is not one of the documented shapes is a refusal with a fixed message, and the body
//! is never echoed.

use monitor_core::gate::BlobHash;
use serde_json::Value;

/// A nonce longer than this is not one the server issued.
const MAX_NONCE_LEN: usize = 128;

/// What `POST /api/gate/dialog` returned: the ticked bytes the owner is shown, and the nonce
/// and hash that approval is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub nonce: String,
    pub plan_text: String,
    pub hash: String,
    pub short_hash: String,
    pub ticked_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// The server says there is nothing to approve now.
    NothingToApprove,
    Refused(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApproveError {
    /// The plan changed, or the nonce is spent or expired: reopen to review again.
    Stale,
    Failed,
}

fn text_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(str::to_string)
}

fn reason_of(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    text_field(&v, "reason")
}

/// Total on any reply. A status or body that is not one of the server's documented shapes is
/// a refusal with a fixed message: the body is never echoed.
pub fn parse_dialog_reply(status: u16, body: &str) -> Result<Opened, LoadError> {
    let refused = |m: &str| LoadError::Refused(m.to_string());
    match status {
        200 => parse_opened(body)
            .ok_or_else(|| refused("The server sent a dialog the page could not read.")),
        409 => Err(LoadError::NothingToApprove),
        422 => Err(match reason_of(body).as_deref() {
            Some("approval_line_missing") => refused(
                "plan.md has no approval line to tick, so it cannot be approved here. The line \
                 must sit under a heading and outside any code fence, and \
                 plan.md must contain no bare carriage return.",
            ),
            Some("approval_line_duplicated") => {
                refused("plan.md has more than one approval line, so it cannot be approved here.")
            }
            _ => refused("plan.md cannot be approved here."),
        }),
        _ => Err(refused("The approval dialog could not be opened.")),
    }
}

fn parse_opened(body: &str) -> Option<Opened> {
    let v: Value = serde_json::from_str(body).ok()?;
    let nonce = text_field(&v, "nonce").filter(|n| (1..=MAX_NONCE_LEN).contains(&n.len()))?;
    let hash = text_field(&v, "hash").filter(|h| BlobHash::parse(h).is_some())?;
    let short_hash = text_field(&v, "short_hash")
        .filter(|h| (1..=hash.len()).contains(&h.len()) && hash.starts_with(h.as_str()))?;
    let ticked_line = usize::try_from(v.get("ticked_line")?.as_u64()?)
        .ok()
        .filter(|n| *n >= 1)?;
    Some(Opened {
        nonce,
        plan_text: text_field(&v, "plan_text")?,
        hash,
        short_hash,
        ticked_line,
    })
}

pub fn parse_approve_reply(status: u16, body: &str) -> Result<String, ApproveError> {
    match status {
        200 => serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| text_field(&v, "date"))
            .filter(|d| !d.is_empty())
            .ok_or(ApproveError::Failed),
        409 => match reason_of(body).as_deref() {
            Some("plan_changed" | "nonce_invalid" | "gate_hidden" | "already_approved") => {
                Err(ApproveError::Stale)
            }
            _ => Err(ApproveError::Failed),
        },
        _ => Err(ApproveError::Failed),
    }
}

/// Exactly the two fields the server reads.
pub fn approve_body(nonce: &str, hash: &str) -> String {
    serde_json::json!({ "nonce": nonce, "hash": hash }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn dialog_replies_are_parsed_from_the_t25_shapes() {
        let ok = format!(
            r#"{{"nonce":"{}","plan_text":"a\n","hash":"{HASH}","short_hash":"01234567","ticked_line":3}}"#,
            "n".repeat(32)
        );
        let o = parse_dialog_reply(200, &ok).unwrap();
        assert_eq!((o.ticked_line, o.plan_text.as_str()), (3, "a\n"));
        for (status, body) in [
            (409, r#"{"reason":"gate_hidden"}"#),
            (409, r#"{"reason":"already_approved"}"#),
        ] {
            assert_eq!(
                parse_dialog_reply(status, body),
                Err(LoadError::NothingToApprove)
            );
        }
        assert!(matches!(
            parse_dialog_reply(422, r#"{"reason":"approval_line_missing"}"#),
            Err(LoadError::Refused(m)) if m.contains("approval line")
        ));
        assert!(matches!(
            parse_dialog_reply(422, r#"{"reason":"approval_line_duplicated"}"#),
            Err(LoadError::Refused(m)) if m.contains("more than one")
        ));
        // A short hash must be a real prefix of the hash that approval is bound to.
        assert!(parse_dialog_reply(200, &ok.replace("\"01234567\"", "\"89abcdef\"")).is_err());
        assert!(parse_dialog_reply(200, &ok.replace("\"01234567\"", "\"\"")).is_err());
        for bad in [
            "",
            "{}",
            r#"{"nonce":"","plan_text":"a","hash":"x","short_hash":"y","ticked_line":0}"#,
            &ok.replace(HASH, "NOTAHASH"),
            &ok.replace("\"ticked_line\":3", "\"ticked_line\":0"),
        ] {
            assert!(parse_dialog_reply(200, bad).is_err(), "{bad}");
        }
        assert!(parse_dialog_reply(403, "").is_err());
    }

    #[test]
    fn approve_replies_map_to_done_stale_or_failed() {
        assert_eq!(
            parse_approve_reply(200, r#"{"date":"02/12/2026"}"#),
            Ok("02/12/2026".into())
        );
        for r in [
            "plan_changed",
            "nonce_invalid",
            "gate_hidden",
            "already_approved",
        ] {
            assert_eq!(
                parse_approve_reply(409, &format!(r#"{{"reason":"{r}"}}"#)),
                Err(ApproveError::Stale)
            );
        }
        for (s, b) in [(403, ""), (422, "{}"), (500, "x"), (200, "{}"), (409, "")] {
            assert_eq!(parse_approve_reply(s, b), Err(ApproveError::Failed), "{s}");
        }
    }

    #[test]
    fn the_approve_body_is_exactly_nonce_and_hash() {
        let b: serde_json::Value = serde_json::from_str(&approve_body("a\"b", HASH)).unwrap();
        assert_eq!(b, serde_json::json!({"nonce": "a\"b", "hash": HASH}));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn parsers_never_panic_on_any_reply(status in any::<u16>(), body in ".{0,200}") {
            let _ = parse_dialog_reply(status, &body);
            let _ = parse_approve_reply(status, &body);
        }
    }
}
