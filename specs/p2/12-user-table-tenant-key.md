# P2.12 — User tables without the tenant foreign key

> **Delivery update (2026-11-02):** Implementation merged and included by later kn source pins (kn-dev#164/#170). The older distribution core pin and the unrun p2/12 stack acceptance case remain.
>
> **Status:** ✅ Built (2026-11-02), not yet through a gate. Merged: kelta-io/kn-sdk-rust#24 and
> #26 (kn-db, tagged `v0.15.0`), kelta-io/kn-core#47 (first in tag `v0.24.1`). Included by later
> `kn` source pins; not yet in the older `distribution.yaml` core pin.
> `acceptance/platform/user-tables.sh`'s p2/12 case needs a stack with this kn-core and has not
> run yet (§9 → Follow-ups 1). §9 lists the implementer's calls.
> Not a security slice (README → Security slices). It changes kn-db's user-table template and the
> catalog check; the DDL session's closed set of operations (agent guide rule 4) is unchanged.
> **Repos:** kn-sdk-rust (`kn-db`), kn-core (`core-storage`, `core-query`, docs); tests in kn-dev
> `acceptance/platform/user-tables.sh` · **Extractor session:** subagent of the kn-dev orchestrator
> session, 2026-11-02 · **Implementer session:** subagent of the kn-dev orchestrator session,
> 2026-11-02
> **Reference:** none. Today's Kelta has no per-tenant data schema; this slice changes Kelta Next's
> own storage contract (spec p1/07 → Storage contract) at kn-core `e3d25b9` and kn-sdk-rust
> `b5d4fb2`.

"Spec p1/NN" is a Phase 1 spec in `specs/p1/`; "README" is `specs/p2/README.md`.

## 1. Scope

Inventory rows: none (README → Carried from Phase 1: spec p1/07 §9 item 18).

Every user table (a collection's table in the tenant's data schema `t_<hex>`) carries
`fk_<t>_tenant`: `FOREIGN KEY (tenant_id) REFERENCES public.tenant (id) ON DELETE RESTRICT`
(spec p1/07 → Storage contract items 3 and 9). Dropping a table that has a foreign key needs
`ACCESS EXCLUSIVE` on the referenced table, here `public.tenant`. Every write of every tenant
holds `ROW SHARE` on `public.tenant` until it commits (each insert into a tenant table checks its
own tenant foreign key with `FOR KEY SHARE`; outbox and history rows are among them). So a
collection delete in one tenant waits for every open write in every tenant, and while it waits
in the lock queue every new write in every tenant waits behind it, for up to
`metadata.ddl.lock-timeout-ms` (5 s), and then answers `503 SCHEMA_BUSY`. Spec p1/07 §9 item 18
removed the deadlock this caused, but left the wait. The extractor reproduced it on PostgreSQL 15:
`DROP TABLE` of a table with a tenant foreign key times out while another transaction holds a
`FOR KEY SHARE` lock on a `tenant` row; the same drop without the key does not wait.

This slice removes `fk_<t>_tenant` from user tables, in the DDL template and, through reconcile,
from existing tables, and puts a constant `CHECK` in its place, so the database still refuses a
row of another tenant. After it, a collection's `DDL` locks only that tenant's tables (and, for a
reference to a system collection, that system table: → Not changed). No gate suite moves: the
slice changes no HTTP answer. `acceptance/platform/user-tables.sh` checks the new table shape.

### Storage contract (amends spec p1/07 → Storage contract items 3 and 9)

1. **No tenant foreign key on a user table.** The `CREATE TABLE` template keeps `id`,
   `tenant_id`, the audit columns, `pk_<t>` and `tk_<t>` (`UNIQUE (tenant_id, id)`, the target of
   composite references), and has no foreign key to `public.tenant`.
2. **`ck_<t>_tenant` pins the tenant.** In its place: `CONSTRAINT ck_<t>_tenant CHECK (tenant_id
   = '<tenant id>'::uuid)`, the tenant whose data schema holds the table (the schema name is
   `t_` plus that id's 32 hex digits, spec p1/07 item 1). The name is bounded like every other
   object name (item 9: `names::bounded`). A `CHECK` with a constant needs no lock on any other
   table, so it changes nothing about who waits for whom.
3. **Why the foreign key's jobs are still done.**
   - *A row names an existing tenant.* The data schema exists only for an existing tenant, the
     `tenant_isolation` policy's `WITH CHECK` admits only the bound tenant for the app role, and
     `ck_<t>_tenant` admits only the schema's tenant for every role, `kn_platform` included
     (stronger than the foreign key, which accepted any tenant).
   - *A tenant with data cannot be deleted by accident.* Tenant delete is not offered (spec p1/06
     → Delete; spec p1/02 Q11: a later platform job). Every tenant has rows in `public` tenant
     tables (`users`, `profile`, …) whose `ON DELETE RESTRICT` keys still refuse a delete of its
     `tenant` row. The later job drops the data schema as one of its steps.
   - *A reference stays inside the tenant.* The composite reference keys `fk_<t>_<c>`
     (`(tenant_id, <column>) → <target> (tenant_id, id)`) are unchanged.
4. **Object names** (item 9): `pk_<t>`, `tk_<t>`, `ck_<t>_tenant`, `fk_<t>_<c>`, `ix_<t>_<c>`,
   `uq_<t>_<c>`; `fk_<t>_tenant` is gone.

### kn-db (kn-sdk-rust)

- `TableKey::TenantForeign` is replaced by `TableKey::TenantCheck`, rendered from the DDL
  session's own tenant (the session already knows it: `TenantTx::ddl`). `TableKey::ALL` is
  `[Primary, Tenant, TenantCheck]`. `names::tenant_foreign_key` becomes `names::tenant_check`
  (`ck_<t>_tenant`). `DdlOp` gains no operation: `AddKey { key: TenantCheck }` adds the check to
  an existing table.
- **Catalog check** (`kn_db::testing::check_catalog`, spec p1/02 convention 2): for a table in a
  tenant's data schema (any schema of the list other than `public`), convention 2 requires
  `tenant_id uuid NOT NULL`, `UNIQUE (tenant_id, id)`, **no** foreign key to `tenant`, and one
  `CHECK` that equals `tenant_id = '<the schema's tenant id>'::uuid`. A tenant foreign key there,
  a missing check, or a check naming another tenant is a violation. Tables in `public` keep
  today's rule (their foreign key to `tenant`). Spec p1/02's convention 2 says so.

### kn-core

- **Collection create**: `CREATE TABLE` from the new template (`core-storage` plan).
- **Migration** (kn-core, the next `NNNN_user_tables_drop_tenant_fk.sql`): one `DO` block drops,
  in every tenant's data schema (`tenant.data_schema`), each foreign key whose only column is
  `tenant_id` and whose referenced table is `public.tenant`. It finds them by definition
  (`pg_constraint`: `contype = 'f'`, `confrelid = 'public.tenant'::regclass`, the one column
  `tenant_id`), never by name, so a bounded (hashed) name is found too. It is platform
  infrastructure in `migrate`'s one labelled `PlatformTx` (agent guide rule 4), and it is
  idempotent (a second run finds nothing). It runs before the steps, so reconcile never sees the
  old key.
- **Reconcile** (`reconcile-collection-tables`, spec p1/07 → Reconcile contract): the template's
  keys are now `pk_<t>`, `tk_<t>` and `ck_<t>_tenant`. A missing `ck_<t>_tenant` is created with
  `AddKey` (report `action` `CREATE`, `object` `constraint ck_<t>_tenant`), one tenant per DDL
  session as today; a `ck_<t>_tenant` with another expression is `FAILED` ("differs from the
  template"), like any other key. A row that violates the new check fails that table's `ADD
  CONSTRAINT` (`23514`): the tenant is `FAILED`, its other tables are left as found, the step
  exits non-zero, as for a type mismatch. The second run creates nothing. The report line's
  contract (kn-protocol `reconcile-report-line.v1`) is unchanged.
- **Lock order**: the stage 1a hook `ddl-lock-first` (spec p1/07 §9 item 18) stays. It still
  gives definition writes one lock order, and a reference to a system collection still locks a
  shared table (→ Not changed).
- **Errors** (`core-query::constraint`): a `23514` on `ck_<t>_tenant` maps to no field and is a
  defect (`500`), like a violated `pk_<t>`: the policy refuses another tenant's row first (`42501`),
  so only a platform-role write can reach it.

### Not changed

- **A user reference to a system collection** (spec p1/07 Q8: a `LOOKUP` or `MASTER_DETAIL` to
  `users`, `profiles`, …) keeps its composite foreign key to that table in `public`. So a
  collection or field delete whose table or column holds such a key still takes `ACCESS EXCLUSIVE`
  on that system table, and adding such a field takes `SHARE ROW EXCLUSIVE` on it, which waits
  for its writers (PostgreSQL's lock table; the extractor reproduced the drop). The wait spans
  tenants, because the system table holds every tenant's rows, but only writers of that one
  table, and `metadata.ddl.lock-timeout-ms` still bounds it. Removing
  these keys would move `ON DELETE SET NULL` / `CASCADE` for a deleted user or profile into the
  write pipeline. That costs more than the wait, which nothing has measured yet (design call D2).
- Outbox, history and every `public` tenant table keep their foreign key to `tenant`.

## 2. Behavior to keep

| # | Rule | Source |
|---|---|---|
| R1 | A user table has no foreign key to `public.tenant`, both when it is created and after `migrate` reconciles a table created by an earlier release. | this spec, Storage contract 1; spec p1/07 §9 item 18 |
| R2 | A user table has exactly one `CHECK`, `ck_<t>_tenant`, equal to `tenant_id = '<schema's tenant>'::uuid`; a row with another `tenant_id` is refused by the database for every role, `kn_platform` included. | Storage contract 2, 3 |
| R3 | A collection delete (`DROP TABLE`) and a field delete (`DROP COLUMN`) in tenant A do not wait for an open write transaction of tenant B, nor for an open write of tenant A on another table, when the dropped table or column references no system collection. | §1 |
| R4 | `pk_<t>`, `tk_<t>`, the composite reference keys, the indexes, RLS and the `tenant_isolation` policy are unchanged; a reference still cannot point at another tenant's row. | spec p1/07 Storage contract 3, 7, 8 |
| R5 | `migrate` removes every existing user table's tenant foreign key (found by definition) and reconcile adds each missing `ck_<t>_tenant` as a `CREATE` item; both are idempotent; a row that violates the check fails only that tenant. | kn-core section |
| R6 | `check_catalog` refuses, in a data schema, a tenant foreign key, a missing `ck_<t>_tenant`, and a check that names another tenant; `public` tables keep the foreign-key rule. | kn-db section |
| R7 | The DDL session's closed set of operations is unchanged; only the template's third key changes. | kn-db section; agent guide rule 4 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `fk_<t>_tenant` is gone from user tables; `ck_<t>_tenant` replaces it. | No (operators reading the catalog: `user-tables.sh`) | the cross-tenant wait of §1 |
| C2 | A collection delete under platform-wide write load no longer answers `503 SCHEMA_BUSY` because of other tenants' writes. | Yes: fewer `503`s | §1 |
| C3 | The first `migrate` of the release drops the old key in every data schema and reconcile reports one `CREATE` per user table for `ck_<t>_tenant`. | Operators only (`migrate` output) | the one-time conversion of existing tables |

## 4. Not ported

Nothing: no reference behavior is involved.

## 5. Open questions

### Questions for Craig

None. The slice changes an internal storage detail and no job.

### Design calls (recommended; the reviewer may overturn)

- **D1. A constant `CHECK` replaces the foreign key** instead of nothing. It costs one constraint
  per table, needs no lock on another table, and keeps a database-level guarantee that the
  foreign key gave only weakly (any existing tenant). Without it a platform-role write could store
  another tenant's id in a tenant's data schema unnoticed.
- **D2. References to system collections keep their foreign keys** (→ Not changed). Revisit if the
  Phase 2 gate or staging shows `SCHEMA_BUSY` on such a DDL; the fix then is a pipeline-enforced
  reference for system targets, its own slice.
- **D3. A migration drops the old key; reconcile adds the check.** Dropping a key is a one-off
  conversion, so it is a migration, not a new DDL operation and a new report action (which would
  change the report line's contract and the closed set for a step that runs once). Adding the
  check is the template's job, which reconcile already does per tenant with a report. The
  migration takes `ACCESS EXCLUSIVE` on `public.tenant` for its transaction, once, at deploy
  time, as every `migrate` that alters `tenant` does.
- **D4. `ADD CONSTRAINT … CHECK` validates in place** (no `NOT VALID` then `VALIDATE`): the scan
  holds only that table's lock, and no tenant has production data before Phase 7.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R4 | `acceptance/platform/user-tables.sh › reference keys are composite with SET NULL or CASCADE` (no `fk_<t>_tenant` from p2/12), `› the tenant id is pinned by a CHECK, not a foreign key`, `› unique and reference indexes`, `› RLS is forced with one tenant_isolation policy` | Kelta Next probe (black-box: the catalog) |
| R1 | kn-sdk-rust `kn_db::ddl::tests::create_table_has_no_tenant_foreign_key` (SQL snapshot of `CreateTable` with `ck_<t>_tenant`) | kn-sdk-rust unit |
| R2 | kn-core `collections::it::a_row_of_another_tenant_is_refused_by_the_check` (an insert as `kn_platform` with another tenant's id answers `23514`) | kn-core integration |
| R3 | kn-core `collections::it::a_drop_does_not_wait_for_another_tenants_write` (tenant B holds an open insert into a `public` tenant table and into its own user table; tenant A deletes a collection and a field with `metadata.ddl.lock-timeout-ms` = 500: both commit), `::a_drop_does_not_wait_for_the_same_tenants_other_writes` | kn-core integration |
| R3 (not changed) | kn-core `collections::it::a_drop_with_a_system_reference_is_bounded_by_the_lock_timeout` (a writer of `users` holds its lock; the delete answers `503 SCHEMA_BUSY` within the timeout and the table stays) | kn-core integration |
| R5 | kn-core `collections::it::migrate_converts_old_user_tables` (tables built with the old template, one with a bounded name, in two tenants: `migrate` drops each tenant key, reconcile reports one `CREATE` of `ck_<t>_tenant` per table, a second `migrate` changes nothing), `::reconcile_fails_a_tenant_whose_rows_violate_the_check`; `acceptance/platform/reconcile.sh` unchanged | kn-core integration |
| R6 | kn-sdk-rust `kn_db::tests::check_catalog_names_every_violation` (three new data-schema cases); kn-core `collections::it::user_table_passes_check_catalog` | kn-sdk-rust and kn-core integration |
| R7 | kn-sdk-rust `kn_db::ddl::tests::table_keys_are_the_template` (`TableKey::ALL` renders `pk_`, `tk_`, `ck_<t>_tenant` with the session's tenant) | kn-sdk-rust unit |
| C1–C3 | as R1, R3, R5 | — |

## 7. Contracts touched

None. The report line (kn-protocol `schemas/metadata/reconcile-report-line.v1.schema.json`) keeps
its actions: the check is a `CREATE` item, and the old key is removed by a migration.

## 8. Docs to update

- kn-sdk-rust `CLAUDE.md` (kn-db: `TableKey`, `DdlOp`, convention 2 for data schemas).
- kn-core `docs/schema.md` (the user-table template, the conversion migration), `CLAUDE.md`.
- `specs/p1/07-collections-fields.md` Storage contract items 3 and 9, and §9 item 18's "Not
  changed" sentence (pointing here); `specs/p1/02-kn-db.md` convention 2.
- `acceptance/platform/README.md` (done with this spec).
- This status line; README's slice row.

## 9. As built

Implementer's calls (Craig was away; recorded here, the reviewer may overturn):

1. **A data schema is a schema named `t_<32 hex>`.** §1 said `check_catalog` applies the data-schema
   rule to "any schema of the list other than `public`". A module's own schema (kn-identity's
   `identity`, a module outbox's) is not public either and keeps its foreign keys to `tenant`
   (kn-outbox's `queue_tables_in_another_schema` caught it). `check_catalog` takes the tenant from
   the schema name (spec p1/07 item 1) and applies the rule only there; other schemas keep the
   `public` rule. A data schema whose name is not `t_<hex>` would therefore be checked as `public`.
2. **`ddl::render` takes the `TenantScope`** (was the `SchemaName`): the check needs the tenant,
   and a `SchemaName` alone does not carry it. `DdlSession::apply` passes its transaction's scope.
3. **The catalog carries a check's expression.** `CatalogConstraint::expression`
   (`pg_get_expr(conbin, conrelid)`) and `ddl::tenant_check_expression(tenant)` (the deparsed form
   `(tenant_id = '<uuid>'::uuid)`, pinned by kn-db's integration test) let reconcile and
   `check_catalog` compare the check without parsing SQL.
4. **The migration is `0011`** (p2/05 and p2/04 took `0009` and `0010`), and it collects its `ALTER
   TABLE … DROP CONSTRAINT` statements before running them: inside a `FOR … IN SELECT` loop over
   a query that reads `public.tenant`, PostgreSQL refuses to drop a key that references it
   ("cannot ALTER TABLE \"tenant\" because it is being used by active queries in this session").
   `migrate_converts_old_user_tables` runs the real `migrate` (history row removed) and caught it.
5. **The R3 tests use the 200 ms lock timeout** the other DDL tests use, not 500 ms. The open
   write of tenant B is a superuser transaction holding `FOR KEY SHARE` on B's `tenant` row (what
   each insert into a table with a tenant key takes), a row in B's user table and an updated row
   of `platform_user`. With the old key the same test answers `503 SCHEMA_BUSY` (checked by hand
   with `fk_<t>_tenant` restored).
6. **kn-core's reconcile names `CreateUniqueKey`/`DropUniqueKey` items** (`index uc_<t>_<h>`),
   needed to build on kn-sdk-rust `v0.12.0`+; p2/05 added the same arm.
7. **R2's test inserts as the superuser, not as `kn_platform`.** `SET ROLE` and `AssertSqlSafe`
   may appear only in kn-db (CI's SQL guard), and `run_as_platform` panics on an error. The
   superuser bypasses row-level security as `kn_platform` does, and a `CHECK` binds it too, so
   the refusal (`23514` on `ck_<t>_tenant`) covers `kn_platform` a fortiori.
8. **Releases.** kn-sdk-rust#24 merged after #21 had been tagged `v0.14.0`, so a release PR (#26)
   moved it to `v0.15.0`. kn-core#47 merged at `0.24.0` (p2/04, p2/02 and a release took
   `v0.22.0` to `v0.24.0` while it was in CI); its first tag is `v0.24.1` (with p2/40's #48).
   kn-core's `settings::it::cold_load_p99` (20 ms bound) failed once on kn-runner in #47's CI and
   in a full local run under load; it passes alone (p99 about 9 ms) and on rerun: a timing test
   that flakes on a busy runner.

### Follow-ups

1. **`user-tables.sh` on a stack.** Its p2/12 case runs once the stack is Phase 2 with p2/12 built
   (`KN_PHASE` ≥ 2, `KN_SLICES` unset or listing `p2/12`); nothing in the script needs to change.
   It has not run: no stack with kn-core `v0.24.1` existed when this slice landed. kn-core's
   `collections::it` tests check the same catalog in-process.
2. **The Phase 1 gate list and this kn-core.** With `KN_PHASE=1`, `user-tables.sh › reference
   keys are composite with SET NULL or CASCADE` still expects `fk_<t>_tenant`. A `gate.yml` run of
   `acceptance/gate/p1.yaml` against a `distribution.yaml` that pins kn-core `v0.24.1` or later
   fails that case. The Phase 2 gate list (slice 39) runs with `KN_PHASE=2`, where it passes; until
   then a Phase 1 gate rerun on a newer pin needs `KN_PHASE=2` for this probe or an exclusion.
3. **`kn` is not bumped.** kn-core `v0.24.1` builds on kn-sdk-rust `v0.15.0`; a `kn` that links it
   with kn-identity and kn-edge on an older kn-sdk-rust gets two copies of `kn_outbox`,
   `kn_service` and `kn_config` and does not build (E0308 on `QueueSchema`, `BuildInfo`,
   `ConfigErrors`; tried at kn-identity `v0.4.3`, kn-edge `v0.1.5`). When this slice landed the
   newest kn-identity (`v0.5.2`) and kn-edge (`v0.3.0`) were on kn-sdk-rust `v0.14.0`. The pin
   waits for their pin-only bumps to kn-sdk-rust `v0.15.0` (and kn-core `v0.24.1` or later), then
   one `kn` pin of all four: the Phase 2 platform bump, not this slice.
