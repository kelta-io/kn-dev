# UI routes and setup categories

The shell's pages are data (spec p1/11 → ui-routes): every page a tenant's shell can open is a
row of `ui-routes`, and every group on the setup hub is a row of `ui-setup-categories`. Both are
core-package collections (kind `config`, tenancy `tenant`, read-only in Phase 1; natural key
`name`), seeded into every tenant by the package loader. The shell reads them through the
manifest (below); the generic record API (`GET /{slug}/api/ui-routes`,
`GET /{slug}/api/ui-setup-categories`) still serves them unchanged. Their
fields are in [`system-collections.md`](system-collections.md) (generated); their tables in
[`schema.md`](schema.md) → Tables (`0008`).

- Read: any authenticated user of the tenant (no `readPermission`): the shell needs the route
  table before it knows what the user may open.
- Write: `CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA` (`writePermission`). Both collections are
  `readOnly` in Phase 1, so the record API refuses every write; Phase 2's routes slice lifts that
  and runs the package checks below as a validator hook.
- The row shape is kn-protocol's `schemas/ui/ui-route.v1.schema.json` (target:
  `ui-route-target.v1`) and `ui-setup-category.v1`. kn-protocol validates the seeded rows as
  those schemas' `examples`; `core_model::ui_routes::RouteRow` and `CategoryRow` mirror them in
  Rust with unknown keys refused.

## Route rows

| Field | Meaning |
|---|---|
| `name` | Natural key, `<package>.<…>` (`core.users.detail`). Redirects and page params name routes by it. |
| `path` | Relative to `/{slug}`: `/`, or segments that are each a literal `[a-z0-9][a-z0-9._-]*` or a parameter `:[a-z][a-zA-Z0-9]*`. No trailing slash, no `*`, no parameter twice. The first segment is never `api`, `auth`, `login`, `ui` or `ws` (the edge and the shell own those). At most 200 characters. |
| `area` | `setup` or `app`: who the route is for. Every `setup` route carries a permission. |
| `chrome` | `setup`, `app` or `none`: the frame around the page. |
| `target` | `{"kind": "component", "ref": "<page key>", "params": {…}}` renders a page component of the shell's registry with those props; `{"kind": "redirect", "ref": "<route name>"}` replaces the URL with another route's. In `params`, `{"$route": "<parameter>"}` (an object with that one key) binds a path parameter, at any depth. |
| `title`, `description`, `icon` | The page title; the setup hub's text and icon. |
| `permissions` | System permissions, any one of which opens the route (at most 10). Absent or empty: any signed-in user. |
| `setupCategory` | A `ui-setup-categories` name: the route is an entry of the setup hub. |
| `enabled` | Default `true`. A disabled row is not routed and is ignored by the pattern check. |
| `sortOrder` | Default `0`. Order on the hub. |

## Seeded rows

`metadata/system/records/ui-routes.json` (22 rows) and `records/ui-setup-categories.json`
(`dataModel`, `administration`, group `core`):

| Route | Path | Target |
|---|---|---|
| `core.root`, `core.app` | `/`, `/app` | redirect → `core.app.home` |
| `core.app.home` | `/app/home` | `shell.app-home` |
| `core.app.records`, `.record-new`, `.record`, `.record-edit` | `/app/o/:collection[/new \| /:id[/edit]]` | `kn.record-list`, `kn.record-form`, `kn.record-detail` |
| `core.unauthorized` | `/unauthorized` | `shell.access-denied` |
| `core.account.password` | `/account/password` | `shell.change-password` |
| `core.setup` | `/setup` | `core.setup-hub` (`VIEW_SETUP`; the setup bundle's hub, spec p2/09a) |
| `core.collections` (hub: `dataModel`), `.new`, `.detail`, `.edit` | `/collections[/new \| /:id[/edit]]` | `kn.record-list`, `core.collection-wizard`, `core.collection-detail`, `kn.record-form` (`CUSTOMIZE_APPLICATION`) |
| `core.resources` (hub: `dataModel`), `.records`, `.record-new`, `.record`, `.record-edit` | `/resources[/:collection[/new \| /:id[/edit]]]` | `core.resource-browser`, then the record pages (`VIEW_SETUP`) |
| `core.users` (hub: `administration`), `.new`, `.detail` | `/users[/new \| /:id]` | `kn.record-list`, `kn.record-form`, `kn.record-detail` (`MANAGE_USERS`, …) |
| `core.profiles` (hub: `administration`), `.new`, `.detail` | `/profiles[/new \| /:id]` | `kn.record-list`, `kn.record-form`, `core.profile-editor` (`MANAGE_USERS`, …; spec p2/04) |

## The manifest (`GET /{slug}/api/ui/manifest`)

Spec p2/09a: the shell's boot reads its route table here, and a member's table holds no setup
route, so the shell never loads the setup bundle for them. A JSON:API document (kn-protocol
`ui-manifest.v1`, spec p2/40), `Cache-Control: no-store`:

- `data`: the `ui-manifests` singleton, `id` the caller's user id, `links.self` the manifest.
  Its to-many relationships `routes` and `setupCategories` are always included; the route takes
  no query parameter (`400 INVALID_QUERY` with `source.parameter`).
- `routes`: the tenant's enabled rows the caller may open (an empty `permissions`, or any one of
  them held among the caller's effective system permissions), by `sortOrder`, then `name`.
- `setupCategories`: only the categories a returned route names, in the same order.
- Each included resource has its schema's fields only (no `id`, `enabled` or audit field in
  `attributes`) and `links.self` its record URL. `included` follows each relationship's order.
