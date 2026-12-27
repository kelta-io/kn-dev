# P8.16 — Reactive record forms (security): derived values and the form's `saved` event

> **Status:** ✅ Built ([kelta-io/kn-dev#981](https://github.com/kelta-io/kn-dev/pull/981), 2026-12-05). §5 taken as recommended when
> implementation started; Craig may overrule in review. This is a **security slice**: the field gate's new
> refusal (R14) is decided in the write pipeline on the caller's read decision, which core-api's
> record entry (a listed security path) supplies, and core-authz's definition view serves the
> reduced `derive`; the implementing PR waits for Craig's review. The reviewer bot reads this spec
> too.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (the `derive` contract, the
> catalog entry of `kn.record-form`, the render model, errors, conformance fixtures), `kn-core/`
> (`core-model`, `core-metadata`, `core-authz`, `core-views`, `kn-core`), `kn-ui-core/` (the record
> form), `kn-sdk-web/` (`@kn/blocks`' catalog and standalone `RecordForm`, the generated editor),
> `acceptance/` · **Extractor session:** the session that adds this file · **Implementer
> session:** a different session.
> **Reference:** none. Today's Kelta has formula fields (computed on read) and flows that set
> fields after a save; a form never fills one field from another. **Source checked:** kn-dev
> `2f9f941c` (p8/13 merged).

## 0. Why

A tenant agent built a quoting app over MCP and reported that forms do not react to input:

- **A form cannot fill a field from another.** `kn.record-form`'s `fieldControls.<field>.value`
  (`kn-sdk-web/packages/blocks/catalog.json`, `kn.record-form` 1.3.0) is a literal starting value
  on a create, in place of the field's `defaultValue` (`record_form::reset_values`). Picking a
  price does not fill the line's list price; changing a discount does not recompute the net
  price; choosing an opportunity does not fill its account.
- **A formula field cannot do it either.** A formula (p2/16) is never stored, reads only its own
  record ("Reference IDs are UUID text, never an implicit related-record fetch"), and cannot be
  filtered, sorted or aggregated. So a rollup cannot sum it: p2/27 requires a rollup's `field`
  to be stored ("A `FORMULA` has no column"). The agent stored `net_total` and filled it with a
  flow after each save, which shows the wrong value until the flow runs and is not enforced on
  other writes.
- **A create form cannot hand back control.** `kn.record-form`'s `events` is empty. After a save
  it navigates to `routes.detail`, or shows a toast without one (`record_form::after_save`). To
  return to the parent record after creating a child, an author wraps the form in `kn.wizard` only
  for its `done` event.
- **A create form cannot be opened for a parent.** `fieldControls.<field>.value` is not
  bindable, so a "New line" button on a quote page cannot preset the line's `quote`.

The building blocks exist. p8/13 R17 evaluates formulas over the live form values in kn-ui-core
(`record_form::not_applying`, `core_formula`) on web, Apple and the MCP view app alike. Stage 6b
module hooks (p4/11) already read other records in the write's transaction as their principal
(`kn-core` `extensions::reads`). `kn.chart`'s `selectState` (p2/43 R20) already turns an event
into a state value that the event's wired actions then read. This slice joins them.

## 1. Scope

Inventory rows: `core.metadata.derived-values` (new, this slice), `core.formula.rollup-summary`
(a note: a rollup sums a derived field), `core.formula.formula-fields` (unchanged; the guide in
§2 says when to use which).

1. **Derived values** (R1–R20). A field of a user collection gains `derive`: a p2/16 formula over
   the same record, with named one-hop **lookups** of a field of the record a reference points
   to. The server stores its value on create and whenever a write supplies one of its sources,
   on every write path. `editable` says whether a caller may override it. The form on every
   renderer shows the value live as sources change.
2. **On-change actions** are not added (§4, Q4): derived values, p8/13's conditions and p2/15's
   dependent picklists cover every case reported, and code run on a keystroke would be a second
   way to set a field that the server does not enforce.
3. **The `saved` event** of `kn.record-form` (R21–R25), with the saved record's id written to a
   `savedState` entry for the event's actions, and `fieldControls.<field>.value` made bindable
   (R26).
4. **Rollups over formula fields** stay refused (§3 C6, Q3). A derived field is stored, so a
   rollup sums it with p2/27 unchanged. The agent's `net_total` becomes a derived field.

The quoting example, as data only:

| Collection | Field | Type | `derive` |
|---|---|---|---|
| `quote-lines` | `quote` | MASTER_DETAIL → `quotes` | — |
| `quote-lines` | `price` | LOOKUP → `prices` | — |
| `quote-lines` | `listPrice` | CURRENCY | `{"expression": "priceList", "lookups": {"priceList": {"reference": "price", "field": "amount"}}, "editable": true}` |
| `quote-lines` | `quantity`, `discount` | DECIMAL, PERCENT | — |
| `quote-lines` | `netTotal` | CURRENCY | `{"expression": "listPrice * quantity * (1 - discount / 100)"}` |
| `quotes` | `opportunity` | LOOKUP → `opportunities` | — |
| `quotes` | `account` | LOOKUP → `accounts` | `{"expression": "oppAccount", "lookups": {"oppAccount": {"reference": "opportunity", "field": "account"}}}` |
| `quotes` | `total` | ROLLUP_SUMMARY `SUM` of `quote-lines.netTotal` | — |

Nothing in it knows about quotes or prices (critical rule 0).

Not here: on-change actions; a form-wide `$form` binding (p2/34 Q2); reference choices filtered
by another field's live value (§4); keeping a derived value in step when the referenced record
changes later (Q1 recommends a snapshot); `derive` on system collections or package fields.

## 2. Behavior

### Which to use (the guide the docs and the field editor give)

| Need | Use | Why |
|---|---|---|
| A value always current from the same record, never queried | FORMULA (p2/16) | No storage, no backfill |
| A value from another record (copy a price, an account) | `derive` with a lookup | A formula reads only its own record |
| A computed value to filter, sort, group or roll up | `derive` | Stored, so every query path and p2/27 treat it as a field |
| A starting value a user may change | `defaultValue`, or `derive` with `editable: true` when it depends on other fields | — |
| A value set by a process after the save (approvals, external calls) | a flow | — |

### The attribute

`derive` is an optional object attribute of a field (`kn-protocol/schemas/metadata/derive.v1`),
beside `formula`, `rollup` and `applicableWhen`. It is stored on the `fields` row, served in the
collection definition, exported by p2/20 and edited in p2/19's generated editor (a formula input
and a lookups table).

```json
{"expression": "listPrice * quantity * (1 - discount / 100)",
 "lookups": {"priceList": {"reference": "price", "field": "amount"}},
 "editable": false}
```

| # | Rule |
|---|---|
| R1 | `expression` compiles at save with the collection's schema after the write plus one identifier per lookup, typed as its target field. It fails as an `applicableWhen` does (p8/13 R1): `400 FORMULA_INVALID` at `/data/attributes/derive` with p2/16's `meta.diagnostics`. Its inferred type must coerce to the field's storage type under stage 6's rules (p1/03 R13; a NUMBER into a CURRENCY rounds by p2/05); otherwise diagnostic `RETURN_TYPE`. Admins check a draft with `POST /api/formula-checks`; a check takes the draft's `lookups` beside the expression (§7). |
| R2 | A **lookup** is `{reference, field}`: `reference` is a single-valued LOOKUP or MASTER_DETAIL field of the collection (not polymorphic: its target must be known at save), and `field` an active field of that target, a formula field included. One hop only. A lookup name is a field identifier that names no field of the collection. Otherwise `400 VALIDATION_FAILED` at `/data/attributes/derive/lookups/<name>`. |
| R3 | The expression and the lookups may not read an encrypted field, directly or through a formula: `FORMULA_INVALID` with diagnostic `PROTECTED_FIELD` (p8/13 R2). They may not read the field itself. |
| R4 | Derived fields may chain (`netTotal` reads `listPrice`, itself derived), but `derive`, formula sources and lookups' `reference` fields may not form a cycle: `400 VALIDATION_FAILED` at `/data/attributes/derive`, detail `Derived values form a cycle: <a> → <b> → <a>`. |
| R5 | `derive` is refused (`400 VALIDATION_FAILED` at the attribute) on a system collection, a package field, a `systemMaintained`, encrypted or computed field (FORMULA, ROLLUP, AUTO_NUMBER), a multi-valued field, a field with `defaultValue` (the derivation is its starting value) and a field with `applicableWhen` (Q5). |
| R6 | A field a derivation reads (an expression source, a lookup's `reference`, a lookup's target `field`) cannot be deleted or deactivated while it stands: `409 IN_USE`, by `formulas::reference_edges` with restrict delete. The lookup's target field is in another collection; its edge is the same kind. |
| R7 | A `derive` change emits `ConfigChanged` and bumps the collection's `current_version`, as p8/13 R6 does. The compiled derivation is held with the definition; a write compiles nothing. |

### Writes

Derivation is a new stage **6c**, after module before-save hooks (6b) and before validation (7), so
every later stage (field checks, validation rules, p8/13's 8a′, quota, store, history, events,
p2/27's rollups) sees the derived values as if the caller had sent them. It binds as an
every-collection hook beside `every_rules`, so no write path can miss it.

| # | Rule |
|---|---|
| R8 | **When.** On create, every derived field is derived. On update, a derived field is derived when the record as stage 6b left it **supplies** one of its sources: a field its expression reads (through formula fields transitively), a lookup's `reference`, or a derived field derived earlier in the same write. A record stored before `derive` existed is not changed by an unrelated edit, and gets no backfill (Q2). |
| R9 | **What.** The expression is evaluated on the merged record (stored record, body over it, earlier derived values over that), in the tenant's `formula.time-zone` (p2/16), with the request's one instant. Derived fields are evaluated in dependency order. The result is coerced to the field's storage type and set as if the body had supplied it. A blank lookup `reference` makes the lookup null. |
| R10 | **Editable.** With `editable: false` (the default) the caller may not supply the field: `400`, code `computed`, pointer `/data/attributes/<field>`, as p2/16 answers for a formula, even when equal to the derived value. With `editable: true` a value the body supplies wins, and the field is not derived in that write; a later write that supplies a source and not the field derives it again. |
| R11 | **`immutable`.** A derived field that is also `immutable` is derived on create only: a snapshot taken when the record is made. An update that supplies its sources does not derive it, so `immutable`'s own refusal never fires on a derivation. |
| R12 | **Lookup reads.** A lookup reads its target record by id in the write's transaction, with the writer's read scope, the decision a `GET /api/{target}/{id}` by that writer would make (row access p2/14 and p2/25, field access p2/24). A flow reads as its run identity (p3/06). A `PlatformWriter` reads as the platform. One read per (reference, id) per write, whatever the number of lookups through it. |
| R13 | **Errors.** A run-time failure of the expression (division by zero, overflow) refuses the write: `422 DERIVED_VALUE_ERROR`, `meta.field` the derived field, `meta.diagnostic` p2/16's runtime code. A derived value that then fails a field check (stage 7), a rule (8a) or p8/13's 8a′ answers like a value the caller sent, at the derived field's pointer. Nothing is stored or emitted. |
| R14 | **Field-level security** (p2/24, p2/16 C6). A derivation reads on the caller's behalf, so it may not read what the caller cannot. If the writer may not read a source (an expression field or a lookup's target field), or the lookup's target row is outside the writer's read scope, a write that would derive the field is refused: `403 FORBIDDEN`, pointer `/data/attributes/<field>`, `meta.reason` `derivedSourceHidden`, before anything is derived (Q1 keeps this; the alternative is deriving as the definition). A caller who supplies no source of that field is not affected. |
| R15 | A derived field the caller may not read is still derived; the write's answer leaves it out, as it leaves out any hidden field. A failure at it (R13) answers `422 DERIVED_VALUE_ERROR` without `meta.field`, so the answer does not name a field the caller cannot see. |
| R16 | The checks run for every actor except the import and migration purposes of `Actor::Platform`, the set stage 8a skips (p2/26): those carry stored values, take a supplied derived value as given, and derive nothing. Flow writes and approval field updates derive. The delete cascade's lookup clear derives nothing. |

### Reads and definitions

| # | Rule |
|---|---|
| R17 | A derived field is an ordinary stored field to every read: lists, filters, sorts, sparse fieldsets, includes, `_aggregate`, search, history, record events and p2/27 rollups (its `field` and its `filter`). Nothing is recomputed on read. |
| R18 | `GET /api/collection-definitions/{name}` serves each field's `derive`. For a caller who cannot read one of its sources (transitively, and lookups' target fields), only `{"editable": <bool>}` is served, so that caller's form knows whether to offer the control and the server decides the value. The generated JSON Schema (`schema`, p2/10) marks a non-editable derived field `readOnly: true`, so a generated client (kn-mcp's tools, the SDKs) does not send it. |

