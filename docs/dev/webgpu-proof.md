# WebGPU proof (T29 spike)

Decision: use `wgpu` 30 on its WebGPU backend for the crab scene (T32, T33, T45). WebGPU runs in the headless Chrome that `crates/monitor-server/tests/common/browser.rs` already launches, with no extra flags on this Mac, and a canvas screenshot captures the rendered frame.

Measured 2026-12-03 on macOS (Apple GPU, Metal 3), Google Chrome 158.0.8127.108, rustc via the repo toolchain, wasm-bindgen CLI 0.2.129. All spike code lived in a scratch directory outside the workspace. Nothing was added to any Cargo.toml or `docs/plan/dependencies.md`.

## 1. WebGPU in headless Chrome

The spike page requests an adapter and device, configures a canvas, clears it to (26, 51, 102) and draws an orange triangle (255, 89, 26). It was driven the way the test harness drives Chrome: `--headless=new`, throwaway profile, CDP `Page.captureScreenshot`. The screenshot PNG was decoded and its pixels read back. Proof image: `docs/dev/webgpu-proof-triangle.png`.

| Flags added to the harness launch | adapter | pixels in screenshot |
|---|---|---|
| none | apple, metal-3 | clear and triangle colours exact |
| `--enable-unsafe-webgpu` | apple, metal-3 | exact |
| `--enable-unsafe-webgpu --use-angle=metal` | apple, metal-3 | exact |
| `--enable-unsafe-webgpu --use-angle=swiftshader --enable-features=Vulkan --disable-vulkan-surface` | google, swiftshader | exact |
| `--enable-unsafe-webgpu --use-webgpu-adapter=swiftshader --use-angle=swiftshader` | google, swiftshader | exact |
| `--disable-gpu` | `requestAdapter()` resolves to `null` | blank (page background only) |

Findings:

- No flags are needed on this macOS. The harness's current command line (`--headless=new --remote-debugging-port=0 --no-first-run ...`) already gives a Metal adapter, and `navigator.gpu` is present. `127.0.0.1` and `localhost` both count as secure contexts, so the server's bind address is fine.
- A canvas frame is captured by `Page.captureScreenshot` without `preserveDrawingBuffer` tricks, provided the screenshot is taken after `device.queue.onSubmittedWorkDone()` (or a frame after the submit). T35 should wait on a page-set flag, as the spike did, not on a sleep.
- Software fallback works: SwiftShader gives a working adapter and identical pixels. That is the likely route on a Linux CI runner (flags above; unverified on Linux because only this Mac was available). The architecture note that WebGPU screenshots stay local unless the runner can render them still stands: confirm on the runner before relying on it.
- Chrome cannot start inside the macOS Seatbelt sandbox (already in `docs/dev/browser-tests.md`). These runs needed an unsandboxed shell.

### AC-38 and the real failure shape

`navigator.gpu` can be present while no adapter exists: with `--disable-gpu`, `navigator.gpu` is defined and `requestAdapter()` returns `null`. AC-38 as written ("with `navigator.gpu` absent") covers only the first shape. The client check for "WebGPU required" must treat both as unavailable: `navigator.gpu` missing, and `requestAdapter()` giving `null` (and a `requestDevice` rejection). `wgpu` handles both without a panic and returns an error string:

- `navigator.gpu` deleted (`Page.addScriptToEvaluateOnNewDocument` with `delete Navigator.prototype.gpu`): `request_adapter` returns `Err` "No suitable graphics adapter found ... webgpu found no adapters".
- `--disable-gpu`: the same path, since there is no adapter.

Implication for T35 (VERIFY, `browser_s4.rs`): both halves of AC-38 are testable in the existing harness.

- Persona screenshot, reduced-motion and beam tests (AC-1, AC-2, AC-5, AC-29): run with the default flags, wait for a page-set "frame drawn" flag, then screenshot. Skip with a printed reason (like the existing `SKIP` pattern) when `navigator.gpu` is absent or no adapter is returned, instead of failing, so a runner without a GPU stays green. On a machine that has an adapter, assert that the screenshot is not blank by sampling pixels (as this spike did).
- No-WebGPU test (AC-38): inject `delete Navigator.prototype.gpu` before load. This needs a small `Page::add_init_script` method in `common/browser.rs` (about 10 lines around `Page.addScriptToEvaluateOnNewDocument`; the harness has no such method today). Add a second case with an adapter-less Chrome (`--disable-gpu`) if the harness can pass extra launch flags; it cannot today (`try_launch` hardcodes its args), so that is another small change. The test asserts the `role=alert` text "WebGPU required", no `<canvas>`, and that the roster, code panel, lane, gate and editor still work. `docs/proof/s4-no-webgpu.png` is a normal screenshot and needs no GPU.
- No fallback to a non-GPU renderer is needed for tests: AC-38 is the only fallback, and it is DOM-only.

## 2. Wasm size: wgpu versus raw web-sys

Two throwaway cdylibs drew the same triangle (adapter, device, canvas configure, one shader, one pipeline, one render pass). Both were built for `wasm32-unknown-unknown`, run through `wasm-bindgen --target web`, and loaded in Chrome, where both rendered the exact same pixels as the hand-written JavaScript page.

| Build | wgpu 30 (webgpu backend only) | raw web-sys 0.3.106 WebGPU | current `monitor_client_bg.wasm` |
|---|---|---|---|
| default release profile | 195,362 B (gzip 61,793) | 76,178 B (gzip 24,749) | 464,676 B (gzip 156,034) |
| opt-level s, fat LTO, codegen-units 1, panic abort | 130,481 B (gzip 43,343) | 57,314 B (gzip 18,499) | 435,207 B (gzip 135,918) |

