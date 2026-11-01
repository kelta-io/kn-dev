#!/usr/bin/env bash
# Removes the spike containers and their anonymous volumes. Safe to run twice.
docker rm -f -v "${KN_PG_CONTAINER:-kn-spike-j-pg}" "${KN_NATS_CONTAINER:-kn-spike-j-nats}" >/dev/null 2>&1 || true
