# Dependencies

| Name | Version | Kind | Registry | Last release | Why |
|---|---|---|---|---|---|
| proptest | 1.12 | dev-dependency (monitor-core, monitor-server) | https://crates.io/crates/proptest (repo https://github.com/proptest-rs/proptest) | 2026-10-10 | Property tests for the event model (T1), the redactor (T3) and later pure logic |
| cargo-audit | 0.23.0 | CI tool (not a crate dependency) | https://crates.io/crates/cargo-audit | 2026-11-10 | Advisory scan in CI before PR acceptance (T4) |
| cargo-cyclonedx | 0.5.10 | CI tool | https://crates.io/crates/cargo-cyclonedx | 2026-11-06 | SBOM `sbom.cdx.json` per crate, uploaded as artifact (T4) |
| cargo-nextest | 0.9.152 | CI tool | https://crates.io/crates/cargo-nextest | 2026-11-13 | Test runner named in CLAUDE.md (T4) |
| cargo-mutants, cargo-llvm-cov | 27.1.0, 0.9.2 | CI tools (optional, report only) | https://crates.io/crates/cargo-mutants, https://crates.io/crates/cargo-llvm-cov | 2026-06-02, 2026-11-20 | Mutation and coverage reports (T4) |
| actions/checkout | v7.0.1 (SHA 3d3c42e) | GitHub Action, SHA-pinned | https://github.com/actions/checkout | 2026-07-20 | Check out the repo in CI (T4) |
| actions/upload-artifact | v7.0.2 (SHA cf430e0) | GitHub Action, SHA-pinned | https://github.com/actions/upload-artifact | 2026-10-07 | Upload SBOM and reports (T4) |
| taiki-e/install-action | v2.90.12 (SHA 43dc658) | GitHub Action, SHA-pinned | https://github.com/taiki-e/install-action | 2026-12-01 | Install the cargo tools above (T4) |
| dtolnay/rust-toolchain | stable branch (SHA 3900882) | GitHub Action, SHA-pinned; no release tags | https://github.com/dtolnay/rust-toolchain | 2026-11-15 | Install Rust 1.97.0 with clippy, rustfmt, wasm target (T4) |
| subtle | 2.6 (2.6.1) | dependency (monitor-server) | https://crates.io/crates/subtle (repo https://github.com/dalek-cryptography/subtle) | 2024-06-24 | Constant-time token and launch code comparison (T10). Stable, feature-complete crate from the dalek-cryptography project; the old release date reflects maturity, not abandonment |
| getrandom | 0.4 (0.4.3) | dependency (monitor-server) | https://crates.io/crates/getrandom (repo https://github.com/rust-random/getrandom) | 2026-06-17 | OS RNG for the browser token and launch code (T10). Already in Cargo.lock through proptest |
