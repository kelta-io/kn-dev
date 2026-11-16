# UI bundles

Spec: kn-dev `specs/p2/09a-setup-mfe.md`. The setup UI is the first bundle; Phase 4 modules use the
same contract.

## The chain from the HTML to every file

1. The edge's `shell` CSP has `script-src 'self' {scriptHashes}`. nginx sends
   `Kn-Script-Hashes: '<sha256 of the import map>'` with `index.html` (the build's include
   `dist/nginx/kn-script-hashes.conf`, copied to `/etc/nginx/`). The edge fills the placeholder
   and strips the header (kn-edge ≥ v0.1.6).
2. The import map, inline in `index.html` before the module script, maps each shared specifier a
   bundle imports to a content-hashed facade chunk under `/ui/shell/assets/`. A facade exports
   exactly the names the bundles import (`preserveEntrySignatures: 'exports-only'`), so a bundle
   runs on the shell's one React.
3. `virtual:kn-bundle-map` (built from each bundle's built `ui-manifest.json`) pins each bundle's
   manifest by SHA-256 and lists its exposed keys, plus each shared module's version and facade
   exports.
4. The loader (`src/boot/bundles.ts`) fetches the manifest with `integrity`, re-checks its hash,
   its schema and its shared ranges, adds `<link rel=modulepreload integrity>` for the expose's
   file and its static closure, then `import()`s it. A preload error means no import.
5. On failure: the first one reloads the page once (the Phase 1 guard `kn_shell_chunk_reload`);
   after that `BundleUnavailableError` and the `bundle-unavailable` notice, whose Retry loads
   again. A success clears the guard.

## Module bundles (kn-dev spec p4/08)

A tenant's installed modules ship UI under `/ui/modules/<id>/<hex>/`, served by kn-core, not by
this image. The chain:

1. **Refs** (C9): the manifest's `moduleBundles` relationship (included `ui-module-bundles`) is
   read by `readModuleRef` in `src/boot/bundles.ts`. L1 (module id grammar, not reserved: `kn`,
   `core`, `shell`, `tenant`, `label`), L2 (the manifest path is
   `/ui/modules/<id>/<hex>/ui-manifest.json`), L3 (each exposed key starts with `<id>.`, kind
   `block` or `action`), L4 (no first-party key) and L5's ref half (a block has its contract, an
   action none) refuse a ref before any request; a refusal is logged once per check, never with a
   value. The refs are replaced at each manifest re-read.
2. **Load** (C9): on the first node or record page that needs a key, `createModuleLoader` fetches
   the module's manifest with the ref's `integrity` (`credentials: 'omit'`), re-checks its hash and
   schema, L5 (name, version and exposes equal the ref's), L6 (every file under the ref's
   `assets/`) and each shared range against `catalog/module-surface.json`, preloads the file and
   its closure with SRI, `import()`s it and accepts only a frozen `ModuleComponent`
   `{key, kind, value}` whose `key` and `kind` match. It never reloads by itself.
3. **Resolution** (C10, `src/views/moduleBlocks.tsx`): the compiled table and registry, then
   first-party bundles, then a ref whose `moduleId` is the key's first segment. A failure shows
   that node's `view-node-<id>-module-unavailable` (`role="status"`) with Retry
   (`-module-retry`): the manifest is re-read; a changed or departed ref remounts the node, the
   same ref reloads the page once (a browser keeps a failed module fetch). A key whose owner is
   not first-party and that no ref exposes shows the status without Retry. Module record actions
   join the provider through `src/router/recordActions.tsx`; a failed one is left out.
4. **Scope** (C11, `scripts/module-scope.mjs`): the one inline import map gains
   `"scopes": {"/ui/modules/": …}`: each surface specifier to its module facade
   `/ui/shell/assets/shared-module-<name>-<hash>.js` (exactly the surface's names, B15), every
   other top-level specifier to `shared-module-refused-<hash>.js`, which throws when evaluated. A
   module therefore cannot reach `@kn/shell-api/setup`, `@kn/blocks/view-runtime`, `react-dom` or
   `react-router`. The `Kn-Script-Hashes` include holds the whole map's hash. B4 checks the scope,
   B16 the module facades' bytes (outside B5's end-user graph).

