# kn-sdk-web — agent guide

Shared rules: the root [`CLAUDE.md`](../CLAUDE.md) of kn-dev, the monorepo this directory lives
in (spec ops/monorepo). Read it first: git, CI and releases are there. This file adds what is
specific to `kn-sdk-web/`. Specs: kn-dev
`specs/p1/11-catalog-shell.md` (Catalog v0), `specs/p2/09-component-catalog.md` (descriptors and
the generated catalog), `specs/p2/10-sdk.md` (typed records and schema generation), and
`specs/p4/11-wasm-runtime.md` → Guest SDKs (`@kn/extension`).

**Security paths** (shared rule 10; the list is kn-dev's `.github/security-paths.yaml`):
`packages/sdk/src/http/**`, `packages/mfe-vite/**` and `packages/shell-api/**` (what a
first-party bundle loads and reaches, and the module packer, kn-dev spec p4/08 C19, p4/16), `packages/blocks/src/module-route-button/**` (the browser's host
check of a module route's redirect answer, kn-dev spec p4/12 C20, C30), `packages/ui-core/src/host/**`
(the web host that carries out the shared core's effects, kn-dev spec p2/46 R60), `packages/mcp-view/**`
(kn-mcp's view app: its `Host` decides which core effect reaches which MCP Apps host capability, kn-dev
spec p8/08 R11), every `package.json`
here, and the root `pnpm-lock.yaml`. A PR that touches one needs Craig's review and never
auto-merges. Never merge pending or failing checks.


## Package map

| Package | Owns |
|---|---|
| `packages/ui` (`@kn/ui`) | Tokens (`tokens.ts`, `styles/tokens.css`, `styles/theme.css`: the Tailwind 4 theme), Ledger's built-in maps (kn-dev spec ops/ui-ledger R1–R5: 17 `COLOR_TOKENS`, `info` optional in a stored theme (`OPTIONAL_TOKENS`); `CONTRAST_PAIRS` with the tone-on-tint pairs (`tint: 12`, judged by `pairBackground` over `mixColors`); the five `TONES`, drawn by `theme.css`'s `tone-<tone>` utilities: the tone's text on `color-mix(in srgb, tone 12%, surface)`, neutral `muted-fg` on `accent`; elevations `shadow-e1`–`e3`), the frame's rules (`styles/frame.css`, kn-dev spec p8/36 R1–R6: `.kn-frame` with its 232 px sidebar, 56 px rail or, below 1024 px, 56 px bar; `--kn-frame-top` is where a sticky part starts, `--kn-banner-height` the banners above), `applyTokens` (CSSOM, never a style element), theme mode (`theme.ts`: `kelta_theme_mode`, `data-theme`), density (`density.ts`: `DENSITIES`, `applyDensity`, `data-density` on `<html>`; `tokens.css` sizes controls and table rows per value, `compact` or no attribute keeps the `:root` sizes; spec p2/23; `DEFAULT_DENSITY` is `normal`, ui-ledger R20), the theme scale (`scale.ts`, kn-dev spec ops/ui-portability R35, R36: `ThemeScale`, `DEFAULT_SCALE` from kn-protocol's `ui/theme-scale-defaults.json` (a symlink), `FONT_STACKS` (platform stacks, no web font), `toScale` (the schema check), `scaleVariables`/`SCALE_VARIABLES`; `styles/tokens.css` holds the defaults, `tokens.test.ts` checks they match; `theme.ts`'s `applyThemeScale` sets a theme's), the chart palette (`chart.ts`, kn-dev spec p2/43 R34: `DEFAULT_CHART` from the same file's `chart`, `toChartPalette`, `chartVariables` `--kn-chart-1..8`, which `styles/theme.css` maps to the Tailwind colours `chart-N`; `theme.ts`'s `applyThemeChart`), `i18n.tsx` (`createTranslate`, `I18nProvider`, `useT`, `useLocale` (the provider's locale, for a block that formats with `Intl` itself); plurals by `Intl.PluralRules`) and `uiMessages`, the icon set (`Icon.tsx`, kn-dev spec p8/14 R6, R7: any name of kn-protocol `ui/icons/icon-set.json` (all of Lucide, its aliases, `flag:<code>`; the symlink `src/icon-set.json`); the chrome set (`CHROME_ICON_NAMES`, keyed by Lucide names: `house`, `bell`, `inbox`, `key-round`, `loader-circle`, `refresh-cw`) is static, every other name loads its own module on first use through `lucide-react/dynamicIconImports`, itself a lazy chunk, with a same-size `data-icon-loading` box meanwhile (`loadIcon`); `flag:<code>` is an `<img>` of kn-shell's `/ui/shell/flags/<code>.svg` (not `/flags/`, which a workspace slug could be); every drawn icon carries `data-icon`; `tone` (the five tones' text colors) and `size` (`sm`/`md`/`lg`); an unknown name → `DEFAULT_ICON`; `kn.icon` 1.1.0 is placeable in views, as is `kn.badge` 1.2.0, whose `icon` takes the dot's place, R11, R12), primitives (Radix wrappers: `Button`, `form.tsx`, `Checkbox`/`Switch`, `Select`, `Combobox`, `Dialog`/`AlertDialog`, `overlays.tsx`, `display.tsx`, `Table`, `Toast`, `ErrorMessage`), layout (`layout.tsx`) |
| `packages/formula` (`@kn/formula`) | Optional lazy native/WASM facade (spec p2/16): explicit environment and limits, opaque disposable handles, fixed bounded diagnostics; no React. See its README for exact artifact provenance and Node generation. |
| `packages/sdk` (`@kn/sdk`) | `src/http/`: the HTTP client (JSON:API 1.1 only, spec p2/40: `application/vnd.api+json` both ways, no `PUT`; destination rule, timeouts, retries, ETag, the error type and `classifyError`), and `moduleRoute.ts`, the client's one call outside `/api/` (kn-dev spec p4/14 C15: `client.moduleRoute({method, path, query, headers, body, signal, maxBodyBytes})` to `/{slug}/modules/<moduleId>` and below only, refused before `fetch` otherwise; only `content-type`, `accept`, `idempotency-key`; any status returned as answered, a `401` included: no refresh after an answer, no resend, no retry, never `session.unauthorized()`; refreshes first only a JWT already past `exp`; no session or a failed refresh is `session-ended`, an event stream `unsupported`, a body past the limit `too-large`, an identity body shorter or longer than its `Content-Length` `network`; a query name's brackets sent as written, p4/16 G1); `client.download(path, {accept, query, signal})` (kn-dev spec p6/12 C30), the one read whose `2xx` body is a file: one exact media type asked for (no wildcard, parameter or JSON:API: a `TypeError` before `fetch`) and required of the answer (`INVALID_RESPONSE` otherwise), answering `{status, blob, fileName, requestId}` with `fileName` from `Content-Disposition` (`disposition.ts`'s `fileNameOf`: `filename*` first, separators and control characters dropped); every other rule a read's; `context.tsx` (`ApiProvider`, `useApi`), `jsonapi.ts` (document types; `fieldValue`, `recordWrite`, `resourceBody`: references are relationships only), `resources.ts` (`fetchMe`, `fetchCollectionDefinition`, the `setting-values` writes, `revertRecord`), `query.ts` (the `filter`/`sort`/`page` builders, spec p1/08 grammar), `pages.ts` (`fetchAllPages`; `fetchAllByKey`, keyset paging for a whole list that may change meanwhile), `hooks.ts` (React Query hooks and their `queryOptions` builders; keys from `recordKeys`, all starting `['kn', slug]`); `search.ts` (kn-dev spec p2/32: `search` over `GET /api/_search`, `fetchSearchIndexes`, `startSearchReindex`, `fetchSearchReindex`, `isReindexFinished`; no copy of the server's minimum query length, a failure is an `ApiError`, never an empty result); `bundle.ts` (kn-dev spec p2/36: `readBundle` reads a `*.kn-bundle.tgz` into a `config-plans` request's `files` and `bundle` with the bundle limits, regular files only and the closed manifest; `packBundle` packs a sealed export and seed records; `tar` is the deterministic ustar kn-protocol's vectors fix, copied as `bundle.vectors.json`); the contract types are `@kn/protocol` (kn-protocol `packages/protocol`, a workspace dependency, kn-dev spec ops/monorepo D6); `src/schemas/` holds symlinks to the kn-protocol schemas and vectors the package reads |
| `packages/blocks` (`@kn/blocks`) | `BlocksProvider` (`context.tsx`: navigation, permissions, record actions, fallbacks; `RouteLink`), `RecordList` (the code-only `extraColumns`: a host's columns, each `{key, label, cell(record)}`, after the field columns and before the actions, test ids `header-<key>` and `cell-<key>-<row>`, kn-dev spec p2/33 R32; the plain list only: saved views and list modes are the shared core's, drawn by `list/RecordListNode.tsx` (kn-dev spec p8/34 R10, which deleted the React views list), with the applied-filter chips and the density picker, and, with `selectable` (kn-dev spec p8/26, `kn.record-list` 1.12.0; the route list passes it, kn-shell `pages/blocks.tsx`), the selection of `list/Selection.tsx`: a table that is a `role="grid"` with `aria-multiselectable`, a header checkbox (checked, mixed or unchecked: `@kn/ui` `Checkbox` draws `indeterminate` as a bar) and a row checkbox named `rowLabel` + the row's title (`select-page`, `select-row-<i>`), rows with `aria-selected` and `data-row-key`; `useSelectionGrid` is only key mapping (Space toggles, Shift+Space or Shift+Arrow send `selectRange` from the last toggled row, Arrow moves between the boxes, Ctrl/Cmd+A sends `selectPage {on: true}`, Escape `clearSelection`); then the labelled bar region (`bulk-bar`, `barAction`), a polite live region (`selection-announce`), the one confirmation (`bulkConfirm`: `confirmBulk`, Check first is `{dryRun: true}`, `cancelBulk`), the job panel in the bar's place (`bulkJob`, a progressbar, the failed rows by title, `cancelJob`, `moreFailures`, `downloadResults`, `retryFailed`, `runForReal`, `dismissJob`) and the toolbar's Export menu (`export {scope, format}`, present without `selectable`); a `files.save` of `/api/<collection>/_export` or `/api/bulk-jobs/<id>/results` is saved by kn-shell's `saveApiFile` through `client.download`, after `@kn/ui-core`'s `saveAllowed` has checked the path, `accept` and `query`; `list/` holds URL state `state.ts` (`LIST_PARAMS`, the query names a list owns), criteria `query.ts` (`aggregatePairs`), the fixed filters' route and user tokens `fixed.ts`; kn-protocol `ui/conformance/query/list.json` runs on them through the symlink `list/conformance`, `list/query-vectors.test.ts`, kn-dev spec p2/46 R47, `KN_WRITE_QUERY_VECTORS=1` rewrites it, the shared `RecordTable` and `Pagination`), `FilterBuilder` (over the one filter editor, `filter/`, kn-dev spec p8/45), `ColumnChooser`, `ListModePicker`, `RecordDetail`, `RecordForm` (the code-only `startValues`, a create's values from the page's URL, which kn-shell reads, and `returnTo`, the record a create goes back to after its save, kn-dev spec p8/23 R12; kn-dev spec p8/13: a field's `applicableWhen` follows the live values through `clientRules.ts` `notApplying`, the rules of kn-ui-core's `record_form::not_applying`; a field that does not apply is not drawn or checked, is left out of a create, and on an edit is sent as `null` with the `blocks.form.notApplicable` notice; kn-dev spec p2/19 R14: the code-only `onDirtyChange` reports the dirty state, `false` before a saved form moves on and on unmount), the record page blocks (spec p2/34: `RecordSection`, `RecordField`, `RecordControl`, `RecordHeader`, `RelatedList` (with kn-dev spec p8/15's line grid, `related-list/LineGrid.tsx`: a model with a write member, nested rows or totals is drawn as a WAI-ARIA grid, a treegrid when rows nest; arrows, Enter or F2 to open a cell (`editCell`), Escape twice to cancel the row, Enter on the last editable cell or leaving the row saves (`saveRow`); an open row's cells are `CoreFieldControl` with a hidden label; a row menu (Add under, Move up, Move down, Delete) and a drag handle send the model's events; the totals are a `tfoot` row; a plain list stays a table), `ActionButton`, `RecordPageProvider`, `record-page.tsx` for their contexts (a record block publishes its record and reload to the page, `current`/`publish`, which kn-shell's approval events and dialogs follow; kn-dev spec ops/ui-ledger R23's default record page is the core's, kn-ui-core `record_view.rs`: the `recordPage` open target and `CoreRuntime.defaultRecordView`), `FieldValue`, `FieldControl`, `IconPicker` (`kn.icon-picker`, code only, `icon-picker/`, kn-dev spec p8/14 R13: the control `JsonSchemaForm` draws, lazily, for every string marked `x-kn-icon`; it loads `icon-set.json` (a symlink) on first open, `search.ts` ranks names, aliases and tags (flags by code and the country's name from `Intl.DisplayNames` in `useLocale`'s locale), `grid.ts` the WAI-ARIA grid's roving focus (arrows, Home/End, Ctrl+Home/End), at most 96 matches drawn; Clear; the 12 recent picks in the own setting `ui.icons.recent` (an array, newest first) through `own-setting.ts`; never in a facade's static closure, kn-shell's B5), `icon-names.ts` (`isIconName` over kn-protocol's generated `icon-names.json`, a symlink: the view check and descriptor tests read it, never the end-user entry), `FormulaEditor` (`formula/`: controlled metadata editor, authoritative checks, explicit lazy preview), `FieldDisplayEditor` (kn-dev spec p8/14 R27, `kn.field-display-editor` with no placement, so setup code reaches it and the catalog describes it; the root export is `field-display/LazyFieldDisplayEditor.tsx`, a lazy chunk, so the editor stays out of kn-shell's end-user graph: a field's `display`, kn-protocol `field-display.v1`, for a given field type; `field-display/model.ts` holds R18's kinds per type (`formatKindsFor`; AUTO_NUMBER takes none, a FORMULA the number kinds only when it returns NUMBER), the members each kind shows, `fitDisplay` (what a changed type no longer takes is dropped), `displayProblem` (a rule needs a `when` and an icon or a tone; a format member `valueFormatProblem` refuses) and three stored sample values per type; the Display section is the format's kind and members (the currency codes from `Intl.supportedValuesOf`, the simple units of the symlink `units.json` by their `Intl` long names), the icon picker, `valueIcon: flag` for STRING and the picklists, alignment and at most 10 rules (`FormulaEditor` with BOOLEAN fixed, a tone, an icon), and a live preview of the samples through `formatValue` in `useLocale`'s locale, a currency with no code taking the setting `formats.currency.default`; kn-shell's field dialog and its `core.fields.display` draw it), `AddCountriesButton` (`picklist/countries.tsx`, R28, `kn.add-countries-button` with no placement: fills a picklist's values `{value: <CODE>, label: <name>, icon: flag:<code>}` from kn-protocol `ui/countries.json`, the symlink `picklist/countries.json`, read on the first click as a chunk of its own; `withCountries` merges by value, the values already there keep their place, label and icon), `ThemeTokens` (`kn.theme-tokens`, spec p2/23: controlled theme colors per token and mode, contrast readout per `CONTRAST_PAIRS` pair, a preview scoped to its own element through `applyTokens`, a warning for a logo outside `imageOrigins`; calls no API), `ConfirmDialog`, `RecordConflictDialog`, `SearchBox`, `Tree` (`kn.tree`, kn-dev spec p2/42; `tree/`: the pure row model `model.ts` (no React, no DOM: visible rows, checkbox state, keys, type-ahead, the row window; kn-protocol `ui/conformance/tree/` through the symlink `tree/conformance`), `levels.ts` (a `ui-hierarchies` row's levels), `load.ts` (one level of one parent per read in sparse fieldsets of the readable fields, child counts by `_aggregate`, server search with `ancestorsOf` paths and `filter[id][in]` parents; a `403` level is empty), `cache.ts` (which loaded lists a realtime change touches, R23), `preferences.ts` (the user setting `ui.tree.state` through `/api/me/setting-values`, never browser storage), `useTreeData.ts` (the lists, expansion, search, paging and the optimistic reparent `PATCH`); virtualized rows of 32 px, the WAI-ARIA tree pattern; the selection goes to view state entries, `onSelect`, `hidden`, `selectableLevels`, `selected` and `levels` are code only; the view registry loads it lazily), `TreeSelect` (`kn.tree-select`, code only: the control `FieldControl` gives a `hierarchical` lookup, lazily; the value's path by `ancestorsOf`, a `Tree` picker over the field's one recursive level that hides the edited record and its subtree), `ModuleRouteButton` (`kn.module-route-button`, kn-dev spec p4/12 C20, `module-route-button/`: calls a module route listed in `BlocksProvider`'s `moduleRoutes` through the client's `moduleRoute` and navigates only to an `https` URL on a host the route declares, `redirect.ts`; a security path), the view inputs `TextInput`, `ChoiceInput` and `RecordInput` (`kn.text-input`, `kn.choice-input`, `kn.record-input`, kn-dev spec p6/06 C17: view-only nodes that draw the core's model of the state entry their `state` prop names and send `change {value}`; the core writes the entry; `RecordInput` sends `search {text}` and draws the core's options, and `@kn/ui`'s `Combobox` keeps its 300 ms debounce), the generic parts of kn-dev spec p4/16 (G2, G6–G9): `DataTable` (`kn.data-table`, `data-table/`: draws the core's model of the source its `x-kn-source` prop names: rows, cells formatted by the core, Load more as `loadMore`, one confirm per table; the row actions `navigate` and `moduleRoute` run in the core; a `moduleRoute` with `save: true` is the core's `files.save` effect, which the host downloads and saves (kn-shell's `CoreRuntimeProvider`), so no file byte enters the core; `format.ts` keeps the exported cell formatters), `IntervalTree` (`kn.interval-tree`: draws the core's laid-out rows and ticks, sends `selectRow {key}`), `UploadButton` (`kn.upload-button`, `upload-button/`: `pick` starts the core's upload: `files.pick` with the host's hash, the create, the presigned `upload` effect of kn-protocol `presigned-upload.v1`, the completion; `UploadPickContext` hands the files the block's own hidden input chose to the host's `pickFiles`; a security path), `SignatureInput` (`kn.signature-input`, `signature/`, kn-dev spec p2/45 R12–R19: draws the core's model, a `role="img"` pad; only the stroke in progress is the block's, a finished one goes to the core as `stroke {points, width, height}`; Sign is the core's chain: `ink.render`, kn-files' create, `upload`, the completion, the field `PATCH`; the stroke model is the core's `models/signature.rs`; the view registry loads it lazily), `HtmlDocument` (`kn.html-document`, `html-document/frame.ts`: the empty sandbox, the srcdoc CSP, parked remote images; a security path), `PropertyList` (`kn.property-list`); the dashboard blocks of kn-dev spec p2/43: `Chart` (`kn.chart`, `chart/`: the series, ticks and summary are the core's model; `layout.ts` `chartGeometry` turns the model and a measured size into pixels, one `path` per line or area series; `Chart.tsx` the inline-SVG renderer with the figure, the data table, the legend (`toggleSeries`), the keyboard cursor and drill-through as `select {key}`, which the core writes to `selectState`; no chart library, `descriptors.test.ts` checks `package.json`), `Stat` (`kn.stat`: the value and the delta are the core's model), `DateRangeInput` (`kn.date-range-input`, `date-range/`: `model.ts` `resolveRange` and the presets of `presets.json`, a symlink to kn-protocol `ui/date-range-presets.json`; `zone.ts` the zone arithmetic; `init.ts` the descriptor's `stateInit: date-range` entries; in a view the core runs `stateInit` and the block draws its model, sending `choose`, `applyCustom` and `refresh`); the layout and display blocks of kn-dev spec p2/44, view-only nodes over the core's models: `layout/` (`Tabs.tsx` `kn.tabs` and `kn.tab`: manual activation, `select {key}`, a `NativeSelect` past five tabs at compact; `Accordion.tsx` `kn.accordion` and `kn.accordion-item`, `toggle`; `Card.tsx` `kn.card` (one link, the title; `open`); `Alert.tsx` `kn.alert` (role and tone icon from the model, `dismiss`); `size-class.ts` `sizeClass(width)` (600 / 840, kn-protocol `ui/conformance/size-class/` through the symlink `layout/conformance`), `useSizeClass.ts` (the container's width by `ResizeObserver`; unmeasured is `expanded`), `keys.ts` `rovingIndex` (arrows, Home, End, mirrored in RTL)), `stage-path/StagePath.tsx` (`kn.stage-path`: `choose`, `move`, an optional `ConfirmDialog`; at compact the step count and a step list toggle), `timeline/Timeline.tsx` (`kn.timeline`: days of entries and `more`; for `activity: true`, lazily `ActivityTimeline.tsx`, which draws the core's activity model and sends its events, kn-dev spec p8/25 R20), `record-composer/RecordComposer.tsx` (`kn.record-composer`: the core's one-line composer, type buttons, fields, submit and attach, spec p8/25 R23; the gates, writes and upload are the core's), `inbox/Inbox.tsx` (`kn.inbox` 1.0.0, kn-dev spec p8/27 R30: the core's rows, `open {key}`, `more`, `markAll`; an unread row is bold with a dot and read as `unreadLabel`; `hidden` draws nothing), `record-links/RecordLinks.tsx` (`kn.recent-items` and `kn.favorites`, spec p8/27 R5: real links, `open {key}`; they replace kn-shell's React blocks; `kn.recent-items` and `kn.favorites` are drawn by the view app, `kn.inbox` is excluded), `kn.record-list` 1.13.0's `limit` (`LimitedList` in `list/RecordListNode.tsx`: no toolbar or pager, a View all link, nothing when `hidden`), `shell-api` `MenuRegion` `bar`, `progress/Progress.tsx` (`kn.progress`, `progressbar` or `meter`); `org-usage/OrgNodeUsage.tsx` (`kn.org-node-usage`, kn-dev spec p9/13 R10–R12: a node's or its children's usage per meter from the core's model; the health badge maps the served level to a tone and `blocks.orgUsage.health.<level>`, computing nothing; `compact` is the badge alone; `page {number}` and `open` links). With no model (the builder's canvas) tabs and accordion draw every child. A slot's `accepts` and `x-kn-design` reach `compiled.json`; `@kn/ui`'s code-only primitives are `TabList` (`kn.tab-list`) and `Surface` (`kn.surface`), the value inputs of kn-dev spec p2/45: `ToggleInput`, `SliderInput`, `TagInput` and `ScanInput` (`kn.toggle-input`, `kn.slider-input`, `kn.tag-input`, `kn.scan-input`; `toggle/`, `slider/`, `tags/`, `scan/`, `value-input/shared.tsx` for the invalid, read-only and live-region parts; each over a state entry or, inside a `kn.record-form`, a field; the models, the slider's snapping and 300 ms pause, the tags' options and the scan's pattern are the core's, the renderers send events; the web `Scanner` is `@kn/ui-core`'s `host/scanner.ts`), `format/value.ts` (`formatValue`, the one value formatter, also `kn.data-table`'s); the composites of kn-dev spec p2/45: `Wizard` and `WizardStep` (`kn.wizard` 2.0.0, `wizard/`: the core keeps the step and runs the checks; the renderer moves focus to the step heading, announces it and holds Enter), `SplitView` (`kn.split-view`, `split-view/`: the WAI-ARIA window splitter sends `divider {key}` and `resize {percent}`; at compact a selection pushes a history entry so the browser's Back sends `back`), `Dashboard` and `DashboardTile` (`dashboard/`: the grid placements per size class are the core's model); `testing/moduleCalls.ts`, `blocksMessages`; `fields.ts` (`RENDERERS`, visible and editable fields, display value, control value conversion, companions and client checks), `hooks.ts` (renderer, formatter and companions from `field-types`, reference labels), `html.ts` (the inert HTML tokenizer), `richText.ts` (the TS mirror of kn-core's `kn-rich-text`: `rich-text.v1` types, `hrefIsValid`, `canonicalize`, `importHtml`, `toText`, `documentOf`; kn-dev spec ops/ui-portability R25–R32, tested on the shared vectors), `RichTextView.tsx` (a document as React elements), `src/web/` (the web host's implementations of what shared logic must not touch, kn-dev spec ops/ui-portability R17: `host.ts`, `clientHttp(client, onRead?)`, the core's `http` over the client, showing each `2xx` `GET` to `onRead` (kn-dev spec p2/46 R17); `files.ts`, `webFiles`, the `Files` port over `<input type="file">`, `createObjectURL` and `<a download>`; `focus.ts`, `focusControl`, a control found under a ref'd root, and `focusNode`, the web host's `focus` effect, which has React draw the output's patches first: until then a refused form's controls are disabled and a section around the field may be hidden, kn-dev spec p2/46 R51), the host ports (spec ops/ui-portability R18–R23, R33): `files.ts` (`Files`: `pick`, `save`, optional `capture` and `share`; `overLimit`, `captureKind`, `NO_FILES`), `prefs.ts` (`UserPrefs` over the user setting `ui.layout.collapsed`, newest 500 kept; `useUserPrefs`), `own-setting.ts` (the read-modify-write of an own setting both `prefs.ts` and `list/settings.ts` use), and `BlocksNavigation.openExternal` (required), `RichTextEditor.tsx` (the lazy Lexical `rich_text` control: document to and from Lexical nodes, HTML paste through `importHtml`), `map.ts` (the `ui.map.*` static map URL); `src/testing/` (not exported): an in-memory record API over the real client (`fakeServer.ts`; its client has no session, so `client.moduleRoute` refuses every call: `module-route-button/coreModules.ts` is a test-only `http` that sends module calls through `clientHttp` over a recording `moduleRoute`), fixtures, `FakeBlocks` for stories and `renderBlock` for tests, and `coreView.tsx` (`renderCoreView`: a view through the committed WASM, the real `CoreView`, `clientHttp` over the fake server's client and a fake socket that grants every watch; it passes no `locale`, so the core's texts are the fixture locale's). The render fixtures run on the Rust core and the WASM (`@kn/ui-core`'s `conformance.test.ts`); the TS stand-in core of p2/46 §7 PR 1 is gone. Record blocks (`RecordList`, `RecordDetail`, `RecordForm`, the record page blocks, `Tree`, `FavoriteToggle`, `ModuleRouteButton`, `HtmlDocument`, `PropertyList`) are both: a standalone block for kn-shell's route pages and a `…Node` the view registry draws from the core's model (`CoreFieldControl.tsx` is a form control from the core's control model; `list/RecordListNode.tsx`, `list/ModelBodies.tsx` the list's bodies from its model). The view-only blocks (`Chart`, `Stat`, `DataTable`, `IntervalTree`, `UploadButton`, `SignatureInput`, `MenuTree`, the view inputs, `DateRangeInput`, the p2/45 value inputs and composites) exist only as nodes, exported under their old names Kn-dev spec p8/23: `DataActions.tsx` draws the core's data-defined record action items (`{key, label, tone, busy, icon?, disabled?: {reason}, link?}`; `kn.record-header` 1.3.0's `actions`, `kn.record-detail`'s `menu` and `primaryActions`) as header buttons and More-menu entries, with no per-action code: a `link` is followed through `RouteLink` (a `create-related` link carries its `values` query), any other press sends `action {key}`, which the core runs (confirmation and toasts are the shell's generic `confirm` and `toast` effects); a code-registered action (key and label only) still opens the host's `recordActions` dialog. The `kn.record-detail` node draws its `footer` slot (the composer and timeline, p8/25 R25) below the sections and tabs. `RecordActivity.tsx` and `activity.ts` remain only for hosts with no core timeline (the code `RecordDetail` and the collapsed Activity panel of a view that places none); they do not show notes, tasks or files. It asks a source only when the caller holds the system permission its operation is gated by: `activity-gates.json` is generated from kn-protocol's `generated/agent-surface.json` by `scripts/activity-gates.ts` (`--check` is the freshness guard, `activity.test.ts`), never a list kept by hand; a source that fails for another reason is named (`blocks.activity.sourceFailed`) with its own Retry and the other sources' entries stay. |
| `packages/blocks/src/view-runtime/` (`@kn/blocks/view-runtime`) | The web renderer of the shared core's render tree (spec p2/29, kn-dev spec p2/46 R16, R26–R30). The core (`@kn/ui-core`) reads, admits, watches and re-admits the view and owns state, sources, bindings, visibility, dialogs and actions. `runtime.ts`: `CoreRuntimeContext` and `ChildNodeContext` on their own, so the shell's entry (which mounts the runtime) and `kn.record-detail` (which draws its child nodes through the view's `NodeView`, given by `ChildNodeContext`) never import `CoreView.tsx` and its registry: kn-shell's end-user budget B5 counts what they reach. `CoreView.tsx`: `CoreView` opens a session on the `CoreRuntime` of `CoreRuntimeContext` (`{view}`, `{route}`, `{component}` or `{definition}` targets; options `area`, `preview`, `sizeClass`), draws the root's states (`ViewLoading`, `ViewNotFound`, `ViewError` in `states.tsx`; `RootFailure` for a host's own fallback; a development build also names the view and the code in the console) and hands its `TreeStore` to `onStore`; `NodeView` draws one node of the store through the registry, read per node with `useSyncExternalStore` (`useNode`), so a patch redraws only the nodes it names; a render fault stays at its node (`view-node-<id>-error`), a node's pending, error and unsupported states and an action's failure notice (Retry is `$retry`, Cancel `$dismiss`) are drawn here. `registry.tsx`: `createViewRegistry()`, one Node component per compiled key taking `ViewComponentProps<Model>` (`testId`, resolved `props`, `model`, drawn `slots`, `a11y`, `busy`, `dispatch`); `registry.test.tsx` fails when the registry and `compiled.json` disagree. `drafts.tsx`: the host's draft port for setup blocks (`ViewDraftContext`, `useNodeDraft`, `memoryDrafts`; kn-dev spec p2/41 → Drafts; the core keeps no draft). `upgrade.ts` previews a component upgrade (`upgrade.test.ts`). `formula.ts` is the shared `@kn/formula` loader `clientRules.ts` uses. A view's checks are core-views', on the server and in the shared core: the web holds none of its own (an editor asks `POST /api/ui-view-validations`). The `module-route` source (kn-dev spec p4/16 G1), the `aggregate` source, the `metric` source (kn-dev spec p8/09 R18: the request and the bucket labels are the core's), state writes, `stateInit` and the adapters `flow` and `module` are the core's (p2/46 R19, R45). `compiled.json` is generated by `pnpm run catalog` and exported as `@kn/blocks/view-runtime/compiled.json`: kn-shell hands it to the core as part of the catalog. The same command writes `messages.json`, `uiMessages` and `blocksMessages` merged, which kn-apple bundles by symlink (kn-dev spec p8/02 R36): a new message reaches the native app with `pnpm run catalog` `CoreView`'s `onQuery` is a list route page's address (p8/34 R2, R3): the runtime's `routeQuery` effect is handed to it, and a changed `target.query` is sent to the open session. A node's `visibleWhen` (kn-dev spec p8/24) is evaluated by the core alone: `check.ts` only mirrors its structure (a non-empty string on a component node inside a record block that names its collection) and no renderer reads it. |
| `packages/shell-api` (`@kn/shell-api`) | The first-party shell API a UI bundle of the shell reaches (kn-dev spec p2/09a; moved from kn-shell). Not a module contract: module code UI is retired (kn-dev spec p4/16 C16), so no call registers code (`src/index.test.ts › the root exports no registerComponent`). The root (`index.ts`): `useWorkspace`, `usePermissions`, `useRouteTable`, `useNavigation`, `useCollections`, `mayOpen`, `byOrderThenName` and the route and collection types; a record action's types are `@kn/blocks`' (`RecordAction`, `RecordActionProps`). `@kn/shell-api/setup` (`setup.tsx`) holds the first-party members: `ShellApiProvider`, `useIssuer`, `useLocalStorage`, `useMessages`, `useRegionItems`, the chrome parts, `SetupHost`/`SetupOutlet` and `ViewBlocks` (the shell's key resolution for a view a first-party bundle mounts, such as the view builder's preview). Both entries are on the shared list. `api.ts` is the one context the root and `setup` read (internal) |
| `packages/mfe-vite` (`@kn/mfe-vite`) | The Vite plugins of the shell's first-party bundles (kn-dev spec p2/09a; moved from kn-shell, spec p4/08 C19): `knMfe` (a first-party bundle and its `ui-manifest.json`), `knShellHost` (the shell's facades, import map, CSP hash include and bundle map) and `shared.ts`'s `SHARED_SPECIFIERS`, the first-party shared list kn-shell's build reads; `pack.ts`'s `packModule` and the bin `kn-module-pack` (`pack-cli.ts`; spec p4/08 C22: `kn-module.json` with the package digest and the RFC 8785 package document). A source with a `ui/` directory or a manifest `ui` member is refused with `UI_CODE_RETIRED`, core's `uiCodeRetired` words (kn-dev spec p4/16 C2 (f), `test/pack.test.ts › refuses a ui directory`); there is no module UI build. `test/vectors/` is a symlink to kn-protocol's `modules/` (byte for byte, never formatted: `test/pack.test.ts` packs each one). Build-time only; peer `vite`. A consumer's `vite.config.ts` loads it through Node, which strips no TypeScript under `node_modules`, so `exports` gives `types` → `src/` and `default` → the committed `node/*.js` (not `dist/`, which `.gitignore` drops): after a change under `src/`, run `node scripts/mfe-vite-node.ts --write` (`scripts/mfe-vite-node.test.ts` fails on a stale `node/`) |
| `packages/ui-core` (`@kn/ui-core`) | The shared UI core on the web (kn-dev spec p2/46 R4, R11): `wasm/` is the committed build of kn-dev `kn-ui-core-wasm` (`kn_ui_core_wasm.js`, `_bg.wasm`, the `.d.ts` files, `manifest.json` with the source commit, the toolchain and the sizes; rebuild per `kn-ui-core/CLAUDE.md`, never by hand, biome ignores it). `src/index.ts` `loadUiCore(catalog, manifest, context, bytes?)`; `src/types.ts` the input, output and effect types (re-exported from `@kn/protocol`, generated from the schemas); `src/driver.ts` `createDriver` (one `AbortController` per effect, timers on `setTimeout`, every answer back as JSON); `src/host/` (**security path**: the `Host` port and `execute`, which re-checks a request path and an external URL before any `fetch` or `window.open`; `ink.ts` the `Ink` port of kn-dev spec p2/45 R3: an `ink.render` drawn on a detached canvas to a PNG that joins the file table, answered as a handle with its size and SHA-256, never its bytes; `scanner.ts`, the web's `Scanner` port of kn-dev spec p2/45 R1: `webScan`, a WAI-ARIA camera dialog over `BarcodeDetector` and `getUserMedia`, and `scannerAvailable`, which kn-shell reads to offer `scanner`). `src/runtime.ts` `CoreRuntime` (one workspace's core: the driver, one `TreeStore` per open session; `open(target, options)` (`OpenTarget`: `view`, `route`, `component`, `definition` or `recordPage`), `event`, `close`, `resize`, `send(input)`, `onInert`, `dispose`, and `defaultRecordView(definition, body)`, the core's pure default record page); `src/store.ts` `TreeStore` (the tree patches update, a subscription per node and `subscribeAll`; `NodeRecord`); `src/locale.ts` `intlLocale` (the host `Locale` on `Intl`). `conformance.test.ts` replays kn-protocol `ui/conformance/render/` (symlink `src/render-conformance`) on the WASM. kn-shell's `views/CoreRuntimeProvider.tsx` loads it once per signed-in workspace; `@kn/blocks/view-runtime`'s `CoreView` draws its sessions |
| `packages/mcp-view` (`@kn/mcp-view`, private, never in the mirror) | kn-mcp's view app (kn-dev spec p8/08): one HTML document an MCP Apps host draws in its sandbox. `src/main.tsx`, `app.tsx` (boots on `show_view`'s, `show_record`'s or `show_report`'s result, contract version 1 to 4 (4 is a report, kn-dev spec p11/03 R7: `targetOf` opens `{reportPage: {given}}`, with no `view_open`; the caption of one the assistant wrote is "A draft by your assistant, not saved"): the caption by `origin` (kn-dev spec p8/10 R19; `draft`, kn-dev spec p8/17 R21: "A draft drawn by your agent, not saved"), the title, `CoreView` of the `{definition}` target in a read-only session (`readOnly: true`, R14), the inert toast with a workspace link (R15; a draft's says its buttons work once it is saved, with no link), the error state; `ViewBlocks` gives the record blocks a `BlocksProvider` whose navigation opens the workspace (`opensOutside`) and an `@kn/sdk` client over `relayFetch`, so their own reads go through `view_request` too, R17), the first open's reads (kn-dev spec p8/37 R19a, R19b): `openReads` in `host.ts` sends `view_open` while the core compiles, `RelayGate.prime` gives each answer to the one equal read, and every other read, every later open and a failed or late `view_open` goes through `view_request`; `bridge.ts` (the host's postMessage JSON-RPC: `ui/initialize`, `ui/notifications/tool-result`, `tools/call`; nothing else is sent), `host.ts` (**security path**: the `Host` of `@kn/ui-core`: `http` becomes `view_request`, a non-`GET` is answered `403` locally, but for `COMPUTATIONS` (kn-dev spec p11/03 R8: `POST /api/report-previews` and `/api/report-runs`, exact path, no query, a closed list of members), the tool errors map to answers and failures, no upload, no storage; p8/10 R18's `navigate` builds `workspaceUrl` of a listed route and sends `ui/open-link` when the host offers `openLinks`; `relayFetch`; kn-dev spec p8/21's `RelayGate`, the one gate of a View every relay passes: at most `limits.maxRelaysInFlight`, FIFO, identical pending `GET`s joined, a hold after `429`/`503`; `app.tsx` opens again only on a `materialKey` change, one start at a time), `manifest.ts` (an admin-written page's routes only (`viewRoutes`), client setting defaults, the result's permissions), `catalog.ts` and `excluded.ts` (the runtime catalog minus the blocks that write, upload, scan, locate, map or navigate; `kn.record-detail` and `kn.record-list` are kept, their writes off in the read-only session, kn-dev spec p8/10 R16, p8/17 R18; `kn.report-page` and `kn.pivot` for `show_report`, p11/03 R6), `registry.tsx` (the kept blocks only; the build points `@kn/blocks`' registry at it), `no-rich-text-editor.tsx` (kn-dev spec p8/10: the build resolves `@kn/blocks`' `RichTextEditor.tsx` to it, since a read-only session never mounts the editor; no Lexical in the View). `scripts/build.ts` writes `built/view.html` (every script and style inline, the WASM as base64 of its raw DEFLATE, which `main.tsx` inflates with `DecompressionStream`; the DEFLATE, the icon sheet's too, is fflate's, pure JS, so any host builds CI's bytes, where `node:zlib`'s differ between macOS and Linux; the core gets the merged message catalog in the view's manifest), `built/catalog.json`, `built/manifest.json` and kn-protocol `ui/mcp-view/catalog.json`; `--check` rebuilds in memory and fails on a diff or over R7's budget (5 MiB raw, 2 MiB brotli). `src/view.css` imports Tailwind with `source(none)` and lists its `@source` directories, so the build never scans its own `built/view.html` and is reproducible from source (`build.test.ts`). `built/` is committed and biome ignores it; kn-mcp embeds it through the link `kn-mcp/crates/kn-mcp/view-app`. CI: the `MCP view app` job, after `UI core WASM` (from that run's WASM when it differs from the committed one). After a change to what it bundles, `pnpm --filter @kn/mcp-view build` writes CI's bytes; after a UI core change, `kn-ui-core/scripts/write-built.sh` writes the WASM and then this (kn-ui-core/CLAUDE.md → The WASM rebuild) |
| `packages/extension` (`@kn/extension`) | The JavaScript guest SDK of the wasm runtime (kn-dev spec p4/11 → Guest SDKs; contract: kn-protocol `wit/README.md` → JavaScript). `src/index.ts` and `types.ts` are what a bundle imports, with no dependency: the types of the JavaScript binding (`Write`, `Problem`, `SaveVerdict`, `DeleteVerdict`, the global `kn`, `ReadErrorName`), `defineExtension` (the three exports, a default for each one not written) and `isReadError`. `@kn/extension/testing` (`testing.ts`, Node only): `bundle` and `checkBundle` (`bundle.ts`: rolldown at a pinned version, no minifying, no path in the output, then the engine's `compile`; a kept `import` or no export is a `BundleFailure`), `runBundle`, `compileBundle`, `completeWrite`, `ReadError` (`run.ts`: one export in a fresh engine instance, stub `log` and `records`, the protocol constants on problems), `ENGINE` and `loadEngine` (`engine.ts`: the vendored `engine/kn-js-engine.wasm` checked against its pinned `sha256`, transpiled in memory with `@bytecodealliance/jco-transpile`, WASI from `preview2-shim` with no environment and no directory). The bin `kn-extension` (`cli.ts`): `bundle <entry> --out <file.js>` and `test <bundle.js> [--write] [--records] [--entry]`. A development aid, not the sandbox: under jco there is no fuel, no memory cap, no frozen clock and no NaN canonicalization, so no test runs the stub's `loop`, `bomb` or `deep`. `engine/SOURCE.md` names the kn-sdk-rust tag and says how to take a new engine (the one kn-core vendors). `stub/stub.ts` is the conformance stub; `stub/stub.js` and `stub.js.sha256` are its committed build, which kn-protocol's vectors, kn-core's tests and kn-dev's fixtures vendor: `node scripts/extension-stub.ts --write` after a change to it, the bundler pin or `defineExtension`. `node/` is `src/` as committed JavaScript, like `@kn/mfe-vite`'s: `node scripts/extension-node.ts --write` after a change under `src/` (`scripts/extension-node.test.ts` fails on a stale `node/` or stub). Tests are in `test/` (`// @vitest-environment node`), fixtures in `test/fixtures/`. Not a security path: a bundle runs only inside the platform's sandbox |
| `packages/{ui,blocks}/src/descriptors/` | One `component.v1` descriptor per exported component (spec p2/09: props as JSON Schema in the props dialect, events, slots, test ids, a11y, placements, version), typed `ComponentDescriptor`, collected in `index.ts` (`DESCRIPTORS`), exported as `@kn/ui/descriptors` / `@kn/blocks/descriptors`. Runtime code never imports them (Biome `noRestrictedImports`) |
| `packages/{ui,blocks}/catalog.json` | Generated by `pnpm run catalog`: the package's descriptors sorted by `key`, canonical pretty form; committed, shipped (`files`, export `./catalog.json`); kn-shell merges both into its `catalog/components.json` |
| `scripts/` | `catalog.ts` (generate, `--check`), `catalog-versions.ts` (K8 released baseline plus committed first-parent introduction/transition checks for unreleased entries; `contractChanges`, `breakingChanges` and `k8Verdict` pass kn-protocol's `component-compat-vectors.json`, a symlink in `packages/sdk/src/schemas/`, spec p4/08 C17), `release-check.mjs` (spec p4/08 C23, p4/16 C16; kn-dev's `.github/workflows/sdk-web-release-check.yml` on each `sdk-web/v*` tag: the two SDK packages' versions equal the tag, `@kn/mfe-vite`'s `node/` is fresh and loads, `@kn/shell-api` has its two entries, and a scratch module installs `pnpm pack` tarballs of the packages, packs its package with `kn-module-pack` and sees a `ui/` directory refused; the module author's guide is `docs/authoring/module-views.md`), `package-node.ts` (a package's committed `node/` from its `src/`; `mfe-vite-node.ts` and `extension-node.ts` call it), `extension-stub.ts` (the conformance stub's committed bundle), `check-harness.ts` (K7: no descriptor in a built chunk), `descriptor-checks.ts` + `descriptor-suite.tsx` (K1–K4, K6, run by each package's `descriptors.test.ts`) |
| `harness/` | The story harness: every `*.stories.tsx` under the shell CSP with the Trusted Types `default` policy (`harness/trustedTypes.ts`, equal to kn-shell's `src/boot/trustedTypes.ts`: the style list and the no-script `srcdoc` rule, kn-dev spec p6/06 C16; `harness/trustedTypes.test.ts` runs the same cases as kn-shell's) |
| `tests/browser/` | Playwright over the built harness: CSP and Trusted Types, axe, visual baselines, no descriptor in a chunk (`harness.spec.ts`) |
| `.ladle/` | Ladle config; `DescriptorDoc.tsx`, the reference panel under each story: the descriptors its file names in `meta.components` |

Packages ship TypeScript source (`exports` → `src/index.ts`); the consumer's Vite compiles them.
Inside kn-dev, kn-shell depends on them as `workspace:*`, so it builds against this source in the
same commit. A module repo outside kn-dev (from Phase 4, for `@kn/shell-api` and `@kn/mfe-vite`
too) installs them as pnpm git dependencies at a release tag of the mirror
(`git+ssh://…/kn-sdk-web.git#vX.Y.Z&path:/packages/ui`). `@kn/blocks` sees `@kn/ui` and
`@kn/sdk` as peers (dev: `workspace:*`).

## Typed SDK generation (Phase 2 slice 10, foundation)

- `@kn/sdk` exports `ResourceObject`, relationship identifiers, `CollectionTypes` and generated
  core record/create/update types. `@kn/sdk/codegen` exports the pure `generateTypes` function.
  Supply `{name, schema, schemaHash}` inputs; the generator does no I/O. Known core schema IDs
  are omitted; a newer core contract requires an SDK upgrade. Attribute requiredness controls
  outer nullability; array items retain their schema's nulls (including enum/unknown JSON/protocol
  projections). Read-only collections generate
  `never` writes. Descriptions and enum values are untrusted input and must stay escaped.
- The protocol types, the generated type-name table and the core config schemas are kn-protocol's,
  read in place (`@kn/protocol`; symlinks in `packages/sdk/src/schemas/`, kn-dev spec ops/monorepo
  D6). After a kn-protocol change run `node scripts/sdk-core-types.ts` and
  `node scripts/mfe-vite-node.ts --write`; the core freshness test regenerates those types. Keep their generated formatting: the Biome override disables only
  formatting/import organization; lint and TypeScript still check the output.
- `ResourceObject<T,A,R>` retains optional resource `meta` through the generated
  `RecordResource['meta']` contract, including `formulaErrors` and generated diagnostics.
  Bundled/generated/custom records, sparse selections and included resources share this type;
  it is distinct from document paging metadata and does not make metadata writable.
- `ref(type, id)`, `includedIndex(document)` and `related(document, resource, name)`
  resolve relationship linkage within a document without fetching. The index is nested by type
  then ID; missing/null or incomplete linkage resolves to undefined. To-many linkage preserves
  order, including an empty array. New typed `ResourceDocument`/`CollectionDocument` types
  describe records and collection pages; existing aliases stay during consumer migration.
- `query<C>(options)` writes typed JSON:API filters, sorting, sparse fieldsets, pagination,
  relationship includes and implementation parameters. Invalid comma-bearing `in` values,
  duplicate/empty sorting, non-positive paging and reserved parameters fail before fetch.
- `parseBaseUrl(url)` splits a secure workspace URL into `{origin, slug}`, refusing extra
  segments, userinfo, query/fragment and path normalization. The CLI uses this same parser.
- HTTP slice-10 rules: success bodies must have `data` or `meta` and no `errors`; error
  objects are read only for JSON:API media types. Origins require HTTPS except documented
  loopback hosts. Links require a path-absolute workspace API path or same-origin absolute URL.
  `tokenSession(token, onUnauthorized?)` provides a fixed PAT without refresh/retry. Error-object
  members derive from the `@kn/protocol` type; query/header caller defects are classified
  separately from access and field errors.
- `schemasFromApi(client)` reads every collection-definitions page with only name/schema/hash
  fields; `schemasFromDir(dir)` reads `*.schema.json` by `x-kn-type`. Directory hashes follow
  core's canonical vectors, preserving numeric source tokens and sorting keys by code point.
- From the kn-dev root: `pnpm --filter @kn/sdk types -- --schemas <dir> --out <file>` or
  `--base-url https://host/slug --out <file>` (PAT from `KN_TOKEN`, or `--token-env NAME`).
  `--check` never writes output and exits 1 for stale/missing types. Exit 2 is invalid usage
  or a missing token, checked before any request. Node 24 runs erasable TypeScript; publication
  uses built JS/kn-cli, since Node does not strip TypeScript under node_modules.
- `records(client, name)` exposes typed list/get/create/update/delete, page iteration and
  keyset reads for generated and unknown collections. Sparse fieldsets narrow attributes and
  relationships; writes control data.type/id and wrap linkage. Pass If-Match for conditional
  writes and confirmDestructive for destructive deletes. Pages follow checked links, capped at
  MAX_PAGES. Keyset reads support identity `id` as well as unique attribute keys.
- The core `@kn/sdk` entry has no React or Node runtime dependency. Import context/hooks from
  `@kn/sdk/react`; React and TanStack Query are optional peers. `useCollectionDefinition` replaces
  `useCollectionSchema`. Blocks use this same React entry so providers share one context.
- React record hooks use `records()` with structured `CollectionQuery` inputs and generated
  read/create/update types. Sparse reads have separate cache entries; mutations invalidate
  record variants and list prefixes. Reads forward React Query cancellation to the HTTP client.
  Record results retain status, Location and request ID alongside document/data/ETag.
- UI route/category record types come from generated core types, not handwritten protocol aliases.
  `AdminSettingValue` and its envelopes explicitly describe multi-scope admin setting APIs;
  tenant-only `SettingValuesRecord` stays generated from the collection schema. Manifest wire
  attribute projections are generated by protocol, preserving null optional fields.
- This is a source-only foundation, not completion of slice 10. Shell source-pin integration
  and integrated acceptance remain. Larger coherent milestones may be tagged/released after
  their integration tests pass (Craig’s updated 2026-11-03 instruction).

## Idioms

- `@kn/blocks` declares `@kn/formula` as a peer for the Phase 2 formula-editor
  integration. The source-exported editor needs its types during consumer builds, so this UI
  dependency is explicit; the pure `@kn/sdk` entry remains independent. Keep formula
  initialization behind the editor's explicit lazy boundary; package
  wiring must not fetch WASM or add React to the pure formula/SDK entries. The workspace dev
  dependency uses the same engine package, not a second implementation. This dependency
  wiring now supports the exported `FormulaEditor`; its parent owns metadata saving. See the blocks README for sample and computed-dependency preview contracts.

- Ledger (`kn-dev/specs/ops/ui-ledger.md`, superseding ui-refresh's values): a cool neutral canvas, blue actions and five status tones; underline tabs with counts (`TabList`'s `count`; a record tab's from `kn.record-section` 1.2.0's bindable `count`), 22 px tone badges with a dot, tables with `accent` row lines and `data-numeric` cells (tabular, right-aligned), labels 12 px `muted-fg` above values. The record header (`kn.record-header` 1.2.0) draws `statusField`'s badge beside the `h1` (`PageHeader`'s code-only `badge`), `highlightFields` as a labelled strip and `actions` (the first primary); the list (`kn.record-list` 1.10.0) adds filter chips and a density control through `BlocksProvider`'s optional `density` port (ui-ledger R22–R25). Keep appearance in primitives so module and block consumers inherit it. What a field value shows (tone badges, a check, a date's age, a JSON object's rows, an email's copy button, `numeric`) is the core's `display` (`kn-ui-core` `display.rs`); `@kn/blocks`' `ValueParts.tsx` draws it for both `DisplayValue` and `FieldValue`, and kn-apple's `DisplayParts` reads the same members. A badge's `icon` (a picklist value's, kn-dev spec p8/14 R11) takes the dot's place, and a free `color` is the dot only when there is none; a display's or the record header model's `icon` (the collection's, R10) is drawn decorative before the text (`iconOf`, `LeadingIcon`). kn-shell builds against this source (`workspace:*`), so a change shows in its next build.

- Strings in catalog JSX are message keys (`useT()`); Biome's `noJsxLiterals` refuses raw text
  in `packages/{ui,blocks}/src/**/*.tsx` (stories and tests excepted).
- **Shared logic is host-free** (kn-dev spec ops/ui-portability R16): the root `biome.json`'s
  `noRestrictedGlobals` refuses `window`, `document`, `localStorage`, `sessionStorage`,
  `MutationObserver`, `location`, `globalThis` and `self` in every `packages/blocks/src/**/*.ts`
  and all of `packages/blocks/src/view-runtime/**` (tests, `testing/` and `src/web/` exempt).
  A web-only implementation of a port goes in `src/web/` or kn-shell; a React `.tsx` block is the
  web renderer and may use the DOM, never to decide data. `scripts/guards.test.ts` proves the
  config on fixture files.
- **Hosts give ports** (spec ops/ui-portability R18–R24, R33, R34): `BlocksProvider` requires
  `files` (the web passes `webFiles`, a test `NO_FILES` or a fake) and `navigation.openExternal`
  (`{url, newTab, replace?}`; no block assigns `window.location`). A block names a destination
  only as `{route, params}`, plus a page `query` when a core link carries one (`RouteLink`'s
  `query`: it joins the `href` and goes to `navigate` as `options.query`; kn-dev spec p2/34 R9's
  "show all" filter, `list/state.ts` `referenceQuery`). A section's collapse goes through `useUserPrefs()`, never
  `localStorage`. A failed save focuses the first invalid field through a ref. `@kn/ui`'s theme is
  `resolveTheme` (pure) handed to a `Theme` host (`webTheme(root)` on the web, with
  `storageThemeCache` as its `ThemeCache`).
- **Device ports through the core** (kn-dev spec p2/45 R2): `@kn/ui-core`'s `Host.locate`
  answers the core's `location.locate` effect (`geolocationLocate(navigator.geolocation)` on the
  web, 10 s at most; no `locate` answers `unavailable`), offered only with the context
  capability `location`. `host/` is a security path.
- **`kn.image` and `kn.map`** (p2/45): `blocks/src/image/Image.tsx` and the lazy
  `blocks/src/map/Map.tsx` draw the core's models (`kn-ui-core` `models/image.rs`,
  `models/map.rs`): positioned `img` tiles and SVG markers, no map library; the map reports its
  size (`viewport`), drags and arrows (`pan`) and zooms as events; `kn-map-list` is always in the
  DOM. Copy: `blocks.image.*`, `blocks.map.*`; the core's `kn.map.*`.