### Forms (kn-ui-core, so web and Apple alike)

| # | Rule |
|---|---|
| R19 | **Live preview.** The record form compiles each served `derive` with `core_formula` and the lookups as named inputs, as p8/13 R17 compiles conditions. On a create's start (after `fieldControls.<field>.value`, R26) and on every `change`, it derives, in dependency order, each derived field a changed field is a source of (R8's "supplies", over the form's live values). A lookup is one `GET /api/{target}/{id}?fields[{target}]=<the lookups' fields>` when its reference's value changes, the latest answer winning; until it answers the derived value stays as it was. An expression that does not compile or evaluate in the client, a lookup read that fails, or a served `derive` without its expression (R18) leaves the value as it is: the server decides. On the web, the create and edit routes of a collection that serves a `derive.expression` open the core's `kn.record-form` component target (kn-shell `RecordFormPage`), since the React `RecordForm` has no preview; an assigned `form.page` view still wins. |
| R20 | **Controls and the write.** A non-editable derived field's `kn.record-control` has status `readOnly` on a create and an edit, and shows the live preview; the flat form shows it read-only. An editable derived field is an ordinary control. The form keeps the fields whose value is the derivation's own (node local `derived`): the user's edit removes a field from it, and a later derivation of it puts it back. On submit, a field in `derived` and every non-editable derived field are left out of the body (a create) or not sent (an edit), so the server derives them. A user's own value of an editable field is sent. p8/13 R21's `VIEW_FORM_REQUIRED_FIELD_MISSING` does not count a non-editable derived field: the server fills it. |

### The `saved` event (`kn.record-form` 1.4.0)

| # | Rule |
|---|---|
| R21 | `kn.record-form` declares the event `saved`, payload `{id: string, created: boolean}`: the form saved a record (a `2xx` of its own create or update). The core raises it in `save_answered`; a renderer never sends it, and a `saved` input from a renderer is dropped and counted (p2/46 R29). |
| R22 | The new prop `savedState` (`x-kn-state: "string"`, as `kn.chart`'s `selectState`) names a string state entry. Before the wired actions run, the core writes the saved record's id to it. Its actions then read the id with `{"$state": "<entry>"}`, for example `navigate`'s `params`. Because the prop is `x-kn-state`, core-views' existing check (`check_state_ref`, p6/06 C17) refuses an undeclared entry (`VIEW_STATE_UNRESOLVED`) or one of another type, with no new code. |
| R23 | With `saved` wired, the form does not navigate to `routes.detail` after the save; the wired actions decide. It still shows `blocks.form.saved`. Without `saved` wired, nothing changes. |
| R24 | A form saved by another node's `submitForm` (a `kn.wizard`, a button) raises `saved` too. Its list runs after the run that submitted it ends, so `kn.wizard`'s `done` and the form's `saved` never run interleaved. An author navigates in one of them. |
| R25 | In a preview session (`preview`) the save is `inert`, so `saved` is not raised. In a read-only session (p8/10) no form saves. |
| R26 | `fieldControls.<field>.value` becomes `x-kn-bindable` (`$route`, `$state`, `$source`, `$formula`), resolved when a create starts; a later change of the binding does not touch the form. It counts as supplied by the user (R20). A `value` for a non-editable derived field is `VIEW_PROP_INVALID` at `/props/fieldControls/<field>/value`. |

The quote page's "New line" form, as data:

```json
{"id": "newLine", "kind": "component", "type": "kn.record-form", "componentVersion": "1.4.0",
 "props": {"collection": "quote-lines", "routes": {"list": "quote-lines"},
           "fieldControls": {"quote": {"value": {"$route": "id"}}}},
 "slots": {}, "events": {"saved": ["backToQuote"]}}
