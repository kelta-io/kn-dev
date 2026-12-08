#!/usr/bin/env bash
# P5.23 — the conformance kit against the Phase 5 native modules (kn-dev spec p5/23 C9): the
# kn-mcp and kn-observability targets of ./conformance.sh, alone. A script of its own so the gate
# list runs it on the split topology only: their twins, kn-mcp-conformance and
# kn-observability-conformance, are in compose/overlays/split.p5.gate.yaml alone, since each split binary
# reads core's internal API, which the kit does not serve.
set -euo pipefail
TARGETS="kn-mcp kn-observability" exec "$(dirname "${BASH_SOURCE[0]}")/conformance.sh" "$@"
