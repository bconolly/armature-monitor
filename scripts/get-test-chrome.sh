#!/usr/bin/env bash
# Installs the pinned chrome-headless-shell that the browser tests use inside the Bash sandbox
# on a Mac with Apple Silicon. Run it once, outside the sandbox.
#
#   get-test-chrome.sh                 download, check and install into target/
#   get-test-chrome.sh <zip>           the same from an already downloaded zip, checked the same way
#   get-test-chrome.sh --print-path    where the tests expect the binary
#
# Nothing is unzipped before the SHA-256 matches, and nothing gets its final name until the
# whole archive is unpacked. The download is checked and unpacked in the temp folder, not in the
# project, where a sandboxed command could swap it in between.
set -euo pipefail

version=159.0.8154.112
sha256=8f64b835cbc04ab0a6f6cf014fcf5b1acd97bc386045e96d5e3d8fddc9714a54
size=105866992
package=chrome-headless-shell-mac-arm64
url="https://storage.googleapis.com/chrome-for-testing-public/$version/mac-arm64/$package.zip"

fail() {
	printf 'get-test-chrome: %s\n' "$1" >&2
	exit 1
}
usage() {
	echo 'usage: get-test-chrome.sh [<downloaded zip> | --print-path]' >&2
	exit 2
}

[ $# -le 1 ] || usage
here=$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P) || fail "cannot find the script directory"
[ -f "$here/pinned-download.sh" ] || fail "cannot load pinned-download.sh"
. "$here/pinned-download.sh" || fail "cannot load pinned-download.sh"
root=$(CDPATH='' cd -- "$here/.." && pwd -P)
dest="$root/target/chrome-headless-shell-$version"
binary="$dest/$package/chrome-headless-shell"
local_zip=""
case "${1:-}" in
'') ;;
--print-path)
	printf '%s\n' "$binary"
	exit 0
	;;
-*) usage ;;
*) local_zip=$1 ;;
esac

if [ -x "$binary" ]; then
	echo "get-test-chrome: already installed: $binary"
	exit 0
fi
[ ! -e "$dest" ] || fail "$dest is incomplete: remove it and run again"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/get-test-chrome.XXXXXX")
stage=""
trap 'rm -rf -- "$tmp" ${stage:+"$stage"}' EXIT
trap 'exit 1' HUP INT TERM

zip="$tmp/$package.zip"
if [ -n "$local_zip" ]; then
	# A copy, so the file that is checked is the file that is unpacked.
	cp -- "$local_zip" "$zip" || fail "cannot read $local_zip"
else
	https_get "$url" "$zip" "$size" 900 || fail "download failed"
fi
got=$(sha256_of "$zip")
[ "$got" = "$sha256" ] || fail "SHA-256 does not match the pinned $version download"

unzip -q "$zip" -d "$tmp/unpacked" || fail "cannot unpack the archive"
[ -x "$tmp/unpacked/$package/chrome-headless-shell" ] || fail "the archive has no chrome-headless-shell"
# A move from another filesystem copies file by file, so copy into target/ first and rename from
# there. The copy and the installed binary sit where sandboxed commands can write: the hash check
# covers the download, not later changes to the install.
mkdir -p "$root/target"
stage=$(mktemp -d "$root/target/.get-test-chrome.XXXXXX")
cp -R "$tmp/unpacked" "$stage/unpacked" || fail "cannot copy into target/"
mv "$stage/unpacked" "$dest"
echo "get-test-chrome: installed $binary"
