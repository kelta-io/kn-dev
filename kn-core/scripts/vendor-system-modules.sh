#!/usr/bin/env bash
# Refreshes metadata/system-modules/ from kn-protocol (spec p1/10, spec p1/04 Q5): the system-module
# package files kn-core's migrate applies. They are copies; kn-protocol is the source. Run it from
# the repo root after a kn-protocol change, then commit the diff with the change that needs it.
#
#   scripts/vendor-system-modules.sh [<kn-protocol checkout>] [<ref>]
#
# Defaults: ../kn-protocol and origin/main (fetched first).
set -euo pipefail

protocol="${1:-../kn-protocol}"
ref="${2:-origin/main}"
dest="metadata/system-modules"

# Every vendored file, as <module>/<path below kn-protocol's modules/<module>/package/>.
files=(
  kn-edge/package.json
  kn-edge/routes.json
  kn-edge/route-policies.cedar
  kn-edge/platform/setting-definitions.json
  kn-identity/package.json
  kn-identity/routes.json
  kn-identity/platform/setting-definitions.json
  kn-notify/package.json
  kn-notify/routes.json
  kn-notify/platform/setting-definitions.json
  kn-notify/collections/message-templates.json
  kn-notify/records/activity-sources.json
  kn-notify/records/credential-types.json
  kn-notify/records/flow-tools.json
  kn-notify/records/job-types.json
  kn-notify/records/message-templates.json
  kn-notify/records/permissions.json
  kn-notify/records/profile-system-permissions.json
  kn-notify/records/scheduled-jobs.json
  kn-shell/package.json
  kn-shell/routes.json
)

if [[ "$ref" == origin/* ]]; then
  git -C "$protocol" fetch --quiet origin
fi
git -C "$protocol" rev-parse --verify "$ref^{commit}" >/dev/null
for file in "${files[@]}"; do
  mkdir -p "$dest/$(dirname "$file")"
  git -C "$protocol" show "$ref:modules/${file%%/*}/package/${file#*/}" > "$dest/$file"
done
echo "copied ${#files[@]} files from kn-protocol $(git -C "$protocol" rev-parse --short "$ref")"
