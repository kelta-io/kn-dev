#!/usr/bin/env bash
# The stack origin in the shell's sign-in client (spec p1/11 X4): a setup step of the dev stack
# (compose.yaml) and the test stack (compose/overlays/test.yaml), run once per stack.
#
# The shipped seed lists only Vite's dev origin, http://localhost:5173, in the SPA client's
# `redirectUris` and in `identity.cors.allowed-origins` (spec p1/09a → Clients), so the shell
# that the edge serves on the stack's own origin cannot sign in until that origin is added. This
# script adds it as an operator would, through core's settings API:
#
#   1. Signs the platform admin in with the CLI client (code flow and PKCE, as a native app does:
#      authorize, the sign-in form, the code, the tokens). When the admin's password must be
#      changed at this first sign-in (the dev stack's `KN_DEV_ADMIN_PASSWORD`, spec p1/09b →
#      Forced change at sign-in), NEW_PASSWORD answers the change form; without it the script
#      stops and says so.
#   2. Adds "<STACK_ORIGIN>/auth/callback" to the SPA client's `redirectUris` (its redirect rule
#      `origin-tenant-callback` takes the origin and adds `/<slug>/auth/callback`) and writes
#      `identity.clients` as the platform value.
#   3. Adds STACK_ORIGIN to `identity.cors.allowed-origins` and writes it as the platform value.
#   4. Waits until kn-identity's authorize endpoint accepts the SPA client with a callback on
#      STACK_ORIGIN. One write is enough: core broadcasts it after the commit, and kn-identity
#      reads the layers back from core's database (kn-core v0.19.0, spec p1/04 §9 item 14).
#
# A value that already holds the origin is not written, so a rerun changes nothing. Nothing is
# printed on stdout. It never prints a password or a token: they reach curl on stdin or in a
# header file in a private temporary directory.
#
# Environment:
#   ADMIN_PASSWORD   required. The platform admin's password. Read from the environment only.
#   NEW_PASSWORD     the admin's new password, when the sign-in asks for a change (at least 15
#                    characters, not the email). Read from the environment only.
#   ADMIN_EMAIL      the platform admin (default KN_DEV_ADMIN_EMAIL, else admin@example.test:
#                    compose.yaml's bootstrap admin, whom the first bootstrap made platform admin).
#   TENANT_SLUG      the admin's tenant (default KN_DEV_TENANT_SLUG, else dev).
#   STACK_ORIGIN     the stack's origin (default http://localhost:${KN_DEV_HTTP_PORT:-8080}).
#   API_ORIGIN       where the settings API answers (default STACK_ORIGIN). scripts/dev-native.sh sets
#                    it when it adds the origin of a Vite server that is not up yet.
#   ISSUER           the admin's tenant issuer (default "$STACK_ORIGIN/auth/$TENANT_SLUG").
#   SPA_CLIENT_ID    the shell's client (default kelta-platform, the seeded SPA client).
#   CLI_CLIENT_ID    the client to sign in with (default kelta-cli, the seeded CLI client).
#   SETTLE_SECONDS   how long the writes may take to reach kn-identity (default 30).
#   HTTP_TIMEOUT     seconds per request (default 30).
#   KN_PHASE         the stack's phase (default 1); each phase keeps every earlier phase's
#                    values. 2: the disposable Mailpit sink in the notify.* values. 3: on a Phase 3
#                    test stack, `github-stand-in:443` in net.egress.allowed-hosts, so kn-core
#                    reaches the GitHub stand-in (compose/github-stand-in.yaml, spec p3/15 C18).
#                    4: `module-fixture:8443` there too, so kn-core fetches module versions from
#                    the module fixture (compose/overlays/p4.test.yaml, spec p4/01 C24).
#                    5: `mailpit-relay:587` there too, so kn-notify reaches the tenant relay
#                    stand-in (compose/mailpit-relay.yaml, spec p5/12), `sns-fixture:8444`
#                    there and in notify.feedback.ses.cert-hosts, with `sns-fixture` in
#                    notify.feedback.ses.cert-subjects: the SNS fixture (spec p5/13 Annex B),
#                    and `keycloak:8443` in net.egress.allowed-hosts, so core's discovery and
#                    kn-identity's federation calls reach the test IdP (compose/keycloak.yaml,
#                    spec p5/06), and the telemetry backends' URLs `observability.traces.query-url`
#                    (http://lgtm:3200), `observability.logs.query-url` (http://lgtm:3100) and
#                    `observability.metrics.query-url` (http://lgtm:9090) (compose/lgtm.yaml,
#                    spec p5/17 C32, p5/18 C19).
#                    6: `api.stand-in.test:443` in apis.call.private-hosts (not in
#                    net.egress.allowed-hosts), so a tenant's API calls reach the echo API of the
#                    GitHub stand-in (compose/overlays/p6.test.yaml, spec p6/10 C20).
#                    From 5, when kn-identity defines it (spec p8/07 C8):
#                    `client-docs.test:443` in identity.client-metadata-documents.private-hosts
#                    (not in net.egress.allowed-hosts), so kn-identity fetches the URL clients'
#                    documents from the client document host (compose/overlays/p8.test.yaml).
#                    11: 1000 in reports.files.max-per-user-per-hour (spec p11/05 R19).
#   KN_DOMAINS       1 on a stack with the custom domains overlay (compose/overlays/domains.yaml,
#                    kn-dev spec p9/10 §6): domains.dns.resolvers to its DNS stand-in
#                    (10.254.53.53:8053), domains.acme.directory-url to its Pebble
#                    (https://pebble:14000/dir), domains.acme.terms-of-service-agreed true,
#                    domains.takeover.confirm-seconds 5, `pebble:14000` in
#                    net.egress.allowed-hosts, and TENANT_SLUG's own quota.max-custom-domains and
#                    quota.custom-domain-adds-per-day null (unlimited), the room
#                    acceptance/org-tree's domains.spec.ts asks for. Any phase.
#   KN_CONNECTORS    1 on a stack with the vendor stand-in overlay (compose/overlays/connectors.yaml,
#                    kn-dev spec p10/16 R36): `vendor.stand-in.test:443` in
#                    net.egress.allowed-hosts (the token endpoint and the credential test) and in
#                    apis.call.private-hosts (an api-backed connector's calls), so a tenant that
#                    approves the host reaches the stand-in. Any phase.
#
#   KN_LLM_STAND_IN 1 on the LLM provider test overlay (p10/12 R38): add its host to both
#                    net.egress.allowed-hosts and apis.call.private-hosts.
#
# Needs bash 3.2+, curl, jq, openssl, sed.
set -euo pipefail

