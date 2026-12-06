# P8.13 — Conditional fields (security): a field that applies only when a condition on its record holds

> **Status:** ✅ Built ([#970](https://github.com/kelta-io/kn-dev/pull/970), merged 2026-12-05; implementer, 2026-12-05). Product decisions Q1 and Q2 were
> recorded with Craig on 2026-12-05 (§5); the implementer added two design calls (§5: a
> defaulted value that does not apply, a hidden conditional field's sources).
> This is a **security slice**: the field gate's new refusal (R13) lives in `kn-core/crates/core-authz/`,
> a listed security path, so the implementing PR waits for Craig's review. The reviewer bot reads
> this spec too.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (field contracts, render model,
> errors, conformance fixtures), `kn-core/` (`core-model`, `core-storage`, `core-metadata`,
> `core-authz`, `core-api`), `kn-ui-core/` (the record form and detail models), `kn-sdk-web/`
> (the generated editor and any TS form still drawn), `acceptance/` · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session.
> **Reference:** none. Today's Kelta has client-only layout rules (`core.ui-meta.layout-rules`, one
> tenant, one rule; `_archive/app-platform/1-conditional-visibility.md`), which never reached the
> server and stored a field id they evaluated as `record[name]` (spec p2/34 §4). This slice does
> the field-level job those rules were used for. **Source checked:** kn-dev `5cc77570`.

## 0. Why

A collection often holds fields that only make sense for some of its records. The first tenant
case is an employee collection: a US employee needs a Social Security Number, a UK employee a
National Health Service number, and neither number may be asked for, or kept, for the other.
Kelta Next cannot express that today:

- `required`, readable and writable are fixed per collection and per profile (p1/03, p2/24),
  never per record. A form shows every field it places to everyone.
- A validation rule (p2/26) can refuse `country = 'US' && ISBLANK(ssn)`, but it does not stop a
  form from asking every employee for an SSN, and every country needs one rule per field per
  direction.
- Live show/hide on a form was held out of Phase 2 (p2/34 Q2).

The building blocks exist. A dependent picklist (p2/15) is already a field rule keyed on another
field of the same record that the server enforces on the merged record and the form follows
live. A validation rule is already a BOOLEAN formula, compiled with the definition, run on the
merged record and evaluated in the browser by `core_formula`. This slice joins them into one
generic field attribute. Nothing in it knows about countries or employees (critical rule 0).

## 1. Scope

Inventory rows: `core.metadata.conditional-fields` (new, this slice), and
`core.ui-meta.layout-rules` (its field-level job moves here; the row stays `later` for
layout-level rules).

A tenant admin gives a field `applicableWhen`, a BOOLEAN formula over the same record. When it is
true, the field **applies**: it is shown, and it is required if `required`. When it is false or
null, the field **does not apply**: forms do not show it, and it must be empty. The server
enforces both on every write path. The form, on every renderer, follows the record's live values.

The employee example, as data only:

| Field | Type | `encrypted` / `classification` | `required` | `applicableWhen` |
|---|---|---|---|---|
| `country` | PICKLIST (`US`, `GB`, …) | — | yes | — |
| `ssn` | STRING, pattern `^\d{3}-\d{2}-\d{4}$` | `true` / `pii` | yes | `country = 'US'` |
| `nhsNumber` | STRING, pattern `^\d{10}$` | `true` / `pii` | no | `country = 'GB'` |

Who may read the numbers is p2/24's job (profile field grants) and how they are stored is
p2/21's (`encrypted`, `classification`). Neither changes here.

Not here: conditional read-only, conditional picklist subsets beyond p2/15, record types
(`core.metadata.record-types`, `later`), a `$form` binding in the view language (p2/34 Q2), and
any per-record masking of reads.

## 2. Behavior

### The attribute

`applicableWhen` is an optional string attribute of a field, beside `required` and `formula`.
It is stored on the `fields` row, served in the collection definition, exported by p2/20 and
edited in p2/19's generated editor with a formula input.

| # | Rule |
|---|---|
| R1 | `applicableWhen` compiles at save exactly as a validation rule's formula does (p2/26 R5), with the collection's schema after the write and return type BOOLEAN. A formula that does not parse, does not return BOOLEAN or names a field the collection lacks is `400 FORMULA_INVALID` at `/data/attributes/applicableWhen` with p2/16's `meta.diagnostics`. Admins check a draft with `POST /api/formula-checks` (`returnType: BOOLEAN`); there is no new check route. |
| R2 | A condition may read any active, non-protected field of the collection, formula and rollup fields included. It may not read an encrypted field, directly or through a formula: `FORMULA_INVALID` with diagnostic `PROTECTED_FIELD`, as record-trigger conditions refuse it (p3/07 C2). It may not read its own field. |
| R3 | Conditions may chain (`b` applies when `a` is not blank, `c` when `b` is not blank), but they may not form a cycle through `applicableWhen` and formula sources: `400 VALIDATION_FAILED` at `/data/attributes/applicableWhen`, detail `Conditions form a cycle: <a> → <b> → <a>`. This matches p2/15's rule for dependency chains. |
| R4 | A field a condition reads cannot be deleted while the condition stands: `409 IN_USE`. The edges come from `formulas::reference_edges` with restrict delete, as validation rules have them (p2/26). |
| R5 | `applicableWhen` is refused on a system collection, on a package field, on a `systemMaintained` field and on a computed field (FORMULA, ROLLUP, AUTO_NUMBER): `400 VALIDATION_FAILED` at the attribute. A computed field has no stored value to empty, and a platform-written field has no form. |
| R6 | A condition change emits `ConfigChanged` and bumps the collection's `current_version` (`definition::bump_version`), so the registry changes only in the handler (critical rule 3) and a write on a pod that has not caught up retries once from the database (p1/08 C21). The compiled condition is held with the definition, as validation rules are; a write compiles nothing. |

### Writes

The check runs at a new stage **8a′**, after validation rules (8a) and before quota (8b), on the
record about to be stored: on create, the body after defaults; on update, the stored record with
the body merged over it, as stage 8a uses it. It binds as an every-collection hook list beside
`every_rules`, so a new write path cannot miss it.

| # | Rule |
|---|---|
| R7 | **A field that does not apply must be empty.** If its condition is false or null on the merged record and its value is not blank, the write is refused: `400`, code `notApplicable`, detail `Field does not apply to this record`, pointer `/data/attributes/<field>`. Nothing is stored or emitted. A write that sets the field to `null` in the same body passes (Q1). On create, a value the field's `default` filled (stage 6), not the body, is left out of the row instead: the caller never sent it. |
| R8 | **A field that applies and is `required` must not be blank.** If its condition is true on the merged record and the value is blank, the write is refused: `400`, code `nullable`, detail `Field is required`, pointer `/data/attributes/<field>`, the code stage 7 answers for a plain required field. A `required` field with `applicableWhen` is not required by stage 7: stage 8a′ decides it. |
| R9 | **When it runs.** On create, every conditional field is checked. On update, a conditional field is checked only when the body supplies the field or any field its condition reads, directly or through formula sources (Q2). A record stored before the condition existed is not refused for an unrelated edit, and it gets no backfill. |
| R10 | Every failure of R7 and R8 is collected and answered together, after stage 7 and 8 errors (which answer first) and after validation rule errors. Field order is the collection's field order. |
| R11 | A condition that fails to evaluate at run time (a division by zero through a formula source) refuses the write with `422 VALIDATION_RULE_ERROR`, `meta.field` the conditional field, like a rule error (p2/26). |
| R12 | **Protected values are never opened.** For an encrypted field, both "is blank" tests read only whether the stored column is null, which the database knows without the key (p2/21 §1). The body's own value is tested before it leaves for the `Secret` map. No ciphertext is opened and no plaintext reaches the merged record (p2/21 R5, R7). A protected field that does not apply and is omitted from an update is blank only if its column is null. |
| R13 | **Field-level security (p2/24 R14).** If a condition reads a field the caller may not read, the caller may not write the conditional field: the field gate refuses it with `403 FORBIDDEN` before the body is read, as `dependency_refused` does for a dependent picklist. Answering R7 or R8 would tell the caller the hidden value. A caller who supplies neither the field nor its sources is not affected. The other way round too: if the caller may not read the conditional field, its condition's sources are read-only to that caller, since an R7 or R8 refusal of a source change would tell whether the hidden field holds a value (p2/15's dependent picklist rule, both ways). |
| R14 | The checks run for every actor except the import and migration purposes of `Actor::Platform`, exactly the set stage 8a skips (p2/26). Approval field updates (`PlatformWriter::APPROVALS`) and flow writes run them: a flow that switches a country must clear the old country's fields. The delete cascade's lookup clear skips them. |

### Reads and definitions

| # | Rule |
|---|---|
| R15 | Reads do not change. Lists, filters, sorts, sparse fieldsets, includes and aggregates treat a conditional field like any other. R7 keeps a non-applicable field empty from its record's next relevant write on, so no per-record projection is needed. |
| R16 | `GET /api/collection-definitions/{name}` serves each field's `applicableWhen`. It is left out for a caller who cannot read one of the fields it reads, transitively through formula sources, by the existing `is_readable` walk (p2/16, p2/24 C6). That caller's form treats the field as always applying and the server decides. `formulaTimeZone` is already served (p2/26). |

### Forms and record pages (kn-ui-core, so web, Apple and the MCP view app alike)

| # | Rule |
|---|---|
| R17 | The record form evaluates each field's condition over its live values with `core_formula`, as it evaluates client validation rules (`failed_rules`, `rule_values`), and again on every change; the controller's reconcile already rebuilds the tree on each `set_local`. A condition that does not compile or evaluate in the client counts as applying: the server decides. |
| R18 | A `kn.record-control` whose field does not apply has status `notApplicable` and is not drawn. This is a new render status, distinct from `hidden` (field-level security). The flat form (no `sections` slot) leaves such a field out. A `kn.record-section` none of whose children applies does not show, by the existing `shows` rule. |
| R19 | On submit, a field that does not apply is skipped by the required and client checks. On create it is left out of the write. On update, if it holds a stored value, the write sends `null` for it, and the form shows a notice before the request is sent: `<label> no longer applies and will be cleared`. The notice is a `kn.*` message, so it translates. |
| R20 | The detail page (`kn.record-detail`, `kn.record-field`) does not show a field that does not apply and is blank. A field that does not apply but still holds a stored value (a record from before the condition) is shown as stored, so nothing on file is hidden from someone allowed to read it. |
| R21 | `core-views`' `VIEW_FORM_REQUIRED_FIELD_MISSING` is unchanged: a `required` conditional field must still be placed on a form, because it is required whenever it applies. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The server enforces applicability. Today's layout rules only hid controls in one client. | yes | Every API client, flow and agent obeys the same rule (p2/15 C3's reasoning). An SSN must not be stored for a UK employee because a script skipped the form. |
| C2 | A field attribute, not a separate rule collection or a layout rule. | yes | Applicability belongs to the field. It exports, plans and deletes with it, and every renderer gets it from the definition it already reads. A layout-level rule would differ per form and could not be enforced. |
| C3 | A formula instead of a `{field, values}` mapping. | yes | Conditions combine fields (`country = 'US' && employmentType = 'FULL_TIME'`), and the engine, the editor check and the client evaluator already exist. A mapping covers only the first case and is a second language to maintain. |
| C4 | `required` means required when the field applies. There is no separate `requiredWhen`. | yes | A field that applies only for US employees and is required for them is the common case. A field required in narrower cases than it applies can still use a validation rule. |
| C5 | The required check moves to the merged record for conditional fields (R8, R9). | yes | Stage 7 checks an update's supplied fields only (`validate.rs:76`). Switching a country to US must ask for the SSN in the same write, which needs the merged record. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Layout-level conditional rules (show a section or a component on a form by rule) | Views already have `visible` bindings for state. A `$form` binding is p2/34 Q2's separate, reviewed change. `core.ui-meta.layout-rules` stays `later`. | inventory: one tenant, one rule |
| Client-only show/hide | Replaced by C1. | p2/34 §4 |
| Conditional read-only, conditional picklist values | Not asked for. p2/15's dependency already narrows picklist values. | — |

## 5. Decisions

**Product decisions, Craig, 2026-12-05:**

- **Q1: a stale value is refused unless it is cleared.** When a write makes a field stop applying
  while it holds a value, the write fails (R7) unless the same write clears the field. The form
  clears it for the user in that save, with a notice (R19). An API client must clear it
  explicitly. Rejected alternatives: the server clears it silently (a typo in `country` would
  destroy an SSN); the value is kept and only hidden (a UK employee keeps a US SSN on file).
  This is p2/15 R5's rule for dependent picklists.
- **Q2: existing data is judged on its next relevant change.** Adding a condition to a field
  that already holds values neither scans nor refuses. A record is checked when a write touches
  the field or a field its condition reads (R9). `plan_config` reports, per conditional field it
  adds or changes, how many records currently break it (`meta.conditionViolations`, a count and
  no ids), so an admin can clean up first. This is p2/26's rule for validation rules.

**Design calls made here:**

| Call | Choice | Why not the alternative |
|---|---|---|
| Empty result of the formula | does not apply | A blank condition (`country` not yet chosen) shows no country fields; showing them all would ask for every country's numbers. |
| Encrypted condition sources | refused (R2) | A record event and a merged record hold no protected value (p2/21 R7); the client could not evaluate it either. |
| A hidden condition source | the caller may not write the field (R13) | Skipping the check stores invalid data, and answering it discloses the value. This is p2/24's design call for fields validated against a hidden field. |
| A hidden conditional field | its sources are read-only to that caller (R13, implementer) | A source change would be answered `notApplicable` or `nullable` on the hidden field, which discloses whether it holds a value; p2/15 makes a hidden dependent picklist's controller read-only for the same reason. |
| A create's default that does not apply | left out of the row (R7, implementer) | Refusing it would fail a create the caller never filled; storing it breaks R7. |
| The plan's violation count | a capped scan, `complete: false` past `config.plan.condition-check-max-records` (default 100000; 0 skips the scan) | A plan must answer in bounded time on a large collection; a count marked incomplete is still a warning. |
| Read projection | none (R15) | Q1 keeps non-applicable fields empty, so a per-record projection would cost every read for records already corrected by their next write. |
| Detail page and legacy values | shown (R20) | Hiding a stored value from someone allowed to read it hides data quietly; it disappears at the next relevant write. |

No product question remains open.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `acceptance/api/tests/conditional-fields.spec.ts › a condition that does not check is refused on save` | black-box |
| R2 | `… › a condition may not read an encrypted field` | black-box |
| R2 (own field) | `core-metadata::conditions::tests::refuses_own_field` | kn-core unit |
| R3 | `… › conditions may chain but not cycle` | black-box |
| C3 | `… › a condition may combine fields` | black-box |
| R4 | `… › a field a condition reads cannot be deleted`; `core-metadata::formulas::reference_tests::a_condition_restricts_the_deletes_of_what_it_reads` | black-box; kn-core unit |
| R5 | `… › a computed field takes no condition`; `core-metadata::conditions::tests::refuses_system_and_package_fields` | black-box; kn-core unit |
| R6 | `kn-core::records_it::conditional_fields::condition_change_reloads_in_handler_only`; `kn-core::records_it::conditional_fields::stale_pod_retries_after_condition_change` | kn-core integration |
| R7 | `… › a field that does not apply refuses a value`; `… › changing the controller refuses a stale value unless it is cleared` | black-box |
| R8 | `… › a required field that applies must be given`; `… › switching into a condition asks for the field in the same write` | black-box |
| R9 | `… › a record from before the condition takes unrelated edits` | black-box |
| R10 | `core-metadata::pipeline::tests::applicability_errors_follow_field_and_rule_errors` | kn-core unit |
| R11 | `core-metadata::conditions::tests::evaluation_error_is_rule_error` | kn-core unit |
| R12 | `… › an encrypted field is judged by whether it holds a value`; `core-metadata::conditions::tests::never_opens_protected_values` | black-box; kn-core unit |
| R13 | `… › a caller who cannot read the condition's source cannot write the field`; `core-authz::field_access::tests::condition_source_hidden_refuses_write` | black-box; kn-core unit |
| R14 | `core-metadata::pipeline::tests::applicability_skips_import_and_migration_only`; `kn-core::records_it::conditional_fields::flow_write_is_checked` | kn-core unit; integration |
| R15 | `… › reads, filters and sparse fieldsets are unchanged` | black-box |
| R16 | `… › the definition serves the condition`; `… › a caller who cannot read the condition's source cannot write the field` (its definition half) | black-box |
| R17, R18 | `acceptance/ui/tests/end-user/conditional-fields.spec.ts › a field follows its controller and is left out of a create`; `kn-protocol/ui/conformance/render/models/kn.record-form.conditional.json` (flip in, flip out, flat form, section hides); `kn-ui-core::models::record_form::tests::condition_tracks_live_values` | black-box; conformance (WASM and native); kn-ui-core unit |
| R17 (client failure) | `kn-ui-core::models::record_form::tests::uncompilable_condition_applies` | kn-ui-core unit |
| R19 | `kn-ui-core::models::record_form::tests::submit_clears_fields_that_stop_applying`; `acceptance/ui/tests/end-user/conditional-fields.spec.ts › a field that stops applying is cleared on save, with a notice` | kn-ui-core unit; black-box |
| R20 | `kn-ui-core::models::record_page::tests::detail_hides_blank_non_applicable_field` | kn-ui-core unit |
| R7 (a default that does not apply) | `core-metadata::conditions::tests::applies_follows_the_record` | kn-core unit |
| R21 | `core-authz::views::tests::required_conditional_field_must_be_placed` | kn-core unit |
| Q2 (plan count) | `kn-core::authz_it::config_items::plan_reports_condition_violations` | kn-core integration |
| C1, C2, C4, C5 | covered by R7–R19 above | — |

## 7. Contracts touched

- `kn-protocol/schemas/metadata/collection-definition.v1.schema.json`,
  `schemas/metadata/collection-schema.v1.schema.json`,
  `schemas/config/types/fields.v1.schema.json`: the field gains `applicableWhen`
  (`string`, `maxLength` as `formula.expression`, nullable). The `fields` system collection
  (`kn-core/crates/core-model/src/kernel.rs`) gains the attribute; `FieldSpec` stays unchanged
  for packages (R5).
- `kn-protocol/errors.yaml`: the constraint code `notApplicable` (since p8/13); `nullable`,
  `FORMULA_INVALID`, `VALIDATION_FAILED`, `VALIDATION_RULE_ERROR` and `FORBIDDEN` gain a p8/13
  sentence.
- `kn-protocol/schemas/ui/render-models/kn.record-control.v1.schema.json`: `status` gains
  `notApplicable`.
- `kn-protocol/ui/conformance/render/models/`: the new fixture of R17–R18.
- Generated Rust and TS types, and p2/19's generated field editor, regenerate from these.

## 8. Docs to update

- `kn-core/CLAUDE.md` / `.claude/docs/`: the write pipeline's stage list gains 8a′.
- `kn-ui-core/CLAUDE.md`: the record form's applicability step.
- `inventory/features.yaml`: `core.metadata.conditional-fields` turns `complete` when built.
- `acceptance/api/README.md` and `acceptance/ui/README.md` inventory tables; `specs/p8/README.md`
  row 13; this status line.
