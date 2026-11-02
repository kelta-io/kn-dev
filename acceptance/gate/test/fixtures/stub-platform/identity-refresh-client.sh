#!/usr/bin/env bash
# Test stub of acceptance/platform/identity-refresh-client.sh (fixtures.test.mjs).
set -euo pipefail
[[ -n "${PLATFORM_ISSUER:-}" && -n "${PLATFORM_USERNAME:-}" && -n "${PLATFORM_PASSWORD:-}" && -n "${PLATFORM_BASE_URL:-}" ]] \
  || { echo "stub: set PLATFORM_ISSUER, PLATFORM_USERNAME, PLATFORM_PASSWORD and PLATFORM_BASE_URL" >&2; exit 1; }
echo "OIDC_REFRESH_CLIENT_ID=${REFRESH_CLIENT_ID:?}"
echo "OIDC_REFRESH_REDIRECT_URI=http://localhost:5173/${OIDC_ISSUER##*/}/auth/callback"
