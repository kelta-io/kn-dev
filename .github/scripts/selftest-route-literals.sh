#!/usr/bin/env bash
# Self-test of the TypeScript job's route-literal check in ts-ci.yml (spec p1/11, Router →
# Links: pages link by route name, never by a path literal). Extracts the step's script and runs
# it against fixture trees.
# Usage: selftest-route-literals.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../workflows/ts-ci.yml"
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

script=$("${yq[@]}" '.jobs.typescript.steps[] | select(.id == "route-literals") | .run' < "$workflow")
[ -n "$script" ] || { echo "FAIL could not extract the route-literals step"; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

failures=0
# check <name> <expected pass|fail> <dirs> <path=content>...
check() {
  local name=$1 expected=$2 dirs=$3 actual tree
  shift 3
  tree=$(mktemp -d "$work/tree.XXXXXX")
  for spec in "$@"; do
    mkdir -p "$tree/$(dirname "${spec%%=*}")"
    printf '%s\n' "${spec#*=}" > "$tree/${spec%%=*}"
  done
  if (cd "$tree" && DIRS=$dirs bash -c "$script") > /dev/null 2>&1; then actual=pass; else actual=fail; fi
  if [ "$actual" = "$expected" ]; then
    echo "PASS $name"
  else
    echo "FAIL $name (expected $expected, got $actual)"
    failures=$((failures + 1))
  fi
}

clean='src/pages/Home.tsx=const go = useRoute("core.app.home"); <Link to={go}>Home</Link>'
check "no dirs: nothing is checked"                 pass ""                 'src/pages/A.tsx=navigate("/x")'
check "route names pass"                            pass "src/pages"        "$clean"
check "navigate with a path literal fails"          fail "src/pages"        "src/pages/A.tsx=navigate('/collections')"
check "a template literal path fails"               fail "src/pages"        'src/pages/A.tsx=navigate(`/${slug}/app`)'
check "Link to= with a path fails"                  fail "src/pages"        'src/pages/A.tsx=<Link to="/setup">Setup</Link>'
check "to={...} with a path fails"                  fail "src/pages"        "src/pages/A.tsx=<Link to={'/setup'}>Setup</Link>"
check "href with a path fails"                      fail "src/pages"        'src/pages/A.tsx=<a href="/app/home">Home</a>'
check "a relative or absolute URL passes"           pass "src/pages"        'src/pages/A.tsx=<a href="https://example.com/x">x</a> <a href="#main">skip</a>'
check "a longer prop name ending in to passes"      pass "src/pages"        'src/pages/A.tsx=<Step goTo="/x" />'
check "test files are not page code"                pass "src/pages"        "src/pages/A.test.tsx=navigate('/x')" "$clean"
check "only the listed dirs are checked"            pass "src/pages"        "src/auth/login.ts=navigate('/x')" "$clean"
check "every listed dir is checked"                 fail "src/pages src/core" "src/core/Wizard.tsx=navigate('/x')" "$clean"
check "a missing dir fails"                         fail "src/nope"         "$clean"

exit $((failures > 0))
