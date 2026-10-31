# Shared settings for spike (k). Source this file; do not run it.
# Every container, volume and network carries the prefix kn-spike-k-. Ports bind 127.0.0.1 only.
set -euo pipefail
K_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
K_OUT="$K_ROOT/out"
K_DATA="${KN_SPIKE_K_DATA:-$K_ROOT/data}"     # downloaded datasets (untrusted, gitignored)
K_IMAGE="${KN_SPIKE_K_IMAGE:-kn-spike-k-pg:18.6-pgsearch-0.26.4}"
K_NET="kn-spike-k-net"
K_PG="kn-spike-k-pg"          # primary
K_STANDBY="kn-spike-k-standby" # streaming replica (replication test only)
K_DB="kn_spike"
mkdir -p "$K_OUT"

# psql inside a container over its unix socket. Usage: kpsql <container> <user> [psql args...]
kpsql() {
  local c="$1" u="$2"; shift 2
  docker exec -i "$c" psql -X -q -v ON_ERROR_STOP=1 -h /tmp -U "$u" -d "$K_DB" "$@"
}
su_psql()  { kpsql "$K_PG" postgres "$@"; }
app_psql() { kpsql "$K_PG" kn_app "$@"; }

# Starts a Postgres container from the custom image: initdb on first start, then postgres.
# The CNPG image has no entrypoint of its own (the operator drives it), so we drive it here.
# Memory is capped: the host is shared with other spikes.
start_pg() {
  local name="$1"; shift
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network inspect "$K_NET" >/dev/null 2>&1 || docker network create "$K_NET" >/dev/null
  docker run -d --name "$name" --network "$K_NET" --memory 8g --cpus 8 --shm-size 1g \
    -p 127.0.0.1::5432 --entrypoint bash "$K_IMAGE" -c "$(cat <<'INNER'
set -e
export PGDATA=/var/lib/postgresql/data/pgdata
if [ ! -s "$PGDATA/PG_VERSION" ]; then
  mkdir -p "$PGDATA"
  initdb -D "$PGDATA" -U postgres --encoding=UTF8 --locale=C.UTF-8 --auth-local=trust --auth-host=scram-sha-256 >/dev/null
  cat >> "$PGDATA/pg_hba.conf" <<HBA
host all all 0.0.0.0/0 scram-sha-256
host replication all 0.0.0.0/0 scram-sha-256
HBA
fi
exec postgres -D "$PGDATA" \
  -c listen_addresses='*' -c unix_socket_directories=/tmp \
  -c shared_preload_libraries=pg_stat_statements,pg_search \
  -c shared_buffers=2GB -c work_mem=64MB -c maintenance_work_mem=1GB \
  -c effective_cache_size=4GB -c random_page_cost=1.1 \
  -c max_connections=100 -c max_worker_processes=16 -c max_parallel_workers=8 \
  -c max_parallel_workers_per_gather=4 -c max_parallel_maintenance_workers=4 \
  -c wal_level=replica -c max_wal_senders=5 -c max_wal_size=4GB -c checkpoint_timeout=15min \
  -c hot_standby=on -c hot_standby_feedback=on -c jit=off
INNER
)" >/dev/null
  wait_ready "$name"
}

wait_ready() {
  local name="$1"
  for _ in $(seq 1 120); do
    if docker exec "$name" pg_isready -h /tmp -U postgres -q 2>/dev/null; then return 0; fi
    sleep 0.5
  done
  echo "postgres in $name did not become ready" >&2; docker logs "$name" >&2; return 1
}

host_port() { docker port "$1" 5432/tcp | head -1 | sed 's/.*://'; }
