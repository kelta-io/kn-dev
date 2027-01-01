# 7. User interface: overlaps and simplifications

Scope: kn-ui-core, kn-sdk-web, kn-shell (with `mfe/setup`), kn-apple. The template and report *authoring* documents belong to another reviewer.
All paths are relative to the scratch checkout of `main`. Read-only review: nothing was built or run.

**How sizes were counted.** `wc -l`, tests split by file name. `*.stories.tsx` counts as non-test (4,123 lines in `blocks`), and some Rust `tests.rs` submodules count as non-test, so kn-ui-core's real source is nearer 55–60k than the 75k the count gives. "Estimate" marks every number that is a judgement and not a count.

| Area | Non-test | Test |
|---|---:|---:|
| kn-ui-core | 75,095 (≈55–60k real) | 17,698 |
| `@kn/blocks` | 54,565 (descriptors 8,194, stories 4,123) | 20,545 |
| `kn-shell/mfe/setup` | 43,353 (blocks 33,569, core 5,130, descriptors 4,006) | 16,312 |
| kn-apple KeltaKit | 17,674 | not split |
| `@kn/sdk` | 16,849 | 3,485 |
| kn-shell/src | ≈15,000 | not split |
| `@kn/ui` | 7,314 (descriptors 2,941) | 1,462 |
| mcp-view | 2,938 | 1,888 |

## Ranking

| # | Finding | Verdict | Removes (estimate) | Effort | Risk | Security path |
|---|---|---|---:|---|---|---|
| 1 | Finish the move to the shared core: delete the React record stack | DELETE | 5,000–6,500 + ≈2,500–3,500 test | L | med | only if host effects change `CoreRuntimeProvider.tsx` |
| 2 | Dead TypeScript view validator, upgrader and leftovers | DELETE | ≈2,400 + ≈650 test | S | low | no |
| 3 | Decide what a page shows once, in the core | MERGE | ≈500–700 | M | med | yes (kn-apple, core boundary crates) |
| 4 | One generic config editor view; one record-browser route family | EXTEND EXISTING | ≈36 seeded views, ≈5–8 routes | S–M | low | route permissions: yes |
| 5 | Setup's operation-backed admin lists and forms | EXTEND EXISTING | ≈1,500–2,500 | M–L | med | credential and token parts: yes |
| 6 | Drop `@kn/formula` and its second WASM | DELETE (after 1) | ≈1,500 + 2.8 MB + a crate | M | low | yes if the evaluator moves to the core's WASM crate |
| 7 | Block catalog: merge near duplicates, describe only placeable blocks | MERGE | ≈2,000–4,000, mostly descriptors | M | low–med | no |
| 8 | Record actions: remove the `detail.actions` slot | DELETE | ≈150–250 | S | low | yes (`core-authz/src/slots.rs`) |
| 9 | Generated artifacts checked in | DELETE from git | ≈10 MB that changes often; up to ≈68 MB with the engines and icons | M | low | build of boundary crates |
| 10 | mcp-view's copied primitive table | MERGE | ≈130 | S | low | no |
| 11 | Token and session lists written twice | MERGE | ≈300–500 | S–M | low | yes (account pages) |

---

## 1. Finish the move to the shared UI core — DELETE

**The migration is not finished.** kn-dev spec p2/46 §7 says "Route pages stay standalone in PR 3" and that the logic modules they read "stay until the route pages move". p8/34 then moved only the list route; its §4 lists "Detail, form and tree route pages: separate moves". I found no later spec that does them.

**Evidence**

- `kn-shell/src/pages/blocks.tsx`: the list page uses the core. The detail page uses an assigned view or the core's default record page, and keeps the React `<RecordDetail>` as the fallback (:117). The form page has three paths: an assigned `form.page` view; the core form only when the collection has `onCreate` related lists or a derived field; else React `<RecordForm>` (:189).
- **So two form engines serve the same route, and collection metadata picks which one a user gets.** A rule fixed in one engine is not fixed in the other.
- `kn-shell/src/pages/HierarchyPage.tsx:85,126`: React `<Tree>` and `<RecordDetail>`, for the deprecated `hierarchy` props.
- `mfe/setup/src/blocks/config/ConfigEditor.tsx:197,228,288`: React detail, form and list, for all 39 config editor views.
- `FlowDesigner.tsx:736` (React `RecordList`); `CredentialEditor.tsx:297,321` (React `FieldControl`).

