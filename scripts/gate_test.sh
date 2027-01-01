#!/usr/bin/env bash
# shellcheck disable=SC2016,SC2086 # the stubs' '$…' are theirs; STUB_ENV and EXTRA split on purpose
# Tests of scripts/gate.sh (spec p1/12 → Test map: R3, R8, R12, R21, R22, R23; spec
# ops/acceptance-in-kn-dev → Test map; spec p3/16 → Test map: C4) against stubs
# of docker, timeout, curl, npm and node on PATH; distribution.py runs for real (`check` stubbed),
# so this needs the Python of scripts/requirements-distribution.txt (KN_GATE_TEST_PYTHON, else
# python3). No Docker, no network.
#
#   scripts/gate_test.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
GATE="$ROOT/scripts/gate.sh"
# An absolute path: the stub `python` below goes first on PATH, and a bare `python` would be it.
REAL_PY="$(command -v "${KN_GATE_TEST_PYTHON:-python3}")" || { echo "no ${KN_GATE_TEST_PYTHON:-python3} on PATH" >&2; exit 2; }
T="$(mktemp -d)"
trap '[[ -n "${KEEP:-}" ]] || rm -rf "$T"' EXIT
[[ -z "${KEEP:-}" ]] || echo "T=$T"
failures=0

# --- the stubs ------------------------------------------------------------------------------------

mkdir -p "$T/bin"
# timeout: records its arguments and runs the command, marked as under a timeout.
cat >"$T/bin/timeout" <<'EOF'
#!/usr/bin/env bash
printf 'timeout %s\n' "$*" >>"$STUB_LOG"
args=("$@")
i=0
while [[ "${args[$i]}" == -* ]]; do
  case "${args[$i]}" in -k | -s) i=$((i + 2)) ;; *) i=$((i + 1)) ;; esac
done
i=$((i + 1))
STUB_UNDER_TIMEOUT=1 exec "${args[@]:$i}"
EOF
# docker: records each call ("docker[timeout]" or "docker[bare]") and plays a stack of one
# kn-core container whose image is KN_CORE_IMAGE's (STUB_BAD_DIGEST: another digest). `compose up`
# and `run` also record the KN_GATE_GITHUB_STAND_IN_CA and KN_GATE_TEST_CA_BUNDLE they receive
# (<unset> when none).
cat >"$T/bin/docker" <<'EOF'
#!/usr/bin/env bash
printf 'docker[%s] %s\n' "$([[ -n "${STUB_UNDER_TIMEOUT:-}" ]] && echo timeout || echo bare)" "$*" >>"$STUB_LOG"
all=" $* "
digest="${KN_CORE_IMAGE##*@}"
case "$1" in
  compose)
    case "$all" in
      *" config "*)
        jq -n --arg image "$KN_CORE_IMAGE" '{services: {"kn-core": {image: $image}}, networks: {default: {name: "stub_default"}}}' ;;
      *" ps "*) echo c1 ;;
      *" up "*)
        printf '%s' "${KN_GATE_GITHUB_STAND_IN_CA-<unset>}" >"$STUB_LOG.ca-up"
        printf '%s' "${KN_GATE_TEST_CA_BUNDLE-<unset>}" >"$STUB_LOG.bundle-up"
        printf '%s' "${KN_GATE_RELAY_AUTH-<unset>}" >"$STUB_LOG.relay-auth-up"
        exit "${STUB_UP:-0}" ;;
      *" down "*)
        if [[ -n "${STUB_CLEANUP_FAIL:-}" ]]; then
          n=$(($(cat "$STUB_LOG.down-count" 2>/dev/null || echo 0) + 1))
          echo "$n" > "$STUB_LOG.down-count"
          if ((n > 1)); then exit 1; fi
        fi ;;
    esac ;;
  inspect)
    jq -n --arg image "$KN_CORE_IMAGE" \
      '[{Name: "/stub-kn-core-1", Config: {Image: $image, Labels: {"com.docker.compose.service": "kn-core"}}, Image: ("sha256:" + ("a" * 64))}]' ;;
  pull)
    [[ "${2:-}" != -q || "${3:-}" != "${STUB_IMAGE_GONE:-}" ]] || touch "$STUB_LOG.pulled-back" ;;
  image)
    # STUB_IMAGE_GONE: the daemon lost that image until it is pulled again.
    if [[ -n "${STUB_IMAGE_GONE:-}" && "$all" == *" inspect -f {{.Id}} $STUB_IMAGE_GONE "* && ! -e "$STUB_LOG.pulled-back" ]]; then
      exit 1
    fi
    [[ -n "${STUB_BAD_DIGEST:-}" ]] && digest="sha256:$(printf 'b%.0s' {1..64})"
    printf '["ghcr.io/kelta-io/kn-core@%s"]\n' "$digest" ;;
  logs) echo "loopback: listening on 127.0.0.1:8080, forwarding to kn-edge:8080" ;;
  run)
    printf '%s' "${KN_GATE_GITHUB_STAND_IN_CA-<unset>}" >"$STUB_LOG.ca-run"
    printf '%s' "${KN_GATE_TEST_CA_BUNDLE-<unset>}" >"$STUB_LOG.bundle-run"
    printf '%s' "${KN_GATE_CLI_PINNED_FILES-<unset>}" >"$STUB_LOG.cli-files-run"
    echo runner-id ;;
  exec)
    case "$all" in
      *" test -f "*) [[ -z "${STUB_NO_SECRETS:-}" ]] || exit 1 ;;
      *"verdict.mjs plan "*) cat "$STUB_PLAN" ;;
      *"verdict.mjs verdict "*) exit "${STUB_VERDICT:-0}" ;;
      *"failure-locations.mjs "*)
        echo '{"kind":"failed-case-locations","failed":1,"cases":[{"suite":"kn-api","file":"acceptance/api/tests/a.spec.ts","line":7,"outcome":"timedOut"}]}' ;;
      *"scan-secrets.sh "*)
        if [[ -n "${STUB_SCAN_INCOMPLETE:-}" ]]; then echo "secret-scan: incomplete"; exit 2; fi
        if [[ -n "${STUB_SCAN_HIT:-}" ]]; then echo "secret-scan: a secret is in /out/kn-api/run.log"; exit 1; fi ;;
    esac ;;
