# P8.32 — Nested create (security): a parent and its lines saved in one request

> **Status:** 🟡 Built (2026-12-22), PR open; black-box cases written, not yet run on a stack. Q1–Q5 decided on Craig's delegation (§5). Slice H of p8/23 §9. Written by an
> extractor session from a read of the code (§0).
> **Security slice:** listed paths (`.github/security-paths.yaml`) the PR touches, so it waits for Craig's review (rule 10):
> `kn-apple/` (the lines in the form, the seed); `kn-sdk-web/packages/sdk/src/http/` (R19); `kn-shell/src/views/CoreRuntimeProvider.tsx` (the
> seed, R17); `kn-sdk-web/packages/mcp-view/` + `kn-protocol/ui/mcp-view/` (the catalog regenerates with the descriptors);
> `kn-core/metadata/system/platform/setting-definitions.json` (R18); `kn-core/crates/core-api/src/atomic.rs` and
> `kn-protocol/schemas/core/atomic-operations.v1.schema.json` (warnings, R13a). The only server change to the write route is that added
> answer member. The reviewer bot reviews this spec.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-ui-core/` (draft grid, submit, create page),
> `kn-sdk-web/`, `kn-shell/`, `kn-apple/`, `acceptance/` · **Extractor session:** the session that adds this file · **Implementer session:**
> a different session.
> **Depends on:** p8/34 (the web can open the core's component target with the URL's query). p8/15, p8/23 and p10/02 are built; p10/02's
> black-box cases have not run on a stack, so this slice is its first end-to-end use.
> **Size (estimate):** about 40 files, 3,000 lines with tests and fixtures.
> **Reference:** none needed. **Source checked:** kn-dev `origin/main` at `a19c5e04b`.

"Spec pN/NN" names another slice and its terms are used as defined there.

## 0. Why

The job: enter an order with its lines as one form and save once, so no half-order ever exists. p8/23 §9 row H.

| # | What exists | Evidence |
|---|---|---|
| F1 | The line grid saves a line only after the parent exists, one `POST` per row. | p8/15 R16; `kn-ui-core/crates/kn-ui-core/src/models/line_grid.rs` `save_row` |
| F2 | A related list cannot be in a create form: views refuse it outside a `kn.record-detail`. | `kn-core/crates/core-views/src/record.rs` `placement`; `view-runtime/check.ts` |
| F3 | A record form saves one `POST /api/{collection}`. | `models/record_form.rs` `submit` |
| F4 | `POST /api/operations` runs `add`s in one transaction, `lid` links a later operation to an earlier add, errors are located by operation pointer, nothing is written on any failure, and `Idempotency-Key` makes a retry return the first answer. A result carries only `data`: **validation warnings are dropped**. | p10/02 R4, R12, R13, R17; `core-api/src/atomic.rs`; `atomic-operations.v1.schema.json` |
| F5 | The core's "UUID" for idempotency keys is a counter that starts again with each core instance, so two page loads send the same key. Apple sends those keys today. | `kn-ui-core/src/io.rs` `uuid`; spec p2/46 C7 |
| F6 | The web host forwards only `If-Match` from the core's headers: `Content-Type` and `Idempotency-Key` are dropped and `@kn/sdk` sets plain `application/vnd.api+json`, so an atomic request from the web is `415`. The Apple host sends both headers as given. | `kn-sdk-web/packages/blocks/src/web/host.ts` `clientHttp`; `packages/sdk/src/http/client.ts`; `KeltaKit/Core/CoreHost.swift` |
| F7 | On the web the create route (`/app/o/:collection/new`) draws the React `RecordForm`, not the core; on Apple it is the core's component target. | `kn-shell/src/pages/blocks.tsx` `RecordFormPage`; `WorkspaceManifest.swift` |
| F8 | The default record page passes a `relatedLists` entry's `edit` **object** as `kn.related-list`'s boolean `edit` prop, so the grid members never apply. No fixture covers it. | `kn-ui-core/src/record_view.rs` `default_record_view`; `related-lists.v1.schema.json` |

F5: with a repeating key, a second, identical order made after a reload would answer with the first order's result and create nothing
(p10/02 R17). Fixing F6 would also start sending those repeating keys from the web, so F5 is fixed in the same PR (R17).

**Contrast with bulk jobs (p6/09).** A bulk job is best effort per row by design (p10/02 R28). Lines of one order are one fact: all or none.

## 1. Scope

Inventory rows: none change status. `shell.related-list-editing` and `core.query.atomic-operations` (p10/02) gain a first UI consumer.

A `kn.related-list` placed inside a create form is a **draft grid**: rows live in the form, nothing is read or written until Save. Save sends
the parent and all lines as one atomic request. The default create page offers it for the related lists the collection marks. `kn.wizard`
(p2/45 R32, web only) can put lines on their own step. One PR. Gate suites moved: `ui-runtime` a new `nested-create`; `api` a new
`related-lists`.

Out of scope (§4): editing an existing parent and its lines in one save, more than one level of related collections, flows, modules.

## 2. Behavior to keep

Kept: p8/15 R1–R3, R8–R11, R19–R21 (cells, client checks, positions, nesting), p2/46 R46 (form), p8/16 (derived values: previewed live, left
to the server), p8/13 (conditions), p2/26 (warnings toast), p2/45 R32–R36 (wizard), p8/23 R12 (`values`, `returnTo`), p10/02. A form with no
lines saves exactly as today (R12).

### A. Where lines go

| # | Rule |
|---|---|
| R1 | A `kn.related-list` may be a descendant of a `kn.record-form`, through nodes and slots, as well as of a `kn.record-detail`. `core-views` `record.rs` and `@kn/blocks` `view-runtime/check.ts` change `VIEW_COMPONENT_PLACEMENT` alike. Its `collection`'s `field` must target the form's `collection` (the existing reference check, against the form). |
| R1a | `kn.record-form` gains the slot `lines` (multiple; only `kn.related-list`): draft grids drawn under the fields. A form using only `lines` keeps its generated flat fields, and is **not** a laid-out form: the required-field check (`record.rs` `block`) counts a form as laid out only by its other slots' content. A related list may also sit in `sections` or a wizard step. |
| R2 | Inside a form it takes `columns`, `create` (required; else nothing is offered), `delete` (removes a draft row), `orderField`, `parentField`, `maxDepth`, `totals`, `totalsOf`, `title` and the new `minRows` (integer 0–20, default 0). `edit` is implied; `sortField`, `sortDirection` and `limit` are ignored. p8/15 R2 holds: every field a line must supply is a column, except `field`, `parentField`, `orderField`. |
| R3 | **A form that edits** (it has a record id) draws nothing for such a node: editing a saved parent's lines is the line grid on the record page (p8/15), which saves per row. |
| R4 | `collections.relatedLists` entries (p8/23 R1) gain `onCreate` (boolean, default false). The entry's `edit` object is typed: `{create?, delete?, orderField?, parentField?, maxDepth?, totals?, totalsOf?, minRows?}`, no other member. `onCreate` needs `edit.create: true`, else `400` at the member's pointer (`core-metadata` `related_lists.rs`). |
| R4a | The default record page and the default create page turn an entry's `edit` into node props: an `edit` object sets `edit: true` and each member becomes the prop of the same name (`minRows` only on create). This fixes F8. |
| R4b | **Default create page (core).** A component target for `kn.record-form` with no `id` reads the collection's definition, then opens the form node with, in its `lines` slot, one `kn.related-list` per `onCreate` entry, in order, as `default_record_view` builds its tabs. With no such entry it opens today's single node. |
| R4c | **Web create route.** When the served definition has an `onCreate` entry, `RecordFormPage` opens that component target through `CoreView` with the row's params, the path params and the URL's query (p8/34 R1); otherwise it draws the React `RecordForm` as today (but a collection with a derived field, whose form is the core's too: p8/16 R19). An assigned `form.page` view still wins, and `record.form.sections` slot blocks still draw. The core form provides no `useRecordForm` context; a slot block that needs it behaves as it does in a view today. |
| R5 | A lines node is offered only when the caller may create the line collection and may set `field` on create (p8/15 R16–R17). Otherwise it is not drawn and the form still saves the parent. When `minRows` is 1 or more and it is not offered, the form says the caller may not create the required lines and Save is disabled. |

### B. The draft grid

| # | Rule |
|---|---|
| R6 | Rows are drafts in the form's node state, with a core-made key `n1`, `n2`…, unique across the form's grids. Add, add under (`parentField`), delete (with its descendants) and move (`orderField`, p8/15 R19 positions) change only the drafts. Cells use the form's controls; reference cells search as usual. No list, level or `_aggregate` read is made. |
| R7 | A draft row the user has not typed in (all values are the fields' defaults) is **blank**: it is neither checked nor sent. A blank row with non-blank descendants counts as non-blank. |
| R8 | **Totals** are computed by the core over the non-blank drafts, with the field's formatting (the drafts are every row there is). A value that is blank or not a number is left out of `sum`, `avg`, `min`, `max`; a derived line amount uses its live preview. |
| R9 | A draft is lost on leaving the page, as the form's own values are (p2/45 §5 Q3). No form asks on leaving today, and neither does this. |

### C. Save

| # | Rule |
|---|---|
| R10 | Submit (`submitForm`, the form's Save, or a wizard's Submit) checks the parent as today **and** every non-blank line (required, client rules, the collection's validation rules `core_formula` can evaluate, conditions; p8/15 R11) before any request. `minRows` not met is an error on the lines node. Errors show at cells and the first invalid input is focused. |
| R11 | **The request.** When at least one line is non-blank: one `POST /api/operations` with `Content-Type: application/vnd.api+json; ext="https://jsonapi.org/ext/atomic"` and the key of R16. Operation 0 is the parent `add` with `lid: "p"`. Then each line's `add`, depth first in the drawn order, so a line's parent line precedes it: the relationship `field` is `{"type": <parent collection>, "lid": "p"}`, a nested line's `parentField` is `{"type": <line collection>, "lid": <its parent's key>}`, `lid` is the draft key, `orderField` is set from R6's positions. Lines of several grids follow in the order the grids are drawn. |
| R12 | With no non-blank line, the form sends today's `POST /api/{collection}`. |
| R13 | **Success** (`200`): the parent's id is `atomic:results[0].data.id`; then today's `saved()` path runs with it (`savedState`, a wired `saved` event, else return to `returnTo`, else `routes.detail`). |
| R13a | **Warnings.** An atomic result gains optional `meta.validationWarnings`, as a single write's document has (p2/26 C1); a stored compact replay drops it. The UI core toasts each distinct warning once. |
| R14 | **Refusal.** Nothing was written (p10/02 R12). An error's `source.pointer` `/atomic:operations/<i>…` maps to the parent form (`i` = 0) or to line `i`'s row, then to the field's cell, else the row. An error with no operation pointer goes to the form's summary. The server's `detail` is shown as is. Every draft stays. A line below a failed operation (every line when operation 0 failed) with no error of its own shows "not checked"; the core derives this from its own tree and reads no document `meta`. |
| R15 | **All or none.** A `200` means every line, any other answer means none. No compensation, no retry of single lines. A group-wide refusal (`422 ATOMIC_TOO_LARGE`, `400` at `/atomic:operations`, `403 FORBIDDEN` on a collection that cannot join an atomic write, `413`) is shown in the summary. |
| R16 | **The key and unknown outcomes.** The form takes a key (R17) when it sends and keeps it until a definitive answer: `200`, or a `4xx` other than `429`. After `429`, any `5xx`, `network` or `timeout` the drafts stay, Save is offered again, and the next send uses **the same key, even if the body changed**. An unchanged retry of a committed request then answers the first result (`meta.replayed`; `replayedCompact` still carries the id). A changed one answers `409 IDEMPOTENCY_KEY_REUSED`: the form says an earlier save went through and to check the list, and the next Save takes a new key. So an edited retry never silently creates a second order. Leaving the page loses the key. |
| R17 | **Unique keys.** `hostContext` gains `seed` (32 hex characters, random per core instance; only the first `context` counts). `Io::uuid` builds its UUIDs from the seed and the counter, so **every** idempotency key the core makes (this one, and module calls, uploads, signatures, record actions) differs between instances. With no seed (conformance) the values are today's. The core stays free of randomness (p2/46 R2). The shell (`CoreRuntimeProvider`) and Apple (`WorkspaceSession`) pass one; the MCP view app writes nothing and passes none. |
| R18 | **Limits.** `atomic.max-operations` (seeded 100, tenant may only lower) gets `exposure: client`, so `/api/me/settings` serves it: the grids stop offering Add when parent plus lines reach it, and say why. The other caps (`atomic.max-written-rows`, `max-body-bytes`, `deadline-ms`) are the server's to report (R15, R16). The core's request timeout stays above the server's `atomic.deadline-ms` default of 20 s. |
| R19 | **Web transport.** `@kn/sdk`'s write options gain the atomic media type and `idempotencyKey`; `clientHttp` passes the core's `Content-Type` (when it is the atomic one) and `Idempotency-Key` through. Writes are still never retried by the client. |

### D. Wizard, renderers, read-only

| # | Rule |
|---|---|
| R20 | **Wizard** (web only). A lines node in a `kn.wizard-step` over a form is checked by that step's Next (R10's line checks and `minRows`); a refused Submit returns to the first step holding an error in a parent field or a line (p2/45 R34). |
| R21 | **Web:** the line grid of p8/15 R24 (same keyboard model and treegrid), with Add and Remove row; leaving a row writes nothing. **Apple:** the row list and row editor sheet of p8/15 R25; the sheet's Save keeps the row in the draft. |
| R22 | **MCP view app and read-only sessions:** `kn.record-form` is excluded from the view app's catalog (`excluded.ts`), and a read-only session offers no create; a draft grid never appears there. A preview session's submit is `inert`, as a form's. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `kn.related-list` may sit in a create form; `kn.record-form` has a `lines` slot. | catalog, view check | One component for lines (p8/15 C2), not a second "line editor". |
| C2 | Collections may mark a related list `onCreate`; `edit`'s members are typed and applied. | setup, schema | Data, not a view per collection (rule 1). F8. |
| C3 | The UI sends JSON:API atomic operations. | yes | Rule 2; the route already exists (p10/02). |
| C4 | Draft totals are computed in the client. p8/15 Q2 rejected client sums for a paged list; here every row is present. | yes | A total is useful while typing an order. |
| C5 | A host seed makes idempotency keys unique. | no | F5. |
| C6 | Atomic results carry validation warnings. | yes | A warning a single save shows must not vanish in a nested one. |
| C7 | A web create of a collection with `onCreate` lists is drawn by the core. | no | F7: one implementation, with Apple. Other creates are unchanged. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Edit a parent and its lines in one save | p8/15 already saves lines per row; a whole-form edit needs `update` and `remove` operations and conflict handling per line. The same builder can do it later. | p8/15 §5 Q1 |
| Grandchildren of another collection (order → line → line tax) | One level of related collection, plus `parentField` nesting within it. Deeper trees are a flow (`record.transaction`, p10/02 R25). | — |
| Drafts across page loads | p2/45 §5 Q3. | — |
| `dryRun` pre-checking while typing | The client checks cover the common errors; a live dry run would run hooks on every keystroke. | p10/02 R15 |