| React implementation with its own logic | Core twin |
|---|---|
| `RecordDetail.tsx` ≈89–778 of 1,248 | `record_detail.rs`, `record_page.rs` |
| `RecordForm.tsx` ≈36–878 of 1,127 | `record_form.rs` |
| `RecordList.tsx` 680 | `record_list*.rs`; renderer `list/RecordListNode.tsx` |
| `Tree.tsx` 50–858 of 1,094, plus `tree/` 1,568 | `tree_block.rs` |
| `RelatedList.tsx` 75–282 | `record_list.rs`, `line_grid.rs` |
| `FieldControl.tsx` 624, `PicklistControl` 157, `TreeSelect` 148 | `CoreFieldControl.tsx` 541 over the core's control model |
| `clientRules.ts` 212, `view-runtime/formula.ts` 131 | the core's embedded `core-formula` |
| standalone halves of RecordHeader, RecordControl, RecordField, RecordSection | the core's models |
| parts of `fields.ts`, `hooks.ts`, `relative.ts`, `FieldValue.tsx`, `format/value.ts` | the core's `display` |

**Mechanism that wins:** the core models and their `*Node` renderers. Apple, MCP and the web already share them.

**What must be added first** (estimate: 400–800 lines, mostly Rust). These are the reasons the React stack survives:

1. A host field-editor slot in a core form. `ConfigEditor` passes code editors (`config/fieldEditors.ts` lists four), and two of them plus `kn-shell/src/views/fileInput.tsx:300` read `useRecordForm()`.
2. A "form is dirty" event for the unsaved-changes guard.
3. The config list's provenance column. Today it is `extraColumns`, used by `ConfigEditor.tsx:293` alone; serve it as a field or a data column.
4. A target picker for the tree's Move dialog, and a tree picker for hierarchical references.
5. Draft support for a form the core holds (p2/41).

**Removed:** 5,000–6,500 non-test lines, estimated from the ranges above. Tests: the clearly standalone suites (`RecordForm.test` 632, `RecordList.test` 717, `RecordDetail.test` 310, `Tree.test` 519, `FieldControl.test` 321, `RelatedList.test` 210, `clientRules.test` 204, `tree/*`, `RecordForm.conditions/rules/pickers`) total ≈3,600. Some of those cases should become core cases, so I estimate 2,500–3,500 net.
**Not deletable:** `RecordActivityPanel` and the history panel are still used by the Node renderers, and `richText.ts` + `html.ts` by the rich text editor.
**At risk:** config editors, hierarchy pages. Move `ConfigEditor` last; it has the most host hooks. **Confidence:** VERIFIED for the split and its users; LIKELY for the total.

## 2. Dead TypeScript view validator and leftovers — DELETE

p2/46 R3/C1 ("One view validator") and its §7 step 3 deleted this file. It is still there, and later specs keep updating it.

- `blocks/src/view-runtime/check.ts` **1,809 lines**, tests 281 + `corpus.test.ts` 132. A grep for its functions over kn-sdk-web, kn-shell, kn-cli and acceptance finds only its own tests, the `index.ts` re-exports and `upgrade.ts`. The Rust twin is `kn-core/crates/core-views` (≈6,280 lines), which the server and the UI core both use.
- `view-runtime/upgrade.ts` 94 (+120 test) and setup's `builder/Upgrade.tsx` 70: upgrade stored 1.x wizard nodes. Nothing is in production.
- `transitions.ts` 90 (+33): imported only by its test and `index.ts`. `decimal-exact.ts` 137 (+84): imported only by its test. `date-range/init.ts` 101: only re-exported. Most of `values.ts` (271) serves the validator.

