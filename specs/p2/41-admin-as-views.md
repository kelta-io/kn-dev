# P2.41 — Admin as views: no hard-coded admin

> **Status:** Spec approved by Craig, 2026-11-06: Q1, Q2, Q3 and D8 accepted as recommended. Security slice. **Built 2026-11-07** (§9): `acceptance/ui-runtime/tests/admin-as-views.spec.ts` passed 36 of 36 twice on a local all-in-one stack; no split-topology or gate run yet. Independent adversarial SPEC review, 2026-11-06: five passes, every finding closed in this text and the annex, final verdict no blocker. D8 was accepted as written. **Amended 2026-11-11:** `resync` re-reads a setup view in place for at most 10 seconds (D10), with the annex's setup paragraph, its browser rules and G14; built in kelta-io/kn-shell#101 and #102; accepted by Craig, 2026-11-11 ("Accept, merge #504"). **Amended again 2026-11-11:** `view.unavailable` and a `503`, timeout or network failure join `resync` under the same bound (D10), which widens D8's bound, accepted by Craig, 2026-11-11 ("Accept #509"); built in kelta-io/kn-shell#103 and #104. #101–#104 are released in kn-shell v0.9.3, pinned for the Phase 3 gate (spec p3/16 §9).
> **Repos:** kn-protocol, kn-sdk-rust, kn-core, kn-edge, kn-sdk-web, kn-shell, kn-dev · **Extractor session:** p2/41 extraction, 2026-11-06 · **Implementer session:** p2/41 implementation, 2026-11-07.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Today's Kelta compiles its admin pages; it is evidence of the jobs, not of the design.
> **Kelta Next evidence:** read at `origin/main` on 2026-11-06: kn-core `479a88f`, kn-shell `94c8897`, kn-sdk-rust and kn-edge `main`. Specs 22, 23, 33, 34, 35 and 36 were read from their open PRs (kelta-io/kn-dev#329, #330, #331).

## 1. Scope

Inventory rows: none. No row describes this job: every admin page of today's Kelta is compiled.

**The requirement** (Craig, 2026-11-06, verbatim): "I want to make sure that there is no hard coded
admin and that all of the admin UI is 100% metadata driven and 100% configurable using the same
WYSIWYG editor we would use for any other view in the system. I want to ensure that the entire
platform is configurable and that a database update could reconfigure anything in the admin
sections."

**The rule.** Every admin screen, its route, its menu entry, its chrome regions and its copy are
rows. Code is mechanism only: blocks and record actions, the view runtime, the router, boot and
sign-in, bundle loading, server enforcement. The view builder (p2/35) edits admin views exactly as
it edits any other view, its own view included. Authorization stays on the server: editing an admin
view grants nothing.

This supersedes README design calls 7 and 10 and p2/09a's "every setup page is bundle code". The
`setup` bundle stays, so a non-admin browser still loads no admin code, but it holds blocks and
actions, not pages.

Black-box cases: `acceptance/ui-runtime/tests/admin-as-views.spec.ts`. Every Phase 1 and 09a
`acceptance/ui/` setup case must keep passing through the views, with the same test ids (p2/22 moves
the menu ids).

### What exists now

| Thing | Today |
|---|---|
| Setup routing | Data: 21 `area: setup` rows in kn-core `metadata/system/records/ui-routes.json`. |
| Six routes | `core.setup-hub`, `core.collection-wizard`, `core.collection-detail`, `core.profile-editor`, `core.component-detail` and `core.resource-browser` render hand-written React in `kn-shell/mfe/setup/src`. About 2,700 lines. |
| Fifteen routes | Target `kn.record-list`, `kn.record-form` or `kn.record-detail` as `component` rows: data, but not views, so the builder cannot open them. |
| Chrome | `mfe/setup/src/SetupChrome.tsx`: header, sidebar, breadcrumb and visit recording, compiled. |
| Menus | `SetupNavigation`, `UserMenu` and `ObjectNavigation` compiled. p2/22 replaces them with rows. |
| Copy | About 240 keys compiled in `mfe/setup/src/messages.ts`. The shell's catalog only adds keys and never overwrites one. |
| Lists in code | `NOT_HUB_ENTRIES` in `crates/core-model/src/ui_routes.rs`; route-name constants in blocks (`SETUP_ROUTE`, `RECORDS_ROUTE`); `EXPIRY_CHOICES` in `userApiTokens.tsx`. |
| Runtime | No view runtime exists (p2/29 is not Built). |
| Recovery | Direct SQL only. `_revert` is refused on `ui-routes` (`readOnly`), no reset exists, and `migrate` restores nothing (`KEEP_MODIFIED`, `KEEP_DELETED`). |

### Code and data

| Stays code (mechanism) | Becomes rows |
|---|---|
| Boot, sign-in, session, refresh; kn-identity's pages | Every admin screen: a `ui-views` row of area `setup` |
| The router, `mayOpen`, not-found, access pages, `bundle-unavailable` | Every admin route: a `ui-routes` row whose target is a view |
| The view runtime and the bundle loader | The setup chrome's arrangement: the view `core.chrome.setup` |
| Blocks and record actions: their inner layout and behavior | Which blocks a screen has, their order, props, bindings and actions |
| The app chrome's frame (D3) | The sidebar, the user menu and the app nav: `ui-menus` rows (p2/22) |
| The safe-mode entry, its banner, the fallback frame | Every admin string: `ui-messages` rows, per locale |
| Server enforcement: permissions, validators, RLS | Hub entries: `setupCategory` on the row; slots: `ui-slot-assignments` (p2/34) |
| System collection definitions, the permission and component catalogs, API error text (→ Direct database updates, the honest limit) | |

### Views gain an area

`ui-views` gains `area`: `app` (default) or `setup`, the word p2/33 and p2/34 already use.

- **Setup-grade permissions.** The embedded permission catalog gains `setupGrade: true`, seeded on
  every permission of the catalog except the three that ordinary users hold: `API_ACCESS`,
  `MANAGE_LISTVIEWS` and `VIEW_CREDENTIALS` (`MANAGE_APPROVALS` became setup-grade with spec p3/11
  C17, Craig 2026-11-08) (seeded on Standard User and similar
  profiles). Two package checks hold it: every catalog row states the field, and no seeded profile with
  `API_ACCESS` and without `VIEW_SETUP` holds a setup-grade permission. A setup row must list
  at least one, and only those (`routeSetupPermission`). The manifest and setup access read the
  flag from the embedded catalog and ignore any other name on a setup row, so neither an author nor
  a SQL edit can open admin code to a member: `API_ACCESS` on `core.users` is refused on a write,
  and so is `MANAGE_LISTVIEWS`; a row holding only such names is dropped on a read. This one line is deliberately not configurable,
  because the owner's rule that a member loads no admin code outranks it.
- **Admission.** A view of area `setup` renders only for a caller with **setup access**: the caller
  is `INTERNAL`, and some enabled `ui-routes` row of area `setup` lists a setup-grade permission the
  caller holds. Everyone else gets the uniform `404 VIEW_NOT_FOUND` of p2/29 R2. This bit joins the
  minimum projection of p2/29's annex §2, computed by the same statement, before any definition is
  read, with the setup-grade names passed in as a parameter from the embedded catalog.
  `MANAGE_TENANTS` counts only through the annex's guarded platform-grant read, never a profile
  row. Any `area` value but exactly `app` reads as `setup`, so a bad SQL value fails closed. A
  view's single `requiredPermission` (p2/29 Q1) still applies on top; seeded setup views leave it
  null, because a route's any-of list does not fit one permission.
- **Names.** A view name starting `core.` or the prefix of a module this binary embeds is reserved
  (`view_name_reserved`, as 33 R18 and 34 R14 reserve theirs), installed or not: only a package or a
  reset creates one. A tenant therefore cannot take over a seeded name, and reset finds its row. A
  plan that would create a reserved name (31 R16's `replace`, a tree restore of a deleted row) becomes
  a `reset` step. A bundle row or a Phase 4 module's name stays ordinary, and adopting one still ends
  in `RESET_NOT_AVAILABLE`.
- **Setup code.** A view of area `app` may not hold a component or a record-action key the catalog
  marks `bundle: setup`. The write answers `422 VIEW_SETUP_CODE` with a pointer at the node.
- **The boundary** of p2/33 R20 then reads: a route of another area may not target a view of area
  `setup`. The read-time drop of R20 stays, and it holds against a SQL edit (R8).
- A route's `target` of kind `view` may carry `params`: literal strings or booleans. The view reads
  them with `{"$route":"<name>"}` as if they were path parameters, and the runtime reads
  `slots: true` as p2/34 R19 says. A name equal to a path parameter is refused. One seeded view then
  serves many routes (the generated editor, below).

### Seeded admin rows

Each `area: setup` row targets a view of the same name. A package check (`setup_rows_target_views`)
fails a package whose setup row has a `component` target. A tenant may still point a row at a
component, under R16: it is their row, and the builder simply cannot open it. Slices 19, 22, 23, 33,
35 and 36 add their rows to this table in their own seed; each setup record route sets
`params.slots: true` (p2/34 R19).

| Route | View holds |
|---|---|
| `core.setup` | `kn.page-header`, `kn.setup-directory` with `layout: links` (spec p8/36 R14, which dropped `kn.setup-stats` from the seeded view; the block stays) |
| `core.collections`, `core.users`, `core.profiles`, `core.components`, `core.resources.records`, `core.security-audit`, `core.login-history` | `kn.page-header`, `kn.record-list`, with today's `target.params` as props |
| `core.collections.new` | `kn.wizard` with four `kn.wizard-step`s (below) |
| `core.collections.detail` | `kn.record-detail`, with `kn.record-header`, `kn.field-list-editor` |
| `core.collections.edit`, `core.users.new`, `core.profiles.new`, `core.resources.record-new`, `core.resources.record-edit` | `kn.record-form` |
| `core.users.detail`, `core.resources.record`, `core.security-audit.event` | `kn.record-detail`, with today's `actions` |
| `core.profiles.detail` | `kn.record-detail`, `kn.tabs` of three `kn.grant-matrix` |
| `core.components.detail` | `kn.record-detail`, `kn.component-spec`, `kn.dependants-list` |
| `core.resources` | `kn.page-header`, `kn.collection-cards` |
| `core.recovery` (new, `/recovery`, `CUSTOMIZE_APPLICATION`, category `userInterface`) | `kn.admin-changes` (→ Recovery) |

The generated editor (p2/19) is one seeded view `core.config-editor` holding `kn.config-editor`, with
`configType` bound to `{"$route":"configType"}`. Each generated route `core.config.<type>` targets
`{kind:"view", ref:"core.config-editor", params:{configType:"<type>"}}`. There is still no per-type
code and no per-type view. A tenant who wants one type's editor different points that route at a
copy.

### Pages and chrome become blocks

Each block has a descriptor and a catalog entry with `bundle: setup` (p2/33 C7) and placement `view`.
A record action keeps kind `action`. Blocks take route names, collection names and choices as props,
never as constants, so the seeded row says where a link goes.

| Today | Becomes | Logic that needed a home |
|---|---|---|
| `SetupHub.tsx` | `kn.setup-stats`: `stats` prop, one count read each. `kn.setup-directory`: search, pinned and recent entries, category tabs, the tiles | Tiles come from the manifest's rows and categories; pins and recents stay in `localStorage`, keyed by route name |
| `CollectionWizard.tsx`, `wizard/steps.ts` | `kn.wizard`: `steps` slot, step validity, a draft held in block context. `kn.wizard-step`: `title`, one slot. Children: `kn.collection-basics`, `kn.field-list-editor` in draft mode, `kn.grant-matrix` in draft mode, `kn.collection-review` | **Wizard create** is the record action `core.collections.create`, on the last step: one `POST /api/collection-definitions`, then the grants, as today. A failed grant keeps the collection and says which grants failed |
| `CollectionDetail.tsx`, `FieldDialog.tsx`, `PicklistEditor.tsx`, `FormulaSamples.tsx`, `fields.ts` | `kn.field-list-editor`: the field table, add, edit, delete and reorder, the **field form** (beside the list from 1024 px, in a dialog below it and in the wizard: spec p8/36 R16–R19), picklist values, and the shared formula editor with samples. `core.collections.delete`: the confirm and force flow | **Formula checks** call p2/16's check API from the dialog, as today. The block runs no second validator |
| `ProfileEditor.tsx`, `profiles/grants.ts` | `kn.grant-matrix`: `scope` of `system`, `object` or `field`, `profile` bound to the record, with its save bar. `core.profiles.edit`, `core.profiles.copy` (actions) | **Profile grants** are one block for three scopes. It sends the write list it sends today |
| `ComponentDetail.tsx` | `kn.component-spec`: `section` of `summary`, `props`, `events`, `slots`, `testIds` or `a11y`. `kn.dependants-list`: `configType`, `key` | **The dependants graph** reads spec p2/08's graph API. p2/19's data dictionary uses the same block |
| `ResourceBrowser.tsx` | `kn.collection-cards`: `recordsRoute` prop, search, count | |
| `signInLink.tsx`, `userDelivery.tsx`, `userApiTokens.tsx` | Stay the record actions `core.users.sign-in-link`, `core.users.invite`, `core.users.reset-password`, `core.users.api-tokens`, placed by `actions` on `kn.record-detail`. `userApiTokens` takes `expiryChoices` as a prop | **Claim-link mint** stays `useIssuer().mintClaimLink`, on the user's click in an action dialog. **One-time token display**: rule R17 |
| `SetupChrome.tsx` | The view `core.chrome.setup` (below) | |

`kn.wizard`, `kn.field-list-editor` and `kn.grant-matrix` hold their working draft in block context,
as p2/34 R4 does for a record, because p2/29's typed `state` is not a form store. Nothing in a draft
is bindable.

### The views list hides system views

`core.views` lists tenant views first. The `ui-views` collection has a system-maintained boolean
`systemView`, default false: the package loader sets it on every view the platform package ships, and
a view a tenant or another package makes stays false. The list's `kn.record-list` carries a `toggle`
filter on it, "Show system views", off by default (`whenOff: false`), the same control as "Show
system collections" on `core.collections`. A tenant that wants the shipped views turns it on. Rows
already loaded are marked by the migration from their package provenance, so the list hides them at
once. Nothing in the list is hardcoded by name: a tenant's own copy
of a shipped view is `systemView: false` and shows by default.

### The setup chrome

`ui-routes.chrome` keeps its values. The bundle's `setup` expose shrinks to a host: it reads the view
`core.chrome.setup` through the ordinary render route, mounts it around the router's outlet, keeps it
mounted across navigation, and records setup visits for the recent list (p2/09a R3).

The seeded view:

| Node | Block | Notes |
|---|---|---|
| frame | `kn.setup-frame` | landmarks and skip links; slots `header`, `sidebar`, `main` |
| header | `kn.brand`, `kn.action-button` to `core.app.home`, `kn.breadcrumb`, `kn.shell-slot`, `kn.user-menu` | `kn.shell-slot` renders p2/34's `shell.header` rows of area `setup`; `kn.user-menu` renders p2/22's `user` region |
| sidebar | `kn.menu` with `region: setup` | p2/22's `MenuItems` |
| main | `kn.outlet` | the router's page; `shell.overlay` rows after it |

`kn.outlet` is valid only in a view of area `setup`, at most once. A write that leaves the published
`core.chrome.setup` without exactly one outlet, or with it under a `visible` condition or a slot a
block mounts conditionally (`kn.tabs`, a dialog), is `400` at `/data/attributes/definition`
(`VIEW_CHROME_OUTLET`), the same kind of lockout guard as p2/22's. If the view is missing, unpublished
or unparsable, or if no outlet has registered with the host after its first commit, the host mounts
the **fallback frame**: skip links, the outlet, p2/22's last-resort items, and the safe-mode link for
an eligible caller. The check at run time covers a SQL edit the validator never saw. A setup screen
therefore always renders.

The app chrome stays a compiled frame (D3). Rows fill it: the `app` and `user` menus (22), the theme
and brand (23), `shell.header` and `shell.overlay` rows (34).

### Copy

A new config type `ui-messages` holds admin copy. `mfe/setup/src/messages.ts` goes away, and block
code keeps calling `t(key)`.

| Field | Type | Rules |
|---|---|---|
| `key` | `STRING`, natural key part | ≤ 120, `^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9-]+)+$` |
| `locale` | `STRING`, natural key part | ≤ 20, `^[a-z]{2,3}([_-][A-Za-z0-9]{2,8})*$`, unique ignoring case per key, as `message-templates` |
| `area` | `STRING` | `setup` (default) or `app` |
| `text` | `JSON` | a string, or a plural map with `other`; each ≤ 2,000 characters; plain text, never HTML |

Reads need `VIEW_SETUP`, writes `CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA`, like the other `ui-*`
types. It is `kind: config`, with history, provenance, `ConfigChanged`, a JSON Schema and the round
trip. Tenant-created keys start `tenant.` or `label.` (`message_key_reserved`); a module's own
package apply may also create keys under `module.<moduleId>.`, with placeholders from its
package (spec p4/08 C13). A tenant may edit a
packaged row and may add a locale variant of a packaged key, as for `message-templates`. Count is a
quota, `quota.ui-messages`, default 5,000.

- **Placeholders.** A write to a key with a packaged row must keep exactly the packaged text's
  `{placeholders}` (`message_placeholders`), in every plural form and locale. The rule binds at the
  write: after an upgrade that changes a key's placeholders, an edited row keeps its old ones and
  shows `packageUpdate`. The renderer leaves an unknown placeholder visible as written and never
  fails. No safety rests on copy: R19 shows a confirm's target outside any message.
- **Delivery.** `GET /{slug}/api/ui/messages` is a JSON:API singleton `ui-message-catalogs`, `id` the
  chosen locale, attributes `locale` and `messages`. It takes no query parameter and answers
  `Cache-Control: no-store`. It holds rows of area `app`, plus rows of area `setup` only for a caller
  with setup access, so a member never receives admin copy. Rows of area `identity` (spec p5/02 C9:
  kn-identity's page copy, written only with `MANAGE_USERS`) never reach this catalog; core sends
  them only to kn-identity. The setup host reads it with the chrome,
  before the first setup render.
- **Locale.** The caller's `users.locale`, then its language, then `en`. Core resolves it; the
  browser sends nothing.
- **Liveness.** The manifest gains `attributes.messagesVersion`, a hash of that caller's catalog, so
  p2/33's stamp moves with any change. The shell's catalog gains `replace`: a data catalog overwrites,
  unlike the add-only `addMessages`.
- **In a view.** p2/29's closed bindings gain `{"$message":"<key>","values":{<name>:<non-formula binding>}}`
  for `x-kn-bindable` text props. A literal string stays valid and is one locale. Seeded views use
  `$message`. The builder's binding toggle (p2/35 R6) gains it, and the inspector edits the text of
  a `$message` prop in place, writing the `ui-messages` row of the author's locale, so copy is
  edited in the same WYSIWYG editor as everything else.
- **In rows.** Design call 9's overlay lands for these rows: the manifest replaces a route's `title`
  and `description`, a category's `displayName` and `description`, and a menu item's `label` when a
  `ui-messages` row `label.<type>.<natural key>.<field>` exists for the caller's locale. No data
  migration is needed.
- A missing key renders the key, visibly. A failed catalog read shows `view-error` with Retry, never
  a blank screen.
- **Source of the seed.** kn-shell keeps `mfe/setup/messages/en.json` beside the blocks that use the
  keys. kn-core vendors it as `metadata/system/records/ui-messages.json`, and `distribution.py check`
  compares them byte for byte, as it does the component catalog. A build check (B11) fails a `t()` key
  with no entry.

Sign-in, boot and the shell's own pages keep their compiled catalog: those strings render before any
manifest exists (D4). API error text stays where README → Cut or merged put it.

### How admin code stays out of a non-admin browser

1. The manifest holds no setup route for a non-admin, so nothing asks for the bundle (p2/09a).
2. A setup view answers `404` to them, and `ui-messages` of area `setup` never reach them.
3. A view of area `app` cannot hold a setup block (`VIEW_SETUP_CODE`), and an app route cannot target
   a setup view.
4. A setup row opens only on a setup-grade permission, on write and on read (above), so no edit can
   put a setup route in a member's manifest.
5. **The shell refuses at run time, for a SQL edit or a race.** `bundleKeysOf` and `chromeOf` return
   nothing of the bundle's for a row whose `area` is not `setup`, and the view runtime resolves a
   `bundle: setup` key only under a setup route. Anywhere else the node shows the unsupported placeholder and requests nothing.
   `shell.view` (`/app/views/:view`) refuses a render whose `area` is `setup` and shows not-found.

`exposes` gains kind `block`. A block's chunk loads through p2/09a's loader, by hash, when a setup view
first mounts it. Metadata names a key; the build-time bundle map says which file. The member's entry
grows only by key names in that map, which B5's budget covers.

### Editing grants nothing

A view runs as its viewer, so a view grants its author nothing. The risk runs the other way: an
author can put a surface in front of a stronger admin, who acts with their own rights. These rules
bound that.

- **An author places only what they could do themselves** (R16), on every surface that places code:
  view nodes and a view's `actions` map, a route's `target` and its `params`, a slot assignment's
  `target`. The check is data: `component.v1` gains optional `authorPermission`, and a write target
  comes from the collection's own `writePermission`. p2/19's `ConfigTypeRead` filter runs on a row's
  literal `configType` whoever wrote the row, so a writable route opens no type its viewer cannot
  read.
- **Secret values have no way out of their block** (R17).
- **Bound values never become URLs** (R18), and p2/29's rule stands that nothing mutates except on a
  user's explicit action.
- **Confirmations name their target** (R19).

A residual risk remains and is stated in Q1: a screen can still mislead an admin into a click on a
surface the author was entitled to place.

### Direct database updates

A row changed by SQL with no event must still take effect. For the rows of this spec that holds
because the server reads these rows on each request. A private browser copy of the manifest must be
revalidated against the freshly authorized representation before reuse.

| Rows | Who holds them | A SQL change takes effect |
|---|---|---|
| `ui-routes`, `ui-setup-categories`, `ui-menus`, `ui-slot-assignments`, `ui-themes`, `ui-messages` | Read per request. The manifest requires private revalidation, and the catalog uses `no-store` | At the next read, on every pod |
| `ui-views` | Read per render request, from the live row, after admission | At the next render, on every pod |
| An open browser | The manifest in memory; a mounted view's definition | See below |

- **Render.** W (the config version) does not move on a SQL edit, so W is correlation only. The
  definition is read from the live row, never from `record_version`, and render adds the attribute
  `contentHash`, a SHA-256 of the canonical definition. Nothing uses that hash for admission. The first
  build has no `304` (annex §2 allows this). The shell keeps no definition past unmount.
- **An open shell.** With no event there is no `manifest.changed`, and p2/33's stamp covers only the
  manifest document, not a view's content. So at each `ui.manifest.recheck-seconds` tick, socket up or
  down, the setup host re-reads the manifest **and** re-renders each mounted view (the chrome and the
  page: two reads per admin tab). A moved `contentHash` swaps the tree, a `404` closes it, and a moved
  `messagesVersion` re-reads the catalog. An open admin shell therefore converges within one interval
  (default 60 seconds, ceiling 300 for this setting). A new page load sees a change at once, and an open
  tab when it regains focus (p2/33 R27). Each tick is a full admission through the render route, so
  nothing here discloses a view the caller may not read.
- **App views.** A member's shell stays on p2/33's triggers, because a poll per member tab costs more than
  it buys. An open custom page sees a SQL edit at its next load, and a SQL edit that tightens an app
  view's access binds at the next admission but does not close an open view: run `kn config refresh`.
- **A message no one edited has no row.** (revised 2026-12-29, spec
  [ops/tenant-provisioning](../ops/tenant-provisioning.md) Part A) `ui_message` holds only the messages
  a tenant edited or added; reads use the view `ui_message_live`. To change an unedited message by SQL,
  insert it into `ui_message` with the `id` the view shows. Its `_history` starts at the first edit
  through the API.
- **SQL takes no fence.** It is the operator's act, outside annex §6's proofs, and atomic only with itself.
- **A bad row.** SQL skips every validator, so every reader tolerates what it finds. The manifest
  answers `200` and drops a row that fails its schema, a wrong-typed `permissions` included, since
  today's `may_open` would read that as empty and open the row. It logs the row's name once, never its
  content. A malformed definition shows `view-error`, not a failed page. One bad row must never stop a
  member's boot.
- **History.** A SQL edit writes no version, so `_history` does not show it; the next API write's
  version does. `modified` is computed from content, so provenance sees it and reset works. An edit
  that leaves `updated_at` alone keeps the old ETag, so a later builder save wins without a conflict.
  The runbook says to set `updated_at`.

**Other admin rows are cached.** The admin sections also edit rows that have registries, fed by
`ConfigChanged` under rule 3: settings, tenants, user collection definitions, quotas, Cedar bundles and
the edge's tables. A SQL change there is seen at the next event on that type, at a registry's backstop
reload where it has one (settings: `cache.backstop-ttl-seconds`, 600 seconds), or at a restart. A stale
Cedar bundle keeps the old decision until then. For these an operator runs:

```bash
kn config refresh <tenant-slug> --type <config-type>
kn config refresh --platform --type <config-type>
```

It reads only `DATABASE_*` and enqueues one new event through the outbox. `kn.config.reload` is a protocol
event of its own, `{collection, tenantId?}`, on its own subject, because `ConfigChanged` needs a `record_id`
and its `Reloaded` change is documented as never published. `ConfigDispatcher` (kn-sdk-rust) maps the event to
the rebuild delivery handlers already take through `is_reloaded()`, so a row deleted by SQL drops out too, and
rule 3 holds: registries still mutate only in their handler.

- **Cost.** That rebuild is whole-registry on every pod (`read_all`, the edge's `drop_all`), even from the tenant
  form, so this is an operator's tool, and the command says so.
- **Rollout.** kn-sdk-rust's dispatcher ships first. A pod without it never subscribes and reloads at its backstop
  or restart. No payload of an existing event changes.
- **Scope.** The tenant form runs in one `TenantTx`. `--platform` runs in one labelled `PlatformTx` for sources with
  platform scope (the edge's route table, tenants, platform settings).
- **Heads.** In the same transaction it moves what the type feeds: `authz_revision` for an authorization input, C for
  components, L for tenant limits, G for global limits and schema (annex §4). `--platform` on a type feeding
  per-tenant heads loops tenants, one `TenantTx` each (rule 4).
- **Open views.** Core's realtime hub takes the reload as well, since its broadcasts do not pass through
  `ConfigDispatcher`. For a `ui-*` type it closes that tenant's view watches and sends `manifest.changed`, so
  an open view re-admits, app views included.

**The honest limit.** Some admin behavior is not in the database at all, and no SQL reaches it:

- System collection definitions are embedded, and `serve` reads none from the database (kn-core
  `docs/metadata-package.md`). The `collection` and `field` rows of system collections are a projection:
  changing one changes nothing, and `ui-views`' own fields and permissions change only with a release.
- The `components` and `permissions` catalogs are package data tied to compiled code. A SQL row cannot
  add a block, and a block's inner layout is code.
- Bundle files, boot, sign-in, the fallback frame and API error text are code.

### Setup views and the watch

p2/29's annex §5 gates a live view on an acknowledged watch, refuses polling, and, when this was
written, unmounted on every invalidation. Those rules protect a view showing data to an end user. Applied as written they would stop
every setup screen while the socket is down and destroy a wizard on any config event, so views of area
`setup` take these narrower rules. App views keep §5, which since 2026-12-28 gives a drawn app view
D10's 10 seconds too (p2/46 R40).

- **Socket down or watch unavailable.** A setup view may paint on a fresh HTTP admission alone, with no
  ack. The host re-admits by render at each tick. A tick that does not answer `200` closes the gate: a
  `404` unmounts at once; a `503`, timeout or network failure is read again within D10's bound, and with
  no `200` by then shows `view-error` with Retry, with no tree behind it; any other failure closes at once.
  A closed chrome view mounts the fallback frame, with the page gated on its own tick, so R24 holds; a
  `404` there shows not-found. The bound on a revocation, in this state only, is one interval (at most
  300 seconds), plus the tick read's own retries and timeouts (p1/11), plus 10 seconds, and not five. `view.denied` always unmounts at once. Admins must be able to work while realtime is down;
  that is why this trade is made (D8).
- **Routing.** A setup watch closes only on its own inputs: this view, the principal, profile and
  grants, the permission catalog, tenant status, `ui-routes` rows of area `setup`, and C, L and G.
  It takes no tenant-wide close on an unrelated config event.
- **`refresh` re-reads in place; an uncertain admission keeps the tree for 10 seconds.** `refresh` now
  means only that this view's content changed: the old tree stays until a fresh admission answers. Three
  events make a painted setup view's admission uncertain (D10): `view.invalidated` with reason `resync`
  (the replica lost its proof of currency: it reloaded a stream it reads, which may stand in for an access
  change it missed); `view.unavailable` (the replica cannot watch the view now, as while its authorization
  converges); and a render read or tick that answers `503`, a timeout or a network failure. On each, the
  old tree stays and the view is re-admitted: at once after a `resync` or `view.unavailable`, as after a
  lost socket or a renewed token (which are not uncertain here: D8 lets it stand unwatched), then after a
  backoff from 500 ms, doubling, after each such failure. `view.unavailable` also watches the view again
  after the same backoff. Only a `200` ends the uncertainty: an equal `contentHash` changes nothing, and a
  new definition replaces the tree. A `404` or `view.denied` unmounts at once, any other failure (a `500`,
  an unusable document) closes at once, and with no `200` 10 seconds after the first uncertain event the
  gate closes as a failed tick does; no tick runs meanwhile. A first read that fails has no tree to keep:
  it shows `view-error`. `access` and `denied` close and unmount at once as §5 says.
- **Drafts survive a close.** The setup host keeps block drafts in memory, keyed by tenant, principal,
  sign-in session, route name, route params, view and node id, outside the tree. A token refresh keeps the
  sign-in session. After a re-admission for the same key, the block takes its draft back. A deny, a change
  of principal, session or tenant, or any navigation discards them. A draft holds only what this user typed, so re-showing it reveals nothing the server
  would withhold. R17's secrets are never drafts: a close loses them. Blocks drawn by the shared core keep
  theirs in the core, by the same rules (p2/46 R40a).
- **Safe mode has no watch.** Its views are package content, and `view.subscribe` would read the tenant's
  rows. It re-admits by its own render at each tick.

### Recovery

Nothing is frozen, so recovery is the safety net. p2/22's lockout guards stop the common mistakes;
everything else below is for what gets past them. Four tools, in order of reach:

1. **Revert** (`_revert`, p2/19's panel) works on all seven `ui-*` types (`ui-routes`, `ui-setup-categories`, `ui-menus`, `ui-slot-assignments`,
   `ui-views`, `ui-messages`, `ui-themes`). `readOnly` goes from
   `ui-routes` (33) and `ui-setup-categories` (here). A revert runs every validator and creates a new
   version.
2. **Reset to the seeded default**, on any package row of any config type. `POST
   /{slug}/api/admin/config/item-resets` creates a `config-item-resets` resource, with attributes
   `configType` and `key`, or `scope: "admin-ui"`.
3. **`kn ui reset`**, for when no one can sign in.
4. **Safe mode**, for when the screens are broken but the API is not.

**Reset.** One engine serves the API, the command and p2/31's `reset` step. `provenance::record_reset` does
not exist yet: whichever of 31 and 41 lands first builds it. It writes under the UI writer order (annex §3),
through `Pipeline`, whose stages depend on the actor:

| Caller | Actor | Checks |
|---|---|---|
| `…/config/item-resets` | `Actor::User`, as 31 R33 | every stage, and the collection's `writePermission` |
| cross-tenant route | `Actor::PlatformAdmin` | current `MANAGE_TENANTS`, the type is one of the seven; validators run. API-caller guards do not (`is_api_caller`). It writes embedded package content, and with `disableColliding` nothing else but `enabled: false` on tenant rows |
| `kn ui reset` | `Actor::Platform("ui-reset")` | database access; validators run; same limit on what it writes |

The two non-user rows are a named exception to 31 R33, which covers apply. A reset is destructive in 31 R18's
sense, so the UI asks for confirmation over a diff and the command offers `--dry-run`. A one-row reset takes `If-Match` when the row exists; `scope` takes
none, since it writes only rows whose content differs from the package.

| Row | Result |
|---|---|
| Package row, tenant edited it | Back to the embedded content, new version, provenance clean |
| Package row, tenant deleted it | Re-created from the embedded content, new version, provenance `CREATED` |
| Package row, unedited | `201` with `changed: false` |
| `ADOPTED`, `bundle:<name>`, or a tenant row | `409 RESET_NOT_AVAILABLE`: this binary holds no packaged content it owns (p2/31 R23) |
| A reference the row needs is gone, or a route collides | `422` with the pointer, nothing written |

`scope: "admin-ui"` resets, atomically, every modified or deleted `core` and module row in the **admin
set**: `ui-routes`, `ui-views`, `ui-slot-assignments`, `ui-messages` of area `setup`; `ui-menus` of
region `setup` or `user`; all `ui-setup-categories` and `ui-themes`. It needs `CUSTOMIZE_APPLICATION`.
Tenant-created rows are untouched. A collision with a tenant row refuses the whole reset and names the
row. With `disableColliding: true` (`--disable-colliding`) the same transaction instead sets `enabled` to
false on the colliding tenant `ui-routes` or `ui-menus` row and, transitively, on every enabled tenant
redirect naming one of them (p2/33 R15). p2/22's unique index on a region counts enabled rows only (X19). A package row outside the admin set that blocks the disable, such as a retargeted `core.root`,
is reset too. All of it is reported, so recovery never needs SQL. A tenant
under "managed by git" `block` (README Q3) gets the same refusal as any config write.

A platform admin reaches another tenant through `POST /{slug}/api/admin/tenants/{tenantId}/config/item-resets`
(`MANAGE_TENANTS`, `Actor::PlatformAdmin`, the p2/06 pattern), limited to the seven `ui-*` types. It gives
no write to a profile, a grant or a record of another tenant.

**`kn ui reset <tenant-slug> [--type <type> --key <key> | --admin-ui] [--disable-colliding] [--dry-run]`** is kn-core's
command, embedded in `kn` like `kn outbox dead`. It reads `DATABASE_*` only, runs the reset engine in one
`TenantTx` of that tenant as `Actor::Platform("ui-reset")` (`changeSource` `SYSTEM`), prints the loader's
JSON lines, and exits `0`, `1` or `78`. It and the cross-tenant route ignore "managed by git" and say so in
their report, since an operator or a platform admin rescuing a tenant outranks that setting. It prints no row content.

**Safe mode** renders the embedded package's seeded admin rows instead of the tenant's. It reads data, so
it is not hard-coded admin: the rows are the same package content a new tenant gets.

- **Eligible** (Q3, decided): a caller with current `CUSTOMIZE_APPLICATION` or an effective platform-admin grant
  in this tenant. Anyone else gets a uniform `404`, and boot goes on normally.
- **Routes** (one prefix, `no-store`, in OpenAPI): `GET /api/ui/safe/manifest` (the `ui-manifests`
  document), `GET /api/ui/safe/views/{name}` (`view-renders`), `GET /api/ui/safe/messages`,
  `POST /api/ui/safe/entries` (resource `ui-safe-entries`).
- **What it reads.** Rows from `core_model`'s embedded packages, modules included, filtered per caller by
  the same `document()` function without `filter_manifest_targets`, which reads the tenant's `ui_view`.
  Setup access is computed over the embedded routes, because the tenant's may be the broken ones. It reads
  no `ui-*` row of the tenant, so the broken row cannot break it. While the mode is on, every shell re-read
  goes to the safe routes, so p2/33 R27 cannot swap the broken table back in.
- **What it grants.** Nothing: every API call is authorized as usual, and writes work, because the point
  is to fix things. A route hidden by the tenant reappears for those who hold its seeded permission, and
  the server still decides what they may do.
- **Entry.** Any URL with `?safe-mode=1`, or the "Open safe mode" link. The link shows on not-found,
  `view-error` and the fallback frame when the manifest says `attributes.safeModeAvailable` is true. Boot
  needs no route row for this, so it survives a tenant with no routes at all.
- **In the shell.** Boot `POST`s `/entries` first, which writes the audit event `ui.safe-mode.entered`
  (slice 11) through the outbox; if that fails, the shell does not enter. The GETs check eligibility only:
  called directly they return only package content, so they need no audit. The mode lives in
  `sessionStorage` as `<slug>:<user id>` for this tab, and any other tenant or principal clears it.
  `safe-mode-banner` (`role="status"`) stays on every page, with an Exit button.
- `core.recovery` lists the admin set's modified, deleted and update-available rows (`kn.admin-changes`),
  each with a diff and Reset, plus Reset all. It works the same in and out of safe mode.

### Package upgrades

An upgrade follows the provenance table (`docs/metadata-package.md`). An unedited admin row updates, with
one version and one `ConfigChanged`. An edited row is `KEEP_MODIFIED`: the tenant keeps it, whole, with no
merge. A deleted row stays deleted (Q2).

An edited row must not rot silently, so `config-items` gains `packageUpdate`: true when the row is modified
and the embedded content differs from the content the row was installed from. Both hashes exist already.
`GET /api/admin/config/types/{type}/items/{key}/packaged` returns the embedded item form for a diff, as a
`packaged-config-items` resource. The row
shows "update available" in `kn.admin-changes` and in p2/19's panel, and Reset takes the package's version.

An upgrade cannot break an edited view's blocks, because retained majors keep old views rendering (p2/29 Q3).
A package fix to a view does not reach a tenant who edited it, but a view carries no authority, so a security
fix never depends on it: the server enforces it.

### Order and handoffs

This slice depends on 22, 29, 33, 34, 35. It lands in wave 4, after them. 19, 22, 23, 33, 35 and 36 build their
admin screens as views from the start, so nothing is rewritten: each adds blocks and seeds its own route and
view. 19's server half and its blocks need nothing from 29; its seeded routes land when 29 does. kn-core's
server halves of those slices never wait.

**41 builds:** `area` and setup access; `ui-messages`, its delivery and the seed; the blocks and actions for
the six pages; `core.chrome.setup`, the host and the fallback frame; the seeded views of today's 21 setup rows; author limits; reset,
`kn ui reset`, `kn config refresh`, safe mode and `core.recovery`.

## 2. Behavior to keep

| # | Rule | Source |
|---|---|---|
| R1 | An admin opens every seeded setup route and gets the same screen, flows and test ids as before: hub, collections, wizard, field dialog, resource browser, users, profiles, components. | p2/09a R1; `acceptance/ui` |
| R2 | Every seeded `area: setup` row targets a published, active `ui-views` row of area `setup`. | Craig, 2026-11-06 |
| R3 | The builder opens, edits and saves any setup view, `core.chrome.setup` and its own view included, through the same `PATCH`, validator and history as any view. No admin view is special-cased. | p2/35 R24 |
| R4 | Authoring needs `CUSTOMIZE_APPLICATION`, on the tenant's own rows (Q1). Every package row is a per-tenant copy, so an edit reaches no other tenant. | p2/29 §3; Q1 |
| R5 | Editing a view, route, menu or message changes no permission. A loosened `permissions` list shows a screen; the API it calls still refuses. | Craig; p2/29 R9 |
| R6 | A setup view renders only for a caller with setup access; every other caller gets the uniform `404 VIEW_NOT_FOUND`. Setup access counts only setup-grade permissions, read from the embedded catalog, and any `area` but `app` reads as `setup`. A setup row with no setup-grade permission is refused on write and dropped on read. | p2/09a; annex §2 |
| R7 | A non-admin's browser requests nothing under `/ui/setup/`, on every walk. | Craig, Q6; p2/09a C1 |
| R8 | A setup block in an app view is refused on write, dropped from the manifest's routes on read, and refused by the shell at run time with no request. | p2/33 R20 |
| R9 | A row changed by SQL with no event takes effect at the next read, on every pod, for every row in the first table of Direct database updates: render uses the live row, and W is correlation only. | Craig, 2026-11-06 |
| R10 | No server-side cache holds those rows. The ordinary manifest requires private revalidation. The safe manifest, catalog and render answer `no-store`. | rule 3; p2/09a |
| R11 | While the setup host is mounted, the shell re-reads the manifest every `ui.manifest.recheck-seconds`, socket up or down, and re-renders each mounted view. `ui.manifest.recheck-seconds` has a ceiling of 300. | ROADMAP "stamp guards against a missed event" |
| R12 | A row that fails its schema, a wrong-typed `permissions` included, never fails a manifest, a catalog or a boot, and never opens: it is dropped and logged by name. | pitfall: a bootstrap failure on every tenant |
| R13 | `kn config refresh` makes every pod reload a cached type wholesale, through `kn.config.reload` and each registry's handler only, for a tenant or `--platform`, closes view watches for a `ui-*` type, and advances `authz_revision` for an authorization input. | rule 3 |
| R14 | Copy comes only from `ui-messages`: no setup block holds a user-visible literal. | Craig, 2026-11-06 |
| R15 | The catalog holds the caller's locale, then language, then `en`. A member's catalog holds no `setup` row. `text` renders as text, never HTML. A packaged key keeps its placeholders. | p2/07 locale rules; p2/29 R15 |
| R16 | **Author limits.** On a create, `PATCH`, revert or apply of `ui-views`, `ui-routes` or `ui-slot-assignments`, for every view node, view `actions` entry, `target` or `target.params` added or changed: a component or record action with `authorPermission` needs the caller to hold it now; anything that writes a literal collection or config type with a `writePermission` (a `params` value included) needs the caller to pass it; anything that writes a collection named by a binding needs `MODIFY_ALL_DATA`. Refusal is `403 VIEW_AUTHOR_NOT_PERMITTED` with a pointer, and nothing is written. Removing a node is free. Reset is exempt: packaged content is trusted. Holds for views of every area. | Craig: "editing grants nothing" |
| R17 | A block or action that displays a secret (a claim link, a new token) keeps it in its own React state only. It has no event payload, no bindable output, no context value, no `$state` or source path, no query cache, no storage and no log. Closing discards it. A mint runs only on the user's click, never on mount. | p1/11 C19; p2/01; p2/29 R12 |
| R18 | No block of this slice renders a bound value into a URL, `href` or `src`, except through a route name and its params. `script-src`, `img-src` and `connect-src` do not change. | p2/29 R13 |
| R19 | A block that confirms a privileged action shows the target's display value, read from the server, in the confirm dialog, outside any message row. | Craig: "editing grants nothing" |
| R20 | `_revert` works on all seven `ui-*` types and runs every validator. | p2/19 R6 |
| R21 | Reset returns a package row to its embedded content, as the table in Recovery says, through the pipeline, atomically, with a new version. | p2/31 R23 |
| R22 | `kn ui reset` works with no sign-in, on one tenant, and writes history and events like any reset. | Craig, 2026-11-06 |
| R23 | Safe mode reads no tenant `ui-*` row. It is uniform `404` to the ineligible, grants nothing, shows its banner on every page, is audited on entry, and ends with the tab, the tenant or the principal. | Craig, 2026-11-06 |
| R24 | A setup screen always renders, with the socket up or down: the fallback frame replaces a missing, unparsable or outlet-less chrome view, a hidden outlet included. A broken page view shows `view-error` inside the chrome, and an eligible caller gets the safe-mode link. | p2/09a R6 |
| R25 | An upgrade keeps an edited or deleted row, updates an unedited one, and sets `packageUpdate` on an edited row whose package content moved. | `docs/metadata-package.md` |
| R26 | Tenant isolation: every row here is per tenant; a foreign id answers `404`. A platform admin's cross-tenant reset reaches only the seven `ui-*` types. | rule 4 |
| R27 | Every write of `ui-messages`, `ui-setup-categories` and every reset takes the per-tenant fence of annex p2/29 before row locks and publishes through the outbox. | annex §3 |
| R28 | A setup view keeps the narrower watch rules of Setup views and the watch: it paints on a fresh admission with no watch, re-admits at each tick, closes only on its own inputs, re-reads in place on `refresh`, keeps an uncertain admission's tree for at most 10 seconds (`resync`, `view.unavailable`, a `503`, timeout or network failure; D10), and a draft survives a close only for the same tenant, principal, session and view. | annex §5 as amended; D10, accepted by Craig, 2026-11-11 ("Accept #509") |
| R29 | A view name under `core.` or an installed module's prefix is created only by a package or a reset. | p2/33 R18; p2/34 R14 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Setup screens are views. The six page keys leave `exposes.json`, and `kind: page` goes from the setup bundle. | yes: one render read per screen | The requirement. |
| C2 | `ui-views` gains `area`; render gains the attribute `area`; setup access joins admission. | yes | One word bounds code, admission and copy. Without it, a member could read a seeded definition with `requiredPermission` null. |
| C3 | A `view` route target may carry literal `params`. | yes | One generated editor view serves every config type, with no per-type row. |
| C4 | `core.chrome.setup` replaces `SetupChrome.tsx`'s layout. | yes: test ids stay | Chrome arrangement is a row, edited in the builder. |
| C5 | `ui-messages`, `GET /api/ui/messages`, and the `$message` binding. Design call 9's overlay lands for `ui-*` rows. | yes | Copy is data, with locale variants. `translations` stays `later` for the app. |
| C6 | `NOT_HUB_ENTRIES` and `setup_routes_are_hub_entries_or_listed` go. A row is a hub entry exactly when it has `setupCategory`. A golden file of seeded hub entries, in kn-core's tests, catches a forgotten entry. | no | A name list in code is the thing this slice removes. The reference's finding stays caught. |
| C7 | `component.v1` gains `authorPermission`; the permission catalog gains `setupGrade`. | catalog data | R16 and R6 are data, not lists. |
| C8 | `ui-setup-categories` drops `readOnly`, with writers as `ui-routes`, a validator and revert. | yes | Hub groups are admin rows. |
| C9 | `config-items` gains `packageUpdate`; `…/packaged`; `config-item-resets`; `kn ui reset`; `kn config refresh`. | yes | Recovery, and the cached half of the DB-update job. |
| C10 | Safe mode routes and the manifest's `safeModeAvailable`. | yes | Today only SQL recovers a broken admin. |
| C11 | Generated editor routes are ordinary rows. p2/19's "system-owned setup routes immutable" goes. | yes | p2/33 R16: nothing is frozen. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Every compiled admin page | The requirement | `UI/App.tsx` |
| A three-way merge of an edited view on upgrade | A merged tree needs its own validity proof, and the whole-row rule is one sentence. Reset plus a diff does the job | Q2 |
| A freeze on any admin row | Nothing is frozen; recovery replaces it | p2/33 R16 |
| A per-admin-view permission | p2/29 Q1 rejected per-view ACLs | p2/29 §5 |

## 5. Open questions

### Product decisions (Craig, 2026-11-06)

All three were accepted as recommended, with D8 below.

**Q1. Who may edit admin views?** *Decision:* tenant admins with `CUSTOMIZE_APPLICATION`, on the tenant's own
rows. This is what the requirement asks for, and it is the permission for every other view. What this accepts: a
`CUSTOMIZE_APPLICATION` holder without `MANAGE_USERS` can rearrange a screen that a `MANAGE_USERS` admin uses. R16
stops them placing what they could not do themselves, R17 keeps secrets in their blocks, and history and the audit
show who changed what. They could still mislead with labels and layout. The alternative is a new permission for
views of area `setup`, rejected: tighter, but one more grant for every tenant, and it splits "the same editor as any view".

**Q2. Does a tenant's edit stop it receiving package updates to that view?** *Decision:* yes, for that row only,
and visibly. The row is `KEEP_MODIFIED`, it shows "update available" with a diff, and Reset takes the package's version.
An edit never blocks a security fix, because a view has no authority. The rejected alternative, merging by JSON pointer, can
produce a tree no one reviewed.

**Q3. Who may enter safe mode?** The brief said a platform admin. But a platform-admin grant belongs to a user of one
tenant (`platform_admin.grantee_tenant_id`), and a shell is per tenant, so a platform admin cannot open another tenant's
shell: limited to them, safe mode would rescue only their own tenant. *Decision:* a platform admin, or a tenant
admin with current `CUSTOMIZE_APPLICATION` in that tenant. Safe mode grants nothing and shows only package content, so
this widens no authority. A platform admin reaches another tenant through the cross-tenant reset and `kn ui reset`. The
rejected alternative, platform admin only, leaves a tenant's own admins with the API and a support call.

### Design calls

- **D1. The chrome is a view, not a frame with slots.** One mechanism, edited in the same builder, and region placement
  becomes data too. The cost is one more render on entering setup, covered by the fallback frame. Rejected: a compiled
  frame filled by slot rows, which would leave the header and sidebar positions hard coded.
- **D2. One seeded view per setup route, named as the route.** Reset, history and the builder each see one row per screen.
  The exception is the generated editor (C3).
- **D3. The app chrome stays a compiled frame.** It is not admin. Every member boots through it, so a view there would put
  a render and a tenant-breakable row on every member's first paint. Rows still fill it.
- **D4. Sign-in and boot copy stays compiled.** It renders before a manifest exists, and those strings are mechanism.
- **D5. `ui-messages` is its own type and read**, not a manifest member. The manifest is re-read on each frame and timer,
  and 240 strings do not belong in it. The stamp still covers them.
- **D6. Setup access is one bit, not a route-to-view match.** A `MANAGE_USERS`-only admin can read the static definition of
  a screen they cannot open. It holds no data, and the bundle code it describes is public (p2/09a D2). A match would need a
  second predicate, and the chrome view has no route.
- **D7. Reset shares p2/31's `reset` engine**, so there is one `record_reset`. A reset of a `KEEP_DELETED` row
  writes provenance `CREATED`, rather than p2/31 R42's drop, because the row is the package's again.
- **D8. A setup view may paint without a watch.** It weakens annex §5 for this area only: with the socket down, a
  revoked admin's screen, including record data it already read, stays up for at most one interval (300 seconds at
  the ceiling), though no new API call succeeds. The alternative is that a realtime outage locks every admin out of
  setup, which today's shell does not do. Accepted by Craig, 2026-11-06. D10 widens the bound to one interval, plus the tick read's own retries and timeouts (p1/11), plus 10 seconds,
  accepted by Craig, 2026-11-11: "Accept #509".
- **D9. The host re-renders mounted views each tick**, rather than carrying view hashes in the manifest. It is two
  reads per admin tab, each a full admission, so tightened access closes the screen and nothing is disclosed.
- **D10. An uncertain admission keeps a setup view's tree, for at most 10 seconds** (amended 2026-11-11, twice). kn-core's hub
  ends every watch of a replica with `resync` when it reloads a stream it reads, whatever the config event was:
  a config `reloaded` (the backstop included), a config follower loss, and a reload of the principals consumer
  (`suspend_all`). Unmounting on it destroyed setup screens mid-task: Phase 3 gate 43023081834 lost
  `/setup/packages`' apply result that way, while the apply ran. It is a trade, like D8: a reload may stand in
  for an access change the replica missed (a profile, a grant, a user's status), so a revoked admin's setup
  screen, with what it already read, may stay up until the fresh admission answers. That admission is the full
  check (a `404` or a denial unmounts at once), the new watch's admission has the same 10-second budget on the
  server, and every API call the screen makes meanwhile is authorized on its own, as on any screen. The bound is 10
  seconds from the `resync`. Accepted by Craig, 2026-11-11: "Accept, merge #504".
  `access` keeps unmounting at once: it is the permission change this section closes on.
  **Second amendment (2026-11-11, gate 43074360992):** a config `reloaded` or follower loss closes a replica's
  authorization until it catches up, so the new watch's admission answers `view.unavailable` and a render read
  `503` (kn-core first waits up to twice its refresh wait, 10 seconds; a lagging replica never answers a stale `200`). Split run 1 lost `/views/:name/edit`'s builder that way:
  kn-core-2 converged for about 1.4 seconds, the gate unmounted the builder, and the page stayed empty until
  the socket reconnected 13 seconds later. Those answers say the replica cannot decide yet, not that the viewer
  lost access, so they join `resync` under the same bound, with a jittered backoff and one read at a time so a
  converging replica is not flooded: the bound runs from the first uncertain event, only a `200` ends it, and a
  `404`, a denial or any other failure ends the screen at once. kn-core signals a revocation with `view.denied`,
  never `view.unavailable`; `view.unavailable` names no cause (any `5xx` of a watch admission sends it, a database
  failure too), so the frame never decides and the render read does. A watch whose admission keeps failing while
  renders answer `200` leaves the view unwatched, re-admitted by render about every 10 seconds, as D8 allows.
  The trade is the same as for `resync`, and it widens D8's socket-down bound to one interval, plus the tick read's own retries and timeouts (p1/11), plus 10 seconds: the bound starts when a
  tick's read answers, so that read's own retries come first. Craig accepted this widening of D8, 2026-11-11: "Accept #509". One reload path still unmounts a setup screen: a records-consumer reload sends
  the socket-level `resync` frame, which the shell reads as a gap. The exception has unit and component evidence
  only (R28's test map); G14's browser cases cover app views.

### Contradictions with other specs

Rows marked *other PR* are specs other PRs held when this one was written, so they were not edited here, and
some have merged since. This table is the amendment; the implementer applies it. X5 and X6 are already in
p2/33's merged text.

| # | Spec | Says | Now |
|---|---|---|---|
| X1 | README design calls 7, 10; "Setup pages are bundle code" | generated editors are components; setup pages are bundle code | superseded here; README amended in this PR |
| X2 | p2/09a §1, The split, What other slices get, C1, D6, Docs | a setup page is bundle code | blocks and actions; amended in this PR |
| X3 | p2/19 §1, R12, C3, annex §6 | setup pages; immutable routes; no 29 prerequisite | a block on a view; amended in this PR |
| X4 | p2/29 §1, §3, R18, annex §2 | no setup target; no `area`; four binding tags | `view` targets in the setup area, `area`, `$message`, target `params`; amended in this PR |
| X5 | p2/33 R27 (*other PR*) | the timer runs only while the socket is down | also while the setup host is mounted (R11) |
| X6 | p2/33 R20 (*other PR*) | a view's definition is searched for setup blocks | a route of another area may not target a view of area `setup`; `VIEW_SETUP_CODE` keeps area and blocks consistent. The action-key case is covered |
| X7 | p2/33 R8 (*other PR*) | `NOT_HUB_ENTRIES` stops being a rule on a write | it is deleted (C6) |
| X8 | p2/31 R7 (*other PR*) | `ui-routes` and `ui-setup-categories` are read-only types | read from the schema, so both become writable with no text change; drop them from the sentence |
| X9 | p2/31 R42 (*other PR*) | a create of a `KEEP_DELETED` key drops provenance | a reset writes `CREATED` (D7) |
| X10 | p2/36 R23 (*other PR*) | the packages page is in the setup bundle at `/setup/packages` | a seeded view of blocks |
| X11 | README rows 22, 23, 28 in kelta-io/kn-dev#330 | depend on 41 | they depend on this spec's rule, not on built code: 41 depends on 22, and 41 lands last |
| X12 | Annex p2/29 §2 step 5, §4, §5 and p2/29 R4 | load by UUID+W; `ui-routes` no input; no paint without a watch; every invalidation unmounts | amended in this PR for area `setup` (Setup views and the watch; D8, D10) |
| X13 | p2/33 R20, R8 (*other PR*) | a setup row needs one permission of any kind | one setup-grade permission, and only those; R16 also runs on route writes |
| X14 | p2/33 R26 (*other PR*) | the event list | `ui-messages` joins it |
| X18 | p2/31 R16 (*other PR*) | a `replace` or tree restore creates the row | a reserved view name becomes a `reset` step |
| X19 | p2/22 (*other PR*) | a partial unique index on `(tenant_id, region)` for shared `setup` and `user` rows | the index predicate includes `enabled` |
| X15 | p2/34 R16 (*other PR*) | any `area: setup` assignment may name setup code | under R16's author limits |
| X16 | p2/35 R6 (*other PR*) | the binding toggle has no `$message` | it gains it, with the inline copy editor |
| X17 | p2/31 R33, R18 (*other PR*) | no `Actor::Platform` | the cross-tenant route and `kn ui reset` are named exceptions, outside apply; consent is the confirm and `--dry-run` |

## 6. Test map

Black-box cases are in `acceptance/ui-runtime/tests/admin-as-views.spec.ts` (`@p2-41`).

| Rule | Test | Where |
|---|---|---|
| R1 | every Phase 1 and 09a `acceptance/ui` setup case, unchanged | regression |
| R2 | `› every seeded setup route targets a published setup view` | black-box |
| R3 | `› the builder changes a setup view and the screen follows` | black-box, browser |
| R4, R26 | `› another tenant does not see an edited admin view` | black-box |
| R5 | `› an edited route opens a screen but the api still refuses` | black-box |
| R6 | `› a member gets not found for a setup view` ; `› a setup route cannot open to a member permission` (`API_ACCESS` and `MANAGE_LISTVIEWS`) ; `› a setup route opened to a member by sql stays closed` | black-box, trusted SQL |
| R7 | `› a member's walk fetches nothing under the setup path` | black-box, browser |
| R8 | `› an app view cannot hold a setup block` ; `› an app route cannot target a setup view` ; `› a setup block put in an app view by sql loads nothing` | black-box, browser |
| R9, R10 | `› a setup view changed by sql shows at the next read` ; `› a menu and a message changed by sql show at the next read` | black-box, trusted SQL |
| R11 | `› an open admin shell catches a sql change without an event` | black-box, browser, trusted SQL |
| R12 | `› a malformed route row does not stop the manifest` ; `› a wrong-typed permission list never opens a row` | black-box, trusted SQL |
| R13 | `kn_core::cli::config_refresh_enqueues_through_the_outbox`, `…_advances_the_authz_revision`, `…_moves_the_view_input_heads`, `hub_closes_view_watches_on_a_ui_reload`; package check `no_ordinary_profile_holds_a_setup_grade_permission`; kn-nats `reload_event_delivers_reloaded` | kn-core, kn-sdk-rust unit |
| R14 | B11, B12 in `scripts/check-bundles.test.mjs` | kn-shell |
| R15 | `› copy comes from rows, by locale` ; `› a member's catalog holds no admin copy` ; `› a packaged message keeps its placeholders` ; `› message text is never html` | black-box |
| R16 | `› an author cannot place what they may not do` ; `› an author cannot route to what they may not do` | black-box |
| R17 | `kn.user-tokens` and `sign-in-link`: `secret_has_no_output_path`, `mint_runs_only_on_click` | kn-shell unit |
| R18 | `check-bundles`: a setup block with a bound `href` fails; `› the csp is unchanged on a setup view` | kn-shell; black-box |
| R19 | `confirm_dialog_shows_the_server_display_value` | kn-shell unit |
| R20 | `› a broken route and view revert` | black-box |
| R21 | `› reset restores a modified and a deleted package row` ; `› reset refuses a tenant row` ; `› reset needs the collection's write permission` ; `› reset can disable a colliding tenant route` | black-box |
| R22 | `kn/tests/ui_reset.rs › resets_one_tenant_with_no_sign_in`, `…_dry_run_writes_nothing`, `…_prints_no_row_content` | kn |
| R23 | `› safe mode recovers a broken admin view` ; `› safe mode is not found for a member` ; `› safe mode survives a tenant with no setup rows` | black-box, browser, trusted SQL |
| R24 | `› a broken chrome view still shows the screen` ; `› the chrome must keep its outlet` ; `› a hidden outlet is refused` | black-box, browser |
| R27 | `reset_takes_the_tenant_fence`, `message_write_takes_the_tenant_fence` | kn-core unit |
| R28 | `setup_view_paints_without_a_watch`, `failed_tick_closes_the_gate`, `setup_watch_ignores_an_unrelated_event`, `refresh_keeps_the_tree`, `resync_keeps_the_tree`, `resync_read_is_bounded`, `after a resync, a 404 unmounts / a 500 closes / a read that throws closes / a 503 keeps the tree / a network failure keeps the tree as a tick does`, `after a resync, a denial on the new watch unmounts at once`, `after a resync, a new definition replaces the tree in place`, `transient_failure_keeps_the_tree`, `transient_failure_is_bounded`, `a fast tick does not restart a re-read: the backoff and the bound hold`, `the backoff is jittered over its upper half`, `while a transient failure is re-read, a 404 unmounts / a 500 closes at once`, `a first read that fails in passing is not a tree to keep: view-error`, `unavailable_keeps_the_tree`, `unavailable again waits longer before the next watch`, `unavailable again, with no 200 between, does not restart the bound`, `unavailable while a re-read waits does not read early`, `unavailable with no answer by the bound closes`, `while re-admitting, access / denied unmounts at once and ends the bound`, `access unmounts at once, then a fresh read paints`, `denied unmounts at once, and a lost socket costs nothing`, `packages.test.tsx › a resync keeps the page: the apply result stays while the views re-admit`, `› after a resync, a chrome view that answers 404 shows not-found, never the old tree`, `› after a resync, a chrome view that answers 503 keeps the frame and the page until it answers`, `› access still unmounts the page at once, and it comes back empty`, `builder/route.test.tsx › a converging 503 keeps the builder mounted: its diagnostics and selection stay`, `draft_survives_a_close`, `draft_dropped_on_principal_change`, `draft_keyed_by_route_params` | kn-shell unit; core hub unit |
| R29 | `› a tenant cannot take a seeded view name` | black-box |
| R25 | `core_metadata::provenance::package_update_is_set_on_a_modified_row`, `…_upgrade_keeps_an_edited_view`, `…_upgrades_an_unedited_view` | kn-core unit |
| C1 | B10: `exposes.json` holds no `page` | kn-shell |
| C3 | `› a generated editor route reads its literal param` | black-box |
| C6 | `ui_routes::tests::seeded_hub_entries_match_the_golden` | kn-core unit |
| Internal | core `view_admission_setup_bit_in_one_statement`, `manifest_reads_no_cache`, `render_reads_the_live_row`, `safe_manifest_reads_no_tenant_ui_row`; shell `bundle_keys_empty_outside_setup`, `setup_host_falls_back`, `safe_mode_clears_on_principal_change` | repos |

Trusted SQL uses the gate's existing `PG*` fixture environment, as `acceptance/authz/` does. It is a fixture of a disposable stack,
never a production path. `metadata-contract/` needs a `ui-messages` builder and the round trip (Definition of done).

## 7. Contracts touched

Protocol first:

- `schemas/ui/view.v1`: the `$message` binding. `schemas/config/types/ui-views.v1`: `area`. `view-renders`: attribute `area`.
- `ui-route-target.v1`: `params` on `view`. `component.v1`: `authorPermission`. `ui-bundle-manifest.v1`: kind `block`.
- `ui-manifest.v1`: `messagesVersion`, `safeModeAvailable`. `view-renders`: `contentHash`. `ui-message-catalogs`,
  `config-item-resets`, `ui-safe-entries`, `packaged-config-items` (new). The permission catalog: `setupGrade`. AsyncAPI: the event `kn.config.reload`.
- `schemas/config/types/ui-messages.v1` (generated). `config-items`: `packageUpdate`.
- OpenAPI: `/api/ui/messages`, `/api/ui/safe/**`, `/api/admin/config/item-resets`, `/api/admin/tenants/{tenantId}/config/item-resets`,
  `…/items/{key}/packaged`, with `x-kn-caller`.
- `errors.yaml`: `VIEW_SETUP_CODE`, `VIEW_CHROME_OUTLET`, `VIEW_AUTHOR_NOT_PERMITTED`, `RESET_NOT_AVAILABLE`, `view_name_reserved`, `message_key_reserved`,
  `message_placeholders`. Event type `ui.safe-mode.entered`. Quota `quota.ui-messages`.

kn-core: `metadata/system/collections/ui-messages.json`, seeded `ui-views` and `ui-messages`, setup rows retargeted,
`ui-setup-categories.json` without `readOnly`, `ui_routes.rs` without `NOT_HUB_ENTRIES`, the reset engine, the two commands, safe
routes.

kn-shell: `exposes.json` (kinds `chrome`, `block`, `action`), the blocks under `mfe/setup/src/blocks/`, `mfe/setup/messages/en.json`,
the setup host, `src/boot/**` (safe mode), the catalog's `replace`. New checks: **B10** no `page` expose; **B11** no user-visible
literal in `mfe/setup/src`, and every `t()` key is in `en.json`; **B12** no route or collection name literal in `mfe/setup/src`.

kn-sdk-rust: the subscription adds a filter for `kn.config.reload` beside `kn.config.<c>.>`; `received()` branches by subject before parsing `PlatformEvent<ConfigChanged>`; `KN_CONFIG.tenancy_of` and `check_config_message` accept the event, so the outbox receipt holds; the stream's subjects grow, so `kn streams sync` runs before the first publish. kn-core's hub subscribes too. kn-edge, kn-identity and kn-notify take the SDK bump, with no other code.

kn-dev: `distribution.py check` compares `en.json` with `ui-messages.json`; `kn` embeds the two commands.

Security paths (rule 10): kn-shell `src/boot/**`; kn-core authz paths (admission, manifest, safe routes); kn-dev's `kn` command wiring.

## 8. Docs to update

kn-core `docs/ui-routes.md`, `docs/metadata-package.md`, `docs/config-types.md` and a runbook `docs/runbooks/admin-recovery.md` (revert,
reset, safe mode, `kn ui reset`, `kn config refresh`, the SQL rules above); kn-shell `CLAUDE.md` (the split rule: a setup screen is a view
of blocks); `acceptance/ui-runtime/README.md`; `specs/ops/homelab-staging.md` §6 (a broken admin view recovers); ROADMAP UI §5; this status
line.

## Built ahead by slice 35 (2026-11-07)

Slice 35 needed the setup blocks' loading, so these parts are built; the implementer keeps them:

- The `block` expose kind (kn-protocol #104; kn-shell #47, removed by #49, restored by #52): the
  catalog entry's generated `bundle: setup`, placement `view`.
- `ViewPage` loads a tree's blocks only on an `area: setup` row and only for an entry of confirmed
  `area: setup`. A failed load shows `bundle-unavailable` with a retry.
- `@kn/blocks/view-runtime` on the shared list; its facade stays outside the end-user walk (B5).
- The seeded setup views `core.views`, `core.views.new` and `core.views.edit`.

`VIEW_SETUP_CODE`, `setup_rows_target_views`, the setup-grade permissions and the other seeded
admin rows are not built.

## 9. Built (2026-11-07)

**PRs.** kn-protocol #104, #133, #134, #136 (the copy of kn-core's regenerated package and config type
schemas). kn-sdk-rust #63 (`kn.config.reload`), #64 (`ui.safe-mode.entered`). kn-edge #52 (a reload
reloads the edge's settings). kn-core #115, #148 (ui-messages, the catalog, `messagesVersion`), #149
(reset, the packaged read, `kn ui reset`, safe mode), #150 (setup-grade permissions, author limits, the
chrome outlet, the hub golden file), #151 (`kn config refresh`, the hub's reload), #153 (the seeded admin
views, routes and menus; `setup_rows_target_views`), #154 (a reset names no owner on a personal-row
type). kn-shell #47, #52, #69 (`$message` and the inline copy editor), #70 (the setup chrome as a view,
the copy catalog, safe mode), #71 (the setup pages as view blocks). kn-dev #371 (the setup copy skew
check). No version tag: Phase 2 tags once at the end (Craig, 2026-11-07).

**The run.** Local all-in-one stack (`compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/p2.yaml`), `KN_PHASE=2`,
`KN_SLICES=p2/22,p2/23,p2/29,p2/33,p2/34,p2/35,p2/41`, gate fixtures plus a Solution Manager user for
`LIMITED_AUTHOR_TOKEN`, one worker. The `kn` image patched every kn-core crate to `main` with #153 and
#154 and kn-sdk-rust to v0.22.3; the shell image was kn-shell `5cb10a6`; the clock provider was a local
build (the pinned GHCR digest answered "manifest unknown"). `tests/admin-as-views.spec.ts` passed 36 of
36 twice in a row. The cases that waited on this slice passed twice: p2/22 C7/C15 (`› the editor keeps a
nested group`), p2/23 C11 (`› the editor saves a theme and activates it`), p2/35 R24 (`› the builder
edits a setup view and its own view`). R1 (the Phase 1 UI suite still passes on
the seeded views): `acceptance/ui` `tests/admin` and `tests/shell` with `KN_PHASE=2` passed 100, failed
12, on that stack. kn-core #156 (headers on `core.collections.new` and `core.resources`) and two test
fixes (the wizard keeps every step mounted, so its wait takes the visible step; the code-only example
is `kn.dialog`, since `kn.button` now has a view placement) cleared a11y, security's CSP walk, the
wizard and the code-only case on a rebuilt image. The remaining failures are open items below. No
split-topology or gate run has been made.

**What the run found.** A reset wrote `ownerId: null` into `ui-menus`, which the personal-row guard
refuses, so every admin-ui reset after a menu edit answered `422 personalField` (fixed by kn-core #154,
with `reset_puts_an_edited_menu_back`). The draft cases read shapes the build does not have; they now
read the manifest's `included`, filter `ui-messages` on the server (more than 500 rows), refuse
`'unsafe-eval'` but not p2/16's `'wasm-unsafe-eval'`, use the shell's `view-not-found` and
`*-unsupported` test ids, expect a route collision as `422 routePathCollision` (§4 above; the draft
said 409), read the safe-mode audit event at `/api/audit-events?filter[eventType][eq]=…`, and wait for
the save's `PATCH` before reloading.

**Design calls and departures.**

- `VIEW_SETUP_CODE` is a view validator diagnostic: the answer is `422 VIEW_INVALID` with
  `meta.diagnostic: VIEW_SETUP_CODE` and the node's pointer, the envelope of every p2/29 diagnostic.
- R29's reserved names: a create of a `core.*` or module-prefixed view is refused
  (`viewNameReserved`) unless its definition, area, `published` and `active` equal the packaged
  view's, which is what a reset writes. A tenant author cannot take the name with content of its own.
- The setup chrome blocks are `kn.setup-breadcrumb`, `kn.setup-menu` and `kn.command-palette`.
- Locale ids are stored lower-case; `label.*` rows default to the setup area.
- A non-bindable prop holds a literal label (the profile tabs' "System/Object/Field permissions").
- `core.themes.new` targets the view `core.themes.edit` with `params: {mode: "new"}`.
- `setup_rows_target_views` (core-model) refuses a setup route that targets a component, an external
  URL or a view the package does not ship as a published, active setup view; the hub's entries are a
  sorted golden file.

**Accepted risks and open items.**

- `kn ui reset` and the cross-tenant reset run in a `PlatformFor` transaction, not a `TenantTx`
  (rule 4): a follow-up moves them.
- An admin-ui reset that recreates every setup row writes each through the pipeline: about 10 s for
  41 routes.
- `kn.admin-changes` reads every config type of the admin set in parallel (`page[size]=1000`). In
  gate run 42474510326 (split) the seven reads landed on one `kn-core` replica and each took 5.3 to
  6 s, so `› safe mode recovers a broken admin view` missed its 5 s wait for the empty list after the
  reset (the reset answered `201`; on all-in-one, spread over two replicas, they took 1 to 2 s). The
  case waits 30 s; the read's latency is open in kn-core.
- A user's locale change emits no `manifest.changed`; menu item keys with `_` cannot be overlaid; the
  managed-by-git refusal is not enforced on these types.
- `kn` does not yet embed `kn config refresh` or `kn ui reset`, and is not pinned to this kn-core: both
  wait for the end-of-phase tags.
- The gate's `env.sh` maps `ui-runtime`, and `fixtures.sh` makes the limited author (kn-dev #386).
  `admin-as-views` runs as its own gate entry, `kn-ui-runtime-admin`, after the rest of the suite.
- Follow-up round (2026-11-07), after the run above. Each item passed on a local all-in-one
  stack with `KN_PHASE=2` (`tests/admin` and `tests/shell`, 113 passed and a split-only skip; the
  routes fix passed in a rerun of `routes.spec` and `setup-hub.spec`):
  - Four seeded setup pages had no h1: `core.views.new`, `core.routes.new`, `core.themes.new` and
    `core.recovery`. kn-shell #73 adds their title messages. kn-core #157 adds a `kn.page-header`
    on each, gives `core.themes.new` its own view so the edit page keeps one title, and vendors
    the copy. kn-protocol #139 copies the package schema.
  - A failed setup bundle reloaded the page without end instead of showing `bundle-unavailable`
    (setup-mfe R6-R9): a lazy shell chunk cleared the shared reload guard after the reload.
    kn-shell #74 gives the bundle loader its own key (spec p2/09a → The loader, step 5).
  - "Used by" listed no view (p2/08 D5): a view's definition is opaque to the schema walker.
    kn-core #157 adds an edge from each component node to `components/<type>`.
  - `routes.spec` now makes an app view for `:view`. `rollup-auto-number-fields.spec.ts` removes
    the rollup field before cleanup: kn-core is right to refuse deleting the child with
    `409 IN_USE`. `setup-hub.spec`'s filter-tab case moves a category into its own group (C8)
    instead of waiting for a module to ship one.
