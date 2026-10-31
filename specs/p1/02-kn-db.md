# P1.02 — `kn-db`: `TenantTx`/`PlatformTx`, fail-closed platform role, per-tx `statement_timeout`, explicit tenant predicate, baseline schema copied from the reference, migrate job

> **Status:** ⚪ Draft
> **Repos:** kn-sdk-rust, kn-core · **Extractor session:** subagent of the "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. `MIG/` stands
for `kelta-worker/src/main/resources/db/migration/`. Paths that start with `homelab-argo/` are
deployment manifests in the `homelab-argo` repo (read on 2026-10-31; cited by path only). Spike a
is `kn-dev/spikes/a-tenant-tx/` (its `RESULT.md` and its `kn-db` crate are the starting code).

## 1. Scope

Inventory rows: `core.storage.rls`, `core.storage.migrate-job`.

This slice makes every database access in kn-core go through a typed transaction, and gives
kn-core its schema. It delivers:

- **`kn-db`** (kn-sdk-rust), grown from spike a's crate: `Db`, `TenantId`, `TenantScope`,
  `TenantTx`, `PlatformTx`, the `TenantConn` executor (Q7), the tenant predicate helpers, the
  transaction timeouts, and `kn_db::migrate` (the sqlx migrator wrapper).
- **kn-core migrations** `0001`–`0003`: the reference schema for the kn-core-owned tables, the
  fail-closed RLS policies and grants, and the platform seed rows.
- **`kn-core migrate`**: the one-shot schema writer slice 01 stubbed, with an explicit list of
  post-migrate steps that later slices extend.
- **The `serve` schema check**: a slice 01 startup task that keeps the process not ready until
  the schema is at least at the binary's head.
- **Provisioning scripts** for the two database roles: a compose init script (kn-dev) and the
  CNPG managed-role shape (documented for homelab-argo `kelta-next/`).

Gate suites moved: none directly. Every Phase 1 suite runs on this storage layer, and the
`platform/` tenant-isolation drafts in `acceptance-drafts/p1-02/` pass on the new stack.

