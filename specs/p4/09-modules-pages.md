# P4.09 — Modules pages: the registry, installs, the plan and consent, a module's detail

> **Status:** ✅ Built (kn-protocol kelta-io/kn-protocol#207 and #210; kn-sdk-web
> kelta-io/kn-sdk-web#80 and #82, in v0.10.0; kn-shell kelta-io/kn-shell#111, in v0.11.0; kn-core
> kelta-io/kn-core#244, 2026-11-13; kn-core is not yet released or pinned, and its black-box cases
> have not run: they need those pins and a stack). What the build changed or left is in §9. Spec
> reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-13).
> Not a security slice in the README's list. Its code PRs touch security paths: kn-core
> `crates/core-modules/` (the `package` member of `module-versions`, C14) and `crates/core-authz/`
> (`ownership` on `config-items`, C15). The pages themselves are setup-bundle blocks and seeded rows:
> no kn-shell `src/boot/**` file changes. They merge on green under rule 10's Phase 4 exception, and
> each PR body names the security paths it touches.
> **Repos:** kn-shell (`mfe/setup`), kn-sdk-web (`@kn/blocks`), kn-core, kn-protocol, kn-dev
> (`acceptance/modules/`) · **Extractor session:** the p4/09 extractor session, 2026-11-13 (started
> by the Phase 4 orchestrator session) · **Implementer session:** the p4/09 implementer session,
> 2026-11-13
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02), and today's modules
> page is compiled React.

Reference paths are relative to the `kelta-io/kelta` checkout. `MP/` =
`kelta-ui/app/src/pages/ModulesPage/`. Short names: `PAGE` = `MP/ModulesPage.tsx`, `REV` =
`MP/ModulePlanReview.tsx`, `INS` = `MP/ExternalModuleInstall.tsx`, `UPG` =
`MP/ExternalModuleUpgradeDialog.tsx`, `UNI` = `MP/ExternalModuleUninstallDialog.tsx`, `HEA` =
`MP/ExternalModuleHealth.tsx`. "Spec p1/NN" to "p4/NN" are other slices, and their terms are used as
defined there: setup views, setup access, setup-grade permissions, `$message`, `ui-messages`, the
setup host, author limits R16–R19 (spec p2/41); the view runtime and render (spec p2/29); the
component catalog, descriptors and `bundle: setup` (spec p2/09, p2/09a); module versions and the two
stores (spec p4/01); installs, plans, applies, consent, `status`, notices (spec p4/03); `health`,
settings and module tasks (spec p4/04); dead letters and module event types (spec p4/05); module
routes (spec p4/06); ports (spec p4/07); `consent.ui` and its disclosure (spec p4/08). The README's
design calls 1, 4 and 9 and Decision Q1 apply, and so does Craig's rule that admin UI is metadata
(spec p2/41 → The rule).

## 1. Scope

Inventory row: `core.modules.registry` (the UI half; slices p4/01 and p4/03 built the API halves).

Today a tenant admin opens one compiled page, `/:tenantSlug/modules`. It lists the installed
modules as cards with status, version, last error and action count; installs a module by URL after
a plan review; upgrades it from a new URL; enables and disables it; uninstalls it after an
uninstall plan with a purge-data choice; and checks its health on request. A platform operator has
no page for the registry. Kelta Next keeps every one of those jobs and adds the operator's page,
built the way every Kelta Next admin screen is built: seeded `ui-routes`, `ui-views`, `ui-menus` and
`ui-messages` rows of area `setup`, whose views hold catalog blocks. A tenant can rearrange each
screen in the view builder, and a database update can change it (spec p2/41 R3, R9).

This slice builds:

- **Seven setup routes and their views** (Annex A): the platform registry and a registry
  version; the tenant's modules (installed, available, history); the plan page that installs,
  upgrades and uninstalls; a module's detail; one apply record; one dead letter.
- **Six setup blocks and two record actions** (Annex B) for the jobs the generic blocks cannot do:
  a list of module versions with fetch or register by URL (`kn.module-versions`), the plan review
  and consent dialog (`kn.module-plan`), the install's header with its lifecycle controls
  (`kn.module-header`), what the installed version declares (`kn.module-contents`), its settings
  (`kn.module-settings`) and the rows its package wrote (`kn.module-resources`); replay and
  discard of a dead letter.
- **Three small server and SDK additions** the pages need: `fixedFilters` bound to a route
  parameter in `kn.record-list` (C13), the installed version's package document as an opt-in
  member of `module-versions` (C14), and `ownership` on package rows in `config-items` (C15).

It moves no gate suite. Its black-box cases are `acceptance/modules/tests/modules-pages.spec.ts`
(`forSlice('p4/09')`), which the Phase 4 gate runs (slice 15). The cases that render a page are
browser cases and read spec p4/08's `UI_*` variables.

### Terms

