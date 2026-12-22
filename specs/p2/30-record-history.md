# P2.30 — Record history and the activity timeline

> **Status:** 🟢 Built in kn-protocol (#120, #125), kn-core (#131, after p2/21's #130), kn-sdk-web (#55), kn-shell (#55) and kn-notify (#33). On a local all-in-one test stack on 2026-11-07, with `kn` patched to those branches (kn-core before its rebase onto p2/21 and the C8 commit, which no acceptance case reads), `acceptance/authz/tests/record-history.spec.ts` passed 33 of 34 (the guest case waits for p2/18) and `acceptance/ui/tests/end-user/record-history.spec.ts` passed 8 of 8. Decisions recorded by Craig, 2026-11-06. No gate run and no `kn` pin yet.
> **Security slice:** history is read through the record's authorization (kn-core
> `crates/core-authz/**` read paths).
> **Repos:** kn-core, kn-protocol, kn-notify (seed row), kn-sdk-web, kn-shell, kn-dev · **Extractor:** spec session
> 2026-11-06 · **Implementer:** must be a different session.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` (the checkout read;
> slices 14 and 24 cite `2b75fbd`). Kelta Next read at kn-core `c30839a`, kn-notify `14e9907`,
> kn-protocol `16ebb01`.

Paths: `W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`.

## 1. Scope

Inventory rows: `core.audit.record-versions`, `shell.activity-timeline`. Field history
(`core.audit.field-history`, `later`) is done by this slice's versions (README → Cut or merged).

**Jobs.** Someone reading a record can see who changed what and when, compare versions, and see the
record's activity (changes and mail) in one timeline. A collection turns this on with
`trackHistory`. What a reader sees of an old version is what they may see today.

Kelta Next already has metadata history for `config` collections: table `record_version`, routes
`_history`, `_history/{version}`, `_diff`, `_revert`, resource `record-versions`
(`core-metadata/src/history.rs`, `core-api/src/routes.rs:96-103`). A data collection answers `404`
on them (`core-query/src/engine.rs:672-674`), and `trackHistory` is stored and ignored (p1/07 Q15).
This slice serves those read routes for user collections, on a data-side store, and adds one
collection-wide read for deleted records (C15). `trackHistory` on a **field** (`fields.v1`) stays
stored and ignored: field history is cut.

Out of scope: the retention sweep (Phase 3 job type, design call 5; its `history.retention.*`
settings are defined by that slice, spec p3/04 C16: kn-core lists them only in its test list `APPENDIX_A`), metadata history and its editors
(19), approvals and flow runs on the timeline (Phase 3 rows), notes, attachments and shares
(`later`), restore of a record (§ 4).

### Production usage (read 2026-11-06, aggregates only)

21 collections have `trackHistory` on and 6 of them have versions: 56,867 rows, 1 `DELETED`, 135 MB
with indexes. Average snapshot 1.5 KB, largest 32 KB. Full snapshots are affordable at this scale.

### Assumptions about slices 24 and 21

Craig decided 24's Q1–Q3 and 21's `secret` rule on 2026-11-06 (`secret` implies server-only, no
public override). 24 and 21 are still being closed. This spec depends on them only here.

- **A1.** `ReadScope` carries 24's field set, by current field name (`fields: Option<BTreeSet<String>>`
  today). History maps field id → current name, then intersects. If 24 makes it opaque, the same
  intersection runs by id.
- **A2.** 24's restrictions bind a platform admin's ordinary session, so they bind history too.
- **A3.** `createdBy`, `updatedBy`, `createdAt`, `updatedAt` have field rows and can take field grants.
- **A4.** 24 still owns name-keyed **metadata** history (its review item 2). This spec closes that
  item for user collections by keying on field UUIDs (C3). It does not touch `record_version`.
- **A5.** A field's protection is fixed at creation (21 R9, C7, in kelta-io/kn-dev#333). So a
  protected field never has a value in a snapshot, and this spec needs no transition. 21's route to
  protect existing data is a new field, a copy and a delete of the old one, so deleting a field removes
  its key from versions (Design → Protected fields).
- **A6.** 21's `encrypted`, server-only and `secret` facts are readable from the resolved field.
- **A8.** 21 R7 opens a stored encrypted value in only two places. History adds no third (Write).
- **A7.** Slice 25's `ReadScope` rows and `Guest` caller exist. If 30 lands first, rows are empty
  and the guest rule is the existing anonymous `401`.

## 2. Behavior to keep

### Versions

| # | Rule | Reference |
|---|---|---|
| R1 | `trackHistory` defaults to false. Off, no versions are written. System collections are never versioned here. | `MIG/V174__record_versioning.sql:5`; `W/listener/RecordVersionHook.java:183` |
| R2 | On a tracked collection, each create, each update that changes a tracked field, and each delete writes one version with a full snapshot. A no-op update writes none. | `RecordVersionHook.java:112-132,139-171` |
| R3 | `changedFields`: on create the non-null user fields; on update the fields that differ; on delete empty. Audit and identity keys are left out. | `RecordVersionHook.java:53-57,112-117` |
| R4 | Version numbers start at 1 per record and rise by one, with no gap, under concurrent writers. | `W/repository/RecordVersionRepository.java:34-45,95-99`; unique key `V174:31` |
| R5 | A version carries `versionNumber`, `changeType` (`CREATED`, `UPDATED`, `DELETED`), `changeSource`, `changedBy`, `changedFields`, `snapshot`, and its time. | `RT/.../AuditLogSystemCollections.java:115-143`; kn-protocol `record-version.v1` |
| R6 | Server-only values never enter a snapshot or `changedFields`. | `RecordVersionHook.java:194-208`; p2/21 R5 |
| R7 | Turning `trackHistory` off keeps existing versions, and they stay readable. A record created before tracking starts has `UPDATED` as version 1. | `V174`; reference gap 17 |
| R8 | A collection's versions go when the collection is deleted. A record's versions outlive the record. | `MIG/V182:20-23`; `CollectionDeletionScenarioTest:148` |
| R9 | A cascade delete and a `LOOKUP` cleared by a cascade version each record they touch, like any write. | `core-query/src/cascade.rs` (through the pipeline) |

### Reading

| # | Rule | Reference |
|---|---|---|
| R10 | Versions list newest first, paged. | `UI/components/RecordHistory/useRecordVersions.ts:102-107`; C7 |
| R11 | A caller with no read on the collection gets the list's `403`. A caller with read, on a row outside their scope, gets exactly what a missing record gets. Both on every history route. | `EmailLogController` does this; C2 fixes the versions gap |
| R12 | A snapshot and `changedFields` hold only fields the reader may read now, under current policy, not the policy at write time. The diff is computed on those alone. | `W/interceptor/RecordVersionSecurityAdvice.java:62-65,181-205`; p2/24 R10 |
| R13 | A field the collection no longer serves is left out. | `RecordVersionSecurityAdvice.java:181-197` |
| R14 | Historical lookup ids are returned raw; a client may render them as ids. | `RecordVersionDetail.tsx:1-9`; inventory note |
| R15 | Tenant isolation: another tenant's record id answers as missing. | `V174:47-52`; rule 4 |

### UI

| # | Rule | Reference |
|---|---|---|
| R16 | The record page shows a History tab only when `trackHistory` is on. With tracking turned off, existing versions stay reachable by API only (R7). | `UI/pages/ResourceDetailPage/DetailTabBar.tsx:285-291`; retired `record-history.spec.ts:112-135` |
| R17 | The tab has loading, failed ("Failed to load record history.") and empty ("No versions recorded yet.") states. | `RecordHistoryTab.tsx:99-121` |
| R18 | A row shows `vN`, a summary, the date and the author, falling back to the raw id. | `RecordHistoryTab.tsx:92,162-199` |
| R19 | Opening a version renders its snapshot read-only over the record's current visible fields, with a "Changed" badge per changed field and a way back. A field with no key in the snapshot shows "Not recorded", never empty or its current value. | `RecordVersionDetail.tsx:1-9`; retired spec `:40-110` |
| R20 | `?tab=history&version=N` opens that version directly. | `RecordHistoryTab.tsx:285-287,302-316` |
| R21 | The timeline shows on the record page, newest first across sources; five entries, then a "Show more" toggle; "No activity yet." when empty. | `UI/components/ActivityTimeline/ActivityTimeline.tsx:188,631,651,672-677` |
| R22 | An untracked record's timeline shows created and updated entries from the record's own stamps. A tracked one shows versions instead. | `ActivityTimeline.tsx:433,436-458` |
| R23 | A version entry reads "Updated N fields: a, b", shows its author and links to that version in the tab. | `ActivityTimeline.tsx:713-721,732`; retired spec |
| R24 | Mail about the record appears for a caller who may read the mail log. | `W/controller/EmailLogController.java:77-88`; p2/07 C7, D7 |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | **`_history` routes, not `/api/record-versions`.** The README row, the inventory row and p1/03 name a collection route. Routes under the collection replace it: the gate resolves the collection from the URL and applies that record's authorization, with nothing per-row to get wrong. The reference's UI filters by `collectionId` and `recordId`; its published docs and CLI example filter by `recordId` alone (`data-model/record-history.md`, `examples/agent-operates-library.md:349`), which `/api/{collection}/{id}/_history` answers once the caller names the collection. A cross-collection list would need per-row authorization and snapshot projection across collections, for no job. | yes | The reference's collection route is its worst hole (C2). The `record-versions` resource type stays. |
| C2 | **The record's own authorization gates history.** The reference checks fields only: a caller denied the collection or record reads its versions, less hidden fields. | yes | The security point of this slice. |
| C3 | **Snapshots and `changedFields` are keyed by field UUID on disk.** A companion has no field row (p2/05, for example a `CURRENCY` field's code), so its key is `<parent id>#<suffix>` and it follows its parent's visibility. The wire keeps names: the current name, mapped at read. | no | Closes 24's review item 2 for data collections. A rename keeps its history; a deleted field stays unreachable; a new field reusing the name matches nothing. |
| C4 | **Written in the record's transaction; a failure fails the write.** The reference commits the record first and logs a lost version. | yes (rare `5xx`) | History with silent gaps cannot answer "who changed this". Same as metadata history (C12 there). |
| C5 | `changedBy` is the actor. On delete it is the deleter; the reference records the last updater. A guest or platform write is null, except an approval outcome, whose `changedBy` is the acting user (spec p3/11 C10). Amended by spec [p5/01](../p5/01-delegated-tokens.md) C17: a version written with a delegated token has `changedBy` the caller and the optional to-one `users` relationship `changedVia` (the install's principal, column `changed_via`), readable exactly when `changedBy` is. | yes | The reference's author is wrong on delete. |
| C6 | `changeSource` is truthful. `Actor::User`, `PlatformAdmin` and `Guest` write `API`, whichever arrives over HTTP (`actor.rs:85-91` gives `PlatformAdmin` `SYSTEM` today, for config; the data branch does not). `Actor::Platform` writes `SYSTEM`, except `PlatformWriter::APPROVALS`, which writes `APPROVAL` (spec p3/11 C10). `WORKFLOW` waits for Phase 3, `IMPORT` for the Phase 7 converter. The reference writes only `UI` or `SYSTEM`. | yes | The promised values, already in `record_version`'s CHECK. |
| C7 | The server sorts newest first and pages; the client never truncates. The reference sends no `sort`, so its windows keep the **oldest** rows. | yes | Long-lived records lost their newest activity. |
| C8 | **Protected fields keep no value in a snapshot.** See Design → Protected fields. | yes | The reference stored ciphertext on update and **plaintext** on delete, and reported every update as changed. |
| C9 | A deleted record's versions are readable only with an all-row scope (Q3). | yes | No live row to test a row predicate on; fail closed. |
| C10 | Audit members of a version follow their field: `changedBy` needs `updatedBy` readable, the time needs `updatedAt` readable, and on a `CREATED` version `createdBy` and `createdAt` instead. Otherwise the member is left out, which differs from `changedBy` null (a platform or guest write). A `CREATED` snapshot's `updatedBy` and `updatedAt` hold the creator and creation time, so they are left out too when `createdBy` or `createdAt` is hidden. The row's `id` is a random UUIDv4, an exception to the UUIDv7 default, because a v7 id encodes the write time. | yes | History must not outrun field security. |
| C11 | Timeline sources are read-only package rows, and fetch failures show. See Design → Activity sources. | yes | Design call 6. The reference swallows every error, so a `500` looks like no activity. |
| C12 | The history tab and timeline refetch on the record's realtime invalidation. | yes | The reference's 5-minute `staleTime` shows stale history. |
| C13 | `_history` gains JSON:API paging for every collection, config included. | yes | It is unbounded today. Slice 19 reads it through the same handler. |
| C14 | A data-side table, not `record_version`. See Design → Store. | no | p8/01 seams S2, S4 and its data table. |
| C15 | **`GET /api/{collection}/_history`** lists a collection's versions newest first, with `filter[changeType][eq]` and `filter[recordId][eq]`, only for a caller with an all-row read scope; anyone else gets `403`. It is how deleted records are found, since `_history` needs the id and the record page `404`s (Q2). Order is `created_at DESC, record_id, version_number DESC`, a total order; with `updatedAt` or `createdAt` hidden it is `record_id, version_number DESC`. Record ids are UUIDv7 in the database and serve as the platform's wire ids (`<prefix>_<22 characters>`, spec p10/09), so that is still creation order and `recordId` shows the creation time, as the live `id` does: 24 owns that residue. | yes | The reference's docs sell versions as what survives a hard delete (`collections.md:112-114`). |

Reference bugs fixed by not porting them: the `{{level}}` placeholder, "Updated 0 fields: " (R23's
empty case reads "Record updated"), and `meta.totalCount` counting rows the advice removed.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET /api/record-versions` and its generic `filter[...]` | C1, C15. | The UI: `useRecordVersions.ts:102-107`. Docs and CLI use `recordId`, kept under the collection |
| `_revert` on a data record | No restore exists today, in API or UI. Answers `404` as now, before any version read, so it is no oracle for an editor. A restore would write through the pipeline with every 24 and 25 rule; it is one slice when wanted. | `application.yml:217-218` only calls versions a "restore source" |
| `field_history` and `/api/field-history` | Versions carry every change of every field (README → Cut or merged). | 108 rows, 1 tenant |
| Timeline notes, shares, attachments | Rows are `later`. Each is a package row when it lands. | `files.notes`, `core.authz.record-shares` |
| Timeline approvals, flow runs | Phase 3 rows, no shell change. | design call 6 |
| `meta.maskedFields` | Masking is `later`. | README → Not in Phase 2 |
| Retention sweep | Phase 3 job type (built: `core.history.retention`, spec p3/04 C11). Versions accrue until then; it keeps p1/03 Q7's rule, never removing a record's newest version. | design call 5 |

## Design

### Store

A new table, `data_record_version`, in `public` on the shared database. p8/01 lists record versions of
user collections among the tables that move to `kn_data` on an external database; that schema exists
only there. Using `public` here needs no new schema, role or grant: a kn-core migration creates it, and
`0001`'s default privileges apply as for every kernel table. On an external database
p8/01 creates the same columns as `kn_data.data_record_version`, with its
`CHECK (tenant_id = '<tenant>'::uuid)`. That is p8's work; nothing here assumes it.

```sql
CREATE TABLE data_record_version (
    id uuid PRIMARY KEY,              -- random v4 (C10)
    tenant_id uuid NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,      -- no foreign key: it would join control and data (p8/01)
    record_id uuid NOT NULL,
    version_number integer NOT NULL CHECK (version_number > 0),
    change_type text NOT NULL CHECK (change_type IN ('CREATED','UPDATED','DELETED')),
    change_source text NOT NULL CHECK (change_source IN ('API','WORKFLOW','SYSTEM','IMPORT','APPROVAL')),
    changed_by uuid,
    changed_fields jsonb NOT NULL,    -- array of field keys (C3)
    snapshot jsonb NOT NULL,          -- { field key: value }
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id, record_id, version_number)
);
CREATE INDEX ON data_record_version (tenant_id, collection_id, created_at DESC);  -- C15
```

Forced RLS on `tenant_id`, as `record_version` (`0003_kernel_metadata.sql:253-254`). The unique key's
order serves newest-first paging of one record.

The writer is `history::write_data_version(tx: &mut Tx<'_, '_>, collection, version)`, taking any `Tx`
with `tx.tenant()` set, as `write_version` does. Today that is `Tx::Tenant`: `table_of` refuses a user
record on any other (`store.rs:134`). When p8/01 lands, its one engine transaction parameter routes this call.

**Seams.** S2: the table is data-side and written in the record's transaction, with no read of a
control table. `write_version`'s `collection_row_id` lookup does not carry over: the resolved
`Collection` must carry the collection id and each field's id from the registry
(`UserField.id` has it at load), and `trackHistory`, which `UserCollection`, the `COLLECTION*` selects
and `CollectionSpec` do not carry today. S4: a record write adds nothing to a control table. S1: no statement
joins this table with `public`'s control tables, so `changedBy` stays a raw id, resolved by the client.

`check_catalog` (kn-sdk-rust `kn-db/src/testing.rs:685-727`) requires the tenant foreign key and
`UNIQUE (tenant_id, id)` on a `public` table, and `kn-core/src/schema.rs`'s expected lists gain this
one. p8/01's copy swaps the foreign key for its CHECK.

With no foreign key to `collection`, removal is explicit: collection delete issues `DELETE FROM data_record_version`
in the step that drops the table, after the drop statement, whose lock waits for in-flight writers (R8). Kelta Next has no tenant delete yet; whichever slice adds one
removes these rows too.

`record_version` keeps metadata history unchanged. The two stores share `Version` and the wire
resource. Only data versions use the key projection below; config versions stay name-keyed, on
`Admitted` (A4).

### Write

`history::tracked` stays config-only. `finish` stage 11 gains a second branch: a `Kind::Data`, non-system
collection with `trackHistory` writes to the data store. Records with one write path get one version;
cascades already go through the pipeline.

- Serialized by the record's row lock, with the unique key as a backstop, as `record_version` (Q23).
- The snapshot holds each active field's value and each companion's, by key (C3), except `id`,
  `tenantId`, platform-derived fields, protected fields and their companions. Platform-derived means
  computed, or 27's stored rollups, by a `platformDerived` fact on the `field-types` catalog entry: a
  rollup is a stored column, so "computed" does not cover it. It differs from `FieldSpec.derived`
  (`spec.rs:291`). These fields stay out of `_diff` too, and a change to one alone writes no version.
- `write_data_version` inserts `created_at` with `clock_timestamp()`, since `now()` ties a cascade's
  rows. The column default stays `now()`, which `check_types` requires.
- `changed_fields` compares before and after images for plain fields. An encrypted field is listed
  when the write **supplied** it, compared with nothing: its stored form has a fresh nonce, and opening
  it here would break 21 R7. So a resend of the same value lists it and writes a version, and an update
  that omits it does not (21 R12). On create, a supplied null is not listed (R3). Server-only fields,
  so every tenant `secret`, never appear.
- The version builds its own list and does not reuse the event's, which 21 C6 extends with supplied
  secrets. An update whose own list is empty writes no version, so a secret-only update writes none
  (R2), although `finish` runs for it.
- `trackHistory` comes from the served registry. A tracked-attribute edit bumps the collection's
  `current_version`, so a request on an older definition fails `check_definition` before commit and
  retries from the database (`engine.rs` C21, `records.rs:1219-1223`). A write whose check passes just
  before the flag commits writes no version; turning tracking on promises versions from then on, and
  that window is one transaction. Only `ConfigChanged` changes the registry (rule 3).

### Read

`Admitted` (`engine.rs:138-142`) goes for data collections. For `_history`, `_history/{version}`
and `_diff`:

1. **Gate.** `access` for `Read`. No grant is `403`, as a list. A guest is `401`, always (spec p2/25).
2. **Record.** Look up the live row in the request's transaction with `scope.conditions()` added.
   - Found: go on.
   - Otherwise, with a narrowed scope: `404`, one identical body, **before** any query of versions, so
     a foreign, a deleted and a never-existing id cost the same statements (C9).
   - Otherwise, with `scope.is_all()`: go on if versions exist, else `404`.
3. **Rows.** Page versions newest first in SQL. No post-filtering, so totals are right. A live, readable
   row with no versions answers `200` with an empty `data`, tracked or not, on a user collection (R17).
   A system `Kind::Data` collection and every config collection keep today's `404` on no versions.
4. **Project.** One function with two outputs:
   - *Readable keys.* A key is readable when it is an active field of the collection (or a companion of
     one), and its current name, or its parent's for a companion, is in `scope.fields()` (or the set
     is `None`).
   - `snapshot`: readable keys that are not protected. `changedFields`: readable keys that are not
     server-only, so an encrypted field shows as changed (Protected fields).
   - Map keys to current names. Unknown, inactive or ambiguous keys are dropped, never default-visible.
     Apply C10.
5. **Diff.** Project both sides, then compare, leaving out audit keys and platform-derived values. `toVersion=current` reads the live row through the ordinary scoped read and
   the same snapshot builder, so both sides are keyed alike; for a deleted record it is `404`.

A foreign or missing record is the record's `404` on all these routes. `VersionNotFound` answers only
for a version missing from a record the caller may read.

`GET /api/{collection}/_history` (C15): steps 1 and 3 to 4, after refusing a narrowed scope with `403`.
`filter[changeType][eq]` and `filter[recordId][eq]` are the only filters; any other is `400`, and so
is `sort`. It serves user collections only; on any other it is `404`.

A row whose `changedFields` projects empty stays listed, as `UPDATED` with `[]` (Q3). With `updatedAt`
hidden the time goes too (C10); the number, `changeType` and `changeSource` remain.

History follows the current owner: after a reassignment the new owner reads the whole history, and the
old owner gets `404` (Q3). The rule is "read through the record's authorization", and authorization is
current.

`_revert` on a data collection stays `404` (§ 4), refused before `engine.revert` reads a version. `/api/me/permissions` is unchanged.

Slice 24's own `ReadScope` projection covers these routes because step 4 reads it. A later read rule
that extends `ReadScope` reaches history with no code here.

### Protected fields

A field that is encrypted, server-only or `secret` has **no value in any snapshot**. An encrypted
field's key may appear in `changedFields`, so a reader whose field set admits it learns it changed. A
server-only one never appears (R6).

Storing ciphertext instead would give a second copy to re-encrypt and rotate under 21 R11, for a value
few readers should see. The cost is Q1.

Protection is fixed at creation (A5), so there is no old plaintext to remove and no transition. Every
snapshot of a protected field, from its first write, has no value. Companions follow their parent at
write, at read and in `changedFields`. The `trackHistory` attribute of `fields.v1`, which 21 refuses
on a protected field, stays stored and ignored: this section is how sealed history reads, and 21 may
keep or drop that refusal.

Deleting a field removes its values from versions, in the transaction that drops the column:
`UPDATE data_record_version SET snapshot = snapshot - <keys>, changed_fields = changed_fields - <keys>
WHERE … AND (snapshot ?| <keys> OR changed_fields ?| <keys>)`, for that tenant and collection, with the
field's key and its companions', tracked or not (R7). It runs **after** the `DROP COLUMN`: that lock
waits for in-flight writers, so none can commit the key afterwards. So plaintext does not outlive
the field at rest, which 21's copy-and-delete route needs (21 says a reader of the database or a backup
is its threat). This needs no cursor or durable state: the lock covers writers already running, and the bumped
definition makes `check_definition` refuse any that start later. A deleted field's old values cannot be
recovered from history, as they cannot from the record.

### Personal data

A deleted record's values stay in its versions until retention, and retention is Phase 3, with
`history.retention.dry-run` default on. That matches today. An age sweep is not p1/03 Q6's scrubbing on
anonymization: the slice that builds anonymization (the `ANONYMIZED` status has no writer yet) owns
removing a person's values from versions. No tenant uses Kelta Next before
Phase 7.

### Phase 7 conversion

`kn-migrate-from-kelta` converts each reference `record_version` row: snapshot and changed names map to
field keys through the tenant's field rows, each protected value is dropped, as are ciphertext and the
reference's delete-time plaintext, and a name with no field is dropped. A current name cannot
authorize an old value (24 → name-keyed history), so the converter builds each field id's name
intervals from the reference's `setup_audit_trail` rows for `fields` (`AuditBeforeSaveHook.java:40,126-127`)
and maps a name only inside an interval of that field. With no evidence for that time, the name is
dropped, as is a name two fields hold at one time, and a field whose last audited name differs from
its live name loses its open-ended interval, since audit writes can be lost
(`SetupAuditService.java:44-51`). This covers a field deleted and recreated, a rename onto a freed name,
and a swap. A name
may be the physical column, and a `<field>_currency_code` maps to its parent's companion key.
`changeSource` becomes `IMPORT`.
Version numbers are kept. p1/03's mapping of those rows changes to this one.

### Activity sources

A new read-only system collection `activity-sources`, kind `config`, written only by packages, like
`permissions`. No tenant writes it. Its rows are package provenance and never edited, so 08's `inTree`
keeps them out of a tenant's config tree. It carries no secret, so it has no permission list.

| Attribute | Meaning |
|---|---|
| `name` | natural key |
| `order` | tie-break for equal times |
| `kind` | closed: `versions` (rendered as R23), `entries` (generic) or `notes` (kn-dev spec p8/25 R21: entries of kind note or task, drawn as cards with a body; a task's status and due date) |
| `path` | under `/api/`, with only the placeholders `{collection}` and `{id}` |
| `params` | query parameters; values may use the same two placeholders |
| `timeField`, `actorField`, `titleField` | attributes of a result, for `entries` and `notes`; `actorField` may name a to-one user relationship (`createdBy`, `createdByUser`) |
| `link` | optional (kn-dev spec p8/25 R22): a path template for opening one row, under `/api/` or `/modules/<moduleId>/`, with the placeholder `{id}` only |
| `titleMessage`, `titleVariant`, `detailField` | an `app` copy key for the title, the attribute choosing its variant, and an attribute shown as a second line (spec p3/12 C9) |

Seeds: core `record-versions` (`versions`, `/api/{collection}/{id}/_history`), and kn-notify
`email-messages` (`entries`, `/api/notify/email-messages`, `filter[record]={id}`,
`filter[recordType]={collection}`), in kn-protocol's `packages/system-modules/kn-notify`, vendored as
its other records are. Phase 3 adds approvals and flow runs as package rows, with message titles and a detail line (spec p3/12 C9).
`core-model` validates a row at package load: `path` starts `/api/` and contains no `..`, `%`, `?`, `#`
or other placeholder. The shell URL-encodes both values and sends the request with the normal SDK
client, so it reaches only the tenant's own API. Titles render as text.

