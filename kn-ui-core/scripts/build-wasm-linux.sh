#!/usr/bin/env bash
# CI's WASM bytes on any host with Docker (kn-dev spec p2/46 R4): runs build-wasm.sh in a pinned
# linux/amd64 Rust image, the host CI's `UI core WASM` job builds on, so the files equal CI's.
# wasm-bindgen is the release binary CI installs (taiki-e/install-action), checked against its
# SHA-256: it writes its build's commit into the module's `producers` section, so a `cargo install`
# of the same version gives other bytes. On an Apple silicon Mac Docker Desktop emulates x86_64;
# the first run compiles everything (a few minutes), later runs reuse the cache volumes.
#
#   kn-ui-core/scripts/build-wasm-linux.sh <out dir>       # from the kn-dev root
#
# The image is the toolchain rust-toolchain.toml pins: bump both together, and wasm-bindgen with
# CI's `tools: wasm-bindgen@…`. The cache volumes are named after the image digest, so a bump
# starts clean: `docker volume ls -q -f name=kn-ui-core-wasm` lists them. The target volume is also
# named after the checkout: Cargo trusts mtimes, so one target shared by two worktrees counts the
# older worktree's sources as fresh and hands back the other's WASM.
set -euo pipefail
out="${1:?usage: build-wasm-linux.sh <out dir>}"
image="docker.io/library/rust:1.99.1-slim-bookworm@sha256:f2c004e3d2d8b547e8cf7ffbc29205385f4e71d23e53e4e383065db5e9f822cd"
bindgen_version=0.2.130
bindgen_sha256=9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f
root="$(git rev-parse --show-toplevel)"
channel="$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$root/rust-toolchain.toml")"
case "$image" in
  *"rust:$channel-"*) ;;
  *) echo "build-wasm-linux.sh: the image is not rust-toolchain.toml's $channel; bump it" >&2; exit 1 ;;
esac
if ! grep -q "tools: wasm-bindgen@$bindgen_version\$" "$root/.github/workflows/ci.yml"; then
  echo "build-wasm-linux.sh: CI's UI core WASM job no longer installs wasm-bindgen $bindgen_version; bump it" >&2
  exit 1
fi

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
tools="$root/target/build-wasm-linux/wasm-bindgen-$bindgen_version"
if [ ! -x "$tools/wasm-bindgen" ]; then
  name="wasm-bindgen-$bindgen_version-x86_64-unknown-linux-musl"
  tarball="$(mktemp)"
  trap 'rm -f "$tarball"' EXIT
  curl -sSfL --retry 3 --max-time 120 -o "$tarball" \
    "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$bindgen_version/$name.tar.gz"
  if [ "$(sha256 "$tarball")" != "$bindgen_sha256" ]; then
    echo "build-wasm-linux.sh: $name.tar.gz does not have the pinned SHA-256" >&2
    exit 1
  fi
  mkdir -p "$tools"
  tar -xzf "$tarball" -C "$tools" --strip-components=1 "$name/wasm-bindgen"
fi

mkdir -p "$out"
out="$(cd "$out" && pwd)"
key="kn-ui-core-wasm-${image##*:}"
key="${key:0:40}"
checkout="$(printf '%s' "$root" | { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi; } | cut -c1-12)"
docker run --rm --platform linux/amd64 \
  -v "$root:/src:ro" -w /src \
  -v "$out:/out" \
  -v "$tools/wasm-bindgen:/usr/local/bin/wasm-bindgen:ro" \
  -v "$key-registry:/usr/local/cargo/registry" \
  -v "$key-git:/usr/local/cargo/git" \
  -v "$key-rustup:/usr/local/rustup" \
  -v "$key-target-$checkout:/target" \
  -e CARGO_TARGET_DIR=/target \
  -e RUSTUP_TOOLCHAIN="$channel" \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
  "$image" bash -euo pipefail -c '
    kn-ui-core/scripts/build-wasm.sh /tmp/out
    cp /tmp/out/* /out/
    chown "$HOST_UID:$HOST_GID" /out/*
  '
