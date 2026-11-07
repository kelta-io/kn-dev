# Test fixtures

Copies of kn-core's seed (`metadata/system/records/ui-routes.json`, `ui-setup-categories.json` and
`ui-menus.json`). `src/router/build.test.tsx` builds the route tree from them (spec
p1/11 → Test map, the route-tree table test); `src/testing/shell.tsx` renders pages with them.
When core's seed changes, copy the files again.

`ui-views-chrome.json` holds the setup chrome view `core.chrome.setup` (kn-dev spec p2/41) as
kn-core seeds it in `metadata/system/records/ui-views.json`; `mfe/setup/src/testing.tsx` serves it
as the chrome's render, so the bundle's tests run through the real host.
