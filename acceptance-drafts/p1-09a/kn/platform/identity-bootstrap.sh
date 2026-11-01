#!/usr/bin/env bash
# P1.09a — `kn bootstrap`, `kn identity-client-secret` and credentials at rest (spec:
# kn-dev/specs/p1/09a-identity-core.md, "Bootstrap", "Passwords", "Claim links", "Clients",
# R13, R23, C6, C16, C18, P3).
#
# Draft for kn-acceptance `kn/platform/` (Kelta Next suite), Kelta Next only. Status: not yet
# run.
#
# Runs the commands in one-off containers of the stack's `kn` image (`compose run --no-deps`,
# the P1.01 pattern) and reads what they wrote as a superuser (P1.02's lib.sh). Every run uses
# a new slug and email, so the stack's own tenants are not touched. The tenants made here stay
# (no tenant delete, spec 02 Q11): use a throwaway stack.
#
# Cases:
#   a run without a terminal provisions the tenant and prints no link      R23, C18, P3
#   a run on a terminal prints one claim link                             R23, C18, P3
#   no claim token or password is stored or logged in clear               claim links, rule 5
#   the password variable sets a credential and is never printed          R23, C18
#   a rerun changes nothing                                               C18
#   a bcrypt credential signs in and is rehashed to argon2id              R13, C6 (DIRECT_LOGIN=1)
#   with no effective platform admin a rerun grants again                 C18 (ALLOW_MUTATION=1)
#   a client secret is stored only as a hash                              C16 (CONFIDENTIAL_CLIENT_ID)
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   ISSUER_BASE             required. The stack's KELTA_AUTH_ISSUER_URI, as this script reaches it.
#   COMPOSE                 compose command (default "docker compose").
#   SERVICE                 compose service whose image and environment run the commands
#                           (default kn).
#   LOG_SERVICES            compose services whose logs must not hold a token (default kn).
#   DIRECT_LOGIN            "1" when the stack has direct login on (the bcrypt case signs in
#                           through it).
#   ALLOW_MUTATION          "1" runs the grant case: it revokes every platform-admin grant for a
#                           moment and restores them. Nobody else may use the stack meanwhile.
#   CONFIDENTIAL_CLIENT_ID  a confidential client of identity.clients (the client-secret case).
#   SETTLE_SECONDS          how long a new tenant may take to reach kn-identity (default 5).
#   RUN_TIMEOUT             seconds per command (default 120).
#   KN_PLATFORM_LIB         path of P1.02's lib.sh (as in the P1.06 drafts).
#
# Needs bash 4.4+, psql 15+, docker compose v2, curl, jq, script (util-linux), htpasswd
# (apache2-utils), basenc or base64, sha256sum, GNU coreutils.
set -euo pipefail

# shellcheck source=../../../p1-02/lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/../../../p1-02/lib.sh}"

: "${ISSUER_BASE:?set ISSUER_BASE}"
ISSUER_BASE="${ISSUER_BASE%/}"
COMPOSE="${COMPOSE:-docker compose}"
SERVICE="${SERVICE:-kn}"
LOG_SERVICES="${LOG_SERVICES:-kn}"
SETTLE_SECONDS="${SETTLE_SECONDS:-5}"
RUN_TIMEOUT="${RUN_TIMEOUT:-120}"
read -r -a COMPOSE_CMD <<<"$COMPOSE"
WORK="$(mktemp -d)"
remove_work() { rm -rf "$WORK"; }
on_exit remove_work

require_stack