**The shell.** `kn.record-detail` gets tabs, with the History tab and the timeline as parts of the
block, in kn-sdk-web `packages/blocks`, loading sources only after the record itself loaded. Slice 34
moves them to `detail.tab` and `detail.rail` slots. Two seams are new:

- `collection-schema.v1` and `collection_schema.rs` gain `trackHistory`, since
  `useCollectionDefinition` reads that document and not `collections`.
- The blocks context, which has `navigate` only (`context.tsx:18`), gains a read of the route's query
  parameters, for R20.

It skips a `versions` source unless `trackHistory` is on (R16, R22). For each other source the block
asks for one page, newest first, and merges by time, then `order`. An entry
with no time (C10) stays in the tab and leaves the timeline. Merging uses a low-water mark: the newest
last timed entry among sources with more pages. A source whose page has no timed entry sets no mark and adds nothing to the timeline, though the tab still lists it. Only entries at or after the mark are shown, so a later page
cannot reorder what was shown. "Show more" reveals fetched entries, then fetches the next page of the
source holding the mark, so no timed entry already fetched is dropped (C7). A source answering `401`, `403` or `404` is left
out silently: it is not this reader's. Any other failure shows "Some activity could not be loaded."
beside what did load. The block has a loading state.

**Mail.** p2/07 D7 said the timeline shows a record's mail only to a caller who may read the record.
The block fetches mail only after that read succeeds; that is display. The server boundary stays
`VIEW_EMAIL_LOG`, tenant-wide by p2/07 C7, and the linkage is sender-supplied. A mail's subject is not
field-projected. The permission's holders can read the whole log already, so this adds nothing.

