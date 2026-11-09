#!/usr/bin/env bash
# Builds the GitHub stand-in's image, runs it, waits for the admin API's health route and checks one
# HTTPS call against the committed CA: `smoke.sh [image tag] [docker build flags]`.
#
# The container publishes its two ports on a fresh network's gateway address, which both a local
# shell and a kn-runner pod reach (the runner shares its node's Docker daemon, see rust-ci.yml).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
image="${1:-kn-github-stand-in:smoke}"
shift || true
id="kn-stand-in-smoke-$$"

docker build -t "$image" "$@" "$here"

cleanup() {
  docker rm -f "$id" >/dev/null 2>&1 || true
  docker network rm "$id" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker network create "$id" >/dev/null
gateway="$(docker network inspect "$id" -f '{{(index .IPAM.Config 0).Gateway}}')"
docker run -d --name "$id" --network "$id" --sysctl net.ipv4.ip_unprivileged_port_start=0 \
  -p "$gateway::443" -p "$gateway::8080" --stop-timeout 5 "$image" >/dev/null
api_port="$(docker inspect -f '{{(index (index .NetworkSettings.Ports "443/tcp") 0).HostPort}}' "$id")"
admin_port="$(docker inspect -f '{{(index (index .NetworkSettings.Ports "8080/tcp") 0).HostPort}}' "$id")"
admin="http://$gateway:$admin_port"

healthy=0
for _ in $(seq 1 60); do
  if [ "$(curl -s --max-time 2 "$admin/_admin/health" || true)" = '{"ok":true}' ]; then
    healthy=1
    break
  fi
  sleep 0.5
done
if [ "$healthy" != 1 ]; then
  echo "the stand-in's admin API did not answer /_admin/health" >&2
  docker logs "$id" >&2 || true
  exit 1
fi

created="$(curl -sS --max-time 5 -o /dev/null -w '%{http_code}' -X POST "$admin/_admin/repos" \
  -H 'Content-Type: application/json' \
  -d '{"owner":"acme","name":"smoke","defaultBranch":"main","files":{"README.md":"# Smoke\n"},"tokens":[{"token":"smoke-token","push":true}]}')"
[ "$created" = 201 ] || { echo "POST /_admin/repos answered $created" >&2; exit 1; }

# The leaf verifies against the CA alone, for the name github-stand-in.
answer="$(curl -sS --max-time 5 --cacert "$here/certs/ca.test-only.pem" \
  --resolve "github-stand-in:$api_port:$gateway" -H 'Authorization: Bearer smoke-token' \
  "https://github-stand-in:$api_port/repos/acme/smoke")"
case "$answer" in
  *'"default_branch":"main"'*'"push":true'*) ;;
  *) echo "unexpected repository answer" >&2; exit 1 ;;
esac

# The admin API is not on the HTTPS listener.
status="$(curl -sS --max-time 5 -o /dev/null -w '%{http_code}' --cacert "$here/certs/ca.test-only.pem" \
  --resolve "github-stand-in:$api_port:$gateway" "https://github-stand-in:$api_port/_admin/health")"
[ "$status" = 404 ] || { echo "the HTTPS listener answered /_admin/health with $status" >&2; exit 1; }

# The process stops on SIGTERM within the stop timeout.
docker stop "$id" >/dev/null
code="$(docker inspect -f '{{.State.ExitCode}}' "$id")"
[ "$code" = 0 ] || { echo "the stand-in exited $code on SIGTERM" >&2; exit 1; }
echo "github-stand-in: ok"
