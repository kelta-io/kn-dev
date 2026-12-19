#!/usr/bin/env bash
# Runs only on first boot of an isolated analytics acceptance primary.
set -euo pipefail

psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname postgres <<'SQL'
CREATE ROLE kn_test_replication WITH LOGIN REPLICATION PASSWORD 'analytics-test-replication';
CREATE ROLE kn_test_analytics_monitor WITH LOGIN PASSWORD 'analytics-test-monitor';
ALTER ROLE kn_test_analytics_monitor SET default_transaction_read_only = on;
SQL
printf '\nhost replication kn_test_replication samenet scram-sha-256\n' >> "$PGDATA/pg_hba.conf"
