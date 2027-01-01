# P4.08 — Module UI: pinned bundles served same-origin, module components in the catalog, the module UI SDK

> **Superseded in part by [p4/16](16-retire-module-code-ui.md)** (2026-11-27): module code UI is
> retired. C13 (catalog views and their namespace), C18 and C24 stand; every other change is
> withdrawn.
>
> **Status:** ✅ Built (kn-protocol kelta-io/kn-protocol#201 and #204; kn-sdk-web
> kelta-io/kn-sdk-web#75, #76, #77 and #78; kn-shell kelta-io/kn-shell#108 and #109; kn-core
> kelta-io/kn-core#242; kn-dev `scripts/distribution.py` module surface check, 2026-11-13). Nothing is
> released or pinned in `kn` or `distribution.yaml`, and the black-box cases of §6 have not run: they
> need those pins and a Phase 4 test stack. Spec reviewed: Craig, 2026-11-11: "Auto-approve
> everything"; drafted 2026-11-11.
> Security slice: the spec gets the reviewer bot, and its answers are in §9. Code PRs touch
> security paths: kn-shell `src/boot/**` (the loader's module refs), `index.html` (the import
> map's scope), `package.json` and `pnpm-lock.yaml` (the two packages become git dependencies),
> and, new to rule 10 here (§8), `src/pages/viewBlocks.ts`, `src/router/recordActions.tsx` and
> `src/views/moduleBlocks.tsx` (key-to-ref resolution); kn-sdk-web `packages/mfe-vite/**` and
> `packages/shell-api/**` (moved from kn-shell; new rule 10 paths and CODEOWNERS lines) and every
> `package.json`; kn-core `crates/core-modules/` (the file route and its index, the `ui`
> contributor, the package name and host-row rules), `crates/core-authz/` (the safe-mode
> manifest's empty member, the tenant-prefix admissions) and, new to rule 10 here,
> `crates/core-api/src/ui_manifest.rs` (the `moduleBundles` builder, C1 (b)). They merge on green
> under rule 10's Phase 4 exception, and each PR body names the security paths it touches.
> **Repos:** kn-shell, kn-sdk-web, kn-core, kn-protocol, kn-dev (`acceptance/modules/`,
> `scripts/distribution.py`) · **Extractor session:** the p4/08 extractor session, 2026-11-11
> (started by the Phase 4 planner session) · **Implementer session:** the p4/08 implementer session, 2026-11-12 to 2026-11-13
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).
>
> **Amended by p5/17** (kn-dev spec p5/17 C20–C22): a native, platform-tier **distribution**
> version may carry a UI bundle; its package content reaches every tenant, and the bundle is
> listed in every tenant's `moduleBundles` with no install row (`ModuleBundles::installed`).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`, `PS/` =
`kelta-web/packages/plugin-sdk/src/`. Short names: `MC` = `W/controller/ModuleController.java`,
`UB` = `W/module/ExternalModuleUiBundles.java`, `PL` = `W/module/ExternalModulePlanner.java`, `ES` =
`W/module/ExternalModuleService.java`, `PC` = `UI/context/PluginContext.tsx`, `MB` =
`UI/services/moduleUiBundles.ts`. "Spec p1/NN" to "p4/NN" are other slices, and their terms are
used as defined there: the setup bundle, the loader, the bundle map, facades, the import map and
`{scriptHashes}` (spec p2/09a); descriptors, the props dialect, placements and the component
catalog (spec p2/09, p2/29, p2/41); module versions, the two stores, `ModuleBlobs` and the labelled
platform reads (spec p4/01); installs, the plan, consent, `moduleWrite`, contributors, status and
`MODULE_HOST` (spec p4/03). The README's design calls 1, 8 and 9 and its Decisions Q1 and Q2
apply.

## 1. Scope

Inventory rows: `core.modules.ui-bundles`, `sdk.plugin-sdk`.

Today a module ships one JavaScript file. The platform fetches it, checks it against the
manifest's `sha256` and stores it in object storage. It serves it from the platform's origin at
`/api/modules/{id}/ui-bundle.js`. At sign-in the admin UI loads every installed module's file, and
each file registers page components and field renderers into a global registry. The code runs with
the admin's session; the pinned hash is the whole trust model (`MC:479-484`, `UB:16-22`). Any module
installed by URL runs this way.

Kelta Next keeps the job and gives it one shape:

- **Trust is registration.** A module UI runs same-origin only when its version is in the platform
  registry: the platform operator registered it, or the distribution seeds it (Q1). A version a
  tenant admin fetched by URL never runs on the app origin. Slice 14 renders that UI in a sandboxed
  iframe. This slice leaves the seam: no route, manifest member or loader path here can carry a
  tenant version's bytes to the app origin.
- **A module UI is an ES-module bundle** in spec p2/09a's format (`ui-bundle-manifest.v1`), pinned
  by spec p4/01's fetch. kn-core serves it immutable at `/ui/modules/{moduleId}/{uiSha256}/` from
  the registry's blobs.
- **The shell learns a tenant's module bundles from `GET /api/ui/manifest`.** A new member,
  `moduleBundles`, lists the installed registered modules whose UI may run. The shell's loader
  loads a module's files by hash only when a view first renders one of its components. The static
  import map gains one scope, `/ui/modules/`, which maps the shared specifiers a module may import
  to their facades.
- **Module components are catalog entries.** A module's package ships `components` records
  (`component.v1` descriptors), so they join the tenant's component catalog. Views, slot
  assignments and record details place them by key, as they place first-party blocks.
- **The module UI SDK.** `@kn/shell-api` (with `registerComponent`) and `@kn/mfe-vite` (with
  `knModule` and `packModule`) move from kn-shell to kn-sdk-web. They are released with its tags,
  so a module author builds against them. A versioned module surface in kn-protocol says what a
  module may import from the shell.

This slice builds:

1. **The file route** `GET|HEAD /ui/modules/{moduleId}/{uiSha256}/{file}` in kn-core (C3–C6), and
   its edge route `core.ui.modules`.
2. **The manifest member** `moduleBundles` and its `manifest.changed` feed (C7, C8).
3. **The loader's module refs**, key resolution and per-node failure in kn-shell (C9, C10), and the
   import map scope with its module facades (C11).
4. **The module surface** `ui/module-surface.json` in kn-protocol, vendored by kn-shell, kn-core and
   kn-sdk-web, with a skew check (C12).
5. **The package and catalog rules**: `moduleWrite` on `components`, `ui-views`, `ui-routes`,
   `ui-slot-assignments` and `ui-messages`, the module namespace for their names and paths, the
   descriptor rules, the `ui` contributor's plan checks, the breaking-change rule on upgrade, and
   host rows that are never left to the tenant (C13–C18).
6. **The SDK move** and its new parts: `registerComponent`, `knModule`, `packModule` (C19–C23).
7. **Reserved module ids** `kn`, `core`, `shell`, `tenant` and `label` (C24), and a cache setting
   (C25).
8. **Tests** (§6): `acceptance/modules/tests/module-ui.spec.ts`, its browser cases, and the unit
   tests of each repo.

It moves no gate suite. Its black-box cases are `forSlice('p4/08')`, which the Phase 4 gate runs
(slice 15).

### Terms

| Term | Meaning |
|---|---|
| registered version | A row of the platform registry (spec p4/01 C15: `module_version`, `source: platform`), registered by the operator or seeded. |
| tenant version | A row of a tenant's own store (`tenant_module_version`, `source: tenant`), fetched by a tenant admin. |
| module bundle | A version's UI: its `ui-manifest.json` and the assets it pins (spec p4/01 C6). |
| `uiSha256` | The lowercase hex SHA-256 of the bundle's `ui-manifest.json` (spec p4/01 Annex C). |
| module ref | One entry of the manifest's `moduleBundles`: where a module bundle is and its pin (Annex C). |
| module surface | The specifiers and names a module bundle may import from the shell, with a contract version per specifier (C12, Annex A). |
| module facade | A shell asset that re-exports one specifier's module surface (C11). |
| module component | A `components` row a module's package writes, with key `<moduleId>.<name>`, and the bundle expose of the same key. |

### Not in this slice

- **Isolated module UI** (slice 14): a tenant version's UI in a sandboxed iframe behind a message
  bridge. Until then, its `ui` stays the install blocker `MODULE_CAPABILITY_UNSUPPORTED` at `/ui`
  (spec p4/03 C10).
- **The modules pages** (slice 09): the registry, the install plan and the consent dialog, which
  show this slice's `ui` consent entry.
- **A module's routes and their streams** (slice 06). A module's UI calls the public API as the
  signed-in user through `@kn/sdk`. It calls a module route only once slice 06 builds them.
- **A UI for a `platform`- or `system`-tier module.** Such a version is never a tenant install (spec
  p4/03 C2), so its `ui` reaches no tenant's manifest in Phase 4. The file route serves it like any
  registered version, and nothing loads it.
- **Precompressed or object-storage-backed files** (Phase 5, design call 8).
- **Registry publication of the SDK packages** (npm or another registry): the marketplace's
  (Phase 8, README → Not in Phase 4). Phase 4's module authors are in the org (kn-billing, the stub
  module) and install by git (C23).

### Assumptions

- Spec p4/03 is built first or alongside. The `ui` contributor and the `moduleWrite` rows are its
  extension points, and the black-box cases install modules through its routes.
- Browsers with import map `scopes` and `modulepreload` (every browser the shell supports, spec
  p1/11). The gate runs Chromium.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A module UI is fetched once, checked against its pinned `sha256`, stored by the platform and served from the platform's origin. It is never proxied live from the module. | `UB:16-22`, `:59-71`; `MC:479-501`; spec p4/01 R8 |
| R2 | A changed bundle comes only with an upgrade, and the upgrade plan shows that the bundle changed. | `UB:20-22`; `PL:252-260`; spec p4/03 C25 (`ui` widening) |
| R3 | Only an install that may run has its UI loaded. An inactive module's bundle is not offered. | `MC:489-491` (`callable`) |
| R4 | A module UI that fails never takes the app down. The failure is reported, and the rest works. | `PC:444-446` |
| R5 | Module bundles load only once a session exists. UI bootstrap never makes an unauthenticated call that loops sign-in. | `PC:421-430`; CLAUDE.md pitfalls |
| R6 | A module's components render inside the host's pages. | `PS/registry/ComponentRegistry.ts:48`; `PC:438-441` |
| R7 | A module author gets the host's types and a registration call from an SDK package. | `PS/index.ts:1-20` |
| R8 | A trusted module's UI runs same-origin, with the signed-in user's session. | `MC:479-484`; `UB:16-18` |
| R9 | An admin sees which components exist and which module provides each. | spec p2/09 R6 |
| R10 | Uninstall removes the module's UI from the tenant. | `ES:224` |
| R11 | A bundle file whose bytes differ from its pin never runs. | `PL:230-249`; spec p2/09a D7 |
| R12 | A module ships pages of its own, which a person reaches from the app's navigation. | `PC:438-441` (page components); `PS/registry/ComponentRegistry.ts:48` |

## 3. Deliberate changes

### The trust seam

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Same-origin is for registered versions only** (Q1). The trust decision is one fact: the installed version is a row of the platform registry (`tenant_module.module_version_id` is set, spec p4/03 C1). Three parts enforce it, each on its own. (a) The file route (C3) reads only the registry store. A tenant version's UI has no URL on the app origin. (b) The manifest's `moduleBundles` (C7) is built only from installs whose `module_version_id` is set. (c) The loader (C9) accepts a module ref only under `/ui/modules/`, and only from the manifest. The `ui` contributor (spec p4/03 C10) lifts `MODULE_CAPABILITY_UNSUPPORTED` at `/ui` only for a registered version. A tenant version keeps the blocker until slice 14 (X1). | yes | Same-origin code acts as whoever opens the page, in more than one tenant (C2). Only code the operator vouched for may do that. A tenant version's code may be anyone's. Serving it on the app origin at any path would let an injection anywhere on that origin run it, because the shell's CSP is `script-src 'self'`. |
| C2 | **Registration is platform-wide trust.** A registered module's UI runs on the one app origin that every tenant shares, so it can do what the signed-in person can do anywhere that origin reaches: read and write through the API in the installing tenant; read the session of every other workspace that person is signed in to in this browser (the shell keeps each workspace's tokens in `localStorage` under its slug, kn-shell `src/auth/keys.ts`) and refresh it through the issuer (the shell's `connect-src` admits the issuer origin); and, when a platform admin opens the page, call `/api/admin/**` with that admin's session, registering more versions included. The module surface (C12) and the `@kn/shell-api` subpaths (C20) are a compatibility contract and an API shape. Neither is a boundary. So the operator's registration of a version with a `ui` is the trust decision for every tenant and every person, and the installing admin's consent is a choice among versions the operator already trusts. The install plan says so: `consent.ui` is `{sha256, runs: "same-origin", components, disclosure}` (spec p4/03 Annex B, `components` and `disclosure` added). `components` lists each component's key, display name and placements, and `disclosure` is "This module's screens run inside Kelta with the full access of whoever opens them, in every workspace that person is signed in to, platform administration included." Spec p4/01's registration (C18) carries the same sentence in its answer's `meta.disclosure` for a version with a `ui`, and slice 09 shows both. No grant bound applies to the UI, because the UI never holds the principal's token: it runs as the person. | yes | The operator and the admin each decide knowing what the code can do. A boundary that pretends to contain same-origin code would be false comfort. Slice 14 is where code the operator did not vouch for runs, behind a real boundary. |

### Serving

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **The file route.** kn-core answers `GET` and `HEAD` `/ui/modules/{moduleId}/{uiSha256}/{file}` (Annex B). `{file}` is `ui-manifest.json` or an asset path that manifest lists (`assets/<name>.js`). The route looks the pair `(moduleId, uiSha256)` up in the UI file index (C6), which holds registry versions only, withdrawn ones included (a withdrawn version keeps serving its installs, spec p4/03 C26). An asset resolves through the stored UI manifest's own `files`: the SRI digest there names the blob. Anything else is `404`: an unknown module or digest, a tenant version's digest, a path the manifest does not list, or `index.html`. The edge answers a method other than `GET` and `HEAD` with `405` (spec p1/10). A store that fails answers `503` with `Cache-Control: no-store` and `Retry-After`, never `404`. The answer is a file, not a JSON:API document (CLAUDE.md rule 2: static UI files are files). | yes | R1. The URL names the bytes, so a new bundle is a new URL (R2). One lookup path, and only the registry's blobs are reachable. An outage that answered `404` would read as "this module has no UI". |
| C4 | **Headers.** The content type comes from a closed table, never from the fetched header (spec p4/01 C13): `ui-manifest.json` is `application/json`; `.js` is `text/javascript; charset=utf-8`. Both files are `Cache-Control: public, max-age=31536000, immutable`: the path holds the manifest's digest, and the manifest pins each asset. `ETag` is `"<the file's sha256 hex>"`, and a matching `If-None-Match` answers `304`. No `Content-Encoding`. A `404` is `Cache-Control: no-store`. The edge route's profile is `cacheable` (`nosniff`, `default-src 'none'`, `frame-ancestors 'none'`, no `Cache-Control` override). | yes | Today's file is `no-cache` under one URL (`MC:494-499`), so every load revalidates. A content-addressed URL caches for good. `nosniff` and a `text/javascript` type mean a browser that opens the file shows text and runs nothing. |
| C5 | **Public and tenantless,** like the setup bundle (spec p2/09a D2). The edge route `core.ui.modules`: base `root`, `tenant: false`, path `/ui/modules/**`, `GET` and `HEAD`, target `kn-core`, auth `public`, profile `cacheable`. It is a row of core's package (`routes.json`). `ui` is a tenantless literal (spec p1/11), so the path never resolves a tenant. | yes | An ES-module fetch carries no token. The files are static code with no data, the same for every tenant. A registered version is code the operator vouches for, and a module's UI must hold no secret, as its manifest holds none (spec p4/01 R7). A browser loads a module's files only when its tenant's manifest lists it (C7). |
| C6 | **The UI file index and a bytes cache.** Each kn-core process keeps an index of every registry version with a `ui`: `(moduleId, uiSha256)` to its file table (each listed path, its digest and its type) and its parsed `exposes`. A startup task (`module ui index`, readiness waits for it) loads it in one labelled platform read `module-ui-read`, bounded by `modules.registry.max-versions`. After that it changes only in the `ConfigChanged` handler of `kn.config.module-versions.changed` (spec p4/01 C20; rule 3), which reloads it. So a request never reads the database to learn that a file does not exist, and a deleted version stops serving on every pod at that event. Blob bytes come through `ModuleBlobs` into a process cache keyed by digest, bounded by `modules.ui.cache-bytes` (C25; least recently used out first). Concurrent misses of one digest share one read. The cached bytes are content-addressed and cannot be stale. With the cache at `0`, a hit still reads one blob; a miss still reads nothing. | no | Every browser of every tenant that installs a module asks for the same few files, and anyone can ask for any path without a session. An index from the registry's own feed keeps unknown paths and repeated hits off Postgres, which holds the blobs (design call 8). No new database index is needed: the reload reads the whole registry. |

### The manifest

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C7 | **`moduleBundles`** (`GET /api/ui/manifest`, spec p2/09a; Annex C). A new to-many relationship to included `ui-module-bundles` resources, ordered by `moduleId`. One resource per install of the tenant whose version is a registered version with a `ui`, and whose status is `active` or `pending` (spec p4/03 C21: like the wasm bindings, a UI needs nothing from the module's server). Its `id` is the install's id. Its attributes are `moduleId`, `version`, `manifest` (the path `/ui/modules/{moduleId}/{uiSha256}/ui-manifest.json`), `integrity` (the SRI form of `uiSha256`) and `exposes`: each key of the stored UI manifest with its `kind` and, for a `block`, its `contract`. A contract is what the view runtime checks a node against (`ViewComponentContract`, spec p2/29 R5): the tenant's `components` row's `version`, its `propsSchema` without author-only keywords as `props`, its slots' `name` and `multiple`, and its events' names. Core compiles it with the rule kn-shell's catalog uses for setup blocks (`blockContracts`), and kn-protocol's vectors keep the two in step. An `action` has `contract: null`. Install facts and the `components` rows are read in the request's `TenantTx`. Each install's `uiSha256` and `exposes` come from the UI file index (C6), keyed by its `module_version_id`, so the manifest reads no blob. Every caller with `API_ACCESS` gets the same list. The stamp (`version`, spec p2/33 R25) covers it. `GET /api/ui/safe/manifest` (spec p2/41 → Recovery) always answers it empty: safe mode runs no module code. | yes | R3, R5: the list comes from the read boot already makes (spec p1/11 boot step 6, no sign-in loop). R10: an uninstalled or disabled module leaves the list. The shell needs the pins before it can load anything (spec p2/09a D5: module bundles come from the server). |
| C8 | **`manifest.changed` on install changes.** Core sends the realtime frame (spec p2/33 R26) after each `kn.config.tenant-modules.changed.<tenantId>` (spec p4/03 C19: every apply, enable, disable, and every notice settle that changes `status`). `components` changes are watched already (spec p2/33 → As built). An open tab re-reads the manifest. A node whose module ref changed or left remounts and resolves again (C10). | yes | Rule 3 for the browser: one feed, so every tab sees an install, an upgrade or a disable without a reload. |

### Loading (kn-shell)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **One loader, two sources.** `src/boot/bundles.ts` keeps the build-time refs of first-party bundles as they are. It also takes module refs from the manifest, replaced at each re-read. A module ref is accepted only if it passes L1–L6 (Annex D). A refused ref is dropped and logged once, with no value from its body. It never reaches `fetch`. A module load follows spec p2/09a's steps: the manifest by `integrity` (and re-hashed), its schema, its `name` and `version`, its `shared` against the module surface (C12), a `modulepreload` with `integrity` for each file, then `import()`. The export must be the value `registerComponent` returned for that key and kind (C21). | yes (requests) | R1, R11: one tested path for every bundle, pinned from the server's answer down to every byte (spec p2/09a D7: "Phase 4 module bundles … have only the hash as their pin, and the same tested path serves both"). |
| C10 | **Key resolution, lazy and isolated.** A view node's type, a slot assignment's component or a record action key resolves in this order: (1) the shell's compiled table and registry (`kn.*`, `shell.*`); (2) first-party bundles, under spec p2/41's setup rules, unchanged; (3) a module ref, only for a key whose first segment is that ref's `moduleId`. A module key resolves to a registry entry made from the ref: its `contract` (so the runtime checks the node as it checks a compiled one), `bundle: null`, and a component that loads the module's code. Any view may hold a module key: app or setup, a route's, a slot's, or a record detail's actions (the module loader is given to every `ViewRuntime` and to the record-actions provider, not only to setup rows). A module's files load on the first render of a node that names one of its keys, never at boot and never on a page that places none. A failure is that node's alone: `view-node-<id>-module-unavailable` (`role="status"`, a Retry button `view-node-<id>-module-retry`), the siblings render, and the page never reloads by itself. Retry re-reads the manifest. If the node's ref is unchanged, Retry calls `location.reload()`, because a browser keeps a failed module fetch for the document's life; the reload fires `beforeunload`, so a page that guards unsaved edits (as the view builder does) asks first, and it is a person's click, never automatic. A key whose first segment is not a first-party owner (`kn`, `shell`, `core`, C24) and that no ref exposes renders the same status without Retry: the server validated the view (spec p2/29), so such a key names a module component whose install cannot run now (disabled or failed). (Amended 2026-11-13 by spec [p4/14](14-isolated-module-ui.md) C10: step (3) also takes the manifest's `isolatedModules` refs, whose keys render in a sandboxed frame.) | yes | R4, R6. A member who opens no page with a module component downloads no module code (spec p2/09a's rule). An automatic reload would heal nothing: a module bundle is immutable, and shell skew is healed by the shell's own chunk guard and the manifest re-read. A reload per failure would let one broken module put every page that places it into a loop. The rule for a key without a ref uses only what the shell has: the manifest and the view. |
| C11 | **The import map's module scope.** The one inline import map (spec p2/09a) gains `"scopes": {"/ui/modules/": {…}}`. The scope maps each module-surface specifier to its module facade (`/ui/shell/assets/shared-module-<name>-<hash>.js`). It maps every other specifier of the top-level `imports` to one refusal stub (`/ui/shell/assets/shared-module-refused-<hash>.js`), which throws when it is evaluated. So a module that imports a first-party-only specifier fails to link instead of reaching a first-party facade. A module facade exports exactly the surface's names (B15). The module facades are entries of the shell build outside the end-user graph, so B5's budget does not change. Their own size has the budget B16 (Annex F). Both kinds of facade re-export the same chunks, so the shell, its bundles and every module run on one React. The map stays static, inline and pinned by its CSP hash (B4, `{scriptHashes}`). | yes (HTML, assets) | Spec p2/09a D4 left "the public surface that third-party modules may import, with its own budget" to Phase 4. A scope keeps first-party facades exact (the end-user budget), gives modules a wider stable surface, and needs no second import map (spec p2/09a D3). |

### The module surface

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C12 | **`ui/module-surface.json`** in kn-protocol (schema `schemas/ui/module-surface.v1.schema.json`; initial content: Annex A). For each specifier a module may import from the shell, it holds a contract `version` (semver, from `1.0.0`) and its `exports`. kn-protocol's `npm run check` compares it with `main`: an added name needs a higher minor, and a removed name needs a higher major. kn-shell vendors it, and its build makes the module facades and the loader's constants from it. kn-core vendors it for the plan's checks (C15). kn-sdk-web vendors it for `knModule` (C21), and its tests check that each package exports every name the surface lists. A module bundle's `shared[spec].range` is `^<major>.<minor>` of the surface version it built against, never a package version. `python3 scripts/distribution.py check` fails unless the pinned kn-shell's copy equals, byte for byte, the pinned kn-core's copy, as for the component catalog (spec p2/09). | yes | Rule 9: a cross-repo interface lives in kn-protocol. A surface version, not a package version, is the compatibility contract, so a routine kn-sdk-web release does not break every module (a `^0.30` range would). |

### Packages and the catalog

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **What a module package may hold for its UI** (spec p4/03 C7's allowlist). `components` is `moduleWrite: host`: a read-only catalog, written as `PlatformWriter::MODULE_HOST` with `owner` `module:<id>`. `ui-views`, `ui-routes`, `ui-slot-assignments` and `ui-messages` are `moduleWrite: user`: written as the consenting admin, so spec p2/29's view validation, p2/33's route checks, p2/34's slot rules and p2/41's setup and message rules (`VIEW_SETUP_CODE`, setup-grade areas, a setup route's permission, placeholders) apply with the admin's authority, and a tenant may edit a module's rows as it edits other packaged rows. **The namespace.** A component's `key`, a view's, route's and slot assignment's `name` start with `<moduleId>.`. A message's `key` starts with `module.<moduleId>.` (the message key grammar allows no hyphen in its first segment). A route's `path` is `/m/<moduleId>` or starts with `/m/<moduleId>/`, so two modules never share a path, and p2/33 R10's collision check refuses one a tenant route already holds. Any other key, name or path is the blocker `MODULE_NAME_NOT_ALLOWED` with `meta.type`, `meta.key` and `meta.file`. **Tenant prefixes.** Three types refuse a created name outside the tenant's prefixes today: `ui-routes` (`tenant.`, `routeNameReserved`, spec p2/33 R18), `ui-slot-assignments` (`tenant.`, spec p2/34 R14) and `ui-messages` (`tenant.` and `label.`, `messageKeyReserved`, kn-core `core_metadata::ui_messages::TENANT_PREFIXES`). Each also admits a created name in module `<id>`'s namespace, but only in the package apply of module `<id>`'s install (a write that carries the package key `module:<id>`, spec p4/03 C8). A tenant's own write in a module namespace keeps its refusal. A module message key is a packaged key: its placeholders come from the installed module's package, as a core key's come from core's (spec p2/41 → Placeholders). **Pages.** A module page is a view the module ships, reached by the module's route: a setup route with a `setupCategory` is on the setup hub (spec p2/41), and an app route is linked from a menu by the tenant (menus are the tenant's layout, §4). A module's record action names a module message key as its `labelKey`, and its blocks read their copy with `useT`. **Reports.** Spec p11/07 R19 adds `report-folders` and `reports` (`moduleWrite: user`), named `<moduleId>.…`; a module's page places one with `kn.report`. | yes | README design calls 1 and 9; R12. A namespace keeps a module from adopting a tenant's row by accident (spec p4/03 C8) and from taking a name another module or a later core release uses, as module permission names do (spec p4/03 C7). The admission is tied to the install's own apply, so the tenant prefixes still mean "the tenant's". |
| C14 | **A module component's descriptor** is `component.v1` (spec p2/09), with these rules: `codeExport` and `bundle` are null (a module component is loaded by key, never imported by other code); `placements` is non-empty and holds only `view`, `slot` and `record-action`; `record-action` comes alone, because an action is not a block. `route` is refused: a module page is a view its route opens (C13), so the view builder can edit it. An expose of kind `block` has a descriptor with `view` or `slot`, and an expose of kind `action` has one with `record-action`. | yes | R6, R9. Spec p2/41 made every setup screen a view. A module's screens follow the same rule. |
| C15 | **The `ui` contributor** (spec p4/03 C10, X6) checks in each install, upgrade and enable plan (spec p4/03 C23's enable re-check runs every contributor's plan checks, this one included). For a registered version with a `ui`, it reads the stored UI manifest and the package's `components` items and runs U1–U10 (Annex D) against the running platform's module surface. A version of either source with `components` items and no `ui` gets U7. A tenant version with a `ui` gets `MODULE_CAPABILITY_UNSUPPORTED` alone (C1). Each failure is the blocker `MODULE_UI_INVALID` with `pointer` `/ui`, `meta.problem` and the problem's members. The contributor writes nothing at apply: the component rows are package rows (C13), and the manifest reads the install's status (C7). The checks never run at fetch. Spec p4/01's fetch stores what a version pins, and whether a bundle fits this platform's shell is known only at install, since a platform upgrade can change the surface. (Amended 2026-11-13 by spec [p4/14](14-isolated-module-ui.md) C17: the tenant-version branch runs isolated checks and consent instead.) | yes | Spec p4/03 D5: an install never claims a capability nothing runs. An admin learns before consent that a bundle would not load. |
| C16 | **Module components in the catalog.** An install writes its components rows under its package key `module:<id>` (spec p4/03 → Terms), so each row's provenance names the module and the installed version. `GET /api/components` lists them in that tenant only. The catalog page (`core.components`, spec p2/41) lists them, and its detail block `kn.component-spec` gains the summary part `component-source`: "Provided by {module} {version}" (`core.components.source`; `{module}` is the module id the provenance names), or "Kelta" (`core.components.sourceCore`) for a core row, from the row's provenance (spec p2/08 `config-items`). That adds a test-id part, a minor version of `kn.component-spec`'s descriptor, and two copy keys (§7). An upgrade updates the rows (a host row is never tenant-edited). A disabled install keeps them: its placements render `module-unavailable` without Retry (C10), and enable brings the code back in place. An uninstall removes them (C18). | yes | R9 and the job of today's plugins page (spec p2/09 C6). The catalog describes what is installed; whether its code runs right now is the install's status. |
| C17 | **No breaking change under a kept key.** An upgrade plan compares each component the old and the new package both hold, with spec p2/09 K8's rules (shared vectors, §7). A contract change without a higher `version` is the blocker `MODULE_COMPONENT_BREAKING` with `meta.key` and `meta.changes`. A breaking change (a removed prop, event, slot or test-id part, a new required prop, a narrowed type or enum, a removed placement) is that blocker at any version. A breaking change ships a new key, and the module keeps the old one while views place it (spec p2/29 Q3: distinct keys per major). | yes | Spec p2/29 R16: old valid views keep rendering across catalog updates. The tenant's views are the tenant's, so a module may not break them by an upgrade. |
| C18 | **A host row is never left to the tenant.** On an uninstall, or on an upgrade that drops it, a `moduleWrite: host` row that a surviving row references with a restricting edge is the blocker `MODULE_ROW_IN_USE`, with `meta.type`, `meta.key` and `meta.dependants` (each `{type, key}`). For a component, that is a view or a slot assignment the tenant kept that places it. The admin removes the placement, or deletes the view, then plans again. This changes spec p4/03 C27's `in-use` rule for host rows only (§8). A removed permission still takes its grant rows with it, as a cascade (spec p4/03 C27). | yes | A kept catalog row would describe code that no longer exists, stay read-only for good, and be adopted by a later reinstall, which then never updates it (spec p4/03 C8: an adopted row is `keep` at every upgrade). A blocker that names the placements is honest about what the uninstall breaks. |

### The SDK

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **The move.** `@kn/shell-api` and `@kn/mfe-vite` move from kn-shell's workspace (`packages/shell-api`, `packages/mfe-vite`) to kn-sdk-web's (`packages/shell-api`, `packages/mfe-vite`), with their tests. kn-sdk-web's `.github/CODEOWNERS` gains `/packages/mfe-vite/` (kn-shell's line moves) and `/packages/shell-api/` (new: kn-shell has none). They are versioned and tagged with kn-sdk-web's other packages. kn-shell installs them as pnpm git dependencies at kn-sdk-web's tag, as it installs `@kn/ui`, and deletes its copies in the same change. The shared list (`SHARED_SPECIFIERS`) moves with `@kn/mfe-vite`. | no | README row 08; spec p2/09a's deferral ("when the first module builds against them"). One copy, released where module authors already get `@kn/ui`, `@kn/blocks` and `@kn/sdk`. `@kn/mfe-vite` decides what a bundle may load, so it stays owned. |
| C20 | **`@kn/shell-api`'s root is the module surface.** The root export holds what a module may use: `registerComponent`, `useWorkspace`, `usePermissions`, `useRouteTable`, `useNavigation`, `useCollections`, `mayOpen`, `byOrderThenName` and the types (`ModuleComponentProps`, `RecordActionProps`, `RouteRow`, …). The first-party members move to the subpath `@kn/shell-api/setup`: `ShellApiProvider`, `useIssuer`, `useLocalStorage`, `useMessages` (add-only: a first caller would set copy for any key the server has not sent), the chrome parts, `SetupHost`, `SetupOutlet`, `MenuItems`, `CommandPalette`, `ChromeSlots` and `useRegionItems`. A module's copy is its `ui-messages` rows, read with `useT` (C13). `@kn/shell-api/setup` is on the first-party shared list and never on the module surface. The setup bundle and the shell change their imports in the move. | yes (to authors) | An API shape, not a boundary (C2): a module author's types hold what the surface promises to keep stable across shell releases, and first-party members are free to change with the shell. |
| C21 | **`registerComponent(key, value)`** (Annex E) returns a frozen `ModuleComponent` (`{key, kind, value}`): `kind` `block` for a React component, `action` for a `RecordAction`. A module exports one per component from its components entry. It takes the key, not the descriptor: the descriptor stays a data file beside the code (`src/descriptors/<name>.json`) and reaches the package, never a chunk (spec p2/09 C7). **`knModule`** (`@kn/mfe-vite`) builds a module's UI. It reads the `registerComponent` calls of the components entry statically and the descriptors, runs M1–M9 (Annex E), and writes `ui/ui-manifest.json`, `ui/assets/*` and `package/records/components.json` (sorted by key, spec p2/08's canonical pretty form). `knModule --check` fails when the committed `components.json` differs from a fresh build. | yes (to authors) | R7. One source gives both pinned files, so the bundle and the package agree by construction, and core's checks (C15) agree with the build's. |
| C22 | **`packModule`** (`@kn/mfe-vite`, also the bin `kn-module-pack`) makes a publishable module directory from `kn-module.src.json` (the manifest without digests), `package/` and `ui/`: `kn-module.json` with `package.sha256` and `ui.manifest.sha256` filled, `kn-package.json` (spec p4/01 C21's package document: files sorted by path, RFC 8785 canonical JSON) and `ui/`. Any static host serves the result (spec p4/01 C14). Its output equals kn-protocol's builder, byte for byte, on kn-protocol's vectors. | yes (to authors) | A module needs both pins to be correct before anyone can fetch it. One packer gives authors the bytes the platform checks. Slice 10's `kn-module` gives Rust modules the same (X3). |
| C23 | **Published for module authors.** Each kn-sdk-web `v*` tag releases both packages. A module repo installs them as pnpm git dependencies by path at a tag (`git+ssh://…/kn-sdk-web.git#vX.Y.Z&path:/packages/shell-api`), as kn-shell does, and gets `@kn/ui`, `@kn/blocks` and `@kn/sdk` the same way for their types. At run time every shared import comes from the shell's facades. kn-sdk-web's `docs/authoring/module-ui.md` is the author's guide: the surface, `registerComponent`, descriptors, `knModule`, `packModule`, what same-origin code means (C2), the shell's CSP and Trusted Types (`require-trusted-types-for 'script'` with only the shell's `default` policy, which refuses scripts and script URLs and passes only its own style strings: a module uses no HTML or script sink and renders through React), and how to test a module UI. The surface version (C12) is the compatibility promise, not the package version. | yes (to authors) | README row 08. Registry publication waits for the marketplace (Not in this slice). |

### Ids, settings, metrics

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **Reserved module ids** for every source: `kn`, `core` and `shell` (the catalog's first-party owner segments), and `tenant` and `label` (the tenant prefixes of C13's types). `422 MODULE_ID_RESERVED` with `meta.pointer` `/id`, as spec p4/01's `kn-` rule answers. This adds to spec p4/01 C7's rules, with a new Annex D fixture `catalog-owner-id` (§7). No seeded module uses these ids. Core ships no message key of the form `module.<x>.<more>` (a kn-core test; its `module.actor` has two segments), so a module's copy never collides with core's. | yes | A module's component keys and row names start with its id (C13), so a module `kn` could take a first-party key, and a module `tenant` could take names that read as the tenant's. |
| C25 | **Settings** (rule 1): `modules.ui.cache-bytes` (platform scope, `exposure: platform`), 0–1073741824, default 67108864. `0` turns the cache off. | yes | C6. |
| C26 | **Metrics.** `kn_module_ui_files_total{outcome}` (`served`, `not_modified`, `not_found`, `unavailable`), `kn_module_ui_cache_bytes` (a gauge per process), `kn_module_ui_index_versions` (a gauge per process). No tenant or module label. | no | Operations. A public route's labels must not let anyone grow a series. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| One classic script per module that writes into a global registry (`__keltaComponentRegistry`) | replaced: ES-module bundles through the loader, keyed by the catalog (C9, C10) | `MB:11`, `:51` |
| `GET /api/modules/{id}/ui-bundle.js`, `no-cache` under one URL | replaced: the content-addressed file route (C3, C4) | `MC:485-501` |
| Loading every module's bundle for every signed-in user at sign-in | replaced: a module's files load when a node first needs them (C10) | `PC:421-446`; `MB:51` |
| Module field renderers (`registerFieldRenderer`) | a field's renderer is `field-types` data (spec p2/05); module field types are not in Phase 4 (README → Not in Phase 4). A module that shows a value its own way places its block in a view or a slot | `PS/registry/ComponentRegistry.ts:13` |
| `registerPageComponent(name, route, …)`: pages bound to a route | a module page is a view the module ships, with a route of its own (C13, R12) | `PS/registry/ComponentRegistry.ts:48` |
| A module that adds itself to the app's menus | menus are the tenant's layout: a module ships routes, the setup hub lists its setup routes, and the tenant links an app route from a menu (C13) | spec p2/33 |
| `BasePlugin`'s `init`, `mount` and `unmount` | a module component is a React component the shell mounts; it has no lifecycle of its own | `PS/plugin/BasePlugin.ts:25-37` |
| The plugins page and its enable toggles | the component catalog page (spec p2/09 C6) and the modules pages (slice 09); enabling is an install's `enabled` (spec p4/03 C23) | spec p2/09 §4 |
| Object storage as a precondition of module UI (`UI_BUNDLE_STORAGE_UNAVAILABLE`) | blobs are in Postgres behind `ModuleBlobs` (spec p4/01 C15, design call 8) | `UB:24-26` |
| Same-origin UI for a module installed by URL | slice 14 isolates it (C1). A reference finding, not a kept behavior: the hash was the whole trust model | `MC:479-484`; inventory `core.modules.ui-bundles` note |

## 5. Open questions

None for Craig. Q1 and Q2 settle the product calls. Design calls this spec makes, open to review:

- **D1. Kn-core serves module files, not kn-shell.** The blobs are core's (spec p4/01 C15), and
  kn-shell's image has no database. Serving from core keeps one reader of the registry store. The
  route is tenantless and public like `/ui/setup/` (spec p2/09a D2), and the edge in front gives it
  the same profile and admission as any public route.
- **D2. The manifest lists every UI-bearing install for every user.** A per-user list would need
  each caller's views and slots scanned on every manifest read. The list names module ids,
  versions and exposed keys, which the public files already reveal. The code itself loads only for
  a node that needs it (C10).
- **D3. A module scope in the one import map, with a refusal stub for the rest.** A second import
  map is not reliable (spec p2/09a D3). Widening the first-party facades would cost every user the
  module surface's bytes. A scope gives modules their own facades at no cost to an end user who
  never loads a module.
- **D4. Surface versions, not package versions.** kn-sdk-web is at `0.x`, and caret ranges on `0.x`
  break at each minor. A contract version per specifier changes only when the names a module may
  import change.
- **D5. Checks at plan, not at fetch.** p4/01's fetch is install-independent and stores what is
  pinned. The surface a bundle must fit is the running platform's, which can change after the
  fetch. Plan, upgrade and enable see the platform the code will run on.
- **D6. A failure stays in its node, with no automatic reload.** Spec p2/09a reloads once because
  a first-party failure is usually rollout skew of the shell itself. A module bundle is immutable,
  so an automatic reload cannot heal it. Retry reloads only on a person's click, and only when the
  manifest still names the same ref (C10), because a browser keeps a failed module fetch for the
  document's life.
- **D7. Descriptors are data files, and `registerComponent` takes the key.** Spec p2/09 → Phase 4
  wrote `registerComponent(descriptor, impl)`. Passing the descriptor at run time puts it in a
  chunk, against spec p2/09 C7. The build reads the descriptors and the calls, and checks that they
  agree.
- **D8. Host rows block an uninstall when a kept row still uses them** (C18). Keeping them, as spec
  p4/03 C27 does for other rows, leaves code-less catalog rows that a reinstall would adopt and never
  update.
- **D9. Git dependencies, not a registry.** Every Phase 4 module author is in the org and already
  reads kn-sdk-web by deploy key. A public registry is a publishing commitment for the marketplace
  (Phase 8). The packages are self-contained, so publishing them later is a release step.
- **D10. The disclosure says what same-origin means, in words.** An admin reading "same-origin"
  learns nothing. The sentence in `consent.ui.disclosure` and in the registration's
  `meta.disclosure` (C2) names the reach: every workspace the person is signed in to, and platform
  administration. The text is a fixed string of the contract so slice 09 and the black-box case
  read the same words.
- **D11. A file index from the registry's feed, not a query per request** (C6). The route is public
  and tenantless. An index the `ConfigChanged` handler rebuilds (rule 3) answers every unknown
  path from memory, so the database sees only blob reads, and those are cached by digest.
- **D12. A module namespace is admitted only in that module's own apply** (C13). Widening the tenant
  prefixes for every writer would let a tenant create `module.<id>.*` keys and names that a later
  install then finds taken or adopts. Tying the admission to the package key keeps the namespace
  the module's, and a tenant's own writes keep today's refusals.

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 14** isolates a tenant version's UI. It must not serve a tenant version's bytes under
  any path of the app origin that `script-src 'self'` admits, and its manifest member is separate
  from `moduleBundles`. It reuses the catalog rows, the descriptor and namespace rules (C13, C14),
  U1, U2 and U6–U10, `registerComponent` and `knModule`. The bridge replaces the module surface and
  U3–U5, and slice 14's contributor replaces the tenant-version branch (the note under Annex D). Answered by spec [p4/14](14-isolated-module-ui.md): the isolated origin (C2, C3) and the separate member `isolatedModules` (C9).
- **X2. Slice 09** shows `consent.ui` (C2) in the consent dialog, with its disclosure.
- **X3. Slice 10**: `kn-conformance` runs U1–U10 on a module's UI against the vendored surface, and
  `kn-module` packs as `packModule` does (C22).
- **X4. Slice 12** (kn-billing): its UI is declarative views of catalog blocks. Any bundle it ships
  is a registered version's and uses this slice.
- **X5. Slice 15**: the Phase 4 gate list gives `acceptance/modules` the browser variables (`UI_*`,
  §6) and runs its browser cases in the runner image's Chromium.
- **X6. Phase 5** may move blobs to kn-files and add precompressed variants behind `ModuleBlobs`.

## 6. Test map

### Black-box (`acceptance/modules/tests/module-ui.spec.ts`, `forSlice('p4/08')`)

The cases build each module bundle by hand in the fixture (`support/ui.ts`): a hand-written ES
module that imports `registerComponent` from `@kn/shell-api` and `jsx` from `react/jsx-runtime`,
its `ui-manifest.json`, and the descriptor rows of its package. A same-origin case registers its
version in the platform registry (it needs `PLATFORM_BASE_URL` and `PLATFORM_TOKEN`), installs it
in tenant A, and removes both afterwards. The browser cases also read `UI_BASE_URL`,
`UI_TENANT_SLUG`, `UI_USERNAME` and `UI_PASSWORD`, and the member case `UI_MEMBER_USERNAME` and
`UI_MEMBER_PASSWORD` (`support/browser.ts`, as in `acceptance/ui-runtime`).

| Rule | Test |
|---|---|
| C3, C4, C5, R1 | `module-ui.spec.ts › a registered version's UI is served from the app origin, immutable, without a session` |
| C3 | `module-ui.spec.ts › only pinned files are served: another digest, an unlisted path and index.html are 404` |
| C1 | `module-ui.spec.ts › a tenant version's UI has no URL on the app origin` |
| C24 | `module-ui.spec.ts › module ids kn, core, shell, tenant and label are reserved` |
| C1, C2, C15 | `module-ui.spec.ts › a registered version's UI runs same-origin, and a tenant version's stays a blocker` (the registration's and the plan's disclosure, word for word; since spec p4/14 C17 the tenant version's blocker is `MODULE_UI_INVALID` `ISOLATED_SHARED`, its same-origin bundle refused by I4) |
| C14, C15 | `module-ui.spec.ts › a bundle that does not fit the shell is a blocker for each problem` |
| C13 | `module-ui.spec.ts › package names outside the module's namespace are blockers` |
| C13, R12 | `module-ui.spec.ts › a module's apply writes its namespace, and the tenant's own writes there are refused` |
| C16, R9 | `module-ui.spec.ts › an install adds its components to the tenant's catalog only` |
| C7, R3, R10 | `module-ui.spec.ts › every signed-in user's UI manifest lists the bundle until it is disabled or uninstalled` |
| C7 | `module-ui.spec.ts › the UI manifest's stamp moves with each install change` |
| C13, C14 | `module-ui.spec.ts › a tenant view places a module component, and its props are validated` |
| C17, R2 | `module-ui.spec.ts › an upgrade that breaks a kept component is blocked, and one that adds a key shows the new bundle` |
| C18 | `module-ui.spec.ts › an uninstall is blocked while a tenant view places the module's component` |
| C11 | `module-ui.spec.ts › the import map scopes /ui/modules/ to module facades and a refusal stub` |
| C9, C10, R6, R8 | `module-ui.spec.ts › (browser) a view renders a module block from its pinned files on the shell's React` |
| C10 | `module-ui.spec.ts › (browser) a member's page that places no module component loads no module file` |
| C9, C10, R4, R11 | `module-ui.spec.ts › (browser) a tampered module file never runs, and the rest of the view renders` (Retry with the same ref reloads once) |
| C16, R9 | `module-ui.spec.ts › (browser) the component catalog shows a module's component and where it comes from` |
| C8, C10, C16 | `module-ui.spec.ts › (browser) a disabled module's node turns unavailable in place, and comes back on enable` |

Client-visible behavior with no black-box case, and why: the module record action (C10, C14)
needs a record page whose view names a module action, which the browser cases cover only for
blocks; `/api/ui/safe/manifest`'s empty member (C7) needs a safe-mode entry; a store failure's
`503` (C3) needs a database outage; R5 holds by construction (the refs come from boot step 6's
manifest read); R7 and C23 are the SDK's packages and release, which no stack serves. Each has its
internal test below. The cases name no `/api/admin/**` read of another tenant: the reach C2
discloses is what any same-origin script has, so no case could pass or fail on it.

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C3, C4 | `core_modules::ui_files::tests::serves_only_listed_files_of_registry_versions` (the manifest, an asset, an unlisted path, a traversal `assets/../x.js`, a wrong digest, `index.html`), `::types_come_from_the_closed_table`, `::immutable_with_etag_and_304`, `::not_found_is_no_store`, `::a_store_failure_is_503_no_store`, `::withdrawn_versions_still_serve`, `::head_has_no_body` | kn-core |
| C1, C3 | `kn_core::authz_it::module_ui::a_tenant_version_is_never_served` (a tenant version with the same `uiSha256` as no registry row: `404`), `::the_index_loads_by_labelled_platform_read` | kn-core integration (new module `authz_it::module_ui`, beside spec p4/01's `module_versions`) |
| C5 | `kn_core::edge::tests::declared_routes_pass_the_validator` (`core.ui.modules`: root, tenantless, public, `GET`/`HEAD`, `cacheable`); `kn_core::routes::tests::route_table` (the new route) | kn-core |
| C6, C25, C26 | `core_modules::ui_files::tests::an_unknown_pair_reads_nothing` (a miss answers from the index with no store call), `::concurrent_misses_share_one_read`, `::cache_is_bounded_and_keyed_by_digest`, `::zero_turns_the_cache_off`, `::metrics_have_no_tenant_or_module_label`; `kn_core::authz_it::module_ui::the_index_changes_only_on_the_registry_event` (a registration and a delete reach a second process through `kn.config.module-versions.changed`; a direct row change without the event does not), `::readiness_waits_for_the_index` | kn-core |
| C7 | `core_api::ui_manifest::tests::module_bundles_lists_registered_active_and_pending_installs` (tenant versions, `failed`, `disabled`, no `ui`: absent), `::module_bundles_order_and_shape`, `::contracts_match_the_vectors`, `::actions_have_no_contract`, `::module_bundles_are_in_the_stamp`; `kn_core::authz_it::module_ui::safe_manifest_has_no_module_bundles`, `::the_manifest_reads_no_blob` | kn-core |
| C8 | `kn_core::authz_it::module_ui::tenant_modules_changed_sends_manifest_changed` (an apply, a disable, a settle) | kn-core integration |
| C9 | `src/boot/bundles.test.ts`: L1–L6 each refuse a ref before any request; a module manifest's integrity mismatch, then no preload; `name` or `version` other than the ref's; `shared` off the surface or out of range; a preload `error`, then no `import()`; an export that is not the `ModuleComponent` of its key and kind; refs replaced at a manifest re-read | kn-shell |
| C7, C10 | `scripts/check-catalog.test.mjs › block contracts match kn-protocol's contract vectors` | kn-shell |
| C10 | `src/views/moduleBlocks.test.tsx`: a node of a module key is checked against the ref's contract (a prop off it is the runtime's invalid placeholder); resolution order (a module key never shadows `kn.*`, `shell.*` or a first-party bundle key); a module key in an app view, a setup view, a slot and a record detail's actions; no request before a node needs it; `module-unavailable` with Retry, siblings rendered, no automatic reload; Retry re-reads the manifest and, with the same ref, calls `location.reload()` once, which the view builder's `beforeunload` guard intercepts with unsaved edits; a ref that left, and a key with no ref whose owner is not first-party, render `module-unavailable` without Retry | kn-shell |
| C11 | `scripts/check-bundles.test.mjs`: B4 (one inline map; `scopes` has exactly `/ui/modules/`; every value an existing `/ui/shell/assets/` file; every top-level specifier in the scope), B15 (each module facade exports exactly the surface's names), B16 (the module facades' budget), B5 unchanged | kn-shell |
| C12 | kn-protocol `npm run check`: `module-surface.json` validates; against `main`, an added name needs a minor and a removed one a major. kn-sdk-web `packages/shell-api/src/surface.test.ts › every surface name is exported by its package`. `distribution_test.py › module surface skew fails check` | kn-protocol, kn-sdk-web, kn-dev |
| C13 | `core_modules::package::tests::ui_types_have_module_write` (`components` host; `ui-views`, `ui-routes`, `ui-slot-assignments` and `ui-messages` user), `::ui_names_carry_the_module_prefix` (names under `<id>.`, a message key under `module.<id>.`, a route path under `/m/<id>`); `core_authz::routes::tests::module_names_only_in_their_own_apply`, `core_authz::slots::tests::module_names_only_in_their_own_apply`, `core_metadata::ui_messages::tests::module_keys_only_in_their_own_apply` (another module's apply and a tenant write keep the refusal); `core_metadata::ui_messages::tests::module_key_placeholders_come_from_the_module_package`; `kn_core::authz_it::module_ui::ui_rows_run_as_the_admin_and_components_as_module_host`; `core_model::ui_routes::tests::no_seeded_route_path_starts_m` | kn-core |
| C14, C15 | `core_modules::contributors::ui::tests::u1_to_u10` (one failing fixture per problem, Annex D), `::only_registered_versions_lift_the_blocker`, `::checks_read_the_vendored_surface`, `::enable_reruns_the_checks`, `::apply_writes_nothing` | kn-core |
| C2 | `core_modules::plan::tests::ui_consent_has_the_disclosure`; `kn_core::authz_it::module_versions::registering_a_ui_version_answers_the_disclosure` (and none for a version with no `ui`) | kn-core |
| C16 | `kn_core::authz_it::module_ui::components_rows_carry_module_provenance`, `::disable_keeps_components_rows`; `mfe/setup/src/blocks/ComponentSpec.test.tsx › component-source names the module and version, or Kelta` | kn-core, kn-shell |
| C17 | `core_modules::plan::tests::component_compat_vectors` (kn-protocol `schemas/ui/component-compat-vectors.json`, shared with kn-sdk-web's K8 test) | kn-core, kn-sdk-web |
| C18 | `kn_core::authz_it::module_ui::host_row_in_use_is_a_blocker_with_dependants`, `::upgrade_dropping_a_used_host_row_is_a_blocker`, `::permission_grants_still_cascade` | kn-core integration |
| C19, C20, R7 | kn-shell `scripts/check-bundles.test.mjs` (the moved shared list still drives B2, B3, B7); kn-sdk-web `packages/shell-api` tests (every hook throws outside the provider; the root exports exactly the surface's `@kn/shell-api` names, and not `useMessages` or `useIssuer`; `/setup` holds the first-party members; the declaration files a module author gets type `ModuleComponentProps` and `RecordActionProps`) | kn-shell, kn-sdk-web |
| C21 | kn-sdk-web `packages/mfe-vite/test/module.test.ts`: M1–M9 each fail a fixture module; a fixture builds `ui/` and `package/records/components.json`; `--check` fails on a stale file; no chunk holds `"propsSchema"`; `registerComponent` freezes and rejects a value of the wrong kind | kn-sdk-web |
| C22 | kn-sdk-web `packages/mfe-vite/test/pack.test.ts`: kn-protocol's package-document vectors byte for byte; filled digests match the files | kn-sdk-web |
| C23 | kn-sdk-web's new release check (`scripts/release-check.mjs`, run on each `v*` tag): both packages build from the tag, their `package.json` versions equal the tag, and a scratch module installs them by git path and builds with `knModule` | kn-sdk-web |
| C24 | kn-protocol `scripts/validate.mjs` (Annex D fixture `catalog-owner-id`); `core_modules::manifest::tests::annex_d_fixtures`, `::catalog_owner_ids_are_reserved_for_every_source` (all five ids); `core_metadata::ui_messages::tests::no_shipped_key_is_in_a_module_namespace` (no packaged key has the form `module.<x>.<more>`) | kn-protocol, kn-core |

## 7. Contracts touched

kn-protocol:

- `ui/module-surface.json` and `schemas/ui/module-surface.v1.schema.json` (C12, Annex A), with the
  version check in `scripts/validate.mjs`.
- `schemas/ui/ui-manifest.v1.schema.json`: the relationship `moduleBundles` and the included
  `uiModuleBundle` definition (Annex C).
- `schemas/ui/ui-bundle-manifest.v1.schema.json`: the `name` description says a first-party bundle
  is served under `/ui/<name>/` and a module bundle under `/ui/modules/{moduleId}/{uiSha256}/`
  (C3), and the schema's description says a module bundle exposes only `block` and `action`, with
  keys under its module id.
- `schemas/ui/component-compat-vectors.json`: descriptor pairs and the K8 verdict of each (C17).
- `schemas/ui/component-contract-vectors.json`: descriptors and the compiled contract of each (C7),
  which kn-core's compiler and kn-shell's `blockContracts` both pass.
- `schemas/module/examples/invalid/catalog-owner-id` with its `expectations.json` entry (C24: all
  five ids).
- `errors.yaml`: the blockers `MODULE_UI_INVALID` (with Annex D's `meta.problem` values),
  `MODULE_NAME_NOT_ALLOWED`, `MODULE_COMPONENT_BREAKING`, `MODULE_ROW_IN_USE`.
- `schemas/modules/tenant-module-plan.v1.schema.json`: `consent.ui.components` and
  `consent.ui.disclosure` (C2, a `const` for `same-origin`).
- The registry fetch's answer (`POST /api/admin/module-versions`, spec p4/01 C18) gains
  `meta.disclosure` for a version with a `ui` (C2), in its OpenAPI operation.
- Core's package: the route row `core.ui.modules` (C5); the setting `modules.ui.cache-bytes`
  (C25); `moduleWrite` on the `components` (`host`), `ui-views`, `ui-routes`,
  `ui-slot-assignments` and `ui-messages` (`user`) collection definitions (C13).
- No OpenAPI path for the file route: it serves files (CLAUDE.md rule 2).

kn-core and kn-shell, kept equal by `distribution.py check`:

- `kn.component-spec`'s descriptor gains the test-id part `component-source` and a minor
  `version` (C16), in kn-core `metadata/system/records/components.json` and kn-shell
  `catalog/components.json` (the catalog skew check, spec p2/09).
- The copy keys `core.components.source` ("Provided by {module} {version}") and
  `core.components.sourceCore` ("Kelta"), in kn-shell `mfe/setup/messages/en.json` and kn-core
  `metadata/ui-messages.en.json` (the setup copy skew check, spec p2/41).

Rules of built specs this slice changes (each gets a pointer in this PR, §8):

- Spec p2/29 R7, narrowed: a node dispatches to a compiled registered component, or to a module
  component whose ref comes from the tenant's UI manifest, passes L1–L6 and names a registered
  version (C1, C10). A view's metadata still never selects a URL or code.
- Spec p2/09a D7 and D10: module bundles are served by kn-core from the registry's blobs in
  Postgres, at `/ui/modules/{moduleId}/{uiSha256}/` (C3, design call 8).
- Spec p2/33 R18, p2/34 R14 and p2/41 → Copy: each admits a created name in module `<id>`'s
  namespace in that module's own package apply (C13).
- Spec p4/03 C7 (the types this slice sets), C23 (enable reruns the `ui` checks), C27 (host rows in
  use are C18's blocker) and Annex B (`consent.ui`).
- Spec p4/01 C7 (C24's ids) and C18 (`meta.disclosure`).

## 8. Docs to update

- kn-shell `CLAUDE.md` and `.claude/docs/bundles.md`: module refs, resolution, the scope and the
  module facades, the moved packages (git dependencies), B15 and B16. kn-shell `.github/CODEOWNERS`:
  the `/packages/mfe-vite/` line leaves with the package; `src/pages/viewBlocks.ts`,
  `src/router/recordActions.tsx` and `src/views/moduleBlocks.tsx` join.
- kn-sdk-web `CLAUDE.md` (package map: `packages/shell-api`, `packages/mfe-vite`; security paths),
  `.github/CODEOWNERS` (`/packages/mfe-vite/`, moved from kn-shell, and `/packages/shell-api/`,
  new), and the new `docs/authoring/module-ui.md` (C23).
- kn-core `CLAUDE.md` and `docs/modules.md`: the file route and its index, the `ui` contributor,
  the name, namespace and host rules. kn-core `.github/CODEOWNERS`: `crates/core-api/src/ui_manifest.rs`
  joins.
- kn-dev `CLAUDE.md`: rule 10's security paths gain kn-core `crates/core-api/src/ui_manifest.rs`;
  kn-shell `src/pages/viewBlocks.ts`, `src/router/recordActions.tsx` and
  `src/views/moduleBlocks.tsx`; kn-sdk-web `packages/mfe-vite/**` and `packages/shell-api/**`.
  `distribution.yaml` → the module surface skew. Each lands with the code PR that creates the path.
- `acceptance/modules/README.md`: the status line, the browser variables, the inventory table
  (this PR).
- Changes to other specs in this PR (pointers, §7): spec p4/03 C7, C23, C27 and Annex B; spec p4/01
  C7 and C18; spec p2/29 R7; spec p2/09a D7 and D10; spec p2/33 R18; spec p2/34 R14; spec p2/41 →
  Copy.
- `inventory/features.yaml`: `core.modules.ui-bundles` and `sdk.plugin-sdk` get this slice's tests
  (`extract_acceptance.py --sync-features`). Both turn green when this slice is built.
- [`README.md`](README.md): row 08's Spec link.
- This status line.

## Annex A — The module surface, version 1

`ui/module-surface.json`: `{"formatVersion": 1, "specifiers": {"<specifier>": {"version":
"1.0.0", "exports": ["…"]}}}`, keys and names sorted. The initial content follows these rules. The
implementer writes the exact names in kn-protocol's PR, checked by kn-sdk-web's export test.

| Specifier | Exports |
|---|---|
| `react` | The component and hook API: `Children`, `Fragment`, `StrictMode`, `Suspense`, `cloneElement`, `createContext`, `createElement`, `forwardRef`, `isValidElement`, `memo`, `startTransition`, `use`, `useActionState`, `useCallback`, `useContext`, `useDebugValue`, `useDeferredValue`, `useEffect`, `useId`, `useImperativeHandle`, `useInsertionEffect`, `useLayoutEffect`, `useMemo`, `useOptimistic`, `useReducer`, `useRef`, `useState`, `useSyncExternalStore`, `useTransition`. Not `lazy`: it needs a dynamic `import()` (spec p2/09a B8). |
| `react/jsx-runtime` | `Fragment`, `jsx`, `jsxs` |
| `@tanstack/react-query` | `keepPreviousData`, `queryOptions`, `useInfiniteQuery`, `useMutation`, `useQueries`, `useQuery`, `useQueryClient` |
| `@kn/ui` | Every name the component catalog's `codeExport` gives for `@kn/ui`, plus `useT` |
| `@kn/blocks` | Every name the component catalog's `codeExport` gives for `@kn/blocks` |
| `@kn/sdk` | The request and error API: the query builders, `fetchAllPages`, `fetchAllByKey`, `ApiError`, `classifyError` and the record resource functions |
| `@kn/sdk/react` | `useApi` and the record hooks |
| `@kn/shell-api` | Its root exports (C20) |

Not on the surface: `react-dom`, `react-dom/client` (a module renders inside the shell's tree and
has no root of its own), `react-router` (a module navigates through `useNavigation`),
`react-hook-form` and `zod` (stateless enough for a module to bundle its own copy),
`@kn/blocks/view-runtime`, `@kn/formula` and `@kn/shell-api/setup` (first-party only). A module may
bundle any package that is not on the shared list. It may not bundle a copy of one that is (M6).

## Annex B — The file route

| Request | Answer |
|---|---|
| `GET /ui/modules/{moduleId}/{uiSha256}/ui-manifest.json` | the stored UI manifest; `application/json` |
| `GET /ui/modules/{moduleId}/{uiSha256}/assets/{name}.js`, where `assets/{name}.js` is a key of that manifest's `files` | the asset; `text/javascript; charset=utf-8` |
| `HEAD` of either | the same headers, no body |
| either with `If-None-Match: "<sha256 hex>"` matching | `304`, no body |
| anything else under `/ui/modules/` | `404`, empty body, `Cache-Control: no-store`, answered from the index (C6) |
| a listed file whose blob cannot be read (the store fails) | `503`, empty body, `Cache-Control: no-store`, `Retry-After: 5` |
| a method other than `GET` and `HEAD` | `405` with `Allow: GET, HEAD`, from the edge (spec p1/10) |

`{moduleId}` matches `^[a-z][a-z0-9-]{1,62}$`. `{uiSha256}` matches `^[0-9a-f]{64}$`. `{name}`
matches `[A-Za-z0-9_.-]+` (spec p2/09a's `FILE`), so no path has `..` or `/` in it. A `200` carries
`Cache-Control: public, max-age=31536000, immutable`, `ETag`, `Content-Length` and `Accept-Ranges:
none`. The edge's `cacheable` profile adds the security headers.

## Annex C — The manifest member

An excerpt of `GET /api/ui/manifest` (the other members are spec p2/09a's, p2/33's and p2/41's):

```json
{
  "data": {
    "type": "ui-manifests",
    "relationships": {
      "moduleBundles": { "data": [ { "type": "ui-module-bundles", "id": "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b" } ] }
    }
  },
  "included": [
    { "type": "ui-module-bundles", "id": "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b",
      "attributes": {
        "moduleId": "acc-example",
        "version": "1.1.0",
        "manifest": "/ui/modules/acc-example/3f9a…64 hex…/ui-manifest.json",
        "integrity": "sha256-<44 base64>",
        "exposes": {
          "acc-example.plan-card": { "kind": "block", "contract": {
            "version": "1.0.0",
            "props": { "type": "object", "additionalProperties": false,
                       "properties": { "plan": { "type": "string", "maxLength": 80 } } },
            "slots": [], "events": [] } },
          "acc-example.resend": { "kind": "action", "contract": null }
        }
      } }
  ]
}
```

The resource has no `links.self`: it is a view of the install, not an addressable record. No contract is ever read from the bundle: a descriptor reaches the browser only through this member, compiled. The
install itself is `tenant-modules/{id}` (spec p4/03).

## Annex D — Checks on a module bundle

**Loader checks** (kn-shell, before any request for a module ref):

| # | Check |
|---|---|
| L1 | `moduleId` matches the module id grammar and is not a reserved id (C24) |
| L2 | `manifest` is exactly `/ui/modules/<moduleId>/<hex>/ui-manifest.json`, and `<hex>` is the hex of `integrity` (an SRI `sha256-…`) |
| L3 | Every `exposes` key starts with `<moduleId>.` and matches the component key grammar; every kind is `block` or `action` |
| L4 | No `exposes` key is a key of the shell's registry, compiled table or first-party bundle map |
| L5 | After the manifest loads: its `exposes` keys and kinds equal the ref's, its `name` is `moduleId`, its `version` is the ref's; every `block` of the ref has a contract, and every `action` none |
| L6 | Every file URL, resolved against the manifest's URL, is under `/ui/modules/<moduleId>/<hex>/assets/` |

**Plan checks** (kn-core's `ui` contributor; blocker `MODULE_UI_INVALID`, pointer `/ui`):

| # | `meta.problem` | When | Members |
|---|---|---|---|
| U1 | `EXPOSE_KIND` | an expose of kind `page` or `chrome` | `key` |
| U2 | `EXPOSE_KEY` | an expose key outside `<moduleId>.` or off the component key grammar | `key` |
| U3 | `SHARED_SPECIFIER` | a `shared` specifier that is not on the module surface | `specifier` |
| U4 | `SHARED_NAME` | a name the surface does not list for its specifier | `specifier`, `names` |
| U5 | `SHARED_RANGE` | a range the platform's surface version does not satisfy | `specifier`, `range`, `surfaceVersion` |
| U6 | `DESCRIPTOR_MISSING` | an expose with no `components` item of the same key in the package | `key` |
| U7 | `EXPOSE_MISSING` | a `components` item with no expose of the same key, or a package with `components` and no `ui` | `key`, `file` |
| U8 | `PLACEMENT` | placements empty, holding `route`, mixing `record-action` with another, or not matching the expose's kind (C14) | `key` |
| U9 | `DESCRIPTOR_CODE` | `codeExport` or `bundle` not null | `key` |
| U10 | `BUNDLE_BUDGET` | the bundle passes the `modules.ui.*` limits of spec p4/01 C19 at the current values (a lowered limit after the fetch) | `limit` |

A tenant version with a `ui` is not checked here: it keeps `MODULE_CAPABILITY_UNSUPPORTED` (C1).
That branch of the contributor is the one slice 14 replaces (built by spec [p4/14](14-isolated-module-ui.md) C17: U1, U2,
U6–U10 and I1–I5, `consent.ui.runs: "isolated"`).

A component's descriptor is also validated against `component.v1` by the `components` type
validator, as every package row is (spec p2/09 P1). That failure is the plan's ordinary item error.

## Annex E — `registerComponent` and `knModule`

```ts
// src/components.ts: the module's components entry
import { registerComponent } from '@kn/shell-api';
import { PlanCard } from './PlanCard.tsx';
import { resendAction } from './resend.ts';

export const planCard = registerComponent('acc-example.plan-card', PlanCard);
export const resend = registerComponent('acc-example.resend', resendAction);
```

```ts
// vite.config.ts
import { knModule } from '@kn/mfe-vite';
export default defineConfig({
  plugins: [react(), knModule({ id: 'acc-example', version: '1.1.0', components: 'src/components.ts',
    descriptors: 'src/descriptors', outDir: 'dist/ui', componentsOut: 'package/records/components.json' })],
});
```

A block's component takes `ModuleComponentProps`: the view runtime's component props (spec p2/29) without the record form's controls, which are first-party: `testId`, `nodeId`, `storageKey`, `props` (resolved and checked against its contract), `slots` (each filled slot's rendered children), `on` (the handlers of the events the node wires) and `pending`. A record action is a `RecordAction` (spec p2/09a).

`registerComponent(key, value)` returns `Object.freeze({key, kind, value})`. `kind` is `block` when
`value` is a function or a React exotic component, and `action` when it is a `RecordAction`. Any
other value throws. The shell's loader checks the expose's export is that object, with the
expose's key and kind (C9).

`knModule`'s checks (each fails the build with its number):

| # | Check |
|---|---|
| M1 | Every export of the components entry is `export const <name> = registerComponent('<literal key>', …)` |
| M2 | Each key starts with `<id>.`, matches the component key grammar, and is registered once |
| M3 | Each registered key has exactly one descriptor in `descriptors` (by `key`), and each descriptor one registration |
| M4 | Each descriptor validates against `component.v1` and follows C14 |
| M5 | Every shared import is a module-surface specifier and name; `shared[spec].range` is `^<major>.<minor>` of the vendored surface |
| M6 | No module of a shared-list package is inside a module chunk (spec p2/09a B2) |
| M7 | No dynamic `import()` (spec p2/09a B8), no namespace import or `export *` of a shared specifier |
| M8 | No chunk holds the string `"propsSchema"` (spec p2/09 C7) |
| M9 | `componentsOut` equals a fresh generation under `--check` |

## Annex F — kn-shell build checks added

| # | Check |
|---|---|
| B4 (changed) | The one inline import map's `scopes` has exactly one key, `/ui/modules/`. Every scope value is an existing `/ui/shell/assets/` file. Every top-level `imports` specifier is in the scope, mapped to its module facade when it is on the surface and to the refusal stub otherwise. The hash include covers the whole map |
| B15 | Each module facade exports exactly the vendored surface's names for its specifier, and the shell's installed package exports each of them |
| B16 | The module facades' bytes (their entries plus the chunks only they reach) are at most the figure measured in this slice's kn-shell PR plus 4%, recorded in `check-bundles.mjs` (spec p2/09a D9's rule) |

## 9. Review

The reviewer bot reviewed this spec and its cases at `5381406` (kn-dev PR 518): 2 blockers, 5
major, 15 minor. Every finding is accepted, and each answer below names where the fix is.

| Finding | Answer |
|---|---|
| 1 (blocker) Same-origin code reaches every workspace the person is signed in to and, for a platform admin, `/api/admin/**`; the disclosure understated it; C20's security reason was false | Accepted. C2 now says registration is platform-wide trust and lists the reach (other workspaces' tokens in `localStorage`, refresh through the issuer, platform administration). The exact sentence is `consent.ui.disclosure` and the registration's `meta.disclosure` (p4/01 C18 pointer, §7), and the same-origin case asserts both word for word. C20's reason is now an API shape. D10. |
| 2 (blocker) `ui-messages` as `moduleWrite: user` cannot apply under kn-core's tenant prefixes | Accepted. C13 specifies the change for `ui-messages`, `ui-routes` and `ui-slot-assignments`: a created name in module `<id>`'s namespace is admitted only in that module's own package apply, and a module key's placeholders come from its package. Pointers in p2/33 R18, p2/34 R14, p2/41 → Copy and p4/03 C7; C24 adds the core test that no shipped key is `module.<x>.<more>`. The new case `a module's apply writes its namespace, and the tenant's own writes there are refused` reads the applied message and route back and sees both tenant writes refused. D12. |
| 3 (major) The public file route reads Postgres per request, 404s included, with no index, no coalescing and no outage answer | Accepted, with an index in memory instead of a database index. C6: each process keeps a UI file index of every registry version with a `ui`, loaded by a startup task and rebuilt only in the `ConfigChanged` handler of `kn.config.module-versions.changed` (rule 3). A miss reads nothing; concurrent misses of one digest share one read; a store failure is `503 no-store` (C3, Annex B). The reload reads the whole registry, bounded by `modules.registry.max-versions`, so no index migration is needed. Tests in §6 (C3, C6). D11. |
| 4 (major) "a key with a catalog row that no ref exposes" needs the catalog at render; the §6 C10 test contradicted C10 | Accepted the second option. C10's rule uses only the manifest and the view: a key whose first segment is not a first-party owner and that no ref exposes renders `module-unavailable` without Retry. §6's C10 test now says the same. |
| 5 (major) A module can no longer ship a page reachable from navigation | Accepted. R12 keeps the job. `ui-routes` is `moduleWrite: user`, with names under `<id>.` and paths under `/m/<id>` (C13); a setup route with a `setupCategory` is on the hub. Menus stay the tenant's layout, recorded in §4. Core tests that no seeded path starts `/m/`. |
| 6 (major) Built specs' rules are relaxed without amendment | Accepted. §7 lists each amended rule, with R7's narrowed form, and this PR adds the pointers: p2/29 R7, p2/09a D7 and D10, and kn-protocol's `ui-bundle-manifest` `name` description. |
| 7 (major) Two of C1's enforcement points are outside the security paths; the CODEOWNERS claim was wrong | Accepted. The status line and §8 add kn-core `crates/core-api/src/ui_manifest.rs`, kn-shell `src/pages/viewBlocks.ts`, `src/router/recordActions.tsx` and `src/views/moduleBlocks.tsx`, and kn-sdk-web `packages/mfe-vite/**` and `packages/shell-api/**` to rule 10 and each repo's CODEOWNERS. C19 now says kn-shell's `/packages/mfe-vite/` line moves and `/packages/shell-api/` is new. |
| 8 (minor) `useMessages` on the surface lets a module set copy for any key | Accepted. It moved to `@kn/shell-api/setup` (C20); a module ships `ui-messages` rows and reads them with `useT`. The kn-sdk-web test checks the root does not export it. |
| 9 (minor) Core's `module.actor` and module ids `tenant`, `label` collide with namespaces | Accepted. C24 reserves `tenant` and `label` (p4/01 C7 pointer, the fixture covers all five) and adds the core test that no shipped key has the form `module.<x>.<more>`; `module.actor` has two segments, so it stays. |
| 10 (minor) C15 said "plan hook only" and "enable reruns them"; p4/03 C23 had no pointer | Accepted. C15 says the checks run in each install, upgrade and enable plan; p4/03 C23 gains the pointer. |
| 11 (minor) `kn_core::modules_it::…` and `kn_core::metrics::tests` do not exist | Accepted. §6 uses `kn_core::authz_it::module_ui::…` (a new module beside p4/01's `module_versions`) and `core_modules::ui_files::tests::metrics_have_no_tenant_or_module_label`. |
| 12 (minor) C23, R2 and R7 had no test or reason | Accepted. R2: the upgrade case now checks the plan's `consent.ui.sha256` is the new bundle's and `widened` holds kind `ui`. C23: kn-sdk-web's new release check. R7: the `packages/shell-api` tests, with the C20 row. §6 says why none of them is black-box. |
| 13 (minor) `component-source` changes `kn.component-spec` and needs copy keys under the skew checks | Accepted. C16 names the minor version and both keys; §7 lists them under the catalog and copy skew checks. |
| 14 (minor) C3's methods sentence contradicted itself | Accepted. Methods have their own sentence (`405` from the edge, with `Allow`), and Annex B lists the answer. |
| 15 (minor) The Trusted Types guidance pointed at a path that does not exist | Accepted. C23 says a module uses no HTML or script sink and renders through React; the shell's `default` policy refuses scripts and script URLs. |
| 16 (minor) U8 was never raised, and U3 numbered three problems | Accepted. Annex D gives each problem its own number (U1–U10), and the tenant-version branch is a note under the table. C15, X1, X3 and the cases follow. |
| 17 (minor) `exposes` would need a blob read per install per manifest request | Accepted. C7 reads each install's `uiSha256` and `exposes` from C6's index, so the manifest reads no blob (`::the_manifest_reads_no_blob`). |
| 18 (minor) The tenant-version case's 404 could not tell a refused digest from an unknown module | Accepted, with a different control, because p4/01 C7 refuses a tenant fetch of an id the registry holds. The case registers another module and sees its file served, then sees the tenant version's files `404` under the tenant module's id and under the registered module's id. |
| 19 (minor) A view created by a negative `postView` would leak and block cleanup | Accepted. `postView` hands any `201` to cleanup, as the client that made it. |
| 20 (minor) `withComponents` is unused | Accepted. Removed from `support/ui.ts` and the case options. |
| 21 (minor) `waitForTimeout(3_000)` is the negative check | Accepted. The member case waits for the manifest read, the heading and network idle; the tampered case waits for the unavailable status, Retry and network idle. Neither sleeps. |
| 22 (minor) Retry's reload discards unsaved state | Accepted. Retry calls `location.reload()` only on a person's click and only when the ref is unchanged, so `beforeunload` runs and the view builder's guard asks first (C10, D6). The tampered case checks the one reload; kn-shell's test checks the guard. |
