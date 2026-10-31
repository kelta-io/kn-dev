# extract_frontend.py — frontend, test and doc extractors

```bash
python3 inventory/gen/extract_frontend.py --ref <kelta checkout> --out inventory/sources/
```

Python 3.12, stdlib + PyYAML. Reads only; writes `sources/<kind>.json` (sorted by `id`, keys
sorted, no timestamps) and `sources/_meta_frontend.json` (`refSha` from `<ref>/.ref-sha`, falling
back to `.git/HEAD` without running git). Two runs on the same ref produce byte-identical files.

Counts below are for the reference snapshot `ef88109646df22b979fea913a0791732a4f6e0df`.

## How the extraction works

Everything is static. TS/TSX and Java sources are first **masked**: comments are blanked, and the
contents of string, template and regex literals are blanked (delimiters kept), so brackets can be
matched and regexes cannot hit text inside strings or comments. Literal values are read back from
the original text by offset. Object literals are read with a top-level property splitter, so a
property is only found at the right nesting depth.

What masking does not handle (accepted risk; none of it occurs in the files read):

- An apostrophe in JSX text is treated as plain text only when its line has no second quote.
  A `//` inside JSX text would be taken as a comment.
- Regex-vs-division is decided from the previous token. That is the usual heuristic and it
  can be wrong after `)`. A wrong guess is limited to one line.

Every item has `id`, `file` (repo-relative) and `line` (an int, or null for whole-file items).

| Kind | id prefix | Expected (source of the number) | Actual |
|---|---|---|---|
| ui-routes | `ui-route:` | ~110 (brief) | 108 |
| ui-setup-entries | `ui-setup-entry:` | — | 43 |
| ui-registries | `ui-registry:<registry>:` | — | 156 in 11 registries |
| ui-nav-grammar | `ui-nav-grammar:` | — | 6 |
| i18n | `i18n:` | — | 6 locales |
| e2e-tests | `e2e:` | ~352 (brief) | 353 declarations, 368 at run time |
| e2e-specs | `e2e-spec:` | 96 (brief) | 96 |
| harness-tests | `harness:` | ~59 classes / ~102 tests (brief); "40 scenario classes" (`testing.md`, stale) | 62 classes / 118 tests |
| router-goldens | `router-golden:` | ~114 (brief) | 114 |
| ci-scripts | `ci-script:` | — | 34 |
| cli-commands | `cli-command:` | "86 commands" (`_archive/status-history`, stale) | 127 |
| sdk-exports | `sdk-export:<entry>:` | — | 380 |
| status-rows | `status-row:` | ~87 table lines incl. headers (brief) | 87 (83 table rows + 4 prose) |
| docs | `doc:` | 72 archived specs in 12 areas (brief) | 112 (72 archived) |
| testids | `testid:` | ~540 (brief) | 568 |

## Per kind

### ui-routes (108)

**Source:** every `<Route>` in `kelta-ui/app/src/App.tsx`. That is the only file that defines
routes; there are no nested route files and no `useRoutes`/`createBrowserRouter`. The 110
`grep '<Route'` hits include the two `<Routes>` lines, so 108 is the complete set.

**How:** a JSX tag scanner keeps a parent stack from `</Route>` closers. It reads these
attributes: `path`, `index`, and `element={…}`.

- **Paths.** Routes inside `TenantRoutes` are prefixed with `/:tenantSlug`. On a custom domain
  the same routes are mounted at `/` (see `ui-route:/* [mount]`).
- **Index routes.** An `index` route gets the suffix ` [index]`.
- **Mounts.** The App-level mounts get the suffix ` [mount]`.
- **The page component.** This is the first JSX tag in `element` that is not a wrapper
  (`AdminPageRoute`, `ProtectedRoute`, `RequirePermission`, `Suspense`). Tags inside a
  `fallback={…}` are ignored.
- **Fields from wrappers.** `permission`, `adminLayout` and `authRequired` come from the wrappers
  and are inherited by child routes.
- **Redirects.** `redirectTo` is the `Navigate to` target resolved against the parent path. The
  local `NavigateWithTraceId` helper is followed into its function body.
- **Component file.** This is resolved through the `React.lazy(() => import(…))` table and the
  eager imports.

**Area** is inferred, never read:

