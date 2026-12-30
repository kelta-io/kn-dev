#!/usr/bin/env bash
# P1.09b — first access to kn-dev's test stack by claim link (spec:
# kn-dev/specs/p1/09b-identity-sessions.md, "Bootstrap", Q9, X10).
#
# A setup step, not a suite: run it once after the test stack is up, before the ../identity/
# suites. From slice 09b a password set by `kn bootstrap` must be changed at the first sign-in, so
# the test stack's `kn-bootstrap` service (kn-dev compose/overlays/test.yaml) gives its admin no password:
# it writes the admin's claim link to a file in its own container. This script copies the link
# out of the exited container (`compose cp … -`, a tar stream), redeems it as the claim page does
# in a browser (the token from the link's fragment, posted with the form), with OIDC_PASSWORD as
# the new password, and prints the values the suites read:
#
#   OIDC_ISSUER=<the admin's tenant issuer>
#   OIDC_USERNAME=<the admin's email>
#
# on stdout, one per line, nothing else (progress and errors go to stderr), so
# `export $(OIDC_PASSWORD=… ./identity-first-access.sh)` sets them. It never prints the link, its
# token or the password. A password set through a claim link is the user's own and never flagged.
#
# The stack's admin is its platform admin (the first bootstrap grants the platform-admin grant).
# For an account that is not, set TENANT_SLUG: the script then runs `kn bootstrap` once more in a
# one-off container of the same service, for a new tenant TENANT_SLUG whose admin
# `<TENANT_SLUG>@example.com` is a tenant admin only, and gives that admin first access the same
# way. The tenant stays (no tenant delete): use a throwaway stack.
#
# Environment:
#   OIDC_PASSWORD   required. The password to set: the stack's password rules (09a: at least 15
#                   characters, not a common password, not the email or name). Read from the
#                   environment only, never from an argument.
#   COMPOSE         compose command of the test stack (default "docker compose"), e.g.
#                   "docker compose -p <project> -f <kn-dev>/compose.yaml -f <kn-dev>/compose/overlays/test.yaml".
#   SERVICE         the bootstrap service (default kn-bootstrap).
#   LINK_PATH       the --claim-link-out path inside its container (default /tmp/kn-claim-link,
#                   compose/overlays/test.yaml's).
#   TENANT_SLUG     optional. A new tenant for a tenant admin (above).
#   AUTH_BASE_URL   optional. The origin to reach the issuer's host through when it is not the
#                   issuer's own (a container name), as in ../identity/.
#   RUN_TIMEOUT     seconds per command (default 120).
#   SETTLE_SECONDS  new-tenant claim-page propagation deadline, 0..120 (default 30).
#
# Needs bash 3.2+, docker compose v2, tar, curl, jq.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/secret-inventory.sh"

COMPOSE="${COMPOSE:-docker compose}"
SERVICE="${SERVICE:-kn-bootstrap}"
LINK_PATH="${LINK_PATH:-/tmp/kn-claim-link}"
RUN_TIMEOUT="${RUN_TIMEOUT:-120}"
SETTLE_SECONDS="${SETTLE_SECONDS:-30}"
read -r -a COMPOSE_CMD <<<"$COMPOSE"

die() { printf 'identity-first-access: %s\n' "$1" >&2; exit 1; }

[[ -n "${OIDC_PASSWORD:-}" ]] || die "set OIDC_PASSWORD: the password to give the admin"
if [[ ! "$SETTLE_SECONDS" =~ ^(0|[1-9][0-9]{0,2})$ ]] || ((SETTLE_SECONDS > 120)); then
  die "SETTLE_SECONDS must be an integer from 0 to 120"
fi
if [[ -n "${TENANT_SLUG:-}" && ! "$TENANT_SLUG" =~ ^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$ ]]; then
  die "TENANT_SLUG '$TENANT_SLUG' is not a tenant slug (lower-case letters, digits and '-')"
fi

WORK="$(mktemp -d)"
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
trap 'rc=$?; rm -rf "$WORK"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT

# link_of <container>: the claim link in LINK_PATH of a container, running or exited.
link_of() {
  "${COMPOSE_CMD[@]}" cp "$1:$LINK_PATH" - 2>"$WORK/cp.err" | tar -xO 2>/dev/null \
    || die "no claim link at $1:$LINK_PATH ($(tr '\n' ' ' <"$WORK/cp.err")): was the stack started with compose/overlays/test.yaml?"
}

if [[ -z "${TENANT_SLUG:-}" ]]; then
  # The stack's own admin: the link and the email the exited kn-bootstrap container ran with.
  container="$("${COMPOSE_CMD[@]}" ps --all --quiet "$SERVICE" | head -n 1)"
  [[ -n "$container" ]] || die "no $SERVICE container: start the test stack first"
  email="$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$container" \
    | sed -n 's/^KN_BOOTSTRAP_ADMIN_EMAIL=//p')"
  link="$(link_of "$SERVICE")"
