# Test fixtures

Copies of kn-core's seed (`metadata/system/records/ui-routes.json`, `ui-setup-categories.json` and
`ui-menus.json`). `src/router/build.test.tsx` builds the route tree from them (spec
p1/11 → Test map, the route-tree table test); `src/testing/shell.tsx` renders pages with them.
When core's seed changes, copy the files again.
