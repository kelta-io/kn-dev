# P2.48 — Range keys: no two records of one key may cover overlapping dates

> **Status:** 🟢 Built (2026-12-15; implementation notes in §9). Security slice by path: it changes `kn-sdk-rust/crates/kn-db/src/ddl.rs`
> and the tenant DDL session (`.github/security-paths.yaml`). Craig reviews the spec.
> **Repos:** kn-protocol, kn-core (`core-model`, `core-metadata`, `core-storage`, `core-query`,
> `core-config`), kn-sdk-rust (`kn-db`), kn-sdk-web (generated types), kn-dev (acceptance, inventory,
> the Postgres init script) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has composite unique keys only. This spec
> reads Kelta Next's own unique-constraint path (spec p2/05, kn-core `core-metadata/src/unique_constraints.rs`,
> `core-storage`, `kn-db` `ddl.rs`) as audited at `origin/main` `2112f4cbd`.

"Spec pN/NN" names another slice and its terms are used as defined there: p2/05 (unique
constraints, the model this spec copies), p9/03 (`treeScope`, the key `scope`), p2/31 and p2/37
(config plans and git apply) and p2/36 (bundles).

## 1. Scope

Inventory rows: new `core.metadata.range-keys`.

**The job.** A record that is valid for a period (a price, a rate, a policy, a reporting line, a
plan version) must not overlap another record of the same key in time. Composite unique keys stop
only two records with the *same start date*; they miss a record that starts inside another's
period. Today the only check is a hook or validator that reads the other records and then writes,
which races: two concurrent writers both pass it. The database can enforce it.

