#!/usr/bin/env bash
# Vendors the distribution's module seed (kn-dev spec p4/01 C21) from kn-protocol: each module of
# core's own index (`metadata/modules/index.json`) gets its `kn-module.json` and `kn-package.json`,
# byte for byte, into `metadata/modules/`. kn-protocol's `modules/index.json` lists every
# distribution module; core's index lists only those core's `seed-module-registry` registers, so a
# module that registers its own version (kn-dev spec p4/07 C27) is in kn-protocol's index and not
# core's. Each id of core's index must be in kn-protocol's. The build embeds the directory
# (crates/core-modules/build.rs); its tests check the manifests pin the package documents.
# `tests/fixtures/modules/<id>/` holds kn-protocol's files of a module outside core's index that
# tests read as data (a module-owned credential type, its setting definitions); each such directory
# is refreshed too.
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
cp "$dest/index.json" "$stage/index.json"
mapfile -t listed < <(git -C "$protocol" show "$ref:modules/index.json" | jq -r '.modules[]')
mapfile -t ids < <(jq -r '.modules[]' "$stage/index.json")
for id in "${ids[@]}"; do
  if [[ ! "$id" =~ ^[a-z][a-z0-9-]{1,62}$ ]]; then
    echo "$dest/index.json: '$id' is not a module id" >&2
    exit 1
  fi
  if ! printf '%s\n' "${listed[@]}" | grep -qxF "$id"; then
    echo "$dest/index.json: '$id' is not in kn-protocol's modules/index.json" >&2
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
for fixture in tests/fixtures/modules/*/; do
  [[ -d "$fixture" ]] || continue
  id="$(basename "$fixture")"
  for file in kn-module.json kn-package.json; do
    git -C "$protocol" show "$ref:modules/$id/$file" > "$fixture/$file"
  done
done
echo "copied ${#ids[@]} modules from kn-protocol $(git -C "$protocol" rev-parse --short "$ref")"
