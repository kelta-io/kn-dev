#!/usr/bin/env bash
# Copy kn-shell's setup copy into core's package (spec p2/41 → Copy, Source of the seed).
#
#   scripts/vendor-ui-messages.sh [<kn-shell checkout>]   (default ../kn-shell)
#
# 1. `metadata/ui-messages.en.json` becomes a byte-for-byte copy of kn-shell's
#    `mfe/setup/messages/en.json` (kn-dev's `distribution.py check` compares the two). It sits
#    outside `metadata/system/`, so the package never reads it.
# 2. `metadata/system/records/ui-messages.json` is generated from that copy: one row per key, in
#    key order, locale `en`, area `setup`. `core_model::package`'s test checks the two agree.
set -euo pipefail
cd "$(dirname "$0")/.."
shell="${1:-../kn-shell}"
source_file="$shell/mfe/setup/messages/en.json"
copy=metadata/ui-messages.en.json
records=metadata/system/records/ui-messages.json
if [[ "$(realpath "$source_file")" != "$(realpath "$copy" 2>/dev/null || true)" ]]; then
  cp "$source_file" "$copy"
fi
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
{
  printf '{\n  "collection": "ui-messages",\n  "records": [\n'
  jq -c 'to_entries | sort_by(.key)[] | {key: .key, locale: "en", area: "setup", text: .value}' "$copy" \
    | sed -e 's/^/    /' -e '$!s/$/,/'
  printf '  ]\n}\n'
} > "$tmp"
mv "$tmp" "$records"
trap - EXIT
echo "vendored $(jq 'length' "$copy") messages from $source_file"
