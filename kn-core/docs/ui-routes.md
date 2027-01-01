# UI routes and setup categories

The shell's pages are data (spec p1/11 → ui-routes): every page a tenant's shell can open is a
row of `ui-routes`, and every group on the setup hub is a row of `ui-setup-categories`. Both are
core-package collections (kind `config`, tenancy `tenant`; natural key `name`), seeded into every
tenant by the package loader. The shell reads them through the manifest (below); an admin edits
`ui-routes` through the generic record API (spec p2/33). `ui-setup-categories` stays read-only. Their
fields are in [`system-collections.md`](system-collections.md) (generated); their tables in
[`schema.md`](schema.md) → Tables (`0008`).

- Read: `ui-routes` needs `VIEW_SETUP` (`readPermission`, spec p2/33 R24): a row can carry a private
  view's name or an external URL, so a member reads routes only through the manifest, which holds
  just what the caller may open. A member cannot subscribe to `ui-routes` either; the frame below
  replaces that.
- Write: `CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA` (`writePermission`). Every write runs the
  rules below as hooks, under the tenant's security fence.
- The row shape is kn-protocol's `schemas/ui/ui-route.v1.schema.json` (target:
  `ui-route-target.v1`) and `ui-setup-category.v1`. kn-protocol validates the seeded rows as
  those schemas' `examples`; `core_model::ui_routes::RouteRow` and `CategoryRow` mirror them in
  Rust with unknown keys refused.

## Route rows

| Field | Meaning |
|---|---|
| `name` | Natural key, `<package>.<…>` (`core.users.detail`). Redirects and page params name routes by it. |
| `path` | Relative to `/{slug}`: `/`, or segments that are each a literal `[a-z0-9][a-z0-9._-]*` or a parameter `:[a-z][a-zA-Z0-9]*`. No trailing slash, no `*`, no parameter twice. The first segment is never `api`, `auth`, `login`, `ui` or `ws` (the edge and the shell own those). At most 200 characters. |
| `area` | `setup`, `app` or `portal`: who the route is for. `INTERNAL` callers get `setup` and `app`, `PORTAL` callers `portal` only, a `SERVICE` caller none. Every `setup` route carries a permission. |
| `chrome` | `setup`, `app` or `none`: the frame around the page. |
| `target` | `{"kind": "component", "ref": "<page key>", "params": {…}}` renders a page component of the shell's registry with those props; `{"kind": "redirect", "ref": "<route name>"}` replaces the URL with another route's. In `params`, `{"$route": "<parameter>"}` (an object with that one key) binds a path parameter, at any depth. |
| `title`, `description`, `icon` | The page title; the setup hub's text and icon. |
| `permissions` | System permissions, any one of which opens the route (at most 10). Absent or empty: any signed-in user. |
| `setupCategory` | A `ui-setup-categories` name: the route is an entry of the setup hub. |
| `enabled` | Default `true`. A disabled row is not routed and is ignored by the pattern check. |
| `sortOrder` | Default `0`. Order on the hub. |
| `nodeAdmin` | Default `false`. A `setup` row a binding below the root sees: the node-admin area (kn-dev spec p9/07 R35). Every other setup row is the root's. |

## Seeded rows

`metadata/system/records/ui-routes.json` and `records/ui-setup-categories.json`
(`dataModel`, `administration`, `organization`, group `core`):

