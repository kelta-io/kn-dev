#!/usr/bin/env bash
# The UI core's WASM (kn-dev spec p2/46 R4): the one build CI's `UI core WASM` job and a developer
# run, so the bytes agree. Usage: kn-ui-core/scripts/build-wasm.sh <out dir>, from the kn-dev root,
# with wasm-bindgen 0.2.130 on PATH. Registry paths in panic locations are remapped, so the
# cargo home does not reach the module. Only a Linux x86_64 build has CI's bytes (Cargo hashes the
# host triple into every crate's symbols): on another host, `build-wasm-linux.sh` runs this script
# in a pinned linux/amd64 container (kn-ui-core/CLAUDE.md → The WASM rebuild). The `name`
# section (function names for stack traces, as large as the code itself) is removed: R56's budget
# is for what runs.
set -euo pipefail
out="${1:?usage: build-wasm.sh <out dir>}"
registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"
export RUSTFLAGS="--remap-path-prefix=${registry}=/cargo/registry/src"
rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true
cargo build --locked --profile ui-wasm -p kn-ui-core-wasm --target wasm32-unknown-unknown
rm -rf "$out" && mkdir -p "$out"
wasm-bindgen "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/ui-wasm/kn_ui_core_wasm.wasm" \
  --target web --remove-name-section --out-dir "$out" --out-name kn_ui_core_wasm
