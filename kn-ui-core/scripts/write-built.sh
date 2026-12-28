#!/usr/bin/env bash
# Writes the two committed builds a change to the UI core needs, as CI builds them, so the first
# push passes (kn-dev .claude/docs/ci.md → Before every push): @kn/ui-core's WASM
# (kn-sdk-web/packages/ui-core/wasm/, built in Docker by build-wasm-linux.sh and verified by
# ui-core-wasm-proof.mjs) and the MCP view app that inlines it (@kn/mcp-view's built/ and
# kn-protocol/ui/mcp-view/: catalog.json, and kn-mcp's core-catalog.json and core-requests.json,
# kn-dev spec p8/37). A build equal to the committed one leaves its files alone,
# so only a real change shows in `git status`.
#
#   kn-ui-core/scripts/write-built.sh          # Docker, Node and pnpm; wasm-bindgen 0.2.130 on PATH
#
# Run it after a change to kn-ui-core, to what it depends on (core-views, core-formula,
# kn-rich-text, the render fixtures, the icon set, Cargo.lock) or to what the view app bundles.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
if [ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen 0.2.130" ]; then
  echo "write-built.sh: the proof records wasm-bindgen's version; cargo install wasm-bindgen-cli@0.2.130" >&2
  exit 1
fi

out=target/ui-core-wasm-linux
committed=kn-sdk-web/packages/ui-core/wasm
files=(kn_ui_core_wasm.d.ts kn_ui_core_wasm.js kn_ui_core_wasm_bg.wasm kn_ui_core_wasm_bg.wasm.d.ts)
rm -rf "$out"
kn-ui-core/scripts/build-wasm-linux.sh "$out"
node kn-ui-core/scripts/ui-core-wasm-proof.mjs "$out" "$(git rev-parse HEAD)"
same=1
for f in "${files[@]}"; do cmp -s "$out/$f" "$committed/$f" || same=0; done
if [ "$same" = 1 ]; then
  echo "The UI core WASM is the committed one."
  # The manifest also counts the fixtures and steps, which move without the bytes.
  cp "$out/manifest.json" "$committed/manifest.json"
else
  for f in "${files[@]}" manifest.json; do cp "$out/$f" "$committed/$f"; done
  echo "Wrote $committed/."
fi

if pnpm --filter @kn/mcp-view run check >/dev/null 2>&1; then
  echo "The MCP view app is the committed one."
else
  pnpm --filter @kn/mcp-view build
fi
git status --short -- "$committed" kn-sdk-web/packages/mcp-view/built kn-protocol/ui/mcp-view
