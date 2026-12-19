# P10.17 — Analytics extraction: declared, classified, versioned schemas for external replication

> **Status:** 🟡 Partial (2026-12-16). **Security slice.** Built: the published-schema renderer, the
> read-only role contract with its check (`kn-db` `analytics`, R12-R16, R21-R23, R38 at the database
> level), migration 0340 (tables, key and hash function, grants table), the `analytics-schemas` config
> type, permissions, settings, errors, the `core-analytics` planner (types, policy, redactions, contract
> diff, keyed pseudonym, metrics), the tombstone of every hard delete of a user collection and the
> write-time `updatedAt` stamp (R16, R17), the grants and contract schemas and the grants OpenAPI.
> Also built (2026-12-16, second session): the apply hook (R32: validator R2-R11/R28/R30, effect that
> plans and renders the schemas in `TenantTx::ddl` and stores the applied contract, change rows and
> key, rolling the declaration back on failure), the delete guards R29 and R25 and the keep guard (R30),
> the `analyticsExposable` attribute (R2), the grants route with its role check (R22, R24, R25), the
> maintenance job (retire at the sunset, grant expiry, tombstone prune), the audit events (R41) and
> the black-box cases of the existing `acceptance/api` spec.
> Also built (2026-12-16, third session): the cursor-index job and the `applying` completion (R20),
> the health job (replica lag from `KN_ANALYTICS_REPLICA_URL`, freshness, drift, auto-repair, the
> catalog self-check R38 at runtime, re-apply of `blocked`; R34-R37), the reconcile re-creation of a
> missing view (R36), the config plan DDL lines, `analytics-schema.changed` as a flow trigger, R42,
> the tombstone prune dry-run until armed, and the seeded list, new and edit pages (R43).
> R43 also has the column table, schema-change list and platform grants page. Remaining work
> includes the kn-observability dashboard row, `external_tenant_records_unmanaged_grants` (waits for
> p8/01), remaining extraction cases and the R42 DB test. A test-only streaming replica overlay and
> live health acceptance case cover R34. See
> Implementation outcomes. It changes `kn-sdk-rust/crates/kn-db/src/ddl.rs`
> and `migrate.rs` (the DDL session and the role contract: `.github/security-paths.yaml`, spec p9/03),
> adds a database role and grants that expose tenant data outside the application, touches field
> classification (spec p2/21) and adds platform-admin routes. Craig reviews the spec; the reviewer bot
> reads it.
> **Repos:** kn-protocol, kn-core (`core-model`, `core-metadata`, `core-storage`, `core-config`,
> `core-jobs`, the new `core-analytics`), kn-sdk-rust (`kn-db`), kn-sdk-web (generated types), kn-dev
> (Postgres init script, CI service setup, acceptance, inventory) · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has no extraction surface; its reporting is
> in-product (inventory `analytics.dashboards`, `analytics.reports`) and its change feed `_changes`
> and tombstones are `later` (`inventory/features.yaml`, `core.query.changes-feed`). This spec reads
> Kelta Next as audited at `origin/main` `2112f4cbd`: specs p1/02, p1/07, p2/21, p2/24, p2/30, p8/01,
> p8/09, p9/03; `kn-sdk-rust/crates/kn-db/src/{ddl.rs,migrate.rs,policy.rs,tx.rs}`;
> `compose/postgres/10-kelta-next.sh`.

"Spec pN/NN" names another slice and its terms are used as defined there: data schema, user table,
`TenantTx`, DDL session (p1/07 Q4), tenant isolation policy (p1/02), `treeScope`, `org_node_id`,
`kn_org_root` (p9/03), field classification `pii`/`sensitive`/`secret` and protected (encrypted)
fields (p2/21), tenant external database (p8/01). **p10/08** (erasure, retention, legal hold, soft
delete) owns whether a record delete leaves the row; this spec reads its outcome (R16). **p10/03**
(`MONEY`) adds a column type later; this spec's type list is closed and grows by value.

## 1. Scope

Inventory rows: new `analytics.extraction-schemas`, `analytics.extraction-role`,
`analytics.extraction-health`; reads `core.query.changes-feed` (deletion markers).

**The job.** A business keeps its operational data in the platform and its analysis in a warehouse.
A replication tool (a managed ELT service, a CDC job, a scheduled export) copies tables from the
database into the warehouse. Without help, that tool is pointed at the application's tables: it sees
columns nobody meant to publish (personal data, ciphertext, internal flags), breaks when a field is
renamed or removed, cannot see deletions, and holds a credential that can write. What the business
needs is a **published surface**: a small set of tables whose columns, types and meaning are declared,
classified and versioned; that a **read-only** database role may read and nothing else; that is scoped
to one tenant; that carries change-tracking columns; and that tells operators when it is stale or when
its shape changes.

**What exists.** A tenant's user tables are real Postgres tables in the tenant's own data schema
(`t_<slug>`, p1/07 Behavior 1), each with `id`, `tenant_id`, `created_at`, `created_by`, `updated_at`,
`updated_by`, plus `org_node_id` on a tree-scoped collection, one column per field named by
`field.column_name` (which never changes, p1/07 item 4), under `FORCE ROW LEVEL SECURITY` with the
tenant policy (`kn-db/src/policy.rs`). The roles are `kn_platform` (owner, `BYPASSRLS`), the
application role, and `kn_org_root` (p9/03 R5; `compose/postgres/10-kelta-next.sh`); a role is
provisioned outside migrations because `kn_platform` is `NOCREATEROLE` (p1/02 C18). Field
classification (`pii`, `sensitive`, `secret`) and encryption exist and `pii` is "reported only" (p2/21
R15, C8). A record delete is a hard delete and leaves nothing behind (no soft-delete flag, p1/07 item 3;
no tombstone table in `kn-core`; the history table keeps a `DELETED` version only on tracked
collections, p2/30 R2, R8). There is no read replica and no analytics role anywhere in the repo.

**What this slice makes work.**

1. A **declaration** (`analytics-schemas`, tenant config): a named, versioned set of **views**, each a
   projection of one collection with named, typed, classified columns, an optional row filter, and a
   redaction policy per column (R1–R11).
2. A **published Postgres schema** per declaration, generated by core in the DDL session, holding
   views only, with change-tracking and deletion markers (R12–R20).
3. A **read-only role** `kn_analytics_reader` and **platform-admin grants** that connect a named
   database login to exactly one tenant's published schemas (R21–R27).
4. **Compatibility rules and change notice**: additive within a version, a new version for a break,
   a deprecation window, events and a `_schema_changes` view (R28–R33).
5. **Health**: replica lag, drift, freshness, view cost (R34–R38).

