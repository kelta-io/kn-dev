# syntax=docker/dockerfile:1
#
# The all-in-one `kn` image (spec p1/01, Q14): a static musl binary on distroless, no shell. kn.yml
# builds it on every run that changes kn's paths and pushes ghcr.io/kelta-io/kn:<commit> from main
# (rust-ci.yml, `image-push: main`; spec p1/12, D4).
#
# The kn-* repos are private git dependencies (the Pingora fork is public). The build reads them
# one of two ways, neither kept in a layer:
#   - the BuildKit secret `github_token` (the dev stack, a laptop):
#       GH_TOKEN=$(gh auth token) docker compose build              # from the repo root
#       GH_TOKEN=$(gh auth token) docker build --secret id=github_token,env=GH_TOKEN -t kn kn/
#   - a forwarded SSH agent. CI forwards each read-only deploy key alone under its repo's name (one
#     `type=ssh` mount per private repo below) and all of them as `default`; on a laptop your own
#     key as `default` is enough:
#       docker build --ssh default -t kn kn/

FROM rust:1.99.1-alpine@sha256:7e9e2d068a107a2adafd19930011178d14a78326053cd4c3a9f7ad3fd049557d AS build
RUN apk add --no-cache git openssh-client
# GitHub's published ed25519 host key: the SSH path never trusts a key on first use.
RUN mkdir -p /root/.ssh && chmod 700 /root/.ssh \
    && echo 'github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl' \
       > /root/.ssh/known_hosts
WORKDIR /src
COPY . .
# Cargo fetches git dependencies with the git CLI (.cargo/config.toml). The git and SSH settings
# live on a tmpfs for this one command: with the token, a credential helper reads the secret;
# else each private repo whose key was forwarded under its name goes through that socket only;
# else every GitHub URL goes through the default agent. A new private dependency adds its mount.
RUN --mount=type=secret,id=github_token,required=false \
    --mount=type=ssh,required=false \
    --mount=type=ssh,id=kn-sdk-rust,target=/run/kn-ssh/kn-sdk-rust,required=false \
    --mount=type=ssh,id=kn-core,target=/run/kn-ssh/kn-core,required=false \
    --mount=type=ssh,id=kn-identity,target=/run/kn-ssh/kn-identity,required=false \
    --mount=type=ssh,id=kn-edge,target=/run/kn-ssh/kn-edge,required=false \
    --mount=type=ssh,id=kn-notify,target=/run/kn-ssh/kn-notify,required=false \
    --mount=type=tmpfs,target=/run/kn-git \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target,sharing=locked \
    set -eu; \
    export GIT_CONFIG_GLOBAL=/run/kn-git/config GIT_SSH_COMMAND="ssh -F /run/kn-git/ssh_config"; \
    : > /run/kn-git/ssh_config; \
    if [ -s /run/secrets/github_token ]; then \
      git config --global credential.https://github.com.helper \
        '!f() { test "$1" = get && echo username=x-access-token && echo "password=$(cat /run/secrets/github_token)"; }; f'; \
    elif ls /run/kn-ssh/* > /dev/null 2>&1; then \
      for sock in /run/kn-ssh/*; do \
        repo=${sock##*/}; \
        printf 'Host %s.github.com\n  HostName github.com\n  User git\n  IdentityAgent %s\n' "$repo" "$sock" \
          >> /run/kn-git/ssh_config; \
        git config --global --add "url.git@$repo.github.com:kelta-io/$repo.insteadOf" "https://github.com/kelta-io/$repo"; \
      done; \
    elif [ -S "${SSH_AUTH_SOCK:-}" ]; then \
      git config --global url.git@github.com:.insteadOf https://github.com/; \
    fi; \
    find . -path './target' -prune -o -type f -exec touch {} +; \
    cargo metadata --locked --all-features --format-version 1 > /candidate-cargo-metadata.json \
    && cargo build --release --locked --bin kn \
    && cp target/release/kn /kn

# Build-only source-candidate graph; excluded from the final runtime image.
FROM scratch AS candidate-metadata
COPY --from=build /candidate-cargo-metadata.json /cargo-metadata.json

# busybox's static wget, run by the compose healthcheck: the image has no shell, and Kubernetes
# probes need nothing inside it.
FROM busybox:1.37.0-musl@sha256:f6a95d611e0a8780fabdb2aec43e31275b2720dfefa3e41b16835bfc42454478 AS wget

FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
COPY --from=wget /bin/wget /usr/bin/wget
COPY --from=build /kn /usr/local/bin/kn
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/kn"]
CMD ["serve"]