esac
exit 0
EOF
# curl: records any call; the gate reads no other repository, so nothing should call it.
cat >"$T/bin/curl" <<'EOF'
#!/usr/bin/env bash
printf 'curl %s\n' "$*" >>"$STUB_LOG"
exit 0
EOF
for tool in npm node; do
  printf '#!/usr/bin/env bash\nprintf "%s %%s\\n" "$*" >>"$STUB_LOG"\n' "$tool" >"$T/bin/$tool"
done
# date: a new local run id on every call, as runs minutes apart get; anything else is the real date.
REAL_DATE="$(command -v date)"
cat >"$T/bin/date" <<EOF
#!/usr/bin/env bash
if [[ "\$*" == "-u +%Y%m%dT%H%M%SZ" ]]; then
  n=\$((\$(cat "\$STUB_LOG.date" 2>/dev/null || echo 0) + 1))
  echo "\$n" >"\$STUB_LOG.date"
  printf '20261102T0000%02dZ\n' "\$n"
else
  exec "$REAL_DATE" "\$@"
fi
EOF
# Python: distribution.py for real, except `check` (registries and repos).
cat >"$T/bin/python" <<EOF
#!/usr/bin/env bash
if [[ " \$* " == *" check "* ]]; then echo "stub: distribution.py check" >>"\$STUB_LOG"; exit 0; fi
exec "$REAL_PY" "\$@"
EOF
chmod +x "$T/bin/"*

# The last old-form distribution.yaml (scripts/testdata/distribution-phase-4.yaml), as a Phase 1
# release: the phase blocks below derive theirs from it and edit its services. The suites and the
# gate list are this checkout's acceptance/.
"$REAL_PY" - "$ROOT/scripts/testdata/distribution-phase-4.yaml" "$T/distribution.yaml" <<'PYTHON'
import sys, yaml
from pathlib import Path
data = yaml.safe_load(Path(sys.argv[1]).read_text())
data.pop('phase', None)
data['name'] = 'phase-1'
data['services'].pop('kn-notify', None)
Path(sys.argv[2]).write_text(yaml.safe_dump(data))
PYTHON

cat >"$T/plan.json" <<'EOF'
[
  {"id": "kn-api", "kind": "playwright", "dir": "acceptance/api", "env": {"KN_PHASE": "1"}, "args": ["--retries=0"], "cases": 2, "timeout": 1800},
  {"id": "kn-identity-direct-login-off", "kind": "playwright", "dir": "acceptance/identity", "env": {"KN_PHASE": "1"}, "args": ["--retries=0", "--grep=@direct-login-off"], "cases": 1, "timeout": 600},
  {"id": "kn-probes", "kind": "probes", "dir": "acceptance/platform", "env": {"KN_PHASE": "1"}, "scripts": [{"script": "reconcile.sh", "pass": 5, "timeout": 600}]}
]
EOF

# gate <args…>: runs gate.sh with the stubs; sets CODE, and LOG to the calls.
gate() {
  : >"$T/log"
  rm -f "$T/log.down-count" "$T/log.ca-up" "$T/log.ca-run" "$T/log.pulled-back"
  CODE=0
  env -i PATH="$T/bin:$PATH" HOME="$HOME" STUB_LOG="$T/log" STUB_PLAN="$T/plan.json" \
    ${STUB_ENV:-} \
    KN_GATE_PYTHON="$T/bin/python" KN_GATE_DISTRIBUTION="$T/distribution.yaml" \
    KN_GATE_OUT="$T/out" \
    KN_GATE_RUNNER_IMAGE=kn-gate-runner:stub ${EXTRA:-} \
    bash "$GATE" "$@" >"$T/stdout" 2>"$T/stderr" || CODE=$?
  LOG="$(cat "$T/log")"
}

check() {
  local name="$1"
  shift
  if "$@"; then
    printf 'ok   %s\n' "$name"
  else
    printf 'FAIL %s\n' "$name"
    sed 's/^/     stderr: /' "$T/stderr" | tail -n 5
    failures=$((failures + 1))
  fi
}

has() { grep -qF -- "$1" <<<"$LOG"; }
lacks() { ! grep -qF -- "$1" <<<"$LOG"; }
code_is() { [[ "$CODE" == "$1" ]]; }
# Every docker call ran under `timeout -k 30 <seconds>` (R21).
all_timed() {
  ! grep -q '^docker\[bare\]' <<<"$LOG" && ! grep '^timeout ' <<<"$LOG" | grep -vq '^timeout -k 30 [0-9]* '
}
# The last compose call is the teardown, and the first removes a leftover stack (R23).
torn_down() {
  local compose
  compose="$(grep '^docker\[timeout\] compose ' <<<"$LOG")"
  head -n 1 <<<"$compose" | grep -q 'down -v --remove-orphans' \
    && tail -n 1 <<<"$compose" | grep -q 'down -v --remove-orphans'
}

# --- the tests ------------------------------------------------------------------------------------

EXTRA="KN_SLICES=1" gate run split 1
check "a set KN_SLICES refuses to run (R8)" code_is 2
check "  and runs nothing" lacks "docker"
check "  and says why" grep -q 'KN_SLICES is set' "$T/stderr"

