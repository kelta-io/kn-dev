#!/usr/bin/env bash
# Runs cargo inside the builder image (libxmlsec1-dev 1.2.37, libclang 14, Debian 12).
# The host needs no xmlsec dev packages. CARGO_HOME lives under target/ (gitignored).
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$here/target/cargo-home" "$here/target/home"
exec docker run --rm --user "$(id -u):$(id -g)" \
  -e CARGO_HOME=/work/target/cargo-home -e HOME=/work/target/home \
  -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}" -e CARGO_TARGET_DIR=/work/target/docker \
  -v "$here:/work" -w /work kn-spike-f-builder cargo "$@"