## 5. Resolved decisions

Craig accepted every recommendation on 2026-11-06.

**Q1. Old values of encrypted fields.** Decided: no value in history (C8). History says an encrypted
field changed but never shows its old value. The reference stores ciphertext and never shows a usable
value either on update, so this loses little, though a reader cleared for the field loses the old value too, and the
reference's delete snapshot did hold plaintext; keeping ciphertext would add re-encryption and rotation
to 21's transition.

**Q2. Finding deleted records.** Decided: keep C15, for all-row readers only. The record page `404`s
after a delete, so a deleted record's versions need a way in. Production has 1 `DELETED` version in
56,867, but the reference's docs sell this.

**Q3. What history reveals to a reader.** Decided: accept all three. Each follows "current
authorization", and each is a real exposure.

- A new owner reads the record's whole history, including values from the previous owner's time. A
  narrower rule needs an ownership timeline per record. This arises only with a `LOOKUP` owner;
  production has 0, and a `createdBy` owner never changes.
- A version with only hidden changes stays listed with `changedFields: []`, showing when and how often
  a hidden field changed. With one hidden field that is exact. Hiding such rows needs a SQL filter on
  `changed_fields` and leaves number gaps.
- An owner loses access to their own record's history once it is deleted, unless they hold an all-row
  scope (C9). Keeping it would mean testing the owner against the last snapshot.

