#!/usr/bin/env bash
# kn-protocol owns the module settings and route contract. Never hand-edit these copies.
set -euo pipefail
protocol="${1:-../kn-protocol}"
ref="${2:-origin/main}"
if [[ "$ref" == origin/* ]]; then git -C "$protocol" fetch --quiet origin; fi
git -C "$protocol" rev-parse --verify "$ref^{commit}" >/dev/null
for file in package.json platform/setting-definitions.json records/credential-types.json records/job-types.json records/scheduled-jobs.json records/flow-tools.json routes.json; do
  mkdir -p "crates/kn-notify/package/$(dirname "$file")"
  git -C "$protocol" show "$ref:packages/system-modules/kn-notify/$file" > "crates/kn-notify/package/$file"
done
