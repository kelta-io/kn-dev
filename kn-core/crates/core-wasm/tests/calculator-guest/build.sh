#!/usr/bin/env bash
# Builds the calculator probe and vendors it (kn-dev spec p10/06 R3):
#   `../calculator-probe.wasm`  a core module for `wasm32-unknown-unknown`: it imports `log` only.
#                               The tests make it a component with `wit-component`, as the render
#                               probe (`core_wasm::tests::calculators`).
#   `../calculator-std.wasm`    the same source, feature `clock`, built for `wasm32-wasip2`: a
#                               component whose standard library imports WASI clocks, which the
#                               check refuses.
# Run it after a change to `src/lib.rs` or to the WIT;
# `core_wasm::tests::calculators::the_calculator_probes_are_the_vendored_builds` checks the
# digests. Needs the `wasm32-unknown-unknown` and `wasm32-wasip2` targets of the workspace's
# toolchain.
set -euo pipefail
cd "$(dirname "$0")"
toolchain="$(sed -n 's/^channel = "\(.*\)"/\1/p' ../../../../../rust-toolchain.toml)"
build() {
  RUSTFLAGS="--remap-path-prefix=$PWD=calculator-probe --remap-path-prefix=$HOME=home" \
    cargo "+$toolchain" build --release --locked --target-dir target "$@"
}
build --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/core_wasm_calculator_probe.wasm ../calculator-probe.wasm
build --target wasm32-wasip2 --features clock
cp target/wasm32-wasip2/release/core_wasm_calculator_probe.wasm ../calculator-std.wasm
for name in calculator-probe calculator-std; do
  sha256sum "../$name.wasm" | cut -d' ' -f1 > "../$name.wasm.sha256"
  echo "$name.wasm $(cat "../$name.wasm.sha256") $(($(wc -c < "../$name.wasm"))) bytes"
done