**Design call.** Craig also accepted C1: `_history` routes, not `/api/record-versions`. README row 30's
wording is updated in this PR.

## 6. Test map

Black-box cases are tagged by `forSlice('p2/30')`. The guest case stays a draft until spec p2/18 lets
`core.api` become a guest route; `authz_it::owner_guest::a_guest_gets_401_on_every_history_route` holds
the rule natively. `authz_it::owner_guest::history_follows_the_owner_scope` and
`::a_new_owner_reads_the_history_and_the_old_owner_gets_404` hold R11 and Q3 natively too.
`::cascade_rows_have_distinct_times` is part of `::cascade_versions_each_record`. C8 is built on p2/21:
`::encrypted_value_is_never_stored` (create, update and delete; sentinel search of the rows and the
collection history) holds the encrypted, `secret`, companion and delete-snapshot rows, and
`::an_encrypted_field_is_listed_only_when_supplied` the listing, resend, secret-only and
null-on-create rows.

| Rules | Test | Where |
|---|---|---|
| R1, R16, R17 | `record-history.spec.ts › an untracked collection answers an empty history`; `› a system collection has no history` | acceptance/authz |
| R2, R3, R5, R10 | `› create, update and delete each write a version, newest first`; `› a no-op update writes none` | acceptance/authz |
| R4 | `› concurrent updates get consecutive numbers` | acceptance/authz |
| R7 | `› turning tracking off keeps the versions readable`; `› a record older than tracking starts at UPDATED` | acceptance/authz |
| C13 | `› history pages` | acceptance/authz |
| R11, C2 | `› a caller without read gets 403 on every history route`; `› a row outside owner scope answers as a missing record` | acceptance/authz |
| C9 | `› a deleted record's history needs an all-row scope` | acceptance/authz |
| R12, C10 | `› a hidden field is absent from snapshot, changedFields and diff`; `› hiding updatedBy hides changedBy` | acceptance/authz |
| R12 | `› a field hidden after it was written is absent from old versions` | acceptance/authz |
| C3, R13 | `› a field name is immutable, so its history keeps the name` (a tenant field cannot be renamed; a package rename keeps its key: kn-core `kernel_field_api_rename_preserves_identity_history_and_references`); `› a deleted field's name reused by a new field shows no old value` | acceptance/authz |
| R15 | `› a guest gets 401 on history` (p2/25); cross-tenant id, `history_it::tenant_isolation` | acceptance/authz; kn-core integration |
| C5 | `› the deleter is the author of a delete` | acceptance/authz |
| C3 | `› a currency field's code keeps its history` | acceptance/authz |
| C6 | `› an API write is API` ; `history_it::platform_write_is_system`; `::platform_admin_and_guest_are_api` | acceptance/authz; kn-core integration |
| R11 | `› a foreign and a missing record answer alike on every route`, comparing bodies | acceptance/authz |
| C10 | `› hiding createdBy hides the creator of version 1` | acceptance/authz |
| C15 | `› the collection history obeys field grants`; `› the collection history refuses other filters, sort and config collections` | acceptance/authz |
| § 4 | `› revert is no oracle for a scoped editor` | acceptance/authz |
| Read 5 | `› a diff to current on a deleted record is 404` | acceptance/authz |
| C10 | `› hiding updatedAt hides the time`; `history_it::version_id_is_not_time_ordered` | acceptance/authz; kn-core integration |
| C15 | `› a deleted record is found through the collection history`; `› a narrowed reader gets 403 there` | acceptance/authz |
| Q3, A2 | `› a new owner reads the history and the old owner gets 404`; `› a version with only hidden changes stays listed, empty`; `history_it::platform_admin_history_obeys_field_restrictions` | acceptance/authz; kn-core integration |
| R14 | `› a lookup value in a snapshot is the raw id` | acceptance/authz |
| C8 | `history_it::encrypted_field_shows_as_changed_with_no_value`; `::a_tenant_secret_never_appears`, written through the API; `::a_secret_only_update_writes_no_version`; `::a_companion_of_a_protected_field_has_no_value` | kn-core integration, after p2/21 |
| § 4 | `› revert on a data record is 404`; `› /api/record-versions is not served` | acceptance/authz |
| R16–R20 | `ui record-history.spec.ts › versions show newest first and open a read-only detail`; `› a collection without tracking has no History tab`; `› a version deep link opens it` | acceptance/ui |
| R21–R23 | `› the timeline links an update to its version`; `› an untracked record shows its stamps` | acceptance/ui |
| R24, C11 | `› a member without VIEW_EMAIL_LOG sees no mail and no error` | acceptance/ui |
| C4 | `history_it::failed_version_rolls_back_the_record`; `::rollback_leaves_no_version_and_no_event` | kn-core integration |
| C14 | `::record_write_touches_no_control_table`, joining p8/01's `record_write_changes_no_control_row`; `::no_statement_joins_public` | kn-core integration |
| R9 | `::cascade_versions_each_record` | kn-core integration |
| R8 | `::collection_delete_removes_its_versions`; `::a_write_racing_a_collection_delete_leaves_no_version` | kn-core integration |
| C8 | `::encrypted_value_is_never_stored`, sentinel search of the row; `::an_encrypted_field_is_listed_only_when_supplied`; `::delete_snapshot_has_no_plaintext` | kn-core integration |
| Write | `::a_stale_definition_writes_after_retry`; `::cascade_rows_have_distinct_times`; `::a_rollup_stays_out_of_snapshots_and_diff`; `::a_field_delete_removes_its_keys_and_companions`, with tracking off too; `::a_write_racing_a_field_delete_leaves_no_key` | kn-core integration |
| C10, C15 | `::hidden_time_orders_by_record`; `::hidden_created_at_drops_updated_at_from_version_1` | kn-core integration |
| Read | `::unknown_inactive_or_ambiguous_keys_are_dropped`; `::companion_follows_its_parent`; `::diff_is_computed_after_projection`; `::narrowed_miss_queries_no_versions` | unit, kn-core integration |
| C11 | `activity-sources` row validation: absolute path, `..`, `%`, `?`, other placeholder, non-`/api/` refused | unit |
| C11, C7, C12 | block tests: merge order, low-water mark across pages, an entry with no time, "Not recorded" for an absent key (R19), `versions` skipped with tracking off, mail fetched only after the record read and shown when allowed (R24), `403` silent, `500` notice, refetch on invalidation | kn-sdk-web |
| Phase 7 | converter: names to keys, protected values dropped, unknown names dropped, a field deleted and recreated, a rename onto a freed name, a swap, a name two fields hold at one time (overlapping intervals), a lost audit row, a currency code | kn-migrate-from-kelta, Phase 7 |

