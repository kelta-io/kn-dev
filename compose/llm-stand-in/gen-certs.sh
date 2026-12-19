#!/usr/bin/env bash
# Generates the llm stand-in's test-only certificates (spec p10/12 R38) into certs/:
#
#   ca.test-only.pem                     the CA certificate the test stacks' core trusts
#   llm-stand-in.test-only.pem        the leaf certificate for `llm.stand-in.test`
#   llm-stand-in-key.test-only.pem    the leaf's private key
#
# The CA can vouch for `llm.stand-in.test` only (a critical nameConstraints extension) and
# forbids intermediates (pathlen:0). The CA's private key lives only in a mktemp directory removed
# on exit, so no one can mint another certificate under it. Running the script again replaces all
# three files with a new CA: then rebuild compose/test-ca-bundle.test-only.pem (compose/overlays/p4.test.yaml).
# ECDSA P-256 with SHA-256; about 20 years of validity. Usage: gen-certs.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
out="$here/certs"
days=7305
host="llm.stand-in.test"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
umask 077

cat > "$work/ca.cnf" <<CNF
[req]
distinguished_name = dn
prompt = no
x509_extensions = ca

[dn]
CN = Kelta Next llm stand-in test-only CA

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

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -pkeyopt ec_param_enc:named_curve -out "$work/ca-key.pem"
openssl req -new -x509 -config "$work/ca.cnf" -key "$work/ca-key.pem" -sha256 -days "$days" \
  -set_serial "$(serial)" -out "$work/ca.pem"

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -pkeyopt ec_param_enc:named_curve -out "$work/leaf-key.pem"
openssl req -new -key "$work/leaf-key.pem" -subj "/CN=$host" -out "$work/leaf.csr"
openssl x509 -req -in "$work/leaf.csr" -CA "$work/ca.pem" -CAkey "$work/ca-key.pem" \
  -set_serial "$(serial)" -days "$((days - 5))" -sha256 -extfile "$work/leaf.ext" \
  -out "$work/leaf.pem"

openssl verify -CAfile "$work/ca.pem" "$work/leaf.pem" >/dev/null

umask 022
mkdir -p "$out"
chmod 0755 "$out"
cp "$work/ca.pem" "$out/ca.test-only.pem"
cp "$work/leaf.pem" "$out/llm-stand-in.test-only.pem"
cp "$work/leaf-key.pem" "$out/llm-stand-in-key.test-only.pem"
# The leaf key is test-only and committed; the server reads it as the unprivileged node user.
chmod 0644 "$out"/*.test-only.pem
echo "wrote certs/ca.test-only.pem, certs/llm-stand-in.test-only.pem and certs/llm-stand-in-key.test-only.pem;" \
  "the CA's private key is gone"
