#!/bin/sh
# SessionStart hook. Stdout and stderr stay empty (stdout would reach Claude's context) and the exit code is 0.
# Hook JSON arrives on stdin and is passed to `armature-monitor hook session-start`.
exec >/dev/null 2>&1
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P) || exit 0
input=$(cat)

if bin=$("$here/bootstrap.sh" cached); then
	printf '%s' "$input" | "$bin" hook session-start
	exit 0
fi

# First use: download in the background so the session starts at once. A second session
# starting meanwhile waits on bootstrap.sh's mkdir lock instead of downloading again, then
# runs its own hook. set -m gives the job its own process group, so it outlives this hook.
set -m
(
	bin=$("$here/bootstrap.sh" fetch) || exit 0
	printf '%s' "$input" | "$bin" hook session-start
) </dev/null >/dev/null 2>&1 &
exit 0
