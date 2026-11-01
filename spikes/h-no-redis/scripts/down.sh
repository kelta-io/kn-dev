#!/usr/bin/env bash
# Removes the spike container and its anonymous volume. Safe to run twice.
docker rm -f -v "${KN_NATS_CONTAINER:-kn-spike-h-nats}" >/dev/null 2>&1 || true