**What this slice makes work.** A collection attribute `rangeKeys`, modelled on `uniqueConstraints`:
each item names key fields, a `from` field and a `to` field. Postgres refuses, in the same
statement as the write, any record whose range overlaps another record with equal key values. An
empty `to` means open-ended. The refusal is `409 RANGE_OVERLAP`, naming the fields.

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/range-keys.spec.ts`.

## 2. Behavior

| # | Rule |
|---|---|
| R1 | A collection has `rangeKeys`, default `[]` (kn-protocol `schemas/metadata/range-keys.v1.schema.json`, beside `unique-constraints.v1`). An item is `{key, from, to, scope}`: `key` (1–8 field names, distinct, may be empty only for a collection with one active range), `from` and `to` (field names, distinct from each other and from the key), `scope` (`node` or `tenant`, default `node`, exactly as `uniqueConstraints`, spec p9/03 R31). Every name references a field of the collection (`x-kn-ref` `within: self`, `onDelete: restrict`: a named field cannot be deleted, `409 IN_USE`). |
| R2 | **Limits.** At most `metadata.range-keys.max-per-collection` items per collection (a setting, seeded default 4). A system collection takes none **through the API**; a packaged definition may declare `rangeKeys` (`CollectionSpec.range_keys`, p10/03 C6: `fx-rates`). A repeated item is refused. |
| R3 | **Field types.** `from` and `to` are both `DATE` or both `DATETIME` (`400 rangeKeyType` at the item otherwise). Key fields are any stored scalar type with a btree-gist equality operator (string, integer, long, decimal, boolean, date, datetime, lookup, picklist). A protected, encrypted, `vector` or `bytes` field is refused as a key, `from` or `to` (as unique keys). |
| R4 | **`from` is required.** The `from` field must have `required: true` (`400 rangeKeyFromRequired`), so no record has an unbounded start. A `to` field may be empty: the range is open-ended. A null key value never conflicts, as a null never conflicts in a unique index. |
| R5 | **Range semantics.** For `DATE` the range is closed at both ends: `[from, to]`. A record ending 2026-12-31 and a record starting 2027-01-01 do **not** overlap; one starting 2026-12-31 does. For `DATETIME` the range is half-open: `[from, to)`. These are fixed by the type, not settings, because a tenant cannot want them different (the stored value's meaning). Document both in the field editor's help text. |
| R6 | **An inverted range is refused before the database.** A write whose `to` is not after `from` (`to < from` for `DATE`, `to <= from` for `DATETIME`) answers `400 rangeInverted` at the `to` field's pointer. (Postgres would raise `22000`, which is not a client error.) |
| R7 | **Enforcement is a Postgres exclusion constraint** on the tenant table, one per item: `EXCLUDE USING gist (tenant_id WITH =, [org_node_id WITH =,] <key columns> WITH =, <range expression> WITH &&)`. `org_node_id` leads the key under `scope: node` on a `treeScope: node` collection and is omitted under `tenant`, as `uniqueConstraints`' `UniqueScope::leading` does. The range expression is `daterange(from, to, '[]')` or `tstzrange(from, to, '[)')` on the columns (both `IMMUTABLE`, a null bound means unbounded). It holds under concurrent writes: of two overlapping concurrent inserts, one commits and the other fails. |
| R8 | **Extension.** `btree_gist` is created in `compose/postgres/10-kelta-next.sh` (the database init, which creates the roles) and by a migration `CREATE EXTENSION IF NOT EXISTS btree_gist` that `kn migrate` runs as `kn_platform`. A database without it fails `kn migrate`'s role and extension check with a named error and never starts serving. |
| R9 | **The error.** SQLSTATE `23P01` maps to a new `DbError::ExclusionViolation { constraint }`, to a `constraint::Kind::RangeOverlap`, and to `409 RANGE_OVERLAP` with pointers at the `from` field (and the `to` field when set) and `meta.fields` listing every field of the item, key first (as a composite unique key). `detail` states that the period overlaps another record with the same key, and names **no other record's id or values** (a node-scope key cannot reveal another node's record; under `scope: tenant` the existence of an overlapping record elsewhere is revealed, as for a tenant-wide unique key, `errors.yaml` unique-key entry). An unmapped exclusion is a defect (500), as today for an unmapped constraint. |
| R10 | **Adding an item** to a collection with rows that already overlap answers `400 rangeOverlap` at `/data/attributes/rangeKeys/<i>` with the detail "have overlapping periods; fix them before adding the key", writes nothing, and leaves the collection as it was (as `400 unique` for a unique key, p2/05). A config plan that adds a key over existing columns rejects existing overlaps with `422 rangeOverlap` at its item. The plan neither changes data nor promises the data will stay the same. Apply still relies on the exclusion constraint and rejects rows that began overlapping after planning. |
| R11 | **Changing or removing an item** drops and recreates (change) or drops (remove) the constraint, in the collection write, in the DDL session (`TenantTx::ddl`, spec p1/07 Q4). A removal loses no data and is not a destructive plan step. The constraint name is `rk_<table>_<12 hex of a sha256 of the item>`, computed and never parsed, so reconcile finds it. |
| R12 | **Reconcile.** Reconcile (`core-storage`) creates a missing constraint, rebuilds one whose item changed, and reports and does not drop one it does not know (an orphan `rk_` constraint), as for `uc_` indexes. It reads `pg_constraint` where `contype = 'x'`. |
| R13 | **Bulk and imports.** A bulk create or an import that hits the constraint fails the row as a record write does (`409 RANGE_OVERLAP` for that row), and does not abort the others, as for unique violations. |
| R14 | **The write order is unchanged.** There is no application pre-check for an overlap (the database is the only authority, so there is no window). The only application check is R6, which keeps Postgres's `22000` from reaching a client. |
| R15 | **Config tree and bundles.** `rangeKeys` is part of the collection item in the config tree and in a bundle (a collection item carries it, p2/36); no bundle code is added. A change to it is an ordinary collection change in a plan, listed with its DDL line (`unique_ops` gains `range_ops`). |
| R16 | **Operator help.** `docs/config-repo.md` gets a query to find overlapping rows before adding a key. The error text of R10 names the key item's fields. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A new `DdlOp::CreateRangeKey` / `DropRangeKey` and a new `names::range_key`. | no | An exclusion constraint cannot be an index (`CREATE UNIQUE INDEX`), so `CreateUniqueKey` cannot carry it. |
| C2 | `DbError::ExclusionViolation`, a `23P01` arm in `kn-db`'s error map, `(23P01, CreateRangeKey)` in `core_storage::engine`'s duplicate mapping. | yes (409, not 500) | Without it an overlap is a 500. |
| C3 | `btree_gist` joins the Postgres prerequisites (R8). | no | Equality on key columns inside a gist index needs it. |
| C4 | New error codes `RANGE_OVERLAP` (409), `rangeOverlap`, `rangeInverted`, `rangeKeyType`, `rangeKeyFromRequired` (400). | yes | One code per refusal a client can act on. |
| C5 | A new setting `metadata.range-keys.max-per-collection`. | no | R2; no constant a tenant could want different. |

## 4. Not ported

Nothing. There is no reference behavior. The two jobs this does *not* take on: a range check
across two collections, and gaps (a rule that periods must be contiguous). A tenant that needs
either uses a module validator.

## 5. Open questions

For Craig. Each has my recommendation.

1. **Closed or half-open dates?** R5 makes `DATE` ranges closed (`[from, to]`) because people write
   "valid to 31 December" and mean the whole day, and `DATETIME` half-open. *Recommend as written*.
   The alternative (half-open for both) makes every user add a day to the end date.
2. **A required `from`.** R4 refuses a key whose `from` can be empty. *Recommend yes*: an unbounded
   start makes the semantics unclear and the exclusion check trivial to defeat.
3. **Plan-time data check.** R10 leaves an overlap in existing data to fail the apply after merge.
   The follow-up adds a read-only plan check for range keys over existing columns. The unique-key preview remains a separate change.
4. **Maximum key width.** R1 allows 8 key fields (unique keys allow 31). *Recommend 8*: a gist
   index over many columns is slow to build and rarely needed.
5. **An empty `key`.** R1 allows a key-less range key (one active record per collection at a time)
   if the collection has one. *Recommend allowing it*; it is the common "one current version" case.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3, R4 | `range-keys.spec.ts › the attribute defaults to [] and takes only valid items` | `acceptance/api` (black-box) |
| R1 | `range-keys.spec.ts › a named field cannot be deleted` | black-box |
| R5 | `range-keys.spec.ts › adjacent dates do not overlap, a shared end date does (DATE); half-open (DATETIME)` | black-box |
| R6 | `range-keys.spec.ts › an inverted range is 400 before the database` | black-box |
| R7 | `records_it::range_keys::overlap_race_one_commits_one_409` (two transactions, as `unique_race_answers_409_with_pointer`) | kn-core DB test |
| R7 | `range-keys.spec.ts › null key values never conflict`; `range-key-scope.spec.ts › node range keys permit the same period across nodes, tenant range keys refuse it` | black-box (API and org-tree) |
| R8 | `kn_db::migrate::tests::requires_btree_gist`; `compose.rs` check of the init script | kn-sdk-rust; kn unit |
| R9 | `range-keys.spec.ts › the 409 names the fields and no other record`; `core_query::constraint::tests::exclusion_kind`; `kn_db::tests::sqlstate_23p01_maps_to_exclusion_violation` | black-box; unit |
| R10 | `range-keys.spec.ts › existing overlaps refuse the key and change nothing` | black-box |
| R11, R12 | `core_storage::reconcile::tests::range_keys_are_created_rebuilt_and_orphans_reported`; `collections::it::p2_48::range_keys_reconcile` | kn-core unit; DB test |
| R13 | `acceptance/automation › bulk-jobs.spec.ts › an overlapping row fails alone` | black-box |
| R15 | `range-keys.spec.ts › a range key travels in the tree and a plan lists its DDL`; `range-keys.spec.ts › a range key survives bundle export and install and rejects an overlap` | `acceptance/config` |
| C1 | `kn_db::ddl::tests::range_key_names_and_golden_sql` | kn-sdk-rust unit |

Every rule and change above has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/metadata/range-keys.v1.schema.json` (new); `collection-definition.v1`,
`collection-schema.v1` and `schemas/config/types/collections.v1` (the attribute); `errors.yaml`
(§3 C4); the generated types (`pnpm generate`, `kn-sdk-web/packages/sdk/src/generated/core.ts`).
kn-core: a migration adding the collection column and `btree_gist`; the kernel declaration
(`core-model/src/kernel.rs`), the `ATTRIBUTES` list in `core-authz/src/collections.rs`,
`collection_schema.rs`, the storage read in `core-storage/src/definition.rs`, a `range_keys.rs`
sibling of `unique_constraints.rs`, and the config plan lines (`core-config/src/plan.rs`).
kn-sdk-rust: `kn-db` (`ddl.rs`, `error.rs`). The setup editor for collections is schema-driven
(spec p2/19); the implementer confirms the attribute appears there, and adds a help text.

