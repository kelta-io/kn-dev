#!/usr/bin/env bash
# Self-test of the `nats: true` steps in rust-ci.yml (spec p1/09a, X14): runs the start step as
# the template does, checks what it exported, then speaks the NATS protocol to NATS_URL from
# this machine (as the tests do from the runner) to create a JetStream stream and store a
# message in it. Then it runs the stop step and checks nothing is left behind.
# Usage: selftest-nats.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../workflows/rust-ci.yml"
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

start=$("${yq[@]}" '.jobs.rust.steps[] | select(.id == "nats") | .run' < "$workflow")
stop=$("${yq[@]}" '.jobs.rust.steps[] | select(.id == "nats-stop") | .run' < "$workflow")
[ -n "$start" ] && [ -n "$stop" ] || { echo "FAIL could not extract the nats steps"; exit 1; }
NATS_IMAGE=$("${yq[@]}" '.env.NATS_IMAGE' < "$workflow")
export NATS_IMAGE

work=$(mktemp -d)
export GITHUB_OUTPUT="$work/output" GITHUB_ENV="$work/env"
: > "$GITHUB_OUTPUT"
: > "$GITHUB_ENV"
id=""
cleanup() {
  exec 3>&-
  if [ -n "$id" ]; then ID=$id bash -c "$stop" > /dev/null 2>&1 || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

failures=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; failures=$((failures + 1)); }

bash -c "$start" && ok "start step succeeds" || bad "start step succeeds"
id=$(sed -n 's/^id=//p' "$GITHUB_OUTPUT")
[ -n "$id" ] || { echo "FAIL the start step wrote no id"; exit 1; }

nats_url=$(sed -n 's/^NATS_URL=//p' "$GITHUB_ENV")
[[ "$nats_url" =~ ^nats://([0-9.]+):([0-9]+)$ ]] \
  && ok "NATS_URL is nats://host:port" || bad "NATS_URL is nats://host:port ($nats_url)"
host=${BASH_REMATCH[1]:-}
port=${BASH_REMATCH[2]:-}

[ "$(docker inspect -f '{{.HostConfig.AutoRemove}} {{.Path}} {{index .Args 4}}' "$id-nats")" = "true timeout 7200" ] \
  && ok "the leak guard ends and removes the server after 2 h" \
  || bad "the leak guard ends and removes the server after 2 h"

# A minimal NATS client on fd 3. reply prints the payload of the next message on the inbox.
reply() {
  local line payload
  while IFS= read -r -t 5 line <&3; do
    line=${line%$'\r'}
    case "$line" in
      PING) printf 'PONG\r\n' >&3 ;;
      MSG\ *)
        IFS= read -r -t 5 payload <&3 || return 1
        printf '%s\n' "${payload%$'\r'}"
        return 0
        ;;
      -ERR*) echo "$line" >&2; return 1 ;;
    esac
  done
  return 1
}
request() {
  printf 'PUB %s _INBOX.selftest %d\r\n%s\r\n' "$1" "${#2}" "$2" >&3
  reply
}

if [ -n "$host" ] && exec 3<> "/dev/tcp/$host/$port"; then
  IFS= read -r -t 5 info <&3 || info=""
  [[ "$info" == INFO* && "$info" == *'"jetstream":true'* ]] \
    && ok "the server announces JetStream on NATS_URL" || bad "the server announces JetStream on NATS_URL"
  printf 'CONNECT {"verbose":false,"pedantic":false,"protocol":1}\r\nSUB _INBOX.selftest 1\r\n' >&3

  # shellcheck disable=SC2016 # $JS is the literal JetStream API subject prefix.
  created=$(request '$JS.API.STREAM.CREATE.SELFTEST' \
    '{"name":"SELFTEST","subjects":["selftest.>"],"storage":"file"}' || true)
  [[ "$created" == *'"type":"io.nats.jetstream.api.v1.stream_create_response"'* && "$created" != *'"error"'* ]] \
    && ok "a file-backed stream is created through NATS_URL" \
    || bad "a file-backed stream is created through NATS_URL ($created)"

  acked=$(request selftest.one 'hello' || true)
  [[ "$acked" == *'"stream":"SELFTEST"'* && "$acked" == *'"seq":1'* ]] \
    && ok "JetStream stores a published message" || bad "JetStream stores a published message ($acked)"
  exec 3>&-
else
  bad "NATS_URL accepts a connection"
fi

ID=$id bash -c "$stop" > /dev/null && ok "stop step succeeds" || bad "stop step succeeds"
left=$(docker ps -aq --filter "name=^$id-")
[ -z "$left" ] && ok "no container is left" || bad "no container is left ($left)"
docker network inspect "$id" > /dev/null 2>&1 && bad "the network is removed" || ok "the network is removed"
id=""

exit $((failures > 0))
