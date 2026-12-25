# syntax=docker/dockerfile:1
# Offline operator job image. Build from the root workspace using this Dockerfile.
FROM rust:1.99.1-alpine@sha256:7e9e2d068a107a2adafd19930011178d14a78326053cd4c3a9f7ad3fd049557d AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,id=kn-migration-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=kn-migration-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=kn-migration-target,target=/src/target,sharing=locked \
    set -eu; \
    find . -path ./target -prune -o -type f -exec touch {} +; \
    cargo build --release --locked -p kn-migrate-from-kelta --bin kn-migrate-from-kelta \
    && cp target/release/kn-migrate-from-kelta /kn-migrate-from-kelta

FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
COPY --from=build /kn-migrate-from-kelta /usr/local/bin/kn-migrate-from-kelta
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/kn-migrate-from-kelta"]
CMD ["--help"]