| Term | Meaning |
|---|---|
| install | A `tenant-modules` row (spec p4/03 C1). |
| version | A `module-versions` resource of either store (spec p4/01 C16). |
| registry | The platform registry: `/api/admin/module-versions` (spec p4/01 C16). |
| available | A version `GET /api/module-versions` lists: the tenant's own versions and the registry's versions that are not withdrawn. |
| the plan page | The view `core.modules.plan`, reached by three routes (install, upgrade, uninstall) that differ only by a literal route parameter (spec p2/41 C3). |
| consent | The admin's apply of one plan digest (spec p4/03). The consent dialog is the last step before it. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An admin sees every installed module with its name, module id, version, status and when it was installed, and a failed or degraded one shows why. A tenant with no install sees an empty state that offers an install. | `PAGE:240-330` (cards, `statusBadge`, `LAST_ERROR_PREFIX`, the empty state) |
| R2 | An admin installs a module by its manifest URL: the platform fetches it, the admin reviews the plan, then installs. A fetch that fails says why. | `INS` (URL, plan, install); spec p4/01 C17 |
| R3 | The plan review shows the module's name, id, version (and on an upgrade the version it replaces), where it runs and who wrote it; its blockers, each with its code and text; the access it gets; what it adds (capabilities and metadata); and, on an upgrade, what widened. A plan with blockers cannot be applied. | `REV:121-313` |
| R4 | The install applies only the plan the admin reviewed. When the plan changed meanwhile, the new plan is shown with a notice, and the admin reviews it again before anything is applied. | `UNI` ("The plan changed since you reviewed it"); spec p4/03 R3 |
| R5 | An admin upgrades an installed module to another version after reviewing the upgrade plan. | `UPG` |
| R6 | An admin enables and disables an installed module. | `PAGE:340-400` (enable and disable mutations) |
| R7 | An admin uninstalls a module after reviewing the uninstall plan: what is removed, what is kept and why. Removing the data the module created is an explicit choice, and the plan shown is the plan for that choice. | `UNI` (purge data, `KEEP_*` reasons, the plan keyed on the choice) |
| R8 | An admin checks a module's health on request and sees the answer. | `HEA` |
| R9 | An admin sees the actions an installed module contributes. | `PAGE:300-330` (action count, the expandable action list) |
| R10 | Only a caller who may manage modules sees the page and its controls; the server decides every change. | `MP/index.ts` route under setup; spec p4/03 R18 |

## 3. Deliberate changes

### Pages are rows

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Every modules screen is a seeded setup view** (Annex A), as spec p2/41 → Seeded admin rows requires: a `ui-routes` row of area `setup` whose target is a `ui-views` row of the same name and area `setup`, its copy in `ui-messages` rows of area `setup` (keys `setup.modules.*`, bound with `$message`), its hub entry by `setupCategory`. kn-core's package seeds them; kn-shell's `mfe/setup/messages/en.json` holds the copy and kn-core vendors it (spec p2/41 → Source of the seed). No compiled modules page exists. | yes | Craig's rule (spec p2/41 → The requirement); README design call 9 |
| C2 | **A new hub category, `extensions`** ("Extensions", "Modules and the platform registry", icon `puzzle`, `sortOrder` 50): a `ui-setup-categories` row of core's package. `core.modules` and `core.module-registry` are its entries. | yes | Modules are neither users and access nor the data model. A category is a row (spec p2/41 C8), so a tenant may move them |
| C3 | **Who opens which page.** Each route's `permissions` lists setup-grade permissions only (spec p2/41 → Setup-grade permissions). The tenant's pages list `MANAGE_MODULES` and `VIEW_SETUP`: a read-only admin may browse and plan (spec p4/03 C4: plans need `VIEW_SETUP`), and the server refuses their apply. The registry pages list `MANAGE_TENANTS`, read through the platform-admin grant (spec p4/01 C18). Every control a block shows for a write it hides when the caller lacks the write's permission (the caller's permissions from the blocks provider, as `kn.record-detail` does), and shows the server's refusal when the server refuses anyway. Hiding is a convenience: the server's checks are the authority (R10; spec p2/41 R5). | yes | R10. A member's manifest holds no setup route and their browser requests no setup file (spec p2/41 R6, R7) |
| C4 | **Generic blocks where they fit, a setup block per new job.** The installed list, the apply history, an apply record, the module's tasks and dead letters are system collections (`tenant-modules`, `tenant-module-applies`, `module-tasks`, `tenant-module-dead-letters`), so `kn.record-list` and `kn.record-detail` show them. `module-versions` is not a collection (two stores merged in memory, spec p4/01 C16), and the plan, the consent, the lifecycle controls, the declared capabilities, the settings form and the package rows have logic no generic block holds. Each of those is one setup block (Annex B), placed by the seeded views and placeable by an author like any block. Each block takes route names and choices as props, never as constants (spec p2/41 → Pages and chrome become blocks). Every new block is `bundle: setup` with `placements: ["view"]`. | yes (the catalog) | Spec p2/41: blocks are mechanism, arrangement is data. One block per job keeps each screen rearrangeable without new code |

