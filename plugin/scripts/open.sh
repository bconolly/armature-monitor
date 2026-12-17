#!/bin/sh
# /armature-monitor:open. Prints one status line and nothing else, because the output
# reaches Claude's context. All arguments are ignored. Never downloads.
set -u
here=$(cd -- "$(dirname -- "$0")" && pwd -P) || exit 0
if bin=$("$here/bootstrap.sh" cached 2>/dev/null); then
	line=$("$bin" open </dev/null 2>/dev/null | head -n 1 | cut -c1-200)
	if [ -n "$line" ]; then
		printf '%s\n' "$line"
		exit 0
	fi
fi
printf '%s\n' "No armature-monitor is running for this project. Start a new session to start one."
exit 0
