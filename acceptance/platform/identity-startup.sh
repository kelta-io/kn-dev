#!/usr/bin/env bash
# P1.09a — kn-identity's startup refusals and the direct-login opt-in (spec:
# kn-dev/specs/p1/09a-identity-core.md, "Keys", "Bootstrap config", "Direct login", R15, R22,
# C4, C17, Q8; reviewed 2026-11-01, findings 6, 24 and 25).
#
# Kelta Next only (spec §6). It needs slice 09a: until KN_SLICES lists
# 09a, every case prints SKIP "runs when 09a lands". See README.md in this folder for the last
# run.
#
# The refusal cases start one-off `serve` containers of the stack's image with one bootstrap
# value broken (`compose run --no-deps`, the P1.01 pattern). Each must exit 78, name the
# variable and never print a key or secret. The running stack is not touched.
#
# The direct-login case uses the running stack: it flips the platform setting
# identity.direct-login.enabled and checks that direct login answers only when the bootstrap
# value KN_IDENTITY_DIRECT_LOGIN_ALLOWED is true as well.
#
# Cases:
#   a missing key set refuses to start                                   C4
#   a key under 2048 bits refuses to start                               C4
#   two private keys refuse to start                                     C4
#   a non-RSA key refuses to start                                       C4
#   a key for encryption or another algorithm refuses to start           C4, finding 25
#   an issuer base that is not https, or has a query or trailing slash, refuses to start
#   a missing hash key refuses to start                                  finding 6
#   a hash key under 32 bytes refuses to start                           finding 6
#   the direct-login opt-in logs a warning at start                      Q8
#   actuator info shows the direct-login keys                            Q8, finding 24 (INFO_URL)
#   direct login is 404 unless both keys are on                          R22, C17 (ALLOW_MUTATION=1)
#
# Environment:
#   COMPOSE                 compose command (default "docker compose").
#   SERVICE                 compose service that serves kn-identity (default kn).
#   RUN_TIMEOUT             seconds before a container that did not refuse is killed (default 60).
#   ISSUER                  the issuer of an existing tenant, as this script reaches it.
#   USERNAME, PASSWORD      an account of that tenant (direct-login case).
#   PLATFORM_BASE_URL, PLATFORM_TOKEN
#                           a platform admin (direct-login case).
#   STACK_DIRECT_LOGIN_ALLOWED
#                           "true" or "false": the running stack's KN_IDENTITY_DIRECT_LOGIN_ALLOWED
#                           (only kn-dev's compose/overlays/test.yaml sets it true, finding 24).
#   INFO_URL                the running stack's /actuator/info of the kn-identity process.
#   ALLOW_MUTATION          "1" runs the direct-login case, which changes a platform setting for a
#                           moment and restores it.
#   SETTLE_SECONDS          how long a setting change may take to apply (default 5).
#   KN_PHASE, KN_SLICES     the slice gate, as in the other scripts here (README.md).
#
# Needs bash 3.2+, docker compose v2, curl, jq, node 20+ (to make test keys).
set -euo pipefail
# A failure inside `$(…)` stops the script. macOS's bash 3.2 has no inherit_errexit; its posix mode
# does the same, but allows no `<(…)` and keeps `VAR=x function`'s VAR after the call.
shopt -s inherit_errexit 2>/dev/null || set -o posix

CASES=(
  "a missing key set refuses to start"
  "a key under 2048 bits refuses to start"
  "two private keys refuse to start"
  "a non-RSA key refuses to start"
  "a key for encryption or another algorithm refuses to start"
  "an issuer base that is not https, or has a query or trailing slash, refuses to start"
  "a missing hash key refuses to start"
  "a hash key under 32 bytes refuses to start"
  "the direct-login opt-in logs a warning at start"
  "actuator info shows the direct-login keys"
  "direct login is 404 unless both keys are on"
)

