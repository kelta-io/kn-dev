# P8.01 — Tenant database (security): a tenant's records in a database it names, reached with a vault credential

> **Status:** 🟡 Spec reviewed. Craig approved the spec and every §5 recommendation on 2026-11-06;
> independent security review closed the same day at `bcaa47b`, for the spec text only. Spikes p8-a and p8-b are not done.
> No code, no contract and no test exists.
> **Repos:** kn-sdk-rust (`kn-db`, `kn-outbox`), kn-core, kn-protocol, kn-shell, kn-dev ·
> **Extractor session:** Claude Code extractor session, 2026-11-06 · **Implementer session:** none yet
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9`. Today's Kelta has no
> such job (§4), so this spec has almost no reference citations. Its rules cite the Kelta Next specs
> they extend.

Craig's request, 2026-11-06: "I would like to allow a tenant to define where there database lives
and a vault credential to access it. If there is no database defined then we can use the default
schema system we already have in place."

Craig, the same day: "The database should only be allowed to setup during tenant creation and not
changed after tenant creation". So a tenant's placement is fixed for its whole life. This spec has
no move, in or out, and no way to change the location (§4).

## 0. Phase and slice

**Phase 8, slice 01** (`specs/p8/`). It does not belong in Phase 2, for four reasons:

1. **It needs the vault.** The request names a vault credential, and rule 5 allows nowhere else
   for one. `core.tenancy.credentials-vault` is `target.phase: 3` and has no spec yet; Phase 2
   has no credential store at all (spec p2 design call 1 says the same of SMTP authentication).
2. **Phase 2 is "today's core jobs"** (`specs/p2/README.md` → Scope). This is a new product
   enhancement, like the ROADMAP's other Phase 8 items, and no reference suite or inventory row
   asks for it.
3. **The Phase 2 gate would grow for no user.** No tenant uses Kelta Next before Phase 7. The
   slice needs a second Postgres with TLS on both topologies, a new relay and a new command, on a
   gate that has not yet run in full.
4. **It builds on Phase 2 slices that do not exist yet**: 27 (auto-number), 30 (record versions)
   and 32 (search) each add state that has to sit with the records.

The earliest it can start is the Phase 3 gate, because that is when the vault exists. Phase 8 runs
in parallel with Phase 7, so it can land before a tenant that needs it moves (Q3). What cannot
wait is the four **seams** in §9: they are cheap now and expensive to retrofit, so they go into
the Phase 2 and Phase 3 slices that touch them.

This is a **security slice**, and its spec needs the reviewer bot. Rule 10's list gains its paths
(§8).

## 1. Scope

Inventory rows: none. Like slice p2/09a, it has no row: the inventory lists what today's Kelta
does. It is a ROADMAP Product enhancement.

A tenant created with no database keeps today's system, with no change at all, and can never
gain one. A tenant created with one keeps its **records** there from its first record: every user
table, and the state that copies record values. Everything that decides who a caller is and what they may do stays in the platform
database. The slice adds:

- An optional `database` member on tenant creation, and `tenant-databases`: a read-only system
  collection, at most one row per tenant, showing the location and its state.
- `kn-db`: `TenantDatabases`, the split `RecordTx`, per-tenant pools, and the egress dialer that
  owns DNS checks, TLS, the authentication check and the connection caps.
- `kn-outbox`: a relay per external database that treats every row as untrusted input.
- `kn tenant-databases sync`: the one writer of an external database's fixed schema.
- The `postgres-login` entry in the `credential-types` catalog, and a read-only setup page.

Gate suites moved: a new `acceptance/tenant-database/` suite (§6), which needs an extra compose
overlay. Every earlier suite runs unchanged, which is itself the proof of R1.

### Terms

| Term | Meaning |
|---|---|
| control plane | The platform database, as it is today: `kn_platform`, `public`, `identity`, `notify`. |
| data plane | Where a tenant's records live. For a tenant with no external database it is the control plane's own `t_<hex>` schema. |
| external database | A dedicated Postgres database a tenant named. **Untrusted**: the platform assumes its owner can change any byte in it, and can answer with any bytes on the wire. |
| placement | `PLATFORM` or `EXTERNAL`: which database a tenant's data plane is on. Set at tenant creation, never changed. |
| attach id | A UUID minted at tenant creation, stored on both sides. |
| `RecordTx` | The transaction a record request runs on: one `TenantTx`, or a control `TenantTx` and a `DataTx`. |

### Threat model

An external database belongs to its tenant, so that tenant's DBA, a thief of its credential, or an
attacker on its server can do anything there. Three consequences drive the design:

- **Nothing in an external database decides security.** No authentication, authorization, tier,
  quota, route, domain, client registration or event routing is read from it. This is why the
  metadata stays behind (below), even though moving everything would keep one transaction.
- **Its answers are hostile input.** It can stall, flood, ignore `statement_timeout`, ask for a
  cleartext password, and write any row into its own outbox. Limits are enforced on the client
  side (R20–R24, R33–R36).
- **Its availability is the tenant's alone.** It never reaches another tenant, a pod's readiness or
  a platform deploy (R27–R30).

The owner of an external database reads every record in it. API-level authorization, field-level
security and audit do not protect records from that owner, and the setup page says so.

The host itself comes from a platform admin at creation, not from a tenant, but it is usually a
name the customer controls. So its DNS answers are still hostile, and every dial is checked.

### What stays and what lives there

| Data | Where | Why |
|---|---|---|
| `tenant`, `tenant_database`, `tier`, `setting_*`, `quota_usage`, `platform_admin` | control | Registry, limits and privileges. A tenant must not be able to edit its own tier. |
| `collection`, `field`, `field_type`, `profile*`, `permission`, `authz_revision`, `global_picklist`, `message_template`, `component`, `ui_*`, `package_*` | control | Security and routing inputs. Cedar compiles from them, and the edge and the shell read them. Keeping them here also means a dead database leaves the setup UI working, so an admin can fix it. |
| `edge_route*`, `personal_access_token`, `platform_user`, `identity_*`, schemas `identity` and `notify` | control | Identity and edge. Sign-in never touches an external database. |
| `credential`, `credential_oauth_token` | control | The vault. An external database never holds a secret of the platform. |
| `audit_event`, `platform_audit_event`, audit queues | control | A tenant must not be able to rewrite its audit trail. |
| `record_version` rows of **system** collections (metadata history) | control | They belong with the metadata. |
| `outbox`, `platform_outbox` and their dead tables | control | They carry events of control-plane writes, unchanged. |
| Schema `t_<hex>`: every user table | **data** | The request. The name stays the same, so `TenantScope` does not change. |
| Schema `kn_data`: `instance`, `outbox`, `outbox_dead`, `outbox_partition` | **data** | An event must commit with its record (rule 8). |
| `kn_data` tables added by seams: record versions of user collections (`data_record_version`, in `public` on the shared database, p2/30), search documents (p2/32) | **data** | They copy record values. Left behind, they would leak what the tenant moved. |
| Per-tenant sequences, auto-number state (p2/27) | **data** | They commit with the record. |
| File blobs (`kn-files`), NATS messages | unchanged | Out of scope. Record events do cross NATS and sit in the stream until it expires (Q1). |

No control-plane row references a user table by foreign key, and since spec p2/12 no user table
references `tenant`. The one remaining link is a reference field to a system collection (R17).

### Creation and location

A tenant's database is set in one place: the tenant's creation. Only a platform admin creates a
tenant today (`POST /{slug}/api/admin/tenants`, `MANAGE_TENANTS`, spec p1/06), so only a platform
admin sets one. The member is optional, and with no member creation is exactly today's.

```json
{"data": {"type": "tenants", "attributes": {"slug": "…", "name": "…",
  "database": {"host": "db.example.com", "port": 5432, "database": "kelta",
               "pooler": "none", "directHost": null, "directPort": null,
               "credential": {"username": "…", "password": "…", "caCertificate": null}}}}}
