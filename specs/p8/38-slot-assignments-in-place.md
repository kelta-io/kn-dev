# P8.38 — Slot assignments where the page is edited

> **Status:** 🟡 Built in kn-shell, kn-core and @kn/blocks (2026-12-28); the PR waits for review. Q1–Q4
> decided by Craig, each as recommended (§5). What the build settled: §9.
> **Security slice:** it touches a listed path (`ui-routes.json`, §7), so the PR waits for Craig's
> review (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-shell/` (the block, the builder, the catalog),
> `kn-sdk-web/` (the reference picker, §9), `kn-core/` (seeded routes, views and messages), `kn-protocol/` (generated files), `acceptance/`.
> One PR · **Extractor session:** the session that adds this file · **Implementer session:** a
> different session.
> **Reference:** none needed. [p2/34](../p2/34-record-pages-slots.md) read today's Kelta; this slice
> moves an editor and changes no job.
> **Source checked:** kn-dev `main` at `6569391f1`, on 2026-12-28. Read from the code; nothing was run.

**Depends on:** p2/34 and p2/35 (built), p8/33 (the "Record page" step's template choice).

## 0. Why

A slot assignment is a pointer: for this collection, and optionally this profile, this slot shows
that view or component. The data is needed. Without a `detail.page` row, a designed record page is
never shown. Its own screen, `/slot-assignments`, is a raw list of those rows, away from both the
collection and the page they are about.

| # | Observation | Where |
|---|---|---|
| E1 | The screen is a plain `kn.record-list` of `ui-slot-assignments` over the generic record form. It adds nothing to `/config/ui-slot-assignments`, which every config type has. | `kn-core/metadata/system/records/ui-views.json` `core.slot-assignments`; spec p2/19 |
| E2 | A collection's page links to "Record page" and "Record form", and shows neither what is assigned nor to whom. | `kn-shell/mfe/setup/src/blocks/pages/collections/FieldListEditor.tsx` `RecordMode` |
| E3 | The builder's **Assign** writes the row for every profile only. It cannot make a page for one profile, though the server has resolved one since p2/34 R17. | `kn-shell/mfe/setup/src/blocks/builder/recordPage.ts` `assignRecordPage` |
| E4 | **Assign ignores `area`.** Its lookup filters on slot and collection, while the server keeps one row per area too. On a collection with only a `setup` row (such as `users`), assigning an `app` view patches the setup row's target. With a row in each area it may patch the wrong one. "Record page" can open the wrong area's view for the same reason. | `recordPage.ts` `defaultAssignment`; `kn-core/crates/core-authz/src/slots.rs` `duplicate` |
| E5 | The offer to assign shows only right after a publish. A published view that was never assigned has no way to be assigned from the builder without publishing again. | `builder/store.ts` `offerAssignment`; `ViewBuilder.tsx` `AssignOffer` |
| E6 | The other slots (tab, rail, actions, toolbar, form section, the two shell slots) can be edited only as raw rows, the target as JSON. | E1 |
| E7 | A row dropped from the core package is `ORPHANED` and never deleted, so removing the seeded screen would leave it in every existing tenant. | `kn-core/docs/metadata-package.md` → Loader |

## 1. Scope

Inventory rows: `core.ui-meta.layout-assignments` (stays `complete`), `core.ui-meta.page-builder`
(stays `partial`).

An admin sees and changes a collection's assignments on that collection, and chooses who gets a page
in the builder. The separate screen leaves the setup hub. `ui-slot-assignments`, its rules, its API,
the manifest and what members see do not change. Gate suite moved: `ui-runtime` (`builder`,
`record-pages`).

## 2. Behavior to keep

### The collection's pages

| # | Rule |
|---|---|
| R1 | A new setup route `core.collections.pages` (`/collections/:id/pages`, `CUSTOMIZE_APPLICATION`, no `setupCategory`) targets a view of the same name: `kn.collection-header` over the new block `kn.collection-pages`. The collection page links to it as **Pages**, beside "Record page" and "Record form", which stay. |
| R2 | The block lists every `ui-slot-assignments` row of the collection, active or not, all pages of the result, in three groups: **Record page** (`detail.page`), **Record form** (`form.page`) and **Added parts** (the other five record slots). A row shows who it is for ("Everyone" or the profile's name), its view's or component's display name, its area when that is `setup`, and "Inactive" when it is. |
| R3 | A page group with no active `app` row for everyone says that everyone else gets the generated page, so an absent row is never read as a missing page. |
| R4 | Within a page group, profile rows come first by profile name, then Everyone: the order in which p2/34 R17 picks. Added parts are grouped by slot, then by `sortOrder`, then `name`: the order in which they render. |
| R5 | A row's actions: **Open** (the builder on its view; none for a component), **Change** (R6), **Turn off** / **Turn on** (`active`) and **Remove** (confirmed, naming the collection, the slot and who falls back to what). Every write sends `If-Match`; a `409` reloads the list and says so. A refusal shows the server's detail at the row, and the list keeps what is stored. |
| R6 | **Add** and **Change** open one form: slot, for whom, target and, where the slot takes them, title and order. It offers only what p2/34 R15 and R16 admit: for a page slot, the published active views that are that kind of record page of this collection; for `detail.actions` and `list.toolbar`, components with placement `slot`; for the rest, either. The slot is fixed on Change. A component's params use the builder's `JsonSchemaForm` over its `propsSchema`. The server's rules stay the authority. |
| R7 | The choices come from the server's rows, never a list in the block: slots and areas from the collection definition's `enum`, components from the catalog, profiles from `profiles`. A slot the block has no label for shows its raw name and stays editable. |
| R8 | A row whose name does not start `tenant.` came from a package. It can be changed and turned off like any package row (it then reads "Modified"), and shows its provenance as the config editor does (p2/33 R32, R33). |

### Assigning in the builder

| # | Rule |
|---|---|
| R9 | The offer gains **For**: Everyone (preselected) or one or more profiles. Assign writes one row per choice, one after another. Each choice names the view it replaces, if any, before the press. After a publish the offer opens by itself only while nobody sees the view (§9). |
| R10 | On a refusal the finished choices stay assigned, the offer lists those that failed with the server's detail, and Assign retries only those. The view stays published (p2/35 R16). |
| R11 | A published record page or form always shows where it is used in the builder's bar: "Shown to everyone", "Shown to Sales, Support", or "Not used yet", which opens the same offer without a publish. An unpublished view offers nothing: the server refuses it (`slotTargetInactive`). |
| R12 | **Every lookup is by slot, collection, area and profile**, the key of the server's `slotDuplicate`. An `app` view never changes a `setup` row, or the reverse. An inactive row with the same key is reused and turned on. If several inactive rows match, the first by `name` is. |
| R13 | "Record page" and "Record form" open the active `app` row for everyone. If only profile rows exist, they start the page for everyone as if none were assigned, and leave a view that an active profile row uses to that profile. A profile's page opens from Pages (R5). |
| R14 | A new row for everyone keeps today's name (`tenant.record-page.<collection>`, `tenant.record-form.<collection>`). A profile's adds `.<profile>`, a setup row's adds `.setup` before it, each character the name grammar refuses as `-`. If the name is taken by a row with another key, `-2`, `-3` and so on follow. The profile's part is cut to 40 characters. An added part's row is `tenant.<slot, dots as dashes>.<collection>`. The whole name, suffix included, fits 100 characters. Nothing reads meaning from a name. |
| R15 | A caller who may not read `profiles` gets Everyone only, with no error. |

### The old screen

| # | Rule |
|---|---|
| R16 | The seeded route `core.slot-assignments` stays at `/slot-assignments` as a redirect to `core.collections`, with no `setupCategory`, so it leaves the hub and old links still land. The upgrade table updates it in every tenant that did not edit it. |
| R17 | A tenant that edited the route keeps its own (`KEEP_MODIFIED`), and the screen still works there. The seeded view `core.slot-assignments` therefore stays in the package, unlinked. A tenant that edited only the view gets the redirect and keeps its view, which a route of its own can name. |
| R18 | All assignments of the tenant, and the two shell slots, which belong to no collection, stay editable at `/config/ui-slot-assignments`, reached from the data dictionary. |
| R19 | No stored assignment is written by the upgrade, and the manifest answers the same `slotAssignments` before and after it. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Amends p2/34 → Admin UI: `core.slot-assignments` is no longer a hub screen; its collection-and-slot filters go with it. | yes | E1, E2. |
| C2 | Amends p2/35 R16: Assign asks for whom, and is there whenever the view is published. | yes | E3, E5. |
| C3 | Fixes E4: Assign and the "Record page" step respect `area`. | yes | A bug: it can break a setup screen. |

## 4. Not done here

| What | Why |
|---|---|
| Any change to `ui-slot-assignments`: its schema, rules, resolution or manifest | The model is right. Only its editor moves. |
| Folding an assignment into the view ("used by" on `ui-views`) | One view may serve several profiles, and one collection several views; a page for a profile would need a write to every other view. |
| A write of several assignments in one transaction | R10 reports a partial result, and each row is valid alone. |
| An editor for the shell slots | No evidence of use. The generic editor covers them (R18, Q3). |
| Record actions | `ui-record-actions` (p8/23 Q4) is the richer way to add one. `detail.actions` rows stay supported and listed. |

## 5. Decisions

All decided by Craig on 2026-12-28, each as recommended.

- **Q1. The assignments get a page of their own**, `/collections/:id/pages` (R1). A third tab inside
  `kn.field-list-editor` would put page layout inside the fields block.
- **Q2. The old route redirects** (R16). Disabling it turns old links into Not found, and deleting it
  does not reach existing tenants (E7).
- **Q3. The shell slots get no screen** until a tenant uses one (R18).
- **Q4. E4's fix ships first, in its own PR**, with its unit test (R12, C3). This slice keeps the test
  and extends the lookup to profiles. Built: every lookup takes an area, and a new row's name follows
  R14 (`.setup`, then `-2` and so on); the profile part is still this slice's.

## 6. Test map

Q4's fix came first, with its unit tests in `recordPage.test.tsx` and `RecordPageStart.test.tsx` (`with
rows in the two areas`): R12's and C3's unit half, and R14 for areas.

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3 | `builder.spec.ts › a collection's pages list who gets what, and say when the generated page shows` | ui-runtime |
| R4, R7 | `CollectionPages.test.tsx › orders rows as they resolve`, `› an unknown slot shows its name` | kn-shell unit |
| R5 | `builder.spec.ts › turning off and removing an assignment brings the generated page back`; `CollectionPages.test.tsx › a stale write reloads`, `› a refusal keeps the stored row` | ui-runtime, unit |
| R6 | `builder.spec.ts › a tab and a toolbar button are added from the collection`; `CollectionPages.test.tsx › offers only what the slot takes` | ui-runtime, unit |
| R8 | `CollectionPages.test.tsx › a package row shows its provenance` | unit |
| R9, C2 | `builder.spec.ts › a page assigned to one profile shows to that profile only` | ui-runtime |
| R10, R11, R15 | `recordPage.test.tsx › retries only the refused choices`, `› an unassigned published page can be assigned without a publish`, `› no profile access leaves everyone` | unit |
| R12, C3 | `recordPage.test.tsx › an app page never changes the setup row`; `record-pages.spec.ts › assigning an app page leaves the setup screen alone` | unit, ui-runtime |
| R13 | `RecordPageStart.test.tsx › profile rows alone start the page for everyone` | unit |
| R14 | `recordPage.test.tsx › names are unique and within the grammar` | unit |
| R16, C1 | `record-pages.spec.ts › the old slot assignments link opens collections`; core-model's `hub-entries.golden` loses the entry | ui-runtime, unit |
| R17 | kn-core loader test `an_edited_slot_assignments_route_is_kept` | unit |
| R18 | `record-pages.spec.ts › a shell slot is edited in the config editor` | ui-runtime |
| R19 | kn-core loader test `the_upgrade_writes_no_slot_assignment` | unit |

R9's member check signs in as the member and opens the record; the manifest alone does not prove it.

## 7. Contracts touched and security paths

No hand-written contract changes: no schema, operation, error code or permission.

- `kn-shell/catalog/components.json`: `kn.collection-pages` 1.0.0 (`bundle: setup`,
  `surface: authoring`, placement `view`, `authorPermission: CUSTOMIZE_APPLICATION`; props `id`,
  `viewRoute` and `collectionRoute`), and `kn.field-list-editor` gains the optional `pagesRoute` (a minor version).
- `kn-core/metadata/system/records/`: `ui-routes.json`, `ui-views.json`, `ui-messages.json`.
- `kn-protocol`: the generated package files that embed those records.

Listed path (`.github/security-paths.yaml`): `kn-core/metadata/system/records/ui-routes.json`. The
implementer re-checks the list against the final diff.

## 8. Docs to update

`kn-core/docs/ui-routes.md` (Slot assignments, Seeded views), `kn-shell/CLAUDE.md` (the block and
the builder), `specs/p2/34` (Admin UI, C1), `specs/p2/35` (R16, C2), `specs/p8/README.md` (row 38),
`inventory/features.yaml` (a note on both rows), this status line.

## 9. Built

What the build settled where the rules left room:

- **The offer opens by itself only while nobody sees the view** (R9, R11). A new publish of the page
  Sales already has must not put "Everyone", preselected, one press away. The bar's button opens the
  offer at any time.
- **The form also has "Where"** (`area`, R7), and offers views of `setup` only for a `setup` row, as the
  server's `slotSetupCode` rule asks.
- **Adding a page for someone who has one changes that row** (R12) and says which view it replaces
  before the press, as the builder does.
- **Within a page group, `setup` rows follow the `app` rows** and, for one audience, an inactive row
  follows the active one (R4).
- **A module's or a connected app's own profile is not offered**: it holds no person.
- Making a page for one profile while everyone has one takes a new view from **Views**, then Assign:
  "Record page" opens the page everyone has (R13).
- **Pages has a link back to the collection** (`collectionRoute`): a setup screen's path shows only
  Setup, so nothing else led back.
- **R6 needed a fix in `@kn/blocks`.** `JsonSchemaForm`'s `x-kn-ref` picker put its query in the path,
  which the client refuses, so it never offered a row: a toolbar button's required route could not be
  chosen, here or in the builder's inspector. It now reads every row
  (`JsonSchemaForm.test.tsx › x-kn-ref finds any row by its natural key`).
