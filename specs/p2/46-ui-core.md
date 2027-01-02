# 2.46 — The shared UI core: `kn-ui-core`, the render tree, patches and `ViewSession`

> **Status:** ✅ Built: §7 PR 1 (#884), PR 2 (#886), PR 2b (#888) and PR 3 (#891), merged
> 2026-11-28 and 2026-11-29. §5 answered by Craig (2026-11-28): "Yes to all", each as recommended
> (Q1 no fallback switch, Q2 the WASM budget of R56, Q3 the host's ICU, R33). The unchanged
> black-box suites `acceptance/ui-runtime` and `acceptance/ui` run at the next gate (C2, C6); the
> open gaps are listed under §7 → What PR 3 recorded. `check.ts`, left behind by PR 3, was deleted
> 2027-01-01 (ops/simplification stage 1): R3 and C1 hold.
> **Repos:** kn-dev (new `kn-ui-core/`, `kn-protocol/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/`
> as the first native consumer, `scripts/`, `monorepo/`, `.github/`) ·
> **Extractor session:** this PR's (started by the UI portability planning session, plan W3) ·
> **Implementer session:** the p2/46 implementer (started by the UI portability planning session)
> **Reference:** none for the design. Today's Kelta has no native client and no shared UI logic.
> The jobs come from Kelta Next's own web view runtime, which this slice replaces: kn-dev at
> `c32fe85d`, `kn-sdk-web/packages/blocks/src/view-runtime/` (`controller.ts`, `check.ts`,
> `render.ts`, `ViewRuntime.tsx`, `registry.tsx`, `compiled.json`) and the `@kn/blocks` logic
> modules (`fields.ts`, `clientRules.ts`, `section-content.ts`, `list/`, `tree/`, `chart/`,
> `stat/`, `date-range/`, `format/`, `richText.ts`). Every claim about kn-dev was checked at
> `c32fe85d`.

## 0. Phase, slice and decisions already taken

**Phase 2, slice 46** (the runtime UI of Phase 2, like p2/42–p2/45). It is workstream **W3** of the
"one UI from metadata on every host" plan (spec ops/ui-portability → Scope; spec p8/02 §0).

**Craig's decisions, not reopened here:**
- Fully native renderers (SwiftUI on Apple, Jetpack Compose on Android, Compose Multiplatform on
  Windows and Linux), no WebViews for runtime pages (2026-11-27, 2026-11-28).
- Module code UI is retired: every runtime page is catalog components (p4/16, built).
- Designers and setup run on the web (and the desktop's embedded web shell) only (2026-11-27).
- A shared Rust core turns metadata plus data into a platform-neutral render tree; renderers map
  catalog keys to native widgets; golden fixtures prove they match (ops/ui-portability H3;
  p8/02 R8).

## 1. Scope

Inventory rows: `shell.ui-core` (new, this PR), `shell.ui-portability` (H3 closes),
`core.ui-meta.page-render` and `core.ui-meta.custom-pages-app` (the view runtime of p2/29 moves
into the core), `shell.record-pages` (record page rules move), `shell.native-apple` (its W3
dependency is this slice).

The slice builds one implementation of every rule that decides what a runtime page shows, in Rust,
used by every renderer:

- **`kn-ui-core`**, a pure crate: view admission and the structure checks, bindings and `visible`
  rules, state, sources and their order, actions as intents, record page rules, list query
  building, and every pure control model (trees, charts, stat, date ranges, formats, size class,
  tabs, timelines, …), rich text through `kn-rich-text`. It does no I/O: it asks its host for I/O
  as **effects** and is told the answers.
- **The render tree and patches**, as contracts in `kn-protocol/schemas/ui/`
  (`render-tree.v1`, `render-patch.v1`, the per-key `render-models/`), with golden
  **render fixtures** in `kn-protocol/ui/conformance/render/`.
- **`ViewSession`** and **`UiCore`**: the lifecycle a host drives (open, event in, patches out,
  realtime invalidation, close).
- **Two bindings:** `kn-ui-core-ffi` (uniffi, for Swift and Kotlin) and `kn-ui-core-wasm`
  (wasm-bindgen, for the web through a new package `@kn/ui-core`).
- **The web switch:** `@kn/blocks`' view runtime becomes a React renderer of the render tree, and
  the TS controller, checker and logic modules are deleted.

It moves no gate suite. The proof is that `acceptance/ui-runtime` and `acceptance/ui` stay green
unchanged across the web switch (§7 PR 3), plus the shared fixtures in four runners (R52–R54).

### Terms

| Term | Meaning |
|---|---|
| core | `kn-ui-core`: the pure state machine of this slice. |
| host | The app around the core (kn-shell on the web, the Kelta app on Apple, later Android and desktop): it owns the screen, the network, files, the clock and the OS. |
| effect | A request from the core to the host: an HTTP read, a navigation, a toast, a file pick, a timer… (§2.B). Each has an id; some get an **answer**. |
| input | What a host hands the core: an open, an event, an answer, a realtime frame, a context change, a close. |
| render tree | The core's output for one session: nodes by stable id, each with a catalog key, resolved props, a derived model, slots, accessibility and a test id (`render-tree.v1`). |
| patch | One ordered list of changes to a render tree, by node id, under a generation (`render-patch.v1`). |
| renderer | The host's drawing layer: it maps a node's key to a widget and sends events back. It decides no data. |
| driver | The thin loop that runs effects for the core: Rust (`kn-ui-core-ffi`) for Swift and Kotlin, TS (`@kn/ui-core`) for the web. |

## 2. Behavior to keep (the contract this slice builds)

### A. Crates, builds and the workspace

| # | Rule | Source |
|---|---|---|
| R1 | A new top-level directory **`kn-ui-core/`** holds three crates, with its own `CLAUDE.md` and `.claude/docs/`: <ul><li>`crates/kn-ui-core`: the core (rlib);</li><li>`crates/kn-ui-core-ffi`: the uniffi binding and the Rust driver (`staticlib`, `cdylib`, `lib`);</li><li>`crates/kn-ui-core-wasm`: the wasm-bindgen binding (`cdylib`, `rlib`).</li></ul> The root `Cargo.toml` gains `"kn-ui-core/crates/*"` in `members`. It is not under `kn-core/`: it is a client library, and kn-core's shard group runs Postgres. | CLAUDE.md → Repository layout |
| R2 | **`kn-ui-core` is pure.** Its public API has no `async fn`, no future, no `tokio`, no thread, no socket, no file, no `SystemTime::now`, no randomness and no environment read. Time and the zone arrive in inputs (R12); ids are counters. Its dependencies are `core-views` (the server's own view validator), `core-formula`, `kn-rich-text`, `serde`, `serde_json` (`arbitrary_precision`, as `core-formula`), `rust_decimal` and `jiff` with `jiff-tzdb` at `core-formula`'s exact pins. `scripts/ui_core_deps.py` (Guards) fails when `cargo tree -p kn-ui-core -e normal` or `-p kn-ui-core-wasm` names `tokio`, `mio`, `socket2`, `hyper`, `reqwest`, `ring`, `openssl*`, `rustls`, `getrandom` or `uuid`. | p8/02 §9 (no system dependency beyond libc; no `ring` or `openssl`) |
| R3 | **One validator.** The core's admission and structure checks call `core_views::definition::validate` and `core_views::portability` directly, the same code kn-core runs at write time. `check.ts` (1,168 lines) and its client copy of the rules go away; the corpus `view-corpus.v1.json` loses its `serverOnly` marks for every rule the core now holds, because client and server are one implementation. `core-views` stays in `kn-core/crates/` and must stay pure (it already is: `core-formula`, `regex`, `serde`, `serde_json`); R2's check covers it through the graph. | `core-views/Cargo.toml`; `VR/check.ts`; ops/ui-portability R12 |
| R4 | **The WASM build** follows the formula-WASM pattern (`formula-wasm` job, `ci.yml:923`): `cargo build --locked --profile ui-wasm -p kn-ui-core-wasm --target wasm32-unknown-unknown`, then the `wasm-bindgen` CLI at the workspace's one pin (`=0.2.130`) with `--target web`. The output is committed in `kn-sdk-web/packages/ui-core/wasm/` with a `manifest.json` (source commit, rustc, wasm-bindgen, file digests, `wasmBytes`, vector counts). The pnpm build never needs cargo. The root profile `[profile.ui-wasm]` inherits `release` with `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`. No `wasm-pack`, no `wasm-bindgen-futures`: the WASM API is synchronous (R11). | `ci.yml:923-990`; `packages/formula/wasm/manifest.json` |
| R5 | **The native build** is `cargo build --release -p kn-ui-core-ffi` per target, then `uniffi-bindgen` for Swift (p8/02 R4) and later Kotlin. uniffi is pinned exactly in `[workspace.dependencies]`, in **proc-macro** mode (no UDL file). The Apple slices are p8/02 R4's four; Android's are `aarch64-linux-android` and `x86_64-linux-android` (the Android spec). The ffi crate is built with `panic = "unwind"` so uniffi catches a panic at the boundary (p8/02 R13). | p8/02 R4, R13 |
| R6 | **`@kn/ui-core`** is a new pnpm package in `kn-sdk-web/packages/ui-core/`: the committed WASM, the TS driver (R16), the TS types generated from R20–R30's schemas, and a `testing/` fixture host. `@kn/blocks` depends on it as `workspace:*`. `@kn/formula` stays for the authoring screens (the formula editor and its diagnostics); the runtime no longer loads it, because formula bindings run inside the core. | `packages/formula/` |
| R7 | **Affected set.** `monorepo/affects.toml` gains: <ul><li>`[groups.ui-core]`: `area = "kn-ui-core"`, `partitions = 1`, `postgres = false`, `nats = false`;</li><li>a `[[path]]` for `kn-ui-core/**` and `kn-protocol/ui/conformance/render/**` with `jobs = ["ui-core-wasm", "apple"]`;</li><li>`scripts/ui_core_deps.py` and its test with `jobs = ["guards"]`.</li></ul> A change to `core-views`, `core-formula` or `kn-rich-text` affects `kn-ui-core` through the Cargo graph, so the core's tests, the WASM job and the `Apple` job run. `@kn/ui-core` is affected by `kn-ui-core-wasm` through the same cross-language link `@kn/formula` has with `core-formula-wasm` (`ci.yml:931`). | `.claude/docs/ci.md`; spec ops/monorepo D7 |

### B. Host ports and the effect loop

| # | Rule | Source |
|---|---|---|
| R8 | **Sans-I/O.** The core is a state machine: `UiCore::handle(input) → Output { patches: [(session, render-patch.v1)], effects: [effect] }`. It never calls a host. Every port of ops/ui-portability, p2/45 and p8/02 §2.D is either an effect the core emits or a value the host passes in. Fixtures are therefore plain scripts of inputs and expected outputs (R48), and the same script runs in every runner. | p8/02 C2 |
| R9 | **The effects** (`kn-protocol/schemas/ui/core-effect.v1.schema.json`), each with an `id` unique in the `UiCore`: <ul><li>`http {id, method, path, query, headers, body, timeoutMs}` — `path` is workspace-relative, `/api/…` or `/modules/…` (the host adds `/{slug}` and its origin); the core never names an origin, a scheme or a host. Its guard `timer` (R13) is the next effect after it. `headers` is a closed set: `If-Match`, `Content-Type`, `Accept` (JSON:API by default), `Idempotency-Key` (a module route's create or completion, a counter-derived UUID). Answer: `{status, headers (ETag, Location, Content-Type), body}` or `{failure: network \| timeout \| cancelled}`.</li><li>`upload {id, url, headers, file, timeoutMs}` — a presigned link from a kn-files answer (p2/45 R4); the one effect with a full URL, checked by R44.</li><li>`cancel {id}`.</li><li>`timer {id, afterMs}` → answer `{fired}`.</li><li>`navigate {route, params, replace}` and `openExternal {url, newTab, replace}` (ops/ui-portability R22, R23).</li><li>`toast {severity, text}`, `confirm {id, prompt}` → `{confirmed}`, `focus {node, field?}` (ops/ui-portability R19).</li><li>`files.pick {id, accept, maxBytes, multiple, digest?}` → `[{file, name, type, size, sha256?}]` (with `digest: "sha256"` the host hashes the file, so `kn.upload-button`'s create can send it without the bytes entering the core); `files.capture`, `files.save {name, type, data: {file} \| {url}}`, `files.share`; `scanner.scan`, `location.locate`, `ink.render` (p2/45 R1–R3) — each only when the host's context says it offers it.</li><li>`realtime.send {frame}` (R40).</li><li>`theme.apply {resolved}` (ops/ui-portability R21).</li><li>`signedOut {}` (R43).</li><li>`inert {session, action}`: a preview session's `navigate`, `submitForm` or `invoke` that did not run (p2/35 R15), so a builder can show it.</li></ul> A `file` is an opaque host handle (`f1`, `f2`…): **file bytes never enter the core.** The core decides limits from `size` before any read (ops/ui-portability R33). | ops/ui-portability R19–R23, R33; p2/45 R1–R4 |
| R10 | **Values the host passes in**, never effects: `now` (UTC instant, on every `handle` call), the device zone, the locale, `calendar.week-start`, the container size class per session (p2/44 R2), the required renderer (`web`, `apple`, …), the host's offered capabilities (`capture`, `share`, `scanner`, `location`, `ink`) and `safeMode` (p2/41: a view opened in safe mode reads its render from `GET /api/ui/safe/views/{name}`, the same `view-renders` document, sends no `view.subscribe` and waits for no ack, and is re-read and re-admitted every `ui.manifest.recheck-seconds`, R37). A change is an input `context {…}`; open sessions re-resolve (a zone change re-resolves date ranges, p8/02 R26). | p2/43 R30; p8/02 R26, R37 |
| R11 | **Two synchronous host functions** stay calls, because they are pure lookups with no I/O and their answers are needed mid-render: `format(spec) → text` and `plural(n) → category` (the `Locale` port, R33). Each binding offers them as a synchronous foreign function (uniffi sync callback; a JS import in WASM). They are the only calls from the core into a host. | p2/43 R33 |
| R12 | **Async model and cancellation.** An effect that has an answer stays pending in the core until the answer, a `cancel`, or its timer. The core emits `cancel {id}` when the reason for a read goes away (a dependency changed, the node left the tree, the session closed, a realtime invalidation); a late answer to a cancelled or unknown id is dropped. A host may cancel on its own and answer `{failure: cancelled}`. | p2/29 R10; `controller.ts:759-762` |
| R13 | **Timeouts are enforced in the core (rule 8).** Every `http` and `upload` effect carries `timeoutMs` (the view's `sourceTimeoutMs` for sources, `ui.core.request-timeout-ms` otherwise). With each such effect the core arms its own `timer` at `timeoutMs`; when it fires first, the core fails the read as `timeout`, emits `cancel`, and shows the node's error state. A host's own timeouts are defence in depth, not the guarantee, so a host whose port never answers cannot hang a page. `ui.core.request-timeout-ms` is a new platform and tenant setting, visibility `client`, default `30000`, read from the manifest's client settings. | rule 8; `controller.ts:687, 758` |
| R14 | **Concurrency and dedup** stay as today: at most `limits.maxSourceConcurrency` reads in flight per session from a FIFO queue; equal reads (the canonical JSON of the read spec) are shared by reference count; at most 64 finished reads kept, unused ones trimmed first. **One read per resource per page:** the record blocks of a session share their catalogs (`collection:<name>`, `field-types`); when one call site needs two or more definitions the session has not read (a record page's related lists, a list's reference targets), the core reads them in one `GET /api/collection-definitions?filter[name][in]=a,b,…&page[size]=<n>` (at most 100 names a read), and a name the answer does not hold is that definition's `404`; a lone name stays `GET …/{name}` (fixture `models/kn.record-detail.batched-definitions.json`). `kn.favorite-toggle` shows the caller's menu from the `/api/me/ui-menus` list alone and reads the row for its `ETag` only to write. | `controller.ts:251, 672-693, 713-722, 743-751` |
| R15 | **The Rust driver** (`kn-ui-core-ffi`) turns effects into calls on one uniffi **foreign trait** `Host` with an `async` method per answered effect (`http`, `upload`, `sleep`, `confirm`, `pick`, …) and a sync method per one-way effect (`navigate`, `toast`, `focus`, …), plus `format` and `plural` (R11). It polls the pending foreign futures with `futures::stream::FuturesUnordered`: no tokio, no executor of its own; the foreign language's executor drives `ViewSession.run()` (R36). `cancel` drops the foreign future, which uniffi turns into the foreign task's cancellation. This is p8/02 R12's shape: KeltaKit awaits `run()` on its `CoreActor`. Inputs may come from several threads at once: their patches and effects leave in the order the core made them, and an input returns with its own patch on the sink. A sink may send an input itself, whose patch then follows the one in hand; it must not wait for another thread that sends one. | p8/02 R12, §9 |
| R16 | **The TS driver** (`@kn/ui-core/src/driver.ts`) does the same over the WASM's synchronous `handle(inputJson, nowMs) → outputJson`: an `AbortController` per answered effect, `setTimeout` for `timer`, the web host's implementations for the rest. Effects and answers cross as JSON text (R20). | `controller.ts:743-762` |
| R17 | **The web host's ports** stay where ops/ui-portability put them (`packages/blocks/src/web/`, kn-shell): `@kn/sdk`'s `ApiClient` executes `http` (so its origin rule, R24 there, and its `Authorization` stay host-side), `webFiles` executes `files.*`, `BlocksNavigation` executes `navigate` and `openExternal`, `@kn/ui`'s `toast` and `ConfirmDialog`, `webTheme` for `theme.apply`, `focusControl` for `focus`, `Intl` for `format` and `plural`. `clientHttp(client, onRead?)` shows each `2xx` `GET` to `onRead` before the core sees it; kn-shell's `CoreRuntimeProvider` puts the definitions the core read into React Query's schema cache (`primeCollectionSchemas`), so a host block on the page (the record context of `kn.record-detail`) reads none of them again. The host's record context takes the record and its labels from the model and reads no reference labels; the approval follower only observes the record query. | ops/ui-portability R17, R21–R24, R33, R34 |
| R18 | **User preferences go through `http`.** The core reads and writes `ui.layout.collapsed`, `ui.list.mode-choices`, `ui.tree.state` and theme mode and density as user settings (`/api/me/setting-values`) with its own `http` effects, keeping the newest 500 entries as today. So hosts implement no `UserPrefs` port for the core; device-only state (the last workspace, window layout, the pre-sign-in theme cache) stays the host's. | ops/ui-portability R20; `B/prefs.ts`, `B/own-setting.ts` |
| R19 | **Adapters are effects too.** `invoke` with `module` is `POST /api/module-action-calls` (an `http` effect; the idempotency key is a counter-derived value the core makes unique per session and attempt, not `crypto.randomUUID()`); `flow` reads `/api/flows`, confirms (`confirm` effect) and launches; `service` is an `http` effect to its registered route. An adapter the manifest does not list fails closed with `VIEW_ADAPTER_UNAVAILABLE`, as today. | `VR/module.ts:78`, `VR/flow.ts`, `controller.ts:1281-1289` |

### C. The render tree (`render-tree.v1`)

| # | Rule | Source |
|---|---|---|
| R20 | **JSON across both bindings.** The tree, patches, events, inputs and effects cross the FFI and the WASM boundary as UTF-8 JSON text, valid against their `kn-protocol/schemas/ui/` schema. uniffi carries objects, async, errors and strings; it carries no generated record of the tree. Swift, Kotlin and TS types are generated from the schemas (rule 9), so the contract is the schema, not a Rust type. Decimals and integers above 2^53 are strings; instants are RFC 3339 strings in UTC; `null` and a missing member are different. | rule 9; p8/02 R60 (values unchanged across the FFI) |
| R21 | **The document:** `{contractVersion: 1, session, generation, view: {name, contentHash}, root}`. `generation` is a decimal string that grows by one on every root `replace` (R29). | p8/02 R11 |
| R22 | **A node:** `{id, kind: "component" \| "text", key, version, status, props, model?, slots, events, a11y, testId}`. A text node has `text` instead of `props`, `model` and `slots`. `status` is `ready`, `pending` (a binding or source the node needs is still loading), `error` (`{code, retryable}`, no payload, no record data: p2/29 R8) or `unsupported` (R26). A component node also carries `busy` (an action list of one of its events is running), `failure?` (an action's `{code, retryable, message?}`: `VIEW_STATE_INVALID`, `VIEW_ACTION_FAILED`, `VIEW_ACTION_UNRESOLVED`, `VIEW_ADAPTER_UNAVAILABLE`, kept until `$dismiss` or a retry) and, on a dialog target, `dialog {title}`. A node's `error.code` is `VIEW_SOURCE_FAILED` or `VIEW_SOURCE_DENIED` (a read behind it; both `retryable`, as today's Retry), `VIEW_PROPS_INVALID` (`retryable`, so the web's DOM stays as today) or `VIEW_VISIBILITY_FAILED` (drawn hidden). The tree's root is the node `$root` (`kind: "root"`, `testId: "view-runtime"`): its `error` is the view's own (`VIEW_NOT_FOUND`, `VIEW_UNAVAILABLE`) and its `model.controlErrors` the control sources that failed. | p2/29 R7, R8 |
| R23 | **Node ids are stable.** A node's `id` is its view node id (`view.v1` `nodeId`, unique in the view). A node the core adds from other metadata (a slot assignment, p2/34) has `<slot node id>.<assignment key>`; `.` is outside the `nodeId` pattern, so no collision is possible. An id never changes while its view's `contentHash` holds; it is how every patch, event and accessibility snapshot names the node. Row-level items inside a model (tree rows, list rows, form fields) have their own `key`s, stable for the item (a record id, a tree key, a field name). | `view.v1` `$defs.nodeId`; p2/29 R15 |
| R24 | **Props are resolved values only.** `props` holds the node's authored props with every binding replaced by its value and validated against the descriptor's prop schema (`valueProblem`, today `ViewRuntime.tsx:400`). No `$state`, `$source`, `$route`, `$message` or `$formula` ever reaches a renderer. A binding that resolves to missing drops the prop, but a **required** prop whose schema takes null (`kn.stat`'s and `kn.progress`' `value`, `kn.defined-values`' `definition`) becomes `null`, so a tile over a source that answered no row shows its empty value (p2/43 K1) and not an error. A null found where the schema takes none (a null currency code) counts as missing. A pending one makes the node `pending`; an invalid value or a missing required prop makes it `error`. `deferred` props (today only `kn.stat`'s `compare`) are resolved too: the core computes the delta into the model instead. `storageKey` and `prefKey` are not props: preferences are the core's (R18). | `ViewRuntime.tsx:326-411`; `registry.tsx:281` |
| R25 | **`model` is the derived data a key's widget needs**, computed by the core, with one schema per key in `kn-protocol/schemas/ui/render-models/<key>.v1.schema.json`: the visible rows of a tree (p2/42 R18) or a list, a chart's series, ticks and summary (p2/43 R15, R16), a stat's delta (R24 there), a form's sections and fields with value, control kind, required, read-only, error and the companion values (§2.F), a section's content flag, a tab's selection, a timeline's groups, … Every display value in a model is already formatted text (R33) beside its raw value (`raw`, for events and accessibility values). A key with no derived data has no `model`. What the core does not draw itself, a model hands to the host: `kn.record-detail` carries the record as read, its record actions, `systemCollection` and `trackHistory`, and its `action {key}` is the effect `recordAction`, which the host runs with its own dialog (the web's `RecordAction`s, the activity panel and the History timeline read on their own); a detail with no `routes` or `actions` takes its record page's from the manifest's `kn.record-detail` row of the collection, and a `kn.record-form` with no `routes` takes them from the collection's `kn.record-form` row, so a view assigned to `form.page` returns to the record after a save (fixture `kn.record-form.page`). | p2/42–p2/45 pure models |
| R26 | **Unsupported and failure are nodes.** An unknown key, an incompatible version (a different major), an authoring key outside a setup area, or a key whose `renderers` lacks the session's renderer gives the node `status: "unsupported"` with its key kept, so the renderer draws its placeholder with the key in its accessibility label. A sibling is never affected. | p2/29 R6, R7; ops/ui-portability R6; p8/02 R13 |
| R27 | **Slots** are `slots: {name: [node…]}` in the descriptor's slot order, children in view order. A dialog target's subtree is present only while its dialog is open (`openDialog`, `closeDialog`). A node whose `visible` is not strict `true` is absent from its slot; a `visible` binding still pending gives a `pending` node, an errored one an `error` node (today's hidden `-error` span). The special cases of `ViewRuntime.tsx` become data: `kn.record-detail`'s grouped tabs are its `model.groups`, and a section's children are `model.contents` (R46). | `ViewRuntime.tsx:504-600, 699-733` |
| R28 | **Accessibility** is built by the core: `a11y: {role, label?, value?, hint?, traits[], level?, setSize?, position?, expanded?}`. `role` is the descriptor's `a11y.pattern`. `component.v1`'s `a11y` gains optional `labelFrom` and `valueFrom` (prop names), and the core takes the label and value from those resolved props (default `label`, then `title`). Row-level accessibility (a tree row's level, set size and position; a chart's data table) is in the model. **`testId`** is `view-node-<id>`; a renderer's inner test ids follow the descriptor's `testIds`. | `component.v1` `a11y`, `testIds`; p2/42 R19; p8/02 R34 |
| R29 | **Events.** `events` lists the event names the node has wired (`node.events` keys). A renderer sends `event {session, generation, node, name, payload}`; `payload` is the descriptor's `payloadSchema` value, with row-level events naming their item by `key`. An event of an older generation, of a node not in the tree, or with a payload that fails its schema is dropped and counted (`ui.core.dropped_events` in the session's diagnostics). A second activation of the same node and event while its action list runs is ignored, as today. Three runtime events need no wiring: `$retry` (a failed read or action of the node; on `$root`, `{source}` names a failed control source), `$dismiss` (clears the node's `failure`) and `$close` (the renderer closed the node's dialog). A `kn.chart`'s `select {key}` (an x value the model lists) writes the key to `selectState`, or null when it is the empty key or already chosen, then runs the wired actions (p2/43 R20). | p2/29 R12; `controller.ts:1147-1179` |
| R30 | **No secret and no bearer value ever enters a tree, a patch, an effect or a fixture.** The core never holds a token (R43). A tree carries no grant list, no descriptor and no record field the caller was not served. | p2/29 R3; rule 5 |

### D. Patches (`render-patch.v1`)

| # | Rule | Source |
|---|---|---|
| R31 | **A patch** is `{session, generation, ops: [op…]}`, applied in order. Structural ops by node id: `insert {parent, slot, index, node}`, `remove {id}`, `move {id, parent, slot, index}`, `replace {id, node}` (the root's `replace` starts a new generation). Value ops inside one node use **JSON Patch (RFC 6902)** `add`, `remove` and `replace` with a pointer relative to the node (`/props/title`, `/model/rows/120`, `/status`). No `copy`, `move` or `test` op inside a node. | RFC 6902 |
| R32 | **Patches are minimal.** One `handle` call yields at most one patch per session, and it names only the nodes and members that changed. A `loadMore` that appends 50 list rows is one `add` per row at `/model/rows/-`, never a resend of the loaded rows; a toggle in a 10,000-node tree touches only the rows whose state moved. A renderer applies a patch to a store keyed by node id, so a patch redraws only the nodes it names (p8/02 R11; on the web, a `useSyncExternalStore` per node). | p8/02 R11 |
| R33 | **Formatting** (§5 Q3, Craig 2026-11-28). Every display text in a model or a prop is produced through the host's `format(spec)` (R11): `spec` is `{kind: number \| integer \| percent \| currency \| unit \| datetime \| date, value, digits?, currency?, unit?, style?, timeZone?}`, where the core has already chosen the kind, rounded `value` exactly in decimal, and decided null (`—`), durations (into `unit` parts) and byte scaling. The host supplies only the locale's glyphs (ICU: `Intl` on the web, `NumberFormatter`/`Date.FormatStyle` on Apple, ICU on Android). So the semantic rules of p2/43 R33 are one implementation, and the core carries no CLDR data. A space character may differ between hosts of different ICU versions (U+00A0, U+202F); no CLDR data ships in the core. Message copy (`$message`, `kn.chart.truncated`, …) is the server's catalog (`GET /api/ui/messages`) with ICU plurals through `plural(n)`. | p2/43 R33; p8/02 R36 |
| R34 | **Generations.** A renderer drops a patch whose `generation` is older than its tree's. A moved `contentHash` or a closing event (R40) makes the core retire the session's reads and send `replace` of the root (an empty pending root while the new render loads) under a new generation; the renderer clears dialogs and focus first. | realtime.v1 → View watches; p8/02 R11 |
| R35 | **Determinism.** For the same inputs (definition, answers, `now`, context, `format`/`plural` results), the core yields byte-identical trees, patches and effects on every target: object members in schema order, `BTreeMap` order elsewhere, no hash-map iteration order in output, no float formatting of decimals. This is what lets one fixture file check four runners. | R48 |

### E. `UiCore`, `ViewSession` and their lifecycle

| # | Rule | Source |
|---|---|---|
| R36 | **`UiCore`** is one per signed-in workspace. `UiCore.new(context)` takes R10's values. It holds what sessions share: the UI manifest (routes, menus, theme row, slot assignments, client settings, adapters' module routes), the message catalog, the realtime watch table, and the formula engine. `UiCore.new` and `UiCore.manifest(document)` take a `GET /api/ui/manifest` document and flatten it (a flat one stays as it is). The input `messages {messages}` installs the host's catalog (`GET /api/ui/messages`, or the setup host's): every session re-resolves its `$message` copy, and a later manifest keeps it. `UiCore.matchRoute(path) → {route, params} \| notFound` maps a web path to a route with kn-shell's router rules (p8/02 R50, `kn-protocol/ui/conformance/routes/match.json`). On FFI it is a uniffi object; `ViewSession.run()` is the async loop of R15. | p8/02 R9, R49, R50 |
| R37 | **Open.** `UiCore.open({target, sizeClass}) → session`: `target` is `{route, params}`, `{view, params}`, `{component: {key, props}, params}` or `{definition, name?, area?, params?, messages?}`. The core emits `http GET /{slug}/api/ui-views/{name}/render`, checks the answer (`viewRenderProblems`: type, id, `contractVersion` 1, area, `contentHash`, counters, limit ceilings), runs `core_views` admission for the area and the session's renderer, runs every `stateInit` (p2/43 R31) before any source starts, starts the control sources, and returns the first tree once the control sources have answered or failed: until then the root is `pending`, and the first tree is one `replace` of `$root` under the next generation. An app-area view first sends `view.subscribe` and reads its render only after `view.subscribed` (kn-shell's view gate); with no ack in 5000 ms the root is `VIEW_UNAVAILABLE`, and a late ack still admits. A setup-area view reads its render beside its watch at once. A refused render is a root `error` with no detail: `404` is `VIEW_NOT_FOUND`, a failed check or admission `VIEW_UNAVAILABLE`; the watch ends. Admission runs the structure checks only: a prop that fails its descriptor's schema is the node's `VIEW_PROPS_INVALID` (R26), never a refused view. **Safe mode** (R10): the render path is `/api/ui/safe/views/{name}` with no watch; after a `200` a `timer` of `ui.manifest.recheck-seconds` (the manifest's client setting; default 60, at most 300, as kn-shell's view gate) reads it again with the tree in place. An equal `contentHash` changes nothing; a new one mounts the new definition under the next generation. A `503`, a timeout or a network failure keeps the tree and reads again after a backoff (500 ms, doubling up to 10 s, unjittered: the core has no randomness) within a 10 s bound that only a `200` clears; the bound firing, any other failure or a refused document is `VIEW_UNAVAILABLE`, a `404` `VIEW_NOT_FOUND`. **Local targets** have no render read, no watch and no `view.unsubscribe` on close, and `view.name` and `contentHash` stay null. A **definition** (the builder's preview of a draft, p2/35 R15, with `preview: true`) is admitted as a render's definition is, against the served catalog with the default `ui.views.*` limits (`check::DEFAULT_LIMITS`); a refusal is the root's `VIEW_UNAVAILABLE`. With `designing: true` (the builder's stage, p2/35 R26, R28; it implies `preview`) a binding whose read cannot run takes the descriptor's `x-kn-design-sample` for that prop, and a record page with no record a sample record from `ui/design-samples.v1.json`; each such node carries `data-design-sample`, a hidden node stays drawn, ghosted, and a node with no sample is unchanged. It also draws `data-design-slot` markers for empty slots (p2/35 R32). A session opened on a `definition` target takes a `definition` input (p2/35 R35): the core admits the new definition as on open, keeps the results of sources whose id and definition are unchanged and the state values whose schema is unchanged, mounts under the next generation, and reads again only a changed source; a refusal leaves the previous tree and reports the root's `VIEW_UNAVAILABLE` as a diagnostic. No other session sets it. Its `area` is its own, else the open's; its `messages` (the author's unsaved copy) lie over the catalog's for that session only. A **component** (meant for the shell's `kn.record-list`, `kn.record-detail` and `kn.record-form` route pages and the hierarchy page, whose row the manifest already authorized; PR 3 keeps those pages standalone, §7 → What PR 3 recorded) is a definition of one top-level node `page` with the literal `props` and empty state, sources and actions: an unknown key, an unsupported one or invalid props is that node's status. `params` are `$route`'s values. | p2/29 R2–R7; `VR/render.ts:72-96`; `controller.ts:324-341` The `kn.record-list` route page opens the `component` target with the URL's `query` (p8/34 R1). |
| R38 | **Event in, patches out.** `session.dispatch(event)` runs the node's action list (§2.F R45) and returns the patch for whatever changed synchronously (a state write, a dialog); reads it starts finish later, and their patches come out of the `handle` call that delivers the answer. In the FFI driver, later patches go to the `PatchSink` foreign trait; in the TS driver, to the session's listener. | p8/02 R10, R11 |
| R39 | **Context changes.** `session.resize(sizeClass)` re-resolves layouts (p2/44 R2) and patches only the nodes whose layout moved; a `context` input (zone, locale, week start) re-resolves clocks, formats and date ranges in every open session. | p2/44 R2; p8/02 R26, R37 |
| R40 | **Realtime.** The host owns the socket; `UiCore` owns the protocol for what it shows: it emits `realtime.send` for `view.subscribe` / `view.unsubscribe` (a fresh UUID-shaped subscription id per admission attempt from a counter and the session, never random) and for the collection holds its lists and trees need, and takes every frame the host receives as input `realtime {frame}`. **Closing events** (`view.invalidated` with reason `access`, or one the core does not know, `view.denied`, legacy `resync`) close the rendering gate: the core retires the subscription id, cancels the session's reads and clears its tree, state and dialogs before any repaint, then, except after a denial, reopens with a fresh watch and render (R34). **Uncertain events** (`view.invalidated` with reason `refresh` or `resync`, `view.unavailable`, a disconnect, credential loss) keep a drawn view's tree, state and generation while it is re-admitted: the core withdraws a render read already out, asks for a fresh watch and reads the render behind its ack. A `200` with an equal `contentHash` patches nothing; a moved one mounts the new definition under the next generation. A `404` is `VIEW_NOT_FOUND` at once; a `503`, a timeout or a network failure reads again after a backoff (500 ms, doubling to 10 s); any other failure is `VIEW_UNAVAILABLE` at once. The tree stays for at most **10 s from the first uncertain event**, which only a `200` ends and no later event restarts: then it clears, and a watch still unanswered opens the view again at its ack. A view with nothing drawn yet treats an uncertain event as a closing one. After `view.unavailable` the core watches again after the session's backoff (500 ms, doubling to 10 s, reset by an ack), never at once. A **setup** view keeps p2/41 R28's rules: the same, but it reads beside its watch, not behind the ack, and a lost socket alone starts no bound (D8). Amended 2026-12-28 (annex §5): until then every one of these events cleared an app view, so each dropped socket and renewed token lost what the user was typing. A record-change frame for a held collection rereads only the reads bound to it. `manifest.changed` makes the core emit `http GET /api/ui/manifest`. | realtime.v1 → View watches, Manifest; `B/context.tsx:102-104` |
| R40a | **Drafts survive a rebuild.** When a session's tree closes and the same session draws it again (a closing event, the bound, a moved `contentHash`, a Retry), the core gives back what the user typed: a record form's changed fields and its draft lines, an open inline edit, a line grid's open row, the composer's and the timeline's open entry, the view state the user moved from its start, and the open dialogs. A draft goes back only to the block with the same node id, type, collection and record; a state value only where the new schema still takes it. An edit keeps the `ETag` it was typed on, so a record changed meanwhile answers `409 STALE_WRITE` and its conflict is shown, never an unseen overwrite; a create keeps its `Idempotency-Key`. A draft holds nothing the closed tree read: a stored row or an inline edit opens again on the record as it reads now, with only the typed values over it. A write-only field is never a draft. `view.denied`, a `404`, closing the session and a new `UiCore` (another principal, tenant or org assignment) drop them. Drafts live in the core's memory only, in no tree, patch, effect or log while the view is closed. | p2/41 → Drafts; annex §5 |
| R41 | **Network failure is not invalidation.** When a read fails with `network`, the node shows its error with retry and keeps no stale value. p8/02 R47's "last answer" banner is a host choice: the host may re-show the last *tree* it drew for an open screen while offline, marked stale, never across a closing event or R40's bound, and never written to disk. | p8/02 R47; realtime.v1 |
| R42 | **Close.** `session.close()` cancels every pending effect of the session (one `cancel` each), releases its read holds and formula handles, and sends `view.unsubscribe`. A closed session's late answers are dropped. Dropping `UiCore` closes every session. | `controller.ts:350-365`; p8/02 R12 |
| R43 | **Auth stays in the host.** The core never sees a token: the host's `http`, `upload` and socket add credentials. An `http` answer of `401` ends the core's sessions and emits `signedOut {}`; the core retries nothing after an answered `401`. A `403` is the node's `denied` error. | p8/02 R21; `@kn/sdk` http |
| R44 | **URL policy is the core's, applied before an effect.** `openExternal` URLs pass the block checks (`http`, `https`, `mailto`, `tel`; a module redirect's `redirectTarget` rules) in the core; a refused URL emits no effect. `upload.url` must be HTTPS and its origin one of the client setting `edge.connect-origins`. Rich-text `href`s are checked again on output (`kn-rich-text`). `navigate` names only route keys the manifest lists. | ops/ui-portability R23, R25; p2/45 R4 |

