#!/usr/bin/env bash
# P5.23 — the OpenID conformance probe (kn-dev spec p5/23 C8, D2, D3; spec p1/09a Q2, p1/09b Q17):
# the OpenID Foundation suite's three plans against tenant A's issuer in the gate stack, judged by
# kn-identity's own rules, one PASS line per module.
#
# The plans are the nightly's (kn-identity/conformance/run.sh): the Basic OP plan (discovery,
# static clients), the RP-Initiated Logout OP plan (code, static clients) and the Config OP plan.
# The probe takes kn-identity/conformance/plan-config.json, expected-skips.json,
# accepted-warnings.json and summarize.py as they are; it fills plan-config.json's placeholders and
# puts the two apps' client ids where it names conformance-1 and conformance-2.
#
# The issuer is https (spec D2): the suite refuses an http issuer with FAILUREs (RFC 8414), and
# kn-identity's issuer is its bootstrap KELTA_AUTH_ISSUER_URI. So the probe first starts a twin of
# the stack's edge and identity, `compose run` of the stack's own services (OIDF_OP_SERVICES: `kn`
# all-in-one, `kn-identity kn-edge` split) with the same database, NATS, keys and tenants and only
# the issuer base changed to OIDF_ISSUER's (https://op.conformance.test[/auth]); the edge twin is
# <runner>-oidf-op, the identity twin on split <runner>-oidf-identity. They run the stack's pinned
# images, the ones gate.sh's digest check saw, and live only while the plans run.
#
# The suite (compose/oidf.yaml, profile `oidf`: server, nginx, mongo at pins.env's digests) and
# oidf-front, the twin's TLS front on op.conformance.test:443 (the suite's pinned nginx with a
# test-only leaf), run in the gate runner container's network namespace. The probe starts them,
# checks that each container runs pins.env's image by digest, waits for the suite's API and for the
# issuer's discovery through the front, checking the front's certificate against OIDF_OP_CA and that
# discovery names OIDF_ISSUER, runs each plan with the suite's own runner
# (scripts/run-test-plan.py at pins.env's SUITE_COMMIT, baked into the runner image), and judges
# each plan with summarize.py. It removes the suite's containers and the twins on exit, and keeps
# the twins' logs in OIDF_OUT.
#
# Output, one line per module of each plan (<plan> is basic, logout or config):
#   PASS <plan> › <module>                      summarize passes it: PASSED, REVIEW, or a WARNING
#                                               whose every WARNING condition accepted-warnings.json
#                                               accepts by name
#   INFO <plan> › <module> skipped as expected  SKIPPED and listed in expected-skips.json (no case)
#   FAIL <plan> › <module>: <why>               every problem summarize names: a FAILURE condition, a
#                                               WARNING not accepted by name, an unexpected skip, a
#                                               module that never ran or did not finish, a config
#                                               module that is not PASSED
#   FAIL <plan> › the plan: <why>               the plan did not start, or summarize gave no verdict
#   FAIL suite › <service>: <why>               the suite did not start, runs another image, or
#                                               never answered
# and exits 1 on any FAIL. The gate list's count is the sum of the expected passes (43 on the
# 2026-11-01 numbers: basic 31, logout 11, config 1; 4 basic modules are expected skips).
#
# Secrets: both apps' client secrets, their Basic credentials and the test user's password are
# registered in the run's secret inventory (REGISTER_SECRET) before the suite starts. They reach the
# suite only through the plan configuration, a 0600 file in a private directory. The suite's own
# export (full HTTP exchanges) is never kept; OIDF_OUT gets the summaries and the runner's logs,
# with every registered value replaced by [redacted].
#
# Environment:
#   COMPOSE                the stack's compose command (env.sh: the gate's), required
#   OIDF_ISSUER            tenant A's issuer at the twin (https://op.conformance.test[/auth]/<slug>),
#                          required; the twin's issuer base is this without its last segment
#   OIDF_OP_SERVICES       the stack services the twin copies: one (all-in-one: kn) or two, identity
#                          then edge (split: kn-identity kn-edge), required
#   KN_GATE_RUNNER_CONTAINER  the gate runner's name (gate.sh): the twins' name prefix, required
#   OIDF_OP_CA             the front's test-only CA, PEM content (gate.sh: KN_GATE_OIDF_CA), required
#                          when OIDF_ISSUER is https
#   OIDF_USERNAME          the test user (tenant A's admin) and OIDF_PASSWORD its password, required
#   OIDF_CLIENT_1_ID, OIDF_CLIENT_1_SECRET, OIDF_CLIENT_2_ID, OIDF_CLIENT_2_SECRET
#                          the suite's two static clients: confidential clients of tenant A with the
#                          redirect URI <suite>/test/a/kn-identity/callback and the post-logout
#                          redirect URI <suite>/test/a/kn-identity/post_logout_redirect, required
#   REGISTER_SECRET        acceptance/gate/register-secret.mjs, or empty to register nothing (local)
#   OIDF_OUT               where the summaries and logs are kept (default: nowhere)
#   OIDF_SUITE_URL         the suite's origin (https://suite.conformance.test:8443), and
#                          OIDF_SUITE_MTLS_URL its mTLS origin (https://suite.conformance.test:8444)
#   OIDF_CONFORMANCE_DIR   kn-identity/conformance (default: the one beside this checkout's acceptance/)
#   OIDF_RUNNER            the suite runner command (default
#                          "/opt/kn-oidf/python/bin/python /opt/kn-oidf/suite/scripts/run-test-plan.py",
#                          run in its scripts directory); tests stub it
#   OIDF_PLAN_TIMEOUT      seconds per plan (1500, the nightly's); OIDF_READY_TIMEOUT seconds for the
#                          suite and the issuer to answer (180)
# Needs bash 3.2+, curl, jq, python3 and docker compose v2.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CONF="${OIDF_CONFORMANCE_DIR:-$HERE/../../kn-identity/conformance}"
SUITE="${OIDF_SUITE_URL:-https://suite.conformance.test:8443}"
SUITE_MTLS="${OIDF_SUITE_MTLS_URL:-https://suite.conformance.test:8444}"
RUNNER="${OIDF_RUNNER:-/opt/kn-oidf/python/bin/python /opt/kn-oidf/suite/scripts/run-test-plan.py}"
PLAN_TIMEOUT="${OIDF_PLAN_TIMEOUT:-1500}"
READY_TIMEOUT="${OIDF_READY_TIMEOUT:-180}"
SERVICES=(oidf-mongo oidf-server oidf-nginx oidf-front)
# The pins.env variable each service runs.
pin_of() {
  case "$1" in
    oidf-mongo) echo MONGO_IMAGE ;;
    oidf-server) echo SUITE_SERVER_IMAGE ;;
    oidf-nginx | oidf-front) echo SUITE_NGINX_IMAGE ;;
  esac
}
KINDS=(basic logout config)
plan_of() {
  case "$1" in
    basic) echo 'oidcc-basic-certification-test-plan[server_metadata=discovery][client_registration=static_client]' ;;
    logout) echo 'oidcc-rp-initiated-logout-certification-test-plan[response_type=code][client_registration=static_client]' ;;
    config) echo 'oidcc-config-certification-test-plan' ;;
  esac
}

