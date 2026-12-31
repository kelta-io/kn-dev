# P8.08 — kn-mcp view app: Kelta views drawn inside the agent's client (MCP Apps)

> **Status:** 🟡 Built and merged ([#926](https://github.com/kelta-io/kn-dev/pull/926), 2026-12-01, after Craig's review: R1–R23 built; R6a passed on Claude Desktop, claude.ai not yet run; the black-box cases passed on a local all-in-one stack on 2026-12-07 and are the Phase 8 gate list's, after four defects found there were fixed, §10). Draft (extractor, 2026-12-01; revised three times the same day for the reviewer bot's
> three reviews on kelta-io/kn-dev#923, answered in §9); §5 answered by Craig (2026-12-01). **Security slice:** kn-mcp's crates are
> a security path whole (spec p5/14 C24), the new `@kn/mcp-view` package decides which effect of
> the UI core reaches which capability of a third-party host, and R15 adds a call to kn-sdk-rust's
> `kn-module` platform client. Craig reviews this spec, and its code PRs never auto-merge
> (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/`, `kn-sdk-rust/` (`crates/kn-module/`),
> `kn-sdk-web/` (new `packages/mcp-view/`), `kn-protocol/` (`modules/kn-mcp/`, `schemas/mcp/`,
> `ui/mcp-view/`), `kn/` (its dockerignore), `monorepo/`, `.github/`, `acceptance/platform-modules/`,
> `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a
> different session (CLAUDE.md → Spec workflow)
> **Reference:** none for the mechanism. Today's Kelta has no way to show its UI inside an agent's
> client; its in-app AI chat (`ai.chat`, dropped 2026-11-17) answered in markdown. The job comes from
> how Kelta's users work today: they ask Claude Desktop about Kelta data next to their other
> sources, and get tables and numbers back as text. Every claim about kn-dev was checked at
> `51ab17cb` (`main`, with p8/04–p8/07 merged).
> **External standard:** the MCP Apps extension, `io.modelcontextprotocol/ui`, SEP-1865,
> specification `2026-01-26` (Stable), `github.com/modelcontextprotocol/ext-apps`
> `specification/2026-01-26/apps.mdx`. Its terms are used as defined there: host, View, UI resource,
> tool visibility, host context.
> **Amended by p8/41** ([kn-dev spec p8/41](41-mcp-small-tool-list.md), 2026-12-30): R2: `definition` is listed short; `describe_tool` answers the view language (R2, R3).

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. Spec p5/14's rules
C8–C19 (transport, bearer tokens, per-request catalog, results, settings, limits, telemetry) bind
every tool this slice adds unless a rule here says otherwise. "Tag", "tier" and "agent surface" are
p8/04's terms; "operation tool", "claimed operation", "gate" and "toolset" are p8/05's. "Core",
"effect", "session", "definition target" and "render tree" are p2/46's.

## 0. Why

Users prefer to use Kelta from Claude Desktop rather than from an in-app chat: the agent combines
Kelta with their other sources. That is why `kn-ai` was not built (ROADMAP → Decisions,
2026-11-17), and why p8/04–p8/07 made every Kelta operation an agent tool with an OAuth sign-in.
Today those tools answer in JSON, and the agent turns it into markdown. A list of 40 tickets becomes
a wall of text, a time series becomes a table of numbers, and nothing can be clicked.

MCP Apps lets a server return real UI: a tool names a `ui://` resource, the host draws it in a
sandboxed iframe, and the iframe talks to the host over `postMessage`. Kelta already describes all
of its runtime UI as data. A view is a `view.v1` definition of catalog blocks, and one Rust core
(`kn-ui-core`, p2/46) turns it into a render tree that the web, Apple and watch renderers draw.
This slice adds one more host for that core: a View that runs inside the agent's client. The agent
writes a small view (a `kn.chart` over an `aggregate` source, a `kn.data-table`, `kn.stat` tiles),
calls `show_view`, and the user sees a live, interactive Kelta block in the conversation. Every read
in it goes through kn-mcp as that user.

This is the A2UI idea done with Kelta's own parts. The agent sends a declarative UI description,
and the client draws it from a trusted component catalog. The description is `view.v1`, the catalog
is Kelta's, and the checks are the ones a saved view gets.

**This slice's Views read; they do not write** (R14.4, §5 Q4). A View filters, sorts, pages, picks a
range, expands and drills through, and every one of those is a read. Writes from a View are a later
slice, because their buttons are model-written (§9 B4).

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| A sans-I/O UI core that opens a **definition target** (an unsaved `view.v1`), admits it against the served catalog, and asks its host for every read as an `http` effect | p2/46 R37 (`open {target: {definition}}`), R43 (auth stays in the host), R44 (the URL policy is the core's); `kn-sdk-web/packages/ui-core` (`loadUiCore`, `createDriver`, `Host`) | the View's whole runtime (R8–R12) |
| The web renderer of the render tree | `@kn/blocks` view runtime (`CoreView.tsx`, `registry.tsx`), `compiled.json` | drawing the tree inside the View (R8) |
| The caller-independent view checker, a pure crate | kn-core `core-views` (no I/O; already a dependency of `kn-ui-core`) | checking the agent's definition before the View opens it (R3) |
| The per-request catalog, the generated operation set and the claimed operations | kn-mcp `catalog.rs`, `operations.rs` (`Operations::of`, `CLAIMS`), p8/05 C4–C8 | deciding exactly which reads the View may relay (R14) |
| `kn-protocol/generated/agent-operations.json` (every operation's method, path template and tag) | p8/04 R6 | matching a relayed request to one operation (R14) |
| A committed browser build checked by a CI rebuild | `@kn/ui-core`'s `wasm/` and the `UI core WASM` job (p2/46 R55) | the View's single HTML file (R7, R21) |
| The public base URL | the platform setting `platform.public-base-url` (kn-mcp `settings.rs`) | the workspace link in the text result (R4) |

### Terms

| Term | Meaning |
|---|---|
| view app | kn-mcp's one UI resource, `ui://kn-mcp/view`: a single self-contained HTML document built from `@kn/mcp-view` (R6) |
| view tool | the tool `show_view`, which a model calls to show a definition (R1–R5) |
| relay tool | the tool `view_request`, which only the view app calls: one platform `GET` as the caller, for the core's `http` effect (R13–R17) |
| relayable operation | an operation the relay admits for this caller in this request (R14) |
| host policy | the CSP and iframe sandbox a target host actually applies to a View, as recorded by R6a |
| excluded blocks | the runtime blocks the view app does not draw, because they need a port it does not offer or they write (R9) |

## 1. Scope

Inventory rows: `mcp.view-app` (new), `mcp.agent-parity` (the agent surface gains the two tools).

kn-mcp lists a view tool `show_view` whose `_meta.ui.resourceUri` names the view app. An agent passes
a `view.v1` definition. kn-mcp checks its structure against the caller's collections and returns
the checked definition with the caller's permissions. A host that supports MCP Apps draws the view
app, which opens the definition in `kn-ui-core` (WASM) and draws it with Kelta's web blocks. Each
read the core asks for goes out through the host as a call of the app-only relay tool
`view_request`. kn-mcp admits the call only when a tool in the caller's own catalog already serves
that read, and sends it as the caller. The view app holds no token and opens no network connection:
its CSP has no `connect-src` (R6). A host without MCP Apps gets a text result that says what was
shown.

The build starts with a gate (R6a): before any kn-mcp code, a spike records the policy that Claude
Desktop and claude.ai apply to a View, and proves that `kn-ui-core`'s WASM compiles under it. If it
does not, the slice stops and Craig decides (§5 Q2).

Out of scope:

- **Writes from a View** (record forms, record actions, flow runs, module actions): a later slice
  with a confirm whose text kn-mcp fixes (§5 Q4);
- **Saved views by name** (`{view: key}`): `renderUiView` refuses a delegated token (p5/01 C11), and
  changing that is a core-authz decision of its own (§5 Q1). Built by [p8/10](10-mcp-saved-views.md)
  with three agent reads of their own (`renderUiView` keeps refusing);
- **Navigation into the workspace**: route keys come from the UI manifest, which no agent reads
  (`getUiManifest` is tagged `never` `transport`). An `openExternal` link still opens through the
  host (R11). [p8/10](10-mcp-saved-views.md) R18 links an admin-written page into the workspace;
- **Realtime updates, uploads, downloads, the scanner, location, ink, remote images and maps**:
  the view app offers none of them (R9, R11);
- **A "save as page" button**: the agent saves a shown definition through the config tools it
  already has (`plan_config` with a `ui-views` item, p5/15). R4's text says how;
- MCP prompts (p8/07 C20 stands), and the in-app chat (not planned).

New black-box cases are `acceptance/platform-modules/tests/mcp-view.spec.ts` (`forSlice('p8/08')`):
JSON-RPC cases, plus browser cases that host the view app in a test page acting as the MCP Apps
host under the recorded host policy (R23). No earlier gate suite moves. The Phase 8 gate list gains
the file.

## 2. Behavior to keep

The jobs a user does today with an agent connected to kn-mcp, which this slice must not break.

| # | Rule | Reference |
|---|---|---|
| K1 | Every tool acts as the caller through the delegated token: what the user cannot read or do, the agent cannot either. A call the relay makes is one more such request, never a wider one. | p5/14 C10–C13; p5/01 C11 |
| K2 | The catalog is built per request from the caller's view, and nothing is kept between requests. | p5/14 C11 |
| K3 | A `plan`-tier operation is never called directly, and a security-area operation is never a direct-call tool unless it is tier `read`, whatever the tags say. | p8/05 C8 |
| K4 | A tool result is bounded by `max-result-bytes`; a larger one is the tool error `RESULT_TOO_LARGE`. | p5/14 C16 |
| K5 | A view's data is read through the record API as the signed-in caller; a definition holds no data and runs no code. | p2/29 E2, p2/46 R43 |

## 3. Deliberate changes

### The view tool

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **Listing.** `tools/list` includes `show_view` for a caller whose non-system read enum (p5/14 C11, `catalog.rs:491`) is not empty. Its `_meta` is `{"ui": {"resourceUri": "ui://kn-mcp/view"}}`, with `visibility` left at the default `["model", "app"]`. Annotations: `readOnlyHint: true`, `openWorldHint: false`. Its description says what a view is, names the blocks the view app draws (R9), says Views only read, and points to `kn://docs/view-app`. | yes | MCP Apps → tool linkage. kn-mcp is stateless (K2), so it cannot remember whether `initialize` offered the extension: it always sends `_meta`, and a host without the extension ignores it (C1) |
| R2 | **Input.** `{definition, title?, params?}`. `definition` is a `view.v1` object, `title` a string of 1–120 characters (default: "Kelta view"; `view.v1` has no title member), and `params` an object of string values (`$route` values the definition binds). The schema is kn-protocol's `view.v1` dereferenced once per process, as p5/15 C4 does for the config schemas. Any other member is `INVALID_ARGUMENT`. | yes | One input shape: a model that writes views writes one document |
| R3 | **Check.** A definition over the module setting `max-view-bytes` (integer 4096–262144, default 65536) is `INVALID_ARGUMENT` without a check. Otherwise kn-mcp runs `core-views`' checker with these inputs: <ul><li>`published: true`, so an unresolved source is an error, not a draft's warning (`core-views definition.rs:67-76`);</li><li>area `app`, required renderers `["web"]`, the default `ui.views.*` limits;</li><li>a `Catalog` implemented in kn-mcp (`view.rs`): components from `kn-protocol/ui/mcp-view/catalog.json` (R9), in the shape `Descriptor::from_record` reads (`key`, `version`, `propsSchema`, `placements`, `renderers`, `slots`, `events`, `bundle`); collections and their fields from the caller's **non-system** read enum and the collection definitions the catalog read already holds; field types from those definitions' `type` names; no routes, adapters, flows or module routes, so a definition that names one fails.</li></ul> On top of the checker, kn-mcp refuses, at its pointer, a `module-route` source, any action of kind `navigate`, `submitForm` or `invoke`, and a `kn.data-table` with `rowActions` (`VIEW_ACTION_INVALID`), because Views only read (R14.4). Row actions would be inert anyway: they need the manifest's routes, and the View has none (R10, `row_actions.rs`). Any failure is the tool error status `422`, code `VIEW_INVALID`, with one error per diagnostic: its `code` (`VIEW_SOURCE_UNRESOLVED`, `VIEW_SOURCE_INVALID`, `VIEW_COMPONENT_UNKNOWN`, `VIEW_ACTION_INVALID`, …, as the checker names them) and `source.pointer` into `definition`. | yes | A model fixes what it can see. The View would refuse the same definition (p2/46 R37 `VIEW_UNAVAILABLE`), but the model never sees what the View shows. The caller-dependent checks stay where they are: a hidden field is the node's `denied` error inside the View (p2/46 R43) |
| R4 | **Result.** On success, `structuredContent` is `{"kind": "kn-view", "contractVersion": 1, "title", "definition", "params", "workspace": {"origin", "slug"}, "permissions"}`. `definition` is as checked, and `permissions` is the caller's `GET /api/me/permissions` document, which the catalog read already holds (the meet, p5/01 C11). `content` holds one text block: the title, one sentence that the view loads its data in the client as the user, a link to the workspace (`{platform.public-base-url}/{slug}/app`), and how to keep it as a page (call `plan_config` with a `ui-views` item holding this definition). The result holds no record data. The whole result is bounded by `max-result-bytes` (K4): a definition plus a permissions document over it is `RESULT_TOO_LARGE`. | yes | The View reads its own data (R12), so the result carries no rows the model did not ask for. The MCP base spec does not keep `structuredContent` out of the model's context, so a host may show the model the definition and the permissions: the definition is the model's own, and the permissions are the caller's meet, which the tool list already reveals (each tool is listed by the meet), so this is accepted even where the `me` toolset (`getMyPermissions`) is switched off (§9 round 2 N5). Carrying the permissions means the View boots with no relay call (§9 N3). A host without MCP Apps shows the text (C1) |
| R5 | **No state.** `show_view` writes nothing, keeps nothing, and makes no platform request beyond the catalog read every call already makes. Showing the same definition twice is two independent Views. | no | K2 |

### The view app

| # | Rule | Visible? | Why |
|---|---|---|---|
| R6 | **The resource.** `resources/read` of `ui://kn-mcp/view` answers one content item: `uri`, `mimeType` `text/html;profile=mcp-app`, `text` the view app's HTML, and `_meta` `{"ui": {"csp": {"connectDomains": [], "resourceDomains": [], "frameDomains": [], "baseUriDomains": []}, "prefersBorder": true}}`. The bytes are the same for every tenant and caller, and are compiled into kn-mcp (`include_str!` through a link, R21). `resources/list` does not list it, and `resources/templates/list` does not change. Any other `ui://` URI is JSON-RPC `-32002` (`RESOURCE_NOT_FOUND`, `transport.rs:56`). | yes | MCP Apps → UI resources. Empty domain lists ask for nothing beyond the host's default, which has `connect-src 'none'`: the View cannot reach any server, Kelta's included, so its only I/O is the host's proxied `tools/call` (C2) |
| R6a | **The host policy gate.** The first PR of the build is a spike, before any kn-mcp code. It serves a minimal MCP App that compiles a 1 KiB WASM module and `kn-ui-core`'s committed WASM, in Claude Desktop (from a local MCP server) and in claude.ai (which reaches only a remote HTTPS server: a kn-mcp test deployment the implementer names in the PR, never in the repo, rule 0). It records in §10 of this spec, for each host: the CSP the View's document gets, the iframe `sandbox` and `allow` attributes, whether `WebAssembly.compile` succeeds, and whether `data:` fonts load. The extension's default CSP has `script-src 'self' 'unsafe-inline'` and no `'wasm-unsafe-eval'`, and Chromium refuses WASM compilation under such a policy. So the build continues only if at least one of the two hosts compiles the WASM. On a host where `loadUiCore` fails, the View shows the error state "This client cannot draw Kelta views yet", and the tool's text result (R4) still stands. If neither host compiles it, the slice stops there, and Craig chooses between §5 Q2's options. | no | B5: the runtime of C3 cannot be assumed to run under the default policy. The spike costs a day, and the rest of the slice depends on its answer |
| R7 | **One file, bounded.** The view app is one HTML5 document. Every script and style is inline, and the UI core's WASM is inline as base64 (since p8/15, the base64 of its raw DEFLATE, inflated at boot by the browser's `DecompressionStream`: the WASM grew past the raw budget as plain base64, and the budget is unchanged). There is no external URL, `eval`, `new Function`, remote import, or web font: it uses the system font stack, because `default-src 'none'` with no `font-src` blocks `data:` fonts. Budget: at most **5 MiB** raw and **2 MiB** brotli (quality 11); the brotli figure was 1.6 MiB until Craig re-decided it on 2026-12-22 for p8/31, whose build measured 1,687,749 bytes brotli (2,865,580 raw) against 1,677,722. The base64 WASM alone is 4,194,004 bytes raw and 1,065,609 brotli (measured from `packages/ui-core/wasm/` at `51ab17cb`), which leaves about 1.0 MB raw and 600 KB brotli for React, `@kn/blocks`, CSS and glue. The implementer measures the first real build and records it in §10. If it does not fit, the budget is re-decided with Craig, not raised in the PR. CI checks the budget (R21). `resources/read` of the view app is not bounded by `max-result-bytes`, which bounds tool results only. | no | The default CSP allows `'unsafe-inline'` scripts and nothing remote. Inlining also means the View can never load a WASM that differs from the one kn-mcp shipped |
| R8 | **Boot.** The View sends `ui/initialize` with `appCapabilities` `{"availableDisplayModes": ["inline", "fullscreen"]}`, then `ui/notifications/initialized`. It waits for `ui/notifications/tool-result` and reads `structuredContent`; anything other than `kind: "kn-view"` with `contractVersion` 1 shows the error state "This result is not a Kelta view". It then compiles the WASM (`loadUiCore`) and opens one session, `open {target: {definition, name: "mcp-view", area: "app", params}, sizeClass}`, with `preview` false. It draws the render tree with `@kn/blocks`' renderer inside a fixed frame. The frame's caption, "Drawn by your agent from your Kelta data", is the View's own text and no definition can change or hide it. The theme is Kelta's default theme in the host's `theme` (`light` or `dark`); the locale and zone are the host context's `locale` and `timeZone` (else `en-US` and `UTC`). | yes | p2/46 R37's definition target is the builder preview's path. It needs no render read and no watch, which is why it works with no UI manifest. The caption keeps a model-written view from passing as Kelta's own UI (§9 N8) |
| R9 | **The catalog.** (*kn-dev spec [p8/17](17-mcp-view-authoring.md) R18: `kn.record-list` leaves the excluded list.*) The view app's catalog is `@kn/blocks`' compiled runtime catalog (`view-runtime/compiled.json`) at build time, with the `web` renderer and no `bundle: setup` block, **minus the excluded blocks**. That is a closed list in `packages/mcp-view/src/excluded.ts`, each with its reason: <ul><li>a port the View does not offer: `kn.upload-button`, `kn.signature-input` (upload), `kn.scan-input` (scanner), `kn.map` (location and remote tiles), `kn.image` (remote images; `img-src` allows `data:` only), `kn.module-route-button` (module routes);</li><li>a write or a route: `kn.record-form`, `kn.action-button`, `kn.favorite-toggle` (writes `/api/me/ui-menus`), `kn.menu-tree` (writes `/api/ui-menus/{id}`, `menu_tree.rs:463`);</li><li>a block that writes by itself, with no view action: `kn.record-detail` (inline edit and Delete, `record_detail.rs`; drawn since [p8/10](10-mcp-saved-views.md) R16 in a read-only session, which also ends the `own_setting` admitted case), `kn.stage-path` (`PATCH`, `stage_path.rs:553`), `kn.record-list` (delete and its list views, `record_list_views.rs`) and `kn.tree` (writes its records, `PATCH /api/{collection}/{id}`, `tree_block.rs:1451-1506`);</li><li>an embedded document: `kn.html-document` (content Kelta does not draw itself).</li></ul> Module bundles and tenant data catalog entries are not in it (§5 Q3). The build writes the remaining list to `kn-protocol/ui/mcp-view/catalog.json` in the `Descriptor::from_record` shape (R3), and that file is checked by diff (R21). `catalog.test.ts` fails if a block named in `excluded.ts` is missing from `compiled.json`. `compiled.json` names no ports, so the list is kept honest from the core side: a kn-ui-core unit test drives each block model's handlers and fails if a block not in `excluded.ts` (read from `kn-protocol/ui/mcp-view/catalog.json`) emits a port effect or a non-`GET` `http` effect, with one admitted case: the caller's own preference through `own_setting` (`POST`/`PATCH /api/me/setting-values`, `own_setting.rs`), as `kn.accordion` with `persist`, `kn.alert` with `persistDismiss` and `kn.record-section`'s toggle send. R11 answers those locally with `403`, and a failed preference write loses only the preference (ops/ui-portability R20), so those blocks stay and simply do not remember a collapsed or dismissed state. `kn.data-table` stays, its row actions refused by R3. | yes | The block the model may name is a block the View can draw: R3 and the View check against the same list, and a block that could not work is refused up front, not drawn broken (§9 B6) |
| R10 | **The manifest.** The core gets a synthetic manifest: no routes, no menus, no slot assignments, and the client settings' defaults from kn-protocol's settings catalog. Its `permissions` are `structuredContent.permissions` (R4). A change of grants shows in the next View, not in an open one. | no | The core needs a manifest (p2/46 R36), but none of an end user's routes or menus apply inside an agent's client |
| R11 | **The Host.** The View implements every member of `@kn/ui-core`'s `Host` (`host/index.ts`), each as below. A member not listed does not exist in this host. <ul><li>`http` → `tools/call` `view_request` (R13). A successful tool result is the core's answer: its `status`, `headers` and `body` (R15). A `VIEW_REQUEST_REFUSED` or `RESULT_TOO_LARGE` tool error is an answer with status `403` or `413` and the tool error's JSON:API errors as body, so the node shows its denied or error state (p2/46 R43). An `INVALID_ARGUMENT` tool error (a path R13's schema refuses) is an answer with status `400` and the tool error's errors as body. A JSON-RPC error, or a host that refuses the call, is the failure `network`. An `http` effect whose method is not `GET`, but for a report's two computations (kn-dev spec [p11/03](../p11/03-ai.md) R8), is never sent: the View answers it locally with status `403` and one error `VIEW_REQUEST_REFUSED`, `meta.reason` `write-tier`, so the node shows its denied state.</li><li>`navigate`: a no-op. The manifest has no routes, so the core emits no `navigate` (p2/46 R44), and R3 refuses `navigate` actions.</li><li>`openExternal` → `ui/open-link` with the URL the core already checked (R44); the host may ask the user.</li><li>`toast` → the View's own toast. `confirm` → the View's own dialog with the core's prompt.</li><li>`realtimeSend`: a no-op, since there is no socket.</li><li>`signedOut` → the state "Sign in to Kelta again in your client", with no retry (p2/46 R43).</li><li>`upload` → the failure `network`, so the policy's own `fetch` fallback is never reached. `pickFiles` → no files. `saveFile` → the failure `network`.</li><li>`renderInk`, `scan`, `locate`, `recordAction`, `focus`, `inert`: absent; their blocks are excluded (R9) and the context's `capabilities` is `[]`.</li><li>`applyTheme` → applies the resolved default theme.</li></ul> The View sends `ui/notifications/size-changed` when its height changes, and handles `ui/notifications/host-context-changed` by re-opening the session only when its theme, locale, zone or size class changed (amended by [p8/21](21-mcp-load-bounds.md) R1, R2: a new height or a same-class width opens nothing, and two runtimes never exist at once). Every relay passes one View-wide gate: at most `limits.maxRelaysInFlight`, identical reads joined, a hold after `429`/`503` (p8/21 R3–R5). It sends no `ui/message`, no `ui/update-model-context`, and no `tools/call` of any tool but `view_request`, so no record data reaches the model's context through the View. | yes | p2/46 gates only some ports by `capabilities`; the rest are `Host` members with fallbacks (§9 B6). Each member's answer is stated here, so nothing falls back to behavior the View did not choose. The last sentence keeps the View a display, never a second channel into the model (§9 N8) |
| R12 | **Refresh, not realtime.** The View has a refresh control that closes and re-opens the session. It never polls, and it never re-sends a refused relay by itself ([p8/21](21-mcp-load-bounds.md) R5). | yes | There is no socket (R6). A user who wants fresh numbers asks for them |

### The relay tool

| # | Rule | Visible? | Why |
|---|---|---|---|
| R13 | **Listing.** `tools/list` includes `view_request` whenever it includes `show_view`, with `_meta` `{"ui": {"resourceUri": "ui://kn-mcp/view", "visibility": ["app"]}}` and annotations `readOnlyHint: true`, `openWorldHint: false`. Its description begins "Used by the Kelta view app only." Input: `{method, path, query?}`. `method` is `GET` (and, since kn-dev spec p11/03 R8, `POST` with a `body` for a report's preview and its run alone). `path` is workspace-relative, starts `/api/`, and has at most 512 characters. `query` is an array of at most 64 `[name, value]` string pairs, ordered, with repeats allowed, as the core's `http` effect carries them (`core-effect.v1`). The schema is `kn-protocol/schemas/mcp/view-result.v1.schema.json#/$defs/relayInput`. | yes | MCP Apps → visibility: the host must not offer an app-only tool to the model, and must refuse an app's call to a tool without `app`. A View that only reads needs only `GET` (R14.4) |
| R14 | **Admission.** The relay admits a request only when all of these hold; otherwise it sends nothing. The checks run in the order 1, 2, 4, 3, and the first that fails names the reason. <ol><li>**Canonical path:** no `.` or `..` segment, no empty segment, no `%2F` or `%5C`, no fragment, and percent-decoding changes no `/`. A `/modules/…` path is refused here too: R3 refuses `module-route` sources. After this check each segment is percent-decoded exactly once; the enums of check 3 compare the decoded `{collection}` and `{name}`, and the decoded segments go to `request_answer`, which encodes each one (`client.rs:293-303`), so an id with a reserved character is not encoded twice.</li><li>**One operation:** among the operations of `agent-operations.json` under the server `/{tenantSlug}` with method `GET`, the path's match is the one with the most literal segments, compared segment by segment from the left (a literal segment beats a template segment at the first position they differ), as axum's router decides. A template segment matches one non-empty segment. No match, or two matches that tie, is `unknown-operation`. So `GET /api/me/permissions` is `getMyPermissions`, not `getRecord`; `/api/{c}/_aggregate` is `aggregateRecords`; `/api/flow-runs` is `listFlowRuns`, not `listRecords`.</li><li>**Relayable for this caller:** <ul><li>an **operation tool** of `Operations::of(catalog, limits)` for this caller in this request, so its gates, toolsets and `max-operation-tools` all hold. Each query pair's name must be a parameter that tool's input in `agent-tools.json` declares; a JSON:API family it declares (`filter`, `page`, `fields`, `sort`, `include`) admits its bracketed members. Where the tool's gate is `{collection: "{collection}"}` (`aggregateRecords`, `listCollectionVersions`, `listRecordVersions`, `getRecordVersion`, `diffRecordVersions`, …), the path's `{collection}` must also be in that tool's per-request enum: the non-system collections where the gate's action is held (`operations.rs:1106-1120`). The enum lives only in the input schema `Operations::of` writes, so the relay applies it itself; or</li><li>one of these **claimed operations**, with its tool's own bound: `listRecords`, `getRecord` (the path's `{collection}` in `list_records`' and `get_record`'s non-system enum); `getCollectionDefinition` (the path's `{name}` in `describe_collection`'s non-system enum); `search` (`search` listed for this caller, and the query holds only its tool's two parameters: `filter[text]` of 1–500 characters and `page[size]` of 1–100, `automation_tools.rs:450-465`).</li></ul> Every other claimed operation is `not-in-catalog`, including `listCollectionDefinitions` (it answers system collections' full definitions, which `list_collections` never shows), `createModuleActionCall`, `createFlowRun`, `listConfigItems` and every write, because their tools bound them in ways a raw request cannot carry (`max-action-tools`, the `run_flow` enum, `readable_types`).</li><li>**Tier and area:** the operation is tier `read` (a `POST` is `write-tier` but for the two of kn-dev spec p11/03 R8, by exact path). A `write` or `plan` tier is `write-tier` or `plan-tier`, and an operation in a security area (`schemas/agent/security-areas.json`) is `security-area`, whatever the catalog says. The check refuses when the matched operation's `security_area_of(file, path)` is set (`operations.rs:918-929`: by its file, such as `tenant-modules.yaml` or `sandboxes.yaml`, or by its path), when the **concrete** path is under one of the areas' `paths`, or when the path's `{collection}` value is in their `collections`. Refusing a security area's reads too is deliberately narrower than K3, which allows a read-tier tool there: a View has no reason to draw security data.</li></ol> A refusal is the tool error status `403`, code `VIEW_REQUEST_REFUSED`, with `meta.reason` one of `path`, `unknown-operation`, `not-in-catalog`, `write-tier`, `plan-tier`, `security-area`. The reasons are distinguished because the View is Kelta's own code and the model sees no tool error of it. | yes | The relay can never be wider than the tools the agent already has (K1, K3): it adds a way to call them, not a power. Every operation is admitted only with the bound its tool carries, its collection enum included (§9 round 2 B1), and a claimed operation only where the relay can apply its tool's bound, which is the closed list (§9 B2, round 2 N1). The matcher is axum's rule, so the relay picks the operation the platform will run (§9 B1) |
| R15 | **The call.** An admitted request is one `GET` as the caller, with the route's deadline less 2 s. It goes through a new `kn-module` `PlatformClient` call, `request_answer(method, segments, query) → Answer {status, etag, location, content_type, body}`, which returns the status and those three headers along with the body (today's `request` returns the document only, `client.rs:377-383`). It takes no headers: `send_if` sets `Authorization`, `Accept` and `traceparent` itself (`client.rs:328-344`), and an open header parameter on this client would let a module set credential or routing headers. A non-2xx answer is still an `Answer` with its status and body, unlike `request`'s `Err(api_error)`. kn-mcp forwards no header from the input. The result's `structuredContent` is `{status, headers, body}`. `headers` has only the members the core's `answer` admits, with its exact names: `ETag`, `Location`, `Content-Type` (`core-input.v1` `$defs/answer`). `body` is the parsed JSON, or `null`. A platform `4xx` or `5xx` is a successful tool result carrying that status, not a tool error, so the core sees the answer it expects (p2/46 R43: `401` signs out, `403` is `denied`). The result is bounded by `max-result-bytes` (K4). | yes | The core's `http` effect expects an HTTP answer, and p2/46 decides what each status means. Translating statuses here would make two places decide. A write slice will add `If-Match` and `Idempotency-Key` as a closed, typed set with its writes (§9 B3, round 2 N2) |
| R15a | **The platform client call** is generic: any module may use `request_answer`. It applies `request`'s confinement, timeout and delegated token unchanged, takes no caller headers, and is tested beside `request` in `kn-module`. | no | The status and headers are a missing capability of the seam, not a kn-mcp special case (rule 0) |
| R16 | **Model calls.** A host that ignores `visibility` may list `view_request` to the model. Such a call is admitted by R14 exactly as the View's would be. kn-mcp cannot tell the two apart and does not try. | yes | R14 makes the relay no wider than the catalog, so a model reaching it gains nothing it did not have. Its description says to use the named tools instead |
| R16a | **Cost.** Each relay call builds only what R14 needs, from scratch: the collection-definition pages and `GET /api/me/permissions`. It does not read `/api/me`, the flows or the module actions (`transport.rs:517` `catalogs()` reads them for every tool; the relay uses a narrower read). So a relay is the platform read itself plus 2 or more reads. A view with 12 sources costs about 36 platform requests on open, and this slice accepts that. [p8/21](21-mcp-load-bounds.md) bounds how often a View opens (R1, R2), how many relays it has pending (R3, R4), and what kn-mcp holds at once (R6–R8). **Amended by kn-dev spec [p8/37](37-mcp-fast-path.md) R2, R7 and R19a:** a relay reads the collection index and the permissions, kept between calls, and a view's first reads travel in one `view_open`. | no | Statelessness (K2) is worth the reads. A per-request cache would need a rule-3 broadcast. §9 N7 |
| R17 | **Telemetry.** `kn_mcp_tool_calls_total{tool}` gains `show_view` and `view_request`. A new counter `kn_mcp_view_requests_total{outcome}` (`sent`, `path`, `unknown-operation`, `not-in-catalog`, `write-tier`, `plan-tier`, `security-area`) records each relay decision. No path, collection or id is a label (p5/14 C19). | no | Operators see whether Views are used and why requests are refused, with closed labels |

### Docs, settings and packaging

| # | Rule | Visible? | Why |
|---|---|---|---|
| R18 | **The doc.** A new agent doc, `kn://docs/view-app` (`kn-mcp/docs/agents/view-app.md`), explains when to show a view instead of answering in text: a series, a breakdown, a list longer than about ten rows, a KPI with a delta. It names the blocks the view app draws and the excluded ones. It says Views only read, and gives three short example definitions: a `kn.chart` over an `aggregate` source with `timeBucket`, a `kn.data-table` over a `query` source, and `kn.stat` tiles with a `kn.date-range-input`. It also says how to keep a view as a page. `kn://docs/views` links to it. | yes | Agents pick tools by their descriptions and docs. The examples are the shortest path to a definition that passes R3 |
| R19 | **The module setting** `max-view-bytes` (R3), in kn-mcp's `module-settings.json`, in a new kn-mcp version. No other setting: the View has no knob an operator needs. | yes | Rule 1 |
| R20 | **Consent.** kn-mcp's consent description gains one sentence: "In clients that support it, shows Kelta views that read your data as you." The delegated grant does not change. | yes | The admin who installs kn-mcp learns that it now draws UI. It needs no new permission because the relay reads only what the tools read |
| R21 | **The build.** A new package `kn-sdk-web/packages/mcp-view` (`@kn/mcp-view`, private, not released to the mirror) builds `built/view.html` and `built/catalog.json` (R9), plus a manifest with both SHA-256s, the source commit and the R7 sizes. The built files are committed. kn-mcp embeds `view.html` through the link `kn-mcp/crates/kn-mcp/view-app` → `kn-sdk-web/packages/mcp-view/built/` (`monorepo/symlinks.txt`). Every dockerignore whose image compiles kn-mcp admits that directory: `kn-mcp/Dockerfile.dockerignore` and `kn/Dockerfile.dockerignore` gain `!kn-sdk-web/packages/mcp-view/built/`. Today both admit no part of `kn-sdk-web/`, which would break `include_str!` only in main's image build. A new CI job, **`MCP view app`**, runs when `@kn/mcp-view`, `@kn/blocks`, `@kn/ui-core` or the committed WASM is affected. It rebuilds, checks R7's budget, and fails unless the rebuilt files equal the committed ones, with an artifact to commit, as `UI core WASM` does. It also builds the kn-mcp image context, to prove the dockerignores. `monorepo/affects.toml` maps `packages/mcp-view/built/**` to kn-mcp and `kn`. | no | kn-mcp's image is a Rust build with no Node stage (`kn-mcp/Dockerfile`). Committing the built file keeps it that way, and the diff check keeps the file honest (the `@kn/ui-core` precedent). The image-context check catches on the PR what main's image build would otherwise catch late (§9 N1) |
| R22 | **Security paths.** The code PR adds three entries to `.github/security-paths.yaml`: `/kn-sdk-web/packages/mcp-view/` (its `Host` decides which effect reaches which host capability, R11); `/kn-protocol/ui/mcp-view/` (the catalog R3 checks against); and `/kn-protocol/schemas/mcp/` (the relay's input schema decides what kn-mcp is asked to admit). kn-mcp's crates and kn-sdk-rust's `kn-module` are already listed. | no | Rule 10 |

### The proof

| # | Rule | Visible? | Why |
|---|---|---|---|
| R23 | **A test host.** The browser cases host the view app in a Playwright page that plays the MCP Apps host by the spec: <ul><li>a sandboxed iframe with the `sandbox` and `allow` attributes and the CSP that R6a recorded for the host that passed, the CSP set as a `<meta>` policy;</li><li>an answer to `ui/initialize` with a host context, and the `show_view` result sent as `ui/notifications/tool-result`;</li><li>the View's `tools/call` proxied to kn-mcp with the test caller's token, and a View call to a tool without `app` visibility refused.</li></ul> A second case runs the same page under the extension's default CSP in Playwright's Chromium and expects R6a's recorded outcome there. It records how a browser treats that policy, not what any host does: a host's own change is caught only by re-running R6a's spike. The page is test code in `acceptance/platform-modules/support/mcp-view-host.ts`. | no | No real host runs in CI. The test host applies what a real host was seen to apply (§9 B5, round 2 N4) |

### Design calls

| # | Call | Why |
|---|---|---|
| C1 | `_meta.ui` is always sent, and the text result carries the meaning. | kn-mcp is stateless (p5/14 C9): `initialize`'s client capabilities are gone by the next request. Unknown `_meta` is ignored by spec. Kept in the 2026 era ([p8/12](12-mcp-2026-07-28.md) Q4): `server/discover` advertises the extension, and the 2026 `serverInfo` is merged beside `_meta.ui`. |
| C2 | The View reaches Kelta only through the host's `tools/call`, never by `fetch` (empty `connectDomains`). | The host proxies every call on its own authenticated connection, so the View never holds a credential. The host can log, rate or refuse each one, and one CSP fits every tenant. A View that called the edge directly would need a token in the iframe, CORS on the API and a per-tenant CSP. |
| C3 | The client-side core over WASM, not a server-rendered tree, subject to R6a. | It reuses p2/46 unchanged: the same admission, effects, controls and formulas as every other renderer, interactive with no server state. The alternative, kn-mcp running `kn-ui-core` natively and sending trees, needs session state that a stateless kn-mcp does not have. It becomes the design only if R6a fails (§5 Q2). |
| C4 | Definitions only, no saved views, in this slice. | Saved views need `renderUiView` to admit a delegated token, which changes p5/01 C11 for one route: a core-authz decision with its own review (§5 Q1). |
| C5 | No new toolset. `show_view` and `view_request` are hand-written meta tools, listed with the record tools. | They serve no API operation of their own. The relay serves only operations other tools already serve. |
| C6 | Views read; writes are a later slice. | A View's buttons are model-written, and a host need not ask the user before an app's tool call. A read-only relay makes a prompt-injected View unable to change anything (§9 B4). |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The in-app AI chat's markdown answers | not planned; the agent's own client renders text | ROADMAP → Decisions, 2026-11-17; `ai.chat` `drop` |
| An A2UI wire format | MCP Apps is the standard the agents' clients implement, and `view.v1` is already a declarative catalog format; an A2UI adapter has no client to serve | MCP Apps 2026-01-26 host list (Claude, Claude Desktop, VS Code, Goose, …) |
| The legacy flat key `_meta["ui/resourceUri"]` | deprecated by the extension, to be removed before GA | MCP Apps → tool linkage |

## 5. Open questions (answered)

Craig answered on 2026-12-01: each question as recommended (Q1–Q4).

- **Q1. Saved views by name?** **Answer (Craig, 2026-12-01): as recommended.** Today a delegated token cannot render a saved view (p5/01 C11): the
  admission proves on the caller's own profile. "Show me the pipeline dashboard" needs it.
  *Recommendation:* a follow-up security slice that lets `renderUiView` admit a delegated token,
  proving the admission on the meet (the caller's profile ∩ the install's consent), as p8/06 did for
  kn-identity's admin reads. `show_view` then takes `{view}` as a second input shape.
- **Q2. What if R6a fails?** **Answer (Craig, 2026-12-01): as recommended.** If neither Claude Desktop nor claude.ai compiles WASM in a View, then
  either: (a) kn-mcp runs `kn-ui-core` natively per call, and the view app becomes a pure renderer
  of a render tree it receives in `structuredContent` (no WASM, no relay, no interaction beyond what
  a new `show_view` call gives); or (b) the slice waits until hosts allow `'wasm-unsafe-eval'`.
  *Recommendation:* (a), specified as a revision of this spec at that point. Static Views still
  replace walls of markdown, which is most of the job.
- **Q3. Module and tenant catalog blocks?** **Answer (Craig, 2026-12-01): as recommended.** The view app draws first-party runtime blocks only (R9).
  *Recommendation:* not now. Module blocks are declarative views over the same catalog (p4/16), so
  most already reduce to first-party blocks.
- **Q4. Writes from a View?** **Answer (Craig, 2026-12-01): as recommended.** *Recommendation:* not in this slice (C6). A later slice adds them:
  `view_request` gains `POST`/`PATCH`/`DELETE` for `write`-tier operations with `If-Match` and
  `Idempotency-Key` forwarding, `destructiveHint: true`, and a View-owned confirm whose text kn-mcp
  fixes (the operation's title, the collection and the record's display value), never text from
  the definition. The reviewer bot's option (b) is that later slice; option (a) is this one.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `› tools/list lists show_view with _meta.ui.resourceUri for a reader`, `› a caller with only system collections readable gets neither tool` | `acceptance/platform-modules/tests/mcp-view.spec.ts` |
| R2 | `› an unknown member is INVALID_ARGUMENT`; `kn-mcp view::tests::input_schema_is_view_v1_dereferenced` | black-box; kn-mcp unit |
| R3 | `› data-table rowActions are VIEW_ACTION_INVALID`, `› an unknown block is VIEW_INVALID with a pointer`, `› an excluded block is VIEW_COMPONENT_UNKNOWN`, `› a system collection source is VIEW_SOURCE_UNRESOLVED`, `› an unknown field is VIEW_SOURCE_UNRESOLVED`, `› a submitForm action is VIEW_ACTION_INVALID`, `› a module-route source is VIEW_INVALID`, `› over max-view-bytes is INVALID_ARGUMENT`; `kn-mcp view::tests::checks_published_against_the_embedded_catalog` | black-box (negative on purpose); kn-mcp unit |
| R4 | `› a valid definition answers kind kn-view with the workspace, the permissions and no record data`, `› a result over max-result-bytes is RESULT_TOO_LARGE` | black-box |
| R5 | `kn-mcp view::tests::show_view_makes_no_platform_request_beyond_the_catalog` | kn-mcp unit |
| R6 | `› resources/read ui://kn-mcp/view answers the mcp-app HTML with empty CSP lists`, `› resources/list does not list it`, `› another ui:// URI is -32002` | black-box |
| R6a | the spike's record in §10 (both hosts, the CSP, sandbox, WASM and fonts); R23's default-CSP case; `mcp-view-ui › when loadUiCore fails the View shows its error state` | manual record; black-box |
| R7 | the `MCP view app` job's budget check; `packages/mcp-view/src/build.test.ts › no external URL, eval, remote import or web font` | CI; kn-sdk-web unit |
| R8 | `mcp-view-ui › the view app draws a data table and a chart from show_view's result`, `› the caption is shown and no definition hides it`, `› a result that is not a Kelta view shows the error state` | black-box (browser, R23) |
| R9 | `packages/mcp-view/src/catalog.test.ts › catalog.json is the runtime catalog minus the excluded list`, `› every excluded key exists`; `kn-ui-core models::tests::only_excluded_blocks_write_or_use_ports` (own preferences admitted); `host.test.ts › a persisted accordion still draws when its preference write is refused`; the job's diff check | kn-sdk-web unit; kn-ui-core unit; CI |
| R10 | `packages/mcp-view/src/manifest.test.ts › no routes, settings defaults, permissions from the result` | kn-sdk-web unit |
| R11 | `packages/mcp-view/src/host.test.ts › every Host member has its stated answer`, `› http becomes view_request`, `› a refusal is a 403 answer`, `› INVALID_ARGUMENT is a 400 answer`, `› a non-GET effect is answered 403 locally and never sent`, `› a JSON-RPC error is failure network`, `› upload never falls back to fetch`, `› the View never sends ui/message, ui/update-model-context or another tool` | kn-sdk-web unit |
| R12 | `packages/mcp-view/src/host.test.ts › refresh re-opens the session and nothing polls` | kn-sdk-web unit |
| R13 | `› view_request has visibility app only and readOnlyHint`, `› a POST is refused write-tier` (kn-dev spec p11/03 R8); `mcp-view-ui › the test host refuses a View call to a tool without app visibility` | black-box |
| R14 | `› /api/me/permissions is getMyPermissions`, `› /api/{c}/_aggregate is aggregateRecords`, `› /api/flow-runs is listFlowRuns, not listRecords`, `› a readable collection's list is relayed`, `› a dot segment is refused path`, `› an encoded slash is refused path`, `› a /modules/ path is refused path`, `› an unmatched path is refused unknown-operation`, `› a system collection's list is refused not-in-catalog`, `› a system collection's definition is refused not-in-catalog`, `› a system collection's _aggregate is refused not-in-catalog`, `› a system collection's _history is refused not-in-catalog`, `› listCollectionDefinitions is refused not-in-catalog`, `› a search with another query member is refused not-in-catalog`, `› a security-area collection's read is refused security-area` (check 4 runs before check 3), `› an id with a reserved character is encoded once`, `› a query member the operation tool does not declare is refused not-in-catalog`, `› a switched-off toolset's read is refused not-in-catalog`, `› a module action list read outside the catalog is refused`; `kn-mcp view::tests::relay_match_prefers_literal_segments` (every overlapping pair in `agent-operations.json`), `::ties_are_unknown_operation`, `::only_the_closed_claimed_list_is_relayed`, `::operation_tool_collection_enum_applies`, `::security_area_checks_the_file_the_concrete_path_and_collection`, `::checks_run_in_order_and_the_first_names_the_reason`, `::write_plan_and_security_area_are_refused` | black-box (negative on purpose); kn-mcp unit |
| R15 | `› a platform 404 is a successful result with status 404`, `› no input header is forwarded`, `› only ETag, Location and Content-Type are returned`, `› a large list is RESULT_TOO_LARGE` | black-box |
| R15a | `kn-module client::tests::request_answer_returns_status_and_headers`, `::request_answer_keeps_request_confinement`, `::request_answer_returns_a_non_2xx_answer` | kn-sdk-rust unit |
| R16 | `› a model's view_request is admitted exactly as the View's` | black-box |
| R16a | `kn-mcp view::tests::relay_reads_only_definitions_and_permissions` | kn-mcp unit |
| R17 | `kn-mcp metrics::tests::view_request_outcomes_are_closed_labels` | kn-mcp unit |
| R18 | `kn-mcp resources::tests::index_equals_the_files` (extended), `› kn://docs/view-app reads` | kn-mcp unit; black-box |
| R19 | `kn-mcp lib::tests::module_settings_parse` (with `max-view-bytes`) | kn-mcp unit |
| R20 | `kn-mcp package::tests::consent_names_the_view_app` | kn-mcp unit |
| R21 | the `MCP view app` job, including its image-context build; `scripts/symlinks.py --check` | CI; Guards |
| R22 | `scripts/codeowners.py --check` | Guards |
| R23 | `mcp-view-ui › *` under the recorded host policy, and `› under the default CSP the outcome is R6a's` | black-box |
| K1–K4 | the existing `mcp.spec.ts`, `mcp-operations.spec.ts` cases stay green | black-box |

## 7. Contracts touched

- `kn-protocol/modules/kn-mcp/`: a new version with `max-view-bytes` and the consent sentence (R19,
  R20).
- `kn-protocol/ui/mcp-view/catalog.json` (new, generated by `@kn/mcp-view`'s build, checked by diff;
  R9).
- `kn-protocol/schemas/mcp/view-result.v1.schema.json` (new): `show_view`'s `structuredContent`, and
  `view_request`'s input (`$defs/relayInput`) and result (R2, R4, R13, R15). The View, kn-mcp and the
  tests read the one schema (rule 9).
- `kn-protocol/generated/agent-surface.json`: unchanged. It lists operations and system collections, not tools, and the two tools add neither: they call operations already listed (implementer, §10).
- `kn-ui-core` (test only): `only_excluded_blocks_write_or_use_ports` (R9).

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: package map rows for `src/view.rs` (the view tool, the relay, R3's check and
  `Catalog`) and the `view-app` link; the tool catalog section.
- `kn-sdk-rust/CLAUDE.md`: `PlatformClient::request_answer` (R15a).
- `kn-mcp/docs/agents/view-app.md` (new) and `views.md` (R18); `instructions.md` names `show_view`.
- `kn-sdk-web/CLAUDE.md`: the `@kn/mcp-view` row and its build.
- `.claude/docs/ci.md`: the `MCP view app` job.
- `kn-mcp/Dockerfile.dockerignore`, `kn/Dockerfile.dockerignore` (R21).
- `monorepo/symlinks.txt`, `monorepo/affects.toml`.
- `inventory/features.yaml`: `mcp.view-app` to complete when the black-box cases pass.
- `specs/p8/README.md`: this row's status.

## 9. Review answers

The reviewer bot's review of the first draft (kelta-io/kn-dev#923, comment of 2026-12-01). Each
finding, and where the text now answers it.

| Finding | Answer |
|---|---|
| B1 the matcher refuses overlapping paths | R14.2: the most literal segments win, compared from the left, as axum decides; a tie is `unknown-operation`. Tests for the three named pairs and every overlap. |
| B2 claimed operations relayed without their tools' bounds | R14.3: a closed list of claimed operations, each with its tool's bound (non-system enums for records and definitions; `search` listed). Module actions, flow runs, config items and every write are `not-in-catalog`. |
| B3 the seam returns no status or headers; header names; `If-Match` | R15, R15a: a generic `PlatformClient::request_answer`, kn-sdk-rust added to the Repos line; the core's exact header names; `query` as ordered pairs (R13). `If-Match` and `Idempotency-Key` come with writes (Q4), since this slice only reads. |
| B4 writes without consent | Option (a): the relay admits `GET` of tier `read` only (R13, R14.4), R3 refuses write actions, `readOnlyHint: true` (C6). Option (b) is the later slice of Q4. |
| B5 the default CSP cannot compile the WASM; fonts | R6a makes the spike a gate before any code, recorded in §10. R23 runs under the recorded host policy, and a second case runs the default CSP. R7 drops web fonts. Q2 holds the fallback. |
| B6 the effect mapping vs the core | R11 states every `Host` member's answer, `capabilities: []`; R9 excludes a named list of blocks, kept honest by `catalog.test.ts`. |
| N1 dockerignores | R21: both dockerignores admit the built directory, and the CI job builds the image context. |
| N2 base64 sizes | R7 states the measured base64 figures and the room left, and has the first real build recorded in §10. |
| N3 boot depends on admin settings | R4 carries the permissions, and R10 reads them from the result, so boot needs no relay. An `aggregate` source with `records` switched off is the node's denied state (R11). |
| N4 the checker's inputs | R3 names `published`, the renderers, the `Catalog` implementation, the descriptor shape and the non-system enum. |
| N5 unmapped outcomes and paths | R11 maps tool errors and JSON-RPC errors to answers; R14.1 refuses `/modules/`; the impossible cross-tenant test is dropped. |
| N6 `security-area` | Added to R14's reasons and R17's labels, with a test. |
| N7 the catalog cost per relay | R16a: the relay reads only definitions and permissions, and the cost is stated and accepted. |
| N8 impersonation and model context | R8's fixed caption; R11's last sentence; `kn.html-document` excluded (R9). |
| N9 the missing contract and security path | R22 lists `kn-protocol/schemas/mcp/`; §7 names `$defs/relayInput`; §8 lists kn-sdk-rust's guide. |

The second review (kelta-io/kn-dev#923, second-round comment of 2026-12-01):

| Finding | Answer |
|---|---|
| B1 an operation tool's `{collection}` enum not checked | R14.3 requires the path's `{collection}` to be in the tool's per-request enum; R14.4 checks the concrete path and the collection against the areas, and says it is narrower than K3. Tests for `_aggregate`, `_history` and a security-area collection. |
| N1 two claimed operations wider than their tools | R14.3 drops `listCollectionDefinitions` (now `not-in-catalog`) and bounds `search` to its tool's two parameters and ranges. |
| N2 `request_answer`'s headers | R15, R15a: no header parameter; a non-2xx is an `Answer`; the write slice adds a closed typed set. |
| N3 blocks that write by themselves | R9 excludes `kn.record-detail`, `kn.stage-path`, `kn.record-list` and `kn.tree`, and corrects `kn.menu-tree`'s path; R3 refuses `kn.data-table` `rowActions`; R11 answers a non-`GET` effect locally with `403` and maps `INVALID_ARGUMENT` to `400`; a kn-ui-core test keeps the list honest. |
| N4 the spike and the default-CSP case | R6a: claude.ai through a remote test deployment named only in the PR, and the View's error state on a host that fails; R23's Why says it records browser behaviour. |
| N5 the permissions in `structuredContent` | R4 bounds the result by `max-result-bytes`, corrects the Why, and accepts the meet's exposure with the reason. |

The third review (kelta-io/kn-dev#923, third-round comment of 2026-12-01):

| Finding | Answer |
|---|---|
| B1 three kept blocks write the caller's preference | R9: the kn-ui-core test admits own-preference writes through `own_setting`, which R11 answers locally; `kn.accordion`, `kn.alert` and `kn.record-section` stay and do not remember their state. `kn.tree`'s reason is corrected: it writes records. |
| N1 the order of R14's reasons | R14: checks run 1, 2, 4, 3, the first failure names the reason, so a security-area collection is `security-area`. |
| N2 areas by file | R14.4 also refuses when `security_area_of(file, path)` is set. |
| N3 segment encoding | R14.1: each segment is decoded once, the enums compare decoded values, and `request_answer` encodes them. |
| N4 operation tools' query unbounded | R14.3: each query name must be one the tool's input declares, families by prefix. |

## 10. Implementation notes

Written by the implementer: R6a's host policy record, R7's measured build, and any departure from
the text above.

### R6a — the host policy record

The spike is [`spikes/m-mcp-app-host-policy/`](../../spikes/m-mcp-app-host-policy/README.md): a zero-dependency
MCP server with two Views, `spike_small` (a 1,024-byte module, 13 KB of HTML) and `spike_core`
(`kn-ui-core`'s committed WASM inline, 4,221,648 bytes raw, 1,071,762 brotli). Both send R6's
`_meta.ui`. Each View reports the CSP (from its own `securitypolicyviolation` events and any
`<meta>`), its origin and storage, `WebAssembly.compile` and instantiation, and whether `font-src`
lets a `data:` URL through, to the app-only tool `spike_report`.

**Departure.** R6a names "a kn-mcp test deployment" for claude.ai. The spike runs before any kn-mcp
code, so claude.ai reaches the spike server itself through an HTTPS tunnel, named only in the PR.
What is measured is the host's policy, which does not depend on which server sends the View.

**Browser baseline** (the stand-in host `/host`, Chromium in the Claude desktop app's browser pane,
2026-12-01; not a host record):

| Policy | 1 KiB compile | `kn-ui-core` compile + instantiate | `data:` fonts | `eval` |
|---|---|---|---|---|
| the extension's default CSP | refused (`'unsafe-eval'` is not an allowed source of script) | refused | refused (`font-src` falls back to `default-src 'none'`) | refused |
| the default plus `'wasm-unsafe-eval'` | ok | ok | refused | refused |

**Hosts:**

| Host | CSP the View gets | iframe `sandbox` / `allow` | `WebAssembly.compile` | `data:` fonts |
|---|---|---|---|---|
| Claude Desktop (local stdio server; Claude 18.19841.0, Electron 45.4.1, Chrome 156; 2026-12-01) | see below: wider than the extension's default | not read from the element; inferred: `allow-scripts` and `allow-same-origin` (the View's origin is not opaque, `localStorage` works, `top` is cross-origin); the permissions policy allows no camera, microphone, geolocation, clipboard or payment feature | **ok**: the 1 KiB module and `kn-ui-core` (3,145,503 bytes) compile and instantiate; decode 116 ms, `new UiCore` succeeds | allowed by the CSP (`font-src 'self' data:`) |
| claude.ai (remote HTTPS) | not run (Craig, 2026-12-01: Desktop only for now) | not run | not run | not run |

**R6a's gate passes on Claude Desktop**, so the build continues (R6a: at least one host). claude.ai
is recorded when it is run; until then it is a host where R6a's error state is the fallback.

The Claude Desktop record, from `spike_report` (the View's own `securitypolicyviolation` events; no
`<meta>` policy; the sandbox subdomain is shown as `<hash>`):

```text
default-src 'self'; script-src 'self' 'unsafe-inline' 'unsafe-eval' blob: data: https://assets.claude.ai;
style-src 'self' 'unsafe-inline' https://assets.claude.ai; img-src 'self' data: blob: https://assets.claude.ai;
connect-src 'self' https://<hash>.claudemcpcontent.com blob: data:; font-src 'self' data: https://assets.claude.ai;
media-src 'self' blob: data: https://assets.claude.ai; worker-src 'self' blob: https://assets.claude.ai;
frame-src blob: data:; base-uri 'self'; object-src 'none';
frame-ancestors https://claude.ai https://preview.claude.ai app://localhost; form-action 'self';
webrtc 'block'; upgrade-insecure-requests; block-all-mixed-content
```

- The View is served from `https://<hash>.claudemcpcontent.com/mcp_apps?stable-origin=true&…`, in a
  proxy frame of the same origin, under `https://claude.ai` (`ancestorOrigins`). Desktop draws
  claude.ai's web client, and its `initialize` names the client `claude-ai`, protocol
  `2025-11-25`, with the extension `io.modelcontextprotocol/ui` (`text/html;profile=mcp-app`).
- `ui/initialize` answers protocol `2026-01-26`, host `Claude 1.0.0`, and `hostCapabilities`
  `openLinks`, `downloadFile`, `updateModelContext`, `message`, `serverTools`, `serverResources`,
  `logging` and `sandbox.csp` (our three domain lists, empty; `baseUriDomains` is not echoed). The
  host context carries `theme`, `locale`, `timeZone`, `platform`, `deviceCapabilities`,
  `availableDisplayModes` and `styles`.
- A `fetch` to an outside host and a remote image are refused (`connect-src`, `img-src`); `eval`,
  `new Function` and a `blob:` worker run.

**Departures this record makes from the text above** (the rules stand; their reasons are
corrected):

1. R6's Why says the host default has `connect-src 'none'`. Claude Desktop's `connect-src` admits
   the View's own sandbox origin, `blob:` and `data:`. No Kelta origin and no third party is
   admitted, so C2 holds as stated: the View reaches Kelta only through the host's `tools/call`.
2. R7 keeps the system font stack although Desktop admits `data:` fonts: the extension's default
   refuses them, and one build serves every host.
3. The View's origin is stable and not opaque, so its storage outlives one View. The view app
   writes no `localStorage`, `sessionStorage`, IndexedDB or cookie (`build.test.ts` checks the
   bundle names none), so nothing one View sees is left for another.
4. R23's recorded host policy is the policy above with the sandbox `allow-scripts allow-same-origin`
   and the sandbox subdomain replaced by the test page's own origin.

### R7 — the measured build

`pnpm --filter @kn/mcp-view build`, deterministic across runs (`built/manifest.json`):

| Part | Raw bytes | Brotli (q11) bytes | Budget |
|---|---|---|---|
| `view.html` | 5,086,242 | 1,284,558 | 5,242,880 raw, 1,677,722 brotli |
| its base64 WASM | 4,194,004 | 1,065,609 | |
| its script | 829,522 | | |
| its CSS | 62,100 | | |

It fits, with about 152 KB raw and 385 KB brotli to spare.

### Departures in the build

1. **R3, system collections.** `core_views::validate` checks the fields only of a collection its
   catalog knows and skips any other, which publishing relies on for collections that are not
   loaded. In the view catalog every readable collection is loaded, so kn-mcp adds the refusal
   itself: a source whose `collection` is not one of the caller's non-system readable collections
   is `VIEW_SOURCE_UNRESOLVED` at `/sources/<name>/collection` (`view::check`).
2. **R20, the consent.** The sentence made kn-mcp's `description` 1,056 characters, over the
   manifest's 1,000. The opening clause is shortened ("from the caller's view of the tenant, and
   config tools for a caller who may customize setup"); the grants and the type lists are unchanged.
3. **R21, the mirror.** `scripts/monorepo/export.sh` exports all of `kn-sdk-web/`. `@kn/mcp-view`
   is private and reads kn-protocol in place, so `scripts/monorepo/export.py tree` now drops every
   `packages/*` whose `package.json` is `private`.
4. **R21, affected set.** `kn-protocol/ui/mcp-view/**` and `schemas/mcp/**` also run `kn-ui-core`,
   whose `models::tests::only_excluded_blocks_write_or_use_ports` reads the catalog.
5. **R9, the bundle.** `@kn/blocks`' registry imports every block. The view app has its own
   registry (`src/registry.tsx`, the kept keys only), and the build points blocks' registry at it,
   so no excluded block's code is bundled (`registry.test.ts`).
6. **R11, tool errors.** Besides R11's three codes, `PLATFORM_TIMEOUT` is the core's `timeout`
   failure, and any other tool error or a malformed result is `network`.
7. **R10, client settings.** kn-protocol's settings catalog lists 5 client settings with
   defaults; for any other key the core falls back to its own default.
8. `only_excluded_blocks_write_or_use_ports` drives every render fixture's kept nodes with every
   model event; the fixtures' data does not reach `kn.stage-path`, `kn.tree`,
   `kn.signature-input` or `kn.scan-input`, so for those four blocks it is a partial guard (they
   are excluded either way).
9. **R13 / R23, the refusal case.** kn-mcp lists no tool without `app` visibility (a tool with no
   `visibility` is `["model","app"]` in MCP Apps), so the case tells the test host to treat
   `list_records` as model-only and also checks that an unlisted tool is refused.
10. **R23, the host's attributes.** R6a's record inferred the sandbox and permissions policy. The
    test host uses `allow-scripts allow-same-origin`, turns off camera, microphone, geolocation,
    clipboard and payment, and leaves out `frame-ancestors` (a `<meta>` policy cannot carry it).
11. **R8, the chart.** The case draws a `kn.chart` bar chart of the row count grouped by `body`.

### The black-box run (2026-12-07)

Every written p8 MCP black-box case ran against a stack for the first time: this slice's
(`mcp-view.spec.ts`, `mcp-view-ui.spec.ts`), [p8/10](10-mcp-saved-views.md)'s
(`mcp-saved-views.spec.ts`, `mcp-saved-views-ui.spec.ts`), [p8/11](11-view-check-gaps.md)'s three in
`mcp-view.spec.ts`, [p8/12](12-mcp-2026-07-28.md)'s (`mcp.spec.ts`) and
[p8/17](17-mcp-view-authoring.md)'s (`mcp-view-authoring.spec.ts`, `mcp-view-authoring-ui.spec.ts`),
all in `acceptance/platform-modules/`. The stack was the **all-in-one** Phase 5 test stack plus
`compose/overlays/p8.test.yaml`, built from the branch, with `KN_PHASE=8` and one Playwright worker. Each
selection passed twice in a row on a fresh stack: `@p8-08|@p8-10|@p8-11|@p8-17` (103 cases) and
`@p8-12` (17 cases, one of them the proposed exclusion below). They are the Phase 8 gate list
[`acceptance/gate/p8.yaml`](../../acceptance/gate/p8.yaml) (groups `mcp-views` and `mcp-transport`).

**Defects the run found, fixed in the same PR:**

1. **kn-mcp: system collections in a view** (R1, R3, R14.3). Since [p8/06](06-mcp-admin-read-plan.md)
   R6, `list_records`' enum also names the system collections an agent may read. `show_view` built
   its catalog from that enum, so a view over `ui-views` checked, `view_request` relayed
   `/api/ui-views`, and a caller who reads only system collections was still offered both tools.
   `view::user_enum` keeps the non-system names for all three (`view::tests::agent_readable_system_collections_stay_out_of_views`).
2. **`@kn/mcp-view`: no error state when the core cannot load** (R6a, R11). Since
   [p8/15](15-line-grid.md) the WASM is inflated before `loadUiCore`; bytes that do not inflate
   rejected before the app mounted, so the View stayed blank. A failed inflate now gives the core
   empty bytes, and the app mounts and shows its error state.
3. **core-authz: a delegated caller's record page and related lists** ([p8/10](10-mcp-saved-views.md)
   R8, R18). `GET /api/agent-record-pages/{c}` and the definition's `relatedLists` decided a
   delegated read with `access::load`'s meet. That meet intersects the held permissions before it
   meets the grants, so it loses a read the caller has through `VIEW_ALL_DATA`. An admin's
   delegated `show_record` answered `COLLECTION_NOT_FOUND`, and its related lists were empty. Both
   now ask the compiled bundle, the record gate's own decision (`Authorization::allows`,
   `read_fields`); `access::load` stays the fallback before a bundle is compiled
   (`authz_it::agent_views::{delegated_record_page_reads_on_the_meet, delegated_related_lists_read_on_the_meet}`).
4. **kn-ui-core: related rows in the View linked nothing** (p8/10 R18). A related row's link is the
   route whose target names its collection's record page. The View's manifest lists routes as
   `{name, path}` with no target, so no row matched. A row now falls back to the enclosing
   `kn.record-detail`'s own `routes.detail` when the manifest lists that route without a target,
   as its header's Open in Kelta and its "View all" do
   (`models::tests::related_rows_link_through_the_details_route_without_targets`). A record field's
   reference in the View still links nothing: it has no enclosing detail route to fall back on
   (open, p8/10 R18).

**Tests corrected** (the cases were wrong, not the code): `contractVersion` 3 since p8/17; a text
node's member is `value`, not `text`; `view.v1`'s schema prose names `$ref`, so R2's check walks the
schema's members, not its text; the chart groups by a field the row has; "neither tool" reads the
caller's non-system enum (the `systemCollection` attribute); "a draft links nothing" puts the
record's title in its body slot, which replaces the default fields (p2/34 R4); and p8/12 Q4's case
checks `_meta.ui` on the 2026 `tools/list` entry, where R1 puts it (a `tools/call` result carries
no `_meta.ui`). In p8/10's UI cases, an assigned page's `kn.record-section` takes its field as a
`kn.record-field` child (the section has no `fields` prop), and the inert button's saved view
launches a flow the case makes with the operation `flow.launch` (publishing checks both); that case
skipped when the stack refused its view, and now fails instead, since a skip fails a gate run.

**Why CI does not run them.** CI's acceptance job validates and counts the gate lists but brings up
no stack. The gate (`gate.yml`) runs a list only up to `distribution.yaml`'s phase, which has since
passed 8, so `p8.yaml` can be dispatched. Until a run passes, the cases run on a local stack, as above.

**Not gated.** `› a 2026 request to an install held at the previous version is told to use a 2025
version` (p8/12 C11) needs a kn-mcp version before 1.11.0 listed in tenant B; a stack seeds only
its own build's version, so the case always skips. It is a proposed exclusion in `p8.yaml`, awaiting
Craig's OK; kn-mcp's unit tests cover C11. The p8/05, p8/06, p8/07 and p8/09 cases joined the list
on 2026-12-31 (groups `mcp-operations`, `mcp-admin` and `mcp-oauth`).
