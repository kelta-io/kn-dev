#!/usr/bin/env bash
# P1.09b — a flagged bootstrap password at direct login, and the forced-change account (spec:
# kn-dev/specs/p1/09b-identity-sessions.md, "Forced change at sign-in", "Bootstrap", R14, C17,
# Q9).
#
# Kelta Next only (spec §6). It needs slices 09a and 09b: until KN_SLICES
# lists both, every case prints SKIP "runs when 09b / 09a land". See README.md in this folder.
#
# Runs `kn bootstrap` in one-off containers of the stack's `kn` image, as P1.09a's
# identity-bootstrap.sh does, and reads what it wrote as a superuser (P1.02's lib.sh). Every run
# uses a new slug and email. The tenants made here stay (no tenant delete): use a throwaway stack.
# 09a's identity-bootstrap.sh already checks that a bootstrap password is stored flagged; this
# script checks that 09b enforces the flag.
#
# Cases:
#   a flagged credential gets credentials_expired at direct login          R14, C17 (DIRECT_LOGIN=1)
#
# The browser half (the change form, then the code) is ../identity/tests/password-change.spec.ts
# › a flagged credential must be changed at sign-in, then continues to the client. With
# FORCED_PASSWORD set, this script makes its account: it bootstraps one more tenant whose admin
# has that password, flagged, and prints FORCED_ISSUER, FORCED_USERNAME and FORCED_REDIRECT_URI
# for the Playwright run. (review 2026-11-01, finding 9) It also bootstraps a second such tenant
# for the change form's lockout case and prints FORCED_LOCKOUT_ISSUER, FORCED_LOCKOUT_USERNAME
# and FORCED_LOCKOUT_REDIRECT_URI. It never prints the password.
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   ISSUER_BASE             required. The stack's KELTA_AUTH_ISSUER_URI, as this script reaches it.
#   COMPOSE                 compose command (default "docker compose").
#   SERVICE                 compose service whose image and environment run the commands
#                           (default kn-bootstrap: since slice 10, the `kn` service's environment
#                           holds the edge's variables, KN_EDGE_* and KN_SHELL_URL, which
#                           `kn bootstrap` refuses as unknown KN_ variables, exit 78).
#   DIRECT_LOGIN            "1" when the stack has direct login on (09a's test stack).
#   FORCED_PASSWORD         optional. Makes the forced-change account (above).
#   OIDC_REDIRECT_URI       optional. The CLI's loopback callback of the OIDC_ISSUER tenant. Its
#                           origin plus "/<slug>/auth/callback" is printed as FORCED_REDIRECT_URI
#                           (and FORCED_LOCKOUT_REDIRECT_URI): 09a's loopback rule takes any port
#                           but the tenant's own slug in the path (review 2026-11-01).
#   SETTLE_SECONDS          how long a new tenant may take to reach kn-identity (default 5).
#   RUN_TIMEOUT             seconds per command (default 120).
#   KN_PHASE, KN_SLICES     the slice gate, as in the other scripts here (README.md).
#   KN_PLATFORM_LIB         path of lib.sh (default: the one next to this script).
#
# Needs bash 3.2+, psql 15+, docker compose v2, curl, jq.
set -euo pipefail

CASES=(
  "a flagged credential gets credentials_expired at direct login"
)

# The slice gate (../api/support/tenancy.ts `slicesBuilt`): "9b" and "09b" name the same slice.
# It runs before lib.sh, which needs the database variables.
NEEDED_SLICES=(09b 09a)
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
        printf 'SKIP   %s: %s\n' "$case_name" "runs when 09b / 09a land (KN_SLICES=$KN_SLICES)"
      done
      exit 0
    fi
  done
fi

# shellcheck source-path=SCRIPTDIR source=lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/lib.sh}"

: "${ISSUER_BASE:?set ISSUER_BASE}"
ISSUER_BASE="${ISSUER_BASE%/}"
COMPOSE="${COMPOSE:-docker compose}"
SERVICE="${SERVICE:-kn-bootstrap}"
SETTLE_SECONDS="${SETTLE_SECONDS:-5}"
RUN_TIMEOUT="${RUN_TIMEOUT:-120}"
read -r -a COMPOSE_CMD <<<"$COMPOSE"
WORK="$(mktemp -d)"
# shellcheck disable=SC2317,SC2329  # runs indirectly, through on_exit
remove_work() { rm -rf "$WORK"; }
on_exit remove_work

require_stack

# bootstrap <label> <slug> [env assignments…]: `kn bootstrap` without a terminal. Sets RC and OUT.
bootstrap() {
  local label="$1" slug="$2"; shift 2
  local -a envs=(-e "KN_BOOTSTRAP_TENANT_SLUG=$slug" -e "KN_BOOTSTRAP_TENANT_NAME=Acceptance $slug"
                 -e "KN_BOOTSTRAP_ADMIN_EMAIL=$slug@example.com")
  local kv
  for kv in "$@"; do envs+=(-e "$kv"); done
  OUT="$WORK/$label.log"
  RC=0
  timeout "$RUN_TIMEOUT" "${COMPOSE_CMD[@]}" run --rm --no-deps -T "${envs[@]}" "$SERVICE" bootstrap \
    >"$OUT" 2>&1 </dev/null || RC=$?
}

