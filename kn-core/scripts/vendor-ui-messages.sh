#!/usr/bin/env bash
# Copy kn-shell's setup copy into core's package (spec p2/41 → Copy, Source of the seed).
#
#   scripts/vendor-ui-messages.sh [<kn-shell checkout>]   (default ../kn-shell)
#
# 1. `metadata/ui-messages.en.json` becomes a byte-for-byte copy of kn-shell's
#    `mfe/setup/messages/en.json` (kn-dev's `distribution.py check` compares the two). It sits
#    outside `metadata/system/`, so the package never reads it.
# 2. `metadata/system/records/ui-messages.json` is generated from that copy, area `setup`, and
#    from kn-core's own app copy `metadata/ui-messages.app.en.json`, area `app` (kn-dev spec p3/12:
#    the approvals inbox, record actions, timeline titles and flow launch): one row per key, in
#    key order, locale `en`. `core_model::package`'s test checks they agree.
set -euo pipefail
cd "$(dirname "$0")/.."
shell="${1:-../kn-shell}"
source_file="$shell/mfe/setup/messages/en.json"
copy=metadata/ui-messages.en.json
app_copy=metadata/ui-messages.app.en.json
records=metadata/system/records/ui-messages.json
if [[ "$(realpath "$source_file")" != "$(realpath "$copy" 2>/dev/null || true)" ]]; then
  cp "$source_file" "$copy"
fi
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
{
  printf '{\n  "collection": "ui-messages",\n  "records": [\n'
  jq -c -n --slurpfile setup "$copy" --slurpfile app "$app_copy" \
    '([$setup[0] | to_entries[] | {key, area: "setup", text: .value}]
      + [$app[0] | to_entries[] | {key, area: "app", text: .value}])
     | sort_by(.key)[] | {key, locale: "en", area, text}' \
    | sed -e 's/^/    /' -e '$!s/$/,/'
  printf '  ]\n}\n'
} > "$tmp"
mv "$tmp" "$records"
trap - EXIT
echo "vendored $(jq 'length' "$copy") messages from $source_file and $(jq 'length' "$app_copy") from $app_copy"
