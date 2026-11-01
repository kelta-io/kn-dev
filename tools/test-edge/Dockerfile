# syntax=docker/dockerfile:1
#
# The test edge image (test only, never deployed, never in distribution.yaml): a static musl
# binary on distroless, no shell, like kn/Dockerfile. The binary links no private crate, but
# cargo resolves the whole lockfile, so the build fetches the private dev-dependency kn-sdk-rust
# (the tests' Kn-Assertion verifier): it reads a GitHub token from the BuildKit secret
# `github_token` and keeps it out of every layer.
#
#   GH_TOKEN=$(gh auth token) docker compose -f compose.yaml -f compose.test.yaml build test-edge
#   GH_TOKEN=$(gh auth token) docker build --secret id=github_token,env=GH_TOKEN \
#     -t kelta-next/test-edge:dev tools/test-edge/

FROM rust:1.99.1-alpine@sha256:7e9e2d068a107a2adafd19930011178d14a78326053cd4c3a9f7ad3fd049557d AS build
RUN apk add --no-cache git
WORKDIR /src
COPY . .
# Cargo fetches git dependencies with the git CLI (.cargo/config.toml); the credential helper
# lives in this one command's environment only.
RUN --mount=type=secret,id=github_token,required=true \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=test-edge-target,target=/src/target \
    GIT_CONFIG_COUNT=1 \
    GIT_CONFIG_KEY_0=credential.https://github.com.helper \
    GIT_CONFIG_VALUE_0='!f() { test "$1" = get && echo username=x-access-token && echo "password=$(cat /run/secrets/github_token)"; }; f' \
    cargo build --release --locked --bin test-edge \
    && cp target/release/test-edge /test-edge

# busybox's static wget, run by the compose healthcheck: the image has no shell.
FROM busybox:1.37.0-musl@sha256:f6a95d611e0a8780fabdb2aec43e31275b2720dfefa3e41b16835bfc42454478 AS wget

FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
COPY --from=wget /bin/wget /usr/bin/wget
COPY --from=build /test-edge /usr/local/bin/test-edge
EXPOSE 8090
ENTRYPOINT ["/usr/local/bin/test-edge"]
