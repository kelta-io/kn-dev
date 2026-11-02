#!/usr/bin/env bash
# Test stub of kn-dev's scripts/stack-origin.sh (fixtures.test.mjs).
set -euo pipefail
[[ -n "${ADMIN_PASSWORD:-}" && -n "${STACK_ORIGIN:-}" && -n "${ISSUER:-}" ]] \
  || { echo "stack-origin: set ADMIN_PASSWORD, STACK_ORIGIN and ISSUER" >&2; exit 1; }
echo "stack-origin: $STACK_ORIGIN added" >&2
