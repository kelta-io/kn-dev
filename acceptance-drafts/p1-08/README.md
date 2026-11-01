# Acceptance drafts — P1.08 JSON:API record CRUD, list query, optimistic locking, error envelope

Spec: [`../../specs/p1/08-record-crud.md`](../../specs/p1/08-record-crud.md) (reviewed
2026-11-01). The three `api/` files are the record API's `@contract` tests (spec Q1): they
assert what a client reads (statuses, codes, pointers, the fields it uses) and run on today's
Kelta first. `api/include.spec.ts` runs on Kelta Next only from `KN_PHASE` 2 (spec C33). Every
`kn/` file is a Kelta Next suite and runs on Kelta Next only: it pins the deliberate changes
(spec §3) and the details of the error envelope, which may change (agent guide rule 2).

**None of these has run yet.** `tsc --strict --noUnusedLocals` passes on every file (kn-acceptance
`kn/platform/tsconfig.json` settings, with `kn/platform/support/events.ts` from kn-acceptance
`main`), and `playwright test --list` lists the 126 cases below. The review of 2026-11-01 added
24 of them; each says which finding it answers.

## Where each file goes

The folders mirror the kn-acceptance destinations.

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | shared environment, slice gating, helpers and the record fixture | — |
| `api/record-crud.spec.ts` | `api/tests/records/` | `@contract`: today's Kelta first, then Kelta Next | R1, R2, R4, R5, R7, R19–R22, R24, R26, R29–R31, R33; C1 (status and code) |
| `api/list-query.spec.ts` | `api/tests/records/` | `@contract`: today's Kelta first, then Kelta Next | R8–R18 |
| `api/include.spec.ts` | `api/tests/records/` | `@contract`: today's Kelta first, then Kelta Next from `KN_PHASE` 2 | Q1, C33 (`core.query.includes`) |
| `kn/api/records.spec.ts` | `kn/api/tests/` | Kelta Next suite | Request contract step 2; R2, R3, R5, R6, R20, R21, R23, R33, R35, R36; C1–C4, C7, C8, C21, C31, C34; Q9, Q20 |
| `kn/api/list-query.spec.ts` | `kn/api/tests/` | Kelta Next suite | R14a; C9, C10, C12–C14, C16, C17, C29, C33 |
| `kn/api/router-golden.spec.ts` | `kn/api/tests/` | Kelta Next suite; reads kn-acceptance's golden files | Q16; C24, C25; R3, R6 |
| `kn/platform/cascade-events.spec.ts` | `kn/platform/tests/`, with P1.05's suite | Kelta Next suite; HTTP + NATS JetStream | C22 |

Cases, by name (Playwright titles):

