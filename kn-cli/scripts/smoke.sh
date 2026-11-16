#!/bin/sh
# The binary smoke (spec p5/19 C21): `version`, `auth status` with no profile, and `api` with no
# session, against one built binary. Usage: scripts/smoke.sh <binary> [<expected target>]
# The binary runs with a fresh config directory and no request leaves it; CI runs this script for
# linux-arm64 inside an arm64 container under QEMU.
set -eu

bin=$1
expect_target=${2:-}
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

kelta() {
  env -i PATH=/usr/bin:/bin HOME="$dir" KN_CONFIG_DIR="$dir/config" KN_UPDATE_CHECK=0 KN_CREDENTIAL_STORE=file \
    "$bin" "$@"
}

fail() {
  echo "smoke: $*" >&2
  exit 1
}

out=$(kelta version --output json) || fail "version exited $?"
echo "$out" | grep -q '"version":' || fail "version printed $out"
echo "$out" | grep -q '"commit":' || fail "version printed $out"
if [ -n "$expect_target" ]; then
  echo "$out" | grep -Eq "\"target\": *\"$expect_target\"" || fail "version's target is not $expect_target: $out"
fi
kelta --version >/dev/null || fail "--version exited $?"

set +e
kelta auth status --output json >/dev/null 2>"$dir/status.err"
code=$?
set -e
[ "$code" = 3 ] || fail "auth status with no profile exited $code, not 3: $(cat "$dir/status.err")"
grep -q '"AUTH_REQUIRED"' "$dir/status.err" || fail "auth status: $(cat "$dir/status.err")"

set +e
kelta api GET /api/me --output json >/dev/null 2>"$dir/api.err"
code=$?
set -e
[ "$code" = 3 ] || fail "api with no session exited $code, not 3: $(cat "$dir/api.err")"
grep -q '"AUTH_REQUIRED"' "$dir/api.err" || fail "api: $(cat "$dir/api.err")"
[ ! -e "$dir/config/credentials" ] || fail "a credential directory was created"

echo "smoke: $bin ok"