### The pages

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **The modules page** (`core.modules`, `/setup/modules`): a page header and `kn.setup-tabs` with three tabs. **Installed**: `kn.record-list` of `tenant-modules`, columns `name`, `moduleId`, `version`, `status`, `enabled`, `source`, `installedAt`, a `status` select filter, sorted by `moduleId`, rows open `core.modules.detail`. A failed or degraded install shows why on its detail page, from `lastError` and `health` (R1). **Available**: `kn.module-versions` with `scope: tenant` (C8). **History**: `kn.record-list` of `tenant-module-applies`, columns `operation`, `moduleId`, `fromVersion`, `toVersion`, `actor`, `createdAt`, newest first, rows open `core.modules.apply`. With no install, `kn.record-list`'s empty state shows, and the Available tab offers the install (R1). | yes | R1, R2. The reference showed a card per install and nothing for the history; the consent record is spec p4/03 C3's row, so the admin can now read who consented to what |
| C6 | **The plan page** (`core.modules.plan`) serves three routes with a literal `operation` parameter (spec p2/41 C3): `core.modules.install` `/setup/modules/install/:version`, `core.modules.upgrade` `/setup/modules/:id/upgrade/:version`, `core.modules.uninstall` `/setup/modules/:id/uninstall`. The view holds a page header and one `kn.module-plan` bound to `{"$route": "operation"}`, `{"$route": "version"}` and `{"$route": "id"}`, with `routes: {done: "core.modules.detail", list: "core.modules"}`. The block's work is C9. | yes | R3–R5, R7. One view and one block for the three operations, as spec p4/03 has one plan and one apply route for them |
| C7 | **The module detail** (`core.modules.detail`, `/setup/modules/:id`): `kn.module-header` (C10), then `kn.setup-tabs` with four tabs. **Overview**: `kn.module-contents` per section (C11): `access`, `actions`, `jobs`, `subscriptions`, `events`, `routes`, `ports`, `extensions`, `ui`. **Settings**: `kn.module-settings` (C12). **Package**: `kn.module-resources` (C12). **Activity**: three `kn.record-list`s fixed to this install (C13): `tenant-module-dead-letters` (columns `subscription`, `eventType`, `eventId`, `deliveries`, `lastError`, `createdAt`; rows open `core.modules.dead-letter`), `module-tasks` (columns `action`, `status`, `expiresAt`, `lastHeartbeatAt`, `completedAt`) and `tenant-module-applies` (as the History tab). An install id the caller cannot read shows the uniform not-found the blocks show for any record. | yes | R6, R8, R9; spec p4/04 X4 (health, settings, tasks, the check), p4/05 X3 (dead letters, replay and discard, event types), p4/06 X4 (each route's public URL), p4/07 X1 (ports, providers, dependants) |
| C8 | **Versions and the registry.** `kn.module-versions` lists `/api/module-versions` (`scope: tenant`) or `/api/admin/module-versions` (`scope: platform`), grouped by module id, newest version first, each with its name, version, `source`, `origin`, `tier` and digest prefix, and on the platform scope `withdrawn`. Its form takes a manifest URL and an optional `sha256` and `POST`s it to its scope's route; a `201` or `200` adds the version, and on the tenant scope opens the install plan of it (R2). A refusal shows at its field: the `400` pointers, `MODULE_FETCH_FAILED` with `meta.reason` in words, `MODULE_DIGEST_MISMATCH` with both digests, each `INVALID_MANIFEST` error with its `meta.pointer`, and every other code with its detail (spec p4/01 C17). Per version, on the tenant scope: **Install** (`core.modules.install`) when the tenant has no install of the module; **Upgrade** (`core.modules.upgrade`) when it has one at a lower version; an **installed** badge on the installed version; **Delete** for a tenant version no install uses, after a confirm that names the module id and version (spec p2/41 R19), showing `409 MODULE_VERSION_IN_USE` when refused. On the platform scope: **Withdraw** and **Restore** (`PATCH {withdrawn}`) and **Delete**, each after a confirm naming the version, none for a distribution version (`origin: distribution`). After a registration whose answer has `meta.disclosure` (spec p4/08 C2, D10), the block shows that sentence beside the new version, as the server wrote it. The registry pages are `core.module-registry` (`/module-registry`: a header and this block) and `core.module-registry.version` (`/module-registry/:id`: `kn.module-contents` of that version, with its files and their digests). | yes | R2; spec p4/01's operator job, which today has no page. Lists merge two stores in memory (spec p4/01 C16), so a collection-bound list cannot read them |
| C9 | **The plan and the consent** (`kn.module-plan`). The block posts `POST /api/tenant-module-plans` for its operation on mount and after every change of its inputs (on an uninstall, `removeData`), and shows each section of the answer (spec p4/03 Annex B) in this order: a summary (the module's name and id, `fromVersion` → `toVersion`, the version's `source`, `baseUrl` and `author`); **blockers** (each `code`, `detail` and its pointer or `meta.file` and `meta.key`); **warnings**; **access** (`consent.grants`: each system permission with its `setupGrade`, `dataWide` and `own` flags in words, each object grant's actions, each field's visibility); **capabilities** (each `consent.capabilities` entry with its kind, key, runtime, collections, events, `reads`, `writes`, its `disclosure` sentence verbatim, and a visible `guestWritable` warning); **egress** hosts; **credentials** (with `present: false` as a warning); **ports** (`requires`, each with its provider or `PORT_UNAVAILABLE`); **routes** (each route with its permission or `public`, and its disclosure, spec p4/06 X4); **UI** (`consent.ui`: `runs`, its components, and `disclosure` verbatim); **widened** (each `{kind, pointer, before, after}`, highlighted, on an upgrade); **settings** (spec p4/04 X3); **package** (the steps by type and key with their decision; adopted and kept rows; on an uninstall the removed and kept rows with their reasons and each removed collection's `records` count, `null` shown as "not visible to you", and `dataStays`); **destructive** steps. An **empty** plan (`empty: true`) says the module is already at that version and offers nothing to apply. On an uninstall, a **Remove the module's data** switch sets `removeData` and plans again, so the plan shown is always the plan for the shown choice (R7). | yes | R3, R7; spec p4/03 X7, p4/04 X3, p4/06 X4, p4/08 X2. Each section is the server's text: the block never rewrites a disclosure, so what the admin reads is what the server bound to the digest |
| C10 | **Consent is an explicit act on one digest.** The plan's **Review and install** (or **upgrade**, **uninstall**) button is disabled while the plan has a blocker, and opens the **consent dialog**. The dialog names its target from the plan, outside any message row (spec p2/41 R19): the module's name, id and version (both versions on an upgrade). It repeats the access, the egress hosts, the widened entries and the UI disclosure, lists the destructive steps when there are any with an **Allow these changes** checkbox, and has an **I consent** checkbox that the confirm button needs. Confirm `POST`s `/api/tenant-module-applies` with the operation, its relationships, `planDigest` = the plan's `digest`, `removeData`, and `allowDestructive` = that checkbox. The answers: `201` opens `routes.done` for the install (an uninstall opens `routes.list`); `200` `meta.outcome: "no-changes"` says nothing changed; `409 PLAN_STALE` closes the dialog, plans again and shows the **plan changed** notice above the new plan, so the admin reviews and consents again (R4); `409 PLAN_BLOCKED` shows `meta.blockers` in the blockers section; `409 DESTRUCTIVE_NOT_ALLOWED` shows `meta.steps`; `403 MODULE_CONSENT_NEEDS_SESSION` and every other refusal show their detail in the dialog and change nothing. A double click sends one apply. The consent checkbox is never checked by default and is reset whenever the plan changes. | yes | R3, R4; README design call 4: consent is a person's act on what they read. The reference applied with a single button (`REV`) |
| C11 | **The header and lifecycle** (`kn.module-header`, bound to the install by `{"$route": "id"}`): the name, id and installed version; `status` as a badge, `health.state` as a second badge when `degraded`; `lastError` in words by code (`MODULE_NOTICE_REFUSED`: "The module refused the change" with `meta.status`; `MODULE_NOTICE_UNDELIVERED`: "The module did not answer"), and `health.lastFailure`; `acknowledgedVersion` when it differs from `version`. **Disable** (when enabled) and **Enable** (when disabled, and on a failed install as **Retry**) send `PATCH /api/tenant-modules/{id}` `{enabled}` after a confirm that names the module; disable says it stops every call, delivery, route and hook of the module and ends its tokens (spec p4/03 C23). `409 MODULE_ENABLE_BLOCKED` lists `meta.blockers`; `403 MODULE_CONSENT_NEEDS_SESSION` shows its detail. **Check health** (`POST /api/tenant-module-health-checks`) shows `healthy`, `status`, `code` and `durationMs`, and `409 MODULE_NOT_ACTIVE` or `429` as their detail (R8). **Upgrade** lists the available versions of the module above the installed one (from `GET /api/module-versions?filter[moduleId]=`) and opens `core.modules.upgrade` for the chosen one; with none it says so. **Uninstall** opens `core.modules.uninstall`. The block re-reads the install after each change and while `noticeSequence` is ahead of `deliveredSequence` (every 2 s, at most 60 s), so `pending` turns `active` or `failed` on screen. | yes | R6, R8; spec p4/03 C21–C23, p4/04 C31, C32 |
| C12 | **What the installed version declares, its settings, its rows.** `kn.module-contents` reads the version's `manifest` and `package` (C14) once and shows one `section` (prop, as `kn.component-spec` does): `access` (the install's `grants`, its consented egress hosts and credential reads from its last apply); `actions` (key, runtime, `timeoutMs`, async, and the `flow-tools` row's display name from the package); `jobs` (key and the packaged `scheduled-jobs` schedules); `subscriptions` (key, event types, collections); `events` (the package's `event-types` rows: name, `triggerable`); `routes` (each `module-routes.json` route's key, method, path, permission or `public`, and its public URL on the app origin, `/{slug}/modules/{moduleId}{path}`, spec p4/06 C3); `ports` (provided ports with their operations and the installs of the tenant whose installed versions require them; required ports with their provider, as spec p4/07 C3 decides it); `extensions` (wasm hooks and validators: kind, collections, events); `ui` (the bundle digest, its components and how it runs). On a registry version (C8) it also shows `files` with kind, path, bytes and `sha256`. `kn.module-settings` shows each definition of the package's `module-settings.json` (display name, description, default) with a control from its `schema` (`kn.json-schema-form`), the install's value or the default, and `resolvedSettings`; **Save** sends `PATCH {settings}` with the whole object; `400` errors show at their pointers (`/data/attributes/settings/<key>`). `kn.module-resources` lists the rows the install's package wrote: for each `records/<type>.json` of the package, `GET /api/admin/config/types/<type>/items?filter[provenance]=module:<moduleId>`, each row's type, key, `ownership` (C15), `modified`, `deleted` and `packageUpdate`, linking to `core.config.record`. | yes | R9 and the inventory row's "provisioned resources"; spec p4/04 X4, p4/05 X3, p4/06 X4, p4/07 X1. The manifest and the package are the version's own record of what it adds, read from the store the install runs (spec p4/01 C10), so the page needs no second copy |
| C13 | **A list fixed to a route parameter.** `kn.record-list`'s `fixedFilters[].value` also takes `{"$route": "<param>"}`: the current route's parameter, read as the shell fills `collection` and `id`. With no such parameter, the list shows `list-misconfigured` and reads nothing, as a fixed filter that cannot be sent does today. `kn.record-list` goes to 1.6.0. The detail page's three activity lists use it with `tenantModule` `eq` `{"$route": "id"}`. | yes (the catalog) | A setup page that lists one record's children needs it; the view runtime's `$route` already exists (spec p2/29), and a fixed filter stays out of the user's hands. Rule 1: one generic prop instead of a block per child list |
| C14 | **The package document, on request.** `module-versions` gains the attribute `package`: the stored package document (spec p4/01 C8), left out unless `fields[module-versions]` names it, as `manifest` is (spec p4/01 C16). It is read from the store through spec p4/01 C15's one call, under the same admission as the version (a tenant reads only versions it can see, `VIEW_SETUP`). A list answers `400 INVALID_QUERY` at `fields[module-versions]` when `package` is asked for in a list: it is served on `GET /{id}` only, since one document is up to `modules.package.max-bytes`. | yes | C12 needs the routes, settings definitions, event types and tool rows the version ships. They are the version's own bytes, already readable through its digest. A tree read per type would show the tenant's rows, not what the version declares |
| C15 | **`ownership` on package rows.** `config-items` gains the attribute `ownership`: `created` or `adopted` for a row with package provenance (spec p4/03 C8; the `package_resource` row's ownership), `null` for a tenant row. | yes | C12 shows which rows the module made and which it adopted, as the reference's provisioned resources did. The uninstall plan already decides by it (spec p4/03 C27) |
| C16 | **Dead letters: one record, two actions.** `core.modules.dead-letter` (`/setup/modules/:id/dead-letters/:letter`) is `kn.record-detail` of `tenant-module-dead-letters` with the record actions `core.modules.dead-letter-replay` (confirm names the event type and event id, then `POST /api/tenant-module-dead-letter-replays` with relationship `deadLetter`; `201` returns to the install's page; `409 MODULE_NOT_ACTIVE` says the module must be active first and keeps the row) and `core.modules.dead-letter-discard` (confirm, then `DELETE /api/tenant-module-dead-letters/{id}`; `204` returns to the install's page). Both actions need `MANAGE_MODULES` (`authorPermission` and the shown button). | yes | Spec p4/05 X3, C18. Record actions are how a record page acts (spec p2/41 → Pages and chrome become blocks) |
| C17 | **An apply record** (`core.modules.apply`, `/setup/modules/applies/:id`): `kn.record-detail` of `tenant-module-applies`, read-only. The consent record shows what was consented to after the version or the install is gone (spec p4/03 Annex A's `meta.exists`). | yes | Spec p4/03 C3, X7 |
| C18 | **Author limits.** Every new block and action sets `authorPermission: MANAGE_MODULES`, so an author who lacks it cannot place them (spec p2/41 R16). A block placed with `scope: platform` grants nothing: its reads and writes go to `/api/admin/module-versions`, which answers only a platform admin (spec p4/01 C18), so on a tenant's own page it shows the server's refusal. `kn.module-plan` and `kn.module-header` never mint, show or hold a secret: no principal token passes through the browser (spec p4/02). | yes | Spec p2/41 → Editing grants nothing |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The **Plugin Components** panel (components registered in this browser session) | Module components are catalog rows now, shown on the components page (spec p4/08 C16, README → Cut or merged) | `PAGE:180-235` |
| Upgrade by typing a new URL | An upgrade's target is a stored version (spec p4/03 C2); a new version is fetched on the Available tab, then planned | `UPG` |
| Status `INSTALLING`, `UNINSTALLING`, `DEGRADED` badges | Spec p4/03 C21's four statuses; degraded is `health` (spec p4/04 C31) | `PAGE:statusBadge` |
| A toast as the only answer to enable and disable | The header re-reads the install and shows its status; the refusal shows in place (C11) | `PAGE:340-400` |

## 5. Open questions

None for Craig. Q1 and Q2 of the README settle the product calls. Design calls this spec makes,
open to review:

- **D1. Six blocks, not one page block.** Today's admin pages of this kind (`kn.packages`,
  `kn.tenants`) are one block each. A modules page as one block would be the compiled page again,
  under a block's name: a tenant could not move the health check, drop the dead-letter tab or add a
  related list. Each block here does one job that no generic block does, and the generic lists do
  the rest.
- **D2. One plan view for three operations.** The operations share every section and the consent
  step, and spec p4/03 serves them through one plan and one apply route. Route `params` make them
  three addresses of one view (spec p2/41 C3), so a tenant who changes the plan page changes it
  everywhere.
- **D3. The browser shows the server's words for consent.** Disclosures, blockers and widenings
  render as the plan states them. The block adds labels and layout, never a summary that could
  differ from what the digest binds (README design call 4).
- **D4. Read the version's own package, not the tenant's tree, for what a module declares.** The
  tree shows what the tenant has now, edits included (that is the Package tab, C12). What the
  version ships is in its stored package, and C14 exposes it under the version's own admission.
- **D5. No new collection for versions.** Making `module-versions` a system collection would need a
  table both stores share, against spec p4/01 C15's two stores. One block reads its two routes.
- **D6. Activity is lists fixed to the install, not a timeline.** The install's dead letters, tasks
  and applies are three collections with their own columns. A generic `$route` fixed filter (C13)
  shows each; a combined timeline is spec p2/30's activity sources, which a tenant can add later.

Hand-offs to other slices:

- **X1. Slice 14** renders a `tenant`-source version's UI isolated. Until then its plan shows
  `MODULE_CAPABILITY_UNSUPPORTED` at `/ui` (spec p4/08) and these pages show it as any blocker.
- **X2. Slice 12** (kn-billing) is the first module whose admin UI is declarative views: its views
  are placed beside these pages by its own package, not by this slice.
- **X3. Slice 15** lists `modules-pages.spec.ts` in `acceptance/gate/p4.yaml` with the browser
  variables.

## 6. Test map

### Black-box (`acceptance/modules/tests/modules-pages.spec.ts`, `forSlice('p4/09')`)

API cases read the seeded rows and the server additions. Browser cases (`(browser)` in the title)
sign tenant A's admin in through the shell and need the `UI_*` variables of `support/browser.ts`;
the registry ones also need `PLATFORM_*` and a platform admin's shell (`UI_PLATFORM_USERNAME`,
`UI_PLATFORM_PASSWORD`), and skip without them. Each case removes what it made.

| Rule | Test |
|---|---|
| C1, C2, C3 | `modules-pages.spec.ts › every modules route is a setup route targeting a setup view of its name, with setup-grade permissions` |
| C1 | `modules-pages.spec.ts › the extensions category holds the modules and registry entries, and their copy is in ui-messages` |
| C3, R10 | `modules-pages.spec.ts › a member cannot render a modules view` |
| C4, C18 | `modules-pages.spec.ts › the six blocks and two actions are setup catalog entries with their author permissions` |
| C13 | `modules-pages.spec.ts › the detail view's activity lists are fixed to the install by a route parameter` |
| C14 | `modules-pages.spec.ts › a version's package document is served by id on request and refused in a list` |
| C14 | `modules-pages.spec.ts › tenant B cannot read tenant A's version package` |
| C15 | `modules-pages.spec.ts › an install's package rows carry their ownership in config-items` |
| R1, C5 | `modules-pages.spec.ts › (browser) the modules page lists an install with its status and opens its detail` |
| R2, C8 | `modules-pages.spec.ts › (browser) fetching a version by URL opens its install plan` |
| R2, C8 | `modules-pages.spec.ts › (browser) a fetch that fails says why at the URL` |
| R3, C9 | `modules-pages.spec.ts › (browser) the install plan shows the access, capabilities, egress and package steps the server planned` |
| R3, C9, C10 | `modules-pages.spec.ts › (browser) a blocked plan cannot be applied` |
| C10 | `modules-pages.spec.ts › (browser) the consent dialog names the module and needs an explicit consent` |
| R4, C10 | `modules-pages.spec.ts › (browser) a plan that changed before consent is shown again and needs a new consent` |
| C10 | `modules-pages.spec.ts › (browser) installing through the dialog applies the reviewed digest and opens the module` |
| R6, C11 | `modules-pages.spec.ts › (browser) disable and enable from the header change the install after a confirm` |
| R8, C11 | `modules-pages.spec.ts › (browser) check health shows the module's answer` |
| R5, C9, C11 | `modules-pages.spec.ts › (browser) an upgrade is planned from the header and shows what widened` |
| R7, C9 | `modules-pages.spec.ts › (browser) the uninstall plan follows the remove-data choice and the apply removes the module` |
| R9, C12 | `modules-pages.spec.ts › (browser) the overview shows the actions and routes the version declares` |
| C12 | `modules-pages.spec.ts › (browser) settings save the whole object and show a refusal at its key` |
| C12, C15 | `modules-pages.spec.ts › (browser) the package tab lists the rows the module created and adopted` |
| C13, C16 | `modules-pages.spec.ts › (browser) a dead letter is listed on the install and replayed from its page` |
| C8 | `modules-pages.spec.ts › (browser) the platform registry registers a version and withdraws it (p4/16: no UI disclosure)` |
| C17 | `modules-pages.spec.ts › (browser) the history tab opens the consent record of an install` |

### Internal (unit tests in the repos)

| Rule | Test | Where |
|---|---|---|
| C1 | `core_model::ui_routes::tests::setup_rows_target_views` (existing, now over the modules rows); `metadata::tests::modules_views_hold_only_catalog_blocks` | kn-core |
| C2 | the golden file of seeded hub entries (spec p2/41 C6) gains `core.modules` and `core.module-registry` | kn-core |
| C4, C18 | `catalog::tests::setup_blocks_have_author_permissions`; `distribution.py check` (the pinned kn-shell catalog equals kn-core's, byte for byte, spec p2/09) | kn-core, kn-dev |
| C9 | `ModulePlan.test.tsx › renders every section of an Annex B plan`, `› shows disclosures verbatim`, `› an empty plan offers no apply`, `› the uninstall switch re-plans` | kn-shell |
| C10 | `ModulePlan.test.tsx › consent starts unchecked and resets on a new plan`, `› apply sends the plan's digest once`, `› PLAN_STALE re-plans and shows the notice`, `› PLAN_BLOCKED and DESTRUCTIVE_NOT_ALLOWED show their meta` | kn-shell |
| C11 | `ModuleHeader.test.tsx › disable and enable confirm with the module's name`, `› MODULE_ENABLE_BLOCKED lists blockers`, `› upgrade lists only higher versions`, `› pending re-reads until settled, bounded` | kn-shell |
| C8 | `ModuleVersions.test.tsx › groups by module, newest first`, `› field errors at their pointers`, `› install, upgrade and installed by the tenant's installs`, `› no withdraw or delete on a distribution version` | kn-shell |
| C12 | `ModuleContents.test.tsx › each section from a manifest and package`, `› a route's public URL`; `ModuleSettings.test.tsx › saves the whole object`; `ModuleResources.test.tsx › one read per packaged type` | kn-shell |
| C13 | `RecordList.test.tsx › a fixed filter bound to a route parameter`, `› a missing parameter is list-misconfigured` | kn-sdk-web |
| C14 | `core_modules::api::tests::package_is_opt_in_and_by_id_only` | kn-core |
| C15 | `core_authz::config_api::tests::ownership_of_package_rows` | kn-core |
| C16 | `deadLetters.test.tsx › replay confirms with the event and keeps the row on MODULE_NOT_ACTIVE`, `› discard confirms` | kn-shell |
| C18 | `blocks::tests::no_module_block_holds_a_token` (no principal token in any request or state) | kn-shell |

## 7. Contracts touched

kn-protocol:

- `schemas/module/module-version.v1.schema.json` and `openapi/core/module-versions.yaml`: the
  opt-in `package` attribute on `GET /api/module-versions/{id}` and `GET
  /api/admin/module-versions/{id}`; the list's `400 INVALID_QUERY` for it (C14).
- `schemas/config/config-item.v1` (or its OpenAPI component): `ownership` (C15).
- The component catalog (`packages/core/records/components.json`, vendored by kn-core): the six
  blocks and two record actions of Annex B with their descriptors, and `kn.record-list` 1.6.0
  (C13).
- No new route and no new error code: every page calls spec p4/01, p4/03, p4/04 and p4/05's routes.

kn-core: the seeded rows of Annex A (`ui-routes`, `ui-views`, `ui-menus` if the setup menu lists
entries by route, `ui-setup-categories`, `ui-messages` vendored from kn-shell).

## 8. Docs to update

- kn-shell `CLAUDE.md` and `docs/` (the setup blocks map: the module blocks and actions);
  `mfe/setup/messages/en.json` (the `setup.modules.*` keys).
- kn-sdk-web `packages/blocks` README (`fixedFilters` with `$route`).
- kn-core `docs/modules.md` (the pages, the `package` member), `docs/metadata-package.md` (the
  seeded modules rows).
- `acceptance/modules/README.md`: the status line, this slice's cases and the `UI_PLATFORM_*`
  variables.
- `inventory/features.yaml`: `core.modules.registry` gets this slice's tests, and turns `complete`
  when this slice is built (its last half).
- [`README.md`](README.md): row 09's Spec link.
- This status line.

## 9. As built

What the build changed or left, each with its reason (2026-11-13).

Not verified:

- **No black-box case has run**, and no page has rendered against a real kn-core: the blocks' tests
  use fixtures, and kn-core's use its own rows. C14 and C15 have unit tests of the fieldset and the
  resource shape; the blob read on both routes and tenant B's `404` are covered only by the cases.
- The server shapes the blocks assume beyond the schemas: `MODULE_DIGEST_MISMATCH`'s `meta.expected`
  and `meta.actual`, `MODULE_FETCH_FAILED`'s `meta.reason`, `status` and `file`, `PLAN_BLOCKED`'s
  `meta.blockers`; in a package document, `records/<type>.json` as `{records: […]}`, a tool row's
  key `<moduleId>.<action>`, a schedule's `jobType`, an event row's `eventType`.

Changed from the text above:

- **Paths** (C5–C7, C16, C17, Annex A): the tenant's pages are under `/setup/modules`, since
  `modules` is a reserved first segment (spec p4/06 C9). The text above carries the new paths.
- **`recordId` on `config-items`** (C12, C15): `core.config.record` is `/config/:collection/:id`
  with the row's record id, which the resource did not carry. `config-items` gain `recordId`
  (the row's wire id since 2026-12-23, spec p10/09 R33; `null` for a deleted package item;
  kn-protocol `config-graph.v1`), and
  `kn.module-resources` links a row with `{collection, id}` and shows no link without one.
- **The dead-letter row link** (C7, C16): the list seeds `rowParams: {id: tenantModule, letter:
  id}`, and `kn.record-list`'s `rowParams` reads the field name `id` as the row's own id
  (kn-sdk-web #82, `kn.record-list` 1.6.1).
- **C13**: the view runtime already resolves `$route` wherever a prop schema is `x-kn-bindable`, so
  the change is that mark on `fixedFilters[].value`; the list also resolves a raw binding itself.
- **Catalog test ids** (Annex B): kn-protocol's `component.v1` allows one trailing placeholder in a
  `testIds` id, so the catalog lists `module-version-{versionId}`, `module-contents-{section}` and
  `module-resource-{row}` and names their suffixes in the description. The rendered test ids are
  Annex B's.
- **Record actions** (C16) are entries of `kn.record-detail`'s More actions menu; `dead-letter-replay`
  and `dead-letter-discard` are their confirm dialogs' test ids. The cases open the menu.
- **Copy keys** are `setup.modules.<block>.*`, with four view keys for the page headers
  (`setup.modules.list.title`, `.plan.title`, `.registry.title`, `.registryVersion.title`). Tab
  labels are literals in the view: `kn.setup-tabs`' `tabs[].label` is not bindable. A message key
  has no underscore, so a server reason maps to a camelCase key and an unknown one shows the
  server's detail.
- **`kn.module-contents`** `ports`: the provider and the dependants are worked out in the browser
  from the tenant's other installs' manifests (at most 50; the provider is the first install that
  provides the port), since no API serves spec p4/07 C3's decision. `ui` says `same-origin` for a
  `platform`-source version and `isolated` otherwise, from `source` alone.
- **`kn.module-plan`**: the summary's name, source, base URL and author come from a second read (the
  version or the install); the plan document has none of them.
- **`kn.module-settings`**: Save sends the stored values with the edited keys over them, not every
  default. **`kn.module-header`** accepts `routes.list` and does not use it.
- **Tests' homes** (§6): `core_views::metadata::tests::modules_views_hold_only_catalog_blocks` and
  `core_views::catalog::tests::setup_blocks_have_author_permissions`.
- **The inventory row** keeps `status: partial`: that field is the reference's status
  (`inventory/README.md`), so the row records this slice as `built:` in its notes instead.

## Annex A — Seeded rows

Routes (area `setup`, chrome `setup`, each target `{kind: "view", ref: <view>}` unless shown):

| Route | Path | Permissions | Category | View | Params |
|---|---|---|---|---|---|
| `core.modules` | `/setup/modules` | `MANAGE_MODULES`, `VIEW_SETUP` | `extensions` | `core.modules` | `slots: true` |
| `core.modules.install` | `/setup/modules/install/:version` | `MANAGE_MODULES`, `VIEW_SETUP` | — | `core.modules.plan` | `operation: "install"` |
| `core.modules.upgrade` | `/setup/modules/:id/upgrade/:version` | `MANAGE_MODULES`, `VIEW_SETUP` | — | `core.modules.plan` | `operation: "upgrade"` |
| `core.modules.uninstall` | `/setup/modules/:id/uninstall` | `MANAGE_MODULES`, `VIEW_SETUP` | — | `core.modules.plan` | `operation: "uninstall"` |
| `core.modules.detail` | `/setup/modules/:id` | `MANAGE_MODULES`, `VIEW_SETUP` | — | `core.modules.detail` | `slots: true` |
| `core.modules.apply` | `/setup/modules/applies/:id` | `MANAGE_MODULES`, `VIEW_SETUP` | — | `core.modules.apply` | — |
| `core.modules.dead-letter` | `/setup/modules/:id/dead-letters/:letter` | `MANAGE_MODULES`, `VIEW_SETUP` | — | `core.modules.dead-letter` | — |
| `core.module-registry` | `/module-registry` | `MANAGE_TENANTS` | `extensions` | `core.module-registry` | — |
| `core.module-registry.version` | `/module-registry/:id` | `MANAGE_TENANTS` | — | `core.module-registry.version` | — |

The tenant's pages are under `/setup/modules`, never `/modules`: `modules` is a reserved first
segment, since the edge sends `/{slug}/modules/**` to the module route proxy (spec p4/06 C9) and
core's package check refuses a `ui-routes` row there (found by the build, 2026-11-13).
`/setup/modules/install/:version` and `/setup/modules/applies/:id` are literal-first paths, so they match
before `/setup/modules/:id` (spec p2/33's route order). The plan view reads `operation` with
`{"$route": "operation"}` (spec p2/41 C3).

Views (area `setup`, `published`, `active`; copy as `$message` keys `setup.modules.<view>.*`):

| View | Nodes |
|---|---|
| `core.modules` | `kn.page-header`; `kn.setup-tabs` (Installed, Available, History): `kn.record-list` `tenant-modules`; `kn.module-versions` `scope: tenant`, `routes: {install: core.modules.install, upgrade: core.modules.upgrade}`; `kn.record-list` `tenant-module-applies` |
| `core.modules.plan` | `kn.page-header`; `kn.module-plan` `operation`, `version`, `install` bound to the route, `routes: {done: core.modules.detail, list: core.modules}` |
| `core.modules.detail` | `kn.module-header` `install: {$route: id}`, `routes: {upgrade, uninstall, list}`; `kn.setup-tabs` (Overview, Settings, Package, Activity): nine `kn.module-contents` (one per section); `kn.module-settings`; `kn.module-resources` `routes: {item: core.config.record}`; three `kn.record-list` with `fixedFilters: [{field: tenantModule, op: eq, value: {$route: id}}]` |
| `core.modules.apply` | `kn.record-detail` `tenant-module-applies`, `id: {$route: id}`, no edit or delete |
| `core.modules.dead-letter` | `kn.record-detail` `tenant-module-dead-letters`, `id: {$route: letter}`, `actions: [core.modules.dead-letter-replay, core.modules.dead-letter-discard]` |
| `core.module-registry` | `kn.page-header`; `kn.module-versions` `scope: platform`, `routes: {version: core.module-registry.version}` |
| `core.module-registry.version` | `kn.page-header`; `kn.module-contents` `version: {$route: id}`, `scope: platform`, sections `files`, `actions`, `jobs`, `subscriptions`, `routes`, `ports`, `extensions`, `ui` |

The setup category `extensions` (C2). The setup menu shows the category's entries as it shows
every category (spec p2/22): no menu row names a modules route.

## Annex B — Blocks and record actions

Every entry is `bundle: setup`. Test ids are the catalog's `testIds` (spec p2/09) and the cases'.

| Key | Props | `authorPermission` | Test ids |
|---|---|---|---|
| `kn.module-versions` | `scope` (`tenant` \| `platform`, required), `routes` (`install`, `upgrade` on tenant; `version` on platform) | `MANAGE_MODULES` | root `module-versions`; `module-versions-url`, `module-versions-sha256`, `module-versions-fetch`, `module-versions-fetch-error`, `module-versions-empty`, `module-versions-disclosure`; per module `module-group-{moduleId}`; per version `module-version-{versionId}` with `-install`, `-upgrade`, `-installed`, `-withdrawn`, `-withdraw`, `-restore`, `-delete`; the confirm `module-version-confirm` |
| `kn.module-plan` | `operation` (`install` \| `upgrade` \| `uninstall`), `version` (a version id), `install` (an install id), `routes` (`done`, `list`) | `MANAGE_MODULES` | root `module-plan`; `module-plan-summary`, `module-plan-blockers`, `module-plan-blocker-{code}`, `module-plan-warnings`, `module-plan-warning-{code}`, `module-plan-grants`, `module-plan-capabilities`, `module-plan-egress`, `module-plan-credentials`, `module-plan-requires`, `module-plan-routes`, `module-plan-ui`, `module-plan-widened`, `module-plan-settings`, `module-plan-package`, `module-plan-destructive`, `module-plan-empty`, `module-plan-changed`, `module-plan-remove-data`, `module-plan-review`, `module-plan-error`; the dialog `consent-dialog`, `consent-target`, `consent-allow-destructive`, `consent-accept`, `consent-confirm`, `consent-cancel`, `consent-error` |
| `kn.module-header` | `install` (an install id), `routes` (`upgrade`, `uninstall`, `list`) | `MANAGE_MODULES` | root `module-header`; `module-status`, `module-health`, `module-last-error`, `module-disable`, `module-enable`, `module-toggle-dialog`, `module-toggle-confirm`, `module-toggle-target`, `module-toggle-error`, `module-check-health`, `module-health-result`, `module-upgrade`, `module-upgrade-{versionId}`, `module-upgrade-none`, `module-uninstall` |
| `kn.module-contents` | `section` (`access`, `actions`, `jobs`, `subscriptions`, `events`, `routes`, `ports`, `extensions`, `ui`, `files`), `install` or `version`, `scope` | `MANAGE_MODULES` | root `module-contents-{section}`; items `module-contents-{section}-{key}`; `module-route-url-{key}`; `module-contents-{section}-empty` |
| `kn.module-settings` | `install` | `MANAGE_MODULES` | root `module-settings`; `module-setting-{key}`, `module-setting-error-{key}`, `module-settings-save`, `module-settings-saved`, `module-settings-empty` |
| `kn.module-resources` | `install`, `routes` (`item`) | `MANAGE_MODULES` | root `module-resources`; `module-resource-{type}-{key}` with `-ownership`, `-modified`; `module-resources-empty` |
| `core.modules.dead-letter-replay` (record action) | — | `MANAGE_MODULES` | `dead-letter-replay`, `dead-letter-replay-confirm`, `dead-letter-replay-error` |
| `core.modules.dead-letter-discard` (record action) | — | `MANAGE_MODULES` | `dead-letter-discard`, `dead-letter-discard-confirm` |

`{key}`, `{code}`, `{type}`, `{moduleId}` and the ids are the server's values, so a case finds an
entry by what it planned or created.
