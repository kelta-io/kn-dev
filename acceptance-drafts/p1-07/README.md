# Acceptance drafts — P1.07 collections, fields, relationships, DDL and reconcile

Spec: [`../../specs/p1/07-collections-fields.md`](../../specs/p1/07-collections-fields.md)
(draft). Only the record CRUD rules on a user collection's table are `@contract` (R14, R16,
R17): they run on today's Kelta first. Every other draft here is a Kelta Next suite and runs on
Kelta Next only, because the collection and field admin API, the table shape and the migrate
report may change (agent guide rule 2).

**None of these has run yet.** `tsc --strict` passes on the TypeScript files with
kn-acceptance's `api/tsconfig.json`; `bash -n` passes on the scripts.

## Where each file goes

The folders mirror the kn-acceptance destinations.

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | shared environment, slice gating and helpers | — |
| `api/user-collection-storage.spec.ts` | `api/`, next to `tests/router-golden/` | `@contract`: today's Kelta first, then Kelta Next | R14, R16, R17 |
| `kn/api/collections.spec.ts` | `kn/api/` | Kelta Next suite | R1–R6, R20–R22, C8, C10, C12–C14, C16, C19, C22 |
| `kn/api/fields.spec.ts` | `kn/api/` | Kelta Next suite | R8–R13, R15, R18, R22, C2, C7–C9, C11, C15, C17, C18, C23 |
| `kn/api/collection-wizard.spec.ts` | `kn/api/` | Kelta Next suite | C20 (Wizard API contract) |
| `kn/api/collection-schema.spec.ts` | `kn/api/` | Kelta Next suite | R22, R23, C16 |
| `kn/platform/user-tables.sh` | `kn/platform/` | Kelta Next suite; bash + curl + jq + psql, sources P1.02's [`lib.sh`](../p1-02/lib.sh) | R14, R16, R17, C1, C3–C6, C17 (Storage contract) |
| `kn/platform/reconcile.sh` | `kn/platform/` | Kelta Next suite; bash + curl + jq + psql + `MIGRATE_CMD` | R24, R25, C21 (Reconcile contract) |

Cases, by name (Playwright titles; for the scripts, what a `PASS`/`FAIL`/`SKIP` line starts with):

