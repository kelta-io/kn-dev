# Spike (a): dynamic SQL + `TenantTx` over Postgres RLS

**Verdict: PASS.** The RLS suite is green with no sentinel path. It is green directly against
Postgres 15.19, through PgBouncer 1.26.1 in transaction mode, and through PgBouncer with sqlx's
statement cache off. The design holds, with two required changes (§5): tenant reads must carry
an explicit `tenant_id` predicate, and the bypass policy should fail closed.

Re-run (about 2 minutes; starts and always removes `kn-spike-a-pg`, `kn-spike-a-pgb` and their network):

```bash
cd ~/GitHub/kn-dev/spikes/a-tenant-tx && ./run-suite.sh
# KN_SKIP_PGBOUNCER=1 / KN_SKIP_BENCH=1 / KN_BENCH_N=<tx per variant>
```

Outputs land in `results/`: suite logs (direct, PgBouncer, PgBouncer with no cache) and
`bench-*.md`.

Stack: rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`. Libraries: sqlx 0.9.0, sea-query
1.0.2, sea-query-sqlx 0.9.1, trybuild 1.0. Images: `postgres:15` (15.19) and
`edoburu/pgbouncer` (1.26.1), both pinned by digest in `scripts/`.

## 1. What was built (`crates/kn-db`)

| Piece | Shape |
|---|---|
| `TenantId` | Newtype over `Uuid` with a private field and no `Default` / `From`. `parse` accepts only the 36-character hyphenated form and refuses empty, nil and non-UUID input. `Display` is canonical lower case, which matters because the policy compares text. |
| `Db` | Owns the `PgPool` and never exposes it: no field, no accessor, no `Executor` impl. |
| `begin_tenant(&Db, TenantId) -> TenantTx` | The only constructor. It sends one simple-query message: `BEGIN; SELECT set_config('app.current_tenant_id', '<uuid>', true), set_config('app.platform_scope', 'off', true)`. The variant `Binding::Parameterized` sends `BEGIN`, then `set_config($1, …)`. |
| `begin_platform(&Db) -> PlatformTx` | The only constructor. It binds `''` and `platform_scope = 'on'` transaction-scoped, plus `SET LOCAL ROLE` when a platform role is configured. |
| `TenantTx` / `PlatformTx` | Private fields; no `Default`, `Clone`, `Deref` or `Executor`. The connection accessor is `pub(crate)`. |
| Tenant repo fns | `insert(&mut TenantTx, …)` and `query(&mut TenantTx, …)`. Platform fns: `create_collection(&mut PlatformTx, …)` and `platform_query(&mut PlatformTx, …)`. |
| Dynamic SQL | sea-query + sqlx. Every identifier is a validated `Ident`, rendered quoted, and every value is bound. Covers: CREATE TABLE from a runtime `CollectionDef`, RLS DDL, INSERT … RETURNING, filters (EQ, CONTAINS, IN, ISNULL), sort, LIMIT/OFFSET with the reference clamps, and COUNT. |
| RLS DDL | `ENABLE` + `FORCE` row level security. `tenant_isolation` is `FOR ALL` with an explicit `WITH CHECK` (the reference V200 shape). The bypass policy has three variants, see §5. |

## 2. What the suite covers (36 test functions + 11 trybuild fixtures = 47 checks)

Each run executes the suite three times: direct, through PgBouncer, and through PgBouncer with no cache.

**Black-box, public API only** (`tests/rls.rs`, 15 tests): every test runs against a real
database as `kn_app`. That role has no SUPERUSER and no BYPASSRLS, and it owns the tables, so
FORCE is what applies the policies to it.

- Tenant A sees only A's rows and B only B's. An unseeded tenant sees 0 rows, not all.
  Checked under both bindings × all 3 bypass policies.
- A platform tx sees every tenant through `admin_bypass` (reference and marker policies) or
  through the BYPASSRLS role (role-split policy).
- A role-split table without the role switch fails closed: the platform reads 0 rows.
- Cross-tenant work loops `begin_tenant` per tenant. There is no "run as platform" helper.
- Pool of size 1: commit, rollback or drop as A, then B sees only B. Tenant → platform →
  tenant works too.
- Early return via `?` (app error, then a NOT NULL violation in the DB) leaves no rows and no
  binding. So does a panic in a spawned task holding a `TenantTx`, and a future cancelled by a
  timeout while holding one.
- 200 concurrent transactions across 8 tenants on 8 connections never cross.
- Filters: EQ (including the reserved-word column `"user"`), case-sensitive CONTAINS, IN, empty
  IN, ISNULL true and false, AND-ed filters.
- Sort desc on BIGINT and on `createdAt`. HTTP page size 500 clamps to 200. Page 2 and the last
  partial page are right; a page past the end is empty with the total unchanged; the page
  number `i64::MAX` is capped.
- Injection:
  - Collection names (`orders"; DROP TABLE x; --` and others) and field names are refused
    before any SQL is built.
  - A field may not map onto a system column (`tenantId`, `id`, …).
  - Filter and sort names resolve against metadata, so `tenant_id` and quote-break attempts
    give `UnknownField`.
  - Value payloads (`' OR '1'='1`, an embedded `set_config('', …)`) are bound and stored
    verbatim. B is untouched.
  - An insert payload naming `tenantId`, `tenant_id` or `id` is refused, so tenant_id always
    comes from the `TenantTx`.

