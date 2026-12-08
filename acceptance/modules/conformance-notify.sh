#!/usr/bin/env bash
# P4.15 — the conformance kit against kn-notify, a native module (kn-dev spec p4/15 C6, C7): the
# kn-notify target of ./conformance.sh, alone. A script of its own so the gate list runs it on the
# split topology only: its replica, kn-notify-conformance, is in compose/overlays/split.p4.gate.yaml alone.
set -euo pipefail
TARGETS=kn-notify exec "$(dirname "${BASH_SOURCE[0]}")/conformance.sh" "$@"