# run_kn <label> <tty|notty> <args…> [-- env assignments…]: one `kn` command in a one-off
# container. Sets RC and OUT (the combined output file).
run_kn() {
  local label="$1" mode="$2"; shift 2
  local -a args=() envs=()
  while (($#)) && [[ "$1" != "--" ]]; do args+=("$1"); shift; done
  if (($#)); then shift; for kv in "$@"; do envs+=(-e "$kv"); done; fi
  OUT="$WORK/$label.log"
  RC=0
  if [[ "$mode" == tty ]]; then
    local cmd
    printf -v cmd '%q ' "${COMPOSE_CMD[@]}" run --rm --no-deps "${envs[@]}" "$SERVICE" "${args[@]}"
    timeout "$RUN_TIMEOUT" script -qec "$cmd" /dev/null >"$OUT" 2>&1 || RC=$?
  else
    timeout "$RUN_TIMEOUT" "${COMPOSE_CMD[@]}" run --rm --no-deps -T "${envs[@]}" "$SERVICE" "${args[@]}" \
      >"$OUT" 2>&1 </dev/null || RC=$?
  fi
}

new_slug() { printf 'acc-boot-%s' "$(rand_hex 5)"; }

# bootstrap <label> <tty|notty> <slug> [env assignments…]
bootstrap() {
  local label="$1" mode="$2" slug="$3"; shift 3
  run_kn "$label" "$mode" bootstrap -- \
    "KN_BOOTSTRAP_TENANT_SLUG=$slug" "KN_BOOTSTRAP_TENANT_NAME=Acceptance $slug" \
    "KN_BOOTSTRAP_ADMIN_EMAIL=$slug@example.com" "$@"
}

tenant_id_of() { admin_sql "SELECT id FROM public.tenant WHERE slug = $(sql_lit "$1")"; }

admin_id_of() {
  admin_sql "SELECT u.id FROM public.platform_user u JOIN public.tenant t ON t.id = u.tenant_id
             WHERE t.slug = $(sql_lit "$1") AND lower(u.email) = lower($(sql_lit "$1@example.com"))"
}

credential_of() {
  admin_sql "SELECT c.password_hash FROM identity.password_credential c JOIN public.tenant t ON t.id = c.tenant_id
             WHERE t.slug = $(sql_lit "$1")"
}

# b64url_sha256_hex <base64url>: the hex SHA-256 of the decoded bytes.
b64url_sha256_hex() {
  local s="${1//-/+}"; s="${s//_//}"
  while ((${#s} % 4)); do s+="="; done
  printf '%s' "$s" | base64 -d | sha256sum | cut -d' ' -f1
}

logs_contain() {
  local needle="$1" service
  for service in $LOG_SERVICES; do
    if "${COMPOSE_CMD[@]}" logs --no-color "$service" 2>/dev/null | grep -qF -- "$needle"; then return 0; fi
  done
  return 1
}

echo "== identity-bootstrap: SERVICE=$SERVICE ISSUER_BASE=$ISSUER_BASE"

# --- a run without a terminal provisions the tenant and prints no link
slug_a="$(new_slug)"
bootstrap notty notty "$slug_a"
case_name="a run without a terminal provisions the tenant and prints no link"
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(one_line "$(cat "$OUT")")"
elif [[ -z "$(tenant_id_of "$slug_a")" || -z "$(admin_id_of "$slug_a")" ]]; then
  fail "$case_name" "no tenant or admin user for $slug_a"
elif [[ -n "$(credential_of "$slug_a")" ]]; then
  fail "$case_name" "the admin has a credential without a password variable"
elif grep -q '/claim#' "$OUT"; then
  fail "$case_name" "a claim link was printed without a terminal"
elif [[ "$(admin_sql "SELECT count(*) FROM identity.claim_link l JOIN public.tenant t ON t.id = l.tenant_id WHERE t.slug = $(sql_lit "$slug_a")")" != "0" ]]; then
  fail "$case_name" "a claim link was minted without a terminal"
elif ! grep -q 'KELTA_BOOTSTRAP_ADMIN_PASSWORD' "$OUT"; then
  fail "$case_name" "the output does not say how to get first access"
else
  pass "$case_name"
fi

# --- a run on a terminal prints one claim link (the same tenant: the admin still has no credential)
bootstrap tty tty "$slug_a"
case_name="a run on a terminal prints one claim link"
mapfile -t links < <(grep -oE "https?://[^[:space:]]+/$slug_a/claim#[A-Za-z0-9_-]+" "$OUT" | sort -u)
token=""
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(one_line "$(cat "$OUT")")"
elif ((${#links[@]} != 1)); then
  fail "$case_name" "want one link under .../$slug_a/claim#, got ${#links[@]}"
elif [[ "${links[0]%%#*}" != "$ISSUER_BASE/$slug_a/claim" ]]; then
  fail "$case_name" "link not under the tenant issuer: ${links[0]%%#*}"
else
  token="${links[0]#*#}"
  if ((${#token} < 43)); then
    fail "$case_name" "token shorter than 32 bytes"
  else
    pass "$case_name"
  fi
fi

# --- no claim token or password is stored or logged in clear
case_name="no claim token or password is stored or logged in clear"
if [[ -z "$token" ]]; then
  skip "$case_name" "no token from the previous case"
else
  stored="$(admin_sql "SELECT encode(l.token_hash, 'hex') FROM identity.claim_link l JOIN public.tenant t ON t.id = l.tenant_id
                       WHERE t.slug = $(sql_lit "$slug_a") AND l.redeemed_at IS NULL AND l.revoked_at IS NULL")"
  in_row="$(admin_sql "SELECT count(*) FROM identity.claim_link l WHERE position($(sql_lit "$token") IN row_to_json(l)::text) > 0")"
  if [[ "$stored" != "$(b64url_sha256_hex "$token")" ]]; then
    fail "$case_name" "the open link's token_hash is not the SHA-256 of the printed token's bytes"
  elif [[ "$in_row" != "0" ]]; then
    fail "$case_name" "a claim_link row holds the token in clear"
  elif logs_contain "$token"; then
    fail "$case_name" "the token appears in the logs of $LOG_SERVICES"
  else
    pass "$case_name"
  fi
fi

# --- the password variable sets a credential and is never printed
slug_c="$(new_slug)"
password_c="Kq7$(rand_hex 12)Zx"
bootstrap password notty "$slug_c" "KELTA_BOOTSTRAP_ADMIN_PASSWORD=$password_c"
case_name="the password variable sets a credential and is never printed"
hash_c="$(credential_of "$slug_c")"
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(one_line "$(cat "$OUT")")"
elif grep -qF -- "$password_c" "$OUT" || logs_contain "$password_c"; then
  fail "$case_name" "the password appears in the output or the logs"
elif [[ "$hash_c" != '{argon2}$argon2id$'* ]]; then
  fail "$case_name" "want an {argon2} argon2id hash, got '${hash_c:0:16}…'"
elif [[ "$hash_c" == *"$password_c"* ]]; then
  fail "$case_name" "the hash column holds the password"
elif ! grep -qF "$slug_c@example.com" "$OUT"; then
  fail "$case_name" "the output does not name the account"
else
  pass "$case_name"
fi

# --- a rerun changes nothing
bootstrap rerun notty "$slug_c" "KELTA_BOOTSTRAP_ADMIN_PASSWORD=Other$(rand_hex 12)"
case_name="a rerun changes nothing"
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(one_line "$(cat "$OUT")")"
elif [[ "$(credential_of "$slug_c")" != "$hash_c" ]]; then
  fail "$case_name" "the credential changed"
elif [[ "$(admin_sql "SELECT count(*) FROM public.tenant WHERE slug = $(sql_lit "$slug_c")")" != "1" ]]; then
  fail "$case_name" "the tenant was provisioned twice"
else
  pass "$case_name"
fi

# --- a bcrypt credential signs in and is rehashed to argon2id
case_name="a bcrypt credential signs in and is rehashed to argon2id"
if [[ "${DIRECT_LOGIN:-}" != "1" ]]; then
  skip "$case_name" "needs DIRECT_LOGIN=1 to sign in without a browser"
else
  verdicts=""
  for form in prefixed bare; do
    bcrypt="$(htpasswd -nbBC 10 '' "$password_c" | tr -d ':\n')"
    bcrypt="\$2a\$${bcrypt#\$2y\$}"
    [[ "$form" == prefixed ]] && bcrypt="{bcrypt}$bcrypt"
    admin_sql "UPDATE identity.password_credential c SET password_hash = $(sql_lit "$bcrypt")
               FROM public.tenant t WHERE t.id = c.tenant_id AND t.slug = $(sql_lit "$slug_c")" >/dev/null
    status=""
    for ((i = 0; i < SETTLE_SECONDS * 2; i++)); do
      status="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 30 -H 'Content-Type: application/json' \
        --data "$(jq -cn --arg u "$slug_c@example.com" --arg p "$password_c" '{username: $u, password: $p}')" \
        "$ISSUER_BASE/$slug_c/auth/direct-login")"
      [[ "$status" == 200 ]] && break
      sleep 0.5
    done
    after="$(credential_of "$slug_c")"
    if [[ "$status" != 200 ]]; then
      verdicts+="$form: sign-in answered $status; "
    elif [[ "$after" != '{argon2}$argon2id$'* ]]; then
      verdicts+="$form: not rehashed ('${after:0:12}…'); "
    fi
  done
  if [[ -n "$verdicts" ]]; then fail "$case_name" "$verdicts"; else pass "$case_name" "{bcrypt}\$2a\$ and bare \$2a\$"; fi
fi

# --- with no effective platform admin a rerun grants again
case_name="with no effective platform admin a rerun grants again"
if [[ "${ALLOW_MUTATION:-}" != "1" ]]; then
  skip "$case_name" "revokes every grant for a moment; set ALLOW_MUTATION=1 on a throwaway stack"
else
  revoked="$(admin_sql "UPDATE public.platform_admin SET revoked_at = now() WHERE revoked_at IS NULL RETURNING id" | paste -sd, -)"
  restore_grants() {
    [[ -n "$revoked" ]] && admin_sql "UPDATE public.platform_admin SET revoked_at = NULL, revoked_by = NULL
                                      WHERE id = ANY ($(sql_lit "{$revoked}")::uuid[])" >/dev/null
    admin_sql "UPDATE public.platform_admin SET revoked_at = now()
               WHERE revoked_at IS NULL AND grantee_user_id = $(sql_lit "$(admin_id_of "$slug_c")")::uuid" >/dev/null
  }
  on_exit restore_grants
  bootstrap grant notty "$slug_c"
  granted="$(admin_sql "SELECT count(*) FROM public.platform_admin WHERE revoked_at IS NULL
                        AND grantee_user_id = $(sql_lit "$(admin_id_of "$slug_c")")::uuid")"
  if ((RC != 0)); then
    fail "$case_name" "exit $RC: $(one_line "$(cat "$OUT")")"
  elif [[ "$granted" != "1" ]]; then
    fail "$case_name" "want one active grant for the bootstrap admin, got $granted"
  elif [[ "$(credential_of "$slug_c")" == "" ]]; then
    fail "$case_name" "the credential was lost"
  else
    pass "$case_name"
  fi
  restore_grants
fi

# --- a client secret is stored only as a hash
case_name="a client secret is stored only as a hash"
if [[ -z "${CONFIDENTIAL_CLIENT_ID:-}" ]]; then
  skip "$case_name" "needs CONFIDENTIAL_CLIENT_ID: a confidential client of identity.clients"
else
  run_kn secret-notty notty identity-client-secret "$CONFIDENTIAL_CLIENT_ID"
  refused_rc="$RC"
  run_kn secret tty identity-client-secret "$CONFIDENTIAL_CLIENT_ID"
  secret="$(grep -oE '[A-Za-z0-9_-]{43,}' "$OUT" | head -n 1 || true)"
  stored="$(admin_sql "SELECT secret_hash FROM identity.client_secret WHERE client_id = $(sql_lit "$CONFIDENTIAL_CLIENT_ID")")"
  if ((refused_rc == 0)); then
    fail "$case_name" "without a terminal or --out the command did not refuse"
  elif ((RC != 0)) || [[ -z "$secret" ]]; then
    fail "$case_name" "exit $RC, no secret printed on a terminal"
  elif [[ "$stored" != '{argon2}$argon2id$'* || "$stored" == *"$secret"* ]]; then
    fail "$case_name" "want an {argon2} argon2id hash without the secret"
  elif logs_contain "$secret"; then
    fail "$case_name" "the secret appears in the logs"
  else
    pass "$case_name"
  fi
fi

finish
