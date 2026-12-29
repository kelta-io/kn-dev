#!/usr/bin/env bash
# The dev stack with `kn` built and run on the host (.claude/docs/stacks.md → Native dev loop).
#
#   scripts/dev-native.sh            # postgres + nats in compose, then kn migrate, bootstrap, serve
#   KN_PROFILE=release scripts/dev-native.sh
#   ADMIN_PASSWORD=… scripts/dev-native.sh   # also runs scripts/stack-origin.sh once serve is ready
#   scripts/dev-native.sh env        # prints this checkout's ports and compose project, as exports
#   scripts/dev-native.sh down       # a linked worktree only: removes its postgres, nats and data
#
# Each linked git worktree has its own stack, so sessions in different worktrees never share a
# port or a database: its own compose project and a block of ports, chosen at the first run and
# kept in the worktree's git directory. The main checkout keeps the project `kelta-next` and the
# default ports. COMPOSE_PROJECT_NAME or a KN_DEV_*_PORT set by the caller wins. A linked
# worktree's postgres and nats stop when the script exits; their data stays until `down`.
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

git_dir="$(git rev-parse --absolute-git-dir)"
common_dir="$(cd "$(git rev-parse --git-common-dir)" && pwd -P)"
linked=""
if [[ "$(cd "$git_dir" && pwd -P)" != "$common_dir" ]]; then linked=1; fi

# The first port of a linked worktree's block (http, postgres, nats, the shell, the CLI config).
# It starts from a hash of the path and skips a block another worktree has or a program listens on.
choose_block() {
  python3 - "$root" "$common_dir" <<'PY'
import glob, pathlib, socket, sys, zlib
root, common = sys.argv[1], sys.argv[2]
taken = {pathlib.Path(f).read_text().strip() for f in glob.glob(f"{common}/worktrees/*/kn-dev-native-port")}
def free(port):
    with socket.socket() as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            s.bind(("127.0.0.1", port))
        except OSError:
            return False
    return True
first = zlib.crc32(root.encode()) % 1000
for i in range(1000):
    base = 20000 + (first + i) % 1000 * 10
    if str(base) not in taken and all(free(base + n) for n in range(5)):
        print(base)
        break
else:
    sys.exit("dev-native: no free block of ports between 20000 and 29999")
PY
}

if [[ -n "$linked" ]]; then
  port_file="$git_dir/kn-dev-native-port"
  if [[ ! -s "$port_file" ]]; then
    block="$(choose_block)"
    printf '%s\n' "$block" >"$port_file"
  fi
  block="$(cat "$port_file")"
  export COMPOSE_PROJECT_NAME="${COMPOSE_PROJECT_NAME:-kn-native-$block}"
  export KN_DEV_HTTP_PORT="${KN_DEV_HTTP_PORT:-$block}"
  export KN_DEV_POSTGRES_PORT="${KN_DEV_POSTGRES_PORT:-$((block + 1))}"
  export KN_DEV_NATS_PORT="${KN_DEV_NATS_PORT:-$((block + 2))}"
  export KN_DEV_SHELL_PORT="${KN_DEV_SHELL_PORT:-$((block + 3))}"
  export KN_DEV_CLI_PORT="${KN_DEV_CLI_PORT:-$((block + 4))}"
else
  export COMPOSE_PROJECT_NAME="${COMPOSE_PROJECT_NAME:-kelta-next}"
  export KN_DEV_HTTP_PORT="${KN_DEV_HTTP_PORT:-8080}"
  export KN_DEV_POSTGRES_PORT="${KN_DEV_POSTGRES_PORT:-5432}"
  export KN_DEV_NATS_PORT="${KN_DEV_NATS_PORT:-4222}"
  export KN_DEV_SHELL_PORT="${KN_DEV_SHELL_PORT:-5173}"
  export KN_DEV_CLI_PORT="${KN_DEV_CLI_PORT:-8091}"
fi

case "${1:-up}" in
  up) ;;
  env)
    for name in COMPOSE_PROJECT_NAME KN_DEV_HTTP_PORT KN_DEV_POSTGRES_PORT KN_DEV_NATS_PORT \
      KN_DEV_SHELL_PORT KN_DEV_CLI_PORT; do
      printf 'export %s=%q\n' "$name" "${!name}"
    done
    exit 0
    ;;
  down)
    # The main checkout's volume is the compose dev stack's: never deleted from here.
    if [[ -z "$linked" || "$COMPOSE_PROJECT_NAME" != "kn-native-$block" ]]; then
      echo "dev-native: down removes only a linked worktree's own stack" >&2
      exit 2
    fi
    exec docker compose down -v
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
  if [[ -n "$linked" ]]; then docker compose stop postgres nats >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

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

# platform.public-base-url (native module calls sign with it, and claim links use it) and the stack
# origin in the shell's sign-in client: scripts/stack-origin.sh, signed in as the platform admin.
# A rerun changes nothing.
until curl -sf -o /dev/null "$origin/actuator/health/readiness"; do
  kill -0 "$serve_pid" 2>/dev/null || { wait "$serve_pid"; exit $?; }
  sleep 1
done
if [[ -n "${ADMIN_PASSWORD:-}" ]]; then
  # The seed admits only Vite's default origin, so a moved shell is added too. The edge's origin
  # goes last: each run writes its own as platform.public-base-url.
  (
    if [[ "$KN_DEV_SHELL_PORT" != 5173 ]]; then
      STACK_ORIGIN="$shell_origin" API_ORIGIN="$origin" ISSUER="$origin/auth/${KN_DEV_TENANT_SLUG:-dev}" \
        scripts/stack-origin.sh || exit 1
      ADMIN_PASSWORD="${NEW_PASSWORD:-$ADMIN_PASSWORD}"
    fi
    STACK_ORIGIN="$origin" scripts/stack-origin.sh
  ) || echo "dev-native: scripts/stack-origin.sh failed; kn keeps serving" >&2
else
  echo "dev-native: ready. Once per stack, start it with ADMIN_PASSWORD=<the admin's password> (and NEW_PASSWORD at the first sign-in): it adds the origins the shell signs in from and sets platform.public-base-url (kn-mcp and other native modules need it)" >&2
fi
wait "$serve_pid"