**Before deleting:** move the type `ViewComponentContract` (used by `registry.tsx`), and confirm the Rust crate runs every case of the shared corpus that `corpus.test.ts` runs. I did not compare them case by case.
**Every later view feature now costs one edit less.** Removed ≈2,400 non-test, ≈650 test. Effort S, risk low. **Confidence:** VERIFIED (no production caller found by grep).

## 3. Decide what a page shows once, in the core — MERGE

**Ways a page is chosen today**

| # | Mechanism | Recommendation |
|---|---|---|
| 1 | `ui-routes` target: view, component, redirect, external | KEEP; the address table |
| 2 | slot assignments `detail.page`, `form.page` by collection and profile | KEEP; the one override |
| 3 | the core's default record page, from the collection's definition | KEEP; the one default |
| 4 | the "generated detail" and standalone form fallbacks | DELETE with finding 1 |
| 5 | view templates | KEEP; copied at creation, never resolved at run time |
| 6 | `ui.home.route` setting, `core.app.home` row, `/` redirect; `shell.app-home` still registered | keep the setting and one seeded default; drop the old component |
| 7 | deprecated `hierarchy` props, `HierarchyPage` | DELETE; the seeded view pairs `kn.tree` with `kn.record-detail` |
| 8 | list-view modes | KEEP; they choose how a list shows, not which page |
| 9 | `/app/views/:view` | KEEP; the generic address of a view |

`ui-routes.chrome` is nearly implied by `area` (setup/setup 140, app/app 21, portal/app 2, `none` 5 of 168). It could be one "no chrome" flag.

**The resolution itself is written three times**

- Web: `kn-shell/src/pages/blocks.tsx`, `slots/slots.tsx`, `HierarchyPage.tsx`.
- Apple: `kn-apple/Sources/KeltaKit/Wire/WorkspaceManifest.swift`, `coreTarget` and `routeOpens`. Its comments say "as kn-shell's router builds it" and "as kn-shell's record page does".
- Core: `models/record_actions.rs:286–295` reads `slotAssignments` for `form.page`; `controller/split.rs` has its own rules.

They already differ: `routeOpens` handles `detail.page` only, so **an assigned `form.page` does not apply when a form route opens on Apple**. I read this in the code and did not run it.

**Mechanism:** one core open target, `{route, params, query}`. The core already holds the manifest, route matching (`routes.rs`) and the assignments. It resolves the redirect, bindings, assigned page and default. Shell and Swift pass the route and draw the result. Shell-only components (sign-in, account pages) stay host components the core hands back.
**Removed:** ≈500–700 across the shell and Swift; added ≈200–300 in Rust (estimates). Do it with or after finding 1. Effort M, risk medium, security path yes. **Confidence:** VERIFIED.

## 4. Config editor views and record browsers — EXTEND EXISTING

- **39 of the 146 seeded views are the same view.** Each holds one `kn.config-editor` with a `configType` and three route names; 18 also have `mode` and `id`. Only a few differ beyond that: `fieldEditors` 5, `actions` 2, and one each of `columnLayout`, `filters`, `defaultSort`, `startValues`, `readOnlyFields`. They cover 17 types, plus one generic view bound to `{"$route": "collection"}`. 25 KB of JSON.
- p2/41 specified **one** view, `core.config-editor`, taking `configType` from the route's params. The build drifted.
- **Change:** point the per-type routes at the one view with literal params, which a `view` route target already accepts. Put the few real differences on the config type's metadata.
- **Keep the per-type route rows.** Their permissions differ (for example `MANAGE_APPROVALS` against `VIEW_SETUP`), so folding them into `/config/:collection` would loosen or tighten access.
- **Three route families browse any collection:** `/app/o/:collection`, `/resources/:collection` and `/config/:collection`. `/resources` and `/config` are both setup; config adds history and provenance. Merge those two and show history and provenance when the collection is a config type. Keep `/app/o`, which is for members.

**Removed:** ≈36 views and ≈5–8 routes with their messages (estimate). Effort S–M, risk low. **Confidence:** VERIFIED for the copies; LIKELY for merging `/resources`.

## 5. Bespoke Setup screens — EXTEND EXISTING

