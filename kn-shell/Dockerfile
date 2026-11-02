# syntax=docker/dockerfile:1
#
# The kn-shell image (spec p1/11 → Serving; Q7): the hashed assets on unprivileged nginx, both
# pinned by digest. It holds no secret and calls nothing; the entrypoint writes config.json from
# KELTA_AUTH_ISSUER_URI and KN_SHELL_CLIENT_ID, then starts nginx on :8080.
#
# The @kn/* packages are private pnpm git dependencies (kelta-io/kn-sdk-web). The install reads
# them one of two ways, neither kept in a layer:
#   - the BuildKit secret `github_token` (the dev stack, a laptop):
#       GH_TOKEN=$(gh auth token) docker build --secret id=github_token,env=GH_TOKEN -t kn-shell .
#   - a forwarded SSH agent holding a read-only deploy key (CI, ts-ci.yml's Image job):
#       docker build --ssh default -t kn-shell .

FROM node:24.22.2-alpine@sha256:8a32c8cf649a49915a66e81e7a609223c708d0adabf288ee3f4077d765542f85 AS build
RUN apk add --no-cache git openssh-client
WORKDIR /src
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
# The workspace packages' manifests, so the install layer knows every package (spec p2/09a).
COPY packages/mfe-vite/package.json packages/mfe-vite/
COPY packages/shell-api/package.json packages/shell-api/
COPY mfe/setup/package.json mfe/setup/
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
# The runtime files are laid out here with their modes, under /out at their image paths, so the
# serve stage copies them as they are. A COPY --chmod into a directory that does not exist yet
# gives that directory the file's mode on some BuildKit versions (v0.21: /etc/kn-shell at 0444,
# which the runtime user cannot enter; spec p1/12 §9).
RUN pnpm run build \
    && mkdir -p /out/etc/kn-shell \
    && node -p 'require("./package.json").version' > /out/etc/kn-shell/version \
    && chmod 0755 /out/etc/kn-shell \
    && chmod 0444 /out/etc/kn-shell/version

FROM nginxinc/nginx-unprivileged:1.30-alpine@sha256:f5116ed4606f3eb015dd4a8e28cb9b351476dc0ad4bc6e9f93b19cec130cdf03
# --chmod only into directories the base image has (/etc/nginx, /usr/local/bin).
COPY --chmod=0444 nginx.conf /etc/nginx/nginx.conf
COPY --chmod=0555 docker/entrypoint.sh /usr/local/bin/kn-shell-entrypoint
COPY --from=build /out/etc/ /etc/
COPY --chmod=0444 --from=build /src/dist/nginx/kn-script-hashes.conf /etc/nginx/kn-script-hashes.conf
# The shell under /ui/shell/ and each bundle under /ui/<name>/ (spec p2/09a → Serving).
COPY --from=build /src/dist/ui /usr/share/nginx/html/ui
# The image as built, checked as its runtime user (the base image's USER, never root): every path
# a COPY above adds can be read, every directory on the way entered, the entrypoint run, and the
# version file holds a version the entrypoint accepts, and nginx accepts its config. A new COPY adds
# its path here.
RUN set -eu -o pipefail; \
    uid=$(id -u); \
    if [ "$uid" -eq 0 ]; then echo 'kn-shell image check: runs as root, so it proves nothing' >&2; exit 1; fi; \
    find /etc/nginx/nginx.conf /etc/nginx/kn-script-hashes.conf /usr/local/bin/kn-shell-entrypoint /etc/kn-shell \
      /usr/share/nginx/html/ui \
      | while read -r path; do \
          if [ ! -r "$path" ] || { [ -d "$path" ] && [ ! -x "$path" ]; }; then \
            echo "kn-shell image check: uid $uid cannot read $path" >&2; exit 1; \
          fi; \
        done; \
    for file in /usr/share/nginx/html/ui/shell/index.html /usr/share/nginx/html/ui/setup/ui-manifest.json; do \
      [ -s "$file" ] || { echo "kn-shell image check: $file is missing" >&2; exit 1; }; \
    done; \
    nginx -t -q; \
    KELTA_AUTH_ISSUER_URI=https://example.com/auth \
      /usr/local/bin/kn-shell-entrypoint --print "$(cat /etc/kn-shell/version)" > /dev/null
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD wget -q -O /dev/null http://127.0.0.1:8080/ui/shell/config.json || exit 1
ENTRYPOINT ["/usr/local/bin/kn-shell-entrypoint"]
