#!/usr/bin/env bash
# Optional Claude Code hook: sends each PostToolUse or PreToolUse payload to a running
# armature-monitor on this machine. Nothing is installed for you. To use it, put
#   export ARMATURE_MONITOR_HOOK_TOKEN=<32 or more random characters>
#   export ARMATURE_MONITOR_URL=http://127.0.0.1:<port>
# in an env file your .gitignore lists (see the README), source that file in the shell that starts
# the monitor and in the one that starts Claude Code, then add this script as a command hook for
# PreToolUse and PostToolUse in your own settings. Do not type the token as a command prefix: it
# would be stored in your shell history.
#
# It reads the hook JSON on stdin, posts it to the monitor's /hook and prints nothing. It talks
# to a bare loopback origin only, never prints or logs the token, and always exits 0 so a stopped
# monitor can never block or fail a tool use.
set -u

url="${ARMATURE_MONITOR_URL:-}"
token="${ARMATURE_MONITOR_HOOK_TOKEN:-}"

# Plain characters only, so the token cannot add a line or an option to the curl config below.
[[ "$token" =~ ^[A-Za-z0-9._~-]{32,}$ ]] || exit 0
# Exactly http://127.0.0.1:<port> or http://localhost:<port>: no path, no userinfo, no other host.
[[ "$url" =~ ^http://(127\.0\.0\.1|localhost):[0-9]{1,5}$ ]] || exit 0

# The monitor refuses more than 256 KiB, so read no more than that.
body="$(head -c 262144)"

# -q skips ~/.curlrc and --noproxy '*' ignores proxy variables, so neither can reroute this
# token-bearing request. The token goes in through a config file descriptor, not an argument, so `ps` never shows it.
printf '%s' "$body" | curl -q --noproxy '*' --silent --output /dev/null --max-time 2 \
  --config <(printf 'header = "x-monitor-hook-token: %s"\n' "$token") \
  --header 'content-type: application/json' \
  --data-binary @- "$url/hook" >/dev/null 2>&1

exit 0
