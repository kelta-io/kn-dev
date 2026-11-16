#!/usr/bin/env bash
# Vendors kn-protocol's WIT package `kn:extension` and its check vectors (kn-dev spec p4/11), byte
# for byte, into `crates/core-wasm/wit/`. `core_wasm::check` reads the WIT as the world's types,
# and its tests run every vector.
#
#   scripts/vendor-wit.sh [<kn-protocol checkout>] [<ref>]   # default ../kn-protocol origin/main
set -euo pipefail

protocol="${1:-../kn-protocol}"
ref="${2:-origin/main}"
dest="crates/core-wasm/wit"

if [[ "$ref" == origin/* ]]; then
  git -C "$protocol" fetch --quiet origin
fi
commit="$(git -C "$protocol" rev-parse --verify "$ref^{commit}")"

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
git -C "$protocol" archive "$commit" wit/kn-extension wit/vectors | tar -x -C "$stage"
rm -rf "$dest"
mkdir -p "$(dirname "$dest")"
cp -R "$stage/wit" "$dest"
chmod -R u=rwX,go=rX "$dest"
printf '%s\n' "$commit" > "$dest/KN_PROTOCOL_COMMIT"
echo "copied wit/ from kn-protocol ${commit:0:7}"