**Not in this slice.** The replication tool and the warehouse; a BI or reporting product (BI is
external; in-product dashboards are p8/09 and the aggregate API); an export file API (the `_changes`
feed for apps stays `later`); row-level history of a record over time (p2/30); any platform table that
holds identity or credentials. Where the data is read from, a read replica or the primary, is the
operator's choice (R39).

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/analytics-schemas.spec.ts` (the
declaration API) and a new small suite `acceptance/analytics/` that connects to the test stack's
Postgres as a provisioned reader login (the only suite that speaks SQL).

### Terms

| Term | Meaning |
|---|---|
| declaration | One `analytics-schemas` item: `name`, `version`, views, status. |
| view | One published table: a read-only SQL view over one collection. |
| column contract | A view column's name, type, classification, redaction and meaning, frozen within a version. |
| published schema | The Postgres schema a declaration renders into: `an_…` (R12). |
| reader | A database login that holds `kn_analytics_reader` and a grant (R21–R25). |
| grant | An `analytics-grants` platform item: which login may read which tenant's published schemas. |
| tombstone | A deletion marker row (R16). |

## 2. Behavior

### The declaration

| # | Rule |
|---|---|
| R1 | **`analytics-schemas` is a tenant config type** (`kind: config`, natural key `name` `^[a-z][a-z0-9_]{0,39}$`, one item per `(name, version)`; core's package: plan, apply, bundles, git and history work as for every config type, specs p2/08, p2/31, p2/36). A bundle or a module's package may carry declarations (a service declares its own, p2/36, p4/01 C2). Attributes: `version` (integer ≥ 1, immutable), `displayName`, `description`, `status` (`active`, `deprecated`, `retired`; R30), `supersedes` (the previous version's number, optional), `sunsetAt` (a date, required when `deprecated`), `views` (R2), `policy` (R9). An item holds no secret and no credential. |
| R2 | **A view** is `{name, collection, description, columns, filter?, changeTracking}`. `name` is `^[a-z][a-z0-9_]{0,62}$` and unique in the declaration. `collection` is a user collection of the tenant, or a **system collection whose definition carries `analyticsExposable: true`** (a new collection attribute; core's package sets it for `org-nodes` and `org-node-types` only, so a warehouse can roll up by the tree; a tenant cannot set it, and no collection holding identity, credentials, tokens or audit is ever exposable; to confirm the list). A view reads **one** collection; there are no joins, no computed SQL and no free SQL anywhere in a declaration. |
| R3 | **A column** is `{name, field, type?, description, classification, redaction}`. `field` names a field of the collection (or one of its system columns, R5); `name` defaults to the field's `column_name`, which p1/07 fixes at creation, so the default is stable by construction; an explicit alias is frozen with the version. `type` is derived from the field and may only narrow (R4). `description` is required (≤ 500): a warehouse catalog needs it. `classification` is **read from the field at apply time**, never taken from the item (an item that states a different value is `400 classificationMismatch`); it is copied into the view's metadata (R19). |
| R4 | **The type contract is closed**: `text`, `bigint`, `numeric(p,s)`, `boolean`, `date`, `timestamptz`, `uuid`, `jsonb`. Each field type maps to one (STRING/TEXT/PICKLIST → `text`; INTEGER/LONG → `bigint`; DECIMAL → `numeric` with the field's precision and scale; DATE → `date`; DATETIME → `timestamptz`; LOOKUP → `uuid` (the referenced id; no join, no display name); BOOLEAN → `boolean`; JSON → `jsonb`, only when its classification is none and the view sets `allowJson: true`). A field whose storage type is `bytes`, `vector` or a many-valued array is refused (`400 columnTypeUnsupported`), as is any type the catalog adds later until this list grows (the failure is closed). |
| R5 | **System columns a view may carry:** `id`, `created_at`, `updated_at`, `created_by`, `updated_by`, `org_node_id` (on a `treeScope: node` collection, p9/03 R13; **always** emitted on such a collection: a view cannot drop it, so every warehouse row stays attributable to its node), and the change-tracking columns of R15. `tenant_id` is **never** a column: a published schema is one tenant's (R12), so the column would only invite cross-tenant joins in the warehouse. |
| R6 | **Refused columns, always, by no setting:** a field with `classification: secret`; any `encrypted` (protected) field; a `serverOnly` field; a field of a system collection other than the exposable ones' ordinary fields; any credential, token, hash or key column. Each refusal is `400 columnNotExtractable` at the column's pointer with `meta.reason`. This is the structural half of "exclude secrets and protected fields": there is no way to ask for them. |
| R7 | **Classified columns are policy-gated.** A `sensitive` field is refused unless the declaration's `policy.sensitive` is `allow` and the tenant-tier setting `analytics.sensitive.allowed` is true (default **false**). A `pii` field is refused unless `redaction` is not `none`, or `policy.pii` is `allow` and `analytics.pii.allowed` is true (default **false**). Setting either tenant switch is a platform-operator act (`protected: true`, as spec p4/01 C19's per-tenant settings). |
| R8 | **Redaction is a column attribute** from a closed list: `none`; `null` (the column exists and is always null: keeps the shape of a contract while withholding the value); `mask` (`mask: {keepLeft, keepRight}`, replaced elsewhere by `*`, `text` only); `truncate` (`date`/`timestamptz` to `year`, `quarter`, `month`, `day`; `numeric`/`bigint` to a `bucket` width); `hash` (R10). It is rendered by core into the view's SQL from the declaration, never typed by a user as SQL. |
| R9 | **`policy`** is `{pii: exclude \| allow, sensitive: exclude \| allow, allowJson: false, filterExitMarkers: false}`. `exclude` (the default) means a `pii` or `sensitive` column that is not redacted is refused at save (R7) rather than silently dropped, so a declaration says what it publishes. |
| R10 | **`hash` is a keyed pseudonym.** `hash` renders `kn_analytics_hash(<view's pseudonym domain>, <value>)`, a `SECURITY DEFINER` function owned by `kn_platform` (EXECUTE revoked from `PUBLIC`, so a reader cannot call it; the view, owned by `kn_platform`, can) that returns the lower-case hex HMAC-SHA-256 of the value under a key derived from the platform key ring for the domain `kn-core/analytics/v1` and the tenant and declaration name (the vault's HKDF pattern, spec p3/05 C5). The key is read inside the function from a table only `kn_platform` can read; it is never in a view definition, so the reader cannot see it. A hash is deterministic within a tenant and declaration (a warehouse can join on it) and different across them. The limit is stated in the field editor: a low-entropy value (a short code list) can be guessed by hashing guesses, so `hash` is pseudonymization, not anonymization. To confirm in the implementation spike: that a view owned by a `BYPASSRLS` owner may call a definer function without a role switch. |
| R11 | **A row filter** is `filter`: the record query grammar's `filter` tree (spec p2/03's operators), parsed by `core-query` and rendered by sea-query, never SQL text. It may name only extractable fields of the collection (a filter on a protected field is `400 INVALID_QUERY`, spec p2/21 R8). Typical use: publish only rows in a released state (`status eq RELEASED`). Rows outside the filter are absent from the view for the reader (R16 says what a row that later leaves the filter looks like). Reads of the collection through the API are unaffected. |

### The published schema

