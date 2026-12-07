# Is the client wasm byte-reproducible? (T66 spike)

Measured 04/12/2026 at source commit 6114cce. Placeholders: `<home>`, `<other-home>`.

## Answer

- Owner machine against CI runner: **not reproducible**. With the same sources, pins and remap, all three build outputs differ.
- On one macOS host: **not reproducible as `scripts/build.sh` stands** if the Cargo home differs. **Reproducible** with the Cargo home remapped to a fixed name.

## Pins

| Item | Value | Where pinned |
|---|---|---|
| rustc / cargo | 1.97.0 (rustc 2d8144b78, LLVM 22.1.6) | `rust-toolchain.toml`, `ci.yml` |
| Target | wasm32-unknown-unknown, `--release`, no profile overrides | `scripts/build.sh` |
| wasm-bindgen library / CLI | 0.2.129 / 0.2.129 | client `Cargo.toml` / checked by `build.sh` |
| Dependencies | `--locked`, Cargo.lock SHA-256 `6b6c148617508f375691f03aa9c07a721526c36a0f3d44e414629a6089aab902` | `Cargo.lock` |
| wasm-opt, `.cargo/config`, `RUSTFLAGS` | none used | |
| `rust-src` component | installed on neither host | not pinned |
| Local host | macOS 27.2.1, aarch64-apple-darwin | |
| CI runner | x86_64-unknown-linux-gnu, image ubuntu-26.04 on this run | `ci.yml` says `ubuntu-latest` (floating) |

## Build hashes (SHA-256 of the `wasm-bindgen --target web` output)

The JS glue was identical in every build: `e9f16477adf89cc949f8133bf161b3702f138086545d256d76b5e3d90d0e8ffb`. The committed `web/dist` has no later change to client sources, lock file, toolchain file or build script.

| # | Build | Bytes | `monitor_client_bg.wasm` |
|---|---|---|---|
| 1 | Committed `web/dist` | 831439 | `7fe1d5055ca57ac8ea52f803e1964f89ed36147e32c6c54bcd1390d3ff6a9269` |
| 2 | No flags, `<home>/.cargo`, two fresh target dirs and a copied workspace | 831439 | `bbf0dd69847cb9cb14dc18c745cb755ad2a2767921ba55a4bf7f345936aa2cf4` |
| 3 | Build 2 with `<home>/.cargo` remapped to `<other-home>/.cargo` | 831439 | equals build 1, byte for byte |
| 4 | No flags, copied workspace and copied Cargo registry at other paths | 833359 | `33e93545fba24a9f380e5325ed158e474c922c31be178406951d0963e0d2f1aa` |
| 5 | Cargo home remapped to `/cargo`, usual locations | 831055 | `ee700fd764d1c0b9c3b24f774062cb39a03e48524a68f52fbe4d3bb27f5c8da1` |
| 6 | Cargo home remapped to `/cargo`, both copied to other paths | 831055 | equals build 5 |

## Cause of the difference on one host

- The compiler embeds absolute source paths of registry dependencies in the wasm (16 path strings), apparently for panic locations. The paths start with the Cargo home, so they carry the user name. A different path length also changes the file size.
- Builds 1 and 2 differ only through this: build 3 reproduces build 1 exactly.
- The committed wasm was built with a Cargo home under a **different home directory** from the one used for these measurements, and it embeds that directory, user name included. This is a disclosure in a tracked file, not only a reproducibility problem.
- Not causes here: the target directory, the workspace location (its crates embed as relative `crates/...` paths) and the standard library (`/rustc/<commit>/...` and `/rust/deps/...`, no local path).

## Owner machine against CI runner

CI run 47221107677, job `wasm-hash` (a temporary job, since removed), commit c0357b4, whose client sources and lock file equal 6114cce. Both sides remapped the Cargo home to `/cargo`.

| SHA-256 of | Local (build 5) | CI runner |
|---|---|---|
| `Cargo.lock` | `6b6c148617508f375691f03aa9c07a721526c36a0f3d44e414629a6089aab902` | same |
| Compiler wasm, before wasm-bindgen | `5cfa87af9d85910c20fc5c5d2f459c708cd48f1fc514d607da2f6003b0016d8f` | `934fbe8f26b98e28dd273ebd0ca9dcadd01313cc906a7387e2e95ffb52ad8f14` |
| `monitor_client_bg.wasm` | `ee700fd764d1c0b9c3b24f774062cb39a03e48524a68f52fbe4d3bb27f5c8da1` | `0ed510e238aae164f04e7f521ab8320c78acaba27016008675c20420d8e8082f` |
| `monitor_client.js` | `e9f16477adf89cc949f8133bf161b3702f138086545d256d76b5e3d90d0e8ffb` | `3af7ba1a135398cd93d59de1804fd4d56188d9dbcb9ae7d5a036c70398d828e9` |

**Shown:**

- Equal on both sides: lock file, rustc 1.97.0 (commit 2d8144b78, LLVM 22.1.6), wasm-bindgen 0.2.129, registry directory name `index.crates.io-1949cf8c6b5b557f`, no `rust-src`.
- The outputs already differ at the compiler wasm, so the difference does not start in wasm-bindgen. Whether wasm-bindgen adds a difference of its own cannot be told, because its inputs differed.

**Inferred, not verified:**

- The host platform is the likely source: after the remap, locations (Cargo home, workspace, target dir) made no difference locally. The mechanism is unknown. The runner also set `CARGO_INCREMENTAL=0`, unset locally.
- The JS may differ because it carries compiler-derived names: the local file has 214 distinct `__wbg_..._<16 hex>` names. The runner's files were not kept, so nothing was compared inside them.

## Not verified

- Which bytes differ between the two hosts, and why.
- Whether two runner builds give the same hashes (one run only), including after a runner image change.
- A host with `rust-src` installed. The compiler may then embed local sysroot paths; a second remap would be needed.

## For T68 (owner chooses)

A CI rebuild compared with a `web/dist` built on the owner's machine would fail, remap or not. Two options remain:

1. **Build `web/dist` only in one fixed environment** (the CI platform), and have CI rebuild and compare. This ties the committed files to the sources. It needs a way to produce and bring back those files, the remap in the build script, and proof first that repeated runner builds match. The floating image is a risk.
2. **Check a recorded hash of the committed files, without rebuilding.** Works whatever machine built them and catches a change to `web/dist` that leaves the record alone. It does not show the files came from the sources: a change to both passes.

Under either option, remapping the Cargo home in `scripts/build.sh` and recommitting `web/dist` removes the home path from the current files (not from history).