## 7. Contracts touched

kn-protocol first:

- `schemas/metadata/record-version.v1`: the `changedBy` relationship and the `createdAt` attribute
  become optional (C10). Absent differs from `changedBy` `data: null`. The OpenAPI `_history`,
  `_history/{version}`, `_diff` gain paging and data-collection answers, and
  `GET /api/{collection}/_history` joins them, each with `x-kn-caller: member`.
- `schemas/config/types/activity-sources.v1`: the new type (read-only, package-written).
- `field-types` catalog schema and rows: `platformDerived`, true on computed types and on 27's `ROLLUP_SUMMARY`,
  `ROLLUP_SUMMARY_DATE` and `ROLLUP_SUMMARY_DATETIME` entries when they land.
- `collection-schema.v1`: `trackHistory`. `collections.v1`: its description names the behavior.

No new event: a history row needs none, and record events are unchanged. No new setting.

## 8. Docs to update

kn-core `CLAUDE.md`, `docs/schema.md` and `docs/authorization.md`; `acceptance/authz/README.md`,
`acceptance/ui/README.md`; p2/07 D7's wording; p8/01's table (the table's name, and `public` on the
shared database); p2/24's review item 2 (closed for user collections); README design call 6, which
says "a query over a collection" where a source is now an API read. Slice 34 reads Design → Activity
sources. Staging needs no new check.