**White-box** (`src/db_tests.rs`, 8 tests): these inspect what the session really carries.

- Inside a tenant tx the setting is the tenant and the marker is `off`. After commit,
  rollback, drop or panic, the idle backend carries no tenant and no `on` marker. On a direct
  connection the test also checks that the backend PID is the same one (pool of 1).
- A fresh session reads NULL. After any transaction-scoped binding it reads `''` forever, and
  `DISCARD ALL` does not reset it.
- **An unbound statement fails open under the reference policy**: on a recycled session it
  reads all 5 rows of A and B. Under the marker and role-split policies it reads 0.
- FORCE is load-bearing. The catalog shows rls, force, owner = app role, and the role is
  neither superuser nor BYPASSRLS. After `NO FORCE`, an RLS-only read as A returns B's rows
  too; after FORCE is restored, it returns only A's.
- `WITH CHECK` holds against raw SQL inside a tenant tx. An INSERT or UPDATE into B fails with
  SQLSTATE 42501. An unfiltered UPDATE or DELETE touches only A's rows.
- Cancelling mid-query (`pg_sleep(2)` under a 100 ms timeout) leaves the next tx clean.
- Documentary test: a session-level `SET` outlives COMMIT and comes back after a `TenantTx`
  ends.
- Planner: under the reference policy pair, an RLS-only read is a Seq Scan even with
  `enable_seqscan = off`. With the tenant predicate, or under the role-split policy, it is an
  index scan.
- Two backend-history tests are direct-only, because PgBouncer does not pin backends.

**Compile-time proof** (`tests/ui`, trybuild; 1 pass fixture + 10 compile-fail fixtures with
snapshotted errors). These do not compile:

- a `PlatformTx` passed to a tenant fn
- a `PgConnection` or a plain `sqlx::Transaction` passed to a tenant fn
- a `TenantTx` passed to a platform fn
- a `TenantTx { tx, tenant }` literal
- `TenantTx::default()` / `PlatformTx::new()`
- `TenantTx::from(sqlx tx)`
- `.execute(&mut tenant_tx)` / `&mut *tenant_tx`
- `tx.conn()` from outside the crate
- `db.pool` / `db.raw_pool()`
- `TenantId(Uuid::nil())`, `TenantId::default()`, `Uuid.into()` or `"".into()`

**Pure unit tests** (12): identifier validation; sea-query quoting, which doubles an embedded
`"` even if validation were bypassed; snake_case parity with the reference; the exact rendered
SQL, fully parameterized; pagination clamps.

## 3. Numbers

Host: shared homelab box (32 cores, other workloads running). Each variant ran 10k sequential
transactions on one connection, interleaved in blocks of 500 after a 1k warm-up. The bench
connects to the container IP, which bypasses docker's port proxy.

**Tenant binding overhead.** The workload is `<begin>; SELECT 1; COMMIT`, compared with a plain
`BEGIN; SELECT 1; COMMIT`.

| variant | direct p50 | direct p99 | p50 over raw | PgBouncer p50 | PgBouncer p99 | p50 over raw |
|---|---|---|---|---|---|---|
| raw `BEGIN` (no binding) | 235 µs | 374 µs | — | 548 µs | 774 µs | — |
| **`begin_tenant`, pipelined** (default) | 274 µs | 431 µs | **+38 µs** | 599 µs | 784 µs | **+51 µs** |
| `begin_tenant`, parameterized | 325 µs | 465 µs | +90 µs | 700 µs | 881 µs | +152 µs |
| `begin_platform` (incl. `SET LOCAL ROLE`) | 286 µs | 490 µs | +51 µs | 599 µs | 851 µs | +51 µs |

