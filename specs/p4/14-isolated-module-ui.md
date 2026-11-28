# P4.14 — Isolated module UI: a tenant version's UI in a sandboxed frame behind a message bridge

> **Superseded by [p4/16](16-retire-module-code-ui.md)** (2026-11-27): isolated module UI is
> removed.
>
> **Status:** ✅ Built (kn-protocol kelta-io/kn-protocol#208; kn-sdk-rust kelta-io/kn-sdk-rust#85,
> in v0.36.0; kn-sdk-web kelta-io/kn-sdk-web#83, in v0.10.0; kn-edge kelta-io/kn-edge#66, in v0.9.0;
> kn-shell kelta-io/kn-shell#112, in v0.11.0; kn-core kelta-io/kn-core#245 (46fd270); kn-dev kelta-io/kn-dev#550,
> 2026-11-13). kn-core is not yet released, `kn` does not yet pin kn-edge v0.9.0, kn-sdk-rust
> v0.36.0 or the kn-core release, and the black-box cases have not run: they need those pins and a
> stack. What the build changed or left is in §10. Spec reviewed (Craig, 2026-11-11:
> "Auto-approve everything"; drafted 2026-11-13).
> Security slice: the spec gets the reviewer bot, and its answers are in §9. Code PRs touch
> security paths: kn-shell `src/boot/**` (the isolated refs, the frame element and the bridge host
> live under `src/boot/isolated/`), `src/views/moduleBlocks.tsx` (key resolution, spec p4/08 §8),
> `index.html` is unchanged; kn-sdk-web `packages/shell-api/**` (the frame side,
> `@kn/shell-api/isolated`), `packages/mfe-vite/**` (`knModule`'s isolated build) and
> `packages/sdk/src/http/**` (the module-route call, C15); kn-edge (the isolated host, its base and
> header profile, the `{isolatedUiOrigin}` placeholder); kn-sdk-rust `crates/kn-routes/` (the base
> `isolated-ui`); kn-core `crates/core-modules/` (the isolated file route, its index, the `ui`
> contributor's tenant branch) and `crates/core-api/src/ui_manifest.rs` (the `isolatedModules`
> builder). They merge on green under rule 10's Phase 4 exception, and each PR body names the
> security paths it touches.
> **Repos:** kn-shell, kn-sdk-web, kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev
> (`acceptance/modules/`, the stack scripts) · **Extractor session:** the p4/14 extractor session,
> 2026-11-13 (started by the Phase 4 orchestrator session) · **Implementer session:** the p4/14 implementer session, 2026-11-13 (started by the Phase 4 orchestrator session)
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. Today's Kelta
> has no isolated module UI: every module bundle runs same-origin with the admin's session, and the
> pinned hash is the whole trust model (`MC:479-484`, `UB:16-22`). So this slice keeps the jobs of
> spec p4/08's §2 and designs the boundary new.

Reference paths and short names are spec [p4/08](08-module-ui.md)'s (`MC`, `UB`, `PC`, `PS/`).
"Spec p1/NN" to "p4/NN" are other slices, and their terms are used as defined there: the shell,
the loader, the UI manifest and its stamp, `manifest.changed`, the import map (spec p1/11, p2/09a,
p2/33); descriptors, contracts, placements and the view runtime (spec p2/09, p2/29); module
versions, the two stores, `ModuleBlobs` (spec p4/01); installs, the plan, consent, contributors,
`MODULE_HOST` (spec p4/03); module routes, the route call, the `module` header profile (spec
p4/06); registered versions, tenant versions, module refs, module components, the UI file index,
the `ui` contributor, U1–U10 and L1–L6 (spec p4/08). The README's design call 8 and its Decisions
Q1 and Q2 apply.

## 1. Scope

Inventory rows: none of its own (README row 14: "— (Q1)"). It finishes the job of
`core.modules.ui-bundles` for modules installed by URL, which spec p4/08 left as a blocker, so its
black-box cases are listed under that row.

Craig decided that a tenant admin may install any module by URL, with consent (Q1). Spec p4/08 runs
a module's UI on the app origin only when the platform operator registered its version, because
same-origin code acts as whoever opens the page, in every workspace that person is signed in to
(spec p4/08 C2). A version a tenant admin fetched by URL may be anyone's code. Until this slice its
UI is the install blocker `MODULE_CAPABILITY_UNSUPPORTED` at `/ui` (spec p4/03 C10, p4/08 C1, C15).

This slice lets that UI run, behind a real boundary:

- **A sandboxed frame on its own origin.** Each placed component of a tenant version renders in an
  `<iframe sandbox="allow-scripts">`. The frame's document comes from the **isolated origin**, a
  host the platform operator gives to module UI alone, and its response carries
  `Content-Security-Policy: sandbox allow-scripts` and a CSP that closes the network. So the frame
  runs in an opaque origin, never the app origin, whether it is framed or opened on its own.
- **A message bridge.** The frame reaches the shell only through `MessageChannel` messages of the
  bridge protocol `ui-bridge.v1` (kn-protocol). The shell's side lives in kn-shell `src/boot/isolated/`;
  the frame's side is `@kn/shell-api/isolated` (kn-sdk-web), which a module bundles.
- **The bridge offers only what the consent grants.** The frame gets the props the tenant's view
  gives the node, the theme, the locale and the module's own copy. It may resize itself, emit the
  events its contract declares, open the module's own pages, and call **the module's own routes**
  (spec p4/06) as the person using the page. Each route call is checked for that person by the
  edge and core, and the module answers it with its principal's consented grants. Nothing else: no
  token, no record API, no other module's routes, no setup, no URL of the frame's choosing. The
  module's own packaged views cannot bind the person's data into its frames either (I5).
- **The user's token never enters the frame.** No bridge message carries a token, and the frame
  cannot read the shell's storage, cookies or DOM.
- **Registration is what makes a version trusted.** A registered version's UI runs same-origin
  (spec p4/08). A tenant version's UI runs isolated. A version is never both.

This slice builds:

1. **The isolated origin**: the platform setting `edge.isolated-ui.origin`, and the edge's
   isolated host, where only the isolated file route answers (C2, C3).
2. **The isolated file route** in kn-core, the frame document core writes for each component, its
   header profile `isolated-ui`, and the per-tenant index (C4–C7).
3. **The shell's CSP** `frame-src {isolatedUiOrigin}` (C8).
4. **The manifest member** `isolatedModules` (C9).
5. **The shell's isolated refs, the frame element and the bridge host** (C10–C16).
6. **The `ui` contributor's tenant branch**: checks I1–I5 and the isolated consent (C17).
7. **The attribution line** above each isolated node (C18).
8. **The SDK's frame side**: `@kn/shell-api/isolated` and `knModule`'s isolated build (C19).
9. **Settings, metrics and stack wiring** (C20, C21).
10. **Tests** (§6): `acceptance/modules/tests/isolated-ui.spec.ts`, its browser cases, and each
    repo's unit tests.

It moves no gate suite. Its black-box cases are `forSlice('p4/14')`, which the Phase 4 gate runs
(slice 15). The gate's stub module is installed by URL, so its UI runs here (README → The gate).

### Terms

| Term | Meaning |
|---|---|
| isolated version | A tenant version (spec p4/08 Terms) with a `ui`: its UI runs only isolated. |
| isolated origin | The origin in `edge.isolated-ui.origin` (C2). It serves isolated module UI and nothing else. |
| isolated host | The isolated origin's host and port, as the edge matches `Host` (C3). |
| frame | One `<iframe>` the shell renders for one placed node of an isolated module component (C12). |
| frame document | The HTML document core writes for one component of an isolated version (C5, Annex A). |
| bridge | The `MessageChannel` between the shell and one frame, and the protocol `ui-bridge.v1` it speaks (C13, Annex B). |
| host side | The shell's end of a bridge (kn-shell `src/boot/isolated/`). |
| frame side | The frame's end, `@kn/shell-api/isolated`, bundled into the module (C19). |
| isolated ref | One entry of the manifest's `isolatedModules` (C9, Annex C). |

### Not in this slice

- **Isolated record actions, chrome slots that hold shell children, and component slots.** A frame
  cannot hold the shell's React children, and a record action runs inside the shell's record page.
  An isolated version exposes blocks only, placed in views and slot assignments, with no component
  slots (C17, I1–I3). A module that needs an action ships a block in a record detail's view.
- **Streams and sockets through the bridge.** A route call is request and answer. An `sse` answer
  is refused (C15). A module UI that needs live data polls its route.
- **The record API through the bridge** (C16, D5).
- **A module UI that runs in a worker or with no DOM.** Out of Phase 4.
- **Isolating a registered version.** A version the operator registered runs same-origin (spec
  p4/08). An operator who does not vouch for a module does not register it; a tenant installs it by
  URL.
- **The modules pages** (slice 09) show `consent.ui` with this slice's disclosure (X2).

### Assumptions

- Specs p4/03, p4/06 and p4/08 are built first (README waves: 14 depends on 08). The cases install
  modules through spec p4/03's routes and call routes through spec p4/06's.
- Browsers with `sandbox`, CSP `sandbox`, `frame-src` enforced on a frame's own navigations,
  `MessageChannel`, and import map `integrity` (Chromium 127 and later; the gate runs Chromium). A
  browser without import map `integrity` still checks the entry file's `integrity` attribute
  (Annex A), and the frame is isolated either way.

## Threat model

### What is protected

| Asset | Where it is |
|---|---|
| The person's sessions | Each workspace's access and ID token in the shell's `localStorage` (`kelta_auth_tokens:<slug>`) and in memory; the refresh token as an `HttpOnly` cookie on the issuer (spec p1/11) |
| The person's authority | Every API call the shell makes as them, in this tenant and, for a platform admin, in `/api/admin/**` |
| The app origin | Its DOM, its storage, its CSP (`script-src 'self'`), its service-worker scope and every path a script tag could load from it |
| Tenant data | Records, metadata and settings, readable through the API by whoever holds a token |
| Other tenants and other modules | Their installs, their versions' files, their routes |
| What a person sees | The shell's chrome, its sign-in and its prompts, which a person trusts |

### Who attacks

- **The module's author**, who controls every byte of the version a tenant admin fetched (its
  JavaScript, its descriptors, its package) and its server (its route answers, its base URL). This
  is the main adversary. The admin consented to the module, but consent is not trust in its code.