## 8. Docs to update

`kn-core/docs/config-types.md`, `schema.md`, `system-collections.md`, `errors.md`;
`kn-core/CLAUDE.md` package map; `kn-protocol/README.md`; `docs/config-repo.md` (R16);
`inventory/features.yaml` (`core.metadata.range-keys`); `specs/p2/README.md` index; this status
line. A **security PR** (`kn-db/src/ddl.rs`), so it waits for Craig's review.

## 9. Implementation notes (2026-12-15)

- Migration number `0240_range_keys.sql` (collection column `range_keys`, `CREATE EXTENSION IF NOT EXISTS btree_gist`).
- The extension check (R8) is two-stage: `kn migrate`'s contract check accepts an extension that is
  installed or installable, and the migration creates it; `check_schema` at `kn serve` requires it created.
- The limit error (R2) is `400 VALIDATION_FAILED` with `meta.limit`.
- `rangeInverted` is also the answer when the rows already held inverted periods as a key is added
  (Postgres `22000` from the build), at `/data/attributes/rangeKeys/<i>`.
- A range start cannot become optional while a range key uses it (`400 rangeKeyFromRequired` on
  `required`). Field types remain immutable under p1/07 C9. The read-only preview checks existing columns before apply. Keys involving new columns are still checked by the database at apply time.
