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

## Who sees what

`GET /api/ui/manifest` (kn-core) lists only the routes the caller may open, and only the setup
categories they reference. A member's table has no setup route, so the router never asks the
loader for a setup key and the browser never requests `/ui/setup/`. The shell's router also
shows not-found for a row the caller may not open (C3).

## Build

`pnpm run build`: `scripts/catalog.mjs --check` (the component catalog's S1, S2, S4: kn-dev spec
p2/09), `vite build -c mfe/setup/vite.config.ts` (`knMfe` → `dist/ui/setup/`), then the
shell (`knShellHost` → `dist/ui/shell/`, the include, `.kn-build/shell.json`), then
`scripts/check-bundles.mjs`, then compression. Under Vitest the bundle map comes from
`mfe/*/exposes.json` and the router loads the bundle's source modules (`mfe/setup/src/testing.tsx`).

## Adding to a bundle

- A new page, chrome or record action: add it to `mfe/setup/exposes.json`; the key is the route
  target's component ref (`core.*`) or the chrome name. A page or action also gets a descriptor
  in `mfe/setup/src/descriptors/` (placement `route` or `record-action`, kn-dev spec p2/09) and
  joins that directory's `index.ts`; then `pnpm run catalog` regenerates `catalog/components.json`.
- Its messages go in `mfe/setup/src/messages.ts`; a page calls `useMessages(SETUP_MESSAGES)`, an
  action carries `messages`.
- A new shared import: if the specifier is on the shared list, the facade grows by itself. A new
  specifier is a change to `packages/mfe-vite/src/shared.ts` (a security path).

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
