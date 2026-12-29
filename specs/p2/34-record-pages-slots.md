# P2.34 — Record pages as views, and slots

> **Status:** 🟡 Built in kn-core, kn-sdk-web and kn-shell, R25 and R26 included (p2/33's `manifest.changed` closes R25; R26's round trip is gated, `metadata-contract/` builders for `ui-views` and `ui-slot-assignments`). R9's filtered "show all" and R5's empty tab are met (2026-12-06, §8); the new R9 case has not yet run on a stack. `tests/record-pages.spec.ts` failed 7 cases on the p2/41 stack (2026-11-07) and again in gate run 42474510326; all 7 were test bugs, fixed in the suite on 2026-11-08, and the suite passes in the Phase 2 gate (passed on both topologies, 2026-11-11, `reports/p2-parity.md`: `core.ui-meta.page-layouts`, `layout-tree-api` and `layout-assignments` green, 14 cases each). The fixes: views on `users` place `email`, not `subject`, which `users` lacks (`VIEW_FIELD_UNKNOWN`); `profile` holds the profile's name (R14, natural key), not its id; field visibility is `profile-field-permissions` (p2/04), not `field-permissions`; the member cases grant the member read on the owned collection first; `What` is matched exactly; and R26's idempotence is a `merge` apply of the exported view and assignment, since a record PATCH always moves `updatedAt` (p1/08 C6).
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell · **Extractor session:** spec session of 2026-11-06 · **Implementer session:** p2/34 implementer session of 2026-11-06.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Paths: `UI/` = `kelta-ui/app/src/`, `KC/` = `kelta-web/packages/components/src/`, `W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `V1` = `kelta-worker/src/main/resources/db/migration/V1__baseline.sql`.
> **Kelta Next evidence:** read at `origin/main` on 2026-11-06: kn-core `c30839a`, kn-shell `94c8897`, kn-sdk-web `a69fa3e`, kn-protocol `16ebb01`.

## 1. Scope

Inventory rows: `core.ui-meta.page-layouts`, `core.ui-meta.layout-tree-api`,
`core.ui-meta.layout-assignments`. `core.ui-meta.quick-actions` stays `later`, and its job is met
here by an action button in `detail.actions`.

Users today see a record arranged by an admin: titled sections, related lists, a header, a rail,
the same arrangement on the form. Tenants use this: 22 tenants, 2,334 layout rows. Kelta Next has
no layout tables. A collection's record page is a **view** (p2/29), edited in the view builder
(p2/35), and a new config type, **`ui-slot-assignments`**, says which view or component renders
where, per collection and profile. With no assignment, the page generated from the collection's
definition renders, as it does now. Black-box cases: `acceptance/ui-runtime/tests/record-pages.spec.ts`.

What exists now: no layout code in kn-core. `kn.record-detail`, `kn.record-form` and
`kn.record-list` have placement `route` and `slots: []`. `RecordDetail` renders every visible field
in one `dl`, with inline edit, Edit, Delete and the route's `actions`. `kn.section` has only
`title`. `kn.field-value` takes a whole `field` object, so a view cannot name a field with it.
`component.v1` has placements `route` and `record-action`; 29 adds `view`. No related-list block
exists. The collection schema serves no reverse references. Nothing of this slice is built.

**Admin is metadata (p2/41; Craig, 2026-11-06).** Setup screens are views and take slots like any
page. **p2/41 owns:** the seeded setup views and their assignments, reset and safe mode. **This spec
owns:** the slot mechanism, including `area`, which keeps setup code off member pages (R16).

Dependencies: 04 (profiles), 29 (views, render, `filter_manifest_targets`), 03 (a child list by a
filter on its reference field), 24 (hidden fields), 33 (the manifest's version and `manifest.changed`).
35 edits these views but does not block this slice; 19's generic editor edits assignments.

## 2. Behavior to keep

Reference truth first: **assignments are inert today.** The UI passes the OIDC user id as the
profile id (`UI/pages/app/ObjectDetailPage/ObjectDetailPage.tsx:402`, `UI/context/AuthContext.tsx:197`),
`isDefault` has no column, and `!a.profileId` cannot match a `NOT NULL` column (V1:1235). In
practice every user gets the collection's oldest default DETAIL layout
(`UI/hooks/usePageLayout.ts:210`). The job kept is the intended one: a page per profile.

### Record pages

| # | Rule | Reference |
|---|---|---|
| R1 | With no applicable `detail.page` assignment, the record page shows what it shows today: the display value as `h1`, every field the caller may see, inline edit, Edit, More actions. | `ObjectDetailPage.tsx:906`; p1/11 |
| R2 | **Replaced by [p8/23](../p8/23-record-page-work-surface.md) R1–R4.** The default page shows the related lists the parent collection names in its `relatedLists` attribute, not one per reverse reference. `GET /api/collection-definitions/{name}` serves that list (with `keyFields`) to a member without setup access. | `ObjectDetailPage.tsx:541-596` |
| R3 | A `detail.page` assignment replaces the default with a published view. The view's root data block is `kn.record-detail` with `collection` as a literal equal to the assignment's and `id` bound with `{"$route":"id"}`; otherwise the write is refused (`slotViewMismatch`). | `ObjectDetailPage.tsx:402` |
| R4 | `kn.record-detail` gains the descriptor slots `header`, `body`, `tabs`, `rail`, each default when empty, and joins `view`. Children get the record through block context, one read per mounted block, under the caller's ordinary API. No privileged read. | spec p2/09 → 34; 29 R9 |
| R5 | `kn.record-section`: `title`, `columns` 1–4 (default 2), `collapsed` (default false), child `kn.record-field` and other blocks. A section with no visible child renders nothing: in the `tabs` slot it is no tab, and in a group it is no group tab. Collapse state persists per browser, keyed by tenant, view and node id. | `UI/components/LayoutFieldSections/LayoutFieldSections.tsx:221-233`, `KC/detail/FieldSection.tsx:52` |
| R5a | **A refused field is never hidden by a collapsed section.** When a form focuses a field (a client check, a rule, a server's refusal, a wizard's return to a step, or a link of the error summary), the core first opens every collapsed `kn.record-section` around its control. It opens for this page only: `ui.layout.collapsed` keeps the user's choice. The other sections stay as they are. | none: a refused save on a long form showed nothing (2026-12-28) |
| R6 | `kn.record-field`: `field` (name, literal, a by-key reference into the collection), `label`, `help`, `span`, `readOnly`, `required`. It renders the field's formatter and inline edit under the same rules as `RecordDetail`. An unknown field is a publish error and a local placeholder at runtime. | `LayoutFieldSections.tsx:109-111`, `tree service:403` |
| R7 | Layout never widens access. A field the caller may not read renders nothing (24, `visibleFields`); `readOnly` only narrows; `required` only adds a client check; a field left off a page is still readable through the API. Hiding is presentation. | reference bugs 2, 3 below |
| R8 | `kn.record-header`: `titleFields`, `avatarField`, `metaFields`. Title fields are joined by a space, falling back to the display value. Empty meta values drop. | `KC/detail/RecordHeader.tsx:58-109`, `ObjectDetailPage.tsx:696` |
| R9 | `kn.related-list`: `collection`, `field` (its reference to this record, which must target this collection), `columns`, `sortField`, `sortDirection`, `limit` 1–200 (default 5), `title`. It is a list filter on the reference field (03), so the child's own authorization applies. When more rows exist it links to the full list by route, filtered on `field` equal to this record's id: the list route's URL state `filter` (p2/28), shown on the list as a removable filter chip. A caller without read on the child sees nothing. | `UI/pages/ResourceDetailPage/DetailTabBar.tsx:186-218`, `UI/components/RelatedList/RelatedList.tsx:558` |
| R10 | Only a field that exists may be placed, and only once per view (`VIEW_FIELD_DUPLICATE`); section `columns` is 1–4 and a field's `span` is at most its section's `columns`; `limit` is in range; unknown keys are refused. Errors use 29's `VIEW_INVALID` pointer form. | `W/service/PageLayoutTreeService.java:370-553` |
| R11 | A `form.page` assignment replaces the default form with a published view of `kn.record-form` holding `kn.record-section` and `kn.record-control` children. Fields left off still exist: a required field left off is a publish error (`VIEW_FORM_REQUIRED_FIELD_MISSING`), so a form can always save. Applies to new and edit. Without one, the flat form stays. | `UI/components/record/form/RecordForm.tsx:384`; reference bug 3 |
| R12 | A view that fails at runtime shows 29's node-local error, not a blank page. A `detail.page` or `form.page` view the caller loses, or that answers `VIEW_NOT_FOUND`, falls back to the default page, which R7 keeps safe. | 29 R7, R8 |
| R13 | Inline edit in a view keeps `If-Match`; a `409` reloads and offers the existing conflict dialog. | `ObjectDetailPage.tsx:456` |

### Slot assignments

| # | Rule | Reference |
|---|---|---|
| R14 | `ui-slot-assignments` is a tenant config type with natural key `name` (route-name grammar; tenant rows start `tenant.`; a module's own package apply may also create names under `<moduleId>.`, spec p4/08 C13), through the generic record API, pipeline, history and outbox. Attributes: `slot`, `area` (`app` or `setup`, default `app`), `collection` (nullable), `profile` (nullable), `target`, `title`, `sortOrder` (default 0), `active` (default true). Writes need `CUSTOMIZE_APPLICATION`; reads need `VIEW_SETUP`. | ROADMAP §4; README Cut or merged |
| R15 | Slots are `detail.page`, `form.page`, `detail.tab`, `detail.rail`, `detail.actions`, `list.toolbar`, `form.section`, `shell.header`, `shell.overlay`. The first seven need a `collection`; the two shell slots refuse one (`slotScope`). `detail.tab` needs `title`. | README row 34 |
| R16 | `target` is `{kind:"view",ref}` or `{kind:"component",ref,params}`. Pages take views only. `detail.actions` and `list.toolbar` take components only. A component needs placement `slot` (C2). A view must be published and active while the row is active (`slotTargetInactive`, on the row and on the view: unpublishing an assigned view is refused too). `$route` is the only binding in `params`. `ref`, `collection` and `profile` are restrict edges of the graph. An assignment with `area: setup` may name setup code or a view of area `setup` (p2/41); one with `area: app` may not (`slotSetupCode`, as p2/33 R20), since one collection's slot would otherwise pull setup code onto a member's record page. | 09a; p2/33 C7, R20 |
| R17 | Resolution for one caller. **Single slots** (`detail.page`, `form.page`): the row with this collection and the caller's profile wins, else this collection with no profile, else the default. Two active rows with the same slot, collection and profile are refused (`slotDuplicate`). **Multiple slots:** every active row with no profile or the caller's profile, by `sortOrder`, then `name`. | `usePageLayout.ts:168-201`, order kept without record type |
| R18 | The manifest gains the relationship `slotAssignments`, always included: only the rows R17 applies to this caller, after `filter_manifest_targets`. Rows of area `setup` come only to a caller the manifest gives a setup route. A view the caller may not render is absent, and a single slot falls to its next candidate. Other profiles' rows never reach the caller. The stamp and `manifest.changed` cover it (p2/33 R25, R26). | ROADMAP §5; annex G05 |
| R19 | Slots render only on a route that asks, `target.params.slots: true`, and only rows of that route's area. Seeded `core.app.records`, `.record`, `.record-new` and `.record-edit` set it with area `app`; seeded setup record routes set it with area `setup`. An app assignment therefore never changes a setup screen, and the reverse. A setup screen broken by its own assignment has p2/41's safety net. | admin variant: `UI/pages/ResourceDetailPage/ResourceDetailPage.tsx:754`; p2/41 |
| R20 | `detail.actions` items join More actions, after the route's `actions`, by R17's order. `kn.action-button` (placements `view`, `slot`): `label`, `icon`, `route`, `params`; navigate only in Phase 2, by route name. A component receives no token and no action power beyond its descriptor. | README Cut or merged; `UI/components/QuickActions/QuickActionsMenu.tsx` |
| R21 | `detail.tab` items are tabs after the view's own tabs; deep link with `?tab=<name>`. `detail.rail` items stack in the rail, which appears only when it has content. `list.toolbar` items sit in the list's toolbar. `form.section` items render after the form's fields. | `ObjectDetailPage.tsx:285`, `:984`; `UI/components/ListViewToolbar/ListViewToolbar.tsx:93` |
| R22 | `shell.header` items render in `AppChrome`'s header before the user menu, `shell.overlay` after `main`. Each has its own error boundary. App chrome renders rows of area `app`, setup chrome rows of area `setup`. An unknown component shows the visible placeholder. | ROADMAP §4; reference is hard-coded: `UI/App.tsx:699`, `UI/shells/EndUserShell/EndUserShell.tsx:108` |
| R23 | A member's walk through record pages with assignments loads nothing under `/ui/setup/`. | 09a, Q6 |
| R24 | Assignment count is a quota, `quota.ui-slot-assignments`, default 1000. Writes take the tenant fence of annex p2/29, because they feed view admission. | p2/06; annex |
| R25 | An open shell applies an assignment change within 5 seconds, as a route change (p2/33 R28). A mounted record page remounts only if its own slot changed. | p2/33 |
| R26 | `ui-views` and `ui-slot-assignments` apply by natural key: applying the same files twice changes nothing and the plan is empty (31). This is the layout tree's idempotence. A bad item is refused with a `source.pointer`, and nothing is applied. | `PageLayoutTreeService.java:31`, `:465`; `core.ui-meta.layout-tree-api` |
| R27 | Tenant isolation: a foreign row id answers `404`. | rule 4 |

Admin UI: `core.slot-assignments` at `/slot-assignments`, seeded permission
`CUSTOMIZE_APPLICATION`, category `userInterface`, is a seeded view over slice 19's generated list
and form (design call 7), with a filter by collection and slot. There is no bespoke page. The collection's page links "Record page" to the
builder (p2/35 R16).
Amended by p8/38 C1: the screen left the hub and `/slot-assignments` redirects to `core.collections`; a
collection's assignments are edited on its Pages screen, all of them at `/config/ui-slot-assignments`.

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | No `page-layouts`, `layout-sections`, `layout-fields`, `layout-related-lists`, `layout-assignments`, no `/api/page-layouts/**` tree routes. One view plus one assignment per page. | yes | README Q1c. |
| C2 | `component.v1` adds placement `slot`, opted into per component (`kn.action-button`, then module components). `record-action` stays for route `actions`. New blocks in `@kn/blocks`: `kn.record-section`, `kn.record-field`, `kn.record-control` (view form), `kn.record-header`, `kn.related-list`, `kn.action-button`. `kn.field-value` stays code-only: its `field` object cannot be metadata. | catalog | README says "FieldValue"; a view needs a name-keyed block. |
| C3 | Profile assignments work. Today they never match. | yes | Intended job; bug. |
| C4 | The form has its own view, and the detail view does not drive it. Today one DETAIL layout drives both, and `layoutType` EDIT is ignored. | yes | A form tree needs controls and required-field checks that a display tree lacks. Phase 7 migration writes two views per layout. |
| C5 | A required field left off a form is a publish error. Today it silently fails at save (bug 3). | yes | The form must be able to save. |
| C6 | `required` and `readOnly` are explicitly client presentation. Today their inline overrides miss (bug 4). | yes | Security is 24's. |
| C7 | Columns are 1–4 everywhere. Today 4 in the tree and detail, 3 in editor and form. | yes | One limit. |
| C8 | A view can suppress related lists by listing its own. Today a layout without them still gets auto tabs (`ObjectDetailPage.tsx:584`). | yes | Admin intent wins. |
| C9 | Assignments resolve on the server into the manifest. Today the client reads all of them. | no | Other profiles' rows stay private; no extra request. |
| C10 | Rail content is views and components, with live record data. Today rail blocks are static config and get no record (`KC/detail/RailRenderer.tsx:18`). | yes | Same job, real data. |
| C11 | Shell items are data. Today they are hard-coded. | yes | ROADMAP. Phase 2 supplies the mechanism and `kn.action-button`; inbox counts and AI chat come with their modules. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `style`, `sectionType`, `tabGroup`, `tabLabel`, `defaultFilter`, `defaultSort*`, `defaultRowLimit`, MINI, EDIT, LIST layout types | No runtime reader. | `UI/hooks/usePageLayout.ts:40`; survey of `UI/` |
| Record-type key on assignments | `core.metadata.record-types` is `later` (1 tenant, 5 rows). An added nullable key needs no migration. | README → Not in Phase 2 |
| `condition`, `evaluationOrder` on assignments | Never evaluated by the UI. | `UI/pages/PageLayoutsPage/components/AssignmentRulesEditor.tsx:225` |
| Conditional layout rules | Lifted: [p8/24](../p8/24-conditional-record-blocks.md) builds them as the node member `visibleWhen`. | 1 tenant, 1 rule |
| Live visibility rules on a form | They store a field id and evaluate `record[name]`, so they never see a value (`VisibilityRuleEditor.tsx:123`, `KC/LayoutRenderer/visibilityRule.ts:15`). A saved-record rule works through 29's control source. A live form binding would widen 29's closed binding set. | see Q2; lifted by [p8/24](../p8/24-conditional-record-blocks.md) |
| Rail kinds `metadataCard`, `statStrip`, `scoreCard`, `tagsCard`, `aiCard`, `timeline` | Static config with no record; `aiCard` actions are no-ops. `timeline` returns in 30. | `RailRenderer.tsx:18,58` |
| Quick actions `update_field`, `log_activity`, `send_email`, `run_script` | The row stays `later`, 0 rows. Navigate now; flows in Phase 3. | README Q1a |
| The layout editor pages and client-side eight-step save | Replaced by 35 and one `PATCH`. | `UI/pages/PageLayoutsPage/PageLayoutsPage.tsx:472` |
| Notes and attachments tabs | `files.notes`, `files.attachments` are `later`. | inventory |
| History and activity | Slice 30 supplies them as parts of `kn.record-detail`, after the slot items: a slot row needs a `collection` (R15), so no seeded row can cover every tracked collection. | README row 30 |

Reference bugs not kept: 2, detail skips `isFieldVisible` in the layout path
(`ObjectDetailPage.tsx:525` vs `:896`); 3, `requiredOnLayout` shown but not validated, and hidden
fields still save (`UI/components/record/form/useRecordFormState.ts:193`); 4, overrides keyed on a
field the hook never sets (`LayoutFieldSections.tsx:169`). Phase 7's `kn-migrate-from-kelta` maps
each live attribute: heading → `title`, columns → `columns`, collapsed → `collapsed`, label and
help overrides → `label`, `help`, related-list attributes → `kn.related-list`, `headerConfig` →
`kn.record-header`.

## 5. Product decisions

Both resolved by Craig on 2026-11-06, each as recommended.

**Q1. Forms get their own view (C4).** Admins who rearrange a page also rearrange its form if they
want both, where one layout drives both today. The builder offers "start from the detail page".
Deriving a form from the detail view was refused: it gives implicit meaning to a view tree and
cannot express form-only needs.

**Q2. Live show/hide on a form stays out of Phase 2** (§4), since today's rules do not work and
tenants' forms already run without them. A reviewed `$form` binding joins 29 when a tenant needs one.

*Lifted 2026-12-21 by [p8/24](../p8/24-conditional-record-blocks.md): the node member `visibleWhen` reads
the form's live values; `$form` does not ship.*

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `tests/record-pages.spec.ts › with no assignment the generated page renders` | ui-runtime |
| R3, R10, R16 | `tests/record-pages.spec.ts › the validator refuses a bad page or assignment` | ui-runtime |
| R4, R5, R6, R8, R9 | `tests/record-pages.spec.ts › an assigned view arranges the record page` | ui-runtime |
| R9 | `tests/record-pages.spec.ts › show all opens the child list filtered to this record`; kn-ui-core `query::tests::reference_query_is_the_lists_url_filter` and the fixtures `kn.record-detail.json`, `kn.related-list.totals.json`, `kn.related-list.nested.json` (the link's `query`); `@kn/blocks` `RecordPage.test.tsx › links show all to the child's list filtered on the reference to this record (R9)` and `› follows the core model's link query on show all`; `@kn/mcp-view` `host.test.ts › a link's query joins the URL`; kn-apple `CoreRuntimeTests.aFollowedLinkKeepsItsQuery`, `FixtureWorkspaceTests` (`coreTarget`'s `query`) | ui-runtime, repos |
| R5 | kn-protocol `ui/conformance/render/models/kn.record-detail.slots.json` (the detail's empty `empty` tab and the group's empty `g-three` are not offered) | conformance |
| R5a | kn-ui-core `record_form::tests::a_refused_field_opens_its_collapsed_sections_and_takes_focus`, `a_client_refusal_opens_collapsed_sections`, `a_refused_wizard_opens_the_sections_of_the_step_it_returns_to`; `@kn/blocks` `RecordForm.node.test.tsx › a refused field in a collapsed section opens the section and takes focus`; `tests/record-pages.spec.ts › a refused save focuses its field and opens the section around it` | unit; ui-runtime |
| R7 | `tests/record-pages.spec.ts › a section whose fields the caller cannot read is not shown` (renamed by spec ops/ui-portability R18) | ui-runtime |
| R11 | `tests/record-pages.spec.ts › an assigned form saves and refuses a missing required field` | ui-runtime |
| R12 | `tests/record-pages.spec.ts › a lost view falls back to the default page` | ui-runtime |
| R13 | `tests/record-pages.spec.ts › inline edit in a view keeps if-match` | ui-runtime |
| R14, R24, R27 | `tests/record-pages.spec.ts › assignments are admin config` | ui-runtime |
| R15, R17, R18 | `tests/record-pages.spec.ts › a profile gets its page and only its rows` | ui-runtime |
| R19 | `tests/record-pages.spec.ts › setup screens take only setup slots` | ui-runtime |
| R20, R21 | `tests/record-pages.spec.ts › action tab and toolbar slots render in order` | ui-runtime |
| R22, R23 | `tests/record-pages.spec.ts › shell slots render and load no setup code` | ui-runtime |
| R25 | `tests/record-pages.spec.ts › an open page follows an assignment change` | ui-runtime |
| R26 | `metadata-contract/` round trip for both types, when 31 lands; idempotence by `tests/record-pages.spec.ts › the same write twice changes nothing` | ui-runtime, metadata-contract |
| Internal | SDK `record_section_hides_when_empty`, `record_field_never_widens_access`; core `slot_resolution_precedence`, `manifest_filters_other_profiles_rows`, `slot_writes_take_the_tenant_fence`; shell `slot_item_error_stays_local` | repos |

## 7. Contracts and handoff

Protocol first: `ui-slot-assignments.v1` config type and target schema; `ui-manifest.v1` relationship
`slotAssignments`; `component.v1` placement `slot`; descriptor slots and majors in `@kn/blocks`
(a change to `kn.record-detail` is minor: every new slot is optional); the collection schema's
`relatedLists`; `errors.yaml` codes (`slotViewMismatch`, `slotScope`, `slotSetupCode`,
`slotDuplicate`, `slotTargetInactive`, `VIEW_FIELD_DUPLICATE`, `VIEW_FIELD_UNKNOWN`, `VIEW_FORM_REQUIRED_FIELD_MISSING`); quota
`quota.ui-slot-assignments`. Seeded rows: `slots: true` on four `core.app.*` routes,
`core.slot-assignments`, and `slots: true` on the setup record routes (their views are p2/41's). A pure `defaultRecordView(schema)` (in kn-ui-core since 2026-12, `record_view.rs`, exported by `@kn/ui-core`; it was `@kn/blocks`') gives 35 its starting
definition; the runtime default stays `kn.record-detail` with empty slots, so a new field appears
without a stored view.

Update when built: `ROADMAP.md` layouts in core-ui-meta, spec p2/30's use of the tab and rail slots.

## 8. As built

- **Field codes.** `errors.yaml` takes camelCase constraint codes, so the slot codes are `slotViewMismatch`, `slotScope`, `slotSetupCode`, `slotDuplicate` and `slotTargetInactive`. Record block diagnostics answer `422 VIEW_INVALID`, with the code in `meta.diagnostic`.
- **`kn.record-control`.** `kn.field-control` is a code-only key whose `field` is an object, so the view control has its own key.
- **`kn.record-list` in Phase 3** (spec p3/12 C11): a `fixedFilters` value may be `{"$user": "id"}`, `rowParams` may name a to-one relationship, `title` binds `$message`, and the list follows its collection's realtime events wherever it renders.
- **`routes` and `slots`.** `routes` is optional on `kn.record-detail` and `kn.record-form`: a view takes them from the host route. `slots` is a declared boolean prop of those two and `kn.record-list`. A `view` route that asks (the seeded setup record routes) gives its slots to the view's top-level record block that names a `collection`, as the shell's own record pages do: the block takes the route's slot items, and a `detail.page` or `form.page` assignment replaces the view, which stays the fallback (kn-shell `ViewRouteSlots`).
- **Setup code.** No seeded component has `bundle: setup`, so `slotSetupCode` is exercised on a setup view; a component row is a unit test. A component without a `slot` placement, such as `kn.record-detail`, is refused as `slotScope` at `target`.
- **R9, the filtered full list** (2026-12-06). The "show all" link is decided once, in kn-ui-core (`record_page::children_link`): the list route with `{collection}` and the link's `query` `{filter: [{field, op: eq, value: <record id>}]}`, the views-mode list's own URL state (`query::reference_query`, the text `@kn/blocks`' `writeUrl` writes). The line grid's truncated-children link (p8/15 R5) carries the same query. kn-protocol's `kn.record-list.v1` `$defs/link` gains an optional `query`, and `core-input.v1`'s `component` target takes `query` as the `route` and `view` targets do. Each renderer passes the query on: the web's `RouteLink` (`query` joins the `href` and goes to `navigate` as `options.query`; the standalone `RelatedList` builds the same query with `referenceQuery`), kn-apple's `RouteRef.query` into the core's `open` target (`WorkspaceManifest.coreTarget`), and the MCP view app's `workspaceUrl`, which opens the workspace list filtered. The list shows the condition as a filter chip with its remove button (ops/ui-ledger R25); the chip names the parent by its id, not its display value.
- **R5, the empty tab** (2026-12-06). kn-ui-core offers a `tabs` slot section as a tab only when one of its children shows (`record_page::section_shows`), and the same holds for a group's tabs and for the group itself (`relatedGroups`).
- **`core.slot-assignments`** is a seeded record-list route; p2/41 turns it into a view.

**Proof.** kn-core's `authz_it::slots` runs R3, R10, R14–R18, R24, R27 and the tenant fence over HTTP on Postgres. Blocks run in kn-sdk-web's unit and Browser jobs. The shell's slot rendering ran in jsdom only. The black-box file typechecks and has not run: it needs `kn` pinned to kn-core #120, and that pin moves the SDK for every service.
