# Acceptance drafts — P1.03 kernel metamodel and core metadata package

Spec: [`../../specs/p1/03-kernel-metadata.md`](../../specs/p1/03-kernel-metadata.md).
Destination: kn-acceptance `api/`, `platform/` and `metadata-contract/` (Phase 0 step 5).
**None of these has run yet.** A draft enters kn-acceptance only after it passes on today's
Kelta, started from published images by kn-acceptance's own compose file. The new-stack-only
cases enter with the first kn build that serves them.

Slice 03 delivers libraries and the `migrate` step; the HTTP behavior these drafts check is
mounted by slice 08. So on kn the HTTP drafts first run at the Phase 1 gate (they also need
slices 06, 07, 09a and 10 for tenants, collections, fields and tokens). `package-rows.sh` can
run as soon as `kn-core migrate` applies the package.

| File | Kind | Covers | Today's stack |
|---|---|---|---|
| `support.ts` | shared environment and helpers | — | — |
| `system-collections.spec.ts` | Playwright `request` spec | R1–R5, R18–R20; C3, C5, C6, C22, C23, C24 | R rows should pass; C rows new-stack only |
| `validation.spec.ts` | Playwright `request` spec | R6–R10, R12–R17, R24; C8 | R rows should pass; C8 new-stack only and needs `FIELD_IMMUTABLE_PROBE` |
| `history.spec.ts` | Playwright `request` spec | R31 (no-op update), C13, C14, C15 | new-stack only |
| `config-broadcast.sh` | bash + curl + jq, two replicas | R25, R26, R27; C16 | should pass, except the field-delete case: XFAIL (spec C16) |
| `package-rows.sh` | bash + psql, superuser reads | R2, R21, R22, R33; C1, C4, C5, C20 | R rows should pass; C rows new-stack only |

The shell scripts print one `PASS`, `FAIL`, `XFAIL` or `SKIP` line per case and exit non-zero
only on `FAIL`. The Playwright specs report through Playwright. `STACK=kn` turns on the
new-stack-only cases; with the default `STACK=today` they are skipped. `SHOW_TODAY=1` runs them
on today's stack too, to show the behavior each deliberate change replaces (expect failures;
never in CI).

Every draft makes its own fixtures with random names (`acc_p103_…` user collections) and
deletes them at the end. They never write to a system definition row: the one case that
PATCHes one (`system definition rows refuse API writes`) sends the stored value back and runs
only with `STACK=kn` or `SHOW_TODAY=1`.

## First-run notes

- The fixture field shapes in `validation.spec.ts` follow today's `fields` collection
  (`constraints`, `uniqueConstraint`, `defaultValue`, `referenceTarget`, `systemMaintained`).
  If a first run on today's stack shows a different accepted shape (for example for
  `defaultValue`), fix the fixture, not the expectation.
- Number messages: the reference formats a bound from a `Double`, so `maxValue` may read
  `Value must be <= 100.0`. The draft accepts both forms; the kn spec R9 pins the reference's
  exact text, which the first run records.
- A collection the stack does not serve (404 on a read) is skipped in the read-only and
  server-only cases, so the same defaults work on today's stack (all 95 collections) and kn at
  the Phase 1 gate (the kernel plus `migration-runs` and `migration-steps`).

## Running on today's stack

The HTTP specs go through the gateway. Run them from a container on the kn-acceptance compose
network:

```bash
export API_BASE_URL=http://kelta-gateway:8080/<tenant A slug>
export API_TOKEN=<tenant A admin token from the suite's auth setup>
export TENANT_B_BASE_URL=http://kelta-gateway:8080/<tenant B slug>   # optional
export TENANT_B_TOKEN=<tenant B admin token>                          # optional
npx playwright test system-collections.spec.ts validation.spec.ts
SHOW_TODAY=1 npx playwright test history.spec.ts      # optional: today has no history
```

`config-broadcast.sh` needs two worker replicas (`docker compose up --scale kelta-worker=2`)
and talks to each directly. The worker trusts the gateway's forwarded identity headers, so put
those in the headers file:

```bash
cat > /tmp/p103-headers <<'EOF'
X-Tenant-ID: <tenant A id>
X-Tenant-Slug: <tenant A slug>
X-Forwarded-User: <tenant A admin email>
X-User-Id: <tenant A admin user id>
X-User-Type: INTERNAL
EOF
POD_A_URL=http://<worker replica 1>:8080 POD_B_URL=http://<worker replica 2>:8080 \
POD_HEADERS_FILE=/tmp/p103-headers ./config-broadcast.sh
```

These are the identity headers today's gateway sets
(`kelta-gateway/src/main/java/io/kelta/gateway/filter/HeaderTransformationFilter.java:43-49`).
If the worker's in-controller permission checks want more (roles, profile), copy what the
gateway sends for the same token. `package-rows.sh` uses the P1.02 connection
variables and migrate command:

```bash
export PGHOST=postgres PGDATABASE=<db> ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
export MIGRATE_CMD="docker compose -p <project> run --rm --no-deps -T \
  -e SPRING_PROFILES_ACTIVE=migrate -e SPRING_MAIN_WEB_APPLICATION_TYPE=none kelta-worker"
./package-rows.sh
```

Today the system-collection seeder runs on every worker start, including the migrate run, so
the second-migrate case exercises it.

## Running on the new stack

```bash
export STACK=kn
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<token>
export TENANT_B_BASE_URL=http://<kn edge>/<tenant B slug> TENANT_B_TOKEN=<token>
export API_USER_ID=<platform user id behind API_TOKEN>               # optional, history.spec.ts
npx playwright test system-collections.spec.ts validation.spec.ts history.spec.ts

printf 'Authorization: Bearer %s\n' "$API_TOKEN" > /tmp/p103-headers
POD_A_URL=http://<kn-core replica 1>:8080/<tenant A slug> \
POD_B_URL=http://<kn-core replica 2>:8080/<tenant A slug> \
POD_HEADERS_FILE=/tmp/p103-headers ./config-broadcast.sh

export MIGRATE_CMD="docker compose -p <project> run --rm --no-deps -T kn-migrate"
./package-rows.sh
```

Run each once per topology: split (`kn-core` replicas) and all-in-one (`kn`, two replicas). In
the all-in-one topology `config-broadcast.sh` still needs two processes; one process can only
show read-after-write.
