#!/usr/bin/env bash
# Generates the client document host's test-only certificates (kn-dev spec p8/07 §6: the static
# HTTPS service `client-docs` that publishes the URL clients' metadata documents) into certs/:
#
#   ca.test-only.pem                    the CA certificate; compose/test-ca-bundle.test-only.pem holds it
#   client-docs.test.test-only.pem      the leaf certificate, for the host client-docs.test only
#   client-docs.test-key.test-only.pem  the leaf's private key
#
# The CA can vouch for one name only: its nameConstraints extension (critical) permits
# DNS:client-docs.test and nothing else (so not app.client-docs.test either), and pathlen:0 forbids
# intermediates. Its private key lives only in a mktemp directory that is removed on exit, so no
# one can mint another certificate under it, even with this repository. Running the script again
# replaces all three files with a new CA. ECDSA P-256 with SHA-256 throughout; about 20 years of
# validity, so the committed files keep working. After a run, rebuild
# compose/test-ca-bundle.test-only.pem (compose/overlays/p4.test.yaml says how). Usage: gen-certs.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
out="$here/certs"
days=7305
host="client-docs.test"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
umask 077

cat > "$work/ca.cnf" <<CNF
[req]
distinguished_name = dn
prompt = no
x509_extensions = ca

[dn]
CN = Kelta Next client document host test-only CA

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

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$work/ca-key.pem"
openssl req -new -x509 -config "$work/ca.cnf" -key "$work/ca-key.pem" -sha256 -days "$days" \
  -set_serial "$(serial)" -out "$work/ca.pem"

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$work/leaf-key.pem"
openssl req -new -key "$work/leaf-key.pem" -subj "/CN=$host" -out "$work/leaf.csr"
openssl x509 -req -in "$work/leaf.csr" -CA "$work/ca.pem" -CAkey "$work/ca-key.pem" \
  -set_serial "$(serial)" -days "$((days - 5))" -sha256 -extfile "$work/leaf.ext" \
  -out "$work/leaf.pem"

openssl verify -CAfile "$work/ca.pem" "$work/leaf.pem" >/dev/null

umask 022
mkdir -p "$out"
chmod 0755 "$out"
cp "$work/ca.pem" "$out/ca.test-only.pem"
cp "$work/leaf.pem" "$out/$host.test-only.pem"
cp "$work/leaf-key.pem" "$out/$host-key.test-only.pem"
# The leaf key is test-only and committed; nginx reads it inside its container.
chmod 0644 "$out/ca.test-only.pem" "$out/$host.test-only.pem" "$out/$host-key.test-only.pem"
echo "wrote certs/ca.test-only.pem, certs/$host.test-only.pem and certs/$host-key.test-only.pem;" \
  "the CA's private key is gone"
