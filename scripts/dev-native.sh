#!/usr/bin/env bash
# The dev stack with `kn` built and run on the host (.claude/docs/stacks.md → Native dev loop).
#
#   scripts/dev-native.sh            # postgres + nats in compose, then kn migrate, bootstrap, serve
#   KN_PROFILE=release scripts/dev-native.sh
#   ADMIN_PASSWORD=… scripts/dev-native.sh   # only when Vite's port is not 5173: adds its origin
#   scripts/dev-native.sh env        # prints this checkout's ports and compose project, as exports
#   scripts/dev-native.sh down       # a linked worktree only: removes its postgres, nats and data
#
# It is the stack of `./dev`, with `kn` from this checkout: the same compose project, ports and
# data (`./dev env` prints them). So each linked git worktree has its own, and sessions in
# different worktrees never share a port or a database. COMPOSE_PROJECT_NAME or a KN_DEV_*_PORT
# set by the caller wins. A linked worktree's postgres and nats stop when the script exits; their
# data stays until `down`.
#
# Only Postgres and NATS run in Docker. `kn` is the host build of `cargo build -p kn` (incremental,
# no image), and the shell is Vite (`pnpm dev` in kn-shell/, http://localhost:5173), which the dev
# seed already admits as a sign-in origin. The environment is compose.yaml's own, read with
# `docker compose config`, so the dev values have one source: the service host names become
# localhost and the edge's signing key is the test-only file the compose secret mounts.
# `kn bootstrap` writes the stack's own address, so the edge's origin signs in too, with the dev
# password of compose.yaml until somebody changes it (spec ops/dev-quickstart C1, C4, C7).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

# The compose project and the ports of this checkout's stack: `dev` decides, for both commands
# (spec ops/dev-quickstart R14).
settings="$(./dev env)"
eval "$settings"

case "${1:-up}" in
  up) ;;
  env)
    printf '%s\n' "$settings"
    exit 0
    ;;
  down)
    # The main checkout's data is the developer's: only `./dev reset` deletes it, after asking.
    if [[ "$COMPOSE_PROJECT_NAME" != kelta-next-* ]]; then
      echo "dev-native: down removes only a linked worktree's own stack; ./dev reset asks first" >&2
      exit 2
    fi
    exec ./dev reset --yes
    ;;
  *)
    echo "usage: $0 [up|env|down]" >&2
    exit 2
    ;;
esac

profile="${KN_PROFILE:-dev}"
target_dir="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
bin="$target_dir/$([ "$profile" = dev ] && echo debug || echo "$profile")/kn"

children=()
cli_dir=""
cleanup() {
  # ${a[@]+…}: macOS's bash 3.2 calls an empty array unset under `set -u`.
  for pid in ${children[@]+"${children[@]}"}; do kill "$pid" 2>/dev/null || true; done
  if [[ -n "$cli_dir" ]]; then rm -rf "$cli_dir"; fi
  if [[ "$COMPOSE_PROJECT_NAME" == kelta-next-* ]]; then docker compose stop postgres nats >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# The `kn` of `./dev` holds the same port; only the infrastructure stays up.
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
    "@postgres:5432": "@localhost:" + os.environ["KN_DEV_POSTGRES_PORT"],
    "nats://nats:4222": "nats://localhost:" + os.environ["KN_DEV_NATS_PORT"],
    "/run/secrets/kn_edge_assertion_signing_key": root + "/compose/kn/edge-assertion-signing-key.test-only.pem",
    "http://kn-shell:8080": "http://localhost:" + os.environ["KN_DEV_SHELL_PORT"],
}
for k, v in sorted(env.items()):
    v = "" if v is None else str(v)
    for a, b in swap.items():
        v = v.replace(a, b)
    print(f"export {k}={shlex.quote(v)}")
' "$1" "$root"
}

# `kn` refuses a KN_* variable it does not know, so this script's own never reach it.
drop_script_env() {
  unset KN_PROFILE ${!KN_DEV_@}
}

run() {
  local svc="$1"; shift
  ( eval "$(env_of "$svc")"; drop_script_env; exec "$bin" "$@" )
}

run kn-migrate migrate
run kn-bootstrap bootstrap

origin="http://localhost:$KN_DEV_HTTP_PORT"
shell_origin="http://localhost:$KN_DEV_SHELL_PORT"
# /cli/config.json, which `kelta auth login` reads (spec p5/19): the kn-cli image's own entrypoint
# writes it, from the same issuer base, and a static server on loopback serves it. The edge routes
# /cli/** to KN_CLI_URL, as in the Phase 5 stacks.
cli_dir="$(mktemp -d)"
mkdir -p "$cli_dir/cli"
eval "$(env_of kn | grep '^export KELTA_AUTH_ISSUER_URI=')"
sh kn-cli/docker/entrypoint.sh --print 0.0.0-dev >"$cli_dir/cli/config.json"
cli_port="$KN_DEV_CLI_PORT"
python3 -m http.server --bind 127.0.0.1 --directory "$cli_dir" "$cli_port" >/dev/null 2>&1 &
children+=("$!")

echo "kn serve: $origin"
echo "shell:    $shell_origin, from: KN_SHELL_DEV_EDGE=$origin pnpm --filter kn-shell run dev --port $KN_DEV_SHELL_PORT"
(
  eval "$(env_of kn)"
  export KN_CLI_URL="http://127.0.0.1:$cli_port"
  export SERVER_PORT="$KN_DEV_HTTP_PORT"
  drop_script_env
  exec "$bin" serve
) &
children+=("$!")
serve_pid="$!"

until curl -sf -o /dev/null "$origin/actuator/health/readiness"; do
  kill -0 "$serve_pid" 2>/dev/null || { wait "$serve_pid"; exit $?; }
  sleep 1
done
# The seed lists Vite's default origin and kn-identity accepts the edge's own, so only a moved shell
# is added: scripts/stack-origin.sh, signed in as the platform admin. A rerun changes nothing. The
# edge's origin goes last, because each run writes its own as platform.public-base-url.
if [[ "$KN_DEV_SHELL_PORT" == 5173 ]]; then
  echo "dev-native: ready" >&2
elif [[ -n "${ADMIN_PASSWORD:-}" ]]; then
  (
    STACK_ORIGIN="$shell_origin" API_ORIGIN="$origin" ISSUER="$origin/auth/${KN_DEV_TENANT_SLUG:-dev}" \
      scripts/stack-origin.sh || exit 1
    ADMIN_PASSWORD="${NEW_PASSWORD:-$ADMIN_PASSWORD}" STACK_ORIGIN="$origin" scripts/stack-origin.sh
  ) || echo "dev-native: scripts/stack-origin.sh failed; kn keeps serving" >&2
else
  echo "dev-native: ready. Vite's port is $KN_DEV_SHELL_PORT, not 5173, so it cannot sign in yet: start this once with ADMIN_PASSWORD=<the admin's password>, which adds $shell_origin" >&2
fi
wait "$serve_pid"
