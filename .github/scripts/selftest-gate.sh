#!/usr/bin/env bash
# Self-test of the Quality Gate step in rust-ci.yml (spec p1/01, R18 and C20) and ts-ci.yml
# (spec p1/11, Q15). Extracts each template's step script and runs it against fixture `needs`
# results built from the gate job's own `needs` list.
# Usage: selftest-gate.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

failures=0

# needs_json <result for changes> <result for every other job> [<job>=<result>...]
needs_json() {
  local changes=$1 others=$2 json="{" sep="" job result
  shift 2
  for job in "${jobs[@]}"; do
    if [ "$job" = changes ]; then result=$changes; else result=$others; fi
    for override in "$@"; do
      [ "${override%%=*}" = "$job" ] && result=${override#*=}
    done
    json+="$sep\"$job\":{\"result\":\"$result\"}"
    sep=","
  done
  printf '%s}' "$json"
}

check() {
  local name=$1 expected=$2 needs=$3 actual
  if NEEDS=$needs bash -c "$script" > /dev/null 2>&1; then actual=pass; else actual=fail; fi
  if [ "$actual" = "$expected" ]; then
    echo "PASS $template: $name"
  else
    echo "FAIL $template: $name (expected $expected, got $actual)"
    failures=$((failures + 1))
  fi
}

for template in rust-ci.yml ts-ci.yml; do
  workflow="$here/../workflows/$template"
  script=$("${yq[@]}" '.jobs.gate.steps[] | select(.id == "gate") | .run' < "$workflow")
  [ -n "$script" ] || { echo "FAIL $template: could not extract the gate step"; failures=$((failures + 1)); continue; }
  jobs=()
  while IFS= read -r line; do jobs+=("$line"); done < <("${yq[@]}" '.jobs.gate.needs[]' < "$workflow")
  # The gate must wait for every other job of the template.
  all=()
  while IFS= read -r line; do all+=("$line"); done < <("${yq[@]}" '.jobs | keys | .[] | select(. != "gate")' < "$workflow")
  if [ "$(printf '%s\n' "${jobs[@]}" | sort)" != "$(printf '%s\n' "${all[@]}" | sort)" ]; then
    echo "FAIL $template: the gate needs ${jobs[*]}, the template has ${all[*]}"
    failures=$((failures + 1))
  else
    echo "PASS $template: the gate needs every job"
  fi
  last=${jobs[${#jobs[@]}-1]}

  check "gate passes when every job passes"        pass "$(needs_json success success)"
  check "gate passes when jobs skip"               pass "$(needs_json success skipped)"
  check "gate fails when a job fails"              fail "$(needs_json success success "$last=failure")"
  check "gate fails when a job is cancelled"       fail "$(needs_json success skipped "$last=cancelled")"
  check "gate fails when change detection fails"   fail "$(needs_json failure skipped)"
done

exit $((failures > 0))
