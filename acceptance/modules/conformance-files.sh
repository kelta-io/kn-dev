#!/usr/bin/env bash
# P6.11 — the conformance kit against kn-files, the Phase 6 native platform module (kn-dev spec
# p6/11 C6): the kn-files target of ./conformance.sh, alone. A script of its own so the gate list
# runs it on the split topology only: its twin, kn-files-conformance, is in
# compose/overlays/split.p6.gate.yaml alone, since the split binary reads core's internal API, which the
# kit does not serve (as conformance-p5.sh for kn-mcp and kn-observability).
set -euo pipefail
TARGETS=kn-files exec "$(dirname "${BASH_SOURCE[0]}")/conformance.sh" "$@"
