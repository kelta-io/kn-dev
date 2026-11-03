#!/usr/bin/env bash
# Copy the contract's generated shell catalog into core's record file (spec p2/09).
# Phase 2 pins source commits; tags/releases wait for phase completion.
set -euo pipefail
protocol="${1:-../kn-protocol}"
ref="${2:-origin/main}"
if [[ "$ref" == origin/* ]]; then git -C "$protocol" fetch --quiet origin; fi
catalog_tmp="$(mktemp)"
trap 'rm -f "$catalog_tmp"' EXIT
git -C "$protocol" show "$ref:packages/system-modules/kn-shell/components.json" > "$catalog_tmp"
cp "$catalog_tmp" metadata/system/records/components.json
echo "copied component catalog from kn-protocol $(git -C "$protocol" rev-parse "$ref")"
