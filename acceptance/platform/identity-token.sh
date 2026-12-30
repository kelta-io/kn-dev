#!/usr/bin/env bash
# P1.09a / P1.10 — an access token for the suites, as a native app gets one (spec:
# kn-dev/specs/p1/09a-identity-core.md, "Authorization code flow"; kn-dev/specs/p1/10-edge.md).
#
# A setup step, not a suite: run it after first access (./identity-first-access.sh), once per
# account the suites sign in as. It signs USERNAME in with the code flow and PKCE through the
# issuer's own routes (on Kelta Next, the edge): authorize, the sign-in form, the code, the
# tokens. It prints the tokens the suites read:
#
#   ACCESS_TOKEN=<the access token>
#   ID_TOKEN=<the ID token of the same sign-in>
#   REFRESH_TOKEN=<the refresh token>   only when the client has refresh tokens
#
# on stdout, one per line, nothing else (progress and errors go to stderr), so
# `export $(./identity-token.sh | sed 's/^ACCESS_TOKEN=/API_TOKEN=/')` sets one suite variable.
# A caller that gets a refresh token and does not keep it revokes the grant at the discovery
# document's `revocation_endpoint` once it is done with the access token (RFC 7009,
# `token_type_hint=refresh_token`; spec p5/19 C12), so no unused refresh family is left: the
# seeded CLI client has refresh tokens from Phase 5 (spec p5/19 C11). A client copy with
# `refreshTokens: false` (../gate/fixtures.sh step 4) gets none.
# The password reaches curl on stdin, never as an argument. Access tokens last 15 minutes (spec
# 09a's seeded lifetime): take fresh ones before each run.
#
# Environment:
#   ISSUER          the account's tenant issuer, "<issuer base>/<slug>" (default OIDC_ISSUER).
#   USERNAME        the account's email (default OIDC_USERNAME).
#   PASSWORD        its password (default OIDC_PASSWORD). Read from the environment only, never
#                   from an argument.
#   CLIENT_ID       a public PKCE client with API access (default OIDC_CLIENT_ID, else
#                   kelta-cli, the seeded CLI client).
#   REDIRECT_URI    a callback of that client for the tenant (default
#                   "http://127.0.0.1:53682/<slug>/auth/callback": the CLI's loopback rule takes
#                   any port). Nothing listens there: the script stops at the redirect.
#   SCOPE           the scopes to ask for (default "openid profile email").
#   AUTH_BASE_URL   optional. The origin to reach the issuer's host through when it is not the
#                   issuer's own (a container name), as in ../identity/.
#   HTTP_TIMEOUT    seconds per request (default 30).
#
# Needs bash 3.2+, curl, jq, openssl, sed.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/secret-inventory.sh"

ISSUER="${ISSUER:-${OIDC_ISSUER:-}}"
USERNAME="${USERNAME:-${OIDC_USERNAME:-}}"
PASSWORD="${PASSWORD:-${OIDC_PASSWORD:-}}"
CLIENT_ID="${CLIENT_ID:-${OIDC_CLIENT_ID:-kelta-cli}}"
SCOPE="${SCOPE:-openid profile email}"
HTTP_TIMEOUT="${HTTP_TIMEOUT:-30}"

die() { printf 'identity-token: %s\n' "$1" >&2; exit 1; }

[[ -n "$ISSUER" ]] || die "set ISSUER (or OIDC_ISSUER): the account's tenant issuer"
[[ -n "$USERNAME" ]] || die "set USERNAME (or OIDC_USERNAME): the account's email"
[[ -n "$PASSWORD" ]] || die "set PASSWORD (or OIDC_PASSWORD): the account's password"

issuer_re='^(https?://[^/]+)(/.*)?/([a-z0-9][a-z0-9-]*[a-z0-9])$'
ISSUER="${ISSUER%/}"
[[ "$ISSUER" =~ $issuer_re ]] || die "ISSUER '$ISSUER' is not a tenant issuer"
origin="${BASH_REMATCH[1]}"
slug="${BASH_REMATCH[3]}"
redirect="${REDIRECT_URI:-http://127.0.0.1:53682/$slug/auth/callback}"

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
  local status
  status="$(curl -sS -o "$out" -D "$out.h" -w '%{http_code}' --max-time "$HTTP_TIMEOUT" -X "$method" "$@" "$(reach "$url")")" || return 1
  if [[ "${KN_GATE_CAPTURE_FD:-}" == 3 || -n "${KN_GATE_SECRETS:-}" ]]; then
    # Every minted response value, including an intermediate cookie rotated later. Read
    # headers directly: the token exchange need not write curl's browser cookie jar.
    awk 'tolower($0) ~ /^set-cookie:/ {
      sub(/^[^:]*:[[:space:]]*/, ""); sub(/\r$/, ""); split($0, parts, ";"); print parts[1];
    }' "$out.h" | while IFS= read -r pair; do
      local name="${pair%%=*}" value="${pair#*=}"
      local session_re='^(__Host-)?[A-Za-z0-9_]{1,40}-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
      if [[ -n "$value" && ( "$name" == kn_rt || "$name" == __Secure-kn_rt || "$name" =~ $session_re ) ]]; then
        capture_secret kn_rt "$value"
      fi
    done
  fi
  printf '%s' "$status"
}