# The slice gate (../api/support/tenancy.ts `slicesBuilt`): "9a" and "09a" name the same slice.
NEEDED_SLICES=(09a)
slice_id() {
  local id; id="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  id="${id//[[:space:]]/}"
  if [[ "$id" =~ ^[0-9][a-z]?$ ]]; then id="0$id"; fi
  printf '%s' "$id"
}
if [[ -n "${KN_SLICES:-}" ]] && (( ${KN_PHASE:-1} < 2 )); then
  BUILT_SLICES=' '
  IFS=',' read -r -a LISTED_SLICES <<<"$KN_SLICES"
  for listed in "${LISTED_SLICES[@]}"; do BUILT_SLICES+="$(slice_id "$listed") "; done
  for needed in "${NEEDED_SLICES[@]}"; do
    if [[ "$BUILT_SLICES" != *" $needed "* ]]; then
      for case_name in "${CASES[@]}"; do
        printf 'SKIP   %s: %s\n' "$case_name" "runs when 09a lands (KN_SLICES=$KN_SLICES)"
      done
      exit 0
    fi
  done
fi

COMPOSE="${COMPOSE:-docker compose}"
SERVICE="${SERVICE:-kn}"
RUN_TIMEOUT="${RUN_TIMEOUT:-60}"
SETTLE_SECONDS="${SETTLE_SECONDS:-5}"
read -r -a COMPOSE_CMD <<<"$COMPOSE"
WORK="$(mktemp -d)"
FAILURES=0
NAMES=()
CLEANUPS=()
# shellcheck disable=SC2317  # runs from the EXIT trap below
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
cleanup() {
  local rc=$?
  local name i
  for ((i = ${#CLEANUPS[@]} - 1; i >= 0; i--)); do "${CLEANUPS[i]}" >/dev/null 2>&1 || true; done
  for name in ${NAMES[@]+"${NAMES[@]}"}; do docker rm -f "$name" >/dev/null 2>&1 || true; done
  rm -rf "$WORK"
  [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1
}
trap cleanup EXIT

pass() { printf 'PASS   %s\n' "$1"; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }

# run_case <label> <env assignments…>: starts `serve` once with the given -e overrides. Sets RC
# (124 = still running at RUN_TIMEOUT) and OUT.
run_case() {
  local label="$1"; shift
  local name="acc-identity-$$-${#NAMES[@]}"
  local -a envs=()
  local kv
  for kv in "$@"; do envs+=(-e "$kv"); done
  NAMES+=("$name")
  OUT="$WORK/$label.log"
  RC=0
  timeout "$RUN_TIMEOUT" "${COMPOSE_CMD[@]}" run --rm --no-deps -T --name "$name" ${envs[@]+"${envs[@]}"} "$SERVICE" serve \
    >"$OUT" 2>&1 </dev/null || RC=$?
}

# key_set <spec…>: a JWK set, one key per spec: "rsa:<bits>:<private|public>[:<use>[:<alg>]]"
# or "ec:private". `use` defaults to sig, `alg` to RS256 (ES256 for ec). Keys get a kid.
key_set() {
  node -e '
    const { generateKeyPairSync, randomUUID } = require("node:crypto");
    const keys = process.argv.slice(1).map((spec) => {
      const [kind, a, b, use, alg] = spec.split(":");
      const pair = kind === "rsa"
        ? generateKeyPairSync("rsa", { modulusLength: Number(a) })
        : generateKeyPairSync("ec", { namedCurve: "P-256" });
      const priv = (kind === "rsa" ? b : a) === "private";
      const jwk = (priv ? pair.privateKey : pair.publicKey).export({ format: "jwk" });
      return { ...jwk, kid: randomUUID(), use: use || "sig", alg: alg || (kind === "rsa" ? "RS256" : "ES256") };
    });
    process.stdout.write(JSON.stringify({ keys }));
  ' "$@"
}

# expect_refusal <case> <variable> [secret]: the last run exited 78, named the variable and did
# not print the secret.
expect_refusal() {
  local name="$1" variable="$2" secret="${3:-}"
  if ((RC != 78)); then
    fail "$name" "want exit 78, got $RC: $(tr '\n' ' ' <"$OUT" | cut -c1-300)"
  elif ! grep -qF -- "$variable" "$OUT"; then
    fail "$name" "the output does not name $variable"
  elif [[ -n "$secret" ]] && grep -qF -- "$secret" "$OUT"; then
    fail "$name" "the output holds the secret value"
  else
    pass "$name"
  fi
}

echo "== identity-startup: SERVICE=$SERVICE"

# --- keys (C4)
run_case no-keys "JWK_SET="
expect_refusal "a missing key set refuses to start" JWK_SET

short="$(key_set rsa:1024:private)"
run_case short-key "JWK_SET=$short"
expect_refusal "a key under 2048 bits refuses to start" JWK_SET "$(jq -r '.keys[0].d' <<<"$short")"

two="$(key_set rsa:2048:private rsa:2048:private)"
run_case two-private "JWK_SET=$two"
expect_refusal "two private keys refuse to start" JWK_SET "$(jq -r '.keys[1].d' <<<"$two")"

ec="$(key_set ec:private)"
run_case ec-key "JWK_SET=$ec"
expect_refusal "a non-RSA key refuses to start" JWK_SET "$(jq -r '.keys[0].d' <<<"$ec")"

# --- use and alg (review 2026-11-01, finding 25): a key without them is accepted, any other
# value refuses
verdict=""
for spec in rsa:2048:private:enc rsa:2048:private:sig:RS512 rsa:2048:private:sig:PS256; do
  keys="$(key_set "$spec")"
  run_case key-use-alg "JWK_SET=$keys"
  if ((RC != 78)) || ! grep -qF JWK_SET "$OUT" || grep -qF -- "$(jq -r '.keys[0].d' <<<"$keys")" "$OUT"; then
    verdict+="'$spec' exit $RC; "
  fi
done
if [[ -n "$verdict" ]]; then
  fail "a key for encryption or another algorithm refuses to start" "$verdict"
else
  pass "a key for encryption or another algorithm refuses to start"
fi

# --- issuer base (spec "Bootstrap config")
verdict=""
for bad in "http://acc-issuer.example.com" "https://acc-issuer.example.com/" "https://acc-issuer.example.com?x=1" "https://user@acc-issuer.example.com" "acc-issuer.example.com"; do
  run_case issuer "KELTA_AUTH_ISSUER_URI=$bad"
  if ((RC != 78)) || ! grep -qF KELTA_AUTH_ISSUER_URI "$OUT"; then verdict+="'$bad' exit $RC; "; fi
done
if [[ -n "$verdict" ]]; then
  fail "an issuer base that is not https, or has a query or trailing slash, refuses to start" "$verdict"
else
  pass "an issuer base that is not https, or has a query or trailing slash, refuses to start"
fi

# --- the client-secret HMAC key (review 2026-11-01, finding 6): required, at least 32 bytes
run_case no-hash-key "KN_IDENTITY_HASH_KEY="
expect_refusal "a missing hash key refuses to start" KN_IDENTITY_HASH_KEY
short_hash_key="$(head -c 16 /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n')"
run_case short-hash-key "KN_IDENTITY_HASH_KEY=$short_hash_key"
expect_refusal "a hash key under 32 bytes refuses to start" KN_IDENTITY_HASH_KEY "$short_hash_key"

# --- the opt-in warns at start (Q8): the container keeps running, so RC is 124
run_case direct-login-warning "KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true"
if grep -qiE 'warn.*direct.?login|direct.?login.*warn' "$OUT"; then
  pass "the direct-login opt-in logs a warning at start"
else
  fail "the direct-login opt-in logs a warning at start" "no WARN line naming direct login (exit $RC)"
fi

# --- actuator info shows both direct-login keys (review 2026-11-01, finding 24)
case_name="actuator info shows the direct-login keys"
if [[ -z "${INFO_URL:-}" ]]; then
  skip "$case_name" "needs INFO_URL: the running stack's /actuator/info"
elif [[ "${STACK_DIRECT_LOGIN_ALLOWED:-}" != true && "${STACK_DIRECT_LOGIN_ALLOWED:-}" != false ]]; then
  skip "$case_name" "needs STACK_DIRECT_LOGIN_ALLOWED=true|false"
else
  info="$(curl -sS --max-time 30 "$INFO_URL")"
  # Nested or dotted keys; `//` would also replace a `false`, so test for null explicitly.
  info_key() { jq -r --arg k "$1" '(.identity.directLogin[$k]) as $v | if $v == null then .["identity.directLogin.\($k)"] else $v end | tostring' <<<"$info"; }
  allowed="$(info_key allowed)"
  enabled="$(info_key enabled)"
  if [[ "$allowed" != "$STACK_DIRECT_LOGIN_ALLOWED" ]]; then
    fail "$case_name" "identity.directLogin.allowed is '$allowed', want $STACK_DIRECT_LOGIN_ALLOWED"
  elif [[ "$enabled" != true && "$enabled" != false ]]; then
    fail "$case_name" "identity.directLogin.enabled is '$enabled', want a boolean"
  else
    pass "$case_name"
  fi
fi

# --- direct login is 404 unless both keys are on (R22, C17)
case_name="direct login is 404 unless both keys are on"
if [[ "${ALLOW_MUTATION:-}" != "1" ]]; then
  skip "$case_name" "changes a platform setting; set ALLOW_MUTATION=1 on a throwaway stack"
elif [[ -z "${ISSUER:-}" || -z "${USERNAME:-}" || -z "${PASSWORD:-}" || -z "${PLATFORM_BASE_URL:-}" || -z "${PLATFORM_TOKEN:-}" ]]; then
  skip "$case_name" "needs ISSUER, USERNAME, PASSWORD, PLATFORM_BASE_URL and PLATFORM_TOKEN"
elif [[ "${STACK_DIRECT_LOGIN_ALLOWED:-}" != true && "${STACK_DIRECT_LOGIN_ALLOWED:-}" != false ]]; then
  skip "$case_name" "needs STACK_DIRECT_LOGIN_ALLOWED=true|false"
else
  setting_url="${PLATFORM_BASE_URL%/}/api/admin/settings/identity.direct-login.enabled"
  auth=(-H "Authorization: Bearer $PLATFORM_TOKEN" -H 'Accept: application/vnd.api+json')
  setting_status="$(curl -sS -o "$WORK/setting.json" -w '%{http_code}' --max-time 30 "${auth[@]}" "$setting_url")"
fi
if [[ "${setting_status:-}" == 404 ]]; then
  # kn-core installs no module's setting definitions yet (kn-dev spec p1/09a §9, item 2), so the
  # setting cannot be read or written on any stack
  skip "$case_name" "needs kn-core to install kn-identity's setting definitions (kn-dev spec p1/09a §9, item 2): GET /api/admin/settings/identity.direct-login.enabled answers 404"
elif [[ -n "${setting_status:-}" ]]; then
  before="$(jq -c '.data.attributes.value' "$WORK/setting.json")"
  # put_setting <JSON>: the platform value, a `setting-values` resource (spec p2/40 → Settings):
  # PATCH the stored one, or POST one. Prints the write's status.
  values_url="${PLATFORM_BASE_URL%/}/api/admin/setting-values"
  put_setting() {
    local id
    id="$(curl -sS --max-time 30 "${auth[@]}" \
      "$values_url?filter%5Bkey%5D=identity.direct-login.enabled&filter%5Bscope%5D=platform" \
      | jq -r '[.data[]? | select(.attributes.key == "identity.direct-login.enabled" and .attributes.scope == "platform")][0].id // empty' \
        2>/dev/null)"
    if [[ -n "$id" ]]; then
      curl -sS -o /dev/null -w '%{http_code}' --max-time 30 -X PATCH "${auth[@]}" \
        -H 'Content-Type: application/vnd.api+json' \
        --data "$(jq -cn --arg id "$id" --argjson v "$1" '{data: {type: "setting-values", id: $id, attributes: {value: $v}}}')" \
        "$values_url/$id"
    else
      curl -sS -o /dev/null -w '%{http_code}' --max-time 30 -X POST "${auth[@]}" \
        -H 'Content-Type: application/vnd.api+json' \
        --data "$(jq -cn --argjson v "$1" \
          '{data: {type: "setting-values", attributes: {key: "identity.direct-login.enabled", scope: "platform", value: $v}}}')" \
        "$values_url"
    fi
  }
  restore_setting() { put_setting "$before" >/dev/null; }
  CLEANUPS+=(restore_setting)
  direct_status() {
    curl -sS -o /dev/null -w '%{http_code}' --max-time 30 -H 'Content-Type: application/json' \
      --data "$(jq -cn --arg u "$USERNAME" --arg p "$PASSWORD" '{username: $u, password: $p}')" \
      "${ISSUER%/}/auth/direct-login"
  }
  # settles_to <status>: direct login answers <status> within SETTLE_SECONDS
  settles_to() {
    local i got=""
    for ((i = 0; i < SETTLE_SECONDS * 2; i++)); do
      got="$(direct_status)"; [[ "$got" == "$1" ]] && return 0; sleep 0.5
    done
    echo "$got"; return 1
  }
  verdict=""
  [[ "$(put_setting false)" =~ ^20[01]$ ]] || verdict+="setting false not written; "
  settles_to 404 >/dev/null || verdict+="setting off: not 404; "
  [[ "$(put_setting true)" =~ ^20[01]$ ]] || verdict+="setting true not written; "
  if [[ "$STACK_DIRECT_LOGIN_ALLOWED" == true ]]; then
    settles_to 200 >/dev/null || verdict+="both on: not 200; "
  else
    sleep "$SETTLE_SECONDS"
    [[ "$(direct_status)" == 404 ]] || verdict+="setting on, bootstrap off: not 404; "
  fi
  restore_setting
  if [[ -n "$verdict" ]]; then fail "$case_name" "$verdict"; else pass "$case_name" ; fi
fi

FINISHED=1
exit $((FAILURES == 0 ? 0 : 1))
