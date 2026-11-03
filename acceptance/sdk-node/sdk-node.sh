#!/usr/bin/env bash
# Installed-package probe; prepared by the authenticated host, never with GH access here.
set -euo pipefail
[[ -n "${KN_NODE_SDK_PREPARED:-}" && -n "${KN_NODE_SDK_DISTRIBUTION:-}" ]] || {
  printf '%s\n' 'FAIL installed Node SDK prepared transport missing' >&2; exit 1;
}
exec "${KN_GATE_PYTHON:-/opt/kn-gate-python/bin/python}" /work/scripts/node_sdk_probe.py \
  --distribution "$KN_NODE_SDK_DISTRIBUTION" --prepared "$KN_NODE_SDK_PREPARED"