gate run split 1
check "a passing run exits 0" code_is 0
check "every docker call has a timeout -k 30 (R21)" all_timed
check "a leftover stack is removed first and the stack torn down last (R23)" torn_down
check "the stack comes up from images, never built (R12)" has "up --no-build --wait"
check "the stack is the split gate stack (R11)" has "-f $ROOT/compose.split.yaml -f $ROOT/compose/overlays/split.test.yaml -f $ROOT/compose/overlays/split.gate.yaml up"
check "every Playwright run has --retries=0 (R3)" bash -c '! grep "playwright test" <<<"$0" | grep -vq -- "--retries=0"' "$LOG"
check "  listed first, then run, with the plan's arguments (R4)" has "npx playwright test --list --reporter=json --retries=0 --grep=@direct-login-off"
own_timeout() { grep -F -- "/work/acceptance/gate/env.sh kn-api -- npx playwright test --reporter=/work/acceptance/gate/redact-reporter.mjs,json,line --retries=0" <<<"$LOG" | grep -q "^docker\[timeout\] exec .* timeout -k 30 1800 "; }
check "  through env.sh, under the step's own timeout in the runner" own_timeout
check "the probes run through env.sh" has "/work/acceptance/gate/env.sh kn-probes reconcile.sh -- ./reconcile.sh"
check "nothing runs playwright install (R22)" lacks "playwright install"
check "the runner container publishes no port (R13)" bash -c '! grep "docker\[timeout\] run " <<<"$0" | grep -Eq -- " (-p|--publish) "' "$LOG"
check "  reaches the split origins and the daemon" has "--add-host app.localhost:127.0.0.1 --add-host auth.app.localhost:127.0.0.1 --tmpfs /run/kn-gate:mode=0700 -v /var/run/docker.sock:/var/run/docker.sock"
check "  forwards to kn-edge" has "node acceptance/gate/loopback.mjs --target kn-edge:8080"
first_line() { grep -nF -- "$1" <<<"$LOG" | head -n 1 | cut -d: -f1; }
fixtures_first() { (($(first_line acceptance/gate/fixtures.sh) < $(first_line "playwright test"))); }
check "the fixtures run before the first suite" fixtures_first
check "the verdict and the secret scan run" bash -c 'grep -q "verdict.mjs verdict --list acceptance/gate/p1.yaml --run-dir /out" <<<"$0" && grep -q "scan-secrets.sh /out" <<<"$0"' "$LOG"
# p1.yaml has no `scan` timeout: the scan gets `verdict`'s (gate.sh scan_limit).
check "  the scan runs under the list's verdict timeout when it has no scan timeout" bash -c 'grep -q "exec .*timeout -k 30 120 acceptance/gate/scan-secrets.sh /out" <<<"$0"' "$LOG"
json_ok() { jq -e "$2" "$1" >/dev/null; }
check "meta.json names the run" json_ok "$T/out/split/run-1/meta.json" '.topology == "split" and .run == 1 and (.workflow.runId | startswith("local-"))'
knDev="$(git -C "$ROOT" rev-parse HEAD)"
check "  and its tests are this kn-dev commit's alone" json_ok "$T/out/split/run-1/meta.json" ".commits == {knDev: \"$knDev\"}"
pinned_core="$(sed -n 's/.*kn-core@\(sha256:[0-9a-f]*\).*/\1/p' "$T/distribution.yaml")"
check "images.json has the container's pinned digest" json_ok "$T/out/split/run-1/images.json" ".[0].digest == \"$pinned_core\""

gate run all-in-one 2
check "all-in-one: the all-in-one gate stack (R10), forwarding to kn" bash -c 'grep -q -- "-f $1/compose.yaml -f $1/compose/overlays/test.yaml -f $1/compose/overlays/gate.yaml" <<<"$0" && grep -q "loopback.mjs --target kn:8080" <<<"$0"' "$LOG" "$ROOT"

gone="$(grep -o 'ghcr.io/kelta-io/kn-core@sha256:[0-9a-f]*' "$T/distribution.yaml" | head -n 1)"
check "  every step finds its pinned images in the daemon first" has "image inspect -f {{.Id}} $gone"
check "  and pulls nothing again when they are there" lacks "again: it left the daemon"

STUB_ENV="STUB_IMAGE_GONE=$gone" gate run split 1
check "a pinned image that left the daemon mid-run is pulled again by the host" has "docker[timeout] pull -q $gone"
check "  and says so" grep -qF "gate: pull $gone again: it left the daemon" "$T/stderr"
check "  before the next step, not again after" bash -c '[[ $(grep -c "^docker\[timeout\] pull -q $1" <<<"$0") == 1 ]]' "$LOG" "$gone"
check "  under a timeout (R21)" all_timed
EXTRA="KN_GATE_LOCAL_IMAGES=1" STUB_ENV="STUB_IMAGE_GONE=$gone" gate run split 1
check "a run on local images pulls nothing again" lacks "pull -q"

STUB_ENV="STUB_BAD_DIGEST=1" gate run split 1
check "a running digest other than the pin fails the run (R12)" code_is 1
check "  before the fixtures" lacks "fixtures.sh"
check "  and tears the stack down" torn_down

STUB_ENV="STUB_UP=1" gate run split 1
check "a failed up fails the run and tears down" bash -c '[[ $0 == 1 ]]' "$CODE"
check "  torn down" torn_down

STUB_ENV="STUB_VERDICT=1" gate run split 1
check "a run the verdict fails exits 1" code_is 1
check "  every suite still ran" has "./reconcile.sh"

STUB_ENV="STUB_SCAN_HIT=1" gate run split 1
check "a secret in the output fails the run (R24)" code_is 1
check "  and the file holding it is dropped before the copy" has "rm -f -- /out/kn-api/run.log"


STUB_ENV="STUB_SCAN_INCOMPLETE=1" gate run split 1
check "an incomplete scan fails before copying runner output" code_is 1
check "  and cannot seal a verdict" lacks "verdict.mjs seal"
check "  the failed cases' closed locations still leave" bash -c \
  'grep -qx "gate: failed: kn-api acceptance/api/tests/a.spec.ts:7 timedOut" "$0" && [[ -n $(find "$1" -name failed-case-locations.json) ]]' \
  "$T/stderr" "$T/out"
STUB_ENV="STUB_SCAN_HIT=1" gate run split 1
check "a scanned run copies its output and asks for no locations" lacks "failure-locations.mjs"
STUB_ENV="STUB_NO_SECRETS=1" gate run split 1
check "missing private fixture inventory fails closed" code_is 1
check "  and cannot seal a verdict" lacks "verdict.mjs seal"
STUB_ENV="STUB_CLEANUP_FAIL=1" gate run split 1
check "failed first cleanup fails the official run" code_is 1
check "  cleanup is attempted once after the initial leftover removal" bash -c '[[ $(cat "$0.down-count") == 2 ]]' "$T/log"
gate run split 1
check "the official run records and seals execution after cleanup" has "verdict.mjs seal"
execution_order() {
  (($(first_line scan-secrets.sh) < $(first_line "verdict.mjs receipt"))) &&
    (($(grep -n 'docker\[timeout\] compose .*down -v' <<<"$LOG" | tail -1 | cut -d: -f1) < $(first_line "verdict.mjs receipt")))
}
check "  scan and explicit teardown precede the receipt" execution_order

gate preflight
check "preflight passes" code_is 0
check "  checks distribution.yaml" has "stub: distribution.py check"
check "  runs the gate tooling's tests" has "npm test --silent"
check "  and validates the gate list" has "node verdict.mjs validate"
check "  and reads no other repository" lacks "curl "