## 5. Decisions

All decided 2026-12-21 on Craig's delegation.

| Q | Decision |
|---|---|
| Q1. Can a parent's own rule require lines ("total above zero")? | Not in this slice. The parent `add` is validated before its lines exist (p10/02 R5), so such a rule refuses every nested create; use `minRows` for "at least one line". A group check in p10/02 comes if a real cross-record rule appears. |
| Q2. Create only? | Yes (R3): the record page already edits lines. |
| Q3. Lines for every `MASTER_DETAIL` child without marking? | No: opt in with `onCreate`, as p8/23 C1 did for related lists. |
| Q4. Is 99 lines enough? | Yes. It follows `atomic.max-operations` (100), which a tenant or tier cannot raise above the platform value; larger sets are imports (p6/09). |
| Q5. Warnings of a nested create? | Carried in the answer (R13a), not dropped. |

**Design calls:** the lines node is `kn.related-list`, not a new `kn.nested-form`; a form without lines keeps the single `POST` (collections
that need their own transaction preparation refuse atomic writes); the parent is always operation 0, so error mapping is by position; the seed
comes from the host; the web switches a create to the core only for collections that opted in.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R2 | `core_views` tests `related_list_in_a_form_is_checked` (placement, target, `lines` only is not laid out, missing required column); `view-corpus.v1.json` | kn-core unit; corpus, `check.ts` |
| R3, R5 | `kn_ui_core::models::record_form::tests::{edit_form_draws_no_draft_grid, lines_need_create_permission}` | unit |
| R4 | `acceptance/api/tests/related-lists.spec.ts` (new) `› onCreate needs edit.create`, `› an unknown edit member is refused` | suite |
| R4a–R4b | `kn_ui_core::record_view::tests::{edit_members_become_props, create_page_builds_marked_grids}`; `nested-create.spec.ts › the record page's marked list adds rows` | unit; `acceptance/ui-runtime/tests/nested-create.spec.ts` (new) |
| R4c | `kn-shell/src/pages/blocks.test.tsx › a create with onCreate opens the component target`; `nested-create.spec.ts › the default create page offers marked lists`; `› returnTo still returns to the parent` | unit; suite |
| R6–R9 | `kn-protocol/ui/conformance/render/models/kn.record-form.lines.json` (add, nest, delete, move, blank rows, no reads, totals) | conformance (WASM and native) |
| R10 | `record_form::tests::line_checks_run_before_the_request`; `kn.record-form.lines.json` | unit; conformance |
| R11–R13 | `kn.record-form.lines.save.json` (the exact document with lids, order, relationships; no-lines case uses `POST`); `nested-create.spec.ts › an order with nested lines saves once` | conformance; suite |
| R13a | `kn-core` atomic test `results_carry_warnings`; `acceptance/api/tests/atomic-operations.spec.ts › a warning rule is reported per result`; `kn.record-form.lines.save.json` | kn-core; suite; conformance |
| R14–R15 | `kn.record-form.lines.refused.json` (pointer mapping, not checked, group refusals); `nested-create.spec.ts › one bad line saves nothing and marks the cell` | conformance; suite |
| R16 | `kn.record-form.lines.retry.json` (same key after unknown, new after definitive, key reused message); `nested-create.spec.ts › retry after a dropped answer creates one order` | conformance; suite |
| R17 | `kn_ui_core::io::tests::keys_differ_between_seeds`; `CoreRuntimeProvider.test.tsx › passes a random seed`; `KeltaKitTests` `WorkspaceSession passes a seed` | unit; vitest; XCTest |
| R18 | `record_form::tests::add_stops_at_max_operations`; `core-settings` `seed.rs` table; `/api/me/settings` includes the key (`nested-create.spec.ts`) | unit; suite |
| R19 | `kn-sdk-web/packages/sdk/src/http/client.test.ts › atomic media type and idempotency key`; `blocks/src/web/host.test.ts › forwards them` | vitest |
| R20 | `kn_ui_core::models::wizard` tests `lines_block_next_and_refused_submit` | unit |
| R21 | `kn-sdk-web/packages/blocks/src/RecordForm.test.tsx › draft grid keyboard and no write on row leave`; `kn-apple/Tests/KeltaKitTests/Render/RelatedListTests.swift › a draft row is kept, not sent` | vitest; XCTest |
| R22 | `kn_ui_core::models::tests::read_only_has_no_draft_grid`; `record_form::tests::preview_submit_is_inert` | unit |
| C1–C7 | covered by the rows above | |

