# The Phase 1 gate's runner image (kn-dev spec p1/12, "The runner container"): every suite of the
# gate list with its node_modules, the probes' tools, and the verdict. kn-dev's gate job builds it
# at the pinned kn-acceptance commit from the repository root and never pushes it:
#
#   docker build -f kn/gate/Dockerfile --build-arg PLAYWRIGHT_IMAGE=<distribution.yaml gate.playwright> .
#
# Chromium comes only from the Playwright image, pinned by digest (R22): nothing here downloads a
# browser, and `playwright install` is never run. Its version must match @playwright/test in every
# suite's package.json (kn/gate/test/dockerfile.test.mjs checks the default below).
ARG PLAYWRIGHT_IMAGE=mcr.microsoft.com/playwright:v1.64.1-noble@sha256:2f05f8a734509a7b3f26a912639488ee08f58a7b292d14d62271bcff9038768f
# The probes stop and start services and copy the claim link out of a container: the Docker CLI
# and its Compose plugin, from their official images by digest.
FROM docker:28.5.2-cli@sha256:625d9431a9f54c5a2bc90f24f0e1c3d55b1349fd857dd85035f98c2c9acbdd4d AS docker-cli
FROM docker/compose-bin:v2.40.3@sha256:e39da8206cc48c6e2c99ce371935eef9d7eff7db600a993fd357de8b75621edf AS compose

FROM ${PLAYWRIGHT_IMAGE}
# The tools the probe scripts name in their "Needs" lines: psql 15 or later (noble's client is
# 16), jq, curl, openssl, htpasswd (apache2-utils); script, tar and GNU coreutils and sed are in
# the base image.
RUN apt-get update \
  && apt-get install -y --no-install-recommends postgresql-client jq curl openssl apache2-utils \
  && rm -rf /var/lib/apt/lists/*
COPY --from=docker-cli /usr/local/bin/docker /usr/local/bin/docker
COPY --from=compose /docker-compose /usr/local/lib/docker/cli-plugins/docker-compose

WORKDIR /work
# Every suite's dependencies first, so a test change does not reinstall them.
COPY api/package.json api/package-lock.json api/
COPY identity/package.json identity/package-lock.json identity/
COPY platform/package.json platform/package-lock.json platform/
COPY kn/api/package.json kn/api/package-lock.json kn/api/
COPY kn/edge/package.json kn/edge/package-lock.json kn/edge/
COPY kn/identity/package.json kn/identity/package-lock.json kn/identity/
COPY kn/platform/package.json kn/platform/package-lock.json kn/platform/
COPY kn/ui/package.json kn/ui/package-lock.json kn/ui/
COPY kn/gate/package.json kn/gate/package-lock.json kn/gate/
RUN for suite in api identity platform kn/api kn/edge kn/identity kn/platform kn/ui kn/gate; do \
      (cd "$suite" && npm ci --no-audit --no-fund) || exit 1; \
    done
COPY . .