## Isolated module UI (kn-dev spec p4/14)

A module a tenant admin installed by URL (a tenant version) never runs on the app origin. Its UI
runs in a sandboxed frame on the **isolated origin** (`edge.isolated-ui.origin`, served by kn-core
through the edge's isolated host), and reaches the shell only through the message bridge
`ui-bridge.v1`. Nothing of the frame enters the shell's module graph (C11): the shell never
fetches, preloads or imports an isolated file and never adds the isolated origin to an import map.

1. **Refs** (C10, `src/boot/isolated/refs.ts`): the manifest's `isolatedModules` (included
   `ui-isolated-modules`: `moduleId`, `version`, `name`, `frames`, `exposes`), replaced at each
   re-read. IL1 (module id grammar, not reserved), IL2 (`frames` is absolute, `https` or loopback
   `http`, on neither `location.origin` nor the issuer's origin, at exactly
   `/<slug>/module-ui/<moduleId>/<64 hex>/frames/`, no query, fragment or userinfo), IL3 (keys
   start with `<moduleId>.`, kind `block` only), IL4 (`slots: []`), IL5 (no first-party key) and
   IL6 (a module id in `moduleBundles` and `isolatedModules`, or twice, refuses every ref of it in
   both: `partitionRefs`, applied in `Workspace` before either list is read). A refusal is logged
   once per check, never with a value.
2. **Resolution** (`src/views/moduleBlocks.tsx`, step 3): a key whose first segment is an
   isolated ref's `moduleId` resolves to an entry with the ref's contract and the frame element as
   its component. An isolated key is never a record action (IL3 admits blocks only).
3. **The frame** (C12, C18, `src/boot/isolated/IsolatedBlock.tsx`): the attribution line
   `view-node-<id>-module-source` ("Third-party module · {name} ({moduleId})",
   `shell.module.isolatedSource`, sticky, outside the frame), then `<iframe>` with exactly `src`
   (`frames` + `encodeURIComponent(key)` + `.html`), `sandbox="allow-scripts"`,
   `referrerpolicy="no-referrer"`, `title`, `data-testid="view-node-<id>-module-frame"`, `class` and
   the height (`150px` until the first `resize`). A bridge that ends shows
   `view-node-<id>-module-unavailable` with Retry, which inserts a new element; the ref leaving
   shows it without Retry; at most 32 frames per page (`IsolatedRefs.claimFrame`).
4. **The bridge** (C13, C14, C16, `src/boot/isolated/bridge.ts`): the first exact `hello` from the
   element's `contentWindow` with origin `"null"`, before its second `load`, gets `connect` with one
   `MessageChannel` port, then `init`; any second `load` ends the bridge, and no window message is
   read after `connect`. Each port message is checked against `ui-bridge.v1` and Annex B's limits
   (`BRIDGE_LIMITS` from `@kn/shell-api/isolated`): `resize` clamped and 30/s, `emit` declared
   events only and 20/s (to the node's `on` handler), `navigate` to `<moduleId>.` routes of the
   route table with the person's focus in the frame, one per focus. `bridge.test.ts` runs
   kn-protocol's vectors (vendored in `@kn/sdk`'s `src/schemas/`).