- **Any web page** the person visits, which may frame or open the isolated origin's URLs.
- **Out of scope:** a malicious tenant admin (they already hold the tenant's authority), a
  compromised platform or shell build, a browser bug that escapes the sandbox (the separate origin,
  C2, is the defense in depth), and the module's own server misusing its principal's grants (spec
  p4/02, p4/03: the consent bounds them).

### Threats and what stops each

| # | Threat | Stopped by |
|---|---|---|
| T1 | The frame reads the person's token or cookie | The frame's origin is opaque: `sandbox="allow-scripts"` without `allow-same-origin` (C12) and `Content-Security-Policy: sandbox allow-scripts` on its response (C6). Opaque code cannot read the app origin's storage, cookies or DOM (`parent.document`, `parent.localStorage` throw). No bridge message carries a token (C16), and the shell's HTTP client is never handed to the frame. |
| T2 | The module's code runs on the app origin | A tenant version's bytes are served only on the isolated host (C3, C4); every app-origin path answers `404` for them (spec p4/08 C1 (a), and C3 here). The shell's `script-src 'self'` does not admit the isolated origin. Setting validation and the loader refuse an isolated origin equal to the app's or the issuer's (C2, IL2). |
| T3 | A person opens a frame URL directly, or another page frames it without `sandbox` | The CSP `sandbox` directive on the response makes the document opaque wherever it is opened (C6). The isolated origin holds no cookie, no session and no storage, so even an unsandboxed document there would reach nothing. |
| T4 | The frame widens its own sandbox | The shell sets exactly `sandbox="allow-scripts"`: never `allow-same-origin`, `allow-top-navigation*`, `allow-popups*`, `allow-forms`, `allow-modals`, `allow-downloads`, `allow-pointer-lock`, `allow-presentation`, `allow-orientation-lock` or `allow-storage-access-by-user-activation`, and never `srcdoc` (C12). A frame cannot change its own `sandbox` attribute. |
| T5 | The frame navigates the page, opens a window or prompts | No `allow-top-navigation`, `allow-popups` or `allow-modals`: `top.location`, `window.open`, `alert` and `print` are refused. Navigation inside the app is the bridge's `navigate`, only to the module's own routes (C14). |
| T6 | The frame sends data it was given to its author | The frame's CSP closes the network: `connect-src 'none'`, no `img-src`, `font-src`, `media-src` or `style-src` source but `data:` and `blob:` and inline styles, `form-action 'none'`, `frame-src 'none'`, `worker-src 'none'` (C6). The shell's `frame-src {isolatedUiOrigin}` holds every navigation of the frame to the isolated origin (C8). Channels a CSP cannot close remain (WebRTC, timing). So the design premise is **the frame is the module's server**: the bridge hands the frame only what the module could already have, its own route answers, plus what the tenant's own view author chose to pass and display data (C14, C16). The module's own packaged views and slot assignments may bind nothing but literals and copy into its blocks, and wire none of their events (I5), so the module author cannot act as that view author. The consent says that whatever a view passes can reach the module's server (C17), and the view builder says it beside each isolated block (C17). |
| T7 | The frame makes the shell act as the person (confused deputy) | The bridge's one authority is a call to **this module's own routes**, which the shell builds under `/{slug}/modules/{moduleId}/` from a checked relative path (C15). The edge and core check each route's permission for the person (spec p4/06), and the module answers it with its principal's consented grants. No record API, setup API, issuer call, other module's route or absolute URL is reachable (C16). A route whose permission every user holds is disclosed at consent (spec p4/06 C5). |
| T8 | Another window or frame spoofs bridge messages | After the handshake, traffic flows only on a `MessageChannel` port the shell gave to the frame window it created (`event.source === iframe.contentWindow`). Window messages other than the handshake are ignored. Each port message is validated against `ui-bridge.v1`, size-checked and dropped when invalid (C13). The frame side takes a `connect` only from `window.parent`, once, with exactly one port (Annex B, C19), so a sibling frame of another module, which can post to `parent.frames[i]`, cannot hand a frame its own port and pose as the shell. |
| T9 | The frame swaps its document to take another frame's port | The port is posted once per frame element, in answer to the first valid `hello`; a later `load` of the frame tears the bridge down and renders the node unavailable (C12). Code the frame navigates to runs with this frame's bridge at most, which is this module's power and no more. |
| T10 | The frame floods or starves the shell | Caps per frame: message size, in-flight calls, body sizes, height, `resize` and `emit` rates; `navigate` needs the person's focus in the frame; at most 32 frames per page (Annex B → Limits, C12, C14). A frame on another site runs in its own renderer process under site isolation (C2 recommends a separate site in production). |
| T11 | Tenant B's page loads tenant A's module UI, or the reverse | The isolated file route answers per tenant, from that tenant's index, for active and pending installs only (C4, C7). A frame of tenant B could at most load tenant A's code by its 64-hex digest: code, never data. That code is public: anyone with its address can download it, with no session (C4, C6). The plan's disclosure and the operator guide say so (C17, §8). |
| T12 | A third-party page frames a module frame to trick the person | The frame holds nothing and can do nothing without the shell's bridge: no session, no token, no route call. A hostile embedder only gets the module's public code running. So the frame document sets no `frame-ancestors` (D9). |
| T13 | The frame draws a fake prompt inside the shell (a sign-in form, a setup dialog) | Each isolated node carries a line the frame cannot draw over, move or remove, sticky at the top of the node's box so it is in view whenever any part of the frame is: fixed shell copy, "Third-party module", then the module's name and its id (C18). The shell never asks for a password inside a page: sign-in is the issuer's page (spec p1/11). Its output is still in the frame, which cannot send it (T6) except to its own server. |
| T14 | Tampered bytes | Every file was checked against its pin when it was fetched (spec p4/01). Core serves only the stored blobs. The frame document pins every file in an import map `integrity` member and the entry's `integrity` attribute (Annex A). |
| T15 | The frame feeds the shell hostile data | An emitted event's payload, a navigation's params and a resize are data: validated against the protocol, size-capped, and used only as data by the view runtime (C14). Nothing the frame sends becomes HTML, a URL the shell fetches, or code. A module's own packaged view never wires its block's events, so a payload the frame chose never starts a write as the person unless the tenant's own view author wired it (I5). |
| T16 | The frame URL or a referrer leaks data | A frame URL holds the slug, the module id, the UI digest and the component key, never props or a person's data: those go by message (C12). `Referrer-Policy: no-referrer` on the shell and on the frame (C6). |
| T17 | The isolated origin is set to the app or the issuer origin | Core's settings write refuses it, and a later `platform.public-base-url` write that would equal it (C2). The edge treats an isolated origin equal to its issuer origin or to `platform.public-base-url`'s origin as unset and logs, so a value that slipped past core never captures the app host. The shell's loader refuses a ref whose frame origin is its own or the issuer's (IL2). |

## 2. Behavior to keep

The jobs of spec p4/08's §2, for a module installed by URL. Today's Kelta does them by running the
code same-origin, which is the reference finding this slice fixes (spec p4/08 §4).

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant admin installs a module by URL with consent, and its UI works in the tenant's pages (Q1). | `MC:479-484`; README Decisions Q1 |
| R2 | A module UI is fetched once, checked against its pinned `sha256`, stored by the platform and served by it. It is never proxied live from the module. | spec p4/08 R1; `UB:16-22` |
| R3 | A changed bundle comes only with an upgrade, and the plan shows it. | spec p4/08 R2 |
| R4 | Only an install that may run has its UI loaded; an inactive module's UI is not offered. | spec p4/08 R3; `MC:489-491` |
| R5 | A module UI that fails never takes the app down. | spec p4/08 R4; `PC:444-446` |
| R6 | A module's components render inside the host's pages, and a module ships pages of its own. | spec p4/08 R6, R12 |
| R7 | A module's UI shows data from the platform and acts on it. Today it does that with the person's session; here it does it through its own routes (C15). | `PS/index.ts:1-20`; spec p4/06 R5 |
| R8 | A module author gets types and a registration call from an SDK package. | spec p4/08 R7 |
| R9 | An admin sees which components exist and which module provides each. | spec p4/08 R9 |
| R10 | Uninstall and disable remove the module's UI from the tenant. | spec p4/08 R10; `ES:224` |
| R11 | A bundle file whose bytes differ from its pin never runs. | spec p4/08 R11 |

## 3. Deliberate changes

### Trust and the origin

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A tenant version's UI runs isolated; a registered version's runs same-origin; never both.** The one fact is spec p4/08 C1's: whether `tenant_module.module_version_id` (a registry row) or a tenant version is installed. A registered version's UI is in `moduleBundles` only, loaded by spec p4/08's loader. An isolated version's UI is in `isolatedModules` only (C9), served only on the isolated host (C4), and rendered only in a frame (C12). A module id has at most one install in a tenant (spec p4/03), so a key resolves to at most one of the two (IL6). | yes | README Decisions Q1 and design call 8: only code the operator vouches for may act as the person. Everything else gets a boundary that holds whatever the code does. |
| C2 | **The isolated origin is a platform setting**, `edge.isolated-ui.origin` (kn-edge's package; `allowedScopes: [platform]`, `exposure: platform`, `protected: true`), default `""`. A value is an origin with no path: `https://host[:port]`, or `http://` on a loopback host only (`localhost`, `*.localhost`, `127.0.0.0/8`, `[::1]`), the edge's bootstrap URL rule. Core's settings write refuses, `422 SETTING_INVALID` with `meta.reason` `ISOLATED_ORIGIN_SHARED`, a value whose origin equals `platform.public-base-url`'s or the issuer base's, and a value whose host is the issuer host (spec kn-edge → The issuer host). The same write refuses a `platform.public-base-url` value whose origin equals the stored isolated origin, with the same reason, so the check holds whichever of the two is written last. The edge reads the value with its settings (`edge.` prefix) and treats one equal to its issuer origin or to `platform.public-base-url`'s origin as `""`, logging once, so a value that slipped past core never makes the app host the isolated host. **Isolated UI is off** while the value is empty or refused, and also while the stored `edge.response-headers` has no `isolated-ui` profile (C6): the edge has no isolated host and fills `{isolatedUiOrigin}` with `'none'`, the manifest member is empty (C9), and the `ui` contributor blocks an isolated version (C17, `MODULE_UI_ISOLATION_UNAVAILABLE`). Core and the edge decide "off" from the same two stored values, so they agree. The operator guide recommends a host under a registrable domain of its own (`kelta-modules.example`, not `modules.app.example`), so a frame is another site: its own renderer process under site isolation, and no cookie of the app's domain reaches it. | yes | Rule 1: a host is deployment data an operator changes without a deploy. A separate origin keeps a tenant version's bytes off the app origin (spec p4/08 X1) and gives the sandbox a second wall. A setting both the edge and core read keeps one value for the host match, the shell's CSP and the frame URLs. |
| C3 | **The isolated host at the edge.** kn-routes' `Base` gains `isolated-ui`. A route of that base matches only when the request's normalized `Host` is the isolated host; a route of any other base never matches there. On the isolated host only `isolated-ui` routes and the tenantless `root` health and `robots.txt` routes answer; every other request is `404 NOT_FOUND` in the `isolated-ui` profile. On every other host an `isolated-ui` route never matches, and **every request whose path is `/{slug}/module-ui` or starts with `/{slug}/module-ui/` is the edge's `404 NOT_FOUND`**, decided before the route table, so the `shell.pages` catch-all (`tenant: true`, `/**`, which would answer the shell's `index.html`) never sees it. The one `isolated-ui` route is core's `core.ui.isolated`: `tenant: true`, path `/module-ui/**`, `GET` and `HEAD`, target `kn-core`, auth `public`, cors `upstream`, profile `isolated-ui`, `forwardCredentials: false`. It is a row of core's package (`routes.json`). `module-ui` joins `core_model::ui_routes::RESERVED_FIRST_SEGMENTS`. A method other than `GET` and `HEAD` is the edge's `405`. The edge drops `Cookie` and `Authorization` on the isolated host before any step, so no credential is ever read there. The edge passes an upstream `Access-Control-Allow-Origin` through on `cors: upstream` routes only, which `core.ui.isolated` is (C6); a `cors: edge` route's upstream one is dropped. | yes | Spec kn-edge's issuer host is the model: a host owned by one purpose. Rule 7: the route comes from the registry. The tenant slug in the path lets the edge resolve the tenant as for any tenant route. |

### Serving

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C4 | **The isolated file route.** On the isolated host, core answers `GET` and `HEAD` `/{slug}/module-ui/{moduleId}/{uiSha256}/{file}` (Annex A). `{file}` is `frames/<key>.html` for an `exposes` key of the stored UI manifest, or an asset path that manifest lists (`assets/…`, spec p4/01 C6's segment grammar). The query string is ignored. The triple `(tenant, moduleId, uiSha256)` must be in the tenant's isolated index (C7): an install of that tenant, `active` or `pending`, of a tenant version with that module id and UI digest. Anything else is `404`, empty body, `Cache-Control: no-store`, answered from the index with no database read: another tenant's triple, a registered version's digest, a stored version that is not installed, a `disabled` or `failed` install, an unlisted path, `ui-manifest.json`, `index.html`. A listed file whose blob cannot be read is `503` with `Retry-After: 5`. A tenant's isolated code is public: anyone with its address can download it, with no session. The disclosure (C17) and the operator guide (§8) say so; only the module's code and its manifest's pins are there, never data. Asset bytes come through `ModuleBlobs` (spec p4/01 C15) in the tenant's `TenantTx`, into spec p4/08 C6's bytes cache, keyed by digest; the index check comes first, so the cache answers only triples the tenant has. | yes | R2, R4, R10. The kill switch (disable) stops serving at once. The UI manifest is the host's to read, not the frame's: the frame document carries what the frame needs. |
| C5 | **The frame document.** For each `block` expose of an isolated version, core writes one HTML document from the stored UI manifest at index load (Annex A): a fixed template with no value but the file paths, their SRI digests and the component key, each matching its grammar. It holds one inline `<script type="importmap">` whose `integrity` member pins every asset, and one `<script type="module" src="…" integrity="…">` of the expose's `file`. Core answers it with `Kn-Script-Hashes: '<sha256 of the import map's text>'`, which the edge puts in the profile's `{scriptHashes}` (kn-edge → Response headers). It has no inline script the CSP does not pin, no inline event handler, no `base`, no `meta` refresh, and nothing a module wrote. The module's entry file mounts the component itself (C19). | yes | The frame needs a document, and the module may not write HTML that the platform serves: one template core owns keeps every frame identical but for its pins. An import map's `integrity` pins the chunks that static imports load (R11). |
| C6 | **The `isolated-ui` header profile** (kn-edge's package, `edge.response-headers`): `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'self' {scriptHashes}; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; worker-src 'none'; manifest-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'`; `X-Content-Type-Options: nosniff`; `Referrer-Policy: no-referrer`; `Permissions-Policy` denying every feature the `api` profile lists, plus `payment=(), usb=(), serial=(), hid=(), bluetooth=(), display-capture=(), clipboard-read=(), clipboard-write=()`; `Cross-Origin-Resource-Policy: cross-origin`; `Strict-Transport-Security` as the `api` profile's. No `X-Frame-Options`. kn-edge refuses `Access-Control-*` names in any profile (`FORBIDDEN_PREFIXES`), so **core sets `Access-Control-Allow-Origin: *` itself** on every `200`, `304` and `404` of the file route (an opaque frame's module-script fetches are CORS requests from origin `null`, and the files hold no data), and the edge passes an upstream `Access-Control-Allow-Origin` through on `isolated-ui` routes only (C3). Core sets the file's own headers: `Content-Type` from a closed table (`text/html; charset=utf-8` for a frame document, `text/javascript; charset=utf-8` for an asset); `Cache-Control: public, max-age=31536000, immutable` for an asset (its path holds the UI digest and its bytes are the pinned blob) and `Cache-Control: no-cache` for a frame document (its bytes depend on core's template too, and the edge's profile rides on its answer, so a fix reaches every browser on its next load); a strong `ETag`, `"<sha256 hex of the body>"` in quotes, with `304` on a matching `If-None-Match`; `Content-Length`; no `Content-Encoding`. `kn migrate` warns when a stored `edge.response-headers` value has no `isolated-ui` profile, as for `module` (spec p4/06 C11); until it has one, isolated UI is off (C2). | yes | T1, T3, T5, T6. `sandbox` in the response makes the document opaque even when it is opened top-level or framed without the attribute. `'self'` in an opaque document's CSP still names the URL's origin, so the frame loads its own files and nothing else; `default-src 'none'` closes everything else. |
| C7 | **The isolated index** (rule 3). Each kn-core process keeps, per tenant, the map `(moduleId, uiSha256)` to the version's file table (each listed asset, its digest and type) and its frame documents (C5). A startup task (`module isolated ui index`; readiness waits for it) loads it, looping tenants with one `TenantTx` each, reading the tenant's installs that are `active` or `pending` of a tenant version with a `ui`, and each version's stored UI manifest. After that a tenant's entry changes only in the `ConfigChanged` handler of `kn.config.tenant-modules.changed.<tenantId>` (spec p4/03 C19), which reloads that tenant in one `TenantTx`, and of the tenant lifecycle events (a deleted or unroutable tenant's entry goes). Each asset path is checked against spec p4/01 C6's grammar under `assets/` and must end in `.js`; a version with another path is not indexed (U2 refuses it at plan time). A request never reads the database to learn that a file does not exist. The index is bounded by the tenants' install quotas and `modules.ui.max-files` per version (spec p4/01 C19). | no | Same reason as spec p4/08 C6: a public route that anyone can ask for any path must answer misses from memory. Per-tenant loops keep rule 4: no `PlatformTx` reads tenant rows. |
| C8 | **The shell's CSP admits the isolated origin as a frame source only.** The seeded `shell` profile gains `frame-src {isolatedUiOrigin}`, a new kn-edge placeholder filled with the origin of `edge.isolated-ui.origin` when the settings load, or with `'none'` while isolated UI is off (C2). It joins kn-edge's `PLACEHOLDERS` and the `edge.response-headers` schema's `pattern`; unlike `{issuerOrigin}`, `{scriptHashes}` and `{imageOrigins}`, which fill an empty value with nothing, it fills one with `'none'`, so the directive never falls open. The `shell` profile's `script-src`, `connect-src` and every other directive are unchanged, so the shell never runs or fetches anything from the isolated origin. An install with a customized `shell` profile keeps its value: `kn migrate` warns when its `shell` profile has no `frame-src`, and the operator guide says to add `frame-src {isolatedUiOrigin}`. The edge's own replies fill it with `'none'`. | yes | T6: the embedder's `frame-src` governs every navigation of its frames, including one the frame starts, so a frame can only go to another file of the isolated origin. Before this slice `frame-src` fell back to `default-src 'self'`: the shell frames nothing of its own, so no same-origin frame is lost. |

### The manifest

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **`isolatedModules`** (`GET /api/ui/manifest`; Annex C). A to-many relationship to included `ui-isolated-modules` resources, ordered by `moduleId`, separate from `moduleBundles` (spec p4/08 X1). One resource per install of the tenant whose version is a tenant version with a `ui` and whose status is `active` or `pending`, only while `edge.isolated-ui.origin` is set. Its `id` is the install's id. Its attributes are `moduleId`, `version`, `name` (the module's display name, for C18), `frames` (the absolute URL `{isolated origin}/{slug}/module-ui/{moduleId}/{uiSha256}/frames/`) and `exposes`: each `block` key with `kind: "block"` and its `contract`, compiled as spec p4/08 C7 compiles one (its `slots` are always `[]`, I3). It reads install facts in the request's `TenantTx` and each version's digest and exposes from the isolated index (C7), so it reads no blob. Every caller with `API_ACCESS` gets the same list. The stamp covers it. `manifest.changed` follows `kn.config.tenant-modules.changed.<tenantId>` (spec p4/08 C8). A change of `edge.isolated-ui.origin` or of `edge.response-headers` reaches core as `kn.config.setting-platform-values.changed`; core's `ConfigChanged` handler for it re-decides "off" (C2) and, when that or the origin changed, loops the tenants and sends each tenant's `manifest.changed` through the outbox (rule 3, rule 8), so every open shell re-reads its manifest. `GET /api/ui/safe/manifest` answers it empty. | yes | R4, R10. A separate member keeps spec p4/08's loader unable to take an isolated version as a same-origin ref by any mistake: the two lists have different resource types, attributes and code paths. |

### The shell (kn-shell)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **Isolated refs and key resolution.** `src/boot/isolated/refs.ts` takes `isolatedModules` from each manifest read, replaced at each re-read. A ref is accepted only if it passes IL1–IL6 (Annex D); a refused ref is dropped and logged once, with no value from its body. Spec p4/08 C10's resolution order gains, at its step (3), the isolated refs beside the module refs: a key whose first segment is a ref's `moduleId` resolves to a registry entry made from the ref, whose `contract` the view runtime checks the node against, and whose component is the frame element (C12). An isolated key placed where a frame cannot go (a record detail's actions, spec p4/08 C10) renders `view-node-<id>-module-unavailable` without Retry. Every other rule of spec p4/08 C10 holds: lazy (a frame is created on the node's first render, never at boot), a failure is that node's alone, and a key with no ref whose owner is not first-party renders unavailable without Retry. | yes | R5, R6. One resolution path, two kinds of ref, decided by the server's list and never by the key or the view. |
| C11 | **Nothing of the frame enters the shell's module graph.** The shell never `fetch`es, preloads or `import()`s an isolated file, never adds the isolated origin to an import map, and never reads the frame's DOM. Its only contact with the frame is the `<iframe>` element and the bridge. | yes | T2: the shell's CSP would refuse such a load anyway (`script-src 'self'`); this rule keeps the code from trying. |
| C12 | **The frame element** (`src/boot/isolated/IsolatedBlock.tsx`). For an isolated node, the shell renders `<iframe>` with exactly: `src` = the ref's `frames` URL followed by `encodeURIComponent(key)` and `.html` (no query, no fragment); `sandbox="allow-scripts"`; `referrerpolicy="no-referrer"`; `title` = the component's display name from the tenant's catalog row (spec p4/08 C16), else the key; `data-testid="view-node-<id>-module-frame"`; width 100% of the node; height from the frame's `resize` (C14), `150px` until the first one. No `allow`, `srcdoc`, `name`, `csp` or `loading` attribute (the frame is already made on the node's first render, C10, and a lazy frame's extra `load` would blur the handshake). **The handshake and one port per frame:** the frame's module script runs, and posts `hello`, before the element's first `load` event, so the host listens from the moment it inserts the element. It takes the first valid `hello` (C13) that arrives before the element's second `load`, and posts the port once. The handshake timeout (Annex B) starts at the first `load` only if no `hello` came yet. After the port is posted, any later `load` (the frame navigated itself or reloaded) closes the port, removes the frame and renders `view-node-<id>-module-unavailable` with Retry. So does the timeout, a second `load` with no `hello`, or a `hello` with another protocol version. Retry inserts a new frame element (a new document), so it never reloads the page. Unmounting the node closes the port and removes the frame. **When the ref leaves:** a manifest re-read that no longer lists the node's isolated ref (the install was disabled or uninstalled, or isolated UI turned off) closes the port, removes the frame and renders `view-node-<id>-module-unavailable` without Retry; when a later re-read lists the ref again, the node renders a new frame. **At most 32 frames per page** (a protocol constant, Annex B); a node past the cap renders `module-unavailable` without Retry. | yes | T4, T5, T9, T10, T16. A frame is a document of its own, so a failed one is replaced, not reloaded (unlike spec p4/08 C10, where the browser keeps a failed module fetch for the document's life). The ref is the kill switch for running code (spec p4/03 C23). |
| C13 | **The bridge's channel** (`src/boot/isolated/bridge.ts`; Annex B). The frame side posts `{kn: "bridge", type: "hello", protocol: 1}` to `parent` with target origin `"*"` (it has nothing to hide, and an opaque frame cannot name its parent's origin). The frame side posts it again every 100 ms until it takes a port (Annex B), so no order of `load` and script loses it. The host side accepts a window message only when `event.source` is the frame's `contentWindow`, `event.origin` is `"null"`, the element has seen fewer than two `load` events, no port was posted yet, and the data is exactly the `hello` shape; repeated `hello`s after that are ignored. Then it makes a `MessageChannel`, posts `{kn: "bridge", type: "connect", protocol: 1}` with `port2` to `contentWindow` (target origin `"*"`, the only one an opaque document accepts), keeps `port1`, and sends `init` on it. From then on every message is on the port. The host ignores every other window message. Each port message must be a plain structured-clone object that matches `ui-bridge.v1` (kn-protocol `schemas/ui/ui-bridge.v1.schema.json`; a `body` may be an `ArrayBuffer`) within the limits; an invalid one with an `id` gets `reply` `BRIDGE_INVALID`, one without is dropped, and either is counted once in the console without its content. **The frame side** (C19) takes a window message as `connect` only when `event.source === window.parent`, the data is exactly the `connect` shape, exactly one port is attached, and it has taken no port yet; it ignores every later `connect` and every other window message. | yes | T8. A port given once, to the one window the shell created, is an unforgeable channel; window messages are readable by anyone who can name the window. |
| C14 | **What the bridge offers** (Annex B). **To the frame:** `init` with the component's `key`, its `testId`, its `props` (resolved and checked against the contract, spec p2/29), the `theme` (`colorScheme` and the value of each `@kn/ui` design token, by token name), the `locale` and `direction`, and `messages`: the tenant's `ui-messages` under `module.<moduleId>.` for the locale (spec p4/08 C13); then `props` when the node's props change, and `context` when the theme, locale or messages change. **From the frame:** `resize {height}`, clamped to 0–8192, at most 30 a second (the rest dropped); `emit {event, payload}`, only an event name its contract declares, a JSON payload within the limit, at most 20 a second (the rest dropped and counted), handed to the node's `on` handler as any component's event is (spec p2/29); `navigate {id, route, params}`, checked in this order: a name that does not start with `<moduleId>.` is `BRIDGE_NOT_ALLOWED`, then a name not in the tenant's route table is `ROUTE_UNKNOWN`, then it needs the person's activation: the frame element is `document.activeElement` (the person clicked or tabbed into the frame) and no `navigate` was honored since it last took focus, else `BRIDGE_NOT_ALLOWED`; with string params, opened as a link of the shell would; `call` (C15); `cancel {id}` of an open call. Each request with an `id` gets one `reply`. | yes | R6, R7, T10. Each message is something the view or the module already owns: the node's props, the module's own events, pages, copy and routes. Activation keeps a frame from bouncing the person between its pages on its own. |
| C15 | **Module route calls through the bridge.** `call {id, method, path, query, headers, body}`: `method` one of `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`; `path` relative to the module's route prefix (Annex B grammar: starts with `/`, no `.` or `..` segment, no empty segment, no `?`, `#`, `\`, control character or percent-encoded `/`, `\` or `.`, at most 1024 characters); `query` a list of `[name, value]` pairs; `headers` only `content-type`, `accept` and `idempotency-key`; `body` a string or an `ArrayBuffer`, only with `POST`, `PUT`, `PATCH` and `DELETE`. The host side builds the URL itself, with the ref's `moduleId` (never one the frame names): `{app origin}/{slug}/modules/{moduleId}` for `path` `/`, else `{app origin}/{slug}/modules/{moduleId}{path}`, then, for a non-empty `query`, `?` and the pairs in order, each `encodeURIComponent(name)=encodeURIComponent(value)`, joined by `&` (spec p4/06 forwards that query byte for byte). It sends it through `@kn/sdk`'s new `moduleRoute` call (kn-sdk-web `packages/sdk/src/http/`), which accepts only `/{slug}/modules/<moduleId>` and `/{slug}/modules/<moduleId>/…` paths, sends `Authorization` only there, keeps the client's timeout, and **has no `401` handling**: it never refreshes after an answer, never resends, never retries a write and never ends the session. Before sending, it refreshes the token only when the access token is already past its `exp`, as any call of the client does. The `reply` carries `{status, headers, body}`: `status` as answered, a `401` included (spec p4/06 C16 lets a public route's `401` through, and the module's answer must not sign the person out); `headers` only `content-type`, `content-disposition`, `content-language` and `retry-after` (spec p4/06 C16 drops a module's `ETag`); `body` an `ArrayBuffer`. With no session (the shell is signed out, or the pre-send refresh failed) the host sends nothing and the frame gets `SESSION_ENDED`. An answer whose `Content-Type` is `text/event-stream` is aborted, `BRIDGE_UNSUPPORTED`. An answer body over the limit is aborted, `BRIDGE_TOO_LARGE`. More calls in flight than the limit, `BRIDGE_BUSY`. A failed fetch, `NETWORK`. A path off the grammar, `BRIDGE_NOT_ALLOWED`, before any request: kn-protocol's schema types `path` as a string of at most 1024 characters, and the grammar is the host's check. | yes | R7; T7. The person's authority reaches the frame only as calls to the module's routes, each of which the edge and core check for the person (spec p4/06 R3, R4, C9) and the module answers with the grants its admin consented to (spec p4/02, p4/03). The module's server already has those answers, so the frame learns nothing its author could not (T6). |
| C16 | **What the bridge never offers.** No message carries an access, ID, refresh or principal token, a PAT, a cookie, a `Kn-*` header, the person's id, email or name, the tenant's id, a setting value, a record of the record API, the URL of the page, or a path the frame chose outside its module prefix. The frame cannot call the record API, the setup API, `/api/admin/**`, the issuer, another module's routes, an absolute URL, or the shell's `navigate` with a URL. The frame side's SDK exposes nothing else (C19), and kn-protocol's schema has no other message type: an unknown `type` is `BRIDGE_INVALID`. | yes | T1, T6, T7. A closed protocol is the boundary: a capability exists only when a message for it does. The module learns the caller from its own route call (spec p4/06 C14 `caller`), not from the frame. |

### Packages, plans and the catalog

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **The `ui` contributor's tenant branch** (spec p4/08 C15 and Annex D's note: this replaces it). For a tenant version with a `ui`: while isolated UI is off (C2: the origin empty or refused, or no `isolated-ui` profile), the one blocker is `MODULE_UI_ISOLATION_UNAVAILABLE` at `/ui`. Otherwise it reads the stored UI manifest and the package's `components`, `ui-views` and `ui-slot-assignments` items and runs U1, U2 and U6–U10 (spec p4/08 Annex D) and I1–I5 (Annex D here), each failure the blocker `MODULE_UI_INVALID` with `pointer` `/ui` and `meta.problem`. **I5 keeps the module author from being its own view author:** a packaged `ui-views` or `ui-slot-assignments` row that places one of the module's own blocks may give that node's props only literal values and `$message` bindings (no `$source`, `$state`, `$route` or `$formula`), and may wire none of its events. So no data the person can read reaches the frame, and no payload the frame chose starts an action, except where the tenant's own view author wires it. A tenant's later edit of such a row is the tenant's choice (spec p4/08 C13): the view builder (spec p2/29) shows "This block's module can receive what you bind into it" (`setup.viewBuilder.isolatedBinding`) beside the props of every isolated block. U3–U5 do not apply: an isolated bundle shares nothing with the shell (I4). The plan's `consent.ui` is `{sha256, runs: "isolated", components, disclosure}` with the sentence: "This module's screens run in a sealed frame, apart from your session. They see only what a view passes them, and whatever a view passes them can reach the module's server. They can call this module's own routes as the person using them. Their code is public: anyone with its address can download it." The checks run in each install, upgrade and enable plan (spec p4/03 C23). An upgrade to a version whose UI digest differs sets `consent.ui.sha256` to the new digest and lists a `ui` widening (spec p4/03 C25, as spec p4/08 C17 does for a registered version), and after it the ref's `frames` URL names the new digest. Spec p4/08 C13's namespace and `moduleWrite` rules, C14's descriptor rules, C16's catalog rows, C17's breaking-change rule and C18's in-use rule apply to an isolated version unchanged. An upgrade from a tenant version to a registered one is another module id's (spec p4/01 C7 keeps the ids apart), so `runs` never changes inside one upgrade. | yes | Spec p4/03 D5: an install never claims a capability nothing runs. The admin learns before consent what the code can reach, in words. |
| C18 | **The attribution line.** Above each isolated frame, outside it, the shell renders `view-node-<id>-module-source`: "Third-party module · {name} ({moduleId})" (`shell.module.isolatedSource`), with the ref's `name` and `moduleId` as text. It is `position: sticky` at the top of the node's box, so it stays in view whenever any part of the frame is, however tall the frame grows. It is part of the node's box, the frame cannot cover it (the frame's content is clipped to the frame), and it has no control. The fixed words and the id come from the shell and the platform: a module may name itself anything, so its name alone never vouches for it. | yes | T13: a person must be able to tell the module's screen from the shell's. |

### The SDK (kn-sdk-web)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **`@kn/shell-api/isolated`** (Annex E): the frame side of `ui-bridge.v1`. `serve(...components)` takes the `registerComponent` values of an isolated bundle, posts `hello` and repeats it every 100 ms until it takes a port, takes `connect` only as C13's frame-side rule says (from `window.parent`, the exact shape, exactly one port, once), mounts the component that `init` names into `#kn-module-root` on the module's own React, re-renders on `props` and `context`, and reports its height. Hooks inside the component: `useBridge()` (`call`, `navigate`, `emit`) and `useModuleContext()` (`theme`, `locale`, `direction`, `t` for the module's copy). It touches no storage, cookie or `parent` property. `knModule({isolated: true})` builds an isolated bundle: every import bundled, `shared: {}`; one entry per expose that imports the components entry and calls `serve`; blocks only; checks M1–M4, M7–M9 and I1–I5 (M5 and M6 are inverted: no shared specifier may remain). The author's guide (`docs/authoring/module-ui.md`) gains "Isolated UI": what the frame can and cannot do, the bridge, the attribution line, and why a module's screens get their data from its own routes. | yes (to authors) | R8. One SDK, so a module author writes the same component for both kinds and picks the build. The frame side is plain code in the module's bundle: it holds no secret and needs no trust. |

### Settings, metrics, stacks

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C20 | **Settings and metrics.** `edge.isolated-ui.origin` (C2). The bridge's limits are constants of `ui-bridge.v1` (Annex B → Limits), not settings: both ends must agree, and a module built against v1 relies on them. Spec p4/08 C25's `modules.ui.cache-bytes` bounds the shared bytes cache. Metrics: `kn_module_isolated_ui_files_total{outcome}` (`served`, `not_modified`, `not_found`, `unavailable`), `kn_module_isolated_ui_index_entries` (a gauge per process). No tenant or module label. The shell counts nothing server-side. | yes | Rule 1 for the origin; a protocol constant is contract, not configuration. A public route's labels must not grow with tenants. |
| C21 | **Stack wiring.** `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` with `KN_PHASE=4` set `edge.isolated-ui.origin` to `http://module-ui.localhost:${KN_DEV_HTTP_PORT:-8080}` on both topologies, keeping it when it is already that value. Browsers resolve `*.localhost` to loopback, so the one published edge port serves both hosts. Node does not: the cases reach the isolated host by connecting to `API_BASE_URL`'s address with the isolated `Host` (`support/isolated.ts`). No compose file changes. | no | A test stack needs a second origin without a second port, DNS or certificate. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Same-origin UI for a module installed by URL | replaced: a sandboxed frame on the isolated origin (C1). A reference finding: the hash was the whole trust model | `MC:479-484`; spec p4/08 §4 |
| A module UI that calls the API with the person's session | replaced for isolated versions: calls to the module's own routes (C15, D5) | `PS/index.ts:1-20`; `PC:421-446` |
| Isolated record actions and component slots | not in Phase 4 (§1 → Not in this slice); no installed-by-URL module ships UI today | README → What production uses (installs by URL: 3, no UI) |

## 5. Open questions

None for Craig. Q1 settles the product call. Design calls this spec makes, open to review:

- **D1. A separate origin, not only a sandbox.** A sandboxed frame is opaque wherever its document
  comes from, so the frame alone would not need one. But its bytes would then be served on the app
  origin, where the shell's `script-src 'self'` admits them, and spec p4/08 X1 forbids that. A host
  that serves module UI and nothing else, with no cookie and no session, keeps the bytes off the
  app origin and is a second wall if a browser bug weakens the sandbox. It costs the operator one
  host name. The setting is off by default, and an isolated version is a blocker until it is set.
- **D2. Sandbox twice: the attribute and the CSP.** The attribute isolates the frame the shell
  renders; the response's CSP `sandbox` isolates the document wherever it is opened. Either alone
  leaves a gap.
- **D3. Core writes the frame document.** The module never ships HTML: a template core owns gives
  every frame the same structure, pins every file, and puts no module-written markup on any origin.
  The module's entry mounts itself, so no first-party code runs in the frame.
- **D4. One frame per placed node.** A shared frame per module would need the frame to render
  several nodes at once and the shell to route messages between them. A frame per node is a
  document with one job, torn down with its node; the browser caches the files.
- **D5. Data through the module's own routes, not the record API.** A frame cannot be kept from
  sending what it receives (WebRTC and timing channels survive any CSP), so whatever the frame gets
  must be what its author could already get. The record API as the person would hand the frame,
  and so the module, rows and fields beyond the principal's consent (the person may see more than
  the principal). A route call makes the module answer with its principal's grants, and the edge
  and core check the route's permission for the person. A module UI that shows platform data reads
  it through its server, which spec p4/06 already lets it do. The same premise is why I5 exists:
  a module's own packaged view could otherwise read the person's rows and bind them into its block,
  which is the record API one view away.
- **D6. The shell is the bridge's policy point, and it builds every URL.** The frame names a path
  relative to its own prefix and never a module id, an origin or a full URL. The shell's
  `moduleRoute` call accepts nothing outside `/{slug}/modules/<moduleId>/`.
- **D7. A `MessageChannel` given once.** Window messages can come from any window, and an opaque
  frame's origin is always `"null"`. A port posted to the one window the shell created, in answer
  to its first document's `hello`, is the channel; a second document ends it.
- **D8. Protocol constants, not settings, for the bridge's limits** (C20). They are part of the
  contract a module is built against.
- **D9. No `frame-ancestors` on the frame document.** The frame has nothing to protect: no
  session, no data, no authority without the shell's bridge. Restricting its embedders would need
  the app's origin at the edge (which knows only its issuer) and would protect nothing.
- **D10. An attribution line.** Untrusted code drawing inside the shell's page is a phishing
  surface. A line the shell draws, outside the frame and sticky above it, names who drew the box
  in words the module does not choose, plus its id.
- **D11. Blocks only, no component slots.** A frame cannot host the shell's children, and a record
  action lives in the shell's record page. Both would need the shell to render module-supplied
  structure, which is what the frame exists to avoid.
- **D12. A per-tenant index from the tenant's own feed** (C7). The route is public; misses answer
  from memory, and only installed, runnable versions are reachable. Disable stops the shell from
  framing the module (C12) and the origin from serving its files (C4); a copy a browser or a cache
  already holds may still exist, but nothing frames it with a bridge. Frame documents are
  `no-cache`, so a template or profile fix reaches every browser on its next load.

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 15** (gate): `acceptance/gate/fixtures.sh` sets `edge.isolated-ui.origin` (C21); the
  gate runner's Chromium resolves `module-ui.localhost` to its forwarded `127.0.0.1:8080`; the stub
  module installed by URL renders isolated; the browser cases run in the runner image's Chromium.
- **X2. Slice 09** shows `consent.ui` with `runs: "isolated"` and its disclosure in the consent
  dialog, and the isolated origin's state (unset: the install is blocked) on the module detail.
- **X3. Slice 10**: `kn-conformance` runs U1, U2, U6–U10 and I1–I5 on an isolated bundle, and
  checks that its entries speak `ui-bridge.v1` against a scripted host, including that a `connect`
  from a window other than `parent` is ignored.
- **X4. Phase 5** may let a module's frame open an `sse` route through the bridge as a stream
  message, with the same path rules.

## 6. Test map

### Black-box (`acceptance/modules/tests/isolated-ui.spec.ts`, `forSlice('p4/14')`)

The cases write each isolated bundle by hand (`support/isolated.ts`): one self-contained ES module
with no import, which speaks `ui-bridge.v1` itself (the frame side a case can watch), its
`ui-manifest.json` with every file pinned and `shared: {}`, and the package's `components` rows. Its
`mode` prop selects what the frame does: render, probe its own reach, call a route, navigate, emit,
resize. A version is fetched by URL into tenant A and installed with spec p4/03's routes. The
isolated host is reached by connecting to `API_BASE_URL`'s address with its `Host` (C21). The
browser cases read spec p4/08's `UI_*` variables (`support/browser.ts`).

| Rule | Test |
|---|---|
| C1, C17, R1 | `isolated-ui.spec.ts › a tenant version's UI plans as isolated, with its disclosure` |
| C17 | `isolated-ui.spec.ts › an isolated bundle that does not fit the frame is a blocker for each problem` (I1–I4) |
| C17, T6, T15 | `isolated-ui.spec.ts › a module's own view may not bind data into its isolated block or wire its events` (I5) |
| C17, R3 | `isolated-ui.spec.ts › an upgrade that changes the isolated bundle shows it in the plan, and the frames follow the new digest` |
| C2, C8, C9, C17 | `isolated-ui.spec.ts › without an isolated origin, a tenant version's UI is a blocker and no frame is admitted` (sets and restores the platform value; skips without `PLATFORM_*`) |
| C2, T17 | `isolated-ui.spec.ts › the isolated origin cannot be the app's or the issuer's` (skips without `PLATFORM_*`) |
| C1, C9, R4, R10 | `isolated-ui.spec.ts › the UI manifest lists an isolated module apart from moduleBundles, until it is disabled or uninstalled` |
| C4, C5, C6, R2, R11 | `isolated-ui.spec.ts › the isolated host serves each frame document and pinned file with the sandbox CSP and no session` |
| C3, C4, T2 | `isolated-ui.spec.ts › the app origin never serves an isolated version's files, and the isolated host serves nothing else` |
| C4, C7, T11 | `isolated-ui.spec.ts › only an active install's pinned files are served: another digest, another tenant, an unlisted path, a disabled install` |
| C8 | `isolated-ui.spec.ts › the shell's CSP admits frames from the isolated origin only` |
| C10, C11, C12, C14, C18, R6, T1, T4, T13 | `isolated-ui.spec.ts › (browser) an isolated block renders in a sandboxed frame with an opaque origin, its props and its attribution` |
| C13, C16, T1 | `isolated-ui.spec.ts › (browser) nothing the frame receives holds a token, and it cannot reach the shell's window` |
| C6, C8, C12, T6 | `isolated-ui.spec.ts › (browser) the frame's network is closed, and it cannot navigate away from the isolated origin` |
| C15, C16, R7, T7 | `isolated-ui.spec.ts › (browser) the bridge calls only the module's own routes, as the person` |
| C14, T10 | `isolated-ui.spec.ts › (browser) resize and navigate reach the shell within their bounds` |
| C12, T9, R5 | `isolated-ui.spec.ts › (browser) a frame that loads a second document is torn down, and Retry makes a new one` |
| C9, C10, C12, R5, R10 | `isolated-ui.spec.ts › (browser) a disabled module's frame turns unavailable in place, and comes back on enable` |
| R8 | the C19 SDK tests below (no stack serves the SDK package) |
| R9 | the C17 and spec p4/08 C16 internal tests below (an isolated version's `components` rows carry its module's provenance, and `component-source` names it) |

Client-visible behavior with no black-box case, and why: `emit` reaching a node's `on` handler
(C14) needs a view action wired to a module event, which the view runtime's own suite covers for
compiled blocks (kn-shell's test below); a store failure's `503` (C4) needs a database outage; the
customized-profile warnings (C6, C8) are `kn migrate` report lines; the `sse` refusal (C15) needs a
stream route the host aborts, covered by kn-shell's test; `/api/ui/safe/manifest`'s empty member
(C9) needs a safe-mode entry; C19 is the SDK's package, which no stack serves; a module's `401`
(C15) needs a module that answers `401` to a browser session, covered by kn-shell's and
kn-sdk-web's tests; the `emit` rate, the 32-frame cap and the view builder's notice (C12, C14,
C17) are shell behavior with unit tests; the missing-profile fallback (C2) needs a stored
`edge.response-headers` without the profile, which would break the other cases' frames. Each has
its internal test below.

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C2 | `core_settings::validators::tests::isolated_origin_is_not_the_app_or_issuer_origin`, `::public_base_url_may_not_take_the_isolated_origin`; `core_modules::isolated_ui::tests::off_without_origin_or_profile` (the blocker, the empty member); kn-edge `settings::tests::isolated_origin_equal_to_issuer_is_unset`, `::isolated_origin_equal_to_public_base_url_is_unset`, `::isolated_ui_off_without_its_profile`, `::isolated_origin_grammar` (https, loopback http, no path, no userinfo) | kn-core, kn-edge |
| C3 | kn-sdk-rust `kn_routes::tests::isolated_ui_base_validates` (tenant route, `GET`/`HEAD`, public); kn-edge `routing::tests::isolated_host_serves_only_isolated_routes` (a core API path, `/ui/shell/config.json`, `/ui/modules/…`, the issuer path: `404` there), `::isolated_routes_never_match_another_host`, `::module_ui_paths_are_404_on_every_other_host` (before `shell.pages`), `::no_isolated_host_when_unset`, `::cookies_and_authorization_dropped_on_the_isolated_host`, `::upstream_allow_origin_passes_only_on_isolated_ui_routes`; `kn_core::routes::tests::route_table` (`core.ui.isolated`); `kn_core::edge::tests::declared_routes_pass_the_validator` | kn-sdk-rust, kn-edge, kn-core |
| C4, C7, D12 | `core_modules::isolated_ui::tests::serves_only_installed_runnable_tenant_versions` (active and pending served; disabled, failed, stored-not-installed, a registered digest, another tenant: `404`), `::serves_only_listed_files_and_frames` (a traversal, `%2e%2e` and `%2f` forms, `ui-manifest.json`, `index.html`, an unknown key, a nested asset path), `::allow_origin_on_every_answer`, `::documents_no_cache_assets_immutable`, `::strong_quoted_etag`, `::a_miss_reads_nothing`, `::a_store_failure_is_503_no_store`; `kn_core::authz_it::isolated_ui::the_index_loads_one_tenant_tx_per_tenant`, `::the_index_changes_only_on_the_tenant_modules_event` (a second process sees an install and a disable through `kn.config.tenant-modules.changed`; a direct row change without the event does not), `::readiness_waits_for_the_index` | kn-core |
| C5 | `core_modules::isolated_ui::frame::tests::document_is_the_template` (byte-exact against kn-protocol `schemas/ui/isolated-frame-vectors.json`), `::import_map_pins_every_asset`, `::script_hash_header_matches_the_import_map`, `::no_module_text_in_the_document` | kn-core, kn-protocol |
| C6 | kn-edge `headers::tests::isolated_ui_profile_is_seeded` (every directive of C6, no `Access-Control-*` name), `::script_hashes_fill_isolated_ui`; `kn_core::migrate::tests::warns_without_isolated_ui_profile` | kn-edge, kn-core |
| C8 | kn-edge `headers::tests::isolated_ui_origin_fills_frame_src`, `::frame_src_none_when_unset_or_refused`, `::edge_replies_frame_src_none`, `::isolated_ui_origin_is_a_known_placeholder` (`PLACEHOLDERS` and the setting's `pattern`); `kn_core::migrate::tests::warns_when_shell_profile_has_no_frame_src`; kn-shell `shell/security.spec.ts` (Ladle under the `shell` CSP with `frame-src 'none'`: no story frames) | kn-edge, kn-core, kn-shell |
| C9 | `core_api::ui_manifest::tests::isolated_modules_lists_tenant_versions_active_and_pending` (registered, `disabled`, `failed`, no `ui`, origin unset: absent), `::isolated_modules_shape_and_order`, `::isolated_contracts_have_no_slots`, `::isolated_modules_are_in_the_stamp`, `::safe_manifest_has_no_isolated_modules`; `kn_core::authz_it::isolated_ui::origin_change_sends_manifest_changed` (the `kn.config.setting-platform-values.changed` handler sends one per tenant through the outbox) | kn-core |
| C10, C11 | `src/boot/isolated/refs.test.ts`: IL1–IL6 each refuse a ref; refs replaced at a re-read; a module id in both members refuses both. `src/views/moduleBlocks.test.tsx`: an isolated key resolves to the frame element and is checked against its contract; a record action key of an isolated module renders unavailable without Retry; no request to the isolated origin from the shell (no `fetch`, preload or `import()` of it) | kn-shell |
| C12 | `src/boot/isolated/IsolatedBlock.test.tsx`: the attributes exactly (`sandbox` is `allow-scripts` and nothing else; no `allow`, `srcdoc`, `name`, `csp`, `loading`); the `src` has no query or fragment; `hello` before the first `load` and `hello` after it both connect; a `load` after the port tears down and shows Retry; no `hello` by the timeout, a second `load` with no `hello` and a wrong protocol do the same; Retry makes a new element; unmount closes the port; a re-read without the ref closes the port and shows unavailable without Retry, and a re-read with it makes a new frame; the 33rd frame on a page is unavailable without Retry | kn-shell |
| C13 | `src/boot/isolated/bridge.test.ts`: a `hello` from another window, a repeated `hello`, a non-`null` origin and a malformed `hello` are ignored; the port is posted once; each invalid port message gets `BRIDGE_INVALID` or is dropped; no window message after `connect` is read | kn-shell |
| C14 | `src/boot/isolated/bridge.test.ts`: `init` holds exactly Annex B's members; `props` and `context` follow changes; `resize` is clamped and rate-limited; `emit` of an undeclared event is `BRIDGE_NOT_ALLOWED`, a declared one reaches the node's `on` handler with its payload (a view runtime fixture), past the rate it is dropped; `navigate` to another module's or a tenant route is `BRIDGE_NOT_ALLOWED`, an unknown name `ROUTE_UNKNOWN`, a known one without focus `BRIDGE_NOT_ALLOWED`, a second one in one focus `BRIDGE_NOT_ALLOWED` | kn-shell |
| C15 | `src/boot/isolated/calls.test.ts`: each Annex B path fault is `BRIDGE_NOT_ALLOWED` before any request; the URL is built with the ref's module id, `/` as the bare prefix, the query as `encodeURIComponent` pairs in order; only the three request headers pass and only the four answer headers return; a module's `401` reaches the frame as a status, with no refresh, no resend and the session kept; `BRIDGE_BUSY`, `BRIDGE_TOO_LARGE`, `BRIDGE_UNSUPPORTED` (an `sse` answer is aborted), `NETWORK`, `SESSION_ENDED` (signed out: nothing sent); `cancel` aborts. kn-sdk-web `packages/sdk/src/http/moduleRoute.test.ts`: only `/{slug}/modules/<id>` and below, `Authorization` only there, an absolute URL or another slug refused before `fetch`, a `401` neither refreshes, resends nor calls `session.unauthorized()`, an expired token refreshed before sending, writes never retried | kn-shell, kn-sdk-web |
| C16 | kn-protocol `scripts/validate.mjs` over `ui-bridge.v1`'s vectors (every message type, every invalid shape); kn-shell `src/boot/isolated/bridge.test.ts › no message carries a token` (a session with known token values; every message the host posts is scanned) | kn-protocol, kn-shell |
| C17 | `core_modules::contributors::ui::tests::tenant_version_runs_isolated` (no `MODULE_CAPABILITY_UNSUPPORTED`; `consent.ui.runs` `isolated` with the disclosure), `::isolation_unavailable_without_origin`, `::i1_to_i4`, `::i5_packaged_bindings_and_events` (each binding kind in a view and in a slot assignment, nested in an object or array prop, an event wiring; literals and `$message` pass; another module's block is not I5's), `::u3_to_u5_do_not_apply_to_isolated`, `::enable_reruns_the_isolated_checks`, `::upgrade_widens_ui_on_a_new_digest`; `kn_core::authz_it::module_ui::components_rows_carry_module_provenance` extended to an isolated version; kn-shell `mfe/setup/src/builder/IsolatedBindingNotice.test.tsx` (the notice beside an isolated block's props, not beside a compiled or same-origin one) | kn-core, kn-shell |
| C18 | `src/boot/isolated/IsolatedBlock.test.tsx › attribution names the module and its id above the frame, sticky`; the copy key in kn-shell's message catalog and kn-core's `metadata/ui-messages.en.json` (the setup copy skew check, spec p2/41) | kn-shell, kn-core |
| C19, R8 | kn-sdk-web `packages/shell-api/src/isolated/serve.test.ts` (a scripted host: `hello` repeated until `connect`, `init`, `props`, `context`, `resize`; a `connect` from a window other than `parent`, with no port, with two ports, or after the first is ignored; no storage, cookie or `parent` property touched), `packages/mfe-vite/test/isolated.test.ts` (an isolated build has `shared: {}`, one entry per expose, I1–I5 fail the build, no bare import remains) | kn-sdk-web |
| C20 | `core_modules::isolated_ui::tests::metrics_have_no_tenant_or_module_label` | kn-core |
| C21 | `scripts/stack-origin_test.sh` and `acceptance/gate/test/fixtures.test.mjs`: `KN_PHASE=4` sets `edge.isolated-ui.origin` once and keeps it | kn-dev |

## 7. Contracts touched

kn-protocol:

- `schemas/ui/ui-bridge.v1.schema.json` (Annex B) with valid and invalid message vectors; `call.path`
  is a string of at most 1024 characters (the grammar is the host's check), and the limits are
  constants in its description.
- `schemas/ui/isolated-frame-vectors.json`: stored UI manifests and the frame document core writes
  for each, byte for byte (C5, Annex A).
- `schemas/ui/ui-manifest.v1.schema.json`: the relationship `isolatedModules` and the included
  `uiIsolatedModule` definition (Annex C).
- `schemas/modules/tenant-module-plan.v1.schema.json`: `consent.ui.disclosure` is a `const` per
  `runs` value, the isolated sentence added (C17).
- `errors.yaml`: `MODULE_UI_ISOLATION_UNAVAILABLE`; the `MODULE_UI_INVALID` problems `ISOLATED_KIND`,
  `ISOLATED_PLACEMENT`, `ISOLATED_SLOTS`, `ISOLATED_SHARED`, `ISOLATED_BINDING`; the `SETTING_INVALID` reason
  `ISOLATED_ORIGIN_SHARED`; the bridge's reply codes (Annex B), documented as `ui-bridge.v1` codes,
  not HTTP errors.
- `schemas/edge/edge-route.v1.schema.json`: `base` gains `isolated-ui`.
- Core's package: the route row `core.ui.isolated` (C3); kn-edge's package: the setting
  `edge.isolated-ui.origin` (C2) and the header profile `isolated-ui` and the `shell` profile's
  `frame-src {isolatedUiOrigin}` in `edge.response-headers` (C6, C8); the `edge.response-headers`
  definition's `pattern` and description admit `{isolatedUiOrigin}`, which fills an empty value
  with `'none'`.
- kn-edge (no protocol file): `PLACEHOLDERS` gains `{isolatedUiOrigin}`; the `/{slug}/module-ui`
  `404` on other hosts; an upstream `Access-Control-Allow-Origin` passes through on `isolated-ui`
  routes only (C3, C6, C8).
- No OpenAPI path for the file route: it serves files (CLAUDE.md rule 2).

kn-core and kn-shell, kept equal by `distribution.py check`: the copy keys
`shell.module.isolatedSource` ("Third-party module · {name} ({moduleId})") and
`setup.viewBuilder.isolatedBinding` ("This block's module can receive what you bind into it") in
kn-shell `mfe/setup/messages/en.json` and kn-core `metadata/ui-messages.en.json`.

Rules of built specs this slice changes (each gets a pointer in this PR, §8):

- Spec p1/11 → Security headers and CSP: the `shell` CSP gains `frame-src {isolatedUiOrigin}` (C8);
  → Where the token goes: the HTTP client's `moduleRoute` call sends `Authorization` to
  `{origin}/{slug}/modules/<moduleId>` and below too, and has no `401` handling: no refresh after
  an answer, no resend, no sign-out (C15).
- Spec p4/03 C5 and Annex B: `consent.ui.disclosure` for `isolated` (C17); C10: the `ui` contributor's
  tenant branch is built here.
- Spec p4/08 C10 (resolution step 3 takes isolated refs), C15 and Annex D's note (the tenant branch
  is C17 here), X1 (answered).
- Spec p4/06 C9: `module-ui` joins the reserved first segments (C3).

## 8. Docs to update

- kn-shell `CLAUDE.md` and `.claude/docs/bundles.md`: isolated refs, the frame element, the bridge
  host, the attribution line.
- kn-sdk-web `CLAUDE.md` (the `isolated` subpath, `moduleRoute`), `docs/authoring/module-ui.md` →
  Isolated UI (C19).
- kn-core `CLAUDE.md` and `docs/modules.md`: the isolated file route, the frame document, the index,
  the tenant branch of the `ui` contributor.
- kn-edge `CLAUDE.md` and `docs/operations.md`: → The isolated host (beside The issuer host), the
  `isolated-ui` profile, the `{isolatedUiOrigin}` placeholder and its `'none'` fill, the upstream
  `Access-Control-Allow-Origin` pass-through on `isolated-ui` routes, the separate-site
  recommendation, and that every installed tenant module's UI code is public there: anyone with its
  address can download it.
- kn-sdk-rust `crates/kn-routes/` docs: the `isolated-ui` base.
- kn-dev `CLAUDE.md`: rule 10's paths gain nothing new (every path is under a listed one); the
  Phase 4 test stacks section notes `edge.isolated-ui.origin` and `module-ui.localhost` (C21), in
  the code PR that wires it.
- `acceptance/modules/README.md`: the status line and → Isolated UI (this PR).
- Pointers in this PR (§7): spec p1/11, p4/03 C5, C10 and Annex B, p4/06 C9, p4/08 C10, C15, Annex D
  and X1.
- [`README.md`](README.md): row 14's Spec link.
- This status line.

## Annex A — The isolated file route and the frame document

| Request on the isolated host | Answer |
|---|---|
| `GET /{slug}/module-ui/{moduleId}/{uiSha256}/frames/{key}.html`, where `{key}` is a `block` key of that version's `exposes` | the frame document; `text/html; charset=utf-8`; `Kn-Script-Hashes` to the edge |
| `GET /{slug}/module-ui/{moduleId}/{uiSha256}/{asset}`, where `{asset}` is a key of the stored manifest's `files` | the asset; `text/javascript; charset=utf-8` |
| `HEAD` of either | the same headers, no body |
| either with a matching `If-None-Match` | `304`, no body |
| anything else under `/{slug}/module-ui/` | `404`, empty body, `Cache-Control: no-store`, from the index |
| a listed file whose blob cannot be read | `503`, empty body, `Cache-Control: no-store`, `Retry-After: 5` |
| any other path on the isolated host | the edge's `404` (C3) |
| `/{slug}/module-ui` or `/{slug}/module-ui/…` on any other host | the edge's `404` (C3) |

`{moduleId}` matches `^[a-z][a-z0-9-]{1,62}$`, `{uiSha256}` `^[0-9a-f]{64}$`, `{key}` the component
key grammar (spec p2/09). `{asset}` is `assets/` and one or more `/`-separated segments of spec
p4/01 C6's grammar (`[A-Za-z0-9._-]+`, never `.` or `..`), ending in `.js`; the request path is
compared with the stored key byte for byte, with no decoding, so `%2e%2e` or `%2f` never matches.
The query string is ignored. Every `200` carries `Content-Length`, `Accept-Ranges: none`, a strong
`ETag` `"<sha256 hex of the body>"` and `Access-Control-Allow-Origin: *`, and `Cache-Control:
public, max-age=31536000, immutable` for an asset or `no-cache` for a frame document, plus the
`isolated-ui` profile (C6). A `304` and a `404` carry `Access-Control-Allow-Origin: *` too.

The frame document for key `K` of an install whose files are under `P` =
`/{slug}/module-ui/{moduleId}/{uiSha256}/`, where `E` is `K`'s expose `file`, and `F` is the
manifest's `files` (path to SRI), in path order. Every value is checked against its grammar before
it is written; none needs escaping. Line breaks are `\n`, and the document ends with one:

```html
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="kn-module-component" content="K">
<script type="importmap">{"integrity":{"P<path 1>":"<sri 1>","P<path 2>":"<sri 2>"}}</script>
<script type="module" src="PE" integrity="<sri of E>"></script>
</head>
<body><div id="kn-module-root"></div></body>
</html>
```

The import map's text is RFC 8785 canonical JSON. `Kn-Script-Hashes` is `'sha256-<base64 of the
sha256 of that text>'`. kn-protocol's `isolated-frame-vectors.json` fixes the bytes.

## Annex B — `ui-bridge.v1`

**Handshake** (window messages; every other window message is ignored by both sides):

| From | Message | Target origin | Transfer |
|---|---|---|---|
| frame | `{kn: "bridge", type: "hello", protocol: 1}` to `parent` | `"*"` | — |
| host | `{kn: "bridge", type: "connect", protocol: 1}` to the frame's `contentWindow` | `"*"` | `[port2]` |

The frame posts `hello` when its entry runs and again every 100 ms until it takes a port. The host
takes the first valid `hello` from the frame element's insertion until its second `load` (C12,
C13) and posts `connect` once. **The frame side takes `connect` only when** `event.source ===
window.parent`, the data is exactly `{kn: "bridge", type: "connect", protocol: 1}`, `event.ports`
holds exactly one port, and it has taken no port before; every later `connect` is ignored. A
sibling frame can post to `parent.frames[i]`, so without this rule it could hand another module's
frame its own port.

**Port messages**, each an object with a string `type`; ids are integers 1–2147483647, unique among
a frame's open requests:

| From | `type` | Members |
|---|---|---|
| host | `init` | `key`, `testId`, `props` (object), `theme` `{colorScheme: "light" \| "dark", tokens: {<token name>: <string>}}`, `locale`, `direction` (`ltr` \| `rtl`), `messages` `{<key>: <text>}` |
| host | `props` | `props` |
| host | `context` | `theme`, `locale`, `direction`, `messages` |
| host | `reply` | `id`, and `ok: true` with `result`, or `ok: false` with `error` `{code, detail}` |
| frame | `resize` | `height` (integer) |
| frame | `emit` | `event` (a contract event name), `payload` (JSON) |
| frame | `navigate` | `id`, `route` (a `ui-routes` name), `params` `{<name>: <string>}` |
| frame | `call` | `id`, `method`, `path`, `query` `[[name, value], …]`, `headers` `{<name>: <value>}`, `body` (string or `ArrayBuffer`, optional) |
| frame | `cancel` | `id` |

`result` is `{}` for `navigate`, and `{status, headers, body}` for `call` (`body` an `ArrayBuffer`).

**Path grammar** (`call.path`; the schema types it as a string of at most 1024 characters, and the
host checks the grammar, `BRIDGE_NOT_ALLOWED`): one `/`, or one or more `/`-led segments, each one or more RFC
3986 `pchar` (unreserved, sub-delims, `:`, `@`, or a `%` and two hex digits). At most 1024
characters. No segment is `.` or `..`, and no `%2F`, `%2f`, `%5C`, `%5c`, `%2E` or `%2e` appears,
so no segment is empty, no `?` or `#` appears, and the path cannot leave the module's prefix
however it is decoded.

**Reply codes:** `BRIDGE_INVALID` (a message off the schema), `BRIDGE_NOT_ALLOWED` (a path, route,
event or header outside the module's reach), `BRIDGE_BUSY`, `BRIDGE_TOO_LARGE`, `BRIDGE_UNSUPPORTED`
(an `sse` answer), `ROUTE_UNKNOWN` (no such route name), `SESSION_ENDED` (no session to send with; never for a
module's `401`, which is a `status`), `NETWORK`. A `navigate` is checked prefix first
(`BRIDGE_NOT_ALLOWED`), then existence (`ROUTE_UNKNOWN`), then activation (`BRIDGE_NOT_ALLOWED`).

**Limits** (protocol constants):

| Limit | Value |
|---|---|
| handshake timeout (from the frame's first `load`, when no `hello` came yet) | 10000 ms |
| `hello` repeat interval (frame side, until a port) | 100 ms |
| frames per page | 32 |
| `resize` rate per frame | 30 a second; the rest dropped |
| `emit` rate per frame | 20 a second; the rest dropped |
| `navigate` | needs activation: the frame element focused, one per focus |
| a port message, its `body` excluded, as JSON | 262144 bytes |
| `call.body` | 1048576 bytes |
| an answer's body | 4194304 bytes |
| calls in flight per frame | 4 |
| `emit.payload` as JSON | 65536 bytes |
| `resize.height` | clamped to 0–8192 |
| `call.query` | 64 pairs, 2048 bytes in all |
| `navigate.params` | 16 entries, 256 characters each |

## Annex C — The manifest member

```json
{
  "data": {
    "type": "ui-manifests",
    "relationships": {
      "isolatedModules": { "data": [ { "type": "ui-isolated-modules", "id": "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0c" } ] }
    }
  },
  "included": [
    { "type": "ui-isolated-modules", "id": "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0c",
      "attributes": {
        "moduleId": "acc-example",
        "version": "1.0.0",
        "name": "Example",
        "frames": "https://kelta-modules.example/acme/module-ui/acc-example/3f9a…64 hex…/frames/",
        "exposes": {
          "acc-example.chart": { "kind": "block", "contract": {
            "version": "1.0.0",
            "props": { "type": "object", "additionalProperties": false,
                       "properties": { "label": { "type": "string", "maxLength": 80 } } },
            "slots": [], "events": ["selected"] } }
        }
      } }
  ]
}
```

No `links.self`: it is a view of the install.

## Annex D — Checks on an isolated version

**Loader checks** (kn-shell, on each isolated ref, before any frame is made):

| # | Check |
|---|---|
| IL1 | `moduleId` matches the module id grammar and is not a reserved id (spec p4/08 C24) |
| IL2 | `frames` is an absolute URL whose origin is neither `location.origin` nor the issuer's origin, whose scheme is `https` (or `http` on a loopback host), and whose path is exactly `/<slug>/module-ui/<moduleId>/<64 hex>/frames/` for the current slug |
| IL3 | Every `exposes` key starts with `<moduleId>.` and matches the component key grammar; every kind is `block` |
| IL4 | Every contract has `slots: []` |
| IL5 | No `exposes` key is a key of the shell's registry, compiled table or first-party bundle map |
| IL6 | No module ref (spec p4/08) and no other isolated ref has the same `moduleId`; otherwise every ref of that id is refused |

**Plan checks** (kn-core's `ui` contributor, tenant branch; blocker `MODULE_UI_INVALID`, pointer
`/ui`), besides spec p4/08's U1, U2 and U6–U10:

| # | `meta.problem` | When | Members |
|---|---|---|---|
| I1 | `ISOLATED_KIND` | an expose of kind `action` | `key` |
| I2 | `ISOLATED_PLACEMENT` | a descriptor whose `placements` hold `record-action` | `key` |
| I3 | `ISOLATED_SLOTS` | a descriptor with a non-empty `slots` | `key` |
| I4 | `ISOLATED_SHARED` | a non-empty `shared` in the UI manifest | `specifiers` |
| I5 | `ISOLATED_BINDING` | a packaged `ui-views` or `ui-slot-assignments` row places one of the module's own blocks and gives its props a `$source`, `$state`, `$route` or `$formula` binding (anywhere in the value), or wires one of its events | `key` (the block), `type` and `name` (the row), `pointer` (JSON pointer of the binding or the event in the row) |

## Annex E — The frame side

```ts
// src/frame.ts: an isolated module's entry (knModule({ isolated: true }) writes one per expose)
import { serve } from '@kn/shell-api/isolated';
import { chart } from './components';
serve(chart);
```

```ts
// src/Chart.tsx
import { useBridge, useModuleContext, type IsolatedComponentProps } from '@kn/shell-api/isolated';
export function Chart({ props, emit }: IsolatedComponentProps<{ label?: string }>) {
  const bridge = useBridge();
  const { t } = useModuleContext();
  // bridge.call({ method: 'GET', path: '/series' }) answers what the module's route answers.
  …
}
```

`IsolatedComponentProps` holds `testId`, `props` and `emit(event, payload)`. No slot, storage key
or record form control: the frame has none. `useBridge()` gives `call`, `navigate` and `emit`;
`useModuleContext()` gives `theme`, `locale`, `direction` and `t`. `serve` applies `theme.tokens` as
CSS custom properties on the frame's root and sets `lang` and `dir`.

## 9. Review

The reviewer bot reviewed this spec and its cases at `f831a72` (kn-dev PR 543): 2 blockers, 9
major, 15 minor. Each is fixed in this PR.

| Finding | Answer |
|---|---|
| 1 (blocker) A module's own packaged view can bind the person's data into its block, or wire its events to writes: the record API one view away | Accepted. Annex D I5 `ISOLATED_BINDING`: a packaged `ui-views` or `ui-slot-assignments` row placing the module's own block may give its props only literals and `$message`, and wire none of its events. C17 states it, with the view builder's notice for the tenant's own edits; the disclosure says what a view passes can reach the module's server; T6, T15 and D5 name it. Black-box case `a module's own view may not bind data …`; unit test `::i5_packaged_bindings_and_events`. |
| 2 (blocker) The frame side does not require `event.source === parent`, so a sibling frame can hand it a port | Accepted. Annex B and C13 state the frame-side rule (from `window.parent`, the exact shape, exactly one port, once); C19's `serve` follows it; T8 names the sibling attack; `serve.test.ts` and X3's conformance check a `connect` from another window. The hand-written frame already did this. |
| 3 (major) `hello` arrives before the first `load` | Accepted. C12: the host listens from insertion and takes the first valid `hello` before the second `load`; the timeout starts at the first `load` only without a `hello`; any `load` after the port tears down. The frame side repeats `hello` every 100 ms until a port (Annex B, C13, C19; the hand-written frame too). T9 says "posted once". `loading="lazy"` is dropped (the frame is already made on first render). `IsolatedBlock.test.tsx` tests both orders. |
| 4 (major) A module's `401` signs the person out, and the client resends writes | Accepted. C15: `moduleRoute` has no `401` handling (no refresh after an answer, no resend, no sign-out); it refreshes before sending only a token past `exp`; a `401` reaches the frame as a status; `SESSION_ENDED` means signed out and nothing sent. The p1/11 pointer says so; `calls.test.ts` and `moduleRoute.test.ts` test it. |
| 5 (major) kn-edge refuses `Access-Control-*` in a profile, and `{isolatedUiOrigin}` is not a placeholder | Accepted. C6: core sets `Access-Control-Allow-Origin: *` on every answer of the file route; the edge passes an upstream one through on `isolated-ui` routes only (C3). C8: `{isolatedUiOrigin}` joins `PLACEHOLDERS` and the setting's `pattern`, filling empty with `'none'`. §7 lists both; kn-edge tests `::upstream_allow_origin_passes_only_on_isolated_ui_routes`, `::isolated_ui_origin_is_a_known_placeholder`. |
| 6 (major) The app origin answers `/{slug}/module-ui/**` with the shell's HTML | Accepted, the first fix. C3: on every host but the isolated one, `/{slug}/module-ui` and below is the edge's `404`, decided before the route table; Annex A's row and kn-edge `::module_ui_paths_are_404_on_every_other_host`. The case's `404` expectation stands. |
| 7 (major) The attribution line scrolls away and shows a name the module chose | Accepted. C18: the line is above the frame, `position: sticky` at the top of the node's box, and reads "Third-party module · {name} ({moduleId})". The render case grows the frame to 4000 px, scrolls to its end, and checks the line is in view and holds the id. A product-name filter is not added: a product name is deployment data (rule 0), and the fixed words plus the id already say who drew the box. |
| 8 (major) R3, R5, R8, R9 have no test-map row | Accepted. R3: black-box case `an upgrade that changes the isolated bundle …` (new `consent.ui.sha256`, a `ui` widening, `frames` on the new digest). R5: the reload and disable cases (the heading stays). R8: the C19 SDK tests. R9: `components_rows_carry_module_provenance` extended to an isolated version, with spec p4/08 C16's `component-source` test. |
| 9 (major) The network case cannot fail | Accepted. The target is now the isolated host's own asset URL, which answers with `Access-Control-Allow-Origin: *`; the frame records its `securitypolicyviolation` events and the case asserts `connect-src` and `img-src` with that URL, a `data:` image loads as the control, and no request for the target leaves the page. |
| 10 (major) "Stored but not installed" asked for module A's asset path | Accepted. The case uses the stored module's own asset path. |
| 11 (major) Nothing says a mounted frame goes when its ref leaves | Accepted. C12 → When the ref leaves: the port closes, the frame goes, `module-unavailable` without Retry; a returning ref makes a new frame. `IsolatedBlock.test.tsx` tests it, and the disable case depends on it. |
| 12 (minor) The C11 assertion cannot fail | Accepted. The render case records each request's frame and asserts that no main-frame request went to the isolated origin, and that the child frame loaded its document. |
| 13 (minor) The traversal probe never sends `..` | Accepted. `hostFetch` takes `{origin, path}` for a raw path; the case sends `assets/../ui-manifest.json`, `assets/%2e%2e/ui-manifest.json` and `assets%2f..%2fui-manifest.json`. Annex A compares paths byte for byte. |
| 14 (minor) Immutable caching outlives the template and the kill switch | Accepted. C6 and Annex A: frame documents are `no-cache` with the ETag; assets stay immutable (their bytes are the pinned blob). D12 now says disable stops the shell framing and the origin serving, not copies a cache holds. |
| 15 (minor) C15's header lists disagree with p4/06 | Accepted. `etag` leaves the answer list and `if-match` the request list; `path` `/` maps to the bare prefix; the query is `encodeURIComponent` pairs in order, joined by `&`. |
| 16 (minor) Error codes are ambiguous | Accepted. The schema types `call.path` as a bounded string and the grammar is the host's `BRIDGE_NOT_ALLOWED`; `navigate` is checked prefix, then existence, then activation (Annex B, C14). |
| 17 (minor) A stored profile without `isolated-ui` gives broken frames | Accepted. C2: isolated UI is off while the stored `edge.response-headers` has no `isolated-ui` profile, in core (the blocker, the empty member) and in the edge (no isolated host, `frame-src 'none'`), from the same stored values. Tests `::off_without_origin_or_profile`, `::isolated_ui_off_without_its_profile`. |
| 18 (minor) Origin validation runs only at write time | Accepted. C2: a `platform.public-base-url` write equal to the isolated origin is refused too, and the edge treats an isolated origin equal to the public base URL's origin as unset, so a value that slipped past core never captures the app host (the case's restore stays reachable). The case compares with the stored `platform.public-base-url` when there is one. Tenant custom hosts do not exist in Kelta Next today; a slice that adds them adds them to the same check. |
| 19 (minor) No message rate or count limits | Accepted. Annex B → Limits: `resize` 30/s and `emit` 20/s (the rest dropped), 32 frames per page; `navigate` needs the frame element focused, one per focus (C14). The resize case's successful `navigate` follows a click in the frame. |
| 20 (minor) The asset path grammar is narrower than p4/01 C6 | Accepted. Annex A's `{asset}` is `assets/` plus spec p4/01 C6 segments, ending `.js`. |
| 21 (minor) The ETag form is unspecified | Accepted. A strong ETag, `"<sha256 hex of the body>"` in quotes (C6, Annex A). |
| 22 (minor) Test gaps | Accepted. The probe case asserts `init` first and scans every message for every token; the route case asserts the call's `caller.sub` is the signed-in person's `sub`; the resize case navigates to the module's own packaged page after a click in the frame; the no-origin case installs first, then unsets the origin and asserts the empty member and the shell's `frame-src 'none'`. |
| 23 (minor) The reload case races | Accepted. A `MutationObserver` counts inserted frame elements: Retry inserts exactly one new one, the page never reloads, and the node turns unavailable again (the new frame reloads too). |
| 24 (minor, unverified) The escape check relies on a parent violation event | Accepted. The case now asserts the frame turns `module-unavailable` (the refused navigation is a later `load`, C12) and that no frame reached the target; the parent's violation event is no longer required. |
| 25 (minor) A tenant's module code becomes public | Accepted. T11 and C4 say so; the disclosure ends "Their code is public: anyone with its address can download it."; kn-edge's operator guide says so (§8). |
| 26 (minor) The `manifest.changed` emitter for an origin change is unnamed | Accepted. C9: core's `ConfigChanged` handler for `kn.config.setting-platform-values.changed` re-decides "off" and, when it or the origin changed, loops the tenants and sends each one's `manifest.changed` through the outbox. |

## 10. As built

What the build changed or left, each with its reason (2026-11-13).

Not verified:

- **No black-box case has run**, and no isolated frame has rendered in a browser against a real
  stack: kn-shell's bridge host and `IsolatedBlock` are tested in jsdom (`src/boot/isolated/`), and
  kn-core's route, index and manifest member by its own database tests. The cases need a kn-core
  release, `kn` pinned to it with kn-edge v0.9.0 and kn-sdk-rust v0.36.0, and a stack.
- Phase 4 stacks get the isolated origin from `scripts/stack-origin.sh` (C21, kn-dev #550), tested
  against a fake settings API only (`scripts/test_stack_origin.py`).

Changed from the text above:

- **CORS** (C3, C6): `core.ui.isolated` is cors `upstream`, not `none`. The edge passes an upstream
  `Access-Control-Allow-Origin` through on every `cors: upstream` route (identity's routes and this
  one), and drops it on `cors: edge` routes. C3 above carries the change.
- **`SETTING_INVALID`** (C2) is a new kn-protocol error code: `422`, pointer
  `/data/attributes/value`, with `meta.setting` and `meta.reason`.
- **The isolated host** (C3, Annex A): every method other than `GET` and `HEAD` is `405` with
  `Allow: GET, HEAD`, on every path of the host. A bare `/{slug}/module-ui` there reaches core and is
  core's `404`. The edge also reads `platform.public-base-url` for the shared-origin rule.
- **Bridge** (Annex B): the bridge error codes are in kn-protocol's `protocolCodes`. `cancel` gets no
  `reply`, and neither does the call it cancels. An oversize request is `BRIDGE_INVALID`;
  `BRIDGE_TOO_LARGE` is only for an answer body over the limit. An `emit` of an event the block does
  not declare is dropped and logged.
- **Manifest** (Annex C): kn-protocol's schema names the member's item `$defs/isolatedModule`. The
  isolated bundle's manifest allows single-segment asset paths only (`assets/<name>.js`).
- **`moduleRoute`** (C15) never retries, reads included.
- **Build checks** (Annex D, `knModule({isolated: true})`): I1 fails when a block's only placement is
  `record-action`, and I2 when `record-action` is listed beside others. I5 reads the `*.json` records
  beside `componentsOut`.
- **Shell** (C12, C18): the frame's `title` is the block's key. The attribution copy
  `shell.module.isolatedSource` is also in kn-shell's `src/i18n/messages.ts`. Isolated keys are left
  out of record actions. The C8 test is `src/boot/isolated/security.test.ts`, and the view builder's
  notice (C17) is in `mfe/setup/src/blocks/builder/`.
- **kn-core** (kn-core #245): planning an install reads a tenant version's UI manifest too, which
  only a platform version's was before. The index's metrics are `kn.module.isolated_ui.files` and
  `kn.module.isolated_ui.index_entries`, with no tenant or module label.
  An origin change's reload also closes the tenant's open view watches through the realtime hub, and
  each core replica may send it, so a shell can get `manifest.changed` more than once. Two `kn
  migrate` warning steps are new: `warn-response-headers-without-isolated-ui-profile` and
  `warn-shell-profile-without-frame-src`. The origin check is a new file,
  `crates/core-settings/src/validators.rs`, which kn-core's CODEOWNERS lists; rule 10's list in
  kn-dev's `CLAUDE.md` does not name it yet.

Left for later:

- **The `emit` payload**: the frame's `emit` reaches the view runtime, but today's event handlers
  take no argument, so the payload is ignored. A view-runtime slice passes it on.