Build order: 30 after 21 and 24, which C8's tests and A1 need. A field delete's version `UPDATE` runs
under the tenant transaction's 30 s `statement_timeout`, holding the table lock, so on a very large
collection it fails closed; retention (Phase 3) bounds that. Follow-ups for other specs: 27's three `ROLLUP_SUMMARY*` catalog entries set `platformDerived`
true (§ 7); 21 C7's
list of where old plaintext stays gains that history is cleared by the field delete; 24 owns the
live `GET` ETag, base64 of `updatedAt` (`records.rs:923`), which shows that value when `updatedAt` is
hidden. Snapshots have no growth bound until Phase 3's retention; at production's 1.5 KB average that
is accepted.

C1 and the store change these, in the build PR:

- p1/03 `:184`, `:588`, `:736`, `:1147` (a test that would skip forever) and `:1442` (system collection
  row 85): each names `/api/record-versions` or the reference mapping.
- `inventory/features.yaml` `core.audit.record-versions`: `owns` keeps `table:record_version` for
  metadata only; `route:gateway:record-versions` and `system-collection:record-versions` move to the
  `_history` routes; `why` stops saying "ported as is". `core.audit.field-history`'s note stands.

## 9. Independent review

An independent reviewer, who had not seen the extractor's reasoning, read this spec against the kn-*
code, the reference, p2/14, p2/24, p8/01 and the draft tests. First verdict: not ready, with 2 blockers
and 9 majors, plus minors. Every finding is closed in this text.

