#!/usr/bin/env bash
# Self-signed TLS certificate for the provider (CN/SAN kn-spike-e-op, localhost, 127.0.0.1).
# The conformance suite trusts any server certificate, so no CA is needed.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
D="$HERE/fixtures/tls"
mkdir -p "$D"
[[ -f "$D/op.crt" ]] && exit 0
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 30 \
  -keyout "$D/op.key" -out "$D/op.crt" -subj '/CN=kn-spike-e-op' \
  -addext 'subjectAltName=DNS:kn-spike-e-op,DNS:localhost,IP:127.0.0.1' 2>/dev/null
chmod 644 "$D/op.key"   # read by the container user; synthetic, local-only key
echo "wrote $D/op.crt"
