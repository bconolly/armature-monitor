//! What one transcript line or hook body shows its agent doing, and the only
//! text from a tool input that may go to the browser with it. Pure, no IO.

use super::extract::{cleaned, cleaned_by, denied_path, scannable, tool_id, MAIN_AGENT};
use crate::activity_kind::{line_kind, Observation, Signal, ToolLink};
use crate::redact::{invisible, redact_body, MARK};
use crate::Event;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest detail shown, counted after redaction.
pub const MAX_DETAIL_CHARS: usize = 80;
/// Shown instead of a path on the deny list.
pub const PROTECTED_FILE: &str = "a protected file";

/// Text that is redacted and capped. The field is private and every way in,
/// deserialising included, runs the redactor. It is a plain string in JSON, and
/// `Debug` shows no content.
///
/// ```compile_fail,E0423
/// use monitor_core::ingest::detail::Detail;
/// let raw = Detail(String::from("make"));
/// ```
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Detail(String);

impl Detail {
    /// `None` when nothing is left to show, or `text` is too long for the
    /// redactor to see whole.
    pub fn new(text: &str) -> Option<Self> {
        cleaned(text, MAX_DETAIL_CHARS)
            .filter(|t| !t.trim().is_empty())
            .map(Self)
    }

    /// The detail for one tool use: the end of the Read path, the start of the
    /// Grep or Glob pattern, or of the first line of the Bash command. No other
    /// tool or field gives any.
    pub fn of_tool(tool: &str, input: &Value) -> Option<Self> {
        let field = |key: &str| input[key].as_str();
        match tool {
            "Read" => Self::of_path(field("file_path")?),
            "Grep" | "Glob" => Self::new(field("pattern")?),
            // The whole command is redacted before it is split, so a key on one
            // line still hides its value on the next.
            "Bash" => {
                let command = field("command").filter(|c| scannable(c))?;
                Self::new(first_line(command, &redact_body(command)))
            }
            _ => None,
        }
    }

    /// The deny list judges the whole path, and the whole of it is redacted
    /// before the file name's end of it is kept.
    fn of_path(path: &str) -> Option<Self> {
        if denied_path(path) {
            return Self::new(PROTECTED_FILE);
        }
        Self::new(&cleaned_by(path, |t| keep_end(t, MAX_DETAIL_CHARS))?)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Detail {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::new(&text).ok_or("no detail can be made of this text")
    }
}

impl std::fmt::Debug for Detail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Detail(..)")
    }
}

/// `text` within `max` characters, losing its start: an ellipsis, then the
/// end from a `/` where there is one.
fn keep_end(text: String, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text;
    }
    let from = text.char_indices().nth(count + 1 - max);
    let end = &text[from.map_or(text.len(), |(i, _)| i)..];
    let slash = end.find('/').filter(|i| i + 1 < end.len());
    format!("\u{2026}{}", &end[slash.unwrap_or(0)..])
}

fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// The first line of `redacted`, which never reaches past the first line of
/// `raw`. A break can go with a redacted value or a removed character, and
/// then what followed it would run on into the first line.
fn first_line<'a>(raw: &str, redacted: &'a str) -> &'a str {
    let line = redacted.split(is_line_break).next().unwrap_or("");
    let breaks = |s: &str| s.matches(is_line_break).count();
    if breaks(redacted) == breaks(raw) {
        return line;
    }
    let own = raw.split(is_line_break).next().unwrap_or("");
    let own = own.chars().filter(|c| !invisible(*c)).count();
    let mut seen = line.char_indices().filter(|(_, c)| !invisible(*c));
    let within = seen.nth(own).map_or(line.len(), |(i, _)| i);
    match line.find(MARK) {
        Some(at) if at < within => &line[..at + MARK.len()],
        _ => &line[..within],
    }
}

/// One thing a transcript line or hook body says happened. Names, ids and inputs
/// are raw: [`activity`] cleans whatever it forwards.
pub(crate) enum Fact<'a> {
    Thinking,
    ToolUse {
        name: &'a str,
        id: Option<&'a str>,
        input: &'a Value,
    },
    ToolResult {
        id: Option<&'a str>,
        failed: bool,
    },
    TurnEnded,
}

impl<'a> Fact<'a> {
    fn signal(&self) -> Option<Signal<'a>> {
        match *self {
            Self::Thinking => Some(Signal::Thinking),
            Self::ToolUse { name, .. } => Some(Signal::ToolUse(name)),
            Self::ToolResult { failed, .. } => failed.then_some(Signal::ToolFailed),
            Self::TurnEnded => Some(Signal::TurnEnded),
        }
    }
}

