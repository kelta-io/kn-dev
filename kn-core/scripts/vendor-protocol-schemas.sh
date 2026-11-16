#!/usr/bin/env bash
# Refreshes the kn-protocol schemas kn-core embeds (spec p2/08 → Definition keys added): the schemas
# a JSON field's `schema` names, the config type meta-schema and the canonical test vectors. They
# are copies; kn-protocol is the source. Run it from the repo root after a kn-protocol change, then
# commit the diff with the change that needs it.
#
#   scripts/vendor-protocol-schemas.sh [<kn-protocol checkout>] [<ref>]
#
# Defaults: ../kn-protocol and origin/main (fetched first).
#
# It also copies kn-protocol's published copies of the schemas kn-core generates: every
# config/types/<type>.v1.schema.json, metadata/package.v1.schema.json and
# metadata/field-type.v1.schema.json (spec p2/08 -> Publishing). kn-core's tests compare each
# generated schema with these files, so a generated schema that kn-protocol does not publish fails
# here. KN_UPDATE_DOCS=1 writes the generated files to copy to kn-protocol; land them there first,
# then run this script.
set -euo pipefail

protocol="${1:-../kn-protocol}"
ref="${2:-origin/main}"

# Every vendored file, as a path below kn-protocol's schemas/.
files=(
  ui/component.v1.schema.json
  ui/ui-menu-items.v1.schema.json
  ui/ui-route-target.v1.schema.json
  ui/ui-slot-target.v1.schema.json
  ui/ui-theme-tokens.v1.schema.json
  ui/ui-theme-logo.v1.schema.json
  ui/list-view-columns.v1.schema.json
  ui/list-view-filters.v1.schema.json
  ui/list-view-sort.v1.schema.json
  ui/list-view-modes.v1.schema.json
  ui/view-corpus.v1.json
  metadata/unique-constraints.v1.schema.json
  metadata/picklist-options.v1.schema.json
  metadata/formula.v1.schema.json
  metadata/rollup.v1.schema.json
  metadata/auto-number.v1.schema.json
  settings/definition-schema.v1.schema.json
  config/config-type-schema.v1.schema.json
  metadata/collection-type-schema.v1.schema.json
  config/canonical-vectors.json
  config/20-export-codec-vectors.json
  config/20-sidecar-hash-vectors.json
  config/31-plan-digest-vectors.json
  config/36-bundle-vectors.json
  events/event-types.v1.yaml
  flows/flow-definition.v1.schema.json
  flows/flow-trigger.v1.schema.json
  flows/flow-corpus.v1.json
  flows/flow-run-trigger.v1.schema.json
  flows/flow-run-error.v1.schema.json
  flows/tools/record.create.v1.schema.json
  flows/tools/record.update.v1.schema.json
  flows/tools/record.delete.v1.schema.json
  flows/tools/record.query.v1.schema.json
  flows/tools/record.aggregate.v1.schema.json
  flows/tools/approval.submit.v1.schema.json
  approvals/approval-process.v1.schema.json
  approvals/approval-request.v1.schema.json
  approvals/approval-assignment.v1.schema.json
  flows/flow-layout.v1.schema.json
  flows/flow-signals.v1.schema.json
  catalogs/trigger-types.v1.schema.json
  catalogs/flow-tools.v1.schema.json
  vault/credential-type-schema.v1.schema.json
  vault/envelope-vectors.json
  module/manifest.v2.schema.json
  module/package-document.v1.schema.json
  module/module-version.v1.schema.json
  ui/ui-bundle-manifest.v1.schema.json
  modules/module-plan-vectors.json
  modules/module-settings.v1.schema.json
  modules/tenant-module-plan.v1.schema.json
  ui/ui-manifest.v1.schema.json
  ui/module-surface.v1.schema.json
  ui/component-contract-vectors.json
  ui/component-compat-vectors.json
  ui/isolated-frame-vectors.json
  identity/auth-method-mfa.v1.schema.json
  identity/auth-method-user-types.v1.schema.json
  internal/sign-in-data.v1.schema.json
  internal/message-template-variants.v1.schema.json
)

if [[ "$ref" == origin/* ]]; then
  git -C "$protocol" fetch --quiet origin
fi
git -C "$protocol" rev-parse --verify "$ref^{commit}" >/dev/null

# The published copies of kn-core's generated schemas.
files+=(metadata/package.v1.schema.json metadata/field-type.v1.schema.json)
rm -f schemas/config/types/*.v1.schema.json
while IFS= read -r path; do
  files+=("${path#schemas/}")
done < <(git -C "$protocol" ls-tree --name-only "$ref" schemas/config/types/ | grep '\.v1\.schema\.json$')
# The manifest fixtures (spec p4/01 Annex D): core_modules::manifest's tests run each one.
rm -rf schemas/module/examples
while IFS= read -r path; do
  files+=("${path#schemas/}")
done < <(git -C "$protocol" ls-tree -r --name-only "$ref" schemas/module/examples/)

for file in "${files[@]}"; do
  mkdir -p "schemas/$(dirname "$file")"
  git -C "$protocol" show "$ref:schemas/$file" > "schemas/$file"
done
# The module surface (kn-dev spec p4/08 C12) is kn-protocol's `ui/module-surface.json`, outside
# `schemas/`; the `ui` contributor's plan checks read it, and kn-dev's distribution check compares
# this copy with kn-shell's, byte for byte.
git -C "$protocol" show "$ref:ui/module-surface.json" > schemas/ui/module-surface.json
echo "copied ${#files[@]} files from kn-protocol $(git -C "$protocol" rev-parse --short "$ref")"
