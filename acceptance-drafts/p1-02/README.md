# Acceptance drafts — P1.02 `kn-db`

> **Stale (2026-11-01).** These drafts were written for the first draft of spec 02, which copied
> today's schema (shared system rows, parent-`EXISTS` child policies, fixtures in today's
> tables). Spec 02 now gives Kelta Next its own database and schema; these drafts are rewritten
> against it once it is reviewed (spec 02 Q15), and run on Kelta Next only.

Spec: [`../../specs/p1/02-kn-db.md`](../../specs/p1/02-kn-db.md). Destination: kn-acceptance
`platform/` (Phase 0 step 5). **None of these has run yet.** A draft enters kn-acceptance only
after it passes on today's Kelta, started from published images by kn-acceptance's own compose
file.

These are SQL probes and compose runs, not HTTP tests: tenant isolation in the database and the
migrate job have no black-box HTTP surface. They need a superuser connection to the stack's
Postgres, which kn-acceptance's compose stack has (the harness's `KeltaStack` does the same).

| File | Kind | Covers | Today's stack |
|---|---|---|---|
| `provision-probe-role.sql` | psql, run once as superuser | setup | — |
| `lib.sh` | sourced helpers | — | — |
| `rls-isolation.sh` | bash + psql | R1–R4, R6, R7, R10, R15 | should pass |
| `rls-pinned.sh` | bash + psql | R9, C10 | should pass, except one XFAIL (the V214/V222 pin gap, spec Q15) |
| `rls-fail-closed.sh` | bash + psql | C2, C15 | new-stack only; `SHOW_TODAY=1` reports today's fail-open behavior as XFAIL |
| `migrate-job.sh` | bash + compose + psql | R18–R21, R25, C8, C17 | should pass |

Every script prints one `PASS`, `FAIL`, `XFAIL` or `SKIP` line per case and exits non-zero only
on `FAIL`. Fixtures are planted with random ids (two fresh tenants, each with a user, a
non-system collection, a field and a collection version) and removed on exit.

## Prerequisites

1. **The services must connect as a non-superuser app role.** Today's stock
   `docker-compose.yml` connects as the image's superuser `kelta`, which bypasses RLS, so
   `rls-isolation.sh › every service session is the app role` fails there. kn-acceptance's compose
   file must provision an app role the way the harness does
   (`kelta-test-harness/.../KeltaStack.java`: role `kelta_app`, NOSUPERUSER NOBYPASSRLS, owner
   of the database) and point the services at it. The new stack provisions its two roles from an
   init script (spec 02 C16).
2. **Provision the probe role** once per stack:

   ```bash
   PGHOST=postgres PGDATABASE=<db> PGUSER=<superuser> PGPASSWORD=<pw> \
   psql -X -v ON_ERROR_STOP=1 -v probe_user=acc_probe -v probe_password="$PROBE_PASSWORD" \
        -f provision-probe-role.sql
   ```

3. Run from a container on the stack's compose network with `psql` 15+, `bash` 4.4+, `curl`
   and `docker compose` (for `migrate-job.sh`).

Common environment (see `lib.sh`):

```bash
export PGHOST=postgres PGPORT=5432 PGDATABASE=<db>
export ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
export PROBE_USER=acc_probe PROBE_PASSWORD=<probe pw>
export STACK=today            # or kn
```

## Running on today's stack

```bash
APP_ROLE=kelta_app ./rls-isolation.sh
./rls-pinned.sh
SHOW_TODAY=1 APP_ROLE=kelta_app ./rls-fail-closed.sh     # optional: shows the fail-open bug
```

`migrate-job.sh` runs the worker in its migrate profile as a one-off container. The published
JVM image starts through `sh -c`, so pass Spring settings as environment variables, not
arguments:

```bash
COMPOSE="docker compose -p <project>"
export MIGRATE_CMD="$COMPOSE run --rm --no-deps -T \
  -e SPRING_PROFILES_ACTIVE=migrate -e SPRING_MAIN_WEB_APPLICATION_TYPE=none kelta-worker"
export MIGRATE_BAD_PASSWORD_CMD="$COMPOSE run --rm --no-deps -T \
  -e SPRING_PROFILES_ACTIVE=migrate -e SPRING_MAIN_WEB_APPLICATION_TYPE=none \
  -e SPRING_DATASOURCE_PASSWORD=wrong-password kelta-worker"
HISTORY_TABLE=flyway_schema_history HISTORY_KEY=installed_rank \
CHECKSUM_TYPE=integer TAMPER_EXPR="checksum + 1" ./migrate-job.sh
```

The concurrent case boots two migrate containers at once; give the runner enough memory for two
JVMs. The release-to-HEAD upgrade check (`ci/upgrade-seed.sh` and `ci/upgrade-verify.sh`) stays
in kn-acceptance `scripts/`, unchanged; on the new stack it starts once kn has a first release.

## Running on the new stack

```bash
STACK=kn APP_ROLE=<app role> ./rls-isolation.sh
STACK=kn ./rls-pinned.sh
STACK=kn APP_ROLE=<app role> APP_PASSWORD=<app pw> ./rls-fail-closed.sh

COMPOSE="docker compose -p <project>"
export MIGRATE_CMD="$COMPOSE run --rm --no-deps -T kn-migrate"
export MIGRATE_BAD_PASSWORD_CMD="$COMPOSE run --rm --no-deps -T -e DATABASE_PASSWORD=wrong-password kn-migrate"
STACK=kn HISTORY_TABLE=_kn_migrations_core HISTORY_KEY=version \
CHECKSUM_TYPE=bytea TAMPER_EXPR="'\x00'::bytea" ./migrate-job.sh
```

`kn-migrate` is the compose one-shot service that runs `kn-core migrate` (spec 02 C13); in the
all-in-one topology it runs `kn migrate`. Run each script once per topology. The database is
shared by both, so the results should match.

## What the probes deliberately do not do

- They never connect as the services' app role for reads: the probe role stands in for it, with
  no role-level default binding, so each case binds (or blanks) the tenant explicitly. Only
  `rls-fail-closed.sh` uses `APP_PASSWORD`, to show the app role cannot alter a table.
- They never write outside their own fixture rows, and every write a case does under a tenant
  binding is rolled back.
- `migrate-job.sh` tampers with one history checksum and restores it before the next case.