/// The activity event of one record. Both ingest paths build it only here, so
/// both give the same kind and redaction, and neither can give a detail to a
/// kind that may not carry one.
pub(crate) fn activity(agent: &str, ts_ms: u64, facts: &[Fact]) -> Event {
    let Observation { kind, detail, tool } = observation(agent == MAIN_AGENT, facts);
    Event::Activity {
        agent: agent.to_string(),
        ts_ms,
        kind,
        detail,
        tool,
    }
}

/// The kind, detail and tool link of one record. A record links one tool: the
/// one that gave the kind, else the newest used, else the failed or newest
/// finished.
fn observation(main: bool, facts: &[Fact]) -> Observation {
    let signals: Vec<Signal> = facts.iter().filter_map(Fact::signal).collect();
    let kind = line_kind(main, &signals);
    let uses = facts.iter().filter_map(|f| match *f {
        Fact::ToolUse { name, id, input } => Some((name, id, input)),
        _ => None,
    });
    let gave_kind = uses
        .clone()
        .rfind(|u| line_kind(main, &[Signal::ToolUse(u.0)]) == kind);
    // Only the tool that gave a kind that may carry text shows any.
    let detail = gave_kind
        .filter(|_| kind.carries_detail())
        .and_then(|(name, _, input)| Detail::of_tool(name, input));
    let used = gave_kind.or_else(|| uses.clone().next_back());
    let tool = match used {
        Some((_, id, _)) => id.and_then(tool_id).map(ToolLink::Use),
        None => facts
            .iter()
            .filter_map(|f| match *f {
                Fact::ToolResult { id, failed } => Some((id, failed)),
                _ => None,
            })
            .max_by_key(|r| r.1)
            .and_then(|r| r.0)
            .and_then(tool_id)
            .map(ToolLink::Result),
    };
    Observation { kind, detail, tool }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ingest::fake_secret;
    use crate::redact::visible::tests::{has_cf, leaks, noisy};
    use crate::ActivityKind;
    use proptest::prelude::*;
    use serde_json::json;

    /// The four tools that give a detail, and the input field each reads.
    const FIELDS: [(&str, &str); 4] = [
        ("Read", "file_path"),
        ("Grep", "pattern"),
        ("Glob", "pattern"),
        ("Bash", "command"),
    ];

    fn shown(tool: &str, input: Value) -> Option<String> {
        Detail::of_tool(tool, &input).map(|d| d.as_str().to_string())
    }

    #[test]
    fn each_tool_gives_only_its_own_field() {
        let input = json!({"file_path":"/p/a.rs","pattern":"fn main","command":"ls -l",
            "description":"other","path":"/q"});
        assert_eq!(shown("Read", input.clone()).as_deref(), Some("/p/a.rs"));
        assert_eq!(shown("Grep", input.clone()).as_deref(), Some("fn main"));
        assert_eq!(shown("Glob", input.clone()).as_deref(), Some("fn main"));
        assert_eq!(shown("Bash", input.clone()).as_deref(), Some("ls -l"));
        for tool in [
            "Edit",
            "Write",
            "MultiEdit",
            "Agent",
            "WebFetch",
            "read",
            "",
        ] {
            assert_eq!(shown(tool, input.clone()), None, "{tool}");
        }
    }

    #[test]
    fn a_command_shows_its_first_line_redacted_on_the_whole_text() {
        let two = json!({"command":"make build\r\nrm -rf target"});
        assert_eq!(shown("Bash", two).as_deref(), Some("make build"));
        // The value sits on the next line, so only the whole text shows it is one.
        let key = json!({"command":format!("token:\n  {}", "X".repeat(24))});
        assert_eq!(shown("Bash", key).as_deref(), Some("token:"));
        assert_eq!(shown("Bash", json!({"command":"\nls"})), None);
    }

    // A redacted value that spans a break swallows the break, which would pull the
    // rest of a later line up into the first.
    #[test]
    fn a_value_spanning_a_break_never_pulls_a_later_line_into_the_detail() {
        let pem = [
            "-----BEGIN RSA ",
            "PRIVATE KEY-----\nQUJD\n-----END RSA PRIVATE KEY-----",
        ]
        .concat();
        for command in [
            format!("echo '{pem}' | SECOND_LINE"),
            "PASSWORD=\"one\\\n two\" SECOND_LINE".to_string(),
            "curl -u \"name:one\\\n two\" SECOND_LINE".to_string(),
        ] {
            let got = shown("Bash", json!({ "command": command })).unwrap();
            assert!(got.ends_with("[REDACTED]"), "{got}");
            assert!(!got.contains("SECOND_LINE"), "{got}");
        }
    }

    /// Every break that ends a line of a command.
    const BREAKS: [&str; 8] = [
        "\n", "\r\n", "\r", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}",
    ];

    #[test]
    fn any_form_of_line_break_ends_the_first_line() {
        for b in BREAKS {
            let got = shown(
                "Bash",
                json!({"command":format!("make build{b}SECOND_LINE")}),
            );
            assert_eq!(got.as_deref(), Some("make build"), "{b:?}");
            let got = shown("Bash", json!({"command":format!("{b}ls")}));
            assert_eq!(got, None, "{b:?}");
        }
    }

    #[test]
    fn a_long_read_path_keeps_its_end_from_a_slash() {
        let path = format!(
            "/home/u/{}/monitor-core/src/ingest/extract.rs",
            "deep/".repeat(30)
        );
        let got = shown("Read", json!({ "file_path": path })).unwrap();
        assert!(got.starts_with("\u{2026}/"), "{got}");
        assert!(
            got.ends_with("/monitor-core/src/ingest/extract.rs"),
            "{got}"
        );
        assert!(got.chars().count() <= MAX_DETAIL_CHARS);
        // A name too long to start at a slash still keeps its end, to the cap.
        let name = format!("/p/{}.rs", "n ".repeat(100));
        let got = shown("Read", json!({ "file_path": name })).unwrap();
        assert!(
            got.starts_with('\u{2026}') && got.ends_with("n .rs"),
            "{got}"
        );
        assert_eq!(got.chars().count(), MAX_DETAIL_CHARS);
        // Patterns and commands keep their start.
        let got = shown("Grep", json!({ "pattern": path })).unwrap();
        assert!(got.starts_with("/home/u/"), "{got}");
        let got = shown("Bash", json!({ "command": path })).unwrap();
        assert!(got.starts_with("/home/u/"), "{got}");
    }

    #[test]
    fn a_denied_path_is_a_protected_file_however_long() {
        let long = format!("/p/{}/.env", "y".repeat(20_000));
        for path in ["/p/.env", "/home/u/.ssh/id_rsa", "/p/.en\u{200b}v", &long] {
            let got = shown("Read", json!({"file_path":path}));
            assert_eq!(got.as_deref(), Some(PROTECTED_FILE), "{}", path.len());
        }
    }

    #[test]
    fn missing_blank_and_over_long_text_gives_no_detail() {
        for (tool, key) in FIELDS {
            for input in [
                json!({}),
                json!({ key: 7 }),
                json!({ key: "  " }),
                json!(null),
            ] {
                assert_eq!(shown(tool, input), None, "{tool}");
            }
            let long = "y ".repeat(20_000);
            assert_eq!(shown(tool, json!({ key: long })), None, "{tool}");
        }
    }

    #[test]
    fn debug_shows_no_content() {
        let d = Detail::new("make build").unwrap();
        assert_eq!(format!("{d:?}"), "Detail(..)");
    }

    #[test]
    fn deserialising_redacts_and_caps() {
        let raw = json!(format!("{} {}", fake_secret(), "n ".repeat(100)));
        let d: Detail = serde_json::from_value(raw).unwrap();
        assert!(d.as_str().starts_with("[REDACTED]"), "{}", d.as_str());
        assert_eq!(d.as_str().chars().count(), MAX_DETAIL_CHARS);
        assert!(serde_json::from_value::<Detail>(json!("")).is_err());
    }

    fn tool_and_key() -> impl Strategy<Value = (&'static str, &'static str)> {
        prop::sample::select(FIELDS.to_vec())
    }

    proptest! {
        #[test]
        fn any_input_gives_a_short_clean_detail_or_none(
            (tool, key) in tool_and_key(),
            text in prop_oneof![noisy(), "\\PC{0,200}", "(?s).{0,200}"],
        ) {
            if let Some(d) = Detail::of_tool(tool, &json!({ key: text })) {
                prop_assert!(d.as_str().chars().count() <= MAX_DETAIL_CHARS);
                prop_assert!(!has_cf(d.as_str()) && !d.as_str().contains(['\n', '\r']));
                prop_assert!(!leaks(d.as_str()), "{}", d.as_str());
                let json = serde_json::to_value(&d).unwrap();
                prop_assert_eq!(serde_json::from_value::<Detail>(json).unwrap(), d);
            }
        }

        // A cut made first would leave the head of a secret that straddles it.
        #[test]
        fn redaction_runs_before_the_cap(
            (tool, key) in tool_and_key(), pad in 40usize..90,
        ) {
            let text = format!("{}{} tail", "n ".repeat(pad / 2), fake_secret());
            let d = Detail::of_tool(tool, &json!({ key: text })).unwrap();
            prop_assert!(!d.as_str().contains("sk_"), "{}", d.as_str());
        }

        #[test]
        fn nothing_after_a_break_inside_a_secret_shows(
            which in 0..5usize,
            brk in prop::sample::select(BREAKS.to_vec()),
            lead in prop::sample::select(vec!["", "run ", "a=1 && "]),
            between in prop::sample::select(vec![" ", "\nnext "]),
        ) {
            let q = "Q".repeat(24);
            let shape = match which {
                0 => [
                    "-----BEGIN ", "PRIVATE KEY-----", brk, &q, brk, "-----END PRIVATE KEY-----",
                ].concat(),
                1 => format!("PASSWORD=\"one\\{brk} two\""),
                2 => format!("curl -u \"name:one\\{brk} two\""),
                3 => format!("token:{brk}  {q}"),
                _ => format!("secret: |{brk}  {q}"),
            };
            let command = format!("{lead}{shape}{between}ZZMARK");
            let got = shown("Bash", json!({ "command": command })).unwrap_or_default();
            prop_assert!(!got.contains("ZZMARK") && !leaks(&got), "{:?}", got);
        }

        #[test]
        fn a_long_read_path_is_a_short_end_of_itself(path in "(/[a-z ]{1,12}){8,30}") {
            let got = shown("Read", json!({ "file_path": path })).unwrap();
            prop_assert!(got.chars().count() <= MAX_DETAIL_CHARS);
            match got.strip_prefix('\u{2026}') {
                Some(end) => prop_assert!(path.ends_with(end), "{}", got),
                None => prop_assert_eq!(&got, &path),
            }
            let d = Detail::new(&got).unwrap();
            prop_assert_eq!(d.as_str(), got);
        }

        #[test]
        fn a_denied_path_never_shows(
            dir in "[a-z/]{0,120}",
            name in prop::sample::select(vec![".env", "id_rsa", "a.pem", "secrets.toml", ".dev.vars"]),
        ) {
            let got = shown("Read", json!({"file_path":format!("/{dir}/{name}")}));
            prop_assert_eq!(got.as_deref(), Some(PROTECTED_FILE));
        }
    }

    pub(crate) mod transcript {
        use super::*;
        use crate::ingest::extract::tests::{tool_line, AID, T};
        use crate::ingest::extract::{Extractor, MAX_ID_CHARS};
        use crate::{Snapshot, ToolLink};
        use ActivityKind::*;

        type Seen = (ActivityKind, Option<String>, Option<ToolLink>);

        pub(crate) fn line(ty: &str, content: Value) -> Value {
            json!({"type":ty,"timestamp":T,"message":{"content":content}})
        }

        pub(crate) fn use_line(name: &str, id: &str, input: Value) -> Value {
            let block = json!({"type":"tool_use","id":id,"name":name,"input":input});
            tool_line(None, Some(T), block)
        }

        pub(crate) fn result_line(id: &str, failed: bool) -> Value {
            line(
                "user",
                json!([{"type":"tool_result","tool_use_id":id,"is_error":failed,"content":"out"}]),
            )
        }

        fn events(v: &Value) -> Vec<Event> {
            Extractor::new().line(v.to_string().as_bytes())
        }

        fn seen(v: &Value) -> Seen {
            match events(v).remove(0) {
                Event::Activity {
                    kind, detail, tool, ..
                } => (kind, detail.map(|d| d.as_str().to_string()), tool),
                e => panic!("{e:?}"),
            }
        }

        fn used(id: &str) -> Option<ToolLink> {
            Some(ToolLink::Use(id.into()))
        }

        fn result(id: &str) -> Option<ToolLink> {
            Some(ToolLink::Result(id.into()))
        }

        #[test]
        fn a_tool_use_line_gives_its_kind_detail_and_link() {
            for (name, key, kind) in [
                ("Read", "file_path", Reading),
                ("Grep", "pattern", Searching),
                ("Glob", "pattern", Searching),
                ("Bash", "command", Running),
            ] {
                let got = seen(&use_line(name, "t1", json!({ key: "text" })));
                assert_eq!(got, (kind, Some("text".into()), used("t1")), "{name}");
            }
            for (name, kind) in [("Edit", Editing), ("Agent", Delegating), ("WebFetch", Idle)] {
                let input = json!({"command":"text","pattern":"text","file_path":"/p/a"});
                assert_eq!(
                    seen(&use_line(name, "t1", input)),
                    (kind, None, used("t1")),
                    "{name}"
                );
            }
        }

        #[test]
        fn a_result_line_finishes_its_tool_and_a_failed_one_is_an_error() {
            assert_eq!(seen(&result_line("t1", false)), (Idle, None, result("t1")));
            assert_eq!(seen(&result_line("t1", true)), (Error, None, result("t1")));
        }

        #[test]
        fn thinking_and_the_end_of_a_turn_are_read_from_the_line() {
            let think = line("assistant", json!([{"type":"thinking","thinking":"x"}]));
            assert_eq!(seen(&think), (Thinking, None, None));
            let mut end = line("assistant", json!([{"type":"text","text":"x"}]));
            end["message"]["stop_reason"] = json!("end_turn");
            assert_eq!(seen(&end), (Waiting, None, None));
            end["agentId"] = json!(AID);
            assert_eq!(seen(&end), (Idle, None, None));
        }

        // Claude Code writes one block to a line; more must still give one link.
        #[test]
        fn a_line_with_several_tools_links_the_one_that_gave_the_kind() {
            let uses = line(
                "assistant",
                json!([
                    {"type":"tool_use","id":"b","name":"Bash","input":{"command":"first"}},
                    {"type":"tool_use","id":"b2","name":"Bash","input":{"command":"newest"}},
                    {"type":"tool_use","id":"r","name":"Read","input":{"file_path":"/p/a"}},
                ]),
            );
            assert_eq!(seen(&uses), (Running, Some("newest".into()), used("b2")));
            let results = line(
                "user",
                json!([
                    {"type":"tool_result","tool_use_id":"a","is_error":true},
                    {"type":"tool_result","tool_use_id":"b"},
                ]),
            );
            assert_eq!(seen(&results), (Error, None, result("a")));
        }

        #[test]
        fn a_block_on_the_wrong_side_of_the_conversation_says_nothing() {
            let v = line(
                "user",
                json!([{"type":"tool_use","id":"t","name":"Bash",
                "input":{"command":"x"}},{"type":"thinking"}]),
            );
            assert_eq!(seen(&v), (Idle, None, None));
            let v = line(
                "assistant",
                json!([{"type":"tool_result","tool_use_id":"t"}]),
            );
            assert_eq!(seen(&v), (Idle, None, None));
        }

        #[test]
        fn a_tool_id_is_redacted_and_capped_the_same_on_use_and_result() {
            let secret = format!("toolu_ {}", fake_secret());
            let long = "i".repeat(MAX_ID_CHARS + 50);
            for id in [secret.as_str(), long.as_str()] {
                let (.., on_use) = seen(&use_line("Bash", id, json!({"command":"x"})));
                let (.., on_result) = seen(&result_line(id, false));
                let (Some(ToolLink::Use(a)), Some(ToolLink::Result(b))) = (on_use, on_result)
                else {
                    panic!("no link for {id}");
                };
                assert_eq!(a, b);
                assert!(a.len() <= MAX_ID_CHARS && !a.contains("sk_"), "{a}");
            }
            // Within the cap in characters and over the bound in bytes: no link.
            let wide = "\u{e9}".repeat(MAX_ID_CHARS);
            assert_eq!(seen(&use_line("Bash", &wide, json!({}))).2, None);
            assert_eq!(seen(&use_line("Bash", "", json!({}))).2, None);
            assert_eq!(seen(&result_line("", false)).2, None);
        }

        #[test]
        fn a_result_ends_the_tool_its_use_opened() {
            let mut ex = Extractor::new();
            let mut s = Snapshot::default();
            s.apply(&Event::Tick {
                now_ms: crate::ingest::extract::parse_ts(T).unwrap(),
            });
            let mut feed = |v: Value, s: &mut Snapshot| {
                ex.line(v.to_string().as_bytes())
                    .iter()
                    .for_each(|e| s.apply(e));
            };
            let id = "i".repeat(MAX_ID_CHARS + 1);
            feed(use_line("Bash", &id, json!({"command":"make"})), &mut s);
            feed(line("assistant", json!([{"type":"text"}])), &mut s);
            let open = |s: &Snapshot| s.activity[0].kind_state.as_ref().unwrap().open.clone();
            assert_eq!(open(&s).map(|o| o.len()), Some(MAX_ID_CHARS));
            feed(result_line(&id, false), &mut s);
            assert_eq!(open(&s), None);
        }

        /// Every place a transcript line can carry text, each holding the planted secret
        /// beside a marker that names the place.
        fn planted(tool: &str, secret: &str) -> Vec<Value> {
            let at = |place: &str| format!("{place} {secret}");
            let input: serde_json::Map<String, Value> = [
                "file_path",
                "pattern",
                "command",
                "path",
                "glob",
                "description",
                "prompt",
                "content",
                "old_string",
                "new_string",
                "url",
                "query",
            ]
            .iter()
            .map(|k| (k.to_string(), json!(at(&format!("IN_{k}")))))
            .collect();
            let mut two_line = input.clone();
            two_line.insert(
                "command".into(),
                json!(format!("{}\nSECOND_LINE", at("IN_command"))),
            );
            vec![
                line(
                    "assistant",
                    json!([{"type":"thinking","thinking":at("THOUGHT"),"signature":at("SIG")}]),
                ),
                line("assistant", json!([{"type":"text","text":at("REPLY")}])),
                use_line(tool, &at("USE_ID"), Value::Object(two_line)),
                json!({"type":"user","timestamp":T,
                    "message":{"content":[{"type":"tool_result","tool_use_id":at("USE_ID"),
                        "is_error":true,"content":at("RESULT")}]},
                    "toolUseResult":{"stdout":at("STDOUT"),"originalFile":at("FILE")}}),
                line("user", json!(at("PROMPT"))),
            ]
        }

        #[test]
        fn only_the_allowed_field_is_forwarded_and_no_planted_secret_is() {
            let secret = fake_secret();
            for tool in [
                "Read", "Grep", "Glob", "Bash", "Edit", "Write", "Agent", "WebFetch",
            ] {
                let mut ex = Extractor::new();
                let mut s = Snapshot::default();
                s.apply(&Event::Tick {
                    now_ms: crate::ingest::extract::parse_ts(T).unwrap(),
                });
                let (mut kinds, mut queued) = (String::new(), 0);
                for v in planted(tool, &secret) {
                    for e in ex.line(v.to_string().as_bytes()) {
                        s.apply(&e);
                        if let Event::Activity {
                            detail, tool: link, ..
                        } = &e
                        {
                            let text = detail.as_ref().map_or("", |d| d.as_str());
                            assert!(!format!("{text}{link:?}").contains(&secret), "{tool}");
                            kinds.push_str(text);
                        }
                    }
                    // Shown, latest, queued and open are all in here.
                    let state = &s.activity[0].kind_state.as_ref().unwrap();
                    queued += usize::from(state.queued.is_some());
                    let json = serde_json::to_string(state).unwrap();
                    assert!(!json.contains(&secret), "{tool} {json}");
                    for hidden in [
                        "THOUGHT",
                        "SIG ",
                        "REPLY",
                        "RESULT",
                        "STDOUT",
                        "FILE ",
                        "PROMPT",
                        "SECOND_LINE",
                    ] {
                        assert!(!json.contains(hidden), "{tool} {hidden} {json}");
                    }
                }
                assert!(queued > 0, "the check never saw a queued activity");
                let allowed = match tool {
                    "Read" => "IN_file_path [REDACTED]",
                    "Grep" | "Glob" => "IN_pattern [REDACTED]",
                    "Bash" => "IN_command [REDACTED]",
                    _ => "",
                };
                assert_eq!(kinds, allowed, "{tool}");
            }
        }

        proptest! {
            #[test]
            fn detail_comes_only_from_the_four_tools(
                name in prop::sample::select(vec![
                    "Read", "Grep", "Glob", "Bash", "Edit", "Write", "MultiEdit", "Agent", "mcp__a__b",
                ]),
                text in "\\PC{0,120}",
                id in "\\PC{0,200}",
            ) {
                let input = json!({"file_path":text,"pattern":text,"command":text});
                let (kind, detail, tool) = seen(&use_line(name, &id, input));
                if detail.is_some() {
                    prop_assert!(FIELDS.iter().any(|f| f.0 == name), "{}", name);
                    prop_assert!(kind.carries_detail(), "{}", name);
                }
                if let Some(ToolLink::Use(kept)) = tool {
                    prop_assert!(kept.len() <= MAX_ID_CHARS && !leaks(&kept));
                }
            }
        }
    }
}