**Whole tenant read.** One transaction: begin + bind, a page of 20, COUNT, commit. The table
holds 10k rows: 5 tenants × 2k rows.

| read | direct p50 / p99 | PgBouncer p50 / p99 |
|---|---|---|
| reference policy pair, RLS only | **6.60 / 6.85 ms** | 6.54 / 6.98 ms |
| reference policy pair + tenant predicate (`kn_db::query`) | **1.43 / 1.52 ms** | 1.21 / 1.79 ms |
| role-split policy, RLS only | 2.09 / 2.23 ms | 2.41 / 2.64 ms |
| role-split policy + tenant predicate | 1.20 / 1.24 ms | 1.50 / 1.76 ms |

How to read these:

- **Pipelined binding costs +38 µs at p50 directly and +51 µs through PgBouncer.** That is
  roughly 15 % of an empty transaction and about 3 % of a real page read. It adds no round
  trip. Parameterized binding costs one extra round trip: +90 µs direct and +152 µs through
  PgBouncer. **Use pipelined.** Its literal is safe because a `TenantId` renders as `[0-9a-f-]{36}` (debug-asserted).
- The policy shape matters far more than the binding: an RLS-only read under the reference
  pair is about 4.6× slower than the same read with the tenant predicate (§5.1). The two
  predicate rows are within run-to-run noise of each other; their order flips between direct
  and PgBouncer.

## 4. Deviations from the reference worth carrying into the slice specs

| Reference (today) | Spike | Why / decision needed |
|---|---|---|
| `SET LOCAL app.current_tenant_id = '<concat, quotes doubled>'` (`TenantAwareDataSource`) | `set_config(…, true)` with a validated UUID, in the same message as `BEGIN` | Same semantics, no string escaping, zero extra round trips. |
| Platform path = **session** `SET app.current_tenant_id = ''`, not transaction-scoped | Transaction-scoped `''` (plus a marker) in `begin_platform` | A session SET survives on the backend, and under PgBouncer it passes to other clients. The value is harmless, but the mechanism is exactly the leak class (demonstrated). |
| Unbound = whatever the session holds: NULL on a fresh session (0 rows), `''` on a recycled one (**all tenants**) | No unbound statement is expressible outside `kn-db` | The reference guards this at run time (fail-closed on an `X-Tenant-ID` request); here it is a compile error. |
| User collections live in **per-tenant schemas with no RLS** (`"<slug>"."<table>"`). RLS exists only on public system tables. `getTableRef` **falls back to `public`** when no slug is bound. | Shared tables with `tenant_id` + RLS | The slice spec must choose. With shared tables, collection names collide across tenants: the table name needs a tenant-unique key (for example the collection id). With schema-per-tenant, `TenantTx` must carry the schema so resolution cannot fall back. The silent `public` fallback is another unbound path. |
| DDL silently **skips** a field that maps onto a system column | Refused (`ReservedColumn`) | A field named `tenantId` must never alias the tenant column. |
| `tenant_isolation` in V1 has USING only (USING doubles as the check for `ALL`); V200 makes `WITH CHECK` explicit | Explicit `WITH CHECK` always | Equivalent; explicit is clearer. |
| Explicit sort has no tiebreaker | `id` appended | LIMIT/OFFSET pages become deterministic. Compatible: tie order was unspecified. |
| `EQ null` binds `= NULL`, which matches nothing | Refused ("use ISNULL") | Decide in the spec: 400, or keep "matches nothing". |
| `(page-1)*size` in Java int, which can wrap to a negative OFFSET (500) | Page number capped | Strictly better. |
| CONTAINS = `LIKE '%v%'` with **no escaping of `%`/`_`** | **Kept** (a test pins it) | A parity quirk. The spec should decide whether to escape (a behavior change for API clients). |
| Postgres truncates identifiers > 63 bytes silently | Refused, including camelCase that grows past 63 after snake_case | Avoids two fields collapsing into one column. |

## 5. Design changes the result forces or recommends