```

`credential` is write-only. The vault is per tenant, and the tenant does not exist before this
call, so a credential cannot be named in advance: creation stores it in the new tenant's vault as
the `postgres-login` credential `tenant-database`.

1. **Check.** The API runs R10's checks, read-only, before it writes anything. A failure answers
   `400` with the closed code (R36), and no tenant exists. `POST /{slug}/api/admin/tenant-database-checks`
   runs the same checks alone, so an admin can test first.
2. **Create.** One `PlatformTx`, as the `Provisioner` does today, adds the `tenant_database` row and
   the credential, with the tenant in `PROVISIONING` (spec p1/06) and the row in `VERIFYING`.
3. **Prepare.** `sync` repeats the checks, writes `kn_data.instance`, applies the data-plane
   migrations, and sets the row `ACTIVE` and the tenant `ACTIVE` in one `PlatformTx`. Only then does
   the first admin's invite leave (p2/17), so nobody signs in to a tenant with no storage.
4. **Failure.** The tenant stays `PROVISIONING`, which is not routable, and the row goes to `FAILED`
   with `lastError`. A failed location is not repaired: `DELETE
   /{slug}/api/admin/tenants/{id}` removes a `PROVISIONING` tenant that has a `tenant_database` row
   and never became `ACTIVE`, freeing its slug (the converter's `PROVISIONING` tenants are not
   touched), and the admin creates it again. The platform leaves the external database as
   it is, so a second attempt needs a clean database (R10, R11).

`tenant_database` is a tenant table in `public` (spec p1/02 conventions, `UNIQUE (tenant_id)`). A
plain setting cannot hold it: it has a state and has to be read with the tenant registry. A trigger
refuses any `UPDATE` of `host`, `port`, `database`, `direct_host`, `direct_port`, `pooler` or
`attach_id`, and any `DELETE` unless the tenant is `PROVISIONING`, so the rule holds whatever path a
bug takes.

| Attribute | Notes |
|---|---|
| `host`, `port`, `database` | `host` is a DNS name, never an IP literal: TLS verifies a name. |
| `directHost`, `directPort` | Optional. Needed with a transaction pooler, because `sync` needs a session (R12). |
| `pooler` | `none` (default) or `transaction`. `transaction` sets the statement cache to 0. |
| `status`, `attachId`, `serverVersion`, `schemaVersion`, `lastError`, `lastCheckedAt` | `status`: `VERIFYING` → `ACTIVE`, or `FAILED`. `lastError` is a closed code (R36). Health is not a status: it is per pod (R27). |

`GET /api/tenant-databases` is the tenant's read of its own row, for `VIEW_SETUP`, JSON:API 1.1 (rule
2). It has no write route. The admin tenant read shows the same attributes to a platform admin.
Neither shows a credential.

**What may still change** is what rotates, and none of it is the database's location: the
`username`, `password` and `caCertificate` in the `postgres-login` credential, through the vault's normal routes and
`MANAGE_CREDENTIALS` (Credential rotation). The CA has to rotate or a pinned root would lock the
tenant out at its expiry. The credential's name is fixed, and the dependency graph (p2/08) refuses
its deletion.

`tenant-databases` is excluded from the config tree (spec p2/20) and from plan and apply (p2/31),
since nothing about it is configuration a plan may change. A new environment's tenant is created
with its own database.

### Routing (`kn-db`)

`TenantTx` stays what it is, and stays on the platform database. An external database gets its own
handle and its own transaction type, so the compiler keeps hostile data away from every path that
decides security. The shape below is binding; names may change in review.

```rust
pub struct ExternalDb;       // no begin_tenant, no begin_platform: it never yields those types
pub struct TenantDatabases;  // the platform Db + a map TenantId -> ExternalDb, built in main()
impl TenantDatabases {
    pub async fn begin_record(&self, scope: &TenantScope) -> Result<RecordTx<'_>>;
    pub async fn begin_record_read(&self, scope: &TenantScope) -> Result<RecordTx<'_>>;
    pub async fn begin_ddl(&self, scope: &TenantScope) -> Result<RecordTx<'_>>;  // control first
}
pub struct DataTx<'db>;      // bound as a TenantTx is; no conversion to TenantTx
pub enum RecordTx<'db> {
    Shared(TenantTx<'db>),                                // PLATFORM: today's one transaction
    Split { control: TenantTx<'db>, data: DataTx<'db> },  // EXTERNAL
}
impl RecordTx<'_> {
    pub fn control(&mut self) -> &mut TenantTx<'_>;  // metadata, caller, access stage, checks
    pub fn data(&mut self) -> DataConn<'_>;          // user tables, record outbox, DDL session
}
```

`DataConn` is the only way to a user table. Over `Shared` it wraps the same `TenantTx`; over `Split`
it wraps the `DataTx`. Code that decides security takes `&mut TenantTx`, so
`gate.caller(id, rec.data())` does not compile, and trybuild fixtures hold that, as spike a's do for
`TenantTx`. `ExternalDb::begin_relay(label)` returns a `RelayTx` for kn-outbox, and `begin_sync(label)` a `SyncTx`
for `sync`'s migrator and catalog check, so a hostile database never produces a `PlatformTx` (rule
4). kn-outbox's relay, `kn_db::migrate`, `DdlSession` and core-storage's `reconcile_tenant` become
generic over a sealed kn-db trait that `TenantTx`, `PlatformTx`, `DataTx`, `RelayTx` and `SyncTx`
implement as each needs, so they keep one body. Security code still names concrete types, and a
`Wiring` check fails a build where core-authz or kn-identity uses that trait. The `DataTx`'s one message
is `BEGIN` with `app.current_tenant_id` and the timeouts, like `begin_tenant`'s.

`TenantScope` gains a `remote_data` flag from the registry. `TenantTx::user_table` refuses with
`DbError::WrongPlane` on a remote-data scope, and so does `TenantTx::ddl`, so a path that forgot the
split fails closed. An
external tenant has no `t_<hex>` schema on the platform database at all.

**The request flow.** Spec p1/08's request opens its transaction at step 4 and only knows the
collection at step 5, and the access stage comes at step 7. On a tenant with `remote_data`,
`core-api` therefore runs an **admission** first:

1. A short control-only read transaction runs steps 4 to 7. It answers every `401`, `403` and `404`
   with the external database down or not, and it decides the plane: a system collection takes
   today's path with no external connection, and C21's database read of an unknown name happens
   here.
2. For a user collection, `begin_record` opens the `Split`. Steps 4 to 7 run again inside it, because
   their guards have to be held across the commit. `Gate::begin_write` returns a `RecordTx`.

That is one extra control read per external record request, and none for anyone else. A write to
`collections` or `fields` is a system-collection write, so it opens no `Split`: when its plan needs
additive DDL on a remote-data scope, it opens `begin_ddl`, which takes control first (Definition
changes). A destructive change needs no external connection: it commits its intent on the control
plane, so it works with the database down.

`Split` order is fixed (R14). **Acquire** `data`, then `control`, so a request waiting for a slow
pool holds no platform connection. **Commit** `data`, then end `control`. On the record path the
control transaction writes no row, so it has no second commit that can fail. It does take row locks
(`FOR SHARE` on the definition, C21; p2/14's revision read; p2/17's guards), held across the data
commit, so a revocation or a definition change cannot slip between the check and the commit.
Holding one control connection while data statements run is what R15 bounds.

### Egress dialer

sqlx 0.9 in this workspace is built with no TLS feature, and it has no `hostaddr`: `connect_tcp`
dials `options.host` and verifies against the same string, so it cannot pin a checked address. An
external pool therefore never dials the network itself. `kn-db` runs an **egress dialer**: the
pool's `PgConnectOptions` names a private Unix socket, and for each connection the dialer does the
following, in this order:

1. Takes a slot from the pod-wide cap `db.external.max-connections-total`.
2. Resolves the endpoint's name (`host`, or `directHost` for `sync`), and checks every A and AAAA
   answer (R20). Any bad answer refuses the dial.
3. Dials one checked address, with `db.external.connect-timeout-ms`.
4. Sends `SSLRequest`, requires `S`, and runs rustls against that endpoint's own name, with the root
   set of R21.
5. Reads every server message up to `AuthenticationOk`, and refuses anything but SCRAM (R22).
6. Copies bytes in both directions, enforcing the silence limit and the byte budget (R23, R24).

The default path does not go through it: the platform pool, its message and its pooler stay as
they are. This keeps one choke point for every external socket, and it needs no sqlx fork, which
would mean a `[patch]` in every workspace root as Pingora does. It is unproven: spike p8-a tests
it before anything else is built, and its fallback is a `kelta-io/sqlx` fork with `hostaddr`.

### Pools, limits and timeouts

Every limit is a seeded setting (rule 1), and none is bootstrap (rule 6). The `db.` namespace
exists. Scope `P` is platform, `T` is tier, `N` is tenant; every one is protected.

| Setting | Scope | Default | Meaning |
|---|---|---|---|
| `db.external.allowed-cidrs` | P | `[]` | Private ranges to admit beyond R20's defaults. |
| `db.external.allowed-ports` | P | `[5432, 6432]` | |
| `db.external.pool-max` | P, T, N | `5` | Connections per tenant per pod. |
| `db.external.max-connections-total` | P | `100` | Every external socket of a pod. |
| `db.external.control-share-percent` | P | `50` | The part of `DATABASE_POOL_MAX` external requests may hold (R15). |
| `db.external.control-per-tenant` | P, T, N | `2` | Of that share, what one tenant may hold on a pod. It must stay below the share (R15). |
| `db.external.acquire-timeout-ms` | P, T, N | `2000` | |
| `db.external.connect-timeout-ms` | P | `5000` | DNS, TCP, TLS and authentication together. |
| `db.external.statement-timeout-ms` | P, T, N | `15000` | Client-enforced deadline (R23). |
| `db.external.silence-timeout-ms` | P | `20000` | Outstanding query with no bytes back. |
| `db.external.max-response-bytes` | P | `16777216` | Per transaction (R24). |
| `db.external.max-inflight-response-bytes` | P | `268435456` | Per pod, over every open external transaction (R24). |
| `db.external.pool-idle-seconds` | P | `300` | Then the connection closes. `min_connections` is 0. |
| `db.external.breaker-failures` | P | `5` | Consecutive failures that open a tenant's breaker. |
| `db.external.breaker-open-seconds` | P | `15` | Also the `Retry-After`. |
| `db.external.control-seconds-per-minute` | P, T, N | `30` | Above this control-slot time per pod, in a rolling minute, a tenant loses priority for slots (R15). |
| `db.external.relay-poll-seconds` | P | `5` | The relay's fallback poll. |
| `db.external.relay-max-message-bytes` | P | `1048576` | |
| `db.external.relay-messages-per-second` | P, T, N | `200` | Per tenant, per pod (R42). |
| `db.external.relay-bytes-per-second` | P, T, N | `4194304` | Per tenant, per pod (R42). |
| `db.external.relay-bytes-per-day` | P, T, N | `1073741824` | Per tenant across pods, counted in `quota_usage` (R42). |
| `db.external.sync-tenant-budget-seconds` | P | `300` | One tenant's wall-clock limit in a `sync` run (R43). |
| `db.external.sync-concurrency` | P | `4` | Tenants a `sync` run works on at once. |
| `db.external.rotation-drain-seconds` | P | `60` | Old connections close after a credential change. |

**PgBouncer.** The platform's pooler is never on this path. It holds one credential per database,
and it would put a tenant's login in cluster config. Each external database gets its own small
sqlx pool, direct or through the tenant's own transaction pooler. A `DataTx` works through
one, as `TenantTx` does, because its binding and timeouts are transaction-local (spec p1/02 R5). A tenant sizes its
server for `pods × (db.external.pool-max + 1)`, the `+ 1` being the relay's socket, and the setup
page shows that number. The relay's socket counts against `db.external.max-connections-total`.

### Role setup and RLS

An external database has the **same contract as the platform database**, so the same code checks
it. kn-dev publishes one SQL script, `scripts/tenant-database-init.sql`, that a tenant's DBA runs
once as a superuser: spec p1/02's `kn_platform` (NOLOGIN, BYPASSRLS), the app role (LOGIN,
NOINHERIT, member of `kn_platform`), and a dedicated database owned by `kn_platform`, with encoding
UTF8 and collation and ctype `C` (spec p1/08 X10). The vault credential is that app role's login.
Kelta Next never creates a role there (spec p1/02 C18), and never needs a superuser.

RLS stays on, and the policy text stays verbatim. It does not protect the tenant from itself; it
is kept so that one DDL engine and one catalog check serve both placements, and a
`kn_platform`-less bug stays a refusal. The data-plane migration set creates a `tenant_db_role`
(empty, spec p1/02 Q3: no pinned logins here, §4) and `kn_pinned_tenant()`, so the policy compiles.
Tables in `kn_data` carry `CHECK (tenant_id = '<tenant>'::uuid)` instead of a foreign key, as spec
p2/12 did for user tables.

Whether each managed Postgres service lets a customer create a BYPASSRLS role has not been checked.
Spike p8-b tries two. Its fallback removes the need on an external database: every platform-role
path there also binds the tenant, so the policy admits it without BYPASSRLS.

### Migrations and reconcile

`kn migrate` is **unchanged in what it touches**: it reads only `DATABASE_*` and `NATS_*` and never
connects to an external database. It must not. Spec p1/02 R15 fails the deploy on any failed step,
so a tenant's dead server could stop every platform release, and reaching one would need the vault
key (against p1/02 C15).

`reconcile-collection-tables` skips a tenant whose placement is `EXTERNAL` (report action
`SKIPPED`). The spec 03 package install is unchanged: it writes control-plane rows.

`kn tenant-databases sync [--tenant <id>]` is new. It reads `DATABASE_*`, `KELTA_ENCRYPTION_KEY` and
`NATS_URL` (a value for R20; it opens no NATS connection), and it runs as a CronJob in Kubernetes (every minute, `concurrencyPolicy:
Forbid`) and as a loop service in the stacks. It never runs in `serve` (R13 of spec p1/02). For each
`tenant_database` row, under a per-tenant advisory lock on the platform database, it:

1. For a `VERIFYING` row, runs R10's checks. For an `ACTIVE` row, runs R10's recurring checks.
2. Applies the data-plane migration set `Migrations::new("tenant-data", …)` with kn-db's migrator,
   history `_kn_migrations_tenant_data`, on the direct endpoint. A `VERIFYING` row then gets
   `kn_data.instance`, and creation finishes (step 3 above).
3. Runs `reconcile-collection-tables` for that tenant, with spec p1/07's rules. **Desired state is
   read from the control plane and passed in**: only the catalog read and the DDL run on the
   `SyncTx`. core-storage's `reconcile_tenant` splits accordingly, since today it reads definitions
   from the transaction it applies DDL on, and rows an owner planted must never drive `sync`.
4. Runs any queued `tenant_database_ddl` intent (R19).

It works on `db.external.sync-concurrency` tenants at once, each under a wall-clock budget, so a
server that trickles bytes cannot hold up the others (R43). One tenant's failure sets its
`lastError` and the command carries on. It exits `0` unless the
control plane itself failed, so a broken tenant never fails a job or a deploy.

**Version window.** A data-plane migration is additive only: a column or table the old binary
ignores (spec p1/02 R19). A contract change takes two releases. Each binary declares
`DATA_PLANE_MIN`, the oldest head it can run on. On a new connection the pool reads the server
version and the history. Below `DATA_PLANE_MIN`, or below PostgreSQL 15, that tenant's record routes
answer `503` until `sync` catches up. The order on a deploy is `kn migrate`, new pods, then `sync`,
which holds because `DATA_PLANE_MIN` trails the head by one release.

### Definition changes

Spec p1/07 item 11 (definition and table commit together) cannot hold across two databases. It
becomes one-way: **a visible definition implies its table or column exists.** An orphan is allowed;
a definition with no storage is not.

- **Additive** (collection or field created, unique index added). Under the DDL lock it first runs
  any `tenant_database_ddl` intents of the tenant, so a field deleted and recreated under one name
  cannot lose its new column to the old intent. The DDL session runs on `data` and commits first,
  then the definition commits on the control transaction, which on this path does write. A crash
  between them leaves an orphan.
- **Orphans.** A retry adopts any object that matches the wanted shape, whatever rows the table
  holds, and answers `409` only for a mismatch. `sync`, under the DDL lock, drops an orphaned
  constraint or index (`fk_`, `uq_`, `ix_`, by spec p1/07's names), because one of those can block
  writes. Orphaned tables and columns are reported as `ORPHANED` and kept, as today.
- **Destructive** (field or collection deleted, unique index removed). The definition commits first,
  with a `tenant_database_ddl` intent row in the same transaction. The serving pod then runs the
  intent, or `sync` does if it crashed or the database is down.
- **Running an intent.** Whoever runs one takes the DDL lock, re-reads the intent `FOR UPDATE`,
  and stops if it is gone, then runs the DDL and deletes the intent in the same control transaction.
  So an additive change that drained the intent first leaves the runner nothing to drop.
- **Holding the lock.** `sync` reads definitions only after it has the lock, and sends a heartbeat
  statement on the lock's control session at a third of `idle_in_transaction_session_timeout`, and
  again before each drop. If the session dies it has lost the lock, so it aborts the external work
  and rolls it back.
- **The rest** (`displayName`, `required`, rules) needs no DDL and no external database.

The per-tenant DDL lock stays on the control plane, taken first, and only then is `data` acquired,
with `db.external.acquire-timeout-ms`, and its session's lock taken. This is the one exception to
R14's order: DDL is rare, one per tenant at a time, and bounded by that timeout. Both databases see
one lock order.

### Outbox and relay

A record write enqueues into `kn_data.outbox` in the data transaction, through the existing
`Outbox::in_schema` (spec p1/09b X3), so event and record commit together on the database that owns
them. Control-plane writes keep their outbox. One record write never needs both, by R13.

A `Relay` runs for each external database inside `kn-core serve`, on a dedicated single connection
outside the tenant's request pool, woken after commit and polled every
`db.external.relay-poll-seconds`. Its partition claims work across pods as they do today. A dead
database stalls only its own relay. **The relay treats each row as forged until checked** (R33–R35),
and a budget bounds what one tenant can push into the shared streams (R42): past it, that relay
waits and nothing else does. `kn tenant-databases outbox dead list|replay|discard --tenant <id>` is
the operator's view of `kn_data.outbox_dead`, on kn-outbox's `dead` module, since `kn outbox dead`
reads only platform schemas.

### Credential rotation and `ConfigChanged`

`TenantDatabases` is a `ConfigRegistry` (rule 3): its map changes only in a `ConfigDelivery` handler.

- A new or finished row emits `kn.config.tenant-databases.changed.<tenantId>` through the outbox; a
  write to a credential emits its own event. Neither event carries a host or a secret.
- The handler re-reads the row in a `PlatformTx` labelled `tenant-database-registry`, resolves the
  credential to a `Secret<T>` through the vault's resolver, and replaces the entry. `reloaded`
  re-reads every row. The startup task loads the map from the platform database only.
- Rotating: a Postgres role has one password, so a seamless rotation uses a second login. The DBA
  creates it with the published script, the tenant admin tests it with the vault's `POST
  /api/credentials/test` (a `postgres-login` test dials the tenant's fixed location and runs the role
  contract on that login), then `PATCH`es `username` and `password`. Each pod calls `set_connect_options` on
  the pool, so new connections use it, and it closes the old ones after
  `db.external.rotation-drain-seconds`. The DBA then drops the old login.
- A credential that fails opens the breaker for that tenant and sets `lastError`
  `CREDENTIAL_REJECTED`. Nothing falls back to the old one.

### Failure behaviour

Per pod and per tenant, a breaker opens on `db.external.breaker-failures` consecutive connect or
timeout failures, or on a failure rate of half or more over the last 20 requests.

Slots are shared by priority, not by a breaker. A tenant over `db.external.control-seconds-per-minute`
of held slot time in the rolling minute loses priority: a freed slot goes first to a waiter that is
under its budget and blocked by the share, never to one blocked only by its own per-tenant cap. So a
server that hangs most requests and answers a few gets no more slots while anyone else needs one,
each hold still ends at the statement deadline, and a busy healthy tenant is never refused while
slots are free. One tenant's own queue cannot cost another anything. Every
`db.external.breaker-open-seconds` a probe dials and runs `SELECT 1` on the `ExternalDb` alone,
holding no control connection. Breakers are runtime health, not configuration, so they need no
broadcast.

| Situation | Record routes | Everything else |
|---|---|---|
| Down, timed out, credential rejected, TLS refused, version too old | `503 TENANT_DATABASE_UNAVAILABLE`, `Retry-After` | Sign-in, `/api/me`, setup, metadata reads and non-DDL metadata writes work. DDL definition writes answer the same `503` (additive) or queue (destructive). |
| A table or column drifted by hand | `503 TENANT_DATABASE_UNAVAILABLE` on that collection; `sync` reports `FAILED` | Other collections work. |

Readiness never looks at an external database (R28). Metrics carry per-tenant `up`, breaker state,
relay lag and pool use. The setup page reads `status`, `lastError` and `lastCheckedAt`.

### Backups and leaving

- An external database's backups belong to its owner. The platform's backups cover the control plane
  and the credential's ciphertext only, and the setup page says so.
- **Restored external database.** It has to answer at the same `host` and `database`, because the
  location never changes. A failover or a new server keeps the DNS name. Point-in-time restores
  lose writes, and the platform cannot tell which. The `instance` row still matches, so pools accept
  it. `sync` reconciles it to the current definitions. Events are not re-emitted, and search is
  rebuilt by the p2/32 reindex.
- **Restored control plane.** Definitions may be older than the tables. Reconcile reports the extra
  objects as `ORPHANED` and keeps them.
- **A tenant that wants another placement** is a new tenant. Its data is its own to carry across;
  the platform offers no copy.

## 2. Behavior to keep

No reference job exists, so the Reference column cites the Kelta Next rule each row extends.

| # | Rule | Reference |
|---|---|---|
| R1 | **The default.** A tenant created with no `database` member runs exactly as today: one `TenantTx` on the platform pool, the same `BEGIN` message, the same outbox, the dialer never used. Creation with no member is unchanged. Every earlier suite passes unchanged. | Craig's request; spec p1/02 |
| R2 | A tenant has at most one `tenant_database` row, and only tenant creation adds one. No route adds a database to a tenant that exists. | Craig, 2026-11-06 |
| R3 | Only a caller who may create tenants (`MANAGE_TENANTS`, platform admin) supplies a `database` member or runs a check. Without it, `403`. `GET /api/tenant-databases` needs `VIEW_SETUP`. | spec p1/06 |
| R4 | `POST`, `PATCH` and `DELETE` on `/api/tenant-databases` answer `405`. A `PATCH` of a tenant that names `database` answers `400`. | Craig, 2026-11-06 |
| R5 | On both endpoints, `host` and `directHost` must be DNS names, and `port` and `directPort` must be in `db.external.allowed-ports`. Else `400` with a pointer to the attribute, and no tenant is created. | rule 1 |
| R6 | `credential` is write-only. Creation stores it in the new tenant's vault as `postgres-login` `tenant-database`, and no read returns its `password`. | rule 5 |
| R7 | No API, event, log line, metric or error ever holds the password. Only a `Secret<T>` carries it, from the vault's resolver to the connect options. | rule 5 |
| R8 | One database serves one tenant. A `(host, port, database)` already held by another tenant's row, on either endpoint, answers `409`, in words that do not name that tenant. `instance` backs this up (R11). | new |
| R9 | `host`, `port`, `database`, `directHost`, `directPort`, `pooler` and `attachId` never change, and the row is never deleted once the tenant is `ACTIVE`. A trigger refuses both, whatever the path. `username`, `password` and `caCertificate` rotate through the vault; the credential's name does not change, and it cannot be deleted. | Craig, 2026-11-06 |
| R10 | **Checks**, each with a closed verdict. *At creation:* egress (R20), TLS (R21), SCRAM (R22) on both endpoints; PostgreSQL 15 or later; the role contract, exactly spec p1/02's migrate step 2; UTF8 and `C` collation; an empty database, meaning no schema but `public`, and no `public.tenant`, or, on a `VERIFYING` retry after a crash or a budget cut, one whose only extra schema is `kn_data`, with its tables as the applied migrations left them (`outbox_partition` seeded, the rest empty) or its `instance` holding this tenant's attach id. *Recurring, on every `sync` and every new connection:* all of those but emptiness, plus `instance` (R11). The extensions a field type needs are checked when a field of that type is created. | spec p1/02, p1/08 X10 |
| R11 | Attach writes `kn_data.instance` once, with the tenant id and the attach id. A database carrying any other row is refused (`ALREADY_ATTACHED`), which also stops a second attempt reusing a failed one's database. Every new pool connection checks the row; a mismatch closes it and opens the breaker. It guards against mistakes, not attackers (Threat model). | new |
| R12 | `sync` runs its session-level work on the direct endpoint, never through a transaction pooler. `pooler: transaction` with no `directHost` is refused. | spec p1/02 migrate contract |
| R13 | A write to a user collection on `EXTERNAL` inserts, updates and deletes no control-plane row. Row locks are allowed. | new |
| R14 | `RecordTx::Split` acquires `data` before `control`, except for DDL (Definition changes), and commits `data` before it ends `control`. No request holds a control connection while it waits to acquire `data`. | new |
| R15 | Across a pod, external requests hold at most `db.external.control-share-percent` of `DATABASE_POOL_MAX`, and one tenant at most `db.external.control-per-tenant` of it, which stays below the share. Past either they wait for `db.external.acquire-timeout-ms`, then answer `503 TENANT_DATABASE_UNAVAILABLE`. Admission's short read is not counted. Hung tenants can never use up the platform pool, so default tenants are unaffected. A tenant over `db.external.control-seconds-per-minute` of held slot time gets a freed slot only when no under-budget tenant is waiting on the share (Failure behaviour). When several tenants hang at once, other external tenants may wait up to `db.external.statement-timeout-ms` for the first slot to free, and may answer `503` if that exceeds `db.external.acquire-timeout-ms`, until the hung tenants are over budget. An operator with many external tenants raises `DATABASE_POOL_MAX`. | rule 8 |
| R16 | Reads of one user collection stay one snapshot: `begin_record_read` opens the `REPEATABLE READ` snapshot on `data`. An `include` level reads from the plane of its target, so an include across planes is two snapshots. | spec p1/08 C30 |
| R17 | No foreign key crosses databases. A reference field to a system collection on an external tenant is a plain `uuid`: a write checks the target on the control transaction, a target deleted later reads as a null relationship and never a `500`. A `MASTER_DETAIL` to a system collection is refused at definition time with `400`. | spec p1/07 item 7, Q8 |
| R18 | A visible definition implies its storage. No sequence of crashes leaves a field whose column is absent. | spec p1/07 item 11, C1 |
| R19 | A destructive definition change finishes eventually: its `tenant_database_ddl` intent commits with the definition, and `sync` runs it if the serving pod did not. An additive change runs the tenant's pending intents first. An orphaned constraint or index never blocks writes for longer than one `sync`. | spec p1/07 C11 |
| R20 | **Egress.** Every resolved address of either endpoint must pass, after unwrapping any IPv4 embedded in it (IPv4-mapped, NAT64 `64:ff9b::/96`, 6to4 `2002::/16`). Always refused, by no setting: loopback, link-local (`169.254.0.0/16`, `fe80::/10`, so every cloud metadata address), unspecified, multicast, broadcast. Refused unless in `db.external.allowed-cidrs`: RFC 1918, `fc00::/7`, CGNAT `100.64.0.0/10`. Always refused: the addresses `DATABASE_URL` and `NATS_URL` resolve to. The check runs at each dial, and the socket goes to the address that was checked, so DNS rebinding finds nothing to change. | SSRF; rule 8 |
| R21 | **TLS.** Always on, always verify-full against the endpoint's own name. No setting turns it off. The roots are `caCertificate` alone when set, else the Mozilla roots. | new |
| R22 | **Authentication.** Only SCRAM-SHA-256. The dialer reads every Authentication message up to `AuthenticationOk`, and a server that asks for cleartext or MD5 at any point, or that skips authentication, loses the connection before the password is used. Someone with a valid certificate for their own name, or a stolen SCRAM verifier, must not learn the password. | new |
| R23 | **Client deadlines.** Every await on an external connection has a client-side deadline: `db.external.statement-timeout-ms` for a statement, `db.external.silence-timeout-ms` at the socket. `statement_timeout` is also sent, but a server can ignore it. At a deadline the connection is closed, never returned to the pool, and the task of `begin_detached` ends with it. | rule 8; spike a §5.4 |
| R24 | **Bytes.** A transaction that receives more than `db.external.max-response-bytes` loses its connection and answers `503`. When the pod's `db.external.max-inflight-response-bytes` is full, the transaction holding the most bytes loses its connection, not the newest one, so hostile tenants together cannot take a pod's memory. A smaller holder can still lose out when the budget is full: it answers `503`, never a crash. | new |
| R25 | A value read from an external database is treated as unvalidated. Rich text and URL values are sanitized on output as well as on write. A value that does not decode as its field's type answers `503` for that record, never `500`. An encrypted value that fails authentication reads as an error (slice p2/21). | new |
| R26 | An external server's error text reaches no client and no log above debug. Only its SQLSTATE does, mapped by `DbError`. | new |
| R27 | The breaker opens on failures or failure rate (Failure behaviour). It is per pod and per tenant, and affects only that tenant's record routes and additive DDL. | new |
| R28 | Readiness and every startup task ignore external databases. A pod starts, and stays ready, with every external database down. | spec p1/01 readiness |
| R29 | With tenant A's database hung, tenant B's p99 stays inside its normal budget, and B's sign-in is unaffected. | rule 8 |
| R30 | A tenant's dead, slow or misbehaving database never fails `kn migrate`, a deploy or the `sync` run of another tenant. | spec p1/02 R15 |
| R31 | A database below `DATA_PLANE_MIN` or PostgreSQL 15 is refused at connect, and the tenant's record routes answer `503` until `sync` catches up. A newer one is accepted. | spec p1/02 R19 |
| R32 | The map of external databases changes only in a `ConfigDelivery` handler. A missed event recovers by `reloaded`. | rule 3 |
| R33 | **Relay subjects.** A row is published only if its subject is exactly `kelta.record.changed.<this tenant>.<name>`, with `<name>` matching the collection-name pattern as one token and not a name in the static list of system collections, and its payload's `tenantId` and `collectionName` agree with the subject. Any other family or tenant token, `ConfigChanged` above all, moves to `outbox_dead` and is never published. User collection names are not looked up: consumers already ignore a collection they do not know, and a lookup would drop legitimate events around a definition change. | spec p1/05 |
| R34 | **Relay identity.** The relay sets `X-Tenant-Id` and the envelope's `tenantId` from the registry, and drops every header but `traceparent` and `tracestate`. A row over `db.external.relay-max-message-bytes` goes to `outbox_dead`. | spec p1/05 |
| R35 | **Relay ids.** `Nats-Msg-Id` is `<tenant id>:<row id>`, so a forged id cannot de-duplicate away another tenant's event. Consumers treat the envelope's `userId` from an external row as a claim: it grants nothing, and a flow or module does not run as that user on its word alone. | spec p1/05; Phase 3 flows |
| R36 | Errors a client sees are closed codes. Before TLS verifies, every failure is the one code `UNREACHABLE`: refused, timed out, not Postgres, bad DNS. Only then `TLS_REJECTED`, `AUTH_REJECTED`, `VERSION_TOO_OLD`, `ROLE_CONTRACT`, `COLLATION`, `EXTENSION_MISSING`, `NOT_EMPTY`, `ALREADY_ATTACHED`, `CREDENTIAL_REJECTED`. A check is not a port scanner. | SSRF |
| R37 | Every creation with a database, failed preparation and credential change is an audit event, in the control transaction, in the `event-types` catalog. | spec p2/11 |
| R38 | A tenant `SUSPENDED` or `DECOMMISSIONED` loses its pools and its relay. The platform drops nothing in an external database, ever. | spec p1/06 |
| R39 | A tenant with a `database` member stays `PROVISIONING`, not routable and with no invite sent, until `sync` has prepared its database. Such a tenant that never became `ACTIVE` can be deleted, freeing its slug. A converter's `PROVISIONING` tenant cannot. | spec p1/06 |
| R40 | An external tenant never has a `t_<hex>` schema on the platform database, and no user-table statement runs there. | new |
| R41 | No statement joins a table in a data schema with a table in `public`. | seam S1 |
| R42 | **Relay budget.** Counted in published wire size, headers included, a relay publishes at most `db.external.relay-messages-per-second` and `db.external.relay-bytes-per-second`, and a tenant at most `db.external.relay-bytes-per-day` across pods, which the operator sizes so every external tenant's share fits `KELTA_RECORDS`'s storage. Past a budget that relay waits, its rows staying in the tenant's own outbox, and only it waits: a flood of valid rows cannot fill the shared streams or delay another tenant's events. | rule 8 |
| R43 | One tenant takes at most `db.external.sync-tenant-budget-seconds` of a `sync` run, and at the limit its connection closes and it is retried next run. | rule 8 |
| R44 | Code that decides security cannot take a `DataTx`, `RelayTx` or `SyncTx`, and an external database cannot produce a `PlatformTx` or a `TenantTx`: both fail to compile. | rule 4 |
| R45 | `401`, `403` and `404` of a record route do not depend on the external database: admission answers them with it down. | new |

## 3. Deliberate changes

Changes to Kelta Next's own specs, since nothing here exists in today's Kelta.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Spec p1/07 item 11 and C1 become one-way on `EXTERNAL`: a visible definition implies its storage, and an orphan is allowed. | yes: an orphan shows in `sync`'s report | No shared transaction. `PLATFORM` keeps the two-way rule. |
| C2 | Record events of an external tenant leave from `kn_data.outbox` with a filtering relay, instead of `outbox`. | no | The event must commit with the record. |
| C3 | Tenant creation gains an optional `database` member and an asynchronous `PROVISIONING` step, which until now only the converter used. | yes, only with the member | The database must be ready before anyone signs in. |
| C4 | `kn migrate` skips external tenants, and `sync` owns them. | operators: yes | A tenant must not be able to fail a deploy. |
| C5 | A reference from a user table to a system row has no foreign key on `EXTERNAL`. Its `ON DELETE` action does not run. | yes: R17 | No foreign key crosses databases. |
| C6 | New error code: `TENANT_DATABASE_UNAVAILABLE`. | yes | |
| C7 | Rule 4 gains `DataTx`, `RelayTx` and `SyncTx`: scoped transactions on an external database, distinct from `TenantTx` and `PlatformTx`, which stay on the platform database. | no | A hostile database must not be able to reach a security path by type. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `external-data.storage-adapters` (a collection on a REST or JDBC source) | A different job: one collection reads someone else's schema. Here the platform owns the schema in a database the tenant hosts. | row `later`, "no collection uses an external adapter" |
| `core.tenancy.cell-routing` | A different job: many tenants per cell, run by the platform. `TenantDatabases` is its likely seam, and nothing here reads `tenant.cell_id`. | row `later`, phase 8 |
| Pinned logins (`tenant_db_role`) on an external database | The tenant already owns the server. | spec p1/02 Q3 |
| A database other than Postgres; several databases per tenant; several tenants per database | Each would rework the DDL engine or the isolation model, and nobody asked. | — |
| Moving a tenant in or out, changing a location, adding a database to an existing tenant | Craig's decision: set at creation, never changed. It removes the copy, fencing and cutover. | Craig, 2026-11-06 |
| Client-certificate or cloud-IAM logins | A new `credential-types` entry can add them. | — |
| Provisioning a database for the tenant | The tenant owns it. The published script is the whole interface. | — |

## 5. Open questions

**Accepted 2026-11-06:** Craig accepted all four recommendations below as written. The design calls
above were recommended, not asked.

1. **What should "their database" hold: records only, or everything?** Metadata, users, audit and
   settings cannot move safely (Threat model), and moving them would let a tenant edit its own
   permissions and take down its own login. So a tenant's user list and audit trail stay with us,
   and record events cross NATS until the stream expires. *Recommendation:* records only, described
   to customers as "your records live in your database", never as full data residency. If a
   customer needs full residency, the answer is a dedicated platform install, not this slice.
2. **Does "not changed" cover rotation?** The spec fixes the host, port and database name, but lets
   the password and the CA certificate rotate through the vault, and lets a tenant admin with
   `MANAGE_CREDENTIALS` do it. *Recommendation:* yes, allow rotation. A password that can never
   change is a security problem, and a CA that cannot rotate locks the tenant out when it expires.
3. **Does any tenant need this before it moves in Phase 7?** Such a tenant's Phase 7 import would
   then create it with its database, and the converter would write through the data plane.
   *Recommendation:* no tenant is known to, so it stays in Phase 8. If one does, name it and this
   slice starts right after the Phase 3 gate, before that tenant moves.
4. **Who answers for an external database's backups, and its data when a tenant leaves?**
   *Recommendation:* the tenant, for both. The platform never backs it up, never deletes from it, and
   says so in the setup page and the terms. A restore loses whatever the tenant's backup lost, and
   it has to come back at the same host name.

## 6. Test map

Black-box drafts are in [`acceptance-drafts/p8-01/`](../../acceptance-drafts/p8-01/README.md):
`tenant-database`, `egress`, `failure` and `relay`. `records`, `sync`, `audit` and `lifecycle` below
are written with the build. They
move to `acceptance/tenant-database/` with the build, under `forSlice('p8/01')`, on a compose overlay
with a TLS Postgres, a test CA, and a hostile stub server. None has run.

| Rule | Test | Where |
|---|---|---|
| R1 | every earlier gate suite, unchanged; `kn_db::record_tx::default_tenant_is_one_platform_transaction` | gate; kn-sdk-rust |
| R2, R3, R4, R5, R6, R8, R9, R39, R40 | `tenant-database.spec.ts › Creation`, `› Fixed for life`; `kn_core::tenancy::it::location_trigger_refuses_update_and_delete` | acceptance; kn-core |
| R7 | `tenant-database.spec.ts › the password is never served`; gate `scan-secrets.sh` on every log | acceptance |
| R10, R11, R12 | `tenant-database.spec.ts › Checks`; `core_tenancy::tenant_database::it::*`, `verifying_retry_keeps_its_own_kn_data`, `retry_after_migrations_before_instance` | acceptance; kn-core |
| R13, R14 | `kn_db::record_tx::split_order`, `core_api::record_write_changes_no_control_row` | kn-sdk-rust, kn-core |
| R15, R29 | `failure.spec.ts › a hung database leaves other tenants alone` (default and external); `core_api::a_partly_answering_server_loses_priority`, `a_queue_on_its_own_cap_costs_others_nothing`, `probes_hold_no_control_slot`, `a_busy_healthy_tenant_keeps_its_slots` | acceptance; kn-core |
| R16 | `core_query::records_it::external_read_is_one_snapshot` | kn-core |
| R17 | `records.spec.ts › a reference to a system row`, `› master-detail to a system collection is refused` | acceptance |
| R18, R19 | `core_storage::external_ddl::crash_at_every_step` (fault injection between each pair of steps), `recreate_after_pending_drop`, `intent_runner_rechecks_under_the_lock`, `orphan_unique_index_is_cleared`, `sync_aborts_on_lost_lock`, `planted_definitions_do_not_drive_sync` | kn-core |
| R20, R21, R22 | `egress.spec.ts › refused addresses`, `› certificate name mismatch`, `› cleartext request never gets the password`; `kn_db::dialer::rebinding_answer_is_not_dialed` | acceptance; kn-sdk-rust |
| R23, R24 | `kn_db::dialer::silent_server`, `flood_closes_the_connection`, `pod_budget_evicts_the_largest` (hostile stub) | kn-sdk-rust |
| R25, R26 | `records.spec.ts › a hand-edited value`; `core_api::external_error_text_is_not_served` | acceptance; kn-core |
| R27, R28, R31 | `failure.spec.ts › Down`, `› pod stays ready`, `› old server version` | acceptance |
| R30 | `sync.spec.ts › one broken tenant`; `kn::migrate::never_dials_external` | acceptance; kn-dev |
| R32 | `kn_core::tenancy::it::placement_changes_only_in_delivery`; two-process rotation test in `kn/tests/` | kn-core, kn-dev |
| R33, R34, R35 | `relay.spec.ts › forged rows`; `kn_outbox::external::*` | acceptance; kn-sdk-rust |
| R42 | `kn_outbox::external::budget_stalls_only_this_relay`, `daily_budget_is_shared_across_pods` | kn-sdk-rust |
| R43 | `kn::tenant_databases::a_trickling_server_is_cut_at_the_budget` | kn-dev |
| R44 | trybuild fixtures `data_tx_is_not_a_tenant_tx`, `external_db_has_no_platform_tx`; a `Wiring` check on the sealed trait | kn-sdk-rust, kn-dev |
| R45 | `failure.spec.ts › a forbidden caller gets 403 with the database down` | acceptance |
| R36 | `egress.spec.ts › closed codes` | acceptance |
| R37 | `audit.spec.ts › lifecycle events` | acceptance |
| R38 | `lifecycle.spec.ts › suspended` | acceptance |
| R41 | a new `Wiring` check in `rust-ci.yml` over static SQL | kn-dev |
| C1–C7 | covered by the rows above | |

Spikes come first: **p8-a** (sqlx over the dialer's socket: every kn-db test green on it, at most 10%
p50 cost; fallback a `kelta-io/sqlx` fork with `hostaddr`) and **p8-b** (spec p1/02's role contract
on two managed Postgres services; fallback under Role setup and RLS).

## 7. Contracts touched

kn-protocol: the `database` member of tenant creation (a write-only schema); OpenAPI paths for
`tenant-databases`, `tenant-database-checks` and the `DELETE` of a `PROVISIONING` tenant; the error code of C6; event types
`kn.config.tenant-databases.changed` and the audit events of R37; a catalog row for the
`postgres-login` credential type.

## 8. Docs to update

At build: this status line; `CLAUDE.md` rules 4 and 10 (new security paths: `kn-db`'s dialer and
`TenantDatabases`, kn-outbox's external relay, kn-core's `tenant_database` routes,
`kn/src/tenant_databases.rs`), its `kn migrate` and compose sections; `.github/CODEOWNERS`; specs
p1/02, p1/05, p1/06, p1/07 and p1/08 (an "extended by" note beside each rule §3 changes); `kn-core`'s
`docs/schema.md`; a runbook for sync and restores; `docs/` for the published init script.

## 9. Seams to keep from now on

They cost little today and a rewrite later, so they apply before this slice is built. This PR adds
them to `specs/p2/README.md`.

| # | Seam | Applies to |
|---|---|---|
| S1 | No statement joins a table in a data schema with a table in `public`, and user-table access goes through one engine transaction parameter. Today's code already holds to it: core-query has no such join. | every slice, p2/14, p2/25, Phase 3's `SQL_QUERY` |
| S2 | A table that copies record values names which side it belongs to, and is written in the record's transaction or by a consumer, with no read of a control table in the same statement. | p2/27, p2/30, p2/32 |
| S3 | Vault credentials are resolved through one purpose-named resolver returning `Secret<T>`, and `credential-types` can add `postgres-login` as a data row. | Phase 3 vault slice |
| S4 | A record-path write adds nothing to a control-plane table inside the record's transaction, so R13 stays true. A slice that must do so says how it behaves for an external tenant. | p2/18, p2/30, Phase 3 |
