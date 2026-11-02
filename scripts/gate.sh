#!/usr/bin/env bash
# shellcheck disable=SC2016 # the '$…' in single quotes are the runner container's shell's
# The Phase 1 gate runner (spec p1/12 → The gate runner): runs kn-acceptance's gate list against
# distribution.yaml's platform on one topology, from a fresh stack, and judges the run.
#
#   scripts/gate.sh preflight                 distribution.yaml checks; the pinned kn-acceptance
#                                             commit's `contract` check is green (R9)
#   scripts/gate.sh prepare                   pull every image by digest; build the runner image
#   scripts/gate.sh run <topology> <n>        one run: stack, digests, fixtures, suites, verdict,
#                                             secret scan, teardown
#   scripts/gate.sh pair <topology>           prepare, run 1, run 2; a failed run ends it (R6)
#   scripts/gate.sh merge <gate.json> <file>… kn-acceptance's verdict.mjs merge (the report job)
#
# <topology> is all-in-one or split. A run writes out/<topology>/run-<n>/ (the run directory of
# kn-acceptance kn/gate/README.md): meta.json, images.json, each suite's list.json, results.json
# and run.log, each probe's .out/.err/.rc, cases.json, verdict.json, summary.md, logs/. Exit
# codes: 0 the run (or the check) passed; 1 it did not; 2 a usage error or an unusable input.
#
# How a run works: `docker compose -p kn-gate-<topology>` brings up the gate stack (dev stack +
# test override + gate override, spec R10/R11) from distribution.yaml's images and builds
# nothing (R12); the running containers' image digests must equal the pins. Every fixture, suite
# and probe then runs in one runner container (kn-acceptance kn/gate/Dockerfile) on the stack's
# network: kn/gate/loopback.mjs forwards its 127.0.0.1:8080 to the edge, so the browser sees the
# stack's own origins (R14) and no host port is published (R13). The fixtures' passwords live only
# on a tmpfs in that container (R24); before anything leaves it, scan-secrets.sh searches the
# run's output for them and a hit fails the run and drops the files that hold one.
#
# Every step runs under `timeout -k 30` with the gate list's `timeouts:` (seconds) or the suite's
# own (R21). Suites get `--retries=0` from the plan (R3); KN_SLICES set refuses to run (R8);
# nothing runs `playwright install` (R22): Chromium is the pinned Playwright image's.
#
# Environment:
#   KN_GATE_PYTHON          Python 3.12 with scripts/requirements-distribution.txt (python3)
#   KN_GATE_OUT             output root (out/ in this checkout)
#   KN_GATE_WORK            where the kn-acceptance checkout goes (out/.work)
#   KN_GATE_ACCEPTANCE_DIR  an existing kn-acceptance checkout at the pinned commit instead
#   KN_GATE_GH_TOKEN        a token with Actions: read on kelta-io/kn-acceptance: the preflight
#                           reads the commit's contract.yml runs (R9); off CI, `gh auth token`
#   KN_GATE_DOCKER_SOCKET   the daemon's socket path as the daemon sees it (/var/run/docker.sock)
#   KN_GATE_PROJECT_PREFIX  compose project prefix (kn-gate): projects kn-gate-<topology>
#   KN_GATE_LOCAL_IMAGES=1  off CI only: keep the KN_*_IMAGE variables already set (images built
#                           locally), skip the pull and the digest comparison, and record each
#                           image's local id. Such a run is evidence, never a gate pass.
#   KN_GATE_RUNNER_IMAGE    use this runner image instead of building one
#   KN_GATE_LOCAL_RUN_ID    off CI: the run id meta.json records (local-<time> of the run's
#                           start); `pair` sets one for both its runs, so `merge` sees one job
#   GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GITHUB_SERVER_URL, GITHUB_REPOSITORY, GITHUB_STEP_SUMMARY
#                           the workflow run, when on CI
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PY="${KN_GATE_PYTHON:-python3}"
DIST="${KN_GATE_DISTRIBUTION:-$ROOT/distribution.yaml}"
OUT="${KN_GATE_OUT:-$ROOT/out}"
WORK="${KN_GATE_WORK:-$OUT/.work}"
SOCKET="${KN_GATE_DOCKER_SOCKET:-/var/run/docker.sock}"
PREFIX="${KN_GATE_PROJECT_PREFIX:-kn-gate}"
LOCAL="${KN_GATE_LOCAL_IMAGES:-0}"
ACCEPTANCE_REPO=kelta-io/kn-acceptance
# A step the gate list has no timeout for: fetching the kn-acceptance checkout before the list
# can be read, and listing a suite (it waits for the expired tokens, kn/gate/env.sh).
FETCH_TIMEOUT=300
# How long the host waits beyond a step's own limit inside the runner container.
GRACE=60
# Where the runner container finds this checkout's stack files.
IN_RUNNER=/kn-dev
RUN_OUT=/out
SECRETS=/run/kn-gate/fixtures.env