| File › case | Rows |
|---|---|
| `api/record-crud.spec.ts › create, read, update and delete a record` | R1 |
| `api/record-crud.spec.ts › an unknown collection is 404 on every record route` | R2, C1 |
| `api/record-crud.spec.ts › PUT is a partial update` | R4 |
| `api/record-crud.spec.ts › get by id answers the record with an ETag` | R5, R29 |
| `api/record-crud.spec.ts › a missing id is 404` | R5 |
| `api/record-crud.spec.ts › a record serves every field, references twice` | R7 |
| `api/record-crud.spec.ts › create answers 201 with the stored record`, `› data.type is not checked` | R19 |
| `api/record-crud.spec.ts › relationships set and clear a reference`, `› create with a null relationship stores null` | R20 |
| `api/record-crud.spec.ts › PATCH changes only what it sends`, `› PATCH of a missing id is 404` | R21 |
| `api/record-crud.spec.ts › DELETE is 204 and the record is gone`, `› DELETE of a missing id is 404` | R22 |
| `api/record-crud.spec.ts › a validation error points at the field` | R24 |
| `api/record-crud.spec.ts › a duplicate unique value is refused` | R26 |
| `api/record-crud.spec.ts › If-Match: current passes, stale is 409, star and blank skip`, `› If-Match on a missing record is 404`, `› DELETE with a stale If-Match keeps the record`, `› stale If-Match with an invalid body is 409` | R30 |
| `api/record-crud.spec.ts › every error has the envelope` | R31 |
| `api/record-crud.spec.ts › malformed JSON is 400`, `› a non-JSON content type is 415` | R33 |
| `api/record-crud.spec.ts › answers are a JSON media type` | R35 |
| `api/list-query.spec.ts › paging meta and links` | R8, Q3 |
| `api/list-query.spec.ts › page size is clamped and says so`, `› page parameters out of range fall back`, `› page number past the end is empty` | R9, R10 |
| `api/list-query.spec.ts › default order is creation order` | R11 |
| `api/list-query.spec.ts › sort ascending, descending and on two fields`, `› sort on an unknown field is 400`, `› text sorts and compares in the pinned collation` | R12 |
| `api/list-query.spec.ts › comparison operators`, `› text operators`, `› case-insensitive operators`, `› long-form aliases`, `› shorthand eq and ANDed filters` | R13, R14 |
| `api/list-query.spec.ts › neq never matches null`, `› isnull true and false`, `› isnull takes 0 and booleans in any case` | R14, C13 |
| `api/list-query.spec.ts › in takes commas and repeats`, `› in over the cap is 400` | R15 |
| `api/list-query.spec.ts › filter on an unknown field is 400`, `› unknown operator is 400` | R16 |
| `api/list-query.spec.ts › filter by id and audit fields`, `› date filters`, `› date-only value on a date-time filter`, `› a non-UUID id or reference value matches nothing` | R17 |
| `api/list-query.spec.ts › sparse fieldsets` | R18 |
| `api/include.spec.ts › list include by field name`, `› list include has-many`, `› get include by field name`, `› get include has-many` | Q1, C33 |
| `kn/api/records.spec.ts › a bad credential is 401`, `› an unknown slug is TENANT_NOT_FOUND` | Request contract step 2 |
| `kn/api/records.spec.ts › an anonymous caller is 401 on a user collection`, `› a member cannot write setup collections` | C34, Q9 |
| `kn/api/records.spec.ts › an inactive collection is 404` | R2, C21 |
| `kn/api/records.spec.ts › an unserved path is 404 and a wrong method 405`, `› GET on a write-only static path is 405` | R3, C3 |
| `kn/api/records.spec.ts › another tenant's record is 404` | R5, R36 |
| `kn/api/records.spec.ts › get by display field` | R6 |
| `kn/api/records.spec.ts › a flat body is the attributes`, `› a body that is not an object is 400` | R20 |
| `kn/api/records.spec.ts › a write without Content-Type is 415` | R33 |
| `kn/api/records.spec.ts › audit fields come from the credential` | R21, R23, Q20 |
| `kn/api/records.spec.ts › the answer's media type follows Accept` | R35, C31 |
| `kn/api/records.spec.ts › an unknown collection is kn-core's 404` | C1 |
| `kn/api/records.spec.ts › a sub-resource path is 404 in Phase 1` | C2 |
| `kn/api/records.spec.ts › the request id is in the header and the error` | C4 |
| `kn/api/records.spec.ts › write answers carry the new ETag`, `› _revert answers the new ETag` | C7, C8 |
| `kn/api/records.spec.ts › a new collection and field are served at once` | C21 |
| `kn/api/list-query.spec.ts › ties keep a stable order across pages` | C9 |
| `kn/api/list-query.spec.ts › text operators match % and _ literally` | C10 |
| `kn/api/list-query.spec.ts › a filter value of the wrong type is 400 without database detail` | C12, C29 |
| `kn/api/list-query.spec.ts › an operator that does not fit the type is 400` | R14a |
| `kn/api/list-query.spec.ts › isnull takes true, false, 1 and 0 only` | C13 |
| `kn/api/list-query.spec.ts › parameter errors name the parameter` | C14 |
| `kn/api/list-query.spec.ts › get by id applies sparse fieldsets like the list`, `› a bracket for another type is ignored` | C16 |
| `kn/api/list-query.spec.ts › links keep repeated parameters` | C17 |
| `kn/api/list-query.spec.ts › include is 400 in Phase 1` | C33 |
| `kn/api/router-golden.spec.ts › create_valid` … `› routing_post_on_record_path` (40 goldens) | Q16, C24, C25 |
| `kn/platform/cascade-events.spec.ts › a parent delete publishes one event per cascaded child`, `› a cleared lookup publishes record.updated`, `› a lookup to a cascaded child is cleared with an event` | C22 |

Rows of §6 that name other folders: R24 (several errors), R25 and R36's system-collection case
are spec 03's drafts ([`../p1-03/api/validation.spec.ts`](../p1-03/api/validation.spec.ts),
[`../p1-03/kn/api/system-collections.spec.ts`](../p1-03/kn/api/system-collections.spec.ts));
R28 is P1.05's `record-events.spec.ts`, now in kn-acceptance `kn/platform/`; R37 is spec 03's
[`../p1-03/kn/platform/config-broadcast.sh`](../p1-03/kn/platform/config-broadcast.sh); C27 is
spec 04's settings drafts. Every other row of §6 is a kn-core test and is not repeated here.

