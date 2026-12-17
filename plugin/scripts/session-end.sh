#!/bin/sh
# SessionEnd hook. One fast call, never downloads, stdout and stderr empty, exit 0.
exec >/dev/null 2>&1
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P) || exit 0
input=$(cat)
bin=$("$here/bootstrap.sh" cached) || exit 0
printf '%s' "$input" | "$bin" hook session-end
exit 0