### F. What moves out of TS, and what stays in each renderer

| # | Rule | Source |
|---|---|---|
| R45 | **Admission, bindings, state, sources and actions** move whole: <ul><li>admission and structure checks: `core_views` (R3) plus `viewRenderProblems`;</li><li>bindings and `visible`: today's `resolve` and `resolveValue`/`resolveProps` (route, state, source path walks over own members only, message with plain-binding values, formula on `core-formula` with input types from the state schema or the value, compiled handles cached by expression and types, at most 256);</li><li>state: schema-validated whole-value writes, `writeStates` all or none, `stateInit` initializers;</li><li>sources: topological order by `$source` dependencies, `activation` (`control` at admission, `consumer` when an enabled node needs it, with its dependency closure), a non-value input blocking the read ("never widens the query"), module-route `null`/`''` dropping a query parameter, paging by `links.next`, `denied` from `403`;</li><li>actions as intents: `setState`, `navigate` (all params strings, else `VIEW_ACTION_UNRESOLVED`), `openDialog`/`closeDialog`, `toast`, `submitForm`, `invoke`; failures `VIEW_STATE_INVALID`, `VIEW_ACTION_FAILED`, `VIEW_ACTION_UNRESOLVED`, `VIEW_ADAPTER_UNAVAILABLE` with `retryable`, retry resuming at the failed index, `stop` ending quietly, and preview's `inert` actions skipped.</li></ul> | `controller.ts` (whole), `VR/state.ts`, `VR/aggregate.ts`, `VR/upgrade.ts`, `VR/values.ts` |
| R46 | **Record page rules** move: field visibility from `objectPermissions`/`fieldPermissions` (`VISIBLE`, `READ_ONLY`, `HIDDEN`; a missing collection is all-allowed), `isEditable`, `readableFields`, audit fields last, the control conversion (`toControlValue`/`fromControlValue` with the client checks: required, minimum/maximum, `maxLength`, `pattern` with Unicode regex, an uncompilable pattern left to the server), companion fields (`<field>_<suffix>`, `$amount`), `clientRules` (`errorConditionFormula` by `evaluateOn` in the schema's `formulaTimeZone`; a load, compile or eval error skips the rule; `ERROR` blocks), the write set (create: non-null values plus companions; edit: dirty fields only; a blank `writeOnly` field on edit is not sent), the error mapping of a save answer (stale write, read-only, field errors, unique violation by `meta.field`), warnings the client already showed dropped, `sectionContent`, and the first invalid field to focus (R9's `focus` effect). | `fields.ts`, `clientRules.ts`, `section-content.ts`, `VR/sections.ts`, `RecordForm.tsx:248-393` |
| R47 | **List query building** moves: `filter[f][op]` (`in` comma-joined, `containsAny`/`containsAll` and array `eq`/`neq` as JSON), `sort` (comma-joined, `-` prefix, dotted, no duplicates, at most 5), `page[number]`/`page[size]`, `fields[type]`, `include` from related columns, search as `icontains`, `{"$user": "id"}` operands, fixed filters winning over user filters, condition criteria (null when any condition is unsendable), list state precedence (route, then the list view, then defaults), and `_aggregate` pairs (`groupBy`, `sumOf`/`avgOf`/`minOf`/`maxOf`, `timeBucket` with `timeZone`). The web URL's list parameters (`view`, `filter`, `sort`, `page`, `pageSize`, `group`, `mode`, `cols`) stay a web host concern: the host parses them into the session's route params and the core names new values in `navigate {replace: true}`. | `sdk/src/query.ts`, `list/query.ts`, `list/state.ts`, `RecordList.tsx:222-472`, `VR/aggregate.ts` A state change is written back with the `routeQuery {session, query}` effect, and an address change the core did not cause comes in as the `routeQuery` input (p8/34 R2, R3). The effect's `history` (`replace` by default, `push`, `pop`) is a drawer's (p8/28 R13): its `query` holds only `panel` and `panelValue` (empty when the drawer closed), `push` opens, `pop` closes (the host goes back when the current entry is its own mark, else replaces), and one drawer replacing another is `replace` with `panel` present; only a session whose `open` target carried a `query` has an address, and the input also opens or closes the drawer (p8/28 R14, R14a). |
| R48 | **Pure control models** move, each keeping its shared vectors in `kn-protocol/ui/conformance/<control>/`: tree rows, check state, keyboard and type-ahead, row window and search (p2/42); chart series, empty and summary, and chart layout's ticks and bucket inference (p2/43: the SVG geometry stays the web renderer's); stat delta on exact decimals; date-range resolution, zones and `initDateRange`; `viewTimeZone`; formats (R33); size class, tabs, accordion, stage path, timeline, progress (p2/44); slider, stroke model, map model, wizard, dashboard layout (p2/45). A control spec still in draft lands its model in the core directly once this slice is built. | p2/42 C10; p2/43 R15–R33; p2/44 R1; p2/45 R46 |
| R49 | **Rich text** runs through `kn-rich-text` in the core: canonical form, HTML import of pasted content, `to_text` for list cells, `href` checks. The editor's runs come in as an event `{runs}` and the core returns the canonical document. The TS mirror (`richText.ts`, `html.ts`) is deleted. | ops/ui-portability R29, R32 |
| R50 | **Theme resolution** (mode, density, tokens, scale in p2/23's order) runs in the core and is applied through `theme.apply`. | ops/ui-portability R21, R36 |
| R51 | **What stays in each renderer:** drawing and layout geometry (the web's chart SVG paths, map tiles' positions, native layout), gestures and keyboard handling that map onto core events (a key press in a tree is the `key` event; the core's `keyEffect` decides), focus movement on `focus` (after the patches of the same output are drawn, since they enable a refused form's controls and open the field's section, p2/34 R5a; the browser scrolls with it), animations, virtualization of long lists (the renderer asks for rows by window: `rowWindow` stays the core's), platform widgets and their states, text input's in-progress text (sent as `change` on commit: return, focus loss or a 300 ms pause), the locale glyphs of `format`, and the host ports' implementations. A renderer never reads a view definition, a binding, a schema or a permission (p8/02 R8, R63). | p8/02 R8, R10, R63 |

### G. Conformance fixtures and their runners

| # | Rule | Source |
|---|---|---|
| R52 | **Render fixtures** live in `kn-protocol/ui/conformance/render/<area>/<case>.json` (`render-fixture.v1`): `{description, runners?, catalog (compiled entries with their `a11y` pattern), manifest (the parts used), context, steps: [{note?, now?, input, expect: {patches, effects, tree?}}]}`. `runners: ["core"]` marks a fixture only the Rust core's runners run (one that needs a key's model or a block's own reads, which PR 1's TS projection does not derive). Step 0 is `open`; its answers are later steps (`answer {id, result}`). `expect.tree` is the full tree after the step, `expect.patches` and `expect.effects` the exact outputs. A fixture fixes `format` and `plural` with the **fixture locale** `x-fixture`: `format` returns `⟦<kind>:<value>[|key=value…]⟧` and `plural` returns `other` except `one` for 1, so fixtures are platform-independent. The real glyphs are each host's `format` checked against `format/value.json` (R54). | p8/02 R60 |
| R53 | **The first corpus** covers every key of `compiled.json` (37 today) at least once in `ready`, `pending`, `error` and `unsupported`, plus: visibility flips, a dependent source chain, a dialog, every action kind and failure code, retry at the failed index, a form create and edit with client rules and companions, a failed save focusing the first invalid field, a record page with an empty section, a list's `loadMore` append, a tree expand, a chart, a stat and a date range across DST, a realtime invalidation and a record-change refetch, a timeout, a cancelled read after a dependency change, a `401`, and a moved `contentHash`. Each control spec that lands later adds its key's fixtures in the same PR (p8/02 R16's rule for claims). PR 1 records what today's TS shows (§7 → What PR 1 recorded); the cases that need a key's model or a block's own reads land with the Rust core in PR 2 as `runners: ["core"]` fixtures. | p2/29; p2/42–p2/45 |
| R54 | **Runners**, one per implementation, each reading the same files: <ul><li>**TS** (`kn-sdk-web/packages/blocks/src/view-runtime/render-fixtures.test.ts`), over today's controller through a test-only projection `toRenderTree(controller)` (§7 step 1); deleted with the TS controller.</li><li>**Rust** (`kn-ui-core/crates/kn-ui-core/tests/render_fixtures.rs`), plus every logic vector of R48.</li><li>**WASM** (`kn-sdk-web/packages/ui-core/src/conformance.test.ts`), on the committed artifact in Node, through the TS driver.</li><li>**Swift** (`KeltaKitTests`, p8/02 R60), through the uniffi driver, then each claimed key's accessibility snapshot.</li><li>**Kotlin**, the same, with the Android spec.</li></ul> Every runner also runs the logic vectors (`tree`, `chart`, `stat`, `date-range`, `format`, `size-class`, `routes`, `rich-text-vectors.json`) through its binding, proving values cross unchanged; `format/value.json` runs against each host's real `format`. | p8/02 R60, R61 |
| R55 | **CI.** <ul><li>The Rust shard `ui-core` runs `cargo nextest -p kn-ui-core -p kn-ui-core-ffi` (fixtures, vectors, unit tests) when the group is affected.</li><li>A new job **`UI core WASM`** rebuilds the WASM (R4), runs the WASM runner on the rebuilt files, checks R56's size budget, and fails unless the rebuilt files equal the committed `packages/ui-core/wasm/` (the artifact is kept to commit), as `formula-wasm` does.</li><li>The `TypeScript` job runs the TS runner and the web unit tests.</li><li>The `Apple` job (p8/02 R61) builds the xcframework from the same commit and runs the Swift runner.</li><li>Guards runs `scripts/ui_core_deps.py` (R2).</li></ul> Each is part of the `Quality Gate`. | `.claude/docs/ci.md` |

### H. Performance budgets

| # | Rule | Source |
|---|---|---|
| R56 | **WASM size** (§5 Q2, Craig 2026-11-28): `kn_ui_core_wasm_bg.wasm` at most **4.5 MiB** raw (3.5 MiB until p8/25, 4 MiB until p11/02, which exceeded them; [p8 README](../p8/README.md) → Core WASM size, [p11/02](../p11/02-reports-and-sharing.md) R46) and **1.2 MiB** brotli (quality 11), one module (the formula engine is not split out), checked by `UI core WASM`; the JS glue at most 40 KiB. Today's formula WASM alone is 2,581,573 bytes, so the core adds about 1 MiB of logic. The file is served by its digest with `Cache-Control: public, max-age=31536000, immutable` and is not counted in the shell's end-user JavaScript budget (B5), which gets a sibling WASM budget **B17** at the same numbers. The edge's shell CSP already allows `'wasm-unsafe-eval'`. | `packages/formula/wasm/manifest.json`; `kn-edge-core/src/headers.rs:692`; kn-shell B5 |
| R57 | **Open time:** the shell starts `WebAssembly.compileStreaming` of the core in parallel with the manifest read at boot, so the first view never waits for a cold compile behind its own render read. On the CI reference (the GitHub `ubuntu-latest` runner, Chromium, cached module), instantiating the module takes at most **100 ms**, and from `open` to the first tree, excluding network (fixture host), at most **30 ms** for the corpus's largest view (200 nodes) and **10 ms** natively. | — |
| R58 | **Patch latency:** an event to its patch, excluding network, at most **8 ms** native (release, CI runner) and **16 ms** in WASM (one frame) for: a field `change` on a 60-field form; a `loadMore` appending 50 rows to a 1,000-row list; an expand in a tree of 10,000 nodes with 2,000 visible rows (p2/42 R27's seed); a state write that re-filters a 1,000-row source; each `http` answer while a record page loads whose view holds 109 `kn.record-field`s in 11 `kn.record-section`s and 15 `kn.related-list`s (fields with labels, help text and picklists, as a tenant's are). A patch's JSON is at most twice the JSON of the rows and members it changes (R32). The benches are `kn-ui-core/benches/` (nightly, thresholds enforced) and `acceptance/ui-runtime/tests/core-performance.spec.ts` (nightly, Chromium), recorded in `reports/p2-46-ui-core-performance.md`. | p2/42 R27; p8/02 R43 |
| R59 | **Memory:** a session keeps at most R14's 64 finished reads and today's per-source row ceilings (p2/29 R17); the core holds no copy of the rendered strings beyond the current tree. | p2/29 R17 |

### I. Security

| # | Rule | Source |
|---|---|---|
| R60 | **Security paths (rule 10).** `.github/security-paths.yaml` gains, in the PR that adds the code: <ul><li>`/kn-ui-core/crates/kn-ui-core-ffi/` and `/kn-ui-core/crates/kn-ui-core-wasm/` whole: every native app and the web trust the boundary, its panic handling and what crosses it;</li><li>`/kn-ui-core/crates/kn-ui-core/src/egress/`: the one module that builds `http` and `upload` effects and applies R44's URL policy (which paths a request names, which URLs open externally, which upload origins pass);</li><li>`/kn-sdk-web/packages/ui-core/src/host/`: the web driver's effect execution (which effects reach `ApiClient` and `openExternal`).</li></ul> The rest of `kn-ui-core` (bindings, models, state) is not a security path: it decides what a page shows from data the server already authorized, as `@kn/blocks` does today. | rule 10; p8/02 §7 |
| R61 | **The core is not an authority.** Admission in the core (R37) is presentation; the server's admission on every render read and its policy on every data read stay the authority (p2/29 R3, R9). A core bug can show less or show the placeholder, never data the server did not serve. | p2/29 R3, R9 |
| R62 | **Untrusted input bounds.** Every input the core parses (render answers, source pages, frames, events) is bounded by p2/29 R17's limits and the 4 MiB module-route cap before parsing; a malformed input is a node error or a dropped event, never a panic. A panic that still happens is caught at the binding (uniffi; the TS driver catches a WASM trap), ends that `UiCore`, and the host reopens it (p8/02 R13). The fuzz target `kn-ui-core/fuzz/handle.rs` (cargo-fuzz, nightly) feeds arbitrary inputs to `handle`. | p2/29 R17; p8/02 R13 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **One view validator for client and server** (`core-views` in the core, R3). `check.ts` is deleted; corpus cases lose `serverOnly`. | no | Two implementations of one rule set drift; the server's is already pure Rust. |
| C2 | **Sans-I/O core with effects**, not async callbacks into the host (R8). p8/02's foreign traits remain, but as the Rust driver's shape (R15), not the core's. | no | Deterministic fixtures across four runners, no async runtime in WASM, and cancellation and timeouts decided in one place. |
| C3 | **Timeouts enforced by the core's own timers** (R13), with the new setting `ui.core.request-timeout-ms`. | no | Rule 8 cannot depend on each host remembering a timeout. |
| C4 | **No UserPrefs port for the core** (R18): the core reads and writes user settings itself. p8/02 R22's port keeps only device-only state. | no | One implementation of the 500-newest rule and the keys on every host. |
| C5 | **Formatting split** (R33): the core decides the value and kind, the host's ICU draws the glyphs. `format/value.json`'s texts become host tests; the semantic cases (null, rounding, durations, bytes) are also core tests on the fixture locale. | no | CLDR data for every locale would double the WASM, and every host already ships ICU. |
| C6 | **The web runtime renders a tree** instead of reading the controller from React (R32): `ViewRuntime.tsx` keeps its test ids, error boundaries and dialogs, but every prop comes from the tree. | no (same DOM, same test ids) | One logic implementation; the unchanged black-box suites prove nothing changed (§7 PR 3). |
| C7 | **Subscription and idempotency ids from counters**, not `crypto.randomUUID()` (R19, R40). They are unique per session and attempt, never bearer capabilities (realtime.v1 says so already). | no | The core has no randomness (R2); determinism (R35). |
| C8 | **`component.v1` `a11y` gains `labelFrom` and `valueFrom`** (R28), a minor addition. | descriptor contract | Accessibility comes from data on every host, not from each renderer's guess. |
| C9 | **Offline keeps no stale data in the core** (R41); p8/02 R47's banner is host-drawn from the last tree, and never survives a closing event or R40's 10 s. | no | realtime.v1 forbids a last-good tree past them; the network case is a host presentation choice. |

## 4. Not ported / out of this slice

| What | Why | Where it goes |
|---|---|---|
| The setup area's runtime (designers, the view builder's canvas, the inspector) | Authoring is web-only (Craig, 2026-11-27); the builder keeps reading definitions. Its diagnostics call the core's validator through the WASM. | — |
| `@kn/formula` for authoring screens | Its facade's constraints (opaque handles, no AST) serve the formula editor; the runtime no longer needs it. | a later cleanup when the editor moves to `@kn/ui-core` |
| The web URL's list parameter parsing and the shell router | Web host concerns (R47); route matching for native links is `UiCore.matchRoute` with shared vectors. | kn-shell |
| The Kotlin binding's build and runner | No Android renderer yet. | `p8/xx-renderer-android` |
| Native auth, the socket, files and OS services | Host-owned (R9, R43). | p8/02, `p8/xx-native-auth` |
| An offline replica | p8/02 §5 Q3. | a later slice |

