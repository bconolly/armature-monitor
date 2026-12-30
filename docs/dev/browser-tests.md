# Browser tests

Decision: drive a real headless Chrome with a small Chrome DevTools Protocol (CDP) client of our own, in `crates/monitor-server/tests/common/browser.rs`. It adds no dependency: it uses `tokio-tungstenite`, `serde_json` and `tokio`, which are already dev-dependencies of `monitor-server`.

## Candidates checked (crates.io, 2026-12-02)

| Candidate | Latest | Last release | Licence | Verdict |
|---|---|---|---|---|
| wasm-bindgen-test | 0.3.80 | 2026-10-30 | MIT OR Apache-2.0 | Rejected. Runs Rust test code inside the browser, so it cannot start our server, press keys or take a screenshot to a path. Fine for unit tests of the client, which already run natively through the `Dom` trait. |
| chromiumoxide | 0.9.1 | 2026-02-25 | MIT OR Apache-2.0 | Works, but a large async dependency tree and no release in nine months for what is about 250 lines of CDP here. Fallback if the thin client grows past that. |
| fantoccini | 0.22.2 | 2026-11-15 | MIT OR Apache-2.0 | Maintained, but it speaks WebDriver and needs a separate chromedriver binary matching Chrome. Rejected: an extra moving part. |

## How it works

`Browser::launch()` finds Chrome (`CHROME` env var first, then the usual macOS and Linux paths), starts it with `--headless=new --remote-debugging-port=0` and a throwaway profile, and reads the port from the `DevToolsActivePort` file in that profile. A cold start that exits or never writes the file is retried up to four times with a fresh profile (the known `DevToolsActivePort` flake) before the test fails. It returns `None` when there is no Chrome, and the test prints `SKIP ...` and passes. Chrome's own sandbox is left on outside the Bash sandbox, and the tests download nothing.

`Rig::start_with(window_secs, extra_agents)` adds subagents and a short active window; `write_plan`, `write_progress`, `append_text_by` and `append_edit_by` drive the lane and the panel. `Rig::start()` (`common/rig.rs`) runs the real `armature-monitor` binary on `127.0.0.1:0` over a temp project and Claude home, and returns the one-shot launch URL. The code works once, so one rig serves one page load. The follower starts at the end of each transcript, so write lines after the page shows `Connected.`, and wake the agent with `append_text` before `append_edit`.

`Page` offers: `eval`, `text`, `wait_for_text`, `wait_for_js`, `ax_nodes` (role and name pairs from the accessibility tree), `press_key` (PageDown, Home, End, arrows, Tab, Enter, Escape; add more to the table), `screenshot(path)` and `console_errors`. Console errors cover `console.error`, uncaught exceptions and failed resource loads (with the URL).

Use it from a test with `mod common;`, as `tests/browser_smoke.rs` does.

## What the spike proved against the S1 page

- AC-13 mechanism: the page updates without a reload when a transcript line is appended, and the test waits for the new text. T17 and T21 reuse this with `progress.md` changes. Keyboard scroll is proven by PageDown and Home moving `window.scrollY`.
- AC-6 mechanism: the page text shows the file and the agent that wrote it, and the accessibility tree is readable by role and name. The tab and chip themselves arrive in T20; T21 asserts them with `ax_nodes` (tab roles and names) and a screenshot.
- Screenshots write a real PNG to any path.

## Findings

- The page makes one request that returns 404 (`/favicon.ico`), which Chrome logs as a console error. The smoke test filters it by URL. Serving a favicon or a `<link rel="icon" href="data:,">` would remove the need; logged for the main session.
- Normal Chrome cannot start inside a macOS Seatbelt sandbox. When `SANDBOX_RUNTIME` is set on macOS the harness runs the pinned `chrome-headless-shell` instead, as one process with software WebGPU (`plan_launch`), and fails if it is not installed. In one process there is no separate renderer sandbox, so containment there relies on the Bash sandbox. An explicit `CHROME` still wins and gets the same flags. Setup is in the README.
- Parallel runs are fine: each test has its own Chrome profile and debugging port.
- GitHub-hosted Ubuntu runners include Chrome, so the smoke test will run in CI, with the sandbox on.
