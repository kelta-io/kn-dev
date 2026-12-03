# P4.16 — Retire module code UI: a module's UI is catalog views only (security)

> **Status:** ✅ Built, 2026-11-28: PR 1 (G1, G2, G6–G9) merged as #864; the rest (C1–C21,
> D2), one PR (§5 Q2), merged as [#875](https://github.com/kelta-io/kn-dev/pull/875). §5 answered by Craig (2026-11-27). A security slice (every
> part it deletes is on a rule 10 path): each PR waits for Craig's review and the reviewer bot.
> **Decision (Craig, 2026-11-27):** module-supplied UI code goes, both same-origin module bundles
> (spec p4/08) and isolated module frames (spec p4/14), so the same metadata can render on the web
> and in fully native SwiftUI and Jetpack Compose apps. A module's UI is views of catalog
> components, as kn-billing's already is (spec p4/12 C16). A gap a module hits becomes a generic
> catalog component (rules 0 and 1). The first-party setup bundle (`kn-shell/mfe/setup`) stays: it
> is platform authoring code, not module code.
> **Supersedes:** the code parts of spec [p4/08](08-module-ui.md) (C1–C12, C14–C17, C19–C23,
> C25, C26) and the whole of spec [p4/14](14-isolated-module-ui.md). It amends specs
> [p5/17](../p5/17-observability.md) C21, C22 and C26, [p5/18](../p5/18-metrics-dashboards.md)
> C15, [p6/04](../p6/04-files-attachments.md) C15 and [p6/06](../p6/06-support-console.md) C16
> (§8 lists each status line).
> **Repos:** kn-dev only: `kn-core/`, `kn-edge/`, `kn-shell/`, `kn-sdk-web/`, `kn-sdk-rust/`,
> `kn-protocol/`, `kn-files/`, `kn-observability/`, `acceptance/`, `scripts/`, `.github/`. Out of
> tree: kn-support (a release with no `ui`, D2). kn-billing, kn-alerting and kn-campaigns ship no
> UI code and need nothing.
> **Extractor session:** the p4/16 extractor session, 2026-11-27 (started by the UI portability
> planning session) · **Implementer session:** the p4/16 implementer session, 2026-11-27
> **Reference:** none. Today's Kelta loads module code into its admin UI (spec p4/08 §1); this
> slice removes the job's code path, not the job. The jobs are spec p4/08 §2's, met by views.

"Spec p1/NN" to "p6/NN" are other slices, and their terms are used as defined there. The plan
this slice belongs to is the UI portability workstream (W2 in the planning session's plan; the
contract itself is spec `ops/ui-portability`, written by another session). Hole H1 is module JS
bundles; H2 is isolated module frames and `ui-bridge.v1`.

## 1. Scope

Inventory rows: `core.modules.ui-bundles`, `sdk.plugin-sdk` (both re-decided, §8).

A module's UI today can be code: an ES-module bundle that the shell imports on the app origin
(spec p4/08, a registered or distribution version), or the same bundle in a sandboxed frame behind
a message bridge (spec p4/14, a version a tenant fetched by URL). Code is the one part of a module
that no native renderer can run: a SwiftUI or Compose app cannot import a React bundle, and a
frame is a WebView. So code UI makes "the same UI everywhere" false for every page a module
places, and it is the widest trust surface in the platform (spec p4/08 C2: same-origin module code
acts as whoever opens the page, in every workspace).

This slice makes a module's UI data only:

- **A module ships views, routes, slot assignments and messages** in its package (spec p4/08 C13,
  kept). They place catalog components by key. A module ships no code that renders, and no
  `components` rows of its own.
- **The module package validator refuses UI code.** A manifest with a `ui` member is refused at
  every door: a tenant fetch, an operator registration, the distribution seed, the conformance
  kit and both packers (C1–C4). A package with `components` rows is refused at plan (C5).
- **The three modules that ship UI code today move to views** of generic catalog components
  (C9–C11, §G): kn-files (1 component), kn-observability (7) and kn-support (1).
- **Everything that served, listed, loaded, framed or bridged module code is deleted** (C12–C20),
  with its contracts, settings, metrics, edge host, acceptance suites and security-path entries.

It moves no gate suite. It removes the `forSlice('p4/08')` and `forSlice('p4/14')` cases and moves
the kn-modules counts of `acceptance/gate/p4.yaml`, `p5.yaml` and `p6.yaml` in the same PR (C21).

### The audit (main at `8f8dde04`, 2026-11-27; out-of-tree repos at their `origin/main`)

| Who | What it ships or does | Where | Fate |
|---|---|---|---|
| kn-files 1.0.0 (platform tier, distribution) | `kn-files.attachments` (`ui/src/Attachments.tsx`): lists a record's attachments, uploads through a presigned `PUT` with a browser SHA-256, downloads, deletes, all through its module routes (`useApi().moduleRoute`) | `kn-files/ui/`, `kn-protocol/modules/kn-files/ui/`, its `components.json` | C9 |
| kn-observability 1.1.2 (platform tier, distribution) | `request-list`, `request-detail` (trace waterfall and span attributes), `log-list`, `metric-range` (shared range state), `metric-summary` (KPI tiles), `metric-chart`, `endpoint-table`; placed by its own packaged `ui-views` | `kn-observability/ui/`, `kn-protocol/modules/kn-observability/ui/` | C10 |
| kn-support (tenant tier, out of tree) | `kn-support.mail-body`: a message's sanitized HTML in an `iframe sandbox=""` with a `srcdoc` CSP, remote images parked until **Load images** | `kelta-io/kn-support` `ui/`, `crates/kn-support/module/ui/` | C11, D2 |
| kn-billing 0.3.1, kn-alerting, kn-campaigns | no `ui`, no `components` rows; kn-billing's pages are views of `kn.record-list`, `kn.record-detail` and `kn.module-route-button` | their repos | nothing |
| The gate's stub module, the module fixture | no `ui` in their seed; the module UI cases build bundles on the fly (`acceptance/modules/support/ui.ts`, `support/isolated.ts`) | `acceptance/modules/` | C21 |
| The conformance inputs | copies of kn-files' and kn-observability's `ui/` | `acceptance/modules/conformance/inputs/kn-{files,observability}/` | C21 |
| First-party setup bundle | `kn-shell/mfe/setup`, `ui-bundle-manifest.v1`, the loader's first-party path, `@kn/shell-api/setup` | kn-shell, kn-sdk-web | **stays** |