# gate.yml (D7): a rerun's report job reads every attempt's runs. Without a token,
# download-artifact lists only the current attempt's artifacts (actions/upload-artifact#526);
# with the job token and the run id it lists the workflow run's, earlier attempts included.
workflow_check() {
  "$REAL_PY" - "$ROOT/.github/workflows/gate.yml" <<'PY'
import sys, yaml
jobs = yaml.safe_load(open(sys.argv[1]))["jobs"]
strategy = jobs["topology"]["strategy"]
assert strategy["max-parallel"] == 1, strategy
assert strategy["matrix"]["topology"] == "${{ fromJSON(needs.plan.outputs.topologies) }}", strategy
plan = next(s for s in jobs["plan"]["steps"] if s.get("id") == "plan")
assert 'topologies = ["split"] if reuse_target else ["all-in-one", "split"]' in plan["run"], plan
assert jobs["plan"]["outputs"]["topologies"] == "${{ steps.plan.outputs.topologies }}"
upload = [s for s in jobs["topology"]["steps"] if "upload-artifact" in str(s.get("uses", ""))][0]["with"]
phase = "${{ needs.plan.outputs.phase }}"
assert upload["name"] == "p" + phase + "-gate-${{ github.run_id }}-${{ github.run_attempt }}-${{ matrix.topology }}", upload
assert upload["path"] == "${{ needs.plan.outputs.out }}/${{ matrix.topology }}/", upload
report = jobs["report"]
assert report.get("permissions", {}).get("actions") == "read", report.get("permissions")
download = next(s for s in report["steps"] if s.get("name") == "Download the runs of every attempt")["with"]
assert download.get("run-id") == "${{ github.run_id }}", download
assert download.get("github-token") == "${{ github.token }}", download
assert download.get("pattern") == "p" + phase + "-gate-${{ github.run_id }}-*", download
final = [s for s in report["steps"] if "upload-artifact" in str(s.get("uses", ""))][0]["with"]
assert final["name"] == "p" + phase + "-gate-${{ github.run_id }}-${{ github.run_attempt }}", final
PY
}
check "gate.yml: topologies run serially and report reads every attempt's runs (D7)" workflow_check

# R4a: the exceptional path is independently authorized before selecting split,
# and downloads the exact earlier pair and the current split attempt only.
split_fixture_workflow_check() {
  "$REAL_PY" - "$ROOT/.github/workflows/gate.yml" <<'PY'
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
inputs = doc.get("on", doc.get(True))["workflow_dispatch"]["inputs"]
assert inputs["reuse_all_in_one"]["default"] == inputs["tests_commit"]["default"] == ""
jobs = doc["jobs"]
plan = jobs["plan"]
assert plan["permissions"]["actions"] == "read"
authorize = next(s for s in plan["steps"] if s.get("id") == "reuse")
assert "workflow_dispatch" in authorize["if"] and "inventory/gen/split_fixture_evidence.py authorize" in authorize["run"]
assert plan["outputs"]["tests_commit"] == "${{ steps.reuse.outputs.target }}"
checkout = next(s for s in jobs["topology"]["steps"] if "actions/checkout" in str(s.get("uses", "")))
assert checkout["with"]["ref"] == "${{ needs.plan.outputs.tests_commit || github.sha }}"
report = {s.get("name"): s for s in jobs["report"]["steps"]}
assert "inventory/gen/split_fixture_evidence.py authorize" in report["Reauthorize the split fixture source proof"]["run"]
prior = report["Download the original official all-in-one pair"]["with"]
assert prior["name"] == "p5-gate-${{ needs.plan.outputs.reuse_run }}-${{ needs.plan.outputs.reuse_attempt }}-all-in-one"
assert prior["run-id"] == "${{ needs.plan.outputs.reuse_run }}" and prior["github-token"] == "${{ github.token }}"
fresh = report["Download this official split attempt"]["with"]
assert fresh["name"] == "p5-gate-${{ github.run_id }}-${{ github.run_attempt }}-split"
assert fresh["run-id"] == "${{ github.run_id }}" and fresh["github-token"] == "${{ github.token }}"
assert report["Download the runs of every attempt"]["if"] == "needs.plan.outputs.reuse_run == ''"
assert '--split-fixture-reuse "$RUNNER_TEMP/split-fixture-evidence.json"' in report["Merge the verdicts"]["run"]
assert 'test "$TOPOLOGY_RESULT" = success' in report["Merge the verdicts"]["run"]
PY
}
check "gate.yml: Phase 5 split fixture reuse proves source, binds official attempts and selects split alone (R4a)" split_fixture_workflow_check

# The out-of-tree repositories' read-only deploy keys (KN_BILLING_DEPLOY_KEY, KN_ALERTING_DEPLOY_KEY,
# KN_SUPPORT_DEPLOY_KEY, KN_CAMPAIGNS_DEPLOY_KEY, KN_SDK_RUST_DEPLOY_KEY; spec p4/12 C29, p6/11 C7,
# C9, ops/monorepo D8): each workflow whose `Private repo access` step feeds
# `distribution.py check` configures a repository's alias only when its secret is set, so an
# absent secret adds no empty key file.
optional_keys_check() {
  "$REAL_PY" - "$ROOT/.github/workflows" <<'PY'
import sys, yaml
root = sys.argv[1]
keys = {"kn-billing": "KN_BILLING_DEPLOY_KEY", "kn-alerting": "KN_ALERTING_DEPLOY_KEY",
        "kn-support": "KN_SUPPORT_DEPLOY_KEY", "kn-campaigns": "KN_CAMPAIGNS_DEPLOY_KEY",
        "kn-sdk-rust": "KN_SDK_RUST_DEPLOY_KEY"}
seen = []
for name, job in (("gate.yml", "topology"), ("distribution.yml", "distribution")):
    steps = yaml.safe_load(open(f"{root}/{name}"))["jobs"][job]["steps"]
    step = [s for s in steps if s.get("name") == "Private repo access"]
    assert len(step) == 1, (name, len(step))
    env, run = step[0]["env"], step[0]["run"]
    # Only the out-of-tree repositories: the platform's own code is this checkout (ops/monorepo D8).
    assert env == {secret: "${{ secrets.%s }}" % secret for secret in keys.values()}, (name, env)
    for repo, secret in keys.items():
        assert f"{repo}:{secret}" in run, f"{name}: {repo} has no key alias"
    # A key that is not set is skipped, never written empty.
    assert '[ -n "${!var:-}" ] || {' in run and "continue; }" in run, f"{name}: an unset key is not skipped"
    seen.append(run)
assert seen[0] == seen[1], "gate.yml and distribution.yml configure the keys differently"
PY
}
check "the topology job receives every module deploy key (kn-billing, kn-alerting, kn-support, kn-campaigns), each set up only when set" optional_keys_check