5. **Calls** (C15, `src/boot/isolated/calls.ts`): the path grammar first (`BRIDGE_NOT_ALLOWED`),
   then `@kn/sdk`'s `moduleRoute` on `/{slug}/modules/<ref's moduleId>[path]`, at most four in
   flight; the reply carries the status (a module's `401` too), `content-type`,
   `content-disposition`, `content-language`, `retry-after` and the body as an `ArrayBuffer`. A
   `cancel` aborts the call, and neither gets a reply.
6. **The view builder** (C17, `mfe/setup/src/blocks/builder/IsolatedBindingNotice.tsx`): beside an
   isolated block's props, "This block's module can receive what you bind into it"
   (`setup.viewBuilder.isolatedBinding`); the builder reads the isolated keys from
   `GET /api/ui/manifest`.

## Who sees what

`GET /api/ui/manifest` (kn-core) lists only the routes the caller may open, and only the setup
categories they reference. A member's table has no setup route, so the router never asks the
loader for a setup key and the browser never requests `/ui/setup/`. The shell's router also
shows not-found for a row the caller may not open (C3).

The shell also refuses at run time (kn-dev spec p2/41 → How admin code stays out, item 5), for a
SQL edit or a race: `bundleKeysOf` returns nothing and `chromeOf` gives no bundle chrome for a row
whose `area` is not `setup`; `ViewPage` hands the block loader only to a setup row, and the view
runtime resolves a `bundle: setup` key only under a setup route (elsewhere the node shows
`view-node-<id>-unsupported` and requests nothing); `/app/views/:view` refuses a render of area
`setup`.

A setup view also loads the record actions its props name (`kn.record-detail`'s `actions`, such as
`core.users.invite`): every string in a node's props whose key the bundle exposes as kind
`action` loads through the same loader, its messages join the catalog, and `ViewPage` adds it to
the blocks provider's `recordActions` (`src/router/recordActions.tsx`, shared with a bundled row),
so the detail's "More actions" shows it. Only a setup row has the loader, so no other row loads one.

## The setup chrome (kn-dev spec p2/41)

The `setup` chrome expose (`src/SetupChrome.tsx`) is a host: it records hub visits, registers the
bundle's default messages and renders `@kn/shell-api`'s `SetupHost`, the shell's lazy chunk
`src/pages/SetupHost.tsx`. The host reads `GET /api/ui/messages` (the data catalog: `replace`
writes over the shell's catalog, so data wins over a bundle default) and the view
`core.chrome.setup` through the ordinary render route, both before the first setup render, then
mounts the view around the router's outlet with the chrome blocks of `src/chrome/` (`kn.setup-frame`,
`kn.brand`, `kn.setup-breadcrumb`, `kn.command-palette`, `kn.shell-slot`, `kn.user-menu`,
`kn.setup-menu`, `kn.outlet`) and stays mounted across setup navigation.

- `kn.outlet` renders `SetupOutlet` (`src/chrome/setupOutlet.tsx`): `main#main` with the page,
  then `shell.overlay` rows. It registers with the host; after the view's first commit the host
  needs exactly one registration.
- **Fallback frame** (`src/chrome/SetupFallbackFrame.tsx`, `setup-fallback-frame`): the chrome
  view missing at the first read, unpublished, unparsable, unreadable (503, timeout, network),
  its blocks failing to load, or no single outlet. Skip links, the brand, p2/22's last-resort
  items, the user menu, `open-safe-mode` for an eligible caller, and the outlet. It retries the
  view at each tick. A 404 after the view was open shows not-found (a revocation closes).
- **Liveness** (R11): the chrome view re-admits at each `ui.manifest.recheck-seconds` tick (a moved
  `contentHash` swaps the tree), the page view does the same through its own gate, the manifest
  watcher's timer runs while a setup row is current (at most 300 seconds), and a moved
  `messagesVersion` re-reads the catalog. A failed first catalog read shows `view-error` with Retry.
- **Safe mode** (`src/boot/safeMode.ts`, `src/chrome/safeMode.tsx`): `?safe-mode=1` or the
  `open-safe-mode` link; boot posts `/api/ui/safe/entries` first and enters only if it succeeds;
  `sessionStorage` `kelta_safe_mode` = `<slug>:<user id>`, cleared by another tenant or principal;
  every re-read goes to `/api/ui/safe/{manifest,views/{name},messages}`; views have no watch;
  `safe-mode-banner` (`role="status"`, Exit) above every page.
- Tests: `mfe/setup/src/testing.tsx` serves the seeded chrome (`test/fixtures/ui-views-chrome.json`)
  and an empty catalog by default; `mfe/setup/src/chrome/host.test.tsx` covers the host.

