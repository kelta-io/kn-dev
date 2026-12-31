#!/usr/bin/env bash
# shellcheck disable=SC2016 # the '$…' in single quotes are the runner container's shell's
# The phase gate runner (spec p1/12, ops/monorepo D7.7): runs the selected list of this checkout's
# acceptance/ suites (acceptance/gate/p<n>.yaml) against distribution.yaml's platform on one
# topology, from a fresh stack, and judges the run. The suites are this kn-dev commit's (spec
# ops/acceptance-in-kn-dev); the images are its distribution.yaml's: from phase 5 the images of one
# kn-dev commit, platform.commit, which must be this checkout's HEAD or an ancestor of it.
#
#   scripts/gate.sh preflight                 distribution.yaml checks; the gate tooling's tests
#                                             and the gate list's validation
#   scripts/gate.sh prepare                   pull every image by digest; build the runner image
#   scripts/gate.sh run <topology> <n>        one run: stack, digests, fixtures, suites, verdict,
#                                             secret scan, teardown
#   scripts/gate.sh pair <topology>           prepare, run 1, run 2; a failed run ends it (R6)
#   scripts/gate.sh merge <gate.json> <file>… acceptance/gate/verdict.mjs merge (the report job);
#                                             for a grouped list (phase 6, spec p6/11 C3) <gate.json>
#                                             is a folder: one p<n>-<group>-gate.json per group run
#
# <topology> is all-in-one or split. A run writes out/<topology>/run-<n>/ (the run directory of
# acceptance/gate/README.md): meta.json, images.json, each suite's list.json, results.json
# and run.log, each probe's .out/.err/.rc, cases.json, verdict.json, summary.md, logs/. Exit
# codes: 0 the run (or the check) passed; 1 it did not; 2 a usage error or an unusable input.
#
# How a run works: `docker compose -p kn-gate-<topology>` brings up the gate stack (dev stack +
# test override + gate override, spec R10/R11) from distribution.yaml's images and builds
# nothing (R12); the running containers' image digests must equal the pins. Every fixture, suite
# and probe then runs in one runner container (acceptance/gate/Dockerfile) on the stack's
# network: acceptance/gate/loopback.mjs forwards its 127.0.0.1:8080 to the edge, so the browser sees the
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
#   KN_GATE_DOCKER_SOCKET   the daemon's socket path as the daemon sees it (/var/run/docker.sock)
#   KN_GATE_PROJECT_PREFIX  compose project prefix (kn-gate): projects kn-gate-<topology>
#   KN_GATE_PHASE           positive phase number (1); requires its checked p<n>.yaml list.
#                           Later phases use <prefix>-p<n>-<topology> and out/p<n>/ by default.
#   KN_GATE_LOCAL_IMAGES=1  off CI only: keep the KN_*_IMAGE variables already set (images built
#                           locally), skip the pull and the digest comparison, and record each
#                           image's local id. Such a run is evidence, never a gate pass.
#   KN_GATE_GROUPS          a grouped list's groups to run, comma-separated (spec p6/11 C4); their
#                           needs run too; empty runs every group. Refused below phase 6.
#   KN_GATE_SUITES          off CI only: the gate list's suite ids to run, comma-separated (others
#                           are left out of the plan, so the verdict fails the run). For working
#                           through a list one suite at a time; evidence, never a gate pass.
#   KN_GATE_KEEP=1          off CI only: leave the stack and the runner container up after the run
#                           (its secrets stay on the runner's tmpfs), to rerun a case by hand;
#                           the next run of the same project removes them first.
#   KN_GATE_RUNNER_IMAGE    use this runner image instead of building one
#   KN_GATE_LOCAL_RUN_ID    off CI: the run id meta.json records (local-<time> of the run's
#                           start); `pair` sets one for both its runs, so `merge` sees one job
#   GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GITHUB_SERVER_URL, GITHUB_REPOSITORY, GITHUB_STEP_SUMMARY
#                           the workflow run, when on CI
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PY="${KN_GATE_PYTHON:-python3}"
DIST="${KN_GATE_DISTRIBUTION:-$ROOT/distribution.yaml}"
PHASE="${KN_GATE_PHASE:-1}"
OUT="${KN_GATE_OUT:-$ROOT/out}"
SOCKET="${KN_GATE_DOCKER_SOCKET:-/var/run/docker.sock}"
PREFIX="${KN_GATE_PROJECT_PREFIX:-kn-gate}"
LOCAL="${KN_GATE_LOCAL_IMAGES:-0}"
SUITES="${KN_GATE_SUITES:-}"
KEEP="${KN_GATE_KEEP:-0}"
# The suites and the gate tooling of this checkout.
ACC="$ROOT/acceptance"
GATE_DIR="$ACC/gate"
RUN_LIST="acceptance/gate/p${PHASE}.yaml"
LIST="$ROOT/$RUN_LIST"
RUN_CLI="acceptance/gate/verdict.mjs"
# How long the host waits beyond a step's own limit inside the runner container.
GRACE=60
# Where the runner container finds this checkout's stack files.
IN_RUNNER=/kn-dev
RUN_OUT=/out
SECRETS=/run/kn-gate/fixtures.env