else
  # A new tenant whose admin is a tenant admin: one more bootstrap in a named one-off container,
  # whose own /tmp holds the new link until the container is removed.
  email="$TENANT_SLUG@example.com"
  name="acc-first-access-$TENANT_SLUG-$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')"
  remove_container() {
    local rc=$?
    docker rm -f "$name" >/dev/null 2>&1 || true
    rm -rf "$WORK"
    [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1
  }
  trap remove_container EXIT
  timeout "$RUN_TIMEOUT" "${COMPOSE_CMD[@]}" run --name "$name" --no-deps -T \
    -e "KN_BOOTSTRAP_TENANT_SLUG=$TENANT_SLUG" -e "KN_BOOTSTRAP_TENANT_NAME=Acceptance $TENANT_SLUG" \
    -e "KN_BOOTSTRAP_ADMIN_EMAIL=$email" "$SERVICE" >"$WORK/bootstrap.log" 2>&1 </dev/null \
    || die "kn bootstrap for $TENANT_SLUG failed: $(tail -n 3 "$WORK/bootstrap.log" | tr '\n' ' ')"
  link="$(docker cp "$name:$LINK_PATH" - 2>"$WORK/cp.err" | tar -xO 2>/dev/null)" \
    || die "kn bootstrap wrote no claim link for $TENANT_SLUG (does $TENANT_SLUG already have an admin with a password?)"
fi
remember_secret "$OIDC_PASSWORD"
[[ -n "$email" ]] || die "the admin's email is unknown (no KN_BOOTSTRAP_ADMIN_EMAIL in $SERVICE)"

link="$(printf '%s' "$link" | tr -d '[:space:]')"
remember_secret "$link"
remember_secret "${link#*#}"
[[ "$link" =~ ^(https?://[^/]+)(/.*)?/claim#[A-Za-z0-9_-]+$ ]] \
  || die "the file holds no claim link of a tenant issuer"
origin="${BASH_REMATCH[1]}"
claim_url="${link%%#*}"
issuer="${claim_url%/claim}"

# reach <url>: the URL on AUTH_BASE_URL when it is set (../identity/support/identity.ts `reach`).
reach() {
  if [[ -n "${AUTH_BASE_URL:-}" && "$1" == "$origin"* ]]; then
    printf '%s%s' "${AUTH_BASE_URL%/}" "${1#"$origin"}"
  else
    printf '%s' "$1"
  fi
}

# The claim page: a form with the hidden token field its script fills from the fragment.
# A one-off bootstrap commits before the running replicas observe the new tenant.
# Wait only for its read-only claim page's transient 404; never retry a redemption or a 403.
deadline=$((SECONDS + SETTLE_SECONDS))
while :; do
  status="$(curl -sS -o "$WORK/claim.html" -w '%{http_code}' --max-time 30 -H 'Accept: text/html' "$(reach "$claim_url")")"
  [[ -n "${TENANT_SLUG:-}" && "$status" == 404 && SECONDS -lt deadline ]] || break
  sleep 1
done
[[ "$status" == 200 ]] || die "GET the claim page answered $status"
# The action is HTML-escaped (`&#x2f;` for `/`): decode the entities a path can hold.
action="$(sed -n 's/.*<form method="post" action="\([^"]*\)".*/\1/p' "$WORK/claim.html" | head -n 1 \
  | sed -e 's/&#x2[fF];/\//g; s/&#47;/\//g; s/&#x3[dD];/=/g; s/&#x3[fF];/?/g; s/&amp;/\&/g')"
if [[ -z "$action" ]] || ! grep -q 'name="newPassword"' "$WORK/claim.html"; then
  die "the claim page has no form with a newPassword field"
fi
if [[ "$action" == /* ]]; then action="$origin$action"; fi

# The form post a browser sends: the token, the password twice, and the page's Origin. The
# token and the password reach curl on stdin, never as arguments.
# The page's 200 came from one replica; the post may reach another that has not yet observed the
# new tenant. That replica refuses the slug with a bodyless 404 before it reads the token
# (kn-identity web.rs `Refusal::NotFound`), so the link is still open: post again until the
# deadline. A 503 with Retry-After is a replica that could not answer yet (the edge or core busy,
# gate run 44772572476): nothing was redeemed, so post again after Retry-After (1 to 5 s) until
# the deadline too. Any other answer, a 404 with a body among them, is final.
while :; do
  status="$(CLAIM_TOKEN="${link#*#}" jq -rnj \
      '"token=\(env.CLAIM_TOKEN|@uri)&newPassword=\(env.OIDC_PASSWORD|@uri)&confirmPassword=\(env.OIDC_PASSWORD|@uri)"' \
    | curl -sS -o "$WORK/claimed.html" -D "$WORK/claimed.headers" -w '%{http_code}' --max-time 60 -H 'Accept: text/html' \
        -H 'Content-Type: application/x-www-form-urlencoded' -H "Origin: $origin" --data-binary @- \
        "$(reach "$action")")"
  ((SECONDS < deadline)) || break
  if [[ -n "${TENANT_SLUG:-}" && "$status" == 404 && ! -s "$WORK/claimed.html" ]]; then
    sleep 1
    continue
  fi
  retry_after="$(tr -d '\r' <"$WORK/claimed.headers" | sed -n 's/^[Rr]etry-[Aa]fter:[[:space:]]*\([0-9][0-9]*\)[[:space:]]*$/\1/p' | tail -n 1)"
  [[ "$status" == 503 && -n "$retry_after" ]] || break
  ((retry_after >= 1)) || retry_after=1
  ((retry_after <= 5)) || retry_after=5
  sleep "$retry_after"
done
title="$(sed -n 's/.*<title>\([^<]*\)<\/title>.*/\1/p' "$WORK/claimed.html" | head -n 1)"
# Tenant branding owns the browser title; the success heading identifies this response.
if [[ "$status" != 200 ]] || ! grep -Fq '<h1>Password set</h1>' "$WORK/claimed.html"; then
  errors="$(grep -o '<li>[^<]*</li>' "$WORK/claimed.html" | sed 's/<[^>]*>//g' | tr '\n' ';' || true)"
  die "the claim answered $status \"$title\"${errors:+ ($errors)}: a used or expired link means the admin already has a password (start over with \`down -v\`)"
fi

echo "identity-first-access: $email has a password; sign in at $issuer" >&2
echo "OIDC_ISSUER=$issuer"
echo "OIDC_USERNAME=$email"
FINISHED=1