die() { printf 'gate: %s\n' "$1" >&2; exit "${2:-1}"; }
say() { printf 'gate: %s\n' "$1" >&2; }
usage() { sed -n '3,/merge <gate.json>/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }

[[ -z "${KN_SLICES+set}" ]] || die "KN_SLICES is set: every gate suite runs with KN_SLICES unset (spec R8)" 2

dist() { "$PY" "$ROOT/scripts/distribution.py" --file "$DIST" "$@"; }

# --- the kn-acceptance checkout ------------------------------------------------------------------

acceptance_commit() { dist get gate.kn-acceptance.commit; }

# Sets ACC to a kn-acceptance checkout at the pinned commit.
acceptance() {
  local commit
  commit="$(acceptance_commit)"
  if [[ -n "${KN_GATE_ACCEPTANCE_DIR:-}" ]]; then
    ACC="$(cd "$KN_GATE_ACCEPTANCE_DIR" && pwd)"
  else
    ACC="$WORK/kn-acceptance"
    if [[ "$(git -C "$ACC" rev-parse HEAD 2>/dev/null || true)" != "$commit" ]]; then
      say "kn-acceptance $commit"
      rm -rf "$ACC" && mkdir -p "$ACC"
      git -C "$ACC" init -q
      timeout -k 30 "$FETCH_TIMEOUT" git -C "$ACC" fetch -q --depth 1 "https://github.com/$ACCEPTANCE_REPO" "$commit"
      git -C "$ACC" checkout -q --detach FETCH_HEAD
    fi
  fi
  [[ "$(git -C "$ACC" rev-parse HEAD)" == "$commit" ]] \
    || die "$ACC is not at distribution.yaml's kn-acceptance commit $commit" 2
  [[ -f "$ACC/kn/gate/p1.yaml" ]] || die "$ACC has no kn/gate/p1.yaml" 2
  load_limits
}

declare -A LIMITS=()

# Reads the gate list's `timeouts:` (seconds) into LIMITS.
load_limits() {
  local key value
  while read -r key value; do
    [[ "$value" =~ ^[0-9]+$ ]] || die "the gate list's timeout for $key is not a number of seconds: $value" 2
    LIMITS[$key]="$value"
  done < <("$PY" - "$ACC/kn/gate/p1.yaml" <<'EOF'
import sys, yaml
with open(sys.argv[1]) as f:
    for key, value in yaml.safe_load(f)["timeouts"].items():
        print(key, value)
EOF
)
}

# limit <step>: the gate list's timeout for the step, in seconds.
limit() {
  [[ -n "${LIMITS[$1]:-}" ]] || die "the gate list has no timeout for $1" 2
  printf '%s' "${LIMITS[$1]}"
}

# --- images --------------------------------------------------------------------------------------

# Exports one KN_*_IMAGE per service of distribution.yaml (scripts/distribution.py env), unless a
# local run keeps its own.
export_images() {
  local line name
  while IFS= read -r line; do
    name="${line#export }"
    name="${name%%=*}"
    if [[ "$LOCAL" == 1 && -n "${!name:-}" ]]; then
      continue
    fi
    eval "$line"
  done < <(dist env)
}

pinned_images() {
  dist env | sed -n "s/^export [A-Z0-9_]*=//p" | tr -d "'\""
  "$PY" - "$DIST" <<'EOF'
import sys, yaml
with open(sys.argv[1]) as f:
    data = yaml.safe_load(f)
for image in data["infrastructure"].values():
    print(image)
print(data["gate"]["playwright"])
EOF
}

runner_image() {
  if [[ -n "${KN_GATE_RUNNER_IMAGE:-}" ]]; then
    printf '%s' "$KN_GATE_RUNNER_IMAGE"
  else
    printf 'kn-gate-runner:%s' "$(acceptance_commit | cut -c1-12)"
  fi
}

# --- preflight -----------------------------------------------------------------------------------

github_token() {
  if [[ -n "${KN_GATE_GH_TOKEN:-}" ]]; then
    printf '%s' "$KN_GATE_GH_TOKEN"
  elif [[ -z "${GITHUB_ACTIONS:-}" ]] && command -v gh >/dev/null; then
    gh auth token
  fi
}

# github_get <token> <path> <out>: GET https://api.github.com<path>, the body in <out>; prints the
# HTTP status (000 when curl failed). The token reaches curl on stdin, never on its command line.
github_get() {
  local code
  code="$(printf 'header = "Authorization: Bearer %s"\n' "$1" \
    | timeout -k 30 "$(limit preflight)" curl -sS --max-time 60 -K - -o "$3" -w '%{http_code}' \
      -H 'Accept: application/vnd.github+json' "https://api.github.com$2")" \
    || code=000
  printf '%s' "$code"
}

# github_ok <status> <body> <what>: dies unless GitHub answered 200.
github_ok() {
  [[ "$1" == 200 ]] && return 0
  local message
  message="$(jq -r '.message? // empty' "$2" 2>/dev/null | head -c 200)"
  rm -f "$2"
  die "GitHub answered $1 for $ACCEPTANCE_REPO's $3${message:+: $message} (KN_GATE_GH_TOKEN needs Actions: read on kn-acceptance)"
}

# The `contract` job of the commit's newest contract.yml workflow run (its latest attempt), as
# "<status> <conclusion>"; "missing none" when there is no such run or job. The Actions API, not the
# Checks API: a fine-grained token has no Checks permission, and Actions: read is enough here.
contract_check() {
  local commit="$1" token body code run
  token="$(github_token)"
  [[ -n "$token" ]] || die "set KN_GATE_GH_TOKEN: a token with Actions: read on $ACCEPTANCE_REPO (the job's own token cannot read another repository)"
  body="$(mktemp)"
  code="$(github_get "$token" "/repos/$ACCEPTANCE_REPO/actions/workflows/contract.yml/runs?head_sha=$commit&per_page=100" "$body")"
  github_ok "$code" "$body" "contract.yml workflow runs"
  run="$(jq -r '[.workflow_runs[]?.id] | max // empty' "$body")"
  if [[ -z "$run" ]]; then
    rm -f "$body"
    echo "missing none"
    return 0
  fi
  code="$(github_get "$token" "/repos/$ACCEPTANCE_REPO/actions/runs/$run/jobs?filter=latest&per_page=100" "$body")"
  github_ok "$code" "$body" "jobs of workflow run $run"
  jq -r '[.jobs[]? | select(.name == "contract")] | max_by(.id) // {} | "\(.status // "missing") \(.conclusion // "none")"' "$body"
  rm -f "$body"
}

cmd_preflight() {
  acceptance
  local commit state
  commit="$(acceptance_commit)"
  say "distribution.yaml: check"
  timeout -k 30 "$(limit preflight)" "$PY" "$ROOT/scripts/distribution.py" --file "$DIST" check
  say "kn-acceptance $commit: the contract check"
  state="$(contract_check "$commit")"
  [[ "$state" == "completed success" ]] \
    || die "kn-acceptance $commit: the contract check is '$state', not 'completed success' (spec R9): pin a commit whose contract check passed"
  say "kn-acceptance $commit: the gate list"
  (cd "$ACC/kn/gate" && timeout -k 30 "$(limit preflight)" npm ci --no-audit --no-fund --silent \
    && timeout -k 30 "$(limit preflight)" node verdict.mjs validate) >&2
  say "preflight passed"
}

# --- prepare -------------------------------------------------------------------------------------

cmd_prepare() {
  acceptance
  local image
  if [[ "$LOCAL" == 1 ]]; then
    say "local images: no pull"
  else
    while IFS= read -r image; do
      say "pull $image"
      timeout -k 30 "$(limit pull)" docker pull -q "$image" >/dev/null
    done < <(pinned_images)
  fi
  image="$(runner_image)"
  if [[ -n "${KN_GATE_RUNNER_IMAGE:-}" ]]; then
    timeout -k 30 "$(limit build)" docker image inspect "$image" >/dev/null || die "no runner image $image" 2
  else
    say "build the runner image $image"
    timeout -k 30 "$(limit build)" docker build -q -f "$ACC/kn/gate/Dockerfile" \
      --build-arg "PLAYWRIGHT_IMAGE=$(dist get gate.playwright)" -t "$image" "$ACC" >/dev/null
  fi
}

# --- one run -------------------------------------------------------------------------------------

stack_files() {
  case "$1" in
    all-in-one) printf '%s\n' compose.yaml compose.test.yaml compose.gate.yaml ;;
    split) printf '%s\n' compose.split.yaml compose.split.test.yaml compose.split.gate.yaml ;;
  esac
}