| File › case | Rows |
|---|---|
| `api/user-collection-storage.spec.ts › each basic type round-trips through a record` | R14 |
| `api/user-collection-storage.spec.ts › deleting a LOOKUP target clears the reference` | R16 |
| `api/user-collection-storage.spec.ts › deleting a MASTER_DETAIL parent deletes its children` | R17 |
| `kn/api/collections.spec.ts › create fills the platform values` | R3 |
| `kn/api/collections.spec.ts › name is required`, `› name must match the pattern` | R1, R2 |
| `kn/api/collections.spec.ts › a name over 63 characters is refused` | C8 |
| `kn/api/collections.spec.ts › a duplicate name is refused` | R4 |
| `kn/api/collections.spec.ts › a collection cannot be renamed` | R5, C10 |
| `kn/api/collections.spec.ts › a route segment is a reserved name` | R6, C14 |
| `kn/api/collections.spec.ts › path and currentVersion are platform-set` | C19 |
| `kn/api/collections.spec.ts › a new collection has the four audit fields first`, `› audit fields refuse API writes` | C16 |
| `kn/api/collections.spec.ts › every definition change increases currentVersion` | C19 |
| `kn/api/collections.spec.ts › the display field must belong to the collection` | C22 |
| `kn/api/collections.spec.ts › an empty collection deletes without confirmation` | R20 |
| `kn/api/collections.spec.ts › a collection with records needs confirmation` | R21, C12 |
| `kn/api/collections.spec.ts › a referenced collection cannot be deleted` | C13 |
| `kn/api/collections.spec.ts › an inactive collection is not served and keeps its records` | R22 |
| `kn/api/fields.spec.ts › name is required, reserved and patterned` | R8, R9, R10 |
| `kn/api/fields.spec.ts › basic types and aliases are stored canonical` | R11, R12, R13 |
| `kn/api/fields.spec.ts › a Phase 2 type is refused` | R11 |
| `kn/api/fields.spec.ts › a column clash is refused` | C7 |
| `kn/api/fields.spec.ts › a column over 63 bytes is refused` | C8 |
| `kn/api/fields.spec.ts › name, type and reference target cannot change` | C9 |
| `kn/api/fields.spec.ts › a field on a system collection is refused` | C15 |
| `kn/api/fields.spec.ts › a reference target by name or by id fills the other`, `› derived reference attributes` | R18, C17 |
| `kn/api/fields.spec.ts › a reference target must be an active collection` | C18 |
| `kn/api/fields.spec.ts › deleting a field with values needs confirmation`, `› deleting an empty field drops its column` | C11 |
| `kn/api/fields.spec.ts › an inactive field is not served and keeps its values` | R22 |
| `kn/api/fields.spec.ts › turning unique on with duplicates is refused` | C23 |
| `kn/api/fields.spec.ts › a new field is writable at once` | R15, C2 (and spec Q10) |
| `kn/api/collection-wizard.spec.ts › one call creates collection, fields and table` | C20 |
| `kn/api/collection-wizard.spec.ts › an invalid field creates nothing`, `› a taken name creates nothing` | C20 |
| `kn/api/collection-wizard.spec.ts › every error is reported with its pointer` | C20 |
| `kn/api/collection-wizard.spec.ts › package-only keys are refused` | C20 |
| `kn/api/collection-schema.spec.ts › the schema lists active fields in order` | R23, C16 |
| `kn/api/collection-schema.spec.ts › an unknown or inactive collection is 404` | R22, R23 |
| `kn/platform/user-tables.sh › data schema is t_ and the tenant id` | C3 |
| `kn/platform/user-tables.sh › system columns and keys`, `› RLS is forced with one tenant_isolation policy`, `› owned by kn_platform, DML only for the app role` | C4 |
| `kn/platform/user-tables.sh › field columns have their storage type` | R14 |
| `kn/platform/user-tables.sh › field columns are nullable with no default` | C5 |
| `kn/platform/user-tables.sh › column names are stored snake_case` | C6 |
| `kn/platform/user-tables.sh › every field row has its column` | C1 |
| `kn/platform/user-tables.sh › reference keys are composite with SET NULL or CASCADE` | R16, R17 |
| `kn/platform/user-tables.sh › unique and reference indexes` | C17 |
| `kn/platform/reconcile.sh › a second migrate creates nothing`, `› the report lines are well formed` | R24, C21 |
| `kn/platform/reconcile.sh › a missing column is recreated` | R25 |
| `kn/platform/reconcile.sh › an orphan is reported and kept`, `› a type mismatch fails migrate` | C21 |

Rows of §6 that name other folders: R7 and C2 are spec 03's drafts
([`../p1-03/kn/api/system-collections.spec.ts`](../p1-03/kn/api/system-collections.spec.ts),
[`../p1-03/kn/platform/config-broadcast.sh`](../p1-03/kn/platform/config-broadcast.sh)); R19 is
[`../p1-03/api/validation.spec.ts`](../p1-03/api/validation.spec.ts); R26 is P1.05's
`record-events.spec.ts`, now in kn-acceptance `kn/platform/`. Every other row of §6 is a
kn-core or kn-sdk-rust test and is not repeated here.

## When each one runs

`KN_SLICES` lists the Phase 1 slices the stack under test has built; a case whose slices are not
all listed skips with "runs when … lands". Unset, or with `KN_PHASE` 2 or later, it means every
Phase 1 slice: the gate run, where nothing skips for this reason and a missing slice fails.

- Every HTTP case needs 07 and 08: collections, fields and records are served by slice 08's
  engine, router and error envelope (spec Q14).
- `› a route segment is a reserved name` also needs 06 (`/api/me`).
- The HTTP cases need a tenant admin's token and the edge in front of kn-core (slices 06, 09a
  and 10), so in practice they first run at the Phase 1 gate. The scripts read the database
  directly and can run on a compose stack as soon as 07 and 08 have landed and a token can be
  had.
- On today's Kelta only `api/user-collection-storage.spec.ts` runs (no `KN_SLICES`).

## Fixtures

