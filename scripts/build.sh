#!/usr/bin/env bash
# Builds the browser client into web/dist. The server embeds those files, so
# a plain `cargo build` or `cargo nextest run` needs no wasm toolchain; run this
# script (and commit web/dist) only when crates/monitor-client or monitor-core
# changes the client.
set -euo pipefail
cd "$(dirname "$0")/.."

want="0.2.129" # the exact wasm-bindgen version pinned in crates/monitor-client/Cargo.toml
have="$(wasm-bindgen --version | awk '{print $2}')"
if [ "$have" != "$want" ]; then
  echo "wasm-bindgen CLI is $have but the crate pins $want; run: cargo install wasm-bindgen-cli --version $want --locked" >&2
  exit 1
fi

cargo build --locked -p monitor-client --target wasm32-unknown-unknown --release
rm -rf web/dist
wasm-bindgen --target web --no-typescript --out-dir web/dist \
  target/wasm32-unknown-unknown/release/monitor_client.wasm
ls -l web/dist