- **Descriptors carry `surface` and `renderers`** (spec ops/ui-portability R1, R2): a placed
  descriptor writes `surface: 'runtime'` and `renderers: ['web']` (a native renderer is claimed
  only with its manifest, R14); a code-only one neither. Changing `surface` or removing a renderer
  is a major version, adding one a minor (K8, R5).
- Colors, radii and fonts come from tokens (`bg-bg`, `text-fg`, `bg-primary`, …). The Biome
  plugin `biome/no-hex-colors.grit` refuses a hex color there.
- Every component takes `testId`; data blocks derive their parts' ids from the documented
  defaults (spec p1/11 → Catalog v0). No per-instance overrides.
- No component inserts a `<script>`, evaluates code, assigns `innerHTML`, or loads from another
  origin. A new Radix/library HTML sink must be added to the Trusted Types list here and in
  kn-shell `src/boot/trustedTypes.ts` in the same change.
- **Every exported component has a descriptor** (spec p2/09, K1): `src/descriptors/<kebab name>.ts`,
  key `kn.<kebab export name>`, listed in `src/descriptors/index.ts`. Props are the JSON-able
  props only (callbacks are `events`, React nodes `slots`, `testId` is `testIds`); a code-only
  prop (a data source, a port) goes in the package test's `codeOnly` with its reason. Change a
  descriptor's contract (`propsSchema`, `events`, `slots`, `placements`, `testIds`) and raise its
  `version` (a removal, a newly required prop or a narrowed type or enum: the major); then
  `pnpm run catalog` and commit both `catalog.json` files.
