# Runbook: analytics extraction (kn-dev spec p10/17)

What a platform operator does to let a replication tool read a tenant's declared, classified views.
The tenant declares (`analytics-schemas`); the operator provisions the read-only role, grants a
login, and watches health. Nothing here exposes a column the declaration did not name, and a
secret, encrypted or server-only field can never be named.

## 1. Provision the reader role (once per cluster)

`kn_analytics_reader` is created beside `kn_org_root` by `compose/postgres/10-kelta-next.sh` (and
the CI service setup): `NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB
NOREPLICATION`, with `default_transaction_read_only = on`, `statement_timeout = 300s`,
`idle_in_transaction_session_timeout = 60s` and `lock_timeout = 10s`. `kn migrate` checks the exact
flags and settings at start and logs `ANALYTICS_ROLE_UNSAFE` with the first problem; the platform
keeps running and declarations stay stored with `status: blocked`. Set `analytics.enabled` (platform
scope) only after the check is clean.

## 2. Create a login and grant it

Create a LOGIN role of your own for the tool (lower-case name, member of `kn_analytics_reader` and of
nothing else; never a superuser, `BYPASSRLS`, `CREATEROLE`, `CREATEDB` or `REPLICATION`). Then, as a
platform admin on a session (a personal access token is refused), `POST /{slug}/api/admin/analytics-grants`
with `role`, `tenant`, optional `declarations`, `orgNode` (a node-scoped grant limits the schemas to
that node's subtree) and `expiresAt`. The grant checks the login rules again and grants `USAGE` on
each matching schema and `SELECT` on its views. `DELETE` revokes. A grant whose database state no
longer matches shows `UNMANAGED` (reserved for a tenant on an external database, spec p8/01). A node
that a grant names cannot be deleted (`409 IN_USE`).

## 3. What the tool reads

Schema `an_<slug>__<name>_v<N>` (a node-scoped one adds `__n<8hex>`), views only:
one view per declared view, plus `_meta` (declaration, version, status, `contract_sha256`,
`watermark`), `_columns` (type, description, classification, redaction) and `_schema_changes`. Every
data view carries `id`, `updated_at`, `_deleted` and `_change_kind`. A tool reads rows with
`updated_at` after its cursor and at or before `_meta.watermark`, merges by `id`, and removes the ids
whose `_deleted` is true. Tombstones are kept `analytics.tombstone.retention-days` (90); a tool that
pauses longer must re-baseline.

## 4. Versions

A version's contract is frozen. Appending a view or column to the same version is allowed; anything
else is `409 ANALYTICS_BREAKING_CHANGE` listing `meta.changes`: write version N+1 with `supersedes`.
Deprecate the old version with a `sunsetAt` at least `analytics.deprecation.min-days` ahead; the
`core.analytics.maintain` job (hourly, schedule `analytics-maintain`) retires it and drops its schema at
sunset. A declaration that is `active` or `deprecated` is never deleted (`409 ANALYTICS_SCHEMA_KEPT`).
The same job revokes a grant past its `expiresAt` (`analytics-grant.expired`). It prunes tombstones past
`analytics.tombstone.retention-days` only when the scheduled job's `armed` parameter is true; until then it
reports `matchedTombstones` with `dryRun: true`. Arm it in `scheduled-jobs` once the retention suits every
extraction gap you accept.
With `analytics.enabled` off a saved declaration is `blocked` and renders nothing; save it again once
the role check passes.

## 5. Health and drift

Metrics (no tenant, view or column label): `kn_analytics_replica_lag_seconds`,
`kn_analytics_freshness_seconds`, `kn_analytics_drift{kind}`, `kn_analytics_apply_total{outcome}`,
`kn_analytics_tombstones_total`, `kn_analytics_role_check{outcome}`. The catalog self-check fails
with `ANALYTICS_CATALOG_UNSAFE` when a published schema holds a table, a function, a view without its
tenant literal or a view over two tables. A missing view is re-created at the next reconcile
(`kn migrate`) and by the health job unless `analytics.drift.auto-repair` is false; an object the
declaration does not know (`ORPHAN_OBJECT`) is reported, never dropped.

Jobs: `core.analytics.health` (every minute, gated by `analytics.health.interval-seconds`) repairs
drift, sets `drift` and `lastChangeAt` on each declaration, publishes the gauges, runs the catalog
self-check (a problem revokes the grants and sets `blocked`) and re-applies a `blocked` declaration
whose schemas are clean. `core.analytics.index` (every 5 minutes) builds the cursor index of a table over
`analytics.index.sync-rows` rows concurrently; the declaration stays `applying` until then.

Replica lag: set `KN_ANALYTICS_REPLICA_URL` (a Postgres URL of the replica a replication tool reads,
read-only; a secret) and `analytics.replica.max-lag-seconds`. The health job reads the replay lag with a
5 second timeout and audits `analytics.replica-lag` on each crossing. A malformed URL refuses startup.

## 6. Reclassifying a field

A field that becomes pii or sensitive after a view published it is forced to null in the published
view in the same write (`drift: BLOCKED_COLUMN`) until the declaration redacts it or an operator
switch allows it; it never keeps leaking.