edge_service() {
  case "$1" in
    all-in-one) printf 'kn' ;;
    split) printf 'kn-edge' ;;
  esac
}

# in_runner <seconds> [docker exec options…] -- <command…>: the command in the runner container
# under its limit, and the host's `docker exec` under the limit plus GRACE.
in_runner() {
  local seconds="$1" options=()
  shift
  while [[ "$1" != -- ]]; do options+=("$1"); shift; done
  shift
  timeout -k 30 "$((seconds + GRACE))" docker exec "${options[@]}" "$RUNNER" \
    timeout -k 30 "$seconds" "$@"
}

json_meta() {
  local topology="$1" run="$2" run_id url
  if [[ -n "${GITHUB_RUN_ID:-}" ]]; then
    run_id="$GITHUB_RUN_ID"
    url="${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-kelta-io/kn-dev}/actions/runs/$GITHUB_RUN_ID"
  else
    run_id="${KN_GATE_LOCAL_RUN_ID:-local-$(date -u +%Y%m%dT%H%M%SZ)}"
    url=""
  fi
  jq -n --arg topology "$topology" --argjson run "$run" \
    --arg name "$(dist get name)" --arg sha "$(sha256sum "$DIST" | cut -d' ' -f1)" \
    --arg knDev "$(git -C "$ROOT" rev-parse HEAD)" --arg knAcceptance "$(acceptance_commit)" \
    --arg runId "$run_id" --argjson attempt "${GITHUB_RUN_ATTEMPT:-1}" --arg url "$url" \
    --arg startedAt "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
    '{topology: $topology, run: $run, distribution: {name: $name, sha256: $sha},
      commits: {knDev: $knDev, knAcceptance: $knAcceptance},
      workflow: ({runId: $runId, attempt: $attempt} + (if $url == "" then {} else {url: $url} end)),
      startedAt: $startedAt}'
}

