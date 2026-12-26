# The gate's runner image (kn-dev spec p1/12, "The runner container"): every suite of every
# committed gate list (acceptance/gate/p*.yaml) with its node_modules, the probes' tools, and the verdict. kn-dev's scripts/gate.sh
# builds it from the kn-dev root (acceptance plus verification tools: Dockerfile.dockerignore) and
# never pushes it:
#
#   docker build -f acceptance/gate/Dockerfile --build-arg PLAYWRIGHT_IMAGE=<distribution.yaml gate.playwright> .
#
# Chromium comes only from the Playwright image, pinned by digest (R22): nothing here downloads a
# browser, and `playwright install` is never run. Its version must match @playwright/test in every
# suite's package.json (acceptance/gate/test/dockerfile.test.mjs checks the default below).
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
  && apt-get install -y --no-install-recommends postgresql-client jq curl openssl apache2-utils python3 python3-venv \
  && rm -rf /var/lib/apt/lists/*
COPY --from=docker-cli /usr/local/bin/docker /usr/local/bin/docker
COPY --from=compose /docker-compose /usr/local/lib/docker/cli-plugins/docker-compose

WORKDIR /work
# Runner tools only; application SDK archives are verified by the host and copied at run time.
COPY scripts/requirements-distribution.txt scripts/requirements-distribution.txt
RUN python3 -m venv /opt/kn-gate-python \
  && /opt/kn-gate-python/bin/pip install --disable-pip-version-check --only-binary=:all: \
       --require-hashes -r scripts/requirements-distribution.txt
COPY scripts/distribution.py scripts/oci_verify.py scripts/node_sdk_probe.py scripts/node_sdk_bundle.py scripts/
COPY schemas/distribution.schema.json schemas/distribution.schema.json
# The tree table and state acceptance/org-tree's tagging sweep reads in place (spec p9/04 R4, R6).
COPY kn-protocol/generated/tree-operations.json kn-protocol/generated/
COPY kn-protocol/schemas/tree/tree-state.json kn-protocol/schemas/tree/
# Package fixture collections exclude the non-collection wire ID prefix register.
COPY kn-protocol/ids.yaml kn-protocol/
# The OpenID conformance probe (acceptance/identity/oidf.sh, spec p5/23 C8): kn-identity's plan
# configuration, gate inputs and judge as they are; the suite's runner scripts at pins.env's
# SUITE_COMMIT, fetched and checked as kn-identity/conformance/run.sh does, so a run reaches no git
# host; and their Python packages by hash (acceptance/gate/oidf-requirements.txt). The blobless
# checkout fetches blobs on demand, and each fetch starts git's auto-gc in the background, which
# races the `rm -rf .git` below ("Directory not empty"): auto-gc and maintenance are off.
COPY kn-identity/conformance/pins.env kn-identity/conformance/plan-config.json kn-identity/conformance/expected-skips.json kn-identity/conformance/accepted-warnings.json kn-identity/conformance/summarize.py kn-identity/conformance/
COPY acceptance/gate/oidf-requirements.txt /opt/kn-oidf/requirements.txt
RUN . kn-identity/conformance/pins.env \
  && git -c init.defaultBranch=main init -q /opt/kn-oidf/suite \
  && git -C /opt/kn-oidf/suite config gc.auto 0 \
  && git -C /opt/kn-oidf/suite config maintenance.auto false \
  && git -C /opt/kn-oidf/suite fetch -q --depth 1 --filter=blob:none "$SUITE_GIT" "$SUITE_COMMIT" \
  && git -C /opt/kn-oidf/suite -c advice.detachedHead=false checkout -q FETCH_HEAD -- scripts \
  && [ "$(git -C /opt/kn-oidf/suite rev-parse FETCH_HEAD)" = "$SUITE_COMMIT" ] \
  && rm -rf /opt/kn-oidf/suite/.git \
  && python3 -m venv /opt/kn-oidf/python \
  && /opt/kn-oidf/python/bin/pip install --disable-pip-version-check --only-binary=:all: \
       --require-hashes -r /opt/kn-oidf/requirements.txt
# Every suite's dependencies first, so a test change does not reinstall them. The list is every
# Playwright suite of every acceptance/gate/p*.yaml (test/dockerfile.test.mjs checks it).
COPY acceptance/api/package.json acceptance/api/package-lock.json acceptance/api/
COPY acceptance/auth/package.json acceptance/auth/package-lock.json acceptance/auth/
COPY acceptance/authz/package.json acceptance/authz/package-lock.json acceptance/authz/
COPY acceptance/automation/package.json acceptance/automation/package-lock.json acceptance/automation/
COPY acceptance/config/package.json acceptance/config/package-lock.json acceptance/config/
COPY acceptance/edge/package.json acceptance/edge/package-lock.json acceptance/edge/
COPY acceptance/identity/package.json acceptance/identity/package-lock.json acceptance/identity/
COPY acceptance/metadata-contract/package.json acceptance/metadata-contract/package-lock.json acceptance/metadata-contract/
COPY acceptance/modules/package.json acceptance/modules/package-lock.json acceptance/modules/
COPY acceptance/org-tree/package.json acceptance/org-tree/package-lock.json acceptance/org-tree/
COPY acceptance/platform/package.json acceptance/platform/package-lock.json acceptance/platform/
COPY acceptance/platform-modules/package.json acceptance/platform-modules/package-lock.json acceptance/platform-modules/
COPY acceptance/tenant-modules/package.json acceptance/tenant-modules/package-lock.json acceptance/tenant-modules/
COPY acceptance/ui/package.json acceptance/ui/package-lock.json acceptance/ui/
COPY acceptance/ui-runtime/package.json acceptance/ui-runtime/package-lock.json acceptance/ui-runtime/
COPY acceptance/gate/package.json acceptance/gate/package-lock.json acceptance/gate/
RUN for suite in acceptance/api acceptance/auth acceptance/authz acceptance/automation acceptance/config acceptance/edge acceptance/identity acceptance/metadata-contract acceptance/modules acceptance/org-tree acceptance/platform acceptance/platform-modules acceptance/tenant-modules acceptance/ui acceptance/ui-runtime acceptance/gate; do \
      (cd "$suite" && npm ci --no-audit --no-fund) || exit 1; \
    done
COPY acceptance acceptance
# The sample bundles' sources: env.sh packs one for the config suite (spec p2/36 R26).
COPY samples samples
