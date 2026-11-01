#!/usr/bin/env bash
# Removes the spike container. Safe to run twice.
docker rm -f "${KN_PG_CONTAINER:-kn-spike-l-pg}" >/dev/null 2>&1 || true
