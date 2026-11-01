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
RUN pnpm run build \
    && node -p 'require("./package.json").version' > /src/version

FROM nginxinc/nginx-unprivileged:1.30-alpine@sha256:f5116ed4606f3eb015dd4a8e28cb9b351476dc0ad4bc6e9f93b19cec130cdf03
COPY --chmod=0444 nginx.conf /etc/nginx/nginx.conf
COPY --chmod=0555 docker/entrypoint.sh /usr/local/bin/kn-shell-entrypoint
COPY --chmod=0444 --from=build /src/version /etc/kn-shell/version
COPY --from=build /src/dist /usr/share/nginx/html/ui/shell
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD wget -q -O /dev/null http://127.0.0.1:8080/ui/shell/config.json || exit 1
ENTRYPOINT ["/usr/local/bin/kn-shell-entrypoint"]
