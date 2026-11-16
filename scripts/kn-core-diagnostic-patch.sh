#!/usr/bin/env bash
# Collects what a kn-core diagnostic run generated into <dir>, for review: the patch over kn-core's
# schemas, docs and crates and kn-protocol's schemas (its generators write there, spec ops/monorepo
# D6), the status, the commit, kn-core's schemas whole (new files are not in a diff) and every
# insta snapshot. Used by kn-core-generated-contracts.yml and kn-core-postgres-diagnostics.yml.
set -uo pipefail
out=${1:?usage: $0 <dir>}
mkdir -p "$out"
git diff --binary -- kn-core/schemas kn-core/docs kn-core/crates kn-protocol/schemas > "$out/generated.patch"
git status --short > "$out/status.txt"
git rev-parse HEAD > "$out/source-commit.txt"
cp -R kn-core/schemas "$out/kn-core-schemas"
find kn-core/crates -type f \( -name '*.snap' -o -name '*.snap.new' \) -print0 |
  while IFS= read -r -d '' snapshot; do
    mkdir -p "$out/$(dirname "$snapshot")"
    cp "$snapshot" "$out/$snapshot"
  done
