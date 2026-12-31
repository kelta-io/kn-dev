#!/usr/bin/env bash
# One gate suite's environment (kn-dev spec p1/12, "Fixtures (per run)"): maps the run's fixtures
# (./fixtures.sh's KN_GATE_SECRETS file) to the variables the suite's README names, signs the
# suite's accounts in for fresh access tokens, and runs the command with them.
#
#   acceptance/gate/env.sh <suite id> [<probe script>] -- <command> [<argument>…]
#   acceptance/gate/env.sh --known <suite id> [<probe script>]
#
# <suite id> is an id of the gate list (p1.yaml); a `probes` suite also takes the script, since
# each script reads its own variables. gate.sh runs every step of the suite through it, the
# `--list` step included, so the list sees what the run sees. The list's own `env` (KN_PHASE,
# CASES) is gate.sh's to export; this script sets only fixture values, and unsets
# KN_SLICES (spec R8). `--known` exits 0 when the suite (and script) has a mapping, 2 when not,
# and reads no file.
#
# Tokens: every access token is minted when the suite starts, with the runner's token client
# (2 h access tokens, ./fixtures.sh step 4), so none expires during the suite; each one is also
# appended to KN_GATE_SECRETS.minted (0600) for ./scan-secrets.sh. A suite that reads
# an expired token (kn-edge) first waits until that token is two minutes past its
# expiry. Nothing is printed on stdout; a wait prints one line on stderr.
#
# Direct login: the gate stacks have it on. The `kn-identity-direct-login-off` pass turns the
# platform setting identity.direct-login.enabled off before its command and back on after it,
# waiting each time until direct login answers that way; its exit code stays the command's.
#
# Environment:
#   KN_GATE_SECRETS        required. The fixtures file: mode 0600, owned by this user.
#   KN_GATE_PLATFORM_DIR   the acceptance/platform scripts (default ../platform next to this file).
#   KN_GATE_POLL_SECONDS   the pause between direct-login probes (0.5).
#   GITHUB_STAND_IN_URL    kn-automation: the GitHub stand-in's admin API as this host reaches it
#                          (default http://localhost:${KN_DEV_GITHUB_PORT:-8027}, a local Phase 3
#                          test stack's published port; the gate runner is given
#                          http://github-stand-in:8080, the stack's network). From phase 6 it is
#                          also API_STAND_IN_URL, the echo API's admin (spec p6/10 C20).
#   RELAY_MAILPIT_URL      kn-platform-modules: the tenant relay stand-in's Mailpit API as this host
#                          reaches it (default http://localhost:${KN_DEV_MAILPIT_RELAY_PORT:-8026}, a
#                          local Phase 5 test stack's published port; the gate runner is given
#                          http://mailpit-relay:8025).
#   KEYCLOAK_URL           kn-auth: the test IdP as this host reaches it (default
#                          https://localhost:${KN_DEV_KEYCLOAK_PORT:-8443}, a local Phase 5 test
#                          stack's published port; the gate runner is given https://keycloak:8443).
#   KN_GATE_TEST_CA_BUNDLE kn-auth, kn-platform-modules: the test-only CA bundle's content (gate.sh
#                          passes it from phase 4), written next to the fixtures file for
#                          NODE_EXTRA_CA_CERTS; default compose/test-ca-bundle.test-only.pem.
#   KN_GATE_RELAY_AUTH     kn-platform-modules: the relay stand-in's test-only login, by content
#                          (gate.sh from phase 5); default compose/mailpit-relay/auth.test-only.txt.
#   KN_GATE_CLI_PINNED_FILES  kn-platform-modules: `distribution.py get images.kn-cli.files` (gate.sh
#                          from phase 5); KN_CLI_PINNED_FILES keeps any value already set.
#   KN_GATE_PEBBLE_CA      kn-org-tree: Pebble's published test root, by content (gate.sh from phase
#                          9); default compose/pebble/pebble-minica-root.test-only.pem. With it the
#                          suite's CUSTOM_HOST_CA_FILE is fetched from Pebble's management API.
#   PEBBLE_MANAGEMENT_URL  kn-org-tree: Pebble's management API (default https://pebble:15000, the
#                          stack's network); DNS_STAND_IN_URL and EDGE_TLS_URL keep a value already
#                          set (defaults http://dns-stand-in:8055 and the edge's TLS listener,
#                          https://kn:8443 all-in-one, https://kn-edge:8443 split).
#
# Exit codes: the command's; 2 for a usage error or an unknown suite; 1 when the fixtures file
# is missing or unsafe, or an account cannot sign in. Needs bash 3.2+, curl, jq, openssl and, for
# the fault and replica variables, docker compose v2.
set -euo pipefail
# A failure inside `$(…)` stops the script. macOS's bash 3.2 has no inherit_errexit; its posix mode
# does the same, but allows no `<(…)` and keeps `VAR=x function`'s VAR after the call.
shopt -s inherit_errexit 2>/dev/null || set -o posix

# file_mode <file>: its permission bits in octal (GNU stat, else BSD's).
file_mode() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLATFORM_DIR="${KN_GATE_PLATFORM_DIR:-$HERE/../platform}"

usage() {
  printf 'usage: env.sh <suite id> [<probe script>] -- <command> [<argument>...]\n       env.sh --known <suite id> [<probe script>]\n' >&2
  exit 2
}
die() { printf 'env: %s\n' "$1" >&2; exit 1; }

known=0
if [[ "${1:-}" == --known ]]; then
  known=1
  shift
fi
suite="${1:-}"
[[ -n "$suite" && "$suite" != -- ]] || usage
shift
script=""
if [[ $# -gt 0 && "$1" != -- ]]; then
  script="$1"
  shift
fi
if ((known == 0)); then
  [[ "${1:-}" == -- ]] || usage
  shift
  [[ $# -gt 0 ]] || usage
fi

# The suites and probe scripts this file maps; keep in step with p1.yaml (test/env.test.mjs).
case "$suite" in
  kn-api | kn-edge | kn-identity | kn-identity-direct-login-off | kn-platform | kn-ui | kn-authz | kn-authz-runtime | kn-metadata-contract | kn-config | kn-ui-runtime | kn-automation | kn-modules | kn-auth | kn-platform-modules | kn-tenant-modules | kn-org-tree)
    [[ -z "$script" ]] || usage ;;
  kn-sdk-node) [[ "$script" == sdk-node.sh ]] || usage ;;
  kn-probes)
    case "$script" in
      package-rows.sh | provisioning.sh | reconcile.sh | user-tables.sh | identity-bootstrap.sh | identity-startup.sh | identity-sessions.sh) ;;
      *) printf 'env: no mapping for probe script "%s" of %s\n' "$script" "$suite" >&2; exit 2 ;;
    esac ;;
  settings-propagation) [[ -z "$script" || "$script" == settings-propagation.sh ]] || usage ;;
  edge-lifecycle) [[ -z "$script" || "$script" == edge-lifecycle.sh ]] || usage ;;
  kn-conformance | kn-conformance-alerting | kn-conformance-support | kn-conformance-campaigns | kn-conformance-billing-external-return) [[ -z "$script" || "$script" == conformance.sh ]] || usage ;;
  kn-conformance-files) [[ -z "$script" || "$script" == conformance-files.sh ]] || usage ;;
  kn-conformance-notify) [[ -z "$script" || "$script" == conformance-notify.sh ]] || usage ;;
  kn-conformance-p5) [[ -z "$script" || "$script" == conformance-p5.sh ]] || usage ;;
  kn-cli-smoke) [[ -z "$script" || "$script" == cli-smoke.sh ]] || usage ;;
  kn-mcp-smoke) [[ -z "$script" || "$script" == mcp-smoke.sh ]] || usage ;;
  kn-oidf) [[ -z "$script" || "$script" == oidf.sh ]] || usage ;;
  *) printf 'env: no mapping for suite "%s"\n' "$suite" >&2; exit 2 ;;
