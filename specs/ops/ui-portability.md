# ops — UI portability: one UI from the same metadata on every host

> **Status:** ✅ Built (implementer, 2026-11-27). §5 answered by Craig (2026-11-27), who asked
> for the build. Done: PR 1 (R1–R5, R13–R17; #862), PR 2 (R6–R12), PR 3 (R18–R24, R33, R34), PR 4 (theme
> scale, R35, R36; #871), PR 5 (rich text, R25–R32, §9; #870): every PR of §7.
> **Repos:** kn-dev (`kn-protocol/`, `kn-core/`, `kn-sdk-web/`, `kn-shell/`, `scripts/`) ·
> **Extractor session:** the session that adds this file · **Implementer session:** the session that opens the PRs of §7's order.
> **Reference:** none for the design. Today's Kelta has no native client. It shows the jobs only:
> rich text (spec p2/05), files (kn-files, spec p6/04), themes (spec p2/23). Every hole below was
> checked against kn-dev at `8f8dde04`.

## 1. Scope

Inventory rows: `shell.ui-portability` (new), `core.metadata.extended-field-types` (rich text,
C3), `core.ui-meta.saved-views-favorites` (themes and user preferences, C5, C6).

Craig decided on 2026-11-27 that web, a later desktop app and native iOS/Android apps
(SwiftUI and Jetpack Compose over a shared Rust UI core, not WebViews) show the same UI from the
same metadata. Designers and setup run on web and desktop only. This slice is workstream W1 of
that plan: the **portability contract** and its enforcement, before any native renderer exists.
It covers four things:

- It marks every catalog component as `runtime` or `authoring` and records which renderers draw
  it.
- kn-core refuses, at publish time, metadata that a required renderer could not draw.
- CI proves each renderer implements what the catalog says it does.
- It removes the browser-only assumptions from shared code: holes H4, H5, H6, H7 and H9 of the
  plan, plus theme scale tokens.

It moves no gate suite. It adds cases to `acceptance/ui-runtime`, `acceptance/api` and
`acceptance/ui`.

**What the check of the code found** (hole → verified state at `8f8dde04`):

| Hole | Verified | Where |
|---|---|---|
| H10: no record of platforms per component | **Yes.** `component.v1` has `placements` and `bundle: setup`, but no surface and no renderers. 165 descriptors: 116 placed, 75 of them `bundle: setup`, 41 runtime. | `kn-protocol/schemas/ui/component.v1.schema.json`, `kn-shell/catalog/components.json` |
| Setup code in app rows | **Already enforced, keyed on `bundle`.** `VIEW_SETUP_CODE` (views), `routeSetupCode` (routes), `slotSetupCode` (slots). | `core-views/src/definition.rs:424`, `core-authz/src/routes.rs:323`, `core-authz/src/slots.rs:128` |
| H4: emptiness from the DOM | **Yes.** `useHasContent` decides a section's visibility with a `MutationObserver` over the rendered tree. Focus after a failed save uses `document.getElementById`. | `blocks/src/record-page.tsx:179-193`, `RecordForm.tsx:437`, `FieldControl.tsx:104` |
| H5: browser storage in shared blocks | **Yes.** Section collapse state is in `window.localStorage`. Theme mode and density write to `document.documentElement`, and `readThemeMode` defaults to `localStorage`. | `blocks/src/RecordSection.tsx:26,38`, `ui/src/theme.ts:15,35`, `ui/src/density.ts:18` |
| H6a: navigation by URL | **Partly.** Blocks already navigate by `navigate(route, params)`. `href` returns a string URL. An `external` target calls `window.open`. The module redirect and the PDF link fall back to `window.location.assign`. | `blocks/src/context.tsx:17-43`, `kn-shell/src/router/navigation.ts:128-146`, `module-route-button/ModuleRouteButton.tsx:96`, `PdfDocument.tsx:45` |
| H6b: same-origin-only API client | **Not a hole.** `ApiClientOptions.origin` is already explicit. `validatedOrigin` and `parseBaseUrl` take any secure origin. The client sends only to that origin and refuses links to another. Only the doc comment says `window.location.origin`. | `sdk/src/http/client.ts:50,187`, `sdk/src/http/destination.ts` |
| H7: rich text as HTML | **Yes.** A `RICH_TEXT` value is any string, stored as sent (`text`). Lexical reads and writes HTML. Displays strip markup with the inert reader. Search strips markup (`Shape.markup`). | spec p2/05 D10, `blocks/src/html.ts`, `RichTextEditor.tsx`, `core-search/src/tokenize.rs:143` |
| H9: files through the DOM | **Yes.** The file input is `<input type="file">` plus reading. Documents are saved through `URL.createObjectURL` and `<a download>`. | `kn-shell/src/views/fileInput.tsx:141`, `kn-shell/src/views/documents.tsx:85-90` |
| Guards' targets today | `@kn/blocks` logic modules: only `html.ts:254` uses a browser global (`document.implementation`). `view-runtime/`: none. Every other `document` match is a local JSON:API document, so the guard must match globals, not words. | `blocks/src/**/*.ts` |
| Prop lint's targets today | No placed descriptor has a prop named `className`, `style` or `html`. | `kn-shell/catalog/components.json` |
| `ui-menus` | Links name routes by name; `action` is a closed enum of 5 shell mechanisms. No component key is named. | `ui-menu-items.v1.schema.json` |

## 2. Behavior to keep (the contract this slice builds)

### A. Descriptor fields (H10)

| # | Rule | Source |
|---|---|---|
| R1 | `component.v1` gains `surface` (`runtime` \| `authoring`) and `renderers` (a unique array of `web`, `apple`, `android`, `desktop`). A descriptor with a non-empty `placements` must have both. A code-only descriptor (`placements: []`) has neither. **Spec p8/02 W1 (Q1, Craig 2026-11-28):** the id `watch` (an Apple Watch companion) joins the list, claimed only by wrist-fit keys and never allowed in `ui.portability.required-renderers`; watch views are checked against `watch` alone (p8/02 W1–W3). The schema enums gained `watch` with the watch (p8/02 PR 4, 2026-11-29). The `desktop` id is Windows and Linux only (Craig, 2026-11-28: the Mac is the `apple` renderer). | H10 |
| R2 | An `authoring` descriptor has `renderers` exactly `["web"]`. Designers run on web, and on desktop in the embedded web shell (plan W7). A `runtime` descriptor's `renderers` contains `web`. | Craig 2026-11-27 |
| R3 | `bundle: setup` requires `surface: authoring` (a top-level `if`/`then` in `component.v1`; the props dialect's ban on `if` does not apply here). The reverse does not hold: a shell-owned setup page may be `authoring` without the bundle. | p2/41 → Setup code |
| R4 | The first classification: the 75 `bundle: setup` keys are `authoring`. The other 41 placed keys (`kn.*` view blocks, the `shell.*` route pages, `core.approvals.*` record actions) are `runtime` with `renderers: ["web"]`. A setup-bundle entry gets `surface: authoring` and `renderers: ["web"]` generated beside `bundle` by `kn-shell/scripts/catalog.mjs` (both come from `mfe/setup/exposes.json`); every other placed descriptor writes both in its source. | `components.json` |
| R4a | A placed **module** descriptor (`kn-files`, `kn-observability`; spec p4/16 removes them) may omit both fields until p4/16 lands, so the signed module packages are not re-packed for fields they are about to lose. `component.v1` therefore does not require the pair; kn-shell's catalog check S2 and `scripts/ui_portability.py` require it for every placed entry of the platform catalog. kn-core reads an omitted pair as `runtime` with `renderers: ["web"]`. Code-only descriptors have neither (the record API serves them `null`, so `component.v1` allows `null`). | implementer, 2026-11-27 |
| R5 | `surface` and `renderers` join the version rule. Changing `surface` or removing a renderer is a major version change. Adding a renderer is a minor one. Setting both on a descriptor that had neither (this slice's classification) is no change. kn-sdk-web's K8 (`scripts/catalog-versions.ts`) enforces it. kn-core's module-upgrade plan (`component-compat-vectors.json`, spec p4/08 C17) does not: module components lose the fields' meaning under p4/16. | `component.v1` → `version` |

### B. Publish-time validator (kn-core) and its mirrors

| # | Rule | Source |
|---|---|---|
| R6 | The setup-code checks key on `surface: authoring` instead of `bundle: setup`. The codes, pointers and the write set (create, `PATCH`, revert, apply, package install) stay the same: <ul><li>`ui-views`: a view of area `app` or `portal` naming an `authoring` key → `422 VIEW_SETUP_CODE`.</li><li>`ui-routes`: a route of another area naming one → `400 VALIDATION_FAILED` with the field error `routeSetupCode`.</li><li>`ui-slot-assignments`: an `app` slot naming one → `400` field error `slotSetupCode`.</li></ul> A module descriptor with no `surface` (R4a) reads as `runtime`, unless it ships in the setup bundle: then it reads as `authoring`, so the switch only fails closed. The view runtime's run-time refusal also keys on `surface`: an authoring key outside a setup route shows the unsupported placeholder. | p2/41 R16, p2/33 R20, p2/34 R16 |
| R7 | The new platform setting `ui.portability.required-renderers` is a unique array of renderer ids that must contain `web`. Its scope is platform only, its visibility `client`, and its seeded default `["web"]`. The settings subset has no `contains`, so "must contain `web`" is the generic named check `{"name": "holds", "value": "web"}` (`core_settings::value::CHECKS`, code `contains`). kn-core reads the value in each write's own transaction, never from a cache, through `kn_required_renderers()` (migration `0434`): a tenant transaction cannot read the settings tables. | rule 1 |
| R8 | A write of a non-setup row that names a `runtime` key whose `renderers` lacks a required renderer is refused, one error per occurrence. The detail names the missing renderers. <ul><li>`ui-views` of area `app` or `portal`: `422 VIEW_RENDERER_MISSING`, pointer at the node or `actions` entry.</li><li>`ui-routes` of area `app` or `portal` with a `component` target: `400` field error `routeRendererMissing` at `target`, like its sibling `routeSetupCode`.</li><li>`ui-slot-assignments` of area `app` with a `component` target: `400` field error `slotRendererMissing` at `target`.</li></ul> Setup rows are exempt, because authoring opens on web only. | plan W1.2 |
| R9 | For one node, the setup-code refusal comes first: an authoring key in an app view gets only `VIEW_SETUP_CODE`. A record-action key in a view's `actions` is checked like a node. | sharper refusal first (slots.rs R16) |
| R10 | Every write runs the full check, as every other view rule does. Raising `required-renderers` refuses nothing already stored and fails no read. A host without an implementation of a key shows the unsupported placeholder (p2/29). `POST /api/ui-view-validations` reports `VIEW_RENDERER_MISSING` for a stored or draft definition without writing it, so an operator can find affected views before raising the setting. | p2/29 R6 |
| R11 | `ui-menus` gets no new write rule. Its links name routes, which R6 and R8 check at the route. Its `action` values are a closed catalog of host mechanisms that every renderer implements (R14). | `ui-menu-items.v1` |
| R12 | The client mirror matches the server: <ul><li>`blocks/src/view-runtime/compiled.json` carries `surface` and `renderers`.</li><li>`check.ts`'s `portabilityProblems(definition, contractOf, {area, requiredRenderers})` reports `VIEW_SETUP_CODE` by `surface` and `VIEW_RENDERER_MISSING` against the required set its caller passes (the client setting). It covers nodes only: the compiled table holds no record actions, so the corpus's record-action cases are marked `serverOnly`.</li><li>The builder's `Diagnostics.tsx` shows the server's list, so it shows both codes with no new UI.</li><li>The shared corpus `kn-protocol/schemas/ui/view-corpus.v1.json` gets the cases, and kn-core and `check.ts` both run them.</li></ul> | p2/35 R9, `corpus.test.ts` |

### C. Renderer coverage in CI

| # | Rule | Source |
|---|---|---|
| R13 | Each renderer publishes a manifest of the keys it implements per placement (`view`, `route`, `slot`, `record-action`) and the `ui-menus` actions it implements (`kn-protocol/schemas/ui/renderer-manifest.v1.schema.json`). The web manifest `kn-shell/catalog/renderer-web.json` is generated by `kn-shell/scripts/catalog.mjs` from the registries that already exist: <ul><li>`@kn/blocks` `compiled.json`;</li><li>kn-shell's view registry;</li><li>the route page table;</li><li>`SHELL_RECORD_ACTIONS` and the bundle's actions;</li><li>the menu action handlers.</li></ul> It is checked by diff, like `components.json`. | plan W1.3 |
| R14 | `scripts/ui_portability.py` fails CI when: <ul><li>(a) a descriptor claims renderer *X* for a placement and *X*'s manifest lacks the key there;</li><li>(b) *X*'s manifest lists a key whose descriptor does not claim *X* (claims and manifests are equal sets);</li><li>(c) the manifest of a renderer that at least one key claims lacks a `ui-menus` action of the closed enum (a renderer that no key claims yet draws no menus, so its manifest may list fewer: spec p8/02 R16, amended 2026-11-28 with the first apple PR);</li><li>(d) a claimed renderer has no manifest. Until a native renderer ships, any claim of `android` or `desktop` fails. Since spec p8/02's first PR, `kn-apple/catalog/renderer-apple.json` exists, so an `apple` claim is checked against it by (a) and (b). Since p8/02 PR 4, `kn-apple/catalog/renderer-watch.json` does the same for `watch`. (c) does not apply to `watch`: the watch draws no `ui-menus` (its home is the manifest's `watchViews`).</li></ul> It runs in the protocol job whenever a descriptor, a manifest or the script changes (`monorepo/affects.toml`). The same script also checks R1–R3 on the catalog. Its first run found one real gap: `kn.module-route-button` claimed `slot` but kn-shell's `SLOT_COMPONENTS` lacked it (a slot row of it showed `slot-unknown`); PR 1 adds it to the table. | plan W1.3 |
| R15 | The same script's descriptor lint fails when a `runtime` descriptor's `propsSchema` has a prop named `className`, `style` or `html` at any depth. A runtime page's look comes from tokens, not CSS. Code-only descriptors are not checked: they document importable React components. | plan W1.4 |

### D. Source guards

| # | Rule | Source |
|---|---|---|
| R16 | A Biome `noRestrictedGlobals` override in the root `biome.json` refuses these globals: <ul><li>`window`, `document`, `localStorage`, `sessionStorage`, `MutationObserver`, `location`;</li><li>`globalThis` and `self`, so the ban cannot be bypassed.</li></ul> It applies to every `@kn/blocks` logic module (`packages/blocks/src/**/*.ts`) and to all of `packages/blocks/src/view-runtime/**`. Tests, `testing/` and the web host folder `packages/blocks/src/web/**` are exempt. Because the rule matches globals, a local named `document` (a JSON:API document) passes. PR 1 moves the one hit, `html.ts`'s `htmlDocument` (the editor's import document), to `src/web/htmlDocument.ts`. `guards.test.ts` lints fixture files written for a moment at real paths: Biome 2.6's `--stdin-file-path` prints no diagnostics. | plan W1.4 |
| R17 | Web-only implementations of the ports (UserPrefs, Theme, Files, openExternal) sit in `packages/blocks/src/web/` or in kn-shell. React `.tsx` blocks are the web renderer and may use the DOM, but never to decide data (R18, R19). | plan W1.4 |

### E. H4: decide from data, not the DOM

| # | Rule | Source |
|---|---|---|
| R18 | Whether a record section shows is a pure function, `sectionContent(section, context)` in a logic module. It replaces `useHasContent` and its `MutationObserver`. A section shows when at least one child is visible: <ul><li>a field child is visible when the caller is served the field (field-level security) and its view node's `visible` binding holds (the view runtime leaves out a node whose binding is false; `clientRules` holds validation rules, not visibility);</li><li>a related-list child is visible when the caller may read the related collection and is served its reference field (an empty list shows its empty state, which counts);</li><li>a nested section is visible when one of its own children is;</li><li>any other child block is visible, and so is a node whose binding is still pending.</li></ul> The view runtime hands the section its children as data (`contents`, built by `view-runtime/sections.ts`); a section placed in code, with no `contents`, shows. `kn.record-detail`'s rail decides the same way. This matches today's cases. | `record-page.tsx:175-193` |
| R19 | After a failed save, the field to focus is decided from data: the first field in form order with an error. A server's field errors after a save count the same way. The renderer moves focus through its own handle (web: a ref on each control's wrapper, not `document.getElementById`), once the form's controls are enabled again. | `RecordForm.tsx:437`, `FieldControl.tsx:104` |

