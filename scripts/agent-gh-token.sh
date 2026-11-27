#!/usr/bin/env bash
# Prints a one-hour installation token of the GitHub App `kelta-agents` (spec ops/monorepo D11,
# Q1), so agent sessions push and open pull requests as the App, and Craig's approval of a
# security path can count (GitHub never counts a pull request author's own approval).
#
#   export GH_TOKEN=$(scripts/agent-gh-token.sh)
#   git -c credential.helper= -c "credential.helper=!f() { echo username=x-access-token; echo password=$GH_TOKEN; }; f" push …
#
# Reads, on each agent machine (worker-01, Craig's Mac; never a repo secret):
#   ~/.config/kelta-agents/app.pem   the App's private key, mode 0600
#   ~/.config/kelta-agents/app.env   APP_ID=<id> and INSTALLATION_ID=<id> (kn-dev's installation)
# Commits keep their author (git config user.*); only the pusher and the PR author are the App.
# The token never reaches stdout's neighbours: nothing else is printed, nothing is logged.
set -euo pipefail
dir=${KELTA_AGENTS_DIR:-$HOME/.config/kelta-agents}
key=$dir/app.pem
env=$dir/app.env
[[ -r $key && -r $env ]] || { echo "agent-gh-token.sh: need $key and $env" >&2; exit 78; }
[[ $(stat -c %a "$key" 2>/dev/null || stat -f %Lp "$key") == 600 ]] || { echo "agent-gh-token.sh: $key must be mode 0600" >&2; exit 78; }
# shellcheck source=/dev/null
. "$env"
: "${APP_ID:?APP_ID missing in $env}" "${INSTALLATION_ID:?INSTALLATION_ID missing in $env}"

b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
now=$(date +%s)
header=$(printf '{"alg":"RS256","typ":"JWT"}' | b64url)
# iat 60 s in the past for clock skew; GitHub accepts at most 10 minutes.
payload=$(printf '{"iat":%d,"exp":%d,"iss":"%s"}' $((now - 60)) $((now + 540)) "$APP_ID" | b64url)
signature=$(printf '%s.%s' "$header" "$payload" | openssl dgst -sha256 -sign "$key" -binary | b64url)
jwt="$header.$payload.$signature"

curl -sSf --max-time 30 -X POST \
  -H "Authorization: Bearer $jwt" -H "Accept: application/vnd.github+json" \
  -H "X-GitHub-Api-Version: 2022-11-28" \
  "https://api.github.com/app/installations/$INSTALLATION_ID/access_tokens" |
  python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])'