| Area | Rule |
|---|---|
| `app` | Path starts with `app` |
| `setup` | Has `AdminPageRoute`, or has a permission outside `/app` (the full-screen flow designer has `RequirePermission` only), or is a legacy path that redirects into `monitoring/*` |
| `public` | `login`, `unauthorized`, or the tenant catch-all |
| `auth` | `auth/callback` |
| `shell` | The 4 App-level routes: the 2 mounts plus the `NoTenantPage` routes `/` and `*` |

Result: setup 80, app 20, shell 4, public 3, auth 1.

**Gaps:**

- There is **no `portal` area**. The SPA has no portal-specific routes; portal users get the same
  `/app` tree, and access differs server-side. The kind is empty by observation, not by omission.
- Routes contributed at run time are not visible here. Runtime-module UI bundles are loaded by
  `PluginProvider loadModuleBundles`.
- Eight top-level setup routes are not hub entries (join with `ui-setup-entries`). They are
  `ai-settings`, `dashboards`, `email-settings`, `map-settings`, `reports`, `system-health`,
  `tenant-dashboard`, and `setup` itself. Each may still be linked from inside another page.
- The legacy observability redirects are listed as routes, with `redirectTo` set.

### ui-setup-entries (43)

**Source:** `CATEGORIES` in `pages/SetupHomePage/SetupHomePage.tsx`. Each `items[]` object gives
these fields: `label` (from `name`), `targetPath`, `description`, `permission` and `icon`.

- `categoryLabel` is resolved from `en.json`, using the category's `titleKey`.
- `group` (core / automation / platform) comes from `GROUP_OF`.
- `routeFound` checks `/:tenantSlug<path>` against `ui-routes`. All 43 entries match.

**Gap:** entries injected by plugins or modules are not visible (none exist statically).

### ui-registries (156)

One item per registered entry. `registry` names the registry; `key` is the entry's key.