## Build

`pnpm run build`: `scripts/catalog.mjs --check` (the component catalog's S1, S2, S4: kn-dev spec
p2/09), `vite build -c mfe/setup/vite.config.ts` (`knMfe` → `dist/ui/setup/`), then the
shell (`knShellHost` → `dist/ui/shell/`, the include, `.kn-build/shell.json`), then
`scripts/check-bundles.mjs`, then compression. Under Vitest the bundle map comes from
`mfe/*/exposes.json` and the router loads the bundle's source modules (`mfe/setup/src/testing.tsx`).

## Adding to a bundle

- A setup screen is a view of blocks (kn-dev spec p2/41): the bundle exposes blocks, record
  actions and its chrome, never a page (B10). The router can still render a `component` target,
  for the shell's own pages.
- A new block, chrome or record action: add it to `mfe/setup/exposes.json` (a block's entry is
  `src/blocks/index.ts`, a chrome view's block's `src/chrome/index.ts`, through `defineBlock`); the key is the view node's type (`kn.*`), the
  record action key (`core.*`) or the chrome name. A block or action also gets a descriptor in
  `mfe/setup/src/descriptors/` (placement `view` or `record-action`, kn-dev spec p2/09, with
  `authorPermission` when placing it needs one) and joins that directory's `index.ts`; then
  `pnpm run catalog` regenerates `catalog/components.json` and `src/blocks/compiled.json`. A
  block's key must not be taken by `@kn/ui` or `@kn/blocks` (S1).
- Its messages go in `mfe/setup/messages/en.json`; block code calls `t()` and never renders a
  literal a user sees (B11). The loader adds a block's messages, an action carries `messages`.
- Route names, collection names and choices are props: no seeded route or routed collection
  name is a literal in `mfe/setup/src` (B12; `api.ts` holds the system resource types the
  blocks' own API calls name). A URL attribute is a literal or `navigation.href(…)`, never a
  bound value (R18; the one named exception is `pullRequestHref(…)` in
  `blocks/config/ConfigGit.tsx`: a push's server-derived `pullRequestUrl`, linked only when it is
  `https` and ends in that row's own repository and number, kn-dev spec p3/15 C13). `scripts/check-bundles.mjs`'s `checkSetupSource` runs B10–B12 and R18 on
  the source in `pnpm run build`; `scripts/check-bundles.test.mjs` gives each a failing fixture.
- A new shared import: if the specifier is on the shared list, the facade grows by itself. A new
  specifier is a change to kn-sdk-web's `packages/mfe-vite/src/shared.ts` (a security path there),
  then a pin bump here. A first-party member of the shell is imported from `@kn/shell-api/setup`.

Picklist setup uses the catalog renderer keys to show a compact source/options editor in the
field dialog and collection wizard. Local rows edit exact stored values, labels, optional colors
and active state; shared sources use the tenant list name. Empty/duplicate values and malformed
colors show an inline error. Source edits preserve existing dependency mappings, whose advanced
configuration remains in the generic config browser. Create sends `picklist` with the field;
PATCH preserves it while changing labels or other field properties. Record controls and display
labels come from the same SDK metadata contract. All four SDK source dependencies stay on one
exact commit during the Phase 2 release hold.


Formula integration adds `@kn/formula` to the shared host specifiers and the sibling-source
preview alias. It has no React or WASM initialization at import: only explicit preview loads
its transport and WASM asset. The four SDK subdirectory dependencies pin one source commit;
this wiring prerequisite does not implement field setup or complete slice16 acceptance.


The setup field dialog consumes `FormulaEditor` from the shared blocks facade; the wizard
supports draft editing without dispatching a check for a nonexistent collection. Existing
collection fields bind checks to real collection/field IDs and explicit caller sample values.
Setup owns the sample JSON editor and field metadata writes; shared SDK components own check
results, diagnostics, lazy WASM initialization and read-only computed record display. No setup
implementation is imported into the end-user entry. Keep the existing bundle budget and CSP.
