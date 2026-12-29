# P1.02 — `kn-db`: `TenantTx`/`PlatformTx`, fail-closed platform role, per-tx timeouts, explicit tenant predicate, Kelta Next's own database and schema conventions, migrate job

> **Status:** ✅ Built (kelta-io/kn-dev#16, kelta-io/kn-sdk-rust#2 `v0.2.0` and #3 `v0.3.0`,
> kelta-io/kn-core#3 `v0.2.0` and #4 `v0.3.0`, kelta-io/kn-dev#28) — Craig accepted every
> recommendation in §5 on 2026-11-01; the decisions from the p1-02 drafts (kelta-io/kn-dev#17)
> and the spec 03–05 reviews (#13 Q21, #14 Q29, #18) are applied in the text and the code. The
> acceptance drafts in `acceptance-drafts/p1-02/` have not run yet (they wait for kn-acceptance's
> `acceptance/platform/` suite); `core.storage.rls` and
> `core.storage.migrate-job` stay open until they pass. The homelab-argo `kelta-next/` database,
> managed roles and PreSync migrate Job (§8) follow in homelab-argo. Rewritten
> the same day on Craig's review of the first draft: Kelta Next
> gets a **new database**, tenants arrive by per-tenant migration (ROADMAP Phase 7), the schema
> is Kelta Next's own design with breaking changes allowed, and features nobody uses are not
> built until a tenant needs them. The first draft copied today's schema into `0001`; it is in
> git history (commit `6e4ffd9`).
> **Repos:** kn-sdk-rust, kn-core, kn-dev · **Extractor session:** first draft by a subagent of the
> "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31; rewrite by the p1/01
> implementer session, 2026-11-01 · **Implementer session:** Claude Code session in kn-sdk-rust
> (p1/02 implementer), 2026-10-31
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. `MIG/` stands
for `kelta-worker/src/main/resources/db/migration/`. Paths that start with `homelab-argo/` are
deployment manifests in the `homelab-argo` repo (cited by path only). Spike a is
`kn-dev/spikes/a-tenant-tx/` (its `RESULT.md` and its `kn-db` crate are the starting code).

## 1. Scope

Inventory rows: `core.storage.rls`, `core.storage.migrate-job`.

This slice makes every database access in Kelta Next go through a typed transaction, and fixes
the conventions every kn table follows. It delivers:

- **`kn-db`** (kn-sdk-rust), grown from spike a's crate: `Db`, `TenantId`, `TenantScope`,
  `TenantTx`, `PlatformTx`, the `TenantConn` / `PlatformConn` executors (Q6), the tenant
  predicate helpers, the transaction timeouts, `kn_db::migrate` (the sqlx migrator wrapper) and
  `kn_db::testing` (the catalog check and the RLS-off test double).
- **The schema conventions** below, which every migration in every kn repo follows. `kn-db`
  ships the catalog check that enforces them; every repo with migrations runs it in its tests.
- **kn-core migration `0001`**: `tenant`, `tenant_db_role` and `kn_pinned_tenant()` (the
  `tenant` policy calls the function), with the policy and the default grants. Every other
  table arrives with the slice that first uses it (Q7).
- **`kn-core migrate`**: the one-shot schema writer slice 01 stubbed, with an explicit list of
  post-migrate steps that later slices extend.
- **The `serve` schema check**: a slice 01 startup task that keeps the process not ready until
  the schema is at least at the binary's head.
- **Provisioning** for the new database and its two roles: a compose init script (kn-dev) and
  the CNPG shape (documented for homelab-argo `kelta-next/`).

Kelta Next never connects to today's database. A tenant's data reaches Kelta Next only through
`kn-migrate-from-kelta` (Phase 7), which exports the tenant from today's Kelta, converts it to
the shapes the kn slices define, and imports it.

Gate suites moved: none directly. Every Phase 1 suite runs on this storage layer.

Out of scope, owned elsewhere: every table other than `tenant` (each slice's migration adds
its own); the dynamic collection query engine (`core-query`, slice 08; it must use this slice's
predicate helpers); collection DDL and per-tenant data schemas (slice 07); the tenant registry
and tenant lifecycle (slice 06); the provisioning path for per-tenant database logins (Q3);
module tables (each module repo); the converter (Phase 7).

### Terms

| Term | Meaning |
|---|---|
| tenant table | A table whose every row belongs to one tenant. It has `tenant_id uuid NOT NULL`. |
| platform table | A table whose rows belong to no tenant (operational state, platform catalogs). It has no `tenant_id`. |
| binding | The transaction-local value of `app.current_tenant_id`. |
| app role | The login role every kn service connects as. Shape is fixed (C18); its name is whatever `DATABASE_URL` names. |
| platform role | `kn_platform`: NOLOGIN, BYPASSRLS, owner of the database and every kn table. |
| pinned role | A per-tenant database login listed in `tenant_db_role`; RLS scopes it to one tenant whatever its binding says (Q3). |

### Schema conventions (every kn repo)

1. **Ids.** Every primary key and every reference is `uuid`. New ids are UUIDv7, generated by
   the application (`uuid::Uuid::now_v7()`); columns have no id default. Non-UUID ids do not
   exist (C10).
2. **Tenant tables.** `tenant_id uuid NOT NULL REFERENCES tenant(id)` (`ON DELETE RESTRICT`:
   deleting a tenant is an explicit platform job, Q11). A tenant table that other tables
   reference also has `UNIQUE (tenant_id, id)`. A table in a tenant's data schema
   (`t_<slug>`, a user table) has no foreign key to `tenant` and instead one `CHECK
   (tenant_id = '<that tenant>'::uuid)` (spec p2/12); `check_catalog` holds both forms.
3. **Children carry the tenant.** A table that belongs to a parent row is a tenant table too: it
   has its own `tenant_id`, and its foreign key to the parent is composite,
   `FOREIGN KEY (tenant_id, parent_id) REFERENCES parent (tenant_id, id)`. A child can never point
   at another tenant's parent; the database refuses it (C11).
4. **One policy form.** Every tenant table: RLS enabled and forced, and exactly one policy,
   `tenant_isolation` (policy contract below). Every platform table: RLS enabled and forced, and
   **no policy**, so only `kn_platform` (BYPASSRLS) reads or writes it (C12). The one exception
   is `tenant` itself, which is self-scoped (`id` instead of `tenant_id`).
5. **No shared rows.** A tenant table holds only its tenant's rows. Content every tenant gets
   (system collections, default profiles, menus) is installed into each tenant by its metadata
   package (slice 03). Platform-wide data is a platform table, read through a `PlatformTx` and
   served to tenants by an API or a cache, never by a shared-row policy (C12).
6. **Types.** `text` (with a `CHECK` where a length limit matters) instead of `varchar(n)`;
   `timestamptz`; `jsonb`; `numeric` for money; no Postgres `ENUM` types (catalog data
   instead, agent guide rule 1). Every table has `created_at timestamptz NOT NULL DEFAULT now()`;
   a table whose rows change also has `updated_at timestamptz NOT NULL`, set by the application.
7. **Names.** snake_case, singular table names, no `kelta_` / `kn_` prefixes except on objects
   that exist once per database (`kn_platform`, `kn_pinned_tenant()`, `_kn_migrations_<repo>`).
8. **Extensions** are created by the migration of the first slice that needs one, never "just
   in case" (`pg_trgm` and `vector` are available in the image). The one exception is the rate
   admission clock (spec p2/18): a cluster operator installs it, then `kn rate-admission install`
   checks it. `kn migrate` never needs it.

The catalog check (`kn_db::testing::check_catalog`, run on a migrated `sqlx::test` database)
fails on any table that breaks 1–4, 6 or 7, naming every violation. A deliberate exception is
data in the repo that owns the table, never a list inside `kn-db`: an `Exception` naming the
table, the convention it waives and the reason (with the spec that decided it), passed to
`check_catalog`. An exception that waives nothing or gives no reason is itself a violation. The
migration history tables' exceptions (sqlx's shape: a `bigint` version, no `created_at`, a
leading `_`) come from `kn_db::testing::history_exceptions`; spec 05's `(partition, seq)` queue
keys are the first repo exception (its Q29).

### `kn-db` API contract

Starting point: spike a's `crates/kn-db` (`src/tx.rs`, `src/tenant.rs`) and its 10 trybuild
compile-fail fixtures. The shape below is binding; names may change in review.

- `TenantId`: a `Uuid` newtype. `TenantId::parse(&str)` accepts only the canonical 36-character
  hyphenated form (either case) and refuses empty, nil and anything else; `TenantId::generate()`
  makes a new UUIDv7 (convention 1). `Display` is lower case. No `Default`, no `From<Uuid>`, no
  `From<&str>`.
- `TenantScope { id: TenantId, data_schema: SchemaName }`. `SchemaName` is a validated Postgres
  identifier (≤ 63 bytes, the identifier rules of spike a). The tenant registry (slice 06) is
  the only producer; slice 07 decides the name (Q10).
- `Db`: hides the pool. `Db::connect(&kn_config::Database, DbOptions)` takes the `DATABASE_*`
  part of the bootstrap and connects lazily (inside a tokio runtime). No `pool()`, no
  `raw_pool()`.
- Timeouts are read per transaction: `begin_tenant` and `begin_platform` ask the pool's
  `TxTimeouts` provider (`tenant(&TenantScope) -> Timeouts`, `platform(label) -> Timeouts`) at
  every `BEGIN`. `DbOptions` is the default provider (Q4's values);
  `Db::with_timeouts(Arc<dyn TxTimeouts>)` swaps in another, so slice 04's per-tenant settings
  plug in with no `kn-db` API change.
- `db.begin_tenant(&TenantScope) -> Result<TenantTx<'_>>` and
  `db.begin_platform(label: &'static str) -> Result<PlatformTx<'_>>`. The label is recorded on
  the transaction's span, so every platform path is visible in traces.
- `TenantTx` and `PlatformTx`: `commit()`, `rollback()`; drop rolls back. No `Default`,
  `Clone`, `Deref`, `From`, public constructor, or `sqlx::Executor` impl. The connection is
  `pub(crate)`.
- `TenantTx::conn() -> TenantConn<'_>` and `PlatformTx::conn() -> PlatformConn<'_>` (Q6): the
  only `Executor`s outside `kn-db`. They forward statements to the connection and nothing else.
- `TenantTx::tenant_predicate(TableTenancy) -> Predicate` builds the explicit predicate (R9)
  for sea-query and for static SQL. `TableTenancy` is `Tenant` (`tenant_id = $t`) or
  `SelfScoped` (the `tenant` table, `id = $t`). There is no shared-rows variant (C12).
- `TenantTx::user_table(&str) -> Result<UserTable>`: a table in the tenant's data schema, the
  only way to name one (C7).
- `DbError` has distinct variants for statement timeout (`57014`), pool-acquire timeout, RLS
  refusal (`42501`) and foreign-key refusal (`23503`); slice 08 maps them to the error envelope.
- `kn_db::migrate`: `Migrations::new(repo, sqlx::migrate!(…))` (one repo's set and its history
  table), `Step` (a named post-migrate step; it gets the `Db` and opens its own `PlatformTx`s)
  and `Failures` (collects a step's failures), `run(&Database, &[Migrations], &[Step], &DbOptions) -> Result<Report,
  MigrateError>`, `main(binary, version, sets, steps) -> ExitCode` (a binary's whole `migrate`
  subcommand) and `check_schema(&Db, &Migrations, command)` (the `serve` check). See the migrate
  contract below.
- `kn_db::testing` (feature `testing`): `TestDatabase` (a `sqlx::test` database given the role
  contract, directly or through PgBouncer), `check_catalog(&mut PlatformTx, &[Exception])`,
  `history_exceptions(&[Migrations])` and `predicate_only_tx` (§6). A suite that migrates in
  every test uses `TestDatabase::provision_from_template(pool, connect, fingerprint, build)`
  (2026-11-06): the first test on a server runs `build` once on a template database under a
  server-wide advisory lock, and each test's database is a `CREATE DATABASE … TEMPLATE …` copy,
  keeping the role contract (§6). `migrations_fingerprint(&[Migrations], extra)` names the template;
  `TestDatabase::drop_templates` clears stale ones. Copies of one template share its app role.
  A test's database is dropped, with its sessions, with the last `TestDatabase` handle
  (2026-12-29): `sqlx::test`'s own drop is not forced, so a session the test left open made it
  wait 5 s and then keep the database. A panicking test keeps its database. The drop blocks the
  test's thread for 10 s at most: PostgreSQL waits for a session that is signing in, whose client
  may be a task of that thread (`a_drop_does_not_wait_for_a_session_that_is_signing_in`).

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

### Database and role contract

Provisioned outside migrations (C18), by the compose init script or CNPG:

```sql
CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS NOCREATEROLE NOCREATEDB;
CREATE ROLE <app role> LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB
       PASSWORD '<secret>';
GRANT kn_platform TO <app role>;          -- lets the app role SET ROLE; NOINHERIT keeps the
                                          -- platform role's ownership rights out of reach
CREATE DATABASE <db> OWNER kn_platform;   -- a new database; public schema then belongs to
                                          -- kn_platform (pg_database_owner, PostgreSQL 15+)
```

Supported servers: PostgreSQL 15 and later (compose runs 15; the homelab CNPG cluster runs 18;
spike a ran 15.19). `NOINHERIT` behaves the same on both. In Kubernetes the database is a new
CNPG database in the `kelta-next/` app, never today's `kelta` database.

### Policy contract

Every tenant table:

```sql
ALTER TABLE <t> ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY <t> FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON <t> FOR ALL
  USING      (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                                           NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
  WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                                           NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
```

`tenant` uses the same form on `id`. (Kn-dev spec p9/01 C6 moved the whole `COALESCE` into one
scalar subquery, an init plan read once per statement; the form before it,
`COALESCE((SELECT kn_pinned_tenant()), current_setting(…))`, became a per-row call beside a
second policy. `kn_db::policy::policy_expression` is the one place the text is written.) Platform tables: `ENABLE` + `FORCE`, no policy. No table
has an `admin_bypass` policy; `kn_platform` bypasses RLS because it is BYPASSRLS. An empty or
unset binding is `NULL`, which matches no row. A binding that is not a UUID makes the cast fail,
so the statement errors instead of reading anything.

`kn_pinned_tenant()` and `tenant_db_role` (Q3) keep today's shape
(`MIG/V201__rls_pin_db_roles.sql:12-29`) with `uuid` types: `SECURITY DEFINER`, `STABLE`, keyed
on `session_user`, `search_path = pg_catalog, public`, executable by `PUBLIC`. Today's
`tenant_db_role` breaks this spec's conventions (a text primary key, a `tenant_id` column with no
policy), so its shape here is new: `id uuid PRIMARY KEY`, `role_name text NOT NULL UNIQUE`,
`pinned_tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT`, `created_at`. It is
a platform table: RLS forced, no policy, and no privilege for the app role. `kn_pinned_tenant()`
reads `pinned_tenant_id` by `role_name = session_user`.

`0001` first runs
`ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO <app role>`
(and the sequence equivalent), so `tenant` and every table created later are usable without a
per-table grant.
Platform tables are still unreadable outside a `PlatformTx`: the grant passes, RLS with no
policy returns nothing. A platform table the app role must never touch also revokes the grant
(`tenant_db_role`); `migrate` revokes it on every history table. The app role's name reaches the migration through the migrate
connection's `session_user`, never through a template (R18).

### Migrate contract (`kn-core migrate`)

1. Read `kn_config::DatabaseBootstrap`: the `DATABASE_*` values plus the optional telemetry
   and `KN_LOG` values, nothing else (C15). A problem exits `78`.
2. Open one dedicated connection as the app role. Check the role shape: not superuser, not
   BYPASSRLS, `NOINHERIT`, member of `kn_platform`; `kn_platform` is BYPASSRLS and NOLOGIN; the
   database and `public` are owned by `kn_platform`. Any mismatch → exit `1` with one line per
   problem.
3. `SET ROLE kn_platform; SET statement_timeout = 0`, then take the migrate advisory lock with no
   time limit (a second run waits for the first, C19), then `SET lock_timeout = '<ms>'` (Q4) for
   the migrations.
4. For each repo's set, in dependency order (core first, Q7), run the sqlx migrator with history
   table `_kn_migrations_<repo>` (Q5), `locking: true`, `ignore_missing: true`. It refuses a
   dirty or checksum-mismatched history and applies each pending migration in its own
   transaction. After the migrator, on every run, `migrate` enables and forces RLS on each
   history table and runs `REVOKE ALL ON <history table> FROM <app role>` (a platform table:
   a module's history, created after `0001` set the default privileges, would otherwise be
   writable by the app role).
5. Run the post-migrate steps in the order `main()` lists them. Each step gets the `Db` and
   opens its own `PlatformTx`s (slice 03 installs the core metadata package with one
   `PlatformTx` per tenant). A failed step leaves what it committed, so every step is safe to
   rerun. Slice 02 lists none. Later slices append theirs (slice 07 applies DDL for every active
   collection). A step that checks many items collects every failure, then fails.
6. Exit `0` if everything succeeded, `1` otherwise. No HTTP listener is ever bound.

`serve` adds one slice 01 startup task: read `_kn_migrations_core`. Every embedded version must
be applied with a matching checksum. Versions the binary does not know are allowed. Otherwise
the task fails (and is retried) with the log line "schema behind: run `<command>` (missing …)",
where the command is the binary's own: `kn-core migrate`, or `kn migrate` in the all-in-one
binary (`kn_core::service(&Bootstrap, migrate_command)`).

## 2. Behavior to keep

Kelta Next behavior. The reference column shows where today's Kelta has the same rule; the
schema and the mechanism differ (§3).

| # | Rule | Reference |
|---|---|---|
| R1 | Every tenant table has RLS enabled and forced and one `tenant_isolation` policy; every platform table has RLS enabled and forced and no policy (convention 4). | `kelta-worker/src/test/java/io/kelta/worker/config/RowLevelSecurityIntegrationTest.java:224-295` (today: per-table check over a named list) |
| R2 | Bound to tenant A, a read returns only A's rows, even when the SQL has no `tenant_id` filter. | `RowLevelSecurityIntegrationTest.java:299-312`; `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/TenantIsolationScenarioTest.java:205-215` |
| R3 | Writes cannot cross tenants. Bound to A, an `UPDATE` or `DELETE` of B's row affects 0 rows; an `INSERT` of a row with B's `tenant_id` fails with SQLSTATE `42501`. A's own rows stay writable. | `RowLevelSecurityIntegrationTest.java:424-449` |
| R4 | A child row cannot belong to a parent of another tenant: the insert fails (`23503`, composite foreign key), whatever the binding. | `MIG/V202__rls_tenant_less_child_tables.sql:38-98` (today: a parent-`EXISTS` policy, `42501`) |
| R5 | The binding is transaction-scoped. After commit, rollback, a dropped transaction or a cancelled query, the next transaction on the same pooled connection carries no tenant. It works through PgBouncer in transaction mode. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/context/TenantAwareDataSource.java:29-48`; spike a `RESULT.md` §5.5 |
| R6 | A request-path statement never runs unscoped. | `TenantAwareDataSource.java:55-62`, `:146-166` |
| R7 | There is no sentinel tenant and no "run as platform" helper. An empty or unset binding matches no row. Cross-tenant work loops tenants, one `TenantTx` each; only platform infrastructure (`migrate`, the outbox relay) runs across tenants in one labelled `PlatformTx`. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/context/TenantContext.java:16-35` |
| R8 | Platform paths (migrations, post-migrate steps, cross-tenant jobs) see every tenant's rows. | `TenantIsolationScenarioTest.java:211-214` |
| R9 | Tenant statements carry an explicit tenant predicate as well as RLS, built centrally from the bound tenant: `tenant_id = $t`, and `id = $t` on `tenant`. By-id reads, updates and deletes therefore stay inside the tenant even when RLS would let a row through. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/storage/TenantScopePolicy.java:105-146`; spike a `RESULT.md` §5.1 |
| R10 | A pinned role sees only its tenant whatever it sets the binding to (`''`, another tenant's id, or nothing). It cannot read `tenant_db_role` or any platform table. An unpinned role follows its binding. | `MIG/V201__rls_pin_db_roles.sql:12-59`; `RowLevelSecurityIntegrationTest.java:452-496` |
| R11 | The app role is neither superuser nor BYPASSRLS, and every database session a service holds is that role. | `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/ServiceDatabaseRoleScenarioTest.java:35-110` |
| R12 | Pool defaults: at most 10 connections (`DATABASE_POOL_MAX`), 20 s to acquire one, idle connections closed after 5 min, connections recycled after 20 min, 5 kept idle. | `kelta-worker/src/main/resources/application.yml:19-24` |
| R13 | Schema changes run once per deploy, in a one-shot job that runs before any serving pod of the new version starts, and never in serving pods. | `homelab-argo/emf/worker-migrate-job.yaml:6-10` |
| R14 | The migrate job binds no HTTP listener and exits `0` when every step succeeded. | `kelta-worker/src/main/java/io/kelta/worker/runner/MigrateShutdownRunner.java:9-23` |
| R15 | Any failure exits non-zero, which fails the deploy hook (`backoffLimit: 0`), so the rollout never starts against a half-applied schema. A step that checks many items reports every failure, then fails. | `kelta-worker/src/main/java/io/kelta/worker/runner/SchemaBootstrapRunner.java:17-96` |
| R16 | Running the migrate job on an up-to-date database changes nothing and exits `0`. | `homelab-argo/emf/worker-migrate-job.yaml:6-8` |
| R17 | Every applied migration is recorded with its version and checksum. A migration file that changed after it was applied makes the job fail. | `kelta-worker/src/main/java/io/kelta/worker/runner/BaselineIdentityProviderReconciler.java:24-80` (exists because editing V1 changes its checksum) |
| R18 | Migration SQL is not templated: `${…}` in a migration is stored literally. | `kelta-worker/src/main/resources/application.yml:30-33` |
| R19 | An older release's migrate job against a schema a newer release already migrated exits `0` and changes nothing, so a rollback can sync. | `kelta-worker/src/main/resources/application.yml:34-40` |
| R20 | Data written before an upgrade is readable after it: seed on kn release N, upgrade the same volume to N+1, re-read every seeded resource. | `ci/upgrade-seed.sh`; `ci/upgrade-verify.sh` (today's equivalent) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Typed transactions. No statement can run outside a `TenantTx` or `PlatformTx`: the pool is hidden, the transactions have no `Executor`, and `TenantTx` cannot be built from a raw connection. Today the guard for R6 is a run-time check in a `DataSource` proxy. | no | Agent guide rule 4; spike a (10 compile-fail fixtures) |
| C2 | Fail-closed platform access by role split. No `admin_bypass`; `PlatformTx` runs `SET LOCAL ROLE kn_platform`; an empty or unset binding reads 0 rows and cannot write. Today `admin_bypass` admits every row when the binding is `''`, and Postgres resets a used setting to `''`, so any unbound statement on a recycled connection reads every tenant (spike a `RESULT.md` §5.2). | no | Reference bug class; spike a |
| C3 | The platform path is transaction-scoped too. Today it is a session-level `SET app.current_tenant_id = ''` that outlives the transaction (`TenantAwareDataSource.java:50-53`). | no | A session `SET` survives on the backend and, under PgBouncer, reaches other clients |
| C4 | The binding and timeouts go in the same simple-query message as `BEGIN`, via `set_config` on a validated UUID. | no (+38 µs p50 direct, +51 µs via PgBouncer) | One round trip, no escaping; spike a `RESULT.md` §3–4 |
| C5 | Every transaction sets `statement_timeout` and `idle_in_transaction_session_timeout` locally (Q4). A statement past the limit fails with `57014` → `DbError::StatementTimeout`. Today no timeout is set anywhere. | yes: a request whose query runs past the limit fails instead of hanging | Agent guide rule 8; sqlx sends no cancel when a future is dropped (spike a §5.4) |
| C6 | The explicit predicate is mandatory and central (R9): sea-query builders get it from `TenantTx::tenant_predicate`, static SQL through `TenantConn` must include it, and a test double runs repository tests with RLS bypassed so only the predicate isolates (§6). A CI rule fails the build when `AssertSqlSafe`, `set_config`, `app.current_tenant_id` or `SET ROLE` appear outside `kn-db`. | no (an index condition instead of a scan: 1.4 ms vs 6.6 ms at 10k rows) | Spike a §5.1, §5.3 |
| C7 | `TenantTx` carries the tenant's data schema. Resolving a user-collection table never falls back to `public`. Today it does when no slug is bound (`PhysicalTableStorageAdapter.java:764-765`). | no | Another unbound path, closed by type |
| C8 | **A new database.** Kelta Next never reads, writes or adopts today's database or tables. Tenants arrive one at a time through `kn-migrate-from-kelta` (export → convert → import, ROADMAP Phase 7); today's Kelta keeps its own database until its last tenant moves. No Flyway history is read or written, and no in-place ownership change is needed. | Operators: yes (two databases while both stacks run) | Craig, 2026-11-01; ROADMAP "Cutover = per-tenant migration" |
| C9 | **Kelta Next's own schema.** Table and column names, types and shapes are designed per slice under the conventions above; today's schema is a reference for what data exists, not a target. Each slice that adds a table records its mapping from today's tables in its spec, which is what the converter implements. Tables arrive with the slice that first uses them; a feature that is `later` in the inventory gets no table. | Only to SQL probes and tenants with direct database logins (their SQL is ported when they move, Q3) | Craig, 2026-11-01: fix the prior design, build only what is used |
| C10 | `uuid` ids everywhere, UUIDv7 from the application. Today ids are `varchar(36)`, some are not UUIDs (`'system'` tenant and user rows, `email_template.tenant_id = 'system'`, the malformed group id `00000000-0000-0000-0000-00000000-000` at `MIG/V1__baseline.sql:3711`), and the ids of seeded rows are fixed literals. The converter maps every source id; non-UUID ids get new ids. | no (ids in URLs stay UUID strings) | Typed ids; spike l's question (convert `varchar(36)` in place) no longer arises |
| C11 | Children carry `tenant_id` and reference their parent by composite foreign key. Today the tables without `tenant_id` each get a parent-`EXISTS` policy (`MIG/V202__rls_tenant_less_child_tables.sql:38-98`), and `kelta_migrations` carries a denormalised `tenant_id` with a binding default (`:104-148`). | no (a cross-tenant child insert fails with `23503` instead of `42501`) | One policy form; isolation enforced by keys, not per-row subqueries |
| C12 | No shared rows, no system tenant in the storage layer. Tenant tables hold only their tenant's rows; package content is installed per tenant (slice 03); platform data lives in platform tables behind `PlatformTx`. Today system `collection` / `field` rows and `'system'` email templates are shared by a `FOR SELECT` policy (`MIG/V200__rls_system_rows_readable.sql:24-36`, `MIG/V205__email_template_system_rows_readable.sql:12-14`) and the system tenant `00000000-0000-0000-0000-000000000001` owns them. | no | One rule for every tenant row; no special-cased tenant (agent guide rule 0) |
| C13 | sqlx migrations per repo with their own history table (`_kn_migrations_core`, Q5); kn numbering starts at `0001`. | Operators: yes | ROADMAP library picks |
| C14 | No seed rows copied from today's baseline. A slice seeds only what Kelta Next needs, through its migration or its metadata package (slice 03); the bootstrap admin comes from slice 09a. Today's seeds include environment rows (OIDC providers with hostnames, `MIG/V1__baseline.sql:3242-3244`; the admin user, `:3306`) and a `platform_instance` id frozen into the baseline (`:3299`). | yes: a fresh install has no admin until slice 09a's bootstrap runs | Agent guide rule 0; reference bug (shared "unique" id) |
| C15 | `kn-core migrate` is a subcommand that needs only the `DATABASE_*` values. Compose runs it as a one-shot service that `serve` depends on with `condition: service_completed_successfully`; Kubernetes runs it as the PreSync Job. Today it is a Spring profile that also needs every worker secret (`homelab-argo/emf/worker-migrate-job.yaml:29-31`). | Operators: yes | One schema writer; least secrets |
| C16 | `serve` checks the schema at startup and stays not ready while any embedded migration is missing; it never migrates. A newer schema is accepted (R19). | Operators: yes | Slice 01 readiness model |
| C17 | Ownership. `kn_platform` owns the database, `public` and every kn table; the app role is `NOINHERIT` and gets DML by grant, so outside a `PlatformTx` it cannot alter a table, drop a policy or disable RLS. Today one role owns everything (`kelta-test-harness/src/test/java/io/kelta/testharness/KeltaStack.java:100-117`). | no | Defence in depth; spike a §5.2 |
| C18 | Roles are provisioned outside migrations (CNPG managed roles, a compose init script), never by a migration. `migrate` verifies the role shape first and refuses a superuser or BYPASSRLS app role. | Operators: yes (a stack that connects as `postgres` refuses to migrate) | A superuser app role silently voids RLS |
| C19 | Concurrent `migrate` runs serialize on a Postgres advisory lock (sqlx `locking: true`); the second run waits, then finds nothing to do. | no | Two syncs or a manual run must not race |
| C20 | Each migration runs in its own transaction. One that cannot (`CREATE INDEX CONCURRENTLY`) carries sqlx's `-- no-transaction` marker and must be idempotent. A partially applied migration leaves the history dirty, and every later run refuses until an operator fixes it. | Operators: yes | sqlx semantics, stated so nobody relies on Flyway habits |
| C21 | A transaction open longer than 30 s logs a warning with the code location that began it. Replaces Hikari leak detection (`kelta-worker/src/main/resources/application.yml:24`). | no | Same signal, transaction-shaped |
| C22 | Seed rows and package installs are written only by `migrate`, never on `serve` start. Today `SystemCollectionSeeder` also runs on every worker start (`kelta-worker/src/main/java/io/kelta/worker/config/SystemCollectionSeederConfig.java:24-42`). | no | N replicas writing at boot race each other; one writer |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Today's schema as a baseline (`MIG/V1__baseline.sql`, 105 tables) and its seed rows | New database and own schema (C8, C9, C14) | — |
| Flyway: history, `baseline-on-migrate`, the `*:missing` flatten reconciliation, `flyway repair` | sqlx history from `0001` (C13); R19 kept with `ignore_missing` | `kelta-worker/src/main/resources/application-migrate.yml:5-8`; `MIG/README.md` |
| Shared-system-row policies (`system_rows_read`) and the system tenant as row owner | No shared rows (C12) | `MIG/V200__rls_system_rows_readable.sql`; `MIG/V205__email_template_system_rows_readable.sql` |
| Parent-`EXISTS` child policies and the `kelta_migrations` binding default | Children carry `tenant_id` (C11) | `MIG/V202__rls_tenant_less_child_tables.sql` |
| `runAsPlatform` / `callAsPlatform` | Already removed upstream: they bound `"__platform__"` and returned zero rows | `TenantContext.java:16-35` |
| `TenantAwareDataSource`, its commit-on-close proxy, `TenantAwareDataSourcePostProcessor` | `TenantTx` / `PlatformTx` replace them (C1, C3) | `TenantAwareDataSource.java:29-230` |
| `connection-init-sql: SET app.current_tenant_id = ''` and the role default `ALTER ROLE … SET app.current_tenant_id = ''` | The empty binding is the fail-open value (C2) | `kelta-auth/src/main/resources/application.yml:28`; `.claude/docs/playbooks.md:458-500` |
| `admin_bypass` policies | Replaced by the platform role (C2) | `MIG/V1__baseline.sql:8169` (one of 66) |
| The `RequestAuthentication.PLATFORM_SCOPED` exception to the fail-closed guard | The type decides; a platform-scoped request opens a `PlatformTx` | `TenantAwareDataSource.java:146-166` |
| The `app.platform_scope` marker policy | Spike a's second option; role split chosen (Q1) | spike a `RESULT.md` §5.2 |
| `MigrateShutdownRunner` (`System.exit(0)`) | `migrate` returns from `main` | `MigrateShutdownRunner.java:9-23` |
| `BaselineIdentityProviderReconciler` | It repairs an environment-specific issuer in a seeded row; kn seeds no such row | `kelta-worker/src/main/java/io/kelta/worker/runner/BaselineIdentityProviderReconciler.java:24-80` |
| `emf_migrations` legacy table | "No code in this repo writes it" | `MIG/V202__rls_tenant_less_child_tables.sql:27-29` |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

**Decided 2026-11-01** (Craig, review of the first draft): a new database and per-tenant
migration; Kelta Next's own schema, breaking changes allowed; features with no use are not
built until a tenant needs them. This closes the first draft's Q3 (in-place ownership), Q9
(reference migrations after the SHA), Q10 (copy the seeds), Q11 (the malformed group id) and
Q12 (`varchar(36)` ids). The first draft's Q2, Q5–Q7 and Q13 carry over below unchanged.

**Accepted 2026-11-01:** Craig accepted every recommendation below (Q1–Q16) as written. The
Q14 fix was already on today's main (kelta-io/kelta#2118); Q13's inventory edits landed with the review;
Q15's rewrite of the acceptance drafts and Q16's revisions of specs 03–05 follow in their own
PRs.

- **Q1. Role split or marker policy?** Both passed spike a. *Recommendation:* role split (C2):
  one policy per table, so even an RLS-only read uses the index, and the empty binding reads
  nothing. Cost: a superuser provisioning step (C18) and grants (C17).
- **Q2. How does the app role reach the platform role?** *Recommendation:* the `NOINHERIT` role
  attribute plus `GRANT kn_platform TO <app role>`. It works on PostgreSQL 15 and 18. On 16+
  `GRANT … WITH INHERIT FALSE` is equivalent but does not exist on 15.
- **Q3. Per-tenant database logins (pinned roles).** In use: today's `tenant_db_role` has 13
  rows across 12 tenants (inventory usage). *Recommendation:* keep `tenant_db_role`,
  `kn_pinned_tenant()` and the pin in the policy form now, because adding the pin to every
  policy later means rewriting every policy. Provisioning those logins (the app role is
  `NOCREATEROLE`) is a narrow platform-privileged path designed with the feature that creates
  them. The converter moves each tenant's logins; the tenant's own SQL against them is ported
  when the tenant moves, like any client of a changed API.
- **Q4. Timeout defaults.** *Recommendation:* tenant transactions `statement_timeout` 30 s,
  platform 120 s, both `idle_in_transaction_session_timeout` 60 s; `migrate` no statement
  timeout and `lock_timeout` 10 s. All become settings in slice 04 (scope platform → tier →
  tenant for the tenant value), so `kn-db` reads the transaction timeouts at every `BEGIN` from
  a `TxTimeouts` provider whose default is these values.
- **Q5. History table name.** *Recommendation:* `_kn_migrations_<repo>` (`_kn_migrations_core`
  here), set with `Migrator::dangerous_set_table_name`.
- **Q6. Static SQL across crates.** *Recommendation:* spike a's `TenantConn<'_>`:
  `TenantTx::conn()` returns an `Executor` newtype that forwards statements only, plus the CI
  grep rule (C6) and the RLS-off test double (§6). Repositories may live in any kn-core crate.
- **Q7. Tables arrive with their slice.** *Recommendation:* `0001` creates `tenant`,
  `tenant_db_role` and `kn_pinned_tenant()` (the `tenant` policy calls the function). `tenant`
  has only the columns `TenantScope` needs (`id`, `slug`, `data_schema`, `created_at`,
  `updated_at`); slice 03 adds `status` and its lifecycle values (spec 03, Tables), and later
  slices add the rest. Slices 03–08 each add their tables in their own
  migrations. In the all-in-one binary `kn migrate` runs core's migrator first, then each
  module's, in dependency order; module migrations may reference core tables, never the reverse.
- **Q8. Children carry `tenant_id` with composite foreign keys (C11).** *Recommendation:* yes.
  Cost: one extra `uuid` column and a `UNIQUE (tenant_id, id)` index per parent. Gain: one policy
  form, no per-row `EXISTS`, and a cross-tenant child is impossible even under `PlatformTx`.
- **Q9. No shared rows and no system tenant (C12).** *Recommendation:* yes. Every tenant gets
  its own copy of package content (slice 03 already installs collections per tenant, its C3);
  platform-wide data is a platform table. Whether an operator tenant exists for platform admins
  is slice 06's question, and if it does it is an ordinary tenant.
- **Q10. Per-tenant data schema name.** Today it is the tenant slug
  (`PhysicalTableStorageAdapter.java:674-678`), so renaming a slug means renaming a schema.
  *Recommendation:* derive it from the slug, which never changes (`t_` + the slug with hyphens as
  underscores; a name over 63 characters keeps 54 and ends `_` + 8 hex digits of the slug's md5);
  slice 07 confirms. (changed by migration `0210`, 2026-12-15: it was `t_` and the id's 32 hex digits, which no one reading the database could tell apart)
- **Q11. Deleting a tenant.** *Recommendation:* tenant foreign keys are `ON DELETE RESTRICT`;
  deleting a tenant is an explicit platform job (slice 06 or later) that deletes table by table
  and drops the data schema, so a stray `DELETE FROM tenant` cannot cascade through every table.
- **Q12. Error mapping.** `57014`, pool-acquire timeout, `42501` and `23503` need envelope
  codes. *Recommendation:* slice 08 decides, against the reference error catalog; `kn-db` only
  returns distinct `DbError` variants.
- **Q13. Inventory rows.** *Recommendation:*
  - `core.storage.rls`: drop `harness:TenantIsolationScenarioTest#*` (four of its seven cases are
    edge behaviors, `TenantIsolationScenarioTest.java:73-172`; they move to
    `edge.tenant-resolution` / `edge.jwt-auth`), drop `harness:*#rlsIsolatesTenants` (module
    tables, Phase 6) and `harness:ChildResourceScopingScenarioTest#…` (HTTP, slice 08); list this
    spec's tests (§6). Notes: "new database; pin kept; children carry `tenant_id`".
  - `core.storage.migrate-job`: rename to "Migrate job" (no Flyway baseline); tests become the
    `migrate-job.sh` draft; the upgrade scripts stay on `platform-ops.upgrade-check`; it owns
    `table:_kn_migrations_core`.
- **Q14. Fixes worth landing in today's Kelta** (generic bug fixes, allowed while it serves
  tenants that have not moved). With 13 pinned roles in prod, the unpinned policies on
  `notification` (`MIG/V214__notification.sql:30-42`) and `module_event_dead_letter`
  (`MIG/V222__module_event_dead_letter.sql:40-52`) let a pinned role that has `SELECT` there set
  the binding to `''` and read every tenant. *Recommendation:* fix it upstream now, with
  `RowLevelSecurityIntegrationTest` extended to every policy. The frozen `platform_instance` id
  matters only for new installs of today's Kelta; leave it. *Done before the review:*
  kelta-io/kelta#2118 (`V224__rls_pin_late_policies.sql`, merged 2026-10-31, after the reference
  SHA) re-pins every policy created after V201 and extends the integration test to every policy.
- **Q15. Where the tests run.** Nothing here is the external contract (ROADMAP Guiding rule 1),
  so no test is `@contract` and none has to pass on today's Kelta. *Recommendation:* internal
  rules are kn-sdk-rust / kn-core integration tests on `sqlx::test` databases; the SQL probes
  and compose runs become a Kelta Next suite in `acceptance/platform/` (untagged tests in
  `platform/` and the other reference folders test today's Kelta). The drafts in
  `acceptance-drafts/p1-02/` were written for the first draft (today's tables, shared rows,
  parent-`EXISTS` children) and were rewritten against this spec (kelta-io/kn-dev#17).
- **Q16. Knock-on for the draft specs 03–05.** They were written on the first draft's baseline.
  *Recommendation:* each is revised before its review:
  - 03: no system tenant (its R33) and no shared system rows; its `record_version` and
    `module_provisioned_resource` tables are its own migration, not `0001`; the seven profiles
    are package content, not `0003` seed rows (its Q2); `uuid` and `reference` field storage is
    `uuid`, not `VARCHAR(36)`.
  - 04: platform and tier values are platform tables, not system-tenant rows (its Q1 and the
    shared-row policy at lines 86 and 141); id columns are `uuid`; its migration number follows
    whatever slice 03 takes.
  - 05: its outbox tables follow the conventions (tenant table or platform table, `uuid` ids).

## 6. Test map

No `@contract` tests (Q15). Internal tests run on `sqlx::test` databases provisioned with the
role contract, directly and through PgBouncer in transaction mode (spike a's harness). CI's
`postgres: true` (kn-dev `rust-ci.yml`) starts both, creates `kn_platform` and exports
`DATABASE_URL` as the superuser, because `sqlx::test` creates a database per test and the
pinned-role and C18 tests create roles. `kn_db::testing` then gives each test database the rest
of the contract: owner `kn_platform` and its own `NOINHERIT` app role, which every statement
under test runs as. The
**RLS-off test double** (`kn_db::testing::predicate_only_tx`) opens a tenant-bound transaction
as `kn_platform`, so RLS does not apply and only the explicit predicate isolates; every
repository test in kn-core runs once normally and once under it. kn-db's own integration tests
create a tenant table and a child table that follow the conventions, inside the test database.

| Rule | Test | Where |
|---|---|---|
| R1 | `kn_db::testing::check_catalog` on kn-core's migrated schema (`kn_core::schema::tests::catalog_follows_conventions`) | kn-core integration |
| R1 | `kn_db::tests::check_catalog_names_every_violation` (a table without `FORCE`, a tenant table without the policy, a platform table with a policy, a `varchar(36)` id, a child FK that is not composite; an exception that waives a key, one with no reason, one that waives nothing) | kn-sdk-rust integration |
| R1 | `schema-conventions.sh › tenant is self-scoped by one tenant_isolation policy that reads the pin`, `› every tenant table has RLS forced and one tenant_isolation policy that reads the pin`, `› every platform table has RLS forced and no policy` (the stack's composed schema, after every migrator) | `acceptance/platform/` |
| R2 | `kn_db::tests::bound_read_returns_only_own_rows` | kn-sdk-rust integration |
| R2 | `rls-isolation.sh › bound to A, reads return only A` | `acceptance/platform/` (Kelta Next suite, Q15) |
| R3 | `kn_db::tests::cross_tenant_update_delete_affect_zero_rows`, `::cross_tenant_insert_fails_42501` | kn-sdk-rust integration |
| R4 | `kn_db::tests::child_of_other_tenants_parent_fails_23503` (also under `PlatformTx`) | kn-sdk-rust integration |
| R5 | `kn_db::tests::binding_cleared_after_commit_rollback_drop_panic_cancel` (direct and PgBouncer) | kn-sdk-rust integration (from spike a `src/db_tests.rs`) |
| R6 | `kn_db` trybuild fixtures: raw connection, `sqlx::Transaction` or `PlatformTx` passed where a `TenantTx` is required do not compile | kn-sdk-rust compile-fail (spike a `tests/ui`) |
| R7 | `kn_db::tests::unbound_statement_reads_zero_rows_on_recycled_connection`, `::non_uuid_binding_errors` | kn-sdk-rust integration |
| R7 | `kn_db::tests::tenant_id_refuses_nil_empty_and_non_uuid` + trybuild `TenantId::default()` / `"".into()` | kn-sdk-rust unit + compile-fail |
| R8 | `kn_db::tests::platform_tx_sees_every_tenant` | kn-sdk-rust integration |
| R9 | `kn_db::tests::tenant_predicate_shapes` (rendered SQL for each `TableTenancy`) | kn-sdk-rust unit |
| R9 | every kn-core repository test under `predicate_only_tx` (by-id read, update and delete of B's row return nothing). Slice 02 has no repository; the first is slice 06's tenant registry. The double itself: `kn_db::tests::predicate_only_tx_isolates_by_the_predicate_alone` | kn-core integration (from slice 06); kn-sdk-rust integration |
| R10 | `kn_db::tests::pinned_role_sees_only_its_tenant` (no, empty and foreign binding), `::pinned_role_cannot_read_platform_tables`; `kn_core::schema::tests::pinned_login_sees_only_its_tenant` (core's own `kn_pinned_tenant()`, which reads `tenant_db_role` the app role cannot); `rls-pinned.sh › pinned role sees only its tenant with no, empty or foreign binding`, `› pinned role reads nothing from tenant_db_role or any platform table`, `› kn_pinned_tenant() is SECURITY DEFINER, STABLE, …` (the pin function's shape) | kn-sdk-rust integration; kn-core integration; `acceptance/platform/` |
| R11 | `kn_core::migrate::tests::refuses_superuser_and_bypassrls_app_role`; `rls-isolation.sh › every service session is the app role` | kn-core integration; `acceptance/platform/` |
| R12 | `kn_db::tests::default_pool_options` | kn-sdk-rust unit |
| R13 | `kn_core::cli::tests::serve_never_runs_the_migrator`; kn-dev `compose.yaml` (`kn` depends on `kn-migrate` with `service_completed_successfully`); kn `tests/process.rs › serve_names_kn_migrate_until_migrated` | kn-core unit; kn-dev review; kn integration |
| R14 | kn-core `tests/process.rs › binds_no_listener`, `› migrate_exits_0_and_a_second_run_changes_nothing`; `migrate-job.sh › migrate exits 0` | kn-core integration (the real binary); `acceptance/platform/` |
| R15 | `kn_core::migrate::tests::step_collects_all_failures_then_fails`, kn-core `tests/process.rs › migrate_failure_exits_1`, `kn_db::tests::migrate_steps_run_in_order_and_collect_failures`; `migrate-job.sh › bad database password exits non-zero` | kn-core unit and integration; kn-sdk-rust integration; `acceptance/platform/` |
| R16 | `kn_core::migrate::tests::empty_database_migrates_to_head` (second run applies nothing), kn `tests/process.rs › migrate_needs_only_database_values_and_reaches_head`; `migrate-job.sh › second run adds no history rows and leaves the schema unchanged` | kn-core integration; kn integration; `acceptance/platform/` |
| R17 | `kn_core::migrate::tests::tampered_checksum_fails` | kn-core integration |
| R18 | `kn_core::schema::tests::dollar_brace_survives_migration` | kn-core integration |
| R19 | `kn_core::migrate::tests::unknown_applied_version_is_accepted` | kn-core integration |
| R20 | `migrate-job.sh › rows written before migrate survive it`; the release-to-release upgrade check once kn has a second release | `acceptance/platform/` |
| C1 | spike a's 10 trybuild compile-fail fixtures, carried over | kn-sdk-rust compile-fail |
| C2 | `kn_db::tests::empty_binding_reads_and_writes_nothing`; `kn_core::schema::tests::no_admin_bypass_policy` | kn-sdk-rust integration; kn-core integration |
| C3 | `kn_db::tests::platform_tx_leaves_no_session_state` | kn-sdk-rust integration |
| C4 | `kn_db::tests::begin_is_one_message` (counts protocol messages with a proxy) | kn-sdk-rust integration |
| C5 | `kn_db::tests::statement_timeout_cancels_and_frees_connection` (`pg_sleep` past the limit → `StatementTimeout`; next acquire is immediate); `kn_db::tests::timeouts_are_read_at_every_begin` (a provider whose values change between transactions and differ per tenant) | kn-sdk-rust integration |
| C6 | `kn_db::tests::predicate_gives_index_scan` (EXPLAIN) + the SQL guard in the template's `Wiring` job, self-tested by `ci-template-selftest.yml` | kn-sdk-rust integration; kn-dev CI |
| C7 | `kn_db::tests::user_table_ref_needs_tenant_scope` (trybuild: no schema-less resolver exists) | kn-sdk-rust compile-fail |
| C8 | `kn_core::migrate::tests::empty_database_migrates_to_head` (a new, empty database provisioned by the role contract reaches head in one run) | kn-core integration |
| C9 | `kn_core::schema::tests::core_tables_are_exactly` (snapshot of the table list; a new table updates it in the PR that adds it) | kn-core integration (insta) |
| C10 | R1's catalog check (every id column is `uuid`); `schema-conventions.sh › every id column is uuid with no default` | kn-core integration; `acceptance/platform/` |
| C11 | R4's test | — |
| C12 | R1's catalog check (no policy other than `tenant_isolation`; platform tables have none); `schema-conventions.sh › every tenant table …`, `› every platform table …` | kn-core integration; `acceptance/platform/` |
| C13 | `kn_db::tests::app_role_cannot_write_any_history_table` (a module history created after core's default privileges: no app-role privilege, INSERT `42501`, a rerun revokes a re-grant); `migrate-job.sh › history recorded in _kn_migrations_core` | kn-sdk-rust integration; `acceptance/platform/` |
| C14 | `kn_core::schema::tests::fresh_install_has_no_seed_rows` (slice 02 seeds nothing; later slices replace this with their own seed test) | kn-core integration |
| C15 | `kn_core::migrate::tests::needs_only_database_values`; kn `tests/process.rs › migrate_needs_only_database_values_and_reaches_head` (only `DATABASE_URL` set) | kn-core unit; kn integration |
| C16 | `kn_core::startup::tests::schema_behind_keeps_process_not_ready`, `::newer_schema_is_ready`; kn `tests/process.rs › serve_names_kn_migrate_until_migrated` (503 and "run `kn migrate`" until it runs, then 200) | kn-core integration; kn integration |
| C17 | `kn_core::schema::tests::app_role_has_dml_only` (cannot `ALTER`, `DROP POLICY` or `DISABLE ROW LEVEL SECURITY`; DML on `tenant` only, nothing on `tenant_db_role`) | kn-core integration |
| C18 | `kn_core::migrate::tests::refuses_superuser_and_bypassrls_app_role`, `kn_db::tests::migrate_checks_the_role_contract` (superuser, not a member of `kn_platform`, `INHERIT`) | kn-core integration; kn-sdk-rust integration |
| C19 | `kn_db::tests::concurrent_migrate_runs_apply_once`; `migrate-job.sh › two concurrent runs both succeed with no duplicate history` | kn-sdk-rust integration; `acceptance/platform/` |
| C20 | `kn_core::migrate::tests::dirty_history_refuses` | kn-core integration |
| C21 | `kn_db::tests::long_transaction_logs_warning` (paused clock) | kn-sdk-rust unit |
| C22 | `kn_core::cli::tests::serve_writes_nothing` | kn-core integration |

Totals: 20 rules, 22 changes.

Also built, beyond the map: `kn_db::tests::migrate_applies_as_platform_then_schema_is_current`
(objects owned by `kn_platform`, history table RLS forced); kn-core `tests/process.rs ›
sigterm_drains_then_exits_0` on a migrated database; kn
`tests/listeners.rs › every_listener_reports_process_readiness` and
`tests::migrations_start_with_core_and_name_each_repo_once`.

## 7. Contracts touched

- No `kn-protocol` files: nothing here crosses an HTTP or NATS boundary.
- Database contract, owned by kn-core and recorded in kn-core `docs/schema.md`: the schema
  conventions, the role contract, the policy contract, the history table name and the
  post-migrate step list. Module repos follow it (their migrations run as `kn_platform`,
  inherit the default privileges and pass `check_catalog`).
- Rust API in kn-sdk-rust v0.3.0: `kn_db::{Db, DbOptions, Timeouts, TxTimeouts, TenantId,
  TenantScope, SchemaName, TenantTx, PlatformTx, TenantConn, PlatformConn, TableTenancy,
  Predicate, UserTable, DbError, migrate, testing}` (`testing::{Exception, Convention,
  history_exceptions}`); `kn_config::DatabaseBootstrap` (what `migrate` reads);
  `kn_service::serve` takes a fallible `FnOnce(&Bootstrap) -> Result<Vec<Service>, BoxError>`,
  since a service now builds a pool. Rustdoc and `cargo-semver-checks` (minor bump before 1.0;
  v0.2.0 had the first `Step` and `check_catalog` shapes).
- Rust API in kn-core v0.3.0: `kn_core::service(&Bootstrap, migrate_command)`,
  `kn_core::schema::{migrations, MIGRATE_COMMAND}`, `kn_core::migrate::{steps, main}`.
- kn-dev's dev stack `compose.yaml` (new): Postgres with the role init script
  (`compose/postgres/10-kelta-next.sh`), the `kn-migrate` one-shot service and `kn` serve after
  it, built from `kn/Dockerfile`.

## 8. Docs to update

- kn-sdk-rust `CLAUDE.md` / `kn-db` README: the API contract, the two `BEGIN` messages, the
  schema conventions and `check_catalog`, the CI grep rule, the RLS-off test double.
- kn-core `CLAUDE.md`: how to add a migration (head + 1, own transaction, never edit an applied
  file, follow the conventions), how to add a post-migrate step, which `TableTenancy` a new
  table needs, and the pitfall "no statement outside a `TenantTx`/`PlatformTx`".
- kn-core `docs/schema.md`: the conventions, the role and policy contracts, the table list.
- kn-dev `CLAUDE.md`: the compose `kn-migrate` service and the role init script.
- homelab-argo `kelta-next/`: a new CNPG database owned by `kn_platform`, managed roles
  (`kn_platform` NOLOGIN BYPASSRLS, the app role NOINHERIT), the PreSync migrate Job with only
  the database secret.
- `specs/p1/README.md`: slice 02 title and status.
- `inventory/features.yaml`: `core.storage.rls` and `core.storage.migrate-job` (Q13; done at
  review, except the row status, which turns green when this slice's tests pass).
- `acceptance-drafts/p1-02/`: rewritten against this spec (Q15).
- This status line.

## 9. Amendments from later specs

Spec 02 is built. These amendments come from later slice specs; the slice that names each one
builds it in `kn-db` and updates this spec's contracts in its build PR.

| From | Amendment | Built by |
|---|---|---|
| [Spec 07](07-collections-fields.md) Q4 | **DDL session.** `TenantTx::ddl(&mut self, lock_timeout) -> Result<DdlSession<'_>>`: sets `lock_timeout`, `SET LOCAL ROLE kn_platform`, takes the per-tenant advisory lock; `finish()` runs `SET LOCAL ROLE NONE`; dropping it unfinished poisons the transaction. Only `catalog()` and `apply(&DdlOp)` over a closed `DdlOp` enum, every statement rendered by `kn-db`, every identifier validated, only the transaction's own data schema (plus a `public` table as a reference target). No DML, no free SQL; `SET ROLE` stays inside `kn-db`, so C6's guard is unchanged. A trybuild test proves no other path elevates. | slice 07: built, kn-sdk-rust #10 `v0.8.0` (plus `DdlOp::AddSystemColumn` and `AddKey` for reconcile) |
| Spec 07 Q7 | **`check_catalog` takes a schema list**, so a data schema is checked against conventions 1–6; user tables keep the collection name as the table name (a convention-7 `Exception` citing spec 07). | slice 07: built, kn-sdk-rust #10 `v0.8.0`; kn-core `user_table_passes_check_catalog` |
| Spec 07 Q8 | **Convention 2 widened:** every tenant table has `UNIQUE (tenant_id, id)`, not only referenced ones, because a user field may reference any system collection except `tenants`. | slice 03 (its tables), slice 07 (user tables): built, kn-sdk-rust #10 (`check_catalog` enforces it), kn-core #10 (`tk_<t>` on every user table) |
| Spec 07 Q9 | **Migrate contract step 5:** a step may open one `TenantTx` per tenant (agent guide rule 4) as well as `PlatformTx`s; every report line carries `step`. | slice 03 (`step`), slice 07 (reconcile): built, kn-core #10 (`reconcile-collection-tables`, one `TenantTx` per tenant) |
| [Spec 08](08-record-crud.md) X10.1 | **`DbError` variants:** unique violation (`23505`) and foreign-key refusal (`23503`), each with its constraint name; deadlock (`40P01`); serialization failure (`40001`); undefined column (`42703`); undefined table (`42P01`); one variant for the data errors a list query must never cause (`22P02`, `22007`, `22008`, `42883`). | slice 08: built, kn-sdk-rust #13 `v0.10.0`; kn-core `core_query::constraint` maps them |
| Spec 08 X10.2 | **Read snapshot:** `Db::begin_tenant_read(&TenantScope)` begins `REPEATABLE READ READ ONLY` with the same tenant binding and timeouts as `begin_tenant`; a write in it fails in the database (`25006`). | slice 08: built, kn-sdk-rust #13 `v0.10.0` (`read_snapshot_is_repeatable_and_read_only`) |
| Spec 08 X10.3 | **Collation `C`/`C`:** `migrate` and `serve` refuse a database whose `datcollate` or `datctype` is not `C`; the compose init script, CI's `postgres: true` cluster and `scripts/test-db.sh` create `C`/`C`. | slice 08: built, kn-sdk-rust #13 `v0.10.0` (`refuses_a_database_with_another_collation`), kn-dev #40 (compose) and #55 (CI). The CNPG database resource follows when Kelta Next is deployed |
| Spec 08 X10.4 | **`PlatformTx::create_scope(TenantId)`** binds `tenant_id` for `INSERT`s into that tenant's tables; no `tenant_predicate`, no `user_table`, so no update, delete or user-table write goes through it. | slice 08: built, kn-sdk-rust #13 `v0.10.0` (trybuild `create_scope_cannot_update_or_delete`) |
