#!/usr/bin/env bash
# Starts the primary from the custom image and bootstraps roles, database and extensions.
source "$(dirname "$0")/lib.sh"
start_pg "$K_PG"
docker exec -i "$K_PG" psql -X -q -v ON_ERROR_STOP=1 -h /tmp -U postgres -d postgres < "$K_ROOT/sql/bootstrap.sql"
echo "primary $K_PG up on 127.0.0.1:$(host_port "$K_PG")"
