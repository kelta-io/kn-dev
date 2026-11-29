#!/usr/bin/env bash
# The UI core for Apple (kn-dev spec p8/02 R4, R5): `KnUiCore.xcframework` and its Swift bindings,
# built from this checkout, so one commit is one version. Usage, from anywhere:
#
#   kn-apple/scripts/build-core.sh            # every slice: iOS, the iOS simulator and macOS (both
#                                             # simulator and Mac slices are arm64 + x86_64, as a
#                                             # generic destination builds both)
#   kn-apple/scripts/build-core.sh --host     # this Mac's slice only, for a quick `swift test`
#
# Outputs (never committed, kn-apple/.gitignore): kn-apple/KnUiCore.xcframework and
# kn-apple/Generated/KeltaCore/kn_ui_core_ffi.swift. The Rust toolchain is the workspace's pinned
# one; the Apple targets are added here, as the WASM build adds its own, so no Linux job downloads
# them. The Xcode in use must be the one kn-apple/.xcode-version pins, unless KN_APPLE_ANY_XCODE=1.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
apple="$root/kn-apple"
cd "$root"

host_only=0
if [[ "${1:-}" == "--host" ]]; then
  host_only=1
fi

pinned="$(tr -d '[:space:]' <"$apple/.xcode-version")"
actual="$(xcodebuild -version | awk 'NR == 1 { print $2 }')"
if [[ "$actual" != "$pinned" && "${KN_APPLE_ANY_XCODE:-0}" != "1" ]]; then
  echo "build-core: Xcode $actual is selected; kn-apple/.xcode-version pins $pinned (KN_APPLE_ANY_XCODE=1 to build anyway)" >&2
  exit 1
fi

if [[ $host_only == 1 ]]; then
  case "$(uname -m)" in
    arm64) targets=(aarch64-apple-darwin) ;;
    x86_64) targets=(x86_64-apple-darwin) ;;
    *) echo "build-core: unknown host $(uname -m)" >&2; exit 1 ;;
  esac
else
  targets=(aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-apple-darwin x86_64-apple-darwin)
fi
rustup target add "${targets[@]}" >/dev/null

# The panic locations name source paths: the cargo home and the checkout reach no binary.
registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"
export RUSTFLAGS="--remap-path-prefix=${registry}=/cargo/registry/src --remap-path-prefix=${root}=/kn-dev"
export IPHONEOS_DEPLOYMENT_TARGET=26.0
export MACOSX_DEPLOYMENT_TARGET=26.0

for target in "${targets[@]}"; do
  cargo build --locked --release -p kn-ui-core-ffi --lib --target "$target"
done

work="$root/target/kn-apple-core"
rm -rf "$work" && mkdir -p "$work/headers"

# The bindings come from the library they bind: uniffi's library mode reads its metadata, so a
# binding and a framework from different builds cannot meet (R4).
first="target/${targets[0]}/release/libkn_ui_core_ffi.a"
cargo run --locked --quiet -p kn-ui-core-ffi --features bindgen --bin uniffi-bindgen -- \
  generate --library "$first" --language swift --out-dir "$work/swift"
cp "$work/swift/kn_ui_core_ffiFFI.h" "$work/headers/"
cp "$work/swift/kn_ui_core_ffiFFI.modulemap" "$work/headers/module.modulemap"

slices=()
lib() { echo "target/$1/release/libkn_ui_core_ffi.a"; }
if [[ $host_only == 1 ]]; then
  slices+=(-library "$(lib "${targets[0]}")" -headers "$work/headers")
else
  mkdir -p "$work/macos" "$work/sim"
  lipo -create "$(lib aarch64-apple-darwin)" "$(lib x86_64-apple-darwin)" -output "$work/macos/libkn_ui_core_ffi.a"
  slices+=(-library "$(lib aarch64-apple-ios)" -headers "$work/headers")
  lipo -create "$(lib aarch64-apple-ios-sim)" "$(lib x86_64-apple-ios)" -output "$work/sim/libkn_ui_core_ffi.a"
  slices+=(-library "$work/sim/libkn_ui_core_ffi.a" -headers "$work/headers")
  slices+=(-library "$work/macos/libkn_ui_core_ffi.a" -headers "$work/headers")
fi

rm -rf "$apple/KnUiCore.xcframework"
xcodebuild -create-xcframework "${slices[@]}" -output "$apple/KnUiCore.xcframework" >/dev/null
mkdir -p "$apple/Generated/KeltaCore"
cp "$work/swift/kn_ui_core_ffi.swift" "$apple/Generated/KeltaCore/kn_ui_core_ffi.swift"
echo "build-core: kn-apple/KnUiCore.xcframework (${targets[*]}) and Generated/KeltaCore"
