#!/usr/bin/env bash
# shellcheck disable=SC2034  # the fixture values are read by name (${!name}) when the file is written
# The gate run's fixtures (kn-dev spec p1/12, "Fixtures (per run)", R24). kn-dev's
# scripts/gate.sh runs it once per run in the runner container, after `up` and the image digest
# check, before the first suite. It makes every account, client and setting the gate suites need
# on the fresh stack, and writes what the suites read to one env file, KN_GATE_SECRETS (mode
# 0600, on a tmpfs). ./env.sh maps that file to each suite's variables. Nothing secret is printed:
# progress goes to stderr ("fixtures: <step>"), stdout stays empty, passwords and tokens reach
# curl on stdin or in header files in a private directory next to KN_GATE_SECRETS.
#
# Steps (each needs the ones before it):
#   1. the platform admin: first access by claim link (../platform/identity-first-access.sh)
#   2. the stack origin in the SPA client and identity's CORS list (kn-dev scripts/stack-origin.sh)
#   3. tenants A and B, whose admins are tenant admins only (identity-first-access.sh with
#      TENANT_SLUG)
#   4. platform settings: direct login on (identity.direct-login.enabled), one edge CORS origin
#      (edge.cors.allowed-origin-patterns), and four clients in identity.clients: the runner's
#      token client (the CLI client with a 2 h access token, so a token minted at a suite's start
#      outlives the suite), the expiring client (60 s access tokens), the CLI client without
#      refresh tokens (the identity suite's OIDC_CLIENT_ID, spec p5/19 C12) and a confidential
#      client. Each copy of the CLI client sets `refreshTokens: false`: the seeded CLI client has
#      refresh tokens from Phase 5 (spec p5/19 C11), which kn-identity refuses with a 2 h access
#      token, and the copies' sign-ins keep no refresh token. The platform admin's sign-in with
#      the seeded CLI client then revokes its grant, so no unused refresh family is left.
#   5. expired tokens: the platform admin and tenant A's admin sign in with the expiring client;
#      ./env.sh holds a suite that reads them until they are two minutes past expiry
#   6. the body-refresh client (../platform/identity-refresh-client.sh)
#   7. tenant A's users: its admin gets a username; a member (Standard User), a user without
#      API_ACCESS (Minimum Access) and a second admin (System Administrator), each with a
#      password set through a claim link
#   8. the forced-change accounts (../platform/identity-sessions.sh with FORCED_PASSWORD)
#   9. Phase 5 (spec p5/14 C22): kn-mcp installed in tenant A (or an older install upgraded to
#      the newest version, spec p5/16 N20), planned then applied with the
#      plan's digest as tenant A's admin; nothing is written when it is installed. Both
#      topologies run kn-mcp (spec p5/23 C5), so a stack that offers no kn-mcp version fails here.
#  10. Phase 5 (spec p5/23 C3, C7): tenant A's connected-app delegate (a profile of its own with
#      API_ACCESS and MANAGE_CONNECTED_APPS, no object grant), a disposable session user and the
#      grant holder (both Standard User), each with a password; tenant A's id, for the grant
#      ./env.sh kn-auth gives the grant holder while that suite runs. Before step 1 it waits for
#      the Phase 5 stand-ins (Keycloak, LGTM and, on split, kn-mcp and kn-observability).
#  11. Phase 6 (spec p6/04 C17): kn-files' store (compose/minio.yaml). The store's key as the
#      platform credential `kn-files-store` (type `kn-files-s3-access-key`; an existing one gets
#      the key again), then the `files.store.*` platform settings, the endpoint last, so kn-files
#      runs its self-test once on a complete store; the store's public origin in
#      edge.connect-origins when it is https (C16: the setting takes https origins only, so the
#      test stacks' http store is left out, and only a browser upload from the shell needs it);
#      and tenant A's `kn-files-sweep` schedule every minute, so the sweep cases finish within
#      their wait. Before step 1 it waits for MinIO and, on split, kn-files.
#  12. Phase 4 (spec p4/16 C6): a retired module version in tenant A's own store, the row a
#      version fetched before the slice left: module `gate-retired-ui` 1.0.0, whose manifest has
#      a `ui` member, with its manifest, package document and UI manifest as files and blobs
#      (acceptance/modules RETIRED_MODULE_VERSION_ID; its plan is `MODULE_UI_RETIRED` at `/ui`).
#      Written with psql as the database superuser, in one transaction: since the slice the fetch
#      refuses a `ui` member (C1), so no API stores one. A rerun keeps the row it finds.
#  13. Phase 9 (spec p9/14 C4): the platform's custom domains settings (domains.dns.resolvers to the
#      DNS stand-in, domains.acme.* to Pebble, a 5 s takeover confirmation, `pebble:14000` in
#      net.egress.allowed-hosts) and tenant A's own quota values: the four domain quotas null
#      (unlimited), quota.max-org-nodes 1000 and quota.max-tree-depth 8 (acceptance/org-tree's
#      headroom), through /api/admin/tenants/{id}/setting-values as the platform admin. Before
#      step 1 it waits for Pebble's directory and the DNS stand-in (KN_GATE_DOMAINS_READY). The
#      gate tree itself is the cases' (spec D3).
#
# KN_PHASE (default 1) adds later phases' fixtures; each phase keeps every earlier phase's. Phase
# 2: tenant C (empty), Mailpit as the notification sink, short audit windows, tenant A's limited
# author and PORTAL user. Phase 3 (spec p3/15 C18, §6 → Environment): the git tenant, which no
# other case writes (its admin signs in at suite start, ./env.sh kn-automation), and
# `github-stand-in:443` in net.egress.allowed-hosts, so kn-core reaches the GitHub stand-in. Phase
# 4 (spec p4/01 C24): `module-fixture:8443` there too, so kn-core fetches module versions from the
# module fixture (acceptance/modules/support/module-fixture.mjs), and modules.fetch.max-per-minute
# 600 (C24 (4)), so the suite's fetches stay under the per-tenant rate. Before any fixture it waits
# for the module services' readiness probes (spec p4/15 C8), so a missing service fails here and
# not case by case. Phase 5 (spec p5/12
# → The relay stand-in): the relay tenant `gate-relay`, which no other case writes, so a relay a
# failed case leaves set never moves another suite's mail (./env.sh kn-platform-modules), and
# `mailpit-relay:587` in net.egress.allowed-hosts, so kn-notify reaches the relay stand-in
# (compose/mailpit-relay.yaml), and `keycloak:8443` there too, so core's discovery and
# kn-identity's federation calls reach the test IdP (compose/keycloak.yaml, spec p5/06);
# stack-origin.sh with KN_PHASE=5 also points
# `observability.traces.query-url`, `observability.logs.query-url` and
# `observability.metrics.query-url` at the telemetry backends (compose/lgtm.yaml, spec p5/17 C32,
# p5/18 C19). Phase 6 (spec p6/10 C20): `api.stand-in.test:443` in apis.call.private-hosts (not in
# net.egress.allowed-hosts), so a tenant's API calls reach the GitHub stand-in's echo API
# (compose/overlays/p6.test.yaml); its second name `api-private.stand-in.test` is in neither list. From
# phase 5, when kn-identity defines it (spec p8/07 C8): `client-docs.test:443` in
# identity.client-metadata-documents.private-hosts, so kn-identity fetches the URL clients'
# documents from the client document host (compose/overlays/p8.test.yaml).
#
# Every password is random (16 bytes of /dev/urandom). The file is written once, at the end; a
# failed step leaves no file and exits 1.
#
# Environment:
#   KN_GATE_STAND_IN_READY Phase 5: the URLs to wait for before step 1 (default Keycloak's
#                          /health/ready, LGTM's three readiness paths and, on split, kn-mcp's and
#                          kn-observability's liveness); KN_GATE_STAND_IN_READY_SECONDS (300).
#   KN_GATE_FILES_STORE_ENDPOINT, KN_GATE_FILES_STORE_PUBLIC_ENDPOINT
#                          Phase 6: the store as kn-files calls it (default http://minio:9000) and
#                          as links are signed for, the URL browsers and the suite reach (default
#                          http://store.localhost:9000, compose/minio.yaml's published port).
#   KN_GATE_FILES_READY    Phase 6: the URLs to wait for before step 1 (default the store's
#                          /minio/health/live and, on split, kn-files' liveness), within
#                          KN_GATE_STAND_IN_READY_SECONDS.
#   KN_GATE_FILES_STORE_ACCESS_KEY, KN_GATE_FILES_STORE_SECRET_KEY
#                          Phase 6: the store's least-privilege key (default compose/minio.yaml's
#                          test-only `minio-init` key). The secret reaches curl on stdin only.
#   KN_GATE_TOPOLOGY       required. all-in-one or split.
#   KN_GATE_COMPOSE        required. The stack's compose command, as the runner container runs it
#                          ("docker compose -p kn-gate-<topology> -f … -f …").
#   KN_GATE_SECRETS        required. The env file to write: a new file in a directory on a tmpfs.
#   KN_GATE_STACK_ORIGIN   required. kn-dev's scripts/stack-origin.sh, as the container sees it.
#   KN_GATE_PG_PASSWORD    required. The stack's database superuser password (its dev value).
#   KN_GATE_PG_HOST, KN_GATE_PG_PORT, KN_GATE_PG_DATABASE, KN_GATE_PG_USER
#                          the database as the runner reaches it (default postgres, 5432,
#                          kelta_next, postgres: kn-dev's compose values).
#   KN_GATE_NATS_URL       the stack's NATS (default nats://nats:4222).
#   KN_GATE_ORIGIN, KN_GATE_ISSUER_BASE
#                          the app origin and the issuer base the browser sees (default by
#                          topology, spec R14: http://localhost:8080 and
#                          http://localhost:8080/auth all-in-one; http://app.localhost:8080 and
#                          http://auth.app.localhost:8080 split).
#   KN_GATE_PLATFORM_DIR   the acceptance/platform scripts (default ../platform next to this file).
#   KN_GATE_SETTLE_SECONDS how long a settings write may take to reach kn-identity (default 30).
#   KN_GATE_MODULE_READY   Phase 4: the module services' probe URLs, space-separated (default
#                          kn-module-stub's and kn-billing's /livez on kn-module's probe port 8081,
#                          as the runner reaches them on the stack's network). Not /readyz: an
#                          http module answers 503 there until it first fetches the platform's
#                          keys, which it does on its first call (spec p4/10 C8). From phase 6
#                          the default adds kn-alerting's, kn-alerting-previous', kn-support's
#                          and kn-campaigns' (spec p6/11 C5, C9).
#   KN_GATE_MODULE_READY_SECONDS
#                          how long they may take to answer 200 together (default 120).
#   HTTP_TIMEOUT           seconds per request (default 30).
#
# Needs bash 3.2+, curl, jq; the acceptance/platform scripts it runs need openssl, docker
# compose v2 and psql as well (the runner image has them).
set -euo pipefail
# A failure inside `$(…)` stops the script. macOS's bash 3.2 has no inherit_errexit; its posix mode
# does the same, but allows no `<(…)` and keeps `VAR=x function`'s VAR after the call.
shopt -s inherit_errexit 2>/dev/null || set -o posix

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLATFORM_DIR="${KN_GATE_PLATFORM_DIR:-$HERE/../platform}"
source "$HERE/../platform/secret-inventory.sh"
HTTP_TIMEOUT="${HTTP_TIMEOUT:-30}"
SETTLE_SECONDS="${KN_GATE_SETTLE_SECONDS:-30}"

