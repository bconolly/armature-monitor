#!/usr/bin/env bash
# Cross-checks plugin/release.lock against the published GitHub release.
#
#   check-release-pin.sh [--require-real] [--lock <path>] [--repo <owner/armature-monitor>]
#
# Parses the lock as strictly as plugin/scripts/bootstrap.sh does, then downloads the pinned asset
# and its .sha256 file (read-only GETs, no secret) and requires all three to agree:
#   SHA-256 of the downloaded asset == sha256 in the lock
#   hash inside the .sha256 file    == sha256 in the lock
#   the .sha256 file names the asset (one line: "<hash>  armature-monitor-aarch64-apple-darwin")
#
# --repo pins the url to that exact repository (CI passes github.repository), so a fork cannot
# point the pin at its own consistent release. Without it any single-segment owner is accepted.
# A lock with a real pin is never skipped: it is always downloaded and compared.
# The placeholder (version 0.0.0 and an all-zero hash, nothing published yet) passes with a notice,
# because bootstrap.sh refuses it before running anything. --require-real makes it fail instead;
# use it once a release is pinned, so a later edit back to the placeholder cannot pass unseen.
# A half placeholder (0.0.0 with a real hash, or the reverse) is malformed and fails.
#
# Output: one line on stdout for a pass, one line on stderr for a failure. Exit 0 pass, 1 fail, 2 usage.
#
# Test-only override (used by the fixture-server tests; CI never sets it, and supply_chain.rs checks
# that the workflow does not mention it): ARMATURE_MONITOR_TEST_MODE=1 with
# ARMATURE_MONITOR_TEST_RELEASE_BASE=http://127.0.0.1:<port> fetches "$BASE/<asset>" over plain http
# from loopback only. It changes where the bytes come from, never what is compared with the lock.
# ARMATURE_MONITOR_TEST_MAX_BYTES / _MAX_TIME (digits) can only lower the caps.
set -euo pipefail
umask 077

fail() {
	printf 'release-pin: %s\n' "$1" >&2
	exit 1
}

require_real=0
lockfile=""
repo=""
while [ $# -gt 0 ]; do
	case "$1" in
	--require-real) require_real=1 ;;
	--lock)
		[ $# -ge 2 ] || { echo 'usage: check-release-pin.sh [--require-real] [--lock <path>] [--repo <owner/armature-monitor>]' >&2; exit 2; }
		lockfile=$2
		shift
		;;
	--repo)
		[ $# -ge 2 ] || { echo 'usage: check-release-pin.sh [--require-real] [--lock <path>] [--repo <owner/armature-monitor>]' >&2; exit 2; }
		[ -z "$repo" ] || { echo '--repo given twice' >&2; exit 2; }
		repo=$2
		[ -n "$repo" ] || { echo '--repo is empty' >&2; exit 2; }
		shift
		;;
	*) echo 'usage: check-release-pin.sh [--require-real] [--lock <path>] [--repo <owner/armature-monitor>]' >&2; exit 2 ;;
	esac
	shift
done
if [ -z "$lockfile" ]; then
	# Next to this script, never relative to the caller's working directory.
	here=$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P) || fail "cannot find the script directory"
	lockfile="$here/../plugin/release.lock"
fi
[ -f "$lockfile" ] || fail "release.lock is missing"

version=""
want=""
url=""
seen=""
while IFS= read -r line || [ -n "$line" ]; do
	case "$line" in
	'' | '#'*) ;;
	version=*) case "$seen" in *v*) fail "release.lock repeats a key" ;; esac; seen="${seen}v"; version=${line#version=} ;;
	sha256=*) case "$seen" in *s*) fail "release.lock repeats a key" ;; esac; seen="${seen}s"; want=${line#sha256=} ;;
	url=*) case "$seen" in *u*) fail "release.lock repeats a key" ;; esac; seen="${seen}u"; url=${line#url=} ;;
	*) fail "release.lock has an unexpected line" ;;
	esac
done <"$lockfile"
[ "${#seen}" -eq 3 ] || fail "release.lock needs version, sha256 and url"

