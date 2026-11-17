#!/usr/bin/env bash
# Self-test of config.yml, the configuration repositories' reusable workflow (spec p2/37 R5–R11).
# Checks its shape with yq, then extracts each step's script and runs it against stubs of `kn`,
# `gh`, `docker` and `jq`'s inputs, on every branch: the fork stop, the Environment policy, plan,
# drift, the comment and status, the destructive gate and the apply.
# Usage: selftest-config.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../workflows/config.yml"
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

failures=0
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; failures=$((failures + 1)); }
expect() { # expect <name> <expected> <actual>
  if [ "$2" = "$3" ]; then pass "$1"; else fail "$1 (expected '$2', got '$3')"; fi
}
q() { "${yq[@]}" "$1" < "$workflow"; }

# ---- Shape (R5, R6, R7, R11) ----------------------------------------------------------------
expect "only workflow_call triggers it: no pull_request_target, no pull_request" "workflow_call" "$(q '.on | keys | join(",")')"
expect "the fork stop is the plan job's first step" "fork-stop" "$(q '.jobs.plan.steps[0].id')"
expect "apply needs plan" "plan" "$(q '.jobs.apply.needs')"
expect "apply runs in the protected Environment" '${{ inputs.apply-github-environment }}' "$(q '.jobs.apply.environment')"
expect "apply never cancels a running apply" "false" "$(q '.jobs.apply.concurrency.cancel-in-progress')"
expect "the destructive path takes plan-digest and allow-destructive" "string boolean" \
  "$(q '.on.workflow_call.inputs.plan-digest.type') $(q '.on.workflow_call.inputs.allow-destructive.type')"
expect "the token is a secret input, never an argument" "false" "$(q '.on.workflow_call.secrets.KN_API_TOKEN.required')"
expect "no step passes the token on a command line" "0" "$(grep -c 'KN_API_TOKEN"' "$workflow" || true)"
expect "the checkout keeps no credentials" "false false" \
  "$(q '[.jobs.plan.steps[] | select(.uses == "actions/checkout@v7") | .with.persist-credentials] | join(" ")') $(q '[.jobs.apply.steps[] | select(.uses == "actions/checkout@v7") | .with.persist-credentials] | join(" ")')"
expect "every step of both jobs has a timeout or is an action" "0" \
  "$(q '[.jobs[].steps[] | select(.run != null and .["timeout-minutes"] == null)] | length')"

