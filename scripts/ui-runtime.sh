#!/usr/bin/env bash
# shellcheck disable=SC2016 # the '$…' in single quotes are the runner container's shell's
# Runs one part of acceptance/ui-runtime against one commit's `kn` and `kn-shell` images, on a fresh
# all-in-one stack of its own, and fails unless each case ran and passed. nightly.yml's `UI runtime`
# jobs run every part (.claude/docs/ci.md). It is no gate: it reads no distribution.yaml and writes
# no evidence.
#
#   KN_IMAGE=<image> KN_SHELL_IMAGE=<image> scripts/ui-runtime.sh <part>
#
#   suite-<i>of<n>   shard i of n (whole files) of every case the setup part does not run
#   setup            the cases that rewrite tenant-wide rows, as in the gate lists each in a pass of
#                    its own: P2.41 (the setup rows), then UI portability (a platform setting)
#
# Parts share nothing, so they may run at the same time. One worker each: the cases of a part write
# one tenant (acceptance/ui-runtime/playwright.config.ts).
#
# It is built from the gate's parts (scripts/gate.sh, .claude/docs/gate.md): the gate's runner image
# on the stack's network, its loopback to the edge, fixtures.sh, env.sh kn-ui-runtime and
# scan-secrets.sh. The stack is the slim one the suite needs (STACK, below), so fixtures.sh runs
# through Phase 6 (kn-files' store) without waiting for the module services and stand-ins of
# phases 4 and 5: no case here calls them. Nothing binds a file of this checkout: on a homelab
# runner the Docker daemon cannot see it.
#
# Environment:
#   KN_IMAGE, KN_SHELL_IMAGE  required. The images under test, present in the daemon or pullable.
#   KN_UI_OUT                 where the results go (out/ui-runtime/<part>): each pass's results.json and
#                             run.log, the containers' logs. Only files the secret scan cleared.
#   KN_UI_RUNNER_IMAGE        use this runner image (acceptance/gate/Dockerfile) instead of building one
#   KN_UI_GREP                run only the suite part's cases that match (a local rerun)
#   KN_UI_KEEP=1              leave the stack and the runner container up; the next run removes them
#
# Exit codes: 0 every case passed; 1 a case failed, was skipped or did not run, or the stack or the
# fixtures failed; 2 a usage error. Needs bash 3.2+, docker compose v2, jq, timeout. On Docker
# Desktop run it from a Linux container, as gate.sh (.claude/docs/gate.md → Locally).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PART="${1:-}"
OUT="${KN_UI_OUT:-$ROOT/out/ui-runtime/$PART}"
GREP="${KN_UI_GREP:-}"
KEEP="${KN_UI_KEEP:-0}"
# The prefix lets test-services' sweep take a dead job's networks (.claude/docs/ci.md).
PROJECT="kn-gate-ui-runtime-$PART"
RUNNER="$PROJECT-runner"
RUNNER_IMAGE="${KN_UI_RUNNER_IMAGE:-kn-ui-runtime-runner:local}"
SECRETS=/run/kn-gate/fixtures.env
# The highest phase with a case in the suite: a case of a later phase's slice would skip
# (acceptance/support/slices.ts), and a skip fails this run.
SUITE_PHASE=10
STACK=(compose.yaml compose/overlays/test.yaml compose/overlays/p2.yaml compose/minio.yaml
  compose/overlays/gate.yaml compose/overlays/p2.gate.yaml compose/overlays/ui-runtime.yaml)

