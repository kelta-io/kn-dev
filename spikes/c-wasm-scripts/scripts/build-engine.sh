#!/usr/bin/env bash
# Builds the javy engine modules from runner/core.js + runner/entry-tail.js.
#   build/kn-engine.wasm          static: QuickJS + pre-initialized javy runtime + runner bytecode
#   build/javy-plugin.wasm        the javy default plugin (for the dynamic-linking variant)
#   build/kn-runner-dynamic.wasm  dynamic: runner bytecode only, imports the plugin
set -euo pipefail
SPIKE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JAVY="$SPIKE/tools/javy-v9.1.0/javy"
mkdir -p "$SPIKE/build"
{ printf 'const core = '; cat "$SPIKE/runner/core.js"; printf ';\n'; cat "$SPIKE/runner/entry-tail.js"; } \
  > "$SPIKE/build/entry.js"
"$JAVY" build -J javy-stream-io=y -J text-encoding=y -J event-loop=y -J simd-json-builtins=n -C source=omitted \
  -C deterministic=y "$SPIKE/build/entry.js" -o "$SPIKE/build/kn-engine.wasm"
"$JAVY" emit-plugin -o "$SPIKE/build/javy-plugin.wasm"
"$JAVY" build -C dynamic=y -C plugin="$SPIKE/build/javy-plugin.wasm" -C source=omitted \
  "$SPIKE/build/entry.js" -o "$SPIKE/build/kn-runner-dynamic.wasm" || echo "dynamic build failed" >&2
ls -l "$SPIKE/build/"*.wasm