esac
((known == 0)) || exit 0

# --- the fixtures ------------------------------------------------------------------------------

file="${KN_GATE_SECRETS:-}"
[[ -n "$file" && -f "$file" ]] || die "KN_GATE_SECRETS does not name the fixtures file (run fixtures.sh first)"
[[ "$(file_mode "$file")" == 600 && -O "$file" ]] || die "$file must be mode 0600 and owned by $(id -un)"
# shellcheck source=/dev/null
source "$file"

unset KN_SLICES
# The candidate kn binary, copied into the runner from the pinned kn image (gate.sh, Phase 2).
KN_BIN=/usr/local/bin/kn
ORIGIN="$GATE_ORIGIN"
A_BASE="$ORIGIN/$GATE_TENANT_A"
B_BASE="$ORIGIN/$GATE_TENANT_B"
PLATFORM_BASE="$ORIGIN/$GATE_PLATFORM_SLUG"
read -r -a compose <<<"$GATE_COMPOSE"
if [[ "$GATE_TOPOLOGY" == split ]]; then
  WRITER=kn-core IDENTITY_SERVICE=kn-identity MIGRATE_SERVICE=kn-core-migrate
  LOG_SERVICES="kn-core kn-identity kn-edge" INFO_URL=http://kn-identity:8080/actuator/info
else
  WRITER=kn IDENTITY_SERVICE=kn MIGRATE_SERVICE=kn-migrate
  LOG_SERVICES=kn INFO_URL="$ORIGIN/actuator/info"
fi

# mint <var> <issuer> <username> <password var> [<ID token var>]: a fresh access token.
mint() {
  local out err
  err="$(mktemp -p "$(dirname "$file")" .env.XXXXXX)"
  out="$(ISSUER="$2" USERNAME="$3" PASSWORD="${!4}" CLIENT_ID="$GATE_TOKEN_CLIENT" \
    node "$HERE/register-secret.mjs" supervise "$PLATFORM_DIR/identity-token.sh" 2>"$err")" || { local why; why="$(tail -n 1 "$err")"; rm -f "$err"; die "$3 could not sign in at $2: $why"; }
  rm -f "$err"
  printf -v "$1" '%s' "$(sed -n 's/^ACCESS_TOKEN=//p' <<<"$out")"
  [[ -n "${!1}" ]] || die "$3 got no access token at $2"
  if [[ -n "${5:-}" ]]; then printf -v "$5" '%s' "$(sed -n 's/^ID_TOKEN=//p' <<<"$out")"; fi
  # ./scan-secrets.sh searches the run's output for these too (R24).
  (umask 077 && sed -nE 's/^(ACCESS|ID)_TOKEN=//p' <<<"$out" >>"$file.minted")
  export "${1?}"
}
# pat <var> <tenant base> <name> [path] [bearer var]: a one-day personal access token, minted with
# the token in <bearer var> (default API_TOKEN) (POST <path>, default /api/me/tokens: its own),
# registered for ./scan-secrets.sh like the minted tokens.
pat() {
  local out path="${4:-/api/me/tokens}" bearer="${5:-API_TOKEN}"
  out="$(mktemp -p "$(dirname "$file")" .env.XXXXXX)"
  (umask 077 && printf 'Authorization: Bearer %s\n' "${!bearer}" >"$out.h")
  jq -cn --arg n "$3-$(date +%s)" --arg e "$(jq -nr 'now + 86400 | todate')" \
      '{data: {type: "personal-access-tokens", attributes: {name: $n, expiresAt: $e}}}' \
    | curl -sS --max-time 30 -o "$out" -w '%{http_code}' -X POST "$2$path" \
        -H @"$out.h" \
        -H 'Content-Type: application/vnd.api+json' -H 'Accept: application/vnd.api+json' --data-binary @- \
    | grep -qx 201 || { rm -f "$out" "$out.h"; die "minting a PAT at $2 failed"; }
  rm -f "$out.h"
  printf -v "$1" '%s' "$(jq -r '.data.attributes.token // empty' "$out")"
  rm -f "$out"
  [[ -n "${!1}" ]] || die "the PAT answer at $2 holds no token"
  (umask 077 && printf '%s\n' "${!1}" >>"$file.minted")
  export "${1?}"
}
# portal: PORTAL_TOKEN, a PAT tenant A's admin mints for the fixtures' PORTAL user (after admin_a).
portal() {
  [[ -n "${GATE_PORTAL_USER_ID:-}" ]] || die "$suite needs the PORTAL user (fixtures.sh with KN_PHASE=2)"
  pat PORTAL_TOKEN "$A_BASE" kn-gate-portal "/api/admin/users/$GATE_PORTAL_USER_ID/tokens"
}
# sample <name>: KN_SAMPLE_BUNDLE, kn-dev's samples/<name>/ packed with the candidate kn as
# samples/bundles.json describes it (spec p2/36 R21, R26), into a new directory.
sample() {
  local samples="$HERE/../../samples" out version title description
  [[ -d "$samples/$1" ]] || die "no sample $1 under samples/"
  out="$(mktemp -d "${TMPDIR:-/tmp}/kn-sample.XXXXXX")/$1.kn-bundle.tgz"
  jq -r --arg n "$1" '.[$n] | select(. != null) | .version, .title, .description' "$samples/bundles.json" >"$out.args"
  (($(wc -l <"$out.args") == 3)) || die "samples/bundles.json does not describe $1"
  { read -r version; read -r title; read -r description; } <"$out.args"
  rm -f "$out.args"
  "$KN_BIN" config bundle pack --dir "$samples/$1" --name "$1" --version "$version" --title "$title" \
    --description "$description" --out "$out" >/dev/null || die "packing the sample $1 failed"
  export KN_SAMPLE_BUNDLE="$out"
}
admin_a() { mint API_TOKEN "$GATE_A_ISSUER" "$GATE_A_USERNAME" GATE_A_PASSWORD "$@"; }
member() { mint MEMBER_TOKEN "$GATE_A_ISSUER" "$GATE_MEMBER_USERNAME" GATE_MEMBER_PASSWORD; }
minimum() { mint NO_API_ACCESS_TOKEN "$GATE_A_ISSUER" "$GATE_MINIMUM_USERNAME" GATE_MINIMUM_PASSWORD; }
platform() {
  export PLATFORM_BASE_URL="$PLATFORM_BASE"
  mint PLATFORM_TOKEN "$GATE_PLATFORM_ISSUER" "$GATE_PLATFORM_USERNAME" GATE_PLATFORM_PASSWORD
}
tenant_b() {
  export TENANT_B_BASE_URL="$B_BASE"
  mint TENANT_B_TOKEN "$GATE_B_ISSUER" "$GATE_B_USERNAME" GATE_B_PASSWORD
}

