# P2.09a — Setup MFE: first-party micro-frontend loading, setup UI out of the shell

> **Delivery update (2026-11-02):** Implementation merged, including kn-core#49 manifest route; the distribution includes the setup MFE stack. Full Phase 2 gate remains.
>
> **Amended by [p2/41](41-admin-as-views.md) (2026-11-06):** the boundary stays and the bundle stays, but a setup screen is a view: the bundle holds blocks, actions and the chrome's host, not pages. This text says what is built today and what 41 changes.
>
> **Status:** Implementation merged (2026-11-02); manifest route blocker resolved by kn-core#49. Full Phase 2 gate remains. (security: kn-shell `src/boot/**`, `index.html`, `nginx.conf`, `package.json`, `pnpm-lock.yaml`; kn-edge's response headers)
> **Repos:** kn-shell (the pnpm workspace, the `setup` bundle, `@kn/shell-api`, `@kn/mfe-vite`, the
> loader, the import map, the build checks); kn-core (`GET /api/ui/manifest`, the setup hub's key);
> kn-protocol (the two manifest schemas, the OpenAPI path, the `shell.setup` edge route, the
> `{scriptHashes}` placeholder); kn-edge (`{scriptHashes}`, `Kn-*` response headers removed);
> kn-dev (`acceptance/ui/`) · **Extractor session:** subagent of kn-dev orchestrator session,
> 2026-11-02 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA: `UI/` =
`kelta-ui/app/src/`. "Spec p1/11" is the catalog and shell spec; its terms (route row, chrome,
page-component key, registry, `shell` profile, boot step 6, `mayOpen`) are used as defined there.
"The shell" is kn-shell's entry and everything it loads for an end user; "the bundle" is the
`setup` bundle this slice builds.

## 1. Scope

Inventory rows: none.

No inventory row describes this job: today's Kelta has no setup bundle; it lazy-loads its admin
pages inside the one app build. The module half, ES-module bundles from modules pinned by hash,
stays with the Phase 4 row `core.modules.ui-bundles`, which reuses this slice's loader.

**The requirement** (Craig, 2026-11-02, verbatim): "we also need to ensure the setup UI is a micro
frontend. most users will never have access to it and there is no reason for their browsers to
even load any of that code".

This slice moves the setup UI out of the shell into its own micro-frontend, the `setup` bundle,
and builds first-party MFE loading:

- The browser of a user who may not open any setup route never requests a setup file. A unit
  test and a browser test prove it.
- The bundle is an ES-module build with its own `ui-manifest.json` and content-hashed chunks
  under `/ui/setup/`. The shell pins the manifest by hash, and the manifest pins each file by
  hash.
- Shared singletons (React, the router, React Query, `@kn/*`) come from the shell through an
  import map. They are never bundled twice.
- `GET /api/ui/manifest` returns only the routes the caller may open, so the setup routes, their
  chrome and their keys never reach a member's route table.

Phase 1's shell already gives each setup page its own lazy chunk (as `UI/App.tsx:165-167` does
today). Two gaps remain:

- Its entry still carries the setup chrome, the sign-in-link record action, and the hub's
  shortcut helpers (about 7 kB).
- Nothing stops the next setup page from being imported eagerly.

Phase 2 adds most of the platform's admin UI: the generated editors, the profile editor, the
component catalog, the menu and theme editors, Routes & Navigation, the view builder and the
packages page. This slice makes the boundary structural before they land. Each of those is a
seeded view of blocks (spec p2/41), and the blocks are what this boundary keeps out of the entry.

Gate suites moved: none of Phase 1's. Every Phase 1 `acceptance/ui/` setup case must keep passing
through the bundle. Two cases change their expectation when this slice is built: the member
case of `auth/unauthorized.spec.ts` (C3) and the `script-src` and inline-script assertions of
`shell/security.spec.ts` (C4). It adds `acceptance/ui/tests/shell/setup-mfe.spec.ts`.

### What this slice builds

