# P2.27 — Rollup summary and auto-number fields

> **Status:** 🟡 Built in kn-protocol, kn-sdk-rust, kn-core, kn-sdk-web and kn-shell (§9). Every API case and the UI case passed on a local all-in-one stack. A rollup's p2/08 graph edges were added on 2026-12-06 (§9). No gate run is implied.
> **Repos:** kn-core, kn-protocol, kn-sdk-web, kn-shell, kn-sdk-rust (`DdlOp`) · **Extractor session:** Phase 2 extraction, 2026-11-06 · **Implementer session:** p2/26 session of 2026-11-07; not the extractor.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` — trust the code at that SHA over any doc.

> **Note (p10/04):** the auto-number counter is now keyed by `(field, scope_key)` and the attribute takes `scope`, `assignWhen` and `gapless` (spec p10/04 R24-R28); a rollup over a `MONEY` field is `ROLLUP_SUMMARY_MONEY` (spec p10/03 R26, built: `SUM`, `MIN`, `MAX` over a fixed-currency field, the rollup fixed to the same code, no children is null, `records_it::rollups::money_rollup_is_exact_and_overflow_is_422`); `ROLLUP_SUMMARY` over it is `400 ROLLUP_INVALID`.

## 1. Scope

Inventory rows: `core.formula.rollup-summary`, `core.formula.auto-number`, and the
`ROLLUP_SUMMARY` and `AUTO_NUMBER` part of `core.metadata.extended-field-types`. Depends on p2/05
(catalog) and p2/16 (a formula can read both). p2/26 rules read rollups.

A parent field holds an aggregate of its master-detail children, current when the child's write
commits. An auto-number field gives each new record the next formatted number of a per-tenant,
per-field counter.

Reference prefixes: RC = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime`;
UI = `kelta-ui/app/src`.

### What exists in Kelta Next today

Checked against kn-core `c30839a`, kn-sdk-rust `946226d`:

- The catalog has neither entry. `fields/tests.rs` asserts `AUTO_NUMBER` is refused today.
- `field.auto_number_sequence_name` exists from migration 0003, unused. `field.field_type_config`
  is generic; p2/15 and p2/16 chose closed typed attributes (`picklist`, `formula`) instead.
- A write's `TenantTx` opens with plain `BEGIN`: `READ COMMITTED` (`kn-db/src/tx.rs:158`). Reads use
  `REPEATABLE READ READ ONLY`.
- `Pipeline::update_if` and `delete_if` lock the record with `FOR UPDATE`
  (`store::find(.., true)`). `store::lock_key` takes `FOR KEY SHARE`. There is no `FOR NO KEY
  UPDATE` helper.
- A reference field gets a foreign key and an index on its column (`core-storage/src/plan.rs`), so
  children of a parent are an index scan.
- `cascade::run` deletes `MASTER_DETAIL` children deepest first through the pipeline, up to
  `query.cascade.max-records` (10000), under the root's lock.
- `ETag` is derived from `updatedAt` only. No read honors `If-None-Match`; `ETag` is only a write
  precondition.
- `Deadlock`, `LockTimeout` and `SerializationFailure` answer `503 DATABASE_BUSY`
  (`core-api/src/records.rs:446`). There is no automatic retry for them; C21's one retry covers a
  stale definition only.
- `kn_db::DdlOp` is a closed set with no table lock.
- A multi-record write route does not exist in Phase 2 (`core.query.atomic-operations` is on the
  later list). Multi-record transactions come only from the cascade and hooks.

### Rollup fields

**Definition.** Three catalog entries, so storage stays data and no mechanism varies a field's
column type at run time:

| Key | Storage | Functions | Aggregated field |
|---|---|---|---|
| `ROLLUP_SUMMARY` | `decimal`, `numeric(28,10)` | `COUNT`, `SUM`, `AVG`, `MIN`, `MAX` | none for `COUNT`; else integer, float or decimal storage |
| `ROLLUP_SUMMARY_DATE` | `date` | `MIN`, `MAX` | date storage |
| `ROLLUP_SUMMARY_DATETIME` | `datetime` | `MIN`, `MAX` | datetime storage |