# The repository name of an image reference, as RepoDigests spells it: without tag or digest.
repository_of() {
  local name="${1%@*}" last
  last="${name##*/}"
  [[ "$last" == *:* ]] && name="${name%:*}"
  printf '%s' "$name"
}

# Writes images.json: every container of the project, its service, image and digest; fails when a
# digest is not the pinned one (R12).
check_digests() {
  local config="$1" out="$2" seconds cid container name service ref id expected digest repository problems=0
  local entries=()
  seconds="$(limit digests)"
  while IFS= read -r cid; do
    [[ -n "$cid" ]] || continue
    container="$(timeout -k 30 "$seconds" docker inspect "$cid")"
    name="$(jq -r '.[0].Name | ltrimstr("/")' <<<"$container")"
    service="$(jq -r '.[0].Config.Labels["com.docker.compose.service"]' <<<"$container")"
    ref="$(jq -r '.[0].Config.Image' <<<"$container")"
    id="$(jq -r '.[0].Image' <<<"$container")"
    expected="$(jq -r --arg s "$service" '.services[$s].image // empty' "$config")"
    if [[ "$LOCAL" == 1 ]]; then
      digest="$id"
    else
      digest="${expected##*@}"
      repository="$(repository_of "$expected")"
      if [[ "$expected" != *@sha256:* || "$ref" != "$expected" ]]; then
        say "$name runs $ref, not the pinned $expected"
        problems=1
      elif ! timeout -k 30 "$seconds" docker image inspect -f '{{json .RepoDigests}}' "$id" \
          | jq -e --arg d "$repository@$digest" 'any(.[]; . == $d)' >/dev/null; then
        say "$name's image $id is not $repository@$digest"
        problems=1
      fi
    fi
    entries+=("$(jq -n --arg c "$name" --arg s "$service" --arg i "$ref" --arg d "$digest" \
      '{container: $c, service: $s, image: $i, digest: $d}')")
  done < <(timeout -k 30 "$seconds" docker compose "${COMPOSE[@]}" ps -a -q)
  ((${#entries[@]} > 0)) || { say "no container in the project"; return 1; }
  printf '%s\n' "${entries[@]}" | jq -s 'sort_by(.container)' > "$out"
  return "$problems"
}

teardown() {
  local seconds
  seconds="$(limit teardown)"
  say "teardown"
  timeout -k 30 "$seconds" docker rm -f "$RUNNER" >/dev/null 2>&1 || true
  timeout -k 30 "$seconds" docker compose "${COMPOSE[@]}" down -v --remove-orphans >/dev/null 2>&1 \
    || say "down -v failed: the next run removes the leftover stack"
}

cmd_run() {
  local topology="$1" run="$2"
  [[ "$topology" == all-in-one || "$topology" == split ]] || usage
  [[ "$run" =~ ^[1-9][0-9]*$ ]] || usage
  [[ "$LOCAL" != 1 || -z "${GITHUB_ACTIONS:-}" ]] || die "KN_GATE_LOCAL_IMAGES is for runs off CI" 2
  acceptance
  export_images
  KN_GATE_POSTGRES_INIT="$(cat "$ROOT/compose/postgres/10-kelta-next.sh")"
  KN_GATE_EDGE_SIGNING_KEY="$(cat "$ROOT/compose/kn/edge-assertion-signing-key.test-only.pem")"
  export KN_GATE_POSTGRES_INIT KN_GATE_EDGE_SIGNING_KEY

  PROJECT="$PREFIX-$topology"
  RUNNER="$PROJECT-runner"
  local files=() file
  while IFS= read -r file; do files+=("$file"); done < <(stack_files "$topology")
  COMPOSE=(-p "$PROJECT" --project-directory "$ROOT")
  local in_runner_compose="docker compose -p $PROJECT --project-directory $IN_RUNNER"
  for file in "${files[@]}"; do
    COMPOSE+=(-f "$ROOT/$file")
    in_runner_compose+=" -f $IN_RUNNER/$file"
  done

  local dir="$OUT/$topology/run-$run" stage
  rm -rf "$dir" && mkdir -p "$dir"
  stage="$(mktemp -d)"
  # shellcheck disable=SC2064 # the paths are fixed now
  trap "teardown; rm -rf '$stage'" EXIT

  say "$topology run $run: remove a leftover stack"
  timeout -k 30 "$(limit leftover)" docker rm -f "$RUNNER" >/dev/null 2>&1 || true
  timeout -k 30 "$(limit leftover)" docker compose "${COMPOSE[@]}" down -v --remove-orphans >/dev/null 2>&1 \
    || die "could not remove the leftover stack of $PROJECT"

  json_meta "$topology" "$run" > "$stage/meta.json"
  cp "$stage/meta.json" "$dir/meta.json"

  say "$topology run $run: up"
  if ! timeout -k 30 "$(limit up)" docker compose "${COMPOSE[@]}" up --no-build --wait >"$dir/up.log" 2>&1; then
    say "up failed (up.log)"
    timeout -k 30 "$(limit teardown)" docker compose "${COMPOSE[@]}" logs --no-color --timestamps >"$dir/stack.log" 2>&1 || true
    return 1
  fi

  say "$topology run $run: image digests"
  timeout -k 30 "$(limit digests)" docker compose "${COMPOSE[@]}" config --format json > "$stage/config.json"
  if ! check_digests "$stage/config.json" "$stage/images.json"; then
    cp "$stage/images.json" "$dir/images.json" 2>/dev/null || true
    say "a running image is not distribution.yaml's (spec R12)"
    return 1
  fi
  cp "$stage/images.json" "$dir/images.json"

  say "$topology run $run: runner container"
  local network edge
  network="$(jq -r '.networks.default.name' "$stage/config.json")"
  edge="$(edge_service "$topology")"
  timeout -k 30 "$(limit up)" docker run -d --name "$RUNNER" --network "$network" \
    --add-host app.localhost:127.0.0.1 --add-host auth.app.localhost:127.0.0.1 \
    --tmpfs /run/kn-gate:mode=0700 -v "$SOCKET:/var/run/docker.sock" \
    -e KN_IMAGE -e KN_CORE_IMAGE -e KN_IDENTITY_IMAGE -e KN_EDGE_IMAGE -e KN_SHELL_IMAGE \
    -e KN_GATE_POSTGRES_INIT -e KN_GATE_EDGE_SIGNING_KEY \
    "$(runner_image)" node kn/gate/loopback.mjs --target "$edge:8080" >/dev/null
  # The stack files, copied: on kn-runner the daemon cannot see this checkout.
  timeout -k 30 "$(limit up)" docker exec "$RUNNER" mkdir -p "$IN_RUNNER/scripts" "$RUN_OUT"
  for file in compose.yaml compose.test.yaml compose.gate.yaml compose.split.yaml \
      compose.split.test.yaml compose.split.gate.yaml compose scripts/stack-origin.sh; do
    timeout -k 30 "$(limit up)" docker cp "$ROOT/$file" "$RUNNER:$IN_RUNNER/$file"
  done
  timeout -k 30 "$(limit up)" docker cp "$stage/meta.json" "$RUNNER:$RUN_OUT/meta.json"
  timeout -k 30 "$(limit up)" docker cp "$stage/images.json" "$RUNNER:$RUN_OUT/images.json"
  local waited=0
  until timeout -k 30 10 docker logs "$RUNNER" 2>&1 | grep -q '^loopback: listening'; do
    ((waited < 30)) || { timeout -k 30 10 docker logs "$RUNNER" >"$dir/runner.log" 2>&1 || true; die "the runner's loopback did not start (runner.log)"; }
    sleep 1
    waited=$((waited + 1))
  done

  local failed=0
  say "$topology run $run: fixtures"
  if ! in_runner "$(limit fixtures)" -e "KN_GATE_TOPOLOGY=$topology" -e "KN_GATE_COMPOSE=$in_runner_compose" \
      -e "KN_GATE_SECRETS=$SECRETS" -e "KN_GATE_STACK_ORIGIN=$IN_RUNNER/scripts/stack-origin.sh" \
      -e KN_GATE_PG_PASSWORD=postgres -- \
      bash -c 'exec kn/gate/fixtures.sh > /out/fixtures.out 2> /out/fixtures.log'; then
    say "the fixtures failed (fixtures.log): no suite runs"
    failed=1
  fi

  if ((failed == 0)); then
    run_suites "$topology" "$stage"
  fi

  say "$topology run $run: verdict"
  local verdict=0
  in_runner "$(limit verdict)" -- node kn/gate/verdict.mjs verdict --run-dir "$RUN_OUT" >&2 || verdict=$?

  say "$topology run $run: container logs"
  in_runner "$(limit teardown)" -e "PROJECT=$PROJECT" -- bash -c '
    mkdir -p /out/logs
    for c in $(docker ps -a --filter "label=com.docker.compose.project=$PROJECT" --format "{{.Names}}"); do
      docker logs --timestamps "$c" > "/out/logs/$c.log" 2>&1 || true
    done' || say "the container logs are incomplete"

  say "$topology run $run: secret scan"
  local scan=0
  if timeout -k 30 "$(limit verdict)" docker exec "$RUNNER" test -f "$SECRETS"; then
    in_runner "$(limit verdict)" -e "KN_GATE_SECRETS=$SECRETS" -- kn/gate/scan-secrets.sh "$RUN_OUT" \
      >"$stage/scan.txt" 2>&1 || scan=$?
  else
    printf 'secret-scan: no fixtures file: the fixtures wrote no secret\n' >"$stage/scan.txt"
  fi
  if ((scan == 1)); then
    # Drop every file that holds a secret before anything leaves the container (R24).
    local hit
    while IFS= read -r hit; do
      timeout -k 30 "$(limit verdict)" docker exec "$RUNNER" rm -f -- "$hit"
    done < <(sed -n 's/^secret-scan: a secret is in //p' "$stage/scan.txt")
    say "a run secret is in the output: those files are dropped and the run fails (secret-scan.txt)"
  elif ((scan != 0)); then
    say "the secret scan could not run (secret-scan.txt): nothing leaves the runner"
    cp "$stage/scan.txt" "$dir/secret-scan.txt"
    return 1
  fi
  cp "$stage/scan.txt" "$dir/secret-scan.txt"
  timeout -k 30 "$(limit teardown)" docker cp "$RUNNER:$RUN_OUT/." "$dir/"

  if [[ -n "${GITHUB_STEP_SUMMARY:-}" && -f "$dir/summary.md" ]]; then
    { printf '## %s, run %s\n\n' "$topology" "$run"; cat "$dir/summary.md"; printf '\n'; } >> "$GITHUB_STEP_SUMMARY"
  fi
  if ((failed == 0 && verdict == 0 && scan == 0)); then
    say "$topology run $run: passed"
    return 0
  fi
  say "$topology run $run: not passed (verdict $verdict, secret scan $scan, fixtures $failed)"
  return 1
}

# Every step of the topology's plan, in order; every one runs even after a failure (the verdict
# judges).
run_suites() {
  local topology="$1" stage="$2" plan count i
  plan="$stage/plan.json"
  in_runner "$(limit verdict)" -- node kn/gate/verdict.mjs plan --topology "$topology" > "$plan"
  count="$(jq 'length' "$plan")"

  # The listings first (R4), each through env.sh, so the list sees what the run sees.
  for ((i = 0; i < count; i++)); do
    local step id kind dir seconds env=() args=()
    step="$(jq -c ".[$i]" "$plan")"
    kind="$(jq -r '.kind' <<<"$step")"
    [[ "$kind" == playwright ]] || continue
    id="$(jq -r '.id' <<<"$step")"
    dir="$(jq -r '.dir' <<<"$step")"
    seconds="$(jq -r '.timeout' <<<"$step")"
    mapfile -t env < <(jq -r '.env | to_entries[] | "-e", "\(.key)=\(.value)"' <<<"$step")
    mapfile -t args < <(jq -r '.args[]' <<<"$step")
    say "list $id"
    in_runner "$seconds" -w "/work/$dir" "${env[@]}" -e "KN_GATE_SECRETS=$SECRETS" -- bash -c \
      'mkdir -p "/out/$0" && exec "$@" > "/out/$0/list.json" 2> "/out/$0/list.err"' "$id" \
      /work/kn/gate/env.sh "$id" -- npx playwright test --list --reporter=json "${args[@]}" \
      || say "listing $id failed (list.err)"
  done
  in_runner "$(limit verdict)" -- node kn/gate/verdict.mjs resolve --run-dir "$RUN_OUT" >&2 \
    || say "resolve found problems (cases.json): the verdict fails the run on them"

  for ((i = 0; i < count; i++)); do
    local step id kind dir seconds script scripts env=() args=()
    step="$(jq -c ".[$i]" "$plan")"
    id="$(jq -r '.id' <<<"$step")"
    kind="$(jq -r '.kind' <<<"$step")"
    dir="$(jq -r '.dir' <<<"$step")"
    mapfile -t env < <(jq -r '.env | to_entries[] | "-e", "\(.key)=\(.value)"' <<<"$step")
    if [[ "$kind" == playwright ]]; then
      seconds="$(jq -r '.timeout' <<<"$step")"
      mapfile -t args < <(jq -r '.args[]' <<<"$step")
      say "run $id (${seconds}s)"
      in_runner "$seconds" -w "/work/$dir" "${env[@]}" -e "KN_GATE_SECRETS=$SECRETS" \
        -e "PLAYWRIGHT_JSON_OUTPUT_NAME=$RUN_OUT/$id/results.json" -- bash -c \
        'mkdir -p "/out/$0" && exec "$@" > "/out/$0/run.log" 2>&1' "$id" \
        /work/kn/gate/env.sh "$id" -- npx playwright test --reporter=json,line "${args[@]}" \
        || say "$id: not every case passed (run.log)"
    else
      mapfile -t scripts < <(jq -r '.scripts[] | "\(.script) \(.timeout)"' <<<"$step")
      for script in "${scripts[@]}"; do
        seconds="${script##* }"
        script="${script% *}"
        say "run $id $script (${seconds}s)"
        in_runner "$seconds" -w "/work/$dir" "${env[@]}" -e "KN_GATE_SECRETS=$SECRETS" -- bash -c \
          'mkdir -p "/out/$0"; s="$1"; shift; "$@" > "/out/$0/$s.out" 2> "/out/$0/$s.err"; rc=$?; echo "$rc" > "/out/$0/$s.rc"; exit "$rc"' \
          "$id" "$script" /work/kn/gate/env.sh "$id" "$script" -- "./$script" \
          || say "$id $script: exit code not 0 ($script.err)"
      done
    fi
  done
}

cmd_pair() {
  local topology="$1" run
  [[ "$topology" == all-in-one || "$topology" == split ]] || usage
  cmd_prepare
  # Off CI, both runs carry one local run id, so `merge` reads them as one job's pair.
  [[ -n "${GITHUB_RUN_ID:-}" ]] || export KN_GATE_LOCAL_RUN_ID="${KN_GATE_LOCAL_RUN_ID:-local-$(date -u +%Y%m%dT%H%M%SZ)}"
  for run in 1 2; do
    # Each run in its own process: its EXIT trap tears its stack down.
    "${BASH_SOURCE[0]}" run "$topology" "$run" || die "$topology run $run did not pass: the pair ends (spec R6)"
  done
  say "$topology: two runs in a row passed"
}

cmd_merge() {
  (($# >= 2)) || usage
  acceptance
  local out="$1"
  shift
  (cd "$ACC/kn/gate" && timeout -k 30 "$(limit report)" npm ci --no-audit --no-fund --silent) >&2
  timeout -k 30 "$(limit report)" node "$ACC/kn/gate/verdict.mjs" merge --out "$out" "$@"
}

command="${1:-}"
shift || true
case "$command" in
  preflight) (($# == 0)) || usage; cmd_preflight ;;
  prepare) (($# == 0)) || usage; cmd_prepare ;;
  run) (($# == 2)) || usage; cmd_run "$1" "$2" ;;
  pair) (($# == 1)) || usage; cmd_pair "$1" ;;
  merge) cmd_merge "$@" ;;
  *) usage ;;
esac
