# Acceptance drafts — P1.03 kernel metamodel and core metadata package

Spec: [`../../specs/p1/03-kernel-metadata.md`](../../specs/p1/03-kernel-metadata.md) (reviewed
2026-11-01). Rewritten for that review: Kelta Next has its own database (spec 02) with no system
tenant and no shared rows, so every tenant has its own system definition rows (C26); and only the
validator and error-envelope rules run on record CRUD of a user collection are `@contract`
(Q22, §6). Every other draft here is a Kelta Next suite and runs on Kelta Next only.

**None of these has run yet.**

## Where each file goes

The folders mirror the kn-acceptance destinations, because spec §6 puts a `validation.spec.ts`
and a `system-collections.spec.ts` in two suites each.

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | shared environment and helpers | — |
| `api/validation.spec.ts` | `api/`, merged into `tests/errors/validation.spec.ts` | `@contract`: today's Kelta first, then Kelta Next | R8, R9, R10, R12–R17 |
| `kn/api/validation.spec.ts` | `kn/api/` | Kelta Next suite | R6, R7, R24, C8 |
| `kn/api/system-collections.spec.ts` | `kn/api/` | Kelta Next suite | R1–R5, R18–R20, C3, C5, C22, C23, C24, C26, C31 |
| `metadata-contract/system-collections.spec.ts` | `metadata-contract/` | Kelta Next suite | C6 |
| `metadata-contract/history.spec.ts` | `metadata-contract/` | Kelta Next suite | R31, C13, C14, C15 |
| `kn/platform/config-broadcast.sh` | `kn/platform/` | Kelta Next suite; bash + curl + jq, two replicas | R25, R26, R27, C16 (spec 05 R22) |
| `kn/platform/package-rows.sh` | `kn/platform/` | Kelta Next suite; bash + psql, sources P1.02's [`lib.sh`](../p1-02/lib.sh) | R2, R21, R22, C1, C4, C5, C20, C30 |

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
| `kn/api/system-collections.spec.ts › system definitions are visible from a second tenant` | R19 |
| `kn/api/system-collections.spec.ts › tenants lists only the caller's tenant` | R20 |
| `kn/api/system-collections.spec.ts › collections outside the installed packages are 404` | C3 |
| `kn/api/system-collections.spec.ts › system field rows carry catalog keys and descriptions` | C5 |
| `kn/api/system-collections.spec.ts › a foreign tenantId is refused` | C22 |
| `kn/api/system-collections.spec.ts › systemCollection cannot be set through the API`, `› system definition rows refuse API writes` | C23 |
| `kn/api/system-collections.spec.ts › a user collection cannot take a system collection name` | C24 |
| `kn/api/system-collections.spec.ts › each tenant has its own system definition rows` | C26 |
| `kn/api/system-collections.spec.ts › tenants and users carry no settings, limits or IP allowlist attribute` | C31 |
| `metadata-contract/system-collections.spec.ts › field-types lists the basic types and refuses writes` | C6 |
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
| `package-rows.sh › the migrate report names each tenant`, `› a second migrate reads only package_install` | C30 |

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
  and 10 for tenants, collections, fields and tokens.
- **`package-rows.sh`**: as soon as `kn-core migrate` has the `load-core-metadata-package` step.
- **`config-broadcast.sh`**: once slices 05, 07 and 08 have landed, on two replicas.

Cases that wait on a later slice stay in and `SKIP` with that reason:

| Case | Waits for |
|---|---|
| `server-only fields are never served` | each probed collection's slice (Phase 3 credentials, Phase 5 connected apps) |
| `read-only collections refuse every write: migration-steps`, `a user collection cannot take a system collection name: migration-steps` | slice 07, which ships `migration-runs` and `migration-steps` (Q2) |
| `record-versions has no system-collection rows` | `core.audit.record-versions` (Phase 2) |
| `a field-level immutable field accepts its stored value` | a collection with a field-level immutable field (`FIELD_IMMUTABLE_PROBE`); none in Phase 1 |
| `package-rows.sh`, the `PACKAGE_COLLECTIONS` pairs | a pair is checked once its table exists; the PASS line names the ones not checked yet |

The cross-tenant cases skip without a second tenant (`TENANT_B_BASE_URL`, `TENANT_B_TOKEN`); the
`package-rows.sh` migrate cases skip without `MIGRATE_CMD`.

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

