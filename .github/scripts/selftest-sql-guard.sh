#!/usr/bin/env bash
# Self-test of the Wiring job's tenant SQL guard in rust-ci.yml (spec p1/02, C6).
# Extracts the step's script from the workflow and runs it against fixture repositories.
# Usage: selftest-sql-guard.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../workflows/rust-ci.yml"
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

script=$("${yq[@]}" '.jobs.wiring.steps[] | select(.id == "sql-guard") | .run' < "$workflow")
[ -n "$script" ] || { echo "FAIL could not extract the sql-guard step"; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

failures=0
# check <name> <expected pass|fail> <allow> <path=content>...
check() {
  local name=$1 expected=$2 allow=$3 actual repo
  shift 3
  repo=$(mktemp -d "$work/repo.XXXXXX")
  git -C "$repo" init -q
  for spec in "$@"; do
    mkdir -p "$repo/$(dirname "${spec%%=*}")"
    printf '%s\n' "${spec#*=}" > "$repo/${spec%%=*}"
  done
  git -C "$repo" add -A
  if (cd "$repo" && ALLOW=$allow bash -c "$script") > /dev/null 2>&1; then actual=pass; else actual=fail; fi
  if [ "$actual" = "$expected" ]; then
    echo "PASS $name"
  else
    echo "FAIL $name (expected $expected, got $actual)"
    failures=$((failures + 1))
  fi
}

clean='src/lib.rs=pub fn f() {}'
check "clean repo passes"                               pass ""            "$clean"
check "AssertSqlSafe outside the allowed crate fails"   fail ""            'src/lib.rs=let q = AssertSqlSafe(sql);'
check "set_config outside the allowed crate fails"      fail "crates/kn-db" 'crates/x/src/lib.rs=SELECT set_config(1)'
check "the binding name outside the crate fails"        fail ""            'src/lib.rs=// app.current_tenant_id'
check "SET ROLE in any case fails"                      fail ""            'src/lib.rs="set  local role kn_platform"'
check "RESET ROLE fails"                                fail ""            'src/lib.rs="RESET ROLE"'
check "everything is allowed inside the allowed crate"  pass "crates/kn-db" 'crates/kn-db/src/tx.rs=AssertSqlSafe set_config app.current_tenant_id SET LOCAL ROLE'
check "a trailing slash in the input is accepted"       pass "crates/kn-db/" 'crates/kn-db/src/tx.rs=SET ROLE kn_platform'
check "a sibling with the same prefix is not allowed"   fail "crates/kn-db" 'crates/kn-db-extra/src/lib.rs=SET ROLE kn_platform'
check "migrations may read the binding"                 pass ""            'migrations/0001_core.sql=current_setting('"'"'app.current_tenant_id'"'"', true)' "$clean"

exit $((failures > 0))