A field gains a closed attribute, as `formula` did, instead of `fieldTypeConfig`:

```json
{"name": "openTotal", "fieldType": "ROLLUP_SUMMARY", "rollup": {
  "childCollection": "invoice-lines", "relationshipField": "invoice",
  "function": "SUM", "field": "amount",
  "filter": [{"field": "status", "op": "eq", "value": "open"}]}}
```

Save rules, all `400 ROLLUP_INVALID` at `/data/attributes/rollup` with a `meta.reason`:

- `childCollection` is an active user collection of the tenant, and `relationshipField` is its
  `MASTER_DETAIL` field targeting this collection. `LOOKUP` is refused: its children can outlive
  the parent link, and the reference describes rollups over master-detail only.
- `field` is required unless `COUNT`, active, stored and single-valued. A `FORMULA` has no column.
  Another rollup is refused, so maintenance goes one level and never recurses or cycles.
- `filter` is ANDed conditions in the list grammar's operators (`core-query::grammar`). Each
  `field` must be stored, not a rollup or a formula. `value` is coerced to the field's type on save.
  The reference has equality only; reusing the existing operators needs no new language.
- `childCollection` and `relationshipField` are immutable. `function`, `field` and `filter` may
  change and recompute (below).
- No default, `required`, `unique` or companion. The entries' fields are always
  `systemMaintained`; an API caller's value fails stage 4 (`400 systemMaintained`).

The definition publishes p2/08 graph edges to the child collection, its relationship field and
the aggregated field, with restrict delete: `rollup.v1` marks the three members `x-kn-ref`, the
two fields `within: {member: "childCollection"}`. A child collection or field a rollup uses cannot
be deleted first. The filter's field names are no edges (their sibling is the condition, not
`childCollection`); the rollup's own delete guard keeps them (§9).

**Values.** `COUNT` and `SUM` of no children are `0`, also on a new parent (a `defaults` hook).
`AVG`, `MIN` and `MAX` of no children are null. Null child values are ignored, as SQL does. `AVG`
rounds half away from zero to scale 10. The field is served, filtered, sorted and aggregated as an
ordinary stored field, by the existing paths. A sum over `CURRENCY` carries no currency code and
does not convert: a rollup is a number. A `SUM` past `numeric(28,10)` refuses the child's write
(`422 ROLLUP_OVERFLOW`, `meta.field`, nothing stored).

**Maintenance, inside the child's transaction.** Stage **10c** of the pipeline, after the child's
store and effects and before history and events. It runs for create, update and delete, on every
write path, in the child's `TenantTx`. It is not a hook a path can forget: the pipeline calls it.

1. *Which rollups.* A resolved `Collection` carries the rollups that watch it, as it carries
   `to_many`. None means nothing runs.
2. *Is there work.* A create or delete always has work. An update has work only if the relationship
   field, the aggregated field or a filter field changed.
3. *Which parents.* The parent ids from `before` and `after`, so a re-parent recomputes both.
   Nulls drop out.
4. *Lock.* `SELECT … FOR NO KEY UPDATE` on each parent, one statement per parent, sorted by
   (collection, id). A missing parent row (concurrently deleted) is skipped.
5. *Aggregate.* After the locks are held, a **separate statement** per (child collection,
   relationship field) computes every rollup of that pair with `FILTER` clauses, grouped by parent.
6. *Write.* Parents whose values differ get one `UPDATE` of those columns only, then one
   `record.updated` through the outbox in the same transaction, with `written` naming the rollups.
   Unchanged values write nothing and emit nothing (spec p1/05 R8).

The recompute is from the child rows, never a delta. It is self-correcting, is the only way `MIN`
and `MAX` work on a delete, and has one code path.

**Why two statements (tested on PostgreSQL 15).** Writes run in `READ COMMITTED`. A one-statement
`UPDATE parent SET total = (SELECT sum(…) FROM child …)` takes its snapshot before it waits for the
row. When two children commit in overlap, the second update re-reads the parent row but its subquery
keeps the old snapshot, and misses the first child: run with two overlapping inserts, it stored
`1` for a true sum of `2`. Locking first and aggregating in a later statement gives a fresh snapshot
after the wait: 40 concurrent inserts ended at 40, with no errors. Both properties have a kn-core
test (`rollup_survives_overlapping_children`), because a refactor into one statement passes
single-writer tests and loses updates only under load.