| Registry | Count | Source |
|---|---|---|
| `page-widgets` | 33 | `kelta-worker/src/main/resources/page-widgets.json`, the catalogue generated from the UI widget registry and pinned by `registry.freshness.test.ts`. Cross-checked against `type:` declarations and `inputDescriptor(…)` calls in `widgets/builtins/` (`declaredIn`; `inCatalogue:false` would flag drift, and there is none). |
| `field-controls` | 23 | `CONTROLS` in `components/fieldControl/controls.tsx`. One entry per UI `FieldType`. |
| `record-rail-blocks` | 6 | `RailBlockDto` union in `hooks/usePageLayout.ts`. Labels come from `KIND_LABELS` in `RailBlocksEditor.tsx`. |
| `dashboard-widget-types` | 4 | `switch (component.componentType)` in `pages/app/DashboardViewPage`. |
| `flow-state-properties` | 8 | `switch (stateType)` in `FlowDesignerPage/components/PropertiesPanel.tsx`: state type to properties component. |
| `flow-task-params` | 14 | The `resource === 'X' && <XParams>` chain in `TaskProperties.tsx`, plus `module-action:*` (forms built from a module's `configSchema`). |
| `flow-task-resources` | 15 | `RESOURCE_GROUPS` in `FlowDesignerPage/types.ts`. `paramsForm` is null for `OUTBOUND_MESSAGE`, `INVOKE_SCRIPT` and `TRANSFORM_DATA`: they are offered in the picker but have no parameter editor. |
| `flow-canvas-node-types` | 4 | `NODE_TYPES` in `FlowCanvas.tsx`. |
| `plugin-extension-points` | 6 | The `register*` methods of `componentRegistry`, `registerFieldControl`, and `widgetRegistry.register`. These are the open registries; their members exist only at run time. |
| `shell-overlays` | 30 | Every component tag in the final `return (…)` of `EndUserShell`, `TenantScopedApp` (the provider stack, AI chat panel/trigger, toaster) and `AdminLayout`. Each has a `role`: provider / outlet / chrome. |
| `header-items` | 13 | `TopNavBar`: components imported from the app (not `ui/` primitives or icons), every `aria-label` control, and every `data-testid` (some are dynamic). |

**Gaps:**

- The admin `Header` component's items are not extracted.
- `shell-overlays` includes layout chrome (breadcrumb parts, `Link`). It is a complete list, not
  a curated one.
- `FieldRenderer`'s read-side plugin overrides are not separate entries: `field-controls` covers
  each type's View, Edit and Inline members together.
- The other registries named in the brief exist as listed. No hidden registry was found beyond
  these.

### ui-nav-grammar (6)

**Source:** `shells/EndUserShell/navTabs.ts` → `menuItemToTab`. The accepted patterns are:

- the group rule (an item with children);
- `path.startsWith('/resources/')` (collection);
- each `*_RE` regex constant (page, dashboard, report, chat).

Each item has: `kind` (the NavTab kind it maps to), a readable `pattern` such as
`[/app]/p/<id>`, the raw `regex` body, and the doc comment. Any other path is dropped by the
shell.

The MCP `apply_menu` validates against this grammar server-side. That copy is the backend
extractor's to list, not this one's.

### i18n (6)

**Source:** `kelta-ui/app/src/i18n/translations/*.json`. These are the only locale bundles in the
repo (kelta-web has none).

Each locale item has these fields:

- `keyCount` (leaf keys) and `namespaceCount`;
- `namespaces` and `namespaceKeyCounts`;
- `missingVsEn` and `extraVsEn`;
- `registeredInI18nContext` (imported by `I18nContext.tsx`).

| Locale | Leaf keys | Namespaces | Missing vs en |
|---|---|---|---|
| en | 1587 | 85 | — |
| pt | 967 | 64 | 620 |
| de | 947 | 63 | 640 |
| fr | 917 | 63 | 670 |
| es | 917 | 63 | 670 |
| ar | 650 | 45 | 937 |

**Gap:** tenant-authored translations (the `ui-translations` system collection) are data, not
bundles. They are not here.

### e2e-tests (353) / e2e-specs (96)

**Source:** `e2e-tests/tests/**/*.spec.ts`.

**How calls are classified:**

- Every `test(`, `test.only(`, `test.describe*(` call is found on masked text, and its argument
  span is matched. Nesting comes from span containment.
- `test.skip|fixme|fail(title, fn)` declares a test.
- `test.skip(condition, reason)` and `test.skip()` are modifiers. They apply to the enclosing test
  or describe block, or to the whole file.

**Fields:**

| Field | Values |
|---|---|
| `skip`, `fixme`, `fail`, `slow`, `only` | `declared`, `describe`, `conditional`, or null |
| `conditions` | The modifier's source text |
| `parameterized` | The test sits inside a `for` / `.forEach` / `.map` |
| `loops` | Resolved `for (const v of CONST)` loops, when `CONST` is a string-literal array in the spec or an imported file |
| `runtimeInstances` | How many cases the loop produces |

Test id: `e2e:<path under tests/> › <describe…> › <title>`. A describe titled by a loop variable
appears as `{variant}`.

**Counts:**

- Declarations: 353. A naive per-line count gives 353 as well.
- At run time: 368. `journeys/record-parity.spec.ts` has 15 tests × `RECORD_VARIANTS`
  (`admin`, `enduser`).
- 61 tests carry a conditional skip (env-gated: Mailpit, real sign-in, ephemeral stack, …).
- No test is `fixme` or `only`.

`e2e-specs` gives one item per file, with these fields:

- `caseCount` and `runtimeCaseCount`;
- `describeCount`;
- `configure`: the `describe.configure` arguments (serial mode, timeouts);
- `fileLevelConditions`;
- `testids`: referenced by the spec itself;
- `testidsViaImports`: from the page objects, helpers and fixtures it imports, transitively.

**Gaps:**

- `auth/auth.setup.ts` is excluded. It holds 1 `setup(…)` from the auth project and is not a spec.
- Tests generated from non-literal arrays get `runtimeInstances: null`. None occur.
- `testidsViaImports` over-approximates. It attributes every id in an imported page object to the
  spec, whether or not the spec calls the method that uses it.

### testids (568)

**Sources:** every e2e TS file: `tests/`, `pages/`, `helpers/`, `fixtures/`. Three reference forms
are recognised:

| Form | Match type |
|---|---|
| `getByTestId(lit)` and the page-object helper `this.testId(lit)` | exact |
| `[data-testid="…"]` | exact |
| `[data-testid^=…]` / `*=` / `$=` inside a string | prefix / contains / suffix |

One item per (value, match type). The id is prefixed `^` for prefix and `*` for contains. Template
literals and `'prefix-' + x` concatenation are kept as dynamic values: 59 of them, value written
with `${…}`.

**Counts:** 531 exact, 36 prefix, 1 contains. 472 of them are static exact ids. 19 ids are used
only by page objects that no spec imports.

**`foundInUi`** compares against every string literal and template literal in non-test
`kelta-ui/app/src` files:

| Value | Meaning | Count |
|---|---|---|
| `literal` | Exact string present | 360 |
| `template` | Matches a UI template such as `` `setup-item-${…}` `` | 146 |
| `template-shape` | A dynamic e2e id whose static parts equal a UI template's | 53 |
| `template-prefix` / `literal-prefix` | Weaker matches | 1 |
| `none` | Not found | 8 |

`foundInKeltaWebPackages` runs the same check over `kelta-web/packages`.

The 8 `none` ids are likely stale selectors or ids built entirely from variables:
`^layout-row-`, `^listview-row-`, `^module-card-`, `appointments-page-row-${…}`,
`chat-console-item-${…}`, `list-filter-{field,op,value}-${i}`.

**Gaps:**

- `getByTestId(variable)` cannot be resolved. All such calls are inside page-object helpers such
  as `base.page.ts`; specs have 0.
- A UI id built only from expressions, such as `` `${prefix}-row` ``, cannot be matched.
- `template` matches are pattern matches. They prove the UI *can* render the id, not that it does.

### harness-tests (118)

**Source:** every `@Test` in `kelta-test-harness/src/test/java`. That is 62 classes: 60 scenario
classes, `CerbosGeneratedPolicyIT`, and `KeltaStackDbConfigTest`.

**Fields:**

- `class`: nested classes are dotted, as in `KeltaStackDbConfigTest.CiPool`;
- `method`, `displayName`, `classDisplayName`, `annotations`;
- `suite`: from the pom, `*ScenarioTest`/`*IT` run in **failsafe** (113) and the rest in
  **surefire** (5).

**Access flags.** The brief's SQL-vs-HTTP flag is computed twice:

| Field | Scope | Result |
|---|---|---|
| `access` | Whole class file | sql+http 73, http 37, sql 3, none 5 |
| `methodAccess` | Method body only | sql+http 39, http 44, sql 12, none 23 |

- **SQL signals:** `JdbcTemplate`, `DataSource`, `Connection`, `PreparedStatement`, `ResultSet`,
  `openDbConnection`, `openAppDbConnection`, … `sqlText` means the class contains SQL in a string
  or text block.
- **HTTP signals:** `RestClient`, `HttpClient`, `workerClient()`, `gatewayClient*()`,
  `authClient()`, or `auth.*`/`tenants.*` fixture calls on a `ScenarioBase` subclass.

**Gaps:**

- `methodAccess` does not follow helper methods. Its `none` means "only calls helpers".
- Fixtures (`AuthFixture`, `TenantFixture`) do HTTP internally. Their calls are counted as HTTP,
  but SQL inside fixtures is not attributed.
- The brief's ~102 tests / ~59 classes is below the snapshot's 118 / 62.

### router-goldens (114)

**Source:** `runtime-core/src/test/resources/router-golden/*.json` (114 files). Each file holds
`status`, `headers`, `body` and `calls`.

The files do not record the request, so each one is joined to its
`golden("<name>", <request>)` call in `DynamicCollectionRouterGoldenTest.java`, which gives:

- `method` and `path`, from MockMvc `get/post/patch/put/delete("…")`;
- `query`, from `.param(k, v)`;
- `tenantWrapper` (`tenantA`, …);
- `testLine`.

All 114 map. The item also carries `storageOps` (the `calls[].op` names) and `errorCodes`
(`body.errors[].code`).

**Gap:** a request built in a variable outside the `golden(…)` call would map to null. None does.

### ci-scripts (34)

**Sources:**

| Category | Files |
|---|---|
| `ci` | Non-test `*.sh/.mjs/.ts/.js` under `ci/` |
| `scripts` | `scripts/**` |
| `template-install` | `examples/templates/*/install.sh` |
| `stack-bootstrap` | `docker/**/*.sh` |
| `distribution` | `kelta-cli-downloads/install.*` |

**Fields:**

- `purpose`: the first sentence of the header comment. A leading usage line such as
  `node ci/x.ts …` is skipped.
- `testFile`: a sibling `*.test.*` file, if one exists.
- `liveSignals`: what the script body (comments excluded) does against a live system: curl,
  fetch, docker, kubectl, psql, kelta CLI, service URLs, git push, playwright. `liveStack` is
  true when any signal is present.

All five scripts the brief names are present, all with `liveStack: true`:

- `templates-install-check.sh`
- `templates-roundtrip-check.sh`
- `quickstart-check.sh`
- `mcp-smoke.sh`
- `mcp-replay.sh`

**Gaps:**

- **`.github/workflows` is not in the snapshot** (the archive omits it). Which job runs which
  script is therefore only as good as each header comment.
- Data files are excluded: `*.json`, `*.jq`, `*.txt`, `maven-settings.xml`, fixtures.
- `.claude/hooks|commands/*.sh` are excluded as agent tooling, not product.

### cli-commands (127)

**Sources:** `kelta-web/packages/cli/COMMANDS.md` and every `defineCommand({…})` in
`packages/cli/src`. `COMMANDS.md` is generated from the command registry and is the static form
of `kelta manifest`. The two sources are joined on `group name`:

- `inCommandsMd`: 127, `inSource`: 127. There is no drift and no summary mismatch.
- The three `audit` commands come from a factory (`auditCommand('setup', …)`). The factory's
  call sites are bound to its parameters (`viaFactory: true`).

**Fields:**

- `command` and `group`;
- `positionals` and `options` (flags);
- `summary`;
- `destructive`: 26, from the "(destructive" marker in the docs;
- `dangerousSource`: `true`, or `predicate` when the gate depends on the input;
- `requiresAuth`.

**Gap:** global flags are not repeated per command: `--profile`, `--output`, `--raw`, `--quiet`,
`--yes`.

### sdk-exports (380)

**Source:** the public entry points of each `kelta-web/packages/*` package. These come from
`package.json` `exports` (or `main`), mapped from `dist/` back to `src/`:

| Entry | Exports |
|---|---|
| `@kelta/sdk` | 186 |
| `@kelta/components` | 110 |
| `@kelta/formula` | 37 |
| `@kelta/sdk/cli` | 34 |
| `@kelta/plugin-sdk` | 10 |
| `@kelta/components/video` | 3 |

**How:** `export {…} from`, `export type {…}`, `export *` (followed recursively; explicit names
win), `export * as ns`, and declarations are resolved. `kind` comes from the original
declaration: interface, function, type, const or class. 254 exports are type-only.

**Gaps:**

- `@kelta/cli` has only a `bin`, so it has no library exports; its surface is `cli-commands`.
- The `kelta-generate-types` bin of `@kelta/sdk` is not listed as an export.
- `export =` and CommonJS forms are not handled (none exist).

### status-rows (87)

**Source:** `.claude/docs/status.md`. The emoji of the `##` heading gives `status`. Table rows are
split on unescaped `|` outside code spans, and header and separator rows are dropped:

- ✅ 55 rows, columns *What works · caveats / Entry points / Spec*;
- 🟡 28 rows, columns *What works / Missing / caveats / Entry points · spec*.

The ⚪ Planned section is a `·`-separated paragraph, not a table. Its 4 items are emitted with
`fromProse: true`. There is no 🔴 section.

`remainder` is the rest of the row, truncated to 200 characters. `spec` and `entryPoints` are
pulled out when those columns exist.

### docs (112)

**Sources:** every file under `docs/` and under `.claude/docs/`, which includes `specs/**` and
both `_archive/` directories.

| Group | Location | Count |
|---|---|---|
| `authoring` | `docs/authoring` | 16 |
| `docs-other` | `docs/module-protocol/openapi.yaml`; its title is read with PyYAML | 1 |
| `reference` | `.claude/docs/*.md` | 8 |
| `reference-archive` | `.claude/docs/_archive` | 1 |
| `spec-active` | `.claude/docs/specs` | 14 |
| `spec-archive` | `.claude/docs/specs/_archive` | 72 |

The 72 archived specs are 71 files in 12 area directories, plus 1 loose file
(`ai-chat-length-guard-design.md`).

Each item has these fields:

- `area`: the spec directory;
- `firstHeading`;
- `status`: the first `Status:` / `**Status:**` line in the first 60 lines, outside code fences;
- `statusHint`: a keyword such as shipped, partially shipped, proposed or draft, from the first
  15 lines, used when there is no status line;
- `lineCount`.

**Gap:** most archived specs have no status line. Their being archived *is* the status (shipped).
Only 13 of the 72 have an explicit one.

Module `CLAUDE.md`/`README.md` files and `kelta-marketing` docs content are outside this kind's
scope.

## Re-running

The script exits with an error if any item lacks `id`, `file` or `line`, or if a kind has
duplicate ids. Kind file names do not overlap with `extract_backend.py`'s kinds.