**5.1 Forced: tenant reads carry `tenant_id = $tenant` as well as RLS.** The reference pair
`tenant_isolation OR admin_bypass` is an OR that the planner cannot turn into an index
condition. Every RLS-only read is therefore a sequential scan over **all tenants'** rows, and
it grows with the shared table, not with the tenant. This spike measured 6.6 ms vs 1.4 ms at
only 10k rows. `kn_db::query` now ANDs in the predicate from the `TenantTx`. RLS stays the
guarantee; the predicate gives the planner an index condition and is a second, independent
filter (the NO-FORCE control shows `query()` still returns only A). Today's Kelta does the same
for system collections (`TenantScopePolicy`). Every tenant read and write builder in
`core-query` must do it, centrally, never per caller.

**5.2 Recommended: the bypass policy should fail closed.** Today's `admin_bypass` is keyed on
`''`, and Postgres resets a used placeholder to `''` (not NULL) at transaction end. So any
statement that escapes the type system, now or via a future escape hatch, reads every tenant.
Two tested alternatives, both green:

- **Role split (preferred):**
  - The app role keeps NOBYPASSRLS, and the table carries only `tenant_isolation`.
  - `begin_platform` runs `SET LOCAL ROLE kn_platform`, a NOLOGIN BYPASSRLS role, in the same
    message.
  - An unbound statement reads 0 rows.
  - With one policy, even an RLS-only read uses the index (2.1 ms; 1.2 ms with the
    predicate).
  - Cost: the role needs a superuser bootstrap step (CNPG managed role), schema `CREATE` and
    per-table DML grants to the app role. The migrate job must run as the platform role, or
    inside a `PlatformTx`.
- **Marker:** `admin_bypass USING (current_setting('app.platform_scope', true) = 'on')`. This is
  a smaller change from the reference, but the OR remains, so it still needs 5.1.

The Phase 1 baseline copied from today (132 policies) needs a migration either way. Policies
are internal, so black-box compatibility is unaffected.

**5.3 Keep the connection crate-private, and decide the cross-crate story.** `TenantTx`
deliberately has no `Executor`, because raw SQL on it could run `COMMIT`, `RESET` or
`set_config('', …)` and drop out of the binding. Other `kn-core` crates that want static
`sqlx::query!` repositories need a vetted path. One option: the repositories live in
`core-storage`. The other: a `TenantConn<'_>` newtype implementing `Executor`, plus a CI rule
that `AssertSqlSafe`, `set_config`, `app.current_tenant_id` and `SET ROLE` appear only in the
storage crate. sqlx 0.9's `SqlSafeStr` makes every dynamic SQL string greppable, because it
has to be wrapped in `AssertSqlSafe`.

**5.4 Set `statement_timeout` in the pipelined `BEGIN` (rule 8).** sqlx sends no cancel when a
future is dropped mid-query. The pooled connection stayed busy until the statement finished:
2.0 s for `pg_sleep(2)` under a 100 ms timeout. A transaction-scoped `statement_timeout` fixes
this for free in the same message.

**5.5 PgBouncer transaction mode works, because every statement sits inside an explicit
transaction.** That held with sqlx's statement cache on (PgBouncer `max_prepared_statements`
= 200) and off. The one failure seen was in a white-box probe: an *unnamed* statement outside a
transaction, which PgBouncer can parse on one backend and bind on another. That is another
reason "no statement outside a `TenantTx`/`PlatformTx`" should stay a rule.

Not measured: statement-cache churn from per-shape dynamic SQL (sqlx keeps a 100-entry LRU per
connection), and why the role-split RLS-only read (2.1 ms) is slower than the explicit
predicate (1.2 ms). The likely cause is the planner's estimate for a non-constant comparison;
not investigated.

## 6. Files

- `crates/kn-db/src/`: `tenant.rs`, `tx.rs` (binding), `ident.rs`, `collection.rs` (DDL +
  RLS), `query.rs` (DML/query), `db_tests.rs` (white-box tests + bench).
- `crates/kn-db/tests/`: `rls.rs` (black-box), `compile_fail.rs`, `ui/{pass,fail}/`.
- `scripts/`: `pg-up.sh`, `pgb-up.sh`, `pg-down.sh`, `bootstrap.sql` (roles), `pgbouncer.ini`.
- `run-suite.sh` runs everything; the trap cleans up on success, failure and Ctrl-C (both
  paths verified).