No production tenant runs Kelta Next yet (Phase 7 has not moved one), so no tenant data outside
dev and staging stacks places a module component. C8 still rewrites those placements.

### Terms

| Term | Meaning |
|---|---|
| UI code | A manifest's `ui` member, the bundle it pins, and a package's `components` rows: anything a module supplies that a renderer would have to execute or that names code to execute. |
| catalog views | A package's `ui-views`, `ui-routes`, `ui-slot-assignments` and `ui-messages` rows, which place first-party catalog components by key (spec p4/08 C13). |
| module key | A component key whose first segment is a module id (`kn-files.attachments`). After this slice none exists in any catalog. |
| retired version | A stored version (registry or tenant store) whose manifest has a `ui`, kept as an immutable row (C6). |

### Not in this slice

- **The portability contract** (`surface`, `renderers`, the publish-time validator, source guards):
  spec `ops/ui-portability`. This slice only removes the code path that contract could never
  cover.
- **The W4 controls** `kn.chart`, `kn.stat`, `kn.date-range-input`, `kn.badge`: their own specs
  (the controls batches). This slice depends on them (§G) and builds the rest of §G itself.
- **The first-party setup bundle**, its loader path and `ui-bundle-manifest.v1`: unchanged.
- **The tree** (spec `p2/xx-tree`): unrelated.

### Assumptions

- The view runtime's `module` adapter (spec p6/06 C15) and `kn.module-route-button` (spec p4/12
  C20) stay as built: they are data-driven calls from catalog components, not module code.
- `@kn/sdk`'s `moduleRoute` call (`packages/sdk/src/http/moduleRoute.ts`) stays: G1,
  `kn.module-route-button` and `PdfDocument` use it.

## 2. Behavior to keep

The jobs of spec p4/08 §2, met without module code.

| # | Rule | Reference |
|---|---|---|
| R1 | A module ships pages of its own that a person reaches from the app's navigation or the setup hub. | spec p4/08 R12, C13 |
| R2 | A module's pages render inside the host's pages, with the host's look, copy and permissions. | spec p4/08 R6 |
| R3 | Uninstall removes a module's pages from the tenant; an inactive install's routes do not answer. | spec p4/08 R3, R10 |
| R4 | A failing module (its routes down) never takes a page down: the node that reads it shows its error and the rest renders. | spec p4/08 R4 |
| R5 | A tenant edits a module's packaged views in the view builder like any packaged row. | spec p4/08 C13 |
| R6 | Every job the nine module components do today is still done (§G): list, upload, download and delete a record's attachments; list and open requests with their trace and spans; list logs; pick a time range shared by a page's parts; show metric tiles, charts and an endpoint table; read a support message's HTML with remote images blocked until the reader allows them. | p6/04 C15, p5/17 C26, p5/18 C15, p6/06 C16 |
| R7 | Values anyone can write (request paths, log lines, mail HTML) render as text, or as sanitized HTML in a frame with no script, never as markup on the app origin. | p5/17 C26, p6/06 C16 |

## 3. Deliberate changes

### The validator

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A manifest with a `ui` member is refused.** `manifest.v2.schema.json` drops `ui` from its properties. Core's manifest check (spec p4/01 C1–C7) tests for the member before the schema runs and answers one error, never the generic `additionalProperties` one: `422 INVALID_MANIFEST`, `meta.pointer` `/ui`, `meta.constraint` `uiCodeRetired`, and the error object's `detail` "A module's UI is catalog views: ship ui-views, ui-routes, ui-slot-assignments and ui-messages in its package, with no UI code." `errors.yaml` adds the constraint to `INVALID_MANIFEST`'s list. `protocolVersion` stays `2`: nothing outside dev and staging holds a `ui`, so no module breaks that a release note cannot reach. | yes | One clear refusal at the door. A named constraint tells an author what to do instead; a schema error would say only that a member is unknown. |
| C2 | **Every door runs it.** (a) A tenant admin's fetch (spec p4/01), (b) an operator's registration (spec p4/01 C18), (c) the distribution seed (`core_modules::seed::register`, spec p4/07 C27): `kn migrate` fails naming the module, (d) the conformance kit's `version.ui` check becomes `version.no-ui` and reports C1's error (kn-sdk-rust `kn-conformance`, spec p4/10 C30), (e) kn-sdk-rust `kn-module pack` refuses a `ui` member or a `ui/` directory with the same words, and (f) `@kn/mfe-vite`'s `packModule` and `kn-module-pack` refuse a `ui/` directory. | yes (to authors) | An author learns at build time, an operator at seed or registration time, an admin at fetch. |
| C3 | **`INVALID_UI_BUNDLE` is retired for modules.** Core no longer reads a module UI manifest at fetch, so it never answers it for a module. The code stays in `errors.yaml` for the setup bundle's checks only if they use it; otherwise it is marked `retired: p4/16` (the catalog's retirement form). | yes | No dead error codes on a live path. |
| C4 | **Settings that bounded module UI go.** `modules.ui.max-file-bytes`, `modules.ui.max-bytes`, `modules.ui.max-files` and `modules.ui.cache-bytes` (spec p4/01 C19, p4/08 C25) leave `setting-definitions.json`; a migration deletes their stored values. | yes (operators) | Rule 1 holds only for settings something reads. |
| C5 | **A package's `components` rows are refused.** `components` loses `moduleWrite: host` (spec p4/08 C13), so a package file `records/components.json` is spec p4/03 C7's plan blocker `PACKAGE_TYPE_NOT_ALLOWED` with `meta.file`. The distribution seed refuses it too. A module adds a component to the platform by proposing a generic one (§G), never by shipping a row. | yes | A catalog row with no code behind it describes nothing a renderer can draw. A first-party component is code every renderer implements, so only the platform adds one. |