# test_cas: NODE_EXTRA_CA_CERTS, the test-only CA bundle (Keycloak's, the relay stand-in's, the
# SNS fixture's and the module fixture's CAs) in a file next to the fixtures file, from its content
# (gate.sh) or the checkout's copy. No suite gets AUTH_INSECURE_TLS.
test_cas() {
  local bundle="${KN_GATE_TEST_CA_BUNDLE:-}" out
  if [[ -z "$bundle" ]]; then
    bundle="$(cat "$HERE/../../compose/test-ca-bundle.test-only.pem" 2>/dev/null)" || die "no test CA bundle: set KN_GATE_TEST_CA_BUNDLE"
  fi
  out="$(dirname "$file")/test-ca-bundle.pem"
  (umask 077 && printf '%s\n' "$bundle" >"$out")
  unset AUTH_INSECURE_TLS
  export NODE_EXTRA_CA_CERTS="$out"
}

# platform_grant <grant|revoke>: tenant A's grant holder (fixtures.sh with KN_PHASE=5) holds a
# platform-admin grant only while kn-auth runs (its p5/06 case reads GRANT_HOLDER_EMAIL). A
# standing grant would skip kn-api's LAST_PLATFORM_ADMIN cases, which need every grant in the
# platform tenant. The platform admin's token reaches curl in a header file next to the fixtures file.
platform_grant() {
  local work status id
  work="$(mktemp -d -p "$(dirname "$file")" .env.XXXXXX)"
  (umask 077 && printf 'Authorization: Bearer %s\n' "$PLATFORM_TOKEN" >"$work/h")
  if [[ "$1" == grant ]]; then
    status="$(jq -cn --arg t "$GATE_A_TENANT_ID" --arg u "$GATE_GRANT_HOLDER_USER_ID" \
        '{data: {type: "platform-admins", attributes: {granteeTenantId: $t, granteeUserId: $u}}}' \
      | curl -sS -o "$work/body" -w '%{http_code}' --max-time 30 -X POST -H @"$work/h" \
        -H 'Accept: application/vnd.api+json' -H 'Content-Type: application/vnd.api+json' --data-binary @- \
        "$PLATFORM_BASE/api/admin/platform-admins")" || status=000
    id="$(jq -r '.data.id // empty' "$work/body" 2>/dev/null)" || id=""
    rm -rf "$work"
    [[ "$status" == 201 && -n "$id" ]] || die "granting the grant holder platform admin answered $status"
    GRANT_ID="$id"
  else
    status="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 30 -X DELETE -H @"$work/h" \
      -H 'Accept: application/vnd.api+json' "$PLATFORM_BASE/api/admin/platform-admins/$GRANT_ID")" || status=000
    rm -rf "$work"
    [[ "$status" == 204 ]] || die "revoking the grant holder's platform-admin grant answered $status"
  fi
}

# direct_login <true|false>: writes the platform value of identity.direct-login.enabled as the
# platform admin, then waits until tenant A's direct-login endpoint answers that way (404 when off,
# anything else when on) ten times in a row, so every replica has the value. The token reaches curl
# in a header file next to the fixtures file.
direct_login() {
  local want="$1" work status streak=0 tries=0
  work="$(mktemp -d -p "$(dirname "$file")" .env.XXXXXX)"
  (umask 077 && printf 'Authorization: Bearer %s\n' "$PLATFORM_TOKEN" >"$work/h")
  # The platform value is a `setting-values` resource (kn-dev spec p2/40 → Settings): PATCH the
  # stored one (fixtures.sh stored it), or POST one.
  local values="$PLATFORM_BASE/api/admin/setting-values" id
  id="$(curl -sS --max-time 30 -H @"$work/h" -H 'Accept: application/vnd.api+json' \
    "$values?filter%5Bkey%5D=identity.direct-login.enabled&filter%5Bscope%5D=platform" \
    | jq -r '[.data[]? | select(.attributes.key == "identity.direct-login.enabled" and .attributes.scope == "platform")][0].id // empty' \
      2>/dev/null)" || id=""
  if [[ -n "$id" ]]; then
    status="$(jq -cn --arg id "$id" --argjson v "$want" '{data: {type: "setting-values", id: $id, attributes: {value: $v}}}' \
      | curl -sS -o "$work/body" -w '%{http_code}' --max-time 30 -X PATCH -H @"$work/h" \
        -H 'Accept: application/vnd.api+json' -H 'Content-Type: application/vnd.api+json' --data-binary @- \
        "$values/$id")" || status=000
  else
    status="$(jq -cn --argjson v "$want" \
        '{data: {type: "setting-values", attributes: {key: "identity.direct-login.enabled", scope: "platform", value: $v}}}' \
      | curl -sS -o "$work/body" -w '%{http_code}' --max-time 30 -X POST -H @"$work/h" \
        -H 'Accept: application/vnd.api+json' -H 'Content-Type: application/vnd.api+json' --data-binary @- \
        "$values")" || status=000
  fi
  rm -rf "$work"
  [[ "$status" == 200 || "$status" == 201 ]] || die "writing identity.direct-login.enabled=$want answered $status"
  while ((streak < 10)); do
    ((tries < 240)) || die "direct login did not turn $want within 2 minutes"
    status="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 10 -X POST -H 'Content-Type: application/json' \
      --data '{}' "$GATE_A_ISSUER/auth/direct-login")" || status=000
    if [[ ("$want" == false && "$status" == 404) || ("$want" == true && "$status" != 404 && "$status" != 000) ]]; then
      streak=$((streak + 1))
    else
      streak=0
    fi
    tries=$((tries + 1))
    sleep "${KN_GATE_POLL_SECONDS:-0.5}"
  done
}

# The expired tokens are usable once they are two minutes past expiry (fixtures.sh step 5).
wait_expired() {
  local left=$((GATE_EXPIRED_USABLE_AT - $(date +%s)))
  if ((left > 0)); then
    printf 'env: waiting %ss until the expired tokens are two minutes past expiry\n' "$left" >&2
    sleep "$left"
  fi
}

# containers <service>: the service's container names, replica 1 first.
containers() { "${compose[@]}" ps --all --format '{{.Name}}' "$1" | sort -V; }
first_container() {
  local name
  name="$(containers "$1" | head -n 1)"
  [[ -n "$name" ]] || die "no $1 container in the stack"
  printf '%s' "$name"
}

