# syntax=docker/dockerfile:1
#
# kn-observability's image (split topology): module calls on 8080, health on 8081.
# A static musl binary on distroless, no shell.
#
# Built from the repo root (spec ops/monorepo D10): the context is `.`, and
# kn-observability/Dockerfile.dockerignore admits only the workspace's Rust inputs. Every dependency is in the
# tree or on crates.io (the Pingora fork is public), so the build needs no SSH key and no token:
#   docker build -f kn-observability/Dockerfile -t kn-observability .
# CI's Images job builds it on `push: main` when its inputs changed (monorepo/affects.yaml).
#
# One workspace means one feature-unified graph: `-p kn-observability` keeps the image to its own package's
# features (T5, root test monorepo::release_binaries_have_no_test_features).

FROM rust:1.99.1-alpine@sha256:7e9e2d068a107a2adafd19930011178d14a78326053cd4c3a9f7ad3fd049557d AS build
WORKDIR /src
COPY . .
# The target cache is locked for the whole build-and-copy step, and every input is touched first,
# so a cache another branch wrote can never supply a stale binary (CLAUDE.md → Image cache
# integrity).
RUN --mount=type=cache,id=kn-observability-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=kn-observability-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=kn-observability-target,target=/src/target,sharing=locked \
    set -eu; \
    find . -path ./target -prune -o -type f -exec touch {} +; \
    cargo build --release --locked -p kn-observability --bin kn-observability \
    && cp target/release/kn-observability /kn-observability

# busybox's static wget, run by the compose healthcheck: the image has no shell, and Kubernetes
# probes need nothing inside it.
FROM busybox:1.37.0-musl@sha256:f6a95d611e0a8780fabdb2aec43e31275b2720dfefa3e41b16835bfc42454478 AS wget

FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
COPY --from=wget /bin/wget /usr/bin/wget
COPY --from=build /kn-observability /usr/local/bin/kn-observability
EXPOSE 8080 8081
ENTRYPOINT ["/usr/local/bin/kn-observability"]
CMD ["serve"]