## The 40 router goldens

`kn/api/router-golden.spec.ts` replays every user-collection CRUD golden of today's
`DynamicCollectionRouterGoldenTest` that Phase 1 serves: 9 create, 5 get plus
`etag_get_uncached`, 8 list, 9 patch, `put_valid`, 5 delete, `routing_five_segments` and
`routing_post_on_record_path`. It builds the golden test's five collections (regions, companies,
accounts, contacts, notes) with Phase 1 field types, reseeds the golden's rows before each case,
and compares status, Content-Type, `ETag`, `X-Request-Id` and the whole normalized body. Each
difference from a golden is a named edit with its spec row:

| Edit | Goldens | Row |
|---|---|---|
| no `amount`, `amount_currency_code`, `createdGeo`, `updatedGeo`, `recordTypeId`; every field served, `null` when unset | every record answer | C25, R7 |
| no echo of a relationship that names no field (`owner`, `ignored`) | `create_valid`, `create_null_relationship`, `patch_relationships` | C24 |
| `ETag` on 200 and 201 single-record writes | create, patch and put answers | C7 |
| `X-Request-Id` on every answer, equal to `meta.requestId` | all | C4 |
| `source.parameter` and the engine's detail | `list_filter_unknown_field` | C14, R16 |
| audit attributes kept in a sparse fieldset | `list_sparse_fields` | R18 |
| `400 unique` from the validator instead of the fake's `409` | `create_duplicate` | R26 |
| the validator's pattern message | `create_validation_error`, `patch_validation_error` | spec 03 |
| a charset the edge adds to the quoted Content-Type is stripped | `create_unsupported_media_type` | R33 |
| links compared parsed, not by percent-encoding | list answers | R8 |

Not replayed: the `child_*` and `include` goldens and `routing_post_on_child_record_path`
(Phase 2: sub-resources and includes), the system-collection goldens (spec 03's suites, spec
X1), and `delete_referenced` (no Phase 1 user collection has a restricting reference; kn-core's
`restricting_reference_answers_referenced_record` covers R27).

## When each one runs

`KN_SLICES` lists the Phase 1 slices the stack under test has built; a case whose slices are not
all listed skips with "runs when … lands". Unset, or with `KN_PHASE` 2 or later, it means every
Phase 1 slice: the gate run, where nothing skips for this reason and a missing slice fails.

- Every HTTP case needs 07 and 08 (collections, fields and records).
- `records.spec.ts › audit fields come from the credential` also needs 06 (`/api/me/identity`).
- `cascade-events.spec.ts` needs 05, 07 and 08, and `NATS_URL` (P1.05's suite).
- `records.spec.ts › another tenant's record is 404` skips without `TENANT_B_BASE_URL` and
  `TENANT_B_TOKEN`.
- `records.spec.ts › a sub-resource path is 404 in Phase 1` and `list-query.spec.ts › include is
  400 in Phase 1` skip from `KN_PHASE` 2 on; `api/include.spec.ts` skips on Kelta Next below
  `KN_PHASE` 2. A Kelta Next run always sets `KN_PHASE` or `KN_SLICES`; a run on today's Kelta
  sets neither, which is how `support.ts` `KELTA_NEXT` tells the stacks apart.
- `records.spec.ts › a member cannot write setup collections` skips without `MEMBER_TOKEN`.
- The HTTP cases need a tenant admin's token and the edge in front of kn-core (slices 06, 09a
  and 10), so in practice they first run at the Phase 1 gate.
- On today's Kelta only the three `api/` files run (no `KN_SLICES`, no `KN_PHASE`).

## Fixtures

- Every collection is a new user collection named `acc_p108…_<name>`, deleted with
  `?force=true` after its file (or its case). A run that dies before its cleanup can leave some
  behind; delete `acc_p108*` collections when that happens.
- `support.ts` `createRecordFixture` makes `regions`, `accounts` and `contacts` with Phase 1
  field types only (STRING, INTEGER, BOOLEAN, DATE, LOOKUP, MASTER_DETAIL), sets `accounts`'
  display field to `slug` (required and unique), and `seedRecordFixture` seeds the rows listed
  in `api/list-query.spec.ts`, one at a time so creation order is the default order. The
  `@contract` files sort only on values whose order no collation changes, and never sort a null,
  except `› text sorts and compares in the pinned collation`, which checks collation `C` (spec
  R12, X10) on a collection of its own.