```

with the view's action `"backToQuote": {"kind": "navigate", "routeId": "quote-detail", "params":
{"id": {"$route": "id"}}}`. A form that opens the new record instead sets `"savedState": "newId"`
and navigates with `{"id": {"$state": "newId"}}`.

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Derived values are field metadata that the server enforces, not form config. | yes | Two forms of one collection must not compute a net price two ways, and an API client, a flow and an agent must get the same value as the form (rule 1; p8/13 C1's reasoning). A form-only rule would let a script store a wrong total. |
| C2 | Lookups are named inputs beside the expression, not dotted paths in the formula language. | yes | p2/16 keeps "no dotted navigation" so the engine never reads the database. A lookup is resolved before evaluation by the write path or the form, as a view's `$formula` takes its `inputs`. The language and its WASM build do not change. |
| C3 | A derivation is a snapshot at the record's last relevant write. A later change of the referenced record does not rewrite it (Q1). | yes | Copying a price into a quote line must not change sent quotes when the price list changes. A value that must stay current and comes from the same record is a formula field. |
| C4 | `editable` and `immutable` express "override allowed" and "create only"; there is no separate mode field. | yes | Two independent yes/no questions; `immutable` already exists and means exactly "set on create". |
| C5 | "Supplies", not "changes", re-derives (R8). | yes | A bulk job that sends a source again re-derives every record (Q2's backfill path), and it matches p8/13 R9. The form sends only changed fields, so a user never re-derives by accident. |
| C6 | A rollup still may not sum a FORMULA field; it sums a derived field. `ROLLUP_INVALID`'s `meta.reason` for a formula `field` gains the detail `A formula has no column; use a derived field`. | yes (detail text) | Stage 10c aggregates child rows in one SQL statement under the parents' locks (p2/27). A formula has no column, so summing it would load and evaluate every child at every child write. A derived field is that formula materialized at the child's write, which is the same value with p2/27 unchanged. |
| C7 | `kn.record-form` gains `saved` and `savedState`; the state-entry pattern is `kn.chart`'s. | yes | No view binding reads an event payload today (`view.v1` has no `$event`). Adding one is a language change for every event; a state entry needs none, and it is how `kn.chart` already hands a choice to its event's actions (`kn.data-table`'s `select` and `kn.record-list`'s `selectState` hand theirs to the page the same way). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| On-change actions (run an action list when a field changes) | Every reported case is a derived value, a condition (p8/13) or a dependent picklist (p2/15). An action on change is client-only, so an API write skips it, and it re-runs on every keystroke. A lookup to a module (live pricing) is a button's `invoke` or a flow after save. Q4. | the agent's report |
| Reference choices filtered by another field's live value (prices of the chosen product) | A real need, but it is a `fieldControls.<field>.filter` bound to a live form value, which needs p2/34 Q2's `$form` binding. Its own slice. | — |
| Rollups over formula fields | C6. | p2/27 line 73 |
| `derive` on package fields and system collections | p8/13 R5 holds the same line; a module that needs it is a later change to `FieldSpec`. | — |

## 5. Questions for Craig

Each with the extractor's recommendation.

- **Q1: what a derivation may read, and when.** (a) Under the writer's authorization, refusing
  the write when a source is hidden (R14), or as the definition, ignoring the writer's field
  access? (b) A snapshot (C3), or kept in step when the referenced record changes?
  *Recommend (a) the writer's authorization and (b) a snapshot.* The definition's admin chose to
  copy the value, but the caller then reads a stored copy of a field they may not read, which
  p2/16 C6 forbids for formulas; refusing tells the admin to fix the field grants. Keeping
  copies in step means fan-out writes to every referencing record on each parent change, which
  is a flow's job when it is wanted.
- **Q2: existing records.** Adding `derive` to a field, or changing its expression, neither
  scans nor rewrites records (R8); a record changes on its next write that supplies a source. To
  refresh them, an admin runs a bulk job (p6/09) that sends a source again (C5). *Recommend this,
  as p8/13 Q2 does.* An automatic backfill would write every record as the platform, with
  events, history and rollup recomputes, and would have to choose whose read scope its lookups
  use. `plan_config` reports nothing here: counting stale records needs every lookup read.
- **Q3: rollups over formula fields.** *Recommend keeping p2/27's refusal and using a derived
  field* (C6). Allowing it costs a per-child evaluation at every child write and gives nothing a
  derived field does not.
- **Q4: on-change actions.** *Recommend not adding them* (§4).
- **Q5: `derive` with `applicableWhen`.** Refused in this slice (R5). Allowing both needs a rule
  for a derived value of a field that does not apply (derive it as null) and one cycle check over
  conditions and derivations together. *Recommend refusing until a tenant needs both.*

Design calls made here, not product questions:

| Call | Choice | Why not the alternative |
|---|---|---|
| Metadata or form config | field metadata (C1) | Two forms could disagree, and API writes would skip it. |
| Lookup syntax | named inputs (C2) | Dotted paths change the language, the WASM build and every check. |
| Default `editable` | `false` | A computed total that a user can overwrite is the surprising case; a copied value the user may adjust opts in. |
| Run-time failure | refuse the write (R13) | A formula read answers null with `meta.formulaErrors`, but a stored null would be wrong data at rest and would roll up as zero. |
| A hidden derived field's failure | `422` without `meta.field` (R15) | Naming it discloses a field the caller cannot see; refusing every source write would block creates for that caller. |
| Event payload to actions | a `savedState` entry (C7) | A `$event` binding is a language change for every event. |
| `saved` with `routes.detail` | the wired actions replace the navigation (R23) | Navigating twice is never wanted. |

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `acceptance/api/tests/derived-values.spec.ts › a derivation that does not check is refused on save`; `core-metadata::derive::tests::return_type_must_coerce_to_the_field` | black-box; kn-core unit |
| R2 | `… › a lookup needs a single-valued, non-polymorphic reference`; `core-metadata::derive::tests::lookup_name_may_not_shadow_a_field` | black-box; kn-core unit |
| R3 | `… › a derivation may not read an encrypted field`; `core-metadata::derive::tests::refuses_own_field` | black-box; kn-core unit |
| R4 | `… › derivations may chain but not cycle` | black-box |
| R5 | `core-metadata::derive::tests::refused_on_system_package_computed_and_conditional_fields` | kn-core unit |
| R6 | `… › a field a derivation reads cannot be deleted`; `core-metadata::formulas::reference_tests::a_derivation_restricts_the_deletes_of_what_it_reads` (its own collection); `kn-core::records_it::derived_values::a_lookup_restricts_the_delete_of_its_target_field` (the target's field, the `derive` delete guard) | black-box; kn-core unit; kn-core integration |
| R7 | `kn-core::records_it::derived_values::derive_change_reloads_in_handler_only` | kn-core integration |
| R8 | `… › a create derives every derived field`; `… › an update derives only when a source is supplied`; `… › a record from before the derivation takes unrelated edits` | black-box |
| R9 | `… › a lookup copies the referenced record's field`; `… › a chain derives in dependency order`; `core-metadata::derive::tests::blank_reference_gives_null_lookup` | black-box; kn-core unit |
| R10 | `… › a non-editable derived field refuses a value`; `… › an editable derived field keeps the caller's value until a source is supplied again` | black-box |
| R11 | `… › an immutable derived field is a create-time snapshot` | black-box |
| R12 | `kn-core::records_it::derived_values::one_read_per_reference`; `… flow_write_reads_as_its_run_identity` | kn-core integration |
| R13 | `… › a run-time failure refuses the write`; `… › a derived value that breaks a validation rule is answered at its field` | black-box |
| R14 | `… › a caller who cannot read a source › cannot derive from it`; `core-metadata::derive::tests::source_hidden_refuses_write`; `kn-core::records_it::derived_values::one_read_per_reference` (a lookup's target) | black-box; kn-core unit; kn-core integration |
| R15 | `core-metadata::derive::tests::runtime_failure_is_derived_value_error` | kn-core unit |
| R16 | `core-metadata::pipeline::tests::derivation_skips_import_and_migration_only` | kn-core unit |
| R17 | `… › a rollup sums a derived field`; `… › a derived field filters, sorts and aggregates` | black-box |
| R18 | `… › the definition serves the derivation`; `… › a caller who cannot read a source › gets only editable`; `core-metadata::collection_schema::tests::non_editable_derived_is_read_only` | black-box; kn-core unit |
| R19 | `kn-protocol/ui/conformance/render/models/kn.record-form.derived.json` (a source change, a lookup answer, a stale lookup answer, an uncompilable expression); `kn-ui-core::models::record_form::tests::derivation_follows_live_values`; `kn-shell/src/pages/blocks.test.tsx › a derived field follows the live values on create` and `… on edit`; `acceptance/ui/tests/end-user/derived-values.spec.ts › picking a price fills the list price and the net total` | conformance (WASM and native); kn-ui-core unit; black-box |
| R20 | `kn-ui-core::models::record_form::tests::submit_leaves_derived_fields_to_the_server`; `… ::an_edit_of_an_editable_derived_field_is_sent`; `core-authz::views::tests::non_editable_derived_field_need_not_be_placed` | kn-ui-core unit; kn-core unit |
| R21, R22 | `kn-protocol/ui/conformance/render/models/kn.record-form.saved.json` (state written, then actions); `acceptance/ui/tests/end-user/record-form-saved.spec.ts › a create form returns to its parent` | conformance; black-box |
| R21 (renderer input dropped) | `kn-ui-core::models::record_form::tests::a_renderer_saved_is_dropped` | kn-ui-core unit |
| R22 (view check) | `kn-protocol/schemas/ui/view-corpus.v1.json` case `record-form-saved-state-undeclared` (`VIEW_STATE_UNRESOLVED`), run by `core-views` and `admission::tests::view_corpus` | corpus (kn-core and kn-ui-core) |
| R23 | `kn-ui-core::models::record_form::tests::wired_saved_replaces_detail_navigation` | kn-ui-core unit |
| R24 | `kn-ui-core::models::record_form::tests::saved_runs_after_the_submitting_run` | kn-ui-core unit |
| R25 | `kn-ui-core::models::record_form::tests::preview_raises_no_saved` | kn-ui-core unit |
| R26 | `kn-ui-core::models::record_form::tests::bound_value_starts_a_create`; `core-views::definition::tests::value_on_non_editable_derived_field_is_invalid` | kn-ui-core unit; kn-core unit |
| C6 | `acceptance/api/tests/rollups.spec.ts › a rollup over a formula field names the derived alternative` | black-box |
| C1–C5, C7 | covered by R8–R24 above | — |

## 7. Contracts touched

- `kn-protocol/schemas/metadata/derive.v1.schema.json` (new): `{expression, lookups?, editable?}`;
  `lookups` at most 10 entries, each `{reference, field}`; `expression` `maxLength` as
  `formula.expression`.
- `kn-protocol/schemas/metadata/collection-definition.v1.schema.json`,
  `schemas/metadata/collection-schema.v1.schema.json`,
  `schemas/config/types/fields.v1.schema.json`: the field gains `derive`. The `fields` kernel
  collection (`core_model::kernel`) gains the attribute (a `jsonb` column `derive`, by migration);
  `FieldSpec` is unchanged (R5).
- `kn-protocol/openapi/core/formulas.yaml` (`formula-checks`): the request's optional `lookups`
  (R2's shape), so a draft with lookups checks.
- `kn-protocol/errors.yaml`: `DERIVED_VALUE_ERROR` (`422`, `meta.field?`, `meta.diagnostic`);
  `computed`, `FORMULA_INVALID`, `VALIDATION_FAILED`, `IN_USE`, `FORBIDDEN`
  (`meta.reason: derivedSourceHidden`) and `ROLLUP_INVALID` gain a p8/16 sentence.
- `kn-sdk-web/packages/blocks/catalog.json` (`kn.record-form` 1.4.0): event `saved` with its
  payload schema, prop `savedState`, `x-kn-bindable` on `fieldControls.*.value`.
- `kn-protocol/schemas/ui/render-models/kn.record-control.v1.schema.json`: `readOnly`'s
  description covers a non-editable derived field on a create.
- `kn-protocol/ui/conformance/render/models/`: `kn.record-form.derived.json`,
  `kn.record-form.saved.json`.
- Generated Rust and TS types, p2/19's generated field editor and kn-protocol's
  `generated/agent-tools.json` (the tool schemas read `readOnly`) regenerate from these.

## 8. Docs to update

- `kn-core/CLAUDE.md` and `crates/core-metadata/src/pipeline.rs`'s stage list: stage 6c.
- `kn-core/docs/errors.md`: Derived values. `kn-core/docs/query.md`: a derived field is stored.
- `kn-ui-core/CLAUDE.md`: the record form's derivation step and the `saved` event.
- `kn-mcp`'s docs on building forms: the §2 guide, the "New line" example.
- `inventory/features.yaml`: `core.metadata.derived-values` (new, `complete` when built); a note
  on `core.formula.rollup-summary`.
- `acceptance/api/README.md` and `acceptance/ui/README.md` inventory tables; `specs/p8/README.md`
  row 16; this status line.
