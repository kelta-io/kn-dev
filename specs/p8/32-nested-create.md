# P8.32 — Nested create (security): a parent and its lines saved in one request

> **Status:** ⚪ Draft (2026-12-20). Slice H of p8/23 §9. Written by an extractor session from a read of the code (§0); not yet reviewed.
> **Security slice (expected):** `kn-apple/` draws the lines in the form, `@kn/ui-core`'s `src/host/` supplies the idempotency seed (R17) and the
> MCP view app's catalog regenerates with the descriptor changes; all are listed paths (`.github/security-paths.yaml`), so the PR waits for
> Craig's review (rule 10). **No server write path changes**: `POST /api/operations` (p10/02) is used as built. The reviewer bot reviews this spec.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (render models, collection definition, core inputs, fixtures), `kn-core/`
> (`core-views` checks, the `relatedLists` member, one setting's exposure), `kn-ui-core/` (draft grid, submit), `kn-sdk-web/`, `kn-apple/`,
> `acceptance/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** none needed. **Source checked:** kn-dev `origin/main` at `3113aae0e`.

"Spec pN/NN" names another slice and its terms are used as defined there.

## 0. Why

The job: enter an order with its lines as one form and save once, so no half-order ever exists. p8/23 §9 row H.

| # | What exists | Evidence |
|---|---|---|
| F1 | The line grid saves a line only after the parent exists, one `POST` per row. | p8/15 R16; `kn-ui-core/crates/kn-ui-core/src/models/line_grid.rs` `save_row` (970) |
| F2 | A related list cannot be in a create form: views refuse it outside a `kn.record-detail`. | `kn-core/crates/core-views/src/record.rs` `placement` (410), `VIEW_COMPONENT_PLACEMENT` (p8/11 R2) |
| F3 | A record form saves one `POST /api/{collection}`. | `models/record_form.rs` `submit` (1847) |
| F4 | `POST /api/operations` runs `add`s in one transaction, `lid` links a later operation to an earlier add, every failed operation is reported with its pointer, nothing is written on any failure, and `Idempotency-Key` makes a retry return the first answer. Built 🟡; its black-box cases have not run on a stack. | p10/02 R4, R12, R13, R17 and *Built*; `kn-protocol/openapi/core/operations.yaml`; `kn-core/crates/core-api/src/atomic.rs` |
| F5 | The core's "UUID" for idempotency keys is a counter that starts again with each core instance, so two page loads send the same key. | `kn-ui-core/crates/kn-ui-core/src/io.rs` `uuid` (267); spec p2/46 C7 |
| F6 | No client sends the atomic media type yet. The core's egress already allows a `Content-Type` header; the Apple host keeps a supplied one. | p10/02 *Built*; `egress/mod.rs` `HEADERS`; `kn-apple/Sources/KeltaKit/Core/CoreHost.swift:112` |

F5 matters here: with a repeating key, a second, identical order made after a reload would answer with the first order's result and create
nothing (p10/02 R17). This slice must not reuse that generator for the atomic key.

**Contrast with bulk jobs (p6/09).** A bulk job is best effort per row by design (p10/02 R28). Lines of one order are one fact: all or none.

## 1. Scope

Inventory rows: none change status. `shell.related-list-editing` and `core.query.atomic-operations` (p10/02) gain their first UI consumer.

A `kn.related-list` placed inside a create form is a **draft grid**: rows live in the form, nothing is read or written until Save. Save sends
the parent and all lines as one atomic request. The default create page offers it for the related lists the collection marks. `kn.wizard`
(p2/45 R32) can put lines on their own step. One PR. Gate suites moved: `ui-runtime` a new `nested-create`; `api` none (p10/02 owns the route).

Out of scope (§4): editing an existing parent and its lines in one save, more than one level of related collections, flows, modules.

## 2. Behavior to keep

Kept: p8/15 R1–R3, R8–R11, R19–R21 (cells, client checks, positions, nesting), p2/46 R46 (form), p8/16 (derived values: previewed live, left to
the server), p8/13 (conditions), p2/45 R32–R36 (wizard), p10/02 as built. A form with no lines saves exactly as today (R12).

### A. Where lines go

| # | Rule |
|---|---|
| R1 | A `kn.related-list` may be a descendant of a `kn.record-form`, through nodes and slots (`sections`, a wizard step), as well as of a `kn.record-detail`. Its `collection`'s `field` must target the form's `collection` (`VIEW_PROP_INVALID`, as p8/15's reference check). `core-views`, `check.rs` and `check.ts` change `VIEW_COMPONENT_PLACEMENT` alike. |
| R2 | Inside a form it takes `columns`, `create` (required; else nothing is offered), `delete` (removes a draft row), `orderField`, `parentField`, `maxDepth`, `totals`, `totalsOf`, `title` and the new `minRows` (integer 0–20, default 0). `edit` is implied; `sortField`, `sortDirection` and `limit` are ignored. p8/15 R2 holds: every field a line must supply is a column, except `field`, `parentField`, `orderField`. |
| R3 | **A form that edits** (it has a record id) draws nothing for such a node: editing a saved parent's lines is the line grid on the record page (p8/15), which saves per row. |
| R4 | `collections.relatedLists` entries (p8/23 R1) gain `onCreate` (boolean, default false), valid only with `edit.create`, else `400` at the member's pointer. The default create page draws the form's fields, then one draft grid per `onCreate` entry, in the entry's order, with its `columns` and grid members. The setup editor (p2/19) shows it from the schema. |
| R5 | A lines node is offered only when the caller may create the line collection and may set `field` on create (p8/15 R16–R17). Otherwise it is not drawn and the form still saves the parent. When `minRows` is 1 or more and it is not offered, the form shows that the caller may not create the required lines and Save is disabled. |

### B. The draft grid

| # | Rule |
|---|---|
| R6 | Rows are drafts in the form's node state, with a core-made key `n1`, `n2`…. Add, add under (`parentField`), delete (with its descendants) and move (`orderField`, p8/15 R19 positions) change only the drafts. Cells use the form's controls; reference cells search as usual. No list, level or `_aggregate` read is made. |
| R7 | A draft row the user has not typed in (all values are the fields' defaults) is **blank**: it is neither checked nor sent. |
| R8 | **Totals** are computed by the core over the non-blank drafts, with the field's formatting (the drafts are every row there is). A value that is blank or not a number is left out of `sum`, `avg`, `min`, `max`; a derived line amount uses its live preview. |
| R9 | A draft is lost on leaving the page, as the form's own values are (p2/45 §5 Q3). The form asks nothing on leaving today, and neither does this. |

### C. Save

| # | Rule |
|---|---|
| R10 | Submit (`submitForm`, the form's Save, or a wizard's Submit) checks the parent as today **and** every non-blank line (required, client rules, the collection's validation rules `core_formula` can evaluate, conditions; p8/15 R11) before any request. `minRows` not met is an error on the lines node. Errors show at cells and the first invalid input is focused. |
| R11 | **The request.** When at least one line is non-blank: one `POST /api/operations` with `Content-Type: application/vnd.api+json; ext="https://jsonapi.org/ext/atomic"`. Operation 0 is the parent `add` with `lid: "p"`. Then each line's `add`, depth first in the drawn order, so a line's parent line precedes it: the relationship `field` is `{"type": <parent collection>, "lid": "p"}`, a nested line's `parentField` is `{"type": <line collection>, "lid": <its parent's lid>}`, `lid` is the draft key, `orderField` is set from R6's positions. Lines of several grids follow in the order the grids are drawn. |
| R12 | With no non-blank line, the form sends today's `POST /api/{collection}`. |
| R13 | **Success** (`200`): the parent's id and record come from `atomic:results[0].data`; then R12's behaviour applies unchanged (`savedState`, the `saved` event, or navigation to `routes.detail`). Warnings of every result (`meta.validationWarnings`) toast once. |
| R14 | **Refusal.** Nothing was written (p10/02 R12). Each error's `source.pointer` `/atomic:operations/<i>…` maps to the parent form (`i` = 0) or to line `i`'s row, then to the field's cell, else the row. An error with no row pointer goes to the form's summary. The server's `detail` is shown as is. Every draft stays. `meta.skipped` rows (lines of a failed parent) show "not checked", not an error. `meta.errorsTruncated` shows "more errors may remain". |
| R15 | **Partial failure does not exist** for this request: a `200` means every line, any other answer means none. No compensation, no retry of single lines. A group-wide refusal (`422 ATOMIC_TOO_LARGE`, `400` at `/atomic:operations`, `403 FORBIDDEN` on a collection that cannot join an atomic write, `413`) is shown in the summary. |
| R16 | **Contention and unknown outcome.** `503 DATABASE_BUSY`, `504 ATOMIC_TIMEOUT`, `network` and `timeout` keep the drafts and offer Save again. A retry of the **same body** sends the same `Idempotency-Key`, so a request that had committed answers its first result (`meta.replayed`, p10/02 R17); `meta.replayedCompact` still carries the id, which is all R13 needs. A changed body takes a new key. |
| R17 | **The key.** `Idempotency-Key` is `<seed>-<n>`: `seed` is a random string (128 bits) the host passes to the core when it creates it, `n` a counter. The core stays free of randomness (p2/46 R2). Hosts that pass no seed (conformance) use a fixed one. |
| R18 | **Limits.** `atomic.max-operations` (seeded 100) gets `exposure: client`, so the manifest serves it: the grid stops offering Add at that count less the parent and says why. The other caps (`atomic.max-written-rows`, `max-body-bytes`, `deadline-ms`) are the server's to report (R15, R16). The core's request timeout stays 30 s, above the server's `atomic.deadline-ms` default of 20 s. |

### D. Wizard, renderers, read-only

| # | Rule |
|---|---|
| R19 | **Wizard.** A lines node in a `kn.wizard-step` over a form is checked by that step's Next (R10's line checks and `minRows`); a refused Submit returns to the first step holding an error in a parent field or a line (p2/45 R34). |
| R20 | **Web:** the line grid of p8/15 R24 (same keyboard model and treegrid), with Add and Remove row; leaving a row writes nothing. **Apple:** the row list and row editor sheet of p8/15 R25; the sheet's Save keeps the row in the draft. |
| R21 | **MCP view app and read-only sessions:** `kn.record-form` is excluded from the view app's catalog (`excluded.ts`), and a read-only session offers no create; a draft grid never appears there. A preview session's submit is `inert`, as a form's. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `kn.related-list` may sit in a create form. | catalog, view check | One component for lines (p8/15 C2), not a second "line editor". |
| C2 | Collections may mark a related list `onCreate`. | setup, schema | Data, not a view per collection (rule 1). |
| C3 | The UI sends JSON:API atomic operations. | yes | Rule 2; the route already exists (p10/02). |
| C4 | Draft totals are computed in the client. p8/15 Q2 rejected client sums for a paged list; here every row is present. | yes | A total is useful while typing an order. |
| C5 | A host-supplied random seed for atomic idempotency keys. | no | F5. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Edit a parent and its lines in one save | p8/15 already saves lines per row (its Q1, taken as per row); a whole-form edit needs `update` and `remove` operations and conflict handling per line. The same builder can do it later. | p8/15 §5 Q1 |
| Grandchildren of another collection (order → line → line tax) | One level of related collection, plus `parentField` nesting within it. Deeper trees are a flow (`record.transaction`, p10/02 R25). | — |
| Drafts across page loads | p2/45 §5 Q3. | — |
| `dryRun` pre-checking while typing | The client checks cover the common errors; a live dry run would run hooks on every keystroke. | p10/02 R15 |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Can a parent's own rule require lines** (for example "total above zero")? As built, the parent `add` is validated before its lines exist (p10/02 R5), so such a rule refuses every nested create. Recommend: keep it out; use `minRows` (R2) for "at least one line", and a p10/02 group check later if a real cross-record rule appears.
- **Q2. Is create-only enough for this slice** (R3)? Recommend yes: the record page already edits lines.
- **Q3. Should the default create page show lines for every `MASTER_DETAIL` child without marking?** Recommend **no**, opt in with `onCreate`, as p8/23 C1 did for related lists.
- **Q4. Is 99 lines enough?** It follows `atomic.max-operations` (100). Recommend yes; a tenant or tier cannot raise above the platform value, and larger sets are imports (p6/09).

**Design calls made here (not product questions):** the lines node is `kn.related-list`, not a new `kn.nested-form`; a form without lines keeps the single `POST` (collections that need their own transaction preparation refuse atomic writes, p10/02 *Built*); the parent is always operation 0, so error mapping is by position; the seed comes from the host.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R2 | `core_views::tests::related_list_in_a_form_is_checked` (placement, target, missing required column); `view-corpus.v1.json` | kn-core unit; corpus |
| R3, R5 | `kn_ui_core::models::record_form::tests::{edit_form_draws_no_draft_grid, lines_need_create_permission}` | unit |
| R4 | `acceptance/api/tests/related-lists.spec.ts` (new) `› onCreate needs edit.create`; `acceptance/ui-runtime/tests/nested-create.spec.ts › the default create page offers marked lists` | Kelta Next suite |
| R6–R9 | `kn-protocol/ui/conformance/render/models/kn.record-form.lines.json` (add, nest, delete, move, blank rows, no reads, totals) | conformance (WASM and native) |
| R10 | `record_form::tests::line_checks_run_before_the_request`; `kn.record-form.lines.json` | unit; conformance |
| R11–R13 | `kn.record-form.lines.save.json` (the exact document with lids, order, relationships; no-lines case uses `POST`); `nested-create.spec.ts › an order with nested lines saves once` | conformance; suite |
| R14–R15 | `kn.record-form.lines.refused.json` (pointer mapping, skipped, truncated); `nested-create.spec.ts › one bad line saves nothing and marks the cell` | conformance; suite |
| R16 | `kn.record-form.lines.retry.json` (same key for same body, new for changed; replayed compact); `nested-create.spec.ts › retry after a dropped answer creates one order` | conformance; suite |
| R17 | `record_form::tests::keys_differ_between_seeds`; `@kn/ui-core` `host.test.ts › passes a random seed` | unit; vitest |
| R18 | `record_form::tests::add_stops_at_max_operations`; `core_api::ui_manifest` settings snapshot | unit |
| R19 | `models::wizard::tests::lines_block_next_and_refused_submit` | unit |
| R20 | `@kn/blocks` `RecordForm.test.tsx › draft grid keyboard and no write on row leave`; `kn-apple/Tests/KeltaKitTests/Render/RelatedListTests.swift › a draft row is kept, not sent` | vitest; XCTest |
| R21 | `kn_ui_core::models::tests::read_only_has_no_draft_grid`; `record_form::tests::preview_submit_is_inert` | unit |
| C1–C5 | covered by the rows above | |

Parity: the core owns drafts, checks, totals, the request and error mapping; web and Apple draw the grid model and send the p8/15 events; the MCP view app has no forms.

## 7. Contracts touched

`kn-protocol`: `render-models/kn.record-form.v1` (the draft grid, sharing `kn.record-detail.v1` `$defs/relatedList`), `collection-definition.v1` (`relatedLists[].onCreate`), the UI core's creation input (`seed`), `view-corpus.v1.json`, fixtures, the regenerated `ui/mcp-view/catalog.json`; `kn.related-list` (minor: `minRows`) and `kn.record-form` (minor) descriptors and `kn-shell/catalog/components.json`; `setting-definitions.json` (`atomic.max-operations` exposure). **No OpenAPI change**: `POST /api/operations` as built.

## 8. Docs to update

`kn-ui-core/CLAUDE.md`, `kn-sdk-web/CLAUDE.md`, `kn-core/CLAUDE.md` (the view check), `specs/p8/15` and `specs/p8/23` (`onCreate`), `specs/p10/02` (first UI consumer), this status line, `specs/p8/README.md` row 32.

## Unverified

Not run: `POST /api/operations` through the edge with the `ext` media type (its black-box cases have not run on a stack); that the web host sends the core's `Content-Type` unchanged and no `Accept` that the route refuses; that module routes that dedupe on the core's counter key (F5) actually replay across reloads, which is a separate follow-up; and that the form has no leave prompt on either renderer (R9: none found in `record_form.rs`).