ADMIN_EMAIL="${ADMIN_EMAIL:-${KN_DEV_ADMIN_EMAIL:-admin@example.test}}"
TENANT_SLUG="${TENANT_SLUG:-${KN_DEV_TENANT_SLUG:-dev}}"
STACK_ORIGIN="${STACK_ORIGIN:-http://localhost:${KN_DEV_HTTP_PORT:-8080}}"
STACK_ORIGIN="${STACK_ORIGIN%/}"
ISSUER="${ISSUER:-$STACK_ORIGIN/auth/$TENANT_SLUG}"
ISSUER="${ISSUER%/}"
SPA_CLIENT_ID="${SPA_CLIENT_ID:-kelta-platform}"
CLI_CLIENT_ID="${CLI_CLIENT_ID:-kelta-cli}"
SETTLE_SECONDS="${SETTLE_SECONDS:-30}"
HTTP_TIMEOUT="${HTTP_TIMEOUT:-30}"

die() { printf 'stack-origin: %s\n' "$1" >&2; exit 1; }
say() { printf 'stack-origin: %s\n' "$1" >&2; }
KN_PHASE="${KN_PHASE:-1}"
[[ "$KN_PHASE" =~ ^[1-9][0-9]*$ ]] || die "KN_PHASE must be a positive phase number"

