# shellcheck shell=bash
# The guard on a pinned download, sourced by check-release-pin.sh and get-test-chrome.sh so there
# is one of it: fetch over https only, then hash the file for the caller to compare with its pin.
# It reads nothing from the environment, so no caller can be redirected through it.

https_get() { # https_get <url> <out> <max bytes> <max seconds>
	curl -q --proto '=https' --proto-redir '=https' --tlsv1.2 --fail --silent --show-error --location \
		--max-filesize "$3" --max-time "$4" --output "$2" -- "$1" </dev/null
}

sha256_of() { # sha256_of <file>
	local h
	if command -v sha256sum >/dev/null 2>&1; then h=$(sha256sum -- "$1"); else h=$(shasum -a 256 -- "$1"); fi
	printf '%s' "${h%% *}"
}