## 5. Open questions (answered)

Craig answered all three on 2026-11-28 ("Yes to all"), each as recommended.

- **Q1. Does the web switch (PR 3) need a fallback switch?** **Answer (Craig, 2026-11-28): no**
  (§7 PR 3). PR 3 replaces
  the TS controller in one change and deletes it; a revert is one commit. A runtime switch between
  two runtimes would be conditional wiring (rule 6) and would keep two implementations alive. The
  proof is the unchanged `acceptance/ui-runtime` and `acceptance/ui` suites on both topologies
  before merge, and nightly after.
- **Q2. WASM size budget for every end user.** **Answer (Craig, 2026-11-28): accepted, up to
  4.5 MiB raw / 1.2 MiB brotli (R56)**, loaded once and cached immutably. Every view now needs the core, where
  today only computed fields load the 2.5 MiB formula WASM. A first visit on a slow mobile link
  pays roughly one extra second once; later visits pay nothing. The alternative, splitting the
  formula engine back out as a lazy second module, saves about 1 MiB brotli on views without
  formulas but adds a pending state to any formula binding.
- **Q3. Formatted text from the host's ICU (R33, C5).** **Answer (Craig, 2026-11-28): yes** (R33, C5). A number or date can
  differ in a space character between an iPhone and a browser of different ICU versions (the
  format vectors already normalise U+00A0 and U+202F). Shipping our own CLDR data would make them
  byte-identical at about +1.5 MiB per platform. Users see their platform's native formatting,
  which is what they expect.