new_slug() { printf 'acc-sess-%s' "$(rand_hex 5)"; }
new_password() { printf 'Kq7%sZx' "$(rand_digits 16)"; }

# credential_row <slug>: "<force_change>|<failed_attempts>" of the admin's credential, or empty.
credential_row() {
  admin_sql "SELECT c.force_change || '|' || c.failed_attempts
             FROM identity.password_credential c JOIN public.tenant t ON t.id = c.tenant_id
             WHERE t.slug = $(sql_lit "$1")"
}

# direct_login <slug> <password>: sets STATUS and BODY; retries while the tenant is not yet known.
direct_login() {
  local slug="$1" password="$2" i
  BODY="$WORK/direct-login.json"
  STATUS=""
  for ((i = 0; i < SETTLE_SECONDS * 2; i++)); do
    STATUS="$(curl -sS -o "$BODY" -w '%{http_code}' --max-time 30 -H 'Content-Type: application/json' \
      --data "$(jq -cn --arg u "$slug@example.com" --arg p "$password" '{username: $u, password: $p}')" \
      "$ISSUER_BASE/$slug/auth/direct-login")"
    [[ "$STATUS" != 404 ]] && break
    sleep 0.5
  done
}

echo "== identity-sessions: SERVICE=$SERVICE ISSUER_BASE=$ISSUER_BASE"

# --- a flagged credential gets credentials_expired at direct login
case_name="${CASES[0]}"
if [[ "${DIRECT_LOGIN:-}" != "1" ]]; then
  skip "$case_name" "needs DIRECT_LOGIN=1"
else
  slug_a="$(new_slug)"
  password_a="$(new_password)"
  remember_secret "$password_a"
  bootstrap flagged "$slug_a" "KELTA_BOOTSTRAP_ADMIN_PASSWORD=$password_a"
  if ((RC != 0)) || [[ "$(credential_row "$slug_a")" != 'true|0' ]]; then
    fail "$case_name" "exit $RC, or no flagged credential for $slug_a: $(one_line "$(cat "$OUT")")"
  else
    direct_login "$slug_a" "$password_a"
    error="$(jq -r '.error // empty' "$BODY" 2>/dev/null || true)"
    if [[ "$STATUS" != 403 || "$error" != credentials_expired ]]; then
      fail "$case_name" "want 403 credentials_expired, got $STATUS: $(one_line "$(cat "$BODY")")"
    elif [[ -n "$(jq -r '.access_token // .force_change_url // empty' "$BODY")" ]]; then
      fail "$case_name" "the answer carries a token or a force_change_url"
    elif [[ "$(credential_row "$slug_a")" != 'true|0' ]]; then
      fail "$case_name" "the flag was cleared or the attempt was counted as a failure"
    else
      direct_login "$slug_a" "${password_a}-wrong"
      if [[ "$STATUS" == 403 ]]; then
        fail "$case_name" "a wrong password also answered 403: the flag must show only after the right one"
      else
        pass "$case_name" "right password 403 credentials_expired; wrong password $STATUS"
      fi
    fi
  fi
fi

# callback_for <slug>: the origin of OIDC_REDIRECT_URI plus the tenant's callback path, or empty.
callback_for() {
  local uri="${OIDC_REDIRECT_URI:-}" scheme rest
  [[ -z "$uri" ]] && return 0
  scheme="${uri%%://*}"
  rest="${uri#*://}"
  printf '%s://%s/%s/auth/callback' "$scheme" "${rest%%/*}" "$1"
}

# forced_account <label> <prefix>: bootstraps a tenant whose admin has FORCED_PASSWORD, flagged,
# and prints <prefix>_ISSUER, <prefix>_USERNAME and <prefix>_REDIRECT_URI.
forced_account() {
  local label="$1" prefix="$2" slug callback
  slug="$(new_slug)"
  remember_secret "$FORCED_PASSWORD"
  bootstrap "$label" "$slug" "KELTA_BOOTSTRAP_ADMIN_PASSWORD=$FORCED_PASSWORD"
  if ((RC != 0)) || [[ "$(credential_row "$slug")" != 'true|'* ]]; then
    fail "$label account" "exit $RC or no flagged credential for $slug"
    return 0
  fi
  echo "${prefix}_ISSUER=$ISSUER_BASE/$slug"
  echo "${prefix}_USERNAME=$slug@example.com"
  callback="$(callback_for "$slug")"
  if [[ -n "$callback" ]]; then
    echo "${prefix}_REDIRECT_URI=$callback"
  fi
}

# --- the forced-change accounts for ../identity/tests/password-change.spec.ts
if [[ -n "${FORCED_PASSWORD:-}" ]]; then
  forced_account forced FORCED
  forced_account forced-lockout FORCED_LOCKOUT
fi

finish
