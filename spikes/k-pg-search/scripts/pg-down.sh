#!/usr/bin/env bash
# Removes every container and the network this spike creates. Results in out/ are kept.
source "$(dirname "$0")/lib.sh"
docker rm -f "$K_PG" "$K_STANDBY" >/dev/null 2>&1 || true
docker network rm "$K_NET" >/dev/null 2>&1 || true
docker volume ls -q --filter name=kn-spike-k- | xargs -r docker volume rm >/dev/null
echo "spike k containers and network removed"
