//! What the three docs routes send back, as the editor reads them. Total on any status and
//! body: a reply that is not one of the documented shapes is a failure with a fixed message,
//! and the body is never echoed.

use monitor_core::editor::{is_doc, LoadError, Loaded, SaveError};
use monitor_core::gate::BlobHash;
use serde_json::{json, Value};

fn object(body: &str) -> Option<serde_json::Map<String, Value>> {
    match serde_json::from_str(body).ok()? {
        Value::Object(o) => Some(o),
        _ => None,
    }
}

fn hash_of(o: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    let h = o.get(key)?.as_str()?;
    BlobHash::parse(h).map(|_| h.to_string())
}

/// `GET /api/docs`: the allow-listed names. Anything unreadable gives an empty list.
pub fn parse_list_reply(status: u16, body: &str) -> Vec<String> {
    let Some(o) = (status == 200).then(|| object(body)).flatten() else {
        return Vec::new();
    };
    let Some(Value::Array(docs)) = o.get("docs") else {
        return Vec::new();
    };
    docs.iter()
        .filter_map(|d| d.get("name")?.as_str())
        .filter(|n| is_doc(n))
        .map(str::to_string)
        .collect()
}

/// `GET /api/docs/{name}`: the exact text and its hash.
pub fn parse_read_reply(status: u16, body: &str) -> Result<Loaded, LoadError> {
    let o = object(body);
    match (status, o) {
        (200, Some(o)) => {
            let content = o.get("content").and_then(Value::as_str);
            match (content, hash_of(&o, "hash")) {
                (Some(c), Some(hash)) => Ok(Loaded {
                    content: c.to_string(),
                    hash,
                }),
                _ => Err(LoadError::Refused),
            }
        }
        (422, Some(o)) if o.get("error").and_then(Value::as_str) == Some("not_utf8") => {
            Err(LoadError::NotUtf8)
        }
        _ => Err(LoadError::Refused),
    }
}

/// The body of `PUT /api/docs/{name}`.
pub fn put_body(content: &str, base_hash: &str) -> String {
    json!({ "content": content, "base_hash": base_hash }).to_string()
}

/// `PUT /api/docs/{name}`: the new hash, or why not. A 409 counts only with a valid
/// `current_hash`; a malformed one is a plain failure, not a conflict the owner could act on.
pub fn parse_put_reply(status: u16, body: &str) -> Result<String, SaveError> {
    let o = object(body);
    match (status, o) {
        (200, Some(o)) => hash_of(&o, "hash").ok_or(SaveError::Failed),
        (409, Some(o)) if hash_of(&o, "current_hash").is_some() => Err(SaveError::Conflict),
        (413, _) => Err(SaveError::TooLarge),
        _ => Err(SaveError::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const H: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn list_keeps_only_allow_listed_names() {
        let body = r#"{"docs":[{"name":"plan.md","hash":"x"},{"name":"../etc/passwd"},{"name":"notes.md"},{"name":"ux.md"}]}"#;
        assert_eq!(parse_list_reply(200, body), ["plan.md", "ux.md"]);
        assert!(parse_list_reply(404, body).is_empty());
    }

    #[test]
    fn read_returns_the_exact_text_unredacted() {
        let text = "sk-live-abc <b>\r\n";
        let body = json!({"content": text, "hash": H}).to_string();
        let l = parse_read_reply(200, &body).unwrap();
        assert_eq!((l.content.as_str(), l.hash.as_str()), (text, H));
        assert_eq!(
            parse_read_reply(422, r#"{"error":"not_utf8"}"#),
            Err(LoadError::NotUtf8)
        );
        assert_eq!(parse_read_reply(404, "{}"), Err(LoadError::Refused));
        assert_eq!(
            parse_read_reply(200, r#"{"content":"x","hash":"nope"}"#),
            Err(LoadError::Refused)
        );
    }

    #[test]
    fn put_maps_each_documented_status() {
        assert_eq!(
            parse_put_reply(200, &json!({"hash": H}).to_string()),
            Ok(H.into())
        );
        assert_eq!(
            parse_put_reply(409, &json!({"current_hash": H}).to_string()),
            Err(SaveError::Conflict)
        );
        assert_eq!(parse_put_reply(409, "{}"), Err(SaveError::Failed));
        assert_eq!(parse_put_reply(413, ""), Err(SaveError::TooLarge));
        for s in [0, 400, 403, 500] {
            assert_eq!(parse_put_reply(s, "{}"), Err(SaveError::Failed));
        }
    }

    #[test]
    fn put_body_round_trips_any_text() {
        let b = put_body("a\"b\\\n\u{0}é", H);
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["content"], "a\"b\\\n\u{0}é");
        assert_eq!(v["base_hash"], H);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn parsers_are_total(status in any::<u16>(), body in ".*") {
            let _ = parse_list_reply(status, &body);
            let _ = parse_read_reply(status, &body);
            let _ = parse_put_reply(status, &body);
        }

        #[test]
        fn put_body_round_trips(content in ".*") {
            let v: Value = serde_json::from_str(&put_body(&content, H)).unwrap();
            prop_assert_eq!(v["content"].as_str(), Some(content.as_str()));
        }
    }
}
