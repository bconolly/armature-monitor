#!/bin/sh
# Resolves the pinned armature-monitor binary. Run by the other plugin scripts, or by hand.
#
#   bootstrap.sh cached   print the path of the cached binary if its SHA-256 equals the pin; never downloads
#   bootstrap.sh fetch    as "cached", but downloads, verifies and installs the binary first when needed
#
# stdout: the binary path only, on success. stderr: one line on refusal. Exit 0 on success, 1 otherwise.
# Hooks call this with stdout captured and stderr discarded, so they print nothing themselves.
#
# The pin (version, sha256, url) is read from release.lock next to this script's directory,
# never from the project or the working directory. The hash is never fetched from the server
# that serves the binary. Nothing downloaded is run before its hash matches the pin.
#
# Test-only override (used by the fixture-server tests, and by nothing else):
#   ARMATURE_MONITOR_TEST_MODE=1 together with
#   ARMATURE_MONITOR_TEST_RELEASE_BASE=http://127.0.0.1:<port>
#     downloads "$BASE/<asset name>" over plain http instead of the pinned https url.
#   ARMATURE_MONITOR_TEST_MAX_BYTES, ARMATURE_MONITOR_TEST_MAX_TIME (digits only, only ever lower the caps).
# Only a loopback address is accepted, so no remote host can be reached without TLS.
# The override does not weaken the pin: the downloaded bytes must still hash to release.lock's sha256,
# so it can only change where bytes come from, not which bytes are accepted. A process that can set
# these variables already runs as the user and can run anything the user can.
set -u
umask 077
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
mode=""

MAX_BYTES=67108864
MAX_TIME=90
LOCK_WAIT=100

# Set once the cache directory has passed its checks; only then is a refusal recorded.
cache_ok=0
refuse() {
	printf 'armature-monitor: %s\n' "$1" >&2
	# A background first-start download has no terminal, so the line is also kept for open.sh.
	# mv replaces a symlink at the name instead of following it.
	if [ "$cache_ok" = 1 ] && [ "$mode" = fetch ]; then
		rl="$cache/.last-refusal.$$"
		printf 'armature-monitor: %s\n' "$1" >"$rl" 2>/dev/null && mv -f "$rl" "$cache/last-refusal" 2>/dev/null
		rm -f "$rl" 2>/dev/null
	fi
	exit 1
}

mode=${1:-}
case "$mode" in
cached | fetch) ;;
*) refuse "usage: bootstrap.sh cached|fetch" ;;
esac

[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || refuse "only macOS on Apple Silicon is supported"

here=$(CDPATH= cd -- "$(dirname -- "$0")" 2>/dev/null && pwd -P) || refuse "cannot find the plugin directory"
lockfile="$here/../release.lock"
[ -f "$lockfile" ] || refuse "release.lock is missing"

version=""
want=""
url=""
seen=""
while IFS= read -r line || [ -n "$line" ]; do
	case "$line" in
	'' | '#'*) ;;
	version=*) case "$seen" in *v*) refuse "release.lock repeats a key" ;; esac; seen="${seen}v"; version=${line#version=} ;;
	sha256=*) case "$seen" in *s*) refuse "release.lock repeats a key" ;; esac; seen="${seen}s"; want=${line#sha256=} ;;
	url=*) case "$seen" in *u*) refuse "release.lock repeats a key" ;; esac; seen="${seen}u"; url=${line#url=} ;;
	*) refuse "release.lock has an unexpected line" ;;
	esac
done <"$lockfile"
[ "${#seen}" -eq 3 ] || refuse "release.lock needs version, sha256 and url"

is_digits() { case "$1" in '' | *[!0-9]*) return 1 ;; *) return 0 ;; esac }
is_semver() {
	case "$1" in
	*[!0-9.]* | .* | *. | *..*) return 1 ;;
	*.*.*) ;;
	*) return 1 ;;
	esac
	# exactly two dots
	rest=${1#*.}
	rest=${rest#*.}
	case "$rest" in *.*) return 1 ;; esac
	return 0
}
is_semver "$version" || refuse "release.lock has a bad version"
case "$want" in
*[!0-9a-f]*) refuse "release.lock has a bad sha256" ;;
esac
[ "${#want}" -eq 64 ] || refuse "release.lock has a bad sha256"
case "$want" in
0000000000000000000000000000000000000000000000000000000000000000) refuse "release.lock holds a placeholder pin; no release is pinned yet" ;;
esac
asset=armature-monitor-aarch64-apple-darwin
case "$url" in
*[!A-Za-z0-9._/:-]*) refuse "release.lock has a bad url" ;;
https://github.com/*/armature-monitor/releases/download/v"$version"/"$asset") ;;
*) refuse "release.lock url is not the pinned GitHub release" ;;
esac

