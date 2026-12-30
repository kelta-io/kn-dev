#!/usr/bin/env bash
# P1.09a — `kn bootstrap`, `kn identity-client-secret` and credentials at rest (spec:
# kn-dev/specs/p1/09a-identity-core.md, "Bootstrap", "Passwords", "Claim links", "Clients",
# R13, R23, C6, C16, C18, P3; reviewed 2026-11-01, findings 2, 6, 17 and 25).
#
# Kelta Next only (spec §6). It needs slice 09a: until KN_SLICES lists
# 09a, every case prints SKIP "runs when 09a lands". See README.md in this folder for the last
# run.
#
# Runs the commands in named one-off containers of the stack's `kn` image (`compose run
# --no-deps`, the P1.01 pattern), without `--rm`: after each run the script reads the
# container's own log (`docker logs`, what a log shipper forwards) and copies out the file the
# command wrote, then removes the container. It reads the database as a superuser (P1.02's
# lib.sh). Every run uses a new slug and email, so the stack's own tenants are not touched. The
# tenants made here stay (no tenant delete, spec 02 Q11): use a throwaway stack.
#
# Cases:
#   a run without --claim-link-out provisions the tenant and mints no link        R23, C18, P3
#   --claim-link-out writes one link to a new 0600 file and nowhere else           R23, P3, finding 2
#   an existing --claim-link-out file is refused                                   finding 2
#   the bootstrap link expires within the bootstrap TTL                            finding 2
#   no claim token or password is stored or logged in clear                        claim links, rule 5
#   the password variable sets a credential and is never printed                   R23, C18, finding 17
#   a rerun changes nothing                                                        C18
#   a bcrypt credential signs in and is rehashed to argon2id                       R13, C6 (DIRECT_LOGIN=1)
#   with no effective platform admin a rerun grants again                          C18 (ALLOW_MUTATION=1)
#   --reset-admin-credential replaces the credential with a link                   finding 17
#   identity-client-secret without --out exits 2                                   C16, finding 2
#   a client secret is written only to its --out file and stored only as an HMAC   C16, finding 6
#   a second run replaces the secret                                               C16, finding 25
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   ISSUER_BASE             required. The stack's KELTA_AUTH_ISSUER_URI, as this script reaches it.
#   COMPOSE                 compose command (default "docker compose").
#   DOCKER                  docker command for logs, cp and rm (default "docker").
#   SERVICE                 compose service whose image and environment run the commands
#                           (default kn-bootstrap: since slice 10, the `kn` service's environment
#                           holds the edge's variables, KN_EDGE_* and KN_SHELL_URL, which
#                           `kn bootstrap` refuses as unknown KN_ variables, exit 78).
#   LOG_SERVICES            compose services whose logs must not hold a token (default kn).
#   DIRECT_LOGIN            "1" when the stack has direct login on (the bcrypt case signs in
#                           through it).
#   ALLOW_MUTATION          "1" runs the grant case: it revokes every platform-admin grant for a
#                           moment and restores them. Nobody else may use the stack meanwhile.
#   CONFIDENTIAL_CLIENT_ID  a confidential client of identity.clients (the client-secret cases).
#   BOOTSTRAP_LINK_TTL_MINUTES
#                           the stack's identity.bootstrap.claim-link-ttl-minutes (default 60,
#                           the seeded value).
#   SETTLE_SECONDS          how long a new tenant may take to reach kn-identity (default 5).
#   RUN_TIMEOUT             seconds per command (default 120).
#   KN_PHASE, KN_SLICES     the slice gate, as in the other scripts here (README.md).
#   KN_PLATFORM_LIB         path of lib.sh (default: the one next to this script).
#
# Needs bash 3.2+, psql 15+, docker compose v2, curl, jq, script, htpasswd
# (apache2-utils), base64, sha256sum.
set -euo pipefail

