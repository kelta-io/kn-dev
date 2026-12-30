#!/usr/bin/env bash
# P1.09b — the refresh client of the ../identity/ suites on a Kelta Next stack (spec:
# kn-dev/specs/p1/09b-identity-sessions.md, "Refresh tokens", "Refresh cookie"; spec p1/09a
# "Clients").
#
# A setup step, not a suite: run it once after first access (./identity-first-access.sh), before
# the 09b suites. On Kelta Next the platform SPA keeps its refresh token in an HttpOnly cookie
# (`refreshTokenCookie`), so its token requests need an allowed Origin; the refresh and
# end-session cases read refresh tokens from the token answer's body instead. They need a public
# client with `refreshTokens` and no refresh cookie: this script adds one to the platform setting
# `identity.clients`, as an operator would, through core's settings API. Nothing in kn-identity
# or kn-core knows the client: it exists on this stack only.
#
# Steps:
#   1. Sign the platform admin in with the code flow and PKCE (SIGN_IN_CLIENT_ID, a public client
#      with API access: the seeded CLI client), as a native app does: authorize, the sign-in form,
#      the code, the tokens.
#   2. Read `identity.clients` (GET /api/admin/settings/identity.clients) and copy the
#      TEMPLATE_CLIENT_ID entry (the platform SPA): its redirect rule and URIs, scopes, lifetimes,
#      claims and API access. The copy gets REFRESH_CLIENT_ID, `refreshTokens: true`,
#      `refreshTokenCookie: false`, `firstParty: false` (it is not the platform's own client: no
#      delegation source, no assignment switch, kn-dev spec p5/01 C8, p9/02 R19) and
#      `postLogoutRedirectRule: redirect-origin`. An entry with
#      that id is replaced, so a rerun changes nothing.
#   3. Write the list as the platform value, a `setting-values` resource (spec p2/40 → Settings):
#      PATCH /api/admin/setting-values/{id} of the stored one, or POST /api/admin/setting-values.
#      Core checks it (`oidc-clients`) and broadcasts the change.
#      With NO_REFRESH_CLIENT_ID set, it also copies the SIGN_IN_CLIENT_ID entry (the CLI client)
#      as NO_REFRESH_CLIENT_ID with `refreshTokens: false`: the ../identity/ cases that need a
#      client without refresh tokens read it from OIDC_CLIENT_ID (spec p5/19 C12; from Phase 5
#      the seeded CLI client has refresh tokens, C11).
#   4. Wait until kn-identity's authorize endpoint accepts the client for the OIDC_ISSUER tenant.
#      One write is enough: core broadcasts it after the commit, and kn-identity reads the layers
#      back from core's database (kn-core v0.19.0, spec p1/04 §9 item 14).
#
# Prints the values the suites read:
#
#   OIDC_REFRESH_CLIENT_ID=<REFRESH_CLIENT_ID>
#   OIDC_REFRESH_REDIRECT_URI=<the template's callback origin>/<OIDC_ISSUER's slug>/auth/callback
#   OIDC_CLIENT_ID=<NO_REFRESH_CLIENT_ID>   only when NO_REFRESH_CLIENT_ID is set
#
# on stdout, one per line, nothing else (progress and errors go to stderr), so
# `export $(./identity-refresh-client.sh)` sets them. Its callback origin is the SPA's, which the
# seeded `identity.cors.allowed-origins` lists. It never prints the password or a token: they
# reach curl on stdin or in a header file in a private temporary directory.
#
# Environment:
#   PLATFORM_ISSUER     required. The issuer of the platform admin's tenant ("<issuer base>/<slug>").
#   PLATFORM_USERNAME   required. The platform admin's email (the test stack's admin:
#                       ./identity-first-access.sh without TENANT_SLUG prints it as OIDC_USERNAME).
#   PLATFORM_PASSWORD   the platform admin's password (default OIDC_PASSWORD). Read from the
#                       environment only, never from an argument.
#   PLATFORM_BASE_URL   "<edge>/<slug>" of the platform admin's tenant: the settings API is under
#                       it (default: PLATFORM_ISSUER's origin plus "/<slug>", the edge's layout).
#   OIDC_ISSUER         the suites' tenant issuer: its slug goes in the printed redirect URI
#                       (default PLATFORM_ISSUER).
#   SIGN_IN_CLIENT_ID   the client to sign in with (default OIDC_CLIENT_ID): public, PKCE, API
#                       access (the seeded CLI client).
#   SIGN_IN_REDIRECT_URI
#                       a callback of that client for the platform admin's tenant (default
#                       "http://127.0.0.1:53682/<slug>/auth/callback": the CLI's loopback rule
#                       takes any port). Nothing listens there: the script stops at the redirect.
#   TEMPLATE_CLIENT_ID  the client to copy (default OIDC_SPA_CLIENT_ID): the platform SPA.
#   REFRESH_CLIENT_ID   the new client's id (default acc-refresh).
#   NO_REFRESH_CLIENT_ID
#                       optional. The id of a copy of SIGN_IN_CLIENT_ID without refresh tokens
#                       (e.g. acc-cli); unset, no such copy is made.
#   AUTH_BASE_URL       optional. The origin to reach the issuer's host through when it is not the
#                       issuer's own (a container name), as in ../identity/.
#   SETTLE_SECONDS      how long the write may take to reach kn-identity (default 30).
#   HTTP_TIMEOUT        seconds per request (default 30).
#
# Needs bash 3.2+, curl, jq, openssl, sed.
set -euo pipefail

