# Sourced by the other scripts. Connects with the host's psql/pgbench over TCP to the
# container's published loopback port. (`docker exec` hung on the spike host when systemd was
# stuck in D state, so nothing here relies on it.)
name="${KN_PG_CONTAINER:-kn-spike-l-pg}"
export PGHOST=127.0.0.1
export PGUSER=postgres
export PGPASSWORD=spike-superuser
if [[ -z "${PGPORT:-}" ]]; then
  PGPORT="$(docker port "$name" 5432/tcp 2>/dev/null | head -1 | sed 's/.*://')"
  export PGPORT
fi
psqlc() { psql -v ON_ERROR_STOP=1 -q "$@"; }
export PGOPTIONS='-c client_min_messages=warning'
