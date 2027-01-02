# UI bundles

Spec: kn-dev `specs/p2/09a-setup-mfe.md`. The setup UI is the first bundle. Every bundle is
first-party: a module's UI is catalog views, with no UI code (kn-dev spec p4/16).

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

## No module code (kn-dev spec p4/16 C15)

A module's UI is catalog views: ship ui-views, ui-routes, ui-slot-assignments and ui-messages in its
package, with no UI code. The module loader and module refs (p4/08), isolated frames and the
`ui-bridge.v1` bridge (p4/14), the `/ui/modules/` import-map scope and its module facades are
deleted. The import map has no `scopes` (B4), so the `Kn-Script-Hashes` include is the hash of the
one map `knShellHost` writes. A view key whose owner is not first-party resolves like any unknown
key: `view-node-<id>-unsupported`, and nothing is fetched (`src/views/unknown-key.test.tsx`).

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
  in the same PR (`@kn/mfe-vite` is `workspace:*`). A first-party member of the shell is imported from `@kn/shell-api/setup`.

## Fields and formulas in setup (kn-dev spec p8/40)

- A setup surface that names a field uses `@kn/blocks`' `FieldBinder`; one that holds a formula uses
  `FormulaEditor` with its `usedBy`. Neither gets a select of its own.
- `core/schemaFields.tsx`: `kn.config-editor` draws an attribute from the type's own JSON Schema
  (`GET /api/admin/config/types/{type}`) with `JsonSchemaForm` (kn-dev spec p8/43 R1–R6): a string
  with an `enum` (a select) or an `x-kn-ref` by key (a picker that shows names and stores the key),
  a `JSON` attribute whose property has a schema, a field name or a `formula.boolean` of a type
  listed in `api.ts` `FORMULA_SURFACES`, and a `JSON` attribute with `x-kn-schema-from` (a job's
  `parameters`), whose schema is read from the chosen item: until one is chosen the field says what
  to choose, and a change of item keeps the members both schemas have. What has no schema, or one
  that refers back to its own root (a schema for schemas), stays the record form's JSON text. A new
  config type gets all this from its definition; a view's `fieldEditors` still win.
- A member's JSON text that does not parse makes the whole attribute unsendable (`UNPARSED`): the
  form refuses Save at that field. An untouched attribute is never sent.
- `core/names.ts` derives an API name from a display name: a collection's in the wizard, a field's
  in `FieldDialog` (kn-dev spec p8/43 R24), until the admin types one.
- The view builder passes the enclosing record block's collection (`recordPage.ts` `recordAround`),
  the page's `sources` and the previewed record to the form, and edits `visibleWhen`.
- The flow designer suggests `$.record.attributes.<field>` from a record trigger's literal collection.
- A flow tool's `configEditor` names an entry of the literal table in `blocks/flows/editors.ts`: the
  parameters it edits in place of their generated controls, and what a new step starts with. An unknown
  key gets the generated form (kn-dev spec p8/42 C4). `core.flows.script` is `script.tsx`, the script
  field and its Edit and try; the browser never parses or runs the script.
- A flow catcher's error names go through `blocks/flows/catchers.ts` (`errorEquals`, and the names
  offered per type of state and kind of tool). They mirror `kn-core/crates/core-flows/src/errors.rs`:
  a name added there that a catcher can take is added here (kn-dev spec p3/13 D30).

## The provisioning block (kn-dev spec p9/13 R16)

`core.org-node-provision` (`src/blocks/org/OrgNodeProvision.tsx`, descriptor `src/descriptors/org.ts`,
`authorPermission` `MANAGE_ORG_TREE`). Props: `parent` (bindable, required: the node the new one goes
below) and `nodeRoute` (the route a created node opens, with `id`). Without `MANAGE_ORG_TREE` it
reads nothing. It reads `GET /api/org-node-templates`, `GET /api/org-node-types` and the parent
(`fields[org-nodes]=name,nodeType`), and offers only the templates whose node type's `allowedParents`
hold the parent's type. The form: name, description, template, external key (always shown, with a
hint that only the root sets one; a node admin's value is `403` at `/data/attributes/externalKey`,
shown at the field) and, when the template names an `adminProfile` and the caller holds
`MANAGE_USERS`, the first admin's email and names. One `POST /api/org-node-provisions` (kn-dev spec
p9/12 R7); a `201` opens `nodeRoute`; each refusal shows at its pointer (`refusalsByField`; the
parent's and unknown pointers are the form's); a timeout or failed fetch is a lost answer, never
sent again (the button stays off; p9/12 R13). kn-core places it on the node page's Add below tab
(`core.org.nodes.detail`, `parent` `$route.id`, `nodeRoute` `core.org.nodes.detail`; that route
needs `MANAGE_ORG_TREE`, so the tab's gate is the route's). Test `OrgNodeProvision.test.tsx`, on a
mocked API.

## The invitation block (kn-dev spec p9/07 R20, R34)

`core.org-node-invite` (`src/blocks/org/OrgNodeInvite.tsx`, descriptor `src/descriptors/org.ts`,
`authorPermission` `MANAGE_USERS`), placed by kn-core's view `core.org.people.invite`. Prop:
`personRoute` (the page an invitation opens, with the invited user's id). Without `MANAGE_USERS` it
reads nothing. It reads `GET /api/assignable-profiles` (the profiles the caller may grant) and
searches `GET /api/org-nodes` by name (`filter[name][icontains]`, the nodes in the caller's reach).
The form: email, first and last name and the kind of account (used only for a new user, p9/07
R21), the node and the profile. One `POST /api/org-node-invitations`; a `202` opens `personRoute`
with the answer's `user`; each refusal shows at its pointer (`refusalsByField`; one with no known
pointer, such as `NODE_ADMIN_SELF`, is the form's); a timeout or failed fetch is a lost answer,
never sent again. The block does not guess the binding node: the server's `ORG_NODE_NOT_BELOW`
shows at the node. Test `OrgNodeInvite.test.tsx`, on a mocked API.

`kn.setup-breadcrumb`'s `homeRoute` falls back like the user menu's Setup entry (kn-dev spec p9/13
R1): a hub the manifest does not list is the first offered setup route by category, then
`sortOrder` (`src/chrome/setupHome.ts`, the same rule as the shell's `src/chrome/setupEntry.ts`,
kept twice since neither side imports the other, B7).

Picklist setup uses the catalog renderer keys to show a compact source/options editor in the
field dialog and collection wizard. Local rows edit exact stored values, labels, optional colors
and active state; shared sources use the tenant list name. Empty/duplicate values and malformed
colors show an inline error. Source edits preserve existing dependency mappings, whose advanced
configuration remains in the generic config browser. Create sends `picklist` with the field;
PATCH preserves it while changing labels or other field properties. Record controls and display
labels come from the same SDK metadata contract. All four SDK dependencies are `workspace:*`
(kn-dev spec ops/monorepo D5).


Formula integration adds `@kn/formula` to the shared host specifiers and the sibling-source
preview alias. It has no React or WASM initialization at import: only explicit preview loads
its transport and WASM asset. The four SDK dependencies are `workspace:*`;
this wiring prerequisite does not implement field setup or complete slice16 acceptance.


The setup field dialog consumes `FormulaEditor` from the shared blocks facade; the wizard
supports draft editing without dispatching a check for a nonexistent collection. Existing
collection fields bind checks to real collection/field IDs and explicit caller sample values.
Setup owns the sample JSON editor and field metadata writes; shared SDK components own check
results, diagnostics, lazy WASM initialization and read-only computed record display. No setup
implementation is imported into the end-user entry. Keep the existing bundle budget and CSP.
