#!/usr/bin/env bash
# Local test databases, the same ones CI gives `postgres: true` repos: runs the `postgres` and
# `postgres-stop` steps of .github/workflows/rust-ci.yml on this machine's Docker, so there is
# one definition of the test cluster (spec p1/02 §6).
#
#   eval "$(~/GitHub/kn-dev/scripts/test-db.sh up)"   # starts it; exports DATABASE_URL, PGBOUNCER_URL, SQLX_OFFLINE
#   ~/GitHub/kn-dev/scripts/test-db.sh down           # removes it
#
# Each checkout has its own cluster, so sessions in different checkouts or worktrees never touch
# each other's: `up` replaces only this checkout's running cluster, and `down` removes only it.
# The checkout is the one you run from (the git top level, else the current directory), not
# kn-dev's. Two sessions in one checkout each set their own KN_TEST_DB_KEY, any string, on `up`
# and `down`; it replaces the checkout as the key.
#
# Needs docker and yq (mikefarah, v4).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../.github/workflows/rust-ci.yml"
key=${KN_TEST_DB_KEY:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}
state="${XDG_RUNTIME_DIR:-/tmp}/kn-test-db.$(printf '%s' "$key" | sha256sum | cut -c1-16).id"

step() { yq ".jobs.rust.steps[] | select(.id == \"$1\") | .run" < "$workflow"; }

down() {
  [ -f "$state" ] || return 0
  ID=$(cat "$state") bash -c "$(step postgres-stop)" >&2
  rm -f "$state"
}

case "${1:-}" in
  up)
    down
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    POSTGRES_IMAGE=$(yq '.env.POSTGRES_IMAGE' < "$workflow") \
    PGBOUNCER_IMAGE=$(yq '.env.PGBOUNCER_IMAGE' < "$workflow") \
    GITHUB_OUTPUT="$work/output" GITHUB_ENV="$work/env" \
      bash -c "$(step postgres)" >&2
    sed -n 's/^id=//p' "$work/output" > "$state"
    sed 's/^/export /' "$work/env"
    ;;
  down) down ;;
  *)
    echo "usage: $0 up|down" >&2
    exit 2
    ;;
esac
