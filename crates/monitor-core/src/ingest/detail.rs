//! The only text from a tool input that may go to the browser. Pure, no IO.

use super::extract::{cleaned, scannable};
use crate::redact::{path_denied, redact_body};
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

    /// The detail for one tool use: the Read path, the Grep or Glob pattern, or
    /// the first line of the Bash command. No other tool or field gives any.
    pub fn of_tool(tool: &str, input: &Value) -> Option<Self> {
        let field = |key: &str| input[key].as_str();
        match tool {
            "Read" => Self::of_path(field("file_path")?),
            "Grep" | "Glob" => Self::new(field("pattern")?),
            // The whole command is redacted before it is split, so a key on one
            // line still hides its value on the next.
            "Bash" => {
                let command = field("command").filter(|c| scannable(c))?;
                Self::new(redact_body(command).lines().next()?)
            }
            _ => None,
        }
    }

    /// The deny list judges the whole path, never the capped one.
    fn of_path(path: &str) -> Option<Self> {
        let redacted = cleaned(path, usize::MAX);
        if path_denied(path) || redacted.as_deref().is_some_and(path_denied) {
            Self::new(PROTECTED_FILE)
        } else {
            Self::new(path)
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::fake_secret;
    use crate::redact::visible::tests::{has_cf, leaks, noisy};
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
        fn a_denied_path_never_shows(
            dir in "[a-z/]{0,120}",
            name in prop::sample::select(vec![".env", "id_rsa", "a.pem", "secrets.toml", ".dev.vars"]),
        ) {
            let got = shown("Read", json!({"file_path":format!("/{dir}/{name}")}));
            prop_assert_eq!(got.as_deref(), Some(PROTECTED_FILE));
        }
    }
}