[[ -n "${ADMIN_PASSWORD:-}" ]] || die "set ADMIN_PASSWORD: the platform admin's password"
[[ "$STACK_ORIGIN" =~ ^https?://[^/?#*@]+$ ]] || die "STACK_ORIGIN '$STACK_ORIGIN' is not an origin"
[[ "$ISSUER" =~ ^(https?://[^/]+)(/.*)?/([a-z0-9][a-z0-9-]*[a-z0-9])$ ]] || die "ISSUER '$ISSUER' is not a tenant issuer"
issuer_origin="${BASH_REMATCH[1]}"
api_base="${API_ORIGIN:-$STACK_ORIGIN}/$TENANT_SLUG"
cli_redirect="http://127.0.0.1:53682/$TENANT_SLUG/auth/callback"
spa_redirect_uri="$STACK_ORIGIN/auth/callback"
spa_callback="$STACK_ORIGIN/$TENANT_SLUG/auth/callback"

WORK="$(mktemp -d)"
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
trap 'rc=$?; rm -rf "$WORK"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT

# absolute <location>: a Location header on the issuer's origin.
absolute() {
  if [[ "$1" == /* ]]; then printf '%s%s' "$issuer_origin" "$1"; else printf '%s' "$1"; fi
}

# query_param <url> <name>: one query parameter, percent-decoded.
query_param() {
  local value
  value="$(printf '%s' "$1" | sed -n "s/.*[?&]$2=\([^&#]*\).*/\1/p" | head -n 1)"
  value="${value//+/ }"
  printf '%b' "${value//%/\\x}"
}

# The HTML entities kn-identity's templates escape in an attribute (minijinja: & < > " ' /).
decode_entities() {
  sed -e 's/&#x2[fF];/\//g; s/&#47;/\//g; s/&quot;/"/g; s/&#x27;/'"'"'/g; s/&#39;/'"'"'/g' \
    -e 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g'
}

# http <out> <method> <url> [curl args…]: the status; the body in <out>, headers in <out>.h.
http() {
  local out="$1" method="$2" url="$3"
  shift 3
  curl -sS -o "$out" -D "$out.h" -w '%{http_code}' --max-time "$HTTP_TIMEOUT" -X "$method" "$@" "$url"
}

header() { sed -n "s/^$2: *//Ip" "$1.h" | tr -d '\r' | tail -n 1; }

# end_grant: the sign-in's token answer held a refresh token, which this script does not keep
# (the seeded CLI client has refresh tokens from Phase 5, spec p5/19 C11). On exit, revoke the
# grant at the discovery document's revocation_endpoint (RFC 7009), so no unused refresh family
# outlives the script (spec p5/19 C12). The token reaches curl on stdin. A failure is reported on
# stderr and never changes the exit status.
end_grant() {
  local endpoint answer
  [[ -s "$WORK/refresh" ]] || return 0
  answer="$(http "$WORK/discovery" GET "$ISSUER/.well-known/openid-configuration" -H 'Accept: application/json')" || answer=failed
  endpoint="$(jq -r '.revocation_endpoint // empty' "$WORK/discovery" 2>/dev/null)" || endpoint=''
  if [[ "$answer" != 200 || -z "$endpoint" ]]; then
    say "the sign-in's grant was not revoked: discovery answered $answer with no revocation_endpoint"
    return 0
  fi
  answer="$(CLIENT="$CLI_CLIENT_ID" jq -rnj --rawfile refresh "$WORK/refresh" \
      '"token=\($refresh|@uri)&token_type_hint=refresh_token&client_id=\(env.CLIENT|@uri)"' \
    | http "$WORK/revoked" POST "$endpoint" -H 'Content-Type: application/x-www-form-urlencoded' --data-binary @-)" \
    || answer=failed
  [[ "$answer" == 200 ]] || say "the sign-in's grant was not revoked: the revocation endpoint answered $answer"
}
trap 'rc=$?; end_grant || true; rm -rf "$WORK"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT
title_of() { sed -n 's/.*<title>\([^<]*\)<\/title>.*/\1/p' "$1" | head -n 1; }
action_of() { sed -n 's/.*<form method="post" action="\([^"]*\)".*/\1/p' "$1" | head -n 1 | decode_entities; }
# Every hidden field of a form page, as JSON, as the browser posts them.
hidden_of() {
  sed -n 's/.*<input type="hidden" name="\([^"]*\)" value="\([^"]*\)".*/\1\t\2/p' "$1" | decode_entities \
    | jq -Rnc '[inputs | split("\t") | {(.[0]): .[1]}] | add // {}'
}
# post_form <out> <url> <json>: posts a JSON object as a form, with the issuer's Origin.
post_form() {
  local out="$1" url="$2" json="$3"
  FORM="$json" jq -rnj 'env.FORM | fromjson | to_entries | map("\(.key|@uri)=\(.value|@uri)") | join("&")' \
    | http "$out" POST "$url" "${jar[@]}" -H 'Accept: text/html' \
        -H 'Content-Type: application/x-www-form-urlencoded' -H "Origin: $issuer_origin" --data-binary @-
}

# PKCE (RFC 7636 S256): 32 random bytes, base64url.
b64url() { base64 -w0 | tr '+/' '-_' | tr -d '='; }
verifier="$(head -c 32 /dev/urandom | b64url)"
challenge="$(printf '%s' "$verifier" | openssl dgst -sha256 -binary | b64url)"
state="$(head -c 16 /dev/urandom | b64url)"
authorize_query() {
  CLIENT="$1" REDIRECT="$2" CHALLENGE="$challenge" STATE="$state" jq -rnj '
    [["response_type","code"],["client_id",env.CLIENT],["redirect_uri",env.REDIRECT],
     ["scope","openid profile email"],["state",env.STATE],["nonce",env.STATE],
     ["code_challenge",env.CHALLENGE],["code_challenge_method","S256"]]
    | map("\(.[0])=\(.[1]|@uri)") | join("&")'
}
jar=(-b "$WORK/jar" -c "$WORK/jar")
: >"$WORK/jar"

# 1. The platform admin's access token.
status="$(http "$WORK/authorize" GET "$ISSUER/oauth2/authorize?$(authorize_query "$CLI_CLIENT_ID" "$cli_redirect")" "${jar[@]}")"
[[ "$status" == 302 ]] || die "authorize with $CLI_CLIENT_ID answered $status at $ISSUER (is the stack up?)"
status="$(http "$WORK/login" GET "$(absolute "$(header "$WORK/authorize" location)")" "${jar[@]}" -H 'Accept: text/html')"
[[ "$status" == 200 ]] || die "GET the sign-in page answered $status"
grep -q 'name="password"' "$WORK/login" || die "the sign-in page has no password field"
status="$(post_form "$WORK/signed-in" "$(absolute "$(action_of "$WORK/login")")" \
  "$(HIDDEN="$(hidden_of "$WORK/login")" USERNAME="$ADMIN_EMAIL" PASSWORD="$ADMIN_PASSWORD" \
     jq -nc '(env.HIDDEN | fromjson) + {username: env.USERNAME, password: env.PASSWORD}')")"
if [[ "$status" == 200 ]] && grep -q 'name="currentPassword"' "$WORK/signed-in"; then
  # The forced change at sign-in: the new password continues the sign-in.
  [[ -n "${NEW_PASSWORD:-}" ]] \
    || die "$ADMIN_EMAIL must change the password at this first sign-in: set NEW_PASSWORD, or give first access by claim link"
  status="$(post_form "$WORK/changed" "$(absolute "$(action_of "$WORK/signed-in")")" \
    "$(HIDDEN="$(hidden_of "$WORK/signed-in")" CURRENT="$ADMIN_PASSWORD" NEW="$NEW_PASSWORD" \
       jq -nc '(env.HIDDEN | fromjson) + {currentPassword: env.CURRENT, newPassword: env.NEW, confirmPassword: env.NEW}')")"
  mv "$WORK/changed" "$WORK/signed-in"
  mv "$WORK/changed.h" "$WORK/signed-in.h"
  [[ "$status" == 303 ]] && say "$ADMIN_EMAIL changed the password (NEW_PASSWORD from now on)"
fi
callback="$(header "$WORK/signed-in" location)"
if [[ "$status" != 303 || "$callback" != "$cli_redirect"* ]]; then
  errors="$(grep -o '<li>[^<]*</li>' "$WORK/signed-in" | sed 's/<[^>]*>//g' | tr '\n' ';' || true)"
  die "signing $ADMIN_EMAIL in answered $status \"$(title_of "$WORK/signed-in")\"${errors:+ ($errors)}"
fi
[[ "$(query_param "$callback" state)" == "$state" ]] || die "the callback's state is not the request's"
code="$(query_param "$callback" code)"
[[ -n "$code" ]] || die "the callback carries no code ($(query_param "$callback" error))"
status="$(CODE="$code" REDIRECT="$cli_redirect" CLIENT="$CLI_CLIENT_ID" VERIFIER="$verifier" jq -rnj '
    [["grant_type","authorization_code"],["code",env.CODE],["redirect_uri",env.REDIRECT],
     ["client_id",env.CLIENT],["code_verifier",env.VERIFIER]] | map("\(.[0])=\(.[1]|@uri)") | join("&")' \
  | http "$WORK/tokens" POST "$ISSUER/oauth2/token" -H 'Accept: application/json' \
      -H 'Content-Type: application/x-www-form-urlencoded' --data-binary @-)"
[[ "$status" == 200 ]] || die "the token request answered $status ($(jq -r '.error // empty' "$WORK/tokens" 2>/dev/null))"
jq -rj '"Authorization: Bearer \(.access_token)\n"' "$WORK/tokens" >"$WORK/auth.h"
jq -rj '.refresh_token | strings' "$WORK/tokens" >"$WORK/refresh"
rm -f "$WORK/tokens"
api=(-H @"$WORK/auth.h" -H 'Accept: application/vnd.api+json')

# read_setting <key> <out>: the setting's value as the platform admin reads it.
read_setting() {
  status="$(http "$2" GET "$api_base/api/admin/settings/$1" "${api[@]}")"
  [[ "$status" == 200 ]] \
    || die "GET $1 answered $status ($(jq -c '.errors // empty' "$2" 2>/dev/null)): is $ADMIN_EMAIL a platform admin?"
}
# write_setting <key> <value file> [scope]: the value at `scope` (default platform; `tenant` is
# TENANT_SLUG's own), a `setting-values` resource (kn-dev spec p2/40 → Settings): PATCH the stored
# one, or POST one when none is stored.
write_setting() {
  local values="$api_base/api/admin/setting-values" id scope="${3:-platform}"
  status="$(http "$WORK/values" GET "$values?filter%5Bkey%5D=$1&filter%5Bscope%5D=$scope" "${api[@]}")"
  [[ "$status" == 200 ]] || die "GET $values for $1 answered $status ($(jq -c '.errors // empty' "$WORK/values" 2>/dev/null))"
  id="$(jq -r --arg k "$1" --arg s "$scope" '[.data[]? | select(.attributes.key == $k and .attributes.scope == $s)][0].id // empty' "$WORK/values")"
  if [[ -n "$id" ]]; then
    status="$(jq -c --arg id "$id" '{data: {type: "setting-values", id: $id, attributes: {value: .}}}' "$2" \
      | http "$WORK/written" PATCH "$values/$id" "${api[@]}" -H 'Content-Type: application/vnd.api+json' --data-binary @-)"
    [[ "$status" == 200 ]] || die "PATCH $1's $scope value answered $status ($(jq -c '.errors // empty' "$WORK/written" 2>/dev/null))"
  else
    status="$(jq -c --arg k "$1" --arg s "$scope" '{data: {type: "setting-values", attributes: {key: $k, scope: $s, value: .}}}' "$2" \
      | http "$WORK/written" POST "$values" "${api[@]}" -H 'Content-Type: application/vnd.api+json' --data-binary @-)"
    [[ "$status" == 201 ]] || die "POST $1's $scope value answered $status ($(jq -c '.errors // empty' "$WORK/written" 2>/dev/null))"
  fi
}

# 2. The SPA client's redirect URIs.
read_setting identity.clients "$WORK/clients"
SPA="$SPA_CLIENT_ID" URI="$spa_redirect_uri" jq -c '
  .data.attributes.value
  | if any(.[]; .clientId == env.SPA) then . else error("no client \(env.SPA) in identity.clients") end
  | map(if .clientId == env.SPA and (.redirectUris | index(env.URI) | not)
        then .redirectUris += [env.URI] else . end)' \
  "$WORK/clients" >"$WORK/clients.next" 2>"$WORK/clients.err" || die "$(sed 's/^jq: error[^:]*: //' "$WORK/clients.err")"
if jq -e --slurpfile next "$WORK/clients.next" '.data.attributes.value == $next[0]' "$WORK/clients" >/dev/null; then
  say "$SPA_CLIENT_ID already redirects to $spa_redirect_uri"
else
  write_setting identity.clients "$WORK/clients.next"
  say "added $spa_redirect_uri to $SPA_CLIENT_ID's redirect URIs"
fi

# 3. The CORS origins.
read_setting identity.cors.allowed-origins "$WORK/origins"
ORIGIN="$STACK_ORIGIN" jq -c '.data.attributes.value | if index(env.ORIGIN) then . else . + [env.ORIGIN] end' \
  "$WORK/origins" >"$WORK/origins.next"
if jq -e --slurpfile next "$WORK/origins.next" '.data.attributes.value == $next[0]' "$WORK/origins" >/dev/null; then
  say "identity.cors.allowed-origins already lists $STACK_ORIGIN"
else
  write_setting identity.cors.allowed-origins "$WORK/origins.next"
  say "added $STACK_ORIGIN to identity.cors.allowed-origins"
fi

# Public links (claim invitations) use the stack origin when ui.base-url is blank.
read_setting platform.public-base-url "$WORK/public-base"
if ! jq -e --arg origin "$STACK_ORIGIN" '.data.attributes.value == $origin' "$WORK/public-base" >/dev/null; then
  jq -n --arg origin "$STACK_ORIGIN" '$origin' >"$WORK/public-base.next"
  write_setting platform.public-base-url "$WORK/public-base.next"
  say "set platform.public-base-url to $STACK_ORIGIN"
fi

if [[ "$KN_PHASE" != 1 ]]; then
# Disposable development mail sink; production relay configuration remains an operator setting.
for pair in 'notify.smtp.host="mailpit"' 'notify.smtp.port=1025' 'notify.smtp.tls="none"' 'notify.from.address="notifications@example.com"'; do
  key="${pair%%=*}"
  printf '%s\n' "${pair#*=}" >"$WORK/notify-value"
  write_setting "$key" "$WORK/notify-value"
done
say "configured the disposable Mailpit notification sink"
fi

if ((KN_PHASE >= 6)); then
# Spec p6/12 §7: generation rates far above a suite's, so a rerun within the hour never meets the
# defaults.
for pair in documents.generate.max-per-user-per-hour=10000 documents.generate.max-per-tenant-per-hour=100000 documents.generate.max-flow-per-tenant-per-hour=100000; do
  printf '%s\n' "${pair#*=}" >"$WORK/documents-rate"
  write_setting "${pair%%=*}" "$WORK/documents-rate"
done
say "raised the platform document generation rates"
fi

if ((KN_PHASE >= 11)); then
# Spec p11/05 R19: as many files of reports in an hour as the suites and a rerun ask for. A workspace may only
# lower the platform's number.
printf '%s\n' 1000 >"$WORK/report-files-rate"
write_setting reports.files.max-per-user-per-hour "$WORK/report-files-rate"
say "raised the platform's hourly number of report files"
fi

# allow_egress <host:port>: adds the destination to net.egress.allowed-hosts, keeping the entries
# the value holds; a value that lists it is not written.
allow_egress() {
  read_setting net.egress.allowed-hosts "$WORK/egress"
  if jq -e --arg h "$1" '.data.attributes.value | index($h)' "$WORK/egress" >/dev/null; then
    say "net.egress.allowed-hosts already lists $1"
  else
    jq -c --arg h "$1" '(.data.attributes.value // []) + [$h]' "$WORK/egress" >"$WORK/egress.next"
    write_setting net.egress.allowed-hosts "$WORK/egress.next"
    say "added $1 to net.egress.allowed-hosts"
  fi
}

# The GitHub stand-in's, the module fixture's and the relay stand-in's addresses are private, so kn-egress refuses them
# unless the host and port are listed (spec p3/05 C18, C22; spec p4/01 C24).
if ((KN_PHASE >= 3)); then
  allow_egress github-stand-in:443
fi
if ((KN_PHASE >= 4)); then
  allow_egress module-fixture:8443
fi
if ((KN_PHASE >= 5)); then
  allow_egress mailpit-relay:587
  # The test IdP (spec p5/06): core's discovery job and kn-identity's token and JWKS calls.
  allow_egress keycloak:8443
fi

# add_to_list <key> <entry>: adds the entry to a list setting's platform value, keeping its
# entries; a value that lists it is not written.
add_to_list() {
  read_setting "$1" "$WORK/list"
  if jq -e --arg e "$2" '.data.attributes.value | index($e)' "$WORK/list" >/dev/null; then
    say "$1 already lists $2"
  else
    jq -c --arg e "$2" '(.data.attributes.value // []) + [$e]' "$WORK/list" >"$WORK/list.next"
    write_setting "$1" "$WORK/list.next"
    say "added $2 to $1"
  fi
}

# The SNS fixture (spec p5/13 Annex B): its private address, its host as a certificate host and
# its name as a signing certificate's subject. kn-notify's defaults stay listed.
if ((KN_PHASE >= 5)); then
  allow_egress sns-fixture:8444
  add_to_list notify.feedback.ses.cert-hosts sns-fixture:8444
  add_to_list notify.feedback.ses.cert-subjects sns-fixture
fi

# The echo API (spec p6/10 C20): the private hosts a tenant's API call may reach once the tenant
# approves them. Only `api.stand-in.test`: its second name `api-private.stand-in.test` stays blocked, and
# net.egress.allowed-hosts never opens an API call.
if ((KN_PHASE >= 6)); then
  add_to_list apis.call.private-hosts api.stand-in.test:443
fi

# The client document host (spec p8/07 C8, §6): a URL client's document is fetched from public
# addresses only, except the platform's identity.client-metadata-documents.private-hosts. A
# kn-identity before p8/07 does not define the setting (404): nothing is written then.
if ((KN_PHASE >= 5)); then
  status="$(http "$WORK/client-docs" GET "$api_base/api/admin/settings/identity.client-metadata-documents.private-hosts" "${api[@]}")"
  if [[ "$status" == 200 ]]; then
    add_to_list identity.client-metadata-documents.private-hosts client-docs.test:443
  elif [[ "$status" == 404 ]]; then
    say "identity.client-metadata-documents.private-hosts is not defined (kn-identity before p8/07): skipped"
  else
    die "GET identity.client-metadata-documents.private-hosts answered $status"
  fi
fi

# The telemetry backends of the Phase 5 test stacks (compose/lgtm.yaml, spec p5/17 C32, p5/18
# C19): kn-observability reads Tempo, Loki and Prometheus there. A value that already holds the URL
# is not written.
if ((KN_PHASE >= 5)); then
  for pair in 'observability.traces.query-url=http://lgtm:3200' 'observability.logs.query-url=http://lgtm:3100' \
    'observability.metrics.query-url=http://lgtm:9090'; do
    key="${pair%%=*}"
    url="${pair#*=}"
    read_setting "$key" "$WORK/telemetry"
    if jq -e --arg u "$url" '.data.attributes.value == $u' "$WORK/telemetry" >/dev/null; then
      say "$key already is $url"
    else
      jq -n --arg u "$url" '$u' >"$WORK/telemetry.next"
      write_setting "$key" "$WORK/telemetry.next"
      say "set $key to $url"
    fi
  done
fi

# The custom domains overlay (compose/overlays/domains.yaml, kn-dev spec p9/10 §6): core asks its
# DNS stand-in for proofs and its Pebble for certificates, and a takeover confirms within a few
# seconds. Pebble's address is private, so it is listed. A value that already holds the fixture is
# not written.
if [[ "${KN_DOMAINS:-}" == 1 ]]; then
  allow_egress pebble:14000
  for pair in 'domains.dns.resolvers=["10.254.53.53:8053"]' 'domains.acme.directory-url="https://pebble:14000/dir"' \
    'domains.acme.terms-of-service-agreed=true' 'domains.takeover.confirm-seconds=5'; do
    key="${pair%%=*}"
    printf '%s\n' "${pair#*=}" >"$WORK/domains.next"
    read_setting "$key" "$WORK/domains"
    if jq -e --slurpfile next "$WORK/domains.next" '.data.attributes.value == $next[0]' "$WORK/domains" >/dev/null; then
      say "$key already is ${pair#*=}"
    else
      write_setting "$key" "$WORK/domains.next"
      say "set $key to ${pair#*=}"
    fi
  done
  # Tenant A's room (acceptance/org-tree/README.md → p9/10): its own values, null is unlimited.
  printf 'null\n' >"$WORK/domains.next"
  for key in quota.max-custom-domains quota.custom-domain-adds-per-day; do
    write_setting "$key" "$WORK/domains.next" tenant
    say "set $TENANT_SLUG's own $key to null"
  done
fi

# The vendor stand-in (compose/overlays/connectors.yaml, spec p10/16 R36): its address is private,
# so the platform lists it for the token endpoint and for an api-backed connector's calls.
if [[ "${KN_CONNECTORS:-}" == 1 ]]; then
  allow_egress vendor.stand-in.test:443
  add_to_list apis.call.private-hosts vendor.stand-in.test:443
fi

# The private provider is enabled only on stacks that opt in to the LLM test overlay.
if [[ "${KN_LLM_STAND_IN:-}" == 1 ]]; then
  allow_egress llm.stand-in.test:443
  add_to_list apis.call.private-hosts llm.stand-in.test:443
fi

# 4. kn-identity has the redirect once its authorize endpoint redirects instead of the 400 page.
probe="$ISSUER/oauth2/authorize?$(authorize_query "$SPA_CLIENT_ID" "$spa_callback")"
deadline=$((SECONDS + SETTLE_SECONDS))
until status="$(http "$WORK/probe" GET "$probe")" && [[ "$status" == 302 ]]; do
  (( SECONDS < deadline )) || die "authorize with $SPA_CLIENT_ID still answers $status after ${SETTLE_SECONDS}s: kn-identity has not applied the identity.clients write"
  sleep 1
done
say "the shell at $STACK_ORIGIN signs in to $TENANT_SLUG"
FINISHED=1
