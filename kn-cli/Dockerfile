# syntax=docker/dockerfile:1
#
# The kn-cli release image (spec p5/19 C22): the `kelta` binaries for every target, their
# manifest, SHA256SUMS and install.sh on unprivileged nginx, all pinned by digest. It holds no
# secret and calls nothing; the entrypoint writes /cli/config.json from KELTA_AUTH_ISSUER_URI and
# KN_CLI_CLIENT_ID (default kelta-cli), then starts nginx on :8080.
#
# The build context keeps .git: the version is the commit's v* tag (C28), and builtAt its time.
#
# @kn/sdk is a private pnpm git dependency (kelta-io/kn-sdk-web). The install reads it one of two
# ways, neither kept in a layer:
#   - the BuildKit secret `github_token` (the dev stack, a laptop):
#       GH_TOKEN=$(gh auth token) docker build --secret id=github_token,env=GH_TOKEN -t kn-cli .
#   - a forwarded SSH agent holding a read-only deploy key (CI, ts-ci.yml's Image job):
#       docker build --ssh default -t kn-cli .

# A glibc build stage: Bun compiles the Linux targets for the host's libc, and the binaries run
# on glibc systems (an Alpine stage gives musl binaries that a glibc system cannot start).
FROM node:24.22.2-trixie-slim@sha256:0820eaa85e07d0490446dd01d14707e17e6108a36988cf374899cd057eb3812d AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends git openssh-client ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY package.json pnpm-lock.yaml ./
RUN npm install -g --silent "$(node -p 'require("./package.json").packageManager')"
# GitHub's published ed25519 host key: the SSH path never trusts a key on first use.
RUN mkdir -p /root/.ssh && chmod 700 /root/.ssh \
    && echo 'github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl' \
       > /root/.ssh/known_hosts
# With the token, git rewrites the lockfile's SSH URLs to HTTPS and a credential helper reads the
# secret; the settings live in this one command's environment only.
RUN --mount=type=secret,id=github_token,required=false \
    --mount=type=ssh,required=false \
    if [ -s /run/secrets/github_token ]; then \
      export GIT_CONFIG_COUNT=3 \
        GIT_CONFIG_KEY_0=url.https://github.com/.insteadOf GIT_CONFIG_VALUE_0=git@github.com: \
        GIT_CONFIG_KEY_1=url.https://github.com/.insteadOf GIT_CONFIG_VALUE_1=ssh://git@github.com/ \
        GIT_CONFIG_KEY_2=credential.https://github.com.helper \
        GIT_CONFIG_VALUE_2='!f() { test "$1" = get && echo username=x-access-token && echo "password=$(cat /run/secrets/github_token)"; }; f'; \
    fi \
    && pnpm install --frozen-lockfile
COPY . .
# The served files under /out at their image paths, with their modes, so the serve stage copies
# them as they are (a COPY --chmod into a directory that does not exist yet can give it the
# file's mode; kn-shell spec p1/12 §9).
RUN git config --global --add safe.directory /src \
    && pnpm exec bun scripts/binaries.ts --out /out/usr/share/nginx/html/cli \
    && version=$(node -p 'require("/out/usr/share/nginx/html/cli/manifest.json").version') \
    && case $(uname -m) in x86_64) host=linux-x64 ;; aarch64) host=linux-arm64 ;; esac \
    && sh scripts/smoke.sh "/out/usr/share/nginx/html/cli/releases/$version/kelta-$host" "$host" \
    && cp install.sh /out/usr/share/nginx/html/cli/install.sh \
    && mkdir -p /out/etc/kn-cli \
    && printf '%s\n' "$version" > /out/etc/kn-cli/version \
    && find /out -type d -exec chmod 0755 {} + \
    && find /out -type f -exec chmod 0444 {} +

FROM nginxinc/nginx-unprivileged:1.30-alpine@sha256:f5116ed4606f3eb015dd4a8e28cb9b351476dc0ad4bc6e9f93b19cec130cdf03
# --chmod only into directories the base image has (/etc/nginx, /usr/local/bin).
COPY --chmod=0444 nginx.conf /etc/nginx/nginx.conf
COPY --chmod=0555 docker/entrypoint.sh /usr/local/bin/kn-cli-entrypoint
COPY --from=build /out/ /
# The image as built, checked as its runtime user (the base image's USER, never root): every path
# a COPY above adds can be read, every directory on the way entered, the manifest names a file
# for every target with its digest, the entrypoint accepts the version, and nginx its config. A
# new COPY adds its path here.
RUN set -eu -o pipefail; \
    uid=$(id -u); \
    if [ "$uid" -eq 0 ]; then echo 'kn-cli image check: runs as root, so it proves nothing' >&2; exit 1; fi; \
    find /etc/nginx/nginx.conf /usr/local/bin/kn-cli-entrypoint /etc/kn-cli /usr/share/nginx/html/cli \
      | while read -r path; do \
          if [ ! -r "$path" ] || { [ -d "$path" ] && [ ! -x "$path" ]; }; then \
            echo "kn-cli image check: uid $uid cannot read $path" >&2; exit 1; \
          fi; \
        done; \
    cd /usr/share/nginx/html/cli; \
    for file in manifest.json SHA256SUMS install.sh; do \
      [ -s "$file" ] || { echo "kn-cli image check: $file is missing" >&2; exit 1; }; \
    done; \
    version=$(cat /etc/kn-cli/version); \
    for target in linux-x64 linux-arm64 darwin-arm64; do \
      [ -s "releases/$version/kelta-$target" ] || { echo "kn-cli image check: kelta-$target is missing" >&2; exit 1; }; \
    done; \
    (cd "releases/$version" && sha256sum -c ../../SHA256SUMS > /dev/null) \
      || { echo 'kn-cli image check: SHA256SUMS does not match the binaries' >&2; exit 1; }; \
    nginx -t -q; \
    KELTA_AUTH_ISSUER_URI=https://example.com/auth \
      /usr/local/bin/kn-cli-entrypoint --print "$version" > /dev/null
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD wget -q -O /dev/null http://127.0.0.1:8080/cli/config.json || exit 1
ENTRYPOINT ["/usr/local/bin/kn-cli-entrypoint"]