| Severity | Finding | Closed by |
|---|---|---|
| Blocker | Companions have no field row, so id-keyed snapshots lost them | C3 key `<parent id>#<suffix>`; Read step 4; test |
| Blocker | A replica on the old registry could write plaintext after the scrub passed | Superseded in round 2: no scrub, 21 fixes protection at creation |
| Major | One projection could not both drop a value and show an encrypted field as changed | Read step 4 has two outputs |
| Major | UUIDv7 row ids leaked the time C10 hides | C10: random v4 |
| Major | C1's evidence missed the published `recordId`-only docs, and deleted records became unfindable | C1 corrected; C15; Q2 |
| Major | §8 missed p1/03's locations and the inventory row's `owns` and `why` | §8 |
| Major | No conversion rule from name-keyed reference versions | Phase 7 conversion |
| Major | The store assumed `kn_data` on the shared database, a foreign key and `TenantTx` only, and that tenant delete cleaned up | Store: `public`, no foreign key, any `Tx` with a tenant, explicit removal |
| Major | The UI read `trackHistory` from a document without it, and the blocks context cannot read query parameters; no "layout" exists | Activity sources → The shell; R16, R19 |
| Major | Zero versions answered `404` for a live readable row | Read step 3, R11, R17; test |
| Major | Three disclosures were decided silently | Q3 |
| Minor | Missing tests for C6, C12, R14, the time half of C10, reassignment, an empty row, A2 | § 6 |
| Minor | `changeSource` mapping, `changedBy` required in the schema, timeline ordering, `activity-sources` validation and home, age sweep versus anonymization, `fields.trackHistory`, order of `is_all()` | C6; C10 and § 7; The shell; Activity sources; Personal data; § 1; Read step 2 |