PLATFORM_PASSWORD="${PLATFORM_PASSWORD:-${OIDC_PASSWORD:-}}"
SIGN_IN_CLIENT_ID="${SIGN_IN_CLIENT_ID:-${OIDC_CLIENT_ID:-}}"
TEMPLATE_CLIENT_ID="${TEMPLATE_CLIENT_ID:-${OIDC_SPA_CLIENT_ID:-}}"
REFRESH_CLIENT_ID="${REFRESH_CLIENT_ID:-acc-refresh}"
NO_REFRESH_CLIENT_ID="${NO_REFRESH_CLIENT_ID:-}"
SETTLE_SECONDS="${SETTLE_SECONDS:-30}"
HTTP_TIMEOUT="${HTTP_TIMEOUT:-30}"

die() { printf 'identity-refresh-client: %s\n' "$1" >&2; exit 1; }
note() { printf 'identity-refresh-client: %s\n' "$1" >&2; }

[[ -n "${PLATFORM_ISSUER:-}" ]] || die "set PLATFORM_ISSUER: the issuer of the platform admin's tenant"
[[ -n "${PLATFORM_USERNAME:-}" ]] || die "set PLATFORM_USERNAME: the platform admin's email"
[[ -n "$PLATFORM_PASSWORD" ]] || die "set PLATFORM_PASSWORD (or OIDC_PASSWORD): the platform admin's password"
[[ -n "$SIGN_IN_CLIENT_ID" ]] || die "set SIGN_IN_CLIENT_ID (or OIDC_CLIENT_ID): the CLI client"
[[ -n "$TEMPLATE_CLIENT_ID" ]] || die "set TEMPLATE_CLIENT_ID (or OIDC_SPA_CLIENT_ID): the platform SPA client"
[[ "$REFRESH_CLIENT_ID" =~ ^[A-Za-z0-9._-]{1,64}$ ]] || die "REFRESH_CLIENT_ID '$REFRESH_CLIENT_ID' is not a client id"
[[ -z "$NO_REFRESH_CLIENT_ID" || "$NO_REFRESH_CLIENT_ID" =~ ^[A-Za-z0-9._-]{1,64}$ ]] \
  || die "NO_REFRESH_CLIENT_ID '$NO_REFRESH_CLIENT_ID' is not a client id"

issuer_re='^(https?://[^/]+)(/.*)?/([a-z0-9][a-z0-9-]*[a-z0-9])$'
PLATFORM_ISSUER="${PLATFORM_ISSUER%/}"
[[ "$PLATFORM_ISSUER" =~ $issuer_re ]] || die "PLATFORM_ISSUER '$PLATFORM_ISSUER' is not a tenant issuer"
origin="${BASH_REMATCH[1]}"
platform_slug="${BASH_REMATCH[3]}"
suites_issuer="${OIDC_ISSUER:-$PLATFORM_ISSUER}"
suites_issuer="${suites_issuer%/}"
[[ "$suites_issuer" =~ $issuer_re ]] || die "OIDC_ISSUER '$suites_issuer' is not a tenant issuer"
suites_slug="${BASH_REMATCH[3]}"
api_base="${PLATFORM_BASE_URL:-$origin/$platform_slug}"
api_base="${api_base%/}"
sign_in_redirect="${SIGN_IN_REDIRECT_URI:-http://127.0.0.1:53682/$platform_slug/auth/callback}"

