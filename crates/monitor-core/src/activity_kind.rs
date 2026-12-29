//! What an awake agent is doing, derived from its transcript or hook signals. Pure, no IO.

use serde::{Deserialize, Serialize};

/// Shortest time a kind stays shown, so a tool that returns at once is still seen.
pub const HOLD_MS: u64 = 1_500;
/// An error stays shown longer than other kinds.
pub const ERROR_HOLD_MS: u64 = 4_000;

/// Declared lowest priority first, so the strongest of several signals is the maximum.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ActivityKind {
    #[default]
    Idle,
    Thinking,
    /// The main agent ended its turn. Ranked over thinking because the block that
    /// ends a turn can be a thinking block.
    Waiting,
    Reading,
    Searching,
    Running,
    Editing,
    Delegating,
    Error,
}

impl ActivityKind {
    pub fn hold_ms(self) -> u64 {
        if self == Self::Error {
            ERROR_HOLD_MS
        } else {
            HOLD_MS
        }
    }

    /// Only these may carry tool input to the browser.
    pub fn carries_detail(self) -> bool {
        matches!(self, Self::Reading | Self::Searching | Self::Running)
    }
}

/// One fact a transcript line or hook body shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal<'a> {
    Thinking,
    ToolUse(&'a str),
    ToolFailed,
    TurnEnded,
}

/// The one kind a line shows. A line with no signal is work between tools.
/// Only the main agent can be waiting for the owner.
pub fn line_kind(main: bool, signals: &[Signal<'_>]) -> ActivityKind {
    signals
        .iter()
        .map(|s| match *s {
            Signal::Thinking => ActivityKind::Thinking,
            Signal::ToolUse(tool) => tool_kind(tool),
            Signal::ToolFailed => ActivityKind::Error,
            Signal::TurnEnded if main => ActivityKind::Waiting,
            Signal::TurnEnded => ActivityKind::Idle,
        })
        .max()
        .unwrap_or_default()
}

fn tool_kind(tool: &str) -> ActivityKind {
    match tool {
        "Read" => ActivityKind::Reading,
        "Grep" | "Glob" => ActivityKind::Searching,
        "Bash" => ActivityKind::Running,
        "Edit" | "Write" | "MultiEdit" => ActivityKind::Editing,
        "Agent" => ActivityKind::Delegating,
        _ => ActivityKind::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ActivityKind::*;

    // One test per signal row of the mockup; the asleep row belongs to the lifecycle.

    #[test]
    fn row_working_between_tools_is_idle() {
        assert_eq!(line_kind(true, &[]), Idle);
        assert_eq!(line_kind(false, &[Signal::ToolUse("mcp__a__b")]), Idle);
    }

    #[test]
    fn row_thinking() {
        assert_eq!(line_kind(false, &[Signal::Thinking]), Thinking);
    }

    #[test]
    fn row_reading_or_searching() {
        let cases = [("Read", Reading), ("Grep", Searching), ("Glob", Searching)];
        for (tool, want) in cases {
            assert_eq!(line_kind(true, &[Signal::ToolUse(tool)]), want, "{tool}");
        }
    }

    #[test]
    fn row_running_a_command() {
        assert_eq!(line_kind(true, &[Signal::ToolUse("Bash")]), Running);
    }

    #[test]
    fn row_editing() {
        for tool in ["Edit", "Write", "MultiEdit"] {
            assert_eq!(line_kind(true, &[Signal::ToolUse(tool)]), Editing, "{tool}");
        }
    }

    #[test]
    fn row_delegating() {
        assert_eq!(line_kind(true, &[Signal::ToolUse("Agent")]), Delegating);
    }

    #[test]
    fn row_tool_failed() {
        assert_eq!(line_kind(false, &[Signal::ToolFailed]), Error);
    }

    #[test]
    fn row_waiting_is_only_the_main_agent() {
        assert_eq!(line_kind(true, &[Signal::TurnEnded]), Waiting);
        assert_eq!(line_kind(false, &[Signal::TurnEnded]), Idle);
        assert_eq!(
            line_kind(true, &[Signal::Thinking, Signal::TurnEnded]),
            Waiting
        );
    }

    #[test]
    fn priority_runs_error_delegating_editing_running_searching_reading_thinking() {
        let strongest_first = [
            Signal::ToolFailed,
            Signal::ToolUse("Agent"),
            Signal::ToolUse("Edit"),
            Signal::ToolUse("Bash"),
            Signal::ToolUse("Grep"),
            Signal::ToolUse("Read"),
            Signal::Thinking,
        ];
        let kinds = [
            Error, Delegating, Editing, Running, Searching, Reading, Thinking,
        ];
        for (i, want) in kinds.into_iter().enumerate() {
            let mut weaker = strongest_first[i..].to_vec();
            weaker.reverse();
            assert_eq!(line_kind(true, &weaker), want);
        }
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        fn arb_signal() -> impl Strategy<Value = Signal<'static>> {
            prop_oneof![
                Just(Signal::Thinking),
                Just(Signal::ToolFailed),
                Just(Signal::TurnEnded),
                prop::sample::select(vec![
                    "Read", "Grep", "Glob", "Bash", "Edit", "Write", "Agent", "other"
                ])
                .prop_map(Signal::ToolUse),
            ]
        }

        proptest! {
            #[test]
            fn priority_does_not_depend_on_the_order_of_signals(
                signals in prop::collection::vec(arb_signal(), 0..8), main in any::<bool>(),
            ) {
                let alone = signals
                    .iter()
                    .map(|s| line_kind(main, std::slice::from_ref(s)))
                    .max()
                    .unwrap_or_default();
                let mut reversed = signals.clone();
                reversed.reverse();
                prop_assert_eq!(line_kind(main, &signals), alone);
                prop_assert_eq!(line_kind(main, &reversed), alone);
            }
        }
    }
}
