# Acceptance drafts — P1.02 `kn-db`

Spec: [`../../specs/p1/02-kn-db.md`](../../specs/p1/02-kn-db.md) (reviewed 2026-11-01).
Destination: a **Kelta Next suite** in kn-acceptance `platform/`. These run on Kelta Next only:
nothing in slice 02 is the external contract, so no case is `@contract` and none runs on
today's Kelta (spec Q15). **None has run on a Kelta Next stack yet**: kn-core has no migrations
until slice 02 is built. Each script ran once on a hand-built PostgreSQL 15 database that
follows the spec's role and policy contracts, with a psql stand-in for `kn-core migrate`.

These are SQL probes and compose runs, not HTTP tests: tenant isolation in the database and the
migrate job have no HTTP surface. They need a superuser connection to the stack's Postgres.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `lib.sh` | sourced helpers: connections, catalog discovery, fixtures, output | — |
| `provision-probe-role.sql` | psql, once per stack, as superuser | setup for `rls-isolation.sh` |
| `rls-isolation.sh` | bash + psql | R2, R11 |
| `rls-pinned.sh` | bash + psql | R10, on the stack's real policies and pin function |
| `schema-conventions.sh` | bash + psql, catalog only | R1, C10, C12, on the composed schema |
| `migrate-job.sh` | bash + compose + psql | R14, R15, R16, R20, C13, C19 |

Cases, by name (the name is what a `PASS`/`FAIL`/`SKIP` line starts with):

| Script › case | Row |
|---|---|
| `rls-isolation.sh › app role is neither superuser nor BYPASSRLS` | R11 |
| `rls-isolation.sh › every service session is the app role` | R11 |
| `rls-isolation.sh › bound to A, reads return only A` | R2 |
| `rls-pinned.sh › pinned role sees only its tenant with no, empty or foreign binding` | R10 |
| `rls-pinned.sh › pinned role reads nothing from tenant_db_role or any platform table` | R10 |
| `rls-pinned.sh › kn_pinned_tenant() is SECURITY DEFINER, STABLE, …` | policy contract |
| `schema-conventions.sh › tenant is self-scoped by one tenant_isolation policy that reads the pin` | R1 |
| `schema-conventions.sh › every tenant table has RLS forced and one tenant_isolation policy that reads the pin` | R1, C12 |
| `schema-conventions.sh › every platform table has RLS forced and no policy` | R1, C12 |
| `schema-conventions.sh › every id column is uuid with no default` | C10 |
| `migrate-job.sh › migrate exits 0` | R14 |
| `migrate-job.sh › second run adds no history rows and leaves the schema unchanged` | R16 |
| `migrate-job.sh › rows written before migrate survive it` | R20 |
| `migrate-job.sh › history recorded in _kn_migrations_core` | C13 |
| `migrate-job.sh › bad database password exits non-zero` | R15 |
| `migrate-job.sh › two concurrent runs both succeed with no duplicate history` | C19 |

Every other row of §6 is a kn-sdk-rust or kn-core integration test on a `sqlx::test` database
and is not repeated here. `rls-pinned.sh` and `schema-conventions.sh` overlap kn-db's
`pinned_role_*` tests and `check_catalog` on purpose: those run on tables a test creates or on
one repo's migrations; these run on the stack's database after every migrator ran.

## How the probes find what to check

- **Tables come from the catalog**, never from a list: every table in `SCHEMAS` (default
  `public`), classified by the spec's terms. `tenant` is self-scoped; a table with a `tenant_id`
  column is a tenant table; every other table is a platform table. The sqlx history tables
  (`_kn_migrations_<repo>`) and extension tables are left out. At slice 02 `tenant` is the only
  kn-core table; tables later slices add join the checks with no change here.
- **Fixture tenants** are inserted by the superuser with random UUIDv7-shaped ids, so reruns and
  concurrent runs never collide, and are removed on exit with every row that names them (also
  rows a post-migrate step installed into them, and a data schema named for them). A fixture
  insert fills every `NOT NULL` column without a default that it knows (`id`, `slug`,
  `data_schema`, `status`, `updated_at`, and from slice 03 `name`, `edition`, `created_at`) and
  skips any of them the schema does not have; if a later slice adds another, the script stops
  and names the column.
- **Reads that should be empty report how many checks were not vacuous**: R2 says how many
  tenant tables hold another tenant's rows, and the pinned case binds each tenant table to a
  tenant that has rows there.

Output: one `PASS`, `FAIL` or `SKIP` line per case, then the detail. A script exits non-zero
only when a case failed; a script that stops before its verdict (bad connection, missing role)
prints one `FAIL` line saying so. `SKIP` means there was nothing to check yet (for example no
platform table at slice 02).

## Prerequisites

1. A Kelta Next stack started from kn-dev's pinned `distribution.yaml`: Postgres 15 or later,
   the two roles and the database provisioned by the compose init script (spec "Database and
   role contract"), the `kn-migrate` one-shot service completed, and `kn-core serve` (or the
   all-in-one `kn`) running and connected, since R11 counts its sessions.
2. A superuser login on that Postgres (`ADMIN_USER`), reachable from the runner. The probes
   connect to Postgres directly, never through PgBouncer.
