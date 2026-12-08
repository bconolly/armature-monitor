#!/usr/bin/env bash
# S1 evidence: builds the client and the server, runs the server against a temp
# project fed by scripts/replay.sh, prints the launch URL, and, when a headless
# Chrome is found, dumps the page DOM to docs/proof/s1-dom.txt after checking it.
#
#   scripts/verify-s1.sh            headless capture when Chrome is available
#   scripts/verify-s1.sh --serve    manual: print the URL, open it in a browser,
#                                   press Enter to start the replay, Ctrl-C to stop
#
# Environment: CHROME (path to a Chrome or Chromium binary), SKIP_BUILD=1 to
# reuse web/dist, PAUSE (seconds between replayed lines, default 2).
# The launch code works once, so a headless run spends it: use --serve to look yourself.
set -euo pipefail
cd "$(dirname "$0")/.."

mode="${1:-capture}"
pause="${PAUSE:-2}"
window=3 # seconds an agent stays awake after its last line
proof="docs/proof/s1-dom.txt"
secret="sk""_live_""XXXXXXXXXXXXXXXXXXXXXXXX"

if [ -z "${SKIP_BUILD:-}" ]; then bash scripts/build.sh >/dev/null; fi
cargo build --locked --release -p monitor-server

work="$(mktemp -d)"
pids=()
cleanup() {
  for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT INT TERM

forget_pid() { # drop a reaped PID so cleanup never signals a recycled one
  local keep=() p
  for p in ${pids[@]+"${pids[@]}"}; do [ "$p" = "$1" ] || keep+=("$p"); done
  pids=(${keep[@]+"${keep[@]}"})
}

# Runs a command with a time limit in seconds (macOS has no timeout(1)); a hung
# command is killed and the call returns non-zero.
with_timeout() {
  local limit="$1"
  shift
  "$@" &
  local cmd=$! waited=0
  while kill -0 "$cmd" 2>/dev/null; do
    if [ "$waited" -ge "$((limit * 10))" ]; then
      kill "$cmd" 2>/dev/null || true
      wait "$cmd" 2>/dev/null || true
      echo "timed out after ${limit} s: $1" >&2
      return 124
    fi
    sleep 0.1
    waited=$((waited + 1))
  done
  wait "$cmd"
}

# Tags become spaces, then the common HTML entities are decoded (ampersand last).
dom_text() {
  sed -e 's/<[^>]*>/ /g' -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&quot;/"/g' \
    -e "s/&#39;/'/g" -e 's/&amp;/\&/g' "$1" | tr -s ' \n' | grep -v '^ *$' || true
}
mkdir -p "$work/app" "$work/home"

start_server() {
  ./target/release/armature-monitor --project "$work/app" --claude-home "$work/home" \
    --active-window "$window" >"$work/out" 2>"$work/err" &
  server_pid=$!
  pids+=("$server_pid")
  for _ in $(seq 1 50); do
    url="$(grep -o 'http://[^ ]*' "$work/out" 2>/dev/null | head -1 || true)"
    [ -n "$url" ] && return 0
    sleep 0.1
  done
  echo "server did not print a launch URL; stderr:" >&2
  cat "$work/err" >&2
  return 1
}

if [ "$mode" = "--serve" ]; then
  # The session directory must exist before the server looks for it.
  SETUP_ONLY=1 bash scripts/replay.sh "$work/home" "$work/app"
  start_server
  echo "Open this once in a browser: $url"
  read -r -p "Press Enter to start the replay (about $((pause * 3)) s), Ctrl-C to stop. "
  bash scripts/replay.sh "$work/home" "$work/app" "$pause"
  echo "Replay finished; the agents fall asleep after ${window} s. Ctrl-C to stop."
  while true; do sleep 60; done
fi

chrome="${CHROME:-}"
if [ -z "$chrome" ]; then
  for c in "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/Applications/Chromium.app/Contents/MacOS/Chromium" \
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge" \
    google-chrome chromium chromium-browser; do
    if command -v "$c" >/dev/null 2>&1; then chrome="$c"; break; fi
  done
fi

SETUP_ONLY=1 bash scripts/replay.sh "$work/home" "$work/app"
start_server
echo "Launch URL: $url"
# Fed while the server runs, so the lines reach it as live activity.
bash scripts/replay.sh "$work/home" "$work/app" "$pause" 2>/dev/null &
replay_pid=$!
pids+=("$replay_pid")
if [ -z "$chrome" ]; then
  echo "No headless Chrome found (set CHROME=...). Manual step: scripts/verify-s1.sh --serve," >&2
  echo "open the URL, press Enter, and save a screenshot to docs/proof/s1-walking-skeleton.png." >&2
  wait "$replay_pid"
  forget_pid "$replay_pid"
  exit 0
fi

# Wait out the replay, then the window, so the page shows the end state: edits in, agents asleep.
wait "$replay_pid"
forget_pid "$replay_pid"
sleep "$((window + 2))"
mkdir -p "$(dirname "$proof")"
# Headless Chrome sometimes dumps before the socket has delivered the snapshot
# ("Connecting..."), so try up to five times. Each try needs a fresh launch
# code, hence a fresh server on the same finished session.
for attempt in 1 2 3 4 5; do
  with_timeout 60 "$chrome" --headless=new --disable-gpu --no-first-run \
    --user-data-dir="$work/chrome$attempt" --virtual-time-budget=8000 \
    --dump-dom "$url" >"$work/dom.html" 2>/dev/null || true
  text="$(dom_text "$work/dom.html")"
  # Both agents must show asleep, or the page had not caught up with the finished session.
  if printf '%s' "$text" | grep -qF "developer asleep" &&
    printf '%s' "$text" | grep -qF "code-reviewer asleep"; then break; fi
  echo "attempt $attempt: page had not connected, retrying" >&2
  kill "$server_pid" 2>/dev/null || true
  wait "$server_pid" 2>/dev/null || true
  forget_pid "$server_pid"
  start_server
done

fail=0
check() { # description, grep -F needle, expected presence
  if printf '%s' "$text" | grep -qF -- "$2"; then found=yes; else found=no; fi
  if [ "$found" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1"; fail=1; fi
}
{
  echo "# S1 DOM text, headless Chrome, replayed fake session ($(date -u +%Y-%m-%dT%H:%M:%SZ))"
  echo "# The launch URL and token are not recorded."
  printf '%s\n' "$text"
} >"$proof"
{
  check "roster lists the developer" "developer" yes
  check "roster lists the code-reviewer" "code-reviewer" yes
  check "the developer is asleep after the window" "developer asleep" yes
  check "the code-reviewer is asleep after the window" "code-reviewer asleep" yes
  check "the edit shows its file" "src/parser.rs" yes
  check "the secret is shown as [REDACTED]" "[REDACTED]" yes
  check "the planted secret is absent" "$secret" no
} | tee -a "$proof"
echo "wrote $proof"
exit "$fail"
