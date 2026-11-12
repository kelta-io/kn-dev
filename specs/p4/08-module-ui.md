# P4.08 — Module UI: pinned bundles served same-origin, module components in the catalog, the module UI SDK

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-11).
> Security slice: the spec gets the reviewer bot, and its answers are in §9. Code PRs touch
> security paths: kn-shell `src/boot/**` (the loader's module refs), `index.html` (the import
> map's scope), `package.json` and `pnpm-lock.yaml` (the two packages become git dependencies);
> kn-sdk-web `packages/mfe-vite/**` and `packages/shell-api/**` (moved from kn-shell, with their
> CODEOWNERS lines) and every `package.json`; kn-core `crates/core-modules/` (the file route, the
> `ui` contributor, the package name and host-row rules) and `crates/core-authz/` (the safe-mode
> manifest's empty member). They merge on green under rule 10's Phase 4 exception, and each PR body names the
> security paths it touches.
> **Repos:** kn-shell, kn-sdk-web, kn-core, kn-protocol, kn-dev (`acceptance/modules/`,
> `scripts/distribution.py`) · **Extractor session:** the p4/08 extractor session, 2026-11-11
> (started by the Phase 4 planner session) · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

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
5. **The package and catalog rules**: `moduleWrite` on `components`, `ui-views` and
   `ui-slot-assignments`, the module namespace for their names, the descriptor rules, the `ui`
   contributor's plan checks, the breaking-change rule on upgrade, and host rows that are never left
   to the tenant (C13–C18).
6. **The SDK move** and its new parts: `registerComponent`, `knModule`, `packModule` (C19–C23).
7. **Reserved module ids** `kn`, `core` and `shell` (C24), and a cache setting (C25).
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

## 3. Deliberate changes

### The trust seam

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Same-origin is for registered versions only** (Q1). The trust decision is one fact: the installed version is a row of the platform registry (`tenant_module.module_version_id` is set, spec p4/03 C1). Three parts enforce it, each on its own. (a) The file route (C3) reads only the registry store. A tenant version's UI has no URL on the app origin. (b) The manifest's `moduleBundles` (C7) is built only from installs whose `module_version_id` is set. (c) The loader (C9) accepts a module ref only under `/ui/modules/`, and only from the manifest. The `ui` contributor (spec p4/03 C10) lifts `MODULE_CAPABILITY_UNSUPPORTED` at `/ui` only for a registered version. A tenant version keeps the blocker until slice 14 (X1). | yes | Same-origin code acts as the signed-in user. Only code the operator vouched for may do that. A tenant version's code may be anyone's. Serving it on the app origin at any path would let an injection anywhere on that origin run it, because the shell's CSP is `script-src 'self'`. |
| C2 | **Same-origin code is trusted code.** A registered module's UI can do what the signed-in user can do: read and write through the API, and read the page. The module surface (C12) is a compatibility contract. It is not a sandbox. The install plan's consent says it: `consent.ui` is `{sha256, runs: "same-origin", components}` (spec p4/03 Annex B, `components` added: each component's key, display name and placements), and it carries the disclosure "This module's screens run inside Kelta with the access of whoever opens them." Slice 09 shows it. No grant bound applies to the UI, because the UI never holds the principal's token: it runs as the user. | yes | The admin consents knowing what the code can do. A check that pretends to contain same-origin code would be false comfort. |

### Serving

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **The file route.** kn-core answers `GET` and `HEAD` `/ui/modules/{moduleId}/{uiSha256}/{file}` (Annex B). `{file}` is `ui-manifest.json` or an asset path that manifest lists (`assets/<name>.js`). The route finds a registry version with that `moduleId` and `uiSha256`, through the labelled platform read `module-ui-read` (withdrawn versions included: a withdrawn version keeps serving its installs, spec p4/03 C26). It resolves an asset through the stored UI manifest's own `files`: the SRI digest there names the blob. Anything else is `404`: an unknown module or digest, a tenant version's digest, a path the manifest does not list, `index.html`, or any other method (`405` at the edge's method list). The answer is a file, not a JSON:API document (CLAUDE.md rule 2: static UI files are files). | yes | R1. The URL names the bytes, so a new bundle is a new URL (R2). One lookup path, and only the registry's blobs are reachable. |
| C4 | **Headers.** The content type comes from a closed table, never from the fetched header (spec p4/01 C13): `ui-manifest.json` is `application/json`; `.js` is `text/javascript; charset=utf-8`. Both files are `Cache-Control: public, max-age=31536000, immutable`: the path holds the manifest's digest, and the manifest pins each asset. `ETag` is `"<the file's sha256 hex>"`, and a matching `If-None-Match` answers `304`. No `Content-Encoding`. A `404` is `Cache-Control: no-store`. The edge route's profile is `cacheable` (`nosniff`, `default-src 'none'`, `frame-ancestors 'none'`, no `Cache-Control` override). | yes | Today's file is `no-cache` under one URL (`MC:494-499`), so every load revalidates. A content-addressed URL caches for good. `nosniff` and a `text/javascript` type mean a browser that opens the file shows text and runs nothing. |
| C5 | **Public and tenantless,** like the setup bundle (spec p2/09a D2). The edge route `core.ui.modules`: base `root`, `tenant: false`, path `/ui/modules/**`, `GET` and `HEAD`, target `kn-core`, auth `public`, profile `cacheable`. It is a row of core's package (`routes.json`). `ui` is a tenantless literal (spec p1/11), so the path never resolves a tenant. | yes | An ES-module fetch carries no token. The files are static code with no data, the same for every tenant. A registered version is code the operator vouches for, and a module's UI must hold no secret, as its manifest holds none (spec p4/01 R7). A browser loads a module's files only when its tenant's manifest lists it (C7). |
| C6 | **A bytes cache.** The route reads blobs through `ModuleBlobs` and keeps them in a process cache keyed by digest, bounded by `modules.ui.cache-bytes` (C25; least recently used out first). The version lookup runs on every request (one indexed read on `(module_id, ui_sha256)`), so a deleted version stops serving at once. Cached bytes are content-addressed and cannot be stale. The cache holds no configuration, so rule 3 does not apply. | no | Every browser of every tenant that installs a module asks for the same few files. Postgres holds the blobs (design call 8), so the cache keeps those reads off the database. |

### The manifest

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C7 | **`moduleBundles`** (`GET /api/ui/manifest`, spec p2/09a; Annex C). A new to-many relationship to included `ui-module-bundles` resources, ordered by `moduleId`. One resource per install of the tenant whose version is a registered version with a `ui`, and whose status is `active` or `pending` (spec p4/03 C21: like the wasm bindings, a UI needs nothing from the module's server). Its `id` is the install's id. Its attributes are `moduleId`, `version`, `manifest` (the path `/ui/modules/{moduleId}/{uiSha256}/ui-manifest.json`), `integrity` (the SRI form of `uiSha256`) and `exposes`: each key of the stored UI manifest with its `kind` and, for a `block`, its `contract`. A contract is what the view runtime checks a node against (`ViewComponentContract`, spec p2/29 R5): the tenant's `components` row's `version`, its `propsSchema` without author-only keywords as `props`, its slots' `name` and `multiple`, and its events' names. Core compiles it with the rule kn-shell's catalog uses for setup blocks (`blockContracts`), and kn-protocol's vectors keep the two in step. An `action` has `contract: null`. Install facts are read in the request's `TenantTx`. The registry facts are read through `module-registry-read` (spec p4/01 C15) and joined in memory, bounded by `quota.module-installs`. Every caller with `API_ACCESS` gets the same list. The stamp (`version`, spec p2/33 R25) covers it. `GET /api/ui/safe/manifest` (spec p2/41 → Recovery) always answers it empty: safe mode runs no module code. | yes | R3, R5: the list comes from the read boot already makes (spec p1/11 boot step 6, no sign-in loop). R10: an uninstalled or disabled module leaves the list. The shell needs the pins before it can load anything (spec p2/09a D5: module bundles come from the server). |
| C8 | **`manifest.changed` on install changes.** Core sends the realtime frame (spec p2/33 R26) after each `kn.config.tenant-modules.changed.<tenantId>` (spec p4/03 C19: every apply, enable, disable, and every notice settle that changes `status`). `components` changes are watched already (spec p2/33 → As built). An open tab re-reads the manifest. A node whose module ref changed or left remounts and resolves again (C10). | yes | Rule 3 for the browser: one feed, so every tab sees an install, an upgrade or a disable without a reload. |

### Loading (kn-shell)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **One loader, two sources.** `src/boot/bundles.ts` keeps the build-time refs of first-party bundles as they are. It also takes module refs from the manifest, replaced at each re-read. A module ref is accepted only if it passes L1–L6 (Annex D). A refused ref is dropped and logged once, with no value from its body. It never reaches `fetch`. A module load follows spec p2/09a's steps: the manifest by `integrity` (and re-hashed), its schema, its `name` and `version`, its `shared` against the module surface (C12), a `modulepreload` with `integrity` for each file, then `import()`. The export must be the value `registerComponent` returned for that key and kind (C21). | yes (requests) | R1, R11: one tested path for every bundle, pinned from the server's answer down to every byte (spec p2/09a D7: "Phase 4 module bundles … have only the hash as their pin, and the same tested path serves both"). |
| C10 | **Key resolution, lazy and isolated.** A view node's type, a slot assignment's component or a record action key resolves in this order: (1) the shell's compiled table and registry (`kn.*`, `shell.*`); (2) first-party bundles, under spec p2/41's setup rules, unchanged; (3) a module ref, only for a key whose first segment is that ref's `moduleId`. A module key resolves to a registry entry made from the ref: its `contract` (so the runtime checks the node as it checks a compiled one), `bundle: null`, and a component that loads the module's code. Any view may hold a module key: app or setup, a route's, a slot's, or a record detail's actions (the module loader is given to every `ViewRuntime` and to the record-actions provider, not only to setup rows). A module's files load on the first render of a node that names one of its keys, never at boot and never on a page that places none. A failure is that node's alone: `view-node-<id>-module-unavailable` (`role="status"`, a Retry button `view-node-<id>-module-retry`), the siblings render, and the page never reloads by itself. Retry re-reads the manifest. If the node's ref is unchanged, Retry reloads the document, because a browser keeps a failed module fetch for the document's life; it is a person's click, never automatic. A module key with a catalog row that no ref exposes (its install is disabled, failed, or not yet re-read) renders the same status without Retry. | yes | R4, R6. A member who opens no page with a module component downloads no module code (spec p2/09a's rule). An automatic reload would heal nothing: a module bundle is immutable, and shell skew is healed by the shell's own chunk guard and the manifest re-read. A reload per failure would let one broken module put every page that places it into a loop. |
| C11 | **The import map's module scope.** The one inline import map (spec p2/09a) gains `"scopes": {"/ui/modules/": {…}}`. The scope maps each module-surface specifier to its module facade (`/ui/shell/assets/shared-module-<name>-<hash>.js`). It maps every other specifier of the top-level `imports` to one refusal stub (`/ui/shell/assets/shared-module-refused-<hash>.js`), which throws when it is evaluated. So a module that imports a first-party-only specifier fails to link instead of reaching a first-party facade. A module facade exports exactly the surface's names (B15). The module facades are entries of the shell build outside the end-user graph, so B5's budget does not change. Their own size has the budget B16 (Annex F). Both kinds of facade re-export the same chunks, so the shell, its bundles and every module run on one React. The map stays static, inline and pinned by its CSP hash (B4, `{scriptHashes}`). | yes (HTML, assets) | Spec p2/09a D4 left "the public surface that third-party modules may import, with its own budget" to Phase 4. A scope keeps first-party facades exact (the end-user budget), gives modules a wider stable surface, and needs no second import map (spec p2/09a D3). |

### The module surface

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C12 | **`ui/module-surface.json`** in kn-protocol (schema `schemas/ui/module-surface.v1.schema.json`; initial content: Annex A). For each specifier a module may import from the shell, it holds a contract `version` (semver, from `1.0.0`) and its `exports`. kn-protocol's `npm run check` compares it with `main`: an added name needs a higher minor, and a removed name needs a higher major. kn-shell vendors it, and its build makes the module facades and the loader's constants from it. kn-core vendors it for the plan's checks (C15). kn-sdk-web vendors it for `knModule` (C21), and its tests check that each package exports every name the surface lists. A module bundle's `shared[spec].range` is `^<major>.<minor>` of the surface version it built against, never a package version. `python3 scripts/distribution.py check` fails unless the pinned kn-shell's copy equals, byte for byte, the pinned kn-core's copy, as for the component catalog (spec p2/09). | yes | Rule 9: a cross-repo interface lives in kn-protocol. A surface version, not a package version, is the compatibility contract, so a routine kn-sdk-web release does not break every module (a `^0.30` range would). |

### Packages and the catalog

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **What a module package may hold for its UI** (spec p4/03 C7's allowlist). `components` is `moduleWrite: host`: a read-only catalog, written as `PlatformWriter::MODULE_HOST` with `owner` `module:<id>`. `ui-views`, `ui-slot-assignments` and `ui-messages` are `moduleWrite: user`: written as the consenting admin, so spec p2/29's view validation, p2/34's slot rules and p2/41's setup and message rules (`VIEW_SETUP_CODE`, setup-grade areas, placeholders) apply with the admin's authority, and a tenant may edit a module's copy as it edits packaged copy. Every item's natural key is in the module's namespace: a component's `key`, a view's `name` and a slot assignment's `name` start with `<moduleId>.`; a message's `key` starts with `module.<moduleId>.` (the message key grammar allows no hyphen in its first segment, and tenants may create only `tenant.` and `label.` keys). A module's record action names such a key as its `labelKey`, and its blocks read their copy with `useT`. Any other key is the blocker `MODULE_NAME_NOT_ALLOWED` at `meta.type`, `meta.key` and `meta.file`. A module page is a view: the shell opens it at `/app/views/:view` (spec p2/29), and a tenant may add a route or a menu item that points at it. | yes | README design calls 1 and 9. A namespace keeps a module from adopting a tenant's view by accident (spec p4/03 C8) and from taking a name another module or a later core release uses, as module permission names do (spec p4/03 C7). |
| C14 | **A module component's descriptor** is `component.v1` (spec p2/09), with these rules: `codeExport` and `bundle` are null (a module component is loaded by key, never imported by other code); `placements` is non-empty and holds only `view`, `slot` and `record-action`; `record-action` comes alone, because an action is not a block. `route` is refused: a module page is a view (C13), so the view builder can edit it. An expose of kind `block` has a descriptor with `view` or `slot`, and an expose of kind `action` has one with `record-action`. | yes | R6, R9. Spec p2/41 made every setup screen a view. A module's screens follow the same rule. |
| C15 | **The `ui` contributor** (spec p4/03 C10, X6) has a plan hook only. At each install, upgrade and enable plan of a registered version with a `ui`, it reads the stored UI manifest and the package's `components` items, and it runs U1–U9 (Annex D) against the running platform's module surface. A version of either source with `components` items and no `ui` gets U5. A tenant version with a `ui` gets `MODULE_CAPABILITY_UNSUPPORTED` alone (C1). Each failure is the blocker `MODULE_UI_INVALID` with `pointer` `/ui`, `meta.problem` and the problem's members. It writes nothing at apply: the component rows are package rows (C13), and the manifest reads the install's status (C7). The checks never run at fetch. Spec p4/01's fetch stores what a version pins, and whether a bundle fits this platform's shell is known only at install, since a platform upgrade can change the surface. Enable reruns them, as it reruns the other tenant and catalog checks (spec p4/03 C23). | yes | Spec p4/03 D5: an install never claims a capability nothing runs. An admin learns before consent that a bundle would not load. |
| C16 | **Module components in the catalog.** An install writes its components rows under its package key `module:<id>` (spec p4/03 → Terms), so each row's provenance names the module and the installed version. `GET /api/components` lists them in that tenant only. The catalog page (`core.components`, spec p2/41) lists them, and its detail block `kn.component-spec` gains the part `component-source`: "Provided by <module name> <version>", or "Kelta" for a core row, from the row's provenance (spec p2/08 `config-items`). An upgrade updates the rows (a host row is never tenant-edited). A disabled install keeps them: its placements render `module-unavailable` without Retry (C10), and enable brings the code back in place. An uninstall removes them (C18). | yes | R9 and the job of today's plugins page (spec p2/09 C6). The catalog describes what is installed; whether its code runs right now is the install's status. |
| C17 | **No breaking change under a kept key.** An upgrade plan compares each component the old and the new package both hold, with spec p2/09 K8's rules (shared vectors, §7). A contract change without a higher `version` is the blocker `MODULE_COMPONENT_BREAKING` with `meta.key` and `meta.changes`. A breaking change (a removed prop, event, slot or test-id part, a new required prop, a narrowed type or enum, a removed placement) is that blocker at any version. A breaking change ships a new key, and the module keeps the old one while views place it (spec p2/29 Q3: distinct keys per major). | yes | Spec p2/29 R16: old valid views keep rendering across catalog updates. The tenant's views are the tenant's, so a module may not break them by an upgrade. |
| C18 | **A host row is never left to the tenant.** On an uninstall, or on an upgrade that drops it, a `moduleWrite: host` row that a surviving row references with a restricting edge is the blocker `MODULE_ROW_IN_USE`, with `meta.type`, `meta.key` and `meta.dependants` (each `{type, key}`). For a component, that is a view or a slot assignment the tenant kept that places it. The admin removes the placement, or deletes the view, then plans again. This changes spec p4/03 C27's `in-use` rule for host rows only (§8). A removed permission still takes its grant rows with it, as a cascade (spec p4/03 C27). | yes | A kept catalog row would describe code that no longer exists, stay read-only for good, and be adopted by a later reinstall, which then never updates it (spec p4/03 C8: an adopted row is `keep` at every upgrade). A blocker that names the placements is honest about what the uninstall breaks. |

### The SDK

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **The move.** `@kn/shell-api` and `@kn/mfe-vite` move from kn-shell's workspace (`packages/shell-api`, `packages/mfe-vite`) to kn-sdk-web's (`packages/shell-api`, `packages/mfe-vite`), with their tests and CODEOWNERS lines. They are versioned and tagged with kn-sdk-web's other packages. kn-shell installs them as pnpm git dependencies at kn-sdk-web's tag, as it installs `@kn/ui`, and deletes its copies in the same change. The shared list (`SHARED_SPECIFIERS`) moves with `@kn/mfe-vite`. | no | README row 08; spec p2/09a's deferral ("when the first module builds against them"). One copy, released where module authors already get `@kn/ui`, `@kn/blocks` and `@kn/sdk`. |
| C20 | **`@kn/shell-api`'s root is the module surface.** The root export holds what a module may use: `registerComponent`, `useWorkspace`, `usePermissions`, `useRouteTable`, `useNavigation`, `useMessages`, `useCollections`, `mayOpen`, `byOrderThenName` and the types (`ModuleComponentProps`, `RecordActionProps`, `RouteRow`, …). The first-party members move to the subpath `@kn/shell-api/setup`: `ShellApiProvider`, `useIssuer`, `useLocalStorage`, the chrome parts, `SetupHost`, `SetupOutlet`, `MenuItems`, `CommandPalette`, `ChromeSlots` and `useRegionItems`. `@kn/shell-api/setup` is on the first-party shared list and never on the module surface. The setup bundle and the shell change their imports in the move. | yes (to authors) | A module author's types show only what a module may call. `useIssuer` mints claim links, and a module never may. |
| C21 | **`registerComponent(key, value)`** (Annex E) returns a frozen `ModuleComponent` (`{key, kind, value}`): `kind` `block` for a React component, `action` for a `RecordAction`. A module exports one per component from its components entry. It takes the key, not the descriptor: the descriptor stays a data file beside the code (`src/descriptors/<name>.json`) and reaches the package, never a chunk (spec p2/09 C7). **`knModule`** (`@kn/mfe-vite`) builds a module's UI. It reads the `registerComponent` calls of the components entry statically and the descriptors, runs M1–M9 (Annex E), and writes `ui/ui-manifest.json`, `ui/assets/*` and `package/records/components.json` (sorted by key, spec p2/08's canonical pretty form). `knModule --check` fails when the committed `components.json` differs from a fresh build. | yes (to authors) | R7. One source gives both pinned files, so the bundle and the package agree by construction, and core's checks (C15) agree with the build's. |
| C22 | **`packModule`** (`@kn/mfe-vite`, also the bin `kn-module-pack`) makes a publishable module directory from `kn-module.src.json` (the manifest without digests), `package/` and `ui/`: `kn-module.json` with `package.sha256` and `ui.manifest.sha256` filled, `kn-package.json` (spec p4/01 C21's package document: files sorted by path, RFC 8785 canonical JSON) and `ui/`. Any static host serves the result (spec p4/01 C14). Its output equals kn-protocol's builder, byte for byte, on kn-protocol's vectors. | yes (to authors) | A module needs both pins to be correct before anyone can fetch it. One packer gives authors the bytes the platform checks. Slice 10's `kn-module` gives Rust modules the same (X3). |
| C23 | **Published for module authors.** Each kn-sdk-web `v*` tag releases both packages. A module repo installs them as pnpm git dependencies by path at a tag (`git+ssh://…/kn-sdk-web.git#vX.Y.Z&path:/packages/shell-api`), as kn-shell does, and gets `@kn/ui`, `@kn/blocks` and `@kn/sdk` the same way for their types. At run time every shared import comes from the shell's facades. kn-sdk-web's `docs/authoring/module-ui.md` is the author's guide: the surface, `registerComponent`, descriptors, `knModule`, `packModule`, the CSP and Trusted Types rules that same-origin code inherits (`require-trusted-types-for 'script'`: no `innerHTML` without the shell's policy), and how to test a module UI. The surface version (C12) is the compatibility promise, not the package version. | yes (to authors) | README row 08. Registry publication waits for the marketplace (Not in this slice). |

### Ids, settings, metrics

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **Module ids `kn`, `core` and `shell` are reserved** for every source: `422 MODULE_ID_RESERVED` with `meta.pointer` `/id`, as spec p4/01's `kn-` rule answers. This adds to spec p4/01 C7's rules, with a new Annex D fixture `catalog-owner-id` (§7). No seeded module uses these ids. | yes | They are the component catalog's first-party owner segments (spec p2/09). A module's component keys start with its id (C13), so a module `kn` could take a first-party key. |
| C25 | **Settings** (rule 1): `modules.ui.cache-bytes` (platform scope, `exposure: platform`), 0–1073741824, default 67108864. `0` turns the cache off. | yes | C6. |
| C26 | **Metrics.** `kn_module_ui_files_total{outcome}` (`served`, `not_modified`, `not_found`), `kn_module_ui_cache_bytes` (a gauge per process). No tenant or module label. | no | Operations. A public route's labels must not let anyone grow a series. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| One classic script per module that writes into a global registry (`__keltaComponentRegistry`) | replaced: ES-module bundles through the loader, keyed by the catalog (C9, C10) | `MB:11`, `:51` |
| `GET /api/modules/{id}/ui-bundle.js`, `no-cache` under one URL | replaced: the content-addressed file route (C3, C4) | `MC:485-501` |
| Loading every module's bundle for every signed-in user at sign-in | replaced: a module's files load when a node first needs them (C10) | `PC:421-446`; `MB:51` |
| Module field renderers (`registerFieldRenderer`) | a field's renderer is `field-types` data (spec p2/05); module field types are not in Phase 4 (README → Not in Phase 4). A module that shows a value its own way places its block in a view or a slot | `PS/registry/ComponentRegistry.ts:13` |
| `registerPageComponent(name, route, …)`: pages bound to a route | a module page is a view (C13, C14) | `PS/registry/ComponentRegistry.ts:48` |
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
- **D6. A failure stays in its node, with no reload.** Spec p2/09a reloads once because a
  first-party failure is usually rollout skew of the shell itself. A module bundle is immutable, so
  a reload cannot heal it.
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

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 14** isolates a tenant version's UI. It must not serve a tenant version's bytes under
  any path of the app origin that `script-src 'self'` admits, and its manifest member is separate
  from `moduleBundles`. It reuses the catalog rows, the descriptor and namespace rules (C13, C14),
  U1, U2 and U4–U9, `registerComponent` and `knModule`. The bridge replaces the module surface and
  U3.
- **X2. Slice 09** shows `consent.ui` (C2) in the consent dialog, with its disclosure.
- **X3. Slice 10**: `kn-conformance` runs U1–U9 on a module's UI against the vendored surface, and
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
| C24 | `module-ui.spec.ts › module ids kn, core and shell are reserved` |
| C1, C2, C15 | `module-ui.spec.ts › a registered version's UI runs same-origin, and a tenant version's stays a blocker` |
| C14, C15 | `module-ui.spec.ts › a bundle that does not fit the shell is a blocker for each problem` |
| C13 | `module-ui.spec.ts › package names outside the module's namespace are blockers` |
| C16, R9 | `module-ui.spec.ts › an install adds its components to the tenant's catalog only` |
| C7, R3, R10 | `module-ui.spec.ts › every signed-in user's UI manifest lists the bundle until it is disabled or uninstalled` |
| C7 | `module-ui.spec.ts › the UI manifest's stamp moves with each install change` |
| C13, C14 | `module-ui.spec.ts › a tenant view places a module component, and its props are validated` |
| C17 | `module-ui.spec.ts › an upgrade that breaks a kept component is blocked, and a new key is not` |
| C18 | `module-ui.spec.ts › an uninstall is blocked while a tenant view places the module's component` |
| C11 | `module-ui.spec.ts › the import map scopes /ui/modules/ to module facades and a refusal stub` |
| C9, C10, R6, R8 | `module-ui.spec.ts › (browser) a view renders a module block from its pinned files on the shell's React` |
| C10 | `module-ui.spec.ts › (browser) a member's page that places no module component loads no module file` |
| C9, C10, R4, R11 | `module-ui.spec.ts › (browser) a tampered module file never runs, and the rest of the view renders` |
| C16, R9 | `module-ui.spec.ts › (browser) the component catalog shows a module's component and where it comes from` |
| C8, C10, C16 | `module-ui.spec.ts › (browser) a disabled module's node turns unavailable in place, and comes back on enable` |

Client-visible behavior with no black-box case, and why: the module record action (C10, C14)
needs a record page whose view names a module action, which the browser cases cover only for
blocks; `/api/ui/safe/manifest`'s empty member (C7) needs a safe-mode entry; R5 holds by
construction (the refs come from boot step 6's manifest read). Each has its internal test below.

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C3, C4 | `core_modules::ui_files::tests::serves_only_listed_files_of_registry_versions` (the manifest, an asset, an unlisted path, a traversal `assets/../x.js`, a wrong digest, `index.html`), `::types_come_from_the_closed_table`, `::immutable_with_etag_and_304`, `::not_found_is_no_store`, `::withdrawn_versions_still_serve`, `::head_has_no_body` | kn-core |
| C1, C3 | `kn_core::modules_it::ui_files::a_tenant_version_is_never_served` (a tenant version with the same `uiSha256` as no registry row: `404`), `::lookup_is_a_labelled_platform_read` | kn-core integration |
| C5 | `kn_core::edge::tests::declared_routes_pass_the_validator` (`core.ui.modules`: root, tenantless, public, `GET`/`HEAD`, `cacheable`); `kn_core::routes::tests::route_table` (the new route) | kn-core |
| C6, C25, C26 | `core_modules::ui_files::tests::cache_is_bounded_and_keyed_by_digest`, `::zero_turns_the_cache_off`, `::a_deleted_version_stops_serving_at_once`; `kn_core::metrics::tests::module_ui_metrics_have_no_tenant_or_module_label` | kn-core |
| C7 | `core_api::ui_manifest::tests::module_bundles_lists_registered_active_and_pending_installs` (tenant versions, `failed`, `disabled`, no `ui`: absent), `::module_bundles_order_and_shape`, `::contracts_match_the_vectors`, `::actions_have_no_contract`, `::module_bundles_are_in_the_stamp`, `::safe_manifest_has_no_module_bundles`; `kn_core::modules_it::ui_manifest::registry_facts_by_labelled_read` | kn-core |
| C8 | `kn_core::modules_it::ui_manifest::tenant_modules_changed_sends_manifest_changed` (an apply, a disable, a settle) | kn-core integration |
| C9 | `src/boot/bundles.test.ts`: L1–L6 each refuse a ref before any request; a module manifest's integrity mismatch, then no preload; `name` or `version` other than the ref's; `shared` off the surface or out of range; a preload `error`, then no `import()`; an export that is not the `ModuleComponent` of its key and kind; refs replaced at a manifest re-read | kn-shell |
| C7, C10 | `scripts/check-catalog.test.mjs › block contracts match kn-protocol's contract vectors` | kn-shell |
| C10 | `src/views/moduleBlocks.test.tsx`: a node of a module key is checked against the ref's contract (a prop off it is the runtime's invalid placeholder); resolution order (a module key never shadows `kn.*`, `shell.*` or a first-party bundle key); a module key in an app view, a setup view, a slot and a record detail's actions; no request before a node needs it; `module-unavailable` with Retry, siblings rendered, no reload; a ref that left remounts the node to the unsupported placeholder | kn-shell |
| C11 | `scripts/check-bundles.test.mjs`: B4 (one inline map; `scopes` has exactly `/ui/modules/`; every value an existing `/ui/shell/assets/` file; every top-level specifier in the scope), B15 (each module facade exports exactly the surface's names), B16 (the module facades' budget), B5 unchanged | kn-shell |
| C12 | kn-protocol `npm run check`: `module-surface.json` validates; against `main`, an added name needs a minor and a removed one a major. kn-sdk-web `packages/shell-api/src/surface.test.ts › every surface name is exported by its package`. `distribution_test.py › module surface skew fails check` | kn-protocol, kn-sdk-web, kn-dev |
| C13 | `core_modules::package::tests::ui_types_have_module_write` (`components` host; `ui-views`, `ui-slot-assignments` and `ui-messages` user), `::ui_names_carry_the_module_prefix` (a message key under `module.<id>.`); `kn_core::modules_it::install::ui_views_run_as_the_admin_and_components_as_module_host` | kn-core |
| C14, C15 | `core_modules::contributors::ui::tests::u1_to_u9` (one failing fixture per problem, Annex D), `::only_registered_versions_lift_the_blocker`, `::checks_read_the_vendored_surface`, `::enable_reruns_the_checks`, `::apply_writes_nothing` | kn-core |
| C16 | `kn_core::modules_it::install::components_rows_carry_module_provenance`, `::disable_keeps_components_rows`; `mfe/setup/src/blocks/ComponentSpec.test.tsx › component-source names the module and version, or Kelta` | kn-core, kn-shell |
| C17 | `core_modules::plan::tests::component_compat_vectors` (kn-protocol `schemas/ui/component-compat-vectors.json`, shared with kn-sdk-web's K8 test) | kn-core, kn-sdk-web |
| C18 | `kn_core::modules_it::uninstall::host_row_in_use_is_a_blocker_with_dependants`, `::upgrade_dropping_a_used_host_row_is_a_blocker`, `::permission_grants_still_cascade` | kn-core integration |
| C19, C20 | kn-shell `scripts/check-bundles.test.mjs` (the moved shared list still drives B2, B3, B7); kn-sdk-web `packages/shell-api` tests (every hook throws outside the provider; the root exports exactly the surface's `@kn/shell-api` names; `/setup` holds the first-party members) | kn-shell, kn-sdk-web |
| C21 | kn-sdk-web `packages/mfe-vite/test/module.test.ts`: M1–M9 each fail a fixture module; a fixture builds `ui/` and `package/records/components.json`; `--check` fails on a stale file; no chunk holds `"propsSchema"`; `registerComponent` freezes and rejects a value of the wrong kind | kn-sdk-web |
| C22 | kn-sdk-web `packages/mfe-vite/test/pack.test.ts`: kn-protocol's package-document vectors byte for byte; filled digests match the files | kn-sdk-web |
| C24 | kn-protocol `scripts/validate.mjs` (Annex D fixture `catalog-owner-id`); `core_modules::manifest::tests::annex_d_fixtures`, `::catalog_owner_ids_are_reserved_for_every_source` | kn-protocol, kn-core |

## 7. Contracts touched

kn-protocol:

- `ui/module-surface.json` and `schemas/ui/module-surface.v1.schema.json` (C12, Annex A), with the
  version check in `scripts/validate.mjs`.
- `schemas/ui/ui-manifest.v1.schema.json`: the relationship `moduleBundles` and the included
  `uiModuleBundle` definition (Annex C). The description of `ui-bundle-manifest.v1` says that a
  module bundle exposes only `block` and `action`, with keys under its module id.
- `schemas/ui/component-compat-vectors.json`: descriptor pairs and the K8 verdict of each (C17).
- `schemas/ui/component-contract-vectors.json`: descriptors and the compiled contract of each (C7), which kn-core's compiler and kn-shell's `blockContracts` both pass.
- `schemas/module/examples/invalid/catalog-owner-id` with its `expectations.json` entry (C24).
- `errors.yaml`: the blockers `MODULE_UI_INVALID` (with Annex D's `meta.problem` values),
  `MODULE_NAME_NOT_ALLOWED`, `MODULE_COMPONENT_BREAKING`, `MODULE_ROW_IN_USE`.
- `schemas/modules/tenant-module-plan.v1.schema.json`: `consent.ui.components` (C2).
- Core's package: the route row `core.ui.modules` (C5); the setting `modules.ui.cache-bytes`
  (C25); `moduleWrite` on the `components` (`host`), `ui-views`, `ui-slot-assignments` and
  `ui-messages` (`user`) collection definitions (C13).
- No OpenAPI path: the route serves files (CLAUDE.md rule 2).

## 8. Docs to update

- kn-shell `CLAUDE.md` and `.claude/docs/bundles.md`: module refs, resolution, the scope and the
  module facades, the moved packages (git dependencies), B15 and B16.
- kn-sdk-web `CLAUDE.md` (package map: `packages/shell-api`, `packages/mfe-vite`; security paths),
  `.github/CODEOWNERS` (`packages/mfe-vite/**`, `packages/shell-api/**`), and the new
  `docs/authoring/module-ui.md` (C23).
- kn-core `CLAUDE.md` and `docs/modules.md`: the file route, the `ui` contributor, the name and host
  rules.
- kn-dev `CLAUDE.md`: rule 10's security paths gain kn-sdk-web `packages/mfe-vite/**` and
  `packages/shell-api/**`; `distribution.yaml` → the module surface skew.
- `acceptance/modules/README.md`: the status line, the browser variables, the inventory table
  (this PR).
- Changes to other specs in this PR: spec p4/03 C27 (a pointer: host rows in use are C18's blocker,
  not kept) and Annex B (`consent.ui.components`); spec p4/01 C7 (a pointer to C24's reserved ids).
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
| anything else under `/ui/modules/` | `404`, empty body, `Cache-Control: no-store` |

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
| L1 | `moduleId` matches the module id grammar and is not `kn`, `core` or `shell` |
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
| U3 | `SHARED_NAME` | a name the surface does not list for its specifier | `specifier`, `names` |
| U3 | `SHARED_RANGE` | a range the platform's surface version does not satisfy | `specifier`, `range`, `surfaceVersion` |
| U4 | `DESCRIPTOR_MISSING` | an expose with no `components` item of the same key in the package | `key` |
| U5 | `EXPOSE_MISSING` | a `components` item with no expose of the same key, or a package with `components` and no `ui` | `key`, `file` |
| U6 | `PLACEMENT` | placements empty, holding `route`, mixing `record-action` with another, or not matching the expose's kind (C14) | `key` |
| U7 | `DESCRIPTOR_CODE` | `codeExport` or `bundle` not null | `key` |
| U8 | `NOT_REGISTERED` | never raised as `MODULE_UI_INVALID`: a tenant version keeps `MODULE_CAPABILITY_UNSUPPORTED` (C1). Listed so the slice 14 contributor replaces exactly this branch | — |
| U9 | `BUNDLE_BUDGET` | the bundle passes the `modules.ui.*` limits of spec p4/01 C19 at the current values (a lowered limit after the fetch) | `limit` |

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

Pending: the reviewer bot's findings and their answers go here.
