#!/usr/bin/env bash
set -euo pipefail

install -d -m 0700 -o postgres -g postgres "$PGDATA"
if [[ ! -s "$PGDATA/PG_VERSION" ]]; then
  gosu postgres pg_basebackup \
    -d 'host=postgres user=kn_test_replication password=analytics-test-replication application_name=analytics-acceptance' \
    -D "$PGDATA" -X stream -R
fi
exec gosu postgres postgres -c 'listen_addresses=*' -c hot_standby=on
