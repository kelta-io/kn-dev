# P2.04 — Profiles and the permissions catalog

> **Status:** ✅ Built 2026-11-02 (kelta-io/kn-core#44 `v0.22.0` and #51 `v0.25.2`,
> kelta-io/kn-protocol#39 and #44, kelta-io/kn-shell#16 (in `v0.3.0`), kelta-io/kn-identity#27
> `v0.5.5`, kelta-io/kn-dev#154 and #170). Every `acceptance/authz/` case and the p2/04 UI cases
> passed on a local stack (§9 → Acceptance run). Object grants are enforced from slice p2/14,
> field grants from p2/24.
> Security slice (agent guide rule 10; spec p2 → Security slices). Its kn-core PR touches the
> security path `crates/core-authz/`; nothing it changes in kn-shell is one. During Phase 2 its
> PRs merge with squash auto-merge once every required check is green; each PR body names the
> security paths it touches. The spec gets the reviewer bot.
> **Repos:** kn-core, kn-protocol, kn-shell, kn-dev (`acceptance/`) · **Extractor session:** subagent of the
> kn-dev orchestrator session, 2026-11-02 · **Implementer session:** implementer subagent of the kn-dev orchestrator session, 2026-11-02
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at
> that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`SYS/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/model/system/`,
`HOOKS/` = `kelta-platform/runtime/runtime-module-schema/src/main/java/io/kelta/runtime/module/schema/hooks/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`,
`UI/` = `kelta-ui/app/src/`, `SDK/` = `kelta-web/packages/sdk/src/`,
`KA/` = kn-acceptance (its reference suites show what today's Kelta does).
"Spec p1/NN" is a Phase 1 spec in `specs/p1/`; "spec p2" is [`README.md`](README.md) here. Prod
numbers are the inventory's aggregates (`inventory/usage/`, read 2026-11-01); no identifier is
copied here.

## 1. Scope

Inventory rows: `core.authz.profiles`, `core.authz.permission-catalog`.

This slice makes who-may-do-what tenant data that an admin edits, and reports it to the caller. It
delivers:

- **The `permissions` catalog** (kn-core, core package): the system permissions as records of a
  config collection, with a label, a description, a category, and what each one grants on data.
  Core ships its 16 entries; a module ships its own with its package (Phase 4). It replaces the
  hard-coded list in the provisioning hook and the label table in today's UI.
- **Profiles as editable data** (kn-core): `profiles` and its three grant collections,
  `profile-system-permissions`, `profile-object-permissions` and `profile-field-permissions`. This
  lifts Phase 1's `readOnly` (spec p1/06 C17, C25, X1). Built-in profiles stay the core package's:
  their name, description and system permissions are fixed, and a tenant copies one to vary it
  (C5).
- **The access model** (kn-core `core-authz`): one function from a profile's grants, the catalog
  and the collection metadata to the four record actions on every collection, and a visibility on
  every field (→ Access model). `/api/me/permissions` reports it. Slice 14 compiles it to Cedar and
  enforces it; slice 24 enforces the field visibilities.
- **`/api/me/permissions` filled** (kn-core): `objectPermissions` and `fieldPermissions` are no
  longer `{}` (spec p1/06 C17). The document is spec p2/40's `principal-permissions` resource.
- **The profile editor and the wizard's authorization step** (kn-shell): profiles list, create,
  copy, rename, delete; system, object and field permissions; the collection wizard's
  Authorization step.
- **Contracts** (kn-protocol): a JSON Schema per new config type, and `/api/me/permissions`'
  description for Phase 2.

Out of scope, each with the slice that does it: enforcing object grants on every read and write
path (14, in the same `distribution.yaml` pin: spec p2 design call 2); enforcing field
visibilities (24); owner scope, caller types, the guest and portal profiles (25); profile setting
values (23); the config tree, plan and apply that move profiles between environments (20, 31);
groups, shares, masking and delegated admin (`later`, spec p2 → Not in Phase 2; seams below); the
permission simulator (Phase 8, spec p2 Q5).

Gate suites moved: the new Kelta Next suite `acceptance/authz/` (this slice founds it; 14, 24 and 25 add
their cases) and `acceptance/ui/tests/admin/profiles.spec.ts`.

### Terms

| Term | Meaning |
|---|---|
| permission | A system permission: a name such as `API_ACCESS`, held by a profile or, for `MANAGE_TENANTS` only, by the platform-admin grant (spec p1/06 C10). |
| catalog entry | One record of the `permissions` collection: a permission's name and what the platform knows about it (→ The `permissions` catalog). |
| grantable | A catalog entry whose `platformOnly` is false: a profile may hold it. |
| built-in profile | A profile with `isSystem` true. The core package ships seven (R2); slice p2/25 adds Portal User and Guest, nine in all. |
| custom profile | A profile a tenant made (`isSystem` false). |
| grant | A row of one of the three grant collections. A system grant says the profile holds a permission; an object grant gives the profile record actions on one collection; a field grant gives one field a visibility for the profile. |
| record actions | `read`, `create`, `edit`, `delete`: today's vocabulary (spec p1/08 → the permission hook's `403` detail). |
| system collection | A collection with `systemCollection` true: kernel collections and package collections (core's and, from Phase 4, modules'). |
| data collection | A collection with `systemCollection` false: a tenant's own collection (spec p1/07). |
| held permissions | The names of the caller's profile's system grants, plus `MANAGE_TENANTS` when the caller holds an effective platform-admin grant (spec p1/06 C10). |
| access model | The function `access(profile, collection) → {read, create, edit, delete}` and `visibility(profile, field)` that `/api/me` reports and slice 14 enforces (→ Access model). |

### The `permissions` catalog

A package collection of the core package (`metadata/system/collections/permissions.json`), kind
`config`, table `permission`, `readOnly: true`, natural key `["name"]`, display field
`displayName`. No `readPermission`: every caller past the edge reads it. Only packages write it
(trusted writes, spec p1/08 Terms). Fields:

| Field | Type | Rules |
|---|---|---|
| `name` | `STRING` | required, unique, at most 100, `^[A-Z][A-Z0-9_]*$` (spec p1/06 X1's pattern); immutable |
| `displayName` | `STRING` | required, at most 100: the editor's label |
| `description` | `STRING` | at most 500: the editor's help text |
| `category` | `STRING` | required, at most 100: the editor groups permissions by it |
| `sortOrder` | `INTEGER` | order inside the category; null sorts last, then by `name` |
| `platformOnly` | `BOOLEAN` | default false. True: no profile may hold it; only the platform-admin grant carries it (`MANAGE_TENANTS`, spec p1/06 C10) |
| `dataActions` | `JSON` | an array of distinct record actions, default `[]`: what holding the permission grants on **every data collection** (→ Access model). Validated against the record actions |

Core's package ships these 16 records. The labels, descriptions and categories are today's UI
table (`UI/components/SecurityEditor/SystemPermissionChecklist.tsx:28-185`); the two credential
entries and `MANAGE_TENANTS` have no row there and get the wording below. `dataActions` is
today's generator (`W/service/CerbosPolicyGenerator.java:250-283`).

| `name` | `displayName` | `category` | `dataActions` | `platformOnly` |
|---|---|---|---|---|
| `VIEW_SETUP` | View Setup | Application Setup | | |
| `CUSTOMIZE_APPLICATION` | Customize Application | Application Setup | | |
| `MANAGE_USERS` | Manage Users | User & Group Management | | |
| `MANAGE_GROUPS` | Manage Groups | User & Group Management | | |
| `MANAGE_SHARING` | Manage Sharing | User & Group Management | | |
| `MANAGE_DELEGATED_ADMINS` | Manage Delegated Admins | User & Group Management | | |
| `MANAGE_WORKFLOWS` | Manage Workflows | Automation & Workflows | | |
| `MANAGE_APPROVALS` | Manage Approvals | Automation & Workflows | | |
| `MANAGE_LISTVIEWS` | Manage List Views | Data & Reporting | | |
| `VIEW_ALL_DATA` | View All Data | Data & Reporting | `["read"]` | |
| `MODIFY_ALL_DATA` | Modify All Data | Data & Reporting | `["create", "edit", "delete"]` | |
| `MANAGE_CONNECTED_APPS` | Manage Connected Apps | Integration & API | | |
| `API_ACCESS` | API Access | Integration & API | | |
| `MANAGE_CREDENTIALS` | Manage Credentials | Integration & API | | |
| `VIEW_CREDENTIALS` | View Credentials | Integration & API | | |
| `MANAGE_TENANTS` | Manage Tenants | Platform | | true |

Descriptions: today's text, except `API_ACCESS` ("Access the platform through its API": Kelta Next
has no GraphQL), `MODIFY_ALL_DATA` ("Create, edit, and delete all records regardless of sharing
rules": it grants create too), `MANAGE_CREDENTIALS` ("Create, rotate and delete stored credentials"),
`VIEW_CREDENTIALS` ("See stored credentials' names and metadata, never their secrets") and
`MANAGE_TENANTS` ("Provision tenants and run the platform. Held only through the platform-admin
grant"). `sortOrder` is 10, 20, … in the table's order inside each category. kn-protocol's
`schemas/authz/permission.v1.schema.json` has the 16 records as its `examples`.

`MANAGE_GROUPS`, `MANAGE_SHARING` and `MANAGE_DELEGATED_ADMINS` gate features that are `later`
(spec p2 → Not in Phase 2). They stay entries: System Administrator holds them (spec p1/06 X1),
and the features land behind them without a catalog change.

- **What reads it.** Spec p1/08's package check 10 takes its known names from the `permissions`
  records of the package and of the packages it depends on, no longer from
  `profile-system-permissions` records (`core_model::registry::known_permissions`). A new check
  refuses a `profile-system-permissions` record that names an unknown or `platformOnly`
  permission. The grant validator (→ Grants) and the access model read the tenant's rows.
- **Modules (Phase 4).** A module's package ships its `permissions` records (spec p1/06 X1's
  module table) and, to give them to built-in profiles, `profile-system-permissions` records that
  name those profiles by natural key. An uninstall deletes its entries and every grant that names
  them in one transaction. Nothing here builds that; the format allows it.
- **Custom permissions** (a tenant's own entries, to gate its own routes and views) are not in
  this slice: the catalog is `readOnly`. Lifting it later is a flag and a write gate.

### Profiles

The kernel collection `profiles` (spec p1/03 kernel, table `profile`), kind `config`, natural key
`["name"]`. Phase 2 lifts `readOnly` (spec p1/06 C25). Fields:

| Field | Rules |
|---|---|
| `name` | required, at most 255, **unique** per tenant (R1); immutable on a built-in profile (C5) |
| `description` | optional; immutable on a built-in profile (C5) |
| `isSystem` | **system-maintained** (C15): only a package sets it. Default false |

- **Gate** (data, spec p1/08 Q9): `writePermission` `[MANAGE_USERS, MODIFY_ALL_DATA]` (Phase 1's
  seed); no `readPermission`, so every caller reads profiles (the users page shows a user's
  profile, R18).
- **Built-in profiles** (C5). A guard bound to `profiles` (a validator hook and a delete guard, like
  `SystemDefinitionGuard`) refuses an API write that changes a built-in profile's `name` or
  `description` with `403 FORBIDDEN` `Profile '<name>' is built in: its name, description and
  system permissions cannot be changed`, and its delete with `403 FORBIDDEN` `Profile '<name>' is
  built in and cannot be deleted`. Trusted writes (package installs) pass.
- **Delete of a profile its users hold** (R7): `409 REFERENCED_RECORD` with the generic detail
  (`Record '<id>' in collection 'profiles' is still referenced by other records and cannot be
  deleted`, spec p1/08 R27). The `profiles` delete guard (spec p1/07 Q5) counts the profile's
  users in the transaction and refuses before anything is deleted; the database backs it
  (`platform_user.profile_id` becomes `ON DELETE RESTRICT`, → Schema), and the engine maps that
  violation to the same answer. The engine's `LOOKUP` clearing (spec p1/08 C22) reaches user
  collections only, so it never clears `users.profileId`.
- **Delete of a custom profile** deletes its grants (R6), as below (→ Grants go with their
  target).

### Grants

Three package collections of the core package, each kind `config`, each a `MASTER_DETAIL` child
of `profiles` (relationship names below). Each has the same gate (C8): `readPermission`
`[VIEW_ALL_DATA, MODIFY_ALL_DATA, MANAGE_USERS]` and `writePermission` `[MANAGE_USERS,
MODIFY_ALL_DATA]`.

| Collection (table) | Fields | Natural key (rendered) | Immutable |
|---|---|---|---|
| `profile-system-permissions` (`profile_system_permission`) | `profileId` (`MASTER_DETAIL` → `profiles`, "System Permissions"), `permissionName` (`STRING`, required, at most 100, the name pattern) | `["profileId", "permissionName"]` (`Standard User:API_ACCESS`) | both |
| `profile-object-permissions` (`profile_object_permission`) | `profileId` (`MASTER_DETAIL` → `profiles`, "Object Permissions"), `collectionId` (`MASTER_DETAIL` → `collections`, "Profile Permissions"), `canCreate`, `canRead`, `canEdit`, `canDelete` (`BOOLEAN`, required, default false) | `["profileId", "collectionId"]` (`Standard User:accounts`) | `profileId`, `collectionId` |
| `profile-field-permissions` (`profile_field_permission`) | `profileId` (`MASTER_DETAIL` → `profiles`, "Field Permissions"), `fieldId` (`MASTER_DETAIL` → `fields`, "Profile Permissions"), `visibility` (`STRING`, required, default `VISIBLE`, one of `VISIBLE`, `READ_ONLY`, `HIDDEN`) | `["profileId", "fieldId"]` (`Standard User:accounts.industry`) | `profileId`, `fieldId` |

- **A system grant is its row** (C2). The row means "holds"; a revoke deletes the row. The column
  `granted` is gone; so are Phase 1's `granted: false` rows.
- **One row per pair**: each natural key is unique (a database constraint and the field
  validator's `unique`, so a duplicate answers `400 unique` and a race `409 UNIQUE_VIOLATION`,
  spec p1/08 R26).
- **The permission is a catalog entry** (C14). A validator hook refuses a `permissionName` that is
  not in the tenant's catalog with `400 VALIDATION_FAILED` `Unknown permission '<name>'`, and a
  `platformOnly` one with `400 VALIDATION_FAILED` `Permission '<name>' is held only through the
  platform-admin grant`, both on `/data/attributes/permissionName`.
- **A built-in profile's system grants are fixed** (C5). The built-in guard refuses an API
  create, update or delete of a `profile-system-permissions` row whose profile is built in, with
  `403 FORBIDDEN` and the profile's detail above. Object and field grants on built-in profiles are
  tenant rows like any other (R14): the wizard gives them.
- **Visibility** `MASKED` answers `400` with the field error `enum` (C11; masking is `later`).
- **No implication between flags.** Today's four flags are independent (`SYS/PermissionSystemCollections.java:40-63`);
  so are these. A row with every flag false, or a field grant `VISIBLE`, is allowed and means
  what no row means; the editor deletes such rows instead of writing them.
- **Grants go with their target** (R6, C10). Deleting a profile deletes its grants; deleting a
  collection deletes its object grants and its fields' field grants; deleting a field deletes its
  field grants. Each is a delete step of the parent's delete guard (spec p1/07 Q5, the place
  later slices add their purges), run before the parent row goes, through the pipeline: every
  grant is a config delete with its history row and `ConfigChanged` (C12). The engine's own
  cascade (spec p1/08 C22) reaches user collections only, and the database's `ON DELETE CASCADE`
  stays the backstop. A refused or failed parent delete rolls the grant deletes back with it.
- **Any collection takes object grants**, system ones included (R8): today an object grant is how
  a profile reaches a collection-checked route without its override permission
  (`G/authz/RouteAuthorizationFilter.java:392-410`). The editor hides system collections behind a
  toggle, as the collections page does.

### Access model

The one function the platform decides collection and field access by. Slice 04 computes it for
`/api/me`; slice 14 compiles the same inputs to Cedar and must give the same answer for every
(profile, collection, action) (→ The seam for slice 14). Inputs: the profile's grants, the held
permissions, the tenant's catalog, and each collection's `systemCollection`, `readOnly`,
`readPermission` and `writePermission` (spec p1/08 Q9).

`allowed(caller, C, a)` for a record action `a`:

1. **Read-only.** If `C` is `readOnly` and `a` is not `read`: no.
2. **Object grant.** If the caller's profile has an object grant on `C` whose flag for `a` is true:
   yes.
3. **System collection.** If `C` is a system collection: the list for `a` is `readPermission`
   (`read`) or `writePermission` (`create`, `edit`, `delete`). Absent: yes (Phase 1's meaning,
   spec p1/08 Q9). Present: yes when the caller holds one of its names.
4. **Data collection.** If `C` is a data collection: yes when the caller holds a permission whose
   catalog entry's `dataActions` contains `a` (C7: `VIEW_ALL_DATA` reads, `MODIFY_ALL_DATA`
   creates, edits and deletes, as today, `W/service/CerbosPolicyGenerator.java:250-283`).
5. Otherwise: **no**. A new data collection is closed to a profile that holds neither a grant on it
   nor a permission with `dataActions` (R9; today's base policy has no rules,
   `W/service/CerbosPolicyGenerator.java:429-443`).

`visibility(caller, F)` for a field `F`: the caller's profile's field grant on `F`, else `VISIBLE`.
No permission overrides it (today's field policy denies per profile whatever the system
permissions, `W/service/CerbosPolicyGenerator.java:117-180`). What each visibility allows (R10):
`VISIBLE` read and write, `READ_ONLY` read only, `HIDDEN` neither. Slice 24 enforces it; slice 21's
server-only fields are never in any answer and have no visibility.

The model is collection-level, as `/api/me` is today. Row-level narrowing (spec p1/08 access
hooks, slice 25's owner scope, `later` sharing) narrows within an allowed collection; it never
widens one.

### `/api/me/permissions`

The document is spec p2/40's `principal-permissions` resource (`GET /api/me/permissions`, or
`GET /api/me?include=permissions`); its three attributes are the maps of spec p1/06 R23
(kn-protocol `me-permissions.v1`), whose content this slice fills. Compatibility with today's
Kelta was dropped (Craig, 2026-11-02), so the plain-JSON shape goes with slice 40. The values, for
a caller with a profile:

- **`systemPermissions`** (C4): one entry per grantable catalog entry, `true` when the profile has
  its system grant, else `false`; and `MANAGE_TENANTS`, `true` exactly when the caller holds an
  effective platform-admin grant (spec p1/06 C10, R28). A system grant whose name is not in the
  catalog is not reported (it cannot be written, → Grants; a module uninstall deletes its grants).
- **`objectPermissions`** (C3): one entry per served collection (spec p1/08 Terms), every system
  and data collection of the tenant, with `canCreate`, `canRead`, `canEdit` and `canDelete` from
  `allowed`.
- **`fieldPermissions`** (C3): for each collection whose `canRead` is true, the served fields whose
  `visibility` is not `VISIBLE`, each with its visibility. A collection with none is left out.
  Clients read a missing field as `VISIBLE` (spec p1/06 R27).

A caller with no profile gets the three maps empty, except `MANAGE_TENANTS` when it holds the
grant (spec p1/06 R24, unchanged). The answer is computed per request, in one read in the
caller's `TenantTx` (as the principal is, spec p1/06 C18): the profile's grants, the catalog, the
tenant's data collections and their fields. System collections and their fields come from core's
registry. (Implementer, 2026-11-02: reading the tenant's rows per request instead of keeping a
per-tenant registry of them is simpler, always consistent and needs no cache or handler; it is a
handful of indexed reads. A grant or catalog write shows in `/api/me` on the next call.) Since
spec p2/40 the answer is the `principal-permissions` resource, also served by
`GET /api/me?include=permissions`.

### Events, caches and rule 3

- Every write of `profiles`, a grant collection or `permissions` is a config write (spec p1/03):
  a version, history, revert, and a `ConfigChanged` for that collection through the outbox (C12).
  The grants a parent's delete step removes get theirs (→ Grants).
- The edge's principal cache already drops a tenant's entries on
  `kn.config.profile-system-permissions.changed.<tenantId>` (spec p1/06 → internal API). Nothing
  new is needed there: object and field grants are not in the principal, and the catalog does not
  change what `/internal/principals` lists (the profile's system grants, never `MANAGE_TENANTS`).
- Core's own registries of collections, fields and the catalog change in their `ConfigChanged`
  handlers. Slice 14's compiled set rebuilds from the same deliveries.
- Today a grant write triggers a Cerbos policy push from the writing pod
  (`W/listener/ProfilePermissionSyncHook.java:63-83`), which a pod without the admin password
  skipped (spike b §9). The broadcast replaces it.

### Package, provenance and the config tree

- **Core's package** gains `collections/permissions.json` and its records (above), the collection
  documents of `profile-object-permissions` and `profile-field-permissions`, and changes
  `profile-system-permissions.json` (no `granted`, no `readOnly`, the gate) and
  `records/profile-system-permissions.json` (only the held rows: 29 of Phase 1's 105). Built-in
  profiles and their system grants keep provenance `core`.
- **Natural keys** (C13), the names a config tree, a bundle and a module package use: `permissions`
  by `name`; `profiles` by `name`; the grants as in the Grants table, rendered with `:` (spec p1/03
  R30). A field's key is `<collection>.<name>` (kernel `fields`), so a field grant reads
  `<profile>:<collection>.<field>`.
- **What a tenant's tree holds** (spec p2 Q2): its custom profiles with all their grants, and its
  object and field grants on built-in profiles (tenant provenance on core rows' children). Never
  the built-in profiles or their system grants (core rows the tenant cannot edit), never the
  catalog. Whether a grant is a file of its own or nests in its profile's file is slice 20's call;
  collections and their fields pose the same question.
- **JSON Schemas** (C13, spec p2 → Definition of done): one per config type,
  `schemas/authz/permission.v1.schema.json`, `profile.v1`, `profile-system-permission.v1`,
  `profile-object-permission.v1`, `profile-field-permission.v1` in kn-protocol (§7). When slice 08's
  generator lands, it regenerates them from the collection definitions; the generated schema must
  accept the same documents (its `examples`).
- **Round trip** (spec p2 → Definition of done): checked when slice 31 lands, for these five types.

### Schema (kn-core migration)

One migration, `NNNN_profiles_permissions.sql` (head + 1 when the slice lands), in kn-core's
conventions (tenant tables, composite `(tenant_id, id)` keys, spec p1/02):

- `permission`: `name` unique per tenant, `display_name`, `description`, `category`,
  `sort_order`, `platform_only` (`NOT NULL DEFAULT false`), `data_actions` (`jsonb NOT NULL
  DEFAULT '[]'`).
- `profile`: `UNIQUE (tenant_id, name)`; `is_system` `NOT NULL DEFAULT false`.
- `profile_system_permission`: delete the rows with `granted = false`, then drop `granted`.
- `profile_object_permission`: as the Grants table; `UNIQUE (tenant_id, profile_id,
  collection_id)`; both keys `ON DELETE CASCADE`.
- `profile_field_permission`: as the Grants table; `CHECK (visibility IN ('VISIBLE', 'READ_ONLY',
  'HIDDEN'))`; `UNIQUE (tenant_id, profile_id, field_id)`; both keys `ON DELETE CASCADE`.
- `platform_user.profile_id`: `ON DELETE RESTRICT` instead of `SET NULL` (R7).

No tenant runs Kelta Next before Phase 7, and a migration staging cannot run rebuilds staging
(ROADMAP → Context), so the migration needs no data conversion beyond the `granted` rows. The
core package install (`migrate`'s `load-core-metadata-package`) writes the catalog and the
changed grant rows; a `granted: false` row left over from Phase 1 is `ORPHANED` and the migration
has deleted it first.

### The shell

kn-shell pages, through `@kn/sdk`'s record client and the generic blocks where they fit. Every
control that writes follows `/api/me` (`objectPermissions` of the collection it writes), so a
caller who cannot write sees it read-only; the server decides either way.

(spec p2/09a, 2026-11-02) The setup UI is a micro-frontend: these screens are setup code and land
in the `setup` bundle (kn-shell `mfe/setup/`), never in the shell's entry, so this slice's UI part
is built after 09a. The bundle exposes `core.profile-editor` (with its Copy dialog), and the
Authorization step is part of its `core.collection-wizard`. The profile list and the new-profile
form are the shared `kn.record-*` blocks under the bundle's `setup` chrome. A member, who may
open none of these routes, loads none of this code.

- **Routes** (core package `ui-routes`, area `setup`, like `core.users`): `core.profiles`
  `/profiles` (`kn.record-list` of `profiles`: name, description, `isSystem` shown as a "Built in"
  badge; setup category `administration`, `sortOrder` 20, title "Profiles", description "Decide
  what each profile may see and do"), `core.profiles.new` `/profiles/new` (`kn.record-form`:
  name and description), `core.profiles.detail` `/profiles/:id` (the component
  `core.profile-editor`). `permissions`: `[MANAGE_USERS, VIEW_ALL_DATA, MODIFY_ALL_DATA]` (the
  grants' readers) on the list and the editor, `[MANAGE_USERS, MODIFY_ALL_DATA]` on `new`.
- **The profile editor** (`core.profile-editor`). Heading: the profile's name. A "Built in" badge
  on a built-in profile. Actions: "Edit" (name, description; custom only), "Copy", "Delete"
  (custom only, with confirmation; a `409 REFERENCED_RECORD` shows "Users hold this profile:
  move them to another profile first"). Three tabs:
  - **"System permissions"**: one checkbox per grantable catalog entry, labelled with its
    `displayName`, its `description` as help, grouped by `category` (headings) in `sortOrder`.
    Disabled on a built-in profile.
  - **"Object permissions"**: one row per served collection, data collections first; a toggle
    "Show system collections" (off by default). Four checkboxes per row, named
    `<collection display name>: Read`, `…: Create`, `…: Edit`, `…: Delete`. A row whose access
    comes from a held permission or a permission list shows it as a read-only hint ("from View
    All Data"), from the same model `/api/me` reports.
  - **"Field permissions"**: a select labelled "Collection", then one row per served field with a
    select named `<field label> visibility`: Visible, Read only, Hidden.
  - **Save** (one button per tab): the tab's changes only, as record writes, one at a time: a
    create for a new grant, a `PATCH` for a changed one, a delete for a revoked system grant, an
    object grant whose four flags are cleared or a field grant set back to Visible. The first
    error stops the save and is shown with its pointer; what was written stays (each write is
    its own config change). The tab re-reads afterwards.
- **Copy** (C6): a dialog asks for a name (field "Name", default `Copy of <name>`), creates the
  profile, then copies its system, object and field grants as rows, and opens the copy. A partial failure leaves the new profile with what was
  copied and shows the error, as Save does.
- **The collection wizard's Authorization step** (R15), between Fields and Review, shown when the
  caller can create `profile-object-permissions` (test id `wizard-authorization-step`, step circle
  3, so Review becomes 4): one row per profile (built-in and custom) with the four checkboxes,
  named `<profile name>: Read` (Create, Edit, Delete), none checked by default. On create: `_define` (spec p1/07 C20), then one
  `profile-object-permissions` create per profile with any flag checked. A grant that fails does
  not undo the collection: the wizard opens the new collection and lists the profiles whose grant
  failed, each linking to its editor. Review lists the chosen grants (test id
  `wizard-review-grants`).
- **Messages** are the setup bundle's, registered through `@kn/shell-api` (spec p2/09a), keys
  under `core.profiles.*` and `core.wizard.authorization.*`.

### The seam for slice 14 (and 24, 25)

- 14 compiles one Cedar policy set per tenant from exactly the access model's inputs, recompiled in
  the `ConfigChanged` handlers of `permissions`, `profiles`, the three grant collections,
  `collections` and `fields`. Its acceptance test is a property test in kn-core: for generated
  catalogs, collections and profiles, Cedar's decision equals `allowed` for every (profile,
  collection, action), and `/api/me` and the request path then agree by construction. 14 also
  replaces the permission hook's list check (spec p1/08 Q9) with the compiled set; the lists stay
  data.
- In the spike's model (`spikes/b-cedar/RESULT.md` §1): `User in [Profile]`; an object grant is a
  per-(profile, collection) CRUD permit; a catalog entry with `dataActions` becomes a permit for
  every data collection for the profiles that hold it (data, not the two names); a permission
  list becomes a permit for the profiles holding one of its names; `readOnly` a forbid. The spike
  proved 0 differences from today's generator on 775,506 production decisions with this mapping.
- 24 adds the field forbids from field grants (`HIDDEN` forbids read and write, `READ_ONLY`
  forbids write) on every read and write path, and its visibility type keeps room for a masked
  value. 25 adds the guest and portal profiles and the caller types. Groups (`later`) would add
  `User in [Group]` and a group's grants; the schema reserves `Group` (spec p2 → 14).
- What a write answers to a caller who may `edit` but not `read` a collection (today's flags are
  independent) is 14's call; this slice stores the flags as given.

### Implementation notes (2026-11-02)

Design calls the implementer made where this spec left a choice open:

- **The grant validator and the built-in guard judge API callers only.** A package's records are
  checked when the package is built: check 10 reads the catalog, and a new check refuses a grant
  record naming an unknown or `platformOnly` entry, and `dataActions` that are not distinct record
  actions (kn-core `core_model::registry::check_catalog`). `MANAGE_TENANTS` is a known name for
  check 10: it is in the catalog, `platformOnly`.
- **Delete steps run as the platform actor `profile-grants`.** A profile's, collection's or
  field's grants are deleted through the pipeline before the parent, each with its version and
  event; a grant already gone is skipped.
- **A duplicate grant is `400 unique`** from a validator on each grant collection's composite
  natural key, at the key's last field (`permissionName`, `collectionId`, `fieldId`); a race the
  validator does not see maps through the constraint name to `409 UNIQUE_VIOLATION`.
- **The editor's "from <permission>" hint** comes from the held catalog entries' `dataActions`
  only, on data collections; a system collection's permission lists are not shown as hints.
- **A failed wizard grant** keeps the wizard on screen with the list of profiles whose grant
  failed (each a link to its editor) and a link to the new collection, instead of opening the
  collection: the failures stay visible until the user leaves.
- **`permissionName` is a reference by key to `permissions`** (found in slice p2/08's build). The
  field carries `reference: {collection: permissions}`, so its config type schema has `x-kn-ref
  {by: key, scope: tenant, onDelete: restrict}` and spec p2/08's dependency graph refuses deleting
  a catalog entry a grant names (kelta-io/kn-core#51, kelta-io/kn-protocol#44). The grant
  validator's own catalog check stays: it gives the two messages above.
- **The setup pages are `core.profiles`, `core.profiles.new` and `core.profiles.detail`** (the
  setup bundle's `core.profile-editor`, spec p2/09a), in core's `ui-routes` seed with the
  `administration` category; the hub lists `core.profiles` only.

### Security paths

kn-core: `crates/core-authz/` (the access model, `/api/me/permissions`, the principal read
without `granted`, the built-in guard and the grant validator if they live there; CODEOWNERS).
The package files and the migration are not security paths, but they decide who holds what: the
PR body names them. kn-shell: nothing under `src/auth/**` or `src/boot/**` changes; the editor and
wizard are pages.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A profile has a required `name`, unique in its tenant, and a `description`; `isSystem` marks a built-in profile. | `MIG/V1__baseline.sql:1956-1966`, `:4371-4375`; `HOOKS/ProfileLifecycleHook.java:32-42` |
| R2 | The core package ships seven built-in profiles (System Administrator, Standard User, Read Only, Marketing User, Contract Manager, Solution Manager, Minimum Access) with today's system grants (spec p1/06 X1). The eighth, Portal User, comes with slice 25. | `W/listener/TenantProvisioningHook.java:199-250` |
| R3 | A profile holds a system permission by its grant; at most one grant per profile and permission; the grant's profile and permission never change. | `MIG/V1__baseline.sql:4367`; `SYS/PermissionSystemCollections.java:25-37` |
| R4 | An object grant gives one profile `canCreate`, `canRead`, `canEdit` and `canDelete` on one collection, each false unless set; at most one per profile and collection. | `SYS/PermissionSystemCollections.java:40-63`; `MIG/V1__baseline.sql:2014-2027`, `:4343` |
| R5 | A field grant gives one field a visibility for one profile, `VISIBLE` unless set; at most one per profile and field. | `SYS/PermissionSystemCollections.java:65-82`; `MIG/V1__baseline.sql:1994-2005`, `:4327` |
| R6 | Deleting a profile deletes its grants. | `MIG/V1__baseline.sql:7874-7898` |
| R7 | A profile that users hold cannot be deleted. | `MIG/V1__baseline.sql:7858` (`platform_user.profile_id` without `ON DELETE`) |
| R8 | Writing a profile needs `MANAGE_USERS` or `MODIFY_ALL_DATA` (or an object grant on `profiles`); a refused caller gets `403` `Insufficient permissions for <action> on <collection>`. An object grant on a collection-checked collection admits its writes like the override permission. | `G/service/RouteConfigService.java:346-349`; `G/authz/RouteAuthorizationFilter.java:355-367`, `:375-410` |
| R9 | A profile's access to a data collection is its object grant, plus read for `VIEW_ALL_DATA` and create, edit and delete for `MODIFY_ALL_DATA`; nothing else. A new collection is closed to a custom profile until it is granted. | `W/service/CerbosPolicyGenerator.java:219-290`, `:429-443`; `KA/authz/tests/profile-permissions.spec.ts › a new collection is closed to a custom profile until it is granted` |
| R10 | `HIDDEN` fields are neither read nor written, `READ_ONLY` fields are read but not written, `VISIBLE` fields both; no system permission overrides a field grant. | `W/service/CerbosPolicyGenerator.java:117-180`; `KA/authz/tests/effective-permissions.spec.ts › the request path enforces what /api/me/permissions reports` |
| R11 | `/api/me/permissions` reports the caller's profile's system, object and field permissions in the three maps, and a grant change shows there within seconds. | `W/controller/UserPermissionsController.java:87-159`; `W/cache/WorkerCacheManager.java:210-230`; `KA/authz/tests/effective-permissions.spec.ts › a revoked permission shows in /api/me/permissions…` |
| R12 | A permission the profile does not hold is present in `systemPermissions` as `false`; `MANAGE_TENANTS` is always present (spec p1/06 R25, R28, C10). | `W/listener/TenantProvisioningHook.java:244-249` |
| R13 | Built-in profiles are not renamed, edited or deleted, and their system permissions are not changed; a tenant varies one by copying it. | `UI/pages/ProfilesPage/ProfilesPage.tsx:4-5`, `:171-199`; `UI/pages/ProfileDetailPage/ProfileDetailPage.tsx:519` |
| R14 | Object grants can be given to every profile, built-in ones included. | `UI/pages/CollectionWizardPage/CollectionWizardPage.tsx:434-449` (every profile the step lists) |
| R15 | The collection wizard has an Authorization step (Basics, Fields, Authorization, Review): per profile the four object flags; creating the collection then writes a grant for each profile with a flag set. | `UI/pages/CollectionWizardPage/CollectionWizardPage.tsx:71-76`, `:434-449`, `:854-…` |
| R16 | The profile pages: a list with a built-in badge; create; edit name and description; delete a custom profile with confirmation; system permissions as labelled checkboxes grouped by category; object permissions per collection; field visibilities per field. | `UI/pages/ProfilesPage/ProfilesPage.tsx`; `UI/pages/ProfileDetailPage/ProfileDetailPage.tsx`; `UI/components/SecurityEditor/SystemPermissionChecklist.tsx:28-185` |
| R17 | The system permission names: the 15 core ones of spec p1/06 X1 and `MANAGE_TENANTS`; module ones ship with their modules. | `W/listener/TenantProvisioningHook.java:60-71`; spec p1/06 X1 |
| R18 | Every caller reads profiles (the users page names a user's profile). | `G/service/RouteConfigService.java:348` (reads unchecked) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The `permissions` catalog.** System permissions are records of a read-only config collection that packages install (name, label, description, category, order, `platformOnly`, `dataActions`), served at `/api/permissions`. Package check 10 and the grant validator read it. Today the list is `ALL_PERMISSIONS` in Java (`W/listener/TenantProvisioningHook.java:60-71`) and the labels are a table in the UI (`UI/components/SecurityEditor/SystemPermissionChecklist.tsx:28-185`). | yes: a new collection route | Rule 1: catalog entries instead of enums; a module adds its permissions with its package, and the editor needs no release for them |
| C2 | **A system grant is its row.** `granted` is dropped; revoking deletes the row. Phase 1's `granted: false` rows are deleted. | yes: the admin API's attribute | One way to say "not held"; a config tree lists what a profile holds. `/api/me` is unchanged (C4) |
| C3 | **`/api/me` reports the access model for every collection.** `objectPermissions` has an entry for every served collection; `fieldPermissions` lists the fields of readable collections whose visibility is not `VISIBLE`. Today they list the stored rows only (`W/controller/UserPermissionsController.java:114-148`), and the client reads a missing collection as all-allowed (spec p1/06 R27) while the server denies it (R9), so buttons show that then answer `403`. | yes: more entries; an entry for a granted collection or field is the same as today | What `/api/me` says matches what the request path enforces (inventory note of `core.identity-data.me`). Q1 |
| C4 | **`systemPermissions` has one entry per grantable catalog entry** (true when held) plus `MANAGE_TENANTS`, instead of one per stored row. A built-in profile reports the same 16 entries as today; a custom profile reports every entry, not only its rows. | yes: more `false` entries for a custom profile | R12 ("a refused permission is present and false") for every profile. Q1 |
| C5 | **Built-in profiles are the core package's, enforced by core.** An API write to a built-in profile's name or description, its delete, and any API write of its system grants answer `403 FORBIDDEN`. Its object and field grants stay editable, and so does a system grant of a permission a module's package owns (amended by kn-dev spec p6/02 C4, Craig 2026-12-13: a module's permission is held by no profile until an admin grants it, so the System Administrator must be able to take it). Today only the UI holds back (R13); the API accepts the write. | yes: `403` where today's API answers `200` | A tenant cannot strip System Administrator and lock itself out; package upgrades keep built-in profiles current (no `KEEP_MODIFIED`); module packages can grant their permissions to built-in profiles. Q2 |
| C6 | **Copy is the editor's**: create the profile, then copy its grants as rows. Today's UI posts `/api/profiles/{id}/clone`, which no controller serves (`UI/pages/ProfilesPage/ProfilesPage.tsx:100-105`). | yes: copying works | Today's job (vary a built-in profile) with no new endpoint |
| C7 | **What `VIEW_ALL_DATA` and `MODIFY_ALL_DATA` grant is data**: their catalog entries' `dataActions`, applied to data collections. System collections keep their `readPermission` / `writePermission` lists (spec p1/08 Q9), which already name the override permissions where today's gateway admits them. | no: the same decisions as today | Rule 1: no permission name in the access model's code; a module's permission can grant data actions the same way |
| C8 | **The grant collections have the profile gate.** Writes need `MANAGE_USERS` or `MODIFY_ALL_DATA`; reads `VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS`. Today grant writes need `MODIFY_ALL_DATA` or an object grant on the grant collection, reads `VIEW_ALL_DATA` or a grant (R9 applied to them). | yes: a `MANAGE_USERS` holder without `MODIFY_ALL_DATA` may now write grants | One gate for a profile and its grants: the editor saves both. No built-in profile holds `MANAGE_USERS` without `MODIFY_ALL_DATA` |
| C9 | **A field grant names its field only.** Today's rows also carry `collectionId` (`SYS/PermissionSystemCollections.java:72-74`). | yes: the admin API's attribute | The field determines its collection; two values could disagree |
| C10 | **Grants go with their collection or field**: the parent's delete step deletes them through the pipeline, with history and `ConfigChanged`. Today the rows have no foreign key to their collection or field and stay as orphans. | no: orphans never showed in `/api/me` (its query joins them) | No dangling grant; the config tree has none to export |
| C11 | **`MASKED` is refused** (`400 enum`) until masking (`later`, spec p2 Q1). Today it is accepted and compiled to a deny of unmask. | yes | Masking is not in Phase 2; 3 masked fields in 1 tenant in prod |
| C12 | **Grants are config.** Each write is versioned, has history and revert, and broadcasts `ConfigChanged` through the outbox; registries and slice 14's compiled set change in their handlers. Today the writing pod pushes policies to Cerbos (`W/listener/ProfilePermissionSyncHook.java:63-83`), and a pod without the admin password skipped it (spike b §9). | no | Rules 3 and 8 |
| C13 | **Natural keys and schemas.** Profiles by name; grants by (profile, permission / collection / field); the catalog by name. A JSON Schema per type in kn-protocol. | no (until slices 20 and 31) | Spec p2 → Tenant config as code; Q2 |
| C14 | **A system grant names a grantable catalog entry.** Unknown names and `platformOnly` ones answer `400 VALIDATION_FAILED`. Today any string is stored. | yes: `400` where today stores | A grant of a name nothing checks is noise; `MANAGE_TENANTS` stays the platform's (spec p1/06 C10) |
| C15 | **`isSystem` is system-maintained**: only a package sets it; the API answers `400 systemMaintained` for another value. Today's hook defaults it and the API may set it (`HOOKS/ProfileLifecycleHook.java:39-43`). | yes | A tenant cannot make its own profile undeletable or unmake a built-in one |
| C16 | **Enforcement lands with slices 14 and 24.** This slice stores grants and reports them; object grants are enforced by 14, in the same pin (spec p2 design call 2), field visibilities by 24. | no: no pin holds 04 without 14 | Spec p2 order: grants before the compiler |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `POST /api/profiles/{id}/clone` | No controller serves it; copy is the editor's (C6) | `UI/pages/ProfilesPage/ProfilesPage.tsx:100-105`; no `clone` mapping in `kelta-worker` |
| Custom authorization rules (`profile_custom_rules`) | `later` (`core.authz.custom-rules`): 0 rules and 0 requests. The spike found today's generator compiled deny rules as allows and let rules leak across collections until kelta#2124 (spike b §7.1–7.3) | `core.authz.custom-rules`; `spikes/b-cedar/RESULT.md` §7, §9 |
| The `profile-templates` catalog | Built-in profiles ship in core's package; a tenant's own templates are bundles (spec p2 → Cut or merged, slice 36) | `core.authz.permission-catalog` notes |
| The permission tester (`POST /api/admin/authorization/test`) | 0 requests; the simulator is Phase 8 (spec p2 Q5) | `core.authz.permission-tester` |
| `MASKED` visibility | `later` (spec p2 Q1); C11 | `core.authz.data-masking` |
| Groups and a group's grants, record shares, delegated-admin scopes | `later` (spec p2 Q1); 14 reserves `Group` and a share relation | `core.authz.groups`, `core.authz.record-shares`, `core.authz.delegated-admin` |
| The worker's per-profile `/api/me` cache | `/api/me` is computed per request from the grants and the registries (→ `/api/me/permissions`) | `W/cache/WorkerCacheManager.java:210-230` |
| The Cerbos policy sync coalescer and push | Embedded Cedar (14) rebuilds on `ConfigChanged`; nothing to push (C12) | `W/listener/ProfilePermissionSyncHook.java` |
| The UI's hard-coded permission table | The catalog (C1) | `UI/components/SecurityEditor/SystemPermissionChecklist.tsx:28-185` |
| `MODIFY_FIELD` | A schema-migration step type, not a permission (inventory finding) | `core.authz.permission-catalog` notes |

## 5. Open questions

Product calls for Craig, each with a recommendation. The design calls are made above.

- **Q1. `/api/me/permissions` reports every collection and every grantable permission (C3,
  C4).** Its shape stays; its content grows: an entry for every served collection (today only
  those with a grant row) and every grantable permission (today only the profile's rows). An entry
  today's Kelta reports keeps its value.
  *Recommendation:* yes. Today a client reads a missing collection as all-allowed while the server
  denies it; with every collection present, the UI shows what the request path enforces, and no
  client needs today's permissive default.
  **Decided (Craig, 2026-11-02): yes.**
- **Q2. Built-in profiles stay fixed (C5).** A tenant cannot rename, edit, delete or change the
  system permissions of the seven built-in profiles; it copies one and edits the copy. Object and
  field grants on built-in profiles stay editable (the wizard gives them). *Recommendation:* yes:
  it is today's UI rule, now enforced by the server, and it keeps every tenant's System
  Administrator able to administer the tenant.
  **Decided (Craig, 2026-11-02): yes.**

## 6. Test map

Kelta Next suite `acceptance/authz/` is new (kn-dev; README there). Its cases skip with "runs
when p2/04 lands" until the stack has the slice (→ kn/authz README: `KN_PHASE` 2, and `KN_SLICES`
unset or listing `p2/04`). Every case, the kn/ui cases included, takes
`forSlice('p2/04')` (tag `@p2-04`, kelta-io/kn-acceptance#49): defined at every phase, counted in
the Phase 1 gate list and out of its gate by rule, with no exclusion (spec p1/12 §9 →
Later-phase cases by rule). The Phase 1 wizard cases (`acceptance/ui/tests/admin/collection-wizard.spec.ts`) pass through
the Authorization step when it is shown (`CollectionWizardPage.nextToReview`). Compatibility with today's Kelta was dropped (Craig, 2026-11-02): no case is `@contract`.

| Rule | Test | Where |
|---|---|---|
| R1 | `acceptance/authz/tests/profiles.spec.ts › a profile admin creates, renames and deletes a custom profile`; `› profile names are unique in a tenant` | Kelta Next suite |
| R2 | `acceptance/authz/tests/profiles.spec.ts › the seven built-in profiles hold their core grants` | Kelta Next suite |
| R3 | `acceptance/authz/tests/system-grants.spec.ts › a custom profile is granted and revoked a permission`; `› a permission is granted once per profile`; `› a grant's profile and permission are immutable` | Kelta Next suite |
| R4 | `acceptance/authz/tests/object-grants.spec.ts › a profile is granted access to a collection`; `› one object grant per profile and collection` | Kelta Next suite |
| R5 | `acceptance/authz/tests/field-grants.spec.ts › a profile hides one field and makes another read-only`; `› one field grant per profile and field` | Kelta Next suite |
| R6 | `acceptance/authz/tests/profiles.spec.ts › deleting a profile deletes its grants` | Kelta Next suite |
| R7 | `acceptance/authz/tests/profiles.spec.ts › a profile its users hold cannot be deleted` | Kelta Next suite |
| R8 | `acceptance/authz/tests/profiles.spec.ts › a caller without MANAGE_USERS or MODIFY_ALL_DATA cannot write profiles`; `acceptance/authz/tests/me-permissions.spec.ts › an object grant on a system collection adds to its permission lists` | Kelta Next suite |
| R9 | `acceptance/authz/tests/me-permissions.spec.ts › objectPermissions lists every collection with the profile's access`; `› VIEW_ALL_DATA reads and MODIFY_ALL_DATA writes every data collection`; `› a new collection is closed to a custom profile until it is granted`; the access model's unit tests (`core_authz::access` tests: every step, in order) | Kelta Next suite; kn-core unit |
| R10 | `acceptance/authz/tests/me-permissions.spec.ts › fieldPermissions lists the restricted fields of readable collections`; enforcement: slice 24's `acceptance/authz/` cases | Kelta Next suite |
| R11 | `acceptance/authz/tests/me-permissions.spec.ts › objectPermissions lists every collection with the profile's access`; `› fieldPermissions lists the restricted fields of readable collections`; `› a grant change reaches /api/me` | Kelta Next suite |
| R12 | `acceptance/authz/tests/me-permissions.spec.ts › systemPermissions lists every grantable permission`; spec p1/06's `acceptance/api/tests/me.spec.ts › a member's permissions are its profile's` (unchanged) | Kelta Next suite |
| R13 | `acceptance/authz/tests/profiles.spec.ts › a built-in profile cannot be renamed, edited or deleted`; `acceptance/authz/tests/system-grants.spec.ts › a built-in profile's system grants are fixed`; `acceptance/ui/tests/admin/profiles.spec.ts › a built-in profile is read-only except its object and field permissions` | Kelta Next suite |
| R14 | `acceptance/authz/tests/object-grants.spec.ts › a built-in profile takes object grants` | Kelta Next suite |
| R15 | `acceptance/ui/tests/admin/profiles.spec.ts › the collection wizard grants the chosen profiles access`; kn-shell `src/core/wizard/steps.test.tsx` (the step's grants from its rows) | Kelta Next suite; kn-shell unit |
| R16 | `acceptance/ui/tests/admin/profiles.spec.ts › an admin creates a profile and grants it a system permission`; `› an admin sets a profile's object permissions`; `› an admin hides a field for a profile`; kn-shell editor tests (Save writes only the changed rows, in order, and stops at the first error) | Kelta Next suite; kn-shell unit |
| R17 | `acceptance/authz/tests/permission-catalog.spec.ts › the catalog lists core's permissions` | Kelta Next suite |
| R18 | `acceptance/authz/tests/profiles.spec.ts › every caller reads profiles` | Kelta Next suite |
| C1 | `acceptance/authz/tests/permission-catalog.spec.ts › the catalog lists core's permissions`; `› MANAGE_TENANTS is platform-only`; `› the catalog is read-only`; `› every caller reads the catalog`; kn-core `core_model::registry` tests (check 10 reads `permissions` records; a grant record naming an unknown or platform-only permission is refused) | Kelta Next suite; kn-core unit |
| C2 | `acceptance/authz/tests/system-grants.spec.ts › a custom profile is granted and revoked a permission` (no `granted`); `acceptance/platform/provisioning.sh › profile grants are installed as held rows` (from p2/04: held rows only, no `granted` column, no `MANAGE_TENANTS` row; Phase 1's case keeps its name); kn-core migration test (the `granted = false` rows are gone) | Kelta Next suite; kn-core integration |
| C3 | `acceptance/authz/tests/me-permissions.spec.ts › objectPermissions lists every collection with the profile's access`; `› a read-only collection is never writable`; `› fieldPermissions lists the restricted fields of readable collections` | Kelta Next suite |
| C4 | `acceptance/authz/tests/me-permissions.spec.ts › systemPermissions lists every grantable permission` | Kelta Next suite |
| C5 | `acceptance/authz/tests/profiles.spec.ts › a built-in profile cannot be renamed, edited or deleted`; `acceptance/authz/tests/system-grants.spec.ts › a built-in profile's system grants are fixed`; `acceptance/authz/tests/object-grants.spec.ts › a built-in profile takes object grants`; `acceptance/api/tests/system-collections.spec.ts › profile-system-permissions is read-only` (Phase 1 only from now) | Kelta Next suite |
| C6 | `acceptance/ui/tests/admin/profiles.spec.ts › an admin copies a profile` | Kelta Next suite |
| C7 | `acceptance/authz/tests/me-permissions.spec.ts › VIEW_ALL_DATA reads and MODIFY_ALL_DATA writes every data collection`; `› a system collection's access follows its permission lists`; `core_authz::access` unit tests (no permission name in the model: a catalog entry with other `dataActions` grants them) | Kelta Next suite; kn-core unit |
| C8 | `acceptance/authz/tests/system-grants.spec.ts › grants are written by profile admins and read by data admins` | Kelta Next suite |
| C9 | `acceptance/authz/tests/field-grants.spec.ts › a profile hides one field and makes another read-only` (no `collectionId`) | Kelta Next suite |
| C10 | `acceptance/authz/tests/object-grants.spec.ts › object grants go with their collection`; `acceptance/authz/tests/field-grants.spec.ts › field grants go with their field` | Kelta Next suite |
| C11 | `acceptance/authz/tests/field-grants.spec.ts › visibility is VISIBLE, READ_ONLY or HIDDEN` | Kelta Next suite |
| C12 | `acceptance/authz/tests/me-permissions.spec.ts › a grant change reaches /api/me`; kn-core integration test (a grant write enqueues its `ConfigChanged` and a version) | Kelta Next suite; kn-core integration |
| C13 | kn-core unit tests (each type's natural key renders as in the Grants table); kn-protocol `npm run check` (each schema's `examples`); the round trip with slice 31 | kn-core unit; kn-protocol |
| C14 | `acceptance/authz/tests/system-grants.spec.ts › a grant names a catalog permission`; `› MANAGE_TENANTS is never granted to a profile` | Kelta Next suite |
| C15 | `acceptance/authz/tests/profiles.spec.ts › isSystem is set only by packages` | Kelta Next suite |
| C16 | slice 14's `acceptance/authz/` cases and its property test (Cedar equals the access model) | slice 14 |

## 7. Contracts touched

kn-protocol (its own PR, rule 9; kelta-io/kn-protocol#22, merged with this spec):

- `schemas/authz/permission.v1.schema.json` (new): one `permissions` record; `examples` are the 16
  core entries.
- `schemas/authz/profile.v1.schema.json`, `profile-system-permission.v1`,
  `profile-object-permission.v1`, `profile-field-permission.v1` (new): the attributes of each
  record; the descriptions give the natural keys and the built-in rule. `examples` are core's
  built-in profiles and a grant of each kind.
- `schemas/core/me-permissions.v1.schema.json` and `openapi/core/me.yaml`: the Phase 2 meaning of
  the three maps (C3, C4), as spec p2/40's `principal-permissions` resource.
- `packages/protocol/src/index.ts`: `Permission`, `Profile`, `ProfileSystemPermission`,
  `ProfileObjectPermission`, `ProfileFieldPermission` for the shell.
- `README.md` Contents.

At build: kn-core regenerates `schemas/metadata/package.v1.schema.json` (its `examples` are core's
package files, now with the catalog and without `granted`), and `errors.yaml`'s `FORBIDDEN`,
`VALIDATION_FAILED` and `REFERENCED_RECORD` descriptions gain this slice's details. No new error
code.

## 8. Docs to update

- kn-core: `CLAUDE.md` (crate map: the access model in `core-authz`, the built-in guard and the
  grant validator), `docs/system-collections.md` (the catalog, the grant collections, the gates),
  `docs/metadata-package.md` (check 10 reads `permissions`), `docs/schema.md` (the tables).
- kn-shell: `CLAUDE.md` (the profile pages, the wizard's step).
- kn-dev, with this spec: `specs/p2/README.md` row 04 (`Spec` column); the inventory rows'
  notes. At build: this status line; the rows' `status` with slice 14, since they turn green when
  the grants are enforced; a line in spec p1/06 C17 and C25 and spec p1/08 Q9 pointing here.
- kn-dev: `acceptance/authz/README.md` (new), `README.md` (the suite), `acceptance/api/README.md` (the
  Phase 1 case now Phase 1 only), `acceptance/ui/README.md`
  (the new file). Done with the tests.

## 9. As built

### Where it lives

- kn-core: the catalog and grant collections in `metadata/system/collections/`, the records in
  `metadata/system/records/` (16 `permissions` entries, the built-in profiles and their system
  grants), migration `0010_profiles_permissions.sql`, the access model in
  `crates/core-authz/src/access.rs` and `profiles.rs` (the built-in guard, the grant validator, the
  delete steps), `/api/me/permissions` as spec p2/40's `principal-permissions` resource, and the
  setup routes `core.profiles`, `core.profiles.new`, `core.profiles.detail` in the `ui-routes` seed.
- kn-shell: the setup bundle's `core.profile-editor` (`mfe/setup/src/core/profiles/`) and the
  collection wizard's Authorization step.
- kn-protocol: `schemas/authz/*`, the `principal-permissions` resource, and `permissionName`'s
  `x-kn-ref` in the package and config type schemas.

The design calls are in §1 → Implementation notes.

### Acceptance run (2026-11-02)

A local test stack (`compose.yaml` + `compose/overlays/test.yaml`) under its own project name and ports,
with `kn` built from kn-dev #170 (kn-core `v0.25.2`, kn-identity `v0.5.5`) and the shell at
`v0.4.0`. Tenant A's admin was a tenant admin only (`identity-first-access.sh` with
`TENANT_SLUG`); `identity.direct-login.enabled` was on and the stack origin added
(`scripts/stack-origin.sh`). `KN_PHASE=2`, `KN_SLICES` naming p2/04.

| Suite | Result |
|---|---|
| `acceptance/authz/` | 37 passed |
| `acceptance/ui/tests/admin/profiles.spec.ts` | 7 passed |
| `acceptance/ui/tests/admin/collection-wizard.spec.ts` | 7 passed (through the Authorization step) |
| `acceptance/metadata-contract/` (with p2/08) | 36 passed, 11 skipped (no member token) |
| `acceptance/api/tests/me.spec.ts`, `system-collections.spec.ts` | 7 passed, 7 skipped (Phase 1 only) |
| `acceptance/platform/provisioning.sh` | 6 passed, 1 skipped (`ALLOW_MUTATION` unset) |

Two test fixes from the run: `profiles.spec.ts`'s `grantsOf` reads a grant's `profileId`,
`collectionId` and `fieldId` from its relationships (spec p2/40), and the New profile form is
found by the generic record form's field label.

### What is left

- The grants are not enforced yet: slice p2/14 (object), p2/24 (field). The inventory rows turn
  green with them.
- The New profile page is the generic `kn.record-form`, which today shows the audit fields
  (`createdAt`, `createdBy`, …) as inputs: a kn-shell form issue for every `kn.record-form` page,
  not this slice's.


A regular profile’s object grant may include the optional `ownerCustodian` flag for an `ALL` owner-scoped user collection. It does not add CRUD actions or override organization scope. Its admission and authorization are defined in [p2/25](25-owner-scope-caller-guest.md#collection-level-custody).