header() { sed -n "s/^$2: *//Ip" "$1.h" | tr -d '\r' | tail -n 1; }

# A supervised acceptance helper owns fd3 and registers these values in the private inventory.
# No secret is placed in an argument or a diagnostic. Ordinary standalone behavior is unchanged.
capture_secret() {
  remember_secret "$2"
  [[ "${KN_GATE_CAPTURE_FD:-}" == 3 ]] || return 0
  CAPTURE_KIND="$1" CAPTURE_VALUE="$2" jq -cn '{kind:env.CAPTURE_KIND,value:env.CAPTURE_VALUE}' >&3
}

remember_secret "$PASSWORD"

# PKCE (RFC 7636 S256): 32 random bytes, base64url.
b64url() { base64 -w0 | tr '+/' '-_' | tr -d '='; }
verifier="$(head -c 32 /dev/urandom | b64url)"
capture_secret verifier "$verifier"
challenge="$(printf '%s' "$verifier" | openssl dgst -sha256 -binary | b64url)"
state="$(head -c 16 /dev/urandom | b64url)"
query="$(CLIENT="$CLIENT_ID" REDIRECT="$redirect" SCOPE="$SCOPE" CHALLENGE="$challenge" STATE="$state" jq -rnj '
  [["response_type","code"],["client_id",env.CLIENT],["redirect_uri",env.REDIRECT],
   ["scope",env.SCOPE],["state",env.STATE],["nonce",env.STATE],
   ["code_challenge",env.CHALLENGE],["code_challenge_method","S256"]]
  | map("\(.[0])=\(.[1]|@uri)") | join("&")')"
jar=(-b "$WORK/jar" -c "$WORK/jar")
: >"$WORK/jar"

status="$(http "$WORK/authorize" GET "$ISSUER/oauth2/authorize?$query" "${jar[@]}")"
[[ "$status" == 302 ]] || die "authorize with $CLIENT_ID answered $status (is $redirect its callback for $slug?)"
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

status="$(HIDDEN="$HIDDEN" USERNAME="$USERNAME" PASSWORD="$PASSWORD" jq -rnj '
    (env.HIDDEN | fromjson) + {username: env.USERNAME, password: env.PASSWORD}
    | to_entries | map("\(.key|@uri)=\(.value|@uri)") | join("&")' \
  | http "$WORK/signed-in" POST "$action" "${jar[@]}" -H 'Accept: text/html' \
      -H 'Content-Type: application/x-www-form-urlencoded' -H "Origin: $origin" --data-binary @-)"
callback="$(header "$WORK/signed-in" location)"
if [[ "$status" != 303 || "$callback" != "$redirect"* ]]; then
  title="$(sed -n 's/.*<title>\([^<]*\)<\/title>.*/\1/p' "$WORK/signed-in" | head -n 1)"
  die "signing $USERNAME in answered $status \"$title\" (a flagged password gets the change form: give the account first access by claim link)"
fi
[[ "$(query_param "$callback" state)" == "$state" ]] || die "the callback's state is not the request's"
code="$(query_param "$callback" code)"
[[ -n "$code" ]] || die "the callback carries no code ($(query_param "$callback" error))"
capture_secret code "$code"

status="$(CODE="$code" REDIRECT="$redirect" CLIENT="$CLIENT_ID" VERIFIER="$verifier" jq -rnj '
    [["grant_type","authorization_code"],["code",env.CODE],["redirect_uri",env.REDIRECT],
     ["client_id",env.CLIENT],["code_verifier",env.VERIFIER]] | map("\(.[0])=\(.[1]|@uri)") | join("&")' \
  | http "$WORK/tokens" POST "$ISSUER/oauth2/token" -H 'Accept: application/json' \
      -H 'Content-Type: application/x-www-form-urlencoded' --data-binary @-)"
[[ "$status" == 200 ]] || die "the token request answered $status ($(jq -r '.error // empty' "$WORK/tokens" 2>/dev/null))"
jq -e '(.access_token | type == "string") and (.id_token | type == "string")' "$WORK/tokens" >/dev/null \
  || die "the token answer has no access_token or id_token"

if [[ -n "${KN_GATE_SECRETS:-}" ]]; then
  jq -r 'to_entries[] | select(.key == "access_token" or .key == "id_token" or .key == "refresh_token") | .value | select(type == "string")' "$WORK/tokens" | while IFS= read -r value; do remember_secret "$value"; done
fi
if [[ "${KN_GATE_CAPTURE_FD:-}" == 3 ]]; then
  jq -c 'to_entries[] | select(.key == "access_token" or .key == "id_token" or .key == "refresh_token") | {kind:.key,value:.value}' "$WORK/tokens" >&3
fi

echo "identity-token: signed $USERNAME in at $ISSUER with $CLIENT_ID" >&2
jq -r '"ACCESS_TOKEN=\(.access_token)", "ID_TOKEN=\(.id_token)",
  (.refresh_token | strings | "REFRESH_TOKEN=\(.)")' "$WORK/tokens"
FINISHED=1