secure=1
if [ "${ARMATURE_MONITOR_TEST_MODE:-}" = 1 ] && [ -n "${ARMATURE_MONITOR_TEST_RELEASE_BASE:-}" ]; then
	base=$ARMATURE_MONITOR_TEST_RELEASE_BASE
	port=${base#http://127.0.0.1:}
	[ "$port" != "$base" ] && is_digits "$port" && [ "${#port}" -le 5 ] || refuse "test release base must be http://127.0.0.1:<port>"
	url="$base/$asset"
	secure=0
	if is_digits "${ARMATURE_MONITOR_TEST_MAX_BYTES:-}" && [ "$ARMATURE_MONITOR_TEST_MAX_BYTES" -lt "$MAX_BYTES" ]; then
		MAX_BYTES=$ARMATURE_MONITOR_TEST_MAX_BYTES
	fi
	if is_digits "${ARMATURE_MONITOR_TEST_MAX_TIME:-}" && [ "$ARMATURE_MONITOR_TEST_MAX_TIME" -lt "$MAX_TIME" ]; then
		MAX_TIME=$ARMATURE_MONITOR_TEST_MAX_TIME
	fi
fi

case "${HOME:-}" in
/*) ;;
*) refuse "HOME is not an absolute path" ;;
esac
uid=$(id -u)
private_dir() {
	# A directory we own, not a symlink, created 0700 by the umask.
	[ -L "$1" ] && return 1
	[ -d "$1" ] || mkdir -- "$1" 2>/dev/null || return 1
	[ -d "$1" ] && [ ! -L "$1" ] && [ "$(stat -f %u -- "$1")" = "$uid" ] || return 1
	# No group or world write bit.
	m=$(stat -f %Lp -- "$1") && [ $((0$m & 022)) -eq 0 ]
}
cache="$HOME/Library/Caches/armature-monitor"
for d in "$HOME/Library" "$HOME/Library/Caches"; do
	[ -d "$d" ] || mkdir -- "$d" 2>/dev/null || refuse "cannot use the cache directory"
done
private_dir "$cache" && private_dir "$cache/$version" || refuse "cache directory is a symlink, not owned by you, or cannot be created"
cache_ok=1
dir="$cache/$version"
bin="$dir/armature-monitor"

hash_of() {
	h=$(env -i PATH="$PATH" HOME="$HOME" shasum -a 256 -- "$1" 2>/dev/null) || return 1
	printf '%s' "${h%% *}"
}
# A regular file (not a symlink) whose hash equals the pin.
verified() {
	[ -f "$bin" ] && [ ! -L "$bin" ] && [ -x "$bin" ] && [ "$(hash_of "$bin")" = "$want" ]
}

if verified; then
	[ "$mode" = fetch ] && rm -f -- "$cache/last-refusal"
	printf '%s\n' "$bin"
	exit 0
fi
[ "$mode" = fetch ] || exit 1

# One download at a time. mkdir is atomic; a lock older than the longest download is stale.
lock="$dir/.download.lock"
waited=0
until mkdir -- "$lock" 2>/dev/null; do
	if [ -n "$(find "$lock" -maxdepth 0 -mmin +3 2>/dev/null)" ]; then
		rmdir -- "$lock" 2>/dev/null
		continue
	fi
	if verified; then
		printf '%s\n' "$bin"
		exit 0
	fi
	[ "$waited" -lt "$LOCK_WAIT" ] || refuse "another download did not finish"
	sleep 1
	waited=$((waited + 1))
done

tmpd=""
cleanup() {
	[ -n "$tmpd" ] && rm -rf -- "$tmpd"
	rmdir -- "$lock" 2>/dev/null
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

# The lock holder may have lost a race with a finished download.
if verified; then
	rm -f -- "$cache/last-refusal"
	printf '%s\n' "$bin"
	exit 0
fi
# A cached file that fails the check is removed so it can never be run. Only the lock holder does this.
if [ -e "$bin" ] || [ -L "$bin" ]; then rm -f -- "$bin"; fi

tmpd=$(mktemp -d "$dir/.tmp.XXXXXX") || refuse "cannot create a temporary directory"
tmp="$tmpd/download"

if [ "$secure" = 1 ]; then
	env -i PATH="$PATH" HOME="$HOME" curl -q --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --tlsv1.2 \
		--max-filesize "$MAX_BYTES" --max-time "$MAX_TIME" --output "$tmp" -- "$url" </dev/null 2>/dev/null
else
	env -i PATH="$PATH" HOME="$HOME" curl -q --fail --silent --show-error --max-filesize "$MAX_BYTES" --max-time "$MAX_TIME" \
		--proto '=http' --output "$tmp" -- "$url" </dev/null 2>/dev/null
fi || refuse "download failed"

[ -f "$tmp" ] && [ ! -L "$tmp" ] || refuse "download failed"
[ "$(hash_of "$tmp")" = "$want" ] || refuse "download refused: SHA-256 does not match release.lock"
chmod 0755 "$tmp" || refuse "cannot make the download executable"
mv -f -- "$tmp" "$bin" || refuse "cannot install the download"
rm -f -- "$cache/last-refusal"
printf '%s\n' "$bin"
