# P8.24 — Conditional record-page blocks (layout rules as data)

> **Status:** 🟡 Built in this PR (2026-12-21). Q1–Q6 accepted by the user (§5). Claims and file references were checked against kn-dev `main` at `e647f6185`; where the code differed, the rule below says so. The acceptance cases (§6) were written and typechecked but have not run against a stack (CI only counts them; a gate runs them). Builds on [p8/23](23-record-page-work-surface.md) (its R14 `visibleWhen` evaluator, R1 `relatedLists`) and
> [p8/13](13-conditional-fields.md) (the field-level job). Touches a security path: `kn-core/crates/core-authz/` (the view catalog's field facts).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (`view.v1`, `view-corpus`, `view-validation.v1`, `related-lists.v1`, `collection-schema.v1`, `errors.yaml`, fixtures),
> `kn-core/` (`core-views` admission, `core-authz` field facts, collection-save check), `kn-ui-core/` (evaluation, the default record page),
> `kn-sdk-web/` (`@kn/blocks` check mirror, docs; no descriptor change), `kn-mcp/` (the same field facts, one docs paragraph),
> `acceptance/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta`'s client-only layout rules (`VisibilityRuleEditor.tsx:123`, `KC/LayoutRenderer/visibilityRule.ts:15`,
> as p2/34 §4 records them): they stored a field id and read `record[name]`, so they never saw a value. Not copied (CLAUDE.md rule 2,
> "same jobs, best design"). **Source first checked:** kn-dev `main` at `b4af91a6f`.

## 0. Why

[p8/23](23-record-page-work-surface.md) makes the generic record page a work surface. A work surface changes with the work: a
"Coverage" section shows when a shift is `Open`, a "Payroll" card when the status is `Approved`, a "Resolve" button when a flag
is set. Today the only conditional controls on a record page are these, and none does the job:

| # | What exists | Limit (code) |
|---|---|---|
| O1 | A node's `visible`: a boolean or a binding, strict `true` mounts (`controller.rs:2345` `visibility`, p2/29 R11). | A binding reads route, state, message or a **control** source; the record is not one of them, so a rule on the record needs a declared `record` control source, an extra read and a typed `$source` path per field (p2/29 → Control reads; `VIEW_VISIBILITY_SOURCE_MODE` refuses a consumer source). Unused by any default page. |
| O2 | A field's `applicableWhen` (p8/13): a BOOLEAN formula on the record, enforced by the server; the detail hides a blank non-applying field, the form does not draw it (`record_form.rs:1109` `condition_of`, `not_applying`). | Field only. It says whether a *value belongs on the record*, not whether a *block is useful now*. A section, related list, card or button cannot use it. |
| O3 | p8/23 R14: `ui-record-actions.visibleWhen`, a BOOLEAN formula evaluated by `kn-ui-core`. | Actions only. |
| O4 | p2/34 R5: a section with no visible child is no tab (`record_page.rs:165` `section_shows`). | Only follows what the children decide. |
| O5 | The inventory row `core.ui-meta.layout-rules` is `later` and "waits for p2/34 Q2's `$form` binding" (`inventory/features.yaml:3320`). | The wait is the wrong shape: a `$form` binding would widen p2/29's closed binding set (p2/34 §4) for one use. A node member with a closed context does the job without it (R2, §5 Q1). |

So the missing piece is one generic member: **`visibleWhen`, a BOOLEAN formula over the enclosing record**, on any block of a record
page or form. The evaluator is p8/23 R14's and p8/13's; this slice adds the member, its admission, its composition rules and the one
place the default page can carry it. Nothing in it names a tenant, a status value or a collection (rule 0).

## 1. Scope

Inventory rows: `core.ui-meta.layout-rules` (from `later` to built, replaced by this slice's design; the field-level job stays
`core.metadata.conditional-fields`), and the `shell.record-pages` row p8/23 already extends.

A view author, or a collection's `relatedLists` entry, gives a block a condition on the record. The core evaluates it on the record as
read (a detail) or on its live values (a form) and draws the block only when it holds, on web, Apple and the MCP view app alike. No
server enforcement: hiding is presentation (p2/34 R7). One PR (memory: land a slice as one PR). Gate suites moved: `ui-runtime`
`record-pages` (new cases); `core-views` corpus.