- Every collection is a new user collection named `acc_p107_…`, deleted with `?force=true` after
  its case. A case that fails before its cleanup can leave one behind; delete `acc_p107_*`
  collections when that happens.
- Fields are made with `POST /api/fields` and `collectionId`, listed with
  `GET /api/fields?filter[collectionId][eq]=<id>&sort=fieldOrder`, and a reference target goes in
  as the `referenceCollectionId` relationship: the shapes kn-acceptance's
  `api/support/collections.ts` uses on today's Kelta. Phase 1 serves no
  `/api/collections/{id}/fields` and no `?include=fields` (spec Q13); the P1.05 suite in
  kn-acceptance (`kn/platform/support/events.ts`) uses both and changes before 07 and 08 land.
- `createUserCollection` waits until two reads in a row show the new route and every new field
  in the schema endpoint. Today's Kelta needs that wait (a field reaches the other replicas
  asynchronously). Kelta Next needs none, which `fields.spec.ts › a new field is writable at
  once` checks by never waiting.
- The scripts create their collections with `POST /api/collections/_define`, so they need the
  wizard API too.

## Landing in kn-acceptance

- `support.ts` is not copied as is. Each suite keeps its own support: `api/` uses
  `api/support/api.ts` and `collections.ts`; `kn/api/` takes the helpers here that it lacks.
- `api/user-collection-storage.spec.ts` keeps its `@contract` tags and must pass on today's Kelta
  before it lands (agent guide, Spec workflow).
- The scripts go next to P1.02's `lib.sh` in `kn/platform/`; set `KN_PLATFORM_LIB` if not.

## Running

HTTP drafts (from kn-acceptance, after landing):

```bash
API_BASE_URL=<edge>/<tenant slug> API_TOKEN=<tenant admin token> KN_SLICES=01,02,03,04,05,06,07,08 \
  npx playwright test kn/api/collections.spec.ts kn/api/fields.spec.ts \
  kn/api/collection-wizard.spec.ts kn/api/collection-schema.spec.ts
```

Scripts (bash 4.4+, psql 15+, curl, jq, GNU coreutils):

```bash
PGHOST=127.0.0.1 PGDATABASE=kelta_next ADMIN_USER=postgres ADMIN_PASSWORD=<dev password> \
APP_ROLE=kn_app API_BASE_URL=<edge>/<tenant slug> API_TOKEN=<token> \
  kn/platform/user-tables.sh
MIGRATE_CMD='docker compose run --rm -T kn-migrate' … kn/platform/reconcile.sh
```

`reconcile.sh` makes migrate fail on purpose once and repairs what it damaged; run it only
against a stack of its own.

| Variable | What | Used by |
|---|---|---|
| `API_BASE_URL`, `API_TOKEN` | tenant A's base URL up to `/api`, and a tenant A admin's token | every file |
| `KN_SLICES`, `KN_PHASE` | what the stack has built (above) | HTTP drafts |
| `READY_TIMEOUT_MS` | how long to wait for a definition on every replica (default 60000) | HTTP drafts |
| `WRITE_ROUNDS` | add-a-field-then-write rounds (default 20) | `fields.spec.ts` |
| `PGHOST`, `PGPORT`, `PGDATABASE`, `ADMIN_USER`, `ADMIN_PASSWORD` | the Kelta Next database and a superuser (P1.02 `lib.sh`) | scripts |
| `APP_ROLE` | the app role's name | `user-tables.sh` |
| `MIGRATE_CMD`, `MIGRATE_TIMEOUT` | one migrate run to completion, and its time limit in seconds (default 300) | `reconcile.sh` |
| `CURL_TIMEOUT` | seconds per HTTP call from a script (default 30) | scripts |

## Limits

- `› a new field is writable at once` shows the stale-replica rule only when the edge spreads
  calls over two or more replicas; on one replica it always passes.
- `user-tables.sh` checks object names for short collection names only; the hashed form of a
  long name (Storage contract, item 9) is kn-core's unit test.
- The DDL lock timeout (`SCHEMA_BUSY`), concurrent field adds and the rollback of a failed DDL
  are kn-core integration tests (spec §6): a black-box test cannot hold a table lock or make a
  DDL statement fail on demand.