die() { printf 'gate: %s\n' "$1" >&2; exit "${2:-1}"; }
say() { printf 'gate: %s\n' "$1" >&2; }
usage() { sed -n '3,/merge <gate.json>/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 2; }

[[ -z "${KN_GATE_OPERATION_SCOPE+set}" ]] || die "ambient operation scope is forbidden" 2
[[ -z "${KN_SLICES+set}" ]] || die "KN_SLICES is set: every gate suite runs with KN_SLICES unset (spec R8)" 2
[[ "$PHASE" =~ ^[1-9][0-9]*$ ]] || die "KN_GATE_PHASE must be a positive phase number" 2
# Spec p6/11 C4: whole gate groups, never KN_SLICES. Lists of phases 1-5 have no groups.
GATE_GROUPS="${KN_GATE_GROUPS:-}"
if [[ -n "$GATE_GROUPS" ]]; then
  [[ "$GATE_GROUPS" =~ ^[a-z][a-z0-9-]*(,[a-z][a-z0-9-]*)*$ ]] || die "KN_GATE_GROUPS must be comma-separated group names" 2
  ((PHASE >= 6)) || die "KN_GATE_GROUPS selects gate groups, which start at phase 6 (spec p6/11 C4)" 2
fi
if [[ "$PHASE" != 1 ]]; then
  PREFIX="$PREFIX-p$PHASE"
  OUT="${KN_GATE_OUT:-$ROOT/out/p$PHASE}"
fi

dist() { "$PY" "$ROOT/scripts/distribution.py" --file "$DIST" "$@"; }
phase_matches() {
  local selected
  selected="$(dist get phase)" || die "cannot read distribution phase" 2
  [[ "$selected" =~ ^[1-9][0-9]*$ ]] || die "distribution phase $selected is not a phase number" 2
  # An earlier phase's list may run on a later pin: phase n's cases still hold at phase n+1. A gate
  # phase above the distribution's would run cases the pinned images were never built for.
  ((PHASE <= selected)) || die "gate phase $PHASE is above distribution phase $selected" 2
  # D7.7: the tests are this checkout's; a current-form platform is this commit or an earlier one.
  local commit
  if commit="$(dist get platform.commit 2>/dev/null)"; then
    git -C "$ROOT" merge-base --is-ancestor "$commit" HEAD 2>/dev/null \
      || die "platform.commit $commit is not this checkout's HEAD or an ancestor of it" 2
  fi
}

# --- the gate list -------------------------------------------------------------------------------

# Checks this checkout has the gate list and reads its limits.
acceptance() {
  [[ -f "$LIST" ]] || die "$GATE_DIR has no p${PHASE}.yaml" 2
  "$PY" - "$LIST" "$PHASE" <<'EOF' || die "gate list phase/environment does not match KN_GATE_PHASE" 2
import sys, yaml
with open(sys.argv[1]) as f:
    doc = yaml.safe_load(f)
phase = int(sys.argv[2])
assert doc["phase"] == phase
assert doc.get("env", {}).get("KN_PHASE") == str(phase)
assert all(s.get("env", {}).get("KN_PHASE", str(phase)) == str(phase) for s in doc["suites"])
EOF
  load_limits
}

# `<step> <seconds>` lines.
LIMITS=

# Reads the gate list's `timeouts:` (seconds) into LIMITS.
load_limits() {
  local key value
  while read -r key value; do
    [[ "$value" =~ ^[0-9]+$ ]] || die "the gate list's timeout for $key is not a number of seconds: $value" 2
    LIMITS+="$key $value"$'\n'
  done < <("$PY" - "$LIST" <<'EOF'
import sys, yaml
with open(sys.argv[1]) as f:
    doc = yaml.safe_load(f)
    for key, value in doc["timeouts"].items():
        print(key, value)
EOF
)
}

# limit_of <step>: its seconds, or nothing.
limit_of() { awk -v step="$1" '$1 == step { print $2 }' <<<"$LIMITS"; }

# limit <step>: the gate list's timeout for the step, in seconds.
limit() {
  local seconds
  seconds="$(limit_of "$1")"
  [[ -n "$seconds" ]] || die "the gate list has no timeout for $1" 2
  printf '%s' "$seconds"
}

# The secret scan's limit: the list's optional `scan`, else `verdict`. It reads every file the run
# wrote against every secret of the run, which outgrew `verdict`'s 120 s at phase 5 (gate run
# 44630620541: all-in-one's scan was killed at 120 s, split's took 115 s).
scan_limit() {
  if [[ -n "$(limit_of scan)" ]]; then limit scan; else limit verdict; fi
}

# --- images --------------------------------------------------------------------------------------

# Exports one KN_*_IMAGE per service of distribution.yaml (scripts/distribution.py env), unless a
# local run keeps its own.
export_images() {
  local line name image selected_images
  IMAGE_ENV=()
  selected_images="$(dist env)" || die "cannot export pinned platform images" 2
  [[ -n "$selected_images" ]] || die "distribution exports no platform images" 2
  while IFS= read -r line; do
    if [[ "$line" =~ ^export\ ([A-Z][A-Z0-9_]*_IMAGE)=([a-z0-9][a-z0-9._/:@-]*@sha256:[0-9a-f]{64})$ ]]; then
      name="${BASH_REMATCH[1]}"
      image="${BASH_REMATCH[2]}"
    else
      die "distribution exports an invalid platform image" 2
    fi
    IMAGE_ENV+=(-e "$name")
    if [[ "$LOCAL" == 1 && -n "${!name:-}" ]]; then
      continue
    fi
    printf -v "$name" '%s' "$image"
    export "${name?}"
  done <<<"$selected_images"
}

pinned_images() {
  local selected_images
  selected_images="$(dist env)" || return 1
  [[ -n "$selected_images" ]] || return 1
  printf '%s\n' "$selected_images" | sed -n "s/^export [A-Z0-9_]*=//p" | tr -d "'\""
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
    printf 'kn-gate-runner:%s' "$(acceptance_tree | cut -c1-12)"
  fi
}

# --- preflight -----------------------------------------------------------------------------------

# Runner input hash, working-tree changes included: suites plus the exact verification
# tooling/schema copied by Dockerfile. A Python-only fix must not reuse an old runner.
acceptance_tree() {
  local index tree tools
  index="$(mktemp)"
  cp "$(git -C "$ROOT" rev-parse --git-path index)" "$index" 2>/dev/null || true
  local tool_inputs=(scripts/requirements-distribution.txt scripts/distribution.py scripts/oci_verify.py
    scripts/node_sdk_probe.py scripts/node_sdk_bundle.py schemas/distribution.schema.json
    kn-protocol/generated/tree-operations.json kn-protocol/schemas/tree/tree-state.json
    kn-identity/conformance/pins.env kn-identity/conformance/plan-config.json
    kn-identity/conformance/expected-skips.json kn-identity/conformance/accepted-warnings.json
    kn-identity/conformance/summarize.py)
  GIT_INDEX_FILE="$index" git -C "$ROOT" add -A acceptance "${tool_inputs[@]}" >/dev/null 2>&1 || { rm -f "$index"; return 1; }
  tree="$(GIT_INDEX_FILE="$index" git -C "$ROOT" write-tree --prefix=acceptance/)" || { rm -f "$index"; return 1; }
  tools="$(GIT_INDEX_FILE="$index" git -C "$ROOT" ls-files --stage -- "${tool_inputs[@]}")" || { rm -f "$index"; return 1; }
  rm -f "$index"
  printf '%s\n%s\n' "$tree" "$tools" | sha256sum | cut -d ' ' -f1
}

cmd_preflight() {
  acceptance
  phase_matches
  say "distribution.yaml: check"
  timeout -k 30 "$(limit preflight)" "$PY" "$ROOT/scripts/distribution.py" --file "$DIST" check
  say "the gate tooling's tests and the gate list"
  (cd "$GATE_DIR" && timeout -k 30 "$(limit preflight)" npm ci --no-audit --no-fund --silent \
    && timeout -k 30 "$(limit preflight)" npm test --silent \
    && timeout -k 30 "$(limit preflight)" node "${RUN_CLI##*/}" validate --list "$LIST") >&2
  say "preflight passed"
}

# --- prepare -------------------------------------------------------------------------------------

cmd_prepare() {
  acceptance
  phase_matches
  local image images
  if [[ "$LOCAL" == 1 ]]; then
    say "local images: no pull"
  else
    images="$(pinned_images)" || die "cannot resolve the complete pinned image list" 2
    [[ -n "$images" ]] || die "distribution pins no images" 2
    while IFS= read -r image; do
      say "pull $image"
      timeout -k 30 "$(limit pull)" docker pull -q "$image" >/dev/null
    done <<<"$images"
  fi
  image="$(runner_image)"
  if [[ -n "${KN_GATE_RUNNER_IMAGE:-}" ]]; then
    timeout -k 30 "$(limit build)" docker image inspect "$image" >/dev/null || die "no runner image $image" 2
  else
    say "build the runner image $image"
    timeout -k 30 "$(limit build)" docker build -q -f "$GATE_DIR/Dockerfile" \
      --build-arg "PLAYWRIGHT_IMAGE=$(dist get gate.playwright)" -t "$image" "$ROOT" >/dev/null
  fi
}

# --- one run -------------------------------------------------------------------------------------

stack_files() {
  dist stack-files "$1" --phase "$PHASE"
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
  timeout -k 30 "$((seconds + GRACE))" docker exec ${options[@]+"${options[@]}"} "$RUNNER" \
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
    --arg knDev "$(git -C "$ROOT" rev-parse HEAD)" \
    --arg runId "$run_id" --argjson attempt "${GITHUB_RUN_ATTEMPT:-1}" --arg url "$url" \
    --arg startedAt "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg groups "$GATE_GROUPS" \
    '{topology: $topology, run: $run, distribution: {name: $name, sha256: $sha},
      commits: {knDev: $knDev},
      workflow: ({runId: $runId, attempt: $attempt} + (if $url == "" then {} else {url: $url} end)),
      startedAt: $startedAt}
      + (if $groups == "" then {} else {groups: ($groups | split(","))} end)'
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
  local containers
  containers="$(timeout -k 30 "$seconds" docker compose "${COMPOSE[@]}" ps -a -q)" \
    || { say "cannot list every container in the project"; return 1; }
  [[ -n "$containers" ]] || { say "no container in the project"; return 1; }
  while IFS= read -r cid; do
    [[ -n "$cid" ]] || continue
    container="$(timeout -k 30 "$seconds" docker inspect "$cid")" \
      || { say "cannot inspect a project container"; return 1; }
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
  done <<<"$containers"
  ((${#entries[@]} > 0)) || { say "no container in the project"; return 1; }
  printf '%s\n' ${entries[@]+"${entries[@]}"} | jq -s 'sort_by(.container)' > "$out"
  return "$problems"
}

teardown() {
  local seconds rc=0
  if [[ "$KEEP" == 1 ]]; then
    say "KN_GATE_KEEP=1: the stack ($PROJECT) and the runner ($RUNNER) stay up"
    return 0
  fi
  seconds="$(limit teardown)"
  say "teardown"
  timeout -k 30 "$seconds" docker rm -f "$RUNNER" >/dev/null 2>&1 || rc=1
  timeout -k 30 "$seconds" docker compose "${COMPOSE[@]}" --profile oidf --profile conformance --profile kit down -v --remove-orphans >/dev/null 2>&1 \
    || { say "down -v failed: the run cannot pass"; rc=1; }
  return "$rc"
}

cmd_run() {
  local topology="$1" run="$2"
  [[ "$topology" == all-in-one || "$topology" == split ]] || usage
  [[ "$run" =~ ^[1-9][0-9]*$ ]] || usage
  [[ "$LOCAL" != 1 || -z "${GITHUB_ACTIONS:-}" ]] || die "KN_GATE_LOCAL_IMAGES is for runs off CI" 2
  [[ -z "$SUITES" || -z "${GITHUB_ACTIONS:-}" ]] || die "KN_GATE_SUITES is for runs off CI" 2
  [[ "$KEEP" != 1 || -z "${GITHUB_ACTIONS:-}" ]] || die "KN_GATE_KEEP is for runs off CI" 2
  [[ -z "$SUITES" || "$SUITES" =~ ^[a-z0-9-]+(,[a-z0-9-]+)*$ ]] || die "KN_GATE_SUITES must be comma-separated suite ids" 2
  acceptance
  phase_matches
  export_images
  KN_GATE_POSTGRES_INIT="$(cat "$ROOT/compose/postgres/10-kelta-next.sh")"
  KN_GATE_EDGE_SIGNING_KEY="$(cat "$ROOT/compose/kn/edge-assertion-signing-key.test-only.pem")"
  export KN_GATE_POSTGRES_INIT KN_GATE_EDGE_SIGNING_KEY
  # The GitHub stand-in's TEST ONLY CA, by content for compose/overlays/p3.gate.yaml (spec p3/16 C4).
  local content_env=(-e KN_GATE_POSTGRES_INIT -e KN_GATE_EDGE_SIGNING_KEY)
  if ((PHASE >= 3)); then
    KN_GATE_GITHUB_STAND_IN_CA="$(cat "$ROOT/github-stand-in/certs/ca.test-only.pem")" \
      || die "cannot read the GitHub stand-in's CA" 2
    export KN_GATE_GITHUB_STAND_IN_CA
    content_env+=(-e KN_GATE_GITHUB_STAND_IN_CA)
  fi
  # Phase 4 (spec p4/15 C3): the CA bundle core trusts (the stand-in's CA, then the module
  # fixture's), by content for compose/overlays/p4.gate.yaml and compose/overlays/split.p4.gate.yaml.
  if ((PHASE >= 4)); then
    KN_GATE_TEST_CA_BUNDLE="$(cat "$ROOT/compose/test-ca-bundle.test-only.pem")" \
      || die "cannot read the test CA bundle" 2
    export KN_GATE_TEST_CA_BUNDLE
    content_env+=(-e KN_GATE_TEST_CA_BUNDLE)
  fi
  # Phase 5 (spec p5/23 C6): the committed test-only files the Phase 5 stand-ins mount, by content
  # for compose/overlays/p5.gate.yaml and compose/overlays/split.p5.gate.yaml (Keycloak's leaf and key, LGTM's Tempo
  # config, the relay stand-in's leaf, key and login), and the pinned CLI files for the CLI cases
  # (C3: the runner has no distribution checkout), and the OpenID conformance probe's TLS front's leaf,
  # key and CA (C8, D2: compose/oidf.yaml, acceptance/identity/oidf.sh). The keys are committed test
  # files, not run secrets.
  if ((PHASE >= 5)); then
    local variable source content
    for variable in KN_GATE_KEYCLOAK_CERT=compose/keycloak/certs/keycloak.test-only.pem \
        KN_GATE_KEYCLOAK_KEY=compose/keycloak/certs/keycloak-key.test-only.pem \
        KN_GATE_LGTM_TEMPO=compose/lgtm/tempo.yaml \
        KN_GATE_RELAY_CERT=compose/mailpit-relay/certs/mailpit-relay.test-only.pem \
        KN_GATE_RELAY_KEY=compose/mailpit-relay/certs/mailpit-relay-key.test-only.pem \
        KN_GATE_RELAY_AUTH=compose/mailpit-relay/auth.test-only.txt \
        KN_GATE_OIDF_CERT=compose/oidf/certs/op.conformance.test.test-only.pem \
        KN_GATE_OIDF_KEY=compose/oidf/certs/op.conformance.test-key.test-only.pem \
        KN_GATE_OIDF_CA=compose/oidf/certs/ca.test-only.pem; do
      source="${variable#*=}" variable="${variable%%=*}"
      content="$(cat "$ROOT/$source")" || die "cannot read $source" 2
      printf -v "$variable" '%s' "$content"
      export "${variable?}"
      content_env+=(-e "$variable")
    done
    KN_GATE_CLI_PINNED_FILES="$(dist get images.kn-cli.files)" || die "distribution pins no kn-cli files" 2
    export KN_GATE_CLI_PINNED_FILES
    content_env+=(-e KN_GATE_CLI_PINNED_FILES)
  fi
  # Phase 6 (spec p6/14 R16): the browser push stand-in's program, leaf, key and root, by content for
  # compose/overlays/p6.gate.yaml and compose/overlays/split.p6.gate.yaml.
  if ((PHASE >= 6)); then
    local variable source content
    for variable in KN_GATE_PUSH_STAND_IN_SERVER=compose/push-stand-in/server.mjs \
        KN_GATE_PUSH_STAND_IN_CERT=compose/push-stand-in/certs/push-stand-in.test-only.pem \
        KN_GATE_PUSH_STAND_IN_KEY=compose/push-stand-in/certs/push-stand-in-key.test-only.pem \
        KN_GATE_PUSH_STAND_IN_ROOT=compose/push-stand-in/certs/root.test-only.pem; do
      source="${variable#*=}" variable="${variable%%=*}"
      content="$(cat "$ROOT/$source")" || die "cannot read $source" 2
      printf -v "$variable" '%s' "$content"
      export "${variable?}"
      content_env+=(-e "$variable")
    done
  fi
  # Phase 8 (spec p8/07 §6): the client document host's nginx.conf, test-only leaf and key and the URL
  # clients' documents, by content for compose/overlays/p8.gate.yaml.
  if ((PHASE >= 8)); then
    local variable source content
    for variable in KN_GATE_CLIENT_DOCS_CONF=compose/client-docs/nginx.conf \
        KN_GATE_CLIENT_DOCS_CERT=compose/client-docs/certs/client-docs.test.test-only.pem \
        KN_GATE_CLIENT_DOCS_KEY=compose/client-docs/certs/client-docs.test-key.test-only.pem \
        KN_GATE_CLIENT_DOCS_VALID=acceptance/auth/fixtures/client-docs/valid.json \
        KN_GATE_CLIENT_DOCS_WRONG_CLIENT_ID=acceptance/auth/fixtures/client-docs/wrong-client-id.json \
        KN_GATE_CLIENT_DOCS_OVER_CAP=acceptance/auth/fixtures/client-docs/over-cap.json \
        KN_GATE_CLIENT_DOCS_PRIVATE_KEY_JWT=acceptance/auth/fixtures/client-docs/private-key-jwt.json \
        KN_GATE_CLIENT_DOCS_REDIRECT_TARGET=acceptance/auth/fixtures/client-docs/redirect-target.json \
        KN_GATE_CLIENT_DOCS_FOREIGN_REDIRECT=acceptance/auth/fixtures/client-docs/foreign-redirect.json \
        KN_GATE_CLIENT_DOCS_LOOPBACK_ONLY=acceptance/auth/fixtures/client-docs/loopback-only.json; do
      source="${variable#*=}" variable="${variable%%=*}"
      content="$(cat "$ROOT/$source")" || die "cannot read $source" 2
      printf -v "$variable" '%s' "$content"
      export "${variable?}"
      content_env+=(-e "$variable")
    done
  fi
  # Phase 9 (spec p9/14 C5): Pebble's published test root, which core trusts for Pebble's directory,
  # by content for compose/overlays/p9.gate.yaml and compose/overlays/split.p9.gate.yaml; the runner
  # (env.sh kn-org-tree) fetches the root of the certificates Pebble issues with it.
  if ((PHASE >= 9)); then
    KN_GATE_PEBBLE_CA="$(cat "$ROOT/compose/pebble/pebble-minica-root.test-only.pem")" \
      || die "cannot read Pebble's test root" 2
    export KN_GATE_PEBBLE_CA
    content_env+=(-e KN_GATE_PEBBLE_CA)
  fi

  PROJECT="$PREFIX-$topology"
  RUNNER="$PROJECT-runner"
  # Phase 5 (spec p5/23 C8): compose/oidf.yaml's suite shares the runner's network namespace, so
  # every compose command of the gate stack names the runner container.
  export KN_GATE_RUNNER_CONTAINER="$RUNNER"
  local files=() file selected_stack
  selected_stack="$(stack_files "$topology")" || die "cannot resolve the phase gate stack" 2
  files=()
  while IFS= read -r line; do files+=("$line"); done <<<"$selected_stack"
  COMPOSE=(-p "$PROJECT" --project-directory "$ROOT")
  local in_runner_compose="docker compose -p $PROJECT --project-directory $IN_RUNNER"
  for file in ${files[@]+"${files[@]}"}; do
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
  timeout -k 30 "$(limit leftover)" docker compose "${COMPOSE[@]}" --profile oidf --profile conformance --profile kit down -v --remove-orphans >/dev/null 2>&1 \
    || die "could not remove the leftover stack of $PROJECT"

  json_meta "$topology" "$run" > "$stage/meta.json"
  cp "$stage/meta.json" "$dir/meta.json"

  # Prepare only when the Phase 2+ list selects the installed probe: the host builds the SDK's Node
  # package from this checkout (scripts/node_sdk_bundle.py, spec ops/monorepo D9); the runner
  # receives the private bundle only.
  local node_sdk=0
  if ((PHASE >= 2)); then
    node_sdk="$("$PY" -c 'import sys, yaml; print(int(any(s.get("id") == "kn-sdk-node" and s.get("dir") == "acceptance/sdk-node" and "probes" in s for s in yaml.safe_load(open(sys.argv[1])).get("suites", []))))' "$LIST")" || return 1
  fi
  # KN_GATE_SUITES without the probe: nothing reads the bundle.
  if [[ -n "$SUITES" && ",$SUITES," != *,kn-sdk-node,* ]]; then node_sdk=0; fi
  if ((node_sdk)); then
    timeout -k 30 "$(limit preflight)" "$PY" "$ROOT/scripts/node_sdk_bundle.py" --distribution "$DIST" --output "$stage/sdk-node" || return 1
    cp "$stage/sdk-node/receipt.json" "$dir/node-sdk-preparation.json"
  fi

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
  local network edge phase_env=(-e "KN_PHASE=$PHASE")
  if ((PHASE >= 2)); then phase_env+=(-e MAILPIT_URL=http://mailpit:8025); fi
  # The GitHub stand-in's admin API on the stack's network (compose/github-stand-in.yaml, spec
  # p3/15 C18): env.sh's kn-automation keeps it over its local default.
  if ((PHASE >= 3)); then phase_env+=(-e GITHUB_STAND_IN_URL=http://github-stand-in:8080); fi
  # Phase 4 (spec p4/15 C3): core fetches and calls the module fixture, which the modules suite's
  # worker runs in this container, as `module-fixture` on the stack's network.
  local runner_net=() runner_extra=()
  if ((PHASE >= 4)); then
    runner_net+=(--network-alias module-fixture)
  fi
  # Phase 5 (spec p5/23 C4): kn-notify fetches the SNS fixture, which the platform-modules suite's
  # worker runs in this container, as `sns-fixture` on the stack's network; the suites reach Keycloak
  # and the relay stand-in's Mailpit API there too.
  if ((PHASE >= 5)); then
    runner_net+=(--network-alias sns-fixture)
    # The OpenID conformance suite (spec p5/23 C8) shares this container's network namespace and
    # its /etc/hosts: its browser follows redirects to the suite's own host, and its nginx proxies
    # to `server`, the suite server on 127.0.0.2; the https issuer's host is the probe's TLS front
    # on 127.0.0.3 (spec D2).
    runner_net+=(--add-host suite.conformance.test:127.0.0.1 --add-host server:127.0.0.2)
    runner_net+=(--add-host op.conformance.test:127.0.0.3)
    phase_env+=(-e KN_GATE_RUNNER_CONTAINER)
    phase_env+=(-e KEYCLOAK_URL=https://keycloak:8443 -e RELAY_MAILPIT_URL=http://mailpit-relay:8025)
  fi
  # The browser push stand-in's admin API on the stack's network (compose/push-stand-in.yaml).
  if ((PHASE >= 6)); then phase_env+=(-e PUSH_STAND_IN_URL=http://push-stand-in:8080); fi
  # P6.16's test provider recorder forwards billing to the stack's stripe-mock and exposes
  # session evidence only inside the runner. The Phase 6 gate overlay names this runner alias.
  if ((PHASE >= 6)); then
    runner_extra+=(--stripe-capture)
  fi
  network="$(jq -r '.networks.default.name' "$stage/config.json")"
  edge="$(edge_service "$topology")"
  timeout -k 30 "$(limit up)" docker run -d --name "$RUNNER" --network "$network" ${runner_net[@]+"${runner_net[@]}"} \
    --add-host app.localhost:127.0.0.1 --add-host auth.app.localhost:127.0.0.1 \
    --tmpfs /run/kn-gate:mode=0700 -v "$SOCKET:/var/run/docker.sock" \
    ${IMAGE_ENV[@]+"${IMAGE_ENV[@]}"} "${phase_env[@]}" "${content_env[@]}" \
    "$(runner_image)" node acceptance/gate/loopback.mjs --target "$edge:8080" ${runner_extra[@]+"${runner_extra[@]}"} >/dev/null
  # The stack files, copied: on a homelab runner the daemon cannot see this checkout.
  timeout -k 30 "$(limit up)" docker exec "$RUNNER" mkdir -p "$IN_RUNNER/scripts" "$RUN_OUT"
  local copied=' '
  # `compose` holds every overlay (compose/overlays/), the authz-fault one included.
  for file in compose.yaml compose.split.yaml compose scripts/stack-origin.sh ${files[@]+"${files[@]}"}; do
    [[ "$copied" != *" $file "* ]] || continue
    copied+="$file "
    timeout -k 30 "$(limit up)" docker cp "$ROOT/$file" "$RUNNER:$IN_RUNNER/$file"
  done
  timeout -k 30 "$(limit up)" docker cp "$stage/meta.json" "$RUNNER:$RUN_OUT/meta.json"
  timeout -k 30 "$(limit up)" docker cp "$stage/images.json" "$RUNNER:$RUN_OUT/images.json"
  if ((node_sdk)); then
    # `docker cp` cannot reach a tmpfs mount: its files land under the mount, out of the runner's
    # sight. These go through the runner's own tar, as root, the owner the probe's checks expect.
    tar -C "$stage" -cf - sdk-node \
      | timeout -k 30 "$(limit up)" docker exec -i "$RUNNER" tar --no-same-owner -xf - -C /run/kn-gate
    timeout -k 30 "$(limit up)" docker exec -i "$RUNNER" sh -c 'cat > /run/kn-gate/selected-distribution.yaml' <"$DIST"
  fi
  if ((PHASE >= 2)); then
    # The config and export suites run the pinned kn binary (KN_CONFIG_BIN): the pinned kn
    # image's own static binary, copied through a stopped container, never built here.
    local kn_box
    kn_box="$(timeout -k 30 "$(limit up)" docker create "$KN_IMAGE")" || die "cannot create a container of KN_IMAGE"
    timeout -k 30 "$(limit up)" docker cp "$kn_box:/usr/local/bin/kn" - \
      | timeout -k 30 "$(limit up)" docker exec -i -u 0 "$RUNNER" tar --no-same-owner -xf - -C /usr/local/bin \
      || { docker rm -f "$kn_box" >/dev/null 2>&1; die "cannot copy the kn binary into the runner"; }
    # Removing the stopped box is cleanup: a ZFS daemon answers it 'dataset is busy' now and then
    # right after the copy, so it is tried again and never fails the run.
    timeout -k 30 "$(limit up)" docker rm -f "$kn_box" >/dev/null 2>&1 \
      || { sleep 5; timeout -k 30 "$(limit up)" docker rm -f "$kn_box" >/dev/null 2>&1; } \
      || say "$topology run $run: the kn binary's container $kn_box was not removed"
  fi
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
      -e KN_GATE_PG_PASSWORD=postgres -e "KN_PHASE=$PHASE" -- \
      bash -c 'exec acceptance/gate/fixtures.sh > /out/fixtures.out 2> /out/fixtures.log'; then
    say "the fixtures failed (fixtures.log): no suite runs"
    # Emit only a closed static classification, even if credential inventory is incomplete.
    # Raw fixture output still cannot leave the runner without the normal secret scan.
    in_runner "$(limit verdict)" -- node acceptance/gate/fixture-diagnostic.mjs \
      >"$dir/fixture-diagnostic.json" || true
    failed=1
  fi

  if ((failed == 0)); then
    run_suites "$topology" "$stage"
  fi

  say "$topology run $run: verdict"
  local verdict=0
  in_runner "$(limit verdict)" -- node "$RUN_CLI" verdict --list "$RUN_LIST" --run-dir "$RUN_OUT" >&2 || verdict=$?

  say "$topology run $run: container logs"
  in_runner "$(limit teardown)" -e "PROJECT=$PROJECT" -- bash -c '
    mkdir -p /out/logs
    for c in $(docker ps -a --filter "label=com.docker.compose.project=$PROJECT" --format "{{.Names}}"); do
      docker logs --timestamps "$c" > "/out/logs/$c.log" 2>&1 || true
    done' || say "the container logs are incomplete"

  if ((failed)); then
    # Only fixed authorization reasons/counters and numeric state leave an unscanned run.
    in_runner "$(limit verdict)" -- node acceptance/gate/authz-diagnostic.mjs \
      >"$dir/authorization-diagnostic.json" || true
  fi

  say "$topology run $run: secret scan"
  local scan=0
  # A fixture failure leaves no fixtures file, only the inventory of what the fixtures minted
  # (`$SECRETS.minted`): the scan reads that, so the failure's log can leave (gate run 43640217369).
  if timeout -k 30 "$(limit verdict)" docker exec "$RUNNER" sh -c 'test -f "$1" || test -f "$1.minted"' - "$SECRETS"; then
    in_runner "$(scan_limit)" -e "KN_GATE_SECRETS=$SECRETS" -- acceptance/gate/scan-secrets.sh "$RUN_OUT" \
      >"$stage/scan.txt" 2>&1 || scan=$?
  else
    printf 'secret-scan: private fixture inventory is missing; output is incomplete\n' >"$stage/scan.txt"
    scan=2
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
    failed_locations "$dir"
    return 1
  fi
  cp "$stage/scan.txt" "$dir/secret-scan.txt"
  timeout -k 30 "$(limit teardown)" docker cp "$RUNNER:$RUN_OUT/." "$dir/"

  {
    local cleanup=0 sealed=0
    teardown || cleanup=$?
    # Cleanup was explicitly attempted and is now part of the result. Do not turn a failed
    # first cleanup into a passing retry through the EXIT trap.
    # shellcheck disable=SC2064 # the staging path is fixed now
    trap "rm -rf '$stage'" EXIT
    jq -n --argjson fixtures "$failed" --argjson scan "$scan" --argjson cleanup "$cleanup" \
      '{fixtures:($fixtures==0),digests:true,secretScan:($scan==0),cleanup:($cleanup==0)}' > "$stage/checks.json"
    if ! timeout -k 30 "$(limit verdict)" node "$ROOT/$RUN_CLI" receipt --list "$LIST" \
      --run-dir "$dir" --execution "$stage/checks.json" --out "$stage/execution.json" >&2; then
      sealed=1
    elif ! timeout -k 30 "$(limit verdict)" node "$ROOT/$RUN_CLI" seal --list "$LIST" \
      --run-dir "$dir" --execution "$stage/execution.json" >&2; then sealed=1; fi
    if ((sealed != 0)); then verdict=1; fi
  }

  if [[ -n "${GITHUB_STEP_SUMMARY:-}" && -f "$dir/summary.md" ]]; then
    { printf '## %s, run %s\n\n' "$topology" "$run"; cat "$dir/summary.md"; printf '\n'; } >> "$GITHUB_STEP_SUMMARY"
  fi
  if ((failed == 0 && verdict == 0 && scan == 0 && cleanup == 0)); then
    say "$topology run $run: passed"
    return 0
  fi
  say "$topology run $run: not passed (verdict $verdict, secret scan $scan, fixtures $failed)"
  return 1
}

# failed_locations <run dir>: a run whose output stays in the runner still names its failed cases,
# by closed facts alone (acceptance/gate/failure-locations.mjs: suite, file, declared line,
# outcome; no title, error or log text), in failed-case-locations.json and the job log.
failed_locations() {
  local dir="$1"
  if in_runner "$(limit verdict)" -- node acceptance/gate/failure-locations.mjs --list "$RUN_LIST" \
    --run-dir "$RUN_OUT" >"$dir/failed-case-locations.json" 2>/dev/null; then
    jq -r '.cases[] | "failed: \(.suite // "?") \(.file // "?"):\(.line // "?") \(.outcome)"' \
      "$dir/failed-case-locations.json" | while IFS= read -r line; do say "$line"; done
  else
    rm -f "$dir/failed-case-locations.json"
    say "the failed cases' locations are unavailable"
  fi
}

# Every step of the topology's plan, in order; every one runs even after a failure (the verdict
# judges).
# restore_images: pull again every pinned image that left the daemon since `prepare`. The stacks
# share the runner node's Docker, where other jobs may remove an image no container uses yet: the
# kit's image is first run hours into a run (gate run 46718814366 lost it, and 211 cases). A step
# runs in the runner container, which has the daemon's socket but not this job's registry login,
# so only the host can pull it back.
restore_images() {
  [[ "$LOCAL" != 1 ]] || return 0
  local image images
  images="$(pinned_images)" || die "cannot resolve the complete pinned image list" 2
  while IFS= read -r image; do
    if ! timeout -k 30 "$(limit pull)" docker image inspect -f '{{.Id}}' "$image" >/dev/null 2>&1; then
      say "pull $image again: it left the daemon"
      timeout -k 30 "$(limit pull)" docker pull -q "$image" >/dev/null || say "cannot pull $image again"
    fi
  done <<<"$images"
}

run_suites() {
  local topology="$1" stage="$2" plan count i
  plan="$stage/plan.json"
  in_runner "$(limit verdict)" -- node "$RUN_CLI" plan --list "$RUN_LIST" --topology "$topology" --groups "$GATE_GROUPS" > "$plan"
  if [[ -n "$SUITES" ]]; then
    jq --arg s "$SUITES" '($s | split(",")) as $keep | [.[] | select(.id as $id | $keep | index($id))]' \
      "$plan" > "$plan.selected" && mv "$plan.selected" "$plan"
    say "KN_GATE_SUITES: $(jq -r 'map(.id) | join(", ")' "$plan") of the list"
    [[ "$(jq 'length' "$plan")" != 0 ]] || say "KN_GATE_SUITES names no suite of this topology's plan"
  fi
  count="$(jq 'length' "$plan")"

  # The listings first (R4), each through env.sh, so the list sees what the run sees.
  for ((i = 0; i < count; i++)); do
    local step id fixture kind dir seconds env=() args=()
    step="$(jq -c ".[$i]" "$plan")"
    kind="$(jq -r '.kind' <<<"$step")"
    [[ "$kind" == playwright ]] || continue
    id="$(jq -r '.id' <<<"$step")"
    fixture="$(jq -r '.fixture // .id' <<<"$step")"
    dir="$(jq -r '.dir' <<<"$step")"
    seconds="$(jq -r '.timeout' <<<"$step")"
    env=()
    while IFS= read -r line; do env+=("$line"); done < <(jq -r '.env | to_entries[] | "-e", "\(.key)=\(.value)"' <<<"$step")
    args=()
    while IFS= read -r line; do args+=("$line"); done < <(jq -r '.args[]' <<<"$step")
    say "list $id"
    in_runner "$seconds" -w "/work/$dir" ${env[@]+"${env[@]}"} -e "KN_GATE_SECRETS=$SECRETS" -- bash -c \
      'mkdir -p "/out/$0" && exec "$@" > "/out/$0/list.json" 2> "/out/$0/list.err"' "$id" \
      /work/acceptance/gate/env.sh "$fixture" -- npx playwright test --list --reporter=json ${args[@]+"${args[@]}"} \
      || say "listing $id failed (list.err)"
  done
  in_runner "$(limit verdict)" -- node "$RUN_CLI" resolve --list "$RUN_LIST" --run-dir "$RUN_OUT" >&2 \
    || say "resolve found problems (cases.json): the verdict fails the run on them"

  for ((i = 0; i < count; i++)); do
    local step id fixture kind dir seconds script scripts env=() args=()
    step="$(jq -c ".[$i]" "$plan")"
    id="$(jq -r '.id' <<<"$step")"
    fixture="$(jq -r '.fixture // .id' <<<"$step")"
    kind="$(jq -r '.kind' <<<"$step")"
    dir="$(jq -r '.dir' <<<"$step")"
    env=()
    while IFS= read -r line; do env+=("$line"); done < <(jq -r '.env | to_entries[] | "-e", "\(.key)=\(.value)"' <<<"$step")
    restore_images
    if [[ "$kind" == playwright ]]; then
      seconds="$(jq -r '.timeout' <<<"$step")"
      args=()
      while IFS= read -r line; do args+=("$line"); done < <(jq -r '.args[]' <<<"$step")
      say "run $id (${seconds}s)"
      in_runner "$seconds" -w "/work/$dir" ${env[@]+"${env[@]}"} -e "KN_GATE_SECRETS=$SECRETS" \
        -e "PLAYWRIGHT_JSON_OUTPUT_NAME=$RUN_OUT/$id/results.json" -- bash -c \
        'mkdir -p "/out/$0" && exec "$@" > "/out/$0/run.log" 2>&1' "$id" \
        /work/acceptance/gate/env.sh "$fixture" -- npx playwright test --reporter=/work/acceptance/gate/redact-reporter.mjs,json,line ${args[@]+"${args[@]}"} \
        || say "$id: not every case passed (run.log)"
    else
      scripts=()
      while IFS= read -r line; do scripts+=("$line"); done < <(jq -r '.scripts[] | "\(.script) \(.timeout)"' <<<"$step")
      for script in ${scripts[@]+"${scripts[@]}"}; do
        seconds="${script##* }"
        script="${script% *}"
        say "run $id $script (${seconds}s)"
        if [[ "$PHASE" -ge 2 && "$id" == kn-sdk-node && "$dir" == acceptance/sdk-node ]]; then
          env+=(-e KN_NODE_SDK_PREPARED=/run/kn-gate/sdk-node -e KN_NODE_SDK_DISTRIBUTION=/run/kn-gate/selected-distribution.yaml)
        fi
        in_runner "$seconds" -w "/work/$dir" ${env[@]+"${env[@]}"} -e "KN_GATE_SECRETS=$SECRETS" -- bash -c \
          'mkdir -p "/out/$0"; s="$1"; shift; "$@" > "/out/$0/$s.out" 2> "/out/$0/$s.err"; rc=$?; echo "$rc" > "/out/$0/$s.rc"; exit "$rc"' \
          "$id" "$script" /work/acceptance/gate/env.sh "$id" "$script" -- "./$script" \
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
  phase_matches
  local out="$1"
  shift
  (cd "$GATE_DIR" && timeout -k 30 "$(limit report)" npm ci --no-audit --no-fund --silent) >&2
  if ! grep -q '^groups:' "$LIST"; then
    timeout -k 30 "$(limit report)" node "$ROOT/$RUN_CLI" merge --list "$LIST" --out "$out" "$@"
    return
  fi
  # A grouped list (spec p6/11 C3): one evidence file per group the runs ran, each judged alone.
  local groups group rc=0
  mkdir -p "$out"
  groups="$(timeout -k 30 "$(limit report)" node "$ROOT/$RUN_CLI" groups --list "$LIST" "$@")" || return 2
  [[ -n "$groups" ]] || die "no run verdict names a gate group" 2
  while IFS= read -r group; do
    say "merge group $group"
    timeout -k 30 "$(limit report)" node "$ROOT/$RUN_CLI" merge --list "$LIST" --group "$group" \
      --out "$out/p$PHASE-$group-gate.json" "$@" || rc=1
  done <<<"$groups"
  return "$rc"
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