Design calls taken here, not questions:
- A top-level `kn-ui-core/` with three crates (R1).
- Reuse `core-views` instead of porting `check.ts` (R3).
- Sans-I/O core with an effect loop, one Rust driver for Swift and Kotlin, one TS driver (R8, R15, R16).
- JSON across both bindings, types generated from the schemas (R20).
- JSON Patch inside a node, structural ops by node id (R31).
- The formula-WASM pattern (committed artifact, CI rebuild and diff) for the core's WASM (R4).
- File bytes never enter the core (R9).
- Three PRs (§7): steps 3 and 4 of the plan land together.
- Security paths limited to the bindings, the egress module and the web driver's host (R60).

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R5 | `cargo build -p kn-ui-core-ffi` for the Apple targets in the `Apple` job (p8/02 R4's `build-core.test.sh › framework has the four slices and the bindings match`); `kn-ui-core-ffi tests::uniffi_scaffolding_matches` | CI (macOS); unit |
| R2 | `scripts/test_ui_core_deps.py › tokio in the core's graph fails`, `› getrandom in the wasm graph fails`, `› current tree passes`; `kn-ui-core tests::public_api_has_no_async` (a `cargo public-api` snapshot) | unit (Guards), negative on purpose |
| R3, C1 | `kn-ui-core tests::view_corpus` runs `view-corpus.v1.json` through the core's admission; `core-views tests::view_validate_budgets_and_pointer_corpus` stays green; `scripts/test_ui_portability.py › no corpus case is serverOnly for a rule the core holds` | unit (shared corpus) |
| R4, R56 | `UI core WASM` job: rebuild equals the committed files, `manifest.json` digests match, raw ≤ 4.5 MiB, brotli ≤ 1.2 MiB, glue ≤ 40 KiB; `packages/ui-core/src/manifest.test.ts › the committed manifest names this commit's sources` | CI; unit |
| R6, R17 | `kn-shell/scripts/check-bundles.test.mjs › the end-user entry imports @kn/ui-core, not @kn/formula`, `› B17 wasm budget`; `packages/blocks/src/web/host.test.ts › each effect reaches its web port` | kn-shell, kn-sdk-web unit |
| R7 | `scripts/test_affected.py › a kn-ui-core change runs ui-core, ui-core-wasm and apple`, `› a core-views change runs ui-core`, `› a render fixture change runs ui-core-wasm and apple` | unit (tooling) |
| R8, R35 | `kn-ui-core tests::handle_is_deterministic` (each fixture twice, byte-equal); the four runners producing the same outputs on every fixture (R54) | unit; conformance |
| R9 | Fixtures `render/effects/*.json`: `› http names a path, never an origin`, `› pick answers carry a handle and the size is checked before any read`, `› upload only to a connect origin`; `kn-ui-core egress::tests::headers_are_the_closed_set` | conformance; unit |
| R10, R39 | Fixtures `render/context/zone-change.json`, `size-class-change.json` (only the moved nodes patched) | conformance |
| R11, R33, C5 | `kn-ui-core format::tests` (null dash, exact rounding half-even, durations, bytes on `x-fixture`); each host on `format/value.json`: `packages/ui-core/src/format.test.ts` (Intl), `KeltaKitTests/FormatTests.swift` (p8/02) | unit; host conformance |
| R12, R14 | Fixtures `render/sources/cancel-on-dependency.json`, `dedup.json`, `concurrency-limit.json`, `late-answer-dropped.json` | conformance |
| R13, C3 | Fixture `render/sources/timeout.json` (the core's timer fires first: `cancel` then the node's error); `acceptance/ui-runtime/tests/core.spec.ts › a source past ui.core.request-timeout-ms shows its error and retries` (the stack's stub route never answers); `acceptance/api/tests/settings.spec.ts › ui.core.request-timeout-ms is a client setting with default 30000` | conformance; black-box |
| R15 | `kn-ui-core-ffi tests::driver_runs_effects_concurrently_without_tokio` (a test `Host`), `::cancel_drops_the_foreign_future`, `::two_threads_outputs_leave_in_the_cores_order`, `::many_threads_inputs_all_arrive_in_order`, `::a_sink_may_call_the_core`, `::a_sink_that_panics_holds_up_no_later_input`; p8/02 `SessionTests › closing a session cancels its pending reads` | unit; Swift unit |
| R16 | `packages/ui-core/src/driver.test.ts › aborts on cancel`, `› timer effects use setTimeout`, `› answers cross as JSON` | kn-sdk-web unit |
| R18, C4 | Fixture `render/prefs/collapse.json` (an `http PATCH /api/me/setting-values` effect; newest 500 kept); `acceptance/ui-runtime/tests/record-pages.spec.ts › section collapse follows the user to a new browser context` stays green | conformance; black-box |
| R19, C7 | Fixtures `render/actions/invoke-module.json` (the idempotency key from the session counter), `invoke-flow.json`, `adapter-unavailable.json` | conformance |
| R20 | Each runner validates every tree, patch and effect it sees against its schema (`jsonschema` in Rust dev-deps, Ajv in TS); `kn-protocol/scripts/ui-core-contract.test.mjs › schemas compile and the fixtures validate` | conformance; protocol unit |
| R21, R22, R23 | Fixtures `render/tree/*.json`; `kn-ui-core tree::tests::ids_are_view_node_ids`, `::slot_assignment_ids_use_a_dot` | conformance; unit |
| R24 | Fixtures `render/bindings/*.json` (each binding kind; missing drops; a required one that takes null is null, `missing-null.json`; a null member is missing, `null-member.json`; pending; invalid is error; required missing with no null in its schema is error); `kn-ui-core tree::tests::no_binding_reaches_props` (a walk of every fixture tree for a `$` member) | conformance; unit |
| R25 | `kn-protocol/scripts/ui-core-contract.test.mjs › every key with a model has a render-models schema`; fixtures per key | protocol unit; conformance |
| R26 | Fixtures `render/unsupported/*.json` (unknown key, other major, authoring key in app, renderer missing) | conformance |
| R27 | Fixtures `render/visibility/*.json`, `render/dialogs/*.json`, `render/record-detail/groups.json` | conformance |
| R28, C8 | Fixtures assert `a11y` per node; `component-contract-vectors.json` gains `labelFrom`/`valueFrom` cases (run by `core-api ui_manifest::tests` and `check-catalog.test.mjs`); p8/02's accessibility snapshot on the same fixtures | conformance; unit |
| R29 | Fixtures `render/events/stale-generation.json`, `unknown-node.json`, `bad-payload.json`, `double-activation.json` | conformance |
| R30 | `kn-ui-core tests::no_secret_in_outputs` (every fixture's outputs searched for the fixture host's token and `Authorization`) | unit |
| R31, R32 | Fixtures `render/patches/*.json` (each op); `kn-ui-core patch::tests::load_more_appends_only`, `::tree_toggle_touches_only_changed_rows`; `packages/blocks/src/view-runtime/store.test.ts › a patch re-renders only the nodes it names` | conformance; unit |
| R34 | Fixtures `render/realtime/content-hash-moved.json`, `stale-patch-dropped.json` | conformance |
| R36 | `kn-ui-core routes::tests` on `kn-protocol/ui/conformance/routes/match.json` (also run by kn-shell's `match.test.ts`, p8/02 R50) | unit (shared vectors) |
| R37 | Fixtures `render/open/*.json` (render checks, `404`, stateInit before sources, control sources first); `acceptance/ui-runtime/tests/admission.spec.ts` stays green | conformance; black-box |
| R38 | Fixture `render/events/sync-and-async.json`; `kn-ui-core-ffi tests::later_patches_reach_the_sink` | conformance; unit |
| R40, C9 | Fixtures `render/realtime/invalidated.json` (`refresh` keeps the tree behind a fresh watch), `access.json` (cancel, clear, fresh watch and render), `reconnected.json`, `recheck-refused.json` (a `404` closes at once), `recheck-bound.json` (cleared at 10 s), `unavailable-backoff.json`; `kn-ui-core core::draft_tests::a_recheck_leaves_typing_alone`, `::a_setup_view_keeps_its_tree_through_a_lost_socket`; `kn-core core-realtime watches::tests::a_user_change_ends_only_that_users_watches`; `record-change-refetch.json`, `manifest-changed.json`; `acceptance/ui-runtime/tests/view-watch.spec.ts` stays green | conformance; black-box |
| R40a | `kn-ui-core core::draft_tests` (create, edit and its old `ETag`, inline edit, lines, composer, state, dialog; dropped on a denial, a `404` or another record; no write-only value) | unit |
| R41 | Fixture `render/sources/network-failure.json` (error with retry, no stale value) | conformance |
| R42 | Fixture `render/close.json` (one cancel per pending effect, unsubscribe, late answers dropped) | conformance |
| R43 | Fixture `render/auth/unauthorized.json` (`signedOut`, no retry); `render/auth/forbidden.json` (denied node) | conformance |
| R44 | `kn-ui-core egress::tests::open_external_refuses_javascript`, `::redirect_rules`, `::upload_origin_must_be_listed`, `::navigate_only_to_manifest_routes`; `acceptance/ui-runtime/tests/routes.spec.ts › an external route opens a new tab with noopener` stays green | unit, negative on purpose; black-box |
| R45 | Fixtures `render/state/*.json`, `render/sources/*.json`, `render/actions/*.json` (every action kind and failure code, retry at index, `stop`, preview inert); the existing `controller.test.ts` cases ported to fixtures in PR 1 | conformance |
| R46 | Fixtures `render/record-form/*.json` (visibility, editable, conversions and client checks, companions, client rules, write set, save errors, warnings, focus) and `render/record-page/sections.json`; `acceptance/ui-runtime/tests/record-pages.spec.ts` and `acceptance/ui/tests/records/*` stay green | conformance; black-box |
| R47 | `kn-ui-core query::tests` on `kn-protocol/ui/conformance/query/list.json` (new: filters, sort, paging, fields, include, `$user`, fixed over user, conditions, precedence, aggregate pairs; written from `sdk/src/query.ts` and `list/*` in PR 1 and run by their TS tests until deleted) | unit (shared vectors) |
| R48 | `kn-ui-core models::tests` on every `kn-protocol/ui/conformance/<control>/` file; the same files in the WASM, Swift and Kotlin runners | unit; conformance |
| R49 | `kn-ui-core rich_text::tests` on `rich-text-vectors.json`; fixture `render/rich-text/paste.json`; `RichTextEditor.test.tsx › paste imports HTML through the core` | unit; conformance |
| R50 | `kn-ui-core theme::tests` (p2/23 order, scale defaults from `theme-scale-defaults.json`); `acceptance/ui-runtime/tests/themes.spec.ts` stays green | unit; black-box |
| R51 (`focus`) | `@kn/blocks` `RecordForm.node.test.tsx › a server refusal focuses its field once the controls are enabled again`, `› a server refusal of a money field focuses its amount's input`; kn-shell `ViewPage.test.tsx › a refused save moves focus to its field` | unit |
| R51 | `scripts/test_ui_portability.py › no blocks logic module remains after the switch` (the R16 guard's targets hold only `web/` and renderers); p8/02 R63's lint | unit; lint |
| R52, R53 | `kn-protocol/scripts/ui-core-contract.test.mjs › every compiled key has ready, pending, error and unsupported fixtures`, `› fixtures use the fixture locale` | protocol unit |
| R54 | The four runners named in R54 | conformance |
| R55 | The jobs themselves; `.claude/docs/ci.md` lists them | CI |
| R57, R58, R59 | `kn-ui-core/benches/core.rs` cases `open`, `form_change`, `list_load_more`, `tree_expand`, `refilter`, `wide_record_answer` (nightly, thresholds); `acceptance/ui-runtime/tests/core-performance.spec.ts` (nightly, Chromium; `performance.measure` around instantiate, open and dispatch); `reports/p2-46-ui-core-performance.md` | nightly |
| R60 | `scripts/test_codeowners.py › the ui-core paths are owned` (CODEOWNERS regenerated by `scripts/codeowners.py`) | unit |
| R61 | `acceptance/ui-runtime/tests/admission.spec.ts › a view refused by the server renders nothing even when the core admits it` (a stub answer edited in the test proxy) | black-box |
| R62 | Fixtures `render/limits/*.json` (oversized answer, malformed frame); `kn-ui-core-ffi tests::a_panic_is_an_error_not_an_abort` (test-only panicking key); `packages/ui-core/src/driver.test.ts › a wasm trap reopens the core`; `kn-ui-core/fuzz/handle.rs` (nightly) | conformance; unit; fuzz |
| C2, C6 | Covered by R8, R15, R32 and the unchanged black-box suites (§7 PR 3: `acceptance/ui-runtime`, `acceptance/ui` on both topologies before PR 3 merges) | black-box |

Every test runs on Kelta Next only.

## 7. Contracts touched

**New**
- `kn-protocol/schemas/ui/render-tree.v1.schema.json`, `render-patch.v1.schema.json`,
  `core-input.v1.schema.json`, `core-effect.v1.schema.json`, `render-fixture.v1.schema.json`.
- `kn-protocol/schemas/ui/render-models/<key>.v1.schema.json`, one per key with a model.
- `kn-protocol/ui/conformance/render/**` (the corpus, R53), `kn-protocol/ui/conformance/query/list.json`
  (R47), `kn-protocol/ui/conformance/routes/match.json` (shared with p8/02 R50; whichever lands
  first adds it).
- Settings seed: `ui.core.request-timeout-ms` (platform and tenant, `client`, default `30000`).
- Generated: TS types in `@kn/ui-core`, Swift types in `KeltaCore` (p8/02), from the schemas.

**Changed**
- `component.v1`: `a11y.labelFrom`, `a11y.valueFrom` (optional; C8); the descriptors that need
  them get minor versions.
- `view-corpus.v1.json`: `serverOnly` removed where the core holds the rule (R3).
- `Cargo.toml`: members, `[profile.ui-wasm]`, uniffi's exact pin. `monorepo/affects.toml` (R7).
  `.github/workflows/ci.yml`: the `UI core WASM` job and the `ui-core` shard.
  `.github/security-paths.yaml` (R60).

**The `ViewSession` FFI** (what p8/02 §9 asks for), in uniffi proc-macro form:
```
object UiCore   { new(context_json) ; manifest(json) ; context(json) ;
                  realtime(frame) ; match_route(path) -> json ; open(target_json, host, sink) -> ViewSession }
object ViewSession { async run() ; dispatch(event_json) -> patch_json ; resize(size_class) ; close() }
trait  Host     { async http(json) -> json ; async upload(json) -> json ; async sleep(ms) ;
                  async confirm(json) -> bool ; async pick(json) -> json ; … ;
                  navigate(json) ; open_external(json) ; toast(json) ; focus(json) ;
                  realtime_send(frame) ; theme_apply(json) ; signed_out() ;
                  format(json) -> string ; plural(f64) -> string }
trait  PatchSink { apply(patch_json) }
```

**Security paths (rule 10).** PR 2 and PR 3 touch R60's paths and wait for Craig's review; PR 2
adds the entries.

**Suggested PR order** (Craig prefers fewer, larger PRs; each is green alone and the web works
after each):
1. **Contracts and fixtures against today's TS** (not security). The schemas of R20–R31, the
   fixture format, the TS projection `toRenderTree(controller)` and its runner, the corpus of R53
   and `query/list.json` written and passing against today's controller and logic modules.
   *Proves:* the contract describes what the web does today. *Web:* unchanged; the projection is
   test-only.

   **What PR 1 recorded** (implementer, 2026-11-28):
   - The TS stand-in core is `kn-sdk-web/packages/blocks/src/testing/renderCore.ts`: today's
     `ViewController` driven through fake ports that turn every read into an `http` effect and
     its guard `timer`, with the projection `toRenderTree` and the patch diff of `render-patch.v1`.
     The scripts are `testing/renderCorpus.ts` (`renderFixtures.ts` the driver); the runner,
     `view-runtime/render-fixtures.test.ts`, replays every file, validates every output and
     checks that the patches build the tree. `KN_WRITE_RENDER_FIXTURES=1` rewrites the corpus.
   - The corpus (71 files): every compiled key in `pending`, `error` and `unsupported`, and in
     `ready` for the 17 keys that need no model or read of their own; open and admission (the
     ack, its timeout, the setup area, control sources first, `stateInit` first, `404`, a refused
     render); every binding kind; visibility; dialogs; a dependent chain, dedup, the concurrency
     limit, a timeout, a network failure, a control error, a cancelled read after a dependency
     change, a module route; every action kind and failure code, retry at the failed index,
     preview's `inert`; dropped events; a view input's `change`; `close`; a `401`; realtime
     invalidation and denial.
   - With the Rust core (PR 2), as `runners: ["core"]` fixtures: the `ready` cases of the 20 keys
     that read or derive data (`kn-protocol/scripts/ui-core-contract.test.mjs` lists them and fails
     once one lands without leaving the list), forms with client rules and companions, a failed
     save's focus, a record page's empty section, `loadMore`, a tree expand, a chart, a stat, a
     date range across DST, a record-change refetch, `manifest.changed`, `resize` and `context`,
     formula bindings and preferences. PR 2 also adds the `render-models/` of those keys; PR 1 has
     the three view inputs' (`{value}`).
   - Not in the core's fixtures: the setup area's recheck after a failed render (kn-shell's
     jittered backoff stays the host's timing).
   - `query/list.json` runs on `@kn/sdk`'s `query`, `list/query.ts` (`aggregatePairs`, new),
     `list/state.ts` and `list/fixed.ts` (the fixed filters' route and user tokens, moved out of
     `RecordList.tsx`), through `list/query-vectors.test.ts`. A refused input is
     `{"refused": true}`; messages are each implementation's own.
2. **The Rust core** (security). `kn-ui-core`, `kn-ui-core-ffi`, `kn-ui-core-wasm`, the Rust and
   WASM runners on the same fixtures and every logic vector, the committed WASM, `@kn/ui-core` with
   its driver, the `UI core WASM` job, the `ui-core` shard, the deps guard, the benches. *Proves:*
   the Rust core equals the TS behaviour, fixture by fixture, and the WASM equals the native core.
   *Web:* unchanged (nothing imports `@kn/ui-core` yet). p8/02 PR 1b can start here.

   **What PR 2 recorded** (implementer, 2026-11-28):
   - The core replays all 71 render fixtures in Rust (`tests/render_fixtures.rs`) and on the WASM
     (`kn-ui-core/scripts/ui-core-wasm-proof.mjs`: 71 files, 325 steps; `@kn/ui-core`'s
     `conformance.test.ts`). Admission (R3) is `core_views::validate`, published, over the served
     catalog (`admission.rs`): tenant facts answer "may exist", field types and collection fields
     are unknown, and a node-local code draws the node as an error. On `view-corpus.v1.json` it
     refuses exactly what `check.ts` refuses; the four cases still marked `serverOnly` (two
     aggregate field types, two record actions) need server facts.
   - Egress (R44, R60) is `src/egress/`: the only builder of `http`, `navigate` and
     `openExternal` effects. `navigate` needs a route the manifest lists, so the runtime's
     flattened manifest gains `routes` (names or `{name}`); `actions/navigate.json` lists its one.
   - The WASM is 2,950,041 bytes raw, 502,944 brotli (R56). The committed build is CI's (Linux
     x86_64): Cargo hashes rustc's verbose version, host triple included, into every crate's
     symbols, so a build on another host differs in its bytes, though not in what it does.
     `build-wasm.sh` remaps the cargo registry path so no home directory reaches the module. uniffi is pinned at `=0.32.2`
     (0.33.0 was under the 7-day release age); its MPL-2.0 crates are `deny.toml` exceptions.
   - The deps guard (`scripts/ui_core_deps.py`) reads `cargo tree -e normal`, not `Cargo.lock`
     (the lock unifies features across the workspace and over-reports). It needs cargo, so it runs
     in the `UI core WASM` job; its unit tests run in Guards.
   - Smaller than R4–R15 ask, for PR 2b: `handle` takes `now` as RFC 3339 text; the FFI has the
     three calls and `CoreError` only (no `Host` foreign trait, no async `ViewSession`); the TS
     types are hand-written; the `Apple` job does not build the core yet.
   - **PR 2b** (security): the models and `runners: ["core"]` fixtures of the 20 keys
     `ui-core-contract.test.mjs` lists (`READY_WITH_THE_CORE` shrinks as each lands), forms with
     client rules and companions, `loadMore`, tree, chart, stat, a DST date range, a record-change
     refetch, `manifest.changed`, `resize` and `context`, `$formula` bindings, preferences, the
     remaining logic vectors, the benches, the fuzz targets, the `Host` trait and `ViewSession`,
     the upload and `openExternal` emitters, and generated TS types.

   **What PR 2b recorded** (implementer, 2026-11-29):
   - **Coverage.** 99 render fixtures (29 of them `runners: ["core"]`) pass in Rust and on the
     WASM, and `READY_WITH_THE_CORE` is empty: every key's model is the core's
     (`render-models/<key>.v1`). The WASM is 2,877,353 bytes raw, 718,193 brotli, inside R56's
     budget; `--remove-name-section` dropped its 2.3 MiB name section.
   - **Contract additions.** `Idempotency-Key` joins the http header set. `files.pick` takes
     `digest: "sha256"` and answers `sha256`. `files.save {id, path, name, maxBytes, timeoutMs}` is
     answered like a request; the host downloads the path, so bytes never enter the core.
     `upload`'s timeout is 600 s, and its 401 is not a sign-out. `open`'s target takes an optional
     `query`. The host context gains `appearance {mode, density, prefersDark}`, and `theme.apply`'s
     `resolved` is fully specified. Date styles gain `time`, `monthDay`, `monthYear`, `year`,
     `weekday` and `full`.
   - **The flattened manifest.** It carries `settings` (`edge.connect-origins`, `ui.tree.state`,
     `ui.list.mode-choices`), `principal {id, permissions}`, `routes: [{name, path}]`, `theme` (the
     `ui-themes` row or its attributes) and `messages`. A `manifest.changed` frame re-reads
     `/api/ui/manifest`: one read at a time, read again if a change arrives mid-read, and a failed
     read keeps the installed manifest.
   - **Moved into the model.** Confirmations (a list's delete, a table's row action) live in the
     model rather than in a `confirm` effect. Tree key presses, its row window and its search are
     the core's. `filterText` is debounced by the core (300 ms); `search` is debounced by the
     renderer. Chart ticks are width-free, because the core knows no pixels (R51). Hiding a legend
     entry is a core event (`toggleSeries`), so the y domain follows it.
   - **Order.** A serde_json map's order depends on the build: cedar-policy-core turns on
     `preserve_order` in the workspace. So the core never relies on it. JSON it hands out as text
     (a read's dedupe key, the rich-text control) is written with sorted members
     (`json::canonical`). Trims past a cap (`ui.tree.state` past 200 trees, `ui.layout.collapsed`)
     drop the smallest keys, not the oldest as the web did. Route ties go to manifest order; the
     shell breaks ties by chrome group, then row.
   - **$formula** runs on core-formula, each input typed as admission types it. The compile cache
     holds 256 formulas per view, and a null input leaves the binding missing. There is no
     compile-error fixture because admission refuses such a view.
   - **Theme (R50).** `UiCore::theme()` (WASM `theme()`, FFI `theme()`) is the look at start.
     `theme.apply` goes out only when an input changes the look, so the earlier fixtures are
     unchanged. Scale and chart are always complete (`theme-scale-defaults.json`).
   - **Rich text (R49).** A paste is the pure call `importHtml` (FFI `import_html`); the editor
     inserts the result at its cursor. The control holds JSON text, and a refused document fails
     at submit with `blocks.check.pattern`.
   - **Routes (R36).** `matchRoute(path)` (FFI `match_route`) follows React Router's rules.
     `ui/conformance/routes/match.json` (19 cases) also runs through React Router in
     `kn-shell/src/router/match.test.ts`.
   - **`resize`** stores the size class and patches nothing, since no node lays out by size class
     yet.
   - **FFI (R15).** There is one foreign `Host` per core, with generic calls `answer(effect)`,
     `send(effect)` and `now()` rather than a method per effect kind, plus a `PatchSink`. `attach`
     comes first, then the async `run`: a loop that keeps effects in flight concurrently and drops
     the foreign future when `cancel` arrives. A `ViewSession` per open view provides `dispatch`,
     `resize` and `close`. The tests run on a `futures` LocalPool, without tokio.
   - **TS types** are generated from the schemas (`@kn/protocol`: RenderTree, RenderPatch,
     CoreInput, CoreEffect and one `RenderModel<Key>` per model). A definition that is only a
     `$ref` now aliases its target. `@kn/ui-core` re-exports them.
   - **Fuzz (R62)** is `tests/fuzz_handle.rs`, not cargo-fuzz, which would need a nightly toolchain
     and libFuzzer. It replays every fixture with seeded mutations of one input, 40 rounds on each
     push and 2,000 nightly. It found three panics from indexing a JSON map that lacked a key, all
     fixed.
   - **Benches (R57, R58).** All five cases are in one file, `benches/core.rs`, not five; CI's
     nightly job `UI core benches` enforces the thresholds; the timings are in
     `reports/p2-46-ui-core-performance.md`. Three changes made the targets reachable: the settle
     loop projects without models, sources reach the models borrowed, and cell texts are memoized.
     **Design call for review:** `list_load_more` is held per input (the event to its patch, then
     the page's answer to its patch: 5.6 and 5.0 ms here). `kn.data-table` draws every row, so the
     two together take 10.6 ms. A row window in the table's model, as `kn.tree` has, would bring
     the pair under 8 ms; that is a model contract change, so it waits for its own PR.
   - **Still for PR 3:** the web host lacks `theme.apply`, `upload`, `files.*` and `focus`, and
     the `Apple` job does not build the core yet.
3. **The web switch and the deletion** (security). `ViewRuntime.tsx` renders the tree from a node
   store; the blocks take props and models from it; every effect runs through the web host; the
   TS controller, `check.ts`, `values.ts`, `aggregate.ts`, `formula.ts`, `fields.ts`'s rules,
   `clientRules.ts`, `section-content.ts`, `list/query.ts`, `list/state.ts`'s rules, the models in
   `tree/`, `chart/model.ts`, `stat/`, `date-range/`, `format/`, `richText.ts` and `html.ts` are
   deleted, with the TS runner and the projection. *Proves:* `acceptance/ui-runtime` and
   `acceptance/ui` green on both topologies with no test changed. *Web:* one switch with no fallback
   toggle (§5 Q1, Craig 2026-11-28), revertible as one commit. Steps 3 and 4 of the plan are one PR so the deleted code can never drift
   from the core.

   **PR 3's plan** (implementer, 2026-11-29; for Craig's review before the code). The spec does not
   settle what the shell does around a view. Each question below has a recommendation:
   - **Q1, the route pages.** The route kinds `kn.record-list`, `kn.record-detail` and
     `kn.record-form`, and the hierarchy page (`kn-shell/src/pages/blocks.tsx`,
     `HierarchyPage.tsx`), mount those blocks directly, outside any view, from a route row's
     `params`. If the blocks' TS logic is deleted, those routes need the core too. *Recommended:*
     add a core open target `{component: {key, props}}`. It is one node with literal props,
     admitted against the catalog with no render read and no watch, because the route row was
     already authorized by the manifest. Every page then renders through the same tree, and the
     deletion is whole. *The alternative* keeps those pages on TS blocks until their routes become
     seeded views. That leaves two implementations of each record block, which is the drift PR 3
     exists to end.
   - **Q2, safe mode.** In safe mode (p2/41), a view's render read is
     `GET /api/ui/safe/views/{name}`, with no watch, and it is re-read every
     `ui.manifest.recheck-seconds`. *Recommended:* a context flag `safeMode: true`. The core then
     reads the safe path, sends no `view.subscribe`, and re-reads on a core timer at the recheck
     interval. Both the path and the interval come from the manifest.
   - **Q3, host blocks.** The shell's own blocks (`kn.documents`, `kn.file-input`, p6/09 C18),
     module blocks and setup-bundle blocks (p2/41) are code that only the web has. *Recommended:*
     the core draws them as ordinary nodes, with resolved props and no model. The web renders
     them with today's components, which keep their own reads through `ApiClient`. Native draws
     them as unsupported (R26). A host block is listed in the catalog with `renderers: ["web"]`.
   - **Q4, drafts and preview.** A setup view's drafts (p2/41) stay a web concern: block-local
     values kept by the host, which the core never sees. Preview is the core's `open {preview}`.
   - **The node store.** `ViewRuntime` takes a session from one `UiCore` per workspace, created by
     the shell at boot with its WASM compile started early (R57). It keeps the tree in a store
     that patches update, `useSyncExternalStore` per node, and renders each node through the
     registry with `{props, model, slots, a11y, busy, dispatch}`. The blocks become
     presentational. Their DOM, test ids and texts stay as today, so `acceptance/ui-runtime` and
     `acceptance/ui` run unchanged.
   - **The view gate** (`realtime/viewGate.ts`) is replaced by the core's open, watch and
     re-admission (R37, R40). The shell's realtime provider forwards the core's `realtime.send`
     frames and feeds received frames back to it.
   - **Order of work**, all on one branch, landing as one PR:
     1. The web host's remaining effects: `theme.apply`, `upload`, `files.*` and `focus`.
     2. The node store and `ViewRuntime`.
     3. The layout and input keys.
     4. Each model key in turn.
     5. The route pages (Q1).
     6. The deletion.
     7. The acceptance suites on both topologies.

   **What PR 3 recorded** (implementer, 2026-11-29):
   - **The switch.** The web draws every view through the core. `@kn/ui-core` gains `CoreRuntime`
     (one per workspace: the driver and one `TreeStore` per session). `@kn/blocks/view-runtime`'s
     `CoreView` opens a session and `NodeView` draws each node through the registry, read per node
     with `useSyncExternalStore`. Each key has a Node component in `registry.tsx` that takes
     `ViewComponentProps<Model>`. kn-shell's `views/CoreRuntimeProvider.tsx` loads the core with
     the catalog, the manifest document, the context and the messages, and is its `Host`.
     `realtime/coreBridge.ts` carries the core's frames on the tab's socket.
   - **Deleted.** `ViewRuntime.tsx`, `controller.ts`, `aggregate.ts`, `sections.ts`,
     `sourcePort.ts`, `statePort.ts`, `state.ts`, `flow.ts`, `module.ts`, `render.ts`, `clock.ts`,
     `section-content.ts`, `menuTree.ts`, `chart/model.ts`, `stat/delta.ts`,
     `interval-tree/tree.ts`, `upload-button/upload.ts`, `module-route-button/call.ts`, the TS
     stand-in core (`testing/renderCore.ts`, `renderFixtures.ts`, `renderCorpus.ts`), the test ports
     (`testing/sources.tsx`, `testing/statePort.tsx`) and their conformance symlinks. In kn-shell:
     `realtime/viewGate.ts`, `pages/viewReads.ts` and `views/adapters.ts`.
   - **Core additions.** Open targets `{component}` and `{definition}`, and options `area`,
     `preview` and `sizeClass` (R37). The input `messages` (R36). The constructor flattens a served
     manifest (R36). The context `safeMode` (R10, R37). The effect `recordAction` (R25). A chart's
     `select` writes `selectState` (R29). Model members the blocks needed: a text input's
     `maxLength`; a form control's `writeOnly`, `keepsBlank`, `decimal` and a create's currency
     companions; a detail's record, actions, `systemCollection`, `trackHistory` and favorite; a
     form error's `what`.
   - **Decisions.**
     - *Route pages stay standalone in PR 3.* The shell's route pages (`pages/blocks.tsx`,
       `HierarchyPage.tsx`) still mount `@kn/blocks`' standalone `RecordList`, `RecordDetail`,
       `RecordForm` and `Tree`, with their TS logic. The `{component}` target exists for them but
       is not used yet (since [p8/34](../p8/34-route-list-on-core.md) the list route page uses it,
       and the standalone views list is deleted). Q1's deletion is therefore not whole: the logic modules those blocks read
       (`fields.ts`, `clientRules.ts`, `list/`, `tree/`, `date-range/`, `format/`, `richText.ts`)
       stay until the route pages move.
     - *Setup blocks load lazily per key.* `pages/viewBlocks.ts`'s `setupRegistry` loads each
       setup block through the bundle loader the first time a node of its key is drawn. The setup
       bundle's contracts are copied into `src/views/setup-compiled.json` by `scripts/catalog.mjs`,
       which also checks it, because `src/**` never imports `mfe/**` (B7).
     - *Drafts go through the host's draft port* (Q4): `ViewDraftContext`, `useNodeDraft` and
       `memoryDrafts` in `view-runtime/drafts.tsx`. The core keeps its own blocks' drafts (R40a), none of a host block's.
     - *Uploads are bridged through `UploadPickContext`.* The block's own hidden input hands the
       chosen files to the host's `pickFiles`, which answers the core's `files.pick` with them, so
       a test's `setInputFiles` still works.
     - *The setup chrome* (`SetupHost.tsx`) opens `core.chrome.setup` as a core session; the core
       re-admits it each recheck tick. The fallback frame opens the view again after the interval,
       and a 404 after the view was open shows not-found.
     - *The builder's preview* opens a `{definition}` target with `preview: true`.
       `@kn/shell-api`'s `ViewBlocksProps` is now `{area, base?, children}`.
   - **What the switch's tests found** (2026-11-29):
     - The shell's end-user graph (kn-shell B5) stays out of the view registry: `CoreRuntimeContext`
       and `UploadPickContext` are modules of their own (`view-runtime/runtime.ts`,
       `upload-button/pick.ts`), and `kn.record-detail` draws its child nodes through
       `ChildNodeContext`, the `NodeView` that `CoreView` provides, not by importing `CoreView`.
       With the core's runtime in the entry the graph measures 1,028,321 bytes (main: 986,409),
       inside the 1,048,326 budget, which stays.
     - The shell passes its effective `client` settings to the core as the manifest's
       `settings` member (`coreManifest` in `CoreRuntimeProvider.tsx`), at load and with every
       manifest or settings change: the served manifest carries none, and the core reads
       `ui.manifest.recheck-seconds` there. A flat manifest input keeps the installed `messages`
       unless it has its own, as a served one does (fixture `context/messages.json`).
     - A root `VIEW_UNAVAILABLE` is `retryable` (a local target's refusal is not), and `$retry` on
       `$root` with no `source` opens the view again under a new generation and a fresh watch
       (p2/41: `view-error` with Retry; fixture `open/retry-reopens.json`).
     - Setup views keep their tree on `view.unavailable` and re-read in place on `refresh` and
       `resync` (R40; fixtures `realtime/setup-unavailable.json`, `realtime/setup-resync.json`);
       after `view.unavailable` both an app view and a setup view watch again only after a
       backoff (`realtime/unavailable-backoff.json`). Without them the web's bridge, which refuses every watch at once when there is no socket,
       spun the core and the bridge in a microtask loop.
     - A failed lazy load of a setup block is loaded anew by its Retry (`pages/viewBlocks.ts`:
       `lazy` keeps a rejection for good).
     - A view route with an assigned page slot keeps the top nodes it read after its own session
       closes (`useTopNodes` in `ViewPage.tsx`), so the slot does not fall back to the view it
       replaced.
     - A view's blocks read through the core. A record page with an assigned view read
       `field-types`, its definitions and the record twice (the page's own reads and the core's);
       since the record-page requests fix, the page around the view reads only what the core does
       not (R14, R17).
     - A setup block's table role (`cell` for `kn.quota-column` and `kn.audit-column`) is data in
       the bundle's `exposes.json`, copied into the compiled contracts by `scripts/catalog.mjs`, so
       `setupRegistry` places the cell before its code loads (a wrapper `div` inside a `tr` broke
       the table). `src/views/setup-compiled.json` is now outside biome's formatter, like the other
       generated `compiled.json` files, so `catalog.mjs --check` holds.
   - **Behaviour changes.** A module route's redirect opens with `replace: true` (before: no
     replace). A data table has one confirm per table, not one per action (same test id).
   - **Open gaps** (for later PRs):
     - `kn.tree`: the Move to… dialog still draws the self-fetching `Tree`, because the model has
       no target picker. A drop is offered on any node of a movable level: the model has no
       descendants per row, and the core drops a move under a descendant silently.
     - A `hierarchical` reference is a flag only: it draws the search combobox, with no tree
       picker. A reference id the core cannot label shows the id.
     - `kn.record-input`'s and the reference combobox's 300 ms debounce stays on the web
       (`Combobox`); so does `kn.tree`'s search debounce.
     - A list cell's tooltip is its display text, not the raw value.
     - `kn.menu-tree`'s descriptor has no loading or error test ids, so its Loading story was
       dropped.
     - Field editors (`FieldEditor`, `kn.file-input`) get no form context inside a core form: a
       host block cannot draw an editor in place of a control.
     - p2/41 drafts of a core-held form's values: the web no longer holds the values, so it cannot
       keep or restore them.
     - Closed (2026-12-29): the host moves focus after the re-enabling patch is drawn (R51,
       `@kn/blocks`' `focusNode`). A `focus` effect arrives in the same output as the patch that
       clears `saving`, and a disabled control takes no focus.
     - `kn.favorite-toggle` with no `route` draws nothing (the model has no current-page link).
     - `kn.tree`: a root-list failure draws `tree-error` outside the section, and
       `aria-activedescendant` is set only while the focused row is in the window.
     - Test harness: `renderCoreView` passes no locale, so texts are the fixture locale's; the fake
       server's client has no session, so `client.moduleRoute` refuses every call
       (`module-route-button/coreModules.ts` works around it).

## 8. Docs to update

- `kn-ui-core/CLAUDE.md` (new): the crates, the effect loop, the drivers, the fixtures, the
  commands, the WASM rebuild.
- Root `CLAUDE.md` → Repository layout: the `kn-ui-core/` row. `.claude/docs/ci.md`: the
  `UI core WASM` job, the `ui-core` shard, the deps guard.
- `kn-sdk-web/CLAUDE.md`: `@kn/ui-core`, the view runtime as a renderer, the deleted modules.
  `kn-shell/CLAUDE.md`: the WASM budget B17 and the boot-time compile.
- Specs: ops/ui-portability H3 and R32 (done by this slice); p8/02 → W3 row (this PR), §2.D R21
  and R22 (the core holds no token; no UserPrefs port, C4), R47 (C9), §9 (answered by §7 here);
  p2/42 C10, p2/43 R15–R33, p2/44 R1, p2/45 R46 (models in the core); p2/29 → the runtime is the
  core.
- Inventory: `shell.ui-core` (new, this PR); `shell.ui-portability`'s note (H3); the tests of each
  row when §6 is green.
- `specs/p2/README.md`: row 46 (this PR). This status line.
