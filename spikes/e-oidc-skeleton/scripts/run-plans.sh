#!/usr/bin/env bash
# Runs the OIDF plans against the provider with the suite's own runner (scripts/run-test-plan.py),
# inside a throwaway container on the suite's network. Results go to out/<plan>/.
# Usage: scripts/run-plans.sh [basic|config|all]   (default all)
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SUITE="$HERE/ext/conformance-suite"
WHICH="${1:-all}"
docker image inspect kn-spike-e-runner >/dev/null 2>&1 || docker build -q -t kn-spike-e-runner "$SUITE/test" >/dev/null

run() { # name plan [expected-skips file in suite/]
  local name="$1" plan="$2" skips=()
  [[ -n "${3:-}" ]] && skips=(--expected-skips-file "/cfg/$3")
  mkdir -p "$HERE/out/$name"
  docker run --rm --name "kn-spike-e-runner-$name" --network kn-spike-e_default \
    -v "$SUITE:/conformance-suite:ro" -v "$HERE/suite:/cfg:ro" -v "$HERE/out/$name:/export" \
    -e CONFORMANCE_SERVER=https://localhost.emobix.co.uk:8443/ \
    -e CONFORMANCE_SERVER_MTLS=https://localhost.emobix.co.uk:8444/ \
    -e CONFORMANCE_DEV_MODE=1 \
    -w /conformance-suite/scripts kn-spike-e-runner \
    python3 run-test-plan.py --export-dir /export --verbose \
      "${skips[@]}" "$plan" /cfg/oidcc-plan-config.json \
    2>&1 | tee "$HERE/out/$name/run.log" || echo "runner exit status for $name: $?"
  # HTML export (the suite UI's "download all logs as HTML") and a JSON summary.
  local plan_id
  plan_id="$(sed -n 's/.*Created test plan, new id: \([A-Za-z0-9]*\).*/\1/p' "$HERE/out/$name/run.log" | head -1)"
  curl -sk -o "$HERE/out/$name/$name-plan-$plan_id-html.zip" "https://127.0.0.1:8443/api/plan/exporthtml/$plan_id"
  python3 -I "$HERE/scripts/summarize.py" "$plan_id" "$HERE/out/$name/summary.json"
}

case "$WHICH" in
  basic|all) run basic "oidcc-basic-certification-test-plan[server_metadata=discovery][client_registration=static_client]" expected-skips.json ;;&
  config|all) run config "oidcc-config-certification-test-plan" ;;
esac
