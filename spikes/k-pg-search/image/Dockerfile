# syntax=docker/dockerfile:1.7
# Spike (k): the prod CNPG image plus ParadeDB pg_search.
#
# Base = the exact image prod runs (homelab-argo postgres/cluster.yaml `imageName`):
# PostgreSQL 18.6, CNPG "standard" flavour on Debian trixie. That flavour already ships
# pgvector, which pg_search >= 0.25 requires, so only pg_search is added here.
ARG CNPG_IMAGE=ghcr.io/cloudnative-pg/postgresql:18.6-standard-trixie@sha256:71eef62330076deb985c8ffb1abeb957d86779c3911a8057c0b97f3c5a30b50b
FROM ${CNPG_IMAGE}

ARG PG_SEARCH_VERSION=0.26.4
# sha256 of postgresql-18-pg-search_0.26.4-1PARADEDB-trixie_amd64.deb, equal to the digest
# GitHub reports for the release asset. Bump both args together.
ARG PG_SEARCH_SHA256=039c7e13beaf8ef400440a7992f4b94d4bae00ce6ec6af803ae0e8c5fdac1d6d

USER root
ADD --checksum=sha256:${PG_SEARCH_SHA256} \
    https://github.com/paradedb/paradedb/releases/download/v${PG_SEARCH_VERSION}/postgresql-18-pg-search_${PG_SEARCH_VERSION}-1PARADEDB-trixie_amd64.deb \
    /tmp/pg_search.deb
# The .deb depends on postgresql-18 (already in the base) and libopenblas0 (from Debian).
RUN set -eux; \
    apt-get update; \
    apt-get install -y --no-install-recommends /tmp/pg_search.deb; \
    rm -rf /var/lib/apt/lists/* /tmp/pg_search.deb
# CNPG images run as the postgres user, uid 26.
USER 26