# Gate groups (spec p6/11 C4): the dispatch input `groups` reaches gate.sh as KN_GATE_GROUPS, the
# plan refuses it for a list without groups, and the report merges per group for a grouped list.
groups_workflow_check() {
  "$REAL_PY" - "$ROOT/.github/workflows/gate.yml" <<'PY'
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
on = doc.get("on", doc.get(True))
assert on["workflow_dispatch"]["inputs"]["groups"]["default"] == "", on["workflow_dispatch"]["inputs"]
jobs = doc["jobs"]
plan = [s for s in jobs["plan"]["steps"] if s.get("id") == "plan"][0]
assert plan["env"]["KN_GATE_GROUPS_INPUT"] == "${{ inputs.groups }}", plan["env"]
assert "has no gate groups" in plan["run"], "the plan does not refuse groups for a list without them"
assert jobs["plan"]["outputs"]["groups"] == "${{ steps.plan.outputs.groups }}"
assert jobs["topology"]["env"]["KN_GATE_GROUPS"] == "${{ needs.plan.outputs.groups }}", jobs["topology"]["env"]
assert jobs["report"]["env"]["KN_GATE_GROUPED"] == "${{ needs.plan.outputs.grouped }}", jobs["report"]["env"]
merge = [s for s in jobs["report"]["steps"] if s.get("id") == "merge"][0]["run"]
assert 'scripts/gate.sh merge report/ "${inputs[@]}"' in merge, merge
PY
}
check "gate.yml: the groups input reaches gate.sh, and report merges per group" groups_workflow_check

gate run hybrid 1
check "an unknown topology is a usage error" code_is 2

EXTRA='KN_GATE_PHASE=../2' gate preflight
check "an unsafe phase is a usage error" code_is 2
EXTRA='KN_GATE_PHASE=0' gate preflight
check "phase zero is a usage error" code_is 2
EXTRA='KN_GATE_PHASE=999' gate preflight
check "a phase without a checked list is a usage error" code_is 2
EXTRA='KN_GATE_PHASE=5 KN_GATE_GROUPS=alerting' gate preflight
check "KN_GATE_GROUPS is refused below phase 6 (spec p6/11 C4)" code_is 2
check "  and says why" grep -q 'which start at phase 6' "$T/stderr"
EXTRA='KN_GATE_PHASE=6 KN_GATE_GROUPS=Bad,name' gate preflight
check "a malformed KN_GATE_GROUPS is a usage error" code_is 2

# An isolated second-phase list exercises selection without pretending the real
# incomplete Phase 2 has a runnable full gate list.
phase_root="$T/phase-root"
mkdir -p "$phase_root/scripts" "$phase_root/acceptance/gate" "$phase_root/compose/overlays"
cp "$GATE" "$phase_root/scripts/gate.sh"
cp "$ROOT/scripts/distribution.py" "$ROOT/scripts/oci_verify.py" "$phase_root/scripts/"
cp "$T/distribution.yaml" "$T/distribution.p1.yaml"
"$REAL_PY" - "$T/distribution.yaml" <<'PYTHON'
import sys, yaml
from pathlib import Path
path = Path(sys.argv[1])
data = yaml.safe_load(path.read_text())
data['phase'] = 2
data['services']['kn-notify'] = {'repo': 'kelta-io/kn-notify', 'commit': 'a'*40,
                                'image': 'ghcr.io/kelta-io/kn-notify@sha256:' + 'c'*64}
path.write_text(yaml.safe_dump(data))
PYTHON
for file in compose.yaml compose/overlays/test.yaml compose/overlays/gate.yaml compose.split.yaml compose/overlays/split.test.yaml compose/overlays/split.gate.yaml; do
  printf 'services: {}\n' > "$phase_root/$file"
done
for file in compose/overlays/p2.yaml compose/overlays/split.p2.yaml compose/overlays/p2.gate.yaml; do
  printf 'x-kn-phase: 2\nservices: {}\n' > "$phase_root/$file"
done
"$REAL_PY" - "$ROOT/acceptance/gate/p1.yaml" "$phase_root/acceptance/gate/p2.yaml" <<'PY'
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
doc["phase"] = 2
doc["env"]["KN_PHASE"] = "2"
with open(sys.argv[2], "w") as f:
    yaml.safe_dump(doc, f)
PY
original_gate="$GATE"
GATE="$phase_root/scripts/gate.sh"
EXTRA='KN_GATE_PHASE=2' gate preflight
check "phase two preflight selects its own checked list" code_is 0
check "  every verdict command names the phase two list" has "validate --list $phase_root/acceptance/gate/p2.yaml"
mkdir -p "$phase_root/schemas"
cp "$ROOT/scripts/distribution.py" "$ROOT/scripts/oci_verify.py" "$phase_root/scripts/"
cp "$ROOT/schemas/distribution.schema.json" "$phase_root/schemas/"
mkdir -p "$phase_root/compose/postgres" "$phase_root/compose/kn"
cp "$ROOT/compose/postgres/10-kelta-next.sh" "$phase_root/compose/postgres/"
cp "$ROOT/compose/kn/edge-assertion-signing-key.test-only.pem" "$phase_root/compose/kn/"
git -C "$phase_root" init -q
git -C "$phase_root" add .
git -C "$phase_root" -c user.name=GateFixture -c user.email=gate@example.invalid commit -qm fixture
EXTRA='KN_GATE_PHASE=2' gate run split 1
check "phase two runner passes the selected list through all commands" code_is 0
check "  the plan uses phase two" has "verdict.mjs plan --list acceptance/gate/p2.yaml"
check "  resolve uses phase two" has "verdict.mjs resolve --list acceptance/gate/p2.yaml"
check "  verdict uses phase two" has "verdict.mjs verdict --list acceptance/gate/p2.yaml"
check "  fixtures receive phase two" has "-e KN_PHASE=2"
check "  compose projects are isolated by phase" has "kn-gate-p2-split"
check "  shared phase overlay is selected" has "-f $phase_root/compose/overlays/p2.yaml"
check "  split phase overlay is selected" has "-f $phase_root/compose/overlays/split.p2.yaml"
check "  phase gate overlay is last" has "-f $phase_root/compose/overlays/p2.gate.yaml"
check "  new platform images reach the runner without a hardcoded allowlist" has "-e KN_NOTIFY_IMAGE"
check "  phase two mail suites receive the disposable sink endpoint" has "-e MAILPIT_URL=http://mailpit:8025"
check "  the stand-in CA stays out of a phase two run" bash -c \
  '! grep -qF KN_GATE_GITHUB_STAND_IN_CA <<<"$0" && [[ $(cat "$1.ca-run") == "<unset>" ]]' "$LOG" "$T/log"
