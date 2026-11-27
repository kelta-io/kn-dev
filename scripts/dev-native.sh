#!/usr/bin/env bash
# The dev stack with `kn` built and run on the host (.claude/docs/stacks.md → Native dev loop).
#
#   scripts/dev-native.sh            # postgres + nats in compose, then kn migrate, bootstrap, serve
#   KN_PROFILE=release scripts/dev-native.sh
#   ADMIN_PASSWORD=… scripts/dev-native.sh   # also runs scripts/stack-origin.sh once serve is ready
#
# Only Postgres and NATS run in Docker. `kn` is the host build of `cargo build -p kn` (incremental,
# no image), and the shell is Vite (`pnpm dev` in kn-shell/, http://localhost:5173), which the dev
# seed already admits as a sign-in origin. The environment is compose.yaml's own, read with
# `docker compose config`, so the dev values have one source: the service host names become
# localhost and the edge's signing key is the test-only file the compose secret mounts.
# `kn-migrate` and `kn-bootstrap` are idempotent, so the data volume is shared with the compose
# stack: an admin password already changed there keeps working here.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

profile="${KN_PROFILE:-dev}"
target_dir="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
bin="$target_dir/$([ "$profile" = dev ] && echo debug || echo "$profile")/kn"

# The compose `kn` and `kn-shell` hold port 8080; only the infrastructure stays up.
docker compose stop kn kn-shell >/dev/null 2>&1 || true
docker compose up -d --wait postgres nats

cargo build --locked --profile "$profile" -p kn --bin kn

# One service's environment from compose.yaml, rewritten for the host, as `export` lines.
env_of() {
  docker compose config --format json | python3 -c '
import json, os, shlex, sys
svc, root = sys.argv[1], sys.argv[2]
env = json.load(sys.stdin)["services"][svc].get("environment") or {}
swap = {
    "@postgres:5432": "@localhost:" + os.environ.get("KN_DEV_POSTGRES_PORT", "5432"),
    "nats://nats:4222": "nats://localhost:" + os.environ.get("KN_DEV_NATS_PORT", "4222"),
    "/run/secrets/kn_edge_assertion_signing_key": root + "/compose/kn/edge-assertion-signing-key.test-only.pem",
    "http://kn-shell:8080": "http://localhost:5173",
}
for k, v in sorted(env.items()):
    v = "" if v is None else str(v)
    for a, b in swap.items():
        v = v.replace(a, b)
    print(f"export {k}={shlex.quote(v)}")
' "$1" "$root"
}

run() {
  local svc="$1"; shift
  ( eval "$(env_of "$svc")"; exec "$bin" "$@" )
}

run kn-migrate migrate
run kn-bootstrap bootstrap

origin="http://localhost:${KN_DEV_HTTP_PORT:-8080}"
children=()
cli_dir=""
cleanup() {
  # ${a[@]+…}: macOS's bash 3.2 calls an empty array unset under `set -u`.
  for pid in ${children[@]+"${children[@]}"}; do kill "$pid" 2>/dev/null || true; done
  if [[ -n "$cli_dir" ]]; then rm -rf "$cli_dir"; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# /cli/config.json, which `kelta auth login` reads (spec p5/19): the kn-cli image's own entrypoint
# writes it, from the same issuer base, and a static server on loopback serves it. The edge routes
# /cli/** to KN_CLI_URL, as in the Phase 5 stacks.
cli_dir="$(mktemp -d)"
mkdir -p "$cli_dir/cli"
eval "$(env_of kn | grep '^export KELTA_AUTH_ISSUER_URI=')"
sh kn-cli/docker/entrypoint.sh --print 0.0.0-dev >"$cli_dir/cli/config.json"
cli_port="${KN_DEV_CLI_PORT:-8091}"
python3 -m http.server --bind 127.0.0.1 --directory "$cli_dir" "$cli_port" >/dev/null 2>&1 &
children+=("$!")

echo "kn serve: $origin (shell: pnpm dev in kn-shell/, http://localhost:5173)"
(
  eval "$(env_of kn)"
  export KN_CLI_URL="http://127.0.0.1:$cli_port"
  exec "$bin" serve
) &
children+=("$!")
serve_pid="$!"

# platform.public-base-url (native module calls sign with it, and claim links use it) and the stack
# origin in the shell's sign-in client: scripts/stack-origin.sh, signed in as the platform admin.
# A rerun changes nothing.
until curl -sf -o /dev/null "$origin/actuator/health/readiness"; do
  kill -0 "$serve_pid" 2>/dev/null || { wait "$serve_pid"; exit $?; }
  sleep 1
done
if [[ -n "${ADMIN_PASSWORD:-}" ]]; then
  STACK_ORIGIN="$origin" scripts/stack-origin.sh || echo "dev-native: scripts/stack-origin.sh failed; kn keeps serving" >&2
else
  echo "dev-native: ready. Once: ADMIN_PASSWORD=<the admin's password> scripts/stack-origin.sh sets platform.public-base-url (kn-mcp and other native modules need it)" >&2
fi
wait "$serve_pid"
