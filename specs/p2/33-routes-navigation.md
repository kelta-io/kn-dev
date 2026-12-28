# P2.33 — Routes and navigation

> **Status:** 🟡 Built in kn-protocol, kn-core, kn-sdk-web and kn-shell (§8), R32/R33 included: the routes screen is p2/19's `kn.config-editor` with provenance, the "modified" mark, history, diff and revert. `tests/routes.spec.ts` passed 19 of 19 on a local all-in-one stack (2026-11-07); its R32/R33 cases (§6) first ran on 2026-12-23 and showed an empty Provenance column: the config items API served a raw UUID `recordId` (fixed the same day, §8). None has run in a gate run (§8).
> **Repos:** kn-protocol, kn-core, kn-shell, kn-dev · **Extractor session:** spec session of 2026-11-06 · **Implementer session:** p2/33 session of 2026-11-06; not the extractor.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Paths: `UI/` = `kelta-ui/app/src/`, `W/` = `kelta-worker/src/main/java/io/kelta/worker/`.
> **Kelta Next evidence:** read at `origin/main` on 2026-11-06: kn-core `c30839a`, kn-shell `94c8897`, kn-protocol `16ebb01`, kn-edge `3613015`.

## 1. Scope

Inventory rows: none carry `planned: slice p2/33` (`specs/p2/README.md` lists `—`). The nearest row,
`shell.routing`, was built in Phase 1; its `why` says "live-updated on route change", which this
slice delivers.

Today's Kelta compiles every route into `UI/App.tsx`, so an admin can change almost nothing: a
menu item's path, one home override, a custom domain. Kelta Next stores routes as tenant metadata.
This slice makes them editable at runtime and makes an open shell follow the change without a
reload. It lifts `readOnly` on `ui-routes`, adds the write validator, the target kinds `view` and
`external`, the area `portal`, the Routes & Navigation page, and the manifest's `version`. Its
black-box cases are `acceptance/ui-runtime/tests/routes.spec.ts`.

What exists now (kn-core `docs/ui-routes.md`, `crates/core-model/src/ui_routes.rs`):
`ui-routes` is a `config` collection with `readOnly: true`, natural key `name`, and 28 seeded rows.
`ui_routes::check` runs nine package checks at startup and in `migrate`; its header says "Phase 2's
route editing runs the same checks as a validator hook". The kn-shell router builds its tree once
from the manifest (`src/app/Workspace.tsx`, `useMemo`) and `src/router/ShellRoot.tsx` already holds
`useRealtimeCollection('ui-routes')` with the comment "slice 33 rebuilds the router on their
events". `parseTarget` sends `view` and `external` to the placeholder. Nothing named `view`,
`external` or `portal` is implemented in any repo.

**Admin is metadata (p2/41; Craig, 2026-11-06).** Setup screens are views of blocks, and setup rows
are as editable as any other. **p2/41 owns:** the seeded setup views, revert and reset to the seeded
default, and safe mode. **This spec owns:** route writes, the validator, the manifest, and the one
boundary that stays for every row: setup code reaches no caller outside the setup area (R20).

Dependencies: 02 (socket), 09a (manifest, setup bundle), 22 (menus: their editor is a tab of this
page), 29 (view targets, `ViewReader.filter_manifest_targets`, the writer fence). **Added by this
spec:** 25, because the `portal` filter needs the caller type. 25 is in wave 3, so wave 4 is
unchanged.

## 2. Behavior to keep

The reference has few route rules, because its routes are code. Its jobs are in R1–R6; the rules
from R7 on are what makes a tenant-editable route table safe, each traced to ROADMAP → Runtime
routing, spec p1/11 or the Phase 1 package checks.