# Fixed names of this run's fixtures. Emails are on example.test (RFC 2606); the tenant admins'
# addresses come from identity-first-access.sh.
TENANT_A=gate-a
TENANT_B=gate-b
# Phase 2: an empty tenant for the config round trip (acceptance/config EMPTY_BASE_URL).
TENANT_C=gate-c
# Phase 3: the git connector's tenant (acceptance/automation GIT_TENANT_BASE_URL): no other case
# writes it, so its export holds still between a save and its check.
TENANT_GIT=gate-git
# Phase 3: the GitHub stand-in's API as kn-core reaches it (compose/github-stand-in.yaml).
GITHUB_STAND_IN_HOST=github-stand-in:443
MODULE_FIXTURE_HOST=module-fixture:8443
# Phase 4 (spec p4/16 C6): the retired module version of tenant A's own store.
RETIRED_MODULE=gate-retired-ui
RETIRED_MODULE_VERSION=1.0.0
# Phase 5: the tenant relay cases' tenant (acceptance/platform-modules RELAY_TENANT_BASE_URL) and
# the relay stand-in's SMTP as kn-notify reaches it (compose/mailpit-relay.yaml).
TENANT_RELAY=gate-relay
RELAY_STAND_IN_HOST=mailpit-relay:587
# Phase 6: the echo API of the GitHub stand-in as an API call reaches it (compose/overlays/p6.test.yaml).
API_STAND_IN_HOST=api.stand-in.test:443
SNS_FIXTURE_NAME=sns-fixture
SNS_FIXTURE_HOST=sns-fixture:8444
# Phase 5 (spec p5/06): the test IdP's HTTPS as core and kn-identity reach it (compose/keycloak.yaml).
KEYCLOAK_HOST=keycloak:8443
# Spec p8/07 §6: the client document host as kn-identity fetches a URL client's document
# (compose/client-docs.yaml, which compose/overlays/p8.test.yaml runs).
CLIENT_DOCS_HOST=client-docs.test:443
# Phase 9 (spec p9/14 C4, compose/pebble.yaml): Pebble's ACME directory as core reaches it, and the
# DNS stand-in's fixed address on the domains network (core's resolver for domain proofs). The split
# gate stack's network is its own subnet (compose/overlays/split.p9.gate.yaml), set below.
PEBBLE_HOST=pebble:14000
DNS_STAND_IN_RESOLVER=10.254.53.53:8053
A_LOGIN_NAME=gate-a-admin
MEMBER_EMAIL=gate-member@example.test
MINIMUM_EMAIL=gate-minimum@example.test
SECOND_EMAIL=gate-second-admin@example.test
PORTAL_EMAIL=gate-portal@example.test
LIMITED_EMAIL=gate-limited@example.test
# Phase 5 (spec p5/23 C3, C7): the connected-app delegate, the disposable session user and the
# grant holder (acceptance/auth DELEGATE_TOKEN, SESSION_TOKEN, GRANT_HOLDER_EMAIL), and the
# delegate's profile.
DELEGATE_EMAIL=gate-delegate@example.test
DELEGATE_PROFILE="Gate connected-app delegate"
SESSION_EMAIL=gate-session@example.test
GRANT_HOLDER_EMAIL=gate-grant-holder@example.test
MCP_SMOKE_EMAIL=gate-mcp-smoke@example.test
TOKEN_CLIENT=kn-gate-tokens
EXPIRING_CLIENT=kn-gate-expiring
CLI_CLIENT=kn-gate-cli
CONFIDENTIAL_CLIENT=kn-gate-confidential
# Phase 5 (spec p5/23 C8): the OpenID conformance suite's two static clients, confidential
# identity.clients entries in kn-identity/conformance/clients.json's shape, and the suite's
# callback and post-logout URIs (the suite's own host, which the gate runner resolves).
OIDF_CLIENTS=(kn-gate-oidf-1 kn-gate-oidf-2)
OIDF_SUITE=https://suite.conformance.test:8443
REFRESH_CLIENT=kn-gate-refresh
CORS_ORIGIN=https://cors.example.test
# Phase 6 (spec p6/04 C17): kn-files' store (compose/minio.yaml), its platform credential's name,
# and the sweep's seeded schedule row.
FILES_STORE_ENDPOINT="${KN_GATE_FILES_STORE_ENDPOINT:-http://minio:9000}"
FILES_STORE_PUBLIC_ENDPOINT="${KN_GATE_FILES_STORE_PUBLIC_ENDPOINT:-http://store.localhost:9000}"
FILES_STORE_BUCKET=kn-files
FILES_STORE_REGION=us-east-1
FILES_STORE_ACCESS_KEY="${KN_GATE_FILES_STORE_ACCESS_KEY:-kn-files-test}"
FILES_STORE_SECRET_KEY="${KN_GATE_FILES_STORE_SECRET_KEY:-kn-files-test-only-secret-0123456789}"
FILES_STORE_CREDENTIAL=kn-files-store
FILES_SWEEP_JOB=kn-files-sweep

die() { printf 'fixtures: %s\n' "$1" >&2; exit 1; }
step() { printf 'fixtures: %s\n' "$1" >&2; }
KN_PHASE="${KN_PHASE:-1}"
[[ "$KN_PHASE" =~ ^[1-9][0-9]*$ ]] || die "KN_PHASE must be a positive phase number"

# --- inputs ------------------------------------------------------------------------------------

case "${KN_GATE_TOPOLOGY:-}" in
  all-in-one) default_origin=http://localhost:8080; default_issuer_base=http://localhost:8080/auth ;;
  split) default_origin=http://app.localhost:8080; default_issuer_base=http://auth.app.localhost:8080
    DNS_STAND_IN_RESOLVER=10.254.54.53:8053 ;;
  *) die "set KN_GATE_TOPOLOGY to all-in-one or split" ;;
esac
ORIGIN="${KN_GATE_ORIGIN:-$default_origin}"
ORIGIN="${ORIGIN%/}"
ISSUER_BASE="${KN_GATE_ISSUER_BASE:-$default_issuer_base}"
ISSUER_BASE="${ISSUER_BASE%/}"
[[ -n "${KN_GATE_COMPOSE:-}" ]] || die "set KN_GATE_COMPOSE: the stack's compose command"
[[ -n "${KN_GATE_SECRETS:-}" ]] || die "set KN_GATE_SECRETS: the env file to write"
[[ -x "${KN_GATE_STACK_ORIGIN:-}" ]] || die "set KN_GATE_STACK_ORIGIN to kn-dev's scripts/stack-origin.sh"
[[ -n "${KN_GATE_PG_PASSWORD:-}" ]] || die "set KN_GATE_PG_PASSWORD: the stack's database superuser password"
for script in identity-first-access.sh identity-token.sh identity-refresh-client.sh identity-sessions.sh; do
  [[ -x "$PLATFORM_DIR/$script" ]] || die "$PLATFORM_DIR/$script is missing or not executable"
done

secrets_dir="$(dirname "$KN_GATE_SECRETS")"
[[ -d "$secrets_dir" ]] || die "$secrets_dir does not exist"
[[ "$(stat -f -c %T "$secrets_dir")" == tmpfs ]] || die "$secrets_dir is not on a tmpfs: the secrets must never reach a disk"
[[ ! -e "$KN_GATE_SECRETS" ]] || die "$KN_GATE_SECRETS exists: each run writes a new one"

# Keep a pending inventory boundary over the entire initial fixture transaction, including
# ambiguous claim mint failures before a reply can be decoded. Only this child sets the guard.
if [[ "${KN_GATE_FIXTURE_CAPTURE_ACTIVE:-}" != 1 ]]; then
  export KN_GATE_FIXTURE_CAPTURE_ACTIVE=1
  exec node "$HERE/register-secret.mjs" supervise bash "$0" "$@"
fi

umask 077
WORK="$(mktemp -d -p "$secrets_dir" .fixtures.XXXXXX)"
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
trap 'rc=$?; rm -rf "$WORK"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT

# The database as ../platform/lib.sh reads it (identity-sessions.sh connects as the superuser).
export PGHOST="${KN_GATE_PG_HOST:-postgres}" PGPORT="${KN_GATE_PG_PORT:-5432}"
export PGDATABASE="${KN_GATE_PG_DATABASE:-kelta_next}"
export ADMIN_USER="${KN_GATE_PG_USER:-postgres}" ADMIN_PASSWORD="$KN_GATE_PG_PASSWORD"
NATS_URL="${KN_GATE_NATS_URL:-nats://nats:4222}"
export COMPOSE="$KN_GATE_COMPOSE"

# A password the stack's rules accept: at least 19 characters, 16 random bytes, no word. kn-identity
# refuses a password holding any 3-character segment of the account's email local part or name
# (`gate` of gate-a@…, `Gate Fixture`, `acc` of acc-sess-…@), so the prefix is no such segment and
# the rest is digits: hex can spell `acc`.
new_password() { printf 'Pw-%s' "$(od -An -N16 -tu1 /dev/urandom | tr -d ' \n')"; }

# --- HTTP --------------------------------------------------------------------------------------

