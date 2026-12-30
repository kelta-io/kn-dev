#!/usr/bin/env bash
# Builds the render probe and vendors it: `../render-probe.wasm` (a core module; the tests make it a
# component) and `../render-probe.wasm.sha256`. Run it after a change to `src/lib.rs` or to the WIT;
# `core_wasm::render::tests::the_render_probe_is_the_vendored_build` checks the digest. Needs the
# `wasm32-unknown-unknown` target of the workspace's toolchain.
set -euo pipefail
cd "$(dirname "$0")"
toolchain="$(sed -n 's/^channel = "\(.*\)"/\1/p' ../../../../../rust-toolchain.toml)"
RUSTFLAGS="--remap-path-prefix=$PWD=render-probe --remap-path-prefix=$HOME=home" \
  cargo "+$toolchain" build --release --locked --target wasm32-unknown-unknown --target-dir target
cp target/wasm32-unknown-unknown/release/core_wasm_render_probe.wasm ../render-probe.wasm
sha256sum ../render-probe.wasm | cut -d' ' -f1 > ../render-probe.wasm.sha256
echo "render-probe.wasm $(cat ../render-probe.wasm.sha256) $(($(wc -c < ../render-probe.wasm))) bytes"
