# syntax=docker/dockerfile:1
#
# The kn-shell image (spec p1/11 → Serving; Q7): the hashed assets on unprivileged nginx, both
# pinned by digest. It holds no secret and calls nothing; the entrypoint writes config.json from
# KELTA_AUTH_ISSUER_URI, KN_SHELL_CLIENT_ID and KN_SHELL_NATIVE_CLIENT_ID, then starts nginx on :8080.
#
# The build context is the repository root (kn-dev spec ops/monorepo D10), so the @kn/* packages
# are the workspace's own (`workspace:*`): nothing private is fetched, and no secret or SSH agent
# reaches the build. `kn-shell/Dockerfile.dockerignore` admits only the image's inputs.
#   docker build -f kn-shell/Dockerfile -t kn-shell .

FROM node:24.22.2-alpine@sha256:8a32c8cf649a49915a66e81e7a609223c708d0adabf288ee3f4077d765542f85 AS manifests
WORKDIR /src
COPY . .
# Only the workspace's manifests and lockfile, so the install layer below is rebuilt only when
# one of them changes.
RUN find . ! -type d ! -name package.json ! -name pnpm-lock.yaml ! -name pnpm-workspace.yaml -delete \
    && find . -depth -type d -empty -delete

FROM node:24.22.2-alpine@sha256:8a32c8cf649a49915a66e81e7a609223c708d0adabf288ee3f4077d765542f85 AS build
WORKDIR /src
COPY --from=manifests /src/ ./
RUN npm install -g --silent "$(node -p 'require("./package.json").packageManager')"
# The shell, its setup bundle (spec p2/09a) and the workspace packages they depend on.
RUN pnpm install --frozen-lockfile --filter 'kn-shell...' --filter '@kn/mfe-setup...'
COPY . .
# The runtime files are laid out here with their modes, under /out at their image paths, so the
# serve stage copies them as they are. A COPY --chmod into a directory that does not exist yet
# gives that directory the file's mode on some BuildKit versions (v0.21: /etc/kn-shell at 0444,
# which the runtime user cannot enter; spec p1/12 §9).
RUN pnpm --filter kn-shell run build \
    && mkdir -p /out/etc/kn-shell \
    && node -p 'require("./kn-shell/package.json").version' > /out/etc/kn-shell/version \
    && chmod 0755 /out/etc/kn-shell \
    && chmod 0444 /out/etc/kn-shell/version

FROM nginxinc/nginx-unprivileged:1.30-alpine@sha256:f5116ed4606f3eb015dd4a8e28cb9b351476dc0ad4bc6e9f93b19cec130cdf03
# --chmod only into directories the base image has (/etc/nginx, /usr/local/bin).
COPY --chmod=0444 kn-shell/nginx.conf /etc/nginx/nginx.conf
COPY --chmod=0555 kn-shell/docker/entrypoint.sh /usr/local/bin/kn-shell-entrypoint
COPY --from=build /out/etc/ /etc/
COPY --chmod=0444 --from=build /src/kn-shell/dist/nginx/kn-script-hashes.conf /etc/nginx/kn-script-hashes.conf
# The shell under /ui/shell/ and each bundle under /ui/<name>/ (spec p2/09a → Serving).
COPY --from=build /src/kn-shell/dist/ui /usr/share/nginx/html/ui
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