# http <out> <method> <url> [curl args…]: the status; the body in <out>, headers in <out>.h.
http() {
  local out="$1" method="$2" url="$3"
  shift 3
  curl -sS -o "$out" -D "$out.h" -w '%{http_code}' --max-time "$HTTP_TIMEOUT" -X "$method" "$@" "$url"
}

errors_of() { jq -c '.errors // empty' "$1" 2>/dev/null | head -c 300 || true; }

# token <name> <issuer> <username> <password var> [client]: signs the account in with the code
# flow (../platform/identity-token.sh) and keeps the answer in $WORK/<name>.tokens; writes the
# Authorization header to $WORK/<name>.h.
token() {
  local name="$1" issuer="$2" username="$3" password="${!4}" client="${5:-kelta-cli}"
  ISSUER="$issuer" USERNAME="$username" PASSWORD="$password" CLIENT_ID="$client" \
    node "$HERE/register-secret.mjs" supervise "$PLATFORM_DIR/identity-token.sh" >"$WORK/$name.tokens" 2>"$WORK/$name.err" \
    || die "$username could not sign in at $issuer with $client: $(tail -n 1 "$WORK/$name.err")"
  printf 'Authorization: Bearer %s\n' "$(sed -n 's/^ACCESS_TOKEN=//p' "$WORK/$name.tokens")" >"$WORK/$name.h"
}
access_token() { sed -n 's/^ACCESS_TOKEN=//p' "$WORK/$1.tokens"; }

# end_grant <name> <issuer> <client>: when token <name>'s answer held a refresh token, revokes its
# grant at the issuer's revocation_endpoint (RFC 7009): the fixtures keep no refresh token, so no
# unused refresh family outlives the run (spec p5/19 C12). The grant's access tokens stop working
# too: call it once <name> is done. The token reaches curl on stdin.
end_grant() {
  local refresh status endpoint
  refresh="$(sed -n 's/^REFRESH_TOKEN=//p' "$WORK/$1.tokens")"
  [[ -n "$refresh" ]] || return 0
  status="$(http "$WORK/discovery" GET "$2/.well-known/openid-configuration" -H 'Accept: application/json')"
  [[ "$status" == 200 ]] || die "GET $2's discovery document answered $status"
  endpoint="$(jq -r '.revocation_endpoint // empty' "$WORK/discovery")"
  [[ -n "$endpoint" ]] || die "$2's discovery document names no revocation_endpoint"
  status="$(REFRESH="$refresh" CLIENT="$3" jq -rnj \
      '"token=\(env.REFRESH|@uri)&token_type_hint=refresh_token&client_id=\(env.CLIENT|@uri)"' \
    | http "$WORK/revoked" POST "$endpoint" -H 'Content-Type: application/x-www-form-urlencoded' --data-binary @-)"
  [[ "$status" == 200 ]] || die "revoking $1's grant answered $status"
  rm -f "$WORK/$1.h"
}

# api <who> <out> <method> <base> <path> [json]: a JSON:API call as <who> (token's name).
api() {
  local who="$1" out="$2" method="$3" url="$4$5" body="${6:-}"
  if [[ -n "$body" ]]; then
    printf '%s' "$body" | http "$out" "$method" "$url" -H @"$WORK/$who.h" \
      -H 'Accept: application/vnd.api+json' -H 'Content-Type: application/vnd.api+json' --data-binary @-
  else
    http "$out" "$method" "$url" -H @"$WORK/$who.h" -H 'Accept: application/vnd.api+json'
  fi
}

# New-tenant seeding can cause a fail-closed config resynchronization. Before mutating
# platform settings, require this known API_ACCESS admin's read-only identity response to
# become usable within p2/14's existing five-second convergence budget. No write is retried.
wait_platform_authorization() {
  local status deadline=$((SECONDS + 5))
  while :; do
    status="$(api platform "$WORK/platform-ready" GET "$PLATFORM_BASE" /api/me)"
    [[ "$status" != 200 ]] || return 0
    if [[ "$status" != 403 && "$status" != 503 ]] || ((SECONDS >= deadline)); then
      die "platform authorization readiness answered $status $(errors_of "$WORK/platform-ready")"
    fi
    sleep 1
  done
}

# put_setting <key> <json value>: the platform value, as the platform admin: a `setting-values`
# resource (kn-dev spec p2/40 → Settings), PATCHed when one is stored, else POSTed.
put_setting() {
  local status id
  step "setting value $1"
  status="$(api platform "$WORK/values" GET "$PLATFORM_BASE" \
    "/api/admin/setting-values?filter%5Bkey%5D=$1&filter%5Bscope%5D=platform")"
  [[ "$status" == 200 ]] || die "GET the platform value of $1 answered $status $(errors_of "$WORK/values")"
  id="$(jq -r --arg k "$1" '[.data[]? | select(.attributes.key == $k and .attributes.scope == "platform")][0].id // empty' \
    "$WORK/values")"
  if [[ -n "$id" ]]; then
    status="$(api platform "$WORK/setting" PATCH "$PLATFORM_BASE" "/api/admin/setting-values/$id" \
      "$(jq -cn --arg id "$id" --argjson v "$2" '{data: {type: "setting-values", id: $id, attributes: {value: $v}}}')")"
    [[ "$status" == 200 ]] || die "PATCH the platform value of $1 answered $status $(errors_of "$WORK/setting")"
  else
    status="$(api platform "$WORK/setting" POST "$PLATFORM_BASE" /api/admin/setting-values \
      "$(jq -cn --arg k "$1" --argjson v "$2" '{data: {type: "setting-values", attributes: {key: $k, scope: "platform", value: $v}}}')")"
    [[ "$status" == 201 ]] || die "POST the platform value of $1 answered $status $(errors_of "$WORK/setting")"
  fi
}

# put_tenant_setting <tenant id> <key> <json value>: the tenant's own value, as the platform admin
# (kn-dev spec p2/06: /api/admin/tenants/{id}/setting-values, scope tenant), PATCHed when one is
# stored, else POSTed. Protected quotas are written this way, never by the tenant's admin.
put_tenant_setting() {
  local status id values="/api/admin/tenants/$1/setting-values"
  step "tenant setting value $2"
  status="$(api platform "$WORK/values" GET "$PLATFORM_BASE" "$values")"
  [[ "$status" == 200 ]] || die "GET the tenant values answered $status $(errors_of "$WORK/values")"
  id="$(jq -r --arg k "$2" '[.data[]? | select(.attributes.key == $k and .attributes.scope == "tenant")][0].id // empty' "$WORK/values")"
  if [[ -n "$id" ]]; then
    status="$(api platform "$WORK/setting" PATCH "$PLATFORM_BASE" "$values/$id" \
      "$(jq -cn --arg id "$id" --argjson v "$3" '{data: {type: "setting-values", id: $id, attributes: {value: $v}}}')")"
    [[ "$status" == 200 ]] || die "PATCH the tenant value of $2 answered $status $(errors_of "$WORK/setting")"
  else
    status="$(api platform "$WORK/setting" POST "$PLATFORM_BASE" "$values" \
      "$(jq -cn --arg k "$2" --argjson v "$3" '{data: {type: "setting-values", attributes: {key: $k, scope: "tenant", value: $v}}}')")"
    [[ "$status" == 201 ]] || die "POST the tenant value of $2 answered $status $(errors_of "$WORK/setting")"
  fi
}

# allow_egress_host <host:port>: adds the destination to the platform value of
# net.egress.allowed-hosts, keeping every entry it holds (spec p3/05 C18): kn-egress then skips its
# port and address checks for that one host and port. A value that lists it is not written.
allow_egress_host() {
  local status hosts
  status="$(api platform "$WORK/egress" GET "$PLATFORM_BASE" /api/admin/settings/net.egress.allowed-hosts)"
  [[ "$status" == 200 ]] || die "GET net.egress.allowed-hosts answered $status $(errors_of "$WORK/egress")"
  if jq -e --arg h "$1" '.data.attributes.value | index($h)' "$WORK/egress" >/dev/null; then
    step "net.egress.allowed-hosts already lists $1"
    return 0
  fi
  hosts="$(jq -c --arg h "$1" '(.data.attributes.value // []) + [$h]' "$WORK/egress")" \
    || die "net.egress.allowed-hosts holds no list"
  put_setting net.egress.allowed-hosts "$hosts"
}

# add_to_list <key> <entry>: adds the entry to the platform value of a list setting, keeping the
# entries it holds; a value that lists it is not written (spec p5/13 Annex B).
add_to_list() {
  local status entries
  status="$(api platform "$WORK/list" GET "$PLATFORM_BASE" "/api/admin/settings/$1")"
  [[ "$status" == 200 ]] || die "GET $1 answered $status $(errors_of "$WORK/list")"
  if jq -e --arg e "$2" '.data.attributes.value | index($e)' "$WORK/list" >/dev/null; then
    step "$1 already lists $2"
    return 0
  fi
  entries="$(jq -c --arg e "$2" '(.data.attributes.value // []) + [$e]' "$WORK/list")" \
    || die "$1 holds no list"
  put_setting "$1" "$entries"
}

b64url() { base64 -w0 | tr '+/' '-_' | tr -d '='; }

# authorizes <issuer> <client> <redirect uri>: true once kn-identity redirects an authorize
# request of the client (a client it does not know gets its 400 page). The request is never
# redeemed, so its S256 challenge is any 43 base64url characters.
authorizes() {
  local challenge query
  challenge="$(head -c 32 /dev/urandom | b64url)"
  query="$(CLIENT="$2" REDIRECT="$3" CHALLENGE="$challenge" jq -rnj '
    [["response_type","code"],["client_id",env.CLIENT],["redirect_uri",env.REDIRECT],["scope","openid"],
     ["state","gate"],["code_challenge",env.CHALLENGE],["code_challenge_method","S256"]]
    | map("\(.[0])=\(.[1]|@uri)") | join("&")')"
  [[ "$(http "$WORK/authorize" GET "$1/oauth2/authorize?$query")" == 302 ]]
}

wait_authorizes() {
  local deadline=$((SECONDS + SETTLE_SECONDS))
  until authorizes "$@"; do
    ((SECONDS < deadline)) || die "kn-identity does not accept $2 at $1 after ${SETTLE_SECONDS}s"
    sleep 1
  done
}

