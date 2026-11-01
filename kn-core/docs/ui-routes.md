# UI routes and setup categories

The shell's pages are data (spec p1/11 → ui-routes): every page a tenant's shell can open is a
row of `ui-routes`, and every group on the setup hub is a row of `ui-setup-categories`. Both are
core-package collections (kind `config`, tenancy `tenant`, read-only in Phase 1; natural key
`name`), seeded into every tenant by the package loader and read by the shell through the
generic record API (`GET /{slug}/api/ui-routes`, `GET /{slug}/api/ui-setup-categories`). Their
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
| `core.setup` | `/setup` | `shell.setup-hub` (`VIEW_SETUP`) |
| `core.collections` (hub: `dataModel`), `.new`, `.detail`, `.edit` | `/collections[/new \| /:id[/edit]]` | `kn.record-list`, `core.collection-wizard`, `core.collection-detail`, `kn.record-form` (`CUSTOMIZE_APPLICATION`) |
| `core.resources` (hub: `dataModel`), `.records`, `.record-new`, `.record`, `.record-edit` | `/resources[/:collection[/new \| /:id[/edit]]]` | `core.resource-browser`, then the record pages (`VIEW_SETUP`) |
| `core.users` (hub: `administration`), `.new`, `.detail` | `/users[/new \| /:id]` | `kn.record-list`, `kn.record-form`, `kn.record-detail` (`MANAGE_USERS`, …) |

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
| `permissions_are_known` | Every permission is a system permission of the package (`profile-system-permissions`). |
| `setup_routes_carry_a_permission` | Every `area: setup` row has a non-empty `permissions`. |
| `setup_routes_are_hub_entries_or_listed` | Every enabled `setup` route without a path parameter has a `setupCategory`, except `NOT_HUB_ENTRIES`: `core.setup` (the hub), `core.collections.new` and `core.users.new` (opened from their lists). |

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
registry entry too (kn-shell).
