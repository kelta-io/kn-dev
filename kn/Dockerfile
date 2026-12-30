# syntax=docker/dockerfile:1
#
# The all-in-one `kn` image (spec p1/01, Q14): every service in one process.
# A static musl binary on distroless, no shell.
#
# Built from the repo root (spec ops/monorepo D10): the context is `.`, and
# kn/Dockerfile.dockerignore admits only the workspace's Rust inputs. Every dependency is in the
# tree or on crates.io (the Pingora fork is public), so the build needs no SSH key and no token:
#   docker build -f kn/Dockerfile -t kn .
# CI's Images job builds it on `push: main` when its inputs changed (monorepo/affects.yaml).
#
# CI builds every Rust service here, in one Cargo run: the `build` target exports the binaries
# named in BINS, and each service's own Dockerfile packages its binary from that directory
# (`--build-context build=<dir>` replaces its `build` stage; spec ops/monorepo D8).
#
# One workspace means one feature-unified graph. The build always selects these eight packages and
# only BINS varies, so a binary's features never depend on which others were built with it. They
# are `kn`'s own: it links them all (T5, root test
# monorepo::release_binaries_have_no_test_features).

FROM rust:1.99.1-alpine@sha256:7e9e2d068a107a2adafd19930011178d14a78326053cd4c3a9f7ad3fd049557d AS compile
ARG BINS=kn
WORKDIR /src
COPY . .
# The target cache is locked for the whole build-and-copy step, and every input is touched first,
# so a cache another branch wrote can never supply a stale binary (CLAUDE.md → Image cache
# integrity).
RUN --mount=type=cache,id=kn-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=kn-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=kn-target,target=/src/target,sharing=locked \
    set -eu; \
    find . -path ./target -prune -o -type f -exec touch {} +; \
    cargo build --release --locked \
      -p kn -p kn-core -p kn-edge -p kn-files -p kn-identity -p kn-mcp -p kn-notify -p kn-observability \
      $(printf -- '--bin %s ' $BINS); \
    mkdir /out; \
    for bin in $BINS; do cp "target/release/$bin" /out/; done

# The binaries alone: what CI exports, and what it replaces with that export when it packages.
FROM scratch AS build
COPY --from=compile /out/ /

# busybox's static wget, run by the compose healthcheck: the image has no shell, and Kubernetes
# probes need nothing inside it.
FROM busybox:1.37.0-musl@sha256:f6a95d611e0a8780fabdb2aec43e31275b2720dfefa3e41b16835bfc42454478 AS wget

FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
COPY --from=wget /bin/wget /usr/bin/wget
COPY --from=build /kn /usr/local/bin/kn
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/kn"]
CMD ["serve"]