| # | Rule | Source |
|---|---|---|
| R1 | A signed-in user who opens a path no route matches, or a route they may not open, gets the shell's not-found page inside the chrome. No route name, target or permission is disclosed. | `UI/App.tsx`, `shell.routing`; `src/router/build.tsx` |
| R2 | A tenant can choose the app home. The job is done by the setting `ui.home.route` (p9/08 R12), which the workspace root follows too (p8/35 R2), or by retargeting the seeded redirect row `core.app`; the URL then becomes the target's own path. `core.root`'s own target is followed only by a caller with no home. | `UI/pages/app/AppHomePage/AppHomePage.tsx:84`, `homePage.ts:18` |
| R3 | A custom page is reachable at a stable URL, and a menu links it by route. The seeded `/app/views/:view` from 29 stays; a route row adds a tenant-chosen path over the same view. | `W/service/PageRenderService.java:68`, `UI/shells/EndUserShell/navTabs.ts:15` |
| R4 | An external link opens outside the app. Schemes are `http`, `https`, `mailto`, `tel`; anything else is refused. New tab means `noopener`. | `UI/pages/PageBuilderPage/runtime/urlSafety.ts:15`, `widgets/builtins/link.tsx:35` |
| R5 | A denied page and a missing page look the same (`404`). | `W/service/PageRenderService.java:83` |
| R6 | Only `CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA` may write routes. This is the collection's existing `writePermission`. | `UI/App.tsx:811`; `metadata/system/collections/ui-routes.json` |
| R7 | `POST`, `PATCH`, `DELETE` and revert of `ui-routes` go through the generic record API and the normal pipeline: history, provenance, outbox, `If-Match`, `Created`/`Updated` events. A stale `PATCH` answers `409 STALE_WRITE`. No route-specific endpoint exists. | README row 33; `core_metadata::Pipeline` |
| R8 | A write runs every applicable `ui_routes::check` as a validator hook: schema shape, names, path grammar, reserved first segments (`api`, `auth`, `login`, `ui`, `ws`), `$route` bindings, known permissions (`routePermissionUnknown`), a setup row carries at least one permission (R20). The hub-entry check is not run on a write: a setup row without `setupCategory` is simply not on the hub, and p2/41 deletes the name list `NOT_HUB_ENTRIES`. Each failure answers `400` with its field code and `source.pointer` at the attribute; several failures are all reported, and nothing is written. | `crates/core-model/src/ui_routes.rs` |
| R9 | The shell's own paths `login` and `auth/callback`, and the edge's reserved segments `internal` and `actuator`, are refused as a first segment too. `RESERVED_FIRST_SEGMENTS` gains the last two: today's list lacks them, and the edge answers before the shell for those segments (`routing::is_reserved_after_slug`). Code `routePathReserved`. | `kn-edge routing.rs`, `kn-shell src/boot/tenant.ts` |
| R10 | Two enabled rows may not match the same URLs (`/a/:x` and `/a/:y` collide; `/a/new` beside `/a/:x` does not). The check covers the whole tenant, on create, on update and on enable. Code `routePathCollision` at `path`. Two concurrent writes that would collide leave one success and one refusal, because route writes take the tenant fence (R21). | `no_two_enabled_rows_share_a_pattern` |
| R11 | Target kinds. `component`: a catalog key with placement `route`; `target.params` validate against its `propsSchema` with 29's validator. `redirect`: a route name, enabled, whose path parameters are all parameters of this row (`routeParamUnbound` otherwise). `view`: a `ui-views` name that exists, active and published when the route row is enabled (`routeTargetUnavailable`). `external`: R13. | spec p2/09 → 33; p2/29 |
| R12 | `ref` of `view` is a restrict edge of the config graph: a referenced view cannot be deleted (`409 IN_USE`, `meta.dependants`). Unpublishing or deactivating a view is allowed; the manifest then drops the route for every caller (R17). | `docs/config-types.md` G2; annex `filter_manifest_targets` |
| R13 | `external` is `{"kind":"external","url":"<absolute url>","newTab":<bool, default true>}`, with no `ref` and no `params`. The URL has scheme `http`, `https`, `mailto` or `tel`, at most 2048 characters, no userinfo, and is absolute: `//host` is refused (`routeExternalInvalid`). The row's path has no parameters. Allowed on `area: app` and `portal` only. | R4; reference bug: `urlSafety.ts:32` passes `//host` |
| R14 | Opening an `external` route's path replaces the history entry and leaves the app. A menu or `RouteLink` to it opens the URL directly, in a new tab with `noopener` when `newTab` is true. A bad URL in the manifest shows the placeholder, never a navigation. | R4 |
| R15 | Disabling a route that an enabled redirect names answers `409 IN_USE` with the redirect in `meta.dependants`. A redirect's target must be enabled. A redirect cycle is refused (G5, already bound: `may_close_required_cycle("ui-routes")`). | README row 33; `guards/references.rs:349` |
| R16 | Setup rows have no frozen attributes. `target`, `permissions`, `chrome`, `area`, `path` and the rest change like any row's, and a setup row may be disabled or deleted, within R8, R15 and R20. The same holds for a package row of any area: a deleted package row stays deleted across upgrades (`KEEP_DELETED`), and an edited one is kept (`KEEP_MODIFIED`). Nothing here stops an admin breaking their own setup screens; the safety net is revert (19), reset to the seeded default and safe mode, which p2/41 owns. | Craig, 2026-11-06; `docs/metadata-package.md` |
| R17 | The manifest holds a row only when all of these hold: enabled; the caller may open it (any-of `permissions`); its `area` is open to the caller's type (R19); a `view` target passes `filter_manifest_targets`. A row that fails is absent, so nothing about it reaches the caller. `permissions` empty still means any signed-in user, never anonymous. | `ui_manifest::document`, annex §2, G05 |
| R18 | Tenant-created rows have names starting `tenant.` (`routeNameReserved` otherwise; a module's own package apply may also create names under `<moduleId>.` with paths under `/m/<moduleId>`, spec p4/08 C13). A package upgrade therefore never collides by name. A package row may be edited; the loader then keeps it (`KEEP_MODIFIED`). | `docs/metadata-package.md`; precedent `is_tenant_key` in `field_types.rs` |
| R19 | Areas are `setup`, `app`, `portal`. Any other value answers `routeAreaUnknown`. `INTERNAL` callers get `setup` and `app`; `PORTAL` callers get `portal` only. A `SERVICE` caller gets an empty route list. There is no browser portal sign-in before Phase 5, so Phase 2 proves this through the manifest with a `PORTAL` user's PAT (design call 8). | README row 33; spec Q1 |
| R20 | Setup code reaches only setup routes. A route whose area is not `setup` may not name setup-bundle code: as `target.ref`, as a `params` string (the router loads any string a bundle exposes), as `chrome: setup`, or through a `view` target of area `setup` (`ui-views.area`, p2/41). Code `routeSetupCode`. p2/41 keeps blocks and area consistent: an `app` view cannot hold a setup block (`422 VIEW_INVALID`, diagnostic `VIEW_SETUP_CODE`). A setup row keeps at least one permission (`routeSetupPermission`). Otherwise a tenant row could make a member's browser load the bundle. Rows can change outside the validator (a database update), so the manifest applies both checks at read and drops the row. The catalog entry says which bundle owns a key (C7). | 09a, Q6; `bundleKeysOf` in `src/router/build.tsx` |
| R21 | Every route write takes the ordered per-tenant security-metadata fence of annex p2/29 before row locks and publishes through that transaction's outbox, because routes feed view admission. | p2/29 → writer order |
| R22 | The number of rows is a quota: `quota.ui-routes`, default 500, enforced by the pipeline's quota stage (`409 QUOTA_EXCEEDED`), since the manifest is unpaged. | 09a "caps their number"; p2/06 |
| R23 | A package upgrade that adds a row colliding with an enabled tenant row installs it with `enabled: false` and `migrate` warns, as `warn-tenants-on-edge-segments` does. The tenant's URL keeps working. | `docs/metadata-package.md` |
| R24 | `ui-routes` config reads need `VIEW_SETUP` (collection `readPermission`). A member reads routes only through the manifest. | annex G05; C3 |
| R25 | `GET /api/ui/manifest` adds `data.attributes.version`: a lowercase hex SHA-256 of the caller's canonical document without `links`. It is per caller, so it discloses nothing. Equal documents give equal stamps; any change of a row the caller receives, from any slice's relationship, changes it. | README row 33; 09a "Later members" |
| R26 | One server frame tells a shell to re-read: `{"type":"manifest.changed"}`, no id, no collection, sent to every socket of the tenant. Core sends it after any committed change to a manifest input (`ui-routes`, `ui-setup-categories`, later `ui-menus`, `ui-themes`, `ui-slot-assignments`) and after an authorization recompute that changes a caller's scope. Bursts coalesce per tenant within 250 ms. | p2/02 C17 (changed: C3) |
| R27 | An open shell re-reads the manifest on that frame, on socket resync, when the tab becomes visible, every `ui.manifest.recheck-seconds` (client setting, default 60, only while the socket is down or the setup host is mounted, p2/41 R11), and once before showing not-found for an unmatched path. Reads are single-flight. If `version` is unchanged, nothing happens. | ROADMAP "version stamp guards against a missed event" |
| R28 | A healthy open shell reflects a saved route within 5 seconds, with no document reload, and no extra socket. | p2/29 R14's bound |
| R29 | The rebuild keeps the mounted page when the current row's `target` and `chrome` are unchanged: inputs, focus and scroll stay. If only `path` changed, the URL is replaced with the new path (same row name, same parameters). If `target` or `chrome` changed, the page remounts with the new target. If the row is gone for this caller, the page unmounts at once and not-found shows. | ROADMAP "rebuilds the route tree in place" |
| R30 | A failed re-read keeps the current table and retries by the realtime backoff. The table is presentation: each API still authorizes every call, so staleness never grants anything. `401` follows the session rule of boot, with no login loop. | pitfall "authenticated API call during UI bootstrap" |
| R31 | A `redirect` whose target is absent from the caller's table shows not-found. Today it shows the unknown-component placeholder (`RedirectPage`), which names a route the caller may not know. | `src/router/build.tsx` |
| R32 | Routes & Navigation is a seeded view of blocks, not a page: route `core.routes` at `/routes`, area `setup`, target `{kind:"view",ref:"core.routes"}`, seeded permission `CUSTOMIZE_APPLICATION`, category `userInterface`, tabs **Routes** and **Menus** (22's block). Routes lists path, title, area, target, status and provenance, filtered by text and area. An admin edits this screen in the builder like any view. | README row 33; p2/09 "sortOrder 10–30"; p2/41 |
| R33 | The form is slice 19's generated form with one custom block for `target`: kind, then a picker for the component, view or route, or a URL. That block is setup-bundle code with a descriptor; the screen around it is data. Save shows the server's field errors in place. History, diff and revert are 19's. Package rows show their provenance and a "modified" mark. | Design call 7, p2/19, p2/41 |
| R34 | The page is keyboard operable, every control has an accessible name, and axe reports no serious or critical violation. Strings are messages. Pages link by route name. | p1/11 R32, `route-literal-dirs` |
| R35 | Tenant isolation: route rows, manifest and frame are per tenant; a foreign row id answers `404`. | rule 4 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Routes are rows, edited at runtime. Today they are compile-time code. | yes | ROADMAP → Runtime routing; rule 1. |
| C2 | The home override is a redirect row. Today the URL stays `/app/home` and the first page flagged home wins, with no uniqueness. | yes | One mechanism; the last write is well defined. |
| C3 | **`ui-routes` reads need `VIEW_SETUP`, and spec p2/02 C17 is changed.** Today's generic read serves every row to every user, which would disclose private view names and external URLs of routes the caller may not open, the leak annex G05 forbids. Members lose read, so they cannot subscribe to `ui-routes`; one payload-free frame replaces the subscriptions (R26). `ShellRoot` drops its two `useRealtimeCollection` calls. | yes | Tenant rows now carry data the seeded rows never did. p2/02's reason for no channel was that record events suffice; with read closed they do not. One frame also covers menus, themes, slots and permission changes, which p2/02's design could not. |
| C4 | The `external` target has `url`, not `ref`; `ui-route-target.v1` becomes conditional on `kind`, since `ref` is capped at 100 characters. | yes | A URL is not a key. |
| C5 | `//host` is refused. Today it passes as relative. | yes | Reference bug fixed. |
| C6 | Live update. Today connected browsers keep old menus until a full reload (`UI/utils/bootstrapCache.ts:203`). | yes | README row 33. |
| C7 | `component.v1` gains optional `bundle` (`"setup"` or null), generated from `mfe/setup/exposes.json` by `catalog.mjs`. Setup blocks may have placement `view`, so setup views can hold them. | catalog data | R20 needs data; a `core.` prefix proves nothing, since it also names shell pages. |
| C8 | `RedirectPage` shows not-found for an unavailable target (R31). | yes | No disclosure. |
| C9 | Path validation exists. Today `ui_page.path` is only unique and does not route (`W/service/PageRenderService.java:68`). | yes | ROADMAP. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `/app/p/:slug` and the `navTabs.ts` path grammar | Replaced by route rows, `/app/views/:view` (29) and `routeId` (22). | Guiding rule 1; 22 |
| Custom-domain mounts | Phase 8. | `core.tenancy.custom-domains` |
| `profiles` on a route | ROADMAP lists it; the README row does not, and no reference job exists. `permissions` and `area` do the job. An added attribute later needs no migration. | see Q2 |
| `apply_route` MCP command | One `apply` of a config file does it (Cut or merged). | README |
| Offline replica of a page after a `404` | It lets an unpublished page live on. | `UI/pages/app/CustomPage/CustomPage.tsx:95` |
| The `public` area | See Q1. | no reference job |

## 5. Product decisions

All three resolved by Craig on 2026-11-06, each as recommended.

**Q1. Anonymous `public` does not ship in Phase 2.** Today's Kelta has no public pages: `App.tsx`
has only login, unauthorized and callback before sign-in, and nothing reads a `public` flag.
Serving one would need a public manifest read, a change to boot, which p1/11 C4 deliberately
limits ("nothing but the tenant view and discovery before sign-in"), and an exception to approved
p2/29 ("never anonymous"). `portal` ships now, because the gate can prove it through a PAT; `public`
joins with portal sign-in in Phase 5, when a job needs it. Design call 3 says the same of catalog
entries: no value exists that cannot work. The route schema refuses `public` until then. Phase 5 keeps it refused: spec p5/10 Q1 found no job for it and ships portal sign-in without it.

**Q2. Routes have no `profiles` restriction.** ROADMAP's row has one, but tenants have `permissions`
and `area`, and per-profile choices live on slot assignments (34). It would cost one more admission
input for every route read. An added attribute later needs no migration.

**Q3. `PORTAL` callers get only `portal` rows (R19).** Today portal users share `/app`, as the
inventory says. Phase 7 moves each portal tenant's pages onto `portal` rows. Letting `PORTAL` also
see `app` would expose every permission-free internal page to portal users.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R5, R17 | `tests/routes.spec.ts › a route the caller may not open is absent and not found` | ui-runtime |
| R2, R15 | `tests/routes.spec.ts › the app home is a redirect row`; `› a disabled target and a cycle are refused` | ui-runtime |
| R3, R11, R12 | `tests/routes.spec.ts › a tenant path opens a published view`; `› a view a route targets cannot be deleted` | ui-runtime |
| R4, R13, R14, C5 | `tests/routes.spec.ts › external targets accept only safe absolute urls`; `› an external route leaves the app` | ui-runtime |
| R6, R24, R35, C3 | `tests/routes.spec.ts › a member can neither write nor list routes` | ui-runtime |
| R7, R8, R9, R10, R18, R22 | `tests/routes.spec.ts › the validator refuses each bad row and writes nothing`; `› stale writes and concurrent collisions leave one winner` | ui-runtime |
| R16, R20 | `tests/routes.spec.ts › setup routes change like any row and keep a permission` | ui-runtime |
| R19 | `tests/routes.spec.ts › a portal caller gets only portal rows` | ui-runtime |
| R20 | `tests/routes.spec.ts › a member route cannot pull setup code` | ui-runtime |
| R25 | `tests/routes.spec.ts › the stamp follows the caller's document` | ui-runtime |
| R26, R27, R28, R29 | `tests/routes.spec.ts › an open shell gains a route without a reload`; `› a renamed path keeps the mounted page`; `› a disabled route unmounts at once`; `› a missed event is caught before not found` | ui-runtime |
| R26, R28 | Core `realtime::it::a_saved_route_sends_the_manifest_frame`, `::a_route_notice_outpaces_a_blocked_metadata_handler` (committed route notice within five seconds while the receiving replica's ordinary config handler remains blocked) | kn-core real SQL/NATS integration |
| R32, R33, R34 | `tests/routes.spec.ts › an admin adds a route on the page by keyboard`; `› a refused target shows at its block`; `› the list shows each row's provenance and the modified mark`; `› an admin reverts a route from its history` | ui-runtime |
| R32, R33 | kn-shell `mfe/setup/src/blocks/routes/routes.test.tsx` (the provenance column and line, a refused provenance read, the target block by kind, start values, the target model); kn-sdk-web `RecordList.test.tsx › adds a host's extra columns after the field columns, before the actions` | kn-shell, kn-sdk-web unit |
| R20, R21, R23, R30, R31 | Internal (required before Built): core `route_write_takes_the_tenant_fence`, `route_collision_race_one_winner`, `package_route_collision_installs_disabled`, `manifest_drops_setup_rows_that_bypassed_the_validator`; shell `manifest_recheck_failure_keeps_the_table`, `redirect_to_absent_route_is_not_found`, `rebuild_keeps_mounted_page` | kn-core, kn-shell unit |

Also required by the Definition of done: `metadata-contract/` covers `ui-routes` writes, and the
round trip when 31 lands. `acceptance/ui/tests/shell/routes.spec.ts`, `setup-mfe.spec.ts` and
`setup-hub.spec.ts` read `/api/ui-routes`: the implementer checks each reads as a `VIEW_SETUP`
caller after C3.

## 7. Contracts and handoff

Protocol first: `ui-route-target.v1` (`view`, `external`, conditional `ref`/`url`, graph edge),
`ui-route.v1` `area` adds `portal`, `ui-manifest.v1` adds `attributes.version`, `component.v1`
adds `bundle`, the realtime schemas and AsyncAPI add `manifest.changed`, `errors.yaml` adds the
field codes of §2, core's settings add `ui.manifest.recheck-seconds`, core's quotas add
`quota.ui-routes`, and `ui-routes.json` drops `readOnly` and adds `readPermission`.

The router must not lose page state on a rebuild. `createBrowserRouter` cannot remove routes
(`patchRoutes` only adds), and rebuilding it remounts everything. The shell keeps one data router
and swaps its route table through `_internalSetRoutes`, then a replace navigation to the same URL
commits it, flagged `knRebuilt` in the location state so focus and announcements stay still. That
API is private to react-router: `rebuild_keeps_mounted_page` fails if an upgrade breaks it.

Security paths touched: kn-shell `src/realtime/**`, kn-core authz paths. Spec p2/02's C17, X5 and
Used-by note change with this spec: the implementer updates them in the same PR as the frame.

## 8. Built

PRs: kelta-io/kn-protocol#118, kelta-io/kn-core#129, kelta-io/kn-shell#54 and #66 (the rebuild
fix below), kelta-io/kn-dev#356 and the stack-run PR.
`manifest.changed` closes p2/34's R25 and `core.routes` gives p2/35's R24 its setup view.

**Decisions the implementer took**

- Constraint codes are camelCase (`routePathReserved`, …), not the snake_case this spec first
  listed: `errors.yaml` requires `^[a-z][a-zA-Z]*$`. `routeTargetInvalid` joins them, for a
  target whose props fail the component's `propsSchema`.
- `routeAreaUnknown` runs at the normalize stage so `area` keeps its `enum`; it is that write's
  only error, a narrow exception to R8. A path that fails the grammar keeps the generic `pattern`
  code.
- The route rules run for API actors; a package relies on `ui_routes::check` and R23.
- `propsSchema` is checked only when the target changes, on literal top-level props.
- A redirect to itself is `routeTargetUnavailable`. A path change that removes a param an enabled
  redirect needs is `routeParamUnbound` at `path`.
- `url` is a schema type only; core's validator answers `routeExternalInvalid`, and refuses
  `https:example.com`.
- R23's disabled row keeps the package hash, so it reads as modified; the warning is a log line.
- `manifest.changed` watches more than §2 names: `ui-views`, `components`, `collections`,
  profiles, their permissions and `permissions`, since each can change a manifest. A principal
  change sends the frame to the tenant, and the shell coalesces.
- `readPermission` is `VIEW_SETUP` alone, so a `MODIFY_ALL_DATA` holder without it can write but
  not list routes.
- The shell handles `manifest.changed` before the typed event path, so kn-sdk-web did not change.
  A new version also rereads `/api/me?include=permissions`.
- "Setup host mounted" reads as the current row's area being `setup`.
- The page's tabs are the new block
  `kn.setup-tabs` (slots `tab1`…`tab4`), because `kn.tabs` has no view placement. The menus tab is
  a `kn.record-list` of `ui-menus` with the route `core.menus.edit` for `kn.menu-tree`.
- Every exposed setup catalog entry carries `bundle: setup`, pages and actions too, or R20 could
  be passed with a setup page as an app target.
- `core.routes` sits at sort order 20 in the `userInterface` category.

**R32/R33 (2026-12-06)**

- The routes screen is p2/19's `kn.config-editor` (1.3.0) over `ui-routes`: the Routes tab's list,
  `core.routes.new` and `core.routes.edit` are each one node of it. The setup block
  `kn.route-form` and its draft model are deleted; nothing else used them.
- Provenance is every config type's, not the routes screen's: the config editor reads the config
  items API (`GET /api/admin/config/types/{type}/items`, `page[size]=1000`) and joins each item to
  its row by `recordId`, the row's wire id (`uro_…`; a raw UUID until 2026-12-23, so no row joined
  and the column was empty for every type). The list gets a Provenance column ("This workspace", "Core", "Module
  {name}", "Bundle {name}") and an item a provenance line above its form, each with the
  "Modified" badge on a package row the tenant changed. A refused read (`VIEW_SETUP` missing)
  leaves the column empty and never hides the list. `kn.record-list` cannot draw a column that is
  not a field, so `@kn/blocks`' `RecordList` gains the code-only `extraColumns` (a host's columns,
  each a function of the record, after the field columns).
- `kn.config-editor` 1.3.0 also takes `kn.record-list`'s `columnLayout`, `filters` and
  `defaultSort`, so the Routes tab keeps its columns and its path and area filters as data, and
  `startValues`, a new item's starting field values. The new-route view starts `name` at
  `tenant.` and `area` and `chrome` at `app`; the admin types the rest of the name, and the server
  keeps R18's `routeNameReserved`. The old block's generated name
  (`tenant.route-<path words>-<8 hex>`) is gone: a natural key is the admin's to choose.
- The one custom block is `kn.route-target`, a `FieldEditor` the config editor's `fieldEditors`
  names for `target` (as p5/05's MFA rule is for `mfa`), and a view block inside a
  `kn.record-form`. It edits the kind, then a picker (the components placed on `route`, the views,
  or the routes) or a URL and its new-tab switch; a changed kind starts empty, and a view's or
  component's `params` stay. A ref the picker does not list stays shown. The server's field error
  shows below it.
- `permissions` is the generic JSON control, not comma-separated text.
- After a create the editor opens the item (`core.routes.edit`), where history, diff and revert
  are `ConfigHistory`'s; reset to the package's content stays p2/41's `kn.admin-changes`.

**Accepted risks**

- The shell depends on `_internalSetRoutes` (§7).
- The socket stays open with no subscription for the manifest sink. Its backoff resets only on
  `subscribed`, so a long-lived tab with no holds can reach the 30 s jitter; the recheck timer
  covers the gap.
- `ui.manifest.recheck-seconds` allows 3600 in core; p2/29's view gate caps at 300.
- kn-shell's `test/fixtures` keep their older manifest: refreshing them pulls unrelated drift.

**Open**

- The stack run (2026-11-07) used a local `kn` image whose `kn/Cargo.toml` patched every kn-core
  crate to kn-core#129's branch, kn-shell built from #66's branch, and `acceptance/gate/fixtures.sh`
  for the accounts, plus a `PORTAL` user with an admin-minted token. With one worker all 19 cases
  passed. It is not gate evidence: `kn` is not pinned to a released Core yet, which needs a kn-core
  release and kn-identity and kn-notify on it first.
- Gate run 42474510326 (2026-11-08, both topologies), three cases. `› a member route cannot pull
  setup code` named `core.setup-hub`, which p2/41 removed from the catalog, so the write answered
  `routeTargetUnavailable`; it now names the setup key `kn.setup-directory`. `› an open shell gains
  a route without a reload` wrote the route while the shell's boot manifest read was in flight (the
  read began before the write and answered after it, and the socket opened after the write), so
  the shell booted without the route and missed its frame; the case now waits for the booted
  chrome. kn-shell has the same race open for a real user: `UnmatchedPage` (`src/router/build.tsx`)
  rechecks through a watcher that `Workspace` starts in a parent effect, so a not-found at first
  mount settles without a read, and a later `popstate` with the same `location.key` never rechecks;
  and the socket's first open does not re-read the manifest written between the boot read and the
  subscription. `› an admin adds a route on the page by keyboard`: the form's `POST /api/ui-routes`
  answered 400 and the logs do not say which field; the case now asserts the reply's status with its
  body, so the next run names it. Open.
- The run settled four cases: `core.setup-hub` is placed on routes only, so the setup-block view
  uses `kn.builder-palette`; `kn.input` is not view-placeable, so the rename case marks the
  heading's element instead; the missed-event case waits for the shell to boot before it goes
  offline; the keyboard case names the `New` link exactly. It also found a shell bug: a renamed
  path remounted the chrome, because React Router renders the root's fallback while a matched
  route still has `lazy` (kn-shell#66 loads the mounted routes first).
- With eight workers, the defaults refuse part of the run: `tenancy.request-concurrency` (10 per
  process, p2/06) answers `503`, and with it raised, writes queued on the tenant's metadata lock
  pass the suite's 5 s request timeout on a loaded host. A gate run of this suite needs fewer
  workers or a higher limit.
- `metadata-contract/` gains the `ui-routes` builder, so its validator cases cover route writes
  on the first stack run. The round trip follows slice 31.