3. The probe role, once per stack, after `kn-migrate`:

   ```bash
   PGHOST=postgres PGDATABASE=<db> PGUSER=<superuser> PGPASSWORD=<pw> \
   psql -X -v ON_ERROR_STOP=1 -v probe_user=acc_probe -v probe_password="$PROBE_PASSWORD" \
        -f provision-probe-role.sql
   ```

   It is RLS-bound, unpinned and a member of no role, and may read every table, including those
   later migrations create (default privileges for `kn_platform`). `rls-isolation.sh` checks
   that shape before it reads.
4. A runner on the stack's compose network with `bash` 4.4+, `psql` 15+, GNU coreutils and,
   for `migrate-job.sh`, `docker compose`.

Common environment (see `lib.sh`):

```bash
export PGHOST=postgres PGPORT=5432 PGDATABASE=<db>
export ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
export PROBE_USER=acc_probe PROBE_PASSWORD=<probe pw>   # rls-isolation.sh only
# optional: SCHEMAS=public  TENANT_STATUS=ACTIVE  TENANT_EDITION=acc  PSQL_TIMEOUT=30
```

## Running

```bash
./schema-conventions.sh
APP_ROLE=<app role> ./rls-isolation.sh          # SESSION_USER_EXEMPT=<monitoring login>,… if any
./rls-pinned.sh

COMPOSE="docker compose -p <project>"
export MIGRATE_CMD="$COMPOSE run --rm --no-deps -T kn-migrate"
export MIGRATE_BAD_PASSWORD_CMD="$COMPOSE run --rm --no-deps -T -e DATABASE_PASSWORD=wrong-password kn-migrate"
# Optional, makes C19 race two runs on a new, empty database; $FRESH_DATABASE is set by the script.
export MIGRATE_FRESH_CMD="$COMPOSE run --rm --no-deps -T \
  -e DATABASE_URL=postgres://<app role>@postgres:5432/\$FRESH_DATABASE kn-migrate"
./migrate-job.sh
```

`kn-migrate` runs `kn-core migrate` in the split topology and `kn migrate` in the all-in-one
one (spec C15, Q7). Run every script once per topology. `MIGRATE_FRESH_CMD` relies on
`DATABASE_PASSWORD` coming from the service's environment; if the stack puts the password in
`DATABASE_URL`, put it in the override URL too.

Upgrades (R20 across releases): point `MIGRATE_CMD` at the next release's image while the stack
still runs the current one. The fixture tenant is written before the first run, so that run is
the upgrade and the case reads the row back after it. The release-to-release upgrade check in
§6 starts once kn has a second release with a schema.

## What the probes do not do

- They never connect as the app role: the probe role stands in for it in `rls-isolation.sh`,
  and `rls-pinned.sh` creates its own throwaway login.
- They write only their own fixtures (tenants, one pin row, one throwaway role, one throwaway
  database in `migrate-job.sh`), as the superuser, and remove them on exit. Every read the probe
  role makes under a tenant binding runs in a transaction that is rolled back.
- They do not test what the kn-sdk-rust and kn-core integration tests own (R3–R9, R12, R13,
  R17–R19, C1–C9, C11, C14–C18, C20–C22).

## Open points in spec 02

These need an answer in the spec before the probes run on a built slice 02:

- **`tenant_db_role` breaks the conventions as written.** The policy contract keeps today's
  shape (`role_name text PRIMARY KEY`, `tenant_id`) and calls it a platform table, but a
  `tenant_id` column makes it a tenant table by the spec's own terms (no `tenant_isolation`
  policy, so convention 4 fails) and a `text` primary key breaks convention 1.
  `schema-conventions.sh` fails on that shape, and so would `check_catalog`. A shape that passes:
  `id uuid PRIMARY KEY`, `role_name text UNIQUE`, the tenant reference under another name (for
  example `pinned_tenant_id`). `rls-pinned.sh` finds the reference column by its foreign key, so
  it works with either.
- **Migration 0001 needs more than `tenant`.** The policy on `tenant` calls `kn_pinned_tenant()`,
  which reads `tenant_db_role`, so 0001 creates both; Q7 says "only `tenant`".
- **The history tables are outside the conventions.** sqlx creates `_kn_migrations_<repo>`
  (`version bigint` key, no RLS) as `kn_platform`. `_kn_migrations_core` exists before 0001's
  default privileges, so the app role gets no grant on it; a module's history table is created
  after them, so the app role gets DML on it and could rewrite that history outside a
  `PlatformTx`. The probes leave the history tables out; the spec should exempt them by name and
  say how module history tables are protected (force RLS on them, or revoke the grant).
- **`tenant.status` is not in `0001`.** Slice 03 adds it with the kernel's values (a `CHECK`
  on the upper-case `PROVISIONING`, `ACTIVE`, `SUSPENDED`, `DECOMMISSIONED`), and `name` and
  `edition` with no default. (build 2026-11-01) Done: `plant_tenant` fills `name` and `edition`
  (the first `tier` code once that table exists, else `TENANT_EDITION`, default `acc`) and
  `TENANT_STATUS` defaults to `ACTIVE`. `lib.sh` is ported to kn-acceptance `kn/platform/lib.sh`
  (kn-acceptance#7), which slice 03's `package-rows.sh` sources; this copy matches it.
