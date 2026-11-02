#!/usr/bin/env bash
# Test stub of acceptance/platform/identity-sessions.sh (fixtures.test.mjs): the probe line and, with
# FORCED_PASSWORD, the forced-change accounts.
set -euo pipefail
[[ -n "${ISSUER_BASE:-}" && -n "${PGHOST:-}" && -n "${ADMIN_PASSWORD:-}" && -n "${COMPOSE:-}" ]] \
  || { echo "stub: set ISSUER_BASE, PGHOST, ADMIN_PASSWORD and COMPOSE" >&2; exit 1; }
echo "PASS   a flagged credential gets credentials_expired at direct login"
if [[ -n "${FORCED_PASSWORD:-}" ]]; then
  echo "FORCED_ISSUER=$ISSUER_BASE/acc-forced"
  echo "FORCED_USERNAME=acc-forced@example.test"
  echo "FORCED_REDIRECT_URI=http://127.0.0.1:53682/acc-forced/auth/callback"
  echo "FORCED_LOCKOUT_ISSUER=$ISSUER_BASE/acc-forced-lockout"
  echo "FORCED_LOCKOUT_USERNAME=acc-forced-lockout@example.test"
  echo "FORCED_LOCKOUT_REDIRECT_URI=http://127.0.0.1:53682/acc-forced-lockout/auth/callback"
fi
