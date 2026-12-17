#!/usr/bin/env bash
# Builds the probe guest and vendors it: `../probe.wasm` and `../probe.wasm.sha256`. Run it after a
# change to `src/lib.rs` or to the WIT; `core_wasm::tests::the_probe_is_the_vendored_build` checks
# the digest. Needs the `wasm32-wasip2` target of the workspace's toolchain.
set -euo pipefail
cd "$(dirname "$0")"
toolchain="$(sed -n 's/^channel = "\(.*\)"/\1/p' ../../../../../rust-toolchain.toml)"
RUSTFLAGS="--remap-path-prefix=$PWD=probe --remap-path-prefix=$HOME=home" \
  cargo "+$toolchain" build --release --locked --target wasm32-wasip2 --target-dir target
cp target/wasm32-wasip2/release/core_wasm_probe.wasm ../probe.wasm
sha256sum ../probe.wasm | cut -d' ' -f1 > ../probe.wasm.sha256
echo "probe.wasm $(cat ../probe.wasm.sha256) $(wc -c < ../probe.wasm | tr -d ' ') bytes"
