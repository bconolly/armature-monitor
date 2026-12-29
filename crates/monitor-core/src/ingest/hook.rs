//! Maps one Claude Code hook payload to events. Pure, no IO.
//!
//! A hook body comes from a process that holds a token agents can read, so it is held to less
//! than a transcript line: it can only yield activity, a tool name and edits, never agents,
//! tasks, the clock or the gate. Edits go through the same redaction and path check as the
//! transcript's ([`edits_of`]) and always carry `EditSource::Hook`, set here and never read from
//! the body. Which fields the body has is taken from Claude Code's hook input: `hook_event_name`,
//! `tool_name`, `tool_input`, `tool_use_id` and, inside a subagent, `agent_type`. The body has no
//! time, so the caller's clock reading stands in.

use super::extract::{edits_of, name_of, tool_id, tool_name, MAIN_AGENT};
use crate::{EditSource, Event};
use serde_json::Value;

/// The body was not one JSON object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAnObject;

/// Events for `body` read at `now_ms`. Unknown fields are ignored, because Claude Code adds
/// fields; unknown event names still count as activity.
pub fn map(body: &[u8], now_ms: u64) -> Result<Vec<Event>, NotAnObject> {
    let v: Value = serde_json::from_slice(body).map_err(|_| NotAnObject)?;
    if !v.is_object() {
        return Err(NotAnObject);
    }
    let agent = v["agent_type"]
        .as_str()
        .map_or_else(|| MAIN_AGENT.to_string(), name_of);
    let mut out = vec![Event::Activity {
        agent: agent.clone(),
        ts_ms: now_ms,
        kind: Default::default(),
        detail: None,
        tool: None,
    }];
    let event = v["hook_event_name"].as_str().unwrap_or("");
    if !matches!(event, "PreToolUse" | "PostToolUse") {
        return Ok(out);
    }
    if let Some(name) = tool_name(&serde_json::json!({ "name": v["tool_name"] })) {
        out.push(Event::Tool {
            agent: agent.clone(),
            name,
        });
    }
    // Only a finished tool use is an edit, and only one with an id: ids de-duplicate a repeat.
    let id = v["tool_use_id"].as_str().and_then(tool_id);
    if let (Some(id), "PostToolUse", Some(tool)) = (id, event, v["tool_name"].as_str()) {
        let (edits, _) = edits_of(tool, &v["tool_input"], id, &agent, now_ms, EditSource::Hook);
        out.extend(edits.into_iter().map(Event::Edit));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::fake_secret;
    use crate::Edit;
    use proptest::prelude::*;
    use serde_json::json;

    fn run(v: &Value) -> Vec<Event> {
        map(v.to_string().as_bytes(), 5_000).unwrap()
    }

    fn edit_body(path: &str, old: &str, new: &str) -> Value {
        json!({
            "hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_use_id": "toolu_1",
            "tool_input": { "file_path": path, "old_string": old, "new_string": new }
        })
    }

    fn edits(events: &[Event]) -> Vec<&Edit> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Edit(x) => Some(x),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_post_tool_use_edit_gives_activity_tool_and_a_hook_edit() {
        let ev = run(&edit_body("/p/a.rs", "old", "new"));
        assert_eq!(
            ev[..2],
            [
                Event::Activity {
                    agent: "main".into(),
                    ts_ms: 5_000,
                    kind: Default::default(),
                    detail: None,
                    tool: None,
                },
                Event::Tool {
                    agent: "main".into(),
                    name: "Edit".into()
                }
            ]
        );
        let e = edits(&ev);
        assert_eq!(e.len(), 1);
        assert_eq!(
            (e[0].source, e[0].id.as_str(), e[0].path.as_str()),
            (EditSource::Hook, "toolu_1", "/p/a.rs")
        );
        assert_eq!((e[0].old.as_str(), e[0].new.as_str()), ("old", "new"));
        assert_eq!(e[0].agent.as_deref(), Some("main"));
    }

    #[test]
    fn a_body_that_claims_a_transcript_source_is_still_a_hook_edit() {
        let mut v = edit_body("/p/a.rs", "o", "n");
        v["source"] = json!("Transcript");
        v["tool_input"]["source"] = json!("Transcript");
        v["edit"] = json!({ "source": "Transcript" });
        assert!(edits(&run(&v)).iter().all(|e| e.source == EditSource::Hook));
    }

    #[test]
    fn a_denied_path_keeps_the_edit_and_none_of_its_text() {
        for path in ["/p/.env", "/home/u/.ssh/id_rsa", "/p/.aws/credentials"] {
            let ev = run(&edit_body(path, "SECRET=old", "SECRET=new"));
            let e = edits(&ev);
            assert_eq!(e.len(), 1, "{path}");
            assert!(e[0].old.is_empty() && e[0].new.is_empty(), "{path}");
        }
    }

    #[test]
    fn a_denied_path_hides_every_multiedit_body() {
        let v = json!({
            "hook_event_name": "PostToolUse", "tool_name": "MultiEdit", "tool_use_id": "t",
            "tool_input": { "file_path": "/p/.env", "edits": [
                { "old_string": "a", "new_string": "b" }, { "old_string": "c", "new_string": "d" }
            ] }
        });
        let ev = run(&v);
        assert_eq!(edits(&ev).len(), 2);
        assert!(edits(&ev)
            .iter()
            .all(|e| e.old.is_empty() && e.new.is_empty()));
    }

    #[test]
    fn a_secret_in_a_body_never_survives() {
        let s = fake_secret();
        let ev = run(&edit_body(
            &format!("/p/{s}.rs"),
            &s,
            &format!("k = \"{s}\""),
        ));
        assert!(!format!("{:?}", edits(&ev)[0].path).contains(&s));
        let e = edits(&ev);
        assert!(!e[0].old.as_str().contains(&s) && !e[0].new.as_str().contains(&s));
    }

    #[test]
    fn a_subagent_type_names_the_agent() {
        let mut v = edit_body("/p/a.rs", "o", "n");
        v["agent_type"] = json!("developer");
        let ev = run(&v);
        assert!(matches!(&ev[0], Event::Activity { agent, .. } if agent == "developer"));
        assert_eq!(edits(&ev)[0].agent.as_deref(), Some("developer"));
    }

    #[test]
    fn a_pre_tool_use_is_activity_and_a_tool_but_never_an_edit() {
        let mut v = edit_body("/p/a.rs", "o", "n");
        v["hook_event_name"] = json!("PreToolUse");
        let ev = run(&v);
        assert_eq!(ev.len(), 2);
        assert!(edits(&ev).is_empty());
    }

    #[test]
    fn an_edit_with_no_tool_use_id_is_not_shown() {
        let mut v = edit_body("/p/a.rs", "o", "n");
        v.as_object_mut().unwrap().remove("tool_use_id");
        assert!(edits(&run(&v)).is_empty());
    }

    #[test]
    fn a_tool_use_id_is_held_to_the_same_bound_as_on_a_transcript_line() {
        // Within the cap in characters and over the bound in bytes.
        let mut v = edit_body("/p/a.rs", "o", "n");
        v["tool_use_id"] = json!("\u{e9}".repeat(128));
        assert!(edits(&run(&v)).is_empty());
    }

    #[test]
    fn another_event_is_only_activity() {
        let ev = run(&json!({ "hook_event_name": "Stop" }));
        assert_eq!(
            ev,
            vec![Event::Activity {
                agent: "main".into(),
                ts_ms: 5_000,
                kind: Default::default(),
                detail: None,
                tool: None,
            }]
        );
    }

    #[test]
    fn a_body_that_is_not_one_json_object_is_refused() {
        for body in ["", "nope", "[]", "1", "null", "\"x\"", "{"] {
            assert_eq!(map(body.as_bytes(), 1), Err(NotAnObject), "{body}");
        }
        assert_eq!(map(&[0xff, 0xfe], 1), Err(NotAnObject));
    }

    fn json_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            "\\PC{0,12}".prop_map(Value::from),
        ];
        leaf.prop_recursive(4, 48, 6, |inner| {
            prop_oneof![
                proptest::collection::vec(inner.clone(), 0..5).prop_map(Value::Array),
                proptest::collection::vec(("[a-z_]{1,14}", inner), 0..6)
                    .prop_map(|kv| Value::Object(kv.into_iter().collect())),
            ]
        })
    }

    /// Bodies shaped like hook input, with arbitrary values in the named fields.
    fn hook_like() -> impl Strategy<Value = Value> {
        let field = |k: &'static str| (Just(k), json_value());
        let names = prop_oneof![
            Just("PostToolUse"),
            Just("PreToolUse"),
            Just("Stop"),
            Just("SubagentStop")
        ];
        let tools = prop_oneof![Just("Edit"), Just("Write"), Just("MultiEdit"), Just("Bash")];
        (
            names,
            tools,
            "\\PC{0,10}",
            proptest::collection::vec(
                prop_oneof![
                    field("tool_input"),
                    field("agent_type"),
                    field("source"),
                    field("tool_use_id")
                ],
                0..5,
            ),
        )
            .prop_map(|(ev, tool, id, extra)| {
                let mut o = serde_json::Map::new();
                o.insert("hook_event_name".into(), ev.into());
                o.insert("tool_name".into(), tool.into());
                o.insert("tool_use_id".into(), id.into());
                for (k, v) in extra {
                    o.insert(k.into(), v);
                }
                Value::Object(o)
            })
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(b in proptest::collection::vec(any::<u8>(), 0..400)) {
            let _ = map(&b, 1);
        }

        #[test]
        fn arbitrary_json_never_panics(v in prop_oneof![json_value(), hook_like()], now in any::<u64>()) {
            let _ = map(v.to_string().as_bytes(), now);
        }

        #[test]
        fn a_hook_can_only_yield_activity_tool_or_edit_events_of_the_hook_source(
            v in hook_like(), now in any::<u64>(),
        ) {
            let Ok(ev) = map(v.to_string().as_bytes(), now) else { return Ok(()) };
            let first_is_activity = matches!(ev.first(), Some(Event::Activity { .. }));
            prop_assert!(first_is_activity);
            for e in &ev {
                match e {
                    Event::Activity { ts_ms, .. } => prop_assert_eq!(*ts_ms, now),
                    Event::Tool { .. } => {}
                    Event::Edit(x) => prop_assert_eq!(x.source, EditSource::Hook),
                    other => prop_assert!(false, "a hook produced {other:?}"),
                }
            }
        }

        #[test]
        fn a_denied_path_never_carries_text(
            dir in "[a-z/]{0,12}", old in "\\PC{0,30}", new in "\\PC{0,30}",
            denied in prop_oneof![Just(".env"), Just(".ssh/id_rsa"), Just("server.pem"), Just(".aws/credentials")],
        ) {
            let ev = run(&edit_body(&format!("/{dir}/{denied}"), &old, &new));
            for e in edits(&ev) {
                prop_assert!(e.old.is_empty() && e.new.is_empty());
            }
        }
    }
}