**Why `FOR NO KEY UPDATE`.** The child's foreign-key check holds `FOR KEY SHARE` on the parent.
`FOR NO KEY UPDATE` is compatible with that, so concurrent children only queue at step 4, and they
are not blocked at the insert. In PostgreSQL 15 a holder of `FOR KEY SHARE` that takes this lock
while a `FOR UPDATE` writer waits did not deadlock, and a mix of parent updates and child inserts
ended correct with no errors (same test run).

**Lock order.** Child row, then parents in sorted order. The one path the other way is deleting a
parent: `Engine::delete` locks the root, then the cascade locks children. A concurrent update of
one of those children can deadlock with it. PostgreSQL resolves it, one side answers `503
DATABASE_BUSY` and nothing commits. This is rare and safe, and the client retries as for any busy
answer. It needs no retry loop in this slice.

**Parent fields stay honest.** A rollup write does not change the parent's `updatedAt` or
`updatedBy`, so its `ETag` does not change. A user editing an order is not refused `409
STALE_WRITE` because someone added a line, and no lost update is possible: partial updates write
only the attributes sent, and rollups are never sent. History: rollup-only changes make no record
version (p2/30 must honor this; rollups live on data collections, untracked today).

**Hot parents.** Child writes of one parent serialize from stage 10c to commit, and each pays one
index-scan aggregate. That is the price of a value that is exact at commit. A parent with very many
children written concurrently is the limit case; the design accepts it, because the alternatives
are a stale value or a separate job system (Phase 3). `api.request-timeout-seconds` bounds the wait.

**Cascade.** A cascade skips stage 10c for each deleted child, then recomputes each *surviving*
parent once, after its deletes, in sorted order. Parents the cascade deletes are skipped. Without
this, deleting a parent with 10000 children would run 10000 aggregates and emit 10000 events for a
row about to go.

**Adding or changing a rollup.** The field write runs in its usual DDL session and transaction:

1. The column is added (for a new field).
2. A new `DdlOp::LockTableShare` takes `SHARE` on the child table, under
   `metadata.ddl.lock-timeout-ms`. It waits for in-flight child writers and holds new ones until
   commit.
3. The child collection's definition version is bumped, as well as the parent's.
4. After the DDL session closes, one grouped `UPDATE` sets every parent row, in the same
   transaction. It emits no per-record events; `ConfigChanged` tells clients the field changed.

Steps 2 and 3 close a race: a pod with a stale definition could otherwise write a child, skip
maintenance, and commit after the backfill's snapshot, leaving the value wrong for good. A blocked
writer resumes after the commit, sees the new version in its C21 check, and retries with the
rollup. Deleting a rollup drops the column and bumps both versions. Any failure rolls the whole
field write back, and past the request timeout the answer is `503 QUERY_TIMEOUT`, with no partial
values. Parents are bounded only by that timeout; the Phase 3 job system can take over later.

**Reads and security.** A rollup is admitted to a reader only if the reader can also read the child
collection and every field it uses (`core_authz::read_scope`, a security path; p2/24's field grants
join the same check). Derived data must not reveal a source the caller cannot read (p2/16). The
check is static. It cannot be per row: the stored value counts every child, including rows the
reader cannot see under owner scope (p2/25). That matches the reference and is inherent in a stored
value, so the setup UI says so in the field's help text.

**Rules and formulas.** A formula reads a rollup as a nullable number, date or datetime through
`logical_schema`. A p2/26 rule reads the stored value. On a parent write the parent row is locked
first, so the rule sees every child committed before it and a later child waits. This narrows the
race the reference documents. A child write does not run the parent's rules (Q2).

### Auto-number fields

**Definition.** Catalog entry `AUTO_NUMBER`: `string`, max 100, `unique: true`, `search: exact`,
renderer `text`, always `systemMaintained`. A field gains a closed attribute:

```json
{"name": "invoiceNumber", "fieldType": "AUTO_NUMBER",
 "autoNumber": {"prefix": "INV-", "padding": 4, "startValue": 1}}
```

`prefix`: optional, at most 60 characters. `padding`: 1–10, default 6. `startValue`: default 1, at
least 0, immutable after create. Invalid is `400 AUTO_NUMBER_INVALID` at
`/data/attributes/autoNumber`. `prefix` and `padding` may change and apply to later numbers only.
The value is `prefix` + the number zero-padded to `padding`; a wider number keeps all its digits.
Unused migration-0003 column `auto_number_sequence_name` is dropped, with its `fields` attribute.

**Allocation.** A counter row, not a PostgreSQL sequence:

```sql
UPDATE auto_number_counter SET last_value = last_value + 1
WHERE field_id = $1 RETURNING last_value;
```

Table `auto_number_counter (tenant_id, field_id, last_value bigint)`, primary key `(tenant_id,
field_id)`, the standard `tenant_isolation` RLS policy. The field's create inserts the row at
`startValue - 1` in the same transaction; its delete removes it. It is keyed by field id, so a rename
keeps the count and two tenants never share one. It has no foreign key to `field`: per spec p8/01
this state is on the data side, written in the record's transaction (seam S2). Spec p8/01 moves it
to `kn_data`.

It runs at stage 9, after validators, rules and quota, so a refused write takes no number and holds
no counter lock while it validates. The row lock then holds until commit, so:

- Concurrent creates queue, and each `UPDATE` re-reads the latest row after its wait. 60 parallel
  transactions on PostgreSQL 15 got 1–60, each once. A self-referencing single-row `UPDATE` is
  the safe case the rollup's subquery is not.
- A rollback gives the number back: no gaps from failed writes (Q1). A deleted record's number is
  never reused.
- Number order equals commit order per field.
- One field's creates serialize from stage 9 to commit, a few statements. A collection with
  several auto-number fields takes their counters in field-id order.

A missing counter row is a defect: `500`, the write refused. The reference logs the failure and
stores a null number.

**On existing records.** A field added to a collection with records leaves them null and numbers
only new records, as the reference does. An update never assigns a number. A unique index allows
the nulls.

**Writers.** An API caller's value fails stage 4 (`400 systemMaintained`), on update as well. A
platform write may supply one, for the Phase 7 converter, which then sets `last_value` to the
highest number imported, so numbers survive the move. The stored string, not the counter, is the
record's number: changing `prefix` never rewrites old values.