### Stored versions and installs

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **A retired version stays a row and installs no UI.** Stored versions are immutable (spec p4/01). A plan to install, upgrade to or enable a retired version is the blocker `MODULE_UI_RETIRED` (new, `kinds: [blocker]`) at `pointer` `/ui`, detail "This version ships UI code, which Kelta no longer runs. Install a version without it." An active install of a retired version keeps its routes, actions, jobs and subscriptions; its UI no longer exists anywhere (nothing serves or lists it). The version's UI blobs are left for spec p4/01's blob sweep once no version names them; a version that names them keeps them. | yes | A stored version cannot be rewritten, and an install that already runs must not lose its non-UI capabilities because its bundle is gone. |
| C7 | **A module's `components` rows leave the catalog.** A migration deletes every `components` row whose provenance is `module:<id>` (spec p4/08 C16), per tenant in a labelled platform transaction for that tenant (`Tx::PlatformFor`, as `kn ui reset` does: a platform writer's view and catalog writes need it; changed 2026-11-28 from `TenantTx`). It runs after C8, so no view of a tenant still names one, and it skips nothing: a row a placement still names after C8 is a migration failure that names the tenant, the row and the placement. | yes | No catalog row without code. Running after the rewrite keeps spec p2/29's rule that a saved view names only catalog keys. |
| C8 | **Placements of a retired module key are rewritten once.** `kn migrate` rewrites, per tenant in the same labelled `Tx::PlatformFor` as C7 (it runs last, after kn-files' and kn-observability's versions register, because their replacement views and routes must exist first), every `ui-views` node and `ui-slot-assignments` component that names a key of C9–C11's table to its replacement view node, with the props the table maps (a closed table in kn-core's migration, the same pure upgraders the view runtime uses, spec p2/29 Q3, `view-runtime/upgrade.ts`). The rewrite is one ordinary config write per row, recorded in History as the migration's. A slot assignment of `kn-files.attachments` becomes the view target, except in the slots that cannot hold that view (`detail.actions` and `list.toolbar` take components only; `detail.page` and `form.page` take only a record page of their collection): there, and for every other retired key, the slot assignment is deleted (a slot holds no `kn.empty-state`). A key not in the table (a tenant version's component) is replaced by a `kn.empty-state` node (W4) saying "This part came from {moduleId} and is no longer available", so the view stays valid. | yes | A placement in a tenant's own view is the tenant's data. Rewriting it to the generic part keeps the page working on dev and staging tenants, and the fallback keeps a view valid instead of failing the migration. |