Admin-as-views has mostly worked: `kn.record-list` appears in 43 seeded views and `kn.config-editor` in 39. But `exposes.json` still holds 67 blocks, 18 actions and 1 chrome entry. In `mfe/setup`, 19 files draw a `Table` by hand, 34 draw `Field`s and 30 draw dialogs.

**Why they are bespoke:** most read `/api/admin/...` operations, not collections, so a record list cannot point at them. `Tenants.tsx` and `PlatformCredentials.tsx` each hand-write loading, error, empty, paging, edit and confirm states that the record list already has.

**Mechanism:** let the existing `kn.data-table` and record list read a declared JSON:API list operation, and let `ui-record-actions` run a declared operation with a form from its request schema (`JsonSchemaForm` already draws those). The alternative is to serve these as read-only collections, as `sandboxes` already is (`readOnly: true`, `readPermission`). **Prefer the read-only collection wherever the rows are a table in the tenant's database: it needs no new mechanism.**

| Screen (lines) | Could be | Confidence |
|---|---|---|
| Tenants 288 | list + create form + actions | LIKELY (read in part) |
| PlatformCredentials 241 | the credentials list with a platform scope; it already shares `CredentialForm` | VERIFIED |
| Sandboxes 621 + 241 | list from the existing collection; keep the refresh-plan view | LIKELY |
| OrgNodeInvite 305, OrgNodeProvision 373 | record actions with schema forms. Both define the same `refusalsByField`, which `@kn/sdk`'s `fieldErrors` mostly covers | LIKELY |
| JobRuns 176 | related list on the scheduled job + a Run now action; needs polling or realtime | LIKELY |
| SetupAudit 262, AnalyticsGrants 98, SearchSettings 225 | list with filters; list; list + action | GUESS (header read only) |
| ComponentSpec 360, ConfigDictionary 221, DependantsList | keep one dependants block; the rest is a record page | GUESS |
| SetupStats 103 | delete: no seeded view uses it (p8/36 R14 dropped it) | LIKELY |
| collection wizard shell (Wizard 219, steps 223, context 99) | `kn.wizard`, which the core already models | LIKELY |
| `kn.setup-tabs` | `kn.tabs` | GUESS |

**Keep as custom code:** flow designer and run view (≈4,900), view builder (≈4,600), grant matrix, field list editor, ConfigGit, module plan and consent, theme editor preview, settings editor.

**Plan views:** Packages, Sandboxes, ModulePlan and ConfigGit all show "what will change, tick the destructive steps, apply". Sandboxes already reuses Packages' rendering. Check whether ModulePlan (686) can too. GUESS.

