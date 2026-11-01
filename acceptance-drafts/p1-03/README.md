# Acceptance drafts — P1.03 kernel metamodel and core metadata package

Spec: [`../../specs/p1/03-kernel-metadata.md`](../../specs/p1/03-kernel-metadata.md) (reviewed
2026-11-01). Rewritten for that review: Kelta Next has its own database (spec 02) with no system
tenant and no shared rows, so every tenant has its own system definition rows (C26); and only the
validator and error-envelope rules run on record CRUD of a user collection are `@contract`
(Q22, §6). Every other draft here is a Kelta Next suite and runs on Kelta Next only.

**Status (build 2026-11-01).** Slice 03 is built (kn-core `v0.5.0`).

- `kn/platform/package-rows.sh` is ported to kn-acceptance `kn/platform/` (kn-acceptance#7),
  with P1.02's `lib.sh` beside it, and removed from here. It passes on kn-dev's dev stack (12
  cases, twice in a row).
- `api/validation.spec.ts` (`@contract`) is merged into kn-acceptance's
  `api/tests/errors/validation.spec.ts` on branch `feature/p1-03-contract-validation`, on top of
  the `api/` suite (kn-acceptance#3, not on `main` yet). It passed on today's Kelta twice, each
  time on a fresh stack (`make contract-oracle`: 54 `@contract` tests, 0 failed). It lands
  when #3 does; this draft stays until then. The test titles there follow that file's style;
  spec §6 names them.
- Every other draft here has not run: each waits for the slices below.

## Where each file goes

The folders mirror the kn-acceptance destinations, because spec §6 puts a `validation.spec.ts`
in two suites.

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | shared environment and helpers | — |
| `api/validation.spec.ts` | `api/`, merged into `tests/errors/validation.spec.ts` | `@contract`: today's Kelta first, then Kelta Next | R8, R9, R10, R12–R17 |
| `kn/api/validation.spec.ts` | `kn/api/` | Kelta Next suite | R6, R7, R24, C8 |
| `kn/api/system-collections.spec.ts` | `kn/api/` | Kelta Next suite | R1–R5, R18–R20, C3, C5, C22, C23, C24, C26, C31 |
| `metadata-contract/field-types.spec.ts` | `metadata-contract/` | Kelta Next suite | C6 |
| `metadata-contract/history.spec.ts` | `metadata-contract/` | Kelta Next suite | R31, C13, C14, C15 |
| `kn/platform/config-broadcast.sh` | `kn/platform/` | Kelta Next suite; bash + curl + jq, two or more replicas | R25, R26, R27, C16 (spec 05 R22) |
| ~~`kn/platform/package-rows.sh`~~ | `kn/platform/` (ported, kn-acceptance#7) | Kelta Next suite; bash + psql, sources `lib.sh` | R2, R21, R22, C1, C4, C5, C20, C30 |

Cases, by name (Playwright titles; for the scripts, what a `PASS`/`FAIL`/`SKIP` line starts with):

| File › case | Row |
|---|---|
| `api/validation.spec.ts › several invalid fields give several errors` | R8 |
| `api/validation.spec.ts › an enum value outside the list is refused`, `› a too-long value is refused` | R9 |
| `api/validation.spec.ts › each error carries code, pointer and requestId` | R10 |
| `api/validation.spec.ts › wrong value types are refused per type` | R12 |
| `api/validation.spec.ts › numeric and boolean strings are coerced` | R13 |
| `api/validation.spec.ts › defaults fill absent fields` | R14 |
| `api/validation.spec.ts › a duplicate unique value is refused` | R15 |
| `api/validation.spec.ts › an unresolved reference is refused with meta` | R16 |
| `api/validation.spec.ts › an unknown attribute is ignored` | R17 |
| `kn/api/validation.spec.ts › system-maintained field refuses an API value` | R6 |
| `kn/api/validation.spec.ts › fields.collectionId is immutable` | R7 |
| `kn/api/validation.spec.ts › the number alias is stored as DOUBLE` | R24 |
| `kn/api/validation.spec.ts › a field-level immutable field accepts its stored value` | C8 |
| `kn/api/system-collections.spec.ts › every listed system collection answers a list read` | R1 |
| `kn/api/system-collections.spec.ts › a created system record carries the four audit fields` | R2 |
| `kn/api/system-collections.spec.ts › create stamps audit fields`, `› update keeps createdBy and createdAt` | R3 |
| `kn/api/system-collections.spec.ts › read-only collections refuse every write` | R4 |
| `kn/api/system-collections.spec.ts › server-only fields are never served` | R5 |
| `kn/api/system-collections.spec.ts › another tenant's system record is 404` | R18 |
| `kn/api/system-collections.spec.ts › each tenant reads its own system definitions` | R19 |
| `kn/api/system-collections.spec.ts › tenants lists only the caller's tenant` | R20 |
| `kn/api/system-collections.spec.ts › collections outside the installed packages are 404` | C3 |
| `kn/api/system-collections.spec.ts › system field rows carry catalog keys and descriptions` | C5 |
| `kn/api/system-collections.spec.ts › a foreign tenantId is refused` | C22 |
| `kn/api/system-collections.spec.ts › systemCollection cannot be set through the API`, `› system definition rows refuse API writes` | C23 |
| `kn/api/system-collections.spec.ts › a user collection cannot take a system collection name` | C24 |
| `kn/api/system-collections.spec.ts › each tenant has its own system definition rows` | C26 |
| `kn/api/system-collections.spec.ts › tenants and users carry no settings, limits or IP allowlist attribute` | C31 |
| `metadata-contract/field-types.spec.ts › field-types lists the basic types and refuses writes` | C6 |
| `metadata-contract/history.spec.ts › a no-op update writes no version` | R31 |
| `metadata-contract/history.spec.ts › a version names the caller and source API` | C13 |
| `metadata-contract/history.spec.ts › history lists versions newest first`, `› diff shows the changed field`, `› revert restores and writes a new version`, `› revert to the current state writes nothing`, `› history outlives the record` | C14 |
| `metadata-contract/history.spec.ts › record-versions has no system-collection rows` | C15 |
| `config-broadcast.sh › a field added on pod A is used on pod B` | R25 |
| `config-broadcast.sh › a system record changed on pod A is fresh on pod B` | R26 |
| `config-broadcast.sh › read-after-write on the writing pod` | R27 |
| `config-broadcast.sh › a field deleted on pod A is gone on pod B` | C16 |
| `package-rows.sh › each tenant has one active definition row per served system collection`, `› field rows follow the projection`, `› indexed means unique or reference`, `› constraints keys are the known six` | R21 |
| `package-rows.sh › audit field rows come first` | R2 |
| `package-rows.sh › a second migrate keeps every id` | R22 |
| `package-rows.sh › kernel and package rows exist after migrate` | C1 |
| `package-rows.sh › a second migrate writes nothing` | C4 |
| `package-rows.sh › system field types are catalog keys` | C5 |
| `package-rows.sh › core records have provenance rows` | C20 |
| `package-rows.sh › the migrate report names each tenant`, `› a second migrate reports nothing` | C30 |

Every other row of §6 is a kn-core or kn-sdk-rust test, a router golden that slice 08 replays,
or has no Phase 1 test (R32, the withdrawn R33); none is repeated here. The `ConfigChanged`
events themselves (`kn.config.<collection>.changed.<tenantId>` and the platform
`kn.config.<resource>.changed`) are internal subjects: no draft here reads NATS.
`config-broadcast.sh` checks propagation black-box, by writing through one replica and reading
through another; spec 05's `config-events.spec.ts` covers the events.

## When each one runs

- **`@contract` (`api/validation.spec.ts`)**: on today's Kelta now, through kn-acceptance's
  `make contract-oracle` (it must pass twice in a row, each time on a fresh stack); on Kelta Next
  at the Phase 1 gate. Its user collections are fixtures made through each stack's own
  `collections` and `fields` admin API; that fixture is not contract.
- **HTTP Kelta Next suites**: at the Phase 1 gate. Slice 03 delivers libraries and the
  `migrate` step; slice 08 mounts the HTTP behavior, and the drafts also need slices 06, 07, 09a
  and 10 for tenants, collections, fields and tokens, and slice 04 for `setting-values`, the
  Phase 1 core-package collection in `system-collections.spec.ts`'s defaults (spec Q2). R6's and
  C8's cases each create their own tenant field with the flag under test (`systemMaintained`,
  field-level `immutable`), so they run when slice 07 lands: its field API accepts both flags on
  a tenant's own field (spec kernel contract).
- **`package-rows.sh`**: as soon as `kn-core migrate` has the `load-core-metadata-package` step.
- **`config-broadcast.sh`**: once slices 05, 07 and 08 have landed, on two replicas.

Cases that wait on a later slice stay in and `SKIP` with that reason:

| Case | Waits for |
|---|---|
| `server-only fields are never served` | each probed collection's slice (Phase 3 credentials, Phase 5 connected apps) |
| `a user collection cannot take a system collection name: setting-values` | slice 04, which ships `setting-values` (spec 04 value contract; Q2) |
| `record-versions has no system-collection rows` | `core.audit.record-versions` (Phase 2) |
| `package-rows.sh`, the `PACKAGE_COLLECTIONS` pairs | a pair is checked once its table exists; the PASS line names the ones not checked yet |

The cross-tenant cases skip without a second tenant (`TENANT_B_BASE_URL`, `TENANT_B_TOKEN`); the
`package-rows.sh` migrate cases skip without `MIGRATE_CMD`; the `config-broadcast.sh`
cross-replica cases skip when `POD_URLS` names one replica.

Output: the shell scripts print one `PASS`, `FAIL` or `SKIP` line per case, then the detail, and
exit non-zero only when a case failed (P1.02's convention). The Playwright specs report through
Playwright.

## Fixtures

- The HTTP drafts make their own user collections with random names (`acc_p103_…`) and delete
  them at the end (`DELETE /api/collections/{id}?force=true`). They never change a system
  definition row: the C23 case sends the stored values back.
- The fixture calls use the shapes kn-acceptance's `api/support/collections.ts` and
  `errors-support.ts` use, which pass on today's Kelta: `POST /api/fields` with `collectionId`,
  a LOOKUP's target as the `referenceCollectionId` relationship, `relationshipName`,
  `constraints`, `uniqueConstraint`, `systemMaintained`. Kelta Next keeps `collections` and
  `fields` field for field (spec kernel contract); if slice 07 changes them, only `support.ts`
  changes.
- Numeric bounds read `Value must be >= 0.0`: today renders the bound from a double, as
  kn-acceptance's `api/tests/errors/validation.spec.ts` records, and Kelta Next serves today's
  text unchanged (R9, Q24).
- `package-rows.sh` plants one tenant with no content, as the superuser (random UUIDv7-shaped
  id, slug `acc-…`, status `ACTIVE`), runs migrate, which must install the core package into it,
  and removes it on exit with every row that names it (P1.02's `lib.sh`). The fixture fills
  `name` and `edition`, which slice 03 adds to `tenant`; `edition` is the first `tier` code when
  that table exists.

## Landing in kn-acceptance

- `api/validation.spec.ts` merges into `api/tests/errors/validation.spec.ts` and switches to that
  suite's support: `fixtures.ts` (`api`), `errors-support.ts` (`createCollectionWithFields`,
  `expectError`, `expectErrorReply`) and `collections.ts`. That file already has four
  `@contract` tests (`nullable`, `type` on a BOOLEAN, `reference`, several problems in one
  create), which cover parts of R8, R9, R10, R12 and R16: keep one test per behavior. Its
  reference tests for `maxLength`, `pattern`, `minValue` and `unique` may take the tag instead
  of a copy; its `enum` test uses `PICKLIST`, a Phase 2 type on Kelta Next, so the contract
  `enum` case is the draft's `STRING` with `enumValues`. Update `api/README.md`'s `@contract`
  table (41 tests today; the target is 50 to 80).
- The Kelta Next suites go under `kn/api/`, `kn/platform/` and `metadata-contract/` (spec §6;
  `metadata-contract/` keeps its top-level name because `inventory/gen/check.py` names it).
  kn-acceptance's README still says where Kelta Next's own tests live is not decided: the first
  one to land updates that row.
- `package-rows.sh` sources `lib.sh` from its own folder there (P1.02's lib lands in
  `kn/platform/` too); `KN_PLATFORM_LIB` overrides the path.

## Running

### `@contract` on today's Kelta

From a container on kn-acceptance's compose network (`make up seed` first):

```bash
export API_BASE_URL=http://kelta-gateway:8080/<tenant slug>
export API_TOKEN=<tenant admin token>
npx playwright test api/validation.spec.ts
```

### Kelta Next

```bash
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export TENANT_B_BASE_URL=http://<kn edge>/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>
export API_USER_ID=<platform user id behind API_TOKEN>        # optional, history.spec.ts
npx playwright test api/ kn/api/ metadata-contract/

# Two or more replicas, each addressed on its own public listener with the same bearer token a
# client sends through the edge (spec §6). The all-in-one `kn` serves the edge routes itself.
POD_URLS=http://<replica 1>:8080/<tenant A slug>,http://<replica 2>:8080/<tenant A slug> \
kn/platform/config-broadcast.sh

export PGHOST=postgres PGDATABASE=<db> ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
export MIGRATE_CMD="docker compose -p <project> run --rm --no-deps -T kn-migrate"
kn/platform/package-rows.sh
```

Run each once per topology: split (`kn-core` replicas) and all-in-one (`kn`, two processes).
`config-broadcast.sh` needs two processes in both; one process shows only read-after-write.
`MIGRATE_CMD` must keep migrate's stdout and stderr apart (`-T`, no TTY): stdout is the report.

## First-run notes

- If today's Kelta refuses a fixture attribute the `@contract` draft uses (`defaultValue` for
  R14, `constraints.enumValues` on a `STRING` field for R9), fix the fixture, not the
  expectation. If today's Kelta refuses an enum on a `STRING` field, the `enum` case moves to the
  Phase 2 field-types slice with `PICKLIST` (spec §6).
- `package-rows.sh` reads the loader's report from migrate's stdout (spec Loader contract →
  Report format): `"kind": "item"` lines, then one `"kind": "summary"` line; logs are on stderr.
  Any other stdout line fails the migrate case. It checks up front that the columns it reads
  exist (spec Tables → Column names) and stops with one `FAIL` naming any that do not.

## Limits

- **The `@contract` enum case** puts `constraints.enumValues` on a `STRING` field because
  Phase 1 has no `PICKLIST` (spec Q5, §6). (build 2026-11-01) Today's Kelta accepts it and
  answers `400 enum` "Value must be one of: draft, done", so it stays `@contract`.
- **What a second migrate reads** is not visible black-box. `package-rows.sh` checks that it
  reports and writes nothing; kn-core's `second_run_reads_only_package_install` checks that it
  reads only `package_install`.
- **P1.02's fixture tenants** (`lib.sh`, `plant_tenant`) fill `tenant.name` and `edition` and
  default `status` to `ACTIVE` (build 2026-11-01), so `package-rows.sh` uses `plant_tenant`.
