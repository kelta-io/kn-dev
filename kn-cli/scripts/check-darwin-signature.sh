#!/bin/sh
# Checks a darwin-arm64 binary carries a valid ad-hoc code signature (spec p5/19 C21): Apple
# silicon kills an unsigned arm64 binary. `bun build --compile` signs ad hoc. `rcodesign verify`
# only checks CMS (cryptographic) signatures and refuses an ad-hoc one, so this script reads the
# embedded code directory and checks (1) its flags hold ADHOC and (2) its page digests equal the
# digests rcodesign computes from the file now, i.e. the signature covers these bytes.
# Usage: scripts/check-darwin-signature.sh <rcodesign> <binary>
set -eu

rcodesign=$1
bin=$2
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

"$rcodesign" extract code-directory "$bin" >"$dir/cd.txt" 2>&1 || {
  cat "$dir/cd.txt" >&2
  echo "check-darwin-signature: $bin has no code signature (LC_CODE_SIGNATURE)" >&2
  exit 1
}
# rcodesign prints the blob in Rust's debug form: `flags: CodeSignatureFlags(` then `ADHOC | …,`.
sed -n '/^ *flags: CodeSignatureFlags(/,/)/p' "$dir/cd.txt" | grep -qw 'ADHOC' || {
  sed -n '/^ *flags:/,/)/p' "$dir/cd.txt" >&2
  echo "check-darwin-signature: the code directory is not ad hoc" >&2
  exit 1
}
# The digests listed under `code_digests: [` as `<hex>,` lines.
sed -n '/^ *code_digests: \[/,/^ *\],/p' "$dir/cd.txt" | sed -n 's/^ *\([0-9a-f]\{64\}\),$/\1/p' >"$dir/signed.txt"
"$rcodesign" compute-code-hashes "$bin" | sed -n 's/^\([0-9a-f]\{64\}\)$/\1/p' >"$dir/computed.txt"
[ -s "$dir/signed.txt" ] || { echo "check-darwin-signature: no code digests found" >&2; exit 1; }
cmp -s "$dir/signed.txt" "$dir/computed.txt" || {
  echo "check-darwin-signature: the signed page digests differ from the file's ($(wc -l <"$dir/signed.txt") signed, $(wc -l <"$dir/computed.txt") computed)" >&2
  exit 1
}
echo "check-darwin-signature: $bin ad-hoc signed, $(wc -l <"$dir/signed.txt") pages verified"