# Two replicas, addressed directly. The headers file holds whatever authenticates a tenant
# admin on one replica without the edge.
HEADERS="$(mktemp)"
printf 'Authorization: Bearer %s\n' "$API_TOKEN" >"$HEADERS"
POD_A_URL=http://<replica 1>:8080/<tenant A slug> \
POD_B_URL=http://<replica 2>:8080/<tenant A slug> \
POD_HEADERS_FILE="$HEADERS" kn/platform/config-broadcast.sh

export PGHOST=postgres PGDATABASE=<db> ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
export MIGRATE_CMD="docker compose -p <project> run --rm --no-deps -T kn-migrate"
kn/platform/package-rows.sh
```

Run each once per topology: split (`kn-core` replicas) and all-in-one (`kn`, two processes).
`config-broadcast.sh` needs two processes in both; one process shows only read-after-write.
`package-rows.sh`'s last case also counts table scans during the second migrate, so no other
client may read the definition tables meanwhile: run it on an idle stack, or set `SCAN_CHECK=0`.

## First-run notes

- If today's Kelta refuses a fixture attribute the `@contract` draft uses (`defaultValue` for
  R14, `constraints.enumValues` on a `STRING` field for R9), fix the fixture, not the
  expectation. If no Phase 1 type can carry an enum on today's Kelta, the `enum` case cannot be
  `@contract` before Phase 2 (open point 1).
- `package-rows.sh` reads the loader's report from the migrate output: every line that is a JSON
  object with an `action` key. It checks up front that the columns it reads exist and stops with
  one `FAIL` naming any that do not; fix the probe if kn names them otherwise.

## Open points in spec 03

These need an answer in the spec, or a decision at the first run:

1. **Which type carries an enum in a `@contract` test.** Phase 1 has no `PICKLIST` (Q5). The
   draft puts `constraints.enumValues` on a `STRING` field; whether today's `fields` API accepts
   that on a tenant field is unverified.
2. **Tenant-set `systemMaintained` and field-level `immutable`.** The spec does not say whether a
   tenant may set either on its own field (slice 07's field checks). R6's case needs
   `systemMaintained: true`; C8 has no Phase 1 collection and stays `SKIP`, but could use a
   tenant field like R6 if slice 07 accepts `immutable: true`.
3. **The migrate report's format.** "One JSON line per item … and a summary" does not say the
   stream, whether the summary is JSON, or how a report line differs from a JSON log line.
4. **Column names.** R21 says kn's columns "carry the same attributes" without naming them, and
   `package_install` and `package_state` have no column list. The probe assumes today's names
   and compares the install-state tables as whole rows.
5. **C4 counts outbox rows.** Relayed rows are deleted (spec 05), so a count can miss a write;
   the probe reads the `seq` identity sequences of `outbox` and `platform_outbox` instead.
6. **C30 "a second migrate reads only package_install"** is visible black-box only as an empty
   report plus unchanged scan counters, which need an idle stack. A kn-core integration test
   would pin it without that condition.
7. **Test names.** R19's "system definitions are visible from a second tenant" names the
   withdrawn shared rows; the case now checks that each tenant reads its own and gets `404` for
   the other's (suggest "each tenant reads its own system definitions"). C6's case sits in a
   second `system-collections.spec.ts` under `metadata-contract/` (suggest `field-types.spec.ts`).
8. **History resource attributes.** The history contract names `record_version` columns, not the
   `record-versions` attributes; the draft assumes `versionNumber`, `changeType`,
   `changeSource`, `changedBy`, `changedFields`, `snapshot`.
9. **C23 on a `fields` row.** Q9's detail names a collection; the spec does not say which name a
   refused write to a system `fields` row carries, so the draft checks only the code there.
10. **Direct-to-replica calls.** R25–R27 need two replicas addressed directly; which headers
    authenticate on one kn-core replica without the edge is the edge and identity slices' call.
11. **Fixture tenants after slice 03.** `tenant` gains `name` and `edition` with no default (C32),
    and `status` takes the kernel's upper-case values. P1.02's `plant_tenant` does not fill
    either column, so it stops working when slice 03 lands; `package-rows.sh` plants its own.
12. **Spec 05 R22** links `acceptance-drafts/p1-03/config-broadcast.sh`, which is now
    `acceptance-drafts/p1-03/kn/platform/config-broadcast.sh`.
