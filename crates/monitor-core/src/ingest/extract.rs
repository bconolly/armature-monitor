//! Turns one transcript line into events. Pure, no IO.
//!
//! Contract: every string that leaves here is cleaned on its raw text (control
//! characters dropped, then redacted, then capped) before any JSON
//! serialisation, so escaping can never hide a secret from the redactor.
//! Only `user` and `assistant` lines are read. Edit events come from the
//! assistant `tool_use` input alone, never from `toolUseResult`.

use crate::redact::{path_denied, redact};
use crate::{Edit, Event};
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
const MAX_ID_CHARS: usize = 128;
const MAX_PATH_CHARS: usize = 512;
/// Characters looked at before redaction; the redactor bounds the rest.
const PRE_CAP_CHARS: usize = 1024;
/// An agent id is `a` plus 16 hex characters today; allow a little drift.
const MAX_AGENT_ID_LEN: usize = 64;
const MAX_NAMES: usize = 256;
const MAX_PENDING_SPAWNS: usize = 64;
const MAX_BLOCKS: usize = 16;
const MAX_MULTI_EDITS: usize = 32;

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

/// Control characters dropped first (so removing them cannot join a secret),
/// then redacted, then cut to `max` characters.
fn cleaned(s: &str, max: usize) -> String {
    let pre: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(PRE_CAP_CHARS)
        .collect();
    redact(&pre).chars().take(max).collect()
}

fn name_of(s: &str) -> String {
    let n = cleaned(s, MAX_NAME_CHARS);
    if n.trim().is_empty() {
        UNNAMED_AGENT.to_string()
    } else {
        n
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
        let mut out = vec![Event::Activity {
            agent: agent.clone(),
            ts_ms,
        }];
        if ty == Some("assistant") {
            for b in blocks.iter().filter(|b| b["type"] == "tool_use") {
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
                if id.len() <= MAX_ID_CHARS {
                    if self.pending.len() >= MAX_PENDING_SPAWNS {
                        self.pending.remove(0);
                    }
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
        let input = &b["input"];
        let Some(path) = input["file_path"].as_str() else {
            return;
        };
        let id = b["id"].as_str().filter(|s| !s.is_empty());
        let id = id.map_or_else(
            || format!("l{}", self.stats.lines),
            |s| cleaned(s, MAX_ID_CHARS),
        );
        let pairs: Vec<(String, &str, &str)> = match b["name"].as_str() {
            Some("Edit") => vec![(id, str_of(input, "old_string"), str_of(input, "new_string"))],
            Some("Write") => vec![(id, "", str_of(input, "content"))],
            Some("MultiEdit") => match input["edits"].as_array() {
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
                None => return,
            },
            _ => return,
        };
        let shown = cleaned(path, MAX_PATH_CHARS);
        let denied = path_denied(path) || path_denied(&shown);
        for (id, old, new) in pairs {
            if denied {
                self.stats.denied_edits += 1;
            }
            let body = |t: &str| if denied { String::new() } else { redact(t) };
            out.push(Event::Edit(Edit {
                id,
                path: shown.clone(),
                agent: Some(agent.to_string()),
                old: body(old),
                new: body(new),
                ts_ms,
            }));
        }
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "2026-01-01T10:00:00.000Z";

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
}