- Each component: a Ladle story per state it has (default, empty, loading, error, disabled), a
  Vitest + Testing Library test. A story file names its components in `meta.components`; the
  keyboard behavior and ARIA pattern live once, in the descriptor's `a11y` (K6: no `meta.a11y`, no
  "Keyboard:" notes in stories), and Ladle shows them under the story. The browser checks run every story under the CSP and axe. A story export
  must not shadow a global (`Error`, `Set`): Biome refuses it.
- Data blocks are tested and storied over `src/testing/fakeServer.ts` (the real `createApiClient`
  on a fake `fetch`), not msw: assert on `server.requests` (method, path, query, `If-Match`, body).
  It answers in spec p2/40's shapes (`415`, `409` `TYPE_CONFLICT`, references as relationships,
  `meta.page`, links with the slug); build fixture records with `fixtures.ts`' `resource()`.
  A record's `ETag` is its `updatedAt` as unpadded base64url (kn-protocol `records.yaml`,
  `etagOf` in `@kn/sdk`): assert with `etagOfFixture(records, id)`. It also serves `list-views`,
  `_aggregate` and the caller's `/api/me/setting-values` (spec p2/28).
- A story under the harness CSP (`img-src 'self' data:`) loads no image from another origin: an
  `https://` image there is a CSP console error, which fails the browser run.