cp "$T/distribution.p1.yaml" "$T/distribution.yaml"
EXTRA='KN_GATE_PHASE=2' gate preflight
check "a phase one distribution cannot pass phase two preflight" code_is 2
check "  and says the gate phase is above the distribution's" grep -q 'gate phase 2 is above distribution phase 1' "$T/stderr"

# Phase 3 (spec p3/16 C4): each topology's test overlay joins before the phase's gate overlay, and
# the GitHub stand-in's CA reaches compose and the runner container by content.
for file in compose/overlays/p3.test.yaml compose/overlays/split.p3.test.yaml compose/overlays/p3.gate.yaml; do
  printf 'x-kn-phase: 3\nservices: {}\n' > "$phase_root/$file"
done
STAND_IN_CA="github-stand-in/certs/ca.test-only.pem"
mkdir -p "$phase_root/${STAND_IN_CA%/*}"
cp "$ROOT/$STAND_IN_CA" "$phase_root/$STAND_IN_CA"
"$REAL_PY" - "$ROOT/acceptance/gate/p1.yaml" "$phase_root/acceptance/gate/p3.yaml" <<'PY'
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
doc["phase"] = 3
doc["env"]["KN_PHASE"] = "3"
with open(sys.argv[2], "w") as f:
    yaml.safe_dump(doc, f)
PY
"$REAL_PY" - "$T/distribution.p1.yaml" "$T/distribution.yaml" <<'PYTHON'
import sys, yaml
from pathlib import Path
data = yaml.safe_load(Path(sys.argv[1]).read_text())
data['phase'] = 3
data['services']['kn-notify'] = {'repo': 'kelta-io/kn-notify', 'commit': 'a'*40,
                                'image': 'ghcr.io/kelta-io/kn-notify@sha256:' + 'c'*64}
Path(sys.argv[2]).write_text(yaml.safe_dump(data))
PYTHON
same_ca() { [[ "$(cat "$ROOT/$STAND_IN_CA")" == "$(cat "$T/log.ca-$1")" ]]; }
EXTRA='KN_GATE_PHASE=3' gate run split 1
check "phase three split run passes" code_is 0
check "  the split test overlay comes before the phase three gate overlay" \
  has "-f $phase_root/compose/overlays/p2.gate.yaml -f $phase_root/compose/overlays/split.p3.test.yaml -f $phase_root/compose/overlays/p3.gate.yaml up"
check "the stand-in CA reaches the runner by content" has "-e KN_GATE_GITHUB_STAND_IN_CA"
check "  the runner receives the CA file's content" same_ca run
check "  and so does the host's compose" same_ca up
check "  the plan uses phase three" has "verdict.mjs plan --list acceptance/gate/p3.yaml"
check "  verdict uses phase three" has "verdict.mjs verdict --list acceptance/gate/p3.yaml"
check "  fixtures receive phase three" has "-e KN_PHASE=3"
check "  compose projects are isolated by phase" has "kn-gate-p3-split"
check "  the stand-in's address reaches the runner" has "-e GITHUB_STAND_IN_URL=http://github-stand-in:8080"
# Spec p3/16 C3: no phase literal; an empty KN_GATE_OUT is the phase's default, out/p3.
rm -rf "$phase_root/out"
EXTRA='KN_GATE_PHASE=3 KN_GATE_OUT=' gate run split 1
check "phase three runs go to out/p3 by default" test -f "$phase_root/out/p3/split/run-1/meta.json"
rm -rf "$phase_root/out"
EXTRA='KN_GATE_PHASE=3 KN_SLICES=p3/01' gate run split 1
check "  a set KN_SLICES refuses phase three too (R8)" code_is 2
EXTRA='KN_GATE_PHASE=2' gate preflight
check "a phase three distribution passes phase two preflight: an earlier list runs on a later pin" code_is 0
mv "$phase_root/acceptance/gate/p2.yaml" "$T/p2.yaml.aside"
EXTRA='KN_GATE_PHASE=2' gate preflight
check "  but not without phase two's list" code_is 2
check "  and says which list is missing" grep -q 'has no p2.yaml' "$T/stderr"
mv "$T/p2.yaml.aside" "$phase_root/acceptance/gate/p2.yaml"
cp "$ROOT/scripts/distribution.py" "$phase_root/scripts/"
EXTRA='KN_GATE_PHASE=2' gate run split 1
check "  and a phase two run on it passes" code_is 0
check "  with phase two's stack, not phase three's" bash -c \
  'grep -qF -- "-f $1/compose/overlays/p2.gate.yaml up" <<<"$0" && ! grep -qF overlays/p3 <<<"$0"' "$LOG" "$phase_root"
EXTRA='KN_GATE_PHASE=3' gate run all-in-one 1
check "phase three all-in-one: the test overlay comes before the gate overlay" \
  has "-f $phase_root/compose/overlays/p2.gate.yaml -f $phase_root/compose/overlays/p3.test.yaml -f $phase_root/compose/overlays/p3.gate.yaml up"
check "  the runner receives the CA by content" same_ca run
check "  phase three sends no test CA bundle" lacks "KN_GATE_TEST_CA_BUNDLE"
check "  and the runner receives none" bash -c '[[ $(cat "$1") == "<unset>" ]]' _ "$T/log.bundle-run"
check "  and gives the runner no module-fixture alias" lacks "network-alias module-fixture"

# Phase 4 (spec p4/15 C3): the runner is `module-fixture` on the stack's network, with no isolated
# UI host (spec p4/16 C19); the test CA bundle reaches compose and the runner by content.
for file in compose/overlays/p4.test.yaml compose/overlays/p4.gate.yaml compose/overlays/split.p4.yaml compose/overlays/split.p4.test.yaml compose/overlays/split.p4.gate.yaml; do
  printf 'x-kn-phase: 4\nservices: {}\n' > "$phase_root/$file"