Attacks that failed: recreating a record with a deleted id, writes that bypass the pipeline, races on
version numbers, naming a version through `toVersion`, and reading `activity-sources` for access.

**Round 2.** A second reviewer, fresh, tried to break the closures. Verdict: 1 blocker, 6 majors, 10
minors, all closed here.

| Severity | Finding | Closed by |
|---|---|---|
| Blocker | The scrub transition needed durable state and a resumable task nothing provides | Removed: 21 R9 and C7 fix protection at creation, so nothing needs scrubbing (A5) |
| Major | The stale-replica text contradicted `check_definition` | Write |
| Major | `changed_fields` on encrypted fields needed a decrypt 21 R7 forbids | Write: listed when supplied; A8 |
| Major | Protected user fields do not exist yet, so C8's cases could not run | Build order in § 8; the server-only acceptance case became an integration test |
| Major | Version 1 leaked `createdBy` and `createdAt` | C10; test |
| Major | Phase 7 mapped old names through current fields | Phase 7 conversion; test |
| Major | Security rules without a test | § 6 |
| Minor | Companions of protected fields; `_revert` oracle; C15 order and ties; `_diff` keys and audit values; timeline with tracking off; companion grant; `trackHistory` not served; Q wording; cross-spec notes (scrub cursor superseded) | Write, Read, § 4, C15, Store, Seams, The shell, § 5, § 8 |

Attacks that failed in round 2: a cross-collection id, tenant isolation of the new table, stale child
definitions in a cascade, bypassing the pipeline, a version race, `_diff` naming hidden fields, an
equality oracle by writing a guess, `/api/record-versions`, `activity-sources` injection, mail reach.

**Round 3.** A third reviewer, fresh, tried to break round 2. Verdict: **no blockers**; no caller reads a
forbidden value through the API. 4 majors and 9 minors, all closed here.

| Severity | Finding | Closed by |
|---|---|---|
| Major | 21's copy-and-delete left plaintext in versions | Protected fields: the field delete removes its keys; A5 |
| Major | The table failed `check_catalog` | Store: tenant foreign key, `UNIQUE (tenant_id, id)` |
| Major | The Phase 7 name rule had a hole, and "no trace" was false | Phase 7: name intervals from `setup_audit_trail` |
| Major | Rollups are stored, so "computed" did not cover them | Write: `derived` |
| Minor | Secret-only update; dead `PlatformFor` text; test faults on hidden times and revert; test map; v7 ids; timeline mark; absent keys in a snapshot; "one projection"; Phase 7 companions | Write, Store, § 6, tests, C15, The shell, R19, Phase 7 |

One finding was rejected: the `changedBy` cases read `attributes` correctly, because the suite's
`toResource` flattens to-one relationships, so a leak would show there.

The field-delete removal is new since Craig's 2026-11-06 acceptance. Attacks that failed in round 3: the
`check_definition` reasoning, a stale pod writing plaintext, an equality oracle through `changedFields`,
`_diff` through one builder, C10's `CREATED` rule, C15's gate, companions, tenant isolation, and the
narrowed miss.

**Round 4 (confirmation).** A fourth reviewer, fresh, confirmed the round-3 closures on the text and code,
running the SQL on PostgreSQL 15. Verdict: **no blockers**. Its gaps are closed here: the removal runs
after the drop, for the lock; `created_at` keeps `DEFAULT now()` for `check_types`, and the writer uses
`clock_timestamp()`; the `UPDATE` touches only matching rows; Phase 7 drops overlapping names;
`platformDerived` is named and in § 7; the timeline's C7 claim is narrowed.
