//! Maps one Claude Code hook payload to events. Pure, no IO.
//!
//! A hook body comes from a process that holds a token agents can read, so it is held to less
//! than a transcript line: it can only yield activity, a tool name and edits, never agents,
//! tasks, the clock or the gate. The activity is built as the transcript's is ([`activity`]):
//! `PreToolUse` is a tool use, `PostToolUse` its result. Edits go through the same redaction and
//! path check as the transcript's ([`edits_of`]) and always carry `EditSource::Hook`, set here
//! and never read from the body. Which fields the body has is taken from Claude Code's hook input: `hook_event_name`,
//! `tool_name`, `tool_input`, `tool_use_id` and, inside a subagent, `agent_type`. The body has no
//! time, so the caller's clock reading stands in.

use super::detail::{activity, Fact};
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
    let event = v["hook_event_name"].as_str().unwrap_or("");
    let id = v["tool_use_id"].as_str();
    let fact = match event {
        "PreToolUse" => v["tool_name"].as_str().map(|name| Fact::ToolUse {
            name,
            id,
            input: &v["tool_input"],
        }),
        "PostToolUse" => Some(Fact::ToolResult { id, failed: false }),
        _ => None,
    };
    let mut out = vec![activity(&agent, now_ms, fact.as_slice())];
    if fact.is_none() {
        return Ok(out);
    }
    if let Some(name) = tool_name(&serde_json::json!({ "name": v["tool_name"] })) {
        out.push(Event::Tool {
            agent: agent.clone(),
            name,
        });
    }
    // Only a finished tool use is an edit, and only one with an id: ids de-duplicate a repeat.
    let id = id.and_then(tool_id);
    if let (Some(id), "PostToolUse", Some(tool)) = (id, event, v["tool_name"].as_str()) {
        let (edits, _) = edits_of(tool, &v["tool_input"], id, &agent, now_ms, EditSource::Hook);
        out.extend(edits.into_iter().map(Event::Edit));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::detail::tests::transcript::{result_line, use_line};
    use crate::ingest::extract::tests::{AID, T};
    use crate::ingest::extract::{parse_ts, Extractor, MAX_ID_CHARS};
    use crate::ingest::fake_secret;
    use crate::redact::visible::tests::noisy;
    use crate::{ActivityKind, Edit, Snapshot, ToolLink};
    use proptest::prelude::*;
    use serde_json::json;

    fn run(v: &Value) -> Vec<Event> {
        map(v.to_string().as_bytes(), 5_000).unwrap()
    }

    fn edit_body(path: &str, old: &str, new: &str) -> Value {
        let input = json!({ "file_path": path, "old_string": old, "new_string": new });
        hook_body("PostToolUse", "Edit", "toolu_1", &input)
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
                    tool: Some(ToolLink::Result("toolu_1".into())),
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

    /// The activity one transcript line shows for the agent called `agent`.
    fn from_line(agent: &str, mut line: Value) -> Event {
        let mut ex = Extractor::new();
        if agent != MAIN_AGENT {
            assert!(ex.name_agent(AID, agent));
            line["agentId"] = json!(AID);
        }
        ex.line(line.to_string().as_bytes()).remove(0)
    }

    /// The activity one hook body shows, read at the transcript lines' time.
    fn from_hook(agent: &str, mut body: Value) -> Event {
        if agent != MAIN_AGENT {
            body["agent_type"] = json!(agent);
        }
        let now = parse_ts(T).unwrap();
        map(body.to_string().as_bytes(), now).unwrap().remove(0)
    }

    fn hook_body(event: &str, tool: &str, id: &str, input: &Value) -> Value {
        json!({"hook_event_name":event,"tool_name":tool,"tool_use_id":id,"tool_input":input})
    }

    #[test]
    fn a_hook_tool_use_runs_until_its_own_result() {
        let mut s = Snapshot::default();
        s.apply(&crate::Event::Tick {
            now_ms: parse_ts(T).unwrap(),
        });
        let feed = |event: &str, id: &str, s: &mut Snapshot| {
            let body = hook_body(event, "Bash", id, &json!({"command":"make"}));
            let events = map(body.to_string().as_bytes(), parse_ts(T).unwrap()).unwrap();
            events.iter().for_each(|e| s.apply(e));
            let state = s.activity[0].kind_state.as_ref().unwrap();
            (state.shown.kind, state.open.clone())
        };
        let running = (ActivityKind::Running, Some("t1".to_string()));
        assert_eq!(feed("PreToolUse", "t1", &mut s), running);
        // Neither an event with no tool nor another tool's result ends it.
        assert_eq!(feed("Notification", "t1", &mut s), running);
        assert_eq!(feed("PostToolUse", "t0", &mut s), running);
        assert_eq!(feed("PostToolUse", "t1", &mut s).1, None);
    }

    fn any_tool() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec![
            "Read",
            "Grep",
            "Glob",
            "Bash",
            "Edit",
            "Write",
            "MultiEdit",
            "Agent",
            "WebFetch",
            "mcp__a__b",
            "Nope",
            "",
        ])
    }

    fn any_text() -> impl Strategy<Value = String> {
        prop_oneof![
            noisy(),
            "\\PC{0,120}",
            "(?s).{0,120}",
            "[a-z ]{0,200}".prop_map(|t| format!("/p/{t}/.env")),
            "[a-z ]{0,120}".prop_map(|t| format!("{t} {}\nnext", fake_secret())),
        ]
    }

    /// Ids of every sort: plain, secret-shaped, and longer than an id may be.
    fn any_id() -> impl Strategy<Value = String> {
        prop_oneof![
            "[a-zA-Z0-9_]{0,40}",
            "\\PC{0,200}",
            Just(format!("toolu_ {}", fake_secret())),
            Just("i".repeat(MAX_ID_CHARS + 50)),
            Just("\u{e9}".repeat(MAX_ID_CHARS)),
        ]
    }

    fn any_input() -> impl Strategy<Value = Value> {
        let field = || prop_oneof![3 => any_text().prop_map(Value::from), 1 => json_value()];
        prop_oneof![
            4 => (field(), field(), field()).prop_map(|(f, p, c)| {
                json!({"file_path":f,"pattern":p,"command":c})
            }),
            1 => json_value(),
        ]
    }

    /// Text that must be nowhere in an event: it sits only in fields AC-103 does not name.
    const HIDDEN: &str = "ZZHIDDEN";

    fn hidden_fields() -> impl Strategy<Value = serde_json::Map<String, Value>> {
        let key = prop_oneof![
            "[a-z_]{1,14}",
            prop::sample::select(vec![
                "description",
                "prompt",
                "content",
                "old_string",
                "new_string",
                "path",
                "url",
                "tool_response",
                "cwd",
                "session_id",
                "transcript_path",
                "message",
                "source",
            ])
            .prop_map(String::from),
        ];
        // The names a body is read by are left to their own tests.
        let named = [
            "hook_event_name",
            "tool_name",
            "tool_use_id",
            "tool_input",
            "agent_type",
            "file_path",
            "pattern",
            "command",
        ];
        proptest::collection::vec((key, "[a-z]{0,8}"), 0..8).prop_map(move |kv| {
            kv.into_iter()
                .filter(|(k, _)| !named.contains(&k.as_str()))
                .map(|(k, v)| (k, json!(format!("{HIDDEN}{v}"))))
                .collect()
        })
    }

    proptest! {
        #[test]
        fn a_hook_and_the_transcript_show_a_tool_input_the_same_way(
            agent in prop::sample::select(vec![MAIN_AGENT, "developer"]),
            tool in any_tool(),
            id in any_id(),
            input in any_input(),
        ) {
            let pre = from_hook(agent, hook_body("PreToolUse", tool, &id, &input));
            prop_assert_eq!(pre, from_line(agent, use_line(tool, &id, input.clone())));
            let post = from_hook(agent, hook_body("PostToolUse", tool, &id, &input));
            prop_assert_eq!(post, from_line(agent, result_line(&id, false)));
        }

        #[test]
        fn a_field_ac_52_does_not_name_never_reaches_an_event(
            event in prop::sample::select(vec!["PreToolUse", "PostToolUse", "Stop"]),
            tool in any_tool(),
            top in hidden_fields(),
            inside in hidden_fields(),
        ) {
            let mut input = json!({"file_path":"/p/a","pattern":"x","command":"ls"});
            input.as_object_mut().unwrap().extend(inside);
            let mut body = hook_body(event, tool, "t1", &input);
            body.as_object_mut().unwrap().extend(top);
            // An edit's bodies are the code panel's, not an activity field.
            let shown: Vec<Event> =
                run(&body).into_iter().filter(|e| !matches!(e, Event::Edit(_))).collect();
            let wire = serde_json::to_string(&shown).unwrap();
            prop_assert!(!wire.contains(HIDDEN), "{}", wire);
        }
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