1. **kn-shell becomes a pnpm workspace** (D1):
   - the shell at the root, as today;
   - `mfe/setup/`, the bundle;
   - `packages/shell-api/`, `@kn/shell-api`;
   - `packages/mfe-vite/`, `@kn/mfe-vite`.

   One `pnpm run build` builds the bundle first, then the shell. One image serves both. One
   version (kn-shell's) covers both.
2. **The split** (below): setup pages, the setup chrome, the setup record action, the hub's
   shortcuts and the setup messages move into the bundle.
3. **`@kn/shell-api`**: the narrow, context-based surface that bundle code uses to reach the
   shell. It is the only shell import a bundle may make.
4. **`@kn/mfe-vite`**: the Vite plugin a bundle builds with. It externalizes the shared
   specifiers, emits `ui-manifest.json`, and fails on a dynamic `import()`.
5. **The shared facades and the import map.** The shell build emits one facade entry per
   shared specifier, exporting exactly the names the bundles import. `index.html` carries one
   static inline import map that maps each specifier to its facade (D4).
6. **The loader** (`src/boot/bundles.ts`). It fetches a bundle's manifest against its pinned
   hash and checks the schema and the shared ranges. It preloads the bundle's files with
   `integrity`, imports the export, and handles failure (D7, D8).
7. **`GET /api/ui/manifest`** (kn-core). It returns the caller's openable routes and the setup
   categories they name, filtered by the caller's permissions. Boot step 6 reads it instead of
   the two generic reads (spec p1/11 Q8).
8. **The CSP hash.**
   - kn-shell's nginx sends `Kn-Script-Hashes` with each `index.html`.
   - kn-edge fills the new placeholder `{scriptHashes}` from it and removes every `Kn-*` header
     from upstream responses.
   - The seeded `shell` CSP becomes `script-src 'self' {scriptHashes}` (D3).
9. **Serving.**
   - The image's nginx serves `/ui/setup/ui-manifest.json` (`no-cache`) and
     `/ui/setup/assets/*` (immutable).
   - A new edge route, `shell.setup`, sends `/ui/setup/**` to `kn-shell` (D10).
10. **Build checks** (`scripts/check-bundles.mjs`, run by `pnpm run build`) and Biome import
    restrictions, B1–B8.
11. **Tests**: kn-shell unit tests, kn-edge and kn-core tests, and kn-acceptance's
    `setup-mfe.spec.ts` with the two phase-aware Phase 1 cases.

### Not in this slice

- **Module UI** (Phase 4): bundles from modules and their install-time pinning in object storage;
  `registerComponent`; the descriptor-driven catalog; third-party trust and the iframe host.
  The loader takes a bundle's manifest URL and its hash, so Phase 4 feeds it from the
  catalog part of the manifest (slice 09) instead of the build-time map.
- **The catalog part of `GET /api/ui/manifest`** (slice 09), **menus** (22), **the theme** (23),
  **the version stamp and live rebuild** (33). Each adds its member to the same response.
- **Moving `@kn/shell-api` and `@kn/mfe-vite` to kn-sdk-web.** That happens when the first module
  builds against them (Phase 4).
- **Restricting the generic reads of `ui-routes` and `ui-setup-categories`.** Route rows are not
  secret, and slice 14's record authorization decides who reads them.

### Assumptions

- Chromium, Firefox and Safari versions with import maps and `modulepreload` (every browser
  the shell supports, spec p1/11). The gate runs Chromium.
- One kn-shell image serves both the shell and the bundle. During a rollout two images can
  answer behind the edge, which is spec p1/11's rollout case (C16).

## Architecture

### The split

| Stays in the shell (every user loads it) | Moves to the `setup` bundle (loaded only for setup routes) |
|---|---|
| boot, sign-in, session, refresh (`src/auth/**`, `src/boot/**`) | `src/core/**`: the collection wizard, the collection detail page and its field dialog, the resource browser, the sign-in-link record action `core.users.sign-in-link` |
| the router, the route table, `mayOpen`, navigation by route name | `src/pages/SetupHub.tsx`: the setup hub, key renamed `shell.setup-hub` → `core.setup-hub` (D11) |
| the `app` and `none` chromes; the chrome parts `Brand`, `Main`, `SkipLinks`, `UserMenu`, `WorkspaceSwitcher` | `src/chrome/SetupChrome.tsx`: the `setup` chrome (D6) |
| end-user pages: `shell.app-home`, `shell.access-denied`, `shell.change-password` and slice 01's `shell.api-tokens` (`src/account/`), the status pages | `src/setup/shortcuts.ts`: the hub's pinned and recent entries; the visit is recorded by the setup chrome, not by the router |
| `@kn/ui`, `@kn/blocks` (`kn.record-list`, `kn.record-detail`, `kn.record-form`), `@kn/sdk` | the setup messages (`shell.setup.*`, the wizard's, the field dialog's, the sign-in link's), registered through `@kn/shell-api` |
| theme, i18n runtime, the realtime provider (slice 02), and later the view runtime (29) | every setup block and admin action a later slice adds (a setup screen is a view of them, spec p2/41) |

Setup routes whose target is a `kn.record-*` block keep that block from the shell, since end users
use the same blocks. Those routes still load the bundle, because their chrome is `setup`.

The shell keeps `mayOpen` as a second check. The server filters the table, and the shell's check
covers a table that is stale after a permission change.

### `@kn/shell-api`

A package of React contexts, hooks and components. The shell provides the value, and bundles
consume it. It is a shared singleton, so the shell and every bundle get one context object. It
exposes:

- `useWorkspace()`: `{slug, name}`.
- `usePermissions()`: the caller's `systemPermissions`, `objectPermissions` and
  `fieldPermissions`, as boot loaded them.
- `useRouteTable()`: the caller's rows and setup categories, `get(name)`, and the current row.
- `useNavigation()`: `navigate(name, params)`, `href(name, params)` and `has(name)`. Pages link
  by route name, never by path (spec p1/11).
- `useIssuer()`: `mintClaimLink(userId)`, the one issuer call a setup page makes (spec p1/11
  finding 19). No token, refresh or session object is reachable from a bundle.
- `useMessages(messages)`: registers a bundle's message catalog with the shell's i18n.
- The chrome parts `Brand`, `Main`, `SkipLinks` and `UserMenu`, so the bundle's chrome looks like
  the shell's.
- The types `PageProps`, `RecordActionProps` and `ChromeProps`.

Bundle code calls the API through `@kn/sdk`'s `useApi()`, which is shared. It never reads tokens.

### `@kn/mfe-vite` and the bundle manifest

A bundle is a Vite library build in ES-module format:

- one entry per exposed key;
- every shared specifier external;
- content-hashed chunks under `assets/`.

The plugin writes `ui-manifest.json` next to `assets/`. Its schema is `ui-bundle-manifest.v1`,
in kn-protocol:

```json
{
  "name": "setup",
  "version": "0.2.0",
  "shared": {
    "react": { "range": "^19.2", "imports": ["useEffect", "useMemo", "useState"] },
    "@kn/shell-api": { "range": "^0.1", "imports": ["useNavigation", "useRouteTable"] }
  },
  "exposes": {
    "setup": { "kind": "chrome", "file": "assets/setup-chrome-3f9a1c2e.js", "export": "SetupChrome", "imports": ["assets/shortcuts-8b21d0aa.js"] },
    "core.setup-hub": { "kind": "page", "file": "assets/setup-hub-0c4d5e6f.js", "export": "SetupHub", "imports": ["assets/shortcuts-8b21d0aa.js"] },
    "core.users.sign-in-link": { "kind": "action", "file": "assets/sign-in-link-77aa0b1c.js", "export": "signInLinkAction", "imports": [] }
  },
  "files": {
    "assets/setup-chrome-3f9a1c2e.js": "sha256-<44 base64>",
    "assets/setup-hub-0c4d5e6f.js": "sha256-<44 base64>",
    "assets/shortcuts-8b21d0aa.js": "sha256-<44 base64>",
    "assets/sign-in-link-77aa0b1c.js": "sha256-<44 base64>"
  }
}
```

- `version`: the bundle's version, which is kn-shell's version.
- `shared`: for each external specifier, the range the bundle needs and every name it imports
  (from the bundler's output metadata). A range is `^x.y`, `^x.y.z` or an exact `x.y.z`, with
  semver caret rules (`^0.1` is `>=0.1.0 <0.2.0`). The loader compares ranges itself, with no
  semver library.
- `exposes`: each key, its kind (`page`, `chrome` or `action`; spec p2/41 removes `page` and adds `block`), the file and export, and
  `imports`, the static closure of chunks that file loads. Keys are global. Page and action keys
  are page-component keys (`core.…`). Chrome keys are `ui-routes.chrome` values (`setup`).
- `files`: every file of the bundle with its SHA-256 in SRI form, paths relative to the manifest.

A dynamic `import()` in bundle code fails the build (B8). The loader is the only thing that
loads bundle files, so no bundle chunk ever loads without its hash.

### Shared singletons and the import map

**The shared list.** It is fixed in kn-shell's build config: `react`, `react/jsx-runtime`,
`react-dom`, `react-dom/client`, `react-router`, `@tanstack/react-query`, `react-hook-form`,
`zod`, `@kn/ui`, `@kn/blocks`, `@kn/sdk` and `@kn/shell-api`. This is the ROADMAP's list with
these changes:

- `react-router-dom` is `react-router`, the package the shell uses.
- `@kn/formula` and `@kn/view-runtime` join it when slices 16 and 29 add them.

The rule is "never bundled twice": a bundle that imports a package the shell also bundles must
take it from the shared list. B2 fails the build otherwise.

**Facades, exact surface** (D4). For each shared specifier that some bundle imports, the shell
build adds a generated entry `shared/<specifier>`; a specifier no bundle imports gets no facade
and no import-map entry. It names, explicitly, every export the bundles import from that
specifier (the union of `shared[spec].imports` across the first-party bundles), for example
`export { useEffect, useMemo, useState } from 'react';`.

- Rolldown places the shell's own use of the package and the facade's re-exports in the same
  chunks, so there is one React instance and the facade is a few hundred bytes.
- The names must be explicit. `export * from 'react'` against the CommonJS build re-exports
  nothing.
- Measured on kn-shell v0.1.3 (decoded JavaScript of the end-user walk: the entry's static
  closure plus the AppHome and record-block chunks):
  - today: 692,189 bytes;
  - with exact-surface facades: 693,708 bytes;
  - with facades of each package's whole surface: 780,271 bytes (+13%).
- Phase 4 decides the public surface that third-party modules may import, with its own budget.

**The import map.** It is static per build, generated by the shell build, and inline in
`index.html` before the entry script:

```html
<script type="importmap">{"imports":{"react":"/ui/shell/assets/shared-react-1a2b3c4d.js", "...": "..."}}</script>
<script type="module" src="/ui/shell/assets/index-5e6f7a8b.js"></script>
```

- It maps only the shared specifiers, and only to `/ui/shell/assets/` facades. It holds no
  setup URL and no setup key, for every user.
- It has no `integrity` member. The facades are content-hashed shell assets like every other
  shell chunk, and the import map itself is pinned by the CSP hash (below).
- The shell's own code does not resolve through the import map. Its chunks import each other by
  relative URL, as in Phase 1. The map exists for bundles.
- Why static and not injected at boot (D3): a script-created import map is a Trusted Types
  `createScript` sink, which the shell's `default` policy refuses (spec p1/11). A second import
  map added after module loading starts is ignored or merged differently across browsers. A
  static map in `index.html` is a parser-inserted inline script, allowed by its hash.

### The CSP hash (`{scriptHashes}`)

The import map is an inline script, so `script-src` must allow it. Its hash changes with every
release, and the edge owns the CSP (spec p1/10 Security headers). The parts:

- **kn-shell.** The build writes the import map's `'sha256-…'` into an nginx include. nginx
  sends `Kn-Script-Hashes: 'sha256-…'` on every `index.html` response. B4 checks that the header
  value equals the hash of the inline import map.
- **kn-edge.**
  - A response-header value may hold a second placeholder, `{scriptHashes}`, which is filled per
    response.
  - On a route whose profile uses it, the edge reads the upstream's `Kn-Script-Hashes`. It
    accepts 1 to 8 tokens matching `'sha256-[A-Za-z0-9+/]{43}='`, separated by single spaces.
    It fills `{scriptHashes}` with that value.
  - It fills `{scriptHashes}` with the empty string when the header is absent or breaks the
    grammar. A broken header also logs a warning, without the value.
  - **The edge removes every `Kn-*` header from every upstream response**, on every route.
    `Kn-` is the edge's namespace in both directions; requests already work this way (spec p1/10
    Stripped headers).
- **The seeded `shell` profile.** Its CSP becomes `default-src 'self'; script-src 'self'
  {scriptHashes}; style-src …`, with every other directive unchanged. Responses without the
  header (assets, `config.json`) get `script-src 'self'`.
- **The setting.** `edge.response-headers`'s pattern, core's `x-kn-check` and the edge's
  `check` accept `{scriptHashes}` as a second placeholder, beside `{issuerOrigin}`.
- **Why this is safe.** The upstream that sends the header is the shell's own server. It already
  decides every script the page runs, because it serves `'self'`. The header can only add hashes
  of inline scripts, and the grammar refuses any other directive or source. A client cannot send
  the header, because a request's `Kn-*` headers are stripped, and the header never reaches a
  client.
- **Rollout.** The same nginx sends `index.html` and its header in one response, so the hash
  always matches the HTML it came with, even with two images behind the edge.

Rejected:

- **A fixed hash in the setting.** Every shell release would need a settings change, and an
  operator's edit could break the shell.
- **The shell sending its own CSP.** The edge's profile replaces upstream headers and owns the
  policy (spec p1/10).
- **No import map, with bundles importing facade URLs directly.** The bundle and facade builds
  would need two passes, and Phase 4 modules, built elsewhere, could not know the URLs.

### Pinning

There is one chain from the HTML to every file the browser runs:

1. The CSP hash pins the import map.
2. The import map points at content-hashed facades, and the entry at content-hashed chunks, as
   in Phase 1.
3. The entry holds the build-time **bundle map**: for each first-party bundle, `{name, manifest:
   "/ui/setup/ui-manifest.json", integrity: "sha256-…", exposes: {key: kind}}`. A virtual module
   generated from the bundle's manifest at build time provides it (D5).
4. The manifest's `files` pins every bundle file. The loader preloads each file with
   `integrity`.

The member's entry holds the bundle map, which is about 300 bytes of data: one URL, one hash and
the exposed key names. It holds no setup code. B1 checks this.

### The loader (`src/boot/bundles.ts`)

`loadExpose(bundle, key)`, memoized per bundle and key, with concurrent callers sharing one load:

1. **Manifest.**
   - `fetch(manifest, {integrity, cache: 'no-cache', credentials: 'omit'})`, under the client's
     request timeout.
   - The answer is validated against `ui-bundle-manifest.v1` with no code generated at run time
     (spec p1/11 Q14).
2. **Shared.** For each `shared` entry, the loader checks three things:
   - the specifier is on the shell's shared list;
   - the shell's version of it (a build-time constant) satisfies the range;
   - every name in `imports` is in the facade's export list (a build-time constant).

   A failure is skew (step 5).
3. **Preload.**
   - For the expose's `file` and each of its `imports`, append `<link rel="modulepreload"
     href integrity>` to `document.head`, unless one for that URL is already there.
   - Await each link's `load` event. One `error` (a 404, an integrity mismatch) fails the load
     without importing anything.
   - A failed preload leaves the module map's entry for that URL empty, so a later `import()` of
     it fails too (HTML spec, "fetch a single module script"). The tampered case of §6 tests this.
4. **Import.** `import(url)`, then take `export`. A missing export or a link error (a facade
   without a name) fails the load.
5. **Failure** (D8). Every failure goes through a reload guard like Phase 1's (spec p1/11 C16),
   with its own `sessionStorage` key, `kn_shell_bundle_reload`:
   - The first failure in a page's life reloads the page once.
   - A second failure renders the `bundle-unavailable` notice in place.
   - A successful bundle load clears the guard.
   - The key is not the shell's `kn_shell_chunk_reload`, which every lazy shell chunk clears when
     it loads. Shared, a shell chunk that loaded after the reload re-armed it, and a failing
     bundle reloaded without end (found by p2/41's run; kn-shell #74).

`link.href`, `link.integrity` and `import()` are not Trusted Types sinks, and `script-src 'self'`
allows the same-origin preloads and imports, so the loader needs no new policy.

### Router integration

- **Keys.** The registry of spec p1/11 holds the shell's built-in keys (`kn.*`, `shell.*`). The
  bundle map adds a lazy entry for each key a first-party bundle exposes. An unknown key still
  renders the `unknown-component` placeholder.
- **What a route needs.** A route needs a bundle when that bundle exposes any of these:
  - the route's `chrome`;
  - its `target.ref`;
  - any string found at any depth of its `target.params`, such as `actions:
    ["core.users.sign-in-link"]`.

  Keys are namespaced (`core.…`), so an accidental match is improbable. A false match only loads
  code for a route the caller may already open.
- **Loading.** A route's `lazy` loads every bundle it needs, then its page. While it loads, the
  route shows the shell's `Loading` state in the `none` chrome.
- **Failure.** The route's error boundary renders `bundle-unavailable`:
  - in the `none` chrome when the bundle provides the route's chrome;
  - otherwise in the route's chrome.

  The notice:
  - is a `Page` with test id `bundle-unavailable`, `role="alert"` and focus on its `h1`;
  - has the title "This part of Kelta could not be loaded.";
  - has a **Retry** button (`bundle-retry`), which runs the loader again without a reload;
  - has a link to the app home (`bundle-home`) when the caller's table has `core.app.home`.

  Other routes are unaffected: an end-user page never needs the bundle.
- **The user menu.** Its Setup item (`switch-to-setup`) shows only when the caller's table has
  `core.setup`. The server already filtered the table, so this is today's rule (`VIEW_SETUP` and
  the route) without the shell's own check.
- **Prefetch.** None. Not even an admin loads the bundle on an end-user page. It loads on the
  first render of a route that needs it.

### `GET /api/ui/manifest` (kn-core)

`GET /{slug}/api/ui/manifest` answers a JSON:API document (spec p2/40: rule 2), with
`Cache-Control: private, no-cache`: the `ui-manifests` singleton (`id` = the caller's user id) whose
to-many relationships `routes` (`ui-routes`) and `setupCategories` (`ui-setup-categories`) are
included by default. Each included resource is the row as its collection serves it, minus `id`
and `enabled` in `attributes` (its `id` is the resource id), with `links.self` its record URL.
The server reads and authorizes the current representation before comparing its ETag with
`If-None-Match`. A match returns `304` with no body. Schema: `ui-manifest.v1` (the document).
OpenAPI: kn-protocol's core paths.

```json
{
  "jsonapi": { "version": "1.1" },
  "data": {
    "type": "ui-manifests", "id": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001",
    "relationships": {
      "routes": { "data": [ { "type": "ui-routes", "id": "019a…01" } ] },
      "setupCategories": { "data": [ { "type": "ui-setup-categories", "id": "019a…02" } ] }
    },
    "links": { "self": "/acme/api/ui/manifest" }
  },
  "included": [
    { "type": "ui-routes", "id": "019a…01",
      "attributes": { "name": "core.app.home", "path": "/app/home", "area": "app", "chrome": "app",
        "target": { "kind": "component", "ref": "shell.app-home" }, "title": "Home",
        "description": null, "icon": "home", "permissions": [], "setupCategory": null, "sortOrder": 0 },
      "links": { "self": "/acme/api/ui-routes/019a…01" } },
    { "type": "ui-setup-categories", "id": "019a…02",
      "attributes": { "name": "dataModel", "displayName": "Data model", "description": null,
        "icon": "database", "group": "core", "sortOrder": 0 },
      "links": { "self": "/acme/api/ui-setup-categories/019a…02" } }
  ]
}
```

The order below is the order of each relationship's `data`; `included` follows it.

- **`routes`** holds the tenant's enabled `ui-routes` rows that the caller may open, ordered by
  `sortOrder`, then `name`. A row is openable when its `permissions` is empty or the caller's
  effective system permissions grant at least one name in it. That is `mayOpen`'s any-of rule
  over the permissions `/api/me/permissions` computes (spec p1/06 R27), now in core.
  - The fields are those of spec p1/11's route row, without `id` and `enabled`.
  - `permissions` stays, so the shell's own `mayOpen` can run as a second check.
- **`setupCategories`** holds only the categories that some returned route names in
  `setupCategory`, ordered by `sortOrder`, then `name`.
- **Access.** A signed-in caller with `API_ACCESS`. A missing or bad session answers `401`. A
  caller without `API_ACCESS` answers `403`. Both use the same envelope and boot handling as
  `/api/me/permissions` (spec p1/11 boot step 6, no 401 loop).
- **No paging.** Route rows are config, written only by packages until slice 33 makes them
  writable and caps their number. The response is read in one `TenantTx`.
- **Later members.** Slice 09 adds `catalog`, 22 `menus`, 23 `theme`, 33 `version`. The shell
  ignores members it does not know, and each slice extends the schema.
- **Boot step 6** reads `/api/me`, `/api/me/permissions`, the `client` settings and
  `/api/ui/manifest` in parallel. A manifest failure is a boot error with the same reasons and
  page as the two generic reads were.
- The generic CRUD of `ui-routes` and `ui-setup-categories` is unchanged (Not in this slice).

### Serving (kn-shell image and edge route)

| Path | Answer | `Cache-Control` |
|---|---|---|
| `/ui/setup/ui-manifest.json` | the bundle manifest | `no-cache` |
| `/ui/setup/assets/<name>-<hash>.js` | the file; `404` when missing, never `index.html` | `public, max-age=31536000, immutable` |
| anything else under `/ui/setup/` | `404` | — |

The shell's `/ui/shell/…` paths and `index.html` behave as in spec p1/11, except for the one
inline import map and the `Kn-Script-Hashes` header. `.gz` files are precompressed as for the
shell's assets.

New edge route in kn-protocol's `packages/system-modules/kn-shell/routes.json`, which kn-core
vendors:

| id | base | tenant | path | methods | target | auth | responseHeaders |
|---|---|---|---|---|---|---|---|
| `shell.setup` | root | false | `/ui/setup/**` | GET, HEAD | `kn-shell` | public | `shell` |

`ui` is a tenantless literal (spec p1/11 Serving), so `/ui/setup/…` never resolves a tenant.

**No edge refusal of setup files** (D2):

- An ES-module fetch carries no `Authorization` header, and the shell has no session cookie, so
  the edge cannot tell an admin's request from a member's.
- The files are static code with no data, the same for every tenant. Every API call they make is
  authorized by core.
- Per-user authorization would end immutable caching.

The requirement is that members' browsers do not load setup code, and the route filter, the
loader and the tests make sure of it. A member who types a setup file's URL gets the file, by
design.

### Build, CI and release

- **Build order.**
  1. `pnpm run build` builds `mfe/setup` with `@kn/mfe-vite`.
  2. It builds the shell. Facades and the bundle map are generated from the bundle's manifest,
     and the import map and its hash nginx include are written.
  3. It runs `node scripts/check-bundles.mjs dist`.
  4. It compresses `dist`.
- **`pnpm dev`** builds the bundle once and serves `dist/ui/setup/` from Vite's dev server. A
  watch mode for the bundle is the implementer's call.
- **The checks** (`scripts/check-bundles.mjs`, with its tests in `scripts/check-bundles.test.mjs`
  and run by `pnpm test`):

  | # | Check |
  |---|---|
  | B1 | No module under `mfe/` is in the shell's output graph. Rolldown's module ids for every shell chunk, entry and lazy alike, hold no `mfe/` path. |
  | B2 | No module of a package the shell bundles is inside a bundle chunk (never bundled twice): a package both sides use must be on the shared list. |
  | B3 | Every name a bundle imports from a shared specifier is exported by its facade. Every `shared` range is satisfied by the version the shell bundles. |
  | B4 | `index.html` has exactly one inline script, a `type="importmap"`, placed before the first module script. Its JSON maps only shared specifiers to existing `/ui/shell/assets/` files. Its SHA-256 equals the value in the nginx include. |
  | B5 | The end-user graph is at most **720,000 bytes** of JavaScript, uncompressed (D9). The graph is the entry's static closure plus the lazy chunks of `shell.app-home`, `kn.record-list`, `kn.record-detail` and `kn.record-form`, and the facades. |
  | B6 | The bundle manifest passes `ui-bundle-manifest.v1`. Every file's hash matches its bytes, and every file under `dist/ui/setup/assets/` is listed. The bundle map's `integrity` is the manifest's SHA-256, and its `exposes` equals the manifest's. |
  | B7 | Biome `noRestrictedImports`: `src/**` imports nothing from `mfe/**`. `mfe/**` imports nothing from `src/**`; it imports only `@kn/shell-api` and the shared packages. |
  | B8 | Bundle code holds no dynamic `import()` (`@kn/mfe-vite` refuses one at build time). |

- **CI.** ts-ci as today (`typecheck`, `test`, `build`, the route-literal check, extended to
  `mfe/setup/src`). The image job builds the same `Dockerfile`, which copies `dist/ui/setup/`
  next to `dist/ui/shell/`.
- **Release.** One kn-shell tag and one image. `distribution.yaml` gets no new image. The
  `kn-shell` entry moves to the new tag through the usual pin.
- **Security paths** (rule 10): `src/boot/bundles.ts` (`src/boot/**`), `index.html`, the nginx
  config and include, `package.json` and `pnpm-lock.yaml` of the root and of each workspace
  package. CODEOWNERS adds `mfe/*/package.json`, `packages/*/package.json` and
  `packages/mfe-vite/**`, because the plugin decides what the bundle loads. During Phase 2 these
  PRs auto-merge once green, and the PR body names the paths (README → Security slices).

### Settings this slice reads or adds

None. `edge.response-headers`' seeded `shell` value changes: `script-src 'self' {scriptHashes}`.
An install that customized its `shell` profile keeps its value. Without `{scriptHashes}` its
`script-src 'self'` blocks the import map, and the bundle cannot resolve `react`. The kn-edge
release notes say so, and the edge logs a warning, once per profile, when an upstream sends
`Kn-Script-Hashes` on a route whose profile has no `{scriptHashes}`.

### What other slices get from this one

- **Every setup block and action after this slice is bundle code.** A screen is a seeded view of
  them, never a page (spec p2/41). They go under `mfe/setup/` and expose their keys. The merged
  slices below built pages, which 41 turns into blocks:
  - slice 01: the user page's action `core.users.api-tokens`. Its self-service page
    `shell.api-tokens` (`/account/tokens`, `app` chrome) is end-user code and stays in the shell,
    in `src/account/` next to the change-password page;
  - slice 04: the profile editor `core.profile-editor`, its Copy dialog, and the wizard's
    Authorization step (part of `core.collection-wizard`). The profile list and the new-profile
    form are the shared `kn.record-*` blocks under the bundle's `setup` chrome;
  - slice 05: the field-type pickers of the wizard and the field dialog. Its controls and
    renderers are `@kn/blocks`, shared with end users;
  - slices 09 (the component catalog page), 17 (invite and reset actions), 19, 22 (the menu
    editor), 23 (the theme editor), 33, 35, 36 and 37.
- **The UI parts of 01 and 04 depend on this slice** (README). A setup page of another slice
  that lands before this one goes to `src/core/`, which this slice moves. `src/core/` holds only
  setup code. Spec p2/41 lists which block each page becomes.
- **The server halves** of those slices do not wait for this slice.
- **Slice 09** adds the catalog part to `GET /api/ui/manifest`; 22, 23 and 33 add theirs.
- **Phase 4** feeds module bundles (manifest URL plus pinned hash from the catalog) to the same
  loader and moves `@kn/shell-api` and `@kn/mfe-vite` to kn-sdk-web.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An admin opens every seeded setup route and gets the same page, chrome, test ids and flows as in Phase 1: the setup hub, the collections list, wizard, detail, edit and field dialog, the resource browser and its record pages, and the users pages with "Create sign-in link". | spec p1/11 Seeded routes, Page components; `UI/App.tsx:165-167` (admin pages load on demand) |
| R2 | End-user pages, boot, sign-in, refresh and sign-out behave as in Phase 1. | spec p1/11 |
| R3 | Visiting a setup page records it in the hub's recent entries, and pinning works as in Phase 1. | spec p1/11 setup hub; kn-shell `src/setup/shortcuts.ts` |
| R4 | The user menu offers Setup (`switch-to-setup`) to a user who may open `core.setup`, and never to another user. | kn-shell `src/chrome/UserMenu.tsx:47` |
| R5 | A user's system permissions decide which routes open (any-of `permissions`). Core still authorizes every API call. | spec p1/11 C6, R4; spec p1/06 R27 |
| R6 | A bundle that fails to load never takes the rest of the app down. | `UI/context/PluginContext.tsx:432-448` ("never let it take the admin UI down") |
| R7 | A rollout that removes a file an open tab asks for reloads the page once, then shows a notice. This now covers bundle files too. | spec p1/11 C16 |
| R8 | The shell runs under the `shell` profile with no CSP or Trusted Types violation, for members and admins. | spec p1/11 Security headers |
| R9 | `index.html` and `config.json` are `no-cache`, hashed assets are immutable, and a missing asset is `404`, never `index.html`. This now covers `/ui/setup/` too. | spec p1/11 Serving |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The setup UI (its code: pages until spec p2/41 makes them blocks, the `setup` chrome, the sign-in-link action, the hub shortcuts; p2/41 moves the setup messages to rows) is a separate bundle, loaded only when a route of the caller's table needs it. A user who may open no setup route never requests a file under `/ui/setup/`. | yes: requests, JS bytes | Craig's requirement (2026-11-02). Today's Kelta lazy-loads admin pages but loads every module UI bundle for every signed-in user (`UI/context/PluginContext.tsx:432-448`). |
| C2 | `GET /api/ui/manifest` returns only the routes the caller may open, and the setup categories they name. Boot step 6 reads it instead of `GET /api/ui-routes` and `GET /api/ui-setup-categories`. | yes: a new endpoint; the generic reads stay | The setup routes, their chrome and their keys never reach a member's table, so nothing can trigger a setup load (spec p1/11 Q8 planned this endpoint for Phase 2). |
| C3 | A path the caller may not open shows the not-found page, "Page not found" with the description "The address is wrong, or you do not have access to this page.". The URL stays. Phase 1 showed access denied in place (spec p1/11 R4, C6). `/unauthorized` stays. | yes | The shell cannot know a route it was not sent (C2), and the wording is true for both cases. Product question Q1. |
| C4 | `index.html` has one inline script, the import map, and the `shell` CSP's `script-src` is `'self'` plus its SHA-256. | yes: headers, HTML | Import-map loading moves from Phase 4 to Phase 2 (ROADMAP UI §5, spec p1/11 "Phase 4 adds the import map's hash"). |
| C5 | The edge removes every `Kn-*` header from upstream responses, and fills `{scriptHashes}` from `Kn-Script-Hashes`. | no (the header never reaches a client) | D3. |
| C6 | The setup hub's page-component key is `core.setup-hub` (was `shell.setup-hub`). Core's package updates the `core.setup` row's `target.ref`. | yes: through the generic read of `ui-routes` | `shell.*` keys are built into the shell, and the hub is now bundle code (D11). |
| C7 | A failed bundle load reloads once, then shows `bundle-unavailable` with Retry in place of the route. Phase 1 showed "A new version is available" for any failed lazy page. | yes | A failed bundle is not always a new version (a `503`, a tampered file), and Retry lets an admin try again without losing the URL (D8). |
| C8 | The shell's shared packages are reached by bundles through `/ui/shell/assets/shared-*.js` facades. | yes: new asset files | One instance of each singleton across the shell and its bundles (D4). |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| Loading every module UI bundle for every signed-in user at sign-in | replaced: Kelta Next loads a bundle only for a route that needs it (C1); module bundles follow in Phase 4 | `UI/context/PluginContext.tsx:432-448` |
| The setup layout in the main bundle (`AdminLayout`) | replaced: the `setup` chrome is bundle code (D6) | `UI/App.tsx:514-530` |

## 5. Open questions

### Product decision for Craig

- **Q1. A path the caller may not open: not-found or access denied?** With server filtering
  (C2), a member's table has no `/setup`, so the shell cannot tell "you may not open this" from
  "this does not exist". Phase 1 shows access denied in place (spec p1/11 R4).
  - *Recommendation:* the not-found page, with the description "The address is wrong, or you do
    not have access to this page." It is true in both cases. A member's browser learns nothing
    about setup, and the table is one rule with no stub kind. `/unauthorized` stays for links
    that need it.
  - **Decided (Craig, 2026-11-02): the not-found page**, with the description above.
  - *Alternative:* the manifest also returns a stub `{name, path, denied: true}`, with no target,
    chrome, title or category, for each route the caller may not open. The shell then renders
    access denied in place and loads nothing. That keeps R4 exactly, at the cost of every
    member's manifest listing every setup path. The member case of `auth/unauthorized.spec.ts`
    would keep its Phase 1 expectation.

### Design calls (recommended; the reviewer may overturn)

- **D1. The bundle lives in kn-shell's workspace, not in kn-core.**
  - kn-core is a Rust repo whose image is a static binary on distroless. It has no JavaScript
    toolchain, and serving JavaScript from it needs Phase 4's object storage.
  - The setup code is in kn-shell today and uses its internals. Another repo would mean
    publishing `@kn/shell-api` and `@kn/mfe-vite` across repos with release coordination, which
    gives users nothing in Phase 2.
  - One image and one release mean the shell and its bundle never skew across releases, and
    `distribution.yaml` is unchanged.
  - The boundary is still enforced (B1, B2, B7, B8, its own manifest), so a later move is a file
    move.
  - This supersedes spec p1/11 Q9 (`src/core/` to kn-core `ui/`) and the ROADMAP's "kn-core:
    core MFEs".
- **D2. No edge refusal of `/ui/setup/**`** (Serving).
- **D3. A static inline import map, with the edge adding its hash per response from
  `Kn-Script-Hashes`** (The CSP hash; alternatives rejected there).
- **D4. Exact-surface facades.** Facades export only the names the bundles import: +1.5 kB
  instead of +88 kB of decoded JavaScript for every user, measured on v0.1.3. Phase 4 widens the
  surface for third-party modules with its own budget.
- **D5. A build-time bundle map for first-party bundles; the server filters routes only.**
  - Which code is in which first-party bundle is a property of the build. Two tenants cannot want
    it different, and an operator cannot change it without a deploy, so it is not metadata (rule
    1).
  - The map pins the manifest's hash, which closes the pin chain.
  - Module bundles are installed per platform and pinned at install, so they come from the
    server in Phase 4, through the catalog part of the manifest.
  - Rejected: a `ui-bundles` config collection seeded per tenant. It would need cross-repo drift
    checks between kn-core's seed and kn-shell's build, for data that changes only with a
    kn-shell release.
- **D6. The `setup` chrome is bundle code.** Only setup routes use it, and a member never renders
  it. The chrome parts it reuses come through `@kn/shell-api`. Spec p2/41 keeps the expose as a
  host and moves the arrangement to the view `core.chrome.setup`.
- **D7. Integrity.**
  - The bundle manifest is pinned by the hash in the bundle map, and each bundle file by SRI on
    `modulepreload`.
  - Facades and shell chunks rely on content-hashed names, as in Phase 1.
  - For first-party bundles, file SRI duplicates the content-hashed names. It is kept because
    Phase 4 module bundles, served from the platform registry's blobs in Postgres (spec p4/08 C3;
    object storage is Phase 5), have only the hash as their pin, and the same tested path serves
    both.
- **D8. Failure: one reload through Phase 1's guard, then `bundle-unavailable` with Retry.**
  Rollout skew of any kind (a range, a missing file, a hash mismatch between pods) heals on
  reload. A persistent failure stops at the notice, with no loop.
- **D9. The budget.**
  - 720,000 bytes of uncompressed JavaScript for the end-user walk, which is v0.1.3's 692,189
    plus 4%. B5 and the browser test both check it.
  - A slice that adds end-user code may raise it, in the same PR, to its measured figure plus 4%,
    and says why.
  - Setup code never raises it: B1 fails first.
  - The browser walk waits for rendered content and a quiet interval for same-origin JavaScript and
    setup requests before recording bytes and moving on. Live API and realtime activity does not
    determine the end of that measurement.
- **D10. The same kn-shell image serves the bundle under `/ui/setup/`**, behind one new edge route,
  which parallels Phase 4's `/ui/modules/{moduleId}/{uiSha256}/` (spec p4/08 C3, served by
  kn-core). Staging takes no new image.
- **D11. `shell.setup-hub` becomes `core.setup-hub`.** A `shell.` key is a page built into the
  shell, and the hub no longer is one. A key's first segment names the package that owns the
  page (`kn.` the catalog, `shell.` the shell, `core.` core); where its code lives is the bundle
  map's business, so a `core.` page may be end-user code in the shell (slice 01's
  `shell.api-tokens`).
- **D12. `GET /api/ui/manifest` is a JSON:API singleton and not paged** (spec p2/40 → Non-resource
  endpoints; plain JSON before rule 2 changed, 2026-11-02), read in one `TenantTx`. It admits no
  query parameter (no `include`: both relationships are always included). The generic reads of
  the two collections stay as Phase 1 defines them.

### Contradictions with other specs

| # | Spec | Says | Now |
|---|---|---|---|
| X1 | p1/11 R4, C6 | a page the user may not open shows access denied in place | not-found (C3), if Q1 is accepted |
| X2 | p1/11 Router, Q8; boot step 6 | the router reads `/api/ui-routes` and `/api/ui-setup-categories`; the manifest replaces them in Phase 2 | done here (C2). Slice 09's row keeps "the catalog part of `GET /api/ui/manifest`" |
| X3 | p1/11 Q9; ROADMAP Repos (kn-core: "core MFEs") | `src/core/` moves to kn-core when the import map lands | the bundle stays in kn-shell's workspace (D1) |
| X4 | p1/11 Serving; Security headers | `index.html` has no inline script; "Phase 4 adds the import map's hash to `script-src`" | one inline import map and its hash, in Phase 2 (C4) |
| X5 | p1/10 Security headers, X15 | one placeholder, `{issuerOrigin}` | two: `{issuerOrigin}` (per pod) and `{scriptHashes}` (per response) |
| X6 | p1/10 Stripped headers | the edge strips `Kn-*` from requests | from upstream responses too (C5) |
| X7 | ROADMAP UI §5 Pinning; Phase 4 | module files pinned "with import-map `integrity`"; custom-component loading and `@kn/mfe-vite` in Phase 4 | the import map is static and pinned by CSP hash, so bundle files are pinned by `modulepreload` integrity. First-party loading and `@kn/mfe-vite` move to Phase 2, and module UI stays in Phase 4 |

The ROADMAP and the Phase 2 README change in this spec's PR. Spec p1/11 is built, so it stays as
written, and this table is its pointer.

## 6. Test map

### Black-box (`acceptance/ui/`, Kelta Next only)

Every case of `tests/shell/setup-mfe.spec.ts` skips until slice p2/09a is built: `KN_PHASE` 2
with `KN_SLICES` unset or naming `p2/09a`, or `KN_PHASE` 3 or later.

| Rule | Test | Where |
|---|---|---|
| C1, C2, D9 | `shell/setup-mfe.spec.ts › Setup MFE (member) › a member's walk loads no setup code and stays under the budget` | a member opens the home page, a record list and a new-record form. No request goes under `/ui/setup/`, and the distinct JavaScript responses sum to at most 720,000 decoded bytes |
| C2 | `… (member) › a member's UI manifest holds no setup route, category or chrome` | the shell's own `GET /api/ui/manifest` response, read from the page |
| C1, C3, R4 | `… (member) › setup paths show not-found and load nothing` | `/setup`, `/collections`, `/resources`, `/users`: `not-found-page` with the new description, the URL stays, no `/ui/setup/` request, and no `switch-to-setup` |
| C1, R1 | `… (admin) › end-user pages load no setup code, and setup loads the bundle` | the home page first with no `/ui/setup/` request, then `/setup`: the manifest is `no-cache` and the assets are immutable JavaScript |
| C7, R6 | `… (admin) › a failing bundle reloads once, then shows the notice; the app still works` | the manifest answers `503`: two manifest requests, `bundle-unavailable`, then the home page renders |
| C7 | `… (admin) › Retry loads setup once the bundle is back` | after the notice, the route is released, then Retry shows `setup-home-page` |
| D7 | `… (admin) › a tampered bundle file never runs` | every `/ui/setup/assets/*.js` body is replaced: the replacement's side effect never happens, and the notice shows |
| D7, D5 | `… (admin) › a manifest that does not match the shell's pin is refused` | a manifest with a changed `version`: no `/ui/setup/assets/` request, and the notice shows |
| C4, C5 | `… CSP › script-src allows exactly the inline import map` | `/`, `/{slug}/app/home`, `/{slug}/login`: `script-src` is `'self'` plus the SHA-256 of the one inline import map, and no `kn-script-hashes` header |
| C4, D4 | `… CSP › one import map before the module script, mapping only shell assets` | the HTML: one inline script, `type="importmap"`, before the first module script; every value under `/ui/shell/assets/` (served `200`, immutable); no `/ui/setup/` anywhere in it |
| R8 | `… CSP › members and admins run setup and app pages with no CSP violation` | a member walk and an admin setup walk under `watchCsp` |
| R9 | `… serving › a missing setup asset is 404, never index.html` | `/ui/setup/assets/acc-p209a-missing-00000000.js` |
| C3 | `auth/unauthorized.spec.ts › Unauthorized Page (member user) › a page the user may not open shows access denied in place` | phase-aware: when p2/09a is built, it expects C3's not-found in place |
| C4 | `shell/security.spec.ts › Shell serving and headers › the shell carries the shell profile`, `… › assets are immutable, index.html is not cached` | phase-aware: when p2/09a is built, `script-src` is `'self'` plus one hash, and the one inline script is the import map |
| R1, R3 | every Phase 1 setup case unchanged: `admin/collections-crud`, `admin/collection-wizard`, `admin/collection-fields`, `shell/setup-hub`, `shell/resource-browser`, `shell/users`, `shell/routes`, `shell/a11y` | the regression suite, now through the bundle |
| R2, R5, R7 | every other Phase 1 `acceptance/ui/` case unchanged | — |

### Internal (unit tests)

| Rule | Test | Where |
|---|---|---|
| B1–B8 | `scripts/check-bundles.test.mjs`: one fixture per check that must fail (a setup module in a shell chunk, React inside a bundle chunk, a missing facade name, an unsatisfied range, a second inline script, a hash mismatch, a budget overflow, an unlisted file, a dynamic `import()`) | kn-shell |
| D7, D8 | `src/boot/bundles.test.ts`: manifest integrity mismatch, then no preload; schema failure; range grammar and caret rules (`^0.1`, `^19.2`, `^1.2.3`, exact; anything else refused); an unknown shared specifier; a missing facade name; a preload `error`, then no `import()`; one load shared by concurrent callers; guard set, reload once, then `bundle-unavailable`; success clears the guard; Retry | kn-shell |
| Router | `src/router/build.test.tsx`: a route needs a bundle for its chrome, its `target.ref`, and a key nested in `params`; an end-user route needs none; an unknown key is still `unknown-component`; the visit is recorded by the setup chrome | kn-shell |
| R4 | `src/chrome/UserMenu.test.tsx`: Setup shows exactly when `core.setup` is in the table | kn-shell |
| `@kn/shell-api` | `packages/shell-api` tests: every hook throws outside the provider; `useIssuer` exposes `mintClaimLink` only | kn-shell |
| `@kn/mfe-vite` | `packages/mfe-vite` tests: a fixture bundle's manifest (shared imports, the expose closure, file hashes); a dynamic `import()` fails the build | kn-shell |
| C2 | `core-api::ui_manifest` tests: an empty `permissions` row is returned; any-of satisfied is returned; unsatisfied and disabled rows are absent; categories only when referenced; order; `401`; `403` without `API_ACCESS`; `Cache-Control: private, no-cache`; ETag revalidation; the route-table snapshot | kn-core |
| C6 | `core-model::ui_routes` package check: every `component` target's `ref` is a known key (`kn.*`, `shell.*`, or a key the setup bundle exposes, listed in a test fixture), and `core.setup`'s is `core.setup-hub` | kn-core |
| C5, X5 | `kn-edge-core::headers` tests: `{scriptHashes}` filled from a valid header (1 and 8 tokens); empty for an absent header, a 9th token, another algorithm, a directive or a stray quote; the warning holds no value; `check` accepts `{scriptHashes}` and still refuses other braces | kn-edge |
| C5 | `kn-edge` proxy test: an upstream `Kn-Anything` and `Kn-Script-Hashes` never reach the client, on a `shell` route and on an `api` route | kn-edge |
| C4 | kn-protocol schema tests: the seeded `shell` CSP holds `{scriptHashes}`; the setting pattern accepts it; `ui-manifest.v1` and `ui-bundle-manifest.v1` validate their examples | kn-protocol |

## 7. Contracts touched

kn-protocol:

- `schemas/ui/ui-manifest.v1.schema.json` (new): the response of `GET /api/ui/manifest`, with
  `routes` (route rows without `id` and `enabled`) and `setupCategories`. Later slices add their
  members.
- `schemas/ui/ui-bundle-manifest.v1.schema.json` (new): a bundle's `ui-manifest.json` (`name`,
  `version`, `shared`, `exposes`, `files`), shared with Phase 4's module bundles.
- The core OpenAPI: `GET /api/ui/manifest`, `200` with `ui-manifest.v1`, `401` and `403` as
  `/api/me/permissions`.
- `packages/system-modules/kn-shell/routes.json`: the route `shell.setup`.
- `packages/system-modules/kn-edge/platform/setting-definitions.json`:
  - `edge.response-headers`' value pattern also allows `{scriptHashes}`;
  - the seeded `shell` CSP is `… script-src 'self' {scriptHashes}; …`.
- `@kn/protocol` regenerated.

kn-core vendors the two `system-modules` files (`scripts/vendor-system-modules.sh`).

## 8. Docs to update

- **kn-shell.**
  - `CLAUDE.md`: the workspace map (`mfe/setup/`, `packages/shell-api/`, `packages/mfe-vite/`),
    the split rule ("setup code is bundle code; a setup screen is a view of it", spec p2/41), the build checks and the new security paths.
  - `.claude/docs/`: a page on bundles and the loader.
- **kn-core.** `docs/ui-routes.md`: the manifest endpoint, the renamed key and the vendored route.
- **kn-edge.** `CLAUDE.md` or docs: `{scriptHashes}` and the response strip.
- **kn-dev.**
  - `ROADMAP.md` and `specs/p2/README.md`: in this spec's PR.
  - `specs/ops/homelab-staging.md` §6 gets the slice's check: a member's walk requests nothing
    under `/ui/setup/`, and an admin opens `/setup` (README → Staging).
  - This status line.
- **kn-dev `acceptance/`.** `acceptance/ui/README.md`'s file and inventory tables, and `acceptance/gate/p1.yaml`'s count
  and exclusions: in the tests' PR.
- **Inventory.** No row turns green. `core.modules.ui-bundles` keeps its Phase 4 target.

## 9. As built

Implementer session: 2026-11-02 (started by the kn-dev orchestrator session).

| Repo | Change |
|---|---|
| kn-protocol | [#27](https://github.com/kelta-io/kn-protocol/pull/27): `ui-manifest.v1`, `ui-bundle-manifest.v1`, `GET /api/ui/manifest`, the `shell.setup` route, `{scriptHashes}` in `edge.response-headers`, `shell.setup-hub` → `core.setup-hub` |
| kn-edge | [#9](https://github.com/kelta-io/kn-edge/pull/9), `v0.1.6`: `{scriptHashes}` from `Kn-Script-Hashes`, every `Kn-*` response header stripped, the once-per-profile warning |
| kn-shell | [#11](https://github.com/kelta-io/kn-shell/pull/11): the workspace (`mfe/setup`, `@kn/shell-api`, `@kn/mfe-vite`), the loader, the import map and its include, the checks, nginx and the image; tagged `v0.2.0` |
| kn-core | the manifest route, the vendored route and setting, the seed's `core.setup-hub`, the C6 test |
| kn-dev | `acceptance/ui`'s manifest case reads the JSON:API document; staging check V10 |

Where the build differs from the text above, or settles what it left open:

- **`@kn/shell-api` has two more members:** `useLocalStorage()` (the hub's pinned and recent
  entries) and `useCollections(scope)` (the shell's collection lists, which the resource browser
  and the wizard read). It also re-exports `mayOpen` and `byOrderThenName`, so a bundle sorts and
  filters as the shell does.
- **A record action carries its `messages`.** The router registers them when it loads the
  action. Pages and the chrome call `useMessages(SETUP_MESSAGES)`. The shell's catalog only adds
  keys and never overwrites one.
- **B7's scope.** The rule covers bundle source only. A bundle's tests, its `src/testing.tsx`
  and its `vite.config.ts` may import the shell's test harness (`src/testing/`), so setup pages
  are tested in the real router. `src/**` never imports `mfe/**`, tests included.
- **The manifest's handler.** core-authz serves it (`core_authz::api`, beside `/api/me/*`),
  because it needs the caller, and core-authz depends on core-api, not the reverse.
  `core_api::ui_manifest` builds the document with `kn-jsonapi`.
  - Any query parameter answers `400 INVALID_QUERY` with `source.parameter`.
  - `403` (`FORBIDDEN`) without `API_ACCESS` is checked in core too, after the edge.
- **C6 is a core-model test, not a package check.** A package check cannot know a module's
  keys. `ui_routes::tests::component_refs_are_known_keys` reads a copy of the bundle's keys
  (`setup-bundle-keys.json`). It also checks each row's `params.actions`.
- **Vendoring.** kn-core took only this slice's two changes from kn-protocol: the `shell.setup`
  route, and `{scriptHashes}` in `edge.response-headers`' pattern and seeded CSP. kn-protocol's
  `main` also holds later slices' changes (`{imageOrigins}`, the PAT policy, audit settings),
  which those slices vendor themselves.
- **An empty `{scriptHashes}`** drops the space before it, so a response without the header gets
  `script-src 'self';`.
- **`pnpm dev`** builds the bundle once before Vite starts. There is no watch mode: rerun it
  after a bundle change.
- **The bundle's version is kn-shell's.** The image check runs `nginx -t`, and it fails the
  build without `index.html` or the bundle manifest.
- **`forSlice('p2/09a')` stays on `setup-mfe.spec.ts`.** It tags the cases and keeps them out of
  the Phase 1 gate. They run with `KN_SLICES=p2/09a` and in Phase 2's gate.