### F. H5: preferences and theme through ports

| # | Rule | Source |
|---|---|---|
| R20 | Collapse state goes through a `UserPrefs` port backed on every host by a new user value `ui.layout.collapsed`: <ul><li>an object from `<view>/<node>` to a boolean;</li><li>scope user, visibility `client`, `userEditable`, default `{}`;</li><li>bounded by `settings.value-max-bytes`, and `@kn/blocks` keeps the newest 500, as `ui.list.mode-choices` does (p2/28).</li></ul> The key is the view's name and the node's id, which the view runtime hands the section as `prefKey`; a section placed in code keeps no state. The block's `collapsed` prop is the state until the user changes it. The state follows the user across browsers and devices. A failed write loses only the preference. | `RecordSection.tsx:26,38`; p2/28 → `ui.list.mode-choices` |
| R21 | Theme resolution is a pure function. It resolves mode, density and tokens in p2/23's order and hands the result to the host's `Theme.apply`. On the web, `@kn/ui`'s `webTheme(root)` implements it with `applyThemeMode`, `applyDensity` and `applyThemeTokens`; they are the only code that touches `document.documentElement`. The pre-sign-in `localStorage` cache is the web host's `ThemeCache` (`storageThemeCache`, key `kelta_theme_mode`). No visible change on web. | `ui/src/theme.ts`, `density.ts`; p2/23 C6 |

