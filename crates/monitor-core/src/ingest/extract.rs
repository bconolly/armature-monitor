//! Turns one transcript line into events. Pure, no IO.
//!
//! Contract: every string that leaves here is cleaned on its raw text (control
//! and invisible characters dropped, then redacted, then capped) before any
//! JSON serialisation, so neither a hidden character nor escaping can hide a
//! secret from the redactor. Edit bodies alone keep tab, newline and CRLF.
//! Only `user` and `assistant` lines are read. Edit events come from the
//! assistant `tool_use` input alone, never from `toolUseResult`.

use super::detail::{observation, Fact};
use crate::redact::{invisible, path_denied, redact, redact_line, Redacted, MAX_SCANNED_BYTES};
use crate::{Edit, EditSource, Event};
use serde_json::Value;
use std::collections::HashMap;

/// Counts of lines set aside, so format drift shows without any content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub lines: u64,
    pub oversize_lines: u64,
    pub bad_json: u64,
    pub unknown_type: u64,
    pub no_timestamp: u64,
    pub bad_agent_id: u64,
    pub denied_edits: u64,
}

pub const MAIN_AGENT: &str = "main";
pub const UNNAMED_AGENT: &str = "subagent";

const MAX_NAME_CHARS: usize = 64;
pub(crate) const MAX_ID_CHARS: usize = 128;
const MAX_PATH_CHARS: usize = 512;
/// Longest tool name shown; real names (including `mcp__server__tool`) are shorter.
const MAX_TOOL_CHARS: usize = 64;
/// Shown for a well-formed tool name that is not a known one.
pub(crate) const OTHER_TOOL: &str = "other";
/// Largest name, id or path handed to the redactor, well inside its own
/// 16 KiB cap plus 4 KiB scan margin, so it always sees the whole text.
const MAX_FIELD_BYTES: usize = 16 * 1024;
/// An agent id is `a` plus 16 hex characters today; allow a little drift.
const MAX_AGENT_ID_LEN: usize = 64;
const MAX_NAMES: usize = 256;
const MAX_PENDING_SPAWNS: usize = 64;
const MAX_BLOCKS: usize = 16;
const MAX_MULTI_EDITS: usize = 32;
/// Bound on re-cleaning a cut field; one extra pass is the usual need.
const MAX_CUT_PASSES: usize = 4;

/// Line types that are read on purpose and carry nothing to show.
const IGNORED_TYPES: &[&str] = &[
    "system",
    "attachment",
    "queue-operation",
    "file-history-snapshot",
    "file-history-delta",
    "derived-from",
    "custom-title",
    "agent-name",
    "last-prompt",
    "bridge-session",
    "atis-latch",
    "tools-used",
    "api-request",
    "api-request-blob",
    "api-request-shape",
    "data-flow-records",
];

#[derive(Debug, Default)]
pub struct Extractor {
    stats: Stats,
    /// `agentId` to display name. The id is only ever a key here, never a path.
    names: HashMap<String, String>,
    /// Open `Agent` spawns: tool-use id and the role it asked for.
    pending: Vec<(String, String)>,
    /// File of the line being read, for ids made up when a tool use has none.
    file: u32,
}

/// Epoch milliseconds of an ISO 8601 UTC time such as `2026-01-01T10:00:00.000Z`.
pub fn parse_ts(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let num = |from: usize, len: usize| -> Option<u64> {
        let d = b.get(from..from + len)?;
        d.iter()
            .all(u8::is_ascii_digit)
            .then(|| d.iter().fold(0u64, |a, c| a * 10 + u64::from(c - b'0')))
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if [b[4], b[7], b[10], b[13], b[16]] != *b"--T::" {
        return None;
    }
    let mut at = 19;
    let mut ms = 0;
    if b.get(at) == Some(&b'.') {
        let frac = &b[at + 1..];
        let digits = frac.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        for i in 0..3 {
            ms = ms * 10
                + frac
                    .get(i)
                    .filter(|_| i < digits)
                    .map_or(0, |c| u64::from(c - b'0'));
        }
        at += 1 + digits;
    }
    if &b[at..] != b"Z" {
        return None;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let dim = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if y < 1970
        || !(1..=12).contains(&mo)
        || d < 1
        || d > dim[mo as usize - 1]
        || h > 23
        || mi > 59
        || sec > 59
    {
        return None;
    }
    let days_before_year = (1970..y)
        .map(|v| {
            if v % 4 == 0 && (v % 100 != 0 || v % 400 == 0) {
                366
            } else {
                365
            }
        })
        .sum::<u64>();
    let days = days_before_year + dim[..mo as usize - 1].iter().sum::<u64>() + d - 1;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms)
}

/// Whether the redactor can see all of `s`.
pub(crate) fn scannable(s: &str) -> bool {
    let visible: usize = s
        .chars()
        .filter(|c| !invisible(*c))
        .map(char::len_utf8)
        .sum();
    visible <= MAX_FIELD_BYTES && s.len() <= MAX_SCANNED_BYTES
}

/// Invisible characters dropped and the whole text redacted
/// ([`redact_line`]), then cut to `max` characters. The cut comes after the
/// redaction so it can never leave a partial secret, and the result is cleaned
/// again until it stops changing, because a cut can make a new match (ten
/// digits left of twelve). Text longer than the redactor can see is refused
/// (`None`) rather than shown in part.
pub(crate) fn cleaned(s: &str, max: usize) -> Option<String> {
    cleaned_by(s, |t| t.chars().take(max).collect())
}

/// [`cleaned`] with the caller's own cut.
pub(crate) fn cleaned_by(s: &str, cut: impl Fn(String) -> String) -> Option<String> {
    if !scannable(s) {
        return None;
    }
    settle(s, MAX_CUT_PASSES, |t| cut(redact_line(t)))
}

/// Whether `path` is denied, as it came or as it would be cleaned. Both are
/// judged whole, never a capped copy.
pub(crate) fn denied_path(path: &str) -> bool {
    path_denied(path) || cleaned(path, usize::MAX).is_some_and(|p| path_denied(&p))
}

/// Applies `step` until its output stops changing. Running out of `passes`
/// first yields `None`: text that is still moving may still hold part of a
/// secret, so it is refused rather than shown.
fn settle(s: &str, passes: usize, step: impl Fn(&str) -> String) -> Option<String> {
    let mut out = step(s);
    for _ in 0..passes {
        let next = step(&out);
        if next == out {
            return Some(out);
        }
        out = next;
    }
    None
}

/// Whether an id is short enough to keep.
pub(crate) fn id_fits(id: &str) -> bool {
    id.len() <= MAX_ID_CHARS
}

/// A tool id as it is forwarded: redacted and capped, the same on a use and on
/// its result so the two still match. `None` when nothing is left.
pub(crate) fn tool_id(id: &str) -> Option<String> {
    // The cap counts characters and the bound counts bytes, so both apply.
    cleaned(id, MAX_ID_CHARS).filter(|s| !s.is_empty() && id_fits(s))
}

/// What a line's blocks say happened. A tool is used on an assistant line and
/// finishes on a user line. Thinking is noted by its block alone; no text of it,
/// or of a result, is read.
fn facts_of<'a>(is_user: bool, line: &'a Value, blocks: &'a [Value]) -> Vec<Fact<'a>> {
    let ended = !is_user && line["message"]["stop_reason"] == "end_turn";
    blocks
        .iter()
        .filter_map(|b| match (is_user, b["type"].as_str()?) {
            (false, "thinking") => Some(Fact::Thinking),
            (false, "tool_use") => Some(Fact::ToolUse {
                name: b["name"].as_str()?,
                id: b["id"].as_str(),
                input: &b["input"],
            }),
            (true, "tool_result") => Some(Fact::ToolResult {
                id: b["tool_use_id"].as_str(),
                failed: b["is_error"] == true,
            }),
            _ => None,
        })
        .chain(ended.then_some(Fact::TurnEnded))
        .collect()
}

/// Tools that Claude Code and the Armature harness emit. A name outside this
/// list and the `mcp__server__tool` form is not forwarded: the redactor cannot
/// tell an unrecognised secret from a name, so only a name we know is shown.
/// It must be extended when Claude Code adds a tool, or the new tool shows as
/// [`OTHER_TOOL`].
const KNOWN_TOOLS: &[&str] = &[
    "Agent",
    "AskUserQuestion",
    "Bash",
    "BashOutput",
    "CronCreate",
    "CronDelete",
    "CronList",
    "Edit",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "Glob",
    "Grep",
    "KillBash",
    "KillShell",
    "LSP",
    "LS",
    "ListMcpResourcesTool",
    "Monitor",
    "MultiEdit",
    "NotebookEdit",
    "NotebookRead",
    "PushNotification",
    "Read",
    "ReadMcpResourceTool",
    "RemoteTrigger",
    "ScheduleWakeup",
    "SendMessage",
    "Skill",
    "SlashCommand",
    "StructuredOutput",
    "SubagentHandback",
    "Task",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskOutput",
    "TaskStop",
    "TaskUpdate",
    "TeamCreate",
    "TeamDelete",
    "TodoRead",
    "TodoWrite",
    "ToolSearch",
    "WebFetch",
    "WebSearch",
    "Workflow",
    "Write",
];

/// `mcp__<server>__<tool>`, each part non-empty.
fn is_mcp_name(n: &str) -> bool {
    n.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .is_some_and(|(server, tool)| !server.is_empty() && !tool.is_empty())
}

/// The tool's name when it is a short plain identifier that the redactor
/// leaves alone: a known tool or an MCP tool as is, any other plain name as
/// [`OTHER_TOOL`]. A name that is not plain (spaces, control characters, a
/// token-shaped string) is dropped, so no text from the transcript beyond a
/// tool name can reach the page.
pub(crate) fn tool_name(block: &Value) -> Option<String> {
    let n = block["name"].as_str()?;
    let plain = !n.is_empty()
        && n.chars().count() <= MAX_TOOL_CHARS
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c));
    if !(plain && redact(n) == n) {
        return None;
    }
    let known = KNOWN_TOOLS.contains(&n) || is_mcp_name(n);
    Some(if known { n } else { OTHER_TOOL }.to_string())
}

