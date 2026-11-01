#!/usr/bin/env bash
# Self-test of the Quality Gate step in rust-ci.yml (spec p1/01, R18 and C20).
# Extracts the step's script from the workflow and runs it against fixture `needs` results.
# Usage: selftest-gate.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../workflows/rust-ci.yml"
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

script=$("${yq[@]}" '.jobs.gate.steps[] | select(.id == "gate") | .run' < "$workflow")
[ -n "$script" ] || { echo "FAIL could not extract the gate step"; exit 1; }

failures=0
check() {
  local name=$1 expected=$2 needs=$3 actual
  if NEEDS=$needs bash -c "$script" > /dev/null 2>&1; then actual=pass; else actual=fail; fi
  if [ "$actual" = "$expected" ]; then
    echo "PASS $name"
  else
    echo "FAIL $name (expected $expected, got $actual)"
    failures=$((failures + 1))
  fi
}

needs() { printf '{"changes":{"result":"%s"},"rust":{"result":"%s"},"wiring":{"result":"%s"}}' "$1" "$2" "$3"; }

check "gate passes when every job passes"        pass "$(needs success success success)"
check "gate passes when jobs skip"               pass "$(needs success skipped skipped)"
check "gate fails when a job fails"              fail "$(needs success failure success)"
check "gate fails when a job is cancelled"       fail "$(needs success success cancelled)"
check "gate fails when change detection fails"   fail "$(needs failure skipped skipped)"

exit $((failures > 0))
