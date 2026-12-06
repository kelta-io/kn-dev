# P2.22 — Menus by route id, favorites, command palette

> **Status:** 🟡 Built except the open rows below (2026-11-06). C7 and C15 pass: `› the editor keeps a nested group`
> passed twice on p2/41's seeded `core.menus.edit` (2026-11-07, local all-in-one stack: kn-core `main` with kelta-io/kn-core#153 plus #154, kn-shell `5cb10a6`).
> On that stack `› sources expand for the caller` (no `served` items for the source) and `› the
> switcher changes the nav and the choice follows the user` (no `nav-item-second-home`) failed: open. R2–R4 and C4's user value:
> the server side is built (spec p2/23's settings half); the shell does not write `ui.nav.menu` yet,
> and their browser cases have not run. `shell.density` needs slice 23's density.
> Gate run 42474510326 (2026-11-08, both topologies) failed the same two. `› sources expand` was the
> test: it granted read to the admin's profile, not the member's, and the `collections` source lists
> what the caller may read (no cap); the member cases now take the member grant. The switcher is
> kn-shell: `AppChrome.tsx` keeps the choice in component state and never writes the user value, so a
> second browser opens the first menu (§4 → App switcher: "A choice writes the user value"). Open.
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell, kn-dev · **Extractor session:** p2/22, 23, 28 extraction, 2026-11-06 · **Implementer session:** separate session required
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

## 1. Scope

Inventory rows: `core.ui-meta.menus`; the favorites part of `core.ui-meta.saved-views-favorites`
(spec p2 → Cut or merged). Carried from Phase 1: "menus and menu groups" (`shell.setup-hub`
deferred line) and "favorites on the home page" (`shell.end-user-shell` deferred line); the
command palette (spec p1/11 §4).

Users get the navigation an admin built for their job: a top nav of links and one-level groups,
an app switcher when there is more than one menu, their own favorites in any view that places them, and
Ctrl/Cmd+K to reach any page they may open. A path rename can never break a menu, because items
name routes, not paths. This slice moves `acceptance/ui-runtime/`.

Depends on 09 and 09a (built). `ui.nav.menu`'s user value needs slice 23's server half. The editor
is a view (p2/29, p2/41); the API, the chrome regions, favorites and the palette do not wait for
it. It defines **personal rows** (below), which slices 23 and 28 reuse.

Craig, 2026-11-06: no admin UI is hard coded. Every admin surface is metadata, editable in the same
WYSIWYG editor as any view, and a database update can reconfigure it. `specs/p2/41-admin-as-views.md`
carries that rule and replaces "setup pages are bundle code". Here it means shared `ui-menus` rows
drive all three compiled menus (Regions, below), and the menu editor is a view, not a setup page.

Reference prefixes: UI = `kelta-ui/app/src`; W = `kelta-worker/src/main/java/io/kelta/worker`;
RC = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime`;
DOC = `docs/authoring/ui-menus.md`; NAV = `.claude/docs/specs/_archive/app-platform/3-apps-nav.md`.

### The config type `ui-menus`

One config type holds a menu and its whole tree. `items` is a JSON field, so one row is one file
in the config tree, one history entry, and one atomic write. There is no `ui-menu-items` table and
no tree API (C1).

| Field | Type | Rules |
|---|---|---|
| `name` | `STRING`, natural key | required, ≤ 100, `^[a-z][a-z0-9-]*$`; unique among shared rows |
| `displayName` | `STRING` | required, ≤ 100: the app switcher's label |
| `description` | `STRING` | ≤ 500 |
| `icon` | `STRING` | ≤ 50, a name of kn-protocol's icon set; kn-core refuses any other with `400` `iconUnknown` (kn-dev spec p8/14 R3, R4) |
| `region` | `STRING` | `app` (default), `setup`, `user`: the chrome region it drives; null on a personal row, and never in a request for one |
| `items` | `JSON`, schema `ui-menu-items.v1` | required, default `[]` |
| `enabled` | `BOOLEAN` | default `true` |
| `sortOrder` | `INTEGER` | default `0` |
| `ownerId` | `LOOKUP` → `users` | the collection's `personalField`: null on a shared menu |

`readPermission` is `VIEW_SETUP` or `CUSTOMIZE_APPLICATION`; `writePermission` is
`CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA`. A member reads menus only through the manifest, which
holds nothing the member may not open. A shared row's unfiltered `items` name setup routes, and the
manifest's rule is that a member never learns one exists (p2/09a).

```json
{
  "name": "sales",
  "displayName": "Sales",
  "icon": "briefcase",
  "items": [
    { "key": "home", "route": "core.app.home" },
    { "key": "accounts", "label": "Accounts", "route": "core.app.records",
      "params": { "collection": "accounts" }, "query": { "view": "my-open-accounts" } },
    { "key": "reports", "label": "Reports", "children": [
      { "key": "pipeline", "route": "core.app.records", "params": { "collection": "deals" } }
    ] }
  ]
}
```

An **item** (`ui-menu-items.v1`) is exactly one of a link, a group, a source or an action:

| Member | Link | Group | Source | Action | Rules |
|---|---|---|---|---|---|
| `key` | required | required | required | required | `^[a-zA-Z0-9_-]{1,100}$`, unique in the menu: test ids and diffs |
| `label` | optional | required | absent | optional | ≤ 100, plain text |
| `icon` | optional | optional | absent | optional | ≤ 50 |
| `areas` | optional | optional | absent | optional | a subset of `app`, `setup`: show the item only in those areas |
| `route` | required | absent | absent | absent | a `ui-routes` name: `x-kn-ref` by key, `restrict` |
| `params` | when the route has parameters | absent | absent | absent | exactly the route's `:parameters`, string values ≤ 200 |
| `query` | optional | absent | absent | absent | at most 8 members, names `^[a-z][a-zA-Z0-9]*$`, string values ≤ 500; the shell adds them to the URL |
| `count` | optional | absent | absent | absent | a badge: `{collection, filters}`, one to three `eq` filters whose value may be `{"$user": "id"}`; the shell shows the `_aggregate` count (spec p3/12 C10) |
| `children` | absent | required | absent | absent | one or more links or `collections` sources; a child cannot be a group |
| `source` | absent | absent | required | absent | `collections` or `setup-categories` |
| `action` | absent | absent | absent | required | a name in the catalog below |

Array order is display order. A `ui-routes` rename of `path` changes nothing here, because `route`
holds the row's stable `name`. Personal menus hold links only.

**Sources** keep a menu current without an edit: a generated route or a new collection appears by
itself, as the sidebar and the Phase 1 nav do today. Core expands them in the manifest (below).

| `source` | Expands to | Where |
|---|---|---|
| `collections` | a link to `core.app.records` per active collection the caller may read | top level or in a group |
| `setup-categories` | a group per setup category with a visible route, holding those routes, each by `sortOrder`, then `name` | top level only |

**Actions** are what a menu does that is not navigation. Each is shell mechanism with a stable name,
and it decides when it is available. The catalog is closed, and a new one needs a schema change.

| `action` | Does | Available |
|---|---|---|
| `shell.switch-workspace` | opens the workspace dialog | always |
| `shell.api-tokens` | opens `core.account.tokens` | today's `useApiTokensEntry` rule |
| `shell.theme-mode` | the light, dark, system choice (p2/23) | always |
| `shell.density` | the density choice (p2/23) | always |
| `shell.sign-out` | signs out | always |

### Regions

`region` is how a shared row names the compiled menu it replaces. Regions are the places the chrome
has; a menu cannot add one, so the list is closed. Phase 5's portal chrome adds its own.

| Region | Replaces | Rows | Seeded row |
|---|---|---|---|
| `app` | `ObjectNavigation` in `src/chrome/AppChrome.tsx` | any number; the app switcher chooses | `default`: `core.app.home`, then a `collections` source |
| `setup` | `SetupNavigation` in `mfe/setup/src/SetupChrome.tsx` | at most one | `setup`: `core.setup`, then a `setup-categories` source |
| `user` | the `items` list in `src/chrome/UserMenu.tsx` | at most one | `user`: the items below |

The seeded `user` row reproduces today's menu in order:

```json
[
  { "key": "switch", "action": "shell.switch-workspace" },
  { "key": "password", "route": "core.account.password" },
  { "key": "tokens", "action": "shell.api-tokens" },
  { "key": "setup", "route": "core.setup", "areas": ["app"] },
  { "key": "app", "label": "Back to app", "route": "core.app.home", "areas": ["setup"] },
  { "key": "mode", "action": "shell.theme-mode" },
  { "key": "density", "action": "shell.density" },
  { "key": "sign-out", "action": "shell.sign-out" }
]
```

- A second shared row in `setup` or `user` is `409 UNIQUE_VIOLATION` (a partial unique index). One
  row serves every caller of a region, because the manifest filters it per caller.
- **Lockout guard.** A write is `400` at `/data/attributes/items` when it would leave the `user` row
  without `shell.sign-out`, or the `setup` row without `core.setup` or a `setup-categories` source.
  Deleting the `setup` or `user` row is `409 IN_USE`.
- **Last resort.** A database update can bypass the guard, so the chrome never trusts it. With no
  usable row the shell renders one item: `core.app.home` in `app`, `core.setup` in `setup` when the
  caller has it, `shell.sign-out` in `user`. This replaces Phase 1's compiled collection list.
- A menu grants nothing. Hiding or adding an item leaves every route check and API check as it was.

### Personal rows (shared by slices 22, 23, 28)

Spec p2/08 has `personalField`; no type has used it yet. A row with that field set is a **personal
row**: one user's data in a config type. The rules:

| # | Rule |
|---|---|
| P1 | The generic route `/api/<type>` serves **shared rows only, to every caller**: admins, `VIEW_ALL_DATA` and platform admins included. A narrowing hook on the access stage adds `<personalField> IS NULL` to the read scope, so a get, list, `include`, `_aggregate` and realtime check all miss a personal row. A generic write that sets the field is `400` at its pointer. |
| P2 | `/api/me/<type>` and `/api/me/<type>/{id}` serve **the caller's own rows only**. The server sets the owner; it is never in a request or a response. Another user's id answers `404 NOT_FOUND`. A signed-in caller needs no other permission: portal users and PATs count, as on `/api/me/tokens`. |
| P3 | Personal rows are not in the config items API, the graph, the tree, an export or the setup audit trail, for anyone. |
| P4 | A personal row writes no metadata history and no `ConfigChanged`: nothing caches it, and every read is in the request's transaction. Its writes need no authorization revision. |
| P5 | A personal row's references are checked when it is written (G1). They never restrict a delete (G2 skips personal dependants), because one user's private data must not block an admin or reveal itself in a `409`. A `cascade` reference still cascades; any other reference may dangle, and every reader tolerates a dangling one. |
| P6 | Each type caps the rows and sizes a user may store, by setting. |
| P7 | "Managed by git" (slice 37) does not apply: `block` refuses config writes, and a personal row is not config. |
| P8 | Deleting the user deletes the rows (`ON DELETE CASCADE`). A move to `ANONYMIZED` deletes them in the same transaction: a saved filter can hold personal data. |

### API

Generic record routes on `ui-menus` serve shared menus (P1), with `_history`, `_diff` and `_revert`
as for any config type. `PATCH` with `items` replaces the tree atomically, which is the job of
today's `PUT /api/ui-menus/{name}/tree`.

`filter[region][eq]` selects a region. `/api/me/ui-menus` (P2): `GET` lists the caller's personal menu (zero or one), `POST` creates it,
`GET`, `PATCH` and `DELETE /api/me/ui-menus/{id}`. Resource type `ui-menus`, without `ownerId`. A
user has at most one personal menu: a second is `409 UNIQUE_VIOLATION`. The shell names it
`favorites`. Its items are links only: a group is `400`. The list's resource carries the row's
`items`, so a page shows the favorites in one read; a write reads the row for its `ETag` and sends
it as `If-Match`.

### Settings

| Key | Schema, default | Scopes | Exposure | Notes |
|---|---|---|---|---|
| `ui.menus.max-items` | integer 1–500, `100` | platform, tier, tenant | admin | links and groups in one shared menu |
| `ui.favorites.max` | integer 1–200, `25` | platform, tenant | client | items in a personal menu |
| `ui.nav.menu` | string or null, `^[a-z][a-z0-9-]*$`, `null` | tenant, profile, user | client, `userEditable` | the `app` menu the user opens first |

`ui.nav.menu` replaces both `isDefault` and the stored active app: the tenant's default, a
profile's default and the user's choice are one setting, and the existing resolver gives the
precedence. It carries no `x-kn-ref`: a stale value is tolerated (R11).

### Manifest (`GET /api/ui/manifest`)

Per spec p2/09a → Later members. Two relationships join `routes` and `setupCategories`, always
included: `menus` (to-many, the caller's visible shared menus, by `sortOrder`, then `name`) and
`favorites` (to-one, the caller's personal menu, or `null`). Each is a `ui-menus` resource with
`name`, `displayName`, `description`, `icon`, `region`, `sortOrder` and `items`, and `links.self`.

Core filters `items` for the caller, in the manifest's one `TenantTx`:

1. A link stays when its route is in the caller's `routes` and every parameter the route binds to
   a prop whose descriptor has `x-kn-ref` to `collections` names an active collection the caller
   may read. No collection name is hardcoded: the component catalog says which prop is one.
2. A source becomes its links or groups for this caller, under keys `<source key>.<route or
   collection name>`. A member's `setup-categories` source expands to nothing. An action stays.
3. A group stays when one child stays. A shared menu stays when it is enabled and one item stays.
4. Each link gets `label` filled in: its own, else the bound collection's `displayName`, else the
   route's `title`, else its `key`. A group from a source takes the category's `displayName`.

`areas` stays in the item: the manifest does not know which area the shell is in.

The manifest is presentation, not authorization: a hidden item's URL still answers through the
route's own check and the API's. No menu row is cached, so rule 3 has nothing to invalidate.

### Shell

- **Navigation** (`src/chrome/AppChrome.tsx`). It shows the active `app` menu's items. A link is a
  `RouteLink` by route name; a group is a disclosure button with `aria-expanded`. Test ids:
  `nav-item-<key>`, `nav-group-<key>`. The landmark keeps `id="main-navigation"`. `aria-current`
  marks the link whose route and params match. As built (#741): the landmark holds one Views
  button (`nav-views`); the items render in its popover (`nav-views-panel`, a portal outside the
  landmark), mounted only while it is open, groups open (`MenuItems` layout `sidebar`). The closed
  button shows the sum of its links' counts (`nav-views-count`; spec p3/12 C10, Craig 2026-11-23).
- **Hierarchy** (as built by #741; made data 2026-11-23; rebuilt on `kn.tree` by spec p2/42, which
  now owns it). A `kn.record-list` route's `hierarchy` prop (enum `tree` | `scoped`, absent for a
  plain list; deprecated in `kn.record-list` 1.8.0, spec p2/42 C5) chooses the presentation.
  `tree`: the page shows the `kn.tree` of the route's `tree` (a `ui-hierarchies` row), else the
  first row whose root level reads `collection`, beside the selected record. When the route
  `core.app.home` targets `kn.record-list` with `hierarchy: tree` and a literal `collection`, the
  app chrome keeps that tree (title: the route's `title` prop) beside every app page. `scoped`: the
  list shows the records under the node selected there, by a filter from the tree's levels (spec
  p2/42 → Part 2 as built); its `view` stays a pinned saved view (spec p2/28). The shell decides on
  the prop only, never on a route, view or collection name (rules 0 and 1). Tests: kn-shell
  `src/pages/hierarchyMode.test.ts`.
- **One renderer.** `shell-api` exports `MenuItems`, which takes a region's filtered items and the
  current area, and `useRegionItems`, which applies the area filter and the last resort.
  `AppChrome.tsx` and `SetupChrome.tsx` render through `MenuItems`, keeping only their layout;
  `UserMenu.tsx` maps the same `useRegionItems` list onto the menu primitive's items. `SetupNavigation`'s filter over `rows` and `UserMenu`'s `items` list are deleted. Test ids
  in the user menu are `user-menu-<key>`; the implementing PR moves `acceptance/ui`'s ids
  (`change-password-menu-item`, `switch-to-setup`, `back-to-app-menu`, `logout-button`, …) to them.
- **App switcher** (`menu-switcher`, options `menu-switcher-<name>`): shown with two or more
  visible `app` menus. The active menu is the one `ui.nav.menu` names, else the first. A choice writes
  the user value. A user value that names no visible menu is removed by the shell.
- **Favorites.** `favorite-toggle` on a record's detail and a collection's list adds or removes a
  link in the personal menu; the first one creates it. A favorite stores route and params only,
  never a record's title (a saved title outlives the access that showed it, spec p1/11). The
  shell sends `If-Match`; on `409 STALE_WRITE` it reads the row and applies the change once more.
- **The block `kn.favorites`** (kn-shell's view block, `favorites-block`; 2026-12-03 it replaced
  the default home's "Favorites" section, `home-favorites`, since the default home draws nothing,
  spec p1/11 → Home): the favorites in stored order, an admin places it in any app view, a home
  view included. Titles come from one read per collection (`filter[id][in]`). A record that read
  does not return is hidden; the favorite stays, because access can come back. With none it says
  so (`favorites-empty`).
- **Command palette** (`command-palette`, `palette-input`, `palette-option-<route name>`): opened
  by Ctrl/Cmd+K or the header's search button, in both chromes. It searches the manifest only:
  routes without a path parameter (title, description, setup category), the active menu's links
  and favorites. Enter navigates by route name. It follows the WAI-ARIA combobox and listbox
  pattern. It is shell code and reads no setup file; choosing a setup route loads the bundle as
  any navigation does. Slice 32 adds record results through a provider list, so results are
  grouped by source from the start.

### Editor

The menu editor is a view of blocks, not a setup page: nothing about it is special. This slice adds
one block to the catalog, `kn.menu-tree` (`@kn/blocks`), with a descriptor like any other: it edits
an `items` value by keyboard (add, rename, indent, outdent, move up and down), with a route picker,
a parameter input per route parameter that offers the collections, a source and action picker, and
a visible error at each item. It takes the row's `id`. It does not read component descriptors: K7
keeps `propsSchema` out of a runtime chunk. It reads and writes nested items, so nesting persists. It
loads no setup code and calls no private API: the view reads and writes `/api/ui-menus` through
ordinary data sources and actions. Test id: `menu-tree`. "Menu groups" are group items.

**What p2/41 owns:** the seeded admin view that uses this block, its route and hub entry; the
WYSIWYG editor; what `SetupChrome.tsx` and `AppChrome.tsx` become beyond their menus (header,
breadcrumb, hub); how an admin block stays out of a non-admin browser; recovery of a broken admin
view; and how a seeded row is reset. **What this slice owns:** `ui-menus`, its regions, item kinds,
the lockout guard, the manifest's expansion, the seeded rows, `MenuItems` and `kn.menu-tree`.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant has any number of menus ("apps"), each with a name, icon, order and enabled flag. Only enabled menus show, ordered by `sortOrder`, then `name`. | NAV §1; `UI/shells/EndUserShell/navTabs.ts:107` |
| R2 | The nav shows one menu's items, never every menu flattened. | NAV §3 |
| R3 | The app switcher appears with two or more menus and is hidden otherwise. | NAV §1 |
| R4 | A user's app choice persists across browsers. A choice that no longer resolves falls back silently, never to an error. | NAV §3; `navTabs.ts:123` |
| R5 | A group holds links, one level deep, and does not navigate. A deeper item is refused with a pointer. | DOC; `W/service/MenuTreeService.java:217`; `navTabs.ts:43` |
| R6 | A group with no visible child is dropped, not shown empty. | `navTabs.ts:48`; DOC |
| R7 | One write replaces a whole menu, atomically and idempotently: an item left out is removed, and writing the same tree twice changes nothing. | `MenuTreeService.java:28`, `:143` |
| R8 | The menu document read back can be written back unchanged. | `MenuTreeService.java` `readTree` |
| R9 | A bad item fails the whole write with every position reported, and nothing is written. | `MenuTreeService.java` `TreeValidationException`; DOC `apply_menu` |
| R10 | Authoring needs `CUSTOMIZE_APPLICATION`. | `W/controller/MenuTreeController.java:52`; `W/interceptor/GatewayStaticRoutes.java:75` |
| R11 | Menu items may link a collection's list, with deep-link query state such as a view. | `navTabs.ts:27` `parseResourcePath` |
| R12 | A user favorites a record or a collection and sees it in a view's `kn.favorites` block (a tenant's home view, say), in any browser. | `UI/hooks/useFavorites.ts:13`; `UI/context/AppContext.tsx:180` |
| R13 | A user holds at most 25 favorites by default. | `useFavorites.ts:22` |
| R14 | Favorites and the app choice are private to the user, and a foreign write is refused. | `RC/model/system/UiSystemCollections.java:134` (owner scope ALL) |
| R15 | Menus are per tenant; a tenant sees only its own. | RLS on `ui_menu`; inventory `core.ui-meta.menus` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **One config type, `items` as a JSON tree.** No `ui-menu-items` collection, no `/tree` routes. ROADMAP's `ui-menu-items.routeId` becomes `ui-menus.items[].route`. | yes | The tree API exists because one menu was many rows. As one row, a `PATCH` is the atomic apply, a tree is one config file, and there is no parent cycle, orphan rule, or per-item event fan-out. |
| C2 | **Items name routes by natural key**, with params. No path grammar. | yes | The inventory's decision. An unknown route is `400` at write, not an item that silently never renders (DOC → Path grammar). |
| C3 | Route `name`, not its UUID, is the reference. | yes | Natural keys only in the config tree (Guiding rule 10); `name` is stable across a path change. |
| C4 | `ui.nav.menu` replaces `isDefault` and the `nav/active-app` preference. | yes | One setting does the tenant default, the profile default and the user's choice. No one-default rule to enforce. |
| C5 | Favorites are a personal `ui-menus` row, by route and params, with no stored title. | yes | Cut or merged. Today a favorite stores `displayValue`. |
| C6 | Manifest items are filtered by the caller's routes and readable collections. | yes | Today nav items are unenforced presentation (NAV §1). A member's manifest holds no setup route (p2/09a). |
| C7 | `kn.menu-tree` persists nesting. | yes | Inventory finding: "MenuBuilder does not persist nesting". |
| C8 | Generic reads of `ui-menus` need setup access. Today any signed-in user reads them. | yes | The manifest replaces the read. The unfiltered row would show a member the setup routes. |
| C9 | The command palette is new: today's Kelta has none. | yes | ROADMAP → Runtime routing; spec p1/11 §4. |
| C10 | **Personal rows** (P1–P8) change spec p2/08: the items API and graph never list a personal row, and G2 skips personal dependants. `personal` stays in the item shape, always `false`. | yes | A row's privacy must hold against `VIEW_SETUP`. No personal type exists yet, so nothing changes in behavior today. |
| C11 | Menu writes broadcast nothing of their own. Today `kelta.config.menu.changed.<tenantId>` evicts a response cache. | no | Nothing caches a menu. A shared write still emits the generic `ConfigChanged`, and slice 33 makes shells rebuild on it. |
| C12 | `kn-migrate-from-kelta` maps each `path` to a route and params: `/resources/<c>[?q]` to `core.app.records`, `/p/<slug>` to the view's route, `/dashboards`, `/reports` and `/chat` to their modules' routes when those exist. A path with no route is reported, not dropped silently. | Phase 7 | Data migration, not API compatibility (rule 2). |
| C13 | **Shared rows drive every compiled menu.** `region` names the app nav, the setup sidebar or the user menu, and seeded rows reproduce today's menus. | yes | Craig, 2026-11-06. Today's Kelta has only app menus. A new region needs chrome, so the list is closed. |
| C14 | Items gain sources and actions. | yes | A static list would miss each new generated route, and sign-out is not a route. A closed action catalog keeps code as mechanism and placement as data. |
| C15 | The editor is a view with one catalog block, not a setup page or a field widget. | yes | Craig, 2026-11-06; `specs/p2/41-admin-as-views.md`. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `ui-menu-items`, `GET`/`PUT /api/ui-menus/{name}/tree` | C1 | |
| `navTabs.ts` path grammar | C2 | |
| `apply_menu`'s `prune` flag | A row's `items` is always authoritative. `kn config apply` is the file workflow (slice 31). | DOC |
| `apply_menu` MCP tool | One apply of a config file replaces a tool per type (Cut or merged). | spec p2 |
| Nav-item `policies[]` | Never enforced. Route permissions do the job. | NAV §1 |
| `/chat` shape | Telehealth owns its route (Guiding rule 9). | inventory `!ui-nav-grammar:chat` |
| Recents on the server | They stay in the browser: spec p1/11 kept them there, and a write per navigation buys little. | inventory note; `1-user-preferences.md` §8 |

## 5. Resolved product decisions — Craig, 2026-11-06

No question was specific to this slice. Favorites and every other personal row follow p2/28 Q1,
resolved: owner only, with no admin override (P1–P3). Admin surfaces are metadata (§1, C13, C15).

## 6. Test map

Black-box cases are in `acceptance/ui-runtime/tests/menus.spec.ts` (`@p2-22`).

| Rule | Test | Where |
|---|---|---|
| R1, C6 | `› the manifest lists enabled menus in order, filtered for the caller` | black-box |
| R2, R3, R4 | `› the switcher changes the nav and the choice follows the user` | black-box, browser |
| R4 | kn-shell `MenuItems.test.tsx › the active menu is the one ui.nav.menu names, and a stale value falls back to the first` (removing the stale value is open: slice 23) | kn-shell unit |
| R5, R6, R9 | `› a bad tree is refused whole, with a pointer per item` ; `› a group with nothing visible is left out` | black-box |
| R7, R8, C1 | `› a patch replaces the tree and writing it back changes nothing` | black-box |
| R10, C8 | `› a member cannot read or write shared menus` | black-box |
| R11 | `› a link carries its params and query to the URL` | black-box, browser |
| R12, C5 | `› a favorite shows in a kn.favorites block in another browser` | black-box, browser |
| R13, P6 | `› favorites stop at the limit` | black-box |
| R14, P1, P2 | `› personal rows stay out of the generic route` ; `› another user's personal menu is not found` | black-box |
| R15 | `› another tenant's menu is not found` | black-box |
| C2, C3 | `› an item names a route, not a path` | black-box |
| C4 | `› the tenant default and the user's choice are one setting` | black-box |
| C7, C15 | `› the editor keeps a nested group` | black-box, browser |
| C9 | `› the palette finds pages and a member never loads setup code` | black-box, browser |
| C10, P3 | `› a personal menu is not a config item` | black-box |
| P4 | `kn_core::authz_it::menus::writes_no_history_and_no_event` | kn-core integration |
| P5 | `kn_core::authz_it::menus::personal_dependants_do_not_restrict` | kn-core integration |
| P7 | slice 37's spec | — |
| P8 | `kn_core::authz_it::menus::anonymizing_removes_personal_rows` | kn-core integration |
| C11 | `kn_core::routes` route-table snapshot; `core_api::ui_manifest::tests::reads_no_cache` | kn-core unit |
| C12 | `kn-migrate-from-kelta` spec (Phase 7) | — |
| C13 | `› each region serves its own row` ; `› a second setup or user row is refused` | black-box |
| C13 | `› the setup row drives the sidebar` ; `› the user row drives the user menu` | black-box, browser |
| C13 | `› the region rows cannot lock anyone out` | black-box |
| C13 | kn-shell `MenuItems.test.tsx › a region with no usable row renders its last resort` | unit |
| C14 | `› sources expand for the caller` | black-box |
| C14 | kn-shell `MenuItems.test.tsx › areas hide an item outside its area` | unit |

`metadata-contract/` needs a `ui-menus` builder and the round trip when the type lands (Definition
of done). It proves the shared rows only, with the personal row left out of the export.

## 7. Contracts touched

- kn-protocol: `schemas/ui/ui-menu-items.v1.schema.json` (new); `schemas/config/types/ui-menus.v1.schema.json`
  (generated); `schemas/ui/ui-manifest.v1.schema.json` (`menus`, `favorites`; the identifier's
  `type` enum gains `ui-menus`); `openapi/core/ui.yaml` (`/api/me/ui-menus`, `x-kn-caller: member`).
- kn-core: `metadata/system/collections/ui-menus.json`, the three seeded rows, a migration for
  `ui_menu` (`UNIQUE NULLS NOT DISTINCT (tenant_id, owner_id, name)`, a partial unique index on
  `(tenant_id, owner_id)` for personal rows, one on `(tenant_id, region)` for shared `setup` and
  `user` rows, composite owner foreign key as `setting_value`'s), the three settings, the `personal-rows` narrowing hook, the route table.
- `core_authz::api` serves the manifest: a rule-10 path. The PR body names it.
- kn-shell `src/router/`, `src/chrome/`, `src/palette/`, `packages/shell-api` (`MenuItems`),
  `mfe/setup/src/SetupChrome.tsx`. kn-shell `src/boot/` reads the manifest's new members: a rule-10
  path.
- kn-sdk-web: the `favorite-toggle` and `kn.menu-tree` blocks' descriptors and catalog entries
  (spec p2/09: kn-core and kn-shell vendor the same catalog).

## 8. Docs to update

kn-core `docs/ui-routes.md`, `docs/config-types.md` (personal rows), `docs/metadata-package.md`;
kn-shell `CLAUDE.md` (`src/palette/`, navigation); kn-dev `specs/p2/08-config-schemas-graph.md`
(C10), `acceptance/ui-runtime/README.md`, this status line, the `core.ui-meta.menus` row and the
deferred lines of `shell.setup-hub` and `shell.end-user-shell`.
