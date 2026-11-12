#!/usr/bin/env bash
# Vendors the distribution's module seed (kn-dev spec p4/01 C21) from kn-protocol: `modules/index.json`
# and each listed module's `kn-module.json` and `kn-package.json`, byte for byte, into
# `metadata/modules/`. The build embeds that directory (crates/core-modules/build.rs); its tests check
# the manifests pin the package documents.
#
#   scripts/vendor-modules.sh [<kn-protocol checkout>] [<ref>]   # default ../kn-protocol origin/main
set -euo pipefail

protocol="${1:-../kn-protocol}"
ref="${2:-origin/main}"
dest="metadata/modules"

if [[ "$ref" == origin/* ]]; then
  git -C "$protocol" fetch --quiet origin
fi
git -C "$protocol" rev-parse --verify "$ref^{commit}" >/dev/null

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
git -C "$protocol" show "$ref:modules/index.json" > "$stage/index.json"
mapfile -t ids < <(jq -r '.modules[]' "$stage/index.json")
for id in "${ids[@]}"; do
  if [[ ! "$id" =~ ^[a-z][a-z0-9-]{1,62}$ ]]; then
    echo "modules/index.json: '$id' is not a module id" >&2
    exit 1
  fi
  mkdir -p "$stage/$id"
  for file in kn-module.json kn-package.json; do
    git -C "$protocol" show "$ref:modules/$id/$file" > "$stage/$id/$file"
  done
done
rm -rf "$dest"
mkdir -p "$(dirname "$dest")"
cp -R "$stage" "$dest"
chmod -R u=rwX,go=rX "$dest"
echo "copied ${#ids[@]} modules from kn-protocol $(git -C "$protocol" rev-parse --short "$ref")"
