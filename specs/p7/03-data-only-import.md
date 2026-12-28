# P7.03 — Import data into a tenant that is already configured

> **Status:** 🟡 Built for synthetic sources (2026-12-28, kelta-io/kn-dev#1232). Design and Q1–Q3 approved by Craig on 2026-12-27. The amendment R24–R31 (watches without a channel, files) is a draft for review.
> **Repos:** kn-dev (`kn-migrate-from-kelta`, `core-tenancy`, `core-metadata`, `kn-core`, `acceptance/migration`).
> **Reference:** `kelta-io/kelta` at `migration-source/v227-8c7ea76` / `8c7ea76e978892002741c76c426acbaf84186321`, as in [P7.01](01-tenant-converter.md). Kelta Next examined at `c0f30de4e`.

## 1. Scope

Inventory rows: none turns green. This slice amends P7.01 R4, R5, R6, R8, R16 and R19 for one more kind of target. Every other P7.01 rule applies unchanged.

P7.01 builds the target tenant from the old one: it translates every table, configuration included, into a new `PROVISIONING` tenant. That is right for a tenant whose configuration has to be carried over. A tenant's client is rewritten for Kelta Next anyway (ROADMAP → Guiding rule 1), so its owner may instead **write the new configuration as a configuration tree**, test it, and need only the old **data**. Translating the old configuration then costs the most work and yields rows that would be thrown away.

This slice adds that second target kind, the **configured target**:

1. An operator creates a tenant and applies its configuration and modules through the ordinary API.
2. The operator suspends it.
3. The converter imports data into it, following a mapping file.
4. The converter verifies it, and the operator reactivates it.

The two kinds share the source reader, the encrypted artifact, the id map, the journal, the identity mapper and the reconciliation. A run uses exactly one kind, fixed in its plan.

## 2. Observable rules

There is no reference behavior to keep: the old platform has no importer. "Basis" names the P7.01 rule or the Kelta Next contract each rule rests on.

| # | Rule | Basis |
|---|---|---|
| R1 | The plan names its target kind, `new` or `configured`. `new` keeps every P7.01 rule. The kind is part of the plan digest, so a run cannot change kind on resume. | P7.01 R16 |
| R2 | `plan`, `import` and `verify` on a configured target require the tenant to be `SUSPENDED`. Any other status is refused with `TARGET_NOT_SUSPENDED` before any write. Every import transaction re-reads the status under a lock that a status change also takes, so a reactivation cannot interleave with a batch. | p1/06 C3 |
| R3 | `import` is refused with `TARGET_NOT_QUIET` while the tenant has a queued or running job, a waiting or running flow run, or an undelivered module event. Schedules already skip a tenant that is not routable; work queued before the suspension does not. The deadline job of a flow run that has ended does not count: it does nothing. The check reads the database: an undelivered event is an unpublished outbox row. An event already in the stream that no consumer has read yet is not visible to it, so the operator lets the tenant go quiet before the suspension. | P7.01 R7; p3/01 |
| R4 | Every target collection the mapping names is empty at the first import batch, except rows listed under R9. A collection that holds other rows is refused with `TARGET_NOT_EMPTY`. The converter never updates or deletes a row it did not create. | P7.01 R6 |
| R5 | The target's configuration is bound by digest: the plan records the digest of every target collection, field, unique constraint and module version it uses. A later difference is refused with `TARGET_CHANGED`. The plan report gives both digests as one `approval`, and `import` takes exactly that value. The artifact holds the mapping file's digest; another file is refused with `MAPPING_CHANGED`. | P7.01 R16 |
| R6 | **Every source item has a disposition.** The mapping gives each source table with rows, and each of the tenant's own collections with rows, exactly one of `import`, `reconfigured`, `reloaded`, `retired`. A table with rows and no disposition blocks the plan with `UNMAPPED_SOURCE`. An empty table needs none. | P7.01 R4, R17 |
| R7 | Each disposition other than `import` carries a reason. The report lists its row count. `reconfigured` means the new configuration replaces these rows. `reloaded` means a job fetches the data again from its own source. `retired` means the data is dropped, and needs a named approver in the plan. | P7.01 §3 |
| R8 | For an `import` table, every source column with a non-null value is mapped or listed as dropped with a reason. An unlisted one blocks with `UNMAPPED_COLUMN`. A column R17 protects is not listed: it never leaves the source, and the report counts the rows that had one. Every required target field without a default is mapped (`REQUIRED_FIELD_UNMAPPED`). `orgNode` cannot be mapped: an imported record sits at the root node, or at its master's. | P7.01 R3 |
| R8a | An `import` table may skip rows by a listed value of one column, with a reason. A row whose required reference names a skipped row blocks, unless its table states `onSkipped: skip`. The report counts both. | P7.01 R17 |
| R9 | A source row may bind to an existing target row instead of creating one, only in a collection the mapping marks `bind`, by an exact match on one unique target field or on every field of one unique constraint. No match and more than one match both block. Profiles bind this way. A user never does: a source user whose email or username already exists in the target blocks. | P7.01 R5, R10 |
| R10 | An id is mapped once (UUIDv7) and every reference to it is rewritten through the map. A source table without an `id` column names its rows by their primary key; one with neither is refused with `SOURCE_ID_MISSING`. A reference to a row that was not imported blocks with `REFERENCE_NOT_IMPORTED`, unless the mapping states `onMissing: null` for that field and the target field is optional. The report counts each one. | P7.01 R5 |
| R11 | **Imported rows keep their author and dates.** `createdBy`, `updatedBy`, `createdAt` and `updatedAt` are the source's, with user ids mapped. An author who is not an imported user becomes null. A collection whose `ownerField` is `createdBy` therefore gives each member their own rows back. If such a row would lose its owner, it blocks. A row whose source names no author, or the old platform's guest id, had none: it keeps none, as a guest's row does here. A row with only one of its dates takes that one for both; a row with none takes the snapshot's time. The report counts the rows without an author and without a date of their own. | P7.01 R7; p1/03 C27 |
| R12 | **An import triggers nothing.** Imported rows publish no `record.*` event, run no flow, module subscription, webhook, notification or calculation, and are exempt from plan limits. An imported user's profile assignment is still written to the audit log. They do run the ordinary shape, type, required, unique and reference checks. | P7.01 R7 |
| R13 | Imported rows reach search and derived values: after the last batch the converter requests the ordinary reindex and rollup rebuild, and `verify` waits for both. | P7.01 §3 stage 5 |
| R14 | A module's `writableBy: module` collection accepts imported rows only from the converter, and only in a configured target that has the module version the plan names. | p4/12 C32; P7.01 R15 |
| R15 | Users, passwords, password history and access tokens go through the P7.01 identity mapper (R10–R12), not through the mapping file. The mapping file supplies only the profile binding. A source profile with users and no binding blocks. | P7.01 R10–R12 |
| R16 | A mapped profile never gives a user more than the mapping states: the plan report lists, per source profile, the user count and the target profile, for approval. `MANAGE_TENANTS` is never carried over. | P7.01 R18 |
| R17 | Credentials, tokens, sessions, one-time codes and push subscriptions cannot be mapped to an ordinary field. The converter holds a closed list of these columns; naming one in a mapping is refused with `PROTECTED_COLUMN`, and the export leaves them out. | P7.01 R14, R22 |
| R18 | Import runs in batches. Each batch commits its rows, their identity receipts and its checkpoint in one transaction. After a crash, the same command continues from the checkpoint and creates no duplicate. | P7.01 R16 |
| R19 | `verify` reads the target back independently, reverses the id map and compares every imported row with its mapped source row, authors and dates included. It checks that source count = imported + bound + skipped per table. One difference fails the run. | P7.01 R17 |
| R20 | The tenant can be reactivated only once `verify` has passed. While a run is claimed and unverified, `SUSPENDED → ACTIVE` is refused with `409` `IMPORT_IN_PROGRESS`. | P7.01 R19 |
| R21 | `abandon` ends a run without success. It leaves the tenant suspended for good: it can then only be decommissioned, and the rehearsal starts again on a new tenant. It deletes the access tokens the run imported: a token's hash is unique across tenants, and the new tenant takes the same ones. While another tenant still holds one, `import` refuses with `ACCESS_TOKEN_EXISTS`. | P7.01 R16, §3 stage 6 |
| R22 | **The import holds back pending work.** A target row is written in the state the mapping gives it, and the converter fills no field the mapping leaves out: an optional one stays null, whatever its default. A required one with a default, and an auto-number, take the target's own value; the report lists those apart. A module that queues work by a field of its row (a cursor, a due time) therefore finds none. The plan report lists every optional target field left empty, and every source value an `enum` changes. | P7.01 R7, R15 |
| R23 | The mapping file and every report stay out of kn-dev. The file names a tenant's collections and is that tenant's own private file. The report has counts, codes, digests, the ids of target fields and profiles, and the positions of refused columns and rows only. A source table of the tenant's own appears by its ordinal. | P7.01 R22; rule 0 |

A mapping may also target the platform's own `email-suppressions` collection, so a suppressed address stays suppressed. That is the only system collection it may name; the converter holds the list, and any other is refused with `TARGET_NOT_ALLOWED`.

### The mapping file

The mapping is read at the export, since only the tables it imports leave the source. The order of a run is `export`, `plan`, `import --approval`, `verify`.

One JSON document, checked against a schema in the converter crate (`contracts/data-mapping.schema.json`). It has data only: no expressions, no scripts, no SQL. A field takes its value from one of a closed set of sources:

| Source | Value |
|---|---|
| `column` | the source column as it is, checked against the target type |
| `json` | a JSON column, or one member of it by a fixed path. `encoded: true` also accepts a string that holds the JSON as text, up to three layers deep. |
| `ref` | the mapped id of the source row this column names; into a text field, that id as text |
| `parent` | any of these sources, read from the source row that a `ref` column names (one step only) |
| `bind` | the id of an existing target row (R9) |
| `enum` | a listed value for each source value; an unlisted value blocks. A list maps item by item; an item listed under `omit` is left out and counted. A required list left empty blocks. |
| `constant` | a fixed value |

A type change is allowed only where it loses nothing: an integer to a decimal, a date-time to the same instant, text to a number or date that prints back as the same text, a date-time to a date when it is midnight in the zone the mapping names. Several fields may read one column. Anything else blocks with `VALUE_NOT_EXACT`.

```json
{
  "version": 1,
  "profiles": { "Member": "Portal Member" },
  "tables": {
    "collection:orders": {
      "disposition": "import",
      "target": "orders",
      "fields": {
        "number": { "column": "order_number" },
        "customer": { "ref": "customer_id", "table": "public.platform_user" },
        "priority": { "json": "settings", "path": ["options", "priority"] },
        "state": { "enum": "status", "values": { "OPEN": "open", "DONE": "closed" } }
      },
      "skip": [{ "column": "status", "equals": "DRAFT", "reason": "never submitted" }],
      "dropped": { "legacy_code": "not used since the 2025 redesign" }
    },
    "public.page_layout": { "disposition": "reconfigured", "reason": "in the configuration tree" }
  }
}
```

### Amendment: watches without a usable channel, and files (draft, 2026-12-28)

Two kinds of row cannot come across with R1–R23: a row whose list has only values the target lacks, and
a row that stands for a file. [P7.04](04-push-and-media-at-the-move.md) Q1 and Q2 hold the choices.

| # | Rule | Basis |
|---|---|---|
| R24 | **A list can gain a fixed value.** An `enum` source that maps a list may name `include`: target values that every row's result holds, added once, after `values` and `omit`. The plan report counts the rows that gained one. With `values: {"push": "push", "email": "email"}`, `omit: ["sms"]` and `include: ["email"]`, a push-only row gets push and email, an SMS-only row gets email, and a row that has email is unchanged. | R22; P7.04 Q1 |
| R25 | **A table can carry files.** An `import` table may have one `file` entry. It names the source column with the object's key and, where the source has them, the columns with its size, type and caption. A row has at most one file. Only a collection that a public media policy names can take files; another is refused with `FILE_TARGET_NOT_SUPPORTED`. | P7.01 R9; P6.15 R16 |
| R26 | **The source store is read-only and confined.** The operator gives one S3-compatible endpoint, one bucket, one key prefix and a read-only credential, in a protected descriptor file like the database's. A key outside the prefix, with a `..` segment or a control character is refused with `FILE_KEY_REFUSED`. The converter follows no redirect and no URL from a row, and every call has a deadline. | P7.01 §3; rule 8 |
| R27 | **`export` inventories the files.** For each one it reads the object once, and records its length, SHA-256, entity tag and sniffed type in the encrypted artifact. The bytes never enter the artifact, a report or a workstation disk. `plan` checks the target: the policy exists, each type is allowed, each size is within the policy, and all of it fits the tenant's storage. The report counts files and bytes per type and per problem. | R5; P6.15 R18 |
| R28 | **`import` copies store to store.** It streams each object through memory from the source to the new tenant's private key and compares length and SHA-256 with the artifact. A changed object is refused with `FILE_CHANGED`. The file's receipt commits with its attachment row, so a repeat after a crash copies nothing twice. An object without a receipt is removed when the run continues or is abandoned. | R18; P7.01 R16 |
| R29 | **A missing or unusable file never passes silently.** A missing object blocks with `FILE_MISSING`, a wrong size with `FILE_DIFFERS`, a type outside the policy with `FILE_TYPE_REFUSED`. For each of the three the mapping may instead state `skipRow` with a reason: the row and its file stay behind, and the report counts them. A caption the policy does not allow (switched off, over 280 characters, or with markup) blocks with `FILE_CAPTION_REFUSED`, unless the mapping states `dropCaption` with a reason: the photo then comes without it. An object in the prefix that no row names is counted and left behind. | R6; P7.01 R17; P6.15 R12 |
| R30 | **Imported files wait for a person.** The `file` entry states `publication: review`, the only value: kn-files keeps each file private until someone approves it (P6.15 R16, R17). No source flag, date or author publishes a file. | P7.04 Q2 |
| R31 | **`verify` reads the files back.** It reads every stored object from the target store, compares its length and SHA-256 with the artifact, checks its record, author, date and caption, and asserts that no imported file is public. | R19 |

```json
{
  "collection:item-photos": {
    "disposition": "import",
    "target": "item-photos",
    "fields": { "item": { "ref": "item_id", "table": "collection:items" } },
    "file": {
      "key": "storage_key",
      "size": "file_size",
      "contentType": "content_type",
      "caption": "caption",
      "publication": "review",
      "onMissing": { "skipRow": "the old file is gone" }
    },
    "dropped": { "file_name": "not shown on the new site" }
  }
}
```

A column that `file` names counts as mapped (R8).

## 3. Deliberate changes to P7.01

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A target may be a configured, suspended tenant, not only a `PROVISIONING` one. | no | Configuration and modules are applied through the API, which serves only an `ACTIVE` tenant. `SUSPENDED` is the existing state that serves nobody and can return to `ACTIVE`. |
| C2 | For a configured target the crosswalk's configuration groups (profiles and grants, pages, layouts, flows, settings, credentials) may be `reconfigured` instead of translated. | no | The new configuration was written and reviewed on its own. R6 still accounts for every row. |
| C3 | The core write pipeline gains an import mode for the `CONVERTER` writer: given author and dates, and no record event. | no | Today the pipeline stamps `createdBy` null and the current time, and every write publishes an event that no consumer can tell from a live one. |
| C4 | The synthetic 16-collection, 32-field and 1,000-record limits do not apply to a configured target. Batches bound the memory and the transaction. | no | Real tenants are larger. |

The approved decisions of P7.01 §5 stand, and so do its synthetic-only gates: this slice builds and proves the path on made-up data. Importing real data stays refused until P7.01's open decision and its rehearsal prerequisites are met.

## 4. Not included

| What | Why |
|---|---|
| Translating source configuration | The other target kind's work: P7.01 and [P7.02](02-collection-field-record-types.md) |
| File bytes | Not in the first build. The amendment R24–R31 adds them for public media; the bytes of other attachments still block. |
| Topping up a target after the first import | Rehearse again on a new tenant. The final import runs from a frozen source. |
| Values in a ledger collection, and in file, money, encrypted and other multi-part fields | Refused at the plan (`TARGET_NOT_SUPPORTED`, `TARGET_FIELD_UNSUPPORTED`). Each needs its own mapping rule. |
| Record history and audit logs | `retired` by default, with the count in the report. A tenant that needs them needs a further slice. |

## 5. Decisions for Craig

Craig approved all three as recommended on 2026-12-27.

- **Q1. May a tenant that already has its new configuration take a data-only import?** *Recommendation:* yes. It leaves the full converter's design intact and removes its largest unbuilt part from the first move.
- **Q2. Is `SUSPENDED` the holding state?** *Recommendation:* yes, with R3 and R20 as its guards. A new status would touch every service that reads one.
- **Q3. Are old record history and audit logs left behind by default?** *Recommendation:* yes. The old database is kept after a move (P7.01 R21), so they stay readable there.

## 6. Test map

All cases use the synthetic V227 fixture. `data:` is the new suite `acceptance/migration/tests/data-import.spec.mjs`; the other tests are kn-core integration tests (`kn-core/src/authz_it/data_import.rs`) or unit tests. The acceptance target is kn-core's own service in a test process, so "signs in" there means kn-core's half: the stored hash verifies the old password, the internal token lookup finds the old token, and calls carry an assertion for that user. kn-identity and the edge are not started. "No module event" is shown by the record stream that feeds every module delivery.

| Rules | Test | Where |
|---|---|---|
| R1, R5 | `data: a changed plan or configuration is refused on resume` | acceptance |
| R2, C1 | `data: only a suspended tenant is accepted`; `a_reactivation_waits_for_the_batch` | acceptance; kn-core |
| R3 | `data: queued work blocks the import` | acceptance |
| R4 | `data: a target collection with rows is refused` | acceptance |
| R6, R7, C2 | `data: every source table with rows needs a disposition` | acceptance |
| R8 | `data: an unmapped column with a value is refused` | acceptance |
| R8a | `data: skipped rows are counted and a child follows only when told to` | acceptance |
| R9 | `data: binding needs exactly one match`, `data: an existing user blocks` | acceptance |
| R10 | `data: references are rewritten and a dangling one blocks`, `data: a table without an id is named by its primary key` | acceptance |
| R11, C3 | `data: a member still owns their old rows after the import` (signs in and edits one); `data: a guest’s row stays without an owner, a lost author blocks`; `import_keeps_author_and_dates`; `an_ownerless_row_blocks` | acceptance; kn-core |
| R12, C3 | `data: an import starts no flow and delivers no module event`; `only_the_converter_can_use_import_mode` | acceptance; core-authz source scan |
| R13 | `data: imported rows are found by search and counted by rollups`; `verify_waits_for_the_parents_reindex` | acceptance; kn-core |
| R14 | `a_module_collection_takes_converter_rows_only_at_the_planned_version` | kn-core |
| R15, R16 | `data: an old password and an old access token still work`, `data: an unbound profile with users blocks` | acceptance |
| R17 | `protected_columns_cannot_be_mapped`; a check that the list covers every such column of the V227 manifest | converter unit |
| R18, C4 | `data: a killed import resumes without duplicates` (more than 1,000 rows) | acceptance |
| R19 | `data: verify finds one changed value, author or date` | acceptance |
| R20, R21 | `data: an unverified tenant cannot be reactivated`, `data: an abandoned tenant can only be decommissioned` | acceptance |
| R22 | `data: the plan report lists unmapped target fields` | acceptance |
| R23 | `data: reports hold no names or values` | acceptance |
| `email-suppressions` | `data: a suppressed address stays suppressed`, `only_listed_system_collections_are_targets` | acceptance; converter unit |
| R24 | `data: a list without a usable value gains the included one`; `include_adds_a_value_once` | acceptance; converter unit |
| R25, R27 | `data: a photo collection without a policy is refused`; `data: the plan counts files by type and problem` | acceptance |
| R26 | `a_key_outside_the_prefix_is_refused`, `the_reader_follows_no_redirect` | converter unit |
| R28 | `data: a killed copy resumes without a second object`; `data: a changed object is refused` | acceptance |
| R29 | `data: a missing file blocks unless the mapping skips its row`; `data: a caption the policy refuses blocks unless dropped`; `data: an object no row names is counted` | acceptance |
| R30, R31 | `data: an imported photo is private until approved`; `data: verify finds one changed byte` | acceptance |
| Mapping file | `every_source_kind_maps_exactly`, `a_lossy_type_change_blocks`, `a_parent_value_is_read_one_step_away` | converter unit |

## 7. Contracts touched

- `kn-core/crates/kn-migrate-from-kelta/contracts/data-mapping.schema.json` (new, private to the tool).
- The amendment adds `include` and `file` to that schema, the file inventory to the artifact (its version advances) and the file counts to the report. `acceptance/migration` gains a second bucket of its MinIO as the source store, filled with made-up images.
- `contracts/report.schema.json` gains the `dataImport` part, the `abandon` operation and the place of a refusal.
- The encrypted artifact gains the datasets an `import` disposition names, so its version advances.
- `kn-protocol`: the tenant status change documents `409` `IMPORT_IN_PROGRESS`. No new route.
- A kn-core migration: the target kind and batch checkpoints on the migration journal.

Security review covers all of it: the converter, `core-tenancy`'s import, the pipeline's import mode, and the identity stage.

## 8. Docs to update

The converter's `README.md` and `mapping-coverage.md`, `acceptance/migration/README.md`, `kn-core/docs/system-collections.md` if a system collection changes, `specs/p7/README.md` and this status line.
