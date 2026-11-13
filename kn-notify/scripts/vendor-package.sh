#!/usr/bin/env bash
# kn-protocol owns kn-notify's module version (kn-dev spec p4/07 C27): the manifest and the package
# document, vendored byte for byte. Never hand-edit these copies.
set -euo pipefail
protocol="${1:-../kn-protocol}"
ref="${2:-origin/main}"
if [[ "$ref" == origin/* ]]; then git -C "$protocol" fetch --quiet origin; fi
git -C "$protocol" rev-parse --verify "$ref^{commit}" >/dev/null
mkdir -p crates/kn-notify/module
for file in kn-module.json kn-package.json; do
  git -C "$protocol" show "$ref:modules/kn-notify/$file" > "crates/kn-notify/module/$file"
done
git -C "$protocol" rev-parse "$ref^{commit}" > crates/kn-notify/module/SOURCE