Parity: the core owns drafts, checks, totals, the create page, the request and error mapping; web and Apple draw the grid model and send the
p8/15 events; the MCP view app has no forms.

## 7. Contracts touched

`kn-protocol`: `render-models/kn.record-form.v1` (the draft grids, sharing `kn.record-detail.v1` `$defs/relatedList`),
`metadata/related-lists.v1` (`onCreate`, typed `edit`), `core/atomic-operations.v1` (result `meta.validationWarnings`),
`ui/core-input.v1` (`hostContext.seed`), `view-corpus.v1.json`, fixtures, generated types, the regenerated `ui/mcp-view/catalog.json`;
`kn.related-list` (minor: `minRows`) and `kn.record-form` (minor: `lines` slot) descriptors and `kn-shell/catalog/components.json`;
`setting-definitions.json` (`atomic.max-operations` exposure). **No OpenAPI path or request change.**

## 8. Docs to update

`kn-ui-core/CLAUDE.md`, `kn-sdk-web/CLAUDE.md`, `kn-core/CLAUDE.md`, `kn-shell/CLAUDE.md`, `kn-apple/CLAUDE.md`, `specs/p8/15` and
`specs/p8/23` (`onCreate`, `edit`), `specs/p10/02` (first UI consumer, warnings), this status line, `specs/p8/README.md` row 32.

## Unverified

Needs a running stack: `POST /api/operations` through the edge with the `ext` media type (edge's `/api/**` route should cover it; p10/02's
black-box cases have never run). The implementer runs `atomic-operations.spec.ts` on the stack first and fixes what it finds in this PR or
reports it.
