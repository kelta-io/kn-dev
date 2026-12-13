#!/usr/bin/env bash
# Run before every push (kn-dev .claude/docs/ci.md → Before every push): the CI checks that fail
# in seconds but that CI reports only after its 30-minute run. Format, the two wiring greps of
# kn-dev's rust-ci.yml, clippy, and nextest's `fast` profile (.config/nextest.toml): the static
# checks of generated files, snapshots and source scans. No database, NATS or Docker.
#
#   scripts/precheck.sh            # everything
#   PRECHECK_JOBS=4 scripts/precheck.sh
#
# It does not replace the tests of the crates you changed, nor `/verify`.
set -euo pipefail

cd "$(dirname "$0")/.."
jobs=${PRECHECK_JOBS:-8}
failed=()

step() { printf '\n== %s\n' "$1"; }

hint() {
  cat >&2 <<'EOF'

A fast test failed. The usual fixes:
  - generated schemas or docs:  KN_UPDATE_DOCS=1 cargo nextest run --profile fast
                                (then publish changed schemas/ to kn-protocol first)
  - an insta snapshot:          cargo insta review (or INSTA_UPDATE=always), then read the diff
  - field_access::scans::*:     add the new owner or read to crates/core-authz/src/field_access/scans.rs
EOF
}

step "Format"
cargo fmt --all --check || failed+=("fmt: run cargo fmt --all")

step "No self-registration (spec p1/01, C5)"
if git ls-files -- '*.rs' '*Cargo.toml' \
  | xargs grep -nE '#\[ctor|linkme|inventory::submit!|distributed_slice'; then
  failed+=("self-registration: wire services explicitly in main()")
fi

step "Tenant SQL stays in kn-db (spec p1/02, C6)"
if git ls-files -- '*.rs' \
  | xargs grep -HniE 'AssertSqlSafe|set_config|app\.current_tenant_id|app\.current_org_node|set[[:space:]]+(local[[:space:]]+)?role'; then
  failed+=("sql guard: use kn_db's TenantTx/PlatformTx")
fi

step "Clippy"
cargo clippy --workspace --all-targets --locked -j "$jobs" -- -D warnings || failed+=("clippy")

step "Fast tests (nextest profile fast)"
if ! cargo nextest run --workspace --locked --no-tests=fail --profile fast --build-jobs "$jobs"; then
  hint
  failed+=("fast tests")
fi

if [ "${#failed[@]}" -gt 0 ]; then
  printf '\nprecheck failed:\n' >&2
  printf '  - %s\n' "${failed[@]}" >&2
  exit 1
fi
printf '\nprecheck passed.\n'