| Route | Path | Target |
|---|---|---|
| `core.root`, `core.app` | `/`, `/app` | redirect → `core.app.home`. At `/` the shell opens the manifest's `home` (`ui.home.route`) first; `core.root`'s target is for a caller with none (kn-dev spec p8/35 R2) |
| `core.app.home` | `/app/home` | `shell.app-home` |
| `core.app.records`, `.record-new`, `.record`, `.record-edit` | `/app/o/:collection[/new \| /:id[/edit]]` | `kn.record-list`, `kn.record-form`, `kn.record-detail` |
| `core.app.search` | `/app/search` | `shell.search-results` (spec p2/32) |
| `core.app.reports` | `/app/reports` | the app view `core.reports.library` (kn-dev spec p11/02 R33); the default app menu's item `reports` |
| `core.app.report` | `/app/reports/:id` | `kn.report-page` |
| `core.app.report-new`, `core.app.report-edit` | `/app/reports/new`, `/app/reports/:id/edit` | the app views `core.reports.new` and `core.reports.edit`, each a `kn.report-builder` (kn-dev spec p11/04 R1, R2; `CREATE_REPORTS`): `new` stands beside `:id` and is matched before it |
| `core.app.report-draft` | `/app/report-drafts/:id` | `kn.report-page` with `draft` (kn-dev spec p11/03 R41): a proposal of Ask, its conversation beside it |
| `core.app.report-schedule` | `/app/reports/:id/schedule` | `kn.report-schedule` with `report`: "Schedule and deliver" (kn-dev spec p11/06 R27) |
| `core.app.report-schedule-runs`, `core.app.report-schedule-edit` | `/app/reports/schedules/:id`, `/app/reports/schedules/:id/edit` | a schedule's runs and deliveries, and its form (kn-dev spec p11/06 R29); its owner's alone, which the server decides |
| `core.app.report-schedules` | `/app/reports/schedules` | every schedule of the workspace, with Stop (kn-dev spec p11/06 R26; `MANAGE_REPORTS`) |
| `core.portal` | `/portal` | area `portal`, chrome `none`: redirect → `core.portal.home` (kn-dev spec p5/10 C15) |
| `core.portal.home` | `/portal/home` | area `portal`, chrome `app`: the portal view `core.portal.home` (a `kn.page` holding a `kn.page-header` with the app message `core.portal.home.heading`, "Welcome") |
| `core.portal.report` | `/portal/reports/:id` | area `portal`, chrome `app`: `kn.report-page` |
| `core.unauthorized` | `/unauthorized` | `shell.access-denied` |
| `core.account.password` | `/account/password` | `shell.change-password` |
| `core.setup` | `/setup` | `core.setup-hub` (`VIEW_SETUP`; the setup bundle's hub, spec p2/09a) |
| `core.collections` (hub: `dataModel`), `.new`, `.detail`, `.edit` | `/collections[/new \| /:id[/edit]]` | `kn.record-list`, `core.collection-wizard`, `core.collection-detail`, `kn.record-form` (`CUSTOMIZE_APPLICATION`) |
| `core.resources` (hub: `dataModel`), `.records`, `.record-new`, `.record`, `.record-edit` | `/resources[/:collection[/new \| /:id[/edit]]]` | `core.resource-browser`, then the record pages (`VIEW_SETUP`) |
| `core.search-settings` (hub: `dataModel`) | `/setup/search` | `core.search-settings` (`CUSTOMIZE_APPLICATION`; spec p2/32) |
| `core.users` (hub: `administration`), `.new`, `.new-portal`, `.detail` | `/users[/new \| /new-portal \| /:id]` | `kn.record-list` (with `userType` and a "New portal user" `kn.action-button`), `kn.record-form`, the record form with `fieldControls` `userType.value: PORTAL` and `profileId.filter.name: Portal User` (kn-dev spec p5/10 C14), `kn.record-detail` (`MANAGE_USERS`, …) |
| `core.profiles` (hub: `administration`), `.new`, `.detail` | `/profiles[/new \| /:id]` | `kn.record-list`, `kn.record-form`, `core.profile-editor` (`MANAGE_USERS`, …; spec p2/04) |
| `core.reporting` (hub: `administration`) | `/reporting` | the view `core.reporting`, one `kn.reporting-setup`: who may do what with reports, what a model is sent, the limits and the slowest reports (`VIEW_SETUP`; each part follows its own permission, and the slowest reports and the links to all reports and all schedules need `MANAGE_REPORTS`; kn-dev spec p11/07 R24, R25) |
| `core.auth-methods` (hub: `administration`), `.new`, `.edit` | `/auth-methods[/new \| /:id]` | `kn.record-list`, `kn.config-editor` (`MANAGE_USERS`; spec p5/02 C13) |
| `core.oidc-providers` (hub: `administration`), `.new`, `.edit` | `/oidc-providers[/new \| /:id]` | `kn.record-list`, `kn.config-editor` (`MANAGE_USERS`; spec p5/06) |
| `core.email-domains` (hub: `administration`), `.new`, `.detail` | `/email-domains[/new \| /:id]` | `kn.record-list`, `kn.record-form`, `kn.record-detail` over `org-node-email-domains`, a data collection, not a config type (`MANAGE_USERS`; kn-dev spec p9/09) |
| `core.org.people` (hub: `organization`), `.invite`, `.detail`, `.assignments.new` | `/org/people[/invite \| /:id \| /:user/assignments/new]` | views `core.org.people` (an "Invite someone" `kn.action-button` to `.invite` over a `kn.record-list` of `users`: the directory's members), `core.org.people.invite` (the setup block `core.org-node-invite`: one `POST /api/org-node-invitations`, then the person's page) and `core.org.people.detail` (`kn.record-detail` 1.5.0 with the account actions and an Assignments tab: a `kn.record-list` of `org-assignments` with `fixedFilters` `user eq $route.id`, columns `orgNode`, `profile`, `status`, `lastUsedAt`, no include, row edit and delete through `core.org.assignments.edit`, New through `.assignments.new`, whose target is the view `core.org.assignments.new` with `user` from the path) (`MANAGE_USERS`, `nodeAdmin`; kn-dev spec p9/07 R34) |
| `core.org.nodes` (hub: `organization`), `.detail`, `.edit` | `/org/nodes[/:id[/edit]]` | the provider console (kn-dev spec p9/13 R6, R9): view `core.org.nodes` is one `kn.tree` of the seeded hierarchy `core.org-tree` (`records/ui-hierarchies.json`: level `top` is `org-nodes` filtered `id eq {"$user": "orgNode"}`, so the tree starts at the binding node; level `nodes` recurses on `parent`), breadcrumbs on, no reparent, presets `ACTIVE`/`SUSPENDED`; `core.org.nodes.detail` a `kn.record-detail` of the node with the `kn.org-node-usage` health badge (`compact`) and the tabs Usage, Below (`mode: children`, `meters: ["seats", "quota:*"]`) People (a `kn.record-list` of `org-assignments` at the node, no `include=profile`) and Add below (the setup block `core.org-node-provision` with `parent` `$route.id`; the route's `MANAGE_ORG_TREE` is its gate, p9/13 R16); `core.org.nodes.edit` a `kn.record-form` of `org-nodes` (`MANAGE_ORG_TREE`, `nodeAdmin`; kn-dev spec p9/07 R34) |
| `core.org.assignments.new`, `.edit` | `/org/nodes/:orgNode/assignments/new`, `/org/assignments/:id/edit` | `kn.record-form` of `org-assignments`: `fieldControls` `orgNode.value: {"$route": "orgNode"}` and `user.value: {"$route": "user"}` (new only; each binds only when its route has the parameter) and `profile.choicesFrom: /api/assignable-profiles` (`MANAGE_USERS`, `nodeAdmin`; kn-dev spec p9/13 R15) |

## The manifest (`GET /{slug}/api/ui/manifest`)

Spec p2/09a: the shell's boot reads its route table here, and a member's table holds no setup
route, so the shell never loads the setup bundle for them. A JSON:API document (kn-protocol
`ui-manifest.v1`, spec p2/40), with `Cache-Control: private, no-cache`. The server computes the
ETag after authorization and returns `304` if the current representation matches `If-None-Match`.

- `data`: the `ui-manifests` singleton, `id` the caller's user id, `links.self` the manifest.
  Its to-many relationships `routes` and `setupCategories` are always included; the route takes
  no query parameter (`400 INVALID_QUERY` with `source.parameter`).
- `routes`: the tenant's enabled rows the caller may open (an empty `permissions`, or any one of
  them held among the caller's effective system permissions), by `sortOrder`, then `name`.
- Kn-dev spec p9/07 R35 (`ui_manifest::at_binding`): for a binding below the root, a `setup` row
  is listed only when it sets `nodeAdmin` (the `core.org.*` area); a root binding sees every row.
  The safe-mode manifest applies the same rule. Kn-dev spec p9/13 R2: below the root a `setup`
  view renders (`GET /api/ui-views/{name}/render`, the view watch) only when it is the target, or
  the chrome view, of a setup route this manifest lists for the caller (`ui_manifest::listed_routes`
  then `offered_setup_views`, the manifest's own functions; `core_authz::views::Views::offered_at_node`
  reads the routes, components and the bound profile's permissions in the render's transaction). A
  root binding keeps the `setup_access` rule alone.
- `setupCategories`: only the categories a returned route names, in the same order.
- Each included resource has its schema's fields only (no `id`, `enabled` or audit field in
  `attributes`) and `links.self` its record URL. `included` follows each relationship's order.
- `401` without a session; `403` without `API_ACCESS` (the edge's `core.api` route checks it
  first). Read in one `TenantTx`; no paging (route rows are config). The `collections` and
  `components` rows are read with only the fields the menus and the setup rule use
  (`ui_manifest::COLLECTION_FIELDS`, `COMPONENT_FIELDS`, through `store::list_fields`); the row
  schemas are prepared once (`ui_manifest::RowSchema`), and the stamp is hashed from the document
  itself, never a copy (spec ops/request-latency Part H).

- `attributes.home` (kn-dev spec p5/10 C15, `ui_manifest::home`): the route the caller lands on
  after sign-in, `core.app` for `INTERNAL`, `core.portal` for `PORTAL`, null when that row is not
  among the caller's routes (disabled, missing, closed) and for any other type. A tenant retargets
  `core.portal` like `core.app`.
- `attributes.watchViews` (kn-dev spec p8/02 W3, `ui_manifest::watch_view_candidates` and
  `watch_views`): `{name, title}` of each published, active `ui-views` row of area `app` and
  `formFactor` `watch` that the render would admit for the caller (the same admission as a
  route's static view target: `requiredPermission`, the caller's type), by `name`; `title` is the
  `displayName`. The Apple Watch companion's home. A watch view's nodes are checked against
  `watch` alone at every write and in `POST /api/ui-view-validations` (`formFactor` in the
  request), never against `ui.portability.required-renderers`, which never holds `watch`
  (`core_views::portability::required_for`).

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
| `setup_routes_list_only_setup_grade` | Every `area: setup` row lists only setup-grade permissions (spec p2/41 R6). |

A row is a setup hub entry exactly when it has a `setupCategory` (spec p2/41 C6): no name list
in code says which setup pages are not entries. `ui_routes::tests::seeded_hub_entries_match_the_golden`
compares the seeded entries (`ui_routes::hub_entries`) with
`crates/core-model/src/ui_routes/hub-entries.golden`, so a setup page that loses its category,
or a new entry, fails until the file is changed on purpose.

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
`KN_UPDATE_DOCS=1 cargo test -p core-model`, which rewrites kn-protocol's
`schemas/metadata/package.v1.schema.json` (its examples carry the core files) through the link
`kn-core/schemas`. A new page component key needs the shell's
registry entry too (kn-shell), or, for a setup page, an entry in kn-shell's
`mfe/setup/exposes.json` and a descriptor in the generated catalog (`pnpm run catalog` in
kn-shell). `metadata/system/records/components.json` is a link to kn-shell's
`catalog/components.json`, the one catalog file (kn-dev spec ops/monorepo D6).

## View targets (spec p2/29, p2/41)

A route target of kind `view` names a `ui-views` row by `ref`, or takes it from a path parameter
with `{"$route": "<param>"}` in `params` (the seeded `core.app.views`, `/app/views/:view`).
Setup-area targets take literal `params` only. The manifest drops a static view target the caller
may not render, with its row, so a denied view's name and title never reach the browser.

Views have an area too (`ui-views.area`: `app`, `setup` or `portal`; any other stored value reads
as `setup`). Kn-dev spec p5/10 C16: a `portal` route's `view` target must name a `portal` view
(`routeTargetUnavailable` at `target`), and a `portal` view holds no setup block
(`VIEW_SETUP_CODE`, as an `app` view). View admission (`core_authz::views`): a `PORTAL` caller
renders only `portal` views (any other answers `404`, as a denied view); an `INTERNAL` caller
renders `app` views, `portal` views with `VIEW_SETUP` (the builder's preview) and `setup` views
with setup access. Menu items' `areas` take `portal` too: the app chrome on a `portal` row shows the
items whose `areas` holds `portal` or is absent.

## Menus (spec p2/22)

Every piece of navigation is a row of `ui-menus`: `app` menus (the seeded `default`, and any an
admin adds), the one `setup` menu and the one `user` menu. A link's `route` is an `x-kn-ref` to
`ui-routes`, so a route that a menu names cannot be deleted. `core_metadata::menus` holds the save
rules: the tree's shape, `ui.menus.max-items`, one row per single region, and the lockout guard (the
`user` row keeps `shell.sign-out`, the `setup` row keeps `core.setup` or a `setup-categories`
source). `GET /api/ui/manifest` carries the caller's
`menus` and `favorites`, filtered by the routes the caller may open, with sources expanded and
labels filled in (`core_api::ui_manifest`). A link may carry a `count` (spec p3/12 C10):
`{collection, filters}` with `eq` filters whose value is a scalar or `{"$user": "id"}`. The shell
asks `GET /api/{collection}/_aggregate` and shows the badge. A save checks the count's shape, at
most `ui.menus.max-counts` per menu (`core_metadata::menus`), and the author's read scope
(`core_authz::menu_counts`). The collection is a graph edge. The `collections` source lists readable, non-system
collections. A menu is presentation: a route's guards still decide.

## Themes (spec p2/23)

A tenant's colors, logo and density per mode are a row of `ui-themes`. `tokens` holds complete
light and dark maps of the catalog's color tokens (kn-protocol `ui-theme-tokens.v1`): lower-case
`#rrggbb` only, so a value cannot carry CSS. `core_metadata::theme` (hook `ui-theme-rules`) refuses
a pair of the schema's `x-kn-contrast-pairs` below its minimum, in either mode: `400`, code
`contrast`, one error per pair at `/data/attributes/tokens/<mode>/<foreground>`, with `meta`
`mode`, `foreground`, `background`, `ratio` (two decimals, rounded down) and `minimum`. The server
holds no copy of the catalog's tokens. The optional `tokens.chart` palette (kn-dev spec p2/43 R34,
eight colours per mode, both modes or none) is checked the same way against the schema's
`x-kn-chart-contrast` (`{bg: "surface", min: 3}`): a colour below it is `400` `contrast` at
`/data/attributes/tokens/chart/<mode>/<index>`. Without it the built-in palette of kn-protocol
`ui/theme-scale-defaults.json`'s `chart` applies.