Out of scope, with where it goes: conditional read-only or required on a block (a field's `applicableWhen`, p8/13; a validation rule);
a condition on the caller's profile or permission (R14); dynamic pages per record type (`later`, p2/34 §4); a condition that reads other
records (a ROLLUP field already summarises them: `openShifts > 0`).

## 2. Behavior to keep

Kept: p2/29 R11 (`visible` strictly true mounts, a hidden subtree starts no consumer source or side effect), p2/34 R5 (a section with
no visible child is no tab), R7 (layout never widens access), p8/13 R17–R20, p8/23 R14. A view with no `visibleWhen` renders exactly as
today.

### A. The member

| # | Rule |
|---|---|
| R1 | A component node gains the optional member `visibleWhen`: a non-empty string, a BOOLEAN formula (p2/16 grammar). It is a node member beside `visible`, not a prop of any component. `view.v1` `$defs/node` declares it; `core-views` `check_component`'s member list (`definition.rs:1022`) accepts it. A text node refuses it (its own list, `definition.rs:1007`; wrap the text in a section). |
| R2 | **The formula's context is closed:** the field names of the collection of the nearest enclosing `kn.record-detail` or `kn.record-form`, typed from the collection (`record_form::formula_schema`). No `$state`, `$route`, `$source`, `$user` or message, no other collection, no function beyond p2/16's. `core_formula::Limits` bound it. |
| R3 | Scope, at publish and on an assigned view: `visibleWhen` is refused (`meta.diagnostic` `VIEW_WHEN_SCOPE`, at the member's pointer) on a node outside every `kn.record-detail` and `kn.record-form`, and under a block whose `collection` is a binding (it has no fields to check until it renders, `record.rs` header). |
| R4 | The formula compiles against the block's collection with return type BOOLEAN. A parse error, a non-BOOLEAN result or an unknown field answers `422 VIEW_INVALID`, `meta.diagnostic` `VIEW_WHEN_INVALID`, with p2/16's `meta.diagnostics` and the pointer `…/visibleWhen`. A formula reading an encrypted or protected field is refused with the diagnostic `PROTECTED_FIELD`, as p8/13 R2. The check lives in `core-views/src/record.rs` (the rules that need the collection), runs at `plan_config` (p8/17 R11: it is part of the `ui-views` `ViewDefinition` hook). `kn-ui-core` admits with `core-views` itself (there is no separate `check.rs` mirror); its catalog knows no fields, so formula and required-field checks are the server's. `@kn/blocks` `check.ts` mirrors the structure and scope (R1, R3) only. |
| R5 | A node's two conditions compose by AND: it draws only when `visible` and `visibleWhen` are both strictly true. A `visible` that is false is not followed by evaluating `visibleWhen`. |
| R6 | Where a node may sit: any component node at any depth in any slot of the two record blocks: `kn.record-section`, `kn.record-field`, `kn.record-control`, `kn.related-list`, `kn.card`, `kn.stat`, `kn.action-button`, `kn.button`, `kn.timeline`, `kn.record-header`, a `kn.tab`'s content. No descriptor lists them: it is a node member (§7). |

### B. Evaluation

| # | Rule |
|---|---|
| R7 | **On a detail** the formula runs on the record the block read (`record_detail::record_ref`), in the collection's `formulaTimeZone` (UTC when the served schema has none, as the core's other formulas do) at `Env.now`, by `core_formula` through one function shared with p8/23 R14 (`kn-ui-core` `record_when::holds`). Compiled once per view and formula (the controller's `formulas` cache, `controller.rs:315`). |
| R8 | **On a form** it runs on the form's live values, the same record p8/13 R17 evaluates (`record_form::rule_values`), after every change. A field a user clears or sets flips the block in the same frame. |
| R9 | **Fail closed.** A result that is not strict `true` hides the node: false, null, non-BOOLEAN, an evaluation error (division by zero), a field read as missing. An error also leaves the node-local diagnostic `VIEW_VISIBILITY_FAILED`, as a failed `visible` does (`kn-protocol/ui/conformance/render/visibility/flips.json`), so a broken rule is findable and does not blank the page. |
| R10 | **No record, no block.** Until the record is read, or when it fails to read, a node with `visibleWhen` is hidden, not drawn as chrome. The detail's own loading and error states cover the page. |
| R11 | A hidden node starts no read: a hidden `kn.related-list` sends no child query, a hidden `kn.stat` or `kn.chart` no `_aggregate` (p2/29 R11). The visible count of a hidden tab is not fetched. |
| R12 | The formula is evaluated again whenever the record changes: an inline edit, a save, a p8/23 record action's re-read (R18), a realtime event the page follows. A block appears or goes without a reload. Collapse state of a section is kept by node id (p2/34 R5), so a block that returns keeps the user's choice. |
| R13 | **Field security.** A field the caller may not read is absent from the record as served, so it reads as missing and a formula that needs it fails closed (R9). Hiding never widens access and showing never reveals a field: a shown section still draws only fields the caller may read (p2/34 R7), and a hidden one's fields stay readable through the API. A condition therefore cannot show a hidden value to a caller who may not read it. |
| R14 | **The caller's profile or permission is not in the context.** `Env` carries no profile (`controller.rs:34`, verified) and the core must not guess one. A page that differs by profile is a `detail.page` assignment with a `profile` (p2/34 R17); an action or related list that differs by profile takes `profile` (p8/23 R11) or is left to the block's own permission checks. A condition about the record's own owner or org node can read the record's field. |

### C. Tabs, sections, forms

| # | Rule |
|---|---|
| R15 | A node hidden by `visibleWhen` counts as hidden in p2/34 R5's `section_shows`/`any_shows`: a section whose children are all hidden shows nothing and is no tab; a group with no shown tab is not drawn. `record_page::child_of` takes the member into the same decision as `visible`, so no second path decides (`record_page.rs:61`). |
| R16 | When the selected tab is hidden by a change, or `?tab=<name>` names a hidden tab, the page selects the first shown tab with no error and no 404, as `kn.tabs` does for a hidden `visible` tab (`layout.rs:40` selection falls through to `visible.first()`). A `kn.record-detail` with no shown tab draws no tab bar (p8/23 R4). |
| R17 | **A form must still save.** On a `kn.record-form`, a field that is `required`, has no `default` and no `applicableWhen`, placed under a node with `visibleWhen`, is refused at publish: `VIEW_WHEN_REQUIRED_HIDDEN`. (`VIEW_FORM_REQUIRED_FIELD_MISSING` already makes a required field placeable, p2/34 R11; this keeps it reachable.) "Required when X" is the field's `applicableWhen` (p8/13), which the server enforces. |
| R18 | Hidden is presentation only on a form: a hidden control keeps its value, a dirty value is still sent on save, and the client checks skip it as they skip a `notApplicable` field (p8/13 R19). Nothing is cleared. The server's rules decide. |

### D. The default page

| # | Rule |
|---|---|
| R19 | Each p8/23 `relatedLists` entry gains an optional `visibleWhen` (a BOOLEAN formula on the parent collection, same rules as R2–R4, compiled at the collection save: `relatedListWhenInvalid`, pointer `/data/attributes/relatedLists/<n>/visibleWhen`). `record_view::default_record_view` copies it onto that list's tab section node, so the generated page shows the tab only when it holds. The tab's badge is not fetched while hidden (R11). |
| R20 | A collection declares no other rule for the generated page: no `sectionRules`, no per-field group rules. The generated page's Details section is the field list and the fields' own `applicableWhen` already hides non-applying ones (p8/13 R20). A collection that needs a conditional section, card or button writes a `detail.page` view (the builder offers "start from the default page", p2/34 §7), or p8/23's `ui-record-actions` for buttons. |
| R21 | The builder's "start from the default page" (`UiCore::default_record_view`) keeps `visibleWhen` copied by R19, so the author starts from the page the user saw. |

### E. Surfaces and authoring

| # | Rule |
|---|---|
| R22 | **Parity.** The core decides; the render tree omits a hidden node (as for `visible`), so no renderer reads `visibleWhen`: no web, Apple or MCP renderer code changes, and `kn.record-section` and the others keep their fixtures. A read-only session (the MCP view app, p8/10 R14) evaluates the same: `read_only` guards writes, not reads. |
| R23 | **An older core refuses the view.** A core that does not know `visibleWhen` fails admission on the unknown member (`definition.rs:1022`'s `INVALID`), so a renderer that lags never draws a section the rule hid; a `detail.page` falls back to the default page (p2/34 R12). `schemaVersion` stays 1: the member is optional and a view without it is unchanged. |
| R24 | **Authoring.** `describe_config_type ui-views` shows the member (it reads `view.v1`, p8/17 R1); `plan_config` and `apply_config` give R4's diagnostics at their pointers; `kn-mcp/docs/agents/views.md`'s visibility section names `visibleWhen` with an example that `views_doc_examples_check` validates (p8/17 R6). The view builder (p2/35) edits it from the node's schema with the shared formula editor (`kn.formula-editor`) over the block's fields, with `POST /api/formula-checks`; it adds no bespoke page. |
| R25 | The setup collection editor (p2/19, generated) edits R19's member from the schema. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | A node member, not a `$form` binding. | yes | p2/34 Q2 and p8/13 §4 saw only a binding. A binding widens p2/29's closed language; a member whose context is one record is the smaller change. `$form` never ships. |
| C2 | Fails closed, unlike p8/13's `applicableWhen`. | yes | `applicableWhen` fails open because the server decides next. A layout rule has no server check, p2/29 R11 and p8/23 R14 already fail closed, and a hidden block loses no data (R13, R18). |
| C3 | The rule is evaluated on the record, never on ids. | yes | The reference rules read `record[name]` on a stored id and never saw a value (p2/34 §4). |
| C4 | `core.ui-meta.layout-rules` is built as `visibleWhen`; the table `layout_rule` and the system collection `layout-rules` are not created. | no | Rule 1: the rule is a view member. 1 tenant, 1 rule: a tenant's rule is re-expressed in its migration (Phase 7), not carried as rows. |
| C5 | p2/34 Q2 and §4 "Live visibility rules on a form" are lifted as stated here. | yes | See C1, R8. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A `$form` binding | Replaced by R2/R8. | C1. |
| Rules on the caller's profile or permission inside a formula | Profile pages are assignments (R14); a block's own permission checks stay. | `Env` has no profile (`controller.rs:34`); p2/34 R17. |
| A rule on a text node | Wrap it in a section. | `definition.rs:1007` text members. |
| Collection-declared section or field-group rules on the generated page | A second layout language; R20. | Q3. |
| Conditional required/read-only on a block | A field's `applicableWhen` and validation rules own it. | p8/13 §4. |
| Record types | `later`. | p2/34 §4. |

## 5. Decisions needed

**Decided 2026-12-21:** the user accepted the recommendation of every question, Q1–Q6.

Extractor's recommendation first; each can be overturned without changing the rest.

- **Q1. A node member, not a binding (C1).** Recommend yes. A binding would add `$record`/`$form` to the five tags of p2/29 and to
  `binding.rs`'s closed list in every validator, mirror and renderer; the member adds none. Cost: p2/29's "Visibility is a separate
  boolean-or-binding node member" gets a sibling, so p2/29 and p2/34 are amended in this PR.
- **Q2. Name.** Recommend `visibleWhen`, as p8/23 R14 and the p8/13 rule table already say. `field-definitions.visibleWhen` (p10/11,
  `defined-values`) is a structured `{field, values}` condition of another type; the two never share a place. Alternative `showWhen`
  avoids the clash at the cost of a second name for one idea.
- **Q3. Rules on the default page without a view.** Recommend **no**, except R19's `relatedLists[].visibleWhen`: a related list's tab is
  the block users most want conditional ("Coverage" when open), and the default page already has an entry to put it on. Sections and
  field groups need a layout, which is what a view is. Yes would mean a collection-level rule list with a layout key, a second
  language beside `view.v1`.
- **Q4. Fail closed (C2).** Recommend closed everywhere, with the diagnostic (R9). Alternative: open on a form (draw everything on an
  error). Rejected: it makes the form differ from the page for the same formula.
- **Q5. Refuse a required field under a hidden form node (R17).** Recommend refuse. Alternative: allow and let the server answer
  `nullable`; the user then sees an error on a field they cannot see.
- **Q6. Profile in the context (R14).** Recommend not now. It needs the profile in the core's `Env` and the manifest; the manifest
  already resolves profile pages and actions server-side, which covers the known jobs.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R3 | `core-views::tests::visible_when_scope_and_text_node` (corpus cases `visible-when-*` in `kn-protocol/schemas/ui/view-corpus.v1.json`) | kn-core unit |
| R2, R4 | `core-views::record::tests::visible_when_compiles_against_the_collection` (unknown field, non-BOOLEAN, protected field, bound collection) | kn-core unit |
| R4 | `kn-ui-core admission::tests::mirrors_visible_when_corpus`; `@kn/blocks` `check.test.ts`, `corpus.test.ts` | kn-ui-core, kn-sdk-web unit |
| R5, R9, R10 | `kn-ui-core models::record_when::tests::{visible_when_and_visible_both_strict, visible_when_fails_closed, visible_when_waits_for_the_record}`; fixture `render/visibility/visible-when.json` | unit, conformance |
| R6 | fixture `render/models/kn.record-detail.visible-when.json` | conformance |
| R7 | `kn-ui-core models::record_when::tests::{zone, now, shared_with_actions}` | unit |
| R8, R18 | `record_form::tests::{visible_when_follows_live_values, visible_when_keeps_hidden_values}`, fixture `render/models/kn.record-form.visible-when.json` | unit, conformance |
| R11 | `acceptance/ui-runtime/tests/record-pages.spec.ts › a hidden related list and stat send no request` | Kelta Next suite |
| R12 | `… record-pages.spec.ts › a conditional section follows inline edit and a record action` | Kelta Next suite |
| R13 | `… record-pages.spec.ts › a condition on a field the caller cannot read hides the block and shows nothing`; `record_when::tests::a_field_the_caller_may_not_read_fails_closed` | suite, unit |
| R14, Q6 | `record_when::tests::context_has_only_the_record_fields` | unit |
| R15, R16 | `record_when::tests::{hidden_section_is_no_tab, a_default_list_follows_its_condition}`; fixture `render/models/kn.record-detail.visible-when-tabs.json` (the selected tab hides) | unit, conformance |
| R17 | `core-views::record::tests::required_field_under_a_hidden_form_node_is_refused` | kn-core unit |
| R19, R21 | `acceptance/api/tests/metadata/related-lists.spec.ts › visibleWhen compiles, the default page carries it`; `record_view::tests::related_tab_copies_visible_when` | suite, unit |
| R20 | `related-lists.spec.ts › no section rules on a collection` | suite |
| R22 | the fixtures above replayed by `tests/render_fixtures.rs`, `@kn/ui-core` `conformance.test.ts` and kn-apple's fixture replay | conformance |
| R23 | `core-views::tests::unknown_node_member_is_refused` | kn-core unit |
| R24 | `kn-mcp resources::tests::views_doc_examples_check`; `acceptance/api/tests/config/plan-checks.spec.ts › a bad visibleWhen is a plan problem at its pointer` | kn-mcp unit, suite |
| R25 | covered by `related-lists.spec.ts` | suite |
| C1–C5 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: `schemas/ui/view.v1.schema.json` (`$defs/node` member `visibleWhen`, a `$defs/when` string with the closed-context
description), `schemas/ui/view-corpus.v1.json` (cases), `schemas/metadata/related-lists.v1.schema.json` and
`collection-schema.v1` (p8/23's `relatedLists` entry gains `visibleWhen`), `schemas/ui/view-validation.v1.schema.json` (the diagnostic codes), fixtures under `ui/conformance/render/` and
`render/visibility/`. **Component descriptors: none changes, no `version` bump (K8).** `visibleWhen` is a node member, so no
descriptor's `propsSchema`, `events`, `slots`, `placements` or `testIds` change; `pnpm run catalog:versions` is the check and should
report nothing. Render-model schemas are unchanged because a hidden node is absent. The three view codes
(`VIEW_WHEN_SCOPE`, `VIEW_WHEN_INVALID`, `VIEW_WHEN_REQUIRED_HIDDEN`) are `meta.diagnostic` values of `VIEW_INVALID`, as p2/34 §8 does
for record blocks; `errors.yaml` gains only `relatedListWhenInvalid`, a field code like p8/23 R2's.

## 8. Docs to update

`kn-ui-core/CLAUDE.md` (record-page conditions, `record_when`), `kn-sdk-web/CLAUDE.md` (check mirror; no descriptor change),
`kn-core/crates/core-views` docs, `kn-mcp/docs/agents/views.md` (R24), `specs/p2/29` (visibility paragraph: the sibling member),
`specs/p2/34` (§4 and Q2: lifted by this slice), `specs/p8/13` (§4: layout rules now p8/24), `specs/p8/23` (R14 shares the evaluator,
R1 entry gains `visibleWhen`), `specs/p8/README.md` (row 24), `inventory/features.yaml` (`core.ui-meta.layout-rules`: decision, status
and notes), this status line.

## 9. Evidence not verified

Checked at build (2026-12-21):

- The node member is descriptor-independent: `kn.record-header`, `kn.card` and the rest take it with no descriptor change.
- The detail's tab selection falls back to Details when the selected tab hides (the R16 fixture).

Still not verified:

- Whether a `detail.tab` / `detail.rail` slot's view target receives the record block context (p2/34 C10). R6 covers blocks inside a
  `kn.record-detail`, not a slot's own view.
- R24's builder claim and R25: the view builder's inspector (p2/35) and the generated collection editor were not opened on a running
  app; no bespoke page was added for either.
- The `ui-runtime` and `api` cases of §6 have not run: CI lists and counts them, and a gate or a local stack runs them.