- Collections and fields are made with `POST /api/collections` and `POST /api/fields` with
  `collectionId`, and a reference target is the `referenceCollectionId` relationship: the shapes
  kn-acceptance's `api/support/collections.ts` uses on today's Kelta.
- `createUserCollection` waits until two reads in a row show the record route and every new
  field (today's Kelta needs it). `records.spec.ts › a new collection and field are served at
  once` never waits (spec C21).
- Cases that write make their own records, so the seeded rows of a file stay as seeded; the
  router goldens reseed before each case, as the golden test's `setUp` does.

## Landing in kn-acceptance

- `support.ts` is not copied as is. `api/` uses its `api/support/api.ts` and `collections.ts`;
  `kn/api/` (a new package like `kn/platform/`) takes the helpers here.
- The three `api/` files keep their `@contract` tags and must pass on today's Kelta twice before
  they land (agent guide, Spec workflow). They wait for kn-acceptance PR #3 (spec X8). In the same change the 35 router-golden replays lose
  their tag (spec Q1) and `api/README.md` → The @contract tests is updated (spec X8).
- `router-golden.spec.ts` reads the goldens from `GOLDEN_DIR`, by default
  `../../../api/tests/router-golden/goldens/` from its own folder (`kn/api/tests/`).
- `cascade-events.spec.ts` imports `../support/events` (kn-acceptance `kn/platform/support/`).

## Running

From kn-acceptance, after landing:

```bash
# @contract, on today's Kelta (no KN_SLICES) or Kelta Next
API_BASE_URL=<gateway or edge>/<tenant slug> API_TOKEN=<tenant admin token> \
  npx playwright test tests/records/ --grep @contract

# Kelta Next suites
API_BASE_URL=<edge>/<tenant slug> API_TOKEN=<tenant admin token> KN_PHASE=1 KN_SLICES=01,02,03,04,05,06,07,08 \
TENANT_B_BASE_URL=<edge>/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token> \
MEMBER_TOKEN=<tenant member token> \
  npx playwright test   # in kn/api/
NATS_URL=<nats url> API_BASE_URL=… API_TOKEN=… KN_SLICES=… \
  npx playwright test tests/cascade-events.spec.ts   # in kn/platform/
```

| Variable | What | Used by |
|---|---|---|
| `API_BASE_URL`, `API_TOKEN` | tenant A's base URL up to `/api`, and a tenant A admin's token | every file |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | the same for a second tenant (optional) | `records.spec.ts` |
| `MEMBER_TOKEN` | a tenant A user with `API_ACCESS` but neither `CUSTOMIZE_APPLICATION` nor `MODIFY_ALL_DATA` (optional) | `records.spec.ts` |
| `KN_SLICES`, `KN_PHASE` | what the stack has built (above); either one marks a Kelta Next run | every file |
| `READY_TIMEOUT_MS` | how long to wait for a definition on every replica (default 60000; 30000 in `kn/platform/`) | every file |
| `GOLDEN_DIR` | the goldens folder (default above) | `router-golden.spec.ts` |
| `NATS_URL` and P1.05's NATS variables | JetStream access (kn-acceptance `kn/platform/README.md`) | `cascade-events.spec.ts` |

## Limits

- `› a new collection and field are served at once` and `› an inactive collection is 404` show
  the stale-replica rule only when the edge spreads calls over two or more replicas; on one
  replica they always pass.
- `› If-Match: current passes, stale is 409, star and blank skip` sends an empty `If-Match`;
  if the HTTP client drops an empty header, that step tests "absent" instead of "blank".
- The race cases (two writers with one `ETag`, a unique violation the validator missed, two
  updates in one microsecond) and the database error mapping (statement and pool timeouts,
  deadlocks) are kn-core integration tests (spec §6): a black-box test cannot time them.
- Phase 1 has no system-collection cache (spec C20, review finding 28); spec 03's
  `config-broadcast.sh` covers the black-box rule (R37).
- An expired `Kn-Assertion` cannot be sent from outside the edge, so `› a bad credential is 401`
  sends a bad bearer token instead; kn-core's integration test covers the expired assertion.
  Through the edge, the edge or kn-core may answer that 401 and the anonymous one, so those
  cases assert the status only.
- The cascade limit (`409 CASCADE_TOO_LARGE`, seed 10000) needs more records than a black-box
  case should make; it is a kn-core integration test.
- `› an unknown slug is TENANT_NOT_FOUND` replaces the last segment of `API_BASE_URL`, so the base
  URL must end with the tenant slug.