**Removed:** 1,500–2,500 (estimate, from about half of the candidates' lines). Effort M–L, risk medium. Secrets shown once must stay in component state, so the minting dialogs stay code.

## 6. Drop `@kn/formula` and its second WASM — DELETE, after finding 1

- The UI core's WASM (4.34 MB) already embeds `core-formula`. `@kn/formula` ships another 2.81 MB build of it, with glue, a committed Node build, a CI job (`ci.yml:1220`) and the crate `core-formula-wasm`.
- Importers outside the package: React `RecordForm.tsx`, `clientRules.ts` and `view-runtime/formula.ts` (all removed by finding 1), and `formula/FormulaEditor.tsx:307–361`, which previews a sample value.
- Specs mention Node use by the CLI; grep finds none in kn-cli.

**Mechanism:** return the preview value from the server's existing formula check, which the editor already calls. That adds no export to the core's WASM crate, a security path.
**At risk:** instant preview while typing becomes a server round trip. Out-of-tree module authors may use the package; kn-billing was not checked.
**Removed:** ≈1,500 lines, one package, one crate, 2.8 MB (estimate). Effort M, risk low. **Confidence:** VERIFIED for usage in this repo.

## 7. Block catalog — MERGE

46 `@kn/ui` and 77 `@kn/blocks` components are described; about 70 can be placed in a view.

| Near duplicates | Key props | Recommendation |
|---|---|---|
| `kn.recent-items`, `kn.favorites` | none; same file `RecordLinks.tsx` and `record_links.rs` | one `kn.record-links` with `kind` |
| `kn.record-field`, `kn.record-control` | both: field, label, help, readOnly, required, span | one block: shows in a detail, edits in a form |
| `kn.section`, `kn.record-section`, `kn.accordion-item`, `kn.card` | title, children, collapsible | one section with `collapsible` and `surface`; the record section's field-aware behavior is the risk |
| `kn.dashboard`, `kn.dashboard-tile` against `kn.grid`, `kn.card` | columns, span | use the grid, if tiles add only a span (not checked) |
| `kn.button`, `kn.action-button`, `kn.module-route-button`, `kn.upload-button` | label, icon, target | one button whose action is route, module route or upload |
| `text-`, `choice-`, `toggle-`, `slider-`, `tag-`, `scan-`, `record-`, `date-range-input` | shared core `value_input.rs`; some take `state` only, some `state` or `field` | keep the blocks; give all the same `state` or `field` binding |
| `kn.select`, `kn.native-select`, `kn.combobox`; `dialog`, `alert-dialog`, `confirm-dialog` | code-only | low value; tidy when touched |
| `kn.related-list`, `kn.record-list` | filter by parent, line editing | a read-only related list is a record list with a fixed filter; the editable grid stays |

**Already merged well:** record list with board, calendar, gallery and split modes; stat with `tile` and `plain`; related record with `card` and `chip`; timeline with an activity mode.

**Descriptors cost more than the duplicates.** They take ≈15,100 lines (2,941 + 8,194 + 4,006) plus ≈1.2 MB of catalog JSON. About 30 of 46 `ui` and 19 of 77 `blocks` components can never be placed, yet rule K1 requires a descriptor for each. Require descriptors only for placeable components; the rest have types and stories.
**Also:** `blocks/src/index.ts` exports ≈130 names and the shell and setup import ≈70. Out-of-tree modules may use the others.
**Removed:** 2,000–4,000 (estimate, mostly descriptors). **Confidence:** VERIFIED for the first two rows; LIKELY otherwise.

## 8. Three record-action mechanisms — DELETE one

1. Code actions: 18 in `exposes.json`, plus the shell's approvals and bulk actions.
2. `detail.actions` slot rows (`kn-shell/src/slots/slots.tsx:180,219`): a route to open, or a disabled placeholder.
3. Data: `ui-record-actions` (p8/23), kinds route, update, flow, module, create-related, log-activity, with profile, condition, confirmation and placement.

The slot is a subset of (3)'s `route` kind. Remove `detail.actions` from `core-authz/src/slots.rs`, the slot target schema, the builder's `assignments.ts`, `record-page.tsx` and `retired_module_ui.rs`. Keep (1) for dialogs that need code.
**Check first:** that the `module` or `route` kind opens a module's own route, which `kn.module-route-button` does in the slot today.
Removed ≈150–250 (estimate). Effort S, risk low, security path yes. **Confidence:** VERIFIED for the overlap.

## 9. Generated artifacts checked in — build them instead

| Artifact | Size |
|---|---:|
| `core-documents/engine/kn-render.wasm` | 38.6 MB |
| `kn-apple` icon resources (4,403 files) | 17 MB |
| `ui-core/wasm` | 4.3 MB |
| `mcp-view/built/view.html` | 3.1 MB |
| `formula/wasm` | 2.8 MB |
| `kn-js-engine.wasm`, committed twice | 2 × 1.35 MB |
| `mfe/setup/src/blocks/compiled.json` and `kn-shell/src/views/setup-compiled.json`, byte-identical | 2 × 43 KB |

`mcp-view/built` has changed in 71 commits. Build these in CI from their sources and cache by input hash; the Apple xcframework is already never committed. Start with the UI core, mcp-view and formula builds, which change often. `kn-render.wasm` and the JS engine may be committed on purpose for reproducible, reviewed engines; I did not read their specs. **Cost:** local web work would need the Rust toolchain or a download. Effort M. **Confidence:** VERIFIED for sizes; LIKELY for the recommendation.

## 10. mcp-view's copied table — MERGE

`mcp-view/src/registry.tsx` (253 lines) holds `PRIMITIVES` (≈130), a copy of the table in `blocks/src/view-runtime/registry.tsx`, plus its own node table. Export one `primitives.tsx` from `blocks`. Keep `excluded.ts`: that closed list says what an MCP view may not draw. Effort S. **Confidence:** VERIFIED.

## 11. Token and session lists written twice — MERGE

- Own tokens: `kn-shell/src/account/ApiTokens.tsx` 511. An admin's view of a user's tokens: `mfe/setup/src/core/userApiTokens.tsx` 382. Both have the same state (creating, name, days, busy, minted, revoking), row parser, date formatter, create and revoke. Only the base path, the refusal text and the "use with" panel differ.
- Sessions: `account/DeviceSessions.tsx` 494 against `core/deviceSessions.tsx` 322. Similar purpose; I compared only headers and function names, so LIKELY.
- `formatDate` and a "first error detail" helper are defined again in most of these files.

**Mechanism:** one `TokenList` and one `SessionList` taking a base path, in a package both bundles may import. Boundary B7 forbids the shell and setup importing each other, and is also why `setupHome.ts` and `setupEntry.ts` hold the same rule twice.
**Keep:** a minted token only in the component's state. Removed ≈300–500 (estimate). Effort S–M, security path yes.

---

## The "two setup areas" question

**There is one setup area, not two.**

- **Provider console (p9/13)** is a category (`core.org`) of the same setup area, seeded as views and routes, with three or so blocks. KEEP. Its invite and provision forms are in finding 5.
- **Module pages** are seeded views in the same area.
- **kn-identity's pages** are about a dozen small server-rendered pages (17 template files, 433 lines with styles): sign-in, MFA, claim, consent, recovery. KEEP APART: they run before there is a session, on the issuer's origin. `change-password.html` is the forced change at sign-in; the shell's `ChangePassword.tsx` (140) is the signed-in one. Different states, both small.
- **Account pages** (`kn-shell/src/account`, ≈1,650) serve every member, so they cannot live in the admin-only bundle. Share components (finding 11), not pages.

## KEEP APART (looks redundant, is right)

- Core models against web and Swift renderers.
- Routes, menus, views and list views: address, navigation, page content, saved query.
- The tab, rail and section slots: a module adds to a page it does not own.
- The setup bundle boundary: a member never downloads admin code.
- `kn.interval-tree` and `kn.timeline`: a schedule on a clock against a history of events.
- Record forms and `JsonSchemaForm`: one is driven by a collection's fields, the other by a JSON Schema. Ten setup places already share the second.
- `FieldBinder`, `FormulaEditor` and `FilterBuilder`: p8/40 already unified them. It is the pattern to copy.
- kn-apple's `AppleLocale` (392) and dialogs: platform work, not core logic. Apart from route resolution I found no re-implemented core logic there, though I did not read every Swift file.

Minor: `kn-shell/src/record-layout-editor.css` (85) and `flow-designer.css` (158) are setup's styles, loaded for every member through the shell's `styles.css:8–9`. Move them to the setup bundle.

## Order

1. **Finding 2, then 10, 8 and 4.** Small, independent, low risk.
2. **Finding 1** in three steps: detail and form routes; hierarchy and tree; config editor and the remaining users.
3. **Findings 3 and 6**, which finding 1 makes easy.
4. **Findings 5, 11, 7 and 9** as areas are touched.

**Unbuilt or unfinished specs to change now:** p2/46 and p8/34 need a follow-up slice that owns finding 1, since no spec does. p9/13 is built and in review; its two forms could move to schema forms before more copies appear. Any spec that still says to update `check.ts` should drop that line.

## Not looked at

- Template, document, form and report editors and their schemas, beyond size.
- Most bespoke Setup sources: I read `PlatformCredentials`, part of `Tenants`, `UserTokens` and `OrgNodeProvision`, and only the headers of the others in finding 5.
- Accessibility, visual differences between the React and core renderers, and performance.
- Most Swift views, kn-ui-core's internal duplication (for example `record_list` against `data_table`, or `line_grid` against `draft_grid`), kn-billing, and the browser acceptance suites that would need to change.
- Nothing was built, run or tested. "No caller" means grep found none in this repo.