pub(crate) fn name_of(s: &str) -> String {
    match cleaned(s, MAX_NAME_CHARS) {
        Some(n) if !n.trim().is_empty() => n,
        _ => UNNAMED_AGENT.to_string(),
    }
}

fn valid_agent_id(s: &str) -> bool {
    (1..=MAX_AGENT_ID_LEN).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Extractor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Names the agent a line's `agentId` refers to (for example from
    /// `meta.json`). False when the id is invalid or the table is full.
    pub fn name_agent(&mut self, agent_id: &str, name: &str) -> bool {
        if !valid_agent_id(agent_id)
            || (self.names.len() >= MAX_NAMES && !self.names.contains_key(agent_id))
        {
            return false;
        }
        self.names.insert(agent_id.to_string(), name_of(name));
        true
    }

    pub fn line(&mut self, raw: &[u8]) -> Vec<Event> {
        self.line_from(0, raw)
    }

    /// One line read from transcript file `file`.
    pub fn line_from(&mut self, file: u32, raw: &[u8]) -> Vec<Event> {
        self.file = file;
        if raw.iter().all(u8::is_ascii_whitespace) {
            return Vec::new();
        }
        self.stats.lines += 1;
        let Ok(v) = serde_json::from_slice::<Value>(raw) else {
            self.stats.bad_json += 1;
            return Vec::new();
        };
        let ty = v.get("type").and_then(Value::as_str);
        if !matches!(ty, Some("user" | "assistant")) {
            if !ty.is_some_and(|t| IGNORED_TYPES.contains(&t)) {
                self.stats.unknown_type += 1;
            }
            return Vec::new();
        }
        let agent = match v.get("agentId") {
            None | Some(Value::Null) => MAIN_AGENT.to_string(),
            Some(Value::String(id)) if valid_agent_id(id) => self
                .names
                .get(id)
                .cloned()
                .unwrap_or_else(|| UNNAMED_AGENT.to_string()),
            Some(_) => {
                self.stats.bad_agent_id += 1;
                return Vec::new();
            }
        };
        let blocks: &[Value] = v
            .pointer("/message/content")
            .and_then(Value::as_array)
            .map_or(&[], |a| &a[..a.len().min(MAX_BLOCKS)]);
        self.learn_spawns(ty == Some("user"), &v, blocks);
        let Some(ts_ms) = v
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_ts)
        else {
            self.stats.no_timestamp += 1;
            return Vec::new();
        };
        let facts = facts_of(ty == Some("user"), &v, blocks);
        let doing = observation(agent == MAIN_AGENT, &facts);
        let mut out = vec![Event::Activity {
            agent: agent.clone(),
            ts_ms,
            kind: doing.kind,
            detail: doing.detail,
            tool: doing.tool,
        }];
        if ty == Some("assistant") {
            for b in blocks.iter().filter(|b| b["type"] == "tool_use") {
                if let Some(name) = tool_name(b) {
                    out.push(Event::Tool {
                        agent: agent.clone(),
                        name,
                    });
                }
                self.tool_use(b, &agent, ts_ms, &mut out);
            }
        }
        out
    }

    /// Records `Agent` spawns and links a spawn result to its `agentId`, so a
    /// subagent's lines can be named after the role that was asked for.
    fn learn_spawns(&mut self, is_user: bool, line: &Value, blocks: &[Value]) {
        for b in blocks {
            if !is_user && b["type"] == "tool_use" && b["name"] == "Agent" {
                let (Some(id), Some(role)) = (
                    b["id"].as_str(),
                    b.pointer("/input/subagent_type").and_then(Value::as_str),
                ) else {
                    continue;
                };
                if id_fits(id) {
                    if self.pending.len() >= MAX_PENDING_SPAWNS {
                        self.pending.remove(0);
                    }
                    // Dropped rather than cut, so no part of one is kept.
                    let role = if role.len() <= MAX_FIELD_BYTES {
                        role
                    } else {
                        ""
                    };
                    self.pending.push((id.to_string(), role.to_string()));
                }
            } else if is_user && b["type"] == "tool_result" {
                let Some(id) = b["tool_use_id"].as_str() else {
                    continue;
                };
                let Some(i) = self.pending.iter().position(|(p, _)| p == id) else {
                    continue;
                };
                let (_, role) = self.pending.remove(i);
                if let Some(agent_id) = line
                    .pointer("/toolUseResult/agentId")
                    .and_then(Value::as_str)
                {
                    self.name_agent(agent_id, &role);
                }
            }
        }
    }

    fn tool_use(&mut self, b: &Value, agent: &str, ts_ms: u64, out: &mut Vec<Event>) {
        let Some(tool) = b["name"].as_str() else {
            return;
        };
        // Most tool uses are not edits; skip the id redaction for them.
        if !matches!(tool, "Edit" | "Write" | "MultiEdit") || !b["input"]["file_path"].is_string() {
            return;
        }
        let id = b["id"]
            .as_str()
            .and_then(tool_id)
            .unwrap_or_else(|| format!("f{}l{}", self.file, self.stats.lines));
        let (edits, denied) = edits_of(tool, &b["input"], id, agent, ts_ms, EditSource::Transcript);
        self.stats.denied_edits += denied;
        out.extend(edits.into_iter().map(Event::Edit));
    }
}

