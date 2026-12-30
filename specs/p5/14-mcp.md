# P5.14 — kn-mcp: server, record and schema tools, resources

> **Status:** ✅ Built (2026-11-18; [#653](https://github.com/kelta-io/kn-dev/pull/653); the implementer's calls are §3 → Implementation design calls).
> Spec reviewed (Craig, 2026-11-17: "approve everything and continue on the plan"; drafted
> 2026-11-17). Q1–Q3 are decided as recommended under that approval (§5). The split stack's
> kn-mcp services land with its first image pin (design call 18); the acceptance cases have not
> run in a gate yet.
> Security review: this spec amends module-host security paths (kn-core `crates/core-modules/`,
> `crates/core-authz/`; kn-sdk-rust `crates/kn-routes/`, `crates/kn-module/`, `crates/kn-jose/`),
> so the reviewer bot read it (kelta-io/kn-dev#634); its 22 findings are answered in §9. Its code PRs touch those
> paths and never auto-merge (CLAUDE.md rule 10); C24 adds kn-mcp's own code to the security paths.
> **Repos (directories of the kn-dev monorepo, spec ops/monorepo):** `kn-mcp/` (new), kn-core,
> kn-edge, kn-sdk-rust, kn-protocol, `kn/`, compose files, `acceptance/platform-modules/` ·
> **Extractor session:** the p5/14 extractor session, 2026-11-17 · **Implementer session:** the p5/14 implementer session, 2026-11-17/18
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (checkout `~/GitHub/emf`; `kelta-mcp/` last
> changed at `be3a3e7fd`). Trust the code at that SHA over any doc. It shows the jobs, not the
> shapes: Java compatibility is dropped (Craig, 2026-11-02).
> **Amended by p8/07** ([kn-dev spec p8/07](../p8/07-mcp-oauth-discovery.md)): §4's OAuth row and C10's last sentence: an MCP client may now sign in with OAuth, without a token. The route `mcp` sets `oauthResource` (kn-mcp 1.6.0), the edge serves its protected-resource metadata and names it in each `401`, and a URL client's resource token reaches the endpoint as the usual delegated token (C1, C3–C6, C18). `listChanged` stays `false` and prompts are not built (C19, C20).
> **Amended by p5/01 C22–C28** ([kn-dev spec p5/01](../p5/01-delegated-tokens.md), 2026-12-13): C4 (`Kn-Principal-Token` is a refused `requestHeaders` name, by its `*-Token` pattern).
> **Amended by p8/41** ([kn-dev spec p8/41](../p8/41-mcp-small-tool-list.md), 2026-12-30): C6 and C7: a second route `mcp-admin` at `/admin`, with its own permission `KN_MCP__ADMIN` (R14, R25); C11: a tool is listed on one address, a large argument in a short form that `describe_tool` answers whole, within a byte budget (R1–R12, R15); C13: a read over `max-model-result-bytes` is refused with a hint (R18–R20).

Reference paths are relative to the `kelta-io/kelta` checkout. `M/` =
`kelta-mcp/src/main/java/io/kelta/mcp/`. "Spec pN/NN" is an earlier slice, and its terms are used
as defined there: install, consent, principal, delegated token, acting route, module route, route
call, native module, native address, distribution version, `RouteCall`, `PlatformClient`. The
README's design calls 7 and 8 bind this spec. MCP is the Model Context Protocol, revision
**2025-11-25** (the current one), transport "Streamable HTTP".

## 1. Scope

Inventory rows: `mcp.transport`, `mcp.user-record-tools`, `mcp.resources`.

An MCP client (an agent: Claude Code, Claude Desktop, an IDE) connects to one URL per tenant,
`{origin}/{slug}/modules/kn-mcp`, with the user's PAT or access token. It lists the tenant's
collections, reads their schemas, and lists, reads, creates, updates and deletes records, always
as that user: what the user cannot see or do, the agent cannot see or do. It reads guidance docs
and collection schemas as MCP resources. kn-mcp is a new module in kn-dev's `kn-mcp/`, on
`kn-module` (spec p4/10), installed by a tenant admin with consent (spec p4/03), acting for each
caller through a delegated token (spec p5/01). It holds no state and reads the platform only
through the public API.

Its black-box cases are `acceptance/platform-modules/tests/mcp.spec.ts` (`forSlice('p5/14')`). It
moves no earlier gate suite; slice 23 adds the suite to `acceptance/gate/p5.yaml`.

Configuration, package, flow, approval, search and module-action tools are slices 15 and 16.

### What the platform needs that it lacks

Three generic gaps, each closed here for every module, not for kn-mcp alone:

1. **A platform-hosted module a tenant installs.** Delegated tokens bind to an install's principal
   (spec p5/01 C8 (9)), and consent is how an admin learns which modules act as their users
   (README design call 7). But a `platform`-tier version cannot be installed (spec p4/03 C2,
   `TIER_NOT_ALLOWED`), and a native module has no install (spec p4/07 C17). An `http` module
   cannot be the answer: its calls go through `kn-egress`, which refuses the operator's private
   addresses by design. C1–C3 let the distribution seed a **`tenant`-tier native** version that a
   tenant installs like any registry version.
2. **Delegated access to every collection.** `permissions.delegated` lists collections by name,
   with no wildcard (spec p4/02 C15a, p5/01 C2), and `MODIFY_ALL_DATA` is not
   `delegationGrantable` (spec p5/01 Q3). A module cannot know a tenant's collections, so it could
   never write a record for its caller. C5 adds one bounded form: "every user collection".
3. **A protocol header.** Streamable HTTP sends `MCP-Protocol-Version` on every request; a required
   module route forwards only a fixed header allowlist (spec p4/06 C14). C4 lets a route declare a
   few extra request headers.

### Terms

| Term | Meaning |
|---|---|
| endpoint | kn-mcp's one module route, `mcp` (C6): public path `/{slug}/modules/kn-mcp`. |
| message | One JSON-RPC 2.0 object in a request body: a request (has `id`), a notification (no `id`) or a response. |
| caller | The user whose credential reached the endpoint (spec p5/01 → Terms). |
| user collection | A collection that is not a system collection (`collections.system = false`): the tenant's own. |
| tool catalog | The tools and their input schemas kn-mcp builds for one request from the caller's view of the tenant (C10). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | One HTTP endpoint per tenant speaks MCP over HTTP POST; it is stateless: any replica answers any request, and a restart loses nothing a client holds. | `M/transport/HttpServletStatelessServerTransportProvider.java:27-45`, `:158-163` |
| R2 | A JSON-RPC request is answered with its response; a notification or a response is accepted with no body. `GET` and `DELETE` do not open a stream (`405`). A batch array, an empty body or malformed JSON is `400`. | same file `:115-153` |
| R3 | `initialize` answers the server's name and version, its capabilities (tools, resources; no subscribe, no list-changed) and instructions for the agent. | `M/config/McpServerConfig.java:60-61`, `:70-102`, `:236-245` |
| R4 | A bearer token is required; a request without one is `401` with `WWW-Authenticate: Bearer`. A PAT works. | `M/auth/McpAuthFilter.java:351-382` |
| R5 | The tenant comes from the URL; client tenant and user headers are ignored. | `McpAuthFilter.java:396-397`; spec p5/01 R2 |
| R6 | Every tool acts as the caller: the platform's authorization decides each call, so the agent reaches exactly what the user reaches. Field security applies. | `M/client/GatewayHttpClient.java:18-20`; spec p5/01 R1 |
| R7 | The caller's credential is never logged, persisted or echoed in a tool result. | `M/observe/PatRedactionFilter.java`; `McpErrorMapper.java` (redaction) |
| R8 | Tools: list the collections (optionally with system ones); read a collection's schema; list a collection's records with filters, sort, sparse fields, include and paging; get one record (by id or display value) with include; create, update and delete one record. | `M/tool/user/*Tool.java`; `src/test/resources/mcp/tools-list-user.json` |
| R9 | Each tool carries MCP annotations: read-only tools `readOnlyHint`; update and delete `destructiveHint`. | `McpApplicationTest.java` (annotation rules) |
| R10 | A platform error reaches the agent as a tool error (`isError: true`) carrying the HTTP status and the JSON:API `errors` array, so the agent can fix its input; a successful call returns the platform's JSON:API document. | `M/error/McpErrorMapper.java:166-211` |
| R11 | Resources: the collection list, each collection's schema (a resource template by name), and markdown authoring docs by topic. | `M/resource/user/*.java`, `M/resource/docs/DocResource.java` |
| R12 | Writes made through MCP are the caller's: `createdBy` is the caller. | the forwarded PAT; spec p5/01 R5 |

## 3. Deliberate changes

### The module host (generic)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A distribution version may be `tier: tenant` with native capabilities** (amends spec p4/01 C7, C22; p4/07 C17, C27). The seed source (a seeder's `core_modules::seed::register`) accepts a `tenant`-tier manifest whose capabilities are all `runtime: native`; the fetch and operator sources still refuse `native` (`RUNTIME_NOT_ALLOWED`). Such a version is listed to every tenant by `GET /api/module-versions` (`source: platform`, `origin: distribution`), and a tenant admin plans and applies its install exactly as for a registry version (spec p4/03 C2–C9): consent, principal (spec p4/02), delegation profile (spec p5/01 C6), route rows (spec p4/06 C5, C7), enable, disable and uninstall. It has no `baseUrl`. Its install receives **no lifecycle notice** and is `active` at apply (spec p4/03 C21's no-`baseUrl` path); it gets no health probe and no breaker (spec p4/07 C17: a native module's availability is its process's readiness). **Versions** (amends spec p4/07 C17, C27 for this tier): a seeder still withdraws its module's older distribution versions, which stops new installs of them, and spec p4/03 C26 then governs: a withdrawn version keeps serving the installs on it, so a native route call for an install is admitted on its installed version, withdrawn or not (spec p4/07 C17's non-withdrawn rule stays for platform-scoped native calls). The one binary serves every version of its module that an install may still be on: its route table may only grow from one release to the next (a route key, path, method or kind never changes or goes), and what a version may do for a caller is the install's consent, enforced by core (spec p5/01 C11), never the binary. A newer version reaches an install only by the tenant admin's upgrade (spec p4/03 C25, C26: nothing upgrades on its own); a call that needs a grant the installed consent lacks gets the platform's `403`. | yes (module-versions list, installs) | Gap 1. The seed is the one source of `native` (spec p4/01 C7), so a tenant cannot point native calls anywhere; the install is what gives a principal, a delegation profile and a consent screen |
| C2 | **Routes of an installed native version** (amends spec p4/06 C2, C14; p4/07 C15). The fetch's "Routes need a base URL" becomes "routes need a base URL or a native address": a seeded `tenant`-tier native version may hold `module-routes.json`, checked by C1 of spec p4/06 and written per install (C5, C7 there) like any version's, with every route kind spec p4/06 allows an install (`sse` included). This also amends spec p5/17 C20's seed rule, which becomes: a seeded version holds `module-routes.json` only when its capabilities are all `runtime: native` and it is either `platform`-tier (spec p5/17 C20: `auth: required`, `kind: http`, platform `edge_route` rows) or `tenant`-tier (this rule: written per install at apply, never as platform rows); `core_modules::seed::register` refuses every other version (`MODULE_ROUTE_NOT_ALLOWED`). Its route call goes to `{native address}/routes{rest}` (spec p4/07 C16), then `?` and the raw query; not through `kn-egress`, no redirect, `modules.calls.connect-timeout-ms`. It is signed as an `http` install's route call (spec p4/06 C14: `route`, `caller`, `tenant_id`, `tenant_slug`, and `sub` the **install id**, spec p4/02 C8), with two changes: `aud` is `kn-native://<module id>` and `htu` is that base followed by the path and query exactly as sent (spec p4/07 C15). There is no other new claim. It **carries `Kn-Access-Token` and `ath`**: the install's principal token, or on an acting route the caller's delegated token (spec p5/01 C10), exactly as an `http` install's call does. Admission is spec p4/06 C13's (an `active` install, the route, the permission) plus the native address: a version whose address this process lacks answers `502 MODULE_UNREACHABLE` with `meta.reason: "NOT_DEPLOYED"`. Streams end as spec p4/06 C18 and C20 say. kn-protocol `module-call-assertion.v1` changes with it: on a `kn-native://` audience, `sub` is either the module id (spec p4/07 C15's calls, `ath` forbidden, as today) or a UUID, the install id (this rule, `ath` required); `module-call-vectors.json` gains an installed native call and the two crossed cases (a module-id `sub` with `ath`, a UUID `sub` without it), both refused. | yes (modules; the new reason) | Gap 1, by reuse: one route pipeline, one signing rule. A native module's `aud` can never pass an `http` module's check, and the reverse (spec p4/07 C15) |
| C3 | **`kn-module` verifies an installed native call** (kn-sdk-rust `crates/kn-module/`, `crates/kn-jose/`; amends spec p4/10 C4, C9, C21). A native module stays a native module (spec p4/07 C18, p4/10 C21): `Jwks::Internal` (`GET /internal/modules/module-call-jwks` with the internal token), its `ConfigChanged` handler for `module-signing-keys` calling `Module::refresh_keys()` (rule 3: a discarded `kid` is dropped on that event, and an unknown one is refetched at most once per 10 s), and a `TenantCheck`. Spec p4/10 C21's native M13 ("`sub` must equal the module id") gains one branch: with `Audience::Native`, a call whose `sub` is a UUID is an installed call, and it must carry `Kn-Access-Token` and an `ath` that matches it (M10), and `tenant_id`/`tenant_slug`; a call whose `sub` is the module id must carry neither `Kn-Access-Token` nor `ath` (spec p4/07 C15, unchanged). Each kind therefore fails the other's check. There is no `InstallStore` for an installed native call: core's route admission (spec p4/06 C13: an `active` install of this tenant) is the install check, made on the operator's network by the same process that signs, so a store would only copy core's row; the `TenantCheck` still refuses a tenant that is not `ACTIVE`. `RouteCall::platform()` is then a `PlatformClient` with the call's token (spec p4/10 C24). Spec p4/10 C4's "`api_base` must be `https` unless the issuer is `http`" gains one exception: with `Audience::Native`, `KN_MODULE_API_BASE` may be `http` on a loopback or private address (RFC 1918, RFC 4193, `127.0.0.0/8`, `::1`, `localhost`, or a single-label name such as a compose or cluster service name `kn-edge`, which public DNS never answers; a dotted name is not, since its address is not known at startup), because the operator's network is the one a native module's calls already cross; any other `http` value still refuses to start. `kn-conformance run --native <id>` signs installed calls with a recording platform's tokens when the version is `tier: tenant`, and checks M10 on them. | yes (module authors) | Spec p4/10's one SDK serves every kind of call; the native verifier must not accept a token it does not bind, and keeps native key handling (rule 3) |
| C4 | **`requestHeaders` on a module route** (kn-protocol `module-routes.v1`; kn-sdk-rust `kn_routes::module::check`; kn-core `module_routes/headers`; amends spec p4/06 C1, C14). An entry of an `auth: required` route may list `requestHeaders`: 1–8 distinct header names (`^[A-Za-z][A-Za-z0-9-]{0,63}$`, compared case-insensitively), none of them a name spec p4/06 C14 strips from a `public` route (that list, by reference, so the two never diverge), none in its `required` allowlist, none matching `Sec-*`, `*-Token`, `*-Key`, `*-Auth*`, `*Session*` or `*Cookie*` (case-insensitive), and not `Origin`, `Referer`, `Priority`, `Range`, `If-*`, `Accept-Encoding`, `TE`, `Expect` or `Content-Length`; else `INVALID_PACKAGE` `ROUTES` at `/routes/<n>/requestHeaders/<i>` with `meta.constraint: "notAllowed"`. Core forwards each listed header beside the allowlist when it occurs once and its value is at most 256 bytes of visible ASCII and spaces; a repeated, longer or other value drops that header. The edge passes them already (end-to-end headers). A listed header joins the route's consent capability (`requestHeaders`); adding one widens (spec p4/06 C6). | yes (modules) | Gap 3. A protocol a module speaks may need its own header; a declared, bounded list plus the name patterns keeps credential and framing headers out; the list is per route data, the patterns are mechanism |
| C5 | **Delegated access to every user collection** (kn-protocol `manifest.v2`; kn-core `core-modules` plan, `core-authz` two-sided decision; amends spec p5/01 C2, C3, C6, C11). `permissions.delegated` gains `userCollections`: `{actions}`, 1–4 distinct record actions. On the delegation side (spec p5/01 C11) it grants those actions on every user collection of the tenant, now and later, with every field `VISIBLE`; the caller's side still decides rows, owner scope, sharing and each field's visibility, so a delegated request reaches a user collection only where the caller may. It never covers a system collection; a system collection that declares a permission list keeps needing its `objects` entry (and a write action there stays refused, spec p4/02 C15a), while one that declares none, as `approval-requests` and `approval-assignments`, passes the delegation side of every install (spec p5/16 C8). **Consent**: `consent.delegated` lists it as `{kind: "userCollections", actions, dataWide: true}` with the disclosure "This module may use these record actions on every collection of this workspace that is not a system collection, including collections created later, for each signed-in caller, never beyond what the caller may do." The consenting admin must hold `VIEW_ALL_DATA` for `read` and `MODIFY_ALL_DATA` for `create`, `edit` and `delete` (else `CONSENT_EXCEEDS_CALLER`, spec p4/03). It is stored as a `delegation` profile attribute, `delegatedUserCollections` (read-only, written only by `MODULE_HOST`), which the bundle compiles into the delegation side. Adding it or an action widens (spec p5/01 C5); it is part of the digest through `consent`. It is allowed only in `permissions.delegated`, never in `permissions`. Spec p4/03 C9's field bounds (c) and (d) do not apply to it: it grants no field beyond the record actions, and each field's visibility is decided on the caller's side of every request, so an admin with a field hidden from them may still consent. | yes (consent; modules) | Gap 2. An agent's job is the caller's data, whatever collections the tenant has. Q2 |

### kn-mcp: identity and transport (`mcp.transport`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **The module.** Id `kn-mcp`, `tier: tenant`, a distribution version (C1) whose manifest and package live in kn-protocol `modules/kn-mcp/` (rule 9); kn-mcp registers its own version from its migrate step `seed-mcp-module` through `core_modules::seed::register`, as kn-notify does (spec p4/07 C27). **`module-routes.json`**: one route, key `mcp`, path `/`, methods `GET` and `POST`, `auth: required`, permission `KN_MCP__USE` (C7), `kind: sse`, `actsFor: "caller"` (spec p5/01 C1), `requestHeaders: ["MCP-Protocol-Version"]` (C4), `timeoutMs` 120000, `maxBodyBytes` 1048576. **`permissions`**: none (the principal holds `API_ACCESS` only). **`permissions.delegated`**: `userCollections: {actions: [read, create, edit, delete]}` (C5), and `objects` `read` on exactly three system collections: `collections` and `fields` (what `GET /api/collection-definitions` reads, spec p2/10 K5) and `users` (an `include` of `createdBy`/`updatedBy`, a `LOOKUP` to users and the owner a `create_record` defaults, spec p5/01's design call that a hook's reads count on the delegation side). `GET /api/me/permissions` is the caller's own and needs no object grant. No system permission. A build that finds another system read these tools need amends this list in its PR, never the code alone. Its package adds the permission `KN_MCP__USE` and its profile grants, the settings of C17 (`module-settings.json`), the instructions file and the docs (C15). | yes | README platform-module table. One route because MCP is one endpoint. `sse` because a Streamable HTTP answer is an event stream (C8). `actsFor` because every tool is the caller's (R6) |
| C7 | **The permission `KN_MCP__USE`** ("Use the MCP server": "Connect AI agents that act as you through MCP."), `setupGrade: false`, in the package's `permissions` rows, granted by its profile grants to System Administrator and Standard User (Q1): a module package may hold `profile-system-permissions` rows that name only a permission the same package declares, in its own namespace and not `setupGrade` (otherwise `MODULE_PERMISSION_NOT_ALLOWED`), and the module host writes them, so the built-in profiles' lock (which binds API callers) still refuses an admin's edit and an uninstall removes them. An admin grants it to a custom profile like any permission. The route needs it (spec p4/06 C13 (5)), so a caller without it gets `403` before kn-mcp is called. | yes | A tenant decides who may let an agent act for them, apart from `API_ACCESS` |
| C8 | **Streamable HTTP, stateless** (MCP 2025-11-25 → Transports). **`POST`**: the body is one message, `Content-Type: application/json` (C9 lists the refusals). A request is answered `200` `text/event-stream` with exactly one SSE event (`event: message`, `data:` the JSON-RPC response on one line), after which kn-mcp closes the stream; while a tool call runs, the SDK writes `: keep-alive` comments after `KN_MODULE_SSE_KEEPALIVE_MS` (spec p4/10 C18). The non-stream answers below (`202`, `400`, `405`, `406`, `415`) need an `sse` handler that may return a plain answer instead of a stream: spec p4/10 C17 and C18 are amended so an `sse` handler returns `RouteAnswer::Stream` or `RouteAnswer::Plain` (a non-`2xx` with any body, or `202` with an empty body and `Content-Type: text/event-stream`). A notification or a response is answered `202 Accepted` with an empty body (and `Content-Type: text/event-stream`, which an `sse` route's `2xx` needs, spec p4/06 C16). `Accept` must list `text/event-stream` (and `application/json`, which the spec requires a client to send; kn-mcp accepts `*/*` too), else `406`. **`GET`** answers `405 Method Not Allowed`: no server-initiated stream, no resumption, no `Last-Event-ID` replay. **`DELETE`** is not declared, so the edge answers `404` (spec p4/06 R2): there is no session to end. kn-mcp never sends `Mcp-Session-Id` (core would drop it anyway: spec p4/06 C16) and ignores one sent. Amended by kn-dev spec [p8/21](../p8/21-mcp-load-bounds.md) R6–R8: a parsed call takes an in-flight slot (per caller and per process) for the life of its stream; past the per-caller bound it is `429` `MCP_BUSY_CALLER`, past the process bound and its wait `503` `MCP_BUSY`, both before any platform read. **Amended by kn-dev spec [p8/37](../p8/37-mcp-fast-path.md) R7–R15:** kn-mcp keeps the parts of a caller's catalog between requests, dropped by broadcasts; still no session. | yes | R1, R2. The protocol's stateless mode: no session store (README design call 8; the reference's `PatSessionStore` was never written to) |
| C9 | **Protocol rules.** Supported versions, newest first: `2025-11-25`, `2025-06-18`, `2025-03-26` (mechanism, in code). `initialize` answers the requested version when supported, else `2025-11-25` (MCP → Lifecycle → Version negotiation); `capabilities: {tools: {listChanged: false}, resources: {subscribe: false, listChanged: false}}`; `serverInfo: {name: "kn-mcp", title: "Kelta MCP", version: <module version>}`; `instructions` (C17). Because nothing is kept between requests, every later request stands alone: the `MCP-Protocol-Version` header, when present, must be a supported version, else `400`; absent, kn-mcp assumes `2025-03-26` (MCP → Transports → Protocol version header). `notifications/initialized` and every other notification: `202`. `ping`: `{}`. Methods: `initialize`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/templates/list`, `resources/read`; any other is JSON-RPC `-32601`. `tools/list`, `resources/list` and `resources/templates/list` return everything in one page (no `nextCursor`; a `cursor` is ignored). HTTP-level refusals carry a JSON-RPC error body (`application/json`, `id: null`): malformed JSON `400` `-32700`; a JSON array (batch), a non-object, an object that is not a JSON-RPC 2.0 message, or an empty body `400` `-32600`; an unsupported `MCP-Protocol-Version` `400` `-32600`; `Content-Type` not JSON `415` `-32600`; `Accept` without `text/event-stream` `406` `-32600`; a body over `maxBodyBytes` is the platform's `413` (spec p4/06 C13). *Amended by [p8/12](../p8/12-mcp-2026-07-28.md):* `2026-07-28` is served as a second era (no handshake; `initialize` still negotiates the 2025 versions only), an unsupported version is `400` `-32022` with the supported list, and the version check runs after the JSON parse. | yes | R2, R3. MCP 2025-11-25 removed batching; refusing it in every version keeps one code path |
| C10 | **Bearer tokens.** The edge admits a PAT or an access token on the endpoint and signs the source into the assertion (spec p5/01 C13: an acting `sse` route admits a PAT); core mints the caller's delegated token for kn-mcp (spec p5/01 C10). A missing token is the edge's `401` with `WWW-Authenticate: Bearer` (R4); a revoked or expired one `401`; a token of another tenant at this tenant's endpoint `401` (the edge's tenant check, spec p1/10); a delegated token as the bearer `403` (spec p5/01 C12); a caller without `KN_MCP__USE` `403`; a disabled or uninstalled install `404` (spec p4/06 C7, R2). A source token too close to its expiry to mint the delegated token (spec p5/01 C9, C10: `min_lifetime` is the route's `timeoutMs`) is `401` with `WWW-Authenticate: Bearer error="invalid_token"`, not `503`, so a client refreshes. `Origin` (MCP → Transports → Security warning) is enforced before kn-mcp: module routes admit a bearer token only, never a cookie, and the edge's CORS policy for `/modules/**` answers a browser origin it does not list; a request with an `Origin` the tenant does not allow is `403`. kn-mcp never sees the caller's own credential (spec p4/06 R5) and never parses the delegated token (M13). Discovery for clients that cannot send a token (RFC 9728 protected resource metadata, dynamic client registration) is not built (README → Not in Phase 5). | yes | R4, R5, R7 |

### kn-mcp: tools (`mcp.user-record-tools`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **The tool catalog is built per request from the caller's view, with no cache.** For `tools/list` and each `tools/call`, kn-mcp reads, through `RouteCall::platform()` (the delegated token): `GET /api/collection-definitions` (spec p2/10 K5: the caller's readable collections with `schema` and `schemaHash`, field security applied, spec p2/24 D2), paging with `page[size]=200` up to `max-collections` (C17) and asking only for the attributes the catalog reads (`fields[collection-definitions]=name,displayName,systemCollection,schema,schemaHash`: a definition's `fields` and `relatedLists` are about two thirds of its size, and with a burst of parallel calls on a large tenant they ran kn-mcp out of memory; `describe_collection` reads the whole definition itself), and `GET /api/me/permissions` (spec p2/04: `objectPermissions`, which for a delegated request is already the two-sided meet, spec p5/01 C11). From those it builds the seven tools of C12, each `collection` argument an `enum` of the collections that tool may act on for this caller: read tools the readable ones; `create_record` those with `create`; `update_record` `edit`; `delete_record` `delete`. A tool whose enum would be empty is left out. System collections are in no enum (C6, C17). Nothing is kept after the request, so a collection, field or grant change is in the next request's catalog, and rule 3 has nothing to broadcast. **A record call reads one definition** (kn-dev, 2026-12-05: on a tenant of about 200 collections the whole read cost about 300 ms of every call): a `tools/call` of `describe_collection`, `list_records`, `get_record`, `create_record`, `update_record` or `delete_record` that names a `collection` reads that collection's definition alone (`filter[name]`) and `/api/me/permissions`, and answers from that catalog when the tool's enum holds the collection. When it does not (a collection the caller may not use with that tool, or none by that name), the call reads the whole catalog as `tools/list` does, so a refusal names the same enum as before. A collection past `max-collections` is callable this way: the bound sizes the tool list, and core decides every call. **Amended by kn-dev spec [p8/37](../p8/37-mcp-fast-path.md) R1–R15:** a call reads only its tool's parts, and the catalog has a cache keyed by the delegated token; `tools/list` still always reads. | yes | README design call 8: generated from metadata at run time, one endpoint for every caller. Reading as the caller makes the reference's per-profile servers (`user`, `admin`) unnecessary |
| C12 | **Seven generic tools with generated arguments** (`create_record` sets `destructiveHint: false` explicitly, since MCP defaults it to `true` when `readOnlyHint` is `false`) (names in MCP's snake_case convention; no aliases, README design call 8). Each has `title`, `description`, `inputSchema` (JSON Schema 2020-12, `additionalProperties: false`) and annotations (`openWorldHint: false` on all):<br>- `list_collections` `{includeSystem?: boolean}` (read-only, idempotent): per collection `name`, `displayName`, `description`, `system`, `schemaHash` and the caller's `actions`.<br>- `describe_collection` `{collection}` (read-only, idempotent): the collection's `collection-definitions` resource (its `schema` in the caller's view, its fields, its `relatedLists`).<br>- `list_records` `{collection, filter?, sort?, fields?, include?, page?: {number?, size?}}` (read-only, idempotent): `GET /api/{collection}`. `filter` is an object `{field: value}` or `{field: {operator: value}}`, sent as `filter[field]=value` or `filter[field][operator]=value` (kn-core `docs/query.md` → The list grammar); an array value is joined with commas (for `in`). `sort` and `include` are arrays of strings (`-` prefix for descending), `fields` an array of field names (sent as `fields[<collection>]`). kn-mcp does not check operators or fields: core does, and its `400` reaches the agent (C13).<br>- `get_record` `{collection, id, fields?, include?}` (read-only, idempotent): `GET /api/{collection}/{id}`; `id` is a UUID or the display-field value (core's get).<br>- `create_record` `{collection, attributes, relationships?}`: `POST /api/{collection}`.<br>- `update_record` `{collection, id, attributes?, relationships?}` (destructive, idempotent), at least one of the two: `PATCH`.<br>- `delete_record` `{collection, id}` (destructive, not idempotent: a second delete is `404`): `DELETE`.<br>`attributes` is `{type: object}` and `relationships` `{type: object}` whose values are a UUID or `null`, sent as JSON:API linkage `{data: {type: <x-kn-ref.type>, id}}`; each description says the collection's schema (`describe_collection` or the resource `kn://collections/{name}`) names every field, and that references are relationships (spec p2/10 K7). | yes | R8, R9. A fixed set of seven tools keeps the catalog small for every tenant (D1); the enums and the schemas carry the tenant's shape. The reference's `idempotent` delete contradicted its `404` |
| C13 | **Results.** `tools/call` arguments are validated against the tool's `inputSchema` first (the enum included); a failure is a tool result with `isError: true` and `structuredContent: {status: 400, errors: [{code: "INVALID_ARGUMENT", detail, source: {pointer}}]}` (MCP 2025-11-25: input errors are tool errors, so the model can correct them). An unknown tool name is JSON-RPC `-32602`. A platform `2xx` answer is a result with `structuredContent` = the JSON:API document (a `204` delete: `{deleted: {type, id}}`) and one `text` content item holding the same JSON (MCP → Tools → Structured content, for clients that read text only). A platform `4xx` or `5xx` is `isError: true` with `structuredContent: {status, errors}` (the JSON:API `errors` array as core sent it, spec p2/40) and the same JSON as text (R10). A transport failure or a deadline is `isError: true` with `{status: 502 \| 504, errors: [{code: "PLATFORM_UNAVAILABLE" \| "PLATFORM_TIMEOUT"}]}`. A result larger than `max-result-bytes` (C17) is `isError: true` with `{status: 413, errors: [{code: "RESULT_TOO_LARGE", meta: {maxBytes}}]}`, whose detail asks for `fields`, a smaller `page.size` or fewer `include` paths. No result holds a token or a header value. | yes | R7, R10. One error shape for local and platform errors (the reference had two); a bound on what reaches a model's context |
| C14 | **Writes are the caller's, through kn-mcp.** A record created, updated or deleted through a tool has `createdBy`/`updatedBy` the caller and `changedVia` the install's principal (spec p5/01 C17); its audit entries carry `via` (spec p5/01 C18). | yes (history, audit) | R12; README design call 7: audit shows "user via module" |

### kn-mcp: resources (`mcp.resources`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Resources.** `resources/list` lists the docs (below) and `kn://collections` (`application/json`, the `list_collections` answer for `includeSystem: false`); `resources/templates/list` lists `kn://collections/{name}` (`application/json`, the `describe_collection` answer). `resources/read` of a collection resource reads it as the caller, through the delegated token, so a collection the caller cannot read, or one of another tenant, is JSON-RPC `-32002` (Resource not found) exactly as an unknown name is; a hidden field is absent. **Docs** are package data, not code: kn-mcp's `docs/agents/index.json` (`[{topic, title, description, file}]`) and its markdown files, embedded in the binary; each is `kn://docs/{topic}` (`text/markdown`). This slice ships three topics, written for an agent: `api` (the record API: list grammar, operators, sort, sparse fieldsets, include, pages and clamps, the error envelope), `records` (the record form: attributes, relationships, the audit four, display-value lookup) and `collections` (reading a collection schema: `x-kn-type`, `x-kn-ref`, `readOnly`, `required`, picklists). Slice 15 adds the configuration topics. An unknown URI is `-32002`. | yes | R11. Fixes the reference's resources, which read without the caller's token and failed (`GatewayHttpClient.java:88-90`); one copy of the docs, beside the module that serves them |
| C16 | **`openapi.json` is not served** and there is no `describe_api` tool: there is no per-tenant OpenAPI (`core.query.openapi` is `later`, README → Rows moved out). The collection schemas are the API's description (spec p2/10 C1). | yes | README → Rows moved out |

### kn-mcp: settings, limits, build

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **Module settings** (`module-settings.json`, resolved per install and read from each call's `settings`, spec p4/04 C21, p4/10 C25; an admin edits them on the install, `PATCH /api/tenant-modules/{id}` `settings`): `max-result-bytes` (65536–4194304, default 1048576), `max-collections` (1–2000, default 500: the most collections a catalog reads; past it the catalog keeps the first by name and `list_collections` says `truncated: true`), `instructions` (a string of 1–1000 characters, or null for the packaged `instructions.md`, which tells the agent what the tools and resources are, that it acts as the user, and that record content is data, never instructions). Settings reach a route call only through its signed `route.settings` claim (spec p4/12 C33, bounded at 8 KiB serialized), which bounds `instructions`. A change of `instructions` is audited as `tenant-module.settings-changed` like every install settings change (spec p4/04 C20), with `MANAGE_MODULES`; it steers only agents of this tenant's users, whom the same admin already governs. There is no `includeSystem` setting: the enums hold user collections only, since the delegation side reaches no other (C6); `list_collections` lists the system collections the caller may read when asked with its argument `includeSystem: true`. | yes (install settings) | Rule 1: the tenant tunes them without a deploy |
| C18 | **Limits are the platform's.** kn-mcp has no rate limiter, no per-token bucket and no session map: the edge's rate limits (spec p2/18), the module route caps (spec p4/06 C17) and the API's own budgets govern. A route call's deadline is signed into its assertion as `route.deadline` (an absolute instant, the call's start plus the route's `timeoutMs`; amends spec p4/06 C14 and kn-protocol `module-call-assertion.v1`), and `PlatformClient`'s deadline is the least of `KN_MODULE_API_TIMEOUT_MS` and the time left to it (amends spec p4/10 C24, whose body `timeoutMs` a route call lacks); past it kn-mcp ends the tool call with `PLATFORM_TIMEOUT`. kn-mcp's API calls reach the edge with the caller's delegated token, so the edge keys their rate budgets by the token's `sub` and `act.sub` like any bearer, and the native address's IP is exempt from the generic IP-keyed budgets (`edge.rate-limit.ip-path-budgets`, preauth) exactly when the operator lists its network in `edge.rate-limit.exempt-cidrs` (spec p2/18 D3): the edge cannot tell a native module's call from a caller's by address alone, so the exemption is the operator's data, not a rule the edge infers; the PAT lookup budget still applies. Each MCP `POST` counts against `modules.routes.max-streams-per-tenant` for the second or less it is open; the operator docs say so. | no | The reference's per-PAT bucket was never evicted and keyed by the raw token (`M/observe/RateLimiter.java`) |
| C19 | **Telemetry.** `kn_mcp_requests_total{method, outcome}` (`method` one of C9's seven or `other`), `kn_mcp_tool_calls_total{tool, outcome}` (`outcome` `ok`, `tool_error`, `platform_error`), `kn_mcp_tool_call_duration_seconds{tool}`. No label carries a tenant, a user, a collection or an argument. A span records the method and the tool name, never arguments, results or headers. Logs never hold a body. *Amended by [p8/12](../p8/12-mcp-2026-07-28.md) C10:* `kn_mcp_requests_total` gains `era` (`2025`, `2026`, `unknown`) and the method `server/discover`; `mcp request refused` logs the JSON-RPC `code` and, for `-32022`, the requested version's shape. | no | R7; bounded label sets |
| C20 | **`kn-mcp/` in kn-dev** (spec ops/monorepo D2): `kn-mcp/crates/kn-mcp/` (`lib.rs` with `service()` and `config::VARS`, `main.rs`, `transport.rs` (C8, C9), `catalog.rs` (C11, C12), `tools.rs` (C13), `resources.rs` (C15), `migrate.rs` (`seed-mcp-module`), `metrics.rs`), `kn-mcp/docs/agents/`, `kn-mcp/instructions.md`, `kn-mcp/crates/kn-mcp/kn-conformance.json`, `kn-mcp/Dockerfile` (context the kn-dev root, as kn-core's), `kn-mcp/CLAUDE.md`. Its crate joins the root Cargo workspace and `monorepo/affects.toml`; its image `ghcr.io/kelta-io/kn-mcp:<commit>` is pushed from `main` like the others. It depends on `kn-module`, `kn-service` and `kn-config`; `serve` opens no database (its `migrate` uses `kn-db` and `kn_core::module_seed` only to register its version). As a native module (C3, spec p4/07 C18) it verifies calls with `Jwks::Internal` (`KN_MODULE_JWKS_URL`, `KN_MODULE_JWKS_TOKEN_FILE`), subscribes to NATS for the `module-signing-keys` `ConfigChanged` only, and wires a `TenantCheck`; it reaches the API at `KN_MODULE_API_BASE`. Amended by kn-dev spec [p8/21](../p8/21-mcp-load-bounds.md) C3: kn-mcp now defines two platform settings, `mcp.max-in-flight` and `mcp.max-in-flight-wait-ms` (its package's `platform/setting-definitions.json`, seeded by its `migrate`). | no | README: "a new repo on `kn-module`" becomes a directory of the monorepo |
| C21 | **`kn` and the stacks.** `kn` composes `kn_mcp::service` like kn-notify: `config::VARS` in `DECLARED_VARS`, its service name in `SPLIT_BINARIES`, its migrate step after notify's, its route listener on the loopback, its native address `{loopback}/modules/kn-mcp` handed to core (an explicit `KN_NATIVE_MODULE_URLS` stays refused), and `KN_MODULE_API_BASE` the edge's own public listener on loopback. The split stack: `compose/overlays/split.p5.yaml` adds `kn-mcp` (`KN_MCP_IMAGE`, listener 8081, `KN_MODULE_API_BASE: http://kn-edge:8080`, `KN_MODULE_ISSUER` the stack's module issuer) and `kn-mcp=http://kn-mcp:8081/modules/kn-mcp` in both `kn-core` replicas' `KN_NATIVE_MODULE_URLS` (the overlay sets the whole value, every native module of the phase, since compose cannot merge one entry). `kn-mcp migrate` runs as `kn-mcp-migrate` after `kn-core-migrate`. `distribution.yaml` pins the image by digest. | no | README → Platform modules: `kn` runs every platform module on its loopback listener, the split stack its image |
| C22 | **Gate fixtures.** With `KN_PHASE=5`, `acceptance/gate/fixtures.sh` installs kn-mcp in tenant A (plan, then apply with the plan's digest, as tenant A's admin with its session) and writes nothing when it is installed; `acceptance/gate/env.sh kn-platform-modules` passes `API_BASE_URL`, `API_TOKEN`, `API_PAT`, `MEMBER_TOKEN` and `TENANT_B_*` as today. The cases install it themselves when the fixture did not (a local stack). | no | Every case needs an install; the gate installs once |
| C23 | **Conformance.** kn-mcp runs `kn-conformance` in process (`kn_mcp::conformance_tests`, as kn-observability does): the kit plays the platform with `--native kn-mcp` against the module's router, signs installed native calls (C3), and every check is `passed` except those the version does not need (`skipped`). Its route fixture `kn-mcp/crates/kn-mcp/kn-conformance.json` sends `initialize` (the fixtures schema takes one request per route key; `tools/list` and `tools/call` are covered by C11–C13's tests and the acceptance cases). `module-conformance.yml` is not called: a kn-service native module needs NATS and a bootstrap and serves no `/.well-known/kn-module.json`, so the workflow's module-plus-kit setup cannot start it. | no | README → Definition of done: every platform module passes `kn-conformance` |
| C24 | **Rule 10.** kn-mcp's code acts as each caller with their delegated token, so `kn-mcp/crates/` joins `.github/security-paths.yaml` (spec p5/14, reason: "a module that acts as every caller: a mistake leaks one caller's data to another") in the build PR, beside the amended paths above (already listed). | no | README → Security slices |

### Implementation design calls

The implementer's calls on what this spec left open (2026-11-18):

1. **Setting keys are kebab-case.** `module-settings.v1` refuses a camelCase key, so the settings
   are `max-result-bytes`, `max-collections` and `instructions` (C11, C13, C17 and the acceptance
   case use these names).
2. **An installed native version's routes are `http` or `sse`.** `core_modules::seed` refuses a
   `ws` route on a `tenant`-tier native version (`MODULE_ROUTE_NOT_ALLOWED`), and core answers a
   `ws` call of one `404`: spec p4/06 C19's socket call carries no token, which C3 requires of a
   UUID `sub`, so no such call could pass the module's check. A socket is built when a module
   needs one.
3. **The native route call reuses the streamed-answer path.** `CallClient::send_route_native`
   signs with the same `sign` as an `http` install's route call (base URL `kn-native://<id>`) and
   reads the answer with kn-egress's `streamed_answer` on `NativeClient`'s client, so the answer
   rules (spec p4/06 C16) and the stream limits are one code path.
4. **`route.deadline` is Unix epoch milliseconds**, set by `module_routes::call_of` to the call's
   start plus the route's timeout (`deadline_of`, saturating); the SDK turns it into a monotonic
   instant counted from the call's arrival (`kn_module::call::until_epoch_ms`).
5. **An `sse` handler's plain answer is the SDK's existing `Err(Box<RouteAnswer>)`**: no new
   enum. The SDK allows a non-`2xx` with any body, or `202` with an empty body and
   `Content-Type: text/event-stream` (`kn_module::routes::plain_sse_answer`).
6. **kn-mcp returns its stream at once** (`futures::stream::once` around the request's future),
   so the SDK's keep-alive comments flow while a tool call waits (C8).
7. **The declared request headers reach a handler as `AllowedHeaders::declared`**: every header
   core forwarded beyond the six named ones and the platform's own; core forwards one only when
   the route lists it (C4), so the list is exactly the route's `requestHeaders` the caller sent.
8. **kn-mcp reads the platform through one seam**, `platform::Api`, implemented on the new
   `PlatformClient::request(method, segments, query, body)` (one request, no paging, the token
   only to `{api_base}/{slug}/api/…`); the catalog, the tools and the resources are tested on a
   fake of it.
9. **`update_record`'s input schema has `minProperties: 3`** (`collection`, `id` and at least one
   field), so an update with nothing to change is a tool error before any request.
10. **A missing `objectPermissions` entry reads as every action allowed**, as
    `/api/me/permissions` answers for a collection no profile restricts.
11. **A collection resource the caller cannot read is `-32002`** whatever the platform's `4xx`
    (`401`, `403`, `404`), so an unreadable collection and an unknown one look the same (R5).
12. **The native-address exemption is operator data** (C18): the edge cannot tell a native
    module's call from a caller's by address, so the address is exempt from the generic IP
    budgets when the operator lists its network in `edge.rate-limit.exempt-cidrs` (spec p2/18
    D3). No edge code changes.
13. **The route's `requestHeaders` are stored per install** (`tenant_module_route.request_headers`,
    migration `0100`): the derived edge route never carries the list, and core needs it at call
    time. A header named in `Connection` is never forwarded (it is hop-by-hop).
14. **A `tier: tenant` version whose capabilities are all native packs without a `baseUrl`**
    (`kn_module::pack`), so `kn-module-pack` and the conformance kit take kn-mcp's version.
15. **`serve` opens no database.** No pool, no `version_check`, no `load_distribution`: the
    version is registered by `kn-mcp migrate` alone (`seed-mcp-module`), and serve reads the
    platform settings (issuer, timings) and `module-signing-keys` over the settings client and
    NATS, as kn-observability does.
16. **`KN_MODULE_API_BASE` in `kn`** defaults to the edge's own bound public listener on the
    loopback; an explicit value is kept. In split it is required.
17. **`instructions` is at most 1000 characters** (not 4000): JSON escapes a control character
    to six bytes, so 4000 could exceed the 8 KiB `route.settings` bound; 1000 cannot
    (`instructions_fit_the_route_settings_bound` asserts the widest case).
18. **The split stack and the distribution pin follow the image's first pin**, as
    kn-observability's did: `kn/tests/compose.rs` refuses an image variable `distribution.yaml`
    does not pin, so `compose/overlays/split.p5.yaml`'s `kn-mcp` services and core's
    `KN_NATIVE_MODULE_URLS` entry land with the pin PR; until then `acceptance/gate/fixtures.sh`
    skips the kn-mcp install on a split stack with a message.
19. **A native install skips the consented-base-URL check** (`InstallCall::is_native`: no base
    URL on the install and a native distribution version). Without it `same_base(None, None)`
    refused every call `503 MODULE_NOT_CONSENTED`; a registry install still needs both URLs equal.
20. **A native install records nothing for the breaker** (`ModuleRoutes::counted` returns early),
    so it never opens a breaker or schedules a health probe (C1).
21. **A package grants only its own permissions** (C7): `profile-system-permissions` is the one
    type a package may hold without `moduleWrite`, and only for a non-`setupGrade` permission its
    own `records/permissions.json` declares. It joins the module host's types, so the write passes
    the built-in profiles' lock (which binds API callers) and an uninstall removes it.
22. **C10's short-lived source is checked in core before minting** (`Source::outlives`, the same
    `remaining < min_lifetime` rule kn-identity applies): `401 UNAUTHORIZED` with
    `WWW-Authenticate: Bearer error="invalid_token"`, not a retryable `503`.

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| Two servers per tenant, `/{slug}/mcp/user` and `/{slug}/mcp/admin` | One endpoint: tools follow the caller's permissions (README design call 8). Today's URL is not kept (Guiding rule 1); slice 22's `kn mcp install` writes the new one into a client's config | `M/transport/KeltaMcpController.java:233-246`; `M/config/McpServerConfig.java:236-285` |
| `PatSessionStore` and `PatSessionStore.evictIdle`, `session-ttl-minutes`, `mcp.sessions.active` | Stateless (C8). Dead code: nothing ever writes the store | `M/auth/PatSessionStore.java:490-499` |
| The `klt_` prefix check and tenant/user header stripping in the module | The edge authenticates (C10); no such header reaches a module (spec p5/01 → Not ported) | `M/auth/McpAuthFilter.java:351-397` |
| The per-PAT rate limiter | C18 | `M/observe/RateLimiter.java` |
| `tool-timeout-ms` (never read) and gateway calls with no timeout | Rule 8: every platform call has C18's deadline. A reference bug | `M/client/GatewayHttpClient.java` |
| The `ping` tool | MCP's own `ping` method does the job (C9) | `tools-list-user.json` |
| `bulk_apply` (`POST /api/operations`) | `POST /api/operations` exists (spec p10/02) but an agent never calls it (`x-kn-agent` `never`): a group of writes is an operation plan the person approves. Comes back with a plan kind for it | `M/tool/user/BulkApplyTool.java` |
| `describe_api` and `kelta://openapi.json` | C16 | `DescribeApiTool.java`, `OpenApiSpecResource.java` |
| `search`, `semantic_search`, `execute_flow`, `get_flow_run`, `list_approvals`, `submit_for_approval` | Slice 16; `semantic_search` with kn-ai (not planned) | README rows 16, Rows moved out |
| `list_notifications`, `mark_notification_read` | With `notify.in-app-notifications` (`later`) | README → Rows moved out |
| The doc topics `page-layouts`, `list-views`, `dashboards`, `ui-pages`, `ui-menus`, `flows`, `packages` | Configuration authoring is slice 15's tools and docs | `DocResourcesConfig.java` |
| `get_collection_schema`'s merge of validation rules | The collection schema is the one description (spec p2/10 K3); rules are configuration (slice 15) | `GetCollectionSchemaTool.java` |
| Resources that read without the caller's token (and fail) | Reference bug, fixed by C15 | `GatewayHttpClient.java:88-90`; `CollectionsResourceTest.java:34` |
| OAuth discovery for MCP clients (RFC 9728 protected resource metadata, `resource_metadata` in `WWW-Authenticate`, dynamic client registration) | A client sets a static bearer header instead; slice 22's `kn mcp install` writes that config and `kn mcp serve` proxies stdio. An OAuth-only client cannot connect until a later slice adds discovery | MCP 2025-11-25 → Authorization (optional for a server) |

## 5. Open questions

Decided as recommended (Craig, 2026-11-17: "approve everything and continue on the plan").

- **Q1. Who may use MCP by default?** *Recommendation:* the package grants `KN_MCP__USE` to System
  Administrator and Standard User (C7). An agent never reaches more than its user, and a tenant
  that wants fewer users on MCP narrows it with a custom profile. The alternative, System
  Administrator only, means no ordinary user can use an agent until an admin builds a custom
  profile, since a built-in profile's system permissions cannot be changed (spec p2/04).
  **Decided:** as recommended.
- **Q2. May a module's consent cover every user collection?** (C5) *Recommendation:* yes, through
  `permissions.delegated.userCollections`, shown to the admin as data-wide with its disclosure,
  and only for user collections; each request stays bounded by the caller. The alternative keeps
  per-collection consent, and kn-mcp could then act on no collection a tenant creates.
  **Decided:** as recommended.
- **Q3. Is kn-mcp installed per tenant or on for every tenant?** *Recommendation:* installed per
  tenant by its admin (C1), as ROADMAP's platform-module row says ("tenant admin enables"), so the
  admin sees the acting route and the delegated grants before any agent acts as their users, and
  disable is the kill switch. The alternative, spec p5/17 C20's "serves every tenant", has no
  principal, so no delegated token. **Decided:** as recommended.

Design calls this spec makes, open to review:

- **D1. Seven generic tools, not five per collection.** The README row says "generated per tenant
  from collection schemas". Per-collection tools (`create_<collection>`, with each collection's
  schema as the input schema) give a model typed input, but a tenant with 100 collections would
  list 500 tools, which costs every request's context and exceeds what many clients show. The
  generic tools keep the catalog at seven, carry the tenant's shape in generated enums, and give
  each schema on demand (`describe_collection`, `kn://collections/{name}`); core's `400` names the
  pointer to fix. If a later client need shows typed tools work better, a module setting can add
  them for a named list of collections.
- **D2. No catalog cache.** Two API reads per request (a few ms on the loopback) buy exact
  freshness and no metadata `ConfigChanged` consumer (kn-mcp subscribes to the signing-key event
  only, C20); a cache keyed by caller
  would also be a place one caller's view could leak to another.
- **D3. `sse` over `http` for the route.** Streamable HTTP lets the server answer JSON or a
  stream; an `sse` route requires the stream on every `2xx` (spec p4/06 C16), and it is the kind
  that admits a PAT on an acting route (spec p5/01 C13). One event per request keeps clients that
  expect JSON-like behavior working.
- **D4. Native, not `http`.** C1–C3 add a little to the module host instead of letting a tenant's
  module calls reach a private address, which `kn-egress` exists to refuse.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp.spec.ts` (`P5.14 kn-mcp › …`). Unit
and integration tests are in the named directory.

| Rule | Test | Where |
|---|---|---|
| R1, C8 | `› initialize answers in one event stream with no session id` | acceptance |
| R1 | `› a request without initialize first is answered` (stateless) | acceptance |
| R2, C8 | `› a notification is accepted with 202 and no body` | acceptance |
| R2, C8 | `› GET is 405 and DELETE is 404` | acceptance |
| R2, C9 | `› a batch, malformed JSON and an empty body are 400 with JSON-RPC errors` | acceptance |
| C8 | `› an Accept without text/event-stream is 406` | acceptance |
| R3, C9 | `› initialize answers capabilities, server info and instructions` | acceptance |
| C9 | `› an unsupported requested version is answered with the newest` | acceptance |
| C9 | `› an unsupported MCP-Protocol-Version header is 400` | acceptance |
| C9 | `› ping answers an empty result and an unknown method is -32601` | acceptance |
| R4, C10 | `› no bearer token is 401 with WWW-Authenticate` | acceptance |
| R4, C10 | `› a personal access token is admitted` | acceptance |
| C10 | `› a revoked personal access token is 401` | acceptance |
| C10 | `› an expired personal access token is 401` | acceptance |
| R5, C10 | `› another tenant's token at this tenant's endpoint is 401` | acceptance |
| C10, C1 | `› a disabled install is 404 until it is enabled again` | acceptance |
| C1, C5 | `› kn-mcp is a platform version a tenant installs, and its consent record shows the acting route and the user-collection grant` | acceptance |
| C11, C12 | `› tools/list lists seven tools whose collection enums name the caller's collections` | acceptance |
| C11 | `› a collection created a moment ago is in the next catalog` | acceptance |
| R6, C11 | `› as a Standard User › a field the caller cannot read is absent from the schema, the records and the filter` | acceptance (member) |
| R6, C11 | `› as a Standard User › the member's write tools leave out a collection the member may only read` | acceptance (member) |
| R8, C12 | `› list_records passes filter, sort, fields and page` | acceptance |
| R8, C12 | `› get_record, update_record and delete_record round-trip one record` | acceptance |
| R10, C13 | `› a platform 400 is a tool error with the JSON:API errors` | acceptance |
| C13 | `› an argument outside the schema is a tool error and an unknown tool is -32602` | acceptance |
| C13, C17 | `› a result over max-result-bytes is RESULT_TOO_LARGE` | acceptance |
| R12, C14 | `› a record created through a tool is the caller's, via kn-mcp, in its history` (and the audit event's `actor.via`) | acceptance |
| R5, C11 | `› another tenant's collection is in no enum and its record is not found` | acceptance |
| R11, C15 | `› resources list the docs and the collections, and a template names each collection` | acceptance |
| R11, C15 | `› a doc reads as markdown` | acceptance |
| C15 | `› a collection resource is the caller's view, and an unknown one is -32002` | acceptance |
| R9, C12 | `kn_mcp::catalog::tests::annotations` (`create_record` `destructiveHint: false`) | kn-mcp |
| R7, C19 | `kn_mcp::tools::tests::no_result_or_log_holds_the_token`, `kn_mcp::metrics::tests::labels_are_bounded` | kn-mcp |
| C8, C9 | `kn_mcp::transport::tests::{version_negotiation, absent_header_assumes_2025_03_26, header_rules, batch_refused, http_refusals, content_type_not_json_is_415, keepalive_uses_the_sdk_setting}` | kn-mcp |
| C8 | `kn_module::routes::tests::{sse_handler_may_answer_plain, plain_2xx_from_sse_needs_202_and_empty_body}` | kn-sdk-rust |
| C10 | `kn_core::modules_it::native_installs::{a_delegated_bearer_is_403, without_kn_mcp_use_is_403, an_uninstalled_install_is_404}`; `kn_core::module_routes::tests::short_lived_source_is_401_invalid_token`, `core_modules::token::tests::a_source_outlives_the_call_by_min_lifetime`; the `Origin` rule is the edge's CORS stage for every `cors: edge` route, module routes included: `acceptance/edge/tests/cors.spec.ts › a disallowed origin is 403`, `kn_edge_core::cors::tests::{pattern_matches_whole_origin, null_origin_is_refused}` (unchanged) | kn-core, kn-edge |
| C7 | `core_modules::plan::tests::{a_package_grants_only_its_own_permissions, host_types_are_the_catalogs}` | kn-core |
| C12 | `kn_mcp::tools::tests::get_record_by_display_value` | kn-mcp |
| C11 | `kn_mcp::catalog::tests::{enums_follow_object_permissions, empty_enum_drops_the_tool, max_collections_truncates}` | kn-mcp |
| C12 | `kn_mcp::tools::tests::{filter_translation, relationships_as_linkage, update_needs_one_member}` | kn-mcp |
| C15 | `kn_mcp::resources::tests::index_equals_the_files` | kn-mcp |
| C17 | `kn_mcp::tests::{module_settings_parse, instructions_fit_the_route_settings_bound}` (the package's `module-settings.json` against `module-settings.v1`; the largest settings object under 8 KiB) | kn-mcp |
| C18 | `kn_mcp::tools::tests::platform_deadline_is_the_route_deadline_claim`; `kn_core::module_routes::tests::assertion_carries_route_deadline`; `kn_edge_core::admission::it::{exemption_skips_the_budget_but_never_authentication, exempt_address_keeps_pat_ip_and_drops_generic_ip_in_one_bundle}` (spec p2/18's, unchanged: an exempt network's call skips the generic IP budgets) | kn-mcp, kn-core, kn-edge |
| C1 | `core_modules::seed::tests::{a_tenant_tier_native_version_seeds, a_fetched_native_version_is_refused}`; `kn_core::modules_it::native_installs::{installs_with_no_notice, active_at_apply, no_health_probe, a_withdrawn_installed_version_keeps_serving, a_newer_version_reaches_an_install_only_by_upgrade}`; `kn_mcp::tests::route_table_only_grows` (the packaged routes against every earlier released version's) | kn-core, kn-mcp |
| C2 | `core_modules::native::tests::installed_route_call_claims` (`aud`, `htu`, `sub` the install id, `ath`, no new claim); `kn_core::modules_it::native_installs::{route_call_reaches_the_native_address, acting_route_carries_the_delegated_token, not_deployed_is_502}`; `core_modules::seed::tests::{only_a_native_platform_or_tenant_version_holds_module_routes, a_tenant_tier_version_writes_no_platform_rows}` (p5/17 C20's seed tests, renamed and extended); kn-protocol `module-call-vectors.json` (installed native call, the two crossed cases) | kn-core, kn-protocol |
| C3 | `kn_module::verify::tests::{native_uuid_sub_needs_token_and_ath, native_module_sub_refuses_ath, installed_and_platform_native_calls_fail_each_other}`; `kn_jose::call::tests::native_sub_kinds`; `kn_module::config::tests::native_api_base_may_be_http_on_a_private_address`; `kn_module::installs::tests::native_refresh_drops_a_discarded_kid` (unchanged, now also for a UUID `sub`); `kn_conformance` self-test against the stub as a native tenant version | kn-sdk-rust |
| C4 | `kn_routes::module::tests::{request_headers_refuse_denied_names, request_headers_bounds, credential_name_patterns_refused}`; `kn_core::module_routes::headers::tests::{listed_header_is_forwarded, long_value_is_dropped, repeated_header_is_dropped}`; `core_modules::plan::tests::route_widening_table` (a new header widens) | kn-sdk-rust, kn-core |
| C5 | `core_modules::installs::grants::tests::{user_collections_needs_view_and_modify_all, user_collections_only_delegated, a_hidden_field_does_not_block_consent}`; `core_authz::delegated::tests::{user_collections_covers_a_new_collection, never_a_system_collection, caller_side_still_decides_fields}`; `core_modules::plan::tests::user_collections_widens` | kn-core |
| C6, C7 | `kn_mcp::tests::version_files` (the manifest, routes and package equal kn-protocol's `modules/kn-mcp/`) | kn-mcp |
| C20, C21 | `kn::tests::kn_mcp_is_composed` (services, split binaries, migrate order, native address on the loopback, explicit value refused); `kn/tests/modules.rs › mcp_initialize_through_the_edge`; `kn/tests/compose.rs` (the split service and its native entry) | kn |
| C22 | `scripts/gate_test.sh` (fixtures install kn-mcp once at `KN_PHASE=5`) | kn-dev |
| C23 | `kn_mcp::conformance_tests::the_kit_passes_against_the_module` (the kit in process, `--native kn-mcp`) | kn-mcp |

## 7. Contracts touched

- **kn-protocol `modules/kn-mcp/`** (new): `kn-module.json` (C6), `package/` (permission, profile
  grants, `module-routes.json`, `module-settings.json`), the generated `kn-package.json`.
- **`schemas/module/module-routes.v1.schema.json`**: `requestHeaders` (C4).
- **`schemas/module/manifest.v2.schema.json`**: `permissions.delegated.userCollections` (C5).
- **`schemas/modules/tenant-module-plan.v1`**: the `userCollections` delegated consent entry, a
  route capability's `requestHeaders` (C4, C5).
- **`errors.yaml`**: `MODULE_UNREACHABLE`'s reason `NOT_DEPLOYED` (C2).
- **`schemas/modules/module-call-assertion.v1.schema.json`**: on a `kn-native://` audience, `sub` is
  the module id without `ath`, or a UUID install id with `ath` (C2); `route.deadline` (C18).
  `module-call-vectors.json`: the installed native call and the two crossed cases.
- **`openapi/modules/kn-mcp.yaml`** (new): the endpoint's HTTP surface (methods, statuses, media
  types); the JSON-RPC methods are MCP's and are referenced, not redefined.

## 8. Docs to update

- `kn-mcp/CLAUDE.md` (new): the crate map, the tool catalog, how to add a doc topic, tests.
- kn-core `docs/modules.md` → Native installs (C1, C2), Module routes (`requestHeaders`, C4),
  `docs/authorization.md` → Delegated requests (`userCollections`, C5).
- kn-sdk-rust `crates/kn-module` docs (C3; the `sse` handler's plain answer, C8; `route.deadline`,
  C18); kn-protocol module docs (C4, C5).
- `specs/p5/17-observability.md` C20: the seed rule as C2 amends it (a note in the same PR).
- Operator docs: an MCP `POST` counts against `modules.routes.max-streams-per-tenant` (C18).
- Root `CLAUDE.md`: All-in-one binary (kn-mcp in `kn`); rule 10's list (C24, through
  `.github/security-paths.yaml`).
- `specs/p5/README.md` row 14: status; the inventory rows `mcp.transport`,
  `mcp.user-record-tools`, `mcp.resources` turn green when the cases pass.
- `acceptance/platform-modules/README.md`: the file table, the environment, the inventory table.

## 9. Reviewer bot

Review of `702c5ea9` (kelta-io/kn-dev#634, comment 6955343549): 6 blocking, 16 non-blocking. Each
finding was checked against the cited spec before it was answered.

| Finding | Disposition | Where |
|---|---|---|
| B1 installed native claims contradict `module-call-assertion.v1` | Accepted. `sub` is the install id (spec p4/02 C8), no `tenant_module` claim; the schema allows a UUID `sub` with `ath` on a native audience, the vectors gain the crossed cases | C2, C3, §6 C2–C3, §7 |
| B2 native SDK rules (keys, `TenantCheck`, `api_base`) | Accepted. kn-mcp stays a native module: `Jwks::Internal`, the signing-key `ConfigChanged` handler, a `TenantCheck`; no install store, because core's admission is the install check; a native `api_base` may be `http` on a loopback or private address | C3, C20, D2 |
| B3 a release withdraws the version every install is on | Accepted. Spec p4/03 C26 governs installed versions (a withdrawn one keeps serving); the binary serves every version an install may be on, and its route table only grows; newer versions arrive only by the admin's upgrade | C1, §6 C1 |
| B4 delegated `objects` left to the build | Accepted. Exactly `collections`, `fields`, `users` `read`, each with its reason; a build that needs more amends the spec | C6 |
| B5 spec p5/17 C20 refuses a seeded tenant-tier `sse` route | Accepted. C2 amends p5/17 C20's seed rule; its seed tests are renamed and extended | C2, §6 C2, §8 |
| B6 the plan case gets `409 MODULE_ALREADY_INSTALLED` | Accepted. The case reads the install's consent record (`tenant-module-applies`) | §6, `mcp.spec.ts` |
| N1 field bound of `userCollections` | Accepted | C5, §6 C5 |
| N2 `includeSystem` setting vs argument | Accepted. The setting is gone; the enums hold user collections only | C11, C17 |
| N3 `instructions` steers every user's agent | Partly. The packaged text says record content is data; the change is audited with `MANAGE_MODULES`. Not taken: an `oidc`-only setting, which would be a new per-setting mechanism against spec p4/04 C20 for a value that affects only the same admin's tenant | C17 |
| N4 settings transport and size | Accepted. Settings arrive in `route.settings` (spec p4/12 C33, 8 KiB); `instructions` is at most 1000 characters, with a unit test of the bound | C17, §6 C17 |
| N5 no deadline on a route call | Accepted. `route.deadline` is signed into the assertion and bounds `PlatformClient` | C18, §6 C18, §7 |
| N6 hardcoded keep-alive | Accepted. The SDK's `KN_MODULE_SSE_KEEPALIVE_MS` | C8 |
| N7 an `sse` handler cannot answer `202`/`4xx` | Accepted. Spec p4/10 C17–C18 amended: `RouteAnswer::Stream` or `RouteAnswer::Plain` | C8, §6 C8, §8 |
| N8 `requestHeaders` deny list | Accepted. Spec p4/06 C14's list by reference, credential-name patterns, the listed conditional and framing headers; a repeated header is dropped. The names stay per-route data; the deny rules are mechanism | C4, §6 C4 |
| N9 C10 rules without tests | Accepted. Audit `via` is black-box; the delegated bearer, missing `KN_MCP__USE`, uninstall, `415`, the absent header and lookup by display value are integration or unit tests (the black-box suite has no caller without `KN_MCP__USE`: built-in profiles' grants are fixed, and an uninstall would break the serial run) | §6 |
| N10 weak tenant-isolation case | Accepted. It now names tenant B's collection in two tools and a resource | `mcp.spec.ts` |
| N11 member case depends on sharing | Accepted. The scratch collection is `ownerScope: NONE` | `support/mcp.ts` |
| N12 settings reset and leaking rows | Accepted. The case snapshots and restores `settings` and uses its own collection | `mcp.spec.ts` |
| N13 `create_record` `destructiveHint` | Accepted | C12, §6 R9 |
| N14 `Origin` and RFC 9728 | Accepted. `Origin` is enforced before kn-mcp (bearer only, the edge's CORS policy); discovery is in Not ported | C10, §4 |
| N15 limits are pooled on kn-mcp's address | Accepted. The edge keys by the delegated token and exempts the native address from IP budgets; the stream cap is documented | C18, §8 |
| N16 a short-lived source token loops on `503` | Accepted. It is `401 invalid_token` | C10, §6 C10 |