is_digits() { case "$1" in '' | *[!0-9]*) return 1 ;; *) return 0 ;; esac }
is_semver() {
	case "$1" in
	*[!0-9.]* | .* | *. | *..*) return 1 ;;
	*.*.*) ;;
	*) return 1 ;;
	esac
	local rest=${1#*.}
	rest=${rest#*.}
	case "$rest" in *.*) return 1 ;; esac
	return 0
}
is_semver "$version" || fail "release.lock has a bad version"
case "$want" in *[!0-9a-f]*) fail "release.lock has a bad sha256" ;; esac
[ "${#want}" -eq 64 ] || fail "release.lock has a bad sha256"
asset=armature-monitor-aarch64-apple-darwin
case "$url" in
*[!A-Za-z0-9._/:-]*) fail "release.lock has a bad url" ;;
https://github.com/*) ;;
*) fail "release.lock url is not the pinned GitHub release" ;;
esac
# Exact shape, one owner segment: a glob "*" would also match "/" and extra path segments.
valid_owner() {
	case "$1" in '' | . | .. | *[!A-Za-z0-9._-]*) return 1 ;; *) return 0 ;; esac
}
rest=${url#https://github.com/}
url_owner=${rest%%/*}
valid_owner "$url_owner" || fail "release.lock url is not the pinned GitHub release"
[ "$rest" = "$url_owner/armature-monitor/releases/download/v$version/$asset" ] || fail "release.lock url is not the pinned GitHub release"
if [ -n "$repo" ]; then
	repo_owner=${repo%/armature-monitor}
	{ [ "$repo_owner/armature-monitor" = "$repo" ] && valid_owner "$repo_owner"; } || fail "--repo must be <owner>/armature-monitor"
	[ "$url_owner" = "$repo_owner" ] || fail "release.lock url is not the pinned GitHub release"
fi

zeros=0000000000000000000000000000000000000000000000000000000000000000
if [ "$version" = 0.0.0 ] || [ "$want" = "$zeros" ]; then
	{ [ "$version" = 0.0.0 ] && [ "$want" = "$zeros" ]; } || fail "release.lock is half a placeholder"
	[ "$require_real" = 0 ] || fail "release.lock holds a placeholder pin and a real one is required"
	echo "release-pin: PLACEHOLDER pin (0.0.0), nothing to check; the first release must replace it"
	exit 0
fi

max_bytes=67108864
max_time=90
secure=1
if [ "${ARMATURE_MONITOR_TEST_MODE:-}" = 1 ] && [ -n "${ARMATURE_MONITOR_TEST_RELEASE_BASE:-}" ]; then
	base=$ARMATURE_MONITOR_TEST_RELEASE_BASE
	port=${base#http://127.0.0.1:}
	{ [ "$port" != "$base" ] && is_digits "$port" && [ "${#port}" -le 5 ]; } || fail "test release base must be http://127.0.0.1:<port>"
	url="$base/$asset"
	secure=0
	if is_digits "${ARMATURE_MONITOR_TEST_MAX_BYTES:-}" && [ "$ARMATURE_MONITOR_TEST_MAX_BYTES" -lt "$max_bytes" ]; then max_bytes=$ARMATURE_MONITOR_TEST_MAX_BYTES; fi
	if is_digits "${ARMATURE_MONITOR_TEST_MAX_TIME:-}" && [ "$ARMATURE_MONITOR_TEST_MAX_TIME" -lt "$max_time" ]; then max_time=$ARMATURE_MONITOR_TEST_MAX_TIME; fi
fi

tmpd=$(mktemp -d "${TMPDIR:-/tmp}/release-pin.XXXXXX") || fail "cannot create a temporary directory"
trap 'rm -rf -- "$tmpd"' EXIT
trap 'exit 1' HUP INT TERM

get() { # get <url> <out> <max bytes>
	if [ "$secure" = 1 ]; then
		curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 --fail --silent --show-error --location \
			--max-filesize "$3" --max-time "$max_time" --output "$2" -- "$1" </dev/null
	else
		curl -q --proto '=http' --fail --silent --show-error \
			--max-filesize "$3" --max-time "$max_time" --output "$2" -- "$1" </dev/null
	fi
}
hash_of() {
	local h
	if command -v sha256sum >/dev/null 2>&1; then h=$(sha256sum -- "$1"); else h=$(shasum -a 256 -- "$1"); fi
	printf '%s' "${h%% *}"
}

get "$url" "$tmpd/asset" "$max_bytes" 2>/dev/null || fail "cannot download the pinned asset"
get "$url.sha256" "$tmpd/asset.sha256" 1024 2>/dev/null || fail "cannot download the .sha256 file"

got=$(hash_of "$tmpd/asset")
[ "$got" = "$want" ] || fail "asset SHA-256 does not match release.lock"

sumfile=$(cat -- "$tmpd/asset.sha256")
case "$sumfile" in *$'\n'*) fail "the .sha256 file is not one line" ;; esac
[ "$sumfile" = "$want  $asset" ] || fail "the .sha256 file does not match release.lock or does not name $asset"

echo "release-pin: OK, release v$version asset and .sha256 match release.lock"
