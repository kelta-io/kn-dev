# P8.40 — The field binder: one control to pick a field, follow a relationship, write a formula and set a format

> **Status:** 🟡 Built, PR in review (spec reviewed by Craig, 2026-12-28; Q1–Q5 as recommended, §5). Design chosen by Craig: a tree with typed paths in its search box (option A with option C's typing).
> Craig moved related fields in formulas into this slice (2026-12-28; §2 H).
> **Depends on:** p2/16 (formulas), p2/35 (view builder), p8/14 (value formats), p8/16 (`derive` lookups), p8/24 (`visibleWhen` in the core), p8/29 (related targets in the view check). All built.
> **Security:** the implementing PR touches listed paths (rule 10): `core-authz` views and field access (§2 H decides what a formula may reveal), the MCP view app bundle, `kn-apple/`. It waits for Craig's review. No new effect, route or permission.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/` (`core-formula`, `core-metadata`, `core-api`, `core-views`, `core-authz`), `kn-ui-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/`, `kn-mcp/` (view version), `acceptance/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed for the design. The jobs come from Kelta Next's own editors (§0).
> **Source checked:** kn-dev `main` at `51dd76666`, by reading; nothing was run.

## 0. Evidence

| # | Fact | Evidence |
|---|---|---|
| E1 | The view builder's inspector draws a field-name prop as a free text box, and a list of them as text boxes with "Move … up", "Move … down" and "Remove …" buttons. | `kn-shell/mfe/setup/src/blocks/builder/Inspector.tsx`, `@kn/blocks` `JsonSchemaForm.tsx` |
| E2 | No catalog prop says that it holds a field name. The props dialect is closed, so a mark needs a contract change. | `kn-protocol/schemas/ui/component.v1.schema.json` `$defs/prop` |
| E3 | Config types do say it: `x-kn-ref: {type: "fields", within: …}`. The web form ignores `within` and lists the rows of `/api/fields` of every collection. | `config-type-schema.v1` `$defs/ref`; `JsonSchemaForm.tsx` `RefControl` |
| E4 | Two surfaces read through a relationship: document templates (dotted to-one paths, `query.include.max-depth` hops, checked at save) and `kn.record-list` columns (one to-one hop). The document picker offers one hop. | `core-documents/src/templates.rs`; `kn-ui-core` `models/record_list.rs` `related_columns`; `documents/fields.tsx` |
| E5 | The record header's fields are names of the record's own collection; any other name is `VIEW_FIELD_UNKNOWN`. | `core-views/src/record.rs` `header` |
| E6 | A record page already reads its record with `include` for up to 10 readable references. An unreadable target is absent, with no error. | `kn-ui-core` `models/record_detail.rs` `include_of`; p8/29 E2, E3 |
| E7 | `include` follows relationship paths, at most `query.include.max-depth` (3) deep and `query.include.max-paths` (10) paths. | `core-query/src/include.rs` |
| E8 | A formula reads its own record only; an identifier has no dot. Its nearest route to a related value is a stored `derive` (p8/16). | p2/16 §1; `core-formula/src/parser.rs` |
| E9 | A list's filter and group take own fields only; an HTTP list's sort also takes a field one to-one relationship away (`core-api` `records.rs` `related_sorts`). A dot is accepted for a `MONEY` part and a declared `DEFINED_VALUES` key. | `core-query/src/grammar.rs` `base_name` |
| E10 | `FormulaEditor` is a text area with a Check button. It offers no fields and no functions, and cannot check before the collection is saved. | `@kn/blocks` `formula/FormulaEditor.tsx` |
| E11 | The core evaluates a BOOLEAN formula over the page's record (`visibleWhen`) on every renderer. | p8/24 |
| E12 | A related list column keeps its target field's sortability, so its header sends `sort=<ref>.<field>`. The server serves it (the first reading said E9 refuses it; the test written first showed otherwise). | `RecordList.tsx`, `list/RecordTable.tsx`, `list/related-columns.ts` |
| E13 | The flow designer passes `recordFields: null`, so `$.record` is never suggested. The builder of those suggestions would write `$.record.<field>`; the run state holds fields under `$.record.attributes`. | `flows/FlowDesigner.tsx`, `flows/paths.ts` |
| E14 | A page of records computes its formula fields from one compiled plan. Reads that a formula needs are batched first (`Projection::warm`, today for `LOOKUP` and exchange rates); the engine itself reads nothing. | `core-api/src/formulas.rs`; `core-metadata/src/lookups.rs` |
| E15 | A formula field is absent for a caller who cannot read a field it depends on. The walk is static, over every branch, and never leaves the collection. | `core-metadata/src/formulas.rs` `is_readable`; `p2/24-field-security-contract.md` §5.1 |
| E16 | A `derive` reads one hop with the writer's own access and refuses the write when the writer may not read the source. A validation rule over a hidden field of its record closes that caller's write. | p8/16 R12, R14; p2/26 |

## 1. Scope

Inventory rows: `core.ui-meta.page-builder`, `shell.record-pages`, `core.formula.formula-fields` (all extended). No row changes status.

One control, the **field binder**, replaces the text boxes, flat selects and JSON where a person names a field. It shows fields by label, type and
sample value, opens to-one relationships in place, completes typed paths, and edits a formula and a format where the surface can store them. Each
surface declares what it accepts, and the binder offers only that. The record header and the related-record card gain related fields, formulas and formats.

**Built here:** the control, the declaration (§2 A), the surfaces of §2 F, the record blocks of §2 E,
and related fields in formulas (§2 H).

**Later slices, sketched in §9:** a related field in a list filter or sort, and a one-value summary of a to-many
relationship. Out of scope: JSONPath fields of flows (they name run state, not fields; only E13 is fixed), message templates (their variables are
declared, not record fields), decision table inputs.

## 2. Behavior

### A. What a surface accepts

| # | Rule |
|---|---|
| R1 | A new annotation in the props dialect, **`x-kn-field`**, marks a prop (or an array's items) as naming a field. It never changes what validates. Members: `of` (required, R2), `hops` (0–3, default 0: how many to-one relationships a path may follow), `types` (optional: the `field-types` keys that fit), `reference` (`true`: only to-one references fit; default: any), `value` (`true`: the prop also takes R16's value object). |
| R2 | `of` says whose fields: `"record"` (the collection of the enclosing record block or form), `{"prop": "<name>"}` (the collection a sibling prop names) or `{"target": "<name>"}` (the target of the reference a sibling prop names, as `kn.related-record`'s `fields`). A prop that names a source (`x-kn-source`) counts as naming that source's collection. When it cannot be resolved (a binding, an empty sibling) the binder says which prop to fill first and keeps the stored value. |
| R3 | Every catalog prop that `core-views` checks as a field name carries `x-kn-field`. A test compares the two lists, so a new block cannot be added without it. |
| R4 | A config type's `x-kn-ref` to `fields` with `within` gives the same control with `hops: 0`: `self` is the item's collection, `{attribute}` and `{member}` the collection that sibling names. `/api/fields` is no longer listed whole (E3). |
| R5 | A declaration is a promise about the server: `hops` above 0 is written only where the server or the core reads such a path. The binder never offers what the surface cannot store. The server's checks do not change because of the binder. |

### B. The closed control

| # | Rule |
|---|---|
| R6 | A chosen field is a chip: type icon, label (`Account › Region` for a path) and, where a sample record is known, its formatted value. The stored name shows in the chip's tooltip and in the binder, never as the label. |
| R7 | A list of fields is one row per field with a drag handle, and a row menu with Move up, Move down, Format (where R16 applies) and Remove. **Add field** opens the binder. At `maxItems` it is disabled and says the limit. A field already in a `uniqueItems` list is shown as chosen and cannot be added twice. |
| R8 | A stored name the collection lacks, or that the caller cannot see, stays as a warning chip with its raw text until the person changes it. Opening an editor never changes or drops a value. |

### C. The binder

| # | Rule |
|---|---|
| R9 | It opens as a popover anchored to the chip or button; at the compact size class as a sheet. The search box has focus. Below it a tree lists the collection's fields in definition order, the audit fields last. |
| R10 | A to-one reference with `hops` left expands in place. Its first child is the reference itself ("Account (link)") where a reference fits. Below the last hop a reference is a plain field. A reference to the same collection expands too, within `hops`. A target's definition is read when it is first expanded, or when a typed path enters it. |
| R11 | **Search.** Text matches labels and names, ignoring case, in every definition already read; matches below a relationship show their whole path. The first search also reads the direct targets, at most 10, and adds their matches as they arrive. |
| R12 | **Typed paths.** Text whose segments before the last dot name relationships from the root (`account.`) lists that target's fields, filtered by the rest. `Tab` completes the highlighted row: a relationship adds its dot. `Enter` picks a field. An exact path picks without the list being touched. Names, not labels, are typed; both are shown. |
| R13 | A field that does not fit (`types`, `reference`) is shown disabled with the reason ("Needs a picklist"). Such fields sort after the ones that fit during a search. To-many relationships are not listed until §9.2. |
| R14 | **What is offered** comes from definitions served to the caller. A field hidden from the caller, a write-only field, and any field of a collection the caller cannot read are absent, with no hint that they exist. |
| R15 | **Sample values** come from a record the surface already holds: the builder's preview record, the open record or a list's first row. The binder makes no request for one, except a single read of the preview record with `include` when a relationship is expanded. With no record it shows the type alone. |

### D. Formula and format

| # | Rule |
|---|---|
| R16 | **The value object.** A prop with `value: true` takes a string (a name or path, as today) or one of `{"path", "label"?, "format"?}` and `{"formula", "label", "format"?}`. `format` is `value-format.v1`. A formula needs a `label`, since it has no field to take one from. Stored strings stay valid and the binder writes a string when only a path is set. |
| R17 | **Use a formula** and **Format value**, in the binder's footer, open the full editor: the same tree on the left; the field or formula, the format and the result on the right. They show only where the surface stores them. Switching between Field and Formula keeps both drafts until the editor closes. |
| R18 | In a formula, picking a field inserts its name or path at the cursor. Relationships expand where the surface can read them (R41), up to its hops; elsewhere they do not, and the tree says why. A function list, with one line of help each, inserts the function and puts the cursor in its first argument. Typing an identifier completes field, path and function names, as in R12. |
| R19 | A formula is checked by itself 500 ms after typing stops, through `POST /api/formula-checks` as today, with the same authoritative answer; a newer edit cancels an older check. A problem is underlined at its position with the server's message below. The Check button goes. A caller without `CUSTOMIZE_APPLICATION` sees no formula entry at all. |
| R20 | Before a collection is saved there is nothing to check against, so the editor keeps saying so; fields can still be inserted from the draft's fields. |
| R21 | The function list comes from one catalog in kn-protocol (`ui/formula-functions.json`: name, arguments, return type, message key, and where it is available), tested against `core-formula`'s builtins. Functions that a surface cannot run (`LOOKUP`, `DECIDE`, the calendar functions) are left out there. |
| R22 | The format part offers only the kinds that fit the value's type (p8/14 R18), and previews the sample in the user's locale. "Field default" stores no `format`. |

### E. Record blocks

| # | Rule |
|---|---|
| R23 | `kn.record-header` 1.4.0: `titleFields`, `metaFields` and `highlightFields` take R16's values with `hops: 2`. `statusField` and `avatarField` stay own fields; `statusField` declares `types` of the picklists. |
| R24 | `kn.related-record` 1.1.0: `fields` take R16's values with `of: {"target": "field"}` and `hops: 1`. |
| R25 | **Check.** Every hop of a path must be a to-one reference with one fixed target, and the end a field that is not a reference: else `VIEW_FIELD_UNKNOWN` (no such field) or `VIEW_PROP_INVALID` (not a reference, too many hops, ends on a reference), at the entry's pointer. The check's catalog loads each target on the way, as p8/29 R3 does. A formula is compiled against the record's collection as `visibleWhen` is: `VIEW_FORMULA_INVALID` with the diagnostics. `format` is checked by `x-kn-value-format`. |
| R26 | **Read.** The detail's `include` first takes the paths its blocks name, then fills up to the path limit, prefixes counted, with the record's own references as today. The limits are the settings of E7, not constants. A page whose blocks name more paths than `query.include.max-paths` is `VIEW_PROP_INVALID` at the entry that passes it; a limit lowered later drops the entries past it. No other request is made. |
| R27 | **Show.** A related value is formatted by the target field's own display, then by the entry's `format`. An entry whose path crosses an empty reference, an unreadable or deleted target, or a hidden field is dropped, exactly as an empty field is: the page does not say which. |
| R28 | A formula entry is evaluated by the core over the served record and the related records R26 read; its paths count in R26's limit. A `null` result, an error, or a source the caller cannot see drops the entry. It is never sent to the server and is not editable in place. |
| R29 | The core builds the finished rows (label, value, display); web, Apple and the MCP view app draw them with no path or formula logic of their own. A catalog without 1.4.0 keeps drawing strings. |

### F. Surfaces that adopt it

| # | Rule |
|---|---|
| R30 | **View builder:** every prop of R3, `visibleWhen` (which has no control today) and data sources' `select`, `filter` and `sort`. |
| R31 | **Setup editors:** list views (columns, sort, group, filters), record actions' `set` and `values`, metrics, approvals, validation rules, key fields and related lists, through R4. A filter is edited as rows of field, operator and value, no longer as JSON; operators follow the field's type. Where a map's entry may copy a field of the record the action runs on (`{"$record": <field>}`), its schema says so with `x-kn-record-from`, and that field is picked too. Not covered: `seal-rules.allowedFields`, a decision table's `when`, `retention-policies.condition`, `reach-relations.activeWhen` and `legal-holds.condition`, which no editor of this slice shows. |
| R32 | **Formula fields, `applicableWhen`, display rules, validation rules and `visibleWhen`** use D's editor. Its props stay those of `FormulaEditor`, so callers change nothing else. |
| R33 | **Document templates:** the path select becomes the binder with `hops` equal to `query.include.max-depth`, so it offers what the server takes. A table's to-many source stays its own select. The stored paths and the template formats do not change. The form template editor (p6/17) shares the file name, locale and time zone controls, so they become the binder too; its rule conditions read the form's own answers. |
| R34 | **Flows:** a record step's fields and a record trigger's `fields` and `condition` use the binder and the formula editor when the collection is a literal. `$.record.attributes.<field>` is suggested from the trigger's collection (E13). A step's `filter` stays JSON: its operands hold run-state paths (`eq.$`), which rows of values cannot. |
| R35 | **End users:** the list's filter builder and column chooser use the same rows and search, with `hops: 0`, no formula and no stored names shown. The column chooser keeps its checkboxes. |
| R36 | `kn.record-list` columns take `hops: 1`. A related column one relationship away stays sortable, as today: the server sorts a list by a one-hop to-one field with the same access stage as an include (E12). Its path is checked by R25 at save. A stored view with a path that fails is a warning on an existing view and an error on a new one. |

### G. Quality

| # | Rule |
|---|---|
| R37 | **Keyboard and screen readers.** The search box is a `combobox` that controls the tree (`role="tree"`): arrows move, Right and Left expand and collapse, `Enter` picks, `Escape` closes and returns focus to the chip. Each row's name holds its label, type and path; a disabled row says why. The number of matches is announced politely. Reordering works from the row menu without a pointer. |
| R38 | **Size.** The binder and the editor are lazy chunks. Neither joins the static closure of a shared facade or the end-user entry (kn-shell B5). Trees over 200 rows are windowed. No new dependency. |
| R39 | All text is message keys in `blocks.fieldBinder.*`. Field and collection names come from their definitions. |

### H. Related fields in formulas

| # | Rule |
|---|---|
| R40 | **Syntax.** `account.region` is a formula operand: names joined by dots with no spaces. Every name but the last is a to-one reference with one fixed target; the last is a field of the last target. A path that ends on a reference reads its id as text, as a reference does today. Own names, numbers and every stored formula parse as before. |
| R41 | **Where it works.** Formula fields, validation rules, `derive` expressions, a page's calculated values (R16) and `visibleWhen` on a record detail. Everywhere else it is `FORMULA_INVALID` with the diagnostic `RELATED_UNAVAILABLE`: `applicableWhen`, display rules, seal rules, lifecycle guards, approval and flow conditions, decision tables, and `visibleWhen` on a form. Those either must not change when another record does, or have no reader. A document template's conditions are `{path, op, value}` leaves, not formulas: they follow the template's includes, as before. |
| R42 | **No way round R41.** A surface that refuses paths also refuses a formula field that reads one, directly or through other formula fields. Adding a path to a formula field that such a surface already reads is refused at the formula, naming the reader. |
| R43 | **Check at save.** `FORMULA_INVALID` with a position and one of: `UNKNOWN_FIELD` (also for a name or target the author cannot read, so it is not confirmed; a collection this same write creates is the author's to read); `RELATED_REFERENCE` (not a to-one reference with one fixed target; for a `MONEY` field the message names `AMOUNT()`); `RELATED_FIELD` (the end is itself a formula field); `PROTECTED_FIELD` (encrypted); `RELATED_LIMIT` (R44). `PRIORVALUE` and `ISCHANGED` take own fields only. The type is the target field's, always nullable. |
| R44 | **Limits** are settings: `formulas.related.max-depth` (2 relationships, at most 3), `formulas.related.max-paths` (10 distinct relationship paths, prefixes counted, across one collection's formula fields and, separately, its validation rules) and `formulas.related.timeout-ms` (2000). Lowering one breaks no stored formula. |
| R45 | **Reads.** The engine still reads nothing. The caller of the engine reads first: one statement per relationship path for a whole page of records, never one per record, in the same transaction, and only for formula fields the response serves. Rows the response already includes are reused. A write reads each path once. Past the timeout the formula is `null` with the error `RELATED_TIMEOUT`; a validation rule answers `422 VALIDATION_RULE_ERROR`. |
| R46 | **Who may see a formula field.** E15's walk now crosses the relationship: a caller who cannot read the target collection, or any field on a path, does not get the formula field, its definition's expression or its error. It is decided from the definition, so the field's presence never depends on a record. |
| R47 | **Which rows.** Targets are read with the caller's own row access, the decision `GET /api/{target}/{id}` would make. If a target row is outside it, the formula field is `null` with `meta.formulaErrors` `RELATED_NOT_READABLE`, even if the branch that reads it would not have run. The caller already sees that the reference is set. An empty reference makes the path `null` with no error; deleting a target clears the reference (p1/07 R16), so it then reads as empty. |
| R48 | **Validation rules.** Judged on the merged record with the references it will hold. For a writer who may not read a rule's target collection or field, the write is closed as p2/26 closes it for a hidden field. If the target row is outside the writer's access, the write is `403 FORBIDDEN` with `meta.reason` `ruleSourceHidden`, as p8/16 R14 does for a derivation (Q2). A platform writer reads as the platform. |
| R49 | **`derive`.** A path in the expression behaves as a named lookup of p8/16 (R8, R12–R15, R18, R19), with R44's depth. Setting its first reference counts as supplying a source. Named `lookups` stay valid, and the editor writes paths. A lookup's target may not be a formula field that reads a path. |
| R50 | **When it changes.** A formula field is current at each read. A change to the related record changes no stored value, judges no rule again and sends no realtime event for the records that point at it. The editor says this beside a path in a validation rule or `derive`. |
| R51 | **Keeping it valid.** A reference or target field that a path reads cannot be deleted, deactivated or renamed (`409 IN_USE`), and a change to its type or target must leave every formula valid. Compiled plans are held by the version of the collection and of each target, as `derive` plans are. A config plan with both collections is judged on its end state. |
| R52 | **Clients.** The engine is one build, native and WASM, so all agree on the syntax. A form does not run a validation rule that reads a path; the server decides, as for `LOOKUP`. A `derive` preview reads the target as p8/16 R19 does. Filters, sorts and groups on a formula field stay refused. |
| R53 | **Checking a draft.** `POST /api/formula-checks` accepts paths. A new optional attribute `usedBy` names the surface (one of R41's; default a formula field), so a draft gets that surface's answer, `RELATED_UNAVAILABLE` included. `values` may hold sample values keyed by path (`"account.region"`), which the editor fills from the preview record. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | `x-kn-field` in the props dialect (R1). | yes | An editor cannot offer fields for a prop that looks like any string (E2). |
| C2 | The value object in record blocks (R16). | yes | A label or a format per placement, and a calculated value, without a stored formula field. |
| C3 | Header and card read through to-one references (R23, R24). | yes | "Account › Region" on an opportunity without copying data. |
| C4 | Formulas check themselves; no Check button (R19). | yes | One step less, and problems show where they are. |
| C5 | Related list columns are checked at save (R36). They stay sortable. | yes | A wrong path showed nothing. |
| C6 | A formula can read through a relationship (§2 H). Amends p2/16 (formulas are record-local) and `p2/24-field-security-contract.md` §5.1 (closure never crosses a collection). | yes | "Account › Region" in a calculation without a copied field that goes stale. |

## 4. Not ported

Nothing. No job of an editor in §0 is removed: a value the binder does not understand stays editable as raw text (R8).

## 5. Decisions

Craig accepted every recommendation on 2026-12-28.

- **Q1. How deep may a formula go?** *2 relationships* (`account.owner.region`), the same as a page, as a setting. Every level is one more
  read for each list page that shows the field.
- **Q2. A validation rule reads an account the person saving may not open. What then?** *Refuse the save* (R48): judging the rule would tell
  them something about that account, and a derived value already works this way. The cost is that someone who may edit an opportunity but not see its
  account cannot save it while such a rule stands. The alternative judges the rule anyway and accepts that small leak.
- **Q3. How many hops on a record page?** *2* (`Opportunity › Account › Owner › Name`). Three is the server's limit, but one page's
  blocks share 10 paths.
- **Q4. Calculated values placed on a page (R16 `formula`).** They exist only on that page: no filter, export, API or agent reads them.
  *Yes*, with the editor saying so and offering a formula field when the value is needed elsewhere.
- **Q5. Do end users get related fields in filters?** Only once the server can filter by them (§9.1). *Left out here.*

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, C1 | `component-contract.test.mjs › x-kn-field members`; `field-binder/scope.test.ts › record, prop and target scopes; unresolved keeps the value` | kn-protocol; `@kn/blocks` |
| R3, R5 | `core_views::record::tests::every_checked_field_prop_is_annotated`; `descriptors.test.ts › hops only where a path is read` | unit |
| R4 | `JsonSchemaForm.test.tsx › a fields reference lists its own collection only` | `@kn/blocks` |
| R6–R8 | `field-binder/FieldBinder.test.tsx › chip, list rows, limit, duplicate, unknown name kept` | `@kn/blocks` |
| R9–R13 | `field-binder/model.test.ts › rows, hops, search, typed paths, completion, reasons`; `FieldBinder.test.tsx › reads a target once, on expand` | `@kn/blocks` |
| R14 | `acceptance/ui-runtime/tests/field-binder.spec.ts › a hidden field and an unreadable collection are not offered` | Kelta Next suite |
| R15 | `FieldBinder.test.tsx › no sample request without a record; one with include` | `@kn/blocks` |
| R16, R25, C2 | `core_views::tests::value_objects_and_paths_are_checked`; `core_authz::views::tests::path_targets_are_loaded`; corpus cases `field path *`, mirrored by `corpus.test.ts` | unit |
| R17–R20, R22, C4 | `formula/FormulaEditor.test.tsx › inserts, completes, checks after a pause, cancels, unsaved collection`; `field-binder/ValueEditor.test.tsx › drafts kept, formats by type` | `@kn/blocks` |
| R21 | `core_formula::tests::function_catalog_matches_builtins` | unit |
| R23, R24, R27–R29, C3 | `kn-ui-core` `models/record_values/tests.rs › related_and_formula_entries, nested_fields, what_cannot_be_read_is_not_there`; fixtures `kn.record-header.paths.json`, `kn.related-record.paths.json` on Rust, WASM and Apple | unit, conformance |
| R26 | `models/record_values/tests.rs › include_takes_block_paths_first`; `core_views::tests::too_many_paths_are_refused` | unit |
| R27, R28 | `field-binder.spec.ts › empty, unreadable and hidden sources all drop the entry` | Kelta Next suite |
| R30 | `field-binder.spec.ts › the builder puts Account › Region in the header and publishes` | Kelta Next suite |
| R31, R32, R34 | `JsonSchemaForm.test.tsx › x-kn-record-from lets a field-map entry read a field of the record`; the row below | `@kn/blocks` |
| R31–R34 | `field-binder.spec.ts › list view, validation rule, document template and record trigger save what was picked`; `flows/paths.test.ts › record attributes` | Kelta Next suite; kn-shell |
| R35 | `FilterBuilder.test.tsx`, `ColumnChooser.test.tsx › search and labels` | `@kn/blocks` |
| R36, C5 | `models/record_values/tests.rs › related_column_sorts` (written first; it refuted E12); `core_views::tests::list_paths_are_checked` | unit |
| R37 | `FieldBinder.test.tsx › keyboard`; axe over the binder's stories, `tests/browser/field-binder.spec.ts` | `@kn/blocks`, browser |
| R38 | kn-shell's bundle budgets; `tests/browser/field-binder.spec.ts › loads on first open` | build, browser |
| R39 | `messages.test.ts` | `@kn/blocks` |

R19's permission rule: `FormulaEditor.test.tsx › no entry without CUSTOMIZE_APPLICATION`.

R18: `ValueEditor.test.tsx › paths expand only where the surface reads them`.

| Rule (§2 H) | Test | Where |
|---|---|---|
| R40, R52 | `core_formula::tests::paths_parse_and_old_formulas_are_unchanged`; shared vectors `related.*` on native, WASM and `@kn/formula` | unit, vectors |
| R41, R42 | `core_metadata::formulas::reference_tests::{refusing_surfaces, no_path_through_a_formula_field}`; `records_it::related_formulas::adding_a_path_names_the_reader`; corpus case `visibleWhen path on a form` | unit |
| R43, R53 | `acceptance/api/tests/formulas/related.spec.ts › diagnostics at save and in a check`, `› a new collection saves a formula over its own new reference`; `core_metadata::related::tests` (an unreadable target reads as unknown) | Kelta Next suite; unit |
| R44, R45 | `records_it::related_formulas::{one_statement_per_path, only_served_fields, included_rows_reused, limits, timeout}` | kn-core DB test |
| R46 | `core_authz::field_access::tests::closure_crosses_a_path`; `authz_it::owner_guest::a_hidden_source_takes_the_formula_away`; `related.spec.ts › a hidden target field removes the formula, its expression and its error` | unit; Kelta Next suite |
| R47 | `authz_it::owner_guest::a_formula_reads_only_rows_the_caller_may`; `related.spec.ts › an unreadable target answers one error, an unused branch included; an empty reference and a deleted target are null` | DB test; Kelta Next suite |
| R48 | `authz_it::owner_guest::a_rule_over_an_unreadable_row_refuses_the_write`; `related.spec.ts › a rule judges the new reference`, `› a rule over a record the writer cannot open refuses the write`, `› a rule over a hidden field closes the write` | DB test; Kelta Next suite |
| R49, R50 | `records_it::derived_values::a_path_is_a_lookup`; `related.spec.ts › a related change shows on the next read and changes nothing stored` | DB test; Kelta Next suite |
| R51 | `related.spec.ts › the target field cannot be deleted while a formula reads it`, `› one plan changes both collections` | Kelta Next suite |
| C6 | `authz_it::delegated::a_delegated_formula_needs_the_target_on_both_sides`, `authz_it::owner_guest::a_guest_gets_no_formula_over_a_closed_collection` | DB test |

## 7. Contracts touched

`kn-protocol`: `schemas/ui/component.v1` (`x-kn-field`), `x-kn-record-from` on a config schema's `field-map`, a new `schemas/ui/field-value.v1` (R16), `ui/formula-functions.json`,
`schemas/core/formula-check.v1` (R53), the formula vectors, `errors.yaml` (the diagnostics of R41–R47 and `ruleSourceHidden`; no new error code),
`schemas/ui/view-corpus.v1.json`, render fixtures, the generated catalogs. Component versions: `kn.record-header` 1.4.0, `kn.related-record`
1.1.0, a minor of `kn.record-list`. New code-only component `kn.field-binder` 1.0.0. Three settings (R44). No OpenAPI path, event type or table.

## 8. Docs to update

`kn-sdk-web/CLAUDE.md` (the binder, `x-kn-field`), `kn-shell/.claude/docs/bundles.md`, `kn-core/docs/` (view checks, formulas, authorization), p2/16 and the p2/24 contract (C6), `kn-ui-core/CLAUDE.md`, the
module author's guide `docs/authoring/module-views.md` (annotating a prop), the three inventory rows, the p8 README row, this status line.

**Build order inside the one PR:** contract and annotations; the binder with its model tests; the inspector and setup editors; the core's paths and
values; formulas (§2 H: engine, save checks, field access, reads, rules, `derive`) with their security tests; documents, flows and end-user lists; acceptance. The core WASM and the MCP view bundle are rebuilt once, at the end.

## 9. Later slices

1. **Related fields in filters and sorts.** The list grammar takes a to-one path as an `EXISTS` with the target's own read scope and field security,
   so a filter cannot reveal a value the caller may not read. A security slice.
2. **To-many summaries.** `Quotes` offers count, sum, minimum, maximum and latest, read through `_aggregate`, never one row picked silently.
3. **The form template editor's own selects** (p6/17: a prefill, a write's source and target, the signer). Each has a rule of its own on what it
   offers (no encrypted source for a write, only paths that end in a user for the signer), so the binder first needs an option filter.
