# Armature Monitor

A localhost web page that shows a live Claude Code session running under the Armature harness: its agents, task progress and code edits. It is a single-user tool for the owner. It reads the session transcript and the plan files in your project and serves a page on `127.0.0.1` only.

## Stance

- Localhost only. The server binds `127.0.0.1`, checks `Host` and `Origin` on every route and sends no CORS headers.
- No external posting. The server makes no outbound requests and the tests use fakes; nothing is sent to any account or service.
- Transcript and hook content is redacted before it reaches the page. Plan documents are shown as exact bytes, by owner decision.
- Not deployed anywhere. See `docs/plan/security.md` for the threat table.

## Build

Needs the Rust toolchain in `rust-toolchain.toml` (1.97.0, with the `wasm32-unknown-unknown` target). The browser client is committed in `web/dist` and embedded in the binary, so a plain build needs no wasm tools:

    cargo build --release

Only after changing `crates/monitor-client` or `crates/monitor-core` rebuild the client (needs `wasm-bindgen` CLI 0.2.129) and commit `web/dist` and `web/dist.sha256`:

    bash scripts/build.sh

## Run

    ./target/release/armature-monitor --project <your project dir> [--port N] [--open] [--claude-home DIR] [--active-window SECONDS]

It prints one launch URL, `http://127.0.0.1:<port>/?launch=<code>`. Open that URL in your browser (or pass `--open`). The code works once: the page keeps the browser token in memory and the code is then burned. The URL is a credential for as long as it is unused, so do not paste it elsewhere.

WebGPU is needed for the crab scene; without it the page says so and everything else still works.

## Log of a monitor the plugin started

A monitor the plugin starts has no terminal, so it keeps a private log in `$TMPDIR/armature-monitor/`: its start and stop, its audit lines for plan saves and approvals, its errors, and where it panicked. To open the newest one:

    cat "$(ls -t "$TMPDIR"/armature-monitor/*.log | head -n 1)"

Each project has its own `<key>.log`, and the run before is kept as `<key>.prev.log`. Neither grows past 64 KiB. A failure before the monitor holds the project's lock, or a failed plugin download, is not logged, and a monitor started in a terminal prints there and writes no log.

## Optional hook

The monitor reads the transcript on its own. The hook adds edits a moment sooner and marks them as hook edits. It is off unless you set it up; nothing is installed for you.

1. Make a random token of 32 or more characters from `A-Za-z0-9._~-`, for example `openssl rand -hex 24`.
2. First add `.armature-monitor.env` to the `.gitignore` of the project where you keep it, then create that file with `export ARMATURE_MONITOR_HOOK_TOKEN=<token>` and `export ARMATURE_MONITOR_URL=http://127.0.0.1:<port>` in it, and never commit it. If you give the file another name, such as `.env`, add that exact name to the `.gitignore` as well. Typing the token as a command prefix would store it in your shell history.
3. In one terminal run `source .armature-monitor.env` and start the monitor. In another run the same `source` and start Claude Code, so both see the same variables.
4. Add `snippets/armature-monitor-hook.sh` as a command hook for `PreToolUse` and `PostToolUse` in your own settings (for example `.claude/settings.local.json`; never commit the token, and keep that file in your `.gitignore` too, as this repo does).

The script posts only to the loopback URL above, never prints the token and always exits 0, so a stopped monitor cannot block a tool use. The hook token can only post to `/hook`; every other route refuses it.

## Tests

    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo nextest run --workspace
    bash scripts/dist-hash.sh check

The browser tests start headless Chrome (set `CHROME` to its path, or install it in a usual place); without it they skip. `scripts/replay.sh` replays a fake session for a live look.

### Inside Claude Code's Bash sandbox (Mac with Apple Silicon)

The test suite needs the two settings below there: tests that start a server or make a Unix socket fail without them. Normal Chrome also cannot start inside the sandbox, so the browser tests use a pinned `chrome-headless-shell`, and fail if it is missing.

1. Once, outside the sandbox, run `bash scripts/get-test-chrome.sh`. It downloads version 159.0.8154.112 into `target/` and checks its SHA-256. Run it again after `cargo clean`.
2. Add these settings to `.claude/settings.local.json`, which Git ignores. `id -u` prints your user id.

       {
         "sandbox": {
           "network": {
             "allowLocalBinding": true,
             "allowUnixSockets": ["/private/tmp/claude-<your user id>"]
           }
         }
       }

These settings apply to every sandboxed command, not only the tests. They open all localhost ports, let a command listen on any interface, and allow the sockets in that one folder. So a service on localhost that runs outside the sandbox, such as a proxy, a database or a dev server, becomes reachable from sandboxed commands. Never use `allowAllUnixSockets`, never put the test command in `excludedCommands`, and never drive a Chrome you started outside the sandbox.

Linux and Windows sandboxes and Intel Macs are not covered.

## SBOM

CI writes one CycloneDX file per crate (`cargo cyclonedx --format json --override-filename sbom.cdx`) and uploads them as an artifact; the same command run locally writes `sbom.cdx.json` in each crate directory. The SBOM covers Cargo packages only. It excludes the vendored `axe-core` test file under `crates/monitor-server/tests/vendor/`, which is never served or shipped; it is tracked in `docs/plan/dependencies.md` and by a recorded hash.

## Known limits

- After you restart the monitor the old tab cannot reconnect: the launch code was single use and the token lived only in that page. Open the new launch URL it prints. The page says so while it is reconnecting.
- A reload of the page needs a new launch URL for the same reason.
- A process running as your own user is not defended against (accepted risk, `docs/plan/security.md`).
- Approving a plan from the page needs a live connection; Approve and Save are off while it is down.
