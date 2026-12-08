#!/usr/bin/env bash
# Generates the SNS fixture's test-only certificates (kn-dev spec p5/13 Annex B) into certs/:
#
#   ca.test-only.pem                the CA certificate the Phase 5 test stacks trust
#   sns-fixture.test-only.pem       the HTTPS server's certificate, for the host sns-fixture only
#   sns-fixture-key.test-only.pem   its private key
#   sns-signing.test-only.pem       the SNS signing certificate (RSA 2048, subject sns-fixture)
#   sns-signing-key.test-only.pem   its private key, which support/sns-fixture.ts signs with
#
# The CA can vouch for one name only: its nameConstraints extension (critical) permits
# DNS:sns-fixture and nothing else, and pathlen:0 forbids intermediates. Its private key lives
# only in a mktemp directory that is removed on exit, so no one can mint another certificate under
# it, even with this repository. Running the script again replaces every file with a new CA; then
# rebuild compose/test-ca-bundle.test-only.pem (compose/overlays/p4.test.yaml says how). The CA and the
# server use ECDSA P-256; the signing key is RSA 2048, as SNS's is (kn-notify refuses a shorter
# one). About 20 years of validity, so the committed files keep working. Usage: gen-certs.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
out="$here/certs"
days=7305
host="sns-fixture"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
umask 077

cat > "$work/ca.cnf" <<CNF
[req]
distinguished_name = dn
prompt = no
x509_extensions = ca

[dn]
CN = Kelta Next SNS fixture test-only CA

[ca]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
nameConstraints = critical,permitted;DNS:$host
subjectKeyIdentifier = hash
CNF

cat > "$work/leaf.ext" <<CNF
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:$host
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always
CNF

# A positive 128-bit serial (the top bit cleared).
serial() { printf '0x%s' "$(openssl rand -hex 16 | sed 's/^./7/')"; }

# issue <name> <key file>: a leaf for $host under the CA.
issue() {
  openssl req -new -key "$2" -subj "/CN=$host" -out "$work/$1.csr"
  openssl x509 -req -in "$work/$1.csr" -CA "$work/ca.pem" -CAkey "$work/ca-key.pem" \
    -set_serial "$(serial)" -days "$((days - 5))" -sha256 -extfile "$work/leaf.ext" \
    -out "$work/$1.pem"
  openssl verify -CAfile "$work/ca.pem" "$work/$1.pem" >/dev/null
}

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$work/ca-key.pem"
openssl req -new -x509 -config "$work/ca.cnf" -key "$work/ca-key.pem" -sha256 -days "$days" \
  -set_serial "$(serial)" -out "$work/ca.pem"

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$work/server-key.pem"
issue server "$work/server-key.pem"
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$work/signing-key.pem"
issue signing "$work/signing-key.pem"

umask 022
mkdir -p "$out"
chmod 0755 "$out"
cp "$work/ca.pem" "$out/ca.test-only.pem"
cp "$work/server.pem" "$out/$host.test-only.pem"
cp "$work/server-key.pem" "$out/$host-key.test-only.pem"
cp "$work/signing.pem" "$out/sns-signing.test-only.pem"
cp "$work/signing-key.pem" "$out/sns-signing-key.test-only.pem"
# The leaf keys are test-only and committed; support/sns-fixture.ts reads them.
chmod 0644 "$out"/*.test-only.pem
echo "wrote certs/ca.test-only.pem and the server and signing certificates and keys;" \
  "the CA's private key is gone"
