#!/usr/bin/env bash
# Records or checks SHA-256 hashes of the committed browser client (web/dist).
#   dist-hash.sh write   rewrite the record from the files now in web/dist
#   dist-hash.sh check   fail unless web/dist matches the record exactly
# The record holds hashes and file names only. It shows that the committed files
# were not changed without a deliberate `scripts/build.sh`; it does not show the
# files came from the sources, because a change to both files passes.
# DIST_DIR and DIST_RECORD override the defaults (used by the tests).
set -euo pipefail
cd "$(dirname "$0")/.."
dist="${DIST_DIR:-web/dist}"
record="${DIST_RECORD:-web/dist.sha256}"

hash_file() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# One "<hash>  <name>" line per file, sorted by name, in a fixed locale.
current() {
  [ -d "$dist" ] || { echo "dist-hash: $dist is not a directory" >&2; return 1; }
  local f
  while IFS= read -r f; do
    printf '%s  %s\n' "$(hash_file "$dist/$f")" "$f"
  done < <(cd "$dist" && LC_ALL=C find . -type f | sed 's|^\./||' | LC_ALL=C sort)
}

case "${1:-}" in
  write)
    current > "$record.tmp"
    mv "$record.tmp" "$record"
    echo "dist-hash: wrote $record"
    ;;
  check)
    [ -f "$record" ] || { echo "dist-hash: $record is missing; run scripts/build.sh" >&2; exit 1; }
    now="$(current)"
    if [ "$now" != "$(cat "$record")" ]; then
      echo "dist-hash: $dist does not match $record. Expected:" >&2
      cat "$record" >&2
      echo "Found:" >&2
      echo "$now" >&2
      echo "If the client was rebuilt on purpose, run scripts/build.sh and commit web/dist and $record together." >&2
      exit 1
    fi
    echo "dist-hash: $dist matches $record"
    ;;
  *) echo "usage: $0 write|check" >&2; exit 2 ;;
esac