`ui.theme.active` (tenant, profile) names the caller's theme by key; it is an `x-kn-ref` with
`onDelete: restrict`, so the active theme cannot be deleted (`409 IN_USE`). `GET /api/ui/manifest`
resolves it with the caller's profile and reads the row in its own `TenantTx`: the to-one `theme`,
always included, with `name`, `tokens`, `logo`, `density` and `defaultMode` only, or `null`.
`ui.theme.mode` and `ui.density` (profile, user; `userEditable`) are the caller's mode and density;
null takes the theme's `defaultMode` and `density`.

Signed-in app pages have one layout, Ledger's frame (kn-dev spec ops/ui-ledger R21). The old
`ui.theme.appearance` setting is retired (C3): `kn migrate`'s `remove-theme-appearance` step
deletes any stored value.

The pages that run before sign-in read the theme the tenant-scope value names, never a profile's
or user's (spec p5/02 C16): kn-identity's sign-in data and kn-notify's template variants
(`core_authz::internal::template_variants`). Each keeps a logo URL only when it is `https`, has
no userinfo and its WHATWG-serialized origin is in the effective `edge.image-origins`; the
variants answer's `brand` is `{logoUrl, primaryColor}`: the allowed light logo and the light
`primary` (C17).

## Sign-in data (spec p5/02 C7)