**The record's own create.** The number is allocated after stage 8a, so a p2/26 rule on create sees
the field as null. No use for this is known; a rule on update sees the value.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A rollup field of a parent shows `COUNT`, `SUM`, `AVG`, `MIN` or `MAX` over its master-detail children. | RC/service/RollupSummaryService.java:40-66; e2e `journeys/rollup-summary-journey.spec.ts` |
| R2 | `COUNT` needs no aggregated field. | RollupSummaryService.java:44; same journey |
| R3 | An optional filter restricts the counted children. | RollupSummaryService.java:55-60 |
| R4 | A rollup reflects child creates, updates and deletes, and a child moved to another parent. | computed on read: DefaultQueryEngine.java:1020-1036 |
| R5 | `SUM` and `AVG` take numeric fields; `MIN` and `MAX` also take dates and date-times. | UI/components/FieldEditor/FieldEditor.tsx:644-651 |
| R6 | A value for a rollup in a request cannot change it or bypass a rule. | DefaultQueryEngine.java:988-1014 |
| R7 | A rule and a formula can read a rollup. | DefaultQueryEngine.java:993-1014 |
| R8 | An auto-number field numbers new records in creation order with `prefix` and `padding`, from `startValue`. | RC/service/AutoNumberService.java:56-61; DefaultQueryEngine.java:622-650 |
| R9 | The number is stored, and an update keeps it. | `kn-acc:platform/tests/formulas.spec.ts › Auto-number fields` |
| R10 | Numbers are per field and per tenant; concurrent creates never share one. | inventory note; `nextval` |
| R11 | A wider number than `padding` keeps its digits. | `String.format("%0Nd")` |
| R12 | Existing records stay unnumbered when the field is added. | DefaultQueryEngine.java:285 (create only) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Rollups are stored and kept current in the child's transaction (this slice's row in `specs/p2/README.md`). Today they are computed per parent per read: an N+1 on lists, with a silent null on failure, and `waitForRollupAttribute` polling in the reference's own test. Spec p1/03 Appendix B's "no column" changes. | yes: filter and sort work, realtime subscribers see changes | List reads stay one statement, and a value has one exact point in time. Cost: hot-parent serialization. |
| C2 | `SUM` of no children is `0`. Today null. | yes | A total of nothing is zero; `COUNT` already is. |
| C3 | Save-time checks of the rollup definition, with restrict delete on everything it uses. Today an incomplete config skips silently and the value stays null. | yes | Bad definitions fail where they are written. |
| C4 | Closed attributes `rollup` and `autoNumber` replace `fieldTypeConfig`; keys are renamed to fit (`foreignKeyField` → `relationshipField`, `aggregateFunction` → `function`). | yes | As p2/15 and p2/16. |
| C5 | `filter` takes list-grammar operators, not only equality. | yes | Reuses the grammar at no cost. Equality converts directly. |
| C6 | Date and date-time `MIN`/`MAX` are their own catalog entries. | yes | Storage stays data. |
| C7 | A rollup is hidden from a reader who cannot read the child collection or its fields. Today any parent reader gets it. | yes | p2/16's derived-data rule. |
| C8 | Rollup writes change neither `updatedAt` nor `ETag`, and do emit `record.updated`. | yes | No false `409`s for editors of the parent; subscribers still learn. |
| C9 | Auto-number uses a transactional counter: no gaps from failed writes, and number order equals commit order (Q1). Today `nextval`: gaps on rollback, and order can differ from commit order. | yes | Spec p8/01: this state commits with the record. No DDL op, no sequence grants, and it is plain data for export and the tenant-database move. |
| C10 | A number is allocated after validation. Today before it, so a refused write burns one. | yes | Follows from C9: the lock is short. |
| C11 | A failed allocation refuses the write. Today it logs and stores null. | yes | Reference bug: a record silently without its number. |
| C12 | An API caller cannot supply an auto-number. Today `!data.containsKey` lets a caller's value stand. | yes | A caller could collide or skip numbers. |
| C13 | `AUTO_NUMBER` is unique by index. | yes | The backstop for imports. |
| C14 | Default `padding` is 6 everywhere. Today the server says 6, and the UI says 4. | yes | One default, in data. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Rollup over `LOOKUP` | The docs and the UI describe master-detail; the reference only takes a column name. | field-types.md; relationships.md |
| On-demand child collection load | The definition carries what it needs. | DefaultQueryEngine.java:1093-1103 |
| `autoNumberSequenceName` | No sequence. | AutoNumberService.java |
| Rollup of a rollup | Impossible today: a rollup has no column for the aggregate to read. Refused rather than added. | RollupSummaryService.java |

## 5. Resolved decisions

Craig accepted every recommendation on 2026-11-06. Design calls are made above.

**Q1. Should auto-numbers be gapless, at the price of one create at a time per field?**
*Decision (Craig, 2026-11-06):* yes, the transactional counter (C9). It gives no gaps from failed
writes and number order equal to commit order, which matters for invoice-style numbering. Creates
of one field queue for the few statements to commit. A PostgreSQL sequence never queues, but a
rollback or a crash loses numbers, and a later number can commit first. Numbered records are
created at human rates, and spec p8/01 already expects this state to commit with the record. If a
tenant needs thousands of numbered creates a second, revisit that one field.

