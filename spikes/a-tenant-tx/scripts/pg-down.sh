#!/usr/bin/env bash
# Removes the spike containers (PgBouncer, Postgres) and their network. Safe to run twice.
docker rm -f "${KN_PGB_CONTAINER:-kn-spike-a-pgb}" "${KN_PG_CONTAINER:-kn-spike-a-pg}" >/dev/null 2>&1 || true
docker network rm "${KN_SPIKE_NET:-kn-spike-a-net}" >/dev/null 2>&1 || true