- `401` without a session; `403` without `API_ACCESS` (the edge's `core.api` route checks it
  first). Read in one `TenantTx`; no paging (route rows are config).

`core_api::ui_manifest` builds the document (unit tests: the filter, the order, the categories,
the JSON:API shape); `core_authz::api` serves it (`authz_it::the_ui_manifest_lists_what_the_caller_may_open`).

## Package checks

`core_model::ui_routes::check` runs every check over a package's route and category records; the
registry build (`SystemCollectionRegistry::build`) runs it, so a package whose routes fail is
refused at startup and by `migrate`, like any other package check. Each check is a function and a
named unit test in `crates/core-model/src/ui_routes/tests.rs`:

| Check | Rule |
|---|---|
| `rows_pass_the_schema` | Each row deserializes as `ui-route.v1` / `ui-setup-category.v1` (unknown keys, wrong enum values and missing required fields refused), and passes the name patterns, lengths, the permission list limits (≤ 10, no repeats) and the binding shape. |
| `names_unique` | Route names and category names are unique. |
| `paths_follow_grammar` | The path grammar above. |
| `bindings_name_path_parameters` | Every `{"$route": p}` names a parameter of the row's path. |
| `no_two_enabled_rows_share_a_pattern` | No two enabled rows match the same URLs (same literals, parameters in the same places, whatever their names). A literal next to a parameter (`/collections/new`, `/collections/:id`) is allowed: the literal wins. |
| `redirect_and_category_targets_exist` | A redirect names an existing route; a `setupCategory` an existing category. |

Both are config graph references (spec p2/08, `docs/config-types.md`): `setupCategory` is a
by-key reference to `ui-setup-categories`, and a redirect's `target.ref` is an `x-kn-ref` to
`ui-routes` in `ui-route-target.v1`. A tenant write naming a missing route or category is
refused (G1); a route a redirect names, or a category a route names, cannot be deleted (G2,
`409 IN_USE`); a redirect cycle is refused (G5).
| `permissions_are_known` | Every permission is a system permission of the package (`profile-system-permissions`). |
| `setup_routes_carry_a_permission` | Every `area: setup` row has a non-empty `permissions`. |
| `setup_routes_are_hub_entries_or_listed` | Every enabled `setup` route without a path parameter has a `setupCategory`, except `NOT_HUB_ENTRIES`: `core.setup` (the hub), `core.collections.new`, `core.users.new` and `core.profiles.new` (opened from their lists). |

Component keys are checked against the generated `components` catalog (spec p2/09 P1–P3).
`core_model::components::check` validates each descriptor against `component.v1`, requires a
`route` placement for component targets and a `record-action` placement for detail actions.
Dependencies may supply catalog entries. This replaces the setup-bundle key fixture and broad
`kn.*`/`shell.*` prefix allowance. The target schema's reference to `components` feeds the
config graph and its restrict guard, so used-by lists and deletion checks share the same edge.

## Field renderers

The shell picks each field's control and display by the field type's `renderer` key
(`field-types`, [`field-types.md`](field-types.md)): `text`, `textarea`, `integer`, `number`,
`checkbox`, `date`, `datetime`, `json`, `reference`. They are catalog data; a module's field type
names its own. `package::tests::every_phase1_field_type_has_a_catalog_renderer` pins the Phase 1
keys.

## Adding a route