### The three modules

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **kn-files 1.1.0: attachments as a view.** The version drops `ui` and `components.json`. Its package adds the view `kn-files.attachments` (a `ui-views` row, spec p4/08 C13): a `kn.data-table` (G2) over a `module-route` source (G1) on its `attachments` route with `collection` and `record` bound from the record page's route params (`$route`); a `kn.upload-button` (G7) on its `attachments` create and complete routes; a row action that saves the file from its `content` route (`GET /attachments/*/content`, `responseMode: stream`, below); a row action that calls `DELETE` on the attachment with a confirm. Upload and delete show only when the list answer's `meta.editable` is true (kn-files asks core's record-access `update` for the parent, the check `create` uses; changed 2026-11-28: no `GET` answered `403`, so the status could not hide them). The download action streams the file through kn-files' own `stream` route and saves it (Craig, 2026-11-28: downloads stream through kn-files; no redirect to the store; below). A record page places it with a `ui-slot-assignments` row whose target is `{kind: "view", ref: "kn-files.attachments"}` (spec p2/34 R16; a view target takes no `params`, so the view reads the record from the route). C8 rewrites a slot assignment of the component `kn-files.attachments` to that view target, and a view node of it to the same parts inlined with its `collection` and `record` props as the sources' bindings. | yes | R6. Every job of `Attachments.tsx` is a source, a list, an upload and two route calls. |
| C10 | **kn-observability 1.2.0: its pages from catalog parts.** The version drops `ui` and `components.json`; its packaged views place: `request-list`, `log-list` and `endpoint-table` → `kn.data-table` (G2) on `module-route` sources (G1) with paging by `links.next`; `request-detail` → `kn.interval-tree` (G6) for the spans and `kn.property-list` (G9) for a span's attributes; `metric-range` → `kn.date-range-input` (W4) with presets, writing the view state that each source's query binds (`$state`); `metric-summary` → `kn.stat` tiles (W4); `metric-chart` → `kn.chart` (W4) over a metric source. Trace ids in links come from a route param the route checks (spec p5/17 C13), not from the client. Every value is text (R7): the catalog parts render no HTML. | yes | R6, R7. The seven components are four generic shapes: a table, an interval tree, a range with charts and tiles, and a property list. |
| C11 | **kn-support: the mail body as a catalog part.** kn-support's next release drops `ui` and `components.json`. Its console view places `kn.html-document` (G8) with the message's sanitized HTML bound from its record. C8's table maps `kn-support.mail-body` to `kn.html-document` with the same binding. | yes | R6, R7. Showing untrusted HTML safely is a job any tenant has (any rich mail or imported page), so it is a generic part. |

### Deleted (by directory)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C12 | **kn-core.** `core-modules`: `ui.rs` (the bundle check), `ui_files.rs` and `ui_files/` (the file route `/ui/modules/{moduleId}/{uiSha256}/{file}`, its index, cache and startup task `module ui index`), `isolated_ui.rs` and `isolated_ui/` (the isolated file route, frame documents and `module isolated ui index`), `contributors/ui.rs` and `contributors/ui/` (U1–U10, I1–I5, consent `ui`), the fetch's UI blob reads, `MODULE_HOST` writes of `components`, and spec p4/08 C17's breaking-change check (no module component remains). `core-api/src/ui_manifest.rs`: the `moduleBundles` and `isolatedModules` builders; the safe manifest's empty member goes with them. `core-realtime`'s `manifest.changed` on install changes stays only if the manifest still depends on installs (it does not after this slice: remove the trigger, keep the frame for `components` changes). `core-settings/src/validators.rs`: `ISOLATED_ORIGIN_SHARED`. `metadata/system/routes.json`: `core.ui.modules` and the isolated route; the route-table snapshot changes. Readiness no longer waits for the two indexes. Metrics `kn_module_ui_files_total`, `kn_module_ui_cache_bytes`, `kn_module_ui_index_versions`, `kn_module_isolated_ui_files_total`, `kn_module_isolated_ui_index_entries` go. | yes | H1, H2. The one route that put module code on the app origin is gone. |
| C13 | **kn-edge.** The isolated host and base `isolated-ui` (routing, registry, pipeline), the `/{slug}/module-ui` early `404`, the `isolated-ui` header profile, the `{isolatedUiOrigin}` placeholder and the `edge.isolated-ui.origin` setting (a migration deletes its stored value). The `shell` profile's `frame-src {isolatedUiOrigin}` becomes `frame-src 'none'`, its value before spec p4/14; G8's frame is a `srcdoc` document, which `frame-src` does not govern (the test map proves it renders). kn-files' `PLATFORM_ORIGINS` loses `ISOLATED_UI_ORIGIN`. | yes | H2. A second origin that exists only to hold module code. |
| C14 | **kn-sdk-rust.** `kn-routes`' `Base::IsolatedUi` and its validation; `kn-conformance/src/ui.rs` (replaced by C2 (d)); `kn-module`'s `pack.rs` UI handling (C2 (e)); the vendored `module-surface.json` and `ui-bundle-manifest.v1` copies under `kn-conformance/protocol/`. | yes (to authors) | Nothing to check or pack. |
| C15 | **kn-shell.** `src/boot/isolated/` whole (`IsolatedBlock`, `bridge`, `calls`, `refs`, `security`); the module half of `src/boot/bundles.ts` (`createModuleLoader`, module refs, L1–L6, the module facades), `src/boot/moduleSurface.ts`, the module parts of `src/boot/loads.ts` and `src/app/Workspace.tsx`; `scripts/module-scope.mjs` and its `.d.mts`, and its use in `vite.config.ts`; `index.html`'s `/ui/modules/` import-map scope (its CSP hash changes, B4); the module-facade build entries and B15/B16 checks; `src/views/moduleBlocks.tsx`, the module branch of `src/pages/viewBlocks.ts` and `src/router/recordActions.tsx` (spec p4/08 C10 step 3). A key whose owner is not first-party now resolves like any unknown key: the view runtime's existing unknown-key status (spec p2/29). The setup bundle's `IsolatedBindingNotice` and its store branch (`mfe/setup/src/blocks/builder/`). The modules pages (spec p4/09) drop `consent.ui`, the same-origin and isolated disclosures and the `component-source` part of `kn.component-spec` (spec p4/08 C16) with its two copy keys. | yes | H1, H2. The shell resolves keys from one table. |
| C16 | **kn-sdk-web.** `@kn/shell-api`: `src/register.ts`, `src/isolated/`, the `./isolated` export, `surface.test.ts`, and `registerComponent`, `ModuleComponent`, `ModuleComponentProps` and `RecordActionProps` from the root. The root stays as the first-party shell API (its other hooks are used by the setup bundle) and stops being a versioned module contract. `@kn/mfe-vite`: `knModule` (`src/module.ts`, `node/module.js`, `node/module-surface.json`, its tests), the module half of `src/shared.ts`; `packModule` keeps packing a manifest and package (C2 (f)). `docs/authoring/module-ui.md` is replaced by a short "A module's UI is views" guide (§8). `scripts/release-check.mjs` and `.github/workflows/sdk-web-release-check.yml` lose their module checks. | yes (to authors) | H1. An author's SDK has no call that registers code. |
| C17 | **kn-protocol.** `ui/module-surface.json`, `schemas/ui/module-surface.v1.schema.json`, `scripts/module-surface.mjs` and its test; `schemas/ui/ui-bridge.v1.schema.json`, `ui-bridge-vectors.json`, `scripts/ui-bridge.mjs` and its contract test; `isolated-frame-vectors.json`, `scripts/isolated-frame.mjs` and its test; the `isolated-ui` parts of `csp-contract.test.mjs` and `schemas/internal/edge-route.v1.schema.json`; `ui-manifest.v1.schema.json`'s `moduleBundles`, `isolatedModules`, `ui-module-bundles` and `ui-isolated-modules`; `tenant-module-plan.v1`'s `consent.ui`; `manifest.v2`'s `ui` (C1); the `@kn/protocol` exports and generated type names of each; `modules/kn-files/ui/` and `modules/kn-observability/ui/` (C9, C10). `ui-bundle-manifest.v1` stays for the setup bundle. `errors.yaml`: `MODULE_UI_INVALID` and `MODULE_UI_ISOLATION_UNAVAILABLE` are retired; `MODULE_CAPABILITY_UNSUPPORTED` loses its `/ui` sentence; `MODULE_COMPONENT_BREAKING` is retired; `MODULE_UI_RETIRED` is added (C6). | yes | Rule 9: the contracts go with the code. |
| C18 | **kn-files and kn-observability repos' `ui/` packages** (`kn-files/ui/`, `kn-observability/ui/`) are deleted with their pnpm workspace entries, tsconfig references and CI units (`monorepo/affects.toml`); their `CLAUDE.md` files lose the UI section. | no | C9, C10. |
| C19 | **Scripts and stacks.** `scripts/stack-origin.sh`, `scripts/test_stack_origin.py`, `acceptance/gate/fixtures.sh` and its test stop setting `edge.isolated-ui.origin`; `scripts/gate.sh` drops `--add-host module-ui.localhost`; `compose/minio.yaml`'s comment drops `module-ui.localhost`; `scripts/distribution.py check` drops the module-surface byte check (spec p4/08 C12); `monorepo/symlinks.txt` drops the `module-surface.json` and `ui-bridge` links; `biome.json` drops their entries. | no | Nothing left to wire. |
| C20 | **Security paths** (`.github/security-paths.yaml`, then `python3 scripts/codeowners.py`): drop `/kn-observability/ui/`, `/kn-protocol/modules/kn-observability/ui/`, `/kn-shell/src/views/moduleBlocks.tsx` and `/kn-shell/scripts/module-scope.mjs` (deleted files). Keep `/kn-core/crates/core-api/src/ui_manifest.rs` (it still builds the manifest every boot reads), `/kn-shell/src/boot/`, `/kn-shell/src/pages/viewBlocks.ts`, `/kn-shell/src/router/recordActions.tsx`, `/kn-sdk-web/packages/mfe-vite/` (it still builds the first-party bundle) and `/kn-sdk-web/packages/shell-api/` (first-party shell API), each with its `reason` rewritten to drop module UI. Add `/kn-sdk-web/packages/blocks/src/html-document/` (G8: the frame that shows untrusted HTML) and `/kn-sdk-web/packages/blocks/src/upload-button/` (G7: the presigned `PUT`). | no | Rule 10: the list names live files only, and the two new parts carry the trust that moved out of module code. |

### Tests and gate lists

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **Suites.** Delete `acceptance/modules/tests/module-ui.spec.ts`, `tests/isolated-ui.spec.ts`, `support/ui.ts`, `support/isolated.ts` and the `ui/` copies under `conformance/inputs/`; update `acceptance/gate/test/conformance.test.mjs` (no `ui/ui-manifest.json`); drop the module-UI tables from `acceptance/modules/README.md`; remove the `ui-module-bundles` and `ui-isolated-modules` types from `acceptance/api/support/jsonapi.ts`; add this slice's cases (§6). Move the kn-modules `cases` counts in `p4.yaml`, `p5.yaml` and `p6.yaml` by `verdict.mjs counts`. kn-core's `authz_it/module_ui.rs` and `authz_it/isolated_ui.rs` go; `authz_it/platform_modules.rs` loses its `moduleBundles` asserts. | no | No test of deleted behavior; spec p4/15's count rule. |

## G. Candidate generic components (the gaps)

Each is a first-party catalog component with a descriptor, a web implementation and the
portability fields of spec `ops/ui-portability`. None names a module: each reads what its props
and sources say. The owner column says which spec builds it.

| # | Component | The job it does | Needed by | Owner |
|---|---|---|---|---|
| G1 | **`module-route` view source** (`view.v1` `$defs/moduleRouteSource`): `{kind: "module-route", module, route, params?, query?, select?, pageSize?, activation?}`. One `GET` through `@kn/sdk` `moduleRoute` as the signed-in user, to a route the module declares with `method: GET` and a JSON:API answer (spec p4/06); `links.next` pages; the answer's status and first error code are bindable (`$source: x.error.code`), so a part can hide on a `403`. The view checker refuses a module or route the tenant has not installed, or a route that is not a JSON:API `GET` (`VIEW_SOURCE_UNRESOLVED`, the existing code). | read a module's own data without code | C9, C10 | this slice |
| G2 | **`kn.data-table`**: rows from any source (`query` or `module-route`), columns as data (`{label, value: binding, format: text|number|duration|datetime|bytes|status}`), sort by a source param, a "Load more" row from `links.next`, row actions (`navigate`, `setState`, `invoke`). Distinct from `kn.record-list`, which reads a collection's schema. | a list of non-record rows | C9, C10 | this slice |
| G3 | `kn.chart` (bar, line, area) over a source's series | metric charts | C10 | [p2/43](../p2/43-chart-stat-date-range.md) (W4 controls) |
| G4 | `kn.stat` (a KPI tile with optional delta) | metric tiles | C10 | [p2/43](../p2/43-chart-stat-date-range.md) (W4 controls) |
| G5 | `kn.date-range-input` with presets, writing view state | a range shared by a page | C10 | [p2/43](../p2/43-chart-stat-date-range.md) (W4 controls) |
| G6 | **`kn.interval-tree`**: rows with `start`, `duration`, `parent` and `label`, drawn as nested bars on one time axis (a waterfall or Gantt); selecting a row sets state. | a trace's spans; also schedules and process stages | C10 | this slice |
| G7 | **`kn.upload-button`** and the protocol `presigned-upload.v1` (kn-protocol): a module route answers `meta.upload {url, method: PUT, headers}`; the host's Files port (spec `ops/ui-portability`, H9) picks the file, computes its SHA-256, `PUT`s it straight to the link with only the listed headers, then calls the declared complete route. Size cap from the answer. | upload to object storage through a module | C9 | this slice (security path) |
| G8 | **`kn.html-document`**: shows server-sanitized HTML. Web: an `iframe` with `sandbox=""`, `referrerpolicy="no-referrer"` and a `srcdoc` whose own CSP blocks every request but `data:` images and inline style; remote images stay parked until the reader presses **Load images** (kn-support's current rules, moved). Native: a content view with scripts off (Q1). | read untrusted rich HTML (mail, imported pages) | C11 | this slice (security path) |
| G9 | **`kn.property-list`**: label and value pairs from an object binding, values as text | span attributes; any key-value detail | C10 | this slice |
| G10 | `kn.empty-state` | C8's fallback node | C8 | W4 controls batch 1 |

### The built shapes (implementer, PR 1)

Where the table above leaves a shape open, PR 1 builds this:

- **G1, the source.** `{kind: "module-route", module, route, params?, query?, pageSize?,
  activation?}`. `params` is a list, one literal or binding per `*` segment of the route's path,
  in order (module route paths have no named parameters, spec p4/06 C1); `query` maps a name to a
  literal or binding, where a name is `name` or JSON:API's family form `name[name]`
  (`filter[from]`; added 2026-11-28 for C9 and C10, whose routes take `filter[...]` parameters),
  and never `page` or `page[...]`, which the runtime sends; a `query` binding that resolves to `null` or `''` omits that
  parameter (an unset filter; added 2026-11-28), while a `params` value must be present; `pageSize` (1–1000, under `ui.views.max-source-page-size`) is sent as
  `page[size]`. A value that is not a non-empty string without `/` leaves the source `missing`:
  no request. The client finds the route in the UI manifest's `moduleRoutes` (spec p4/12 C34);
  absent there (not installed, inactive, or the caller lacks its permission), the read fails
  with no request. The normalized result is `{data, meta, error}`; `error` is `null` after a
  `2xx` and `{status, code}` after any other answer (`code` the first error object's, or
  `null`; `status` `null` when no request was made). A failed read keeps `error` readable, so
  `{"$source": "x", "path": ["error", "status"]}` resolves while a path into `data` is the
  node's error (R4). `links.next` stays inside the runtime, for G2's "Load more". The server's
  check (core-views, `Catalog::module_route`) answers `VIEW_SOURCE_UNRESOLVED` (a warning on a
  draft, an error on publish) for a module or route the tenant does not serve, or a route that
  is not `auth: required`, `kind: http` with `GET`; and `VIEW_SOURCE_INVALID` when `params`
  does not match the path's `*` count. The route's answer is JSON:API at run time: any other
  media type fails the read.
- **Platform modules' routes (2026-11-28, for C8–C10).** A distribution platform module
  (kn-files, kn-observability) has no install row: its routes are the `edge_route` rows owned by
  `module:<id>` of the version that serves every tenant (spec p5/17 C20). G1's server check
  (core-authz `Views::module_routes`) and the UI manifest's `moduleRoutes` now read those beside a
  tenant's active installs, from one source (core-modules `PlatformRoutes`), so the client and
  the server agree. Nothing widens: the manifest lists a platform route only when the caller holds
  its `permission` (the filter installs' routes pass, spec p4/12 C34), the read is the caller's own
  call through the route proxy with that permission checked again (spec p4/06), and a module or
  route that is not served, or not a JSON:API `GET` with `auth: required`, is still
  `VIEW_SOURCE_UNRESOLVED`.
- **Downloads stream through the module (Craig, 2026-11-28, for C9).** No redirect sends the
  browser to the object store. A module route of `kind: http`, methods `[GET]`, may declare
  `responseMode: stream` (default `buffered`, spec p4/06 C16, C17 unchanged for it). Its answer
  must carry `Content-Length` no larger than the new platform guard setting
  `modules.routes.max-stream-bytes` (default 5 GiB); a missing or larger length is an error answer
  before any byte. The route's `timeoutMs` bounds the head; then `modules.routes.stream-idle-timeout-ms`
  and `stream-max-seconds` bound the body, as for `sse`. Edge and core pass the bytes through
  unbuffered, and a stream holds its in-flight slot for its whole life (rule 8). A body that
  overruns its length or hits a timeout aborts the connection, so a client sees a failed transfer,
  never a short file. kn-files' download route streams the object with its length, type and
  `Content-Disposition: attachment`. G2's `moduleRoute` row action gains `save: true`: the view
  runtime reads the answer as bytes and saves it through the host's Files port (H9; on the web an
  object-URL download until that port lands), naming it from `Content-Disposition`; a failed or
  short transfer saves nothing.
- **G2, the table.** Props: `source` (marked `x-kn-source`: names a declared source, else
  `VIEW_SOURCE_UNRESOLVED`, the counterpart of p6/06 C17's `x-kn-state`), whose `data` list is
  the rows; `columns` (`{label, path, format}`, `path` a list of segments into a row, as a
  source binding's); `rowKey` (a path, default `["id"]`); `select` (an `x-kn-state` string
  entry: choosing a row writes its key, which is the `setState` row action); `rowActions`
  (`navigate`, to a route with params from row paths; `moduleRoute`, a call to a module route
  with path params from row paths, a confirm message and a reread of the page's sources after
  a `2xx`, or a navigation when the route declares a redirect answer, the rules of
  `kn.module-route-button`). A row action is not `invoke`: a module's own route is what C9's
  delete and download call, and `invoke` stays a view action. "Load more" follows the source's
  `links.next` and appends.
- **G6, the interval tree.** Props: `source` (`x-kn-source`), paths into a row for `id`
  (default `["id"]`), `parent` (`["parentId"]`), `start` (`["start"]`: milliseconds, or a
  date-time string), `duration` (`["duration"]`, milliseconds) and `label` (`["name"]`), and
  `select` (an `x-kn-state` string entry: choosing a row writes its id). Rows show in tree order,
  each root by start, then its children by start; a row whose parent is absent, or whose parent
  chain loops back to it, is a root; a row without an id or a start is left out. The axis runs
  from the first start to the last end, with five ticks.
- **G7, the upload button.** Props: `module`, `route` (the create, `POST`), `complete` (a `POST`
  route whose one `*` is the created id), `type`, `label`, `attributes` (bindable, sent beside
  the file's facts) and `accept`. The file is picked with the browser's file input until
  `ops/ui-portability`'s Files port (H9) lands; then that port picks it. The create sends
  `presigned-upload.v1`'s `file` facts (`name`, `size`, `declaredType`, `sha256`); the answer's
  `meta.upload` must be an absolute `https` URL without userinfo, method `PUT`; only its listed
  headers are sent (`content-type`, `x-amz-checksum-sha256`, `if-none-match`), with
  `credentials: omit`, `redirect: error` and no referrer; a file over `maxBytes` is refused
  before any byte goes. After the complete call's `2xx` the page's sources read again. Both
  routes must be listed for the user, else no button.
- **G8, the HTML document.** kn-support's mail body frame, moved and renamed: props `content`
  (the sanitized HTML; not `html`, which `ops/ui-portability` R15 refuses on a `runtime`
  descriptor, since that lint cannot tell content from styling), `blockedImages`, `height`
  (120–2000, default 480) and `title`; `sandbox=""`, `referrerpolicy="no-referrer"`, the srcdoc
  CSP `default-src 'none'; img-src data:; …` widened only to `img-src data: https:` after
  **Load images**, which turns each `data-kn-remote-src="` into `src="`. Native (Q1) is in the
  descriptor's description and a11y note: `renderers` is `["web"]` until a native renderer
  ships its manifest (R14). axe cannot run inside the frame (no timer fires where scripting is
  off), so kn-sdk-web's story check leaves `iframe[sandbox=""]` out of axe and checks its title.
- **G9, the property list.** Props: `value` (a bindable object) and `title`; its own entries by
  name, each value as text (an object or list as its JSON).
- **Built in the rest PR (2026-11-28).** `kn.data-table` 1.1.0 (the `save` row action: a `GET`
  read through `@kn/sdk` `moduleRoute` up to 256 MiB in the browser, named from
  `Content-Disposition`, else the row's `fileName` path, else "download"; saved through a host
  `Files.save` seam that ops/ui-portability's Files port replaces) and `kn.empty-state` 1.1.0
  (`placements: ["view"]`, bindable title and description). `@kn/sdk` `moduleRoute` sends a query
  name's brackets as written and refuses an identity-encoded body whose length is not its
  `Content-Length` (a cut-off transfer). A file past the browser's 256 MiB save bound shows the
  row action's error; the server's stream cap is `modules.routes.max-stream-bytes`.
- **Portability.** The five descriptors are `surface: runtime`, `renderers: ["web"]`
  (`ops/ui-portability` R1, R2), and kn-shell's `renderer-web.json` lists them.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Same-origin module bundles (spec p4/08) | replaced by catalog views (C1, C12–C16); no native renderer can run them | Craig, 2026-11-27 |
| Isolated module frames and `ui-bridge.v1` (spec p4/14) | replaced by catalog views; a frame is a WebView, and the bridge is a second API | Craig, 2026-11-27 |
| Module-supplied `components` rows | a catalog row without code renders nothing (C5) | spec p4/08 C14 |
| Module record actions (`kind: action`) | a record action is a `kn.module-route-button` or an `invoke` with the `module` adapter in a view | spec p4/12 C20, p6/06 C15 |
| The module surface and its versioning | nothing imports it | spec p4/08 C12 |
| kn-observability's URL state: the range, `?requestId=` and `?traceId=` in the page's URL | view state is not in the URL; a range preset is the range of every part of the page, and a request opens from its row | built 2026-11-28; a generic "view state in the URL" is the follow-up |
| kn-observability's sampled ratio and "{shown} of {total}" line, its method and status selects (text filters instead) and its `quantiles` prop | no catalog part shows a ratio line or a closed select over a module route's values yet | built 2026-11-28 |

## 5. Open questions (answered)

Craig answered all three on 2026-11-27, each as recommended: Q1 (a), Q2 the three PRs in the
order below, Q3 keep the fallback.

- **Q1. `kn.html-document` on native.** Safe untrusted HTML (mail) has no native widget. The
  options: (a) a content-only web view with scripts and network off (WKWebView with JavaScript
  disabled and a content rule list; Android WebView with JavaScript off), the one exception to
  "the setup area is the only WebView"; (b) the server turns mail HTML into the rich-text AST
  (spec `ops/ui-portability` H7) and native draws that, losing layout and tables; (c) native shows
  the text part only. **Answer: (a)**, recorded in the component's `renderers` note: it
  shows a document, runs nothing, and mail readers on both platforms do the same.
- **Q2. Order of the PRs.** The removal cannot land before the three modules' replacements, or
  their pages break. **Answer:** three PRs in this slice, each green on its own: (1) G1,
  G2, G6–G9 and the W4 parts it needs, if not already merged; (2) kn-files 1.1.0 and
  kn-observability 1.2.0 as views, plus kn-support's release (D2), plus C8's migration; (3) C1–C7
  and C12–C21. Every PR waits for Craig's review (rule 10). **Split (planning session,
  2026-11-27):** PR 2 is two PRs. 2a is kn-files 1.1.0 as views, kn-support's release and C8's
  migration, whose table maps only keys that have a replacement. 2b is C10, kn-observability
  1.2.0. C10 lands after the W4 controls spec (p2/43, `kn.chart`, `kn.stat`,
  `kn.date-range-input`) builds G3–G5, and PR 3 waits for 2b.
  **Changed (Craig, 2026-11-28: PR 1 then one PR for the rest):** after PR 1 (#864, G1, G2,
  G6–G9) merged, 2a, 2b and 3 land as one PR, built once the p2/43 controls (G3–G5) were in
  main (#873).
- **Q3. A tenant version's component with no replacement** (C8's fallback). None exists outside
  tests. **Answer:** keep the `kn.empty-state` fallback, so the migration never fails on
  data it cannot map.

### Design calls (no answer needed)

- **D1. Reject, do not ignore.** A manifest with `ui` is refused, not stripped: a silently
  dropped UI would install a module whose pages are missing.
- **D2. kn-support releases first.** kn-support's next version (no `ui`, its console view on
  `kn.html-document`) must be registered before PR 3, because a registered kn-support version
  with a `ui` becomes a retired version (C6) and blocks its own upgrade path only by plan, never
  at runtime.
- **D3. Rule 0.** G1–G10 name no module. kn-files' and kn-observability's views name their own
  routes, which is data in their own packages.

## 6. Test map

### Black-box (`acceptance/modules/tests/no-ui-code.spec.ts`, `forSlice('p4/16')`)

| Rule | Test |
|---|---|
| C1, C2 (a) | `› a tenant fetch of a manifest with ui is 422 INVALID_MANIFEST at /ui (uiCodeRetired)` |
| C2 (b) | `› an operator registration of a manifest with ui is 422 INVALID_MANIFEST at /ui` |
| C5 | `› a package with records/components.json plans PACKAGE_TYPE_NOT_ALLOWED` |
| C6 | `› a stored retired version plans MODULE_UI_RETIRED at /ui` (seeded with a pre-slice row) |
| C12 | `› GET /ui/modules/{any}/{any}/ui-manifest.json is 404` |
| C12, C17 | `› GET /api/ui/manifest has no moduleBundles or isolatedModules member` |
| C13 | `› a request with the old isolated Host is answered as any other host` |
| C13 | `› the shell document's CSP has frame-src 'none'` |
| R1, R5, C9 | `› kn-files attachments view lists, uploads, downloads and deletes a record's attachment` (browser) |
| C9 | `› the attachments view hides upload and delete for a reader without edit` (browser) |
| R6, C10 | `› kn-observability request list opens a request's spans and attributes` (browser) |
| R6, C10 | `› the range input reloads tiles, chart and endpoint table` (browser) |
| R4, G1 | `› a module-route source whose module is disabled shows its node error; siblings render` (browser) |
| R7, C11, G8 | `› kn.html-document renders mail HTML with no script and parks remote images until Load images` (browser) |
| R3 | `› uninstalling a module removes its views and routes` (existing p4/03 case, kept) |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | `core_modules::manifest::tests::ui_member_is_ui_code_retired` | kn-core |
| C2 (c) | `core_modules::seed::tests::seed_refuses_a_version_with_ui` | kn-core |
| C2 (d) | `kn_conformance::version::tests::no_ui_reports_the_member` | kn-sdk-rust |
| C2 (e) | `kn_module::pack::tests::refuses_ui` | kn-sdk-rust |
| C2 (f) | `mfe-vite/test/pack.test.ts › refuses a ui directory` | kn-sdk-web |
| C4 | `kn_core::migrate::tests::module_ui_settings_are_removed` | kn-core |
| C5 | `core_modules::package::tests::components_is_not_module_writable` | kn-core |
| C6 | `core_modules::plan::tests::retired_version_blocks_install_upgrade_enable` | kn-core |
| C7, C8 | `kn_core::migrate::retired_module_ui::tests::module_placements_rewrite_then_components_delete` (a tenant with each mapped key and one unmapped) | kn-core |
| C12 | `kn_core::routes::tests::route_table` (snapshot without `core.ui.modules`) | kn-core |
| C13 | `kn_edge_core::headers::tests::shell_frame_src_is_none`; `routing::tests::no_isolated_base` | kn-edge |
| C15 | `boot/bundles.test.ts › the loader takes first-party refs only` | kn-shell |
| C15 | `views/unknown-key.test.tsx › a module key renders the unknown-key status` | kn-shell |
| C16 | `shell-api/src/index.test.ts › the root exports no registerComponent` | kn-sdk-web |
| C17 | kn-protocol `npm run check` (no dangling `$ref`, exports, type names) | kn-protocol |
| C20 | `scripts/codeowners.py --check` | kn-dev |
| G1 | `view-runtime/moduleRouteSource.test.ts › module-route source needs an installed GET route`, `› module-route pages by links.next and exposes error code`; kn-core `core_views::tests::{a_module_route_source_names_a_served_get_route, an_x_kn_source_prop_names_a_declared_source}`; kn-protocol `view-corpus.v1.json` (three cases) | kn-sdk-web, kn-core, kn-protocol |
| G1 (query names, 2026-11-28) | a `query` name `filter[from]` is accepted; `page[size]`, `page` and `filter[a][b]` are refused: `view-runtime/check.test.ts`, kn-core `core_views` unit tests, kn-protocol `view-corpus.v1.json` | kn-sdk-web, kn-core, kn-protocol |
| G1 (optional query, 2026-11-28) | a `query` binding of `null` or `''` omits the parameter and the read goes; a missing `params` value sends no request; an unavailable binding holds the read: `view-runtime` controller tests | kn-sdk-web |
| C8, G10 | `kn.empty-state` is placeable in a view (`placements: ["view"]`), so C8's fallback node passes the view check | kn-sdk-web, kn-shell catalog |
| C9, stream routes | a `stream` route passes a body larger than `max-response-bytes` without buffering; a missing or oversize `Content-Length` is an error before any byte; an overrun or idle timeout aborts the connection: kn-core route-call tests; kn-edge streams the answer: kn-edge proxy test | kn-core, kn-edge |
| C9, G2 save | a `save: true` row action names the file from `Content-Disposition`; a cut-off body or a `4xx` saves nothing: `DataTable.test.tsx` | kn-sdk-web |
| C9 | kn-files' download route streams the object and refuses a reader without the parent's read access | kn-files |
| C9 | kn-files' `GET /attachments` answers `meta.editable` from the parent's `update` access | kn-files |
| G1, platform routes | a view on a platform module's `GET` route is accepted and the manifest lists it; an unknown module, an unknown route or a non-`GET` route is `VIEW_SOURCE_UNRESOLVED`; an unserved platform module is refused: kn-core `authz_it::platform_modules::{a_view_reads_a_platform_module_route, a_view_on_an_unserved_platform_module_is_refused}` | kn-core |
| G1, platform routes, the caller's rights | the manifest lists a module route only when the caller holds its permission (installed or platform: one filter): kn-core `core_api::ui_manifest::tests::module_routes_by_permission`; the route proxy checks it again on the call: spec p4/06's `route_calls` permission tests | kn-core |
| G2 | `DataTable.test.tsx` (formats, load more, row actions) | kn-sdk-web |
| G6 | `IntervalTree.test.tsx` (nesting, axis, select) | kn-sdk-web |
| G7 | `UploadButton.test.tsx` (hash, only listed headers, size cap, complete call) | kn-sdk-web |
| G8 | `HtmlDocument.test.tsx` (sandbox, srcdoc CSP, parked images) | kn-sdk-web |
| G9 | `PropertyList.test.tsx` | kn-sdk-web |

## 7. Contracts touched

- `kn-protocol/schemas/module/manifest.v2.schema.json`: `ui` removed (C1).
- `kn-protocol/schemas/ui/view.v1.schema.json`: `moduleRouteSource` (G1); corpus and vectors.
- `kn-protocol/schemas/ui/presigned-upload.v1.schema.json`: new (G7).
- `kn-protocol/schemas/ui/ui-manifest.v1.schema.json`: two members and two resource types removed.
- `kn-protocol/schemas/modules/tenant-module-plan.v1.schema.json`: `consent.ui` removed.
- `kn-protocol/schemas/internal/edge-route.v1.schema.json`: base `isolated-ui` removed.
- Deleted: `ui/module-surface.json`, `schemas/ui/module-surface.v1`, `ui-bridge.v1`, its vectors,
  `isolated-frame-vectors.json` (C17).
- `kn-protocol/errors.yaml`: `INVALID_MANIFEST` constraint `uiCodeRetired`; `MODULE_UI_RETIRED`
  added; `MODULE_UI_INVALID`, `MODULE_UI_ISOLATION_UNAVAILABLE`, `MODULE_COMPONENT_BREAKING`
  (and `INVALID_UI_BUNDLE` if unused, C3) retired.
- `kn-protocol/modules/kn-files/`, `kn-observability/`: new versions, no `ui/`.
- Component descriptors for G2, G6–G9 in the catalog (`compiled.json`, kn-core's vendored catalog).
- `kn-core/metadata/system/routes.json`, `platform/setting-definitions.json`; kn-edge's package
  settings (`edge.isolated-ui.origin` removed).

## 8. Docs to update

- **Status lines**, when PR 3 merges:
  - `specs/p4/08-module-ui.md`: "**Superseded in part by [p4/16](16-retire-module-code-ui.md)**
    (2026-11-27): module code UI is retired. C13 (catalog views and their namespace), C18 and C24
    stand; every other change is withdrawn."
  - `specs/p4/14-isolated-module-ui.md`: "**Superseded by [p4/16](16-retire-module-code-ui.md)**
    (2026-11-27): isolated module UI is removed."
  - `specs/p5/17-observability.md` C21, C22, C26; `specs/p5/18-metrics-dashboards.md` C15:
    "Amended by p4/16 C10: the pages are views of catalog parts; no UI bundle."
  - `specs/p6/04-files-attachments.md` C15: "Amended by p4/16 C9: attachments is a view."
  - `specs/p6/06-support-console.md` C16: "Amended by p4/16 C11: `kn.html-document`."
  - This spec's status line, and `specs/p4/README.md`'s slice table (row 16 added in this PR).
- **Inventory** (`inventory/features.yaml`): `core.modules.ui-bundles` gets `decision: drop`
  for module code (`why`: "module UI is catalog views (spec p4/16); module code UI removed so the
  same metadata renders natively"), its `tests` lose `module-ui.spec.ts` and `isolated-ui.spec.ts`
  and gain `no-ui-code.spec.ts`; `sdk.plugin-sdk` gets `decision: drop` (`why`: "no module UI
  SDK: a module's UI is views; see `docs/authoring/module-views.md`"). Regenerate
  `inventory/REPORT.md` and `inventory/sources/acceptance-tests.json`.
- **Directory docs:** `kn-core/CLAUDE.md` and `kn-core/docs/modules.md` (UI files, isolated UI,
  the `ui` contributor); `kn-edge/CLAUDE.md`, `docs/routes.md`, `docs/operations.md` (the isolated
  host); `kn-shell/CLAUDE.md` and `.claude/docs/bundles.md` (module refs, isolated refs);
  `kn-sdk-web/CLAUDE.md` and `docs/authoring/module-ui.md` → `docs/authoring/module-views.md`;
  `kn-sdk-rust/CLAUDE.md` (`isolated-ui` base); `kn-observability/CLAUDE.md`,
  `kn-files/.claude/docs/operations.md`; `kn-protocol/README.md`; `acceptance/modules/README.md`;
  `.claude/docs/stacks.md`, `gate.md`, `kn-binary.md` (the isolated origin); `ROADMAP.md`'s
  `registerComponent` mention.
- **kn-support** (out of tree): `.claude/docs/ui.md` is deleted with `ui/`.