**Q2. Should a child write that pushes a parent rollup past a rule be refused?** *Decision (Craig,
2026-11-06):* no, keep today's behavior in this slice: rules run on writes to their own record.
Example: a rule "line total cannot exceed the credit limit" on the order. The line saves, and the
rule only fires at the order's next edit. Running the parent's rules in stage 10c would refuse the
line, with the order's message pointing at an order field. It would also let a parent rule stop a
child's delete, and the cascade would have to skip it. A rule on the child collection cannot express
the total, so a tenant that needs this has no workaround; if that job is real, add it as a per-rule
option (`evaluateOn: ROLLUP_CHANGE`) later, without changing this design.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `acceptance/api/tests/rollups.spec.ts › each function aggregates the children` | Kelta Next suite |
| R3, C5 | `› a filter restricts the children, and a child leaving the filter leaves the value` | Kelta Next suite |
| R4 | `› a rollup follows child create, update, delete and move, with no wait` | Kelta Next suite |
| R5, C3, C6 | `› a definition that does not fit is refused` | Kelta Next suite |
| C3 | `› a child field a rollup uses cannot be deleted` | Kelta Next suite |
| Graph | `› the config graph holds a rollup's child collection and fields` | Kelta Next suite |
| Graph | `kn-core::core_metadata::graph::tests::rollup_edges_from_x_kn_ref` (edges, restrict, order), `kn-core::authz_it::config_items::a_rollup_follows_its_sources_and_holds_them` (plan order, one apply, `409 IN_USE` by plan and route) | `kn-core` tests |
| R6 | `› a caller cannot write a rollup` | Kelta Next suite |
| R7 | `› a rule reads the current rollup, and the body cannot bypass it`, `› a formula reads a rollup` | Kelta Next suite |
| C1 | `› rollups filter and sort as stored fields` | Kelta Next suite |
| C1 | `› concurrent children all count` | Kelta Next suite |
| C2 | `› a new parent starts at zero, and empty aggregates are null` | Kelta Next suite |
| C7 | `› a reader who cannot read the child never sees the rollup` | Kelta Next suite |
| C8 | `› a rollup change keeps the parent's ETag` | Kelta Next suite |
| Backfill | `› adding a rollup fills existing parents`, `› changing a rollup recomputes it` | Kelta Next suite |
| Cascade | `› deleting a parent leaves survivors exact` | Kelta Next suite |
| Internal | `kn-core::records_it::rollups::rollup_survives_overlapping_children`, `::stale_pod_child_write_after_backfill`, `::parents_lock_in_sorted_order`, `::unchanged_value_writes_and_emits_nothing`, `::update_of_unrelated_field_does_no_work` | `kn-core` tests (real PostgreSQL) |
| Internal | `kn-core::records_it::rollups::overflow_refuses_the_child_write` | `kn-core` test |
| Internal | `kn-core::records_it::rollups::deleted_parent_is_not_recomputed`, `::surviving_parent_is_recomputed_once` | `kn-core` tests |
| Internal | `kn_db::tests::lock_table_share_is_bounded_by_the_lock_timeout` | `kn-sdk-rust` test |
| Internal | `core-authz::field_access::tests::rollup_needs_its_sources` | `kn-core` unit test (security path) |
| R8, R9, R11, C14 | `acceptance/api/tests/auto-number.spec.ts › numbers follow prefix, padding and start, and survive an update` | Kelta Next suite |
| R10, C9 | `› concurrent creates get distinct, contiguous numbers`, `› tenants count separately` | Kelta Next suite |
| C9, C10 | `› a refused write takes no number` | Kelta Next suite |
| R12 | `› adding the field leaves existing records unnumbered` | Kelta Next suite |
| C12 | `› a caller cannot supply or change a number` | Kelta Next suite |
| C4 | `› a definition that does not fit is refused` (auto-number) | Kelta Next suite |
| C11, C13 | `kn-core::records_it::rollups::missing_counter_refuses_the_write`, `::unique_index_backstops_an_import`, `::field_delete_removes_its_counter`, `::rename_keeps_the_count`, `::platform_write_may_supply_a_number` | `kn-core` tests |
| Editor | `acceptance/ui/tests/admin/rollup-auto-number-fields.spec.ts › an admin adds a rollup and an auto-number field and sees them work` | Kelta Next suite |

## 7. Contracts touched