Append a row to `metadata/system/records/ui-routes.json` (a module: to its package's
`records/ui-routes.json`), run `cargo test -p core-model ui_routes`, then
`KN_UPDATE_DOCS=1 cargo test -p core-model` and copy `schemas/metadata/` to kn-protocol (its
package schema's examples carry the core files). A new page component key needs the shell's
registry entry too (kn-shell), or, for a setup page, an entry in kn-shell's
`mfe/setup/exposes.json` and a descriptor in the generated catalog. Copy that catalog through
kn-protocol and run `scripts/vendor-component-catalog.sh`; use exact source commits during
Phase 2 and defer tags/releases until the phase is complete.

The embedded component catalog matches kn-protocol commit
`068295abe0c141abcfc7d74394117b309e5965e5` and kn-shell commit
`4e3a840fb8516f79d98f0f98076ed29ab2dad3aa`, including the shared table keyboard contract.
Snapshots use source commits while Phase 2 tags and releases are on hold.

## View targets (spec p2/29, p2/41)

A route target of kind `view` names a `ui-views` row by `ref`, or takes it from a path parameter
with `{"$route": "<param>"}` in `params` (the seeded `core.app.views`, `/app/views/:view`).
Setup-area targets take literal `params` only. The manifest drops a static view target the caller
may not render, with its row, so a denied view's name and title never reach the browser.

## Menus (spec p2/22)

Every piece of navigation is a row of `ui-menus`: `app` menus (the seeded `default`, and any an
admin adds), the one `setup` menu and the one `user` menu. A link's `route` is an `x-kn-ref` to
`ui-routes`, so a route that a menu names cannot be deleted. `core_metadata::menus` holds the save
rules: the tree's shape, `ui.menus.max-items`, one row per single region, and the lockout guard (the
`user` row keeps `shell.sign-out`, the `setup` row keeps `core.setup` or a `setup-categories`
source). `GET /api/ui/manifest` carries the caller's
`menus` and `favorites`, filtered by the routes the caller may open, with sources expanded and
labels filled in (`core_api::ui_manifest`). The `collections` source lists readable, non-system
collections. A menu is presentation: a route's guards still decide.

## Themes (spec p2/23)

A tenant's colors, logo and density per mode are a row of `ui-themes`. `tokens` holds complete
light and dark maps of the catalog's color tokens (kn-protocol `ui-theme-tokens.v1`): lower-case
`#rrggbb` only, so a value cannot carry CSS. `core_metadata::theme` (hook `ui-theme-rules`) refuses
a pair of the schema's `x-kn-contrast-pairs` below its minimum, in either mode: `400`, code
`contrast`, one error per pair at `/data/attributes/tokens/<mode>/<foreground>`, with `meta`
`mode`, `foreground`, `background`, `ratio` (two decimals, rounded down) and `minimum`. The server
holds no copy of the catalog's tokens.

`ui.theme.active` (tenant, profile) names the caller's theme by key; it is an `x-kn-ref` with
`onDelete: restrict`, so the active theme cannot be deleted (`409 IN_USE`). `GET /api/ui/manifest`
resolves it with the caller's profile and reads the row in its own `TenantTx`: the to-one `theme`,
always included, with `name`, `tokens`, `logo`, `density` and `defaultMode` only, or `null`.
`ui.theme.mode` and `ui.density` (profile, user; `userEditable`) are the caller's mode and density;
null takes the theme's `defaultMode` and `density`.

## Slot assignments (spec p2/34)

`ui-slot-assignments` says which view or component renders in a slot, per collection and profile.
The hook `slot-assignment` checks a row: slot scope, target kind, the record block of a page view,
setup code and duplicates. The hook `assigned-view` keeps an assigned view usable: it refuses
unpublishing one, or moving its record block to another collection.

The manifest's `slotAssignments` holds the caller's rows only. A row of another profile, and a view
the caller may not render, never reach the browser. For `detail.page` and `form.page` the caller's
profile row wins, else the row with no profile; a lost view falls to the next candidate. Setup rows
go only to a caller who opens a setup route. A row is served without its `profile`.

`GET /api/collection-definitions/{name}` gains `relatedLists`: active reverse references from
non-system collections, kept when the caller may read the child and its field. The audit fields
are not related lists.

## Seeded views

`metadata/system/records/ui-views.json` seeds the setup views that routes target by name:
`core.views`, `core.views.new` and `core.views.edit` (spec p2/35), and spec p2/19's
generated admin screens: `core.config-editor`, `core.setup-audit`, `core.config-dictionary`,
`core.settings`, `core.quotas` and `core.tenants`. A seeded view is an ordinary
`ui-views` row: the builder edits it as it edits any other. `core-views`
`seeded_views_are_valid` checks each one against the seeded catalog and routes.

### Generated config editors (spec p2/19)

One view serves every config type: the routes `core.config` (`/config/:collection`),
`core.config.new` (`/config/:collection/new`, target params `{mode: "new"}`) and
`core.config.record` (`/config/:collection/:id`) all target `core.config-editor`, whose
`kn.config-editor` binds `configType` to `{$route: "collection"}`, `id` to `{$route: "id"}` and
`mode` to `{$route: "mode"}`. The path parameter is `collection` because the record blocks
navigate with `{collection, id}`. A new config type gets its editor with no new route: the data
dictionary (`/config-dictionary`) links every type to `core.config`. The other screens are
`/setup-audit`, `/settings`, `/quotas` (`VIEW_SETUP`) and `/tenants` (`MANAGE_TENANTS`; the
tenant API itself needs a platform admin).