`GET /internal/identity/sign-in/{tenantId}?locales=<tags>` (`core_authz::internal::sign_in`,
kn-protocol `internal/sign-in-data.v1`) is kn-identity's read for one page render: behind
`KN_INTERNAL_TOKEN`, in one `TenantTx`, `Cache-Control: no-store`, cached nowhere.

- `locales`: absent or empty is `en`; otherwise 1 to 8 distinct lower-case tags (`-`); any other
  list is `400`. A tenant that is not `ACTIVE`, or unknown, is `404 {"reason":
  "tenant-not-active"}`.
- `methods`: the enabled `auth-methods` rows by `position`, then `name`; `seeded` is false only
  when the tenant has no row at all. Since v1.1 (spec p5/06) each method carries `profiles` (null
  for every profile), and an `oidc` method carries `oidc`: its provider's `displayName`, `issuer`,
  `clientId`, `scopes`, `linkRule`, `emailTrust`, `authorizationEndpoint`, `tokenEndpoint`,
  `jwksUri`, `tokenEndpointAuthMethod`, `idTokenSigningAlgs` and `issParameterSupported`. A method
  whose provider is not ready (no `discoveredAt`) is left out. No secret is sent.
- `theme`: as above, with `name`, `tokens`, `defaultMode` and the filtered `logo`, or `null`.
- `messages`: kn-identity's packaged keys (`module.kn-identity.*`) and the label rows of the
  methods sent (`label.auth-methods.<name>.label`), each in the first requested locale with a row
  (exact tag, then its language), else `en`; a plural map as its `other`. `locale` is the first
  requested locale that matched any key, else `en`. The answer is capped at 256 KiB: a key that
  does not fit is left out (kn-identity uses its embedded copy) and logged.

