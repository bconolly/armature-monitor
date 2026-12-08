#!/usr/bin/env bash
# Writes a fake Claude session for PROJECT into CLAUDE_HOME, one transcript line
# at a time, so a live monitor can be watched. All content is synthetic; the
# fake secret is assembled here so no secret-shaped literal sits in the repo.
#
#   scripts/replay.sh CLAUDE_HOME PROJECT [PAUSE_SECONDS]
#
# Then run:  armature-monitor --project PROJECT --claude-home CLAUDE_HOME --open
# The developer wakes, edits src/parser.rs (the secret shows as [REDACTED]),
# the code-reviewer wakes, then both go quiet and fall asleep after the window.
set -euo pipefail

home="${1:?usage: replay.sh CLAUDE_HOME PROJECT [PAUSE_SECONDS]}"
project="${2:?usage: replay.sh CLAUDE_HOME PROJECT [PAUSE_SECONDS]}"
pause="${3:-2}"

# The replay empties transcript files under CLAUDE_HOME, so never aim it at a real one.
mkdir -p "$home"
home="$(cd "$home" && pwd -P)"
# Resolve every candidate with pwd -P, so a symlinked ~/.claude is compared by its target.
resolve() { (cd "$1" 2>/dev/null && pwd -P) || true; }
user_home="$(resolve "${HOME:-/nonexistent}")"
for real in "$user_home" "$(resolve "${CLAUDE_CONFIG_DIR:-/nonexistent}")" "$(resolve "${user_home:-/nonexistent}/.claude")"; do
  if [ -n "$real" ] && [ "$home" = "$real" ]; then
    echo "replay: refusing $home: that is your real Claude home. Use a scratch directory." >&2
    exit 2
  fi
done

project="$(cd "$project" && pwd -P)"
slug="$(printf '%s' "$project" | sed 's/[^A-Za-z0-9]/-/g')"
dir="$home/projects/$slug"
subs="$dir/s1/subagents"
dev_id="a0000000000000001"
rev_id="a0000000000000002"
mkdir -p "$subs"
main="$dir/s1.jsonl"
dev="$subs/agent-$dev_id.jsonl"
rev="$subs/agent-$rev_id.jsonl"
: >"$main"
: >"$dev"
: >"$rev"
printf '{"agentType":"developer"}\n' >"$subs/agent-$dev_id.meta.json"
printf '{"agentType":"code-reviewer"}\n' >"$subs/agent-$rev_id.meta.json"

# SETUP_ONLY=1 creates the empty session files and stops, so a monitor can find them first.
[ -n "${SETUP_ONLY:-}" ] && exit 0

secret="sk""_live_""XXXXXXXXXXXXXXXXXXXXXXXX"
now() { date -u +%Y-%m-%dT%H:%M:%S.000Z; }

text_line() { # file agent_id text
  printf '{"type":"assistant","timestamp":"%s","agentId":"%s","message":{"role":"assistant","content":[{"type":"text","text":"%s"}]}}\n' \
    "$(now)" "$2" "$3" >>"$1"
}

edit_line() { # file agent_id tool_id
  printf '{"type":"assistant","timestamp":"%s","agentId":"%s","message":{"role":"assistant","content":[{"type":"tool_use","id":"%s","name":"Edit","input":{"file_path":"/work/src/parser.rs","old_string":"fn parse() {}","new_string":"const KEY: &str = \\"%s\\";\\nfn parse() { todo!() }"}}]}}\n' \
  "$(now)" "$2" "$3" "$secret" >>"$1"
}

echo "replay: developer starts" >&2
text_line "$dev" "$dev_id" "starting"
sleep "$pause"
echo "replay: developer edits src/parser.rs" >&2
edit_line "$dev" "$dev_id" toolu_replay_edit
sleep "$pause"
echo "replay: reviewer starts" >&2
text_line "$rev" "$rev_id" "reviewing"
sleep "$pause"
echo "replay: done, both agents now go quiet" >&2
