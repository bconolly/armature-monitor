# Axe check (AC-30)

Decision: adopt `axe-core` (Deque), one vendored file `axe.min.js`, injected by the existing CDP test harness into the test Chrome only. T42's `browser_s5.rs` runs it in each state AC-30 names. It adds no crate and nothing to the shipped page.

Checked 2026-12-09 against the npm registry, the npm download API and the GitHub API. Network was available; nothing below is from memory.

## 1. Is it the real package, and is it maintained

| Check | Result |
|---|---|
| Package | `axe-core` on npm, repository `https://github.com/dequelabs/axe-core.git` (GitHub organisation `dequelabs`, type Organization, description "Accessibility engine for automated Web UI testing") |
| Maintainers on npm | dylanb, wilcofiers, dqlabs, npmdeque (the `dqlabs` and `npmdeque` accounts use Deque addresses) |
| Latest | 4.14.1, published 2026-11-16 |
| History | first published 2015-06-08, 1696 versions including daily canaries; latest canary 2026-12-08 |
| Last commit on `develop` | 2026-12-08 (`95892fa`, a feature commit); repo pushed 2026-12-08, not archived, 7997 stars, 511 open issues |
| Downloads | 126,843,995 in the week 2026-12-02 to 2026-12-08 |
| Publisher of 4.14.1 | GitHub Actions through npm trusted publishing (OIDC), with a SLSA provenance attestation on the registry, and two registry signatures |
| Install scripts | none (`install`, `postinstall` and `prepare` are all absent), and no runtime dependencies |
| Licence | MPL-2.0 (npm field, GitHub's detection and the `LICENSE` file in the tarball all agree) |

Verdict: the intended package, widely used, actively maintained. It is the engine behind the usual axe wrappers (Playwright, Cypress, jest-axe, Lighthouse), so "axe-style check" in AC-30 is most directly met by axe itself.

## 2. Licence: MPL-2.0 and one vendored file

MPL-2.0 is a file-level (weak) copyleft licence. For this repo:

- Vendoring and using the file unmodified is allowed. Copyleft applies to the covered file itself (and to changes made to it), not to files beside it. This repository's own licence is unaffected: none of our files becomes MPL, and the vendored file is not linked or merged into any of our source files. (The repo has no `LICENSE` file and no `license` field in its Cargo manifests today, so there is nothing to conflict with.)
- If we distribute the file (it lives in the repo, so publishing the repo distributes it), MPL section 3.1 requires the source form of the Covered Software to stay available and the licence notice to stay intact, and 3.2 allows distributing a binary form under other terms provided the source is available. The minified file carries the required notice as its first comment block ("Your use of this Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0 ... This entire copyright notice must appear in every copy of this file you distribute"). Do not strip it; the sha256 check below catches that.
- Ship the licence text beside the file: copy `LICENSE` from the tarball (MPL-2.0 text, 15,921 bytes) next to it, plus `LICENSE-3RD-PARTY.txt` (3,766 bytes, MIT notices for bundled colorjs.io, core-js-pure, doT, es6-promise and others, which an MIT notice requires to travel with copies).
- Do not edit the file. An edit would make the changed file covered by MPL with a duty to publish that change. We never modify it, so none arises.
- The source of the minified file is public (`dequelabs/axe-core` at tag `v4.14.1`, and the unminified `axe.js` in the same tarball), which meets the "source available" duty. Recording the version and the URL in `docs/plan/dependencies.md` (T42 does this) says where.
- Not legal advice. The reading is the common one for MPL file-level copyleft; the owner accepts it when approving the vendored file.

## 3. What to vendor, where, and the guard rails

The tarball `axe-core-4.14.1.tgz` is 708,405 bytes and holds 31 files (3.4 MB unpacked). We need only:

| File | Bytes | Role |
|---|---|---|
| `axe.min.js` | 653,780 (183,059 gzipped) | The engine. One self-contained script that defines `window.axe`. English rule text is built in; `locales/` is not needed |
| `LICENSE` | 15,921 | MPL-2.0 text |
| `LICENSE-3RD-PARTY.txt` | 3,766 | Notices for bundled MIT code |

Location: `crates/monitor-server/tests/vendor/axe-core-4.14.1/{axe.min.js,LICENSE,LICENSE-3RD-PARTY.txt}`, next to the only test that reads it. Not under `web/`: `web/` is what the server serves (`web/dist` is the built client) and `web/dist.sha256` guards the shipped bundle. The file must never be served to or run in the shipped page, for four reasons:

1. It is 650 KB of third-party code that no user needs.
2. The page's CSP (`script-src 'self' 'wasm-unsafe-eval'`) would allow it only if it were served from the same origin, so keeping it out of the served directory is what keeps it out.
3. It must not be loaded in a real session at all: it instruments the whole DOM.
4. A test-only path keeps the audit, SBOM and licence scope to the test tree.

How it gets in: the test reads the file from disk (`include_str!` or `std::fs::read_to_string` on a path built from `CARGO_MANIFEST_DIR`) and passes the text to `Page::eval`, which is `Runtime.evaluate` over CDP. Proven below: CDP evaluation is not subject to the page's CSP, so no page change, no `<script>` tag, no CSP relaxation and no network are needed. Nothing is fetched from a CDN at test time.

Integrity method, three layers:

1. Pin: version `4.14.1` is in the directory name and in `docs/plan/dependencies.md`.
2. Fetch once, by hand, from the npm registry tarball (`https://registry.npmjs.org/axe-core/-/axe-core-4.14.1.tgz`), never run its scripts. Extract only the three named members (`package/axe.min.js`, `package/LICENSE`, `package/LICENSE-3RD-PARTY.txt`) into a new empty directory outside the repo, refuse symlinks, hard links and any member path that contains `..` or is absolute, then copy the three files in. Check the tarball against the registry's published integrity before extracting. Measured in this spike: SHA-1 `14d8a6f3f085afd126b8b5ca1e42e50e17fb1d99` and SHA-512 `FHfa+lmNjQZfJz1q8wKqIDwC6DExcHt/pkjNQb09a3NPjCKg2rhu5qb2S4r76ASyFNNtuFooJpZe37OgudVGtQ==`, both equal to the registry's `dist.shasum` and `dist.integrity`.
3. Record and test: write `axe.min.js` sha256 in a `tests/vendor/axe-core.sha256` file in `sha256sum` format, as `web/dist.sha256` does, and have a test (modelled on `crates/monitor-core/tests/dist_integrity.rs`) hash the file and compare. Measured: `29348999450cdf2849a8e70b7912fc2da85a849da39c0d0d5394f51d4a9ed95c`. This matches the SRI value Deque publishes for 4.14.1 in the package's own `sri-history.json` (`sha256-KTSJmUUM3yhJqOcLeRL8LahahJ2jnA0NU5T1HUqe2Vw=`, which decodes to the same hex), but that file ships inside the same tarball, so it is not an independent source. The independent trust root is the registry's `dist.integrity` plus the publisher's trusted-publishing provenance (seen on the registry, NOT verified locally because there is no Node). The repo's hash test only catches drift after commit, so T42's reviewers must re-check the committed hash against the registry integrity by hand. The test should also assert the file starts with the `/*! axe v4.14.1` banner and contains `Mozilla Public License`, so a stripped notice fails.

Upgrades are a deliberate change: new version directory, new hash, new row, and the old one removed.

## 4. How T42 runs it in each state

Use the existing rig and `Page` (see `browser-tests.md`). One rig serves one page load (the launch code works once), so each state group below that needs a new load starts a new `Rig`, as the T36 to T40 tests do. Every state is reached with helpers that already exist:

| State | How to reach it (existing helpers) | Wait for before running axe |
|---|---|---|
| Monitor | `Rig::start_with_plan_dir()`, `write_plan`, `write_progress`, `append_edit_by(DEV_ID, ...)` twice, then `browser.open_with(...)` | `dataset.connection === 'live'`, two `#code [role=tab]`, `#roster li`, `#gate-button`, `#editor-docs button`, `#lane li`, and `document.getAnimations().every(a => a.playState !== 'running')` (the `ready` helper of `browser_t39.rs` plus a wait for `#lane li`, which `ready` does not do; add `#lane li` to it when it moves to `common/`) |
| Editor | same page: `click("#editor-docs button[data-doc='plan.md']")`, wait for `#editor-text` value, `type_into("#editor-text", "More.\n")`, wait for `#editor-review` enabled, `click("#editor-review")`, wait for `#editor-save` enabled (diff shown) | Save enabled |
| Dialog open | same page: `click("#gate-button")`, wait for `document.getElementById('gate-dialog').open` and non-empty `#gate-plan`; close with `click("#gate-cancel")` | dialog `open` |
| Reconnecting | `PageSetup { init_scripts: [WATCH] }` from `browser_t39.rs`, then `drop_link` (sets `__down`, closes the live socket, waits for `Reconnecting (attempt N)` with N from 2) | the status text |
| No plan | `Rig::start()` (no `docs/plan/`), edits only; no `write_plan` | `#banner` text contains `No plan found in docs/plan/` |
| No WebGPU | `PageSetup { init_scripts: ["delete Navigator.prototype.gpu;"] }` as in `browser_s4_fallback.rs` | one `#stage [role=alert]` |

Move the shared pieces (`ready`, `drop_link`, `WATCH`) into `common/` when T42 needs a second user, rather than copying them again.

Running axe: add one helper on `Page`, for example `page.axe(label)`, that evaluates the vendored source once per page load (`self.eval(AXE_SRC)`; the script is an expression that defines `window.axe` and returns nothing useful) and then evaluates

```js
axe.run(document, {
  runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] },
  resultTypes: ['violations', 'incomplete']
}).then(r => JSON.stringify({ violations: ..., incomplete: ... }))
```

`Page::eval` already sets `awaitPromise: true` and `returnByValue: true`, so the promise resolves in the call; returning a JSON string keeps the reply small. Run it once per state, on the live page, after the "wait for" condition above, never after a fixed sleep.

Rule tags. Run `wcag2a`, `wcag2aa`, `wcag21a`, `wcag21aa` and `wcag22aa` (AC-30 asks for "zero serious or critical"; WCAG 2.2 AA is the current target and costs nothing). Add `best-practice` so that landmark, heading-order, region and similar findings are visible, but treat it as report-only unless it is serious or critical: axe marks most best-practice rules moderate or minor, so the impact filter already does that. Leave experimental rules off (they are off unless asked for).

Pass and fail: the test fails if any violation has `impact` of `serious` or `critical`. The failure message lists, for each, the rule id, impact, the `help` text, and up to three node targets with axe's message. Violations with `moderate` or `minor` impact, and the `incomplete` list ("needs review"), are printed with `eprintln!` for every state and not asserted. Also assert that axe really ran: `passes` is non-empty (the spike saw 22 to 43 passes per state), and assert the page is not blank, so a missing injection cannot read as "zero violations". The `axe.version` should equal `4.14.1` in the test.

Test it can fail: T42 should include one control that adds a known fault (for example an `<img src="data:,x">` and an empty `<button>`) to a throwaway page state and expects `image-alt` and `button-name` as critical. The spike did this by hand (below). Add faults with DOM calls or CSSOM (`el.style.color = ...`), because the page's CSP has no `style-src` and so blocks inline `style="..."` attributes; the first spike control used an inline style, and axe correctly saw nothing to report.

## 5. Spike result (throwaway, not committed)

Done 2026-12-09 with axe-core 4.14.1 from the npm tarball, which was fetched into a scratch directory outside the repo, never executed as a package, and read as data. A temporary test file in `crates/monitor-server/tests/` used the real rig and `Browser`/`Page` against the real server and then was deleted, as were the scratch files. Tags: `wcag2a, wcag2aa, wcag21a, wcag21aa, wcag22aa, best-practice`.

| State | Violations (any impact) | Needs review (incomplete) | Rules passed |
|---|---|---|---|
| Monitor (plan, two edit tabs, gate button, lane) | 0 | 0 | 41 |
| Editor (document loaded, edited, diff reviewed, Save enabled) | 0 | 1: `aria-prohibited-attr` on 1 node | 41 |
| Dialog open (Approve plan, plan text shown) | 0 | 0 | 22 (the open modal limits the rules to the dialog) |
| Reconnecting (socket dropped, attempt 2 or more) | 0 | 1: `aria-prohibited-attr` on 1 node | 41 |
| No plan (`docs/plan/` absent) | 0 | 0 | 38 |
| No WebGPU (banner replaces the canvas) | 0 | 0 | 38 |

So today the page has zero violations of any impact in all six states, and no serious or critical ones were seen in any state, which is consistent with AC-30. The evidence is a deleted throwaway run, so T42's committed test is what meets AC-30. One thing for T42 to look at: `aria-prohibited-attr` is "needs review" in two states, Editor and Reconnecting. The node was not captured in either, so the cause is unconfirmed. In the recipe (and in `browser_t39.rs` `ready`) Reconnecting is a fresh page where the editor is never opened, so the editor diff cannot be the cause there; which page the Reconnecting spike run used is unrecorded. Two candidates: `<pre id="editor-diff" aria-label="Changes against the file on disk">` (an `aria-label` on an element with no role is prohibited by ARIA 1.2 and axe asks a human to confirm), and the code pane `role=tabpanel` with an `aria-label` at `crates/monitor-client/src/code.rs` near line 158. T42 must capture the node (axe result `nodes[].html` and `target`) from `incomplete` before deciding; if it is the `pre`, give the `pre` a role (`role="region"` or `role="group"`) or use a heading and `aria-labelledby` on a wrapper. This is not an AC-30 failure (it is not a violation) but it is the one real lead.

Positive controls, to show axe sees faults in this harness. With an `<img>` without `alt`, an empty `<button>` and a low-contrast paragraph (`#ccc` on `#fff`, set through CSSOM) added to `#top`, axe reported `button-name` (critical), `image-alt` (critical) and `color-contrast` (serious), plus `region` (moderate) for content outside landmarks, in the monitor state, and the same faults in the other states. A first control that used an inline `style` attribute found no contrast fault because the page's CSP blocks inline styles; that is the page's policy working, and a reason to use CSSOM in T42's control.

Injection proof: the 654 KB script went through `Runtime.evaluate` as plain text, defined `window.axe` (version 4.14.1) and ran under the page's real CSP (`default-src 'self'; script-src 'self' 'wasm-unsafe-eval'`), with no change to the server or the page. The test passed with no console errors from the page.

## 6. Known limits of an automated check

Axe finds roughly the machine-checkable share of WCAG failures; passing it does not mean the page is accessible. For this page, specifically:

- Canvas content. The scene is a `<canvas>` (WebGPU or the fallback) and is `aria-hidden` (AC-28). Axe cannot read anything drawn in it, so contrast, colour-only meaning and legibility of crabs, beams and labels inside it are unchecked. Those are covered by the pixel probes in `scene.rs`, AC-32's text-or-symbol tests (T37) and the live region. Axe checks only the DOM beside it.
- Contrast is measured on DOM text against computed backgrounds. Text over gradients, images, pseudo-element content (the `::after` marks used for "last known", symbols), or elements that overlap others is reported as "needs review" or skipped, never failed. Both themes and the focus ring colour are not judged as a whole.
- Focus order and keyboard operation: axe checks that things are focusable and that `tabindex` is sane, but not that the order is sensible, that focus is visible, that it returns to the right place after the dialog closes or a plan disappears, or that a key trap is absent. T37 and T40 already assert these with real key presses; keep them.
- Dynamic announcements: axe checks that a live region exists, not that the right text is announced at the right time. The announcer text is covered by T37 tests.
- Meaning of names and text: axe checks that a name exists, not that "Review diff" or an `aria-label` is accurate. Heading outline validity is partly covered (`heading-order`, `page-has-heading-one`); whether headings are meaningful is not.
- Motion and reduced motion (AC-29), zoom and reflow at 320 px and 400% (AC-33 is a width test, not a reflow audit), target size beyond axe's `target-size` rule (T36 asserts 40 px), and screen-reader behaviour are outside it.
- State coverage: axe sees one moment of one page load. Transient states (the dialog opening, the banner appearing between polls) are checked only if the test runs axe while they are present, which is why each state above has an explicit wait condition.
- The dialog state, in Chrome, makes the rest of the page inert, so axe examines only the dialog and the top layer (22 rules passed there). The background is covered by the monitor-state run.
- The report is for one Chrome version and one viewport; run it at the default size. A narrow viewport could add `target-size` or reflow results; T42 can repeat the monitor state at 390 px if wanted (use `set_viewport`).

## 7. Risks and costs

- Test time: loading 654 KB over CDP and running about 40 rules took well under a second per state (the whole six-state spike ran in about four seconds including six Chrome page loads).
- Vendored file size: 654 KB added to the git history once, plus 20 KB of licence text. Changing versions adds another copy to history; upgrade rarely.
- Maintenance: axe adds rules over time, so an upgrade can introduce a new serious finding. That is intended; upgrading is a manual step with its own task.
- Alternatives considered and not chosen: a hand-written "axe-style" checker (fewer rules, no maintenance, much weaker, and our own bugs hide our own bugs); Playwright or Cypress with `@axe-core/*` (a large Node dependency tree and a second browser driver for what is one injected file); loading axe from a CDN at test time (breaks offline runs and the integrity rule). There is no Node on the developer machine used for this spike, which is a further reason to keep to one vendored file and our own CDP client.

## 8. What T42 needs

1. Owner approval to add a third-party file: `crates/monitor-server/tests/vendor/axe-core-4.14.1/` with `axe.min.js` (sha256 above), `LICENSE` and `LICENSE-3RD-PARTY.txt`, MPL-2.0, for tests only. Vendored files are not covered by the `Cargo.toml` rules, so the approval is explicit.
2. A row in `docs/plan/dependencies.md` in the same commit: axe-core 4.14.1, vendored test-only file, `https://www.npmjs.com/package/axe-core` (repo `https://github.com/dequelabs/axe-core`), last release 2026-11-16, why (AC-30), licence MPL-2.0 and the three-layer integrity method.
3. The `axe.min.js` hash test, the `Page::axe` helper and the six-state test in `browser_s5.rs`, with the positive control.
4. Fixing or explaining the `aria-prohibited-attr` review item.
