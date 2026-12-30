#!/usr/bin/env bash
# Builds kn's document renderer (kn-dev spec p6/12 C17), reproducibly, into `<out>` (default
# `target/wasm-guests` at the repository root):
#
#   kn-render.wasm          the component of crates/documents-render
#   kn-render.wasm.sha256   its hex digest and a newline
#
# Two builds of one commit give the same bytes, on any Linux x86-64 machine and in any directory
# (another build machine gives other bytes: BUILD.md): every input
# is pinned (the toolchain by rust-toolchain.toml, the crates by crates/documents-render/Cargo.lock)
# and every path that could reach the output is remapped. crates/documents-render/BUILD.md lists
# the inputs; change them there and here together.
#
# Usage: kn-core/scripts/build-renderer.sh [build|vendor|clippy|test] [--out <dir>]
#   build    the component and its digest into <out>
#   vendor   build, then copy both into crates/core-documents/engine/ and write the committed
#            digest crates/documents-render/kn-render.wasm.sha256
#   clippy   lints the guest (for its target and natively) and the build tool, warnings denied
#   test     the guest's native tests, and the build tool's tests against <out>'s component
# Needs: rustup (it installs the pinned toolchain's wasm target), sha256sum.
#
# Environment: KN_RENDER_WORK (the build directory, default target/renderer-build),
# KN_RENDER_HOST_TARGET (the build tool's target directory, default <work>/host: the tool runs on
# this machine and is no part of the guest, so a second build may share it), KN_RENDER_JOBS
# (cargo's -j, default 8).
set -euo pipefail

core="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$core/.." && pwd)"
crate="$core/crates/documents-render"
manifest="$crate/Cargo.toml"
what="build"
out="$repo/target/wasm-guests"
while [ $# -gt 0 ]; do
  case "$1" in
    build | vendor | clippy | test) what="$1" ;;
    --out) out="$2"; shift ;;
    *) echo "usage: $0 [build|vendor|clippy|test] [--out <dir>]" >&2; exit 64 ;;
  esac
  shift
done
mkdir -p "$out"
out="$(cd "$out" && pwd)"
work="${KN_RENDER_WORK:-$repo/target/renderer-build}"
host_target="${KN_RENDER_HOST_TARGET:-$work/host}"
jobs="${KN_RENDER_JOBS:-8}"

toolchain="$(sed -n 's/^channel = "\(.*\)"/\1/p' "$repo/rust-toolchain.toml")"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"

# No path of this machine reaches the guest: the checkout, cargo's home, rustup's home, the build
# directory.
remap="--remap-path-prefix=$repo=/kn-dev --remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$rustup_home=/rustup --remap-path-prefix=$work=/build"

build() {
  rustup target add wasm32-unknown-unknown --toolchain "$toolchain" > /dev/null
  RUSTFLAGS="$remap" cargo "+$toolchain" build --release --locked -j "$jobs" \
    --manifest-path "$manifest" -p documents-render \
    --target wasm32-unknown-unknown --target-dir "$work/guest"
  # The build tool makes the core module a component and refuses any import.
  cargo "+$toolchain" run --release --locked -j "$jobs" --manifest-path "$manifest" \
    -p documents-render-host --target-dir "$host_target" -- \
    "$work/guest/wasm32-unknown-unknown/release/documents_render.wasm" "$out/kn-render.wasm"
  sha256sum "$out/kn-render.wasm" | cut -d' ' -f1 > "$out/kn-render.wasm.sha256"
  echo "kn-render.wasm $(cat "$out/kn-render.wasm.sha256") $(($(wc -c < "$out/kn-render.wasm"))) bytes"
}

vendor() {
  build
  cp "$out/kn-render.wasm" "$out/kn-render.wasm.sha256" "$core/crates/core-documents/engine/"
  cp "$out/kn-render.wasm.sha256" "$crate/kn-render.wasm.sha256"
}

clippy() {
  rustup target add wasm32-unknown-unknown --toolchain "$toolchain" > /dev/null
  cargo "+$toolchain" clippy --release --locked -j "$jobs" --manifest-path "$manifest" -p documents-render \
    --target wasm32-unknown-unknown --target-dir "$work/guest" -- -D warnings
  cargo "+$toolchain" clippy --locked -j "$jobs" --manifest-path "$manifest" --workspace --all-targets \
    --target-dir "$host_target" -- -D warnings
}

test_() {
  cargo "+$toolchain" test --locked -j "$jobs" --manifest-path "$manifest" -p documents-render \
    --target-dir "$host_target"
  KN_RENDER_WASM="$out/kn-render.wasm" cargo "+$toolchain" test --release --locked -j "$jobs" \
    --manifest-path "$manifest" -p documents-render-host --target-dir "$host_target"
}

case "$what" in
  build) build ;;
  vendor) vendor ;;
  clippy) clippy ;;
  test) test_ ;;
esac