| # | Rule |
|---|---|
| R12 | **One Postgres schema per (tenant, declaration, version, grant scope).** Its name is `an_` + the tenant's slug part as `data_schema` derives it (`t_` dropped) + `__` + `name` + `_v` + `version` (and `__n<8 hex>` for a node-scoped grant, R25), shortened with an md5 suffix past 63 bytes by the same function as `TenantScope::data_schema()`; computed by one function in `kn-db` and never parsed. The schema is created `AUTHORIZATION kn_platform` and holds **views only** (no table, function or type), `security_invoker` off, owned by `kn_platform`. It exists only while the declaration is not `retired`. |
| R13 | **Tenant scoping is in the view, not in a session variable.** The reader has no tenant binding, so the tenant policy would yield zero rows; a session variable the reader could `SET` would be a hole. Each view therefore carries `WHERE tenant_id = '<tenant id>'::uuid` as a literal (as the table's own `CHECK` does, p2/12) in its definition, over the base table read by its `BYPASSRLS` owner. The literal comes from the tenant being applied, never from the item. A catalog test asserts that every view in every published schema contains exactly its tenant's literal and reads exactly one base table (R38). |
| R14 | **Node scope.** A view over a `treeScope: node` collection exposes every node of the tenant by default (a grant at the tenant, R24). A grant that names an `orgNode` (R25) renders its own schema whose views add `AND org_node_id IN (SELECT descendant_id FROM public.org_node_closure WHERE tenant_id = <t> AND ancestor_id = <node>)` as literals. A `treeScope: tenant` collection is the same for both. Moving a record between nodes is therefore visible as a change of `org_node_id` and, for a node-scoped reader, as an appearance or a deletion. |
| R15 | **Change-tracking columns** on every view (`changeTracking: true` is the only supported value in v1: a view cannot opt out): `updated_at` (existing; the cursor), `_deleted` (boolean) and `_change_kind` (`C` for a live row whose `created_at = updated_at`, `U` for another live row, `D` for a tombstone or an exit marker, R16). The tool keeps its own cursor. They are named with a leading underscore and are reserved: a field whose `column_name` begins with `_` cannot be exposed under that name (`400 reservedColumn`). |
| R16 | **Deletions are visible.** A hard delete leaves no row, so the platform writes a **tombstone** in the delete's own transaction: `record_tombstone (tenant_id, collection, record_id, org_node_id, deleted_at, deleted_by)` in `public`, tenant-isolated like every tenant table, one row per delete (`core-storage`'s delete path, a security path), kept `analytics.tombstone.retention-days` (tenant tier, default 90, ≥ the longest extraction gap the operator accepts; a job prunes it, dry-run until armed, spec p3/04). A view exposes `UNION ALL` of its live rows (`_deleted` false) and the collection's tombstones inside the declaration's filter-free domain: `id`, `updated_at = deleted_at`, `org_node_id`, `_deleted` true, `_change_kind` `D`, and every other column `NULL` (a tombstone holds no value, so a deletion also erases nothing it should not and publishes nothing). Where p10/08 gives a collection **soft delete**, the row stays and its `deleted_at` becomes `_deleted`/`updated_at`; the tombstone is then not written for that collection (to confirm the column names with p10/08's author). A row that leaves a view's `filter` is **not** a tombstone, and with the default it simply stops appearing (a tool that merges by `updated_at` never learns it left; the runbook says to full-refresh such a view). With `policy.filterExitMarkers: true` the view instead lists every row of the collection and shows a row outside the filter as `_deleted` true, `_change_kind` `D`, `updated_at` as stored and every other column `NULL`, so a merging tool drops it; the cost is that the **ids and `updated_at` of unfiltered rows become visible** to the reader, which is why it is off by default (open question 10). |
| R17 | **`updated_at` is the cursor, and it must be trustworthy.** The write pipeline stamps `updated_at` on every insert and update (p1/07 item 3 and the stamp stage). An update that changes nothing writes nothing and does not move it (p2/30 R2). The pipeline stamps from `clock_timestamp()` at write time, not the transaction start, so a long transaction does not commit a row with an old stamp **below** a cursor already read (to confirm against the stamp stage in `core-query`; if it uses the transaction start, this spec changes the stamp, a security-neutral edit). Residual skew is handled by the watermark (R18). |
| R18 | **The `_meta` view.** Every published schema holds one view `_meta` with a single row: `schema_name`, `declaration`, `version`, `status`, `declared_at`, `applied_at`, `contract_sha256` (a hash of the column contracts), `watermark` (`now() - interval 'analytics.watermark-lag-seconds'`, default 60 s), `tombstone_retention_days`. A tool that extracts only rows with `updated_at <= watermark` cannot miss a row committed late by a transaction shorter than the lag (the pool's `statement_timeout` and idle-in-transaction timeouts bound transactions; to confirm the values). |
| R19 | **The `_columns` view** lists, per view and column: `view_name`, `column_name`, `ordinal`, `data_type`, `description`, `classification`, `redaction`, `nullable`, `source_field`. A warehouse catalog reads it to tag columns; a change to it is a change of the contract (R28). `_schema_changes` (R33) is the third meta view. The three meta views are always present and never filtered. |
| R20 | **Cost is bounded by shape.** At most `analytics.max-schemas-per-tenant` declarations (a quota, default 10), `analytics.max-views` per declaration (default 50), `analytics.max-columns` per view (default 200). A view is one scan of one table with a literal tenant predicate on the table's leading index (`tenant_id` leads every key, p1/07 item 9), so an extraction is a range scan on `(tenant_id, updated_at)`: the DDL session also creates `an_<table>_cursor` indexes on `(tenant_id, updated_at, id)` for a collection that has a declared view (a one-time index per collection, dropped with the last declaration; `CREATE INDEX CONCURRENTLY` is not possible in the DDL session's transaction, so a table over `analytics.index.sync-rows` rows (default 5,000,000) is indexed by the job `analytics.index` instead and the declaration is `applying` until it finishes). |

### The read-only role and grants

| # | Rule |
|---|---|
| R21 | **The role contract.** `kn_analytics_reader` is `NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB`, is a member of no other role and not of `kn_platform` or the application role, owns nothing, holds **no** privilege except `USAGE` on a published schema and `SELECT` on its views (granted by R24), and has the role settings `default_transaction_read_only = on`, `statement_timeout` (≤ `analytics.reader.max-statement-seconds`, default 300 s), `idle_in_transaction_session_timeout` and `lock_timeout`. Like `kn_org_root` it is provisioned outside migrations (p9/03 R5; `compose/postgres/10-kelta-next.sh`, `.github/actions/test-services`, `rust-ci.yml`'s service setup, kn-db `testing.rs`), because no migration role can create a role. A reader is a **login role the operator creates**, granted `kn_analytics_reader`, never the application role, `kn_platform` or a superuser. |
| R22 | **`kn migrate` checks the contract** and refuses to apply an analytics step otherwise (`kn_db::migrate`, beside the `kn_org_root` check, p9/03 R5): the role exists with the exact flags, has no object privileges outside the published schemas, no default privileges, no membership of `kn_platform` or the application role, and the role settings of R21; and **every member login** is `NOSUPERUSER NOBYPASSRLS NOCREATEROLE`, holds no `CREATE` on any schema, owns nothing, and is not a member of anything that does. A violation fails with a named error (`ANALYTICS_ROLE_UNSAFE`, `meta.role`, `meta.problem`) and the platform serves without the analytics feature (declarations stay stored and `status: blocked`), not without its data. A cluster that provisions no `kn_analytics_reader` serves normally with analytics off (`analytics.enabled` platform setting, default false until the role exists). |
| R23 | **No write is possible.** The reader owns nothing and holds only `SELECT` on views; every view's SQL is a `SELECT`, with no function that writes; `default_transaction_read_only` makes a session read-only even if a privilege were granted by mistake. A test connects as a reader and tries `INSERT`, `UPDATE`, `DELETE`, `CREATE`, `DROP`, `TRUNCATE`, `COPY ... FROM`, `SET ROLE kn_platform`, `SET app.current_tenant_id`, `SELECT` on a base table in any `t_` schema, on `public`'s tables and on the platform's other schemas (`notify`, `kn_data`): each is refused (`42501` or a read-only error). |
| R24 | **`analytics-grants` is a platform item** (a platform config-like collection, `kind: config`, tenancy `platform`, route `/api/admin/analytics-grants`, platform admin only with `MANAGE_TENANTS` through the grant of spec p1/06, session-only, route tag `session-only`, so a PAT is refused; the pattern of `platform-credentials`, p3/05 C11). Attributes: `role` (an existing login role name, `^[a-z_][a-z0-9_]{0,62}$`), `tenant` (a tenant id), `declarations` (a list of declaration names; empty = every active and deprecated declaration of the tenant), `orgNode` (R25), `expiresAt` (optional date: a grant lapses on its own), `note`. Creating a grant checks R22's login rules for that role and then, in the tenant's DDL session, `GRANT USAGE ON SCHEMA` and `GRANT SELECT ON ALL TABLES IN SCHEMA` (views) on each matching published schema; a later declaration of the tenant is granted when it applies, and a retired schema's grants vanish with the schema. Deleting a grant revokes. A grant is audited (R41). |
| R25 | **A node-scoped grant** (`orgNode` set) is the way an operator gives a downstream party one customer's data: it receives schemas rendered with R14's predicate, separate from the tenant-wide ones, and cannot be granted a tenant-wide schema in the same grant. The `orgNode` must be a node of the tenant (`400 reference`) and exist while the grant does (an `org-nodes` delete while a grant names it is `409 IN_USE`, `meta.dependants` naming `{type: "analytics-grants", key, path: "/orgNode"}`). |
| R26 | **No tenant admin reaches the role.** A tenant admin writes declarations (R1) with `MANAGE_ANALYTICS` (new, admin-grade, `setupGrade: true`, PAT writes need consent as spec p3/05 C10) and reads status with `VIEW_ANALYTICS` (new). They cannot create a grant, read a grant or see which logins exist. Publishing a declaration changes what a *granted* reader sees; without a grant it is visible to no one, so a tenant cannot expose data to a login the operator did not approve. |
| R27 | **Extraction access is not a platform audit event** (PostgreSQL reads cannot be seen by the application); the operator enables `pgaudit` or the provider's equivalent on `kn_analytics_reader`'s members (runbook, R44). What the platform audits is who may read and what (R41). |

### Compatibility, versions and notice

| # | Rule |
|---|---|
| R28 | **A version's contract is frozen.** The applied contract of a `(name, version)` is stored (`analytics_schema_applied`: the columns as in `_columns`, its `contract_sha256`). A later write to the same `(name, version)` may only: add a view; add a column at the end of a view; make a description clearer; mark `deprecated`. Any other change (remove, rename or retype a column or view, change a redaction to expose more, change a filter, change a classification the other way) is `409 ANALYTICS_BREAKING_CHANGE` with `meta.changes` listing each as `{kind, view, column}`; the author creates `version + 1` with `supersedes`. A tighter redaction (value to `null`) is allowed within a version but is reported as a change event (R33), since it changes content. |
| R29 | **Dependencies on fields are guarded.** A field named by a column of an `active` or `deprecated` declaration cannot be deleted, deactivated, renamed (its `column_name` never changes, p1/07 item 4) or have its type changed: `409 IN_USE` (`meta.dependants` `{type: "analytics-schemas", key: <name>@v<version>, path: "/views/<i>/columns/<j>"}`, spec p2/08 G2). A collection delete is refused the same way. A field's **classification** may change: R31. |
| R30 | **Lifecycle.** `active` → `deprecated` (needs `sunsetAt` at least `analytics.deprecation.min-days` ahead, default 30) → `retired`. `retired` drops the published schema and its grants, and happens by the job `analytics.retire` at `sunsetAt`, or by an admin only after `sunsetAt` has passed: an earlier retire is `409 ANALYTICS_SUNSET_NOT_REACHED` (a warehouse pipeline must have its notice). Two versions of one name may be `active` at once while a consumer migrates. A `retired` item stays in the config tree (history), and its `name`+`version` cannot be reused. |
| R31 | **Reclassification fails closed.** When a field's classification changes so that a published column now violates R6 or R7 (a field becomes `pii` or `secret`, or is encrypted at creation of a new field replacing it), core, in the same write, **replaces the view with the column forced to NULL**, sets the declaration's `drift` to `BLOCKED_COLUMN` and publishes the event of R33. The column's contract (name, type) stays so a warehouse load does not break; the value stops. An author fixes the declaration (`redaction: hash`, or a new version without the column) to clear it. |
| R32 | **Apply is part of the write.** Saving a declaration (API, plan/apply, git) runs, in the collection-write style of p2/48 R11, the DDL in `TenantTx::ddl`: create the schema and views, the cursor indexes (R20), the meta views and the grants (R24), under the tenant's DDL lock, in the same request. A failure rolls the declaration back. Reconcile (`core-storage`) re-creates a missing view, reports a view whose definition differs from the stored contract as `drift` (R36) and never drops an object it does not know (an orphan `an_` schema is reported). A **config plan** lists each view and index as a DDL line (as `unique_ops`/`range_ops`, spec p2/48 R15). |
| R33 | **Schema-change notice, three ways.** (a) The view `_schema_changes` in every published schema: `at`, `kind` (`view_added`, `column_added`, `deprecated`, `sunset_set`, `retired`, `redaction_tightened`, `blocked_column`), `view_name`, `column_name`, `detail` (static), newest last, rows kept `analytics.changes.retention-days` (default 365), so a pipeline can poll the surface it already reads. (b) An outbox event `kn.analytics.schema-changed.<tenantId>` (event type `analytics-schema.changed`, `audit: true`, triggerable, spec p3/09) with the same fields, so a tenant flow can notify its data team (through p10/13) or open a ticket. (c) The declaration's `status` and `drift`, shown on the setup page (R43). No notice names a value. |

### Health and operations

| # | Rule |
|---|---|
| R34 | **Replica lag** (when a replica is configured): the bootstrap variable `KN_ANALYTICS_REPLICA_URL` (optional, a connection string of the **platform's own** read-only monitor login on the replica; a secret, never logged; it needs no tenant data and only `pg_last_xact_replay_timestamp()` and `pg_is_in_recovery()`), read by the job `analytics.health` every `analytics.health.interval-seconds` (default 60). It publishes `kn_analytics_replica_lag_seconds` and, when the lag passes `analytics.replica.max-lag-seconds` (default 300), the event `analytics.replica-lag` (not audited). Without the variable there is no lag metric and the runbook says the operator's replica is not watched by the platform. |
| R35 | **Freshness.** The same job computes per declaration `kn_analytics_freshness_seconds` (now minus the newest `updated_at` over its views, computed from the base tables by the job in the tenant's `TenantTx`, never from the reader's session) and flags a declaration whose views have **no** changes for `analytics.freshness.stale-seconds` (default 86400) as `stale`: only informational, since a quiet table is not an error. |
| R36 | **Drift.** The job also compares each published schema with the stored contract (R32) and sets `drift` to `NONE`, `MISSING_VIEW`, `DEFINITION_CHANGED`, `ORPHAN_OBJECT` or `BLOCKED_COLUMN`, publishing `kn_analytics_drift{kind}` (gauge, no tenant label) and the event of R33 on a new drift. `DEFINITION_CHANGED` also repairs on the next reconcile if `analytics.drift.auto-repair` is true (default true for `MISSING_VIEW`, false otherwise). |
| R37 | **Metrics carry no tenant, view or column label** (spec p5/13 C22): `kn_analytics_replica_lag_seconds`, `kn_analytics_freshness_seconds` (gauge, histogram of the declarations' values), `kn_analytics_drift{kind}`, `kn_analytics_apply_total{outcome}`, `kn_analytics_tombstones_total`, `kn_analytics_role_check{outcome}`. kn-observability's package gains a seeded dashboard row on them (spec p5/18). |
| R38 | **A catalog self-check** runs in `kn migrate` and in the job: every object in every `an_*` schema is a view owned by `kn_platform`; it reads exactly one table; its text contains its tenant's literal; no column of it maps to a field whose classification or encryption R6 refuses; `kn_analytics_reader` and its members hold no other privilege; no `an_` schema is granted to `PUBLIC` or to the application role. Any failure is `ANALYTICS_CATALOG_UNSAFE`, the schema's grants are revoked at once and the declaration is `BLOCKED`. `check_catalog` gains the convention (`TreeScoped`-style exception list: published schemas are not tenant tables). |
| R39 | **Where the reader connects.** Supported: (a) the primary, with `statement_timeout` as R21 limits it; (b) a physical streaming replica of the whole cluster, which carries the views, roles and grants unchanged (**recommended**: extraction load never touches the write path). Logical replication of tables and a standalone replica of views are not supported. A tenant on an **external database** (spec p8/01) renders the same views in its own data database through the data plane's DDL, and the grants are not managed there (the customer owns that cluster's roles; the grant step records `UNMANAGED`); the extraction tool connects to the customer's database, and the contract, `_meta`, `_columns` and tombstones are identical (to confirm that the data plane's DDL intent carries the view creation, spec p8/01 R19). |

### Security, audit and limits

| # | Rule |
|---|---|
| R40 | **Tenant isolation holds by type, and by catalog.** Declaration and grant routes run in the caller's `TenantTx` (grants in a labelled `PlatformTx`, spec p3/05 C11's pattern); the DDL runs in the DDL session of the tenant being applied (rule 4); no statement of the apply names another tenant. R13 and R38 make a cross-tenant read through a view a failed test. |
| R41 | **Audit.** Security `event-types` rows (spec p2/11, category `analytics`, `audit: true`): `analytics-schema.applied`, `.deprecated`, `.retired`, `.blocked`, `analytics-grant.created`, `.deleted`, `.expired`, `analytics-role.unsafe`; the item's name, version, the grant's role and tenant, and the changed column names (never a value). A change to `analytics.pii.allowed` or `analytics.sensitive.allowed` is an audited platform-settings change (spec p2/11). |
| R42 | **Permissions.** `MANAGE_ANALYTICS` writes declarations; `VIEW_ANALYTICS` reads declarations, status, drift and freshness; grants need the platform admin. A member has none. A declaration's column list reveals which fields exist, so reading needs `VIEW_ANALYTICS`, not `VIEW_SETUP` alone. A write that publishes a `pii` or `sensitive` column additionally needs the writer to hold read access to that field (field security, spec p2/24), so a writer cannot publish what they cannot see. |
| R43 | **Pages are seeded views** (p3 design call 8): `/setup/analytics` (`setupCategory: data`, `VIEW_ANALYTICS`): the declarations with version, status, drift and freshness, a column table with classification and redaction, a "what changed" list from `_schema_changes`, and a deprecate action. The platform admin's grants page is a seeded view backed by `/api/admin/analytics-grants`. |
| R44 | **Runbook** (kn-core `docs/runbooks/analytics.md`): create a login, grant `kn_analytics_reader`, set role settings; create a platform grant; point the tool at the schema; a replica topology; reading `_meta` and `_columns`; the watermark and the cursor rule (`updated_at <= watermark`); how deletions arrive; rotating the login's password (a database credential held by the operator and the tool, never by the platform); enabling `pgaudit`; the version change procedure and notice. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | New config type `analytics-schemas` and platform type `analytics-grants`. | yes | The contract is data, versioned, reviewable and bundled with the service that owns the collections (rule 1). |
| C2 | Published schemas are **views owned by `kn_platform`**, with the tenant literal baked in, not RLS and not a session variable (R13). | no | The reader has no binding; a session-set tenant would be user-settable. |
| C3 | New database role `kn_analytics_reader`, provisioned beside `kn_org_root`, and `kn migrate`'s check (R21, R22). | no (operators) | Read-only by construction and checked, not by convention. |
| C4 | A `record_tombstone` table written by every hard delete (R16); soft delete, where p10/08 enables it, replaces it per collection. | no (no API) | A pull-based extractor cannot see a delete otherwise. A small insert in the delete's own transaction. |
| C5 | Columns `_deleted`, `_change_kind` on every view, and meta views `_meta`, `_columns`, `_schema_changes`. | yes (the surface) | Change tracking and a self-describing contract (R15, R18, R19, R33). |
| C6 | The write pipeline's `updated_at` stamp is `clock_timestamp()` if it is not (R17). | no | Cursor correctness for long transactions. To confirm first. |
| C7 | Field delete, rename and type change are refused while a declaration names the field (R29). | yes | A published column cannot vanish silently. |
| C8 | `analyticsExposable` collection attribute (system collections). | no | R2. |
| C9 | New settings: `analytics.enabled`, `analytics.pii.allowed`, `analytics.sensitive.allowed`, `analytics.tombstone.retention-days`, `analytics.max-*`, `analytics.deprecation.min-days`, `analytics.watermark-lag-seconds`, `analytics.reader.max-statement-seconds`, `analytics.changes.retention-days`, `analytics.health.interval-seconds`, `analytics.replica.max-lag-seconds`, `analytics.freshness.stale-seconds`, `analytics.drift.auto-repair`, `analytics.index.sync-rows`, and the quota `quota.analytics-schemas`. One optional bootstrap variable `KN_ANALYTICS_REPLICA_URL`. | no | Rule 1 and rule 6 (the variable is the one value needed before settings and holds a secret). |
| C10 | New permissions `MANAGE_ANALYTICS`, `VIEW_ANALYTICS`. | yes | R26, R42. |
| C11 | New error codes `ANALYTICS_BREAKING_CHANGE`, `ANALYTICS_SUNSET_NOT_REACHED`, `ANALYTICS_ROLE_UNSAFE`, `ANALYTICS_CATALOG_UNSAFE`, and field codes `columnNotExtractable`, `columnTypeUnsupported`, `classificationMismatch`, `reservedColumn`. | yes | One code per refusal a client can act on. |
| C12 | `kn-db`: `DdlOp::CreateAnalyticsView`, `ReplaceAnalyticsView`, `DropAnalyticsSchema`, `GrantAnalyticsRead`, `names::analytics_schema`, and the role check. | no | R12, R22, R24. |

## 4. Not ported

Nothing. There is no reference behavior. The `_changes` feed for applications (a cursor over the API,
`core.query.changes-feed`) stays `later`; the tombstone table of R16 is the same data and that feed can
read it when someone needs it.

## 5. Open questions

For Craig. Each has my recommendation.

1. **Views, or a physical copy?** Views on the live tables put extraction load on whichever database the reader connects to. *Recommend views plus a physical replica for any tenant that extracts regularly* (R39): a copy table per view doubles storage and adds a second write path that can lag or break. A materialized option can wait for a tenant that shows the load.
2. **May `pii` ever be published unredacted?** R7 allows it only by a tenant switch an operator holds. *Recommend that*, default off: a warehouse in a regulated tenant often needs identifiers; the decision belongs to the operator and the contract, with an audit trail.
3. **Node-scoped grants (R25).** The tree makes "give this party one customer's data" natural. *Recommend keep*; it renders extra schemas, so a quota `analytics.max-node-grants` (default 20) bounds it.
4. **Tombstone retention.** R16's 90 days is a guess about how long an extraction may be paused. *Recommend 90, tenant tier*; an operator whose pipeline can be down longer raises it, or runs a full reload.
5. **Soft delete (p10/08).** If every collection moved to soft delete, the tombstone table would be redundant. *Recommend building the tombstone now*: soft delete is per collection by p10/08's own design, and a pull extractor needs deletion markers for the rest.
6. **`updated_at` stamp (R17).** If the stamp is the transaction start, a late commit can fall under a cursor. *Recommend the `clock_timestamp()` change plus the watermark*; a monotonic per-collection change sequence would be exact but needs a sequence per table and a lock-free ordering that Postgres does not give.
7. **External-database tenants (R39).** Grants are the customer's. *Recommend leaving them unmanaged*; the declaration, contract and meta views still apply, so the surface is the same.
8. **Are system collections extractable at all (R2)?** Only the org tree, for roll-ups. *Recommend that list for v1*; users stay out because identity data is a different custody question (the analytics surface can carry a `user_id` uuid and the warehouse keeps its own people table from the business collections).
9. **Per-column key for `hash` (R10).** A derived key per declaration means changing a declaration's name changes every hash. *Recommend that*; the name and version are part of the contract.
10. **Filter-exit markers (R16).** Showing the ids of rows outside a filter is a small leak (a count and an id, never a value). *Recommend off by default*, on per view where the warehouse must drop rows that leave the filter.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3 | `analytics-schemas.spec.ts › a declaration names views over collections and defaults column names to the field's column name`; `› a bundle carries a declaration`; `› a system collection that is not exposable is refused` | `acceptance/api` (black-box) |
| R4 | `analytics-schemas.spec.ts › each field type maps to its column type`; `› bytes, vector and array fields are refused`; `core_analytics::types::tests::mapping_is_closed` | black-box; unit |
| R5 | `analytics-schemas.spec.ts › org_node_id is always emitted on a node collection and tenant_id never`; `› a column_name starting with an underscore is reservedColumn` | black-box |
| R6 | `analytics-schemas.spec.ts › secret, encrypted and serverOnly fields cannot be named`; `core_analytics::policy::tests::refusals_have_no_setting` | black-box; unit |
| R7, R9 | `analytics-schemas.spec.ts › a pii column is refused unless redacted or both switches allow it`; `› a tenant admin cannot set the operator switches` | black-box |
| R8 | `core_analytics::render::tests::{mask, truncate, null, golden_sql_per_redaction}` | unit |
| R10 | `extract.spec.ts › hash is stable within a declaration, differs across declarations and cannot be called by the reader`; `core_analytics::hash::tests::key_is_not_in_the_view_text`; `kn_core::analytics_it::definer_function_runs_under_a_bypassrls_owner` | `acceptance/analytics`; unit; DB |
| R11 | `analytics-schemas.spec.ts › a filter on a protected field is INVALID_QUERY`; `extract.spec.ts › only released rows are visible`; `› with filterExitMarkers a row that leaves the filter arrives as a deletion with null values` | black-box |
| R12, R13 | `kn_core::analytics_it::schema_name_is_computed_and_shortened`; `extract.spec.ts › each view carries its tenant's literal and returns that tenant's rows only`; `kn_db::ddl::tests::analytics_view_golden_sql` | DB; `acceptance/analytics`; kn-sdk-rust unit |
| R14, R25 | `extract.spec.ts › a node-scoped grant sees its subtree only`; `› a record moved out of the subtree reads as a deletion`; `analytics-schemas.spec.ts › deleting a node a grant names is 409 IN_USE` | `acceptance/analytics`; black-box |
| R15, R16 | `extract.spec.ts › every view has _deleted and _change_kind`; `› a delete appears as a tombstone with null values`; `kn_core::analytics_it::tombstone_is_written_in_the_delete_transaction`; `::a_rolled_back_delete_writes_none` | `acceptance/analytics`; DB |
| R17, R18 | `kn_core::analytics_it::updated_at_is_clock_timestamp`; `extract.spec.ts › the watermark excludes a row in a long transaction until it is old enough` | DB; `acceptance/analytics` |
| R19 | `extract.spec.ts › _columns lists type, classification and redaction for every column` | `acceptance/analytics` |
| R20 | `analytics-schemas.spec.ts › quotas on schemas, views and columns`; `kn_core::analytics_it::large_table_index_is_built_by_the_job_and_declaration_is_applying` | black-box; DB |
| R21, R22 | `kn_db::migrate::tests::{analytics_role_must_have_the_exact_flags, member_login_must_not_bypass_rls, member_must_not_hold_create}`; `compose.rs` check of the init script | kn-sdk-rust; kn unit |
| R23 | `extract.spec.ts › the reader cannot write, create, set role or read base tables` (one case per statement in R23) | `acceptance/analytics` |
| R24 | `analytics-schemas.spec.ts › only the platform admin creates a grant`; `› a PAT is refused`; `› a grant to a role that fails R22 is refused`; `extract.spec.ts › a reader with no grant sees no schema`; `› an expired grant is revoked` | black-box; `acceptance/analytics` |
| R26, R42 | `analytics-schemas.spec.ts › a member cannot read or write declarations`; `› publishing a pii column needs read on the field` | black-box |
| R27 | (documentation only; R44) | — |
| R28 | `analytics-schemas.spec.ts › an additive change is accepted and a removal is 409 with the changes listed`; `core_analytics::contract::tests::{append_only, tighter_redaction_is_a_change}` | black-box; unit |
| R29 | `analytics-schemas.spec.ts › a field a column names cannot be deleted, renamed or retyped`; `› its collection cannot be deleted` | black-box |
| R30 | `analytics-schemas.spec.ts › retire before the sunset date is 409`; `› two active versions coexist`; `extract.spec.ts › retire drops the schema and its grants` | black-box; `acceptance/analytics` |
| R31 | `extract.spec.ts › a field reclassified to pii nulls its column in the same write and the declaration is blocked` | `acceptance/analytics` |
| R32 | `analytics-schemas.spec.ts › a failed apply rolls the declaration back`; `core_storage::reconcile::tests::analytics_views_are_recreated_and_orphans_reported`; `core_config::plan::tests::analytics_ddl_lines` | black-box; kn-core unit |
| R33 | `analytics-schemas.spec.ts` covers the applied schema change; `analytics-events.spec.ts › R33 adding a published column dispatches a value-free event to a flow` | black-box |
| R34, R35, R36, R37 | `analytics-replica.spec.ts` (the real standby); `kn_core::records_it::analytics::health_publishes_lag_freshness_and_drift`; `core_analytics::metrics::tests::no_tenant_view_or_column_label` | live stack; DB; unit |
| R38 | `kn_core::analytics_it::catalog_self_check_fails_on_a_planted_cross_tenant_view`; `kn_db::testing::tests::check_catalog_accepts_published_schemas_as_an_exception` | DB; kn-sdk-rust |
| R39 | `acceptance/analytics` runs the same suite against a streaming replica of the test cluster in the split stack; `kn_core::analytics_it::external_tenant_records_unmanaged_grants` | `acceptance/analytics`; DB |
| R40, R41 | `kn_core::analytics_it::apply_names_only_its_tenant`; `analytics-schemas.spec.ts › applies, grants and unsafe-role findings are audited` | DB; black-box |
| R43 | `acceptance/api/tests/analytics-schemas.spec.ts` exercises the applied columns, change history and platform grants API. `acceptance/ui/tests/admin/analytics-schemas.spec.ts` exercises the seeded tabs and grants page. | black-box |
| C1–C12 | the route-table snapshot (`/api/admin/analytics-grants`: `session-only`); `core_settings::seed::tests::analytics_settings_are_seeded`; schema and OpenAPI validation in `kn-protocol`; the permission catalog snapshot | unit; protocol |

Every rule and change above has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/analytics-schemas.v1.schema.json`,
`schemas/platform/analytics-grants.v1.schema.json` (new); `schemas/analytics/` (`contract.v1`: the
`_columns` and `_meta` shapes, the type list and the `_change_kind` values); `openapi/core/analytics.yaml`
(declarations, status) and `openapi/admin/analytics-grants.yaml`; `collection-definition.v1` (`analyticsExposable`);
event types (`analytics-schema.changed`, `analytics.replica-lag`, the audit rows); `errors.yaml` (C11);
settings definitions; permissions; generated types (`pnpm generate`, `kn-sdk-web/packages/sdk/src/generated/core.ts`).
kn-core: a migration adding `record_tombstone`, `analytics_schema_applied`, `analytics_grant`,
`analytics_key` and `kn_analytics_hash`; `core-analytics` (new crate: types, render, contract diff,
apply, health, jobs `analytics.index`, `analytics.retire`, `analytics.health`, `analytics.tombstone.prune`);
`core-storage` (the delete path writes the tombstone; reconcile; the `updated_at` stamp, R17);
`core-query` (the filter renderer reuse); `core-metadata` and `core-model` (the config types, the
guards); `core-config` (plan lines); `core-authz` permissions; core's package (collections, views,
event types). kn-sdk-rust: `kn-db` (`ddl.rs`, `migrate.rs`, `testing.rs`, the name function). kn-dev:
`compose/postgres/10-kelta-next.sh`, `.github/actions/test-services`, `rust-ci.yml`, a replica overlay
for the split stack, `acceptance/analytics/`, inventory.

## 8. Docs to update

`kn-core/docs/config-types.md`, `system-collections.md`, `errors.md`, `schema.md`;
`kn-core/docs/runbooks/analytics.md` (R44); `kn-core/CLAUDE.md` package map (`core-analytics`);
`kn-sdk-rust/CLAUDE.md` (the role contract); `.claude/docs/stacks.md` (the reader login and replica
overlay); `kn-protocol/README.md`; `inventory/features.yaml` (the three new rows;
`core.query.changes-feed` note); `specs/p10/README.md` index; this status line. A **security PR**
(`kn-db` DDL and migrate, `core-storage` delete path, the platform-admin routes, the role provisioning),
so it waits for Craig's review.


## 9. Implementation outcomes (2026-12-16)

Open questions answered by this slice's recommendations, and what the code found:

- **R12 shortening** uses `kn_db::names::bounded` (SHA-256 based), not md5: one function for every
  generated identifier. The schema name is `an_<slug>__<name>_v<N>[__n<8hex>]`.
- **Natural key separator** of `analytics-schemas` is `:` (`name:version`).
- **R17 (`updated_at`)**: the stamp was `session.now()`, the application clock at session creation:
  neither the transaction start nor the instant of the write, so a slow request could stamp earlier
  than a commit a cursor had already passed. It is now `write_time(session.now())` in
  `core-metadata/src/pipeline.rs` (a fresh clock at the write, microsecond-truncated, never before the
  session's instant). The commit gap that remains is covered by `analytics.watermark-lag-seconds`
  (60). Platform-origin collections already use the database `now()`.
- **R16 and p10/08**: p10/08 builds no soft delete (its C9), so the soft-delete branch of R16 is
  dropped: every hard delete of a user collection (and of `org-nodes` and `org-node-types`) writes a
  `record_tombstone` row in the delete's transaction (`core-metadata/src/tombstone.rs`). It is
  separate from p10/08's `erasure_tombstone`. The column naming the node is `node_id`.
- **R38** reads "exactly one table" as exactly one data table, plus the allowed public sources
  (`record_tombstone`, `org_node_closure`, `analytics_schema_change`).
- **R22**: `kn migrate` logs `ANALYTICS_ROLE_UNSAFE` with the first problem and does not stop; core
  keeps declarations `blocked` while the check fails.
- **Quota**: `quota.analytics-schemas` (a count quota on the config type) replaces the spec's
  `analytics.max-schemas-per-tenant`.
- **Grants contract** lives at `openapi/core/analytics-grants.yaml` (the pattern of
  `platform-credentials.yaml`), not `openapi/admin/`.
- **Hash redaction (R10)**: HMAC-SHA-256 as `sha256(opad || sha256(ipad || value))` with the two padded
  key halves stored in `analytics_key`; no extension and no loop. The function is SECURITY DEFINER and
  only `kn_platform` (the views' owner) may execute it.

Superseded by the second session below. Remaining at the first session: the `analytics-schemas` validator and apply effect (parse with
`core_analytics::declaration`, plan with `core_analytics::plan`, apply with `DdlOp::Analytics` in
`TenantTx::ddl`, store the applied contract and change rows), delete guards (R29, R25),
lifecycle and `analytics.retire` (R30), the `analyticsExposable` collection attribute, the grants
route handler, the jobs (`analytics.index`, `.health`, `.tombstone.prune`), audit and change events
(R41), seeded pages (R43), the replica overlay and the `acceptance/analytics/` suite.

### Second session (2026-12-16): the apply, the guards, the grants route and the maintenance job

- **Hooks live in `core-analytics`** (`rules.rs`), not `core-metadata`: they need `core-query`'s filter
  grammar, which depends on `core-metadata`. `kn_core::wiring::bind` calls `rules::bind`.
- **Record filter (R3)** is an object of `field` to a scalar, a list, or `{op: value}`, parsed by
  `core_query::grammar::filters` and rendered by `core_query::sql::filter_text` (values inlined, a
  secret, encrypted or server-only field refused). An invalid filter is a `400 INVALID_QUERY` at
  `/views/<i>/filter`.
- **The hash key (R10)** is generated inside Postgres (`kn_analytics_ensure_key`, SECURITY DEFINER,
  run through `AnalyticsOp::EnsureKey` in the DDL session): the app role can write no key row, and a
  random key never leaves the database. Migration 0340 also fixed `kn_analytics_hash` (the parameter
  shadowed a column) and gave a tenant's transaction a read policy on `analytics_grant`.
- **System collections** (`org-nodes`, `org-node-types`, with `analyticsExposable: true`) live in
  `public`; `DataView.public` qualifies the table.
- **Automatic columns lead** (`id`, `updated_at`, `org_node_id`), then the declared ones, so a
  column added to a declaration is appended and R28's by-position diff stays additive.
- **A column added** is accepted within a version and written to `_schema_changes`; **a removal,
  retype, looser redaction, filter change or classification change** is
  `409 ANALYTICS_BREAKING_CHANGE` with `meta.changes [{kind, view, column}]`.
- **Lifecycle (R30)**: a new declaration is `active` (a platform actor may seed another status);
  `active -> deprecated` needs `sunsetAt` at least `analytics.deprecation.min-days` ahead; a retire
  before `sunsetAt` is `409 ANALYTICS_SUNSET_NOT_REACHED`; a retired declaration is immutable. Deleting
  an `active` or `deprecated` declaration is `409 ANALYTICS_SCHEMA_KEPT` (new code): retire it. A
  retired, blocked or unapplied one may be deleted. The maintenance job retires at the sunset.
- **R29**: a delete or deactivate or retype of a field a published column names, and a delete of its
  collection, is `409 IN_USE` (`meta.dependants {type: analytics-schemas, key: name:version, path}`).
  R25: a node an `analytics_grant` names cannot be deleted (`IN_USE`, dependants `analytics-grants`).
  Neither is yet a graph G2 edge; the guards read `analytics_schema` directly.
- **Audit category** is `config` (the event category set is closed; `analytics` is not in it), tenant
  scope for the schema events, platform scope for the grant events. `analytics.replica-lag` is an
  audited platform event (no unaudited platform event type exists).
  `analytics-schema.changed` is audited; it is not yet a flow trigger.
- **Grants route**: the row is committed first and the privileges rendered after, deleting the row if
  that fails; a delete revokes first and deletes the row after, so no privilege outlives its record.
  The tenant is always managed: `UNMANAGED` (an external-database tenant) waits for spec p8/01.
- **Apply while `analytics.enabled` is false** stores the declaration with `status: blocked` and
  renders nothing; it is re-applied by saving it again (the health job will do it, not built).
- **Remaining**: R42's writer-holds-read check on a `pii` field; the cursor-index job (R20: the apply
  records `applying` and the rows that need it, the job does not exist yet, so a table over
  `analytics.index.sync-rows` stays `applying`); the health job (replica lag from
  `KN_ANALYTICS_REPLICA_URL`, freshness, drift gauges, re-apply of `blocked`); the catalog self-check
  job (R38 runs in `kn-db` and `check_catalog`, not as a job); the reconcile re-creation of a missing
  view (R36); the config plan DDL lines; `analytics-schema.changed` as a flow trigger; the seeded
  pages (R43), the kn-observability dashboard row (R37); the `acceptance/analytics/` suite and the
  replica overlay; tombstone prune is not dry-run-until-armed (it prunes at the retention).

### Third session (2026-12-16): the jobs, the reconcile, R42 and the seeded pages

- **Jobs**: `core.analytics.index` (every 5 minutes), `core.analytics.health` (every minute, gated by
  `analytics.health.interval-seconds`) and `core.analytics.maintain` (now takes `armed`, default
  false; unarmed it only counts `matchedTombstones` and returns `dryRun: true`). Seeded in
  `job-types.json` and `scheduled-jobs.json`.
- **Index job (R20)**: `Db::build_analytics_cursor_index` takes a detached pooled connection, `SET ROLE
  kn_platform`, drops an invalid leftover index and runs `CREATE INDEX CONCURRENTLY`; the declaration
  is then applied again and returns to `active` or `deprecated`. The apply defers an index only when the
  table is over `analytics.index.sync-rows` and the index is not yet valid.
- **Health job**: per tenant it detects drift (`MISSING_VIEW`, `DEFINITION_CHANGED`, `ORPHAN_OBJECT`),
  repairs the first two when `analytics.drift.auto-repair` is on, stores `drift` and `lastChangeAt`
  (new DATETIME attribute of `analytics-schemas`, migration 0340 edited in place: nothing is in
  production), and publishes aggregated gauges without a tenant, view or column label (R37). Replica
  lag is read from `KN_ANALYTICS_REPLICA_URL` (optional, a secret; a malformed value refuses startup,
  its text never in the error) with a 5 s timeout; `analytics.replica-lag` is audited once per
  transition over `analytics.replica.max-lag-seconds`.
- **Catalog self-check (R38)**: `kn_db::analytics::platform_catalog_check` over the expected set (this
  tenant's schemas plus other tenants' main schemas); a problem naming this tenant's schema revokes the
  grants and sets `blocked` (`ANALYTICS_CATALOG_UNSAFE`, audited); a blocked declaration whose schemas
  are clean is re-applied.
- **Deviation (reconcile R36)**: the migrate step has no tenant settings, so `core_analytics::reconcile`
  re-creates a missing view with conservative switches (pii and sensitive off); a declaration that no
  longer plans keeps its drift for the health job, which runs with real settings. The test lives in
  `kn_core::records_it::analytics`, not `core_storage::reconcile::tests`.
- **Deviation (R33)**: drift kinds are not R33 notice kinds, so drift does not emit
  `analytics-schema.changed`; it sets `drift` and the gauge. `analytics-schema.changed` is now
  `triggerable` with `readPermission: VIEW_ANALYTICS`.
- **R42**: a user writer of a declaration must be able to read each `pii` or `sensitive` column that is
  not redacted to null: `columnNotReadable` at `views` (`meta.column`) when the field is `HIDDEN` for
  the writer's profile or the collection is unreadable.
- **Audit**: the target type enum gained `analytics-schema`, `analytics-grant` and `analytics`; ten
  analytics event records that the package lacked were added to `event-types.json` (a package test had
  failed on them).
- **Config plan**: `analytics_lines` renders `AnalyticsCreateSchema`, `AnalyticsCreateView`,
  `AnalyticsCreateCursorIndex` and `AnalyticsDropSchema` lines.
- **Seeded pages (R43)**: views `core.analytics`, `core.analytics.new`, `core.analytics.edit` and
  routes `/analytics`, `/analytics/new`, `/analytics/:id` (setup category `dataModel`) on the generic
  record list and config editor. The Columns and Schema changes tabs use the generic record list
  with read-only, tenant-scoped collections. The seeded platform grants route uses a dedicated
  setup block for the session-only platform API, which has its own authorization and pagination.
- **kn-observability row (R37)**: deferred. Its dashboards are tenant-scoped; these gauges are
  platform-wide with no tenant label, so they do not fit a tenant view. Decide with Craig whether a
  platform-level page is wanted.
- **Test names**: the DB tests live in `kn_core::records_it::analytics` (not `analytics_it`):
  `large_table_index_is_built_by_the_job_and_declaration_is_applying`,
  `health_publishes_lag_freshness_and_drift`, `catalog_self_check_fails_on_a_planted_cross_tenant_view`,
  `apply_names_only_its_tenant`, `maintain_dry_runs_the_prune_until_armed`.
- **Remaining**: `external_tenant_records_unmanaged_grants`, an R42 DB test, a
  flow-trigger run test, a replica-lag test against a real streaming replica, the
  `acceptance/analytics/` suite with the replica overlay and the dashboard row. The
  `acceptance/api` afterEach now deprecates a declaration it cannot delete, but quota
  `quota.analytics-schemas` (10) still counts deprecated ones until retired.



### Follow-up after #1101

The opt-in `compose/overlays/analytics-replica.yaml` provisions a real PostgreSQL 15 standby
from a fresh primary using streaming replication. The health job connects with a dedicated
read-only monitor role. `acceptance/automation/tests/analytics-replica.spec.ts` pauses replay,
observes a platform lag event with the configured threshold, resumes replay and proves catch-up. `analytics-events.spec.ts` creates an active event-triggered flow,
adds a published column and verifies the exact value-free notice reaches a completed run (R33).


### Extraction and grants follow-up in #1106

`acceptance/automation/tests/analytics-extract.spec.ts` provisions a restricted database login,
creates the declaration and grant through the public API, then extracts create, update and
hard-delete tombstones from the physical standby. It checks metadata, denied base-table
access, denied writes and role elevation, and privilege revocation after grant deletion.
The R31 field-write effect re-renders affected declarations within the classification write;
the live test checks the blocked column and replica output. A node-scoped login sees its subtree and has no access to the tenant-wide schema. An R42 authorization test checks
that a writer with `MANAGE_ANALYTICS` and a hidden PII field cannot publish it. A null-redacted
column remains permissible. Retire before sunset is refused. An expired declaration drops
its view schema on the standby.

The external-database placement and automatic UNMANAGED grant creation depend on p8/01's external
data plane, which is still a reviewed spec. The R39 fixture seeds the unmanaged state and verifies
that updates, expiry and deletion leave even a same-name local database role untouched.

The platform-wide analytics health dashboard (R37) is a kn-observability page gated by the platform
MANAGE_TENANTS grant. A fixed aggregate query returns only the thirteen named metrics, without tenant
labels. Missing samples are null. The live API test is analytics-dashboard.spec.ts and the seeded
page is tested in acceptance/ui/tests/admin/analytics-schemas.spec.ts.