### G. H6: navigation and the API base

| # | Rule | Source |
|---|---|---|
| R22 | Blocks name destinations only as `{route, params}`. `BlocksNavigation.href` stays a web-host capability for `<a href>` (middle-click, copy link). No logic module builds or parses a path. | `context.tsx:17-28` |
| R23 | `BlocksNavigation.openExternal({url, newTab, replace?})` replaces the optional `openUrl` and becomes required. `replace` leaves in place of the current history entry: a route that only redirects out. Three things go through it: an `external` route target, a module route button's redirect answer, and the shell's links out. The block keeps its URL checks before the intent: <ul><li>`http`, `https`, `mailto` or `tel` (p2/33 R13);</li><li>the module redirect rules of `redirectTarget`, unchanged.</li></ul> No block falls back to `window.location`. The web host opens a tab with `noopener` or assigns the location. A native host opens the system browser. | `ModuleRouteButton.tsx:96`, `navigation.ts:128-146` |
| R24 | The API client's base stays explicit and unchanged. Its `origin` is any secure origin (HTTPS, or HTTP on loopback, with no userinfo). It sends only to that origin and refuses links to another. The web host passes `window.location.origin`; a native host passes its configured workspace URL. Only the doc comment changes. | `sdk/src/http/client.ts:50`, `destination.ts` |

