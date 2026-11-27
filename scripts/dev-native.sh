#!/usr/bin/env bash
# The dev stack with `kn` built and run on the host (.claude/docs/stacks.md → Native dev loop).
#
#   scripts/dev-native.sh            # postgres + nats in compose, then kn migrate, bootstrap, serve
#   KN_PROFILE=release scripts/dev-native.sh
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
echo "kn serve: http://localhost:${KN_DEV_HTTP_PORT:-8080} (shell: pnpm dev in kn-shell/, http://localhost:5173)"
eval "$(env_of kn)"
exec "$bin" serve