Out of scope, owned elsewhere: the dynamic collection query engine (`core-query`, slice 08; it
must use this slice's predicate helpers); collection DDL and per-tenant schema creation
(slice 07); seeding system-collection metadata (slice 03 adds that migrate step); module tables
(each module repo); the HTTP-level isolation cases (slices 08 and 10, see §6).

### Terms

| Term | Meaning |
|---|---|
| tenant table | A table with a `tenant_id` column. |
| child table | A table with no `tenant_id` that belongs to a tenant through a parent (an `ON DELETE CASCADE` foreign key, or the V202 list). |
| shared system rows | Rows every tenant may read and none may write: `collection` rows with `system_collection = true`, their `field` rows, and `email_template` rows with `tenant_id = 'system'` (kn-notify). |
| binding | The transaction-local value of `app.current_tenant_id`. |
| app role | The login role every kn service connects as. Shape is fixed (C16); its name is whatever `DATABASE_URL` names. |
| platform role | `kn_platform`: NOLOGIN, BYPASSRLS, owner of every kn table. |
| pinned role | A login role listed in `tenant_db_role`; RLS scopes it to one tenant whatever its binding says. |
| system tenant | `00000000-0000-0000-0000-000000000001` (slug `default`). |

### `kn-db` API contract

Starting point: spike a's `crates/kn-db` (`src/tx.rs`, `src/tenant.rs`) and its 10 trybuild
compile-fail fixtures. The shape below is binding; names may change in review.

- `TenantId`: a `Uuid` newtype. `TenantId::parse(&str)` accepts only the canonical 36-character
  hyphenated form (either case) and refuses empty, nil and anything else. `Display` is lower
  case. No `Default`, no `From<Uuid>`, no `From<&str>`.
- `TenantScope { id: TenantId, data_schema: SchemaName }`. `SchemaName` is a validated Postgres
  identifier (≤ 63 bytes, the identifier rules of spike a). The tenant registry (slice 06) is
  the only producer.
- `Db`: hides the pool. `Db::connect(&Bootstrap, DbOptions)`. No `pool()`, no `raw_pool()`.
- `db.begin_tenant(&TenantScope) -> Result<TenantTx<'_>>` and
  `db.begin_platform(label: &'static str) -> Result<PlatformTx<'_>>`. The label is recorded on
  the transaction's span, so every platform path is visible in traces.
- `TenantTx` and `PlatformTx`: `commit()`, `rollback()`; drop rolls back. No `Default`,
  `Clone`, `Deref`, `From`, public constructor, or `sqlx::Executor` impl. The connection is
  `pub(crate)`.
- `TenantTx::conn() -> TenantConn<'_>` and `PlatformTx::conn() -> PlatformConn<'_>` (Q7): the
  only `Executor`s outside `kn-db`. They forward statements to the connection and nothing else.
- `TenantTx::tenant_predicate(TableTenancy) -> Predicate` builds the explicit predicate (R12)
  for sea-query and for static SQL. `TableTenancy` is `Tenant`, `TenantWithSharedSystemRows`,
  `SelfScoped` (the `tenant` table) or `Child`.
- `kn_db::migrate::run(&Bootstrap, &Migrator, steps)`: see the migrate contract below.

Message sent by `begin_tenant` (one simple-query message, so one round trip; the UUID and
numbers are validated, so nothing is escaped):

```sql
BEGIN;
SELECT set_config('app.current_tenant_id', '<tenant uuid>', true),
       set_config('statement_timeout', '<ms>', true),
       set_config('idle_in_transaction_session_timeout', '<ms>', true);
```

Message sent by `begin_platform`:

```sql
BEGIN;
SET LOCAL ROLE kn_platform;
SELECT set_config('statement_timeout', '<ms>', true),
       set_config('idle_in_transaction_session_timeout', '<ms>', true);
```

### Database role contract

Provisioned outside migrations (C16), by the compose init script or CNPG managed roles:

```sql
CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS NOCREATEROLE NOCREATEDB;
CREATE ROLE <app role> LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB
       PASSWORD '<secret>';
GRANT kn_platform TO <app role>;          -- lets the app role SET ROLE; NOINHERIT keeps the
                                          -- platform role's ownership rights out of reach
CREATE DATABASE <db> OWNER kn_platform;   -- public schema then belongs to kn_platform
                                          -- (pg_database_owner, PostgreSQL 15+)
-- pg_trgm and vector: available in the image; pg_trgm is created by 0001 (R26)
```

Supported servers: PostgreSQL 15 and later (the reference compose runs 15; the homelab CNPG
cluster runs 18; spike a ran 15.19). `NOINHERIT` behaves the same on both.

### Policy contract (migration `0002`)

Every tenant table:

```sql
ALTER TABLE <t> ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY <t> FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON <t> FOR ALL
  USING      ((tenant_id)::text = COALESCE((SELECT kelta_pinned_tenant()),
                                           current_setting('app.current_tenant_id', true)))
  WITH CHECK ((tenant_id)::text = COALESCE((SELECT kelta_pinned_tenant()),
                                           current_setting('app.current_tenant_id', true)));
```

Every child table: the V202 parent-`EXISTS` form (`MIG/V202__rls_tenant_less_child_tables.sql:38-98`)
with the same `USING` and `WITH CHECK`. Shared system rows keep their `FOR SELECT` policy
`system_rows_read` (`MIG/V200__rls_system_rows_readable.sql:24-36`). No table has an
`admin_bypass` policy. The platform role bypasses RLS because it is BYPASSRLS, not because of a
policy. An empty or unset binding therefore matches no row (`tenant_id = ''` and
`tenant_id = NULL` are never true).

`0002` also: creates `tenant_db_role` and `kelta_pinned_tenant()` exactly as
`MIG/V201__rls_pin_db_roles.sql:12-29`; grants the app role `SELECT, INSERT, UPDATE, DELETE` on
every table and `USAGE, SELECT, UPDATE` on every sequence, then revokes everything on
`tenant_db_role`; and runs
`ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO <app role>`
(and the sequence equivalent), so tables created later (collection DDL in slice 07, later
migrations) are usable without a per-table grant. The app role's name reaches the migration
through the migrate connection's `session_user`, never through a template (R23).

### Migrate contract (`kn-core migrate`)

1. Read the bootstrap config. Only the `DATABASE_*` values are required (C13).
2. Open one dedicated connection as the app role. Check the role shape: not superuser, not
   BYPASSRLS, member of `kn_platform`, and `kn_platform` is BYPASSRLS. Any mismatch → exit `1`
   with one line per problem.
3. `SET ROLE kn_platform; SET statement_timeout = 0; SET lock_timeout = '<ms>'` (Q5).
4. Run the sqlx migrator (`sqlx::migrate!("./migrations")`) with history table
   `_kn_migrations_core` (Q6), `locking: true`, `ignore_missing: true`. It takes a Postgres
   advisory lock, refuses a dirty or checksum-mismatched history, and applies each pending
   migration in its own transaction.
5. Run the post-migrate steps in the order `main()` lists them, each in its own `PlatformTx`.
   Slice 02 lists none. Later slices append: load the core metadata package (slice 03), apply
   DDL for every active collection (slice 07), identity bootstrap (slice 09a). A step that
   checks many items collects every failure, then fails.
6. Exit `0` if everything succeeded, `1` otherwise. No HTTP listener is ever bound.

`serve` adds one slice 01 startup task: read `_kn_migrations_core`. Every embedded version must
be applied with a matching checksum. Versions the binary does not know are allowed. Otherwise
the task fails (and is retried) with the log line "schema behind: run `kn-core migrate`".

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Every table that holds tenant data has RLS enabled and forced and a `tenant_isolation` policy. "Holds tenant data" means a `tenant_id` column, or reachable from such a table through `ON DELETE CASCADE` foreign keys, plus the named tables the catalog cannot derive (`job_execution_log`, `kelta_migrations`, `password_history`, and in modules `livekit_webhook_event`, `user_recovery_code`, `user_totp_secret`). The one exception is `tenant_db_role`. | `kelta-worker/src/test/java/io/kelta/worker/config/RowLevelSecurityIntegrationTest.java:224-295`; `MIG/V200__rls_system_rows_readable.sql:38-69`; `MIG/V202__rls_tenant_less_child_tables.sql:38-98` |
| R2 | Bound to tenant A, a read returns only A's rows, even when the SQL has no `tenant_id` filter. | `RowLevelSecurityIntegrationTest.java:299-312`; `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/TenantIsolationScenarioTest.java:205-215` |
| R3 | Writes cannot cross tenants. Bound to A, an `UPDATE` or `DELETE` of B's row affects 0 rows; an `INSERT` of a row with B's `tenant_id` fails with SQLSTATE `42501` ("new row violates row-level security policy"). A's own rows stay writable. | `RowLevelSecurityIntegrationTest.java:424-449`; `MIG/V200__rls_system_rows_readable.sql:19-36` |
| R4 | A child table follows its parent's tenant for reads and writes: bound to A, B's child rows are invisible, and a child row cannot be attached to B's parent (`42501`). | `MIG/V202__rls_tenant_less_child_tables.sql:38-98`; `RowLevelSecurityIntegrationTest.java:316-349` |
| R5 | `kelta_migrations` (the collection DDL log) carries a denormalised `tenant_id` whose default is the binding (`NULLIF(current_setting('app.current_tenant_id', true), '')`), so platform-written rows hold `NULL` and are visible to the platform only. | `MIG/V202__rls_tenant_less_child_tables.sql:104-148` |
| R6 | Shared system rows are readable by every tenant and writable by none: bound to A, an `UPDATE` of a system `collection` row affects 0 rows. Another tenant's non-system rows stay invisible. | `MIG/V200__rls_system_rows_readable.sql:19-36`; `MIG/V205__email_template_system_rows_readable.sql:12-14`; `RowLevelSecurityIntegrationTest.java:361-422` |
| R7 | The binding is transaction-scoped. After commit, rollback, a dropped transaction or a cancelled query, the next transaction on the same pooled connection carries no tenant. It works through PgBouncer in transaction mode. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/context/TenantAwareDataSource.java:29-48`; `.claude/docs/concerns.md:1205-1210`; spike a `RESULT.md` §5.5 |
| R8 | A request-path statement never runs unscoped. Today a request that names a tenant but has none bound throws instead of running as the platform. | `TenantAwareDataSource.java:55-62`, `:146-166` |
| R9 | A pinned role sees only its tenant whatever it sets the binding to (`''`, another tenant's id, or nothing). It can still read shared system rows. It cannot read `tenant_db_role` (permission denied). `kelta_pinned_tenant()` is `SECURITY DEFINER`, `STABLE`, keys on `session_user`, and fixes `search_path = pg_catalog, public`. An unpinned role follows its binding. | `MIG/V201__rls_pin_db_roles.sql:12-59`; `RowLevelSecurityIntegrationTest.java:452-496` |
| R10 | There is no sentinel tenant and no "run as platform" helper. A binding that is not a tenant id matches no row. Cross-tenant work loops tenants, one transaction each. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/context/TenantContext.java:16-35`; `CLAUDE.md:69-80` |
| R11 | Platform paths (migrations, bootstrap, cross-tenant jobs) see every tenant's rows. | `TenantIsolationScenarioTest.java:211-214`; `RowLevelSecurityIntegrationTest.java:345-358` |
| R12 | Tenant statements carry an explicit tenant predicate as well as RLS, built centrally from the bound tenant: reads `tenant_id = $t`, or `tenant_id IN ($t, '<system tenant>')` on tables with shared system rows; writes `tenant_id = $t`; the `tenant` table `id = $t`; child tables go through their parent's id. By-id reads, updates and deletes therefore stay inside the tenant even when RLS would let a row through. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/storage/TenantScopePolicy.java:105-146`; `RowLevelSecurityIntegrationTest.java:642-673`; `.claude/docs/concerns.md:69-92`; spike a `RESULT.md` §5.1 |
| R13 | The system tenant id is `00000000-0000-0000-0000-000000000001`. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/model/system/SystemCollectionDefinitions.java:42` |
| R14 | User-collection data lives in a per-tenant schema named after the tenant slug, with no `tenant_id` column and no RLS. System collections live in `public`. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/storage/PhysicalTableStorageAdapter.java:674-678`, `:715-720`, `:750-766` |
| R15 | The app role is neither superuser nor BYPASSRLS, and every database session a service holds is that role. | `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/ServiceDatabaseRoleScenarioTest.java:35-110`; `TenantIsolationScenarioTest.java:184-197`; `.claude/docs/playbooks.md:458-500` |
| R16 | Pool defaults: at most 10 connections, 20 s to acquire one, idle connections closed after 5 min, connections recycled after 20 min, 5 kept idle. | `kelta-worker/src/main/resources/application.yml:19-24` |
| R17 | Schema changes run once per deploy, in a one-shot job that runs before any serving pod of the new version starts, and never in serving pods. | `homelab-argo/emf/worker-migrate-job.yaml:6-10`; `kelta-worker/src/main/resources/application.yml:26-27`; `CLAUDE.md:311-325` |
| R18 | The migrate job binds no HTTP listener and exits `0` when every step succeeded. | `kelta-worker/src/main/resources/application-migrate.yml:10-11`; `kelta-worker/src/main/java/io/kelta/worker/runner/MigrateShutdownRunner.java:9-23` |
| R19 | Any failure exits non-zero, which fails the deploy hook (`backoffLimit: 0`) so the rollout never starts against a half-applied schema. A step that checks many items reports every failure, then fails. | `kelta-worker/src/main/java/io/kelta/worker/runner/SchemaBootstrapRunner.java:17-96`; `homelab-argo/emf/worker-migrate-job.yaml:10` |
| R20 | Running the migrate job on an up-to-date database changes nothing and exits `0`. | `homelab-argo/emf/worker-migrate-job.yaml:6-8` (runs on every sync); `kelta-worker/src/main/resources/application-migrate.yml:5-8` |
| R21 | Every applied migration is recorded with its version and checksum. A migration file that changed after it was applied makes the job fail. | `kelta-worker/src/main/java/io/kelta/worker/runner/BaselineIdentityProviderReconciler.java:24-80` (exists because editing V1 changes its checksum) |
| R22 | An older release's migrate job against a schema a newer release already migrated exits `0` and changes nothing, so a rollback can sync. | `kelta-worker/src/main/resources/application.yml:34-40` (`ignore-migration-patterns: "*:missing"`) |
| R23 | Migration SQL is not templated: `${…}` in a migration is stored literally (email templates keep `${variable}` as data). | `kelta-worker/src/main/resources/application.yml:30-33`; `kelta-worker/src/main/resources/application-migrate.yml:9` |
| R24 | Post-migrate steps run in a fixed order after the schema: seed system-collection metadata, then apply DDL for every active collection, then reconcile baseline identity data. | `kelta-worker/src/main/java/io/kelta/worker/config/SystemCollectionSeederConfig.java:24-42` (order 5); `SchemaBootstrapRunner.java:17-96` (order 10); `BaselineIdentityProviderReconciler.java:24-80` (order 20) |
| R25 | Data written before an upgrade is readable after it: seed on release N, upgrade the same volume to N+1, re-read every seeded resource. | `ci/upgrade-seed.sh:1-80`; `ci/upgrade-verify.sh:1-30`; `.claude/docs/ci-cd.md:347-380` |
| R26 | The baseline creates `pg_trgm` if it is absent. | `MIG/V1__baseline.sql:28` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Typed transactions. No statement can run outside a `TenantTx` or `PlatformTx`: the pool is hidden, the transactions have no `Executor`, and `TenantTx` cannot be built from a raw connection. Today the guard for R8 is a run-time check in a `DataSource` proxy. | no | ROADMAP rule 5; kn-dev CLAUDE.md rule 4; spike a (10 compile-fail fixtures) |
| C2 | Fail-closed platform access by role split. `admin_bypass` is dropped; `PlatformTx` runs `SET LOCAL ROLE kn_platform`; an empty or unset binding reads 0 rows and cannot write. Today `admin_bypass` admits every row when the binding is `''`, and Postgres resets a used setting to `''`, so any unbound statement on a recycled connection reads every tenant (spike a `RESULT.md` §5.2). | Only to SQL probes: the reference assertions "`''` sees both tenants" (`TenantIsolationScenarioTest.java:211-214`) and `RowLevelSecurityIntegrationTest.java:352-358` invert | Reference bug class; spike a recommendation |
| C3 | The platform path is transaction-scoped too. Today it is a session-level `SET app.current_tenant_id = ''` that outlives the transaction (`TenantAwareDataSource.java:50-53`, `:113-118`). | no | A session `SET` survives on the backend and, under PgBouncer, reaches other clients |
| C4 | The binding and timeouts go in the same simple-query message as `BEGIN`, via `set_config` on a validated UUID. Today: a separate `SET LOCAL` with quote doubling (`TenantAwareDataSource.java:169-185`). | no (cost +38 µs p50 direct, +51 µs via PgBouncer) | One round trip, no escaping; spike a `RESULT.md` §3–4 |
| C5 | Every transaction sets `statement_timeout` and `idle_in_transaction_session_timeout` locally (defaults in Q5). A statement that hits the limit fails with SQLSTATE `57014`; `kn-db` returns `DbError::StatementTimeout`, which slice 08 maps to the error envelope. Today no timeout is set anywhere. | yes: a request whose query runs past the limit now fails instead of hanging | Rule 8; sqlx sends no cancel when a future is dropped (`pg_sleep(2)` held the connection 2.0 s under a 100 ms client timeout, spike a §5.4) |
| C6 | The explicit predicate is mandatory and central (R12): sea-query builders get it from `TenantTx::tenant_predicate`, static SQL through `TenantConn` must include it, and a test double runs repository tests with RLS bypassed so only the predicate isolates (§6). A CI rule fails the build when `AssertSqlSafe`, `set_config`, `app.current_tenant_id` or `SET ROLE` appear outside `kn-db`. | no (performance: an index condition instead of a scan over every tenant, 1.4 ms vs 6.6 ms at 10k rows) | Spike a §5.1, §5.3 |
| C7 | `TenantTx` carries the tenant's data schema. Resolving a user-collection table never falls back to `public`. Today it does when no slug is bound (`PhysicalTableStorageAdapter.java:764-765`). | no | Another unbound path, closed by type |
| C8 | sqlx migrations per repo, with their own history table (`_kn_migrations_core`, Q6). `flyway_schema_history` is never read or written by `kn-core migrate`; kn numbering starts at `0001`. | no (operators see a new history table) | ROADMAP library picks; the Phase 7 migrator reads Flyway history on its own |
| C9 | Baseline `0001` is the reference schema at the SHA for the 80 kn-core-owned tables (Appendix A): the same names, types, defaults, constraints and indexes. Left out: the 64 module-owned tables (their repos create them), the 6 `ai_*` tables (kelta-ai's own history), and the one core-to-module foreign key, `metadata_snapshot → environment` (kn-environments adds it). Policies are not in `0001`; `0002` creates them. | no | Core owns core; modules adopt their tables (ROADMAP Phase 7) |
| C10 | `0002` writes every policy in the pinned form (policy contract above). Today two tables created after V201 got policies without the pin, `notification` (`MIG/V214__notification.sql:30-42`) and `module_event_dead_letter` (`MIG/V222__module_event_dead_letter.sql:40-52`), so a pinned role granted SELECT on them can set the binding to `''` and read every tenant. A catalog test now fails on any policy that reads the binding without the pin. | no | Reference bug; fix upstream too (Q15) |
| C11 | Seeds move to `0003` and drop environment-specific rows: the seeded admin user (`MIG/V1__baseline.sql:3306`; slice 09a creates the bootstrap admin) and the admin's fixed ids. Module-table seeds (OIDC providers, the admin credential, email templates, observability settings) go to their module repos; OIDC provider rows also carry environment hostnames (`MIG/V1__baseline.sql:3242-3244`) and are never copied. | yes: a fresh install has no seeded admin until slice 09a's bootstrap runs | No environment data in a public repo (rule 0) |
| C12 | `platform_instance` gets a new id per install (`gen_random_uuid()` at migrate time). The flatten froze one generated value into the baseline (`MIG/V1__baseline.sql:3299`; the original `kelta-worker/src/main/resources/db/migration-archive/V158__sandbox_tenants_and_promotion_hardening.sql:64` generated it). | no (the id is per-installation identity) | Reference bug: every fresh install shares one "unique" id |
| C13 | `kn-core migrate` is a subcommand that needs only the `DATABASE_*` bootstrap values. Compose runs it as a one-shot service that `serve` depends on with `condition: service_completed_successfully`; Kubernetes runs it as the PreSync Job. Today it is a Spring profile that also needs every worker secret (`homelab-argo/emf/worker-migrate-job.yaml:29-31`, comment at `:72-82`), and compose has the worker migrate on boot (`docker-compose.yml:178-183`). | Operators: yes | One schema writer; least secrets |
| C14 | `serve` checks the schema at startup and stays not ready while any embedded migration is missing; it never migrates. A newer schema is accepted (R22). | Operators: yes (a pod started before its migration waits instead of failing requests) | Slice 01 readiness model |
| C15 | Ownership. `kn_platform` owns the database, the `public` schema and every kn table; the app role is `NOINHERIT` and gets DML by grant, so outside a `PlatformTx` it cannot alter a table, drop a policy or disable RLS. `migrate` runs DDL after `SET ROLE kn_platform`. The app role has no privilege on `tenant_db_role`. Today one role owns everything (`kelta-test-harness/src/test/java/io/kelta/testharness/KeltaStack.java:100-117`). | Only to SQL probes: the harness check "the app role owns the database" (`ServiceDatabaseRoleScenarioTest.java:35-60`) inverts | Defence in depth; spike a §5.2 cost list |
| C16 | Roles are provisioned outside migrations (CNPG managed roles in Kubernetes, an init script in compose), never by a migration. `migrate` verifies the role shape first and refuses a superuser or BYPASSRLS app role. Today the shape is enforced only by tests. | Operators: yes (a stack that connects as `postgres` now refuses to migrate) | Creating roles needs a superuser; a superuser app role silently voids RLS |
| C17 | Concurrent `migrate` runs serialize on a Postgres advisory lock (sqlx `locking: true`, `sqlx-postgres-0.9.0/src/migrate.rs:186-213`); the second run waits, then finds nothing to do. | no | Two syncs or a manual run must not race |
| C18 | Each migration runs in its own transaction. A migration that cannot (`CREATE INDEX CONCURRENTLY`) carries sqlx's `-- no-transaction` marker and must be idempotent. A partially applied migration leaves the history dirty, and every later run refuses until an operator fixes it. | Operators: yes | sqlx semantics, stated so nobody relies on Flyway habits |
| C19 | Non-UUID ids stay as data: the `'system'` tenant row, the `'system'` user, and `email_template` rows with `tenant_id = 'system'`. `TenantId::parse` refuses them, so no `TenantTx` can be opened for `'system'`. | no | Typed ids; compatible data |
| C20 | A transaction open longer than 30 s logs a warning with the code location that began it. Replaces Hikari leak detection (`kelta-worker/src/main/resources/application.yml:24`). | no | Same signal, transaction-shaped |
| C21 | Platform seed rows and system-collection metadata are written only by `migrate`, never on `serve` start. Today `SystemCollectionSeeder` also runs on every worker start (`SystemCollectionSeederConfig.java:24-42`). | no | N replicas writing seeds at boot race each other; one writer |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `runAsPlatform` / `callAsPlatform` | Already removed upstream: they bound `"__platform__"`, matched no policy, and returned zero rows | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/context/TenantContext.java:16-35` |
| `TenantAwareDataSource` and its commit-on-close connection proxy | `TenantTx` / `PlatformTx` replace it (C1, C3) | `TenantAwareDataSource.java:29-230` |
| `TenantAwareDataSourcePostProcessor` | No bean post-processing | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/context/TenantAwareDataSourcePostProcessor.java:23-46` |
| `connection-init-sql: SET app.current_tenant_id = ''` and the role default `ALTER ROLE … SET app.current_tenant_id = ''` | The empty binding is the fail-open value (C2) | `kelta-auth/src/main/resources/application.yml:28`; `kelta-ai/src/main/resources/application.yml:17`; `.claude/docs/playbooks.md:458-500` |
| `admin_bypass` policies | Replaced by the platform role (C2) | `MIG/V1__baseline.sql:8169` (one of 66); `MIG/V201__rls_pin_db_roles.sql:36-59` |
| The `RequestAuthentication.PLATFORM_SCOPED` exception to the fail-closed guard | The type decides; a platform-scoped request opens a `PlatformTx` | `TenantAwareDataSource.java:146-166` |
| The `app.platform_scope` marker policy | Spike a's second option; role split chosen (Q1) | spike a `RESULT.md` §5.2 |
| Flyway: `baseline-on-migrate`, `baseline-version 0`, the `*:missing` flatten reconciliation, `flyway repair` | sqlx history from `0001` (C8); R22 kept with `ignore_missing` | `kelta-worker/src/main/resources/application-migrate.yml:5-8`; `MIG/README.md` |
| `MigrateShutdownRunner` (`System.exit(0)`) | `migrate` returns from `main` | `MigrateShutdownRunner.java:9-23` |
| Schema-relative baseline for `ci_<tag>` schemas, and the harness's `COMMENT ON SCHEMA public` ownership need | Tests use a fresh database each (`sqlx::test`) | `MIG/V1__baseline.sql:6-9`; `RowLevelSecurityIntegrationTest.java:89-180` |
| `emf_migrations` legacy table | "No code in this repo writes it" | `MIG/V202__rls_tenant_less_child_tables.sql:27-29` |
| `BaselineIdentityProviderReconciler` as a core step | It repairs an environment-specific issuer in a module table; kn-identity owns identity seeding (slice 09a) | `BaselineIdentityProviderReconciler.java:24-80` |
| Environment seed rows: OIDC providers, the admin user and its bcrypt credential | Environment data (C11) | `MIG/V1__baseline.sql:3242-3244`, `:3306`, `:3704` |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Role split or marker policy?** Both passed spike a. *Recommendation:* role split (C2):
  one policy per table so even an RLS-only read uses the index, and the empty binding reads
  nothing. Cost: a superuser provisioning step (C16) and grants (C15).
- **Q2. How does the app role reach the platform role?** *Recommendation:* the `NOINHERIT` role
  attribute plus `GRANT kn_platform TO <app role>`. It works on PostgreSQL 15 (compose) and 18
  (homelab CNPG). On 16+ `GRANT … WITH INHERIT FALSE` is equivalent but does not exist on 15.
- **Q3. In-place cutover ownership (Phase 7).** Today's tables belong to the reference app role.
  `0002` assumes `kn_platform` owns them. *Recommendation:* `kn-migrate-from-kelta` runs a
  superuser pre-step `REASSIGN OWNED BY <reference role> TO kn_platform`, then records `0001`
  and `0003` as applied after a catalog diff, then runs `0002` for real. No migration needs
  superuser.
- **Q4. Pinned roles in core.** `tenant_db_role` and `kelta_pinned_tenant()` are owned by
  `core.storage.rls`, but only the reporting integration creates pinned roles, and the app role
  is `NOCREATEROLE`. *Recommendation:* keep the table, function and pinned policy form in core
  now. The module that needs per-tenant logins (Phase 6) gets a narrow, platform-privileged
  provisioning path, designed in its own spec.
- **Q5. Timeout defaults.** *Recommendation:* tenant transactions `statement_timeout` 30 s,
  platform 120 s, both `idle_in_transaction_session_timeout` 60 s; `migrate` no statement
  timeout and `lock_timeout` 10 s, so a migration never queues behind live traffic for long.
  All become settings in slice 04 (scope platform → tier → tenant for the tenant value).
- **Q6. History table name.** sqlx defaults to `_sqlx_migrations`; core and every module repo
  need their own. *Recommendation:* `_kn_migrations_<repo>` (`_kn_migrations_core` here), set
  with `Migrator::dangerous_set_table_name` (`sqlx-core-0.9.0/src/migrate/migrator.rs:99-112`).
- **Q7. Static SQL across crates.** *Recommendation:* spike a's `TenantConn<'_>` option:
  `TenantTx::conn()` returns an `Executor` newtype that forwards statements only, plus the CI
  grep rule (C6) and the RLS-off test double (§6). Repositories may live in any kn-core crate.
- **Q8. Whole reference schema or core tables only in `0001`?** *Recommendation:* core only (C9).
  In the all-in-one binary `kn migrate` runs core's migrator first, then each module's, in
  dependency order. Module migrations may reference core tables, never the reverse.
- **Q9. Reference migrations after the SHA.** The freeze leaks (external modules 9f is in
  flight). *Recommendation:* regenerate `0001` from a newer SHA only until `0001` is first
  applied anywhere persistent. After that, each new reference migration becomes a kn migration
  in its owning repo, and the parity report lists unported versions.
- **Q10. Seeds: exact copy or core metadata package?** Profiles, permissions and menus could be
  package content (slice 03). *Recommendation:* copy every core-table seed into `0003` now for
  exact parity; slice 03's loader adopts existing rows by natural key and records provenance.
- **Q11. A malformed seeded id.** The "All Authenticated Users" group's id is
  `00000000-0000-0000-0000-00000000-000` (`MIG/V1__baseline.sql:3711`), not a valid UUID.
  *Recommendation:* keep it as data (other rows reference it); revisit with spike l.
- **Q12. `varchar(36)` ids.** Spike l (`uuid` columns) has not run. *Recommendation:* keep
  `varchar(36)` in `0001` so the in-place cutover adopts tables unchanged; any conversion is a
  later migration of its own.
- **Q13. Error mapping for timeouts.** `57014` (statement timeout) and pool-acquire timeout
  need an envelope code. *Recommendation:* slice 08 decides, against the reference error
  catalog; `kn-db` only returns distinct `DbError` variants.
- **Q14. Inventory rows look wrong.**
  - `core.storage.rls` lists `harness:TenantIsolationScenarioTest#*`. Four of its seven cases
    are edge behaviors (token for A refused on B's slug, unauthenticated refused, unknown slug
    404, own slug allowed; `TenantIsolationScenarioTest.java:73-172`). *Recommendation:* move
    them to `edge.tenant-resolution` / `edge.jwt-auth` (slice 10).
  - `core.storage.rls` lists `harness:*#rlsIsolatesTenants`. Those tests live in module
    scenario tests (SEO page, analytics capture, win) and need Phase 6 module tables.
    *Recommendation:* move each to its module's row.
  - `core.storage.migrate-job` and `platform-ops.upgrade-check` both list
    `ci/upgrade-seed.sh` and `ci/upgrade-verify.sh`. *Recommendation:* keep them on
    `platform-ops.upgrade-check`; give `core.storage.migrate-job` the `migrate-job.sh` draft.
  - `core.storage.migrate-job` owns nothing. *Recommendation:* it owns
    `table:_kn_migrations_core`.
- **Q15. Reference fixes worth landing in today's Kelta** (generic bug fixes, allowed while
  Phase 0 still ships): the unpinned policies on `notification` and `module_event_dead_letter`
  (C10), with `RowLevelSecurityIntegrationTest` extended to check every policy rather than five
  tables; and the frozen `platform_instance` id (C12). Doc drift seen: reference `CLAUDE.md:316-318`
  says migrations "execute under the platform sentinel tenant", which contradicts its rule 3;
  `MIG/README.md` says 106 tables while the `V1__baseline.sql` header says 105.

## 6. Test map

Black-box tests live in `acceptance-drafts/p1-02/` until kn-acceptance (Phase 0 step 5) adopts
them; they are SQL probes and compose runs, so they belong in kn-acceptance `platform/`. None
has run yet: running them on today's stack waits for the kn-acceptance compose file. "new-stack
only" marks a test that checks a deliberate change and is expected to fail on today's stack.

Internal tests run on `sqlx::test` databases provisioned with the role contract, directly and
through PgBouncer in transaction mode (spike a's harness). The **RLS-off test double**
(`kn_db::testing::predicate_only_tx`) opens a tenant-bound transaction as `kn_platform`, so RLS
does not apply and only the explicit predicate isolates; every repository test in kn-core runs
once normally and once under it.

| Rule | Test | Where |
|---|---|---|
| R1 | `rls-isolation.sh › every tenant-derived table is covered` and `› named tables are covered` | `kn-acceptance` `platform/` (not yet run) |
| R1 | `kn_core::schema::tests::every_tenant_derived_table_has_forced_rls` | kn-core integration |
| R2 | `rls-isolation.sh › bound to A, reads return only A` | `kn-acceptance` `platform/` (not yet run) |
| R2 | port of `TenantIsolationScenarioTest#databaseDeniesCrossTenantReads` (first two assertions) | `kn-acceptance` `platform/` (not yet run) |
| R3 | `rls-isolation.sh › cross-tenant update affects 0 rows`, `› cross-tenant insert fails 42501`, `› own-tenant insert works` | `kn-acceptance` `platform/` (not yet run) |
| R4 | `rls-isolation.sh › child rows follow their parent` | `kn-acceptance` `platform/` (not yet run) |
| R5 | `kn_core::schema::tests::kelta_migrations_tenant_defaults_to_binding` | kn-core integration |
| R6 | `rls-isolation.sh › system rows readable by both tenants, writable by neither` | `kn-acceptance` `platform/` (not yet run) |
| R6 | port of `ChildResourceScopingScenarioTest#platformNonSystemCollectionIsNotVisibleToOtherTenants` (HTTP) | `kn-acceptance` `api/` (not yet run; needs slices 06, 08, 09a, 10, so it first runs at the Phase 1 gate) |
| R7 | `rls-isolation.sh › binding does not outlive its transaction` | `kn-acceptance` `platform/` (not yet run) |
| R7 | `kn_db::tests::binding_cleared_after_commit_rollback_drop_panic_cancel` (direct and PgBouncer) | kn-sdk-rust integration (from spike a `src/db_tests.rs`) |
| R8 | `kn_db` trybuild fixtures: raw connection, `sqlx::Transaction` or `PlatformTx` passed where a `TenantTx` is required do not compile | kn-sdk-rust compile-fail (spike a `tests/ui`) |
| R9 | `rls-pinned.sh › pinned role sees only its tenant with no, empty or foreign binding`, `› shared rows readable`, `› tenant_db_role denied`, `› pin function shape` | `kn-acceptance` `platform/` (not yet run) |
| R10 | `rls-isolation.sh › a non-tenant binding matches no row` | `kn-acceptance` `platform/` (not yet run) |
| R10 | `kn_db::tests::tenant_id_refuses_nil_empty_and_non_uuid` + trybuild `TenantId::default()` / `"".into()` | kn-sdk-rust unit + compile-fail |
| R11 | `kn_db::tests::platform_tx_sees_every_tenant` | kn-sdk-rust integration |
| R12 | `kn_db::tests::tenant_predicate_shapes` (rendered SQL for each `TableTenancy`) | kn-sdk-rust unit |
| R12 | every kn-core repository test under `predicate_only_tx` (by-id read, update and delete of B's row return nothing) | kn-core integration |
| R13 | `kn_db::tests::system_tenant_constant` | kn-sdk-rust unit |
| R14 | `kn_db::tests::tenant_scope_carries_data_schema` | kn-sdk-rust unit |
| R15 | `rls-isolation.sh › app role is not superuser or BYPASSRLS` and `› every service session is the app role` | `kn-acceptance` `platform/` (not yet run; needs the compose stack to run services as a provisioned app role) |
| R16 | `kn_db::tests::default_pool_options` | kn-sdk-rust unit |
| R17 | `kn_core::cli::tests::serve_never_runs_the_migrator` + compose `depends_on: service_completed_successfully` review | kn-core unit |
| R18 | `migrate-job.sh › migrate exits 0` | `kn-acceptance` `platform/` (not yet run) |
| R18 | `kn_core::migrate::tests::binds_no_listener` | kn-core integration |
| R19 | `migrate-job.sh › bad database password exits non-zero` | `kn-acceptance` `platform/` (not yet run) |
| R19 | `kn_core::migrate::tests::step_collects_all_failures_then_fails` | kn-core unit |
| R20 | `migrate-job.sh › second run adds no history rows and leaves the schema unchanged` | `kn-acceptance` `platform/` (not yet run) |
| R21 | `migrate-job.sh › tampered checksum makes migrate fail` | `kn-acceptance` `platform/` (not yet run) |
| R22 | `kn_core::migrate::tests::unknown_applied_version_is_accepted` | kn-core integration |
| R23 | `kn_core::schema::tests::dollar_brace_survives_migration` | kn-core integration |
| R24 | `kn_core::migrate::tests::steps_run_in_listed_order` | kn-core unit |
| R25 | `migrate-job.sh › rows written before migrate survive it`; the release-to-HEAD upgrade check (`ci/upgrade-seed.sh` + `ci/upgrade-verify.sh`) once kn has a first release | `kn-acceptance` `platform/` and `scripts/` (not yet run) |
| R26 | `kn_core::schema::tests::pg_trgm_present_after_0001` | kn-core integration |
| C1 | spike a's 10 trybuild compile-fail fixtures, carried over | kn-sdk-rust compile-fail |
| C2 | `rls-fail-closed.sh › recycled session sees no rows`, `› empty binding sees no rows`, `› unbound insert fails`, `› no admin_bypass policy` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C2 | `kn_db::tests::unbound_statement_reads_zero_rows_on_recycled_connection` | kn-sdk-rust integration |
| C3 | `kn_db::tests::platform_tx_leaves_no_session_state` | kn-sdk-rust integration |
| C4 | `kn_db::tests::begin_is_one_message` (counts protocol messages with a proxy) | kn-sdk-rust integration |
| C5 | `kn_db::tests::statement_timeout_cancels_and_frees_connection` (`pg_sleep` past the limit → `StatementTimeout`; next acquire is immediate) | kn-sdk-rust integration |
| C6 | `kn_db::tests::predicate_gives_index_scan` (EXPLAIN) + CI grep rule self-test | kn-sdk-rust integration; kn-core CI |
| C7 | `kn_db::tests::user_table_ref_needs_tenant_scope` (trybuild: no schema-less resolver exists) | kn-sdk-rust compile-fail |
| C8 | `migrate-job.sh › history recorded in the kn table, Flyway history untouched` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C9 | `kn_core::schema::tests::baseline_matches_reference_fingerprint` (catalog fingerprint of the 80 tables vs a checked-in fingerprint generated from the reference at the SHA) | kn-core integration (golden) |
| C10 | `rls-pinned.sh › every policy that reads the binding also reads the pin` (expected to fail on today's stack until the upstream fix, Q15) | `kn-acceptance` `platform/` (not yet run) |
| C10 | `kn_core::schema::tests::every_policy_is_pinned_and_fail_closed` | kn-core integration |
| C11 | `kn_core::schema::tests::seed_has_no_environment_rows` (no admin user, no row with a hostname or email domain other than reserved test domains) | kn-core integration |
| C12 | `kn_core::schema::tests::platform_instance_id_differs_per_install` | kn-core integration |
| C13 | `kn_core::migrate::tests::needs_only_database_values` | kn-core unit |
| C14 | `kn_core::startup::tests::schema_behind_keeps_process_not_ready`, `::newer_schema_is_ready` | kn-core integration |
| C15 | `rls-fail-closed.sh › kn tables are owned by kn_platform and the app role cannot alter them` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C15 | `kn_core::schema::tests::app_role_has_dml_only` | kn-core integration |
| C16 | `kn_core::migrate::tests::refuses_superuser_and_bypassrls_app_role` | kn-core integration |
| C17 | `migrate-job.sh › two concurrent runs both succeed with no duplicate history` | `kn-acceptance` `platform/` (not yet run) |
| C18 | `kn_core::migrate::tests::dirty_history_refuses` | kn-core integration |
| C19 | `kn_db::tests::system_string_is_not_a_tenant_id` | kn-sdk-rust unit |
| C20 | `kn_db::tests::long_transaction_logs_warning` (paused clock) | kn-sdk-rust unit |
| C21 | `kn_core::cli::tests::serve_writes_no_seed_rows` | kn-core integration |

Totals: 26 rules, 21 changes, 58 test-map rows (21 name a kn-acceptance draft or port,
37 name an internal test).

## 7. Contracts touched

- No `kn-protocol` files: nothing here crosses an HTTP or NATS boundary.
- Database contract, owned by kn-core and recorded in kn-core `docs/schema.md`: the role
  contract, the policy contract, the history table name and the post-migrate step list above.
  Module repos depend on it (their migrations run as `kn_platform` and inherit the default
  privileges).
- Rust API in kn-sdk-rust: `kn_db::{Db, DbOptions, TenantId, TenantScope, SchemaName,
  TenantTx, PlatformTx, TenantConn, PlatformConn, TableTenancy, DbError, migrate}`, with
  rustdoc and `cargo-semver-checks`.
- The compose files in kn-dev gain the `kn-migrate` one-shot service and a Postgres init script
  for the two roles.

## 8. Docs to update

- kn-sdk-rust `CLAUDE.md` / `kn-db` README: the API contract, the two `BEGIN` messages, the
  CI grep rule and how to use the RLS-off test double.
- kn-core `CLAUDE.md`: how to add a migration (head + 1, own transaction, never edit an applied
  file), how to add a post-migrate step, which `TableTenancy` a new table needs, and the
  pitfall list entry "no statement outside a `TenantTx`/`PlatformTx`".
- kn-core `docs/schema.md`: Appendix A, the role and policy contracts.
- kn-dev `CLAUDE.md`: the compose `kn-migrate` service and role init script.
- homelab-argo `kelta-next/`: CNPG managed roles (`kn_platform` NOLOGIN BYPASSRLS, the app role
  NOINHERIT), database owner `kn_platform`, the PreSync migrate Job with only the database
  secret.
- `specs/p1/README.md`: slice 02 status.
- `inventory/features.yaml`: `core.storage.rls` and `core.storage.migrate-job` tests lists
  (Q14); status green when the drafts pass on both stacks.
- This status line.

## Appendix A — tables in `0001`

The 80 kn-core-owned tables, grouped by the phase whose inventory row owns them. `0001` creates
all of them in Phase 1 so later phases add behavior, not tables.

| Phase | Tables |
|---|---|
| 1 (9) | `collection`, `field`, `kelta_migrations`, `metadata_snapshot`, `migration_run`, `migration_step`, `platform_user`, `tenant`, `tenant_db_role` |
| 2 (43) | `collection_version`, `delegated_admin_scope`, `field_history`, `field_version`, `global_picklist`, `group_membership`, `layout_assignment`, `layout_field`, `layout_related_list`, `layout_rule`, `layout_section`, `list_view`, `login_history`, `package`, `package_history`, `package_item`, `page_layout`, `picklist_dependency`, `picklist_value`, `platform_instance`, `profile`, `profile_custom_rules`, `profile_field_permission`, `profile_object_permission`, `profile_system_permission`, `quick_action`, `record_share`, `record_tombstone`, `record_type`, `record_type_picklist`, `record_version`, `search_index`, `security_audit_log`, `setup_audit_trail`, `tenant_custom_domain`, `ui_menu`, `ui_menu_item`, `ui_page`, `ui_translation`, `user_api_token`, `user_group`, `user_ui_preference`, `validation_rule` |
| 3 (18) | `approval_instance`, `approval_process`, `approval_step`, `approval_step_instance`, `credential`, `credential_oauth_token`, `flow`, `flow_audit_log`, `flow_execution`, `flow_pending_resume`, `flow_step_log`, `flow_version`, `job_execution_log`, `record_script`, `scheduled_job`, `script`, `script_execution_log`, `script_trigger` |
| 4 (5) | `module_event_dead_letter`, `module_provisioned_resource`, `tenant_module`, `tenant_module_action`, `tenant_module_signing_key` |
| 5 (5) | `connected_app`, `connected_app_audit`, `connected_app_token`, `password_history`, `password_policy` |

Not in `0001` (64 module tables): kn-identity 10 (`oauth2_authorization`,
`oauth2_authorization_consent`, `oauth2_registered_client`, `oidc_provider`,
`portal_login_token`, `saml_provider`, `sms_verification`, `user_credential`,
`user_recovery_code`, `user_totp_secret`), kn-notify 5, kn-support 12, kn-telehealth 9,
kn-alerting 7, kn-analytics 5, kn-dataops 3, kn-environments 3, kn-external-data 3, kn-files 2,
kn-observability 2, kn-campaigns 2, kn-scim 1. The table-to-row mapping comes from
`inventory/features.yaml` `owns` entries.

Seed rows copied into `0003` (core tables only; counts from `MIG/V1__baseline.sql`):
`profile_system_permission` 139, `ui_menu_item` 27, `profile` 7, `profile_object_permission`
6, `ui_menu` 5, `tenant` 2 (`default` system tenant and `'system'`), `platform_user` 1 (the
`'system'` user; the admin row is dropped, C11), `user_group` 1, `collection` 1
(`__control-plane`), `platform_instance` 1 (generated, C12).
