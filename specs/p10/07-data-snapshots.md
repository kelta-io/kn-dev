# P10.07 — Data snapshots: pin the settings, configuration and records a run, flow or document used

> **To be removed** (Craig, 2027-01-01): [p8/46](../p8/46-remove-calculation-runs-and-snapshots.md) says how. Build nothing more from this file.
> **Status:** 🟡 Built in part (2026-12-16; security slice, waits for Craig's review). Built in
> kn-dev branch `feature/p10-all`: the contracts, `snapshot-specs` and `data-snapshots`, capture,
> reads, `_verify`, `_diff`, retention with the lookup hold, the audit events, the settings, and the
> flow tools `snapshot.capture` and `snapshot.read` (R1–R30), the documents `snapshot` relationship and `snapshotDigest` (R25, p6/12) and the
> kn-sdk-web `readSnapshot` helper. The kn-shell Setup list and editor are available. **Not built:**
> the record-page block. The API acceptance file and the Setup browser workflow passed against a
> live stack. The automation cases still need a live run. See "Implementation outcomes" at the end. A snapshot is a **persistent
> copy** of values read through field security, kept after the policy that allowed the read may
> have changed, and it adds a permission, a read rule and an audit event.
> **Repos:** kn-protocol, kn-core (`core-metadata`, `core-api`, `core-flows`, `core-documents`,
> `core-settings`, `core-authz`), kn-sdk-web (a read helper), kn-shell (setup page and a record-page
> block), kn-dev (acceptance, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta pins only a flow's version on a run (spec p3/03
> C3) and an approval's process on a request (p3/11 C4); a document keeps the ids of the records it
> used, never their values (p6/12 C24). This spec reads Kelta Next at `origin/main` `2112f4cbd`:
> `kn-core/crates/core-approvals/src/pinned.rs` (the pin pattern), `core-metadata/src/history/data.rs`
> (record versions and which fields they hold), the document snapshot read
> (`core-api/src/records.rs` `documents_read`) and its read rule (spec p6/12 C24), the settings
> resolver and its read routes (spec p1/04), and the retention catalog (spec p3/04).

"Spec pN/NN" names another slice and its terms are used as defined there: p1/03 (config history),
p1/04 (settings), p2/16 (formulas), p2/24 (field security), p2/30 (record history), p2/48 (range
keys, a selector may use them), p3/03 (flow runs), p3/04 (retention), p3/06 (record tools), p6/12
(documents), p9/08 (node settings). Slice 06 (calculation runs) is spec p10/06, which pins its inputs
with this slice; slice 08 (erasure and retention) is spec p10/08; slice 19 (audit store) is spec
p10/19. None is redefined here.

## 1. Scope

Inventory rows: new `core.metadata.snapshot-specs`, `core.api.data-snapshots`,
`core.flows.snapshot-capture`.

**The jobs.** A calculation or a generated document is only explainable later if its inputs are
still known: the rate table in force, the setting that chose a rounding rule, the price list rows
that matched, the policy a decision followed. Settings and records change; configuration history is
trimmed by retention (spec p3/04 C11). A run that stored only "which flow version" can no longer say
what values it read, and a client who disputes a figure months later cannot be shown the inputs. Two
runs cannot be compared for "same inputs?" without comparing every record by hand. Today the answer
is to copy the values into the run's own record, once per feature, in each tenant's own shape.

**What this slice makes work.** Four parts.

1. **`snapshot-specs`**, a config type that declares **what a snapshot pins**: setting keys, config
   items and record selectors, with named parameters. What is pinned is data (rule 1): two tenants
   pin different things, and an operator changes it without a deploy.
2. **`data-snapshots`**, a system data collection of **immutable** snapshots: each holds its items
   (the resolved values, with their versions) and a **digest** of its content. Capture is
   `POST /api/data-snapshots` and the flow tool `snapshot.capture`.
3. **Read, verify and compare.** A snapshot is re-read later by anyone who may see everything in it,
   its digest is recomputed on demand, and two snapshots, or one and the live data, are compared
   item by item.
4. **Consumers.** A flow run keeps the snapshot id in its state; a record can look it up; a
   generated document names the snapshot it was made from.

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/data-snapshots.spec.ts` and
`acceptance/automation/tests/snapshot-capture.spec.ts`, every case `forSlice('p10/07')`.

## 2. Behavior

There is nothing to keep from the reference. The rules are new.

### The spec: what is pinned

| # | Rule |
|---|---|
| R1 | `snapshot-specs` is a config type with natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`), `moduleWrite: user`, writable with `CUSTOMIZE_APPLICATION`. Attributes: `name`, `displayName`, `description`, `active` (default `true`), `params` (named inputs), `settings`, `config`, `records`, `permission` (optional: a `permissions` catalog name the capturer must hold, `x-kn-ref`), `retainDays` (0–`snapshots.max-retain-days`; 0 or absent means the setting `snapshots.default-retain-days`, seeded `0`, which keeps forever). A spec names at most `snapshots.max-selectors` selectors in all (seeded 50). |
| R2 | `params` is a list of `{name, type, required, default}` with `type` one of `string`, `integer`, `boolean`, `date`, `uuid`. A parameter is used in a selector as the marker `{"param": "<name>"}` where a value stands (a record id, a filter operand, a limit). A marker naming no parameter, or of a type the position does not take, is `400 snapshotSpec` at its pointer on save. Parameters are never code or formulas: this slice adds no expression language. |
| R3 | `settings` is a list of `{key}` or `{prefix}` selectors (a setting key, spec p1/04's grammar). The captured value of each key is its **effective value** for the capture's context (R9): the resolver's answer and its `source` (scope and scope id, or `default`), in the item. A key that is not a setting is `400 reference` on save; a prefix that matches nothing at capture captures nothing (not an error: `meta.empty` lists it). Credentials and secrets are not settings (CLAUDE.md rule 5) and never appear. |
| R4 | `config` is a list of `{type, name}` selectors naming a config item of a type with a natural key (`approval-processes`, `lifecycles`, `validation-rules`, `flows`, `formulas`, …). The captured value is the item's served attributes (as a `GET` of the item serves them to the capturer) and its **version number** in config history (spec p1/03). The `type` is `x-kn-ref` to the config-type catalog; an unknown one is `400 reference` on save. |
| R5 | `records` is a list of selectors `{collection, id}` or `{collection, filter, sort, limit, fields}`. `collection` is `x-kn-ref` to `collections` by name (`onDelete: restrict`, so a collection a spec pins cannot be deleted: `409 IN_USE`). `filter` and `sort` use the API's grammar (spec p2/03) with markers (R2); `limit` is required with `filter`, at most `snapshots.max-records-per-selector` (seeded 200); `fields` is an optional sparse field list (default: every field the capturer may read). Filters and sorts are checked against the collection's fields on save (`400 reference`, `400 unknownAttribute` at their pointers). A selector may use effective-date filters as any query does (spec p2/48), so "the rows in force on this date" is a filter, with the date as a parameter. |
| R6 | **Saving is checked as one document**, as a flow is (spec p3/02 C3): a bad selector fails the save with the pointer of its member. A field a selector names cannot be deleted (`409 IN_USE`, `x-kn-ref` `onDelete: restrict`). Changing a spec never rewrites a stored snapshot. |
| R7 | **Writing, relaxing or deleting a spec is a security-grade config change.** A spec decides which data is copied beyond a record's own place; it needs `CUSTOMIZE_APPLICATION`, is classed as an access attribute for config plans (spec p2/31 R21, R49; the implementer confirms the class), and emits the audit event `snapshot-spec.changed` (category `config`). |

### Capture

| # | Rule |
|---|---|
| R8 | **`POST /{slug}/api/data-snapshots`** (`application/vnd.api+json`) captures a snapshot. Body: `attributes` `spec` (required, a spec name), `params` (an object), `label` (≤ 200), `retainDays` (only a value **at least** the spec's: a snapshot may be kept longer, never shorter); `relationships.subject` (optional, polymorphic `{"type": "<collection>", "id": "<id>"}`: the record, run or document the snapshot is for). It answers `201` with the snapshot (R15's resource without `items`, `meta.digest`). The route is one explicit route of kn-core's router with an `x-kn-tree` tag of the record writes (rules 7). `Idempotency-Key` is not taken: a capture repeated is a second snapshot, and two with the same content share a digest (R13). |
| R9 | **Checks, in order**; the first failure answers and nothing is written. (1) The body (`400` at its pointer; an unknown or inactive spec `400 reference` at `/data/attributes/spec`; a missing required parameter or a value of the wrong type `400` at `/data/attributes/params/<name>`). (2) The caller holds the spec's `permission` (`403 FORBIDDEN`) and `API_ACCESS`. (3) `subject`, if given, is readable by the caller (`404`). (4) The **context**: the setting scopes are the caller's own profile and user and the node of the caller's binding (spec p9/08 R5), or the subject's org node when it has one (a snapshot of a subject at a node pins that node's values); `meta.context` echoes the node. (5) **The read** (R10). (6) The size limits (R11). (7) The write: the snapshot row and its item rows, and the audit event (R24), in one transaction. |
| R10 | **One consistent read, as the caller.** Every selector is read in one read-only transaction at snapshot isolation (`REPEATABLE READ`; to confirm `TenantTx` can request it, else the implementer adds it in `kn-db` and the spec's R10 holds), so a setting, a config item and a record are from one point and `capturedAt` is that transaction's instant. Each item is read through the single read's own steps (`documents_read`'s family: the gate, owner scope, tree scope and placement, row predicates, field visibility), **never** a platform read. A record read that is `404` for the caller is not an item and not an error for a **filter** selector (the caller sees what the caller sees); for an **id** selector it fails the capture `422 SNAPSHOT_ITEM_HIDDEN` with `meta.item` (never the cause beyond "not readable"), because a snapshot silently missing the record it names would pin the wrong inputs. A field the caller may not read is left out of the item, and the item's `fieldsOmitted` lists names (never values). A setting the caller may not read (exposure and permission, spec p1/04) fails the capture `422 SNAPSHOT_ITEM_HIDDEN`. |
| R11 | **Limits are settings and enforced** (rule 8): `snapshots.max-items` (seeded 500 items in all), `snapshots.max-bytes` (seeded 1 048 576 bytes of item content), `snapshots.max-records-per-selector` (R5), `snapshots.capture-deadline-ms` (seeded 10 000, never above `service.shutdown.deadline-ms` less 2000; `504 REQUEST_TIMEOUT`, nothing written). Past a size limit the capture is `422 SNAPSHOT_TOO_LARGE` with `meta.limit`; nothing is truncated, because a partial pin is a false pin. |
| R12 | **What an item holds.** Every item has `kind` (`setting`, `config` or `record`), its key (`key`; `type` and `name`; `collection` and `id`), `version` (the config history number; the data version number for a record of a collection with history on (spec p2/30), else `null`), `value` (the resolved value; the attributes as served, with references as ids), `fieldsOmitted`, and `digest` (R13). A **protected** field (encrypted or server-only, spec p2/21) has **no value** in an item, as it has none in a record version (spec p2/30 C8); a record whose captured fields are all omitted still appears with its key and version. Companion fields follow their parent's visibility (spec p2/30 C3). A rich-text, file or binary field holds its value as the API serves it (a file reference, not file bytes). |
| R13 | **The digest.** An item's digest is the SHA-256 (lowercase hex, prefix `sha256:`) of the RFC 8785 (JCS) canonical JSON of `{kind, key…, version, value}`. The snapshot's digest is the SHA-256 of the JCS of the sorted list of `{kind, key…, digest}` (sorted by kind, then by the item's key as a string) preceded by the member `algorithm` `"sha256-jcs-v1"` and the **spec's `name`**. It excludes `capturedAt`, the capturer, the label, the subject and the retention, so two captures of identical inputs by different people at different times have the same digest: the digest answers "same inputs?". A digest algorithm change is a new `algorithm` value; old snapshots keep verifying under theirs. |
| R14 | **Immutable once written.** A snapshot and its items are never updated. `PATCH` is `403 FORBIDDEN` (`immutable`); `DELETE` is allowed only to the retention job (R20) and to a caller holding `MANAGE_SNAPSHOTS` for a snapshot older than `snapshots.min-age-before-delete-days` (seeded 1) and not held (R21). The row has no `updatedAt` that changes after create. |

### Read, verify, compare

| # | Rule |
|---|---|
| R15 | **The resource `data-snapshots`** (`GET /api/data-snapshots`, `/{id}`): `spec`, `specVersion` (the spec's own config version at capture, spec p1/03), `label`, `digest`, `algorithm`, `capturedAt`, `retainUntil` (or null), `itemCount`, `bytes`, `context` (node, profile id at capture), relationships `capturedBy` (a user) and `subject`; and `items` (R17) only on `GET /{id}`. `GET /api/data-snapshots/{id}/items` pages the items (JSON:API paging, `filter[kind]`, `filter[collection]`) so a large snapshot is read in parts. A list takes `filter[spec]`, `filter[subject]` (both parts of the polymorphic id), `filter[digest]`, `filter[capturedAt]`; newest first. |
| R16 | **Who may see the row.** The capturer; a reader of the **subject** record (as a transition record follows its record, spec p10/01 R28); and a holder of `MANAGE_SNAPSHOTS`. Another caller gets `404`. A list returns only rows the caller may see; `filter[subject]` for a subject the caller cannot read is an empty list. |
| R17 | **Who may see the content.** The row's metadata and digest are served to every viewer of R16. `items` are served only when the viewer can read **everything the snapshot holds, now**, as a document's reader must (spec p6/12 C24): the record's read decision for each record item, the viewer's current field visibility for every field with a value, read access to each captured config item and each setting's exposure. Otherwise the row is served **without** `items` and with `meta.contentWithheld: true`; `GET …/items` is `403 SNAPSHOT_CONTENT_WITHHELD` (no item, no count beyond `itemCount`). The test is current policy, never policy at capture: removing a profile's access to a field withdraws the content from it too. A capturer is not special after capture. |
| R18 | **Verify.** `GET /api/data-snapshots/{id}/_verify` recomputes every item digest and the snapshot digest from the **stored** content (R13) and answers `{matches: true|false, algorithm, items: [{kind, key, ok}]}` listing only the failing items when `matches` is false. It needs the content right of R17 and no other permission. A mismatch writes the audit event `data-snapshot.verify-failed` (category `data`, severity `warning`) and the metric `kn_data_snapshot_verify_failed_total`. It cannot say who changed the content (the digest is also in the audit log, R24, which is the independent anchor). |
| R19 | **Compare.** `GET /api/data-snapshots/{id}/_diff?withSnapshot=<other id>` answers the items **added**, **removed** and **changed** between the two (matched by kind and key), with field-level changes for a changed record or config item, `{field, from, to}`, and `meta.identical` true when the two digests are equal. Without `withSnapshot` it compares to **live**: the same selectors' current values as the caller reads them now (`meta.against: "live"`), which answers "has anything drifted since this run". Both need the content right of R17 for **both** sides (live: the caller's current reads). The route pages (`page[…]`) and a diff over `snapshots.max-items` items per page is refused. A field the viewer may not read is absent from both sides. A snapshot of another spec is comparable (it is just two item lists). |
| R20 | **Retention.** `retainUntil` is `capturedAt + retainDays` (the spec's, or a larger capture value), null when kept forever. The retention job type `core.snapshots.retention` (spec p3/04's catalog: bounded batches, uncounted, no event, a run's output shape `retention-output.v1`) deletes a snapshot and its items when `retainUntil` is past **and** the snapshot is not held (R21). Deleting writes the audit event `data-snapshot.deleted` (category `data`, with the digest, never content). |
| R21 | **A reference holds a snapshot.** A snapshot referenced by a `LOOKUP` field of any record cannot be deleted by retention or by hand (`409 IN_USE`, spec p2/08 G2; the implementer confirms the guard covers a system collection as a target, else the holder is a row in a `snapshot_hold` table the lookup's hook maintains). A **flow run** that captured one keeps its id in its state and output, and a run's retention (spec p3/04 C9) does not hold a snapshot: the spec's `retainDays` must be at least the retention of the artefacts that cite it, which is the tenant's setting (a note in the docs, not a check). Legal hold (spec p10/08) holds a snapshot as it holds a record. |

### Consumers

| # | Rule |
|---|---|
| R22 | **`snapshot.capture` is a core flow tool** (`kind: core`, `category: snapshots`, usable from every trigger type): input `{spec, params?, label?, subject?: {collection, id}}`, output `{id, digest, itemCount, capturedAt}`. It runs R9–R13 as the run's actor through the record entry (spec p3/06 C3) in the step's transaction and the step's read isolation (the capture's snapshot isolation applies to the tool's own reads: it opens a read in the step's `TenantTx` at that level, to confirm). A literal `spec` is checked on save (`400 reference` at its pointer); `params` against the spec's `params` (checked on save when literal). `snapshot.capture` as the **first** step of a flow pins the run's inputs: the tenant's flow stores `{{ $.snapshot.id }}` and later steps read through `snapshot.read` (below) or through the live tools. Its errors: `Snapshot.Hidden` (`SNAPSHOT_ITEM_HIDDEN`), `Snapshot.TooLarge`, `Snapshot.Invalid`, `Record.Forbidden`. A step retried after a crash writes the snapshot once (the step's transaction rolled back, spec p3/03 C4). |
| R23 | **`snapshot.read`** (a second core flow tool): input `{id, kind?, collection?, key?}`, output the items (at most `snapshots.max-items`) as the run's actor, under R17. It is how a later step, or a **replay** (spec p10/06), reads the pinned values instead of the live ones. A snapshot the actor may not read content of is `Snapshot.Hidden`. |
| R24 | **Audit.** Capture writes the audit event `data-snapshot.captured` (category `data`, severity `info`, `audit: true`, written in the capture's transaction) with the spec, the digest, the item counts by kind, the capturer and the subject, and **no values**. Because the audit log is append-only and kept apart from the snapshot's store, the digest in it is the independent anchor of R18. A read of the content is not audited (reads of records are not), except a failed `_verify` (R18). |
| R25 | **A document names its snapshot.** A document generation (`POST /api/documents`, spec p6/12 C1) takes an optional relationship `snapshot` (a snapshot the generator may read the content of, R17: `404` or `403 SNAPSHOT_CONTENT_WITHHELD` otherwise). The document stores it as the relationship `snapshot` and its digest as `snapshotDigest`, served with the document's metadata. The render itself is unchanged: it reads the record as p6/12 C13 describes. Whoever needs the render to use the pinned values reads them with `snapshot.read` and passes them as the template's inputs (a template feature this slice does not add). |
| R26 | **A record can look the snapshot up.** `data-snapshots` is a valid `LOOKUP` target for a user collection's field (spec p2/05), so a tenant puts "inputs snapshot" on a run record, an invoice or a result. Deleting a snapshot that a record references is R21's `409 IN_USE`. |
| R27 | **Erasure and personal data.** Items carry `(collection, recordId)` as indexed columns (a `data_snapshot_item` table indexed by tenant, collection and record), so erasure (spec p10/08) finds every snapshot that holds a record and either redacts its values (a redacted item keeps its key and digest, `redacted: true`, and `_verify` reports it `ok` with `redacted`) or deletes the snapshot where the policy says. This slice builds the index and the `redact(collection, recordId)` function; the policy that calls it is slice 08's. |

### Events, settings and quota

| # | Rule |
|---|---|
| R28 | **Events.** `data-snapshots` is a system data collection of kind `data`: a capture emits the ordinary `record.created` for it through the outbox, so a flow may trigger on it (spec p3/07). `snapshots` writes no `ConfigChanged` (it is data, not config). The items are not records and emit nothing. |
| R29 | **Quota.** A count quota on `data-snapshots` applies as on any collection (spec p2/06; quota stage 8b), and the settings `snapshots.max-bytes-per-tenant` (seeded 1 GiB of item bytes, `422 SNAPSHOT_STORAGE_FULL` past it, checked under the tenant's snapshot lock as documents' byte budget is, spec p6/12 C23) bound storage. Both are tenant and tier settings with the `at-most-inherited` check. |
| R30 | **Every config change broadcasts** (rule 3): the spec registry changes only in a `ConfigChanged` handler. A capture reads its spec from the pipeline's definition snapshot and records `specVersion`, so a snapshot names the exact spec revision that built it, even after the spec changes. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | What is pinned is **config** (`snapshot-specs`), not code and not a per-feature copy: settings, config items and record selectors with parameters. | Yes | Rule 1: two tenants pin different things. |
| C2 | A snapshot holds **values**, not only references to versions (R12). | Yes | History is trimmed by retention, a collection may have history off, and a settings change has no data version at all; a pin that cannot be read back is not a pin. Each record item also names its data version where one exists. |
| C3 | **Content is read under current policy**, withheld wholesale when any part is hidden (R17). | Yes | A persistent copy must not become a way around a later field-security change; the all-or-nothing rule is the document reader's (spec p6/12 C24) and keeps the digest verifiable. |
| C4 | The digest excludes who and when (R13). | Yes | "Same inputs" is a comparison across captures; including the capturer would make it useless. |
| C5 | A capture is **never** a platform read: an unreadable named record fails the capture (R10). | Yes | A silent gap would pin false inputs. |
| C6 | New codes: `SNAPSHOT_ITEM_HIDDEN` (422), `SNAPSHOT_TOO_LARGE` (422), `SNAPSHOT_STORAGE_FULL` (422), `SNAPSHOT_CONTENT_WITHHELD` (403) and field code `snapshotSpec`. | Yes | One code per refusal a client can act on. |
| C7 | New permission `MANAGE_SNAPSHOTS` (catalog, `setupGrade: true`, held by no ordinary profile): reads every snapshot's row and deletes after the minimum age. | Yes | A grant that sees content still needs R17; this permission does not widen it. |
| C8 | New settings: `snapshots.max-items`, `snapshots.max-bytes`, `snapshots.max-records-per-selector`, `snapshots.max-selectors`, `snapshots.capture-deadline-ms`, `snapshots.max-retain-days`, `snapshots.default-retain-days`, `snapshots.min-age-before-delete-days`, `snapshots.max-bytes-per-tenant`; namespace `snapshots` added to core's `settingNamespaces`. | no | Rule 1. |
| C9 | New catalog rows: flow tools `snapshot.capture`, `snapshot.read`; retention job type `core.snapshots.retention`; audit events `data-snapshot.captured`, `data-snapshot.deleted`, `data-snapshot.verify-failed`, `snapshot-spec.changed`. | Yes | Core's package; no per-tenant code. |
| C10 | Documents gain the `snapshot` relationship and `snapshotDigest` (R25). | Yes | A document names its inputs without changing the render. |

## 4. Not ported

Nothing. Not in this slice, each with a route:

- **A signature on a snapshot.** The digest detects change; it does not prove who made the
  snapshot. The audit log's copy of the digest (R24) is the anchor. A signed or externally notarised
  digest is a later slice with the KMS (spec p10/18).
- **Content-addressed storage across snapshots.** Two snapshots of mostly unchanged data store the
  same bytes twice. Capture is bounded (R11) and a retention window applies; dedupe waits for a
  measured need.
- **Pinning code.** A calculation module's own version is pinned by the install digest (spec p4) and
  the run record (spec p10/06 names it). This slice pins data.
- **Cross-record follows** (a snapshot that pulls "the rows these rows refer to"). A selector names
  its collection; a spec lists each. A relationship-path selector may follow.
- **A template reading pinned values.** R25 names the snapshot on a document; rendering from it is
  a documents feature (spec p6/12 follow-up).
- **A restore.** A snapshot is evidence, never a source to write back from.

## 5. Open questions

For Craig. Each has my recommendation.

1. **Copy the values or reference versions only?** R12 copies values and records the data version.
   Reference-only is cheaper but breaks when history is off or trimmed and cannot hold a setting's
   value. *Recommend copy*: the size limits (R11) bound the cost, and a pin is only worth having if
   it reads back.
2. **Content visibility: all-or-nothing, or filtered?** R17 withholds the whole content when any
   part is hidden. A per-item filter would serve what the viewer may see, but then the viewer cannot
   verify the digest and a reviewer sees a different set from the author. *Recommend all-or-nothing*
   (the documents rule), with the row's metadata and digest always served to viewers of the row.
3. **Retention default.** R1 seeds `snapshots.default-retain-days` at 0 (keep forever), so a closed
   run's pin is never silently lost, bounded by the byte quota (R29). A tenant that wants a window
   sets one per spec. *Recommend keep*; a deleted pin makes a past figure unexplainable.
4. **Who may capture a snapshot of data they can read?** Any caller with `API_ACCESS` and the
   spec's `permission` (R9). A copy of readable data is not a new read, but it outlives the
   caller's access. *Recommend allowing it* with R17's current-policy read and the audit event, and a
   per-spec `permission` for sensitive pins.
5. **Isolation.** R10 asks for `REPEATABLE READ`. If `TenantTx` cannot request it cheaply, the fallback
   is per-item `capturedAt` and no cross-item guarantee. *Recommend building the isolation*: a pin
   whose items are from different instants is not a pin.
6. **Referencing runs hold snapshots?** R21 holds a snapshot by a `LOOKUP` reference only; a flow
   run's id in its state does not hold. Holding by run would couple retention of two stores.
   *Recommend the documented `retainDays` rule*, and revisit if a tenant loses a pin.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R6 | `data-snapshots.spec.ts › the spec type, its parameters and its limits` | `acceptance/api` (black-box) |
| R3, R4, R5 | `data-snapshots.spec.ts › setting, config and record selectors are checked on save`; `core_metadata::snapshot_specs::tests::marker_types` | black-box; kn-core unit |
| R7 | `data-snapshots.spec.ts › changing a spec is a destructive plan step` | black-box |
| R8, R9 | `data-snapshots.spec.ts › capture answers the check order and the first failure writes nothing` | black-box |
| R9 (context) | `data-snapshots.spec.ts › a node setting is pinned at the subject's node` | black-box |
| R10 | `data-snapshots.spec.ts › the capture reads as the caller: a hidden id selector fails, a filter selector skips`; `core_api::snapshots::tests::one_transaction_at_snapshot_isolation` | black-box; kn-core integration |
| R11 | `data-snapshots.spec.ts › the item, byte and deadline limits refuse and write nothing` | black-box |
| R12 | `data-snapshots.spec.ts › protected fields hold no value; a record names its data version`; `core_metadata::snapshots::tests::companion_follows_parent` | black-box; kn-core unit |
| R13 | `core_metadata::snapshots::digest::tests::same_inputs_same_digest`, `…::who_and_when_are_excluded`, `…::key_order_is_canonical`, `…::vectors` (shared JCS vectors) | kn-core unit |
| R14 | `data-snapshots.spec.ts › a snapshot cannot be changed; deletion needs the permission and the minimum age` | black-box |
| R15, R16 | `data-snapshots.spec.ts › the row is visible to its capturer, its subject's readers and the manager; the items page` | black-box |
| R17 | `data-snapshots.spec.ts › content is withheld when any part is hidden now; a field-security change withdraws it` | black-box |
| R18 | `data-snapshots.spec.ts › verify matches, and a tampered item is reported and audited`; `core_metadata::snapshots::tests::verify_recomputes_from_stored_content` | black-box; kn-core integration |
| R19 | `data-snapshots.spec.ts › diff of two snapshots and against live`; `…::added_removed_changed_by_key` | black-box; kn-core unit |
| R20 | `core_metadata::snapshots::retention::tests::bounded_uncounted_and_held` | kn-core integration |
| R21, R26 | `data-snapshots.spec.ts › a referenced snapshot is not deleted; a lookup field targets snapshots` | black-box |
| R22, R23 | `snapshot-capture.spec.ts › a flow pins its inputs as its actor, a retried step pins once, snapshot.read serves the pinned values` | `acceptance/automation` |
| R24 | `data-snapshots.spec.ts › the audit event names the digest and no values` | black-box |
| R25 | `documents.spec.ts › a document names the snapshot it was made from` | black-box |
| R27 | `core_metadata::snapshots::tests::redact_keeps_key_and_digest`, `…::item_index_finds_a_record` | kn-core unit |
| R28 | `data-snapshots.spec.ts › a capture emits record.created and no config change` | black-box |
| R29 | `data-snapshots.spec.ts › the byte budget and the count quota refuse` | black-box |
| R30 | `kn_core::wiring::tests::snapshot_spec_registry_mutates_only_in_config_changed`; `data-snapshots.spec.ts › a capture pins the config version used even after the spec changes` | kn-core; black-box |
| C6, C7 | `errors.yaml` check; `core_authz::compiler::tests::bundle_is_unchanged` (snapshot) | kn-protocol, kn-core |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/snapshot-specs.v1.schema.json` (new),
`metadata/system/collections/data-snapshots.json` and its OpenAPI
(`openapi/core/data-snapshots.yaml`: the routes, `_verify`, `_diff` with `withSnapshot`, `items`,
`x-kn-tree`), `errors.yaml` (the codes of C6, field code `snapshotSpec`),
`schemas/events/event-types.v1.yaml` (`data-snapshot.captured`, `data-snapshot.deleted`,
`data-snapshot.verify-failed`, `snapshot-spec.changed`, with `examples/audit.*.json`),
`metadata/system/records/permissions.json` (`MANAGE_SNAPSHOTS`), `metadata/system/records/flow-tools.json`
(`snapshot.capture`, `snapshot.read`), the `documents` OpenAPI (R25), the retention job type, the
`snapshots` setting definitions, and the generated types (`pnpm generate`). kn-core: migrations
for `data_snapshot` and `data_snapshot_item` (tenant-scoped; the item table indexed by tenant,
collection and record id); `core-formula`'s shared vectors are not touched. kn-sdk-web: a
`readSnapshot` helper.

## 8. Docs to update

`kn-core/CLAUDE.md` package map and test list, `kn-core/docs/config-types.md`, `errors.md`,
`system-collections.md`, `specs/p6/12-documents.md` (the `snapshot` relationship), spec
`p3/04-retention.md`'s job catalog row, `inventory/features.yaml` (three rows), `specs/p10/README.md`
and this status line. A **security PR**: it adds a permission to `core-authz` (listed in
`.github/security-paths.yaml`), stores copies of field-secured data, and reads under current
policy, so it waits for Craig's review.

## 9. Implementation outcomes (2026-12-16)

The two items the spec left "to confirm", and what the build did differently from the text above.

- **R10, isolation (confirmed).** A `TenantTx` cannot raise its isolation level after its first
  statement, so a capture reads in one `Db::begin_tenant_read` transaction (`REPEATABLE READ READ
  ONLY`, spec p1/08 C30), computes the digest from that data, then writes in a separate
  `begin_tenant` transaction. `capturedAt` is the read transaction's instant. The flow tool does the
  same: `prepare` reads in its own read transaction, `call` writes in the step's savepoint; the
  step's own `READ COMMITTED` transaction is not used for the reads. `snapshot.read` reads in its
  own read transaction too.
- **R21, the lookup hold (decided).** The generic `LOOKUP` delete guard does **not** cover a system
  collection as a target: a user collection's `LOOKUP` foreign key to `data_snapshot` is `ON DELETE
  SET NULL` (core-storage `plan::on_delete`), and the snapshot delete bypasses the record engine.
  The hold is explicit instead: `store::held` lists the foreign keys that reference `data_snapshot`
  (from `pg_constraint`, excluding `data_snapshot_item`) and checks each referencing column. A hand
  delete of a held snapshot is `409 IN_USE`; retention skips it. The check sees only rows within the
  transaction's reach; retention runs bound to the root, so it sees all.
- **Event category.** The three `data-snapshot.*` events are in category `record`, not `data`, which
  the audit catalog does not have; `snapshot-spec.changed` is `config` as written.
- **`specVersion`** pins the latest config-history version visible to the capture's read transaction (R30). Snapshots captured before this change keep their stored NULL.
- **`fieldsOmitted`** lists only the sparse fields a selector named and the caller could not read; a
  field outside a selector's own `fields` is not listed as omitted.
- **Setting context.** Settings resolve against the tenant view (no caller profile, user or
  node-scope context). Exposure: a `client` setting is readable, an `admin` one needs `VIEW_SETUP`,
  a `platform` one is hidden (`SNAPSHOT_ITEM_HIDDEN`).
- **List filter.** The list filters by `filter[spec]`, `filter[digest]` and the pair
  `filter[subjectType]` and `filter[subject]`. It checks the wire ID's prefix against the subject
  collection and carries filters forward in page links. A live diff re-runs the spec with the stored
  parameters as the caller. Pagination for `_diff` is still pending.
- **`snapshots.max-retain-days`** is 0 (no cap) by default; a positive value caps a capture's
  `retainDays`.
- **Registry.** A `data-snapshots` collection name is exempt from the core-route-segment check in
  `wiring.rs`, as `record-transitions` is.
- **R25, documents (built).** `document` gains `snapshot_id` and `snapshot_digest` (migration
  `0291`, a composite foreign key that restricts the snapshot's delete, which `kn_data_snapshot_held`
  sees). A generation takes `data.relationships.snapshot` and checks it with `read::pin` after the
  record and field checks (R16 row visibility, R17 content, `404` or `403 SNAPSHOT_CONTENT_WITHHELD`),
  before any render. A repeated idempotency key naming another snapshot is `IDEMPOTENCY_KEY_REUSED`.
  The flow tool `document.generate` takes no snapshot.
- **R30, `specVersion`.** A capture stores the version read alongside its spec. The API acceptance
  case captures before and after an update and checks that the earlier snapshot keeps its version.