CASES=(
  "a run without --claim-link-out provisions the tenant and mints no link"
  "--claim-link-out writes one link to a new 0600 file and nowhere else"
  "an existing --claim-link-out file is refused"
  "the bootstrap link expires within the bootstrap TTL"
  "no claim token or password is stored or logged in clear"
  "the password variable sets a credential and is never printed"
  "a rerun changes nothing"
  "a bcrypt credential signs in and is rehashed to argon2id"
  "with no effective platform admin a rerun grants again"
  "--reset-admin-credential replaces the credential with a link"
  "identity-client-secret without --out exits 2"
  "a client secret is written only to its --out file and stored only as an HMAC"
  "a second run replaces the secret"
)

# The slice gate (../api/support/tenancy.ts `slicesBuilt`): "9a" and "09a" name the same slice.
# It runs before lib.sh, which needs the database variables.
NEEDED_SLICES=(09a)
# file_mode <file>: its permission bits in octal (GNU stat, else BSD's).
file_mode() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }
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

# shellcheck source-path=SCRIPTDIR source=lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/lib.sh}"

: "${ISSUER_BASE:?set ISSUER_BASE}"
ISSUER_BASE="${ISSUER_BASE%/}"
COMPOSE="${COMPOSE:-docker compose}"
DOCKER="${DOCKER:-docker}"
SERVICE="${SERVICE:-kn-bootstrap}"
LOG_SERVICES="${LOG_SERVICES:-kn}"
BOOTSTRAP_LINK_TTL_MINUTES="${BOOTSTRAP_LINK_TTL_MINUTES:-60}"
SETTLE_SECONDS="${SETTLE_SECONDS:-5}"
RUN_TIMEOUT="${RUN_TIMEOUT:-120}"
read -r -a COMPOSE_CMD <<<"$COMPOSE"
read -r -a DOCKER_CMD <<<"$DOCKER"
WORK="$(mktemp -d)"
# shellcheck disable=SC2317  # runs indirectly, through on_exit
remove_work() { rm -rf "$WORK"; }
on_exit remove_work

require_stack

# The stored form of an argon2id hash (spec "Passwords"): a literal, not an expansion.
# shellcheck disable=SC2016
ARGON2_PREFIX='{argon2}$argon2id$'

# The path inside the container that the commands write to. /tmp is empty in a new container.
LINK_PATH=/tmp/acc-claim-link
SECRET_PATH=/tmp/acc-client-secret

