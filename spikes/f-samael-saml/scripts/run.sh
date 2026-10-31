#!/usr/bin/env bash
# One-shot spike (f) run: keys -> build -> Keycloak -> SP -> checks -> teardown.
# Writes out/results.json (+ out/harness.log, out/sp.log, out/keycloak.log).
# KEEP=1 leaves the containers running.
# SP_RUNTIME=alpine runs the SP as a musl build (Alpine 3.24, xmlsec 1.3.11) instead of the
# Debian 12 glibc build (xmlsec 1.2.37); results go to out/results-alpine.json.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
cd "$here"
export SP_PORT="${SP_PORT:-18480}" KC_PORT="${KC_PORT:-18481}"
KC_IMAGE="quay.io/keycloak/keycloak:26.8.1"
export SPIKE_TMP="$here/out/tmp" SPIKE_OUT="$here/out"
for p in "$SP_PORT" "$KC_PORT"; do
  if ss -ltn "( sport = :$p )" | grep -q LISTEN; then echo "port $p busy; set SP_PORT/KC_PORT" >&2; exit 1; fi
done

cleanup() {
  docker logs kn-spike-f-sp >"$SPIKE_OUT/sp.log" 2>&1 || true
  docker logs kn-spike-f-keycloak >"$SPIKE_OUT/keycloak.log" 2>&1 || true
  if [[ "${KEEP:-0}" != 1 ]]; then docker rm -f kn-spike-f-sp kn-spike-f-keycloak >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT

rm -rf "$SPIKE_TMP" && mkdir -p "$SPIKE_TMP/keys"
for n in sp-sign sp-enc kc-a kc-b mock; do
  openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=kn-spike-f $n" \
    -keyout "$SPIKE_TMP/keys/$n.key.pem" -out "$SPIKE_TMP/keys/$n.crt.pem" 2>/dev/null
done
export KC_ADMIN_PASSWORD="$(openssl rand -hex 16)" KN_USER_PASSWORD="$(openssl rand -hex 12)"

docker image inspect kn-spike-f-builder >/dev/null 2>&1 || docker build -q -t kn-spike-f-builder -f docker/builder.Dockerfile docker/
scripts/cargo.sh build --workspace
sp_image=kn-spike-f-builder sp_bin=target/docker/debug/spike-f-sp
if [[ "${SP_RUNTIME:-debian}" == alpine ]]; then
  docker image inspect kn-spike-f-alpine-rt >/dev/null 2>&1 || docker build -q -t kn-spike-f-alpine-rt -f docker/alpine-runtime.Dockerfile docker/
  # bindgen dlopens libclang, which a static (crt-static) musl build script cannot do.
  docker run --rm --user "$(id -u):$(id -g)" -e RUSTFLAGS="-C target-feature=-crt-static" -e RUSTUP_TOOLCHAIN=1.99.1 \
    -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}" -e CARGO_TARGET_DIR=/work/target/musl -e CARGO_HOME=/work/target/musl-home \
    -e HOME=/work/target/home -v "$here:/work" -w /work kn-spike-f-alpine-build cargo build --release -p kn-saml-sp
  sp_image=kn-spike-f-alpine-rt sp_bin=target/musl/release/spike-f-sp
fi

# Run the binaries in the builder image (same xmlsec/libxml2/OpenSSL they were built against).
inbox() {
  docker run --rm --network host --user "$(id -u):$(id -g)" -v "$here:$here" -w "$here" \
    -e SP_PORT -e KC_PORT -e SPIKE_TMP -e SPIKE_OUT -e KC_ADMIN_PASSWORD -e KN_USER_PASSWORD "$@"
}
inbox kn-spike-f-builder target/docker/debug/spike-f-harness gen

docker rm -f kn-spike-f-keycloak >/dev/null 2>&1 || true
docker run -d --name kn-spike-f-keycloak -p "127.0.0.1:$KC_PORT:8080" \
  -e KC_BOOTSTRAP_ADMIN_USERNAME=admin -e KC_BOOTSTRAP_ADMIN_PASSWORD="$KC_ADMIN_PASSWORD" \
  -v "$SPIKE_TMP/kc-import:/opt/keycloak/data/import:ro" "$KC_IMAGE" \
  start-dev --import-realm --hostname="http://127.0.0.1:$KC_PORT" >/dev/null
md="http://127.0.0.1:$KC_PORT/realms/kn-spike/protocol/saml/descriptor"
for i in $(seq 1 180); do curl -fs "$md" -o "$SPIKE_TMP/kc-idp-metadata.xml" && break; sleep 1; done
[[ -s "$SPIKE_TMP/kc-idp-metadata.xml" ]] || { echo "Keycloak did not come up" >&2; exit 1; }
echo "Keycloak ready after ~${i}s"

docker rm -f kn-spike-f-sp >/dev/null 2>&1 || true
docker run -d --name kn-spike-f-sp --network host --user "$(id -u):$(id -g)" -v "$here:$here" -w "$here" \
  -e RUST_LOG=info "$sp_image" "$sp_bin" "$SPIKE_TMP/sp-config.json" >/dev/null
for i in $(seq 1 30); do curl -fs "http://127.0.0.1:$SP_PORT/healthz" >/dev/null && break; sleep 1; done
curl -fs "http://127.0.0.1:$SP_PORT/healthz" >/dev/null || { docker logs kn-spike-f-sp; exit 1; }

inbox kn-spike-f-builder target/docker/debug/spike-f-harness run | tee "$SPIKE_OUT/harness.log"
if [[ "${SP_RUNTIME:-debian}" == alpine ]]; then
  mv "$SPIKE_OUT/results.json" "$SPIKE_OUT/results-alpine.json"; mv "$SPIKE_OUT/harness.log" "$SPIKE_OUT/harness-alpine.log"
fi