done
CA_BUNDLE="compose/test-ca-bundle.test-only.pem"
mkdir -p "$phase_root/${CA_BUNDLE%/*}"
cp "$ROOT/$CA_BUNDLE" "$phase_root/$CA_BUNDLE"
"$REAL_PY" - "$ROOT/acceptance/gate/p1.yaml" "$phase_root/acceptance/gate/p4.yaml" <<'PY'
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
doc["phase"] = 4
doc["env"]["KN_PHASE"] = "4"
with open(sys.argv[2], "w") as f:
    yaml.safe_dump(doc, f)
PY
"$REAL_PY" - "$T/distribution.yaml" <<'PYTHON'
import sys, yaml
from pathlib import Path
data = yaml.safe_load(Path(sys.argv[1]).read_text())
data['phase'] = 4
Path(sys.argv[1]).write_text(yaml.safe_dump(data))
PYTHON
same_bundle() { [[ "$(cat "$ROOT/$CA_BUNDLE")" == "$(cat "$T/log.bundle-$1")" ]]; }
EXTRA='KN_GATE_PHASE=4' gate run split 1
check "phase four split run passes" code_is 0
check "  the split gate overlay of phase four comes last" \
  has "-f $phase_root/compose/overlays/split.p4.test.yaml -f $phase_root/compose/overlays/split.p4.gate.yaml up"
check "  the runner is module-fixture on the stack's network" has "--network stub_default --network-alias module-fixture"
check "  and maps no isolated origin host" lacks "module-ui.localhost"
check "  the test CA bundle reaches the runner by content" has "-e KN_GATE_TEST_CA_BUNDLE"
check "  the runner receives the bundle file's content" same_bundle run
check "  and so does the host's compose" same_bundle up
check "  the stand-in CA still reaches it" same_ca run
check "  the plan uses phase four" has "verdict.mjs plan --list acceptance/gate/p4.yaml"
check "  compose projects are isolated by phase" has "kn-gate-p4-split"
EXTRA='KN_GATE_PHASE=4' gate run all-in-one 1
check "phase four all-in-one: its test overlay comes before its gate overlay" \
  has "-f $phase_root/compose/overlays/p3.gate.yaml -f $phase_root/compose/overlays/p4.test.yaml -f $phase_root/compose/overlays/p4.gate.yaml up"
check "  the runner receives the bundle by content" same_bundle run
check "  phase four gives the runner no sns-fixture alias" lacks "network-alias sns-fixture"
check "  nor the Phase 5 addresses and content variables" bash -c \
  '! grep -qE "KEYCLOAK_URL|RELAY_MAILPIT_URL|KN_GATE_KEYCLOAK_|KN_GATE_LGTM_TEMPO|KN_GATE_RELAY_|KN_GATE_CLI_PINNED_FILES|KN_GATE_OIDF_|op.conformance.test" "$0"' "$LOG"

# Phase 5 (spec p5/23 C4, C6): the runner is also `sns-fixture` on the stack's network, reaches
# Keycloak and the relay stand-in's Mailpit there, and the Phase 5 stand-ins' committed test-only
# files and the pinned CLI files reach compose and the runner by content.
for file in compose/overlays/p5.yaml compose/overlays/p5.test.yaml compose/overlays/p5.gate.yaml compose/overlays/split.p5.yaml compose/overlays/split.p5.test.yaml compose/overlays/split.p5.gate.yaml; do
  printf 'x-kn-phase: 5\nservices: {}\n' > "$phase_root/$file"
done
for file in compose/keycloak/certs/keycloak.test-only.pem compose/keycloak/certs/keycloak-key.test-only.pem \
    compose/lgtm/tempo.yaml compose/mailpit-relay/certs/mailpit-relay.test-only.pem \
    compose/mailpit-relay/certs/mailpit-relay-key.test-only.pem compose/mailpit-relay/auth.test-only.txt \
    compose/oidf/certs/op.conformance.test.test-only.pem compose/oidf/certs/op.conformance.test-key.test-only.pem \
    compose/oidf/certs/ca.test-only.pem; do
  mkdir -p "$phase_root/${file%/*}"
  cp "$ROOT/$file" "$phase_root/$file"
done
"$REAL_PY" - "$ROOT/acceptance/gate/p1.yaml" "$phase_root/acceptance/gate/p5.yaml" <<'PY'
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
doc["phase"] = 5
doc["env"]["KN_PHASE"] = "5"
with open(sys.argv[2], "w") as f:
    yaml.safe_dump(doc, f)
PY
"$REAL_PY" - "$T/distribution.yaml" <<'PYTHON'
import sys, yaml
from pathlib import Path
data = yaml.safe_load(Path(sys.argv[1]).read_text())
data['phase'] = 5
data['images'] = {'kn-cli': {'files': {'linux-x64': {'sha256': 'e' * 64, 'size': 7}}}}
Path(sys.argv[1]).write_text(yaml.safe_dump(data))
PYTHON
EXTRA='KN_GATE_PHASE=5' gate run split 1
check "phase five split run passes" code_is 0
check "  the split gate overlay of phase five comes last" \
  has "-f $phase_root/compose/overlays/split.p5.test.yaml -f $phase_root/compose/overlays/split.p5.gate.yaml up"
check "  the runner is module-fixture and sns-fixture on the stack's network" \
  has "--network stub_default --network-alias module-fixture --network-alias sns-fixture"
check "  the runner reaches Keycloak on the stack's network" has "-e KEYCLOAK_URL=https://keycloak:8443"
check "  and the relay stand-in's Mailpit" has "-e RELAY_MAILPIT_URL=http://mailpit-relay:8025"
for variable in KN_GATE_KEYCLOAK_CERT KN_GATE_KEYCLOAK_KEY KN_GATE_LGTM_TEMPO KN_GATE_RELAY_CERT KN_GATE_RELAY_KEY KN_GATE_RELAY_AUTH KN_GATE_CLI_PINNED_FILES \
    KN_GATE_OIDF_CERT KN_GATE_OIDF_KEY KN_GATE_OIDF_CA; do
  check "  $variable reaches the runner by content" has "-e $variable"
done
check "  the OIDF probe's https issuer host is its TLS front in the runner's namespace" \
  has "--add-host suite.conformance.test:127.0.0.1 --add-host server:127.0.0.2 --add-host op.conformance.test:127.0.0.3"
check "  the relay login's content reaches compose" bash -c \
  '[[ "$(cat "$0/compose/mailpit-relay/auth.test-only.txt")" == "$(cat "$1")" ]]' "$ROOT" "$T/log.relay-auth-up"
check "  the pinned CLI files reach the runner" bash -c \
  'jq -e ".\"linux-x64\".size == 7" "$0" >/dev/null' "$T/log.cli-files-run"
