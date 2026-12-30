#!/bin/sh
# /armature-monitor:open. Prints one status line and nothing else, because the output
# reaches Claude's context. All arguments are ignored. Never downloads.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P) || exit 0
if bin=$("$here/bootstrap.sh" cached 2>/dev/null); then
	line=$("$bin" open </dev/null 2>/dev/null | head -n 1 | cut -c1-200)
	if [ -n "$line" ]; then
		printf '%s\n' "$line"
		exit 0
	fi
fi
# No verified binary. If the last download was refused, say why (a fixed one-line reason that
# bootstrap.sh recorded; never a code or URL). Control characters are stripped.
rl="${HOME:-/nonexistent}/Library/Caches/armature-monitor/last-refusal"
if [ -f "$rl" ] && [ ! -L "$rl" ] && [ -O "$rl" ]; then
	line=$(head -n 1 "$rl" 2>/dev/null | LC_ALL=C tr -d '\000-\037\177' | cut -c1-200)
	case "$line" in
	"armature-monitor: "?*)
		printf '%s\n' "$line"
		exit 0
		;;
	esac
fi
printf '%s\n' "No armature-monitor is running for this project. Start a new session to start one."
exit 0
