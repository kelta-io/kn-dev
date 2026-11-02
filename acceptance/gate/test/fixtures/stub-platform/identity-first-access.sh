#!/usr/bin/env bash
# Test stub of acceptance/platform/identity-first-access.sh (fixtures.test.mjs): no stack, the same
# output. Records the password it was given in STUB_LOG, as the claim would set it.
set -euo pipefail
[[ -n "${OIDC_PASSWORD:-}" ]] || { echo "stub: set OIDC_PASSWORD" >&2; exit 1; }
[[ -n "${COMPOSE:-}" ]] || { echo "stub: set COMPOSE" >&2; exit 1; }
slug="${TENANT_SLUG:-dev}"
printf 'first-access\t%s@example.test\t%s\n' "$slug" "$OIDC_PASSWORD" >>"$STUB_LOG"
echo "OIDC_ISSUER=$STUB_ISSUER_BASE/$slug"
echo "OIDC_USERNAME=$slug@example.test"