check "  the plan uses phase five" has "verdict.mjs plan --list acceptance/gate/p5.yaml"
EXTRA='KN_GATE_PHASE=5' gate run all-in-one 1
check "phase five all-in-one: its test overlay comes before its gate overlay" \
  has "-f $phase_root/compose/overlays/p5.test.yaml -f $phase_root/compose/overlays/p5.gate.yaml up"
check "  the runner is sns-fixture on the stack's network" has "--network-alias sns-fixture"
check "  phase five passes no Pebble CA" lacks "KN_GATE_PEBBLE_CA"
check "  and no client document host file" lacks "KN_GATE_CLIENT_DOCS"

# Phase 9 (spec p9/14 C5): Pebble's test root reaches compose and the runner by content
# (KN_GATE_PEBBLE_CA), and the Phase 9 test and gate overlays come last on each topology.
for file in compose/overlays/p9.test.yaml compose/overlays/p9.gate.yaml compose/overlays/split.p9.test.yaml compose/overlays/split.p9.gate.yaml; do
  printf 'x-kn-phase: 9\nservices: {}\n' > "$phase_root/$file"
done
PEBBLE_CA=compose/pebble/pebble-minica-root.test-only.pem
mkdir -p "$phase_root/${PEBBLE_CA%/*}"
cp "$ROOT/$PEBBLE_CA" "$phase_root/$PEBBLE_CA"
# From Phase 6 the browser push stand-in's files reach both by content too (spec p6/14 R16).
mkdir -p "$phase_root/compose/push-stand-in"
cp -R "$ROOT/compose/push-stand-in/server.mjs" "$ROOT/compose/push-stand-in/certs" "$phase_root/compose/push-stand-in/"
# From Phase 8 the client document host's files do (spec p8/07 §6).
mkdir -p "$phase_root/compose/client-docs" "$phase_root/acceptance/auth/fixtures"
cp -R "$ROOT/compose/client-docs/nginx.conf" "$ROOT/compose/client-docs/certs" "$phase_root/compose/client-docs/"
cp -R "$ROOT/acceptance/auth/fixtures/client-docs" "$phase_root/acceptance/auth/fixtures/"
"$REAL_PY" - "$ROOT/acceptance/gate/p1.yaml" "$phase_root/acceptance/gate/p9.yaml" <<'PY'
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
doc["phase"] = 9
doc["env"]["KN_PHASE"] = "9"
with open(sys.argv[2], "w") as f:
    yaml.safe_dump(doc, f)
PY
"$REAL_PY" - "$T/distribution.yaml" <<'PYTHON'
import sys, yaml
from pathlib import Path
data = yaml.safe_load(Path(sys.argv[1]).read_text())
data['phase'] = 9
Path(sys.argv[1]).write_text(yaml.safe_dump(data))
PYTHON
EXTRA='KN_GATE_PHASE=9' gate run split 1
check "phase nine split run passes" code_is 0
check "  the split gate overlay of phase nine comes last" \
  has "-f $phase_root/compose/overlays/split.p9.test.yaml -f $phase_root/compose/overlays/split.p9.gate.yaml up"
check "  KN_GATE_PEBBLE_CA reaches the runner by content" has "-e KN_GATE_PEBBLE_CA"
check "  the push stand-in's files reach the runner by content" \
  has "-e KN_GATE_PUSH_STAND_IN_SERVER -e KN_GATE_PUSH_STAND_IN_CERT -e KN_GATE_PUSH_STAND_IN_KEY -e KN_GATE_PUSH_STAND_IN_ROOT"
check "  and its admin address" has "-e PUSH_STAND_IN_URL=http://push-stand-in:8080"
check "  the client document host's files reach the runner by content" \
  has "-e KN_GATE_CLIENT_DOCS_CONF -e KN_GATE_CLIENT_DOCS_CERT -e KN_GATE_CLIENT_DOCS_KEY -e KN_GATE_CLIENT_DOCS_VALID -e KN_GATE_CLIENT_DOCS_WRONG_CLIENT_ID -e KN_GATE_CLIENT_DOCS_OVER_CAP -e KN_GATE_CLIENT_DOCS_PRIVATE_KEY_JWT -e KN_GATE_CLIENT_DOCS_REDIRECT_TARGET -e KN_GATE_CLIENT_DOCS_FOREIGN_REDIRECT -e KN_GATE_CLIENT_DOCS_LOOPBACK_ONLY"
EXTRA='KN_GATE_PHASE=9' gate run all-in-one 1
check "phase nine all-in-one: its test overlay comes before its gate overlay" \
  has "-f $phase_root/compose/overlays/p9.test.yaml -f $phase_root/compose/overlays/p9.gate.yaml up"
check "  KN_GATE_PEBBLE_CA reaches the stack" has "-e KN_GATE_PEBBLE_CA"
cp "$T/distribution.p1.yaml" "$T/distribution.yaml"
GATE="$original_gate"

rm -rf "$T/out"
gate pair split
same_job() { [[ "$(jq -r .workflow.runId "$T/out/split/run-1/meta.json")" == "$(jq -r .workflow.runId "$T/out/split/run-2/meta.json")" ]]; }
check "a local pair passes" code_is 0
check "  and its two runs carry one local run id (one job for merge)" same_job

# Spec p5/14 C22: the fixtures install kn-mcp in tenant A once, from Phase 5: plan, then apply
# with the plan's digest, as tenant A's admin, and nothing when it is installed. fixtures.sh needs
# a stack, so its kn-mcp step is checked by its text.
FIXTURES="$ROOT/acceptance/gate/fixtures.sh"
mcp_step() { sed -n '/^# --- 9\. kn-mcp/,/^# --- 10\. /p' "$FIXTURES"; }
in_mcp_step() { grep -qF -- "$1" <<<"$(mcp_step)"; }
check "fixtures: kn-mcp's install is a Phase 5 step" in_mcp_step 'if ((KN_PHASE >= 5)); then'
check "  as tenant A's admin" bash -c '! grep -E "\bapi [^a]" <<<"$0" | grep -q .' "$(mcp_step)"
check "  writes nothing when it is installed" in_mcp_step 'is already installed in tenant'
check "  plans the install" in_mcp_step '/api/tenant-module-plans'
check "  applies it with the plan's digest" in_mcp_step 'planDigest: $d'

if ((failures > 0)); then
  printf '%s failed\n' "$failures"
  exit 1
fi
echo "all passed"