# runner_address: this container's IPv4 address on the stack network, the source address the
# edge sees for every connection loopback.mjs forwards. Docker maps the container's hostname to
# it in /etc/hosts. Exactly one IPv4 address, or the run stops.
runner_address() {
  local found
  if command -v getent >/dev/null; then
    found="$(getent ahostsv4 "$HOSTNAME" | awk '$2 == "STREAM" { print $1 }' | sort -u)"
  else
    # macOS has no getent.
    found="$(node -e 'require("node:dns").lookup(process.argv[1], { family: 4, all: true }, (error, found) => {
      if (error) { console.error(error.message); process.exit(1); }
      console.log([...new Set(found.map((entry) => entry.address))].join("\n"));
    })' "$HOSTNAME")"
  fi
  [[ "$found" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "the runner's stack address is not one IPv4 address: ${found//$'\n'/ }"
  printf '%s' "$found"
}

# The database and compose values of the acceptance/platform scripts (lib.sh).
probe_common() {
  export PGHOST="$GATE_PG_HOST" PGPORT="$GATE_PG_PORT" PGDATABASE="$GATE_PG_DATABASE"
  export ADMIN_USER="$GATE_PG_USER" ADMIN_PASSWORD="$GATE_PG_PASSWORD"
  export COMPOSE="$GATE_COMPOSE" ISSUER_BASE="$GATE_ISSUER_BASE" ALLOW_MUTATION=1
}

# --- the suites (their READMEs' Environment tables) ----------------------------------------------

case "$suite" in
  kn-api)
    export API_BASE_URL="$A_BASE" EDGE_URL="$ORIGIN" OIDC_ISSUER_BASE="$GATE_ISSUER_BASE" ALLOW_MUTATION=1
    admin_a; member; minimum; platform; tenant_b ;;
  kn-metadata-contract)
    export API_BASE_URL="$A_BASE" ALLOW_MUTATION=1 KN_CONFIG_EXPORT_BIN="$KN_BIN"
    admin_a; member; platform ;;
  kn-config)
    [[ -n "${GATE_TENANT_C:-}" ]] || die "kn-config needs tenant C (fixtures.sh with KN_PHASE=2)"
    export API_BASE_URL="$A_BASE" EMPTY_BASE_URL="$ORIGIN/$GATE_TENANT_C" KN_CONFIG_BIN="$KN_BIN"
    export UI_USERNAME="$GATE_A_USERNAME" UI_PASSWORD="$GATE_A_PASSWORD" ALLOW_MUTATION=1
    admin_a; member; platform
    mint EMPTY_TOKEN "$GATE_C_ISSUER" "$GATE_C_USERNAME" GATE_C_PASSWORD
    # Spec p6/03 C6: a second tenant A admin, who holds MANAGE_SANDBOXES but owns no sandbox.
    mint SECOND_ADMIN_TOKEN "$GATE_A_ISSUER" "$GATE_SECOND_USERNAME" GATE_SECOND_PASSWORD
    pat PAT_TOKEN "$A_BASE" kn-gate-config
    sample tasks ;;
  kn-ui-runtime)
    export UI_BASE_URL="$ORIGIN" UI_TENANT_SLUG="$GATE_TENANT_A" UI_SECURE_ORIGINS=1
    export UI_USERNAME="$GATE_A_USERNAME" UI_PASSWORD="$GATE_A_PASSWORD"
    export UI_MEMBER_USERNAME="$GATE_MEMBER_USERNAME" UI_MEMBER_PASSWORD="$GATE_MEMBER_PASSWORD"
    export TENANT_B_API_BASE_URL="$B_BASE" MEMBER_PROFILE="$GATE_MEMBER_PROFILE_ID" OTHER_PROFILE="$GATE_MINIMUM_PROFILE_ID"
    export API_BASE_URL="$A_BASE" ALLOW_MUTATION=1
    probe_common
    export PGUSER="$GATE_PG_USER" PGPASSWORD="$GATE_PG_PASSWORD"
    admin_a; member; tenant_b; portal
    if [[ -n "${GATE_LIMITED_USERNAME:-}" ]]; then
      mint LIMITED_AUTHOR_TOKEN "$GATE_A_ISSUER" "$GATE_LIMITED_USERNAME" GATE_LIMITED_PASSWORD
    fi ;;
  kn-automation)
    # acceptance/automation (Phase 3): tenant A's admin, member, tenant B and the platform admin,
    # the flow designer's browser sign-in (tenant A's admin), and the git connector's tenant (spec
    # p3/15 §6 → Environment): its admin's session (the connection settings are guard settings)
    # and a PAT of that admin, the GitHub stand-in's admin API and its API base as kn-core
    # reaches it. MAILPIT_URL (the email step, spec p3/10) comes from gate.sh, as for every
    # Phase 2 suite.
    [[ -n "${GATE_TENANT_GIT:-}" ]] || die "kn-automation needs the git tenant (fixtures.sh with KN_PHASE=3)"
    export API_BASE_URL="$A_BASE"
    probe_common
    export UI_BASE_URL="$ORIGIN" UI_TENANT_SLUG="$GATE_TENANT_A" UI_SECURE_ORIGINS=1
    export UI_USERNAME="$GATE_A_USERNAME" UI_PASSWORD="$GATE_A_PASSWORD"
    # The member's browser: who reads an approval strip without a say in it (spec p8/36 R32).
    export UI_MEMBER_USERNAME="$GATE_MEMBER_USERNAME" UI_MEMBER_PASSWORD="$GATE_MEMBER_PASSWORD"
    # Who decides in that case: neither the submitter (the admin) nor the reader.
    export SECOND_ADMIN_USERNAME="$GATE_SECOND_USERNAME"
    admin_a; member; platform; tenant_b
    export GIT_TENANT_BASE_URL="$ORIGIN/$GATE_TENANT_GIT"
    mint GIT_TENANT_TOKEN "$GATE_GIT_ISSUER" "$GATE_GIT_USERNAME" GATE_GIT_PASSWORD
    pat GIT_TENANT_PAT "$GIT_TENANT_BASE_URL" kn-gate-git "" GIT_TENANT_TOKEN
    export GITHUB_STAND_IN_URL="${GITHUB_STAND_IN_URL:-http://localhost:${KN_DEV_GITHUB_PORT:-8027}}"
    export GITHUB_STAND_IN_API=https://github-stand-in
    if ((${KN_PHASE:-1} >= 6)); then
      # The API-call cases (spec p6/10 C20): the stand-in's echo API, whose record is read on the
      # same admin API, and its two names as kn-core reaches them.
      export API_STAND_IN_URL="$GITHUB_STAND_IN_URL" API_STAND_IN_HOST=api.stand-in.test
      export API_STAND_IN_PRIVATE_HOST=api-private.stand-in.test
    fi ;;
  kn-modules)
    # acceptance/modules (Phase 4, spec p4/15 C2): tenant A's admin (no platform-admin grant), its
    # member, tenant B and the platform admin; the browser sign-ins of slices p4/08, p4/09 and
    # p4/14; the module fixture's origin, which the runner container serves on the stack's
    # network as `module-fixture` (gate.sh), and the conformance stub's own address (spec p4/10
    # C35) and kn-billing's (spec p4/12 C25), the upstreams of the fixture's proxy; the PORTAL user
    # the billing portal case reads with. MODULE_ISSUER keeps its default, API_BASE_URL's origin
    # plus /api/modules. The retired module version of tenant A (spec p4/16 C6), which only
    # fixtures.sh can store.
    [[ -n "${GATE_RETIRED_MODULE_VERSION_ID:-}" ]] || die "kn-modules needs the retired module version (fixtures.sh with KN_PHASE=4)"
    export API_BASE_URL="$A_BASE" OIDC_ISSUER="$GATE_A_ISSUER" CORS_ORIGIN="$GATE_CORS_ORIGIN"
    export RETIRED_MODULE_VERSION_ID="$GATE_RETIRED_MODULE_VERSION_ID"
    probe_common
    admin_a; member; tenant_b; platform; portal
    export UI_BASE_URL="$ORIGIN" UI_TENANT_SLUG="$GATE_TENANT_A" UI_SECURE_ORIGINS=1
    export UI_USERNAME="$GATE_A_USERNAME" UI_PASSWORD="$GATE_A_PASSWORD"
    export UI_MEMBER_USERNAME="$GATE_MEMBER_USERNAME" UI_MEMBER_PASSWORD="$GATE_MEMBER_PASSWORD"
    export UI_PLATFORM_TENANT_SLUG="$GATE_PLATFORM_SLUG"
    export UI_PLATFORM_USERNAME="$GATE_PLATFORM_USERNAME" UI_PLATFORM_PASSWORD="$GATE_PLATFORM_PASSWORD"
    export MODULE_FIXTURE_ORIGIN=https://module-fixture:8443
    export CONFORMANCE_STUB_URL=http://kn-module-stub:8080 KN_BILLING_URL=http://kn-billing:8080 ;;
  kn-platform-modules)
    # acceptance/platform-modules (Phase 5). The tenant relay cases (spec p5/12 → The relay
    # stand-in): tenant A's admin (its PAT and browser sign-in) and member, the relay tenant that no other case writes and its
    # admin, the stand-in's Mailpit API and its one test-only login (compose/mailpit-relay/).
    # MAILPIT_URL, the platform relay's, comes from gate.sh. The suppression and SES feedback
    # cases (spec p5/13 Annex B) also take tenant B's admin; the SNS fixture runs in the worker
    # (SNS_FIXTURE_HOST defaults to `sns-fixture`). Slice p5/23 adds the other slices' variables
    # when it lists the suite.
    [[ -n "${GATE_TENANT_RELAY:-}" ]] || die "kn-platform-modules needs the relay tenant (fixtures.sh with KN_PHASE=5)"
    export API_BASE_URL="$A_BASE"
    probe_common
    admin_a; member; tenant_b
    pat API_PAT "$A_BASE" kn-gate-platform-modules
    export UI_BASE_URL="$ORIGIN" UI_TENANT_SLUG="$GATE_TENANT_A" UI_SECURE_ORIGINS=1
    export UI_USERNAME="$GATE_A_USERNAME" UI_PASSWORD="$GATE_A_PASSWORD"
    export UI_MEMBER_USERNAME="$GATE_MEMBER_USERNAME" UI_MEMBER_PASSWORD="$GATE_MEMBER_PASSWORD"
    export RELAY_TENANT_BASE_URL="$ORIGIN/$GATE_TENANT_RELAY"
    mint RELAY_TENANT_TOKEN "$GATE_RELAY_TENANT_ISSUER" "$GATE_RELAY_TENANT_USERNAME" GATE_RELAY_TENANT_PASSWORD
    relay_login="${KN_GATE_RELAY_AUTH:-}"
    [[ -n "$relay_login" ]] || relay_login="$(cat "$HERE/../../compose/mailpit-relay/auth.test-only.txt")" || die "no relay stand-in login"
    relay_login="${relay_login%%$'\n'*}"
    export RELAY_USERNAME="${relay_login%%:*}" RELAY_PASSWORD="${relay_login#*:}"
    # Spec p5/23 C3: every optional variable of the suite's cases, so none skips (R3). The platform
    # admin (the observability backend, the CLI's platform case), tenant A's admin's session token
    # and the stack's issuer base (the CLI's sign-in), the pinned CLI files (by content: the runner
    # has no distribution checkout) and the SNS fixture's name and bind on the stack's network.
    platform
    export OIDC_ISSUER_BASE="$GATE_ISSUER_BASE"
    export KN_CLI_PINNED_FILES="${KN_CLI_PINNED_FILES:-${KN_GATE_CLI_PINNED_FILES:-}}"
    test_cas
    export RELAY_MAILPIT_URL="${RELAY_MAILPIT_URL:-http://localhost:${KN_DEV_MAILPIT_RELAY_PORT:-8026}}"
    export SNS_FIXTURE_HOST=sns-fixture SNS_FIXTURE_BIND=0.0.0.0 ;;
  kn-tenant-modules)
    # acceptance/tenant-modules (Phase 6, spec p6/11 C10; its README → Environment): tenant A's
    # admin and issuer, the platform admin (a tenant module is a registered version), tenant B and
    # its issuer; the module fixture, which the suite's worker runs in this container as
    # `module-fixture`, and the modules' own addresses on the stack's network, the upstreams of
    # its proxy (kn-alerting-previous: the upgrade case, spec p6/11 D5); MinIO with its root login
    # (compose/minio.yaml's test-only literal, registered as a run secret before use) and the SNS
    # fixture, which the worker serves as `sns-fixture` (gate.sh from phase 5); the browser cases'
    # sign-ins: tenant A's admin by password, and tenant A's PORTAL user by magic link (spec p5/10:
    # a portal user holds no password), whose mail the case reads from MAILPIT_URL, which comes
    # from gate.sh. AUTH_BASE_URL stays unset: the runner reaches each issuer at its own origin.
    unset AUTH_BASE_URL
    export API_BASE_URL="$A_BASE" OIDC_ISSUER="$GATE_A_ISSUER" TENANT_B_ISSUER="$GATE_B_ISSUER"
    admin_a; platform; tenant_b
    export MODULE_FIXTURE_ORIGIN=https://module-fixture:8443
    export KN_ALERTING_URL=http://kn-alerting:8080 KN_ALERTING_PREVIOUS_URL=http://kn-alerting-previous:8080
    # The Phase 6 alerting group runs kn-alerting 0.4.0 (spec p6/13, its §7 included).
    export KN_ALERTING_P6_13=1 KN_ALERTING_MEMBER_ROUTES=1
    # The upgrade case, from the pinned previous version. That must be 0.3.1 or later: no release
    # before it has the idPrefix core requires, so none installs. p6.yaml's entry sets it too.
    export KN_ALERTING_UPGRADE=1
    export KN_SUPPORT_URL=http://kn-support:8080 KN_BILLING_URL=http://kn-billing:8080
    # kn-campaigns (spec p6/08 C23), the `campaigns` group's module (spec p6/11 C9).
    export KN_CAMPAIGNS_URL=http://kn-campaigns:8080
    export MINIO_URL=http://minio:9000 MINIO_ROOT_USER=kn-dev-minio-root
    MINIO_ROOT_PASSWORD=kn-dev-minio-root-test-only
    (umask 077 && printf '%s\n' "$MINIO_ROOT_PASSWORD" >>"$file.minted")
    export MINIO_ROOT_PASSWORD
    export SNS_FIXTURE_HOST=sns-fixture SNS_FIXTURE_BIND=0.0.0.0
    test_cas
    export UI_BASE_URL="$ORIGIN" UI_TENANT_SLUG="$GATE_TENANT_A" UI_SECURE_ORIGINS=1
    export UI_USERNAME="$GATE_A_USERNAME" UI_PASSWORD="$GATE_A_PASSWORD"
    [[ -n "${GATE_PORTAL_USER_ID:-}" ]] || die "$suite needs the PORTAL user (fixtures.sh with KN_PHASE=2)"
    export UI_PORTAL_USER_ID="$GATE_PORTAL_USER_ID" ;;
  kn-org-tree)
    # acceptance/org-tree (Phase 9, spec p9/14 C3; its README → Environment): every variable a
    # case reads, so none skips (R3). Tenant A's admin as ADMIN_TOKEN (an OIDC access token of the
    # gate token client, 7200 s: claim links admit `amr` oidc only, R7), its member, tenant B and
    # the platform admin; the sign-in clients: the gate token client for the cases' own sign-ins
    # (as long-lived as ADMIN_TOKEN), the seeded CLI client for the switch (a refresh), the body-
    # refresh client (not first-party) and the platform SPA; Keycloak (compose/keycloak.yaml's
    # admin literals); the custom domains stand-ins and the edge's TLS listener on the stack's
    # network, and Pebble's issuing root, fetched now (Pebble makes a new one at each start); the
    # module fixture (the suite's worker runs it as `module-fixture`) and kn-billing behind its
    # proxy (C17). AUTH_BASE_URL stays unset: the runner reaches each issuer at its own origin.
    unset AUTH_BASE_URL
    export API_BASE_URL="$A_BASE" EDGE_URL="$ORIGIN" ALLOW_MUTATION=1
    admin_a
    export ADMIN_TOKEN="$API_TOKEN"
    member; platform; tenant_b
    export OIDC_ISSUER="$GATE_A_ISSUER" OIDC_CLIENT_ID="$GATE_TOKEN_CLIENT" OIDC_REDIRECT_URI="$GATE_A_REDIRECT_URI"
    export OIDC_SWITCH_CLIENT_ID=kelta-cli OIDC_SWITCH_REDIRECT_URI="$GATE_A_REDIRECT_URI"
    export OIDC_REFRESH_CLIENT_ID="$GATE_REFRESH_CLIENT" OIDC_REFRESH_REDIRECT_URI="$GATE_REFRESH_REDIRECT_URI"
    export OIDC_SPA_CLIENT_ID=kelta-platform
    export KEYCLOAK_URL="${KEYCLOAK_URL:-https://localhost:${KN_DEV_KEYCLOAK_PORT:-8443}}" KEYCLOAK_ISSUER_ORIGIN=https://keycloak:8443
    # compose/keycloak.yaml's master-realm admin: test-only literals (test/env.test.mjs compares them).
    export KEYCLOAK_ADMIN=admin KEYCLOAK_ADMIN_PASSWORD=keycloak-test-only
    if [[ "$GATE_TOPOLOGY" == split ]]; then edge_tls=https://kn-edge:8443; else edge_tls=https://kn:8443; fi
    export DNS_STAND_IN_URL="${DNS_STAND_IN_URL:-http://dns-stand-in:8055}" EDGE_TLS_URL="${EDGE_TLS_URL:-$edge_tls}"
    pebble_ca="${KN_GATE_PEBBLE_CA:-}"
    if [[ -z "$pebble_ca" ]]; then
      pebble_ca="$(cat "$HERE/../../compose/pebble/pebble-minica-root.test-only.pem" 2>/dev/null)" || die "no Pebble test root: set KN_GATE_PEBBLE_CA"
    fi
    (umask 077 && printf '%s\n' "$pebble_ca" >"$(dirname "$file")/pebble-minica.pem")
    CUSTOM_HOST_CA_FILE="$(dirname "$file")/pebble-issuing-root.pem"
    curl -sS --max-time 30 --cacert "$(dirname "$file")/pebble-minica.pem" -o "$CUSTOM_HOST_CA_FILE" \
      "${PEBBLE_MANAGEMENT_URL:-https://pebble:15000}/roots/0" || die "fetching Pebble's issuing root failed"
    grep -q 'BEGIN CERTIFICATE' "$CUSTOM_HOST_CA_FILE" || die "Pebble's /roots/0 holds no certificate"
    export CUSTOM_HOST_CA_FILE
    export MODULE_FIXTURE_ORIGIN=https://module-fixture:8443 KN_BILLING_URL=http://kn-billing:8080
    test_cas ;;
  kn-auth)
    # acceptance/auth (Phase 5, spec p5/23 C3): tenant A's issuer, API base and admin (also the
    # code-flow user, with the shell's platform client: its ID token has the claims the suite's
    # cases read, where a CLI client's has none; README.md → Environment), its member, tenant
    # B, the platform admin, the module fixture (p5/01, in the suite's worker as `module-fixture`)
    # and the test IdP (p5/06, its compose/keycloak.yaml admin literals). The Phase 5 fixture users:
    # the limited author (CUSTOMIZE_APPLICATION, no MANAGE_USERS), the connected-app delegate
    # (MANAGE_CONNECTED_APPS, no object grant) and, minted last, the disposable session user whom
    # the p5/01 case deactivates. The grant holder holds its platform-admin grant only while the
    # suite runs (below). MAILPIT_URL comes from gate.sh. AUTH_BASE_URL stays unset: the runner
    # reaches each issuer at its own origin.
    [[ -n "${GATE_DELEGATE_USERNAME:-}" && -n "${GATE_SESSION_USERNAME:-}" && -n "${GATE_GRANT_HOLDER_USER_ID:-}" && -n "${GATE_LIMITED_USERNAME:-}" ]] \
      || die "kn-auth needs the Phase 5 users (fixtures.sh with KN_PHASE=5)"
    unset AUTH_BASE_URL
    export API_BASE_URL="$A_BASE" OIDC_ISSUER="$GATE_A_ISSUER" ALLOW_MUTATION=1
    export OIDC_USERNAME="$GATE_A_USERNAME" OIDC_PASSWORD="$GATE_A_PASSWORD"
    export OIDC_CLIENT_ID=kelta-platform OIDC_REDIRECT_URI="$A_BASE/auth/callback"
    export TENANT_B_ISSUER="$GATE_B_ISSUER" TENANT_B_API_BASE_URL="$B_BASE"
    export MODULE_FIXTURE_ORIGIN=https://module-fixture:8443
    export KEYCLOAK_URL="${KEYCLOAK_URL:-https://localhost:${KN_DEV_KEYCLOAK_PORT:-8443}}" KEYCLOAK_ISSUER_ORIGIN=https://keycloak:8443
    # compose/keycloak.yaml's master-realm admin: test-only literals (test/env.test.mjs compares them).
    export KEYCLOAK_ADMIN=admin KEYCLOAK_ADMIN_PASSWORD=keycloak-test-only
    export GRANT_HOLDER_EMAIL="$GATE_GRANT_HOLDER_USERNAME"
    test_cas
    admin_a; member; platform
    mint TENANT_B_TOKEN "$GATE_B_ISSUER" "$GATE_B_USERNAME" GATE_B_PASSWORD
    mint CUSTOMIZER_TOKEN "$GATE_A_ISSUER" "$GATE_LIMITED_USERNAME" GATE_LIMITED_PASSWORD
    mint DELEGATE_TOKEN "$GATE_A_ISSUER" "$GATE_DELEGATE_USERNAME" GATE_DELEGATE_PASSWORD
    mint SESSION_TOKEN "$GATE_A_ISSUER" "$GATE_SESSION_USERNAME" GATE_SESSION_PASSWORD
    export SESSION_CLIENT_ID="$GATE_TOKEN_CLIENT" ;;
  kn-conformance | kn-conformance-alerting | kn-conformance-support | kn-conformance-campaigns | kn-conformance-billing-external-return)
    # acceptance/modules/conformance.sh (spec p4/15 C7; the Phase 6 entries pick their target with
    # the list's TARGETS, spec p6/11 C6): the gate's compose command, through which it runs the
    # kit, and the secret inventory its input fixtures' secrets are registered in. It needs no
    # fixture user: the kit plays the platform.
    export COMPOSE="$GATE_COMPOSE" REGISTER_SECRET="$HERE/register-secret.mjs" ;;
  kn-conformance-files)
    # kn-files, a native module (spec p6/11 C6, split only): as kn-conformance-p5, its twin reads
    # core's internal API for tenant A.
    [[ -n "${GATE_A_TENANT_ID:-}" ]] || die "kn-conformance-files needs tenant A's id (fixtures.sh with KN_PHASE=5)"
    export COMPOSE="$GATE_COMPOSE" REGISTER_SECRET="$HERE/register-secret.mjs"
    export TENANT_SLUG="$GATE_TENANT_A" TENANT_ID="$GATE_A_TENANT_ID" ;;
  kn-conformance-notify)
    # The kn-notify target (spec p4/15 C6): as kn-conformance, plus tenant A's slug (the calls'
    # tenant, which the replica's tenant check passes), the platform's module issuer (the replica
    # checks `iss` against platform.public-base-url) and the database as its superuser, to copy
    # tenant A's row into the replica's own database.
    probe_common
    export COMPOSE="$GATE_COMPOSE" REGISTER_SECRET="$HERE/register-secret.mjs"
    export TENANT_SLUG="$GATE_TENANT_A" MODULE_ISSUER="$ORIGIN/api/modules" ;;
  kn-conformance-p5)
    # The kn-mcp and kn-observability targets (spec p5/23 C9, split only): as kn-conformance, plus
    # tenant A, whose tenant check each twin makes at core (fixtures.sh step 10 reads its id).
    [[ -n "${GATE_A_TENANT_ID:-}" ]] || die "kn-conformance-p5 needs tenant A's id (fixtures.sh with KN_PHASE=5)"
    export COMPOSE="$GATE_COMPOSE" REGISTER_SECRET="$HERE/register-secret.mjs"
    export TENANT_SLUG="$GATE_TENANT_A" TENANT_ID="$GATE_A_TENANT_ID" ;;
  kn-cli-smoke)
    # The pinned CLI against the stack (spec p5/23 C10): tenant A's base, a PAT of its admin, the
    # pinned files by content and the secrets file's tmpfs for the binary, HOME and file store.
    export API_BASE_URL="$A_BASE" REGISTER_SECRET="$HERE/register-secret.mjs" WORK_ROOT="$(dirname "$file")"
    export KN_CLI_PINNED_FILES="${KN_CLI_PINNED_FILES:-${KN_GATE_CLI_PINNED_FILES:-}}"
    [[ -n "$KN_CLI_PINNED_FILES" ]] || die "kn-cli-smoke needs KN_GATE_CLI_PINNED_FILES (gate.sh)"
    admin_a
    pat CLI_PAT "$A_BASE" kn-gate-cli-smoke ;;
  kn-oidf)
    # The OpenID conformance plans against tenant A's issuer (spec p5/23 C8): the gate's compose
    # command (the suite's containers share the runner's network namespace), tenant A's admin as
    # the plans' user, and the suite's two static clients (fixtures.sh step 4).
    [[ -n "${GATE_OIDF_CLIENT_1_SECRET:-}" && -n "${GATE_OIDF_CLIENT_2_SECRET:-}" ]] \
      || die "kn-oidf needs the OpenID conformance clients (fixtures.sh with KN_PHASE=5)"
    # The suite needs an https issuer (spec D2): the probe's twin of the stack's edge and identity
    # serves tenant A at https://op.conformance.test plus the stack's issuer path (/auth
    # all-in-one), behind compose/oidf.yaml's TLS front, whose test-only CA the probe checks with.
    export COMPOSE="$GATE_COMPOSE" REGISTER_SECRET="$HERE/register-secret.mjs"
    oidf_path="${GATE_ISSUER_BASE#*://}"
    if [[ "$oidf_path" == */* ]]; then oidf_path="/${oidf_path#*/}"; else oidf_path=""; fi
    export OIDF_ISSUER="https://op.conformance.test$oidf_path/$GATE_TENANT_A"
    if [[ "$GATE_TOPOLOGY" == split ]]; then export OIDF_OP_SERVICES="kn-identity kn-edge"; else export OIDF_OP_SERVICES=kn; fi
    OIDF_OP_CA="${KN_GATE_OIDF_CA:-$(cat "$HERE/../../compose/oidf/certs/ca.test-only.pem" 2>/dev/null)}"
    [[ -n "$OIDF_OP_CA" ]] || die "kn-oidf needs the TLS front's CA (KN_GATE_OIDF_CA, gate.sh)"
    export OIDF_OP_CA
    export OIDF_USERNAME="$GATE_A_USERNAME" OIDF_PASSWORD="$GATE_A_PASSWORD"
    export OIDF_CLIENT_1_ID="$GATE_OIDF_CLIENT_1_ID" OIDF_CLIENT_1_SECRET="$GATE_OIDF_CLIENT_1_SECRET"
    export OIDF_CLIENT_2_ID="$GATE_OIDF_CLIENT_2_ID" OIDF_CLIENT_2_SECRET="$GATE_OIDF_CLIENT_2_SECRET" ;;
  kn-mcp-smoke)
    # A real MCP client against tenant A's kn-mcp route (spec p5/23 C11): its admin, and the
    # probe's own disposable user, whom the probe deactivates (never kn-auth's session user).
    [[ -n "${GATE_MCP_SMOKE_USERNAME:-}" ]] || die "kn-mcp-smoke needs its user (fixtures.sh with KN_PHASE=5)"
    export API_BASE_URL="$A_BASE" REGISTER_SECRET="$HERE/register-secret.mjs"
    admin_a
    mint MCP_SMOKE_TOKEN "$GATE_A_ISSUER" "$GATE_MCP_SMOKE_USERNAME" GATE_MCP_SMOKE_PASSWORD ;;
  kn-authz | kn-authz-runtime)
    export API_BASE_URL="$A_BASE" OIDC_ISSUER_BASE="$GATE_ISSUER_BASE" ALLOW_MUTATION=1
    admin_a; platform; tenant_b
    if [[ "$suite" == kn-authz-runtime ]]; then
      probe_common
      export PGUSER="$GATE_PG_USER" PGPASSWORD="$GATE_PG_PASSWORD"
      export NATS_URL="$GATE_NATS_URL" AUTHZ_TOPOLOGY="$GATE_TOPOLOGY" AUTHZ_TENANT="$GATE_TENANT_A"
    fi ;;
  kn-edge)
    wait_expired
    export API_BASE_URL="$A_BASE" EDGE_URL="$ORIGIN" OIDC_ISSUER="$GATE_A_ISSUER" ALLOW_MUTATION=1
    export EXPIRED_TOKEN="$GATE_EXPIRED_A_TOKEN" CORS_ORIGIN="$GATE_CORS_ORIGIN"
    admin_a ID_TOKEN; export ID_TOKEN
    # The revoked case ends its token's grant, so the token is from a sign-in of its own.
    mint REVOCABLE_TOKEN "$GATE_A_ISSUER" "$GATE_A_USERNAME" GATE_A_PASSWORD
    minimum; platform; tenant_b ;;
  kn-identity | kn-identity-direct-login-off)
    unset AUTH_BASE_URL
    export OIDC_ISSUER="$GATE_A_ISSUER" OIDC_ISSUER_BASE="$GATE_ISSUER_BASE"
    # The CLI client without refresh tokens (fixtures.sh step 4, spec p5/19 C12): the cases that
    # need such a client read it from OIDC_CLIENT_ID.
    [[ -n "${GATE_CLI_CLIENT:-}" ]] || die "$file names no GATE_CLI_CLIENT: run fixtures.sh again"
    export OIDC_CLIENT_ID="$GATE_CLI_CLIENT" OIDC_REDIRECT_URI="$GATE_A_REDIRECT_URI"
    export OIDC_USERNAME="$GATE_A_USERNAME" OIDC_PASSWORD="$GATE_A_PASSWORD" OIDC_LOGIN_NAME="$GATE_A_LOGIN_NAME"
    export API_BASE_URL="$A_BASE"
    export TENANT_B_ISSUER="$GATE_B_ISSUER" TENANT_B_USERNAME="$GATE_B_USERNAME" TENANT_B_PASSWORD="$GATE_B_PASSWORD"
    export TENANT_B_REDIRECT_URI="http://127.0.0.1:53682/$GATE_TENANT_B/auth/callback"
    export OIDC_SPA_CLIENT_ID=kelta-platform OIDC_SPA_REDIRECT_URI="$A_BASE/auth/callback" OIDC_SPA_ORIGIN="$ORIGIN"
    export CORS_ALLOWED_ORIGIN="$ORIGIN" DIRECT_LOGIN=1 ALLOW_MUTATION=1
    export OIDC_REFRESH_CLIENT_ID="$GATE_REFRESH_CLIENT" OIDC_REFRESH_REDIRECT_URI="$GATE_REFRESH_REDIRECT_URI"
    export FORCED_ISSUER="$GATE_FORCED_ISSUER" FORCED_USERNAME="$GATE_FORCED_USERNAME"
    export FORCED_PASSWORD="$GATE_FORCED_PASSWORD" FORCED_REDIRECT_URI="$GATE_FORCED_REDIRECT_URI"
    export FORCED_LOCKOUT_ISSUER="$GATE_FORCED_LOCKOUT_ISSUER" FORCED_LOCKOUT_USERNAME="$GATE_FORCED_LOCKOUT_USERNAME"
    export FORCED_LOCKOUT_REDIRECT_URI="$GATE_FORCED_LOCKOUT_REDIRECT_URI"
    admin_a; platform
    # The direct-login-off pass: the stack has direct login off while it runs (below).
    [[ "$suite" == kn-identity ]] || export DIRECT_LOGIN=0 ;;
  kn-platform)
    export NATS_URL="$GATE_NATS_URL" API_BASE_URL="$A_BASE" LARGE_EVENT=1 ALLOW_MUTATION=1
    admin_a; export ADMIN_TOKEN="$API_TOKEN"
    member; platform; tenant_b
    if ((${KN_PHASE:-1} >= 2)); then
      # Search (p2/32) and profile and user setting values (p2/23) are built from Phase 2.
      export SEARCH_CHECK=1 KN_PROFILE_USER_VALUES=1
      export MEMBER_USER_ID="$GATE_MEMBER_USER_ID" MEMBER_PROFILE_ID="$GATE_MEMBER_PROFILE_ID"
      portal
      export REALTIME_ISSUER="$GATE_A_ISSUER" REALTIME_USERNAME="$GATE_A_USERNAME" REALTIME_PASSWORD="$GATE_A_PASSWORD"
      export REALTIME_CLIENT_ID="$GATE_TOKEN_CLIENT" REALTIME_EXPIRING_CLIENT_ID="$GATE_EXPIRING_CLIENT"
      # Rate limits (p2/18, README "Rate limits"): the edge sees this runner's address on the
      # stack network (loopback.mjs connects from it), so that one host is the trusted proxy and
      # the exempt network; the login-page case reads tenant A's issuer.
      runner="$(runner_address)"
      export RATE_LIMIT_TEST_PROXY_CIDRS="[\"$runner/32\"]" RATE_LIMIT_EXEMPT_TEST_CIDR="$runner/32"
      export OIDC_ISSUER="$GATE_A_ISSUER"
    fi
    mint SECOND_TOKEN "$GATE_A_ISSUER" "$GATE_SECOND_USERNAME" GATE_SECOND_PASSWORD
    # The fault cases (README "Fault cases"): kill one writer replica and start it again; stop
    # NATS without deleting its store and start it again. The restart returns once the replica is
    # healthy (ready, spec p1/01 R11): the stack has no load balancer that leaves an unready replica
    # out, so a case after it would meet its 503s through Docker's round-robin DNS (all-in-one,
    # Phase 5 gate diagnostic 3). A container without a healthcheck counts as healthy.
    writer="$(first_container "$WRITER")" nats="$(first_container nats)"
    healthy="{{if .State.Health}}{{.State.Health.Status}}{{else}}healthy{{end}}"
    export KILL_CMD="docker kill $writer"
    export RECOVER_CMD="docker start $writer && timeout 110 sh -c 'until [ \"\$(docker inspect -f \"$healthy\" $writer)\" = healthy ]; do sleep 1; done'"
    export NATS_KILL_CMD="docker stop $nats" NATS_RECOVER_CMD="docker start $nats" ;;
  kn-ui)
    export UI_BASE_URL="$ORIGIN" UI_TENANT_SLUG="$GATE_TENANT_A"
    export UI_USERNAME="$GATE_A_USERNAME" UI_PASSWORD="$GATE_A_PASSWORD"
    export UI_MEMBER_USERNAME="$GATE_MEMBER_USERNAME" UI_MEMBER_PASSWORD="$GATE_MEMBER_PASSWORD"
    export UI_NO_API_USERNAME="$GATE_MINIMUM_USERNAME" UI_NO_API_PASSWORD="$GATE_MINIMUM_PASSWORD" ;;
  kn-sdk-node)
    export API_BASE_URL="$A_BASE"
    admin_a ;;
  kn-probes)
    probe_common
    case "$script" in
      package-rows.sh)
        export MIGRATE_CMD="$GATE_COMPOSE run --rm --no-deps -T $MIGRATE_SERVICE" ;;
      provisioning.sh)
        platform ;;
      reconcile.sh)
        export API_BASE_URL="$A_BASE" MIGRATE_CMD="$GATE_COMPOSE run --rm --no-deps -T $MIGRATE_SERVICE"
        admin_a ;;
      user-tables.sh)
        export API_BASE_URL="$A_BASE" APP_ROLE=kn_app
        admin_a ;;
      identity-bootstrap.sh)
        export SERVICE=kn-bootstrap LOG_SERVICES="$LOG_SERVICES" DIRECT_LOGIN=1
        export CONFIDENTIAL_CLIENT_ID="$GATE_CONFIDENTIAL_CLIENT" ;;
      identity-startup.sh)
        export SERVICE="$IDENTITY_SERVICE" INFO_URL="$INFO_URL" STACK_DIRECT_LOGIN_ALLOWED=true
        export ISSUER="$GATE_A_ISSUER" USERNAME="$GATE_A_USERNAME" PASSWORD="$GATE_A_PASSWORD"
        platform ;;
      identity-sessions.sh)
        export SERVICE=kn-bootstrap DIRECT_LOGIN=1 ;;
    esac ;;
  settings-propagation)
    # Each all-in-one kn replica's own listener (spec X1, D3), tenant A's slug.
    pods=()
    names="$(containers kn)"
    while IFS= read -r name; do [[ -z "$name" ]] || pods+=("http://$name:8080/$GATE_TENANT_A"); done <<<"$names"
    ((${#pods[@]} >= 2)) || die "settings-propagation needs two kn replicas, found ${#pods[@]}"
    POD_URLS="$(IFS=,; printf '%s' "${pods[*]}")"
    export POD_URLS
    admin_a ;;
  edge-lifecycle)
    export EDGE_URL="$ORIGIN" COMPOSE="$GATE_COMPOSE" EDGE_SERVICE=kn-edge CORE_SERVICE=kn-core NATS_SERVICE=nats ;;
esac

if [[ "$suite" == kn-authz-runtime ]]; then
  exec "$HERE/../authz/runtime-faults.sh" -- "$@"
fi

if [[ "$suite" == kn-identity-direct-login-off ]]; then
  # Direct login off for this pass only, and back on whatever the command did: every other suite
  # runs with it on.
  direct_login false
  trap 'direct_login true; exit 143' TERM INT
  rc=0
  "$@" || rc=$?
  trap - TERM INT
  direct_login true
  exit "$rc"
fi
if [[ "$suite" == kn-auth ]]; then
  # The grant holder's platform-admin grant, for this suite only, and revoked whatever the command did.
  platform_grant grant
  trap 'platform_grant revoke; exit 143' TERM INT
  rc=0
  "$@" || rc=$?
  trap - TERM INT
  platform_grant revoke
  exit "$rc"
fi
if [[ "$suite" == kn-probes && ( "$script" == identity-bootstrap.sh || "$script" == identity-sessions.sh ) ]]; then
  exec node "$HERE/register-secret.mjs" supervise "$@"
fi
exec "$@"