### H. H7: rich text as a portable document

| # | Rule | Source |
|---|---|---|
| R25 | `kn-protocol/schemas/ui/rich-text.v1.schema.json` defines the document as `{"type":"doc","version":1,"children":[block…]}`. <ul><li>**Blocks:** `paragraph`, `heading` (`level` 1–3), `quote` (paragraphs), `list` (`ordered`, `items` of `{children: block…}`, list depth ≤ 4).</li><li>**Inlines:** `text` (`text`, optional `marks` ⊆ `bold`, `italic`, `underline`, `strike`, `code`, sorted), `link` (`href`, `children` of text), `break`.</li><li>**`href`:** `http`, `https`, `mailto` or `tel`, at most 2048 characters, no userinfo.</li></ul> This is the set the Lexical editor offers today. | `RichTextEditor.tsx:117-134`, `html.ts` `safeHref` |
| R26 | The canonical form merges adjacent texts with equal marks, drops empty texts, sorts marks and keeps no empty paragraph at the end. The server stores and serves only canonical documents. | — |
| R27 | A `RICH_TEXT` field is stored as `json` (as `GEOLOCATION` is, p2/05 D3) and served as the document object. A write accepts: <ul><li>a document: checked against R25, `400` at `/data/attributes/<field>/…`, with the `type` title and detail of p2/05;</li><li>a string: imported as HTML (R28);</li><li>`null`.</li></ul> A serialized document over `records.rich-text.max-bytes` (new, seeded `262144`, platform and tenant scope) answers `400` `maxLength`. | p2/05 → Accepted |
| R28 | The server imports HTML into the subset and never fails on markup. <ul><li>Mapped: `p`, `h1`–`h3` (`h4`–`h6` become `h3`), `blockquote`, `ul`/`ol`/`li`, `strong`/`b`, `em`/`i`, `u`, `s`/`del`/`strike`, `code`, `a[href]`, `br`.</li><li>Unwrapped to their content: other elements.</li><li>Dropped: `script`, `style`, comments and the raw-text elements of `html.ts`.</li><li>Entities are decoded. A link with a refused `href` keeps its text.</li></ul> | `html.ts` (tokenizer, `RAW`, `safeHref`) |
| R29 | A new crate `kn-rich-text` holds one implementation of import, check, canonicalize, `to_html` and `to_text`. kn-core and the later `kn-ui-core` use it. `to_html` emits only the subset, escapes text and checks `href` again. It is the only producer of HTML from rich text, for documents (`documents-render`) and any other server HTML surface. `to_text` feeds search (replacing `Shape.markup` stripping), formula text, CSV export and list cells. | p2/05 D10 ("a later surface that renders HTML sanitizes there") |
| R30 | Round trip: `import(to_html(d)) == d` for every canonical document. The shared vectors `kn-protocol/schemas/ui/rich-text-vectors.json` run in `kn-rich-text` and in the TS mirror. | — |
| R31 | Migration (expand, then contract): <ul><li>**Release N** reads both forms: a `text` column (HTML, imported on read) and a `json` column (served as is).</li><li>**The job** (`kn migrate`'s data step `rich-text-ast`) converts fields one tenant at a time, one `TenantTx` each. Per `RICH_TEXT` field it adds a `json` column, fills it from the importer in batches, and swaps it in under the tenant's DDL lock with the DDL session's closed operations.</li><li>The job is resumable and idempotent (a converted field's storage reads `json`). It emits no record events and triggers no flows: values change form, not content. It logs counts per tenant, never values.</li><li>**Release N+1** removes the HTML read path once the job reports every tenant done.</li></ul> | rule 4; `TenantTx::ddl` (p1/07 Q4) |
| R32 | The web editor maps the document to and from Lexical nodes directly; no HTML is in the save path. Pasted HTML goes through the importer: a TS mirror in `@kn/blocks` that runs the shared vectors, until W3's WASM core replaces it. Detail displays draw the document as React elements, never as HTML. List cells show `to_text` on one line. | `RichTextEditor.tsx`, `FieldValue.tsx` |

