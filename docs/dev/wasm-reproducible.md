# Is the client wasm byte-reproducible? (T66 spike)

Measured 04/12/2026 at source commit 6114cce. Placeholders: `<home>`, `<other-home>`.

## Answer

- Owner machine against CI runner: **unknown**. No CI-runner hash exists (see below).
- On one macOS host: **not reproducible as `scripts/build.sh` stands** if the Cargo home differs. **Reproducible** with the Cargo home remapped to a fixed name.

## Pins

| Item | Value | Where pinned |
|---|---|---|
| rustc / cargo | 1.97.0 (rustc 2d8144b78, LLVM 22.1.6) | `rust-toolchain.toml`, `ci.yml` |
| Target | wasm32-unknown-unknown, `--release`, no profile overrides | `scripts/build.sh` |
| wasm-bindgen library / CLI | 0.2.129 / 0.2.129 | client `Cargo.toml` / checked by `build.sh` |
| Dependencies | `--locked`, Cargo.lock SHA-256 `6b6c148617508f375691f03aa9c07a721526c36a0f3d44e414629a6089aab902` | `Cargo.lock` |
| wasm-opt, `.cargo/config`, `RUSTFLAGS` | none used | |
| `rust-src` component | not installed on the measured host | not pinned |
| Local host | macOS 27.2.1, arm64 (aarch64-apple-darwin) | |
| CI runner | `ubuntu-latest` (floating image), x86_64 | `ci.yml` |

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

## Cause of the difference

- The compiler embeds absolute source paths of registry dependencies in the wasm (16 path strings), apparently for panic locations. The paths start with the Cargo home, so they carry the user name. A different path length also changes the file size.
- Builds 1 and 2 differ only through this: build 3 reproduces build 1 exactly.
- The committed wasm was built with a Cargo home under a **different home directory** from the one used for these measurements, and it embeds that directory, user name included. This is a disclosure in a tracked file, not only a reproducibility problem.
- Not causes here: the target directory, the workspace location (its crates embed as relative `crates/...` paths) and the standard library (`/rustc/<commit>/...` and `/rust/deps/...`, no local path).

## Not verified

- macOS arm64 against Linux x86_64 hosts. Only one host was available.
- A host with `rust-src` installed. The compiler may then embed local sysroot paths for the standard library; a second remap would be needed.
- A runner-built wasm-bindgen CLI against the local one (same version, different host binary).

## Why there is no CI-runner hash

- `ci.yml` never builds the release client. Its only wasm32 step is `cargo clippy`. It installs no wasm-bindgen CLI and uploads no wasm. No past run can hold the hash.
- `gh` on the measured host is not authenticated, so run information was not read.
- Getting the hash needs a CI change and a push, both of which need the owner's approval.

## Steps to get it (owner approval needed)

1. Add these temporary steps to the `rust` job, after the toolchain step:

```yaml
      - run: cargo install wasm-bindgen-cli --version 0.2.129 --locked
      - run: |
          rustc -vV
          RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
            cargo build --locked -p monitor-client --target wasm32-unknown-unknown --release --target-dir "$RUNNER_TEMP/wasm"
          wasm-bindgen --target web --no-typescript --out-dir "$RUNNER_TEMP/dist" \
            "$RUNNER_TEMP/wasm/wasm32-unknown-unknown/release/monitor_client.wasm"
          sha256sum "$RUNNER_TEMP"/dist/*
```

2. Push the branch and let the run finish. Read the step log in the Actions page, or `gh run view <run-id> --log` after `gh auth login`.
3. Compare with build 5 and the JS hash above. If client sources or the lock file changed since 6114cce, first rebuild locally with the same `RUSTFLAGS` and compare with that.
4. Remove the temporary steps, or keep them as the base of T68.

The `RUSTFLAGS` line and the `wasm-bindgen` call were run locally (with `--offline`, scratch directories) and gave build 5. The workflow YAML itself has not been run.

## For T68

- Any byte comparison needs the remap in `scripts/build.sh` first, then a rebuilt and recommitted `web/dist`. Without it, CI can never match a developer build.
- If the runner hash equals build 5, CI can rebuild and compare with the committed files. If it differs, record the cause before choosing: the options are building `web/dist` only in one fixed environment, or checking a recorded hash instead of rebuilding.
