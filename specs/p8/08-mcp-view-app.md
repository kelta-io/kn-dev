# P8.08 — kn-mcp view app: Kelta views drawn inside the agent's client (MCP Apps)

> **Status:** ⚪ Draft (extractor, 2026-12-01); §5 waits for Craig. **Security slice:** kn-mcp's
> crates are a security path whole (spec p5/14 C24), and the new `@kn/mcp-view` package decides
> which effect of the UI core reaches which capability of a third-party host. Craig reviews this
> spec, the reviewer bot reads it, and its code PRs never auto-merge (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/`, `kn-sdk-web/` (new
> `packages/mcp-view/`), `kn-protocol/` (`modules/kn-mcp/`, a schema), `monorepo/`, `.github/`,
> `acceptance/platform-modules/`, `inventory/` · **Extractor session:** the session that adds this
> file · **Implementer session:** a different session (CLAUDE.md → Spec workflow)
> **Reference:** none for the mechanism. Today's Kelta has no way to show its UI inside an agent's
> client; its in-app AI chat (`ai.chat`, dropped 2026-11-17) answered in markdown. The job comes from
> how Kelta's users work today: they ask Claude Desktop about Kelta data next to their other
> sources, and get tables and numbers back as text. Every claim about kn-dev was checked at
> `51ab17cb` (`main`, with p8/04–p8/07 merged).
> **External standard:** the MCP Apps extension, `io.modelcontextprotocol/ui`, SEP-1865,
> specification `2026-01-26` (Stable), `github.com/modelcontextprotocol/ext-apps`
> `specification/2026-01-26/apps.mdx`. Its terms are used as defined there: host, View, UI resource,
> tool visibility, host context.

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

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| A sans-I/O UI core that opens a **definition target** (an unsaved `view.v1`), admits it against the served catalog, and asks its host for every read as an `http` effect | p2/46 R37 (`open {target: {definition}}`), R43 (auth stays in the host), R44 (the URL policy is the core's); `kn-sdk-web/packages/ui-core` (`loadUiCore`, `createDriver`, `Host`) | the View's whole runtime (R8–R12) |
| The web renderer of the render tree | `@kn/blocks` view runtime (`CoreView.tsx`, `registry.tsx`), `compiled.json` | drawing the tree inside the View (R8) |
| The caller-independent view checker, a pure crate | kn-core `core-views` (no I/O; already a dependency of `kn-ui-core`) | checking the agent's definition before the View opens it (R3) |
| The per-request catalog, the generated operation set and the claimed operations | kn-mcp `catalog.rs`, `operations.rs` (`Operations::of`, `CLAIMS`), p8/05 C4–C8 | deciding exactly which requests the View may relay (R14) |
| `kn-protocol/generated/agent-operations.json` (every operation's method, path template and tag) | p8/04 R6 | matching a relayed request to one operation (R14) |
| A committed browser build checked by a CI rebuild | `@kn/ui-core`'s `wasm/` and the `UI core WASM` job (p2/46 R55) | the View's single HTML file (R7, R21) |
| The public base URL | the platform setting `platform.public-base-url` (kn-mcp `settings.rs`) | the workspace link in the text result (R4) |

### Terms

| Term | Meaning |
|---|---|
| view app | kn-mcp's one UI resource, `ui://kn-mcp/view`: a single self-contained HTML document built from `@kn/mcp-view` (R6) |
| view tool | the tool `show_view`, which a model calls to show a definition (R1–R5) |
| relay tool | the tool `view_request`, which only the view app calls: one platform request as the caller, for the core's `http` effect (R13–R17) |
| relayable operation | an operation the relay admits for this caller in this request: one that a tool in the caller's catalog serves (R14) |

## 1. Scope

Inventory rows: `mcp.view-app` (new), `mcp.agent-parity` (the agent surface gains the two tools).

kn-mcp lists a view tool `show_view` whose `_meta.ui.resourceUri` names the view app. An agent passes
a `view.v1` definition. kn-mcp checks its structure against the caller's collections and returns
the checked definition. A host that supports MCP Apps draws the view app, which opens the
definition in `kn-ui-core` (WASM) and draws it with Kelta's web blocks. Each read and each action the
core asks for goes out through the host as a call of the app-only relay tool `view_request`. kn-mcp
admits the call only when a tool in the caller's own catalog already serves that operation, and
sends it as the caller. The view app holds no token and opens no network connection: its CSP has no
`connect-src` (R6). A host without MCP Apps gets a text result that says what was shown.

Out of scope:

- **Saved views by name** (`{view: key}`): `renderUiView` refuses a delegated token (p5/01 C11), and
  changing that is a core-authz decision of its own (§5 Q1);
- **Navigation into the workspace**: route keys come from the UI manifest, which no agent reads
  (`getUiManifest` is tagged `never` `transport`). An `openExternal` link still opens through the
  host (R11);
- **Realtime updates, uploads, downloads, the scanner, location and ink**: the view app offers none
  of these capabilities to the core (R11);
- **A "save as page" button**: the agent saves a shown definition through the config tools it
  already has (`plan_config` with a `ui-views` item, p5/15). R4's text says how;
- MCP prompts (p8/07 C20 stands), and the in-app chat (not planned).

New black-box cases are `acceptance/platform-modules/tests/mcp-view.spec.ts` (`forSlice('p8/08')`):
JSON-RPC cases, plus one browser case that hosts the view app in a test page acting as the MCP Apps
host (R23). No earlier gate suite moves. The Phase 8 gate list gains the file.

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
| R1 | **Listing.** `tools/list` includes `show_view` for a caller with at least one readable collection (p5/14 C11's read enum is not empty). Its `_meta` is `{"ui": {"resourceUri": "ui://kn-mcp/view"}}`, with `visibility` left at the default `["model", "app"]`. Annotations: `readOnlyHint: true`, `openWorldHint: false`. Its description says what a view is, names the runtime block keys the view app draws (R9), and points to `kn://docs/view-app`. | yes | MCP Apps → tool linkage. kn-mcp is stateless (K2), so it cannot remember whether `initialize` offered the extension: it always sends `_meta`, and a host without the extension ignores it (C1) |
| R2 | **Input.** `{definition, title?, params?}`. `definition` is a `view.v1` object, `title` a string of 1–120 characters (default: the definition's own title, else "Kelta view"), and `params` an object of string values (`$route` values the definition binds). The schema is kn-protocol's `view.v1` dereferenced once per process, as p5/15 C4 does for the config schemas. Any other member is `INVALID_ARGUMENT`. | yes | One input shape: a model that writes views writes one document |
| R3 | **Check.** Before answering, kn-mcp checks the definition with `core-views`' caller-independent checker against the view app's catalog (R9), for area `app` and the `web` renderer, with the default `ui.views.*` limits. It then checks each source's collection against the caller's readable collections and each named field against that collection's definition (the catalog read of p5/14 C11, so no new read). A definition over the module setting `max-view-bytes` (integer 4096–262144, default 65536) is `INVALID_ARGUMENT` without a check. Any failure is the tool error status `422`, code `VIEW_INVALID`, with one error per diagnostic: its `code` (`VIEW_SOURCE_UNRESOLVED`, `VIEW_SOURCE_INVALID`, `VIEW_COMPONENT_UNKNOWN`, …, as the checker names them) and `source.pointer` into `definition`. | yes | A model fixes what it can see. The View would refuse the same definition (p2/46 R37 `VIEW_UNAVAILABLE`), but the model never sees what the View shows. The caller-dependent checks stay where they are: a hidden field is the node's `denied` error inside the View (p2/46 R43) |
| R4 | **Result.** On success, `structuredContent` is `{"kind": "kn-view", "contractVersion": 1, "title", "definition", "params", "workspace": {"origin", "slug"}}`, with `definition` as checked. `content` holds one text block: the title, one sentence that the view loads its data in the client as the user, a link to the workspace (`{platform.public-base-url}/{slug}/app`), and how to keep it as a page (call `plan_config` with a `ui-views` item holding this definition). The result holds no record data. | yes | The View reads its own data (R12), so the model's context does not fill with rows it did not ask for. A host without MCP Apps shows the text (C1) |
| R5 | **No state.** `show_view` writes nothing, keeps nothing, and makes no platform request beyond the catalog read every call already makes. Showing the same definition twice is two independent Views. | no | K2 |

### The view app

| # | Rule | Visible? | Why |
|---|---|---|---|
| R6 | **The resource.** `resources/read` of `ui://kn-mcp/view` answers one content item: `uri`, `mimeType` `text/html;profile=mcp-app`, `text` the view app's HTML, and `_meta` `{"ui": {"csp": {"connectDomains": [], "resourceDomains": [], "frameDomains": [], "baseUriDomains": []}, "prefersBorder": true}}`. The bytes are the same for every tenant and caller, and are compiled into kn-mcp (`include_str!` through a link, R21). `resources/list` does not list it, and `resources/templates/list` does not change. Any other `ui://` URI is JSON-RPC `-32002` (resource not found, as p5/14 C15). | yes | MCP Apps → UI resources. Empty CSP lists give the extension's default CSP, including `connect-src 'none'`: the View cannot reach any server, Kelta's included, so its only I/O is the host's proxied `tools/call` (C2) |
| R7 | **One file, bounded.** The view app is one HTML5 document with every script, style, font and the UI core's WASM inline (WASM as base64). There is no external URL, `eval`, `new Function` or remote import. Budget: at most **5 MiB** raw and **1.6 MiB** brotli (quality 11). The UI core's WASM is today 3,145,503 bytes, 784,916 brotli (`packages/ui-core/wasm/manifest.json`). The budget is checked by CI (R21). `resources/read` of the view app is not bounded by `max-result-bytes`, which bounds tool results only. | no | The default CSP allows `'unsafe-inline'` scripts and nothing remote. Inlining also means the View can never load a WASM that differs from the one kn-mcp shipped |
| R8 | **Boot.** The View sends `ui/initialize` with `appCapabilities` `{"availableDisplayModes": ["inline", "fullscreen"]}`, then `ui/notifications/initialized`. It waits for `ui/notifications/tool-result` and reads `structuredContent`; anything other than `kind: "kn-view"` with `contractVersion` 1 shows the error state "This result is not a Kelta view". It then compiles the WASM (`loadUiCore`) and opens one session, `open {target: {definition, name: "mcp-view", area: "app", params}, sizeClass}`, with `preview` false. It draws the render tree with `@kn/blocks`' renderer. The theme is Kelta's default theme in the host's `theme` (`light` or `dark`); the locale and zone are the host context's `locale` and `timeZone` (else `en-US` and `UTC`). | yes | p2/46 R37's definition target is the builder preview's path. It needs no render read and no watch, which is why it works with no UI manifest |
| R9 | **The catalog.** The view app's catalog is `@kn/blocks`' compiled runtime catalog (`view-runtime/compiled.json`) at build time: the first-party runtime blocks with the `web` renderer, and no `bundle: setup` block. Module bundles and tenant data catalog entries are not in it (§5 Q3). The same list is compiled into kn-mcp for R3 (`kn-protocol/ui/mcp-view/catalog.json`, written by the build and checked by diff, R21). | yes | The block the model may name is a block the View can draw; R3 and the View check against the same list |
| R10 | **The manifest.** The core gets a synthetic manifest: no routes, no menus, no slot assignments, and the client settings' defaults from kn-protocol's settings catalog. Its `permissions` are the caller's `GET /api/me/permissions` (the meet, p5/01 C11), read once at boot through the relay. A change of grants shows in the next View, not in an open one. | no | The core needs a manifest (p2/46 R36), but none of an end user's routes or menus apply inside an agent's client |
| R11 | **Effects.** The View's `Host` maps each core effect: <ul><li>`http` → `tools/call` `view_request` (R13), answered with the relay's status, headers and body;</li><li>`openExternal` → `ui/open-link` (the host may ask the user);</li><li>`toast` → the View's own toast;</li><li>`confirm` → the View's own dialog, with the core's prompt and nothing else;</li><li>`signedOut` → the state "Sign in to Kelta again in your client", with no retry (p2/46 R43);</li><li>`navigate`, `realtimeSend`, `pickFiles`, `upload`, `saveFile`, `scan`, `locate`, `renderInk` and `recordAction`: none offered. The context's `capabilities` name none of them, so the core draws the controls that need them as unavailable, as on any host without the port.</li></ul> The View also sends `ui/notifications/size-changed` when its height changes, and handles `ui/notifications/host-context-changed` (theme, locale, zone, size class) by re-opening the session. | yes | p2/46 already has per-host capabilities. This host has the fewest, and every one it has crosses the host's own consent points |
| R12 | **Refresh, not realtime.** The View has a refresh control that closes and re-opens the session. It never polls. | yes | There is no socket (R6). A user who wants fresh numbers asks for them |

### The relay tool

| # | Rule | Visible? | Why |
|---|---|---|---|
| R13 | **Listing.** `tools/list` includes `view_request` whenever it includes `show_view`, with `_meta` `{"ui": {"resourceUri": "ui://kn-mcp/view", "visibility": ["app"]}}`. Its description begins "Used by the Kelta view app only." Input: `{method, path, query?, body?}`: `method` is `GET`, `POST`, `PATCH` or `DELETE`; `path` is workspace-relative, starts `/api/`, and has at most 512 characters; `query` maps strings to strings; `body` is a JSON:API document. | yes | MCP Apps → visibility: the host must not offer an app-only tool to the model, and must refuse an app's call to a tool without `app` |
| R14 | **Admission.** The relay admits a request only when every one of these holds; otherwise it sends nothing. <ol><li>The path is canonical: no `.` or `..` segment, no empty segment, no `%2F` or `%5C`, no fragment, and percent-decoding changes no `/`.</li><li>Method and path match exactly one operation of `agent-operations.json` under the server `/{tenantSlug}` (template segments match one non-empty segment).</li><li>That operation is relayable: a tool in this request's catalog for this caller serves it. Either it is an operation tool of `Operations::of(catalog, limits)` (gates, toolsets and `max-operation-tools` included), or it is claimed (`CLAIMS`) by a hand-written tool this caller is listed. Where that tool has a `collection` enum, the path's `{collection}` must be in it.</li><li>Its tier is `read` or `write`. A `plan`-tier operation and K3's security-area rule refuse it, whatever the catalog says.</li></ol> A refusal is the tool error status `403`, code `VIEW_REQUEST_REFUSED`, `meta.reason` one of `path`, `unknown-operation`, `not-in-catalog`, `plan-tier`. The refusals are distinguished because the View is Kelta's own code and the model sees no tool error of it. | yes | The relay can never be wider than the tools the agent already has (K1, K3): it adds a way to call them, not a power. It reuses p8/05's set, so a toolset an admin switches off is off for the View too |
| R15 | **The call.** An admitted request is one platform request as the caller (`RouteCall` with the delegated token, as every tool), with the route's deadline less 2 s. kn-mcp adds `Accept` and, with a body, `Content-Type` `application/vnd.api+json`, and forwards no other header from the input. The result's `structuredContent` is `{status, headers, body}`. `headers` holds only `content-type`, `etag`, `location` and `retry-after`; `body` is the parsed JSON or `null`. A platform `4xx` or `5xx` is a successful tool result carrying that status, not a tool error, so the core sees the answer it expects (p2/46 R43: `401` signs out, `403` is `denied`). The result is bounded by `max-result-bytes` (K4). | yes | The core's `http` effect expects an HTTP answer, and p2/46 decides what each status means. Translating statuses here would make two places decide |
| R16 | **Model calls.** A host that ignores `visibility` may list `view_request` to the model. Such a call is admitted by R14 exactly as the View's would be. kn-mcp cannot tell the two apart and does not try. | yes | R14 makes the relay no wider than the catalog, so a model reaching it gains nothing it did not have. Its description says to use the named tools instead |
| R17 | **Telemetry.** `kn_mcp_tool_calls_total{tool}` gains `show_view` and `view_request`. A new counter `kn_mcp_view_requests_total{outcome}` (`sent`, `path`, `unknown-operation`, `not-in-catalog`, `plan-tier`) records each relay decision. No path, collection or id is a label (p5/14 C19). | no | Operators see whether Views are used and why requests are refused, with closed labels |

### Docs, settings and packaging

| # | Rule | Visible? | Why |
|---|---|---|---|
| R18 | **The doc.** A new agent doc, `kn://docs/view-app` (`kn-mcp/docs/agents/view-app.md`), explains when to show a view instead of answering in text: a series, a breakdown, a list longer than about ten rows, a KPI with a delta. It names the blocks the view app draws, gives three short example definitions (a `kn.chart` over an `aggregate` source with `timeBucket`, a `kn.data-table` over a `query` source, `kn.stat` tiles with a `kn.date-range-input`), and says how to keep a view as a page. `kn://docs/views` links to it. | yes | Agents pick tools by their descriptions and docs. The examples are the shortest path to a definition that passes R3 |
| R19 | **The module setting** `max-view-bytes` (R3), in kn-mcp's `module-settings.json`, in a new kn-mcp version. No other setting: the View has no knob an operator needs. | yes | Rule 1 |
| R20 | **Consent.** kn-mcp's consent description gains one sentence: "In clients that support it, shows Kelta views that read your data as you." The delegated grant does not change. | yes | The admin who installs kn-mcp learns that it now draws UI. It needs no new permission because the relay reads only what the tools read |
| R21 | **The build.** A new package `kn-sdk-web/packages/mcp-view` (`@kn/mcp-view`, private, not released to the mirror) builds `built/view.html` and `built/catalog.json` (R9), plus a manifest with both SHA-256s, the source commit and the R7 sizes. The built files are committed. kn-mcp embeds `view.html` through the link `kn-mcp/crates/kn-mcp/view-app` → `kn-sdk-web/packages/mcp-view/built/` (`monorepo/symlinks.txt`). A new CI job, **`MCP view app`**, runs when `@kn/mcp-view`, `@kn/blocks`, `@kn/ui-core` or the committed WASM is affected. It rebuilds, checks R7's budget, and fails unless the rebuilt files equal the committed ones, with an artifact to commit, as `UI core WASM` does. `monorepo/affects.toml` maps `packages/mcp-view/built/**` to kn-mcp. | no | kn-mcp's image is a Rust build with no Node stage (`kn-mcp/Dockerfile`). Committing the built file keeps it that way, and the diff check keeps the file honest (the `@kn/ui-core` precedent) |
| R22 | **Security paths.** The code PR adds `/kn-sdk-web/packages/mcp-view/` (its `Host` decides which effect reaches which host capability, R11) and `/kn-protocol/ui/mcp-view/` (the catalog R3 checks against) to `.github/security-paths.yaml`. kn-mcp's crates are already listed. | no | Rule 10 |

### The proof

| # | Rule | Visible? | Why |
|---|---|---|---|
| R23 | **A test host.** The browser case hosts the view app in a Playwright page that plays the MCP Apps host by the spec: a sandboxed iframe (`sandbox="allow-scripts"`) with the resource's HTML and the default CSP as a `<meta>` policy. It answers `ui/initialize` with a host context and sends the `show_view` result as `ui/notifications/tool-result`. It proxies the View's `tools/call` to kn-mcp with the test caller's token, and refuses a View call to a tool without `app` visibility. The page is test code in `acceptance/platform-modules/support/mcp-view-host.ts`. | no | No real host runs in CI. The test host does what the spec says a host does, so a case that passes there fails only on a host's own departure |

### Design calls

| # | Call | Why |
|---|---|---|
| C1 | `_meta.ui` is always sent, and the text result carries the meaning. | kn-mcp is stateless (p5/14 C9): `initialize`'s client capabilities are gone by the next request. Unknown `_meta` is ignored by spec. |
| C2 | The View reaches Kelta only through the host's `tools/call`, never by `fetch` (empty `connectDomains`). | The host proxies every call on its own authenticated connection, so the View never holds a credential. The host can log, rate or refuse each one, and one CSP fits every tenant. A View that called the edge directly would need a token in the iframe, CORS on the API and a per-tenant CSP. |
| C3 | The client-side core over WASM, not a server-rendered tree. | It reuses p2/46 unchanged: the same admission, effects, controls and formulas as every other renderer, interactive with no server state. The alternative, kn-mcp running `kn-ui-core` natively and sending trees, needs session state that a stateless kn-mcp does not have. It is the fallback only if hosts refuse WebAssembly (§5 Q2). |
| C4 | Definitions only, no saved views, in this slice. | Saved views need `renderUiView` to admit a delegated token, which changes p5/01 C11 for one route: a core-authz decision with its own review (§5 Q1). Definitions need no core change. |
| C5 | No new toolset. `show_view` and `view_request` are hand-written meta tools, listed with the record tools. | They serve no API operation of their own. The relay serves only operations other tools already serve. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The in-app AI chat's markdown answers | not planned; the agent's own client renders text | ROADMAP → Decisions, 2026-11-17; `ai.chat` `drop` |
| An A2UI wire format | MCP Apps is the standard the agents' clients implement, and `view.v1` is already a declarative catalog format; an A2UI adapter has no client to serve | MCP Apps 2026-01-26 host list (Claude, Claude Desktop, VS Code, Goose, …) |
| The legacy flat key `_meta["ui/resourceUri"]` | deprecated by the extension, to be removed before GA | MCP Apps → tool linkage |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Saved views by name?** Today a delegated token cannot render a saved view (p5/01 C11): the
  admission proves on the caller's own profile. "Show me the pipeline dashboard" needs it.
  *Recommendation:* a follow-up security slice that lets `renderUiView` admit a delegated token,
  proving the admission on the meet (the caller's profile ∩ the install's consent), as p8/06 did for
  kn-identity's admin reads. `show_view` then takes `{view}` as a second input shape. It is kept out
  of this slice so that this one changes no core authorization.
- **Q2. What if a host refuses WebAssembly?** The extension's default CSP has `script-src 'self'
  'unsafe-inline'` and does not mention `'wasm-unsafe-eval'`. Chromium blocks WASM compilation under
  a CSP without it. *Recommendation:* the implementer's first step is a spike before any kn-mcp
  code: a trivial MCP App that compiles a 1 KiB WASM module, tried in Claude Desktop and claude.ai.
  If both run it, build as specified. If either refuses, stop and bring Craig C3's fallback:
  kn-mcp runs `kn-ui-core` natively, and the view app becomes a pure renderer of the render tree with
  read-only Views (no state between calls).
- **Q3. Module and tenant catalog blocks?** The view app draws first-party runtime blocks only (R9).
  A module's catalog block (kn-observability's metric blocks, say) is not drawn.
  *Recommendation:* not now. Module blocks are declarative views over the same catalog (p4/16), so
  most already reduce to first-party blocks. A later slice can let kn-mcp serve the tenant's served
  catalog to R3 and the View once a tenant needs it.
- **Q4. Writes from a View?** As specified, a View's actions run, through the relay, the
  `write`-tier operations the caller's tools already offer: a form submit, a record action, a flow
  run. The core's own confirm dialog guards each action that asks for one. *Recommendation:* keep
  them. They are no wider than what the model can already do with the same tools, and a button the
  user clicks is more deliberate than a tool call the model makes. The alternative is to open
  every View with `preview: true` (actions inert), which makes Views read-only.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `› tools/list lists show_view with _meta.ui.resourceUri for a reader`, `› a caller with no readable collection gets neither tool` | `acceptance/platform-modules/tests/mcp-view.spec.ts` |
| R2 | `› an unknown member is INVALID_ARGUMENT`; `kn-mcp view::tests::input_schema_is_view_v1_dereferenced` | black-box; kn-mcp unit |
| R3 | `› an unknown block is VIEW_INVALID with a pointer`, `› a collection the caller cannot read is VIEW_INVALID`, `› an unknown field is VIEW_SOURCE_UNRESOLVED`, `› over max-view-bytes is INVALID_ARGUMENT`; `kn-mcp view::tests::checks_against_the_embedded_catalog` | black-box (negative on purpose); kn-mcp unit |
| R4 | `› a valid definition answers kind kn-view with the workspace and no record data` | black-box |
| R5 | `kn-mcp view::tests::show_view_makes_no_platform_request_beyond_the_catalog` | kn-mcp unit |
| R6 | `› resources/read ui://kn-mcp/view answers the mcp-app HTML with empty CSP lists`, `› resources/list does not list it`, `› another ui:// URI is -32002` | black-box |
| R7 | the `MCP view app` job's budget check; `packages/mcp-view/src/build.test.ts › the document has no external URL, eval or remote import` | CI; kn-sdk-web unit |
| R8 | `mcp-view-ui › the view app draws a data table and a chart from show_view's result`, `› a result that is not a Kelta view shows the error state` | black-box (browser, R23) |
| R9 | `packages/mcp-view/src/catalog.test.ts › catalog.json is the runtime catalog without setup blocks`; the job's diff check | kn-sdk-web unit; CI |
| R10 | `packages/mcp-view/src/manifest.test.ts › no routes, settings defaults, permissions from the relay` | kn-sdk-web unit |
| R11 | `packages/mcp-view/src/host.test.ts › http becomes view_request`, `› openExternal becomes ui/open-link`, `› unoffered capabilities are absent from the context`, `› signedOut does not retry`; `mcp-view-ui › a record action asks the core's confirm` | kn-sdk-web unit; black-box (browser) |
| R12 | `packages/mcp-view/src/host.test.ts › refresh re-opens the session and nothing polls` | kn-sdk-web unit |
| R13 | `› view_request has visibility app only`; `mcp-view-ui › the test host refuses a View call to a tool without app visibility` | black-box |
| R14 | `› a readable collection's list is relayed`, `› a dot segment is refused path`, `› an encoded slash is refused path`, `› an unmatched path is refused unknown-operation`, `› a collection outside the caller's enum is refused not-in-catalog`, `› a switched-off toolset's operation is refused not-in-catalog`, `› a plan-tier operation is refused plan-tier`, `› another tenant's slug is refused`; `kn-mcp view::tests::relayable_set_equals_catalog_operations` | black-box (negative on purpose); kn-mcp unit |
| R15 | `› a platform 404 is a successful result with status 404`, `› only the four headers are returned`, `› a large list is RESULT_TOO_LARGE` | black-box |
| R16 | `› a model's view_request is admitted exactly as the View's` | black-box |
| R17 | `kn-mcp metrics::tests::view_request_outcomes_are_closed_labels` | kn-mcp unit |
| R18 | `kn-mcp resources::tests::index_equals_the_files` (extended), `› kn://docs/view-app reads` | kn-mcp unit; black-box |
| R19 | `kn-mcp lib::tests::module_settings_parse` (with `max-view-bytes`) | kn-mcp unit |
| R20 | `kn-mcp package::tests::consent_names_the_view_app` | kn-mcp unit |
| R21 | the `MCP view app` job; `monorepo` symlink check | CI |
| R22 | `scripts/codeowners.py --check` | Guards |
| R23 | `mcp-view-ui › *` run in the platform-modules suite | black-box |
| K1–K4 | the existing `mcp.spec.ts`, `mcp-operations.spec.ts` cases stay green | black-box |

## 7. Contracts touched

- `kn-protocol/modules/kn-mcp/`: a new version with `max-view-bytes` and the consent sentence (R19,
  R20).
- `kn-protocol/ui/mcp-view/catalog.json` (new, generated by `@kn/mcp-view`'s build, checked by diff;
  R9).
- `kn-protocol/schemas/mcp/view-result.v1.schema.json` (new): `show_view`'s `structuredContent` and
  `view_request`'s input and result (R2, R4, R13, R15). The View, kn-mcp and the tests read the one
  schema (rule 9).
- `kn-protocol/generated/agent-surface.json`: the two tools in the hand-written list (p8/04).

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: package map rows for `src/view.rs` (the view tool, the relay, R3's check) and
  the `view-app` link; the tool catalog section.
- `kn-mcp/docs/agents/view-app.md` (new) and `views.md` (R18); `instructions.md` names `show_view`.
- `kn-sdk-web/CLAUDE.md`: the `@kn/mcp-view` row and its build.
- `.claude/docs/ci.md`: the `MCP view app` job.
- `monorepo/symlinks.txt`, `monorepo/affects.toml`.
- `inventory/features.yaml`: `mcp.view-app` to complete when the black-box cases pass.
- `specs/p8/README.md`: this row's status.