### I. H9: files through a port

| # | Rule | Source |
|---|---|---|
| R33 | Hosts provide a `Files` port with these members: <ul><li>`pick({accept, maxBytes, multiple})` → `{name, type, size, bytes()}`;</li><li>optional `capture({kind: photo \| video \| document})`;</li><li>`save({name, type, data})`, where `data` is bytes or a presigned `{url}`;</li><li>optional `share`.</li></ul> The size limit (`shell.fileInput.tooLarge`) is decided from `size` before any read. A block shows capture or share only when the host offers it. | `fileInput.tsx`, `documents.tsx` |
| R34 | The file input, the documents download and `PdfDocument`'s kn-files download link use the port. `<input type="file">`, `FileReader`, `createObjectURL` and `<a download>` appear only in the web host's implementation. The presigned link flow is unchanged and works outside a browser (spec p6/04). The web host's `webFiles` (`blocks/src/web/files.ts`) offers `pick` and `save`, no capture or share. The setup bundle's package import and inspector keep their own file inputs: authoring screens, not runtime blocks. | `PdfDocument.tsx:32-49` |

**Device ports (spec p2/45 R1–R4).** Three more host ports join `Files`, each a shared-core effect
the host carries out and offers only through the context's `capabilities`: `scanner.scan`
(capability `scanner`; the web's `BarcodeDetector` dialog), `location.locate` (capability
`location`; the web's `navigator.geolocation`, 10 s at most) and `ink.render` (capability `ink`; a
PNG of strokes or typed text that joins the host's file table, answered like a pick). The upload
of a presigned link is the core's existing `upload` effect: `Files` gained no `upload` member.

### J. Theme scale tokens

| # | Rule | Source |
|---|---|---|
| R35 | `ui-theme-tokens.v1` gains an optional, mode-independent `scale`, complete when present. All sizes are logical points (CSS px, iOS pt, Android dp). <ul><li>**`typography`:** `family` for `body`, `heading` and `mono`, one of the closed `system`, `serif`, `mono` (platform font stacks: no web fonts and no `font-src`); `size` for `xs`, `sm`, `base`, `lg`, `xl` and `2xl` (10–40); `weight` for `regular`, `medium`, `semibold` and `bold` (100–900, step 100: an `enum`, since kn-core's schema subset has no `multipleOf`); `lineHeight` (1.0–2.0).</li><li>**`spacing`:** `unit` (2–8, the base step).</li><li>**`radius`:** `none`, `sm`, `md` and `lg` (0–32).</li></ul> kn-core refuses an out-of-range or incomplete scale with `400` at its pointer, as it does for color tokens. | p2/23 → The config type ui-themes |
| R36 | The built-in scale lives in `kn-protocol/ui/theme-scale-defaults.json`: since kn-dev spec ops/ui-ledger R7, Ledger's (`xs 12, sm 13, base 14, lg 16, xl 22, 2xl 28`; radii `0 / 4 / 6 / 8`; line height 1.45), with 13px working text as ui-refresh chose. `@kn/ui` generates its CSS variables from that file, and every renderer reads it. A theme without `scale` uses it. On the web, density still scales control heights on top of the scale. Each Tailwind text step is the scale step of its name, and working text (`--kn-font-size-body`) is `sm`. `@kn/ui`'s `toScale` is the client's copy of the schema check; `resolveTheme` carries the scale and the web `Theme` sets or clears its variables (`applyThemeScale`). The shell reads `tokens.scale` from the manifest's theme row (a malformed scale is the built-in one; the theme still applies) and keeps it for the first paint. | `specs/ops/ui-refresh.md` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `surface`, not `bundle`, decides whether code is setup code. `bundle` stays as the web loading hint. | no (same codes) | Portability needs the concept; the bundle is a web detail. |
| C2 | Writes refuse runtime keys that a required renderer cannot draw (R8). | yes, only once the setting holds more than `web` | One UI everywhere is enforced at publish, not found on a phone. |
| C3 | `RICH_TEXT` is stored as `json` and served as a `rich-text.v1` document instead of the HTML string sent. Writes still accept HTML. This reverses p2/05 D10 "stored as sent". | yes (API) | HTML cannot be drawn natively without a WebView, and a document model is safe on every host. Writes keep accepting HTML, so import tools and `kn-migrate-from-kelta` keep working. |
| C4 | Rich-text detail displays show formatting (Q3). List cells keep plain text. | yes (UI) | The document model removes the reason p2/05 R17 stripped markup: no HTML is ever inserted. |
| C5 | Section collapse state roams with the user. | yes (UI) | It was per browser (`localStorage`), and a phone has no shared browser storage. |
| C6 | Themes carry a type, spacing and radius scale. This reverses p2/23 → Not ported "Fonts and radii". | yes (config API, UI) | Every renderer needs one source for the scale. Fonts stay platform stacks, so p2/23's `font-src` reason still holds. |
| C7 | `openExternal` is required on `BlocksNavigation`; no `window.location` fallback. | no (web behaves the same) | A native host has no `window`. |

## 4. Not ported / out of this slice

| What | Why | Where it goes |
|---|---|---|
| H1, H2: module JS bundles and isolated iframes | Being retired | spec `p4/xx-retire-module-code-ui` (W2, another session) |
| H3: page rules inside React blocks; `resolveValue`/`resolveProps` | Moves to the shared Rust core | `p2/xx-ui-core` (W3). This slice's guards (R16) and pure functions (R18, R19, R21) are the first steps. |
| H8: browser-only sign-in (cookie refresh, Web Locks) | Native auth is a kn-identity security slice | [`p8/03-native-auth`](../p8/03-native-auth.md) (W7) |
| Responsive size classes, new controls, tree | Own workstreams | W4, W5 (`specs/p2/*tree*`, another session) |
| Theme editor UI for the scale | Designer work | W6. This slice ships the contract, the check and the web application. |
| A rich-text conversion endpoint | Not needed: every host links `kn-rich-text` (server) or gets it through `kn-ui-core` (W3) | — |

## 5. Open questions (answered)

Craig answered all three on 2026-11-27, each as recommended.

- **Q1. Who may set the required renderers?** Platform scope only (R7), set by an operator when a
  native app ships. A tenant-scoped value would let one tenant's pages stay web-only while the
  app store app is the same for everyone.
- **Q2. Filter operators on rich text after the move to `json`.** Only `isnull` (true or false) on
  `/api/<collection>`. Text search goes through `search`, which already indexes rich text as
  `fulltext`. String operators over HTML never matched what users saw, and matching over the
  document needs a derived column.
- **Q3. Formatted rich text in record details (C4).** Yes, in details; plain text in list cells.

Design calls taken here, not questions:
- `surface` beside `bundle` rather than instead of it.
- Equal-sets coverage (R14b).
- `noRestrictedGlobals` rather than a text grep.
- `json` storage like `GEOLOCATION`.
- Expand/contract migration with no record events.
- A platform-stack font enum.
- Points as the unit.
- `ui.layout.collapsed` modelled on `ui.list.mode-choices`.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3, R5 | `scripts/test_ui_portability.py › descriptor without surface fails`, `› authoring with apple fails`, `› setup bundle not authoring fails`; `kn-protocol` schema vectors `component-contract-vectors.json` (new cases) run by `core-api ui_manifest::tests` and `kn-shell/scripts/check-catalog.test.mjs` | unit (CI) |
| R4 | `kn-shell/scripts/check-catalog.test.mjs › every setup-bundle key is authoring, every other placed key runtime with web` | kn-shell unit |
| R6 | `acceptance/ui-runtime/tests/admin-as-views.spec.ts › an app view naming an authoring key answers 422 VIEW_SETUP_CODE` (existing case, now keyed on surface); `acceptance/ui-runtime/tests/routes.spec.ts › an app route naming authoring code answers 422 routeSetupCode`; `core-authz slots::tests::an_app_row_names_no_setup_code_and_a_setup_row_may` (switched to `surface`) | black-box; kn-core unit |
| R7 | `acceptance/ui-runtime/tests/portability.spec.ts › the required renderers default to web and refuse a tenant value`; `core-settings value::tests::holds_its_value`; `core-views portability::tests::the_setting_holds_web_and_known_ids_once` | black-box; kn-core unit |
| R8 | `acceptance/ui-runtime/tests/portability.spec.ts` (new): `› a view naming a key without a required renderer answers 422 VIEW_RENDERER_MISSING`, `› a route … answers 400 routeRendererMissing`, `› a slot … answers 400 slotRendererMissing`, `› a setup view is exempt`. The describe `UI portability` raises the setting to `[web, apple]` by trusted SQL and restores it, serially; it is platform-wide, so kn-ui-runtime's gate passes leave it out (`grepInvert`) and it runs alone (`--grep "UI portability"`). `core-authz routes::tests::a_component_route_needs_the_required_renderers`, `slots::tests::an_app_row_names_only_components_the_required_renderers_draw`; `core-views portability::tests` | black-box; kn-core unit |
| R9 | `portability.spec.ts › an authoring key in an app view gets only VIEW_SETUP_CODE`; `core-views tests::setup_code_before_renderer` | black-box; kn-core unit |
| R10 | `portability.spec.ts › raising the setting fails no read of a stored view`, `› ui-view-validations reports VIEW_RENDERER_MISSING without writing` | black-box |
| R11 | `acceptance/ui-runtime/tests/menus.spec.ts` stays green unchanged; `scripts/test_ui_portability.py › a manifest missing a menu action fails` | black-box; unit |
| R12 | `kn-sdk-web/packages/blocks/src/view-runtime/corpus.test.ts` and `core-views` corpus test on the new `view-corpus.v1.json` cases; `check.test.ts › renderer missing mirrors the server` | units on shared vectors |
| R13 | `kn-shell/scripts/check-catalog.test.mjs › renderer-web.json is current` (diff) | kn-shell unit |
| R14 | `scripts/test_ui_portability.py › claimed key missing from manifest fails`, `› unclaimed manifest key fails`, `› claim of a renderer without a manifest fails`, `› current tree passes` | unit, negative on purpose |
| R15 | `scripts/test_ui_portability.py › runtime prop named style fails`, `› code-only className passes` | unit |
| R16 | `kn-sdk-web/scripts/guards.test.ts › a blocks logic module naming window fails lint`, `› globalThis.localStorage fails`, `› a local named document passes`, `› a file under src/web passes` (runs `biome lint` on fixture files at covered and exempt paths) | kn-sdk-web unit, negative on purpose |
| R17 | Covered by R16's lint over the tree (Biome in CI) | lint |
| R18 | `blocks/src/record-page.test.ts` (new) `› sectionContent: hidden when every field is unreadable`, `› hidden when the only field's rule is false`, `› shown for a readable related list with no rows`; `acceptance/ui-runtime/tests/record-pages.spec.ts › a section whose fields the caller cannot read is not shown`, `› a section appears when its field's rule becomes true` | unit; black-box (browser) |
| R19 | `RecordForm.test.tsx › a failed save focuses the first invalid field in form order`, `› a server's field error after a save focuses that field` | kn-sdk-web unit |
| R20 | `acceptance/ui-runtime/tests/record-pages.spec.ts › section collapse follows the user to a new browser context`; `RecordSection.test.tsx` (new) `› keeps the newest 500` | black-box (browser); unit |
| R21 | `acceptance/ui-runtime/tests/themes.spec.ts` stays green; `ui/src/theme.test.ts › resolve is pure and apply is the only DOM write` | black-box; unit |
| R22 | R16's lint (no path building in logic modules); `kn-shell/src/router/navigation.test.ts` (new) `› navigation by route and params` | lint; kn-shell unit |
| R23 | `blocks/src/module-route-button/ModuleRouteButton.test.tsx` (new) `› a redirect answer calls openExternal`, `› a refused URL never reaches openExternal`; `acceptance/ui-runtime/tests/routes.spec.ts › an external route opens a new tab with noopener` | kn-sdk-web unit; black-box |
| R24 | `sdk/src/http/destination.test.ts` and `client.test.ts` stay green; `client.test.ts › a non-browser origin is accepted and other origins' links refused` | kn-sdk-web unit |
| R25, R26 | `kn-rich-text tests::schema_vectors`, `::canonical_form`; `blocks` mirror `richText.test.ts` on `rich-text-vectors.json` | units on shared vectors |
| R27 | `acceptance/api/tests/field-types.spec.ts › rich_text serves a document`, `› rich_text accepts an HTML string and serves its document`, `› rich_text refuses a javascript: href with 400 at its pointer`, `› rich_text over the size limit answers maxLength` | black-box |
| R28 | `field-types.spec.ts › rich_text import drops script and keeps text`; `kn-rich-text tests::import_vectors` | black-box; unit |
| R29 | `core-search tokenize::tests::rich_text_indexes_document_text`; `documents-render tests::rich_text_renders_subset_only`; `core-documents shape::rich::tests::a_document_maps_onto_the_renderer_blocks`; `kn-rich-text tests::text_vectors`, `::to_html_checks_href_again` | kn-core unit |
| R30 | `kn-rich-text tests::round_trip_vectors` | unit |
| R31 | `kn-core records_it::rich_text_migration::converts_each_tenant_in_its_tx` (it also reads a legacy value through the record route before the step), `::resumes_after_a_crash`, `::emits_no_record_events`; `kn-db tests::rename_column_keeps_its_values` | kn-core integration |
| R32 | `RichTextEditor.test.tsx › saves a document, never HTML`, `› paste imports HTML through the mirror`; `FieldValue.test.tsx › rich_text detail shows formatting`, `› list cell shows one line of text` (replaces `› rich_text shows text, never HTML`) | kn-sdk-web unit |
| R33, R34 | `kn-shell/src/views/file-input.test.tsx › refuses an oversized file before reading`, `› capture shown only when offered`; `› passes accept and the limit to the host picker, one file at a time`; `documents.test.tsx › download goes through Files.save`; `acceptance/platform-modules/tests/files.spec.ts` stays green | kn-shell unit; black-box |
| R35 | `acceptance/ui-runtime/tests/themes.spec.ts › Theme scale (ops/ui-portability R35, R36) › a theme's scale applies to body text and radius`, `› an incomplete scale answers 400 at its pointer`, `› a font family outside the enum is refused`; kn-core `core_metadata::theme::tests::an_incomplete_or_out_of_range_scale_is_refused_at_its_pointer`; `ui/src/tokens.test.ts › toScale …`; kn-shell `theme/apply.test.ts › a row's scale is read whole …` | black-box, unit |
| R36 | `ui/src/tokens.test.ts › CSS variables equal theme-scale-defaults.json`; kn-core `theme::tests::the_built_in_scale_is_a_valid_scale`; `ui/src/theme.test.ts › a theme's scale resolves and the web host sets and clears its variables`; kn-shell `theme/apply.test.ts › first paint draws the stored scale …` | unit |
| C1–C7 | Covered by the rows above (C1 R6; C2 R8; C3 R27; C4 R32; C5 R20; C6 R35; C7 R23) | — |

Every test runs on Kelta Next only.

## 7. Contracts touched

- `kn-protocol/schemas/ui/component.v1.schema.json`: `surface`, `renderers`, the `bundle` →
  `authoring` condition, and the version rule's text.
- `kn-protocol/schemas/ui/component-contract-vectors.json` and `view-corpus.v1.json`: new cases.
- `kn-protocol/schemas/ui/view-validation.v1.schema.json`: code `VIEW_RENDERER_MISSING`.
- `kn-protocol/schemas/ui/renderer-manifest.v1.schema.json` (new).
- `kn-protocol/schemas/ui/rich-text.v1.schema.json` and `rich-text-vectors.json` (new).
- `kn-protocol/schemas/ui/ui-theme-tokens.v1.schema.json`: `scale`.
  `kn-protocol/ui/theme-scale-defaults.json` (new).
- `errors.yaml`: `VIEW_RENDERER_MISSING`, `routeRendererMissing`, `slotRendererMissing`.
- The `RICH_TEXT` entry of the core package's `field-types.json`: storage `json` and
  `"codec": "rich-text"` (§9 D1). The catalog's new entry attribute `codec` (the `field-types`
  kernel collection, the `field_type.codec` column, migration `0113`). The OpenAPI record
  attribute type follows.
- Settings seeds: `ui.portability.required-renderers`, `ui.layout.collapsed`,
  `records.rich-text.max-bytes`.
- Generated: `kn-shell/catalog/components.json`, `kn-shell/catalog/renderer-web.json`,
  `blocks/src/view-runtime/compiled.json`, and the TS types from the new schemas.

**Security paths (rule 10).** The build touches:
- `kn-core/crates/core-authz/` (route and slot rules);
- `kn-core/crates/documents-render/` (rich-text HTML);
- `kn-sdk-web/packages/blocks/src/module-route-button/` (`openExternal`);
- `kn-sdk-web/packages/sdk/src/http/` (a doc comment only).

Those PRs wait for Craig's review. Add the new `kn-core/crates/kn-rich-text/` to
`.github/security-paths.yaml` in the PR that creates it: its importer and `to_html` decide what
HTML a server surface emits.

Suggested PR order (each one is green alone):
1. Descriptor fields, manifests, `ui_portability.py`, Biome guards (R1–R5, R13–R17).
2. kn-core validator and its mirrors (R6–R12, security).
3. H4/H5/H6/H9 ports (R18–R24, R33–R34, security for the module route button).
4. Theme scale (R35–R36).
5. Rich text: crate, API, editor, then the migration release pair (R25–R32, security).

## 8. Docs to update

- `kn-sdk-web/CLAUDE.md`: the ports (UserPrefs, Theme, Files, openExternal), the `src/web/`
  folder and the guard.
- `kn-shell/CLAUDE.md`: `renderer-web.json` and the catalog check.
- `kn-core/docs/ui-routes.md`: setup code by `surface`, the renderer codes.
- `.claude/docs/ci.md`: `scripts/ui_portability.py` and its `affects.toml` entry.
- Specs: p2/05 D10 (superseded by C3 and C4), p2/23 → Not ported "Fonts and radii" (superseded
  by C6), p2/41 → Setup code (keyed on `surface`).
- Inventory: `shell.ui-portability` gets its tests and goes to `complete` when §6 is green. The
  extended-field-types row and the saved-views/favorites row get `planned:` lines.
- This status line.

## 9. As built (PR 5, rich text, 2026-11-27)

Corrections and design calls the build made; each is in the code and its tests.

- **D1. A codec, not a schema.** The entry schema subset of p2/05 has no `$ref` or `oneOf`, so it
  cannot say a recursive document. A catalog entry instead names a **codec** (`codec`, a closed
  enum in `core_catalogs::Codec`, today only `rich-text`), chosen by data as `x-kn-check` is. The
  codec coerces a write (HTML imported, a document made canonical), checks it (a refusal at its own
  pointer under the field), serves a stored value (canonical; a legacy string imported), gives its
  text (search, formula text, document text) and names its size setting. Only a `json` entry
  without `schema` or companions, and not computed, may name one; it is a storage attribute, so it
  never changes after create. No code branches on the `RICH_TEXT` key except documents' existing
  `richText` block check.
- **D2. Canonical form, two additions to R26:** adjacent links to the same `href` merge, and a link
  left without text drops. Text keeps its white space as written; only white-space-only content
  between blocks is dropped on import.
- **D3. Importer bounds.** It ports `html.ts`'s tokenizer exactly, with two changes applied to both
  implementations: at most 128 open elements (deeper ones are unwrapped), and the raw-text end tag
  is found case-insensitively. A list deeper than 4 splices its items into its parent; a quote
  flattens its blocks to paragraphs.
- **D4. Size limit.** `records.rich-text.max-bytes` is read through the write's tenant settings
  view (the pipeline's limit reader), with the seeded default when none is bound. A protected
  field's value is not measured.
- **D5. Q2's operator is `isnull`.** The query grammar spells null tests `isnull` (true or false);
  a codec field takes no other operator (`Operator::applies_to_field`).
- **D6. Documents.** `core-documents` maps the document onto the renderer's unchanged
  `render-values.v1` `richBlocks` with `kn-rich-text` (a legacy string is imported first, at most
  `documents.max-data-bytes` of it). The renderer keeps its input contract, so the vendored wasm is
  not rebuilt: a quote's paragraphs are paragraphs, `code` is plain text, and only `https:` and
  `mailto:` links keep their target. `html5ever` left `core-documents`.
- **D7. Migration.** The step `rich-text-ast` (`core_storage::codec_columns`) runs before
  `reconcile-collection-tables`, which would report a `text` column of a `json` field `FAILED`.
  Per tenant, in one `TenantTx`: a `jsonb` column `kn_codec_building` is added (DDL session), filled
  in batches of 500 by id from the codec, then the old column is dropped and the new one renamed.
  The closed DDL set gained **`DdlOp::RenameColumn`** (kn-db). A tenant commits whole, so a crash
  leaves it converted or untouched and a rerun skips converted tenants. A protected field's column
  (`bytea`) is not converted: its legacy values are imported on read and stored as documents on
  their next write, so release N+1 keeps the read path for sealed values until those are rewritten.
- **D8. No black-box case for a legacy value.** The API cannot store HTML in a `text` column, so
  "a value written before the migration reads as a document" is kn-core's
  `records_it::rich_text_migration::converts_each_tenant_in_its_tx` (it reads the legacy value
  through the record route before the step).
- **D9. CSV export.** kn-core has no record CSV export today (bulk results are job outcomes);
  `Codec::text` is the hook for one. List cells use the TS mirror's `toText`.