kn-protocol: `schemas/metadata/rollup.v1.schema.json` and `auto-number.v1.schema.json`;
`schemas/config/types/fields.v1.schema.json` (`rollup`, `autoNumber`, no
`autoNumberSequenceName`); `errors.yaml` (`ROLLUP_INVALID`, `AUTO_NUMBER_INVALID` (400),
`ROLLUP_OVERFLOW` (422: a child write whose `SUM` passes `numeric(28,10)`, `meta.field`, nothing
stored)); the `field-types` catalog rows.

kn-sdk-rust: `kn_db::DdlOp::LockTableShare`, a member of the closed set of critical rule 4.

kn-core: a migration for `auto_number_counter`, and dropping `field.auto_number_sequence_name`;
`field.rollup`, `field.auto_number`; catalog entries, with a component catalog check under
`distribution.py check` (p2/09) if renderers change; `core-metadata::rollups`,
`core-metadata::auto_number`; `Collection`'s watching rollups; stages 9 and 10c; the `read_scope`
rule (security path: the PR body says so).

kn-sdk-web: field dialog controls for `rollup` and `autoNumber`, and renderers. The generated SDK
types.

The README row lists kn-core only. It is widened here because the field dialog and the DDL op are
real parts of the slice.

## 8. Docs to update

kn-core `CLAUDE.md` package map, `docs/field-types.md`, `docs/errors.md`, `docs/query.md`,
`docs/schema.md`, `docs/events.md` (rollup `record.updated`); spec p1/03 Appendix B (rollup rows;
`AUTO_NUMBER` config); kn-sdk-web `README`; `acceptance/api/README.md`, `acceptance/ui/README.md`;
inventory rows `core.formula.rollup-summary`, `core.formula.auto-number`; this status line and the
`specs/p2/README.md` row. p2/30 and spec p8/01 read this spec's seam notes: rollup-only changes make
no record version, and `auto_number_counter` is data-side.

## 9. As built (2026-11-07)

Calls the spec left open, or changed by the build:

- Aggregate and write are separate statements after the locks; the `UPDATE` skips an unchanged value with `IS DISTINCT FROM`.
- `ROLLUP_SUMMARY*` and `AUTO_NUMBER` type keys are code constants, as `FORMULA` is, in kn-core and in kn-shell's field dialog.
- A filter refuses multi-valued fields and `containsAny`/`containsAll`; its values are validated and stored as sent. `COUNT` with a `field` is refused.
- Sources of a rollup cannot be deleted or deactivated: direct guards on `fields` and `collections` answer `409 IN_USE`. So a child collection cannot be deleted first, and a parent is blocked by its child: the rollup field goes first.
- p2/08 graph edges (2026-12-06): `rollup.v1` marks `childCollection` (`collections` by key), `relationshipField` and `field` (`fields` by key, `within: {member: "childCollection"}`) as `x-kn-ref`, restrict delete. The config graph lists the rollup as their dependant, guard G2 answers their delete first (`409 IN_USE`, `meta.dependants[].path` `/rollup/childCollection`, `/rollup/relationshipField` or `/rollup/field`), and a plan creates them before the rollup. They are by-key references, so guard G4 also refuses renaming one while the rollup names it. The filter's field names are not edges: `within: {member}` reads the condition object, which has no `childCollection`, so the direct `fields` guard above still answers for them.
- Auto-number field ids are read by SQL at stage 9. The `0` default of `COUNT` and `SUM` comes from definition conversion.
- A stale pod reads a collection's rollups from the database on its `Fresh::Database` retry (`definition::rollups_reading`): the registry's copy would miss a rollup another pod just added.
- The read-scope check is static: a reader with READ on the child and its fields sees the stored value, which counts rows an owner scope hides from that reader.
- kn-core takes `LockTableShare` from kn-sdk-rust `v0.22.0`.
- The field dialog has no filter control; a stored filter survives an edit. The wizard hides rollup types: the parent does not exist yet.
- Test names live in `kn-core::records_it::rollups`: only the core service wires the migrations and hooks together.
- p2/30: the `ROLLUP_SUMMARY*` entries are `platformDerived: true`, so a rollup stays out of record history.
- `› concurrent children all count` resends a write the tenant's concurrency limit answered `503`: such a write stores nothing.