- Blocks render their own `h1` (`PageHeader`): the collection's name, the record's display value,
  "New …" / "Edit …". The shell adds none on these pages.
- `messages.test.ts` in `ui` and `blocks` fails when a `t('…')` key has no message.
- `JsonSchemaForm` draws `kn.icon-picker` for a string marked `x-kn-icon` (kn-dev spec p8/14 R13), lazily,
  so the menu, route, category, hierarchy, collection and picklist editors get it with no code. The
  catalogs keep `x-kn-icon` in `compiled.json` (`scripts/catalog.ts` `VALIDATION_KEYWORDS`), so the
  view check refuses an unknown name. Code draws icons by their Lucide names: `refresh-cw`, not
  `refresh`; `key-round`, not `key`; `loader-circle`, not `loader` (those are other drawings now).
  A descriptor's catalog `icon` is a set name (`descriptors.test.ts › every descriptor icon is a set
  name`, kn-dev spec p8/14 C2).
- Value formats (kn-dev spec p8/14 R14–R16, R23–R26, C4). `descriptors/format-prop.ts`'s
  `VALUE_FORMAT` equals kn-protocol `schemas/ui/value-format.v1` annotations aside (kn-protocol
  `scripts/metric-contract.test.mjs`) and is marked `x-kn-value-format`: `view-runtime/values.ts`
  (`valueFormatProblem`, kept in `compiled.json`) refuses a member that does not fit the kind, `minDigits`
  above `digits`, a unit not of its kind (a duration's `ms s min h`, else `units.json`, a symlink of
  kn-protocol `ui/units.json`), a date's `time` form and a `unit` format with no unit, at the member,
  as kn-core `core_views::value_format` does. `FIELD_DISPLAY` is `kn.record-field`'s `display` prop
  (`field-display.v1`); `kn.data-table`'s column `format` is the enum or a value format (`anyOf`).
  `format/value.ts` and `@kn/ui-core`'s `locale.ts` (`intlLocale`, the host's `Locale::format`) draw
  every member: `minDigits`, compact `notation` (with no `digits`, the locale's compact rounding),
  `grouping`, `signDisplay`, `currencyDisplay`, `accounting` (Intl `currencySign`), the kind `unit`
  (`unitDisplay` short by default) and `dateForm`; a percent's `scale: points` is divided by 100 by
  the caller (the core, or `formatValue`), never by the host. Vectors: kn-protocol
  `ui/conformance/format/specs.json` (`locale.test.ts`) and `value.json` (`format/value.test.ts`).
- The core's display object (`$defs/display`) draws through `list/DisplayValue.tsx` (`ModelValue`, the
  list, table and related cells): `icon` before the text (decorative, `data-icon`), `tone` as `Badge`'s
  tone badge with the text and the icon in the dot's place (`data-tone`), and a picklist's badges take
  the tone. `FieldValue` given the core's `display` draws it and formats nothing; without one, the
  code-only blocks that have no core model yet still use its own formatters. `CoreFieldControl`
  draws the control model's `affix {start, end}` beside the input (`field-<name>-affix-start|end`);
  the typed text is sent as typed.
- `JsonSchemaForm` (kn-dev spec p8/43): a unique list whose items have an `enum` is checkboxes; an
  `x-kn-ref` by key is a picker of display names that stores the key (`schema-form/references.ts`),
  limited by `credentialTypes`, and a text box that says so when the caller may not read the target;
  an emptied required list is `[]`, an emptied optional one is left out; a stored value the `enum`
  lacks stays offered. A member with no schema is JSON text; while it does not parse,
  `onUnparsed(pointer, true)` tells the host, which must not send. `keptMembers(value, schema)`
  keeps what another schema also has. Labels are each member's `title`, in `x-kn-order`.
- `RecordForm`'s code-only `newTitle` heads a create form; `FormulaEditor` marks its expression
  required only with `required`.
- `JsonSchemaForm` widgets `field-names` (string array of field names) and `field-map` (object keyed by
  field name, one control per field type) list the fields of the `collection` prop, or of the plain
  string sibling an `x-kn-collection-from` names; with no collection they are JSON text (spec p3/13 C10).
- `JsonSchemaForm` widgets `template-key` (a select of the tenant's `message-templates` keys, each
  labelled with the name of the variant the default locale chooses, plus a "New template" link to
  `core.config.new` in a new tab; read again on window focus) and `template-variables` (one field per
  variable of that variant of the key its `x-kn-template-from` sibling names, so a host's
  `renderField` wraps each; a dynamic or absent key, a key without such a variant or unreadable
  templates leave JSON text) (kn-dev spec p3/10 C15). `templates.ts` chooses the variant as kn-notify
  does for a send without a locale: `users.locale.default` (read from `GET /api/admin/settings`), its
  language, then `notify.templates.default-locale`.

- Approvals in the app (kn-dev spec p3/12): `approvalState(record)` reads `meta.approval` (a
  hand-written type until kn-protocol's `records.yaml` serves it; then follow the generated
  `RecordResource['meta']`); `RecordDetail` honours `pending.locked`. A core-drawn
  detail shows the approval strip (`record-approval`, `-step`, `-asked`, `-comment`, `-action`; kn-dev spec p8/36
  R31–R33): the core's model has its text and its actions, whose buttons open the host's own record actions, and
  those keys leave the menu. The standalone block keeps `record-approval-badge`. `RecordList` fills `{"$user": "id"}` fixed values from `BlocksProvider`'s
  `userId` and `{"$user": "orgNode"}` from its `orgNodeId` (kn-dev spec p9/13 R5; none: empty, no read), takes relationship ids in `rowParams`, and holds its collection on
  `BlocksProvider`'s `realtime` wherever it renders. Timeline rows may title entries with
  `titleMessage`/`titleVariant` and add `detailField` (`entryTitle`, `@kn/ui`'s `useMessages`).
- The view adapters are the core's (kn-dev spec p2/46 R19; kn-ui-core `controller.rs`), not the
  web's: `flow.launch` reads the flow, confirms through the host's `confirm` effect and launches;
  `module` (kn-dev spec p6/06 C15) calls a direct action `<moduleId>.<key>` with
  `POST /api/module-action-calls` (input `collection` + `id` form `record`, one alone refuses the
  run; the rest are `parameters`; a fresh `idempotencyKey` each run); `outcome: error` shows
  `module.<moduleId>.errors.<name>` else `blocks.view.moduleError`; `404` is
  `VIEW_ADAPTER_UNAVAILABLE`, else `VIEW_ACTION_FAILED`. `CoreView` only draws the node's
  `failure`.
- The view runtime never imports a descriptor or a catalog. `compiled.json` carries the
  validation keywords of each `view`-placed component, under `props`, so no `propsSchema` or
  description reaches a chunk (K7, B9). A new `view` component needs its descriptor placement, an
  implementation in `registry.tsx` and `pnpm run catalog`; `view-runtime/registry.test.ts` fails
  when the table and the registry disagree.
- `view` placement changes are contract changes: raise the descriptor's `version` (K8).

## Docs

`.claude/docs/`: [`architecture.md`](.claude/docs/architecture.md) (the layers and who owns
what), [`testing.md`](.claude/docs/testing.md) (unit, story and browser checks),
[`playbooks.md`](.claude/docs/playbooks.md) (add a primitive or a renderer, refresh the protocol
types, release).

## Commands

`/verify` runs everything. Node 24 and pnpm 10 come from the kn-dev root (`.node-version`,
`packageManager`; `corepack enable`). There is one pnpm workspace and one `pnpm-lock.yaml`, at the
root: install there. The `pnpm run` lines run in `kn-sdk-web/`, or from the root as
`pnpm --filter kn-sdk-web run <script>`.

```bash
pnpm install --frozen-lockfile   # at the kn-dev root
pnpm run test            # Vitest (jsdom) with coverage
pnpm run typecheck       # tsc --noEmit, one config for the workspace
pnpm run catalog         # regenerate packages/{ui,blocks}/catalog.json from the descriptors
pnpm run catalog:versions  # K8: component versions against the latest sdk-web/v* tag
pnpm exec biome check --write .   # the root biome.json
pnpm ladle               # the docs: every story, http://localhost:61000
pnpm run harness         # the story harness in dev (no CSP); `?story=<id>`
scripts/browser.sh       # browser checks in the pinned Playwright image
node scripts/sdk-core-types.ts   # the SDK's core records after a kn-protocol config type change
node scripts/extension-node.ts --write   # @kn/extension's node/ after a change under its src/
node scripts/extension-stub.ts --write   # then its stub/stub.js and stub.js.sha256
```

## Releases

kn-shell needs no release: it builds against this source. A release is only for consumers outside
kn-dev (spec ops/monorepo D9, D13). Run kn-dev's `sdk-release.yml` with `sdk: web` on main: the
first run opens the version PR (every package's `version` and their first-party peer ranges); after
it merges, the second run exports the mirror (`scripts/monorepo/export.sh kn-sdk-web`), tags kn-dev
`sdk-web/v<version>`, and pushes the mirror commit and tag `v<version>` to `kelta-io/kn-sdk-web`,
with `workspace:` ranges rewritten to exact versions. Never move a tag. Preserve independent
component descriptor versions unless their contracts change. The tag's `catalog.json` files are
K8's baseline for the next release.

## Density

13px working text; the built-in density is `normal` (40px rows, kn-dev spec ops/ui-ledger R20), set as `data-density` by the shell; `compact` (32px, the `:root` look without the attribute) and `comfortable` (48px) stay user choices (spec p2/23). CSS dimension tokens in @kn/ui own density; coarse-pointer devices receive larger controls. Preserve labels, visible focus, keyboard access and metadata-driven navigation.

## Node SDK candidates (Phase 2)

`pnpm run build:sdk-node` builds a local, private package under `build/sdk-node`, without tags,
publishing or a release. It bundles core/React/codegen/CLI entry points as ESM and emits real
TypeScript declarations; React and TanStack stay external optional peers. Build staging is
separate from the last successful candidate. `PROVENANCE.json` records the source commit and
whether source inputs are dirty. Final candidate validation must use clean, pinned source.

`npm pack ./build/sdk-node` makes an installable candidate. The installed-package regression
runs Node 24 against a real local HTTP server with neither React peer present, blocks Node
built-ins in the core import graph, compiles a strict NodeNext consumer without DOM globals,
and exercises the installed `kn-sdk-types` binary and no-write check mode. This is package
validation, not the integrated Phase 2 gate. Git/Vite source consumers keep the existing exports.

The separate `node-candidate.yml` workflow and its cross-repo artifact are gone (spec
ops/monorepo D9). The gate builds the installed-package probe's Node SDK from its own kn-dev
checkout (`gate.yml` → The Node SDK's build dependencies). No npm publication, Git tag or release
is created.

Unreleased component version changes still require the appropriate semver bump. K8 preserves
released-entry checks against the latest tag; a release-absent entry must have a real committed
first-parent introduction at1.0.0 and every later public transition must satisfy the same rules.
In the mirror, a `mirror: kn-dev@<sha>` commit squashes kn-dev's history since the release, which
kn-dev's own run walked: its unreleased entries are the walk's starting point, not introductions
(an entry raised to 1.1.0 before its first release passes there too).
Shallow checkout history is fetched explicitly or verification fails, never guessed empty.

## Drawers (kn-dev spec p8/28)

- `kn.drawer` 1.0.0 (`@kn/blocks` `Drawer`, `src/drawer/Drawer.tsx`, descriptor `descriptors/drawer.ts`): props `title`, `size` (`sm|md|lg`), `openState`; slots `children`, `footer`. The core owns whether it is open and projects it with `dialog {presentation: "drawer", size}`; `view-runtime/CoreView.tsx` `DialogNode` draws that as `@kn/ui`'s `Dialog` with `presentation="drawer"` (a side panel from the inline end; with `sheet`, at the viewport's compact size class (`web/viewport.ts`), a full-height sheet with its own title bar whose downward swipe closes it). One Radix dialog, no new dependency: focus moves in and is trapped, `aria-modal`, named by the title; closing returns focus to the opener, or to the page `h1` when nothing had focus (a deep link). The close button, Escape and an outside click send `$close`; Radix's layering sends Escape to a menu or picker first. `DrawerCloseContext` (`view-runtime/runtime.ts`) gives a `kn.record-form` its `cancel {close: true}` button (`$close` on the drawer's node). Test `drawer/Drawer.test.tsx`.
- URL and Back: the host handles the `routeQuery` effect's `history` (`ui-core/src/host`, a security path; `Host.routeQuery(session, query, history?)`, `RouteHistory`). The core sends `history` only for a drawer (`push` on open, `pop` on close, `replace` when one replaces another) and `query` holds only `panel` and `panelValue`; a list's write has none. `CoreView`'s `onQuery(query, history)` hands it to the page; kn-shell's `router/address.ts` executes it. Test `host.test.ts`. The MCP view app has no address: only state and actions open a drawer.
- The drawer's publish rules (`VIEW_DRAWER_NESTED`, `VIEW_DRAWER_STATE_AND_ACTION`) are kn-core's `core-views`.
- After a change to the core, `kn-ui-core/scripts/write-built.sh` rebuilds the WASM, and `packages/mcp-view` (`node scripts/build.ts`) the view bundle.

## Drag to schedule (kn-dev spec p8/31)

- The board and calendar (`list/ModelBodies.tsx`) and `kn.interval-tree` 1.3.0 with `move` (`interval-tree/Timeline.tsx`) draw the core's lanes, places, `movable` and `busy`. Their only move logic maps a pointer to `to`: `{lane}` (board), `{day}` (calendar), `{lane?, at?}` (timeline; `at` is where the bar's left edge lands, left out under half a snap or 8 px; `lane` left out when unchanged). Every drag has a menu path ("Move…", and the board's "Move to").
- `move/useDrag.tsx` is the one gesture: pointer events (no HTML5 drag), a mouse after 5 px, a touch after a 400 ms press so a swipe scrolls, the release's `click` swallowed, `Escape` cancels. No drag at the block's compact size class. A non-passive `touchmove` listener, registered before any touch, holds the scroll only while a drag is active.
- `move/Move.tsx` holds the shared parts: `MoveFrame` (the lifecycle note, `lanesTruncated`, the `aria-live="assertive"` refusal, the Undo bar in a `status` region, the dialog over `CoreFieldControl`, focus back on `[data-move-trigger]`) and `MoveMenu` (44×44).
- `move` is checked by core-views' `interval_tree`; field types are the server's. A read-only session has no `movable` item, so the MCP view app draws no menu or drag.

## Record pager (kn-dev spec p8/30)

- `kn.record-pager` 1.0.0 (`@kn/blocks` `src/record-pager/RecordPager.tsx`, descriptor `descriptors/record-pager.ts`): one prop `selectionState`; publish needs exactly one `kn.record-list` writing that entry (`VIEW_PAGER_LIST`). Model `render-models/kn.record-pager.v1`; events `next`, `previous`.
- It listens for the model's keys on the enclosing `kn.split-view` (else itself), never while typing or with a modifier; a button at an end is `aria-disabled` so it keeps focus; the step is said in a `status` region.
- `SplitView.tsx` keeps its history entry while the detail is `unsaved` so the core can ask, drops it when the pane leaves the detail another way, and focuses the row last chosen (`data-record-key`) after Back.

## Related record and the peek (kn-dev spec p8/29)

- `kn.related-record` 1.0.0 (`@kn/blocks` `RelatedRecord`, `src/related-record/RelatedRecord.tsx`, descriptor `descriptors/related-record.ts`): props `field`, `fields` (max 6), `title`, `variant` (`card|chip`); no slots or events. A record block: core-views gives it `VIEW_COMPONENT_PLACEMENT` outside a `kn.record-detail`; the `field` and `fields` checks need the collection's facts and are the server's (corpus `serverOnly`). The core reads the target as the caller and builds `render-models/kn.related-record.v1`; the block draws `peek` (`PeekCard`: title, display value with icon, rows, Open; skeleton for `loading`, the unavailable and empty displays as the core gives them) as a card, or as a chip (`peek.value` as a link) with the popover.
- The peek (`related-record/Peek.tsx` `PeekAnchor`) also wraps a reference value of a record detail's field list and of `kn.record-field` (`RecordField.tsx` `ValueWithPeek`, when the field model has `peek`). It owns the timing and focus the core does not (R12, R13): hover opens after 400 ms (not for touch), focus at once, it holds while the pointer or focus is on the chip or the card, closes 150 ms after both leave, one is open at a time (module-level `activePeek`), `Escape` closes it from a `window` capture listener so a drawer's own Escape never sees the key, focus stays where it is. Tab from the chip moves into the card (it is portaled to the end of the document) and Shift+Tab returns. The card is a non-modal `dialog` named by the display value, the chip's link carries `aria-describedby` while it is open. `peek {field}` is sent on open only while `peek.status` is `loading`, and `peekClose {field}` only after one; a card needs no event.
- `@kn/ui` `Popover` gained `anchor` (the trigger only anchors: no toggle, no focus moves), `label`, `contentProps` and `contentRef` for this; all four are code-only on `kn.popover`. The MCP view app draws the same block (`packages/mcp-view/src/registry.tsx`): a peek there is one relayed `GET`. Tests: `related-record/RelatedRecord.test.tsx` (fake timers), `related-record/FieldPeek.test.tsx`, `mcp-view` `host.test.ts › a peek sends only GET` (needs the rebuilt WASM).

## Split list, plain stats, bars and the form summary (kn-dev spec p8/36)

- `kn.record-list`'s fifth mode `split` (`src/list/ModelBodies.tsx`, test ids `split-list`, `split-row-<i>`,
  `split-row-badge-<i>`): the core composes the split view, the pager and the record; the block draws two-line
  rows. `kn.list-mode-picker` 1.1.0 offers it after Table. `kn.record-pager` 1.1.0 draws **Open full page**
  when its model has a full-page link.
- `kn.stat` 1.5.0: `variant` (`tile|plain`), `caption`, and `route`/`params` that make the label the one link
  (`LabelLink`, the only part that needs a `BlocksProvider`). Plain stats in a `kn.grid` are separated by
  `styles/frame.css`, never at the start or end of a line.
- `kn.chart` 1.4.0 (kn-dev spec p11/04 R26–R32): `stacked: "percent"`, `kind: "share"` and `"scatter"`, `reference`,
  `drill`. The plot's geometry is the WASM's `chartGeometry` (`src/chart/`; `kn-ui-core/crates/kn-chart`): there is no
  layout code here, and a story or test without a runtime takes it from `StoryCore`. Patterns (`Patterns.tsx`, drawn
  from `chart.patterns` of `theme-scale-defaults.json`) show in forced colors and in print only. 1.3.0 added
  `orientation: horizontal` (`HorizontalBars.tsx`, HTML, `kind: bar` only) and `xOrder`.
- `kn.text` 1.0.0 (`src/text/Text.tsx`): a `rich-text.v1` document, no data in it.
- `kn.record-form` 1.7.0: `summaryFields` and the slot `rail` draw a side column (`form-rail`) at expanded, under
  the fields below it. The card is `form-summary-card`, a field `form-summary-<field>`, the grids' totals
  `form-summary-totals` (`form-summary` is the error summary). Save and Cancel are a sticky bar
  (`frame.css`), and a control's `scroll-margin` keeps it clear, so the bar never covers the focused input. Both props work in views only: the standalone
  `RecordForm` has no summary.

## Reports (kn-dev spec p11/02)

- `kn.report-page` 1.2.0 (`src/report/ReportPage.tsx`, its dialogs, Share and drill drawer in `ReportDialogs.tsx`)
  and `kn.pivot` 1.0.0 (`src/report/Pivot.tsx`): both draw a core model only, with no standalone form. `kn.pivot`
  is a `role="grid"` with a roving tab stop (arrows, Home, End; Enter opens the drill), or an outline with every value at compact;
  a shade never carries a meaning alone, since the figure stays in the cell. Both are allowed only in a report's
  layout or page (core-views `REPORT_NODES`); the MCP view app draws both for `show_report` (kn-dev
  spec p11/03 R6).
- Any block that reads a dataset may carry `node.report` (`lines`, `stopped`): `CoreView.tsx` draws both
  (`view-node-<id>-line`, `-stopped`) in the block's place, not the block.
- Copy link is the renderer's: the address with no parameter.
- `kn.record-list` 1.16.0: `servedColumns`, a `reference` filter and `emptyState`; filter, option and
  `columnLayout` labels take a message.
- Kn-dev spec p11/03 (1.1.0's `draft` prop, and `kn.report-ask` 1.0.0 for the library, which kn-mcp's view app
  excludes): `src/report/ReportAsk.tsx` (the question: Enter sends, Shift+Enter is a new line), `ReportDraft.tsx`
  (the conversation beside the report, above it at compact; Change moves the focus to the input) and
  `ReportSummary.tsx` (the summary with its label, and What changed in the drill drawer: `aria-hidden` bars over a
  table with the same figures). Model text is drawn as text, never as markup. New words are announced once.
- Tests and stories draw the core's recorded fixtures (`src/testing/reportFixture.ts`, through the symlink
  `src/report/conformance`); `ReportPage.core.test.tsx` runs the committed WASM.
- Kn-dev spec p11/05: 1.2.0's **Download** menu draws the model's `download` (an item may be disabled with its reason);
  the core owns the file's life and the web host saves it (`files.save` of `/api/report-files/{id}/content`, `API_FILES`).
  The browser's own Print opens a dismissible line that names Download; it is not printed.

## Reports in other places (kn-dev spec p11/07)

- `kn.report`, `kn.record-reports` and `kn.home-reports` 1.0.0 (`src/report/{Report,RecordReports,HomeReports}.tsx`) draw a core
  model and give its `target` to `NearReport.tsx`, which opens a session of its own once the place is 300 px from the screen.
  `EmbeddedReport.tsx` holds `CoreView` and is the only part that does: a static import of it would put the view registry
  into the package's root. The page inside is `kn.report-page` with `embed`: no head, no menu, no announcement.
- None of the three may stand in a report's own layout (core-views), and kn-mcp's view app excludes them.
- A record's tabs follow the model: what it lists after History stays after it.
- `kn.record-list` 1.17.0 draws "Report on this list" when the model has `report`. The host's `buildReport` (kn-shell
  `views/ReportFromList.tsx`) says what is left out, then keeps the report among the tab's drafts (`report-builder/handover.ts`);
  the builder takes it up once, at `?from=list`, and offers an unsaved report that is there.
- `testing/embedded.tsx` draws the nested sessions of a test or story from one recorded fixture.

## The report builder (kn-dev spec p11/04)

- `kn.report-builder` 1.1.0 (`src/report-builder/`) is a lazy chunk of `@kn/blocks`; kn-mcp's view app excludes it and
  no end-user page loads it (B5). The pure modules (`model`, `filters`, `problems`, `catalog`, `draft`, `run`, `blocks`,
  `layout`, `words`, `stage`, all `.ts`) have no DOM and no React: every edit is a function from one definition to the
  next, `store.ts` (`BuilderStore`) puts them in an `EditSession` (Editing one item, below), and `port.ts` is the only
  reader of the API.
- **The server judges.** The builder never decides that a definition is wrong, and has no words of its own for what it
  says: problems, fixes (RFC 6902 operations), `reading`, `blocks` and `stops` come from `POST /api/report-checks` with
  `forBuilder`. A new rule or fix goes in core-reporting, not here.
- The page on the stage is the core's report page (`reportDefinition`), never a second drawing of a report.
- **The PDF tab** (kn-dev spec p11/05 R28): `PdfScreen.tsx` shows pages as pictures from `POST /api/report-paper-previews`,
  three at a time, through the shared `PagePreview`, and only once the check says the report is valid. `paper.ts` (pure, no
  React) holds the size, the orientation and the page breaks. The outline of the layout and the PDF tab is the shared one, with
  "Start on a new page" as the builder's own action.
- **`@kn/blocks/design`** (`src/design/`) is the one stage of both builders: overlay, measuring, drop targets, the selection
  surface and the outline. A builder gives it its nodes, slots, selection, names and edits through `StageHost`
  (`kn-shell/mfe/setup/.../builder/` and `report-builder/stage.ts`); what only one builder has is an extra of its own
  (`OutlineExtras`), never a branch in the shared part. It is on the lazy list of the shared packages (`LAZY_FACADES`, `packages/mfe-vite`):
  an end-user page that imports it fails `check-bundles.mjs`.

## Editing one item, and one filter editor (kn-dev spec p8/45)

- **`EditSession`** (`src/design/session.ts`, no React; `EditSession.tsx` its parts) is how an editor of a whole item works: what was
  loaded and its ETag, undo and redo, the draft the tab keeps, and a save that never loses either person's work. An editor gives
  it a port (`load`, `save`, and `changed` and `merge` where its value is more than the item) and draws `useEditSession`,
  `UndoRedo` and `EditSessionParts`; it holds no history, draft, leave guard or conflict dialog of its own.
  - A save sends the changed members with `If-Match`. Refused as stale, the session reads the item again: when nothing the
    editor shows changed it saves again by itself, otherwise it asks: use theirs (one undo away), save mine over it (what else they
    changed stays), keep editing, or a copy where the editor offers one.
  - The draft holds the changed members only, under `<editor>:<item>:<user>` in the host's `BlocksEditing.drafts`; it goes with a
    save, with Discard in the leave question and at sign-out. **It never holds a secret:** `RecordForm` keeps no draft.
  - A text field keeps the browser's own undo while it has focus; every other edit is undone by the session's.
  - `history.ts` joins edits of one kind made shortly after each other. `RecordForm`'s conflict dialog is the same
    `ConflictDialog`, with no undo behind it, and says so.
- **`PagePreview`** (`design/PagePreview.tsx`, `pages.ts`) is every preview of pages drawn by the server: 600 ms after the last change,
  a newer request stops the older, the last pages stay until the next are there. Only PNG data URIs are drawn.
- **`@kn/blocks/filter`** (`src/filter/`) is the one filter editor: `model.ts` (no React: the tree, the edits, the control of a
  comparison, what a stored condition is) and `FilterEditor.tsx`. `kn.filter-builder`, the record list's filter rows and the report
  builder draw it, each with its own words for the comparisons. **The comparisons are the ones a field is served with**, in the
  served order: never a list per type here. A condition the editor cannot write is shown as stored and kept. It is not lazy: the
  list page is end-user code.

## A report on a schedule (kn-dev spec p11/06)

- Three lazy blocks (`src/report-schedule/`), left out of kn-mcp's view app: `kn.report-schedule` ("Schedule and deliver", a new
  one of a report or a stored one), `kn.report-schedule-runs` ("Runs and deliveries") and `kn.report-schedule-list` (the Scheduled
  tab, and with `scope: workspace` the administrator's list). `port.ts` is the only reader of the API; `testing/reportSchedule.ts`
  has the stand-in that remembers what it was told.
- `cron.ts` and `form.ts` are pure: a schedule's cron as the few choices of the form and back (one the form cannot show is kept as it
  is, and said in words), and what is written of a form. **The server says the next times and who cannot open the report**
  (`POST /api/report-schedule-previews`); the form works neither out.
- **The picture is the core's report page**, `{reportPage: {given}}` with the report's first figures and first chart and the
  chosen values. The core runs it itself: a `result` in `given` is not read. The form's own run feeds only the condition's choices.
- A copy of one's figures is always confirmed first (`kn-report-schedule-confirm`); "no" gives the focus back to the button
  that asked (`useAsked`). Tests: `report-schedule/*.test.ts[x]`, `tests/browser/report-schedule.spec.ts` (keyboard, 375 px).

## Draft lines in a create form (kn-dev spec p8/32)

- `kn.record-form` (1.7.0) has, since 1.6.0, the slot `lines` (only `kn.related-list`, 1.3.0 with `minRows`); the core opens the create page with grids only when the served catalog declares that slot. core-views admits a related list under a form as well as under a detail.
- The core keeps the drafts and sends them; `RecordFormNode` only draws `slots.lines` under the fields and disables Save while the model is `blocked`. `related-list/LineGrid.tsx` draws a `draft` model with the grid's keys, its `problems`, `notChecked`, `problem` and `addUnavailable`; leaving a row writes nothing and Enter never submits the form around it. A draft cell's control id is `record-field-<field>:<row key>`, apart from the form's field of the same name. Test `RecordForm.test.tsx › draft grid keyboard and no write on row leave`.
- Atomic writes: `@kn/sdk`'s `WriteOptions` take `atomic` (the body goes as `JSON_API_ATOMIC`, and the `2xx` document may hold only `atomic:results`) and `idempotencyKey`; `clientHttp` passes the core's `Content-Type`, when it is the atomic one, and its `Idempotency-Key`. Writes are never retried by the client.

## Field binder and formula editor (kn-dev spec p8/40)

- `kn.field-binder` 1.0.0 (code-only; `FieldBinder`, `src/field-binder/`): picks a field or a dotted path through to-one references, shown as its label. `scope.ts` (whose fields, from `x-kn-field`) and `model.ts` (rows, search, typed paths, reasons) are pure; `useFields.ts` reads definitions as relationships open and one sample record with `include`. `FieldPicker.tsx` is the combobox and tree, windowed over 200 rows; `ValueEditor.tsx` edits a value object (path or formula, label, format). A stored name that is not known is shown and never dropped.
- `JsonSchemaForm` binds a value with `x-kn-field`, or `x-kn-ref` to `fields` with `within`; the host says whose fields with `record`, `sources` and `attributes`. A filter (rows or a field-to-operators map) and a `sort-keys` list are edited as rows (`src/schema-form/`). A `x-kn-ref` to `fields` with no `within` still lists every field.
- `FormulaEditor` checks itself 500 ms after a change and cancels the request before; there is no Check button. `usedBy` says the surface (`formula/surfaces.ts`): it goes to `POST /api/formula-checks`, filters the function list and decides whether relationships open. `fieldSchema` is optional when `collection` is given. Functions come from `kn-protocol/ui/formula-functions.json` through the symlink `formula/functions.json`; each needs a help line `blocks.fieldBinder.functions.<NAME>` (`messages.test.ts`).
- `FieldBinder`, `FormulaEditor` and the picker are lazy chunks: import them from the package index. Neither holds path or formula logic for drawing a record; the core does that.
- Tests: the `.test.ts(x)` files beside the code, and `tests/browser/field-binder.spec.ts` (loads on first open, axe open, keyboard).