WORK="$(mktemp -d)"
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
trap 'rc=$?; rm -rf "$WORK"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT

# reach <url>: the URL on AUTH_BASE_URL when it is set (../identity/support/identity.ts `reach`).
reach() {
  if [[ -n "${AUTH_BASE_URL:-}" && "$1" == "$origin"* ]]; then
    printf '%s%s' "${AUTH_BASE_URL%/}" "${1#"$origin"}"
  else
    printf '%s' "$1"
  fi
}

# absolute <location>: a Location header on the issuer's origin.
absolute() {
  if [[ "$1" == /* ]]; then printf '%s%s' "$origin" "$1"; else printf '%s' "$1"; fi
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
  curl -sS -o "$out" -D "$out.h" -w '%{http_code}' --max-time "$HTTP_TIMEOUT" -X "$method" "$@" "$(reach "$url")"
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
  answer="$(http "$WORK/discovery" GET "$PLATFORM_ISSUER/.well-known/openid-configuration" -H 'Accept: application/json')" || answer=failed
  endpoint="$(jq -r '.revocation_endpoint // empty' "$WORK/discovery" 2>/dev/null)" || endpoint=''
  if [[ "$answer" != 200 || -z "$endpoint" ]]; then
    note "the sign-in's grant was not revoked: discovery answered $answer with no revocation_endpoint"
    return 0
  fi
  answer="$(CLIENT="$SIGN_IN_CLIENT_ID" jq -rnj --rawfile refresh "$WORK/refresh" \
      '"token=\($refresh|@uri)&token_type_hint=refresh_token&client_id=\(env.CLIENT|@uri)"' \
    | http "$WORK/revoked" POST "$endpoint" -H 'Content-Type: application/x-www-form-urlencoded' --data-binary @-)" \
    || answer=failed
  [[ "$answer" == 200 ]] || note "the sign-in's grant was not revoked: the revocation endpoint answered $answer"
}
trap 'rc=$?; end_grant || true; rm -rf "$WORK"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT

# 1. The code flow. PKCE (RFC 7636 S256): 32 random bytes, base64url.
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

status="$(http "$WORK/authorize" GET "$PLATFORM_ISSUER/oauth2/authorize?$(authorize_query "$SIGN_IN_CLIENT_ID" "$sign_in_redirect")" "${jar[@]}")"
[[ "$status" == 302 ]] || die "authorize with $SIGN_IN_CLIENT_ID answered $status (is $sign_in_redirect its callback for $platform_slug?)"
login_url="$(absolute "$(header "$WORK/authorize" location)")"

status="$(http "$WORK/login" GET "$login_url" "${jar[@]}" -H 'Accept: text/html')"
[[ "$status" == 200 ]] || die "GET the sign-in page answered $status"
action="$(sed -n 's/.*<form method="post" action="\([^"]*\)".*/\1/p' "$WORK/login" | head -n 1 | decode_entities)"
if [[ -z "$action" ]] || ! grep -q 'name="password"' "$WORK/login"; then
  die "the sign-in page has no form with a password field"
fi
action="$(absolute "$action")"
# Every hidden field of the form, as the browser posts them.
HIDDEN="$(sed -n 's/.*<input type="hidden" name="\([^"]*\)" value="\([^"]*\)".*/\1\t\2/p' "$WORK/login" | decode_entities \
  | jq -Rnc '[inputs | split("\t") | {(.[0]): .[1]}] | add // {}')"

status="$(HIDDEN="$HIDDEN" USERNAME="$PLATFORM_USERNAME" PASSWORD="$PLATFORM_PASSWORD" jq -rnj '
    (env.HIDDEN | fromjson) + {username: env.USERNAME, password: env.PASSWORD}
    | to_entries | map("\(.key|@uri)=\(.value|@uri)") | join("&")' \
  | http "$WORK/signed-in" POST "$action" "${jar[@]}" -H 'Accept: text/html' \
      -H 'Content-Type: application/x-www-form-urlencoded' -H "Origin: $origin" --data-binary @-)"
callback="$(header "$WORK/signed-in" location)"
if [[ "$status" != 303 || "$callback" != "$sign_in_redirect"* ]]; then
  title="$(sed -n 's/.*<title>\([^<]*\)<\/title>.*/\1/p' "$WORK/signed-in" | head -n 1)"
  die "signing $PLATFORM_USERNAME in answered $status \"$title\" (a flagged password gets the change form: give the admin first access by claim link)"
fi
[[ "$(query_param "$callback" state)" == "$state" ]] || die "the callback's state is not the request's"
code="$(query_param "$callback" code)"
[[ -n "$code" ]] || die "the callback carries no code ($(query_param "$callback" error))"

status="$(CODE="$code" REDIRECT="$sign_in_redirect" CLIENT="$SIGN_IN_CLIENT_ID" VERIFIER="$verifier" jq -rnj '
    [["grant_type","authorization_code"],["code",env.CODE],["redirect_uri",env.REDIRECT],
     ["client_id",env.CLIENT],["code_verifier",env.VERIFIER]] | map("\(.[0])=\(.[1]|@uri)") | join("&")' \
  | http "$WORK/tokens" POST "$PLATFORM_ISSUER/oauth2/token" -H 'Accept: application/json' \
      -H 'Content-Type: application/x-www-form-urlencoded' --data-binary @-)"
[[ "$status" == 200 ]] || die "the token request answered $status ($(jq -r '.error // empty' "$WORK/tokens" 2>/dev/null))"
jq -rj '"Authorization: Bearer \(.access_token)\n"' "$WORK/tokens" >"$WORK/auth.h"
jq -rj '.refresh_token | strings' "$WORK/tokens" >"$WORK/refresh"
rm -f "$WORK/tokens"
api=(-H @"$WORK/auth.h" -H 'Accept: application/vnd.api+json')

# 2. Edit the stored platform value when it exists. The effective settings endpoint may
# still serve the old resolved value on another replica after a previous fixture write.
# Reading that value and PATCHing the stored row can discard previously registered clients.
values="$api_base/api/admin/setting-values"
status="$(http "$WORK/values" GET "$values?filter%5Bkey%5D=identity.clients&filter%5Bscope%5D=platform" "${api[@]}")"
[[ "$status" == 200 ]] || die "GET $values answered $status ($(jq -c '.errors // empty' "$WORK/values" 2>/dev/null))"
id="$(jq -r '[.data[]? | select(.attributes.key == "identity.clients" and .attributes.scope == "platform")][0].id // empty' "$WORK/values")"
if [[ -n "$id" ]]; then
  jq -c --arg id "$id" '{data: (.data[] | select(.id == $id))}' "$WORK/values" >"$WORK/clients"
else
  setting="$api_base/api/admin/settings/identity.clients"
  status="$(http "$WORK/clients" GET "$setting" "${api[@]}")"
  [[ "$status" == 200 ]] || die "GET $setting answered $status ($(jq -c '.errors // empty' "$WORK/clients" 2>/dev/null)): is $PLATFORM_USERNAME a platform admin, and does core know kn-identity's settings?"
fi
jq -e '.data.attributes.value | type == "array"' "$WORK/clients" >/dev/null || die "identity.clients is not a list"
TEMPLATE="$TEMPLATE_CLIENT_ID" REFRESH="$REFRESH_CLIENT_ID" SIGN_IN="$SIGN_IN_CLIENT_ID" NO_REFRESH="$NO_REFRESH_CLIENT_ID" jq -c '
  .data.attributes.value as $clients
  | ($clients | map(select(.clientId == env.TEMPLATE)) | first) as $template
  | if $template == null then error("no client \(env.TEMPLATE) in identity.clients") else . end
  | ($clients | map(select(.clientId == env.SIGN_IN)) | first) as $sign_in
  | if env.NO_REFRESH != "" and $sign_in == null then error("no client \(env.SIGN_IN) in identity.clients") else . end
  | (if env.NO_REFRESH == "" then []
     else [$sign_in + {clientId: env.NO_REFRESH, name: "Acceptance CLI without refresh tokens", refreshTokens: false}]
     end) as $no_refresh
  | ($template + {
      clientId: env.REFRESH,
      name: "Acceptance refresh client",
      type: "public",
      refreshTokens: true,
      refreshTokenCookie: false,
      firstParty: false,
      postLogoutRedirectRule: "redirect-origin"
    }) as $client
  | {current: $clients,
     next: ([$clients[] | select(.clientId != env.REFRESH and .clientId != env.NO_REFRESH)] + [$client] + $no_refresh),
     callbackOrigin: ($client.redirectUris[0] // "" | capture("^(?<o>https?://[^/]+)").o)}' \
  "$WORK/clients" >"$WORK/plan" 2>"$WORK/plan.err" || die "$(sed 's/^jq: error[^:]*: //' "$WORK/plan.err")"
callback_origin="$(jq -r '.callbackOrigin // empty' "$WORK/plan")"
[[ -n "$callback_origin" ]] || die "$TEMPLATE_CLIENT_ID has no redirect URI to take the callback origin from"
refresh_redirect="$callback_origin/$suites_slug/auth/callback"

# 3. The platform value. Unchanged when the client is already there as this script writes it.
write_clients() {
  if [[ -n "$id" ]]; then
    status="$(jq -c --arg id "$id" '{data: {type: "setting-values", id: $id, attributes: {value: .next}}}' "$WORK/plan" \
      | http "$WORK/written" PATCH "$values/$id" "${api[@]}" -H 'Content-Type: application/vnd.api+json' --data-binary @-)"
    [[ "$status" == 200 ]] || die "PATCH $values/$id answered $status ($(jq -c '.errors // empty' "$WORK/written" 2>/dev/null))"
  else
    status="$(jq -c '{data: {type: "setting-values", attributes: {key: "identity.clients", scope: "platform", value: .next}}}' "$WORK/plan" \
      | http "$WORK/written" POST "$values" "${api[@]}" -H 'Content-Type: application/vnd.api+json' --data-binary @-)"
    [[ "$status" == 201 ]] || die "POST $values answered $status ($(jq -c '.errors // empty' "$WORK/written" 2>/dev/null))"
  fi
}
if jq -e '(.current | sort_by(.clientId)) == (.next | sort_by(.clientId))' "$WORK/plan" >/dev/null; then
  echo "identity-refresh-client: $REFRESH_CLIENT_ID is already in identity.clients" >&2
else
  write_clients
  echo "identity-refresh-client: added $REFRESH_CLIENT_ID to identity.clients" >&2
fi

# 4. kn-identity has the client once its authorize endpoint redirects instead of the 400 page.
probe="$suites_issuer/oauth2/authorize?$(authorize_query "$REFRESH_CLIENT_ID" "$refresh_redirect")"
deadline=$((SECONDS + SETTLE_SECONDS))
until status="$(http "$WORK/probe" GET "$probe")" && [[ "$status" == 302 ]]; do
  (( SECONDS < deadline )) || die "authorize with $REFRESH_CLIENT_ID still answers $status after ${SETTLE_SECONDS}s: kn-identity has not applied the identity.clients write"
  sleep 1
done

echo "identity-refresh-client: $REFRESH_CLIENT_ID signs in at $suites_issuer" >&2
if [[ -n "$NO_REFRESH_CLIENT_ID" ]]; then
  probe="$suites_issuer/oauth2/authorize?$(authorize_query "$NO_REFRESH_CLIENT_ID" "http://127.0.0.1:53682/$suites_slug/auth/callback")"
  deadline=$((SECONDS + SETTLE_SECONDS))
  until status="$(http "$WORK/probe" GET "$probe")" && [[ "$status" == 302 ]]; do
    (( SECONDS < deadline )) || die "authorize with $NO_REFRESH_CLIENT_ID still answers $status after ${SETTLE_SECONDS}s: kn-identity has not applied the identity.clients write"
    sleep 1
  done
  echo "identity-refresh-client: $NO_REFRESH_CLIENT_ID signs in at $suites_issuer" >&2
fi
echo "OIDC_REFRESH_CLIENT_ID=$REFRESH_CLIENT_ID"
echo "OIDC_REFRESH_REDIRECT_URI=$refresh_redirect"
[[ -z "$NO_REFRESH_CLIENT_ID" ]] || echo "OIDC_CLIENT_ID=$NO_REFRESH_CLIENT_ID"
FINISHED=1
