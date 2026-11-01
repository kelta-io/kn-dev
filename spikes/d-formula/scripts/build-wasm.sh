#!/usr/bin/env bash
# Builds the WASM package: release-wasm profile → wasm-bindgen (nodejs + web) → sizes.
# Optional: FEATURES="" for a bare build (no tzdb, no Unicode regex tables, no regex perf).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
FEATURES="${FEATURES-tzdb-bundle,regex-unicode,regex-perf}"
OUT="${OUT:-out/wasm}"
FLAGS=(--no-default-features)
[[ -n "$FEATURES" ]] && FLAGS+=(--features "$FEATURES")
~/.cargo/bin/cargo build -p kn-formula-wasm --target wasm32-unknown-unknown --profile release-wasm "${FLAGS[@]}"
WASM=target/wasm32-unknown-unknown/release-wasm/kn_formula_wasm.wasm
BG=.tools/bin/wasm-bindgen
rm -rf "$OUT" && mkdir -p "$OUT/node" "$OUT/web"
"$BG" --target nodejs --out-dir "$OUT/node" "$WASM"
"$BG" --target web --out-dir "$OUT/web" "$WASM"
if [[ -x harness/node_modules/.bin/wasm-opt ]]; then
  harness/node_modules/.bin/wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals \
    "$OUT/web/kn_formula_wasm_bg.wasm" -o "$OUT/web/kn_formula_wasm_bg.opt.wasm"
fi
for f in "$OUT"/web/*.wasm; do
  printf '%-60s raw %8d B  gzip -9 %8d B\n' "$f" "$(stat -c %s "$f")" "$(gzip -9 -c "$f" | wc -c)"
done