# run_kn <label> <tty|notty> <args…> [-- env assignments…]: one `kn` command in a named
# one-off container. Sets RC, OUT (what the caller saw, terminal included), LOGS (the
# container's own log) and FILE (a copy of the container's $COPY_OUT, or empty when it does not
# exist). The container is removed afterwards.
run_kn() {
  local label="$1" mode="$2"; shift 2
  local -a args=() envs=()
  while (($#)) && [[ "$1" != "--" ]]; do args+=("$1"); shift; done
  if (($#)); then shift; for kv in "$@"; do envs+=(-e "$kv"); done; fi
  local name
  name="acc-p109a-$label-$(rand_hex 4)"
  OUT="$WORK/$label.out"
  LOGS="$WORK/$label.logs"
  FILE=""
  RC=0
  if [[ "$mode" == tty ]]; then
    local cmd
    printf -v cmd '%q ' "${COMPOSE_CMD[@]}" run --name "$name" --no-deps ${envs[@]+"${envs[@]}"} "$SERVICE" ${args[@]+"${args[@]}"}
    # util-linux's script takes the command as one string, macOS's as arguments.
    if script --version >/dev/null 2>&1; then
      timeout "$RUN_TIMEOUT" script -qec "$cmd" /dev/null >"$OUT" 2>&1 || RC=$?
    else
      timeout "$RUN_TIMEOUT" script -q /dev/null bash -c "$cmd" >"$OUT" 2>&1 </dev/null || RC=$?
    fi
  else
    timeout "$RUN_TIMEOUT" "${COMPOSE_CMD[@]}" run --name "$name" --no-deps -T ${envs[@]+"${envs[@]}"} "$SERVICE" ${args[@]+"${args[@]}"} \
      >"$OUT" 2>&1 </dev/null || RC=$?
  fi
  "${DOCKER_CMD[@]}" logs "$name" >"$LOGS" 2>&1 || true
  if [[ -n "${COPY_OUT:-}" ]] && "${DOCKER_CMD[@]}" cp "$name:$COPY_OUT" "$WORK/$label.file" >/dev/null 2>&1; then
    FILE="$WORK/$label.file"
  fi
  "${DOCKER_CMD[@]}" rm -f "$name" >/dev/null 2>&1 || true
}

new_slug() { printf 'acc-boot-%s' "$(rand_hex 5)"; }

# out_line: the last command's output on one line for a FAIL detail, with anything token-shaped
# (a claim link's fragment, a run of 43 or more base64url characters) replaced, so a failure
# never prints a secret.
out_line() { one_line "$(sed -E 's/#[A-Za-z0-9_-]+/#<redacted>/g; s/[A-Za-z0-9_-]{43,}/<redacted>/g' "$OUT")"; }

# bootstrap <label> <tty|notty> <slug> [flags…] [-- env assignments…]
bootstrap() {
  local label="$1" mode="$2" slug="$3"; shift 3
  local -a flags=()
  while (($#)) && [[ "$1" != "--" ]]; do flags+=("$1"); shift; done
  if (($#)); then shift; fi
  run_kn "$label" "$mode" bootstrap ${flags[@]+"${flags[@]}"} -- \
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

links_of() {
  admin_sql "SELECT count(*) FROM identity.claim_link l JOIN public.tenant t ON t.id = l.tenant_id
             WHERE t.slug = $(sql_lit "$1")"
}

open_links_of() {
  admin_sql "SELECT count(*) FROM identity.claim_link l JOIN public.tenant t ON t.id = l.tenant_id
             WHERE t.slug = $(sql_lit "$1") AND l.redeemed_at IS NULL AND l.revoked_at IS NULL"
}

# links_in <file> <slug>: the claim links for the tenant in a file, one per line.
links_in() {
  local links link
  links="$(grep -oE "https?://[^[:space:]]+/$2/claim#[A-Za-z0-9_-]+" "$1" | sort -u || true)"
  while IFS= read -r link; do
    [[ -n "$link" ]] || continue
    remember_secret "$link"; remember_secret "${link#*#}"
    printf '%s\n' "$link"
  done <<<"$links"
}

# b64url_bytes <base64url>: the decoded bytes on stdout.
b64url_bytes() {
  local s="${1//-/+}"; s="${s//_//}"
  while ((${#s} % 4)); do s+="="; done
  printf '%s' "$s" | base64 -d
}

b64url_sha256_hex() { b64url_bytes "$1" | sha256sum | cut -d' ' -f1; }

logs_contain() {
  local needle="$1" service
  for service in $LOG_SERVICES; do
    if "${COMPOSE_CMD[@]}" logs --no-color "$service" 2>/dev/null | grep -qF -- "$needle"; then return 0; fi
  done
  return 1
}

# token_status <client id> <secret>: the token endpoint's status for a made-up code.
token_status() {
  curl -sS -o /dev/null -w '%{http_code}' --max-time 30 -u "$1:$2" \
    --data-urlencode grant_type=authorization_code --data-urlencode "code=acc-$(rand_hex 16)" \
    --data-urlencode redirect_uri=https://example.com/cb "$ISSUER_BASE/$slug_c/oauth2/token"
}

echo "== identity-bootstrap: SERVICE=$SERVICE ISSUER_BASE=$ISSUER_BASE"

# --- a run without --claim-link-out provisions the tenant and mints no link
slug_a="$(new_slug)"
bootstrap plain notty "$slug_a"
case_name="a run without --claim-link-out provisions the tenant and mints no link"
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(out_line)"
elif [[ -z "$(tenant_id_of "$slug_a")" || -z "$(admin_id_of "$slug_a")" ]]; then
  fail "$case_name" "no tenant or admin user for $slug_a"
elif [[ -n "$(credential_of "$slug_a")" ]]; then
  fail "$case_name" "the admin has a credential without a password variable"
elif grep -q '/claim#' "$OUT" "$LOGS"; then
  fail "$case_name" "a claim link was printed"
elif [[ "$(links_of "$slug_a")" != "0" ]]; then
  fail "$case_name" "a claim link was minted without --claim-link-out"
elif ! grep -q -- '--claim-link-out' "$OUT" || ! grep -q 'KELTA_BOOTSTRAP_ADMIN_PASSWORD' "$OUT"; then
  fail "$case_name" "the output does not say how to get first access"
else
  pass "$case_name"
fi

# --- --claim-link-out writes one link to a new 0600 file and nowhere else (on a terminal, so
# a command that prints to a terminal would be caught: container runtimes log a TTY too)
COPY_OUT="$LINK_PATH" bootstrap link tty "$slug_a" --claim-link-out "$LINK_PATH"
case_name="--claim-link-out writes one link to a new 0600 file and nowhere else"
token=""
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(out_line)"
elif [[ -z "$FILE" ]]; then
  fail "$case_name" "no file at $LINK_PATH in the container"
else
  links=()
  while IFS= read -r line; do links+=("$line"); done < <(links_in "$FILE" "$slug_a")
  mode="$(file_mode "$FILE")"
  if ((${#links[@]} != 1)); then
    fail "$case_name" "want one link under .../$slug_a/claim# in the file, got ${#links[@]}"
  elif [[ "$mode" != 600 ]]; then
    fail "$case_name" "file mode $mode, want 600"
  elif [[ "${links[0]%%#*}" != "$ISSUER_BASE/$slug_a/claim" ]]; then
    fail "$case_name" "link not under the tenant issuer: ${links[0]%%#*}"
  else
    token="${links[0]#*#}"
    if ((${#token} < 43)); then
      fail "$case_name" "token shorter than 32 bytes"
    elif grep -qF -- "$token" "$OUT" || grep -qF -- "$token" "$LOGS" || grep -q '/claim#' "$OUT" "$LOGS"; then
      fail "$case_name" "the link reached the terminal or the container's log"
    elif [[ "$(open_links_of "$slug_a")" != "1" ]]; then
      fail "$case_name" "want one open link, got $(open_links_of "$slug_a")"
    else
      pass "$case_name"
    fi
  fi
fi

# --- an existing --claim-link-out file is refused (/etc/hostname exists in every container)
before="$(links_of "$slug_a")"
bootstrap exists notty "$slug_a" --claim-link-out /etc/hostname
case_name="an existing --claim-link-out file is refused"
if ((RC != 1)); then
  fail "$case_name" "want exit 1, got $RC: $(out_line)"
elif [[ "$(links_of "$slug_a")" != "$before" ]]; then
  fail "$case_name" "a link was minted"
else
  pass "$case_name"
fi

# --- the bootstrap link expires within the bootstrap TTL
case_name="the bootstrap link expires within the bootstrap TTL"
ttl="$(admin_sql "SELECT extract(epoch FROM l.expires_at - l.created_at)::int FROM identity.claim_link l
                  JOIN public.tenant t ON t.id = l.tenant_id
                  WHERE t.slug = $(sql_lit "$slug_a") AND l.redeemed_at IS NULL AND l.revoked_at IS NULL")"
want=$((BOOTSTRAP_LINK_TTL_MINUTES * 60))
if [[ -z "$ttl" ]]; then
  skip "$case_name" "no open link from the previous cases"
elif ((ttl < want - 5 || ttl > want + 5 || ttl > 1440 * 60)); then
  fail "$case_name" "the link lives ${ttl} s, want ${want} s (identity.bootstrap.claim-link-ttl-minutes)"
else
  pass "$case_name" "${ttl} s"
fi

# --- no claim token or password is stored or logged in clear
case_name="no claim token or password is stored or logged in clear"
if [[ -z "$token" ]]; then
  skip "$case_name" "no token from the previous cases"
else
  stored="$(admin_sql "SELECT encode(l.token_hash, 'hex') FROM identity.claim_link l JOIN public.tenant t ON t.id = l.tenant_id
                       WHERE t.slug = $(sql_lit "$slug_a") AND l.redeemed_at IS NULL AND l.revoked_at IS NULL")"
  in_row="$(admin_sql "SELECT count(*) FROM identity.claim_link l WHERE position($(sql_lit "$token") IN row_to_json(l)::text) > 0")"
  if [[ "$stored" != "$(b64url_sha256_hex "$token")" ]]; then
    fail "$case_name" "the open link's token_hash is not the SHA-256 of the file's token bytes"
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
password_c="Kq7$(rand_digits 16)Zx"
remember_secret "$password_c"
bootstrap password notty "$slug_c" -- "KELTA_BOOTSTRAP_ADMIN_PASSWORD=$password_c"
case_name="the password variable sets a credential and is never printed"
hash_c="$(credential_of "$slug_c")"
force_c="$(admin_sql "SELECT c.force_change FROM identity.password_credential c JOIN public.tenant t ON t.id = c.tenant_id
                      WHERE t.slug = $(sql_lit "$slug_c")")"
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(out_line)"
elif grep -qF -- "$password_c" "$OUT" || grep -qF -- "$password_c" "$LOGS" || logs_contain "$password_c"; then
  fail "$case_name" "the password appears in the output or the logs"
elif [[ "$hash_c" != "$ARGON2_PREFIX"* ]]; then
  fail "$case_name" "want an {argon2} argon2id hash, got '${hash_c:0:16}…'"
elif [[ "$hash_c" == *"$password_c"* ]]; then
  fail "$case_name" "the hash column holds the password"
elif [[ "$force_c" != "t" ]]; then
  fail "$case_name" "force_change is '$force_c', want true (review 2026-11-01, finding 17)"
elif ! grep -qF "$slug_c@example.com" "$OUT"; then
  fail "$case_name" "the output does not name the account"
else
  pass "$case_name"
fi

# --- a rerun changes nothing
rerun_password="Other$(rand_digits 16)"
remember_secret "$rerun_password"
bootstrap rerun notty "$slug_c" -- "KELTA_BOOTSTRAP_ADMIN_PASSWORD=$rerun_password"
case_name="a rerun changes nothing"
if ((RC != 0)); then
  fail "$case_name" "exit $RC: $(out_line)"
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
    # An imported credential: the user's own password, so not flagged. The account's bootstrap
    # password is (spec p1/09b → Bootstrap), and a flagged one answers 403 credentials_expired.
    admin_sql "UPDATE identity.password_credential c SET password_hash = $(sql_lit "$bcrypt"), force_change = false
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
    elif [[ "$after" != "$ARGON2_PREFIX"* ]]; then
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
    fail "$case_name" "exit $RC: $(out_line)"
  elif [[ "$granted" != "1" ]]; then
    fail "$case_name" "want one active grant for the bootstrap admin, got $granted"
  elif [[ "$(credential_of "$slug_c")" == "" ]]; then
    fail "$case_name" "the credential was lost"
  else
    pass "$case_name"
  fi
  restore_grants
fi

# --- --reset-admin-credential replaces the credential with a link
case_name="--reset-admin-credential replaces the credential with a link"
bootstrap reset-usage notty "$slug_c" --reset-admin-credential
usage_rc="$RC"
kept="$(credential_of "$slug_c")"
COPY_OUT="$LINK_PATH" bootstrap reset notty "$slug_c" --reset-admin-credential --claim-link-out "$LINK_PATH"
if ((usage_rc != 2)); then
  fail "$case_name" "without --claim-link-out: want exit 2, got $usage_rc"
elif [[ -z "$kept" ]]; then
  fail "$case_name" "the usage error removed the credential"
elif ((RC != 0)); then
  fail "$case_name" "exit $RC: $(out_line)"
elif [[ -n "$(credential_of "$slug_c")" ]]; then
  fail "$case_name" "the admin still has a credential"
elif [[ -z "$FILE" || "$(links_in "$FILE" "$slug_c" | wc -l)" != 1 ]]; then
  fail "$case_name" "want one link in the --claim-link-out file"
elif [[ "$(open_links_of "$slug_c")" != "1" ]]; then
  fail "$case_name" "want one open link, got $(open_links_of "$slug_c")"
elif grep -q '/claim#' "$OUT" "$LOGS"; then
  fail "$case_name" "the link reached the output or the container's log"
else
  pass "$case_name"
fi

# --- the client-secret cases
secret_hash_hex() {
  admin_sql "SELECT encode(secret_hash, 'hex') FROM identity.client_secret WHERE client_id = $(sql_lit "$CONFIDENTIAL_CLIENT_ID")"
}

case_name="identity-client-secret without --out exits 2"
if [[ -z "${CONFIDENTIAL_CLIENT_ID:-}" ]]; then
  skip "$case_name" "needs CONFIDENTIAL_CLIENT_ID: a confidential client of identity.clients"
else
  before="$(secret_hash_hex)"
  run_kn secret-usage tty identity-client-secret "$CONFIDENTIAL_CLIENT_ID"
  if ((RC != 2)); then
    fail "$case_name" "want exit 2 even on a terminal, got $RC"
  elif [[ "$(secret_hash_hex)" != "$before" ]]; then
    fail "$case_name" "a secret was stored"
  elif grep -qE '[A-Za-z0-9_-]{43}' "$OUT" "$LOGS"; then
    fail "$case_name" "something secret-shaped was printed"
  else
    pass "$case_name"
  fi
fi

case_name="a client secret is written only to its --out file and stored only as an HMAC"
secret=""
if [[ -z "${CONFIDENTIAL_CLIENT_ID:-}" ]]; then
  skip "$case_name" "needs CONFIDENTIAL_CLIENT_ID: a confidential client of identity.clients"
else
  COPY_OUT="$SECRET_PATH" run_kn secret tty identity-client-secret "$CONFIDENTIAL_CLIENT_ID" --out "$SECRET_PATH"
  [[ -n "$FILE" ]] && secret="$(grep -oE '[A-Za-z0-9_-]{43,}' "$FILE" | head -n 1 || true)"
  remember_secret "$secret"
  stored="$(secret_hash_hex)"
  if ((RC != 0)); then
    fail "$case_name" "exit $RC: $(out_line)"
  elif [[ -z "$secret" ]]; then
    fail "$case_name" "no secret in the --out file"
  elif [[ "$(file_mode "$FILE")" != 600 ]]; then
    fail "$case_name" "file mode $(file_mode "$FILE"), want 600"
  elif grep -qF -- "$secret" "$OUT" || grep -qF -- "$secret" "$LOGS" || logs_contain "$secret"; then
    fail "$case_name" "the secret reached the terminal or a log"
  elif ((${#stored} != 64)); then
    fail "$case_name" "want a 32-byte secret_hash, got ${#stored} hex digits"
  elif [[ "$stored" == "$(b64url_sha256_hex "$secret")" || "$stored" == "$(printf '%s' "$secret" | sha256sum | cut -d' ' -f1)" ]]; then
    fail "$case_name" "secret_hash is a plain SHA-256: want HMAC-SHA-256 under KN_IDENTITY_HASH_KEY"
  elif [[ "$(token_status "$CONFIDENTIAL_CLIENT_ID" "$secret")" != 400 ]]; then
    fail "$case_name" "the new secret does not authenticate (want invalid_grant 400 for a made-up code)"
  else
    pass "$case_name"
  fi
fi

case_name="a second run replaces the secret"
if [[ -z "$secret" ]]; then
  skip "$case_name" "no secret from the previous case"
else
  old_hash="$(secret_hash_hex)"
  COPY_OUT="$SECRET_PATH" run_kn secret-again notty identity-client-secret "$CONFIDENTIAL_CLIENT_ID" --out "$SECRET_PATH"
  new_secret=""
  [[ -n "$FILE" ]] && new_secret="$(grep -oE '[A-Za-z0-9_-]{43,}' "$FILE" | head -n 1 || true)"
  remember_secret "$new_secret"
  if ((RC != 0)) || [[ -z "$new_secret" ]]; then
    fail "$case_name" "exit $RC, no new secret in the --out file"
  elif [[ "$(secret_hash_hex)" == "$old_hash" ]]; then
    fail "$case_name" "secret_hash did not change"
  elif [[ "$(token_status "$CONFIDENTIAL_CLIENT_ID" "$secret")" != 401 ]]; then
    fail "$case_name" "the old secret still authenticates (want 401 invalid_client)"
  elif [[ "$(token_status "$CONFIDENTIAL_CLIENT_ID" "$new_secret")" != 400 ]]; then
    fail "$case_name" "the new secret does not authenticate"
  else
    pass "$case_name"
  fi
fi

finish