/// The edits one `Edit`, `Write` or `MultiEdit` tool use makes, redacted and path-checked, and how
/// many of them were for a denied path. A denied path keeps the edit but none of its text. Both
/// ingest paths use this one function, so neither can skip the path check. `source` is named by
/// the caller and is never read from the input.
pub(crate) fn edits_of(
    tool: &str,
    input: &Value,
    id: String,
    agent: &str,
    ts_ms: u64,
    source: EditSource,
) -> (Vec<Edit>, u64) {
    let Some(path) = input["file_path"].as_str() else {
        return (Vec::new(), 0);
    };
    let pairs: Vec<(String, &str, &str)> = match tool {
        "Edit" => vec![(id, str_of(input, "old_string"), str_of(input, "new_string"))],
        "Write" => vec![(id, "", str_of(input, "content"))],
        "MultiEdit" => match input["edits"].as_array() {
            Some(list) => list
                .iter()
                .take(MAX_MULTI_EDITS)
                .filter(|e| e.is_object())
                .enumerate()
                .map(|(i, e)| {
                    (
                        format!("{id}#{i}"),
                        str_of(e, "old_string"),
                        str_of(e, "new_string"),
                    )
                })
                .collect(),
            None => return (Vec::new(), 0),
        },
        _ => return (Vec::new(), 0),
    };
    let shown = cleaned(path, MAX_PATH_CHARS).unwrap_or_else(|| "[path too long]".into());
    let denied = denied_path(path);
    let body = |t: &str| {
        if denied {
            Redacted::default()
        } else {
            Redacted::body(t)
        }
    };
    let edits: Vec<Edit> = pairs
        .into_iter()
        .map(|(id, old, new)| Edit {
            source,
            id,
            path: shown.clone(),
            agent: Some(agent.to_string()),
            old: body(old),
            new: body(new),
            ts_ms,
        })
        .collect();
    let count = if denied { edits.len() as u64 } else { 0 };
    (edits, count)
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ingest::fake_secret;
    use crate::redact::visible::tests::{formatted, has_cf, leaks, noisy};
    use crate::{Edit, Event};
    use proptest::prelude::*;
    use serde_json::{json, Value};

    pub(crate) const T: &str = "2026-01-01T10:00:00.000Z";
    pub(crate) const AID: &str = "a0000000000000001";

    fn run(ex: &mut Extractor, v: &Value) -> Vec<Event> {
        ex.line(v.to_string().as_bytes())
    }

    // Both ingest paths judge the same text as the Read detail: the whole path.
    #[test]
    fn an_edit_is_denied_by_the_whole_path_not_the_shown_cut() {
        let tail = "/.npmrc";
        let head = format!("/p/{}{tail}", "y".repeat(MAX_PATH_CHARS - 3 - tail.len()));
        let path = format!("{head}_notes.md");
        let input = json!({"old_string":"old","new_string":"new","file_path":path});
        let (edits, denied) = edits_of("Edit", &input, "t".into(), MAIN_AGENT, 1, EditSource::Hook);
        assert_eq!((denied, edits[0].new.as_str()), (0, "new"));
    }

    pub(crate) fn tool_line(agent: Option<&str>, ts: Option<&str>, block: Value) -> Value {
        let mut v = json!({"type":"assistant","message":{"role":"assistant","content":[block]}});
        if let Some(a) = agent {
            v["agentId"] = json!(a);
        }
        if let Some(t) = ts {
            v["timestamp"] = json!(t);
        }
        v
    }

    fn edit_block(path: &str, old: &str, new: &str) -> Value {
        json!({"type":"tool_use","id":"toolu_e","name":"Edit",
               "input":{"file_path":path,"old_string":old,"new_string":new}})
    }

    fn edits(events: &[Event]) -> Vec<Edit> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Edit(x) => Some(x.clone()),
                _ => None,
            })
            .collect()
    }

    fn tools(events: &[Event]) -> Vec<(String, String)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Tool { agent, name } => Some((agent.clone(), name.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_tool_use_names_the_tool_for_its_agent_and_never_its_input() {
        let mut ex = Extractor::new();
        assert!(ex.name_agent(AID, "developer"));
        let out = run(
            &mut ex,
            &tool_line(Some(AID), Some(T), edit_block("/p/a.rs", "old", "new")),
        );
        assert_eq!(tools(&out), [("developer".to_string(), "Edit".to_string())]);
        let bash = json!({"type":"tool_use","id":"t","name":"Bash",
            "input":{"command":"echo ok\nhunter2","description":"hunter2"}});
        let out = run(&mut ex, &tool_line(Some(AID), Some(T), bash));
        assert_eq!(tools(&out), [("developer".to_string(), "Bash".to_string())]);
        assert!(!serde_json::to_string(&out).unwrap().contains("hunter2"));
    }

    #[test]
    fn a_cut_that_never_settles_is_refused() {
        let grows = |t: &str| format!("{t}x");
        assert_eq!(settle("a", 4, grows), None);
        let shrinks_to_a_stop = |t: &str| {
            t.chars()
                .take(t.chars().count().saturating_sub(1).max(3))
                .collect()
        };
        assert_eq!(settle("abcdef", 4, shrinks_to_a_stop), Some("abc".into()));
        // Settling on exactly the last pass is still settled.
        assert_eq!(settle("abcdefg", 4, shrinks_to_a_stop), Some("abc".into()));
        assert_eq!(settle("abcdefgh", 4, shrinks_to_a_stop), None);
    }

    #[test]
    fn an_unknown_tool_name_shows_a_generic_label() {
        let mut ex = Extractor::new();
        for unknown in [
            "Zq9Lm2Xv7Kp4Rt8",
            "mcp__only",
            "mcp____x",
            "mcp__a__",
            "Edit2",
            "edit",
        ] {
            let block = json!({"type":"tool_use","id":"t","name":unknown,"input":{}});
            assert_eq!(
                tools(&run(&mut ex, &tool_line(None, Some(T), block))),
                [("main".to_string(), OTHER_TOOL.to_string())],
                "{unknown:?}"
            );
        }
        for known in [
            "Agent",
            "Bash",
            "MultiEdit",
            "SubagentHandback",
            "mcp__claude-in-chrome__tabs_create",
            "mcp__srv.a__tool:b",
        ] {
            let block = json!({"type":"tool_use","id":"t","name":known,"input":{}});
            assert_eq!(
                tools(&run(&mut ex, &tool_line(None, Some(T), block)))[0].1,
                known
            );
        }
    }

    #[test]
    fn a_tool_name_that_is_not_a_plain_identifier_is_dropped() {
        let mut ex = Extractor::new();
        for bad in [
            "",
            "rm -rf /",
            "a\nb",
            &"x".repeat(MAX_TOOL_CHARS + 1),
            "<script>",
        ] {
            let block = json!({"type":"tool_use","id":"t","name":bad,"input":{}});
            assert!(
                tools(&run(&mut ex, &tool_line(None, Some(T), block))).is_empty(),
                "{bad:?}"
            );
        }
        let planted = json!({"type":"tool_use","id":"t","name":fake_secret(),"input":{}});
        assert!(tools(&run(&mut ex, &tool_line(None, Some(T), planted))).is_empty());
    }

    #[test]
    fn parses_timestamps_and_rejects_bad_ones() {
        let base = 20_454u64 * 86_400_000;
        assert_eq!(parse_ts(T), Some(base + 36_000_000));
        assert_eq!(parse_ts("2026-01-01T10:00:00Z"), Some(base + 36_000_000));
        assert_eq!(parse_ts("2026-01-01T10:00:00.5Z"), Some(base + 36_000_500));
        assert_eq!(parse_ts("1970-01-01T00:00:00.000Z"), Some(0));
        for bad in [
            "",
            "2026-13-01T10:00:00Z",
            "2026-02-30T10:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01 10:00:00Z",
            "2026-01-01T10:00:00",
            "1969-12-31T23:59:59Z",
            "2026-01-01T10:00:00.Z",
            "２０２６-01-01T10:00:00Z",
        ] {
            assert_eq!(parse_ts(bad), None, "{bad}");
        }
    }

    #[test]
    fn main_line_is_activity_for_main() {
        let mut ex = Extractor::new();
        let v = tool_line(None, Some(T), json!({"type":"text","text":"hi"}));
        assert_eq!(
            run(&mut ex, &v),
            vec![Event::Activity {
                agent: "main".into(),
                ts_ms: parse_ts(T).unwrap(),
                kind: Default::default(),
                detail: None,
                tool: None,
            }]
        );
    }

    #[test]
    fn a_line_without_a_timestamp_gives_no_events() {
        let mut ex = Extractor::new();
        let v = tool_line(None, None, edit_block("/p/a.rs", "a", "b"));
        assert!(run(&mut ex, &v).is_empty());
        assert_eq!(ex.stats().no_timestamp, 1);
        let bad = tool_line(None, Some("yesterday"), json!({"type":"text"}));
        assert!(run(&mut ex, &bad).is_empty());
    }

    #[test]
    fn edit_is_attributed_by_line_agent_id_to_the_named_agent() {
        let mut ex = Extractor::new();
        assert!(ex.name_agent(AID, "developer"));
        let v = tool_line(Some(AID), Some(T), edit_block("/p/a.rs", "old", "new"));
        let out = run(&mut ex, &v);
        let e = edits(&out);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].agent.as_deref(), Some("developer"));
        assert_eq!((e[0].old.as_str(), e[0].new.as_str()), ("old", "new"));
        assert_eq!(e[0].path, "/p/a.rs");
        assert_eq!(e[0].id, "toolu_e");
        assert_eq!(e[0].ts_ms, parse_ts(T).unwrap());
        assert!(matches!(&out[0], Event::Activity { agent, .. } if agent == "developer"));
    }

    #[test]
    fn unnamed_agent_gets_the_generic_name() {
        let mut ex = Extractor::new();
        let v = tool_line(Some(AID), Some(T), json!({"type":"text","text":"x"}));
        assert!(
            matches!(&run(&mut ex, &v)[0], Event::Activity { agent, .. } if agent == "subagent")
        );
    }

    #[test]
    fn spawn_result_names_the_agent_for_later_lines() {
        let mut ex = Extractor::new();
        let spawn = tool_line(
            None,
            Some(T),
            json!({"type":"tool_use","id":"toolu_s","name":"Agent","input":{"subagent_type":"code-reviewer","prompt":"p"}}),
        );
        run(&mut ex, &spawn);
        let result = json!({"type":"user","timestamp":T,
            "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_s","content":"ok"}]},
            "toolUseResult":{"agentId":AID,"status":"async_launched"}});
        run(&mut ex, &result);
        let v = tool_line(Some(AID), Some(T), json!({"type":"text","text":"x"}));
        assert!(
            matches!(&run(&mut ex, &v)[0], Event::Activity { agent, .. } if agent == "code-reviewer")
        );
    }

    #[test]
    fn untrusted_agent_ids_drop_the_line() {
        let mut ex = Extractor::new();
        for id in [
            json!("../etc/passwd"),
            json!(""),
            json!("a".repeat(65)),
            json!(7),
            json!("a b"),
        ] {
            let mut v = tool_line(None, Some(T), edit_block("/p/a.rs", "a", "b"));
            v["agentId"] = id;
            assert!(run(&mut ex, &v).is_empty());
        }
        assert_eq!(ex.stats().bad_agent_id, 5);
        assert!(!ex.name_agent("../x", "developer"));
        // a bad id in toolUseResult never becomes a name
        let result = json!({"type":"user","timestamp":T,
            "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"ok"}]},
            "toolUseResult":{"agentId":"../x"}});
        assert!(run(&mut ex, &result).len() == 1);
    }

    #[test]
    fn write_and_multiedit_shapes() {
        let mut ex = Extractor::new();
        let w = tool_line(
            None,
            Some(T),
            json!({"type":"tool_use","id":"toolu_w","name":"Write","input":{"file_path":"/p/a.rs","content":"body"}}),
        );
        let e = edits(&run(&mut ex, &w));
        assert_eq!((e[0].old.as_str(), e[0].new.as_str()), ("", "body"));
        let m = tool_line(
            None,
            Some(T),
            json!({"type":"tool_use","id":"toolu_m","name":"MultiEdit","input":{"file_path":"/p/a.rs","edits":[{"old_string":"a","new_string":"b"},7,{"old_string":"c","new_string":"d"}]}}),
        );
        let e = edits(&run(&mut ex, &m));
        assert_eq!(e.len(), 2);
        assert_ne!(e[0].id, e[1].id);
        assert_eq!(e[1].new.as_str(), "d");
        for input in [
            json!({}),
            json!({"file_path":3}),
            json!({"file_path":"/p/a","edits":"x"}),
            json!(null),
        ] {
            let odd = tool_line(
                None,
                Some(T),
                json!({"type":"tool_use","id":"t","name":"MultiEdit","input":input}),
            );
            assert!(edits(&run(&mut ex, &odd)).is_empty());
        }
    }

    #[test]
    fn denied_path_keeps_the_edit_but_no_content() {
        let mut ex = Extractor::new();
        let v = tool_line(
            None,
            Some(T),
            edit_block("/home/dev/project/.env", "OLD_BODY", "NEW_BODY"),
        );
        let e = edits(&run(&mut ex, &v));
        assert_eq!(e.len(), 1);
        assert!(e[0].old.is_empty() && e[0].new.is_empty());
        assert_eq!(ex.stats().denied_edits, 1);
        // a control character cannot hide the name from the deny list
        let v = tool_line(None, Some(T), edit_block("/p/.env\u{1}", "OLD_BODY", "x"));
        assert!(edits(&run(&mut ex, &v))[0].old.is_empty());
    }

    #[test]
    fn secrets_are_redacted_in_every_forwarded_field() {
        let s = fake_secret();
        let mut ex = Extractor::new();
        let yaml = format!("token:\n  {}", "X".repeat(24));
        let block = json!({"type":"tool_use","id":s,"name":"Edit",
            "input":{"file_path":format!("/p/{s}.rs"),"old_string":format!("k = \"{s}\""),"new_string":yaml}});
        let out = run(&mut ex, &tool_line(None, Some(T), block));
        let json = serde_json::to_string(&out).unwrap();
        assert!(!json.contains(&"X".repeat(12)), "{json}");
        assert_eq!(edits(&out).len(), 1);
        // a secret in the role name never reaches an event
        let spawn = tool_line(
            None,
            Some(T),
            json!({"type":"tool_use","id":"toolu_s","name":"Agent","input":{"subagent_type":format!("dev {s}")}}),
        );
        run(&mut ex, &spawn);
        let result = json!({"type":"user","timestamp":T,
            "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_s"}]},
            "toolUseResult":{"agentId":AID}});
        run(&mut ex, &result);
        let v = tool_line(Some(AID), Some(T), edit_block("/p/a.rs", "a", "b"));
        let json = serde_json::to_string(&run(&mut ex, &v)).unwrap();
        assert!(!json.contains(&"X".repeat(12)), "{json}");
        assert!(ex.name_agent("a2", &s));
        let v = tool_line(Some("a2"), Some(T), edit_block("/p/a.rs", "a", "b"));
        let json = serde_json::to_string(&run(&mut ex, &v)).unwrap();
        assert!(!json.contains(&"X".repeat(12)), "{json}");
    }

    /// Unicode's default-ignorable code points, plus the other characters that
    /// show nothing between two letters (line separators, annotation marks) and
    /// the controls. Written out here, apart from the code under test.
    const HIDDEN: &[std::ops::RangeInclusive<char>] = &[
        '\0'..='\u{8}',
        '\u{b}'..='\u{c}',
        // CR counts as hidden: alone it takes no width on the page.
        '\r'..='\u{1f}',
        '\u{7f}'..='\u{9f}',
        '\u{ad}'..='\u{ad}',
        '\u{34f}'..='\u{34f}',
        '\u{61c}'..='\u{61c}',
        '\u{115f}'..='\u{1160}',
        '\u{17b4}'..='\u{17b5}',
        '\u{180b}'..='\u{180f}',
        '\u{200b}'..='\u{200f}',
        '\u{2028}'..='\u{202e}',
        '\u{2060}'..='\u{206f}',
        '\u{3164}'..='\u{3164}',
        '\u{fe00}'..='\u{fe0f}',
        '\u{feff}'..='\u{feff}',
        '\u{ffa0}'..='\u{ffa0}',
        '\u{fff0}'..='\u{fffb}',
        '\u{1bca0}'..='\u{1bca3}',
        '\u{1d173}'..='\u{1d17a}',
        '\u{e0000}'..='\u{e0fff}',
    ];

    /// The fixture secret with `hidden` put inside it at each of `cuts`.
    fn split_secret(cuts: &[(usize, char)]) -> String {
        let mut chars: Vec<char> = fake_secret().chars().collect();
        let len = chars.len();
        let mut cuts: Vec<(usize, char)> = cuts
            .iter()
            .map(|&(at, c)| (1 + at % (len - 1), c))
            .collect();
        cuts.sort_unstable_by_key(|&(at, _)| std::cmp::Reverse(at));
        for (at, c) in cuts {
            chars.insert(at, c);
        }
        chars.into_iter().collect()
    }

    fn splits() -> impl Strategy<Value = String> {
        let hidden = prop::char::ranges(std::borrow::Cow::Borrowed(HIDDEN));
        prop::collection::vec((any::<usize>(), hidden), 1..5).prop_map(|c| split_secret(&c))
    }

    #[test]
    fn a_split_secret_in_an_edit_body_is_redacted() {
        for hidden in [
            '\u{1}', '\u{200b}', '\u{202e}', '\u{ad}', '\u{34f}', '\u{fe0f}',
        ] {
            let text = format!("a\n\tk {}\r\n", split_secret(&[(17, hidden)]));
            let v = tool_line(None, Some(T), edit_block("/p/a.rs", &text, &text));
            let e = edits(&run(&mut Extractor::new(), &v));
            assert_eq!(e[0].old.as_str(), "a\n\tk [REDACTED]\r\n", "old {hidden:?}");
            assert_eq!(e[0].new.as_str(), "a\n\tk [REDACTED]\r\n", "new {hidden:?}");
        }
    }

    /// No CR is left that is not part of a CRLF line ending.
    fn has_lone_cr(t: &str) -> bool {
        t.replace("\r\n", "").contains('\r')
    }

    #[test]
    fn a_lone_cr_is_dropped_and_crlf_is_kept() {
        let s = fake_secret();
        let (head, tail) = s.split_at(18);
        let text = format!("a\r\nk {head}\r{tail}\r\r\nb\r");
        let v = tool_line(None, Some(T), edit_block("/p/a.rs", &text, &text));
        let e = edits(&run(&mut Extractor::new(), &v));
        assert_eq!(e[0].old.as_str(), "a\r\nk [REDACTED]\r\nb");
        assert_eq!(e[0].new.as_str(), "a\r\nk [REDACTED]\r\nb");
    }

    /// Code made of pieces that hold no secret shape.
    fn ordinary_code() -> impl Strategy<Value = String> {
        let pieces = vec![
            "fn main() {",
            "}",
            " ",
            "\n",
            "\t",
            "\r\n",
            "let x = 1;",
            "a::b(c, 42)",
            "// café naïve 日本語 ✓ 😀",
            "e\u{301}",
        ];
        prop::collection::vec(prop::sample::select(pieces), 0..40).prop_map(|p| p.concat())
    }

    #[test]
    fn invisible_characters_cannot_split_a_secret_past_the_redactor() {
        let s = fake_secret();
        let (head, tail) = s.split_at(18);
        for hidden in ["\u{200b}", "\u{202e}", "\u{2066}", "\u{feff}"] {
            let path = format!("/p/{head}{hidden}{tail}/a.rs");
            let v = tool_line(None, Some(T), edit_block(&path, "a", "b"));
            let e = edits(&run(&mut Extractor::new(), &v));
            assert_eq!(e[0].path, "/p/[REDACTED]/a.rs", "{hidden:?}");
        }
    }

    #[test]
    fn the_name_table_is_bounded() {
        let mut ex = Extractor::new();
        for i in 0..MAX_NAMES {
            assert!(ex.name_agent(&format!("a{i}"), "x"));
        }
        assert!(!ex.name_agent("overflow", "x"));
        assert!(ex.name_agent("a0", "renamed"));
    }

    #[test]
    fn a_secret_across_the_field_pre_cut_is_still_redacted() {
        let s = crate::ingest::fake_secret();
        // The 31st secret starts just before the old 1024-char pre-cut.
        let path = format!("/p/{}{}", " ".repeat(19), format!("{s} ").repeat(40));
        let mut ex = Extractor::new();
        let v = tool_line(None, Some(T), edit_block(&path, "a", "b"));
        let json = serde_json::to_string(&run(&mut ex, &v)).unwrap();
        assert!(!json.contains("XXXX"), "{json}");
        // Longer than the redactor can see: dropped, not partly shown.
        let long = format!("/p/{}", "y".repeat(20_000));
        let v = tool_line(None, Some(T), edit_block(&long, "a", "b"));
        assert_eq!(edits(&run(&mut ex, &v))[0].path, "[path too long]");
    }

    /// Days since 1970-01-01 by the civil-calendar formula, as an independent check.
    fn reference_ms(y: i64, m: i64, d: i64, h: i64, mi: i64, sec: i64, ms: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        (((days * 24 + h) * 60 + mi) * 60 + sec) * 1000 + ms
    }

    #[test]
    fn calendar_edges() {
        for ok in [
            "2024-02-29T00:00:00Z",
            "2000-02-29T00:00:00Z",
            "2026-04-30T23:59:59Z",
            "2026-12-31T23:59:59.999Z",
            "2026-01-31T00:00:00Z",
            "9999-12-31T23:59:59Z",
        ] {
            assert!(parse_ts(ok).is_some(), "{ok}");
        }
        for bad in [
            "2025-02-29T00:00:00Z",
            "1900-02-29T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2026-01-32T00:00:00Z",
            "2026-01-00T00:00:00Z",
            "2026-00-10T00:00:00Z",
            "2026-01-01T00:60:00Z",
            "2026-01-01T00:00:60Z",
            "2026-01-01T00:00:00.123",
            "2026-01-01T00:00:00Zx",
            "2026-01-01T00:00:00",
        ] {
            assert_eq!(parse_ts(bad), None, "{bad}");
        }
        assert_eq!(
            parse_ts("2026-12-31T23:59:59.999Z").unwrap() as i64,
            reference_ms(2026, 12, 31, 23, 59, 59, 999)
        );
    }

    #[test]
    fn field_size_edges_and_blank_names() {
        let mut ex = Extractor::new();
        let at = |p: &str, ex: &mut Extractor| {
            edits(&run(ex, &tool_line(None, Some(T), edit_block(p, "a", "b"))))[0]
                .path
                .clone()
        };
        assert_eq!(at(&"y".repeat(16_384), &mut ex), "y".repeat(MAX_PATH_CHARS));
        assert_eq!(at(&"y".repeat(16_385), &mut ex), "[path too long]");
        // a denied name stays denied when the shown path is replaced
        let long = format!("/a/{}/.env", "y".repeat(20_000));
        let v = tool_line(None, Some(T), edit_block(&long, "OLD", "NEW"));
        assert!(edits(&run(&mut ex, &v))[0].new.is_empty());
        ex.name_agent(AID, "   ");
        let v = tool_line(Some(AID), Some(T), json!({"type":"text"}));
        assert!(
            matches!(&run(&mut ex, &v)[0], Event::Activity { agent, .. } if agent == "subagent")
        );
        for id in ["a-b_c", "A9"] {
            assert!(ex.name_agent(id, "x"), "{id}");
        }
        assert!(!ex.name_agent("a.b", "x") && !ex.name_agent("a+b", "x"));
    }

    #[test]
    fn missing_tool_id_falls_back_to_the_line_number() {
        let mut ex = Extractor::new();
        let b =
            json!({"type":"tool_use","name":"Write","input":{"file_path":"/p/a","content":"c"}});
        run(&mut ex, &tool_line(None, Some(T), json!({"type":"text"})));
        assert_eq!(
            edits(&run(&mut ex, &tool_line(None, Some(T), b)))[0].id,
            "f0l2"
        );
        assert_eq!(ex.stats().lines, 2);
    }

    #[test]
    fn only_assistant_agent_spawns_and_user_results_name_an_agent() {
        let result = |tid: &str| {
            json!({"type":"user","timestamp":T,
            "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":tid}]},
            "toolUseResult":{"agentId":AID}})
        };
        let spawn = |ty: &str, name: &str| {
            json!({"type":ty,"timestamp":T,
            "message":{"content":[{"type":"tool_use","id":"toolu_s","name":name,"input":{"subagent_type":"architect"}}]}})
        };
        let probe = |ex: &mut Extractor| {
            let v = tool_line(Some(AID), Some(T), json!({"type":"text"}));
            match &run(ex, &v)[0] {
                Event::Activity { agent, .. } => agent.clone(),
                e => panic!("{e:?}"),
            }
        };
        for (ty, name) in [("user", "Agent"), ("assistant", "Bash")] {
            let mut ex = Extractor::new();
            run(&mut ex, &spawn(ty, name));
            run(&mut ex, &result("toolu_s"));
            assert_eq!(probe(&mut ex), "subagent", "{ty} {name}");
        }
        // a tool_result block on an assistant line is not a spawn result
        let mut ex = Extractor::new();
        run(&mut ex, &spawn("assistant", "Agent"));
        let mut r = result("toolu_s");
        r["type"] = json!("assistant");
        run(&mut ex, &r);
        assert_eq!(probe(&mut ex), "subagent");
        run(&mut ex, &result("toolu_s"));
        assert_eq!(probe(&mut ex), "architect");
    }

    #[test]
    fn names_are_length_capped() {
        let mut ex = Extractor::new();
        ex.name_agent(AID, &"n".repeat(500));
        let v = tool_line(Some(AID), Some(T), json!({"type":"text"}));
        match &run(&mut ex, &v)[0] {
            Event::Activity { agent, .. } => assert!(agent.chars().count() <= 64, "{agent}"),
            e => panic!("{e:?}"),
        }
    }

    fn spawn_line(role: &str) -> Value {
        let input = json!({"subagent_type": role});
        let block = json!({"type":"tool_use","id":"toolu_s","name":"Agent","input":input});
        tool_line(None, Some(T), block)
    }

    #[test]
    fn a_cut_to_the_field_cap_is_still_clean() {
        // The cap cuts a 12-digit run to the ten digits of a patient number.
        let raw = format!("{} {}", "n".repeat(53), "7".repeat(12));
        let once = cleaned(&raw, MAX_NAME_CHARS).unwrap();
        assert!(!once.contains("777"), "{once}");
        assert_eq!(cleaned(&once, MAX_NAME_CHARS), Some(once.clone()));
    }

    #[test]
    fn an_over_long_role_is_not_stored_and_names_no_agent() {
        for (len, stored) in [(MAX_FIELD_BYTES, MAX_FIELD_BYTES), (MAX_FIELD_BYTES + 1, 0)] {
            let mut ex = Extractor::new();
            run(&mut ex, &spawn_line(&"r".repeat(len)));
            assert_eq!(ex.pending[0].1.len(), stored, "{len}");
        }
        let mut ex = Extractor::new();
        run(&mut ex, &spawn_line(&"r".repeat(40_000)));
        let result = json!({"type":"user","timestamp":T,
            "message":{"content":[{"type":"tool_result","tool_use_id":"toolu_s"}]},
            "toolUseResult":{"agentId":AID}});
        run(&mut ex, &result);
        assert!(ex.pending.is_empty());
        assert_eq!(ex.names[AID], UNNAMED_AGENT);
    }

    #[test]
    fn never_forwarded_content_stays_out() {
        let mut ex = Extractor::new();
        let think = tool_line(
            None,
            Some(T),
            json!({"type":"thinking","thinking":"PRIVATE_THOUGHT","signature":"SIG"}),
        );
        let bash = tool_line(
            None,
            Some(T),
            json!({"type":"tool_use","id":"b","name":"Bash",
                "input":{"command":"ls\nPRIVATE_CMD","description":"PRIVATE_DESC"}}),
        );
        let res = json!({"type":"user","timestamp":T,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"b","content":"PRIVATE_OUT"}]},
            "toolUseResult":{"stdout":"PRIVATE_OUT","originalFile":"PRIVATE_FILE"}});
        let human = json!({"type":"user","timestamp":T,"message":{"role":"user","content":"PRIVATE_PROMPT"}});
        let all: Vec<Event> = [think, bash, res, human]
            .iter()
            .flat_map(|v| run(&mut ex, v))
            .collect();
        // Four activity events, and the Bash call's tool name: nothing else.
        assert_eq!(all.len(), 5);
        assert_eq!(tools(&all), [("main".to_string(), "Bash".to_string())]);
        assert!(all
            .iter()
            .all(|e| matches!(e, Event::Activity { .. } | Event::Tool { .. })));
        assert!(!serde_json::to_string(&all).unwrap().contains("PRIVATE"));
    }

    #[test]
    fn unknown_types_and_bad_json_are_counted_not_forwarded() {
        let mut ex = Extractor::new();
        assert!(ex.line(b"{\"type\":\"future-thing\",\"x\":1}").is_empty());
        assert!(ex.line(b"{\"type\":\"system\"}").is_empty());
        assert!(ex.line(b"not json \xff").is_empty());
        assert!(ex.line(b"   ").is_empty());
        assert!(ex.line(b"[1,2]").is_empty());
        let s = ex.stats();
        assert_eq!((s.unknown_type, s.bad_json), (2, 1));
    }

    proptest! {
        #[test]
        fn no_shape_beside_a_removed_character_leaves_ingest(text in noisy()) {
            let mut ex = Extractor::new();
            ex.name_agent(AID, &text);
            let v = tool_line(Some(AID), Some(T), edit_block(&text, &text, &text));
            let e = edits(&run(&mut ex, &v)).remove(0);
            for field in [e.old.as_str(), e.new.as_str(), &e.path, e.agent.as_ref().unwrap()] {
                prop_assert!(!leaks(field), "{:?}", field);
            }
        }

        #[test]
        fn no_format_character_leaves_in_a_name_path_or_id(text in formatted()) {
            let mut ex = Extractor::new();
            ex.name_agent(AID, &text);
            let block = json!({"type":"tool_use","id":text,"name":"Edit",
                "input":{"file_path":text,"old_string":"a","new_string":"b"}});
            let e = edits(&run(&mut ex, &tool_line(Some(AID), Some(T), block))).remove(0);
            for field in [&e.id, &e.path, e.agent.as_ref().unwrap()] {
                prop_assert!(!has_cf(field), "{:?}", field);
            }
        }

        #[test]
        fn cleaning_a_field_is_idempotent(
            text in formatted(),
            pad in 0usize..520,
            max in prop::sample::select(vec![MAX_NAME_CHARS, MAX_ID_CHARS, MAX_PATH_CHARS]),
        ) {
            let text = format!("{}{text}", "n ".repeat(pad / 2));
            let once = cleaned(&text, max).unwrap();
            prop_assert!(once.chars().count() <= max && !has_cf(&once), "{:?}", once);
            prop_assert_eq!(cleaned(&once, max), Some(once.clone()));
        }

        #[test]
        fn a_stored_role_never_passes_the_field_bound(
            unit in prop_oneof![formatted(), "\\PC{1,8}"],
            len in prop_oneof![0usize..200, 16_000usize..17_000, 30_000usize..70_000],
        ) {
            let role = unit.repeat(len / unit.len().max(1));
            let mut ex = Extractor::new();
            run(&mut ex, &spawn_line(&role));
            prop_assert!(ex.pending[0].1.len() <= 16 * 1024, "{}", ex.pending[0].1.len());
        }

        #[test]
        fn a_split_secret_never_survives_in_old_or_new(
            split in splits(), tool in 0usize..3, in_old in any::<bool>(),
        ) {
            let text = format!("pre {split} post");
            let (old, new) = if in_old { (text.as_str(), "n") } else { ("o", text.as_str()) };
            let pair = json!({"old_string":old,"new_string":new});
            let (name, input, want_old) = match tool {
                0 => ("Edit", json!({"file_path":"/p/a.rs","old_string":old,"new_string":new}), old),
                1 => ("MultiEdit", json!({"file_path":"/p/a.rs","edits":[pair]}), old),
                _ => ("Write", json!({"file_path":"/p/a.rs","content":new}), ""),
            };
            let block = json!({"type":"tool_use","id":"t","name":name,"input":input});
            let e = edits(&run(&mut Extractor::new(), &tool_line(None, Some(T), block)));
            let shown = |t: &str| if t == text { "pre [REDACTED] post".to_string() } else { t.to_string() };
            prop_assert_eq!(e[0].old.as_str(), shown(want_old));
            prop_assert_eq!(e[0].new.as_str(), shown(new));
        }

        #[test]
        fn a_split_secret_never_survives_in_a_path_or_a_name(split in splits()) {
            // Names and paths lose CR (and tab and newline) wherever it is.
            let mut ex = Extractor::new();
            ex.name_agent(AID, &format!("dev {split}"));
            let v = tool_line(Some(AID), Some(T), edit_block(&format!("/p/{split}/a.rs"), "a", "b"));
            let e = edits(&run(&mut ex, &v));
            prop_assert_eq!(e[0].path.as_str(), "/p/[REDACTED]/a.rs");
            prop_assert_eq!(e[0].agent.as_deref(), Some("dev [REDACTED]"));
        }

        #[test]
        fn a_run_of_crs_never_joins_a_secret_invisibly(
            at in 1usize..32, crs in 1usize..5, lf in any::<bool>(), in_old in any::<bool>(),
        ) {
            let s = fake_secret();
            let (head, tail) = s.split_at(at);
            let run_of = format!("{}{}", "\r".repeat(crs), if lf { "\n" } else { "" });
            let text = format!("pre {head}{run_of}{tail} post");
            let (old, new) = if in_old { (text.as_str(), "n") } else { ("o", text.as_str()) };
            let v = tool_line(None, Some(T), edit_block("/p/a.rs", old, new));
            let e = edits(&run(&mut Extractor::new(), &v));
            let body = if in_old { e[0].old.as_str() } else { e[0].new.as_str() };
            // A run ending in LF stays a visible break; any other run vanishes.
            let shown = redact(&format!("pre {head}{}{tail} post", if lf { "\r\n" } else { "" }));
            prop_assert_eq!(body, shown);
            prop_assert!(!has_lone_cr(body), "{:?}", body);
            prop_assert!(lf || body == "pre [REDACTED] post", "{:?}", body);
        }

        #[test]
        fn ordinary_code_reaches_the_panel_unchanged(old in ordinary_code(), new in ordinary_code()) {
            let v = tool_line(None, Some(T), edit_block("/p/a.rs", &old, &new));
            let e = edits(&run(&mut Extractor::new(), &v));
            prop_assert_eq!(e[0].old.as_str(), old);
            prop_assert_eq!(e[0].new.as_str(), new);
        }

        #[test]
        fn tool_events_are_total_capped_and_plain(
            name in prop_oneof![
                prop::sample::select(KNOWN_TOOLS).prop_map(String::from),
                "mcp__[a-z.-]{1,10}__[a-z_:]{1,10}",
                "\\PC{0,80}",
            ]
        ) {
            let mut ex = Extractor::new();
            let block = json!({"type":"tool_use","id":"t","name":name,"input":{}});
            let shown = tools(&run(&mut ex, &tool_line(None, Some(T), block)));
            let known = (KNOWN_TOOLS.contains(&name.as_str()) || is_mcp_name(&name))
                && redact(&name) == name;
            // A known name is always shown as itself; anything else only as
            // the generic label.
            if known {
                prop_assert_eq!(shown.len(), 1);
                prop_assert_eq!(&shown[0].1, &name);
            }
            for (_, tool) in shown {
                prop_assert!(!tool.is_empty() && tool.chars().count() <= MAX_TOOL_CHARS);
                prop_assert!(tool.chars().all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c)));
                prop_assert!(known && tool == name || tool == OTHER_TOOL);
            }
        }

        #[test]
        fn timestamps_match_the_calendar_reference(
            y in 1970i64..2200, m in 1i64..=12, d in 1i64..=28,
            h in 0i64..24, mi in 0i64..60, sec in 0i64..60, ms in 0i64..1000,
        ) {
            let t = format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{sec:02}.{ms:03}Z");
            prop_assert_eq!(parse_ts(&t).unwrap() as i64, reference_ms(y, m, d, h, mi, sec, ms));
        }

        #[test]
        fn parse_ts_never_panics(s in "\\PC{0,30}") {
            let _ = parse_ts(&s);
        }

        #[test]
        fn arbitrary_bytes_never_panic(b in prop::collection::vec(any::<u8>(), 0..400)) {
            let mut ex = Extractor::new();
            let _ = ex.line(&b);
        }

        #[test]
        fn arbitrary_json_shapes_never_panic(
            ty in prop::sample::select(vec!["user", "assistant", "system"]),
            name in "[A-Za-z]{0,12}",
            junk in "\\PC{0,40}",
        ) {
            let mut ex = Extractor::new();
            for input in [json!({"file_path": junk, "edits": [{"old_string": junk}]}), json!(junk), json!([junk])] {
                let v = json!({"type":ty,"timestamp":T,"agentId":name,
                    "message":{"content":[{"type":"tool_use","id":junk,"name":name,"input":input},{"type":"tool_result","tool_use_id":junk}]},
                    "toolUseResult":{"agentId":junk}});
                let _ = run(&mut ex, &v);
            }
        }

        #[test]
        fn planted_secret_never_survives_in_any_field(
            pre in "[ -~]{0,30}", post in "[ -~]{0,30}", at in 0usize..5,
        ) {
            let s = fake_secret();
            let tainted = format!("{pre} {s} {post}");
            let mut ex = Extractor::new();
            ex.name_agent(AID, if at == 4 { &tainted } else { "developer" });
            let id = if at == 0 { tainted.as_str() } else { "toolu_x" };
            let path = if at == 1 { format!("/p/{tainted}.rs") } else { "/p/a.rs".to_string() };
            let old = if at == 2 { tainted.as_str() } else { "o" };
            let new = if at == 3 { tainted.as_str() } else { "n" };
            let block = json!({"type":"tool_use","id":id,"name":"Edit","input":{"file_path":path,"old_string":old,"new_string":new}});
            let out = run(&mut ex, &tool_line(Some(AID), Some(T), block));
            let json = serde_json::to_string(&out).unwrap();
            prop_assert!(!json.contains(&"X".repeat(12)), "{}", json);
        }

        #[test]
        fn a_denied_part_is_denied_at_any_length_with_any_controls(
            pad in prop_oneof![0usize..64, 16_000usize..24_000, Just(70_000usize)],
            part in prop::sample::select(vec![
                ".env", ".ssh/config", "certs/server.pem", "secrets/x.rs", ".docker/config.json",
            ]),
            first in any::<bool>(),
            cuts in prop::collection::vec(
                (any::<prop::sample::Index>(), prop_oneof![
                    prop::char::ranges(std::borrow::Cow::Borrowed(HIDDEN)),
                    prop::sample::select(vec!['\t', '\n']),
                ]),
                1..6,
            ),
        ) {
            let mut denied: Vec<char> = part.chars().collect();
            for (at, c) in cuts {
                denied.insert(at.index(denied.len() + 1), c);
            }
            let denied = String::from_iter(denied);
            let filler = "y".repeat(pad);
            // A denied directory may come first, with the length behind it.
            let path = if first && part.ends_with("x.rs") {
                format!("/p/{denied}/{filler}.rs")
            } else {
                format!("/p/{filler}/{denied}")
            };
            prop_assert!(path_denied(&path), "{:?}", denied);
            let mut ex = Extractor::new();
            let v = tool_line(None, Some(T), edit_block(&path, "OLD_BODY", "NEW_BODY"));
            let e = edits(&run(&mut ex, &v)).remove(0);
            prop_assert!(e.old.is_empty() && e.new.is_empty(), "{} {:?}", pad, denied);
            prop_assert_eq!(ex.stats().denied_edits, 1);
        }

        #[test]
        fn denied_paths_emit_no_content(
            dir in "[a-z/]{0,12}",
            name in prop::sample::select(vec![".env", ".env.local", "id_rsa", "server.pem", ".dev.vars", "secrets.toml", "a.tfstate"]),
            body in "[A-Za-z0-9]{8,30}",
        ) {
            let mut ex = Extractor::new();
            let path = format!("/{dir}/{name}");
            let v = tool_line(None, Some(T), edit_block(&path, &body, &body));
            let out = run(&mut ex, &v);
            let json = serde_json::to_string(&out).unwrap();
            prop_assert!(!json.contains(&body) || path.contains(&body), "{}", json);
            for e in edits(&out) {
                prop_assert!(e.old.is_empty() && e.new.is_empty());
            }
        }
    }
}
