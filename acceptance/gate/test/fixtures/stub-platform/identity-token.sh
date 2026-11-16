#!/usr/bin/env bash
# Test stub of acceptance/platform/identity-token.sh (fixtures.test.mjs, env.test.mjs): an unsigned JWT
# whose payload names the account, its issuer and the client, with the client's lifetime
# (60 s for kn-gate-expiring, else 7200 s). The seeded CLI client, kelta-cli, has refresh tokens
# (spec p5/19 C11): its sign-ins print a REFRESH_TOKEN too, `rt-` plus 24 random hex digits.
# Refuses a password other than the one STUB_LOG recorded for the account, when it recorded one.
set -euo pipefail
[[ -n "${ISSUER:-}" && -n "${USERNAME:-}" && -n "${PASSWORD:-}" && -n "${CLIENT_ID:-}" ]] \
  || { echo "stub: set ISSUER, USERNAME, PASSWORD and CLIENT_ID" >&2; exit 1; }
if [[ -n "${STUB_LOG:-}" && -f "$STUB_LOG" ]]; then
  known="$(awk -F'\t' -v u="$USERNAME" '$2 == u { p = $3 } END { print p }' "$STUB_LOG")"
  [[ -z "$known" || "$known" == "$PASSWORD" ]] || { echo "stub: wrong password for $USERNAME" >&2; exit 1; }
fi
b64url() { base64 -w0 | tr '+/' '-_' | tr -d '='; }
ttl=7200
[[ "$CLIENT_ID" == kn-gate-expiring ]] && ttl=60
jwt() {
  local payload
  payload="$(jq -cn --arg sub "$USERNAME" --arg iss "$ISSUER" --arg client "$CLIENT_ID" --arg kind "$1" \
    --argjson exp "$(($(date +%s) + ttl))" '{sub: $sub, iss: $iss, client_id: $client, kind: $kind, exp: $exp}')"
  printf '%s.%s.%s' "$(printf '{"alg":"none"}' | b64url)" "$(printf '%s' "$payload" | b64url)" "$(head -c 8 /dev/urandom | b64url)"
}
echo "ACCESS_TOKEN=$(jwt access)"
echo "ID_TOKEN=$(jwt id)"
[[ "$CLIENT_ID" != kelta-cli ]] || echo "REFRESH_TOKEN=rt-$(od -An -N12 -tx1 /dev/urandom | tr -d ' \n')"
