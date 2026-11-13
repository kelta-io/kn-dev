# Test fixtures

Copies of kn-core's seed (`metadata/system/records/ui-routes.json`, `ui-setup-categories.json` and
`ui-menus.json`). `src/router/build.test.tsx` builds the route tree from them (spec
p1/11 → Test map, the route-tree table test); `src/testing/shell.tsx` renders pages with them.
When core's seed changes, copy the files again.

`ui-views-chrome.json` holds the setup chrome view `core.chrome.setup` (kn-dev spec p2/41) as
kn-core seeds it in `metadata/system/records/ui-views.json`; `mfe/setup/src/testing.tsx` serves it
as the chrome's render, so the bundle's tests run through the real host.

`flow-corpus.v1.json` is kn-protocol's `schemas/flows/flow-corpus.v1.json` (kn-dev spec p3/02, p3/13
C4): `mfe/setup/src/blocks/flows/document.test.ts` checks that every schema-valid document loads and
saves unchanged. When kn-protocol's corpus changes, copy the file again.

`component-contract-vectors.json` is kn-protocol's `schemas/ui/component-contract-vectors.json`
(kn-dev spec p4/08 C16): `scripts/check-catalog.test.mjs` checks the catalog's block contracts
match it. When kn-protocol's vectors change, copy the file again.