usage() { printf 'oidf: %s\n' "$1" >&2; exit 2; }
: "${COMPOSE:?set COMPOSE: the compose command of the stack}"
for name in OIDF_ISSUER OIDF_OP_SERVICES KN_GATE_RUNNER_CONTAINER OIDF_USERNAME OIDF_PASSWORD OIDF_CLIENT_1_ID OIDF_CLIENT_1_SECRET OIDF_CLIENT_2_ID OIDF_CLIENT_2_SECRET; do
  [[ -n "${!name:-}" ]] || usage "set $name"
done
for file in pins.env plan-config.json expected-skips.json accepted-warnings.json summarize.py; do
  [[ -f "$CONF/$file" ]] || usage "no $CONF/$file"
done
read -r -a compose <<<"$COMPOSE"
read -r -a runner <<<"$RUNNER"
ISSUER="${OIDF_ISSUER%/}"
# The twin's issuer base: the tenant issuer without its slug.
ISSUER_BASE="${ISSUER%/*}"
read -r -a op_services <<<"$OIDF_OP_SERVICES"
((${#op_services[@]} == 1 || ${#op_services[@]} == 2)) || usage "OIDF_OP_SERVICES names one service or two"
[[ "$ISSUER" != https://* || -n "${OIDF_OP_CA:-}" ]] || usage "set OIDF_OP_CA: the https issuer's front is checked against it"
OP="$KN_GATE_RUNNER_CONTAINER-oidf-op"
OP_IDENTITY="$KN_GATE_RUNNER_CONTAINER-oidf-identity"
twins=()

failed=0
fail() { printf 'FAIL   %s\n' "$1"; failed=1; }

# The secrets of this probe, registered once, before anything reaches the suite.
basic() { printf '%s:%s' "$1" "$2" | base64 -w0; }
secrets=("$OIDF_CLIENT_1_SECRET" "$OIDF_CLIENT_2_SECRET" "$(basic "$OIDF_CLIENT_1_ID" "$OIDF_CLIENT_1_SECRET")"
  "$(basic "$OIDF_CLIENT_2_ID" "$OIDF_CLIENT_2_SECRET")" "$OIDF_PASSWORD")
if [[ -n "${REGISTER_SECRET:-}" ]]; then
  for value in "${secrets[@]}"; do
    printf '%s' "$value" | node "$REGISTER_SECRET" record \
      || { printf 'oidf: the secret inventory is incomplete\n' >&2; exit 1; }
  done
fi

work="$(mktemp -d)"
chmod 700 "$work"
started=0
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
cleanup() {
  local rc=$?
  if ((started)); then
    "${compose[@]}" --profile oidf rm -f -s -v "${SERVICES[@]}" >/dev/null 2>&1 || true
  fi
  local twin
  for twin in ${twins[@]+"${twins[@]}"}; do
    docker logs --tail 2000 "$twin" >"$work/$twin.log" 2>&1 || true
    keep "$work/$twin.log"
    docker rm -f -v "$twin" >/dev/null 2>&1 || true
  done
  rm -rf "$work"
  [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1
}
trap cleanup EXIT

# keep <file>...: a copy in OIDF_OUT with every secret of this probe replaced.
keep() {
  [[ -n "${OIDF_OUT:-}" ]] || return 0
  mkdir -p "$OIDF_OUT" || return 0
  printf '%s\0' "${secrets[@]}" >"$work/scrub"
  local file
  for file in "$@"; do
    [[ -f "$file" ]] || continue
    python3 -I -c '
import sys
values = [v for v in open(sys.argv[1], encoding="utf-8").read().split("\0") if v]
text = open(sys.argv[2], encoding="utf-8", errors="replace").read()
for v in sorted(values, key=len, reverse=True):
    text = text.replace(v, "[redacted]")
open(sys.argv[3], "w", encoding="utf-8").write(text)
' "$work/scrub" "$file" "$OIDF_OUT/$(basename "$file")" || true
  done
}

# pins <var>: one value of pins.env, read as data (never sourced).
pins() { sed -n "s/^$1=//p" "$CONF/pins.env" | head -n 1 | sed 's/^"\(.*\)"$/\1/'; }

# wait_for <seconds> <url> [curl options…]: until the URL answers 2xx.
wait_for() {
  local seconds="$1" url="$2" deadline
  shift 2
  deadline=$(($(date +%s) + seconds))
  until curl -sf -o /dev/null --max-time 5 "$@" "$url"; do
    (($(date +%s) < deadline)) || return 1
    sleep 1
  done
}

# --- The twin: the stack's edge and identity with the https issuer base -------------------------
# twin <name> <service> [-e …]: one `compose run` of the stack's service, no dependency started and
# no alias (the stack's own names keep their containers); only the issuer base and the given values
# change.
twin() {
  local name="$1" service="$2"
  shift 2
  twins+=("$name")
  "${compose[@]}" run -d --no-deps --name "$name" -e "KELTA_AUTH_ISSUER_URI=$ISSUER_BASE" "$@" "$service" \
    >>"$work/twin.log" 2>&1
}
edge_env=(-e KN_EDGE_PUBLIC_SCHEME=https)
if ((${#op_services[@]} == 2)); then
  if ! twin "$OP_IDENTITY" "${op_services[0]}"; then
    fail "suite › oidf-identity: $(tail -n 1 "$work/twin.log" | cut -c1-200)"
    keep "$work/twin.log"
    exit 1
  fi
  edge_env+=(-e "KN_IDENTITY_URL=http://$OP_IDENTITY:8080" -e "KN_IDENTITY_INTERNAL_URL=http://$OP_IDENTITY:8081")
fi
if ! twin "$OP" "${op_services[${#op_services[@]}-1]}" "${edge_env[@]}"; then
  fail "suite › oidf-op: $(tail -n 1 "$work/twin.log" | cut -c1-200)"
  keep "$work/twin.log"
  exit 1
fi

# --- The suite and the front ---------------------------------------------------------------------
started=1
if ! "${compose[@]}" --profile oidf up -d --no-deps --wait --wait-timeout "$READY_TIMEOUT" "${SERVICES[@]}" \
    >"$work/up.log" 2>&1; then
  fail "suite › start: $(tail -n 1 "$work/up.log" | cut -c1-200)"
  keep "$work/up.log"
  exit 1
fi

# Each container runs pins.env's image, by digest (spec R5): the stack's own digest check runs
# before the runner exists, so it never sees these.
for svc in "${SERVICES[@]}"; do
  want="$(pins "$(pin_of "$svc")")"
  cid="$("${compose[@]}" --profile oidf ps -a -q "$svc" 2>/dev/null | head -n 1)"
  if [[ -z "$want" || "$want" != *@sha256:* ]]; then
    fail "suite › $svc: pins.env has no $(pin_of "$svc") by digest"
    continue
  fi
  if [[ -z "$cid" ]]; then
    fail "suite › $svc: no container"
    continue
  fi
  ref="$(docker inspect "$cid" 2>/dev/null | jq -r '.[0].Config.Image // empty')"
  image="$(docker inspect "$cid" 2>/dev/null | jq -r '.[0].Image // empty')"
  repo="${want%@*}"
  last="${repo##*/}"
  [[ "$last" == *:* ]] && repo="${repo%:*}"
  if [[ "$ref" != "$want" ]]; then
    fail "suite › $svc: runs ${ref:-nothing}, not pins.env's $want"
  elif ! docker image inspect "$image" 2>/dev/null \
      | jq -e --arg d "$repo@${want##*@}" 'any(.[0].RepoDigests[]?; . == $d)' >/dev/null; then
    fail "suite › $svc: its image ${image:-?} is not $repo@${want##*@}"
  fi
done
((failed == 0)) || exit 1

if ! wait_for "$READY_TIMEOUT" "$SUITE/api/runner/available" -k; then
  fail "suite › oidf-server: $SUITE/api/runner/available did not answer in ${READY_TIMEOUT}s"
  exit 1
fi
# The issuer, through the front: its certificate checked against the front's CA, and discovery
# naming this issuer (and so every endpoint on it).
trust=()
if [[ -n "${OIDF_OP_CA:-}" ]]; then
  printf '%s\n' "$OIDF_OP_CA" >"$work/op-ca.pem"
  trust=(--cacert "$work/op-ca.pem")
fi
if ! wait_for "$READY_TIMEOUT" "$ISSUER/.well-known/openid-configuration" ${trust[@]+"${trust[@]}"}; then
  fail "suite › the issuer: $ISSUER/.well-known/openid-configuration did not answer in ${READY_TIMEOUT}s"
  exit 1
fi
named="$(curl -sf --max-time 5 ${trust[@]+"${trust[@]}"} "$ISSUER/.well-known/openid-configuration" | jq -r '.issuer // empty' 2>/dev/null)"
if [[ "$named" != "$ISSUER" ]]; then
  fail "suite › the issuer: discovery names ${named:-no issuer}, not $ISSUER"
  exit 1
fi

# --- The plans' configuration: plan-config.json with this run's values, only in $work ----------
export ISSUER
(
  umask 077
  python3 -I - "$CONF/plan-config.json" "$work/plan.json" <<'PY'
import json, os, sys
template, out = sys.argv[1:3]
e = os.environ
text = open(template, encoding="utf-8").read()
for key, value in (("@ISSUER@", e["ISSUER"]), ("@ADMIN_EMAIL@", e["OIDF_USERNAME"]),
                   ("@ADMIN_PASSWORD@", e["OIDF_PASSWORD"]), ("@CLIENT_1_SECRET@", e["OIDF_CLIENT_1_SECRET"]),
                   ("@CLIENT_2_SECRET@", e["OIDF_CLIENT_2_SECRET"])):
    text = text.replace(key, json.dumps(value)[1:-1])
config = json.loads(text)
ids = {"conformance-1": e["OIDF_CLIENT_1_ID"], "conformance-2": e["OIDF_CLIENT_2_ID"]}
for key in ("client", "client2", "client_secret_post"):
    client = config.get(key)
    if not isinstance(client, dict) or client.get("client_id") not in ids:
        sys.exit(f"plan-config.json: {key}.client_id is not conformance-1 or conformance-2")
    client["client_id"] = ids[client["client_id"]]
left = json.dumps(config)
for value in (e["OIDF_USERNAME"], e["OIDF_PASSWORD"], e["OIDF_CLIENT_1_SECRET"], e["OIDF_CLIENT_2_SECRET"]):
    left = left.replace(json.dumps(value)[1:-1], "")
for key in ("@ISSUER@", "@ADMIN_EMAIL@", "@ADMIN_PASSWORD@", "@CLIENT_1_SECRET@", "@CLIENT_2_SECRET@"):
    if key in left:
        sys.exit(f"plan-config.json: a placeholder is left: {key}")
with open(out, "w", encoding="utf-8") as f:
    json.dump(config, f)
PY
) 2>"$work/plan-config.err" || { fail "basic › the plan: $(tail -n 1 "$work/plan-config.err" | cut -c1-200)"; exit 1; }

# --- The plans -----------------------------------------------------------------------------------
# judge <kind>: one line per module from summarize's JSON; every problem summarize names is a FAIL.
judge() {
  jq -r --arg k "$1" '
    .problems as $p
    | (reduce .modules[] as $m ([]; if any(.[]; . == $m.module) then . else . + [$m.module] end)) as $names
    | ($names[] as $n
       | [$p[] | select(startswith($n + ": ")) | ltrimstr($n + ": ")] as $why
       | if ($why | length) > 0 then "FAIL\t\($k) › \($n): \($why | join("; "))"
         elif any(.modules[]; .module == $n and .result == "SKIPPED") then "INFO\t\($k) › \($n) skipped as expected"
         else "PASS\t\($k) › \($n)" end),
      ($p[] | select(. as $q | any($names[]; . as $n | $q | startswith($n + ": ")) | not) | "FAIL\t\($k) › \(.)"),
      (if ($names | length) == 0 and ($p | length) == 0 then "FAIL\t\($k) › the plan: no module ran" else empty end)
  ' "$work/$1-summary.json"
}

for kind in "${KINDS[@]}"; do
  rc=0
  (
    cd "$(dirname "${runner[${#runner[@]}-1]}")" 2>/dev/null || true
    CONFORMANCE_SERVER="$SUITE/" CONFORMANCE_SERVER_MTLS="$SUITE_MTLS/" CONFORMANCE_DEV_MODE=1 \
      timeout -k 30 "$PLAN_TIMEOUT" "${runner[@]}" --export-dir "$work/export/$kind" --verbose \
      --expected-skips-file "$CONF/expected-skips.json" "$(plan_of "$kind")" "$work/plan.json"
  ) >"$work/$kind-run.log" 2>&1 || rc=$?
  echo "runner exit status: $rc" >>"$work/$kind-run.log"
  plan_id="$(sed -n 's/.*Created test plan, new id: \([A-Za-z0-9]*\).*/\1/p' "$work/$kind-run.log" | head -n 1)"
  if [[ -z "$plan_id" ]]; then
    fail "$kind › the plan: did not start (runner exit $rc)"
    keep "$work/$kind-run.log"
    continue
  fi
  src=0
  timeout -k 30 300 python3 -I "$CONF/summarize.py" "$SUITE/api" "$plan_id" "$kind" \
    "$CONF/expected-skips.json" "$CONF/accepted-warnings.json" "$work/$kind-summary.json" \
    >"$work/$kind-summarize.log" 2>&1 || src=$?
  keep "$work/$kind-run.log" "$work/$kind-summarize.log" "$work/$kind-summary.json"
  if ! jq -e '(.problems | type) == "array" and (.modules | type) == "array"' "$work/$kind-summary.json" >/dev/null 2>&1; then
    fail "$kind › the plan: summarize gave no verdict (exit $src): $(tail -n 1 "$work/$kind-summarize.log" | cut -c1-200)"
    continue
  fi
  while IFS=$'\t' read -r word rest; do
    case "$word" in
      PASS) printf 'PASS   %s\n' "$rest" ;;
      INFO) printf 'INFO   %s\n' "$rest" ;;
      *) fail "$rest" ;;
    esac
  done < <(judge "$kind")
  if ((src != 0)) && [[ "$(jq -r '.gate' "$work/$kind-summary.json")" == pass ]]; then
    fail "$kind › the plan: summarize exit $src"
  fi
done

FINISHED=1
exit "$failed"