step() { q ".jobs.$1.steps[] | select(.id == \"$2\") | .run"; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bin="$work/bin"
mkdir -p "$bin"
export STUB_LOG="$work/calls.log"

# Stubs: `kn` writes a plan file and exits $KN_EXIT; `gh` logs and answers $GH_ANSWER; `docker` logs.
cat > "$bin/kn" <<'EOF'
#!/usr/bin/env bash
echo "kn $*" >> "$STUB_LOG"
out=""
while [ $# -gt 0 ]; do case "$1" in --out) out=$2; shift 2 ;; *) shift ;; esac; done
[ -z "$out" ] || printf '{"digest": "%s", "destructive": %s}\n' "${KN_DIGEST:-d}" "${KN_DESTRUCTIVE:-false}" > "$out"
echo "plan ${KN_DIGEST:-d}: 1 steps"
exit "${KN_EXIT:-0}"
EOF
cat > "$bin/gh" <<'EOF'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
printf '%s' "${GH_ANSWER:-}"
EOF
cat > "$bin/docker" <<'EOF'
#!/usr/bin/env bash
echo "docker $*" >> "$STUB_LOG"
[ "$1" = create ] && echo cid
exit 0
EOF
chmod +x "$bin/kn" "$bin/gh" "$bin/docker"

# run <job> <step id> [VAR=value…]: the step's script, with the stubs first on PATH.
run() {
  local job=$1 id=$2 script
  shift 2
  script=$(step "$job" "$id")
  [ -n "$script" ] || { echo "no step $job/$id"; return 2; }
  : > "$STUB_LOG"
  export RUNNER_TEMP="$work/tmp" GITHUB_OUTPUT="$work/out" GITHUB_STEP_SUMMARY="$work/summary" GITHUB_PATH="$work/path"
  mkdir -p "$RUNNER_TEMP" && : > "$GITHUB_OUTPUT"
  # Actions runs a step as `bash -e {0}`; run it the same way, so `-e` is in effect here too.
  env PATH="$bin:$PATH" "$@" bash -e -c "$script" > "$work/stdout" 2>&1
}
verdict() { if run "$@"; then echo pass; else echo fail; fi; }

base=(REPOSITORY=o/r DEFAULT_BRANCH=main PLAN_DIGEST= ALLOW_DESTRUCTIVE=false)
digest=$(printf 'a%.0s' $(seq 64))

# ---- The fork stop (R6, R7) -----------------------------------------------------------------
expect "plan from workflow_run of this repository runs" pass \
  "$(verdict plan fork-stop "${base[@]}" OPERATION=plan EVENT_NAME=workflow_run HEAD_REPOSITORY=o/r REF=refs/heads/main)"
expect "plan of a fork's head stops" fail \
  "$(verdict plan fork-stop "${base[@]}" OPERATION=plan EVENT_NAME=workflow_run HEAD_REPOSITORY=fork/r REF=refs/heads/main)"
expect "plan from a pull request's own workflow stops" fail \
  "$(verdict plan fork-stop "${base[@]}" OPERATION=plan EVENT_NAME=pull_request HEAD_REPOSITORY=o/r REF=refs/pull/1/merge)"
expect "apply on a push to the default branch runs" pass \
  "$(verdict plan fork-stop "${base[@]}" OPERATION=apply EVENT_NAME=push REF=refs/heads/main)"
expect "apply on another branch stops" fail \
  "$(verdict plan fork-stop "${base[@]}" OPERATION=apply EVENT_NAME=push REF=refs/heads/feature)"
expect "allow-destructive on a push stops" fail \
  "$(verdict plan fork-stop REPOSITORY=o/r DEFAULT_BRANCH=main OPERATION=apply EVENT_NAME=push REF=refs/heads/main PLAN_DIGEST="$digest" ALLOW_DESTRUCTIVE=true)"
expect "a dispatch with a malformed digest stops" fail \
  "$(verdict plan fork-stop REPOSITORY=o/r DEFAULT_BRANCH=main OPERATION=apply EVENT_NAME=workflow_dispatch REF=refs/heads/main PLAN_DIGEST=abc ALLOW_DESTRUCTIVE=true)"
expect "a dispatch with a digest and allow-destructive runs" pass \
  "$(verdict plan fork-stop REPOSITORY=o/r DEFAULT_BRANCH=main OPERATION=apply EVENT_NAME=workflow_dispatch REF=refs/heads/main PLAN_DIGEST="$digest" ALLOW_DESTRUCTIVE=true)"
expect "drift on a schedule runs" pass \
  "$(verdict plan fork-stop "${base[@]}" OPERATION=drift EVENT_NAME=schedule REF=refs/heads/main)"

# ---- The Environment policy (R10) -------------------------------------------------------------
expect "an Environment open to every branch stops the run" fail \
  "$(verdict plan env-policy REPOSITORY=o/r PLAN_GITHUB_ENVIRONMENT=p APPLY_GITHUB_ENVIRONMENT=a GH_ANSWER=null)"
expect "Environments limited to the default branch pass" pass \
  "$(verdict plan env-policy REPOSITORY=o/r PLAN_GITHUB_ENVIRONMENT=p APPLY_GITHUB_ENVIRONMENT=a GH_ANSWER='{"protected_branches":true}')"

# ---- Plan and drift (R6, R8) ------------------------------------------------------------------
plan_env=(OPERATION=plan ENVIRONMENT=default TREE_PATH=. BASE_URL=http://h/t KN_API_TOKEN=t)
expect "an empty plan passes" pass "$(verdict plan plan "${plan_env[@]}" KN_EXIT=0)"
expect "a plan with changes passes (exit 3)" pass "$(verdict plan plan "${plan_env[@]}" KN_EXIT=3)"
expect "a failed plan fails" fail "$(verdict plan plan "${plan_env[@]}" KN_EXIT=1)"
run plan plan "${plan_env[@]}" KN_EXIT=0 || true
expect "plan runs kn with --mode full --detailed-exitcode" 1 "$(grep -c -- '--mode full --detailed-exitcode' "$STUB_LOG")"
expect "plan never runs kn with the token as an argument" 0 "$(grep -c -- 't$\|--token ' "$STUB_LOG" || true)"
expect "drift fails on a non-empty plan" fail \
  "$(verdict plan plan OPERATION=drift ENVIRONMENT=default TREE_PATH=. BASE_URL=http://h/t KN_API_TOKEN=t KN_EXIT=3)"
expect "drift passes on an empty plan" pass \
  "$(verdict plan plan OPERATION=drift ENVIRONMENT=default TREE_PATH=. BASE_URL=http://h/t KN_API_TOKEN=t KN_EXIT=0)"

# ---- Comment and status (R6) ------------------------------------------------------------------
mkdir -p "$work/tmp" && echo "plan d: 1 steps" > "$work/tmp/plan.txt"
run plan status REPOSITORY=o/r HEAD_SHA=s ENVIRONMENT=default PLAN_OUTCOME=success || true
expect "a successful plan sets the status success" 1 "$(grep -c 'statuses/s -f state=success -f context=config plan / default' "$STUB_LOG")"
run plan status REPOSITORY=o/r HEAD_SHA=s ENVIRONMENT=default PLAN_OUTCOME=failure || true
expect "a failed plan sets the status failure" 1 "$(grep -c 'state=failure' "$STUB_LOG")"
run plan comment REPOSITORY=o/r HEAD_SHA=s ENVIRONMENT=default PLAN_OUTCOME=success GH_ANSWER=7 || true
expect "the comment is posted or updated in place" 1 "$(grep -c 'issues/comments/7\|issues/7/comments -f' "$STUB_LOG")"

# ---- The destructive gate (R7) ----------------------------------------------------------------
gate() { verdict plan destructive-gate "$@"; }
expect "a non-destructive plan applies on a push" pass \
  "$(gate EVENT_NAME=push DESTRUCTIVE=false DIGEST="$digest" PLAN_DIGEST= ALLOW_DESTRUCTIVE=false)"
expect "a destructive plan stops at plan on a push" fail \
  "$(gate EVENT_NAME=push DESTRUCTIVE=true DIGEST="$digest" PLAN_DIGEST= ALLOW_DESTRUCTIVE=false)"
expect "a destructive plan applies by dispatch with its digest" pass \
  "$(gate EVENT_NAME=workflow_dispatch DESTRUCTIVE=true DIGEST="$digest" PLAN_DIGEST="$digest" ALLOW_DESTRUCTIVE=true)"
expect "a dispatch whose digest is not the fresh plan's stops" fail \
  "$(gate EVENT_NAME=workflow_dispatch DESTRUCTIVE=true DIGEST="$digest" PLAN_DIGEST="${digest%a}b" ALLOW_DESTRUCTIVE=true)"
expect "a dispatch without allow-destructive stops" fail \
  "$(gate EVENT_NAME=workflow_dispatch DESTRUCTIVE=true DIGEST="$digest" PLAN_DIGEST="$digest" ALLOW_DESTRUCTIVE=false)"

# ---- Apply (R7, R9) ---------------------------------------------------------------------------
mkdir -p "$work/tmp/plan" && printf '{"digest": "%s"}\n' "$digest" > "$work/tmp/plan/plan.json"
apply_env=(ENVIRONMENT=default TREE_PATH=. BASE_URL=http://h/t KN_API_TOKEN=t)
expect "apply sends the reviewed plan" pass "$(verdict apply apply "${apply_env[@]}" DIGEST="$digest" ALLOW_DESTRUCTIVE=false)"
expect "apply refuses a plan file that is not the reviewed one" fail \
  "$(verdict apply apply "${apply_env[@]}" DIGEST=other ALLOW_DESTRUCTIVE=false)"
run apply apply "${apply_env[@]}" DIGEST="$digest" ALLOW_DESTRUCTIVE=true || true
expect "an allowed destructive apply passes --allow-destructive" 1 "$(grep -c -- '--allow-destructive' "$STUB_LOG")"
expect "a failed apply fails the job" fail "$(verdict apply apply "${apply_env[@]}" DIGEST="$digest" ALLOW_DESTRUCTIVE=false KN_EXIT=1)"

# ---- Extraction (R5) --------------------------------------------------------------------------
expect "kn comes out of an image by digest" fail "$(verdict plan extract KN_IMAGE=ghcr.io/kelta-io/kn:latest)"
run plan extract KN_IMAGE="ghcr.io/kelta-io/kn@sha256:$digest" GITHUB_TOKEN=t GITHUB_ACTOR=a || true
expect "the binary is copied out with docker create and docker cp, not a bind mount" "1 1 0" \
  "$(grep -c '^docker create' "$STUB_LOG") $(grep -c '^docker cp cid:/usr/local/bin/kn' "$STUB_LOG") $(grep -c -- '-v \|--mount' "$STUB_LOG" || true)"
expect "a GHCR image is read with the job token on stdin, in a config removed afterwards" "1 0 no" \
  "$(grep -c '^docker login ghcr.io -u a --password-stdin' "$STUB_LOG") $(grep -c -- '-p \|--password ' "$STUB_LOG" || true) $([ -e "$work/tmp/docker-config" ] && echo yes || echo no)"
run plan extract KN_IMAGE="registry.example.com/kn@sha256:$digest" || true
expect "another registry's image is pulled without a login" "0" "$(grep -c '^docker login' "$STUB_LOG" || true)"

exit $((failures > 0))