## Slot assignments (spec p2/34)

`ui-slot-assignments` says which view or component renders in a slot, per collection and profile.
The hook `slot-assignment` checks a row: slot scope, target kind, the record block of a page view,
setup code and duplicates. The hook `assigned-view` keeps an assigned view usable: it refuses
unpublishing one, or moving its record block to another collection.

A collection's rows are edited on its Pages screen (`core.collections.pages`, `/collections/:id/pages`,
kn-dev spec p8/38), linked from the collection page: the setup block `kn.collection-pages` lists every
row of the collection as it resolves, and adds, changes, turns off and removes them. The view builder
assigns a published page to everyone or to chosen profiles. `/slot-assignments` is a redirect to
`core.collections` with no hub entry; the view `core.slot-assignments` stays in the package for a
tenant that edited the route. Every row, the shell slots' included, is also in the config editor
(`/config/ui-slot-assignments`).

The manifest's `slotAssignments` holds the caller's rows only. A row of another profile, and a view
the caller may not render, never reach the browser. For `detail.page` and `form.page` the caller's
profile row wins, else the row with no profile; a lost view falls to the next candidate. Setup rows
go only to a caller who opens a setup route. A row is served without its `profile`.

`GET /api/collection-definitions/{name}` serves `relatedLists` and `keyFields` (kn-dev spec p8/23
R1-R10). `relatedLists` is the parent's own opted-in list (the `collections.relatedLists`
attribute), in the order written, each entry kept when the child is a user collection, the field is
still an active reference field targeting the parent, and the caller may read the child and its
field; an entry carries `collection`, `displayName`, `field`, and the author's `label`, `columns`,
`sortField`, `sortDirection`, `limit` and `edit`. A reverse reference is **not** a related list
until the parent names it (Craig, 2026-12-20, Q1, Q2). `keyFields` is the header strip's field
names, with the ones the caller's view hides removed. Both are written by `PATCH
/api/collections/{id}` and checked at save (`core-metadata` `related_lists`): the five codes
`relatedListFieldUnknown`, `relatedListTargetMismatch`, `relatedListDuplicate`,
`relatedListColumnUnknown` and `keyFieldInvalid`, each at the member's pointer. The child field,
child collection and listed columns are restrict edges of the config graph (`x-kn-ref` in
`related-lists.v1`), so one cannot be deleted while a list names it.

## Record actions (spec p8/23)

`ui-record-actions` is a tenant config type (natural key `name`, `VIEW_SETUP` to read,
`CUSTOMIZE_APPLICATION` to write, quota `quota.ui-record-actions`). A row is a button of a
collection's record page: `kind` is `route`, `update`, `flow`, `module` or `create-related`, with
the `config` of that kind (`ui-record-action-config.v1`), an optional `confirm`, a `visibleWhen`
formula and a `placement` (`primary` or `menu`). The hook `ui-record-action-rules` checks the config
against the kind, the `$record` tokens and `set` names against the collection's fields (a
`$`-key other than `$record` is refused, audit fields cannot be set), and compiles `visibleWhen` as
a BOOLEAN formula (`recordActionFieldUnknown`, `recordActionWhenInvalid`). The collection, a
`flow` target and a `create-related` child are restrict edges.

The manifest's `recordActions` relationship is always present: the active rows of a collection the
caller may read, with no profile or the caller's, by `sortOrder` then `name`, served without
`profile` and `active`. The server cannot judge `visibleWhen` (it reads a record): the page's core
does, and a press goes through the normal record API, where validation, field security and the
approval lock still decide. A change to a row changes the manifest's stamp and fires
`manifest.changed`.

## Seeded views

`metadata/system/records/ui-views.json` seeds the setup views that routes target by name:
`core.views`, `core.views.new` and `core.views.edit` (spec p2/35), and spec p2/19's
generated admin screens: `core.config-editor`, `core.setup-audit`, `core.config-dictionary`,
`core.settings`, `core.quotas` and `core.tenants`. The record page step (spec p2/35 R16): the
collection page `core.collections.detail` holds a `kn.action-button` "Record page" to the route
`core.collections.record-page` (`/collections/:id/record-page`, `CUSTOMIZE_APPLICATION`), whose
view holds the setup block `kn.record-page-start`: it opens `core.views.edit` on the view of the
collection's general `detail.page` assignment of area `app`, else on the collection's own
`tenant.record-page.<collection>` (made unpublished from `@kn/blocks`' `defaultRecordView` when
missing); the builder's Assign, there whenever the view is published, writes a row for everyone or for
each chosen profile, of the view's own area and never the other area's (spec p8/38 R9, R12). Forms work the same: the "Record form" button
goes to `core.collections.record-form` (`/collections/:id/record-form`), whose
`kn.record-page-start` has `slot: form.page`; a new `tenant.record-form.<collection>` starts from
the detail page (its assigned view, else the generated one), and Assign writes `form.page`. With an
active `detail.page` view template (kn-dev spec p8/33 R13), the step asks first, Generated page
preselected; `core.views.new` likewise offers Blank or a `view` template. `core.view-templates`
(`/view-templates`, `CUSTOMIZE_APPLICATION`) lists the templates in the generic editor. A
seeded view is an ordinary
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

## Route writes (spec p2/33)

`core_authz::routes::RouteRules` holds the rules of an API write: a normalize hook refuses an
unknown `area` (`routeAreaUnknown`; at stage 6, so the field's `enum` stays for forms and it is
that write's only error), and a validator hook reports every other failure at once. Package rows
skip them: `ui_routes::check` covers those at load.

| Code | Pointer | Refused |
|---|---|---|
| `routeNameReserved` | `name` | A new row's name does not start `tenant.`. |
| `routePathReserved` | `path` | The first segment is reserved (`RESERVED_FIRST_SEGMENTS`). |
| `routePathCollision` | `path` | An enabled row matches the same URLs. The fence makes concurrent writes judge each other's commits. |
| `routeTargetUnavailable` | `target` | The view, component or route does not exist, or is inactive, unpublished or disabled; a redirect names itself. |
| `routeTargetInvalid` | `target` | The shape is wrong for the kind, literal params fail the component's `propsSchema`, or a view param shadows a path parameter. |
| `routeParamUnbound` | `target`, `path` | A redirect needs a parameter this row lacks; a path change takes away a parameter an enabled redirect needs. |
| `routePermissionUnknown` | `permissions` | A name is not a permission. |
| `routeExternalInvalid` | `target` | An `external` URL is unsafe, or the row has path parameters or is of area `setup`. |
| `routeSetupCode` | the attribute | A row outside the setup area names authoring code: a component whose `surface` is `authoring` (kn-dev spec ops/ui-portability R6; a module entry with no `surface` reads as authoring only in the setup bundle). |
| `routeRendererMissing` | `target` | An `app` or `portal` row's component target lacks a renderer `ui.portability.required-renderers` lists (kn-dev spec ops/ui-portability R8). Judged only when the target has no other error, so an authoring target answers `routeSetupCode` alone (R9). |
| `routeSetupPermission` | `permissions` | A `setup` row has no permission, or lists one that is not setup-grade (spec p2/41 R6, X13). |

`propsSchema` runs only when the target changes, on literal top-level params: a stored row never
blocks a title edit. Disabling a route an enabled redirect names answers `409 IN_USE` with the
redirect in `meta.dependants`. A package row that would take an enabled row's URLs installs
disabled and keeps the package's hash, so it reads as modified and an upgrade keeps it (R23).

## Setup-grade permissions and author limits (spec p2/41)

- **Setup-grade.** The embedded permission catalog states `setupGrade` on every row (a package
  check); all but `API_ACCESS`, `MANAGE_LISTVIEWS` and `VIEW_CREDENTIALS` are setup-grade
  (`MANAGE_APPROVALS` is admin-grade since kn-dev spec p3/11 C17), and no seeded ordinary member's profile (`API_ACCESS` without `VIEW_SETUP`)
  holds one (`no_ordinary_profile_holds_a_setup_grade_permission`). Code reads the flag from the
  binary's catalog (`core_model::registry::setup_grade_permissions`), never from a row: a setup
  row must list at least one and only those on a write (`routeSetupPermission`); on a manifest
  read a setup row keeps only its setup-grade names (the others are ignored, and dropped from
  the served `permissions`), and one with none left is dropped. `MANAGE_TENANTS` counts only
  through the platform-admin grant. Module catalogs state the flag too; admission and the
  manifest count the core catalog's.
- **A bad row** (R12). The manifest checks each stored `ui-routes`, `ui-setup-categories` and
  `ui-menus` row against its generated config type schema (`ui_manifest::conforming`; the
  row's own columns and null members aside) and a route's `permissions` against "a list of
  names". A failing row is dropped and its name logged, never its content; the manifest still
  answers `200`.
- **Author limits** (R16, `core_authz::author`): on a create, `PATCH`, revert or apply of
  `ui-views`, `ui-routes` or `ui-slot-assignments`, each view node, view `actions` entry or
  `target` added or changed asks its author for the catalog entry's `authorPermission`, for the
  `writePermission` of a collection or config type a literal `x-kn-writes` prop names (a view
  route's literal `params` value feeding a `{"$route": …}`-bound one included), and for
  `MODIFY_ALL_DATA` when such a prop is bound. Record actions are found by the props schema's
  `x-kn-ref` to `components`. Refusal: `403 VIEW_AUTHOR_NOT_PERMITTED` at the placement, nothing
  written. Removing a node, and every trusted actor (packages, resets), is free. A user
  collection has no `writePermission`, so a literal one asks nothing beyond its object grants.
- **`ui-setup-categories`** (C8) is writable like `ui-routes` (`CUSTOMIZE_APPLICATION` or
  `MODIFY_ALL_DATA`), takes the tenant fence, has an immutable `name`, refuses a blank label or
  group (`categoryBlank`), keeps a category a route names (G2) and reverts. `_revert` works on
  `ui-routes`, `ui-setup-categories`, `ui-menus`, `ui-slot-assignments`, `ui-views` and
  `ui-themes` (a revert never writes a personal row's owner).

## The manifest's stamp and frame (spec p2/33 R25, R26)

`data.attributes.version` is the SHA-256 of the caller's canonical document without `links`
(`ui_manifest::stamp`): per caller, so it discloses nothing. `core-realtime`'s `manifest_input`
lists the collections the document reads; a change of one, or of a principal's scope, sends
`{"type":"manifest.changed"}` to every socket of the tenant, once per 250 ms. The shell compares
stamps, so a frame for a change the caller does not see costs one read and nothing else.
`ui.manifest.recheck-seconds` paces the shell's re-read while its socket is down.

`ui_manifest::visible_routes` drops a row of a type's closed area and any row outside the setup area
that names setup code, even one that reached the table without the validator (R20).

## Messages (spec p2/41 → Copy)

`ui-messages` rows (`docs/config-types.md` → Messages) hold admin and app copy per key and locale.
The core package seeds the setup copy, area `setup`, locale `en`: `metadata/system/records/ui-messages.json`
is generated by `core_model::package::tests::ui_messages_seed_is_generated` from
`metadata/ui-messages.en.json`, a link to kn-shell's `mfe/setup/messages/en.json` (`docs/metadata-package.md` → UI messages).

**`GET /{slug}/api/ui/messages`** (`core_authz::ui_messages`, a security path) answers the singleton
`ui-message-catalogs`: `id` and `attributes.locale` the chosen locale, `attributes.messages` the map
`{key: string | {other, …forms}}`. Any query parameter is `400`; `401` without a session, `403`
without `API_ACCESS`; `Cache-Control: no-store`. In one `TenantTx`, per request, with no cache:

- the locale chain: the caller's `users.locale`, then its language, then `en` (lower case, `_` read
  as `-`); per key the most specific locale wins. The chosen locale is the chain's most specific
  locale that has a row, else `en`;
- rows of area `app` reach every caller; any other stored area reads as `setup` and reaches only a
  caller with setup access, admission's setup bit (`core_authz::views::caller_facts`, one SQL
  definition shared with view admission): an `INTERNAL` user who may open an enabled setup route
  by a setup-grade permission;
- a row whose `text` is malformed (SQL skips the hook) is left out and logged by key and locale,
  never by content.

**The manifest** reads the same catalog in its transaction:

- `attributes.messagesVersion` is the SHA-256 of the catalog's canonical JSON (locale and
  messages), and the document's stamp covers it (`ui_manifest::with_messages_version`), so any
  copy change moves the stamp. `ui-messages` is a `manifest_input`, so a write sends
  `manifest.changed`.
- **Label overlay** (design call 9, `ui_manifest::overlay_labels`): a catalog row
  `label.<type>.<natural key>.<field>` replaces the served value of
  - a route's `title` or `description`: `label.ui-routes.<route name>.title`;
  - a setup category's `displayName` or `description`: `label.ui-setup-categories.<name>.displayName`;
  - a shared menu item's `label`, at any depth: `label.ui-menus.<menu name>.<item key>.label`
    (a personal menu takes no overlay; an item key with `_` cannot be named, since a message key
    segment is `[a-zA-Z0-9-]+`).

  The rows are unchanged; a menu link without its own label takes the overlaid route title. A
  `label.` row is area `setup` unless written `app`, so a member sees it only when it is `app`.