Notes on the numbers:

- The current client was rebuilt with the same commands to get a like-for-like row. The committed `web/dist/monitor_client_bg.wasm` is 501,550 bytes, so the checked-in artifact is about 37 KB larger than a fresh build; rebuilding it is outside this task.
- `wasm-opt` is not installed (the `wasm-opt` crate 0.133.0, 2026-11-21, bundles binaryen, or `brew install binaryen`, would provide it). It was not installed for this spike, so the figures are without it. Expect it to shave roughly another 10 to 20 percent from each; the ratio between the two options should hold.
- These are floors. A real scene adds buffers, bind groups, a depth attachment, several pipelines and a render loop. On the wgpu side each extra API surface adds code; on the raw side each adds hand-written FFI glue. Expect the wgpu increment to land around 130 to 200 KB raw and the raw one around 60 to 100 KB, which is about 28 to 46 percent growth for wgpu (130 KB over 465 KB up to 200 KB over 435 KB) and about 13 to 23 percent for raw (60 KB over 465 KB up to 100 KB over 435 KB), over the 435 to 465 KB client. For a localhost tool served over loopback this is not a user-visible cost.
- `wgpu` with `default-features = false, features = ["webgpu", "wgsl"]` pulls no `naga`: WGSL is passed to the browser's own compiler, so the shader parser does not ship. Enabling the default features would add the native backends and naga and is wrong for this target.
- Dependency graph for the wgpu spike: 49 crates for the whole spike including the wasm-bindgen family already present. New for the client: `wgpu`, `wgpu-types`, `naga-types`, `arrayvec`, `bitflags`, `bytemuck`, `log`, `profiling`, `indexmap` and `document-features`. It resolved cleanly against the project's exact pins `wasm-bindgen =0.2.129` and `web-sys =0.3.106`, with `wasm-bindgen-futures 0.4.79` (the version in the same release train; 0.4.80 is the latest).

### Dependency checks (CLAUDE.md)

Checked on crates.io on 2026-12-03:

| Crate | Version | Last release | Downloads | Repository | Licence |
|---|---|---|---|---|---|
| wgpu | 30.0.2 | 2026-11-12 | about 57 million | https://github.com/gfx-rs/wgpu | MIT OR Apache-2.0, MSRV 1.87 |
| web-sys | 0.3.107 (client pins 0.3.106) | 2026-10-30 | about 508 million | https://github.com/wasm-bindgen/wasm-bindgen | MIT OR Apache-2.0 |
| wasm-bindgen-futures | 0.4.80 (0.4.79 resolved) | 2026-10-30 | about 441 million | https://github.com/wasm-bindgen/wasm-bindgen | MIT OR Apache-2.0 |

`wgpu` is the gfx-rs project's own crate and the intended package. These are not added to any committed manifest by this spike. T32 adds them and records them in `docs/plan/dependencies.md` in the same commit.

### Recommendation: wgpu

Choose `wgpu` with `default-features = false` and features `webgpu` and `wgsl`.

Case for raw web-sys: about 55 percent smaller (57 KB against 130 KB optimised), no extra crate tree, and the project already depends on `web-sys`.

Case against raw web-sys, which decides it:

- The WebGPU bindings are gated behind `--cfg=web_sys_unstable_apis`, which must go in `RUSTFLAGS` for `scripts/build.sh` and CI, and the bindings change shape between releases. During this spike alone the 0.3.106 signatures took `&[JsNullable<..>]` and `&[Number]`, and several constructors had been renamed to `new_with_gpu_*`. The project pins web-sys exactly because of the CLI match, so every bump risks a rewrite of the renderer.
- The API is dictionary-and-setter style (`GpuRenderPassColorAttachment` plus `set_clear_value_gpu_color_dict`), which is easy to get wrong and has no compile-time check of descriptors. `wgpu`'s typed descriptors catch that at build time.
- `wgpu` built without any `--cfg` flag in this spike, so `build.sh` stays unchanged. It also returns a clean `Err` for both no-GPU shapes (section 1), which is what AC-38 needs.
- The `Renderer` port in architecture.md (`init(canvas) -> Result<_, Unavailable>`, `frame(view)`) is the same abstraction either way, so the choice stays local to `crates/monitor-client/src/gpu/`. If wgpu's size ever matters, the port lets raw bindings replace it without touching core logic.

Trade-off named: about 75 KB more optimised wasm and 35 more `Cargo.lock` entries (14 of them compiled for wasm32; the other 21 never reach the shipped wasm, and 7 of those, naga, bit-set, bit-vec, codespan-reporting, half, libm and unicode-width, are built natively for tests through the naga dev-dependency of `monitor-client`) in the lock file and the SBOM, in return for a stable typed API and no unstable cfg in the build. Against the strategic principle of reuse, wgpu is the mainstream Rust path; raw bindings would be a bespoke binding layer the team maintains.

## Reproducing

The spike scratch (not committed) held: a static page doing the WebGPU triangle in JavaScript, a 60-line Node script speaking CDP (launch Chrome with the flags above, navigate, wait for `window.__r`, `Page.captureScreenshot`), and two cdylib crates (`wgpu_tri`, `raw_tri`) in a separate workspace built with `CARGO_TARGET_DIR` set outside the repo. The optimised row used `CARGO_PROFILE_RELEASE_OPT_LEVEL=s`, `CARGO_PROFILE_RELEASE_LTO=fat`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1`, `CARGO_PROFILE_RELEASE_PANIC=abort`. The workspace profile is currently the Cargo default; T32 should decide whether to adopt the optimised profile for `monitor-client`.