# exp_of <jwt>: its exp claim.
exp_of() {
  local payload
  payload="$(printf '%s' "$1" | cut -d. -f2 | tr '_-' '/+')"
  while ((${#payload} % 4)); do payload+='='; done
  printf '%s' "$payload" | base64 -d 2>/dev/null | jq -r '.exp // empty'
}

# first_access <prefix> [tenant slug]: identity-first-access.sh with a new password; sets
# <prefix>_ISSUER, <prefix>_USERNAME and <prefix>_PASSWORD.
first_access() {
  local prefix="$1" slug="${2:-}" password out
  password="$(new_password)"
  remember_secret "$password"
  out="$(OIDC_PASSWORD="$password" TENANT_SLUG="$slug" SETTLE_SECONDS="$SETTLE_SECONDS" node "$HERE/register-secret.mjs" supervise "$PLATFORM_DIR/identity-first-access.sh" 2>"$WORK/first-access.err")" \
    || {
      # Classify the private nested error before cleanup; the supervisor's final redacted
      # line alone cannot distinguish a missing claim link from an HTTP failure.
      printf 'fixtures-cause: ' >&2
      node "$HERE/fixture-diagnostic.mjs" "$WORK/first-access.err" >&2
      die "first access${slug:+ for $slug}: $(tail -n 1 "$WORK/first-access.err")"
    }
  printf -v "${prefix}_ISSUER" '%s' "$(sed -n 's/^OIDC_ISSUER=//p' <<<"$out")"
  printf -v "${prefix}_USERNAME" '%s' "$(sed -n 's/^OIDC_USERNAME=//p' <<<"$out")"
  printf -v "${prefix}_PASSWORD" '%s' "$password"
  local issuer="${prefix}_ISSUER" username="${prefix}_USERNAME"
  [[ -n "${!issuer}" && -n "${!username}" ]] || die "first access${slug:+ for $slug} printed no issuer or username"
}

# claim <issuer> <user id> <password var>: the user's password, set through a claim link minted
# by tenant A's admin and redeemed as the claim page's form posts it.
claim() {
  local issuer="$1" user_id="$2" password="${!3}" status link claim_url action origin title
  remember_secret "$password"
  status="$(api a "$WORK/link" POST "$issuer" /claim-links \
    "$(jq -cn --arg u "$user_id" '{data: {type: "claim-links", attributes: {userId: $u}}}')")"
  [[ "$status" == 201 ]] || die "minting a claim link answered $status $(errors_of "$WORK/link")"
  link="$(jq -r '.data.attributes.url // empty' "$WORK/link")"
  remember_secret "$link"
  remember_secret "${link#*#}"
  rm -f "$WORK/link"
  [[ "$link" =~ ^(https?://[^/]+)(/.*)?/claim#[A-Za-z0-9_-]+$ ]] || die "the claim-link answer holds no claim link"
  origin="${BASH_REMATCH[1]}"
  claim_url="${link%%#*}"
  status="$(http "$WORK/claim.html" GET "$claim_url" -H 'Accept: text/html')"
  [[ "$status" == 200 ]] || die "GET the claim page answered $status"
  action="$(sed -n 's/.*<form method="post" action="\([^"]*\)".*/\1/p' "$WORK/claim.html" | head -n 1 \
    | sed -e 's/&#x2[fF];/\//g; s/&#47;/\//g; s/&#x3[dD];/=/g; s/&#x3[fF];/?/g; s/&amp;/\&/g')"
  [[ -n "$action" ]] || die "the claim page has no form"
  [[ "$action" == /* ]] && action="$origin$action"
  status="$(CLAIM_TOKEN="${link#*#}" PASSWORD="$password" jq -rnj \
      '"token=\(env.CLAIM_TOKEN|@uri)&newPassword=\(env.PASSWORD|@uri)&confirmPassword=\(env.PASSWORD|@uri)"' \
    | http "$WORK/claimed.html" POST "$action" -H 'Accept: text/html' \
        -H 'Content-Type: application/x-www-form-urlencoded' -H "Origin: $origin" --data-binary @-)"
  title="$(sed -n 's/.*<title>\([^<]*\)<\/title>.*/\1/p' "$WORK/claimed.html" | head -n 1)"
  if [[ "$status" != 200 ]] || ! grep -Fq '<h1>Password set</h1>' "$WORK/claimed.html"; then
    die "redeeming the claim link answered $status \"$title\""
  fi
}

# profile_ready <name>: module installs and profile/grant writes advance the tenant's
# authorization generation. Wait for a known admin's read to succeed before the next
# fixture mutation. A fail-closed 503 is retryable during setup (p2/14); a denial, missing
# profile or persistent convergence failure still stops the gate. Suite cases and writes
# are never retried. The setup budget is the fixture's existing settle budget.
profile_ready() {
  local profile="$1" status query deadline=$((SECONDS + SETTLE_SECONDS)) waited=false
  query="/api/profiles?filter%5Bname%5D%5Beq%5D=$(jq -rn --arg n "$profile" '$n|@uri')"
  while :; do
    status="$(api a "$WORK/profiles" GET "$A_BASE" "$query")"
    if [[ "$status" == 200 ]]; then
      jq -e '.data[0].id | type == "string" and length > 0' "$WORK/profiles" >/dev/null \
        || die "tenant $TENANT_A has no profile $profile"
      if "$waited"; then step "authorization converged for profile $profile"; fi
      return 0
    fi
    if [[ "$status" != 503 ]] || ((SECONDS >= deadline)); then
      die "GET the profile $profile answered $status $(errors_of "$WORK/profiles")"
    fi
    if ! "$waited"; then
      step "waiting for authorization to converge for profile $profile"
      waited=true
    fi
    sleep 1
  done
}

# tenant_user <var prefix> <email> <profile name>: a tenant A user on that profile, with a password.
tenant_user() {
  local prefix="$1" email="$2" profile="$3" status profile_id user_id
  profile_ready "$profile"
  profile_id="$(jq -r '.data[0].id // empty' "$WORK/profiles")"
  [[ -n "$profile_id" ]] || die "tenant $TENANT_A has no profile $profile"
  status="$(api a "$WORK/user" POST "$A_BASE" /api/users "$(jq -cn --arg e "$email" --arg p "$profile_id" \
    '{data: {type: "users", attributes: {email: $e, firstName: "Gate", lastName: "Fixture"},
      relationships: {profileId: {data: {type: "profiles", id: $p}}}}}')")"
  [[ "$status" == 201 ]] || die "creating $email answered $status $(errors_of "$WORK/user")"
  user_id="$(jq -r '.data.id' "$WORK/user")"
  printf -v "${prefix}_PROFILE_ID" '%s' "$profile_id"
  printf -v "${prefix}_USER_ID" '%s' "$user_id"
  printf -v "${prefix}_USERNAME" '%s' "$email"
  printf -v "${prefix}_PASSWORD" '%s' "$(new_password)"
  claim "$A_ISSUER" "$user_id" "${prefix}_PASSWORD"
}

# --- 0. the module services (Phase 4) ----------------------------------------------------------

# wait_ready <seconds> <url>…: every URL answers 200 before the deadline, else names the first
# that does not and what it last answered.
wait_ready() {
  local deadline=$((SECONDS + $1)) url status
  shift
  for url in "$@"; do
    while :; do
      status="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 5 "$url" 2>/dev/null)" || status="no answer"
      [[ "$status" != 200 ]] || break
      ((SECONDS < deadline)) || die "$url is not ready (last answer: $status): is its module service up?"
      sleep 2
    done
  done
}
if ((KN_PHASE >= 4)); then
  module_default="http://kn-module-stub:8081/livez http://kn-billing:8081/livez"
  ((KN_PHASE < 6)) || module_default+=" http://kn-alerting:8081/livez http://kn-alerting-previous:8081/livez http://kn-support:8081/livez http://kn-campaigns:8081/livez"
  read -r -a module_ready <<<"${KN_GATE_MODULE_READY-$module_default}"
  ready_seconds="${KN_GATE_MODULE_READY_SECONDS:-120}"
  [[ "$ready_seconds" =~ ^[0-9]+$ ]] || die "KN_GATE_MODULE_READY_SECONDS must be a number of seconds"
  step "the module services' readiness: ${module_ready[*]-}"
  wait_ready "$ready_seconds" ${module_ready[@]+"${module_ready[@]}"}
fi

if ((KN_PHASE >= 5)); then
  # Spec p5/23 C7: the Phase 5 stand-ins answer before any fixture. kn-mcp's and kn-observability's
  # probe listener serves kn-service's health, not kn-module's /livez (spec §9, PR 1).
  stand_ins="http://keycloak:9000/health/ready http://lgtm:3200/ready http://lgtm:3100/ready http://lgtm:9090/-/ready"
  if [[ "$KN_GATE_TOPOLOGY" == split ]]; then
    stand_ins+=" http://kn-mcp:8081/actuator/health/liveness http://kn-observability:8081/actuator/health/liveness"
  fi
  read -r -a stand_in_ready <<<"${KN_GATE_STAND_IN_READY-$stand_ins}"
  stand_in_seconds="${KN_GATE_STAND_IN_READY_SECONDS:-300}"
  [[ "$stand_in_seconds" =~ ^[0-9]+$ ]] || die "KN_GATE_STAND_IN_READY_SECONDS must be a number of seconds"
  step "the Phase 5 stand-ins' readiness: ${stand_in_ready[*]-}"
  wait_ready "$stand_in_seconds" ${stand_in_ready[@]+"${stand_in_ready[@]}"}
fi

if ((KN_PHASE >= 6)); then
  # Spec p6/04 C17: the store answers, and on split kn-files' probe listener does, before any
  # fixture (the stand-in wait's deadline).
  files_ready="${FILES_STORE_ENDPOINT%/}/minio/health/live"
  [[ "$KN_GATE_TOPOLOGY" != split ]] || files_ready+=" http://kn-files:8081/actuator/health/liveness"
  read -r -a phase6_ready <<<"${KN_GATE_FILES_READY-$files_ready}"
  step "the Phase 6 store's readiness: ${phase6_ready[*]-}"
  wait_ready "${KN_GATE_STAND_IN_READY_SECONDS:-300}" ${phase6_ready[@]+"${phase6_ready[@]}"}
fi

if ((KN_PHASE >= 9)); then
  # Spec p9/14 C4: Pebble's directory and the DNS stand-in's management API answer before any
  # fixture (the stand-in wait's deadline). Any HTTP answer is ready: the stand-in answers its GETs
  # 404, and this is readiness only, so Pebble's test certificate is not checked here (core checks it
  # against Pebble's root, compose/overlays/p9.gate.yaml).
  read -r -a phase9_ready <<<"${KN_GATE_DOMAINS_READY-https://pebble:14000/dir http://dns-stand-in:8055/}"
  step "the Phase 9 stand-ins' readiness: ${phase9_ready[*]-}"
  deadline=$((SECONDS + ${KN_GATE_STAND_IN_READY_SECONDS:-300}))
  for url in ${phase9_ready[@]+"${phase9_ready[@]}"}; do
    until status="$(curl -sS -k -o /dev/null -w '%{http_code}' --max-time 5 "$url" 2>/dev/null)" && [[ "$status" =~ ^[1-5][0-9][0-9]$ ]]; do
      ((SECONDS < deadline)) || die "$url gives no HTTP answer: is the custom domains stand-in up?"
      sleep 2
    done
  done
fi

# --- 1. the platform admin ---------------------------------------------------------------------

step "first access: the platform admin"
first_access PLATFORM
PLATFORM_SLUG="${PLATFORM_ISSUER##*/}"
PLATFORM_BASE="$ORIGIN/$PLATFORM_SLUG"

# --- 2. the stack origin -----------------------------------------------------------------------

step "the stack origin $ORIGIN in the SPA client"
ADMIN_PASSWORD="$PLATFORM_PASSWORD" ADMIN_EMAIL="$PLATFORM_USERNAME" TENANT_SLUG="$PLATFORM_SLUG" \
  STACK_ORIGIN="$ORIGIN" ISSUER="$PLATFORM_ISSUER" SETTLE_SECONDS="$SETTLE_SECONDS" KN_PHASE="$KN_PHASE" \
  "$KN_GATE_STACK_ORIGIN" >/dev/null 2>"$WORK/stack-origin.err" \
  || die "stack-origin.sh: $(tail -n 1 "$WORK/stack-origin.err")"

# --- 3. tenants A and B ------------------------------------------------------------------------

step "first access: tenants $TENANT_A and $TENANT_B"
first_access A "$TENANT_A"
first_access B "$TENANT_B"
C_ISSUER='' C_USERNAME='' C_PASSWORD=''
if [[ "$KN_PHASE" != 1 ]]; then
  step "first access: tenant $TENANT_C (empty)"
  first_access C "$TENANT_C"
fi
GIT_ISSUER='' GIT_USERNAME='' GIT_PASSWORD=''
if ((KN_PHASE >= 3)); then
  step "first access: tenant $TENANT_GIT (the git connector's)"
  first_access GIT "$TENANT_GIT"
fi
RELAY_TENANT_ISSUER='' RELAY_TENANT_USERNAME='' RELAY_TENANT_PASSWORD=''
if ((KN_PHASE >= 5)); then
  step "first access: tenant $TENANT_RELAY (the tenant relay's)"
  first_access RELAY_TENANT "$TENANT_RELAY"
fi
A_BASE="$ORIGIN/$TENANT_A"
A_REDIRECT_URI="http://127.0.0.1:53682/$TENANT_A/auth/callback"

# --- 4. platform settings ----------------------------------------------------------------------

step "platform settings: direct login, edge CORS, the gate clients"
token platform "$PLATFORM_ISSUER" "$PLATFORM_USERNAME" PLATFORM_PASSWORD
step "platform authorization readiness"
wait_platform_authorization
put_setting identity.direct-login.enabled true
if [[ "$KN_PHASE" != 1 ]]; then
put_setting notify.smtp.host '"mailpit"'
put_setting notify.smtp.port 1025
put_setting notify.smtp.tls '"none"'
put_setting notify.from.address '"notifications@example.com"'
# Spec p2/11: short coalescing windows, set here, long before any audited attempt of a suite. A
# change applies to windows opened after it.
put_setting identity.audit.coalesce-seconds 10
put_setting edge.audit.coalesce-seconds 10
fi
if ((KN_PHASE >= 6)); then
  # Spec p6/12 §7: generation rates far above a suite's, so a rerun within the hour never meets
  # the defaults; the rate case lowers tenant A's value for its own duration.
  put_setting documents.generate.max-per-user-per-hour 10000
  put_setting documents.generate.max-per-tenant-per-hour 100000
  put_setting documents.generate.max-flow-per-tenant-per-hour 100000
fi
if ((KN_PHASE >= 3)); then
  allow_egress_host "$GITHUB_STAND_IN_HOST"
fi
if ((KN_PHASE >= 4)); then
  allow_egress_host "$MODULE_FIXTURE_HOST"
  # Spec p4/01 C24 (4): acceptance/modules fetches about 45 versions as one tenant in under a
  # minute, past the seeded 30 a minute. Its rate case sets that tenant's own value to 1.
  put_setting modules.fetch.max-per-minute 600
fi
if ((KN_PHASE >= 5)); then
  allow_egress_host "$RELAY_STAND_IN_HOST"
  allow_egress_host "$KEYCLOAK_HOST"
  # Spec p5/13 Annex B: kn-notify fetches the SNS fixture's signing certificate and confirmations.
  allow_egress_host "$SNS_FIXTURE_HOST"
  add_to_list notify.feedback.ses.cert-hosts "$SNS_FIXTURE_HOST"
  add_to_list notify.feedback.ses.cert-subjects "$SNS_FIXTURE_NAME"
fi
if ((KN_PHASE >= 6)); then
  # Spec p6/10 C20: API calls take apis.call.private-hosts only, never net.egress.allowed-hosts.
  add_to_list apis.call.private-hosts "$API_STAND_IN_HOST"
fi
# Spec p8/07 C8, §6: kn-identity fetches a URL client's document from public addresses only, except
# the platform's identity.client-metadata-documents.private-hosts (never net.egress.allowed-hosts).
# A kn-identity before p8/07 does not define the setting (404): nothing is written then.
if ((KN_PHASE >= 5)); then
  status="$(api platform "$WORK/client-docs" GET "$PLATFORM_BASE" /api/admin/settings/identity.client-metadata-documents.private-hosts)"
  if [[ "$status" == 200 ]]; then
    add_to_list identity.client-metadata-documents.private-hosts "$CLIENT_DOCS_HOST"
  elif [[ "$status" == 404 ]]; then
    step "identity.client-metadata-documents.private-hosts is not defined (kn-identity before p8/07): skipped"
  else
    die "GET identity.client-metadata-documents.private-hosts answered $status $(errors_of "$WORK/client-docs")"
  fi
fi
put_setting edge.cors.allowed-origin-patterns "$(jq -cn --arg o "$CORS_ORIGIN" '[$o]')"
status="$(api platform "$WORK/clients" GET "$PLATFORM_BASE" /api/admin/settings/identity.clients)"
[[ "$status" == 200 ]] || die "GET identity.clients answered $status $(errors_of "$WORK/clients")"
clients="$(TOKENS="$TOKEN_CLIENT" EXPIRING="$EXPIRING_CLIENT" CLI="$CLI_CLIENT" CONFIDENTIAL="$CONFIDENTIAL_CLIENT" jq -c '
  .data.attributes.value as $clients
  | ($clients | map(select(.clientId == "kelta-cli")) | first) as $cli
  | if $cli == null then error("identity.clients has no kelta-cli") else . end
  | [$clients[] | select(.clientId != env.TOKENS and .clientId != env.EXPIRING and .clientId != env.CLI
                         and .clientId != env.CONFIDENTIAL)]
    + [$cli + {clientId: env.TOKENS, name: "Gate runner tokens", accessTokenTtlSeconds: 7200, refreshTokens: false},
       $cli + {clientId: env.EXPIRING, name: "Gate expiring tokens", accessTokenTtlSeconds: 60, refreshTokens: false},
       $cli + {clientId: env.CLI, name: "Gate CLI without refresh tokens", refreshTokens: false},
       {clientId: env.CONFIDENTIAL, name: "Gate confidential client", type: "confidential",
        tokenEndpointAuthMethods: ["client_secret_basic"], redirectRule: "exact",
        redirectUris: ["https://client.example.test/callback"], scopes: ["openid"],
        requirePkce: true, accessTokenTtlSeconds: 300, idTokenTtlSeconds: 300}]' "$WORK/clients")" \
  || die "identity.clients has no kelta-cli entry to copy"
if ((KN_PHASE >= 5)); then
  clients="$(OIDF_1="${OIDF_CLIENTS[0]}" OIDF_2="${OIDF_CLIENTS[1]}" SUITE="$OIDF_SUITE" jq -c '
    [.[] | select(.clientId != env.OIDF_1 and .clientId != env.OIDF_2)]
    + ([env.OIDF_1, env.OIDF_2] | to_entries | map({clientId: .value,
        name: "Gate OpenID conformance suite, client \(.key + 1)", type: "confidential",
        tokenEndpointAuthMethods: ["client_secret_basic", "client_secret_post"], redirectRule: "exact",
        redirectUris: ["\(env.SUITE)/test/a/kn-identity/callback"], scopes: ["openid", "profile", "email"],
        requirePkce: false, accessTokenTtlSeconds: 300, idTokenTtlSeconds: 300, refreshTokens: true,
        postLogoutRedirectRule: "exact", postLogoutRedirectUris: ["\(env.SUITE)/test/a/kn-identity/post_logout_redirect"]}))' <<<"$clients")" \
    || die "adding the OpenID conformance clients failed"
fi
put_setting identity.clients "$clients"
wait_authorizes "$A_ISSUER" "$TOKEN_CLIENT" "$A_REDIRECT_URI"
wait_authorizes "$A_ISSUER" "$EXPIRING_CLIENT" "$A_REDIRECT_URI"
wait_authorizes "$A_ISSUER" "$CLI_CLIENT" "$A_REDIRECT_URI"
OIDF_CLIENT_1_ID='' OIDF_CLIENT_1_SECRET='' OIDF_CLIENT_2_ID='' OIDF_CLIENT_2_SECRET=''
if ((KN_PHASE >= 5)); then
  # Each client's secret, set by `kn identity-client-secret` in a one-off kn-bootstrap container
  # (spec p1/09a C16: written only to its --out file, which is copied out and removed with it).
  read -r -a compose_cmd <<<"$KN_GATE_COMPOSE"
  # Random, not $$: stacks on one Docker daemon run this in like containers, with equal pids.
  oidf_run="$(od -An -N6 -tx1 /dev/urandom | tr -d ' \n')"
  for i in 1 2; do
    id="${OIDF_CLIENTS[i - 1]}"
    step "the OpenID conformance client $id: its secret"
    wait_authorizes "$A_ISSUER" "$id" "$OIDF_SUITE/test/a/kn-identity/callback"
    container="kn-gate-oidf-secret-$oidf_run-$i"
    timeout 180 "${compose_cmd[@]}" run --name "$container" --no-deps -T kn-bootstrap \
      identity-client-secret "$id" --out /tmp/kn-gate-oidf-secret </dev/null >"$WORK/oidf-secret.out" 2>&1 \
      || { docker rm -f "$container" >/dev/null 2>&1; tail -n 20 "$WORK/oidf-secret.out" >&2
           die "kn identity-client-secret $id failed"; }
    docker cp "$container:/tmp/kn-gate-oidf-secret" "$WORK/oidf-secret" >/dev/null 2>&1 \
      || { docker rm -f "$container" >/dev/null 2>&1; die "kn identity-client-secret $id wrote no --out file"; }
    docker rm -f "$container" >/dev/null 2>&1 || true
    secret="$(grep -oE '[A-Za-z0-9_-]{43,}' "$WORK/oidf-secret" | head -n 1)"
    rm -f "$WORK/oidf-secret" "$WORK/oidf-secret.out"
    [[ -n "$secret" ]] || die "the --out file of $id holds no secret"
    printf -v "OIDF_CLIENT_${i}_ID" '%s' "$id"
    printf -v "OIDF_CLIENT_${i}_SECRET" '%s' "$secret"
  done
fi
# The platform admin's token is done: its sign-in with the seeded CLI client ends here.
end_grant platform "$PLATFORM_ISSUER" kelta-cli

# --- 5. expired tokens -------------------------------------------------------------------------

step "expired token: tenant $TENANT_A's admin (${EXPIRING_CLIENT})"
token expired-a "$A_ISSUER" "$A_USERNAME" A_PASSWORD "$EXPIRING_CLIENT"
EXPIRED_A_TOKEN="$(access_token expired-a)"
exp_a="$(exp_of "$EXPIRED_A_TOKEN")"
[[ "$exp_a" =~ ^[0-9]+$ ]] || die "the expiring access token has no exp claim"
# The suites want a token that expired more than two minutes ago; 5 s more for clock skew.
EXPIRED_USABLE_AT=$((exp_a + 125))

# --- 6. the body-refresh client ----------------------------------------------------------------

step "the body-refresh client $REFRESH_CLIENT"
out="$(PLATFORM_ISSUER="$PLATFORM_ISSUER" PLATFORM_USERNAME="$PLATFORM_USERNAME" PLATFORM_PASSWORD="$PLATFORM_PASSWORD" \
  PLATFORM_BASE_URL="$PLATFORM_BASE" OIDC_ISSUER="$A_ISSUER" SIGN_IN_CLIENT_ID="$CLI_CLIENT" \
  TEMPLATE_CLIENT_ID=kelta-platform REFRESH_CLIENT_ID="$REFRESH_CLIENT" SETTLE_SECONDS="$SETTLE_SECONDS" \
  "$PLATFORM_DIR/identity-refresh-client.sh" 2>"$WORK/refresh.err")" \
  || die "identity-refresh-client.sh: $(tail -n 1 "$WORK/refresh.err")"
REFRESH_REDIRECT_URI="$(sed -n 's/^OIDC_REFRESH_REDIRECT_URI=//p' <<<"$out")"
[[ -n "$REFRESH_REDIRECT_URI" ]] || die "identity-refresh-client.sh printed no redirect URI"

# --- 7. tenant A's users -----------------------------------------------------------------------

step "tenant $TENANT_A: the admin's username, a member, a user without API_ACCESS, a second admin"
token a "$A_ISSUER" "$A_USERNAME" A_PASSWORD "$TOKEN_CLIENT"
status="$(api a "$WORK/me" GET "$A_BASE" /api/me)"
[[ "$status" == 200 ]] || die "GET /api/me as tenant $TENANT_A's admin answered $status"
a_user_id="$(jq -r '.data.id // empty' "$WORK/me")"
[[ -n "$a_user_id" ]] || die "/api/me holds no principal id"
status="$(api a "$WORK/username" PATCH "$A_BASE" "/api/users/$a_user_id" \
  "$(jq -cn --arg id "$a_user_id" --arg u "$A_LOGIN_NAME" '{data: {type: "users", id: $id, attributes: {username: $u}}}')")"
[[ "$status" == 200 ]] || die "setting the admin's username answered $status $(errors_of "$WORK/username")"
tenant_user MEMBER "$MEMBER_EMAIL" "Standard User"
tenant_user MINIMUM "$MINIMUM_EMAIL" "Minimum Access"
tenant_user SECOND "$SECOND_EMAIL" "System Administrator"
PORTAL_USER_ID='' LIMITED_USERNAME='' LIMITED_PASSWORD=''
if [[ "$KN_PHASE" != 1 ]]; then
  # The limited author of p2/41: the seeded Solution Manager profile, CUSTOMIZE_APPLICATION
  # without MANAGE_USERS (acceptance/ui-runtime LIMITED_AUTHOR_TOKEN).
  tenant_user LIMITED "$LIMITED_EMAIL" "Solution Manager"
  # A PORTAL user on Standard User, with no password: env.sh mints its PAT as tenant A's admin
  # (p2/25 R14, p2/33 R19: there is no browser portal sign-in before Phase 5).
  status="$(api a "$WORK/user" POST "$A_BASE" /api/users "$(jq -cn --arg e "$PORTAL_EMAIL" --arg p "$MEMBER_PROFILE_ID" \
    '{data: {type: "users", attributes: {email: $e, firstName: "Gate", lastName: "Portal", userType: "PORTAL", status: "ACTIVE"},
      relationships: {profileId: {data: {type: "profiles", id: $p}}}}}')")"
  [[ "$status" == 201 ]] || die "creating $PORTAL_EMAIL answered $status $(errors_of "$WORK/user")"
  PORTAL_USER_ID="$(jq -r '.data.id' "$WORK/user")"
fi

# --- 8. the forced-change accounts -------------------------------------------------------------

step "the forced-change accounts"
FORCED_PASSWORD="$(new_password)"
out="$(FORCED_PASSWORD="$FORCED_PASSWORD" ISSUER_BASE="$ISSUER_BASE" DIRECT_LOGIN=1 \
  OIDC_REDIRECT_URI="$A_REDIRECT_URI" node "$HERE/register-secret.mjs" supervise "$PLATFORM_DIR/identity-sessions.sh" 2>"$WORK/forced.err")" \
  || die "identity-sessions.sh: $(grep -m1 '^FAIL' <<<"$out" || tail -n 2 "$WORK/forced.err")"
forced() { sed -n "s/^$1=//p" <<<"$out"; }
FORCED_ISSUER="$(forced FORCED_ISSUER)" FORCED_USERNAME="$(forced FORCED_USERNAME)"
FORCED_REDIRECT_URI="$(forced FORCED_REDIRECT_URI)"
FORCED_LOCKOUT_ISSUER="$(forced FORCED_LOCKOUT_ISSUER)" FORCED_LOCKOUT_USERNAME="$(forced FORCED_LOCKOUT_USERNAME)"
FORCED_LOCKOUT_REDIRECT_URI="$(forced FORCED_LOCKOUT_REDIRECT_URI)"
[[ -n "$FORCED_ISSUER" && -n "$FORCED_LOCKOUT_ISSUER" ]] || die "identity-sessions.sh printed no forced-change accounts"

# --- 9. kn-mcp in tenant A (Phase 5) -----------------------------------------------------------

if ((KN_PHASE >= 5)); then
  step "kn-mcp in tenant $TENANT_A"
  status="$(api a "$WORK/mcp-installs" GET "$A_BASE" "/api/tenant-modules?filter%5BmoduleId%5D=kn-mcp")"
  [[ "$status" == 200 ]] || die "GET tenant $TENANT_A's kn-mcp install answered $status $(errors_of "$WORK/mcp-installs")"
  mcp_install="$(jq -r '[.data[]? | select(.attributes.moduleId == "kn-mcp")][0].id // empty' "$WORK/mcp-installs")"
  mcp_installed="$(jq -r '[.data[]? | select(.attributes.moduleId == "kn-mcp")][0].relationships.moduleVersion.data.id // empty' "$WORK/mcp-installs")"
  status="$(api a "$WORK/mcp-versions" GET "$A_BASE" "/api/module-versions?filter%5BmoduleId%5D=kn-mcp")"
  [[ "$status" == 200 ]] || die "GET the kn-mcp versions answered $status $(errors_of "$WORK/mcp-versions")"
  # The newest listed version (spec p5/16 N20): a stack that already holds an older install is
  # upgraded, so its consent carries the newest grants.
  mcp_version="$(jq -r '[.data[]? | select(.attributes.moduleId == "kn-mcp")]
    | sort_by(.attributes.version | split(".") | map(tonumber? // 0)) | last | .id // empty' "$WORK/mcp-versions")"
  if [[ -n "$mcp_install" && ( -z "$mcp_version" || "$mcp_installed" == "$mcp_version" ) ]]; then
    step "kn-mcp is already installed in tenant $TENANT_A at its newest version"
  else
    [[ -n "$mcp_version" ]] || die "tenant $TENANT_A is offered no kn-mcp version"
    if [[ -n "$mcp_install" ]]; then
      mcp_operation=upgrade
      mcp_relationships="$(jq -cn --arg v "$mcp_version" --arg i "$mcp_install" \
        '{tenantModule: {data: {type: "tenant-modules", id: $i}}, moduleVersion: {data: {type: "module-versions", id: $v}}}')"
    else
      mcp_operation=install
      mcp_relationships="$(jq -cn --arg v "$mcp_version" '{moduleVersion: {data: {type: "module-versions", id: $v}}}')"
    fi
    step "kn-mcp: $mcp_operation in tenant $TENANT_A"
    status="$(api a "$WORK/mcp-plan" POST "$A_BASE" /api/tenant-module-plans \
      "$(jq -cn --arg o "$mcp_operation" --argjson r "$mcp_relationships" '{data: {type: "tenant-module-plans", attributes: {operation: $o}, relationships: $r}}')")"
    [[ "$status" == 200 ]] || die "planning the kn-mcp $mcp_operation answered $status $(errors_of "$WORK/mcp-plan")"
    jq -e '(.data.attributes.blockers // []) | length == 0' "$WORK/mcp-plan" >/dev/null \
      || die "the kn-mcp $mcp_operation plan has blockers: $(jq -c '.data.attributes.blockers' "$WORK/mcp-plan" | head -c 300)"
    mcp_digest="$(jq -r '.data.id // empty' "$WORK/mcp-plan")"
    [[ -n "$mcp_digest" ]] || die "the kn-mcp $mcp_operation plan has no digest"
    status="$(api a "$WORK/mcp-apply" POST "$A_BASE" /api/tenant-module-applies \
      "$(jq -cn --arg o "$mcp_operation" --arg d "$mcp_digest" --argjson r "$mcp_relationships" \
        '{data: {type: "tenant-module-applies", attributes: {operation: $o, planDigest: $d, allowDestructive: false}, relationships: $r}}')")"
    [[ "$status" == 201 || "$status" == 200 ]] || die "applying the kn-mcp $mcp_operation answered $status $(errors_of "$WORK/mcp-apply")"
  fi
fi

# --- 10. the Phase 5 users ----------------------------------------------------------------------

DELEGATE_USERNAME='' DELEGATE_PASSWORD='' SESSION_USERNAME='' SESSION_PASSWORD=''
GRANT_HOLDER_USERNAME='' GRANT_HOLDER_USER_ID='' A_TENANT_ID=''
MCP_SMOKE_USERNAME='' MCP_SMOKE_PASSWORD=''
if ((KN_PHASE >= 5)); then
  step "tenant $TENANT_A: the connected-app delegate, a disposable session user, the grant holder and the MCP smoke user"
  profile_ready "Standard User"
  status="$(api a "$WORK/profile" POST "$A_BASE" /api/profiles "$(jq -cn --arg n "$DELEGATE_PROFILE" \
    '{data: {type: "profiles", attributes: {name: $n, description: "kn-dev gate: MANAGE_CONNECTED_APPS without object grants (spec p5/23 C3)"}}}')")"
  [[ "$status" == 201 ]] || die "creating the profile $DELEGATE_PROFILE answered $status $(errors_of "$WORK/profile")"
  delegate_profile="$(jq -r '.data.id // empty' "$WORK/profile")"
  [[ -n "$delegate_profile" ]] || die "the profile answer holds no id"
  for permission in API_ACCESS MANAGE_CONNECTED_APPS; do
    profile_ready "$DELEGATE_PROFILE"
    status="$(api a "$WORK/grant" POST "$A_BASE" /api/profile-system-permissions "$(jq -cn --arg p "$delegate_profile" --arg n "$permission" \
      '{data: {type: "profile-system-permissions", attributes: {permissionName: $n}, relationships: {profileId: {data: {type: "profiles", id: $p}}}}}')")"
    [[ "$status" == 201 ]] || die "granting $permission to $DELEGATE_PROFILE answered $status $(errors_of "$WORK/grant")"
  done
  tenant_user DELEGATE "$DELEGATE_EMAIL" "$DELEGATE_PROFILE"
  tenant_user SESSION "$SESSION_EMAIL" "Standard User"
  tenant_user GRANT_HOLDER "$GRANT_HOLDER_EMAIL" "Standard User"
  # The MCP smoke's own user, whom that probe deactivates (spec p5/23 C11).
  tenant_user MCP_SMOKE "$MCP_SMOKE_EMAIL" "Standard User"
  # Tenant A's id, as the platform admin reads it (the grant names the grantee's tenant). A token of
  # the gate's own client, which keeps no refresh token.
  token platform5 "$PLATFORM_ISSUER" "$PLATFORM_USERNAME" PLATFORM_PASSWORD "$TOKEN_CLIENT"
  status="$(api platform5 "$WORK/tenants" GET "$PLATFORM_BASE" /api/admin/tenants)"
  [[ "$status" == 200 ]] || die "GET the tenants answered $status $(errors_of "$WORK/tenants")"
  A_TENANT_ID="$(jq -r --arg s "$TENANT_A" '[.data[]? | select(.attributes.slug == $s)][0].id // empty' "$WORK/tenants")"
  [[ -n "$A_TENANT_ID" ]] || die "the platform lists no tenant $TENANT_A"
fi

# --- 11. kn-files' store (Phase 6) -------------------------------------------------------------

if ((KN_PHASE >= 6)); then
  step "kn-files' store: the platform credential $FILES_STORE_CREDENTIAL"
  remember_secret "$FILES_STORE_SECRET_KEY"
  # A token of the gate's own client, which keeps no refresh token (step 4 ended the first one).
  token platform "$PLATFORM_ISSUER" "$PLATFORM_USERNAME" PLATFORM_PASSWORD "$TOKEN_CLIENT"
  status="$(api platform "$WORK/store-credentials" GET "$PLATFORM_BASE" \
    "/api/admin/platform-credentials?filter%5Bname%5D=$FILES_STORE_CREDENTIAL")"
  [[ "$status" == 200 ]] || die "GET the platform credential $FILES_STORE_CREDENTIAL answered $status $(errors_of "$WORK/store-credentials")"
  store_credential="$(jq -r --arg n "$FILES_STORE_CREDENTIAL" '[.data[]? | select(.attributes.name == $n)][0].id // empty' \
    "$WORK/store-credentials")"
  # The secret reaches jq in its environment and curl on stdin (api), never an argument.
  if [[ -n "$store_credential" ]]; then
    status="$(api platform "$WORK/store-credential" PATCH "$PLATFORM_BASE" "/api/admin/platform-credentials/$store_credential" \
      "$(ID="$store_credential" KEY="$FILES_STORE_ACCESS_KEY" SECRET="$FILES_STORE_SECRET_KEY" jq -cn \
        '{data: {type: "platform-credentials", id: env.ID,
          attributes: {properties: {accessKeyId: env.KEY}, secret: {secretAccessKey: env.SECRET}}}}')")"
    [[ "$status" == 200 ]] || die "PATCH the platform credential $FILES_STORE_CREDENTIAL answered $status $(errors_of "$WORK/store-credential")"
  else
    status="$(api platform "$WORK/store-credential" POST "$PLATFORM_BASE" /api/admin/platform-credentials \
      "$(NAME="$FILES_STORE_CREDENTIAL" KEY="$FILES_STORE_ACCESS_KEY" SECRET="$FILES_STORE_SECRET_KEY" jq -cn \
        '{data: {type: "platform-credentials", attributes: {name: env.NAME, credentialType: "kn-files-s3-access-key",
          description: "kn-dev test stack: the MinIO key of compose/minio.yaml (spec p6/04 C17)",
          properties: {accessKeyId: env.KEY}, secret: {secretAccessKey: env.SECRET}}}}')")"
    [[ "$status" == 201 ]] || die "POST the platform credential $FILES_STORE_CREDENTIAL answered $status $(errors_of "$WORK/store-credential")"
  fi
  rm -f "$WORK/store-credential" "$WORK/store-credential.h"
  put_setting files.store.bucket "$(jq -cn --arg v "$FILES_STORE_BUCKET" '$v')"
  put_setting files.store.region "$(jq -cn --arg v "$FILES_STORE_REGION" '$v')"
  put_setting files.store.path-style true
  put_setting files.store.credential "$(jq -cn --arg v "$FILES_STORE_CREDENTIAL" '$v')"
  put_setting files.store.public-endpoint "$(jq -cn --arg v "$FILES_STORE_PUBLIC_ENDPOINT" '$v')"
  put_setting files.store.endpoint "$(jq -cn --arg v "$FILES_STORE_ENDPOINT" '$v')"
  [[ "$FILES_STORE_PUBLIC_ENDPOINT" =~ ^(https?://[^/]+) ]] || die "the store's public endpoint $FILES_STORE_PUBLIC_ENDPOINT has no origin"
  store_origin="${BASH_REMATCH[1]}"
  if [[ "$store_origin" == https://* ]]; then
    add_to_list edge.connect-origins "$store_origin"
  else
    step "edge.connect-origins takes https origins only: the store's $store_origin is left out"
  fi

  step "tenant $TENANT_A: $FILES_SWEEP_JOB every minute"
  status="$(api a "$WORK/sweep" GET "$A_BASE" "/api/scheduled-jobs?filter%5Bname%5D=$FILES_SWEEP_JOB")"
  [[ "$status" == 200 ]] || die "GET tenant $TENANT_A's $FILES_SWEEP_JOB answered $status $(errors_of "$WORK/sweep")"
  sweep_id="$(jq -r --arg n "$FILES_SWEEP_JOB" '[.data[]? | select(.attributes.name == $n)][0].id // empty' "$WORK/sweep")"
  [[ -n "$sweep_id" ]] || die "tenant $TENANT_A has no scheduled job $FILES_SWEEP_JOB: is kn-files' package seeded?"
  if jq -e '[.data[]? | select(.attributes.cron == "* * * * *" and .attributes.active == true)] | length > 0' "$WORK/sweep" >/dev/null; then
    step "$FILES_SWEEP_JOB already runs every minute in tenant $TENANT_A"
  else
    status="$(api a "$WORK/sweep-set" PATCH "$A_BASE" "/api/scheduled-jobs/$sweep_id" \
      "$(jq -cn --arg id "$sweep_id" '{data: {type: "scheduled-jobs", id: $id, attributes: {cron: "* * * * *", active: true}}}')")"
    [[ "$status" == 200 ]] || die "PATCH tenant $TENANT_A's $FILES_SWEEP_JOB answered $status $(errors_of "$WORK/sweep-set")"
  fi
fi

# --- 12. a retired module version (Phase 4) ---------------------------------------------------

RETIRED_MODULE_VERSION_ID=''
if ((KN_PHASE >= 4)); then
  step "tenant $TENANT_A: the retired module version $RETIRED_MODULE $RETIRED_MODULE_VERSION"
  # The row core-modules' tenant store keeps (`tenant_module_version`, its files and blobs, as
  # `store::tenant::insert` writes them in fetch order: manifest, package, UI manifest), for a
  # manifest from before spec p4/16. Blobs are content-addressed and the version is unique by
  # (tenant, module, version), so a rerun writes nothing and answers the row it finds.
  RETIRED_MODULE_VERSION_ID="$(PGUSER="$ADMIN_USER" PGPASSWORD="$ADMIN_PASSWORD" timeout "$HTTP_TIMEOUT" \
    psql -X -q -A -t -v ON_ERROR_STOP=1 -v slug="$TENANT_A" -v module="$RETIRED_MODULE" \
      -v version="$RETIRED_MODULE_VERSION" -v url="https://$MODULE_FIXTURE_HOST/gate/$RETIRED_MODULE/kn-module.json" \
      2>"$WORK/retired.err" <<'SQL'
BEGIN;
SELECT id AS tenant FROM public.tenant WHERE slug = :'slug' \gset
SELECT p AS package, encode(sha256(convert_to(p, 'UTF8')), 'hex') AS package_sha,
       u AS ui, encode(sha256(convert_to(u, 'UTF8')), 'hex') AS ui_sha
  FROM (SELECT jsonb_build_object('formatVersion', 1, 'files', jsonb_build_array(jsonb_build_object(
                 'path', 'package.json',
                 'content', jsonb_build_object('formatVersion', 1, 'id', :'module', 'settingNamespaces', '[]'::jsonb)::text || E'\n')))::text AS p,
               jsonb_build_object('name', :'module', 'exposes', '{}'::jsonb, 'files', '{}'::jsonb, 'shared', '{}'::jsonb)::text AS u) AS s \gset
SELECT m AS manifest, encode(sha256(convert_to(m, 'UTF8')), 'hex') AS manifest_sha
  FROM (SELECT jsonb_build_object('protocolVersion', 2, 'id', :'module', 'version', :'version',
                 'name', 'Gate retired UI version', 'description', 'A version stored before spec p4/16 retired module UI code.',
                 'tier', 'tenant',
                 'package', jsonb_build_object('path', 'kn-package.json', 'sha256', :'package_sha'),
                 'ui', jsonb_build_object('manifest', jsonb_build_object('path', 'ui/ui-manifest.json', 'sha256', :'ui_sha')))::text AS m) AS s \gset
CREATE TEMP TABLE retired_file ON COMMIT DROP AS
  SELECT ordinal, kind, path, content, encode(sha256(content), 'hex') AS sha256, octet_length(content)::bigint AS bytes
    FROM (VALUES (0, 'manifest', 'kn-module.json', convert_to(:'manifest', 'UTF8')),
                 (1, 'package', 'kn-package.json', convert_to(:'package', 'UTF8')),
                 (2, 'ui-manifest', 'ui/ui-manifest.json', convert_to(:'ui', 'UTF8'))) AS f (ordinal, kind, path, content);
INSERT INTO public.tenant_module_blob (tenant_id, sha256, content, bytes)
  SELECT :'tenant', sha256, content, bytes FROM retired_file ON CONFLICT (tenant_id, sha256) DO NOTHING;
WITH stored AS (
  INSERT INTO public.tenant_module_version (id, tenant_id, module_id, version, tier, url, base_url, name, description,
      author, manifest, manifest_sha256, package_sha256, ui_sha256, bytes)
    SELECT gen_random_uuid(), :'tenant', :'module', :'version', 'tenant', :'url', NULL, m->>'name', m->>'description',
           NULL, m, :'manifest_sha', :'package_sha', :'ui_sha', (SELECT sum(bytes) FROM retired_file)
      FROM (SELECT (:'manifest')::jsonb AS m) AS s
    ON CONFLICT (tenant_id, module_id, version) DO NOTHING
    RETURNING id)
INSERT INTO public.tenant_module_version_file (tenant_id, version_id, ordinal, kind, path, sha256, bytes)
  SELECT :'tenant', stored.id, f.ordinal, f.kind, f.path, f.sha256, f.bytes FROM stored CROSS JOIN retired_file AS f;
SELECT id FROM public.tenant_module_version
  WHERE tenant_id = :'tenant' AND module_id = :'module' AND version = :'version' AND manifest ? 'ui';
COMMIT;
SQL
  )" || die "storing the retired module version failed: $(grep -m1 -E 'ERROR|FATAL|no rows' "$WORK/retired.err" || tail -n 1 "$WORK/retired.err")"
  [[ "$RETIRED_MODULE_VERSION_ID" =~ ^[0-9a-f-]{36}$ ]] \
    || die "tenant $TENANT_A holds $RETIRED_MODULE $RETIRED_MODULE_VERSION without a ui member: delete that row and run fixtures again"
fi

# --- 13. custom domains and tenant A's room (Phase 9) -----------------------------------------

# Spec p9/14 C4 (spec p9/10 §8, the org-tree suite's README → headroom): the platform's custom
# domains settings point at the stack's DNS stand-in for proofs and its Pebble for certificates,
# and a takeover confirms within a few seconds; Pebble's address is private, so it is listed in
# net.egress.allowed-hosts. Tenant A's own domain quotas are null (unlimited) and its node quotas
# leave the suite's room (checkHeadroom: 20 more nodes, depth 3). Every write is the platform
# admin's, through the platform API; the gate tree itself is built by the cases (spec D3).
if ((KN_PHASE >= 9)); then
  # A token of the gate's own client, which keeps no refresh token (step 4 ended the first one).
  token platform "$PLATFORM_ISSUER" "$PLATFORM_USERNAME" PLATFORM_PASSWORD "$TOKEN_CLIENT"
  step "custom domains: the DNS stand-in and Pebble"
  allow_egress_host "$PEBBLE_HOST"
  put_setting domains.dns.resolvers "$(jq -cn --arg r "$DNS_STAND_IN_RESOLVER" '[$r]')"
  put_setting domains.acme.directory-url "$(jq -cn --arg u "https://$PEBBLE_HOST/dir" '$u')"
  put_setting domains.acme.terms-of-service-agreed true
  put_setting domains.takeover.confirm-seconds 5
  step "tenant $TENANT_A's quotas: unlimited domains, room for the org tree"
  for pair in quota.max-custom-domains=null quota.custom-domain-adds-per-day=null quota.max-email-domains=null \
      quota.email-domain-adds-per-day=null quota.max-org-nodes=1000 quota.max-tree-depth=8; do
    put_tenant_setting "$A_TENANT_ID" "${pair%%=*}" "${pair#*=}"
  done
fi

# --- the file ----------------------------------------------------------------------------------

step "writing $KN_GATE_SECRETS"
# Phase 3's (and Phase 4's and 5's) names join the file only from that phase, so an earlier phase's file is what it was.
later=()
((KN_PHASE < 3)) || later+=(TENANT_GIT GIT_ISSUER GIT_USERNAME GIT_PASSWORD)
((KN_PHASE < 4)) || later+=(RETIRED_MODULE_VERSION_ID)
((KN_PHASE < 5)) || later+=(TENANT_RELAY RELAY_TENANT_ISSUER RELAY_TENANT_USERNAME RELAY_TENANT_PASSWORD)
((KN_PHASE < 5)) || later+=(DELEGATE_USERNAME DELEGATE_PASSWORD SESSION_USERNAME SESSION_PASSWORD
  GRANT_HOLDER_USERNAME GRANT_HOLDER_USER_ID A_TENANT_ID MCP_SMOKE_USERNAME MCP_SMOKE_PASSWORD
  OIDF_CLIENT_1_ID OIDF_CLIENT_1_SECRET OIDF_CLIENT_2_ID OIDF_CLIENT_2_SECRET)
{
  echo "# acceptance/gate/fixtures.sh, $(date -u +%Y-%m-%dT%H:%M:%SZ). Secret: never print, upload or copy it."
  for name in TOPOLOGY ORIGIN ISSUER_BASE COMPOSE NATS_URL CORS_ORIGIN \
    PG_HOST PG_PORT PG_DATABASE PG_USER PG_PASSWORD \
    TOKEN_CLIENT EXPIRING_CLIENT CLI_CLIENT CONFIDENTIAL_CLIENT REFRESH_CLIENT REFRESH_REDIRECT_URI \
    PLATFORM_SLUG PLATFORM_ISSUER PLATFORM_USERNAME PLATFORM_PASSWORD \
    TENANT_A A_ISSUER A_USERNAME A_PASSWORD A_LOGIN_NAME A_REDIRECT_URI \
    TENANT_B B_ISSUER B_USERNAME B_PASSWORD \
    TENANT_C C_ISSUER C_USERNAME C_PASSWORD MEMBER_PROFILE_ID MINIMUM_PROFILE_ID MEMBER_USER_ID PORTAL_USER_ID LIMITED_USERNAME LIMITED_PASSWORD \
    MEMBER_USERNAME MEMBER_PASSWORD MINIMUM_USERNAME MINIMUM_PASSWORD SECOND_USERNAME SECOND_PASSWORD \
    FORCED_PASSWORD FORCED_ISSUER FORCED_USERNAME FORCED_REDIRECT_URI \
    FORCED_LOCKOUT_ISSUER FORCED_LOCKOUT_USERNAME FORCED_LOCKOUT_REDIRECT_URI \
    EXPIRED_A_TOKEN EXPIRED_USABLE_AT ${later[@]+"${later[@]}"}; do
    case "$name" in
      TOPOLOGY) value="$KN_GATE_TOPOLOGY" ;;
      COMPOSE) value="$KN_GATE_COMPOSE" ;;
      PG_HOST) value="$PGHOST" ;;
      PG_PORT) value="$PGPORT" ;;
      PG_DATABASE) value="$PGDATABASE" ;;
      PG_USER) value="$ADMIN_USER" ;;
      PG_PASSWORD) value="$ADMIN_PASSWORD" ;;
      *) value="${!name}" ;;
    esac
    printf 'GATE_%s=%q\n' "$name" "$value"
  done
} >"$WORK/secrets"
chmod 600 "$WORK/secrets"
mv "$WORK/secrets" "$KN_GATE_SECRETS"
step "done"
FINISHED=1