die() { printf 'ui-runtime: %s\n' "$1" >&2; exit "${2:-1}"; }
say() { printf 'ui-runtime: %s\n' "$1" >&2; }
[[ $# == 1 && "$PART" =~ ^(setup|suite-([1-9])of([1-9]))$ ]] || die "usage: ui-runtime.sh setup|suite-<i>of<n>" 2
SHARD="${BASH_REMATCH[2]:-}/${BASH_REMATCH[3]:-}"
[[ -n "${KN_IMAGE:-}" && -n "${KN_SHELL_IMAGE:-}" ]] || die "set KN_IMAGE and KN_SHELL_IMAGE" 2
export KN_IMAGE KN_SHELL_IMAGE
# The gate overlay's files, by content.
KN_GATE_POSTGRES_INIT="$(cat "$ROOT/compose/postgres/10-kelta-next.sh")"
KN_GATE_EDGE_SIGNING_KEY="$(cat "$ROOT/compose/kn/edge-assertion-signing-key.test-only.pem")"
export KN_GATE_POSTGRES_INIT KN_GATE_EDGE_SIGNING_KEY

compose=(docker compose -p "$PROJECT" --project-directory "$ROOT")
in_runner_compose="docker compose -p $PROJECT --project-directory /kn-dev"
for file in "${STACK[@]}"; do
  compose+=(-f "$ROOT/$file")
  in_runner_compose+=" -f /kn-dev/$file"
done

down() {
  timeout -k 30 60 docker rm -f "$RUNNER" >/dev/null 2>&1 || true
  timeout -k 30 300 "${compose[@]}" down -v --remove-orphans >/dev/null 2>&1
}
# in_runner <seconds> [docker exec options…] -- <command…>
in_runner() {
  local seconds="$1" options=()
  shift
  while [[ "$1" != -- ]]; do options+=("$1"); shift; done
  shift
  timeout -k 30 "$((seconds + 60))" docker exec ${options[@]+"${options[@]}"} "$RUNNER" timeout -k 30 "$seconds" "$@"
}

rm -rf "$OUT" && mkdir -p "$OUT"
down || die "could not remove the leftover stack of $PROJECT"
[[ "$KEEP" == 1 ]] || trap 'say teardown; down || say "the teardown failed"' EXIT

if [[ -z "${KN_UI_RUNNER_IMAGE:-}" ]]; then
  say "build the runner image"
  timeout -k 30 1200 docker build -q -f "$ROOT/acceptance/gate/Dockerfile" -t "$RUNNER_IMAGE" "$ROOT" >/dev/null
fi
say "up: $KN_IMAGE, $KN_SHELL_IMAGE"
if ! timeout -k 30 900 "${compose[@]}" up --no-build --wait >"$OUT/up.log" 2>&1; then
  tail -n 30 "$OUT/up.log" >&2
  # No fixture ran, so the logs hold no secret of a run.
  timeout -k 30 120 "${compose[@]}" logs --no-color --timestamps >"$OUT/stack.log" 2>&1 || true
  die "the stack did not start (up.log, stack.log)"
fi

timeout -k 30 120 docker run -d --name "$RUNNER" --network "${PROJECT}_default" \
  --tmpfs /run/kn-gate:mode=0700 -v /var/run/docker.sock:/var/run/docker.sock \
  -e KN_IMAGE -e KN_SHELL_IMAGE -e KN_GATE_POSTGRES_INIT -e KN_GATE_EDGE_SIGNING_KEY \
  -e "KN_GATE_SECRETS=$SECRETS" -e MAILPIT_URL=http://mailpit:8025 \
  "$RUNNER_IMAGE" node acceptance/gate/loopback.mjs --target kn:8080 >/dev/null
in_runner 30 -- bash -c 'until (exec 3<>/dev/tcp/127.0.0.1/8080) 2>/dev/null; do sleep 1; done
  mkdir -p /kn-dev/scripts /out' || die "the runner's loopback did not start"
# Chromium takes every *.localhost name for its own machine, so the store's links need a loopback too.
timeout -k 30 30 docker exec -d "$RUNNER" node acceptance/gate/loopback.mjs --listen 127.0.0.1:9000 --target minio:9000
for file in compose.yaml compose scripts/stack-origin.sh; do
  timeout -k 30 60 docker cp -q "$ROOT/$file" "$RUNNER:/kn-dev/$file"
done

failed=0
say "fixtures"
if ! in_runner 1200 -e KN_PHASE=6 -e KN_GATE_TOPOLOGY=all-in-one -e "KN_GATE_COMPOSE=$in_runner_compose" \
    -e KN_GATE_STACK_ORIGIN=/kn-dev/scripts/stack-origin.sh -e KN_GATE_PG_PASSWORD=postgres \
    -e HTTP_TIMEOUT=90 -e KN_GATE_MODULE_READY= -e KN_GATE_STAND_IN_READY= \
    -- bash -c 'exec acceptance/gate/fixtures.sh >/out/fixtures.out 2>/out/fixtures.log'; then
  say "the fixtures failed (fixtures.log): no case runs"
  failed=1
fi

# pass <name> <seconds> <playwright argument>…
passes=()
pass() {
  local name="$1" seconds="$2"
  shift 2
  passes+=("$name")
  say "pass $name"
  in_runner "$seconds" -w /work/acceptance/ui-runtime -e "KN_PHASE=$SUITE_PHASE" -e CI=true \
    -e "PLAYWRIGHT_JSON_OUTPUT_NAME=/out/$name/results.json" -- bash -c \
    'mkdir -p "/out/$0" && exec "$@" >"/out/$0/run.log" 2>&1' "$name" \
    /work/acceptance/gate/env.sh kn-ui-runtime -- npx playwright test --retries=0 \
    --reporter=/work/acceptance/gate/redact-reporter.mjs,json,line "$@" || failed=1
}
if ((failed == 0)); then
  if [[ "$PART" != setup ]]; then
    pass suite 3300 "--shard=$SHARD" --grep-invert 'P2\.41 admin as views|UI portability' ${GREP:+--grep "$GREP"}
  else
    pass admin 1800 --grep 'P2\.41 admin as views'
    pass portability 600 --grep 'UI portability'
  fi
fi

in_runner 120 -e "PROJECT=$PROJECT" -- bash -c '
  mkdir -p /out/logs
  for c in $(docker ps -a --filter "label=com.docker.compose.project=$PROJECT" --format "{{.Names}}"); do
    docker logs --timestamps "$c" >"/out/logs/$c.log" 2>&1 || true
  done' || say "the container logs are incomplete"

# kn-dev is public: nothing leaves the runner before the scan (spec p1/12 R24).
say "secret scan"
scan=0
hits="$(in_runner 900 -- acceptance/gate/scan-secrets.sh /out 2>&1)" || scan=$?
if ((scan == 1)); then
  while IFS= read -r hit; do
    say "a run secret is in $hit: dropped"
    in_runner 30 -- rm -f -- "$hit"
  done < <(sed -n 's/^secret-scan: a secret is in //p' <<<"$hits")
  failed=1
elif ((scan != 0)); then
  die "the secret scan could not run: nothing leaves the runner"
fi
timeout -k 30 300 docker cp -q "$RUNNER:/out/." "$OUT/"

# A case that skipped or never ran is no pass: the exit code of Playwright alone would hide it.
summary="$OUT/summary.md"
printf '| %s | Passed | Failed | Skipped | Minutes |\n|---|---|---|---|---|\n' "$PART" >"$summary"
problems=""
for name in ${passes[@]+"${passes[@]}"}; do
  results="$OUT/$name/results.json"
  if ! jq -e '.stats' "$results" >/dev/null 2>&1; then
    printf '| %s | no results | | | |\n' "$name" >>"$summary"
    failed=1
    continue
  fi
  jq -r --arg n "$name" '.stats | "| \($n) | \(.expected) | \(.unexpected + .flaky) | \(.skipped) | \(.duration / 60000 | floor) |"' \
    "$results" >>"$summary"
  problems+="$(jq -r 'def specs: (.specs[]?), (.suites[]? | specs);
    .suites[] | specs | . as $s | .tests[] | select(.status != "expected")
    | "- \(if .status == "skipped" then "skipped" else "failed" end): \($s.file):\($s.line) \($s.title)"' "$results")"$'\n'
  jq -e '.stats.expected > 0 and .stats.unexpected == 0 and .stats.flaky == 0 and .stats.skipped == 0 and (.errors | length) == 0' \
    "$results" >/dev/null || failed=1
done
problems="$(sed '/^$/d' <<<"$problems")"
[[ -z "$problems" ]] || printf '\n%s\n' "$problems" >>"$summary"
cat "$summary" >&2
[[ -z "${GITHUB_STEP_SUMMARY:-}" ]] || cat "$summary" >>"$GITHUB_STEP_SUMMARY"
if ((failed)); then
  for log in "$OUT/fixtures.log" ${passes[@]+"${passes[@]/#/$OUT/}"}; do
    [[ -d "$log" ]] && log="$log/run.log"
    [[ ! -f "$log" ]] || { printf '\n--- %s\n' "${log#"$OUT"/}"; tail -n 200 "$log"; } >&2
  done
  die "not every case passed"
fi
say "every case passed"
