# P5.14 — kn-mcp: server, record and schema tools, resources

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-17: "approve everything and continue on the plan";
> drafted 2026-11-17). Q1–Q3 are decided as recommended under that approval (§5). Not built.
> Security review: this spec amends module-host security paths (kn-core `crates/core-modules/`,
> `crates/core-authz/`; kn-sdk-rust `crates/kn-routes/`, `crates/kn-module/`, `crates/kn-jose/`),
> so the reviewer bot reads it, and its findings and answers go in §9. Its code PRs touch those
> paths and never auto-merge (CLAUDE.md rule 10); C24 adds kn-mcp's own code to the security paths.
> **Repos (directories of the kn-dev monorepo, spec ops/monorepo):** `kn-mcp/` (new), kn-core,
> kn-sdk-rust, kn-protocol, `kn/`, compose files, `acceptance/platform-modules/` ·
> **Extractor session:** the p5/14 extractor session, 2026-11-17 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (checkout `~/GitHub/emf`; `kelta-mcp/` last
> changed at `be3a3e7fd`). Trust the code at that SHA over any doc. It shows the jobs, not the
> shapes: Java compatibility is dropped (Craig, 2026-11-02).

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
| C1 | **A distribution version may be `tier: tenant` with native capabilities** (amends spec p4/01 C7, C22; p4/07 C17, C27). The seed source (a seeder's `core_modules::seed::register`) accepts a `tenant`-tier manifest whose capabilities are all `runtime: native`; the fetch and operator sources still refuse `native` (`RUNTIME_NOT_ALLOWED`). Such a version is listed to every tenant by `GET /api/module-versions` (`source: platform`, `origin: distribution`), and a tenant admin plans and applies its install exactly as for a registry version (spec p4/03 C2–C9): consent, principal (spec p4/02), delegation profile (spec p5/01 C6), route rows (spec p4/06 C5, C7), enable, disable and uninstall. It has no `baseUrl`. Its install receives **no lifecycle notice** and is `active` at apply (spec p4/03 C21's no-`baseUrl` path); it gets no health probe and no breaker (spec p4/07 C17: a native module's availability is its process's readiness). | yes (module-versions list, installs) | Gap 1. The seed is the one source of `native` (spec p4/01 C7), so a tenant cannot point native calls anywhere; the install is what gives a principal, a delegation profile and a consent screen |
| C2 | **Routes of an installed native version** (amends spec p4/06 C2, C14; p4/07 C15). The fetch's "Routes need a base URL" becomes "routes need a base URL or a native address": a seeded `tenant`-tier native version may hold `module-routes.json`, checked by C1 of spec p4/06 and written per install (C5, C7 there) like any version's. Its route call goes to `{native address}/routes{rest}` (spec p4/07 C16), then `?` and the raw query; not through `kn-egress`, no redirect, `modules.calls.connect-timeout-ms`. It is signed as an `http` install's route call (spec p4/06 C14: `route`, `caller`, `tid`, `tenant_module`, `sub` the install's principal), with two changes: `aud` is `kn-native://<module id>` and `htu` is that base followed by the path and query exactly as sent (spec p4/07 C15). It **carries `Kn-Access-Token` and `ath`**: the install's principal token, or on an acting route the caller's delegated token (spec p5/01 C10), exactly as an `http` install's call does. Admission is spec p4/06 C13's (an `active` install, the route, the permission) plus the native address: a version whose address this process lacks answers `502 MODULE_UNREACHABLE` with `meta.reason: "NOT_DEPLOYED"`. Streams end as spec p4/06 C18 and C20 say. | yes (modules; the new reason) | Gap 1, by reuse: one route pipeline, one signing rule. A native module's `aud` can never pass an `http` module's check, and the reverse (spec p4/07 C15) |
| C3 | **`kn-module` verifies an installed native call** (kn-sdk-rust `crates/kn-module/`, `crates/kn-jose/`; amends spec p4/10 C4, C9, C21). With `Audience::Native`, a call that carries `Kn-Access-Token` must carry `tenant_module` and `ath`, and `ath` must match (M10); one without `Kn-Access-Token` keeps spec p4/07 C15's claims. A native audience needs no `InstallStore`: the call comes from core on the operator's network, signed with the `module-call` ring, and its `tid` and `tenant_module` are core's (M13 is the store's check for a module core reaches through the internet). `RouteCall::platform()` is then a `PlatformClient` with the call's token (spec p4/10 C24). `kn-conformance run --native <id>` signs installed calls with a recording platform's tokens when the version is `tier: tenant`, and checks M10 on them. | yes (module authors) | Spec p4/10's one SDK serves every kind of call; the native verifier must not accept a token it does not bind |
| C4 | **`requestHeaders` on a module route** (kn-protocol `module-routes.v1`; kn-sdk-rust `kn_routes::module::check`; kn-core `module_routes/headers`; amends spec p4/06 C1, C14). An entry of an `auth: required` route may list `requestHeaders`: 1–8 distinct header names (`^[A-Za-z][A-Za-z0-9-]{0,63}$`, compared case-insensitively), none of them a name spec p4/06 C14 strips from a `public` route (`Authorization`, `Cookie`, `Host`, `Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `X-Request-Id`, `Kn-*`, `traceparent`, `tracestate`, the hop-by-hop and framing headers, `Upgrade`, `Proxy-*`, `Sec-WebSocket-*`), none already in the `required` allowlist, and not `Origin` or `Referer`; else `INVALID_PACKAGE` `ROUTES` at `/routes/<n>/requestHeaders/<i>` with `meta.constraint: "notAllowed"`. Core forwards each listed header beside the allowlist when its value is at most 256 bytes of visible ASCII and spaces; a longer or other value drops that header. The edge passes them already (end-to-end headers). A listed header joins the route's consent capability (`requestHeaders`); adding one widens (spec p4/06 C6). | yes (modules) | Gap 3. A protocol a module speaks may need its own header; a declared, bounded list keeps every credential header out by construction |
| C5 | **Delegated access to every user collection** (kn-protocol `manifest.v2`; kn-core `core-modules` plan, `core-authz` two-sided decision; amends spec p5/01 C2, C3, C6, C11). `permissions.delegated` gains `userCollections`: `{actions}`, 1–4 distinct record actions. On the delegation side (spec p5/01 C11) it grants those actions on every user collection of the tenant, now and later, with every field `VISIBLE`; the caller's side still decides rows, owner scope, sharing and each field's visibility, so a delegated request reaches a user collection only where the caller may. It never covers a system collection, which keeps needing its `objects` entry (and a write action there stays refused, spec p4/02 C15a). **Consent**: `consent.delegated` lists it as `{kind: "userCollections", actions, dataWide: true}` with the disclosure "This module may use these record actions on every collection of this workspace that is not a system collection, including collections created later, for each signed-in caller, never beyond what the caller may do." The consenting admin must hold `VIEW_ALL_DATA` for `read` and `MODIFY_ALL_DATA` for `create`, `edit` and `delete` (else `CONSENT_EXCEEDS_CALLER`, spec p4/03). It is stored as a `delegation` profile attribute, `delegatedUserCollections` (read-only, written only by `MODULE_HOST`), which the bundle compiles into the delegation side. Adding it or an action widens (spec p5/01 C5); it is part of the digest through `consent`. It is allowed only in `permissions.delegated`, never in `permissions`. | yes (consent; modules) | Gap 2. An agent's job is the caller's data, whatever collections the tenant has. Q2 |

### kn-mcp: identity and transport (`mcp.transport`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **The module.** Id `kn-mcp`, `tier: tenant`, a distribution version (C1) whose manifest and package live in kn-protocol `modules/kn-mcp/` (rule 9); kn-mcp registers its own version from its migrate step `seed-mcp-module` through `core_modules::seed::register`, as kn-notify does (spec p4/07 C27). **`module-routes.json`**: one route, key `mcp`, path `/`, methods `GET` and `POST`, `auth: required`, permission `KN_MCP__USE` (C7), `kind: sse`, `actsFor: "caller"` (spec p5/01 C1), `requestHeaders: ["MCP-Protocol-Version"]` (C4), `timeoutMs` 120000, `maxBodyBytes` 1048576. **`permissions`**: none (the principal holds `API_ACCESS` only). **`permissions.delegated`**: `userCollections: {actions: [read, create, edit, delete]}` (C5), and `objects` `read` on the system collections `GET /api/collection-definitions` and `GET /api/me/permissions` read (the build names them: `collections`, `fields` and what an `include=fields` reads); no system permission. Its package adds the permission `KN_MCP__USE` and its profile grants, the settings of C17 (`module-settings.json`), the instructions file and the docs (C15). | yes | README platform-module table. One route because MCP is one endpoint. `sse` because a Streamable HTTP answer is an event stream (C8). `actsFor` because every tool is the caller's (R6) |
| C7 | **The permission `KN_MCP__USE`** ("Use the MCP server": "Connect AI agents that act as you through MCP."), `setupGrade: false`, in the package's `permissions` rows, granted by its profile grants to System Administrator and Standard User (Q1). An admin grants it to a custom profile like any permission. The route needs it (spec p4/06 C13 (5)), so a caller without it gets `403` before kn-mcp is called. | yes | A tenant decides who may let an agent act for them, apart from `API_ACCESS` |
| C8 | **Streamable HTTP, stateless** (MCP 2025-11-25 → Transports). **`POST`**: the body is one message, `Content-Type: application/json` (C9 lists the refusals). A request is answered `200` `text/event-stream` with exactly one SSE event (`event: message`, `data:` the JSON-RPC response on one line), after which kn-mcp closes the stream; while a tool call runs longer than 15 s, kn-mcp writes `: keep-alive` comments (spec p4/10 C18). A notification or a response is answered `202 Accepted` with an empty body (and `Content-Type: text/event-stream`, which an `sse` route's `2xx` needs, spec p4/06 C16). `Accept` must list `text/event-stream` (and `application/json`, which the spec requires a client to send; kn-mcp accepts `*/*` too), else `406`. **`GET`** answers `405 Method Not Allowed`: no server-initiated stream, no resumption, no `Last-Event-ID` replay. **`DELETE`** is not declared, so the edge answers `404` (spec p4/06 R2): there is no session to end. kn-mcp never sends `Mcp-Session-Id` (core would drop it anyway: spec p4/06 C16) and ignores one sent. | yes | R1, R2. The protocol's stateless mode: no session store (README design call 8; the reference's `PatSessionStore` was never written to) |
| C9 | **Protocol rules.** Supported versions, newest first: `2025-11-25`, `2025-06-18`, `2025-03-26` (mechanism, in code). `initialize` answers the requested version when supported, else `2025-11-25` (MCP → Lifecycle → Version negotiation); `capabilities: {tools: {listChanged: false}, resources: {subscribe: false, listChanged: false}}`; `serverInfo: {name: "kn-mcp", title: "Kelta MCP", version: <module version>}`; `instructions` (C17). Because nothing is kept between requests, every later request stands alone: the `MCP-Protocol-Version` header, when present, must be a supported version, else `400`; absent, kn-mcp assumes `2025-03-26` (MCP → Transports → Protocol version header). `notifications/initialized` and every other notification: `202`. `ping`: `{}`. Methods: `initialize`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/templates/list`, `resources/read`; any other is JSON-RPC `-32601`. `tools/list`, `resources/list` and `resources/templates/list` return everything in one page (no `nextCursor`; a `cursor` is ignored). HTTP-level refusals carry a JSON-RPC error body (`application/json`, `id: null`): malformed JSON `400` `-32700`; a JSON array (batch), a non-object, an object that is not a JSON-RPC 2.0 message, or an empty body `400` `-32600`; an unsupported `MCP-Protocol-Version` `400` `-32600`; `Content-Type` not JSON `415` `-32600`; `Accept` without `text/event-stream` `406` `-32600`; a body over `maxBodyBytes` is the platform's `413` (spec p4/06 C13). | yes | R2, R3. MCP 2025-11-25 removed batching; refusing it in every version keeps one code path |
| C10 | **Bearer tokens.** The edge admits a PAT or an access token on the endpoint and signs the source into the assertion (spec p5/01 C13: an acting `sse` route admits a PAT); core mints the caller's delegated token for kn-mcp (spec p5/01 C10). A missing token is the edge's `401` with `WWW-Authenticate: Bearer` (R4); a revoked or expired one `401`; a token of another tenant at this tenant's endpoint `401` (the edge's tenant check, spec p1/10); a delegated token as the bearer `403` (spec p5/01 C12); a caller without `KN_MCP__USE` `403`; a disabled or uninstalled install `404` (spec p4/06 C7, R2). kn-mcp never sees the caller's own credential (spec p4/06 R5) and never parses the delegated token (M13). Discovery for clients that cannot send a token (RFC 9728 protected resource metadata, dynamic client registration) is not built (README → Not in Phase 5). | yes | R4, R5, R7 |

### kn-mcp: tools (`mcp.user-record-tools`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **The tool catalog is built per request from the caller's view, with no cache.** For `tools/list` and each `tools/call`, kn-mcp reads, through `RouteCall::platform()` (the delegated token): `GET /api/collection-definitions` (spec p2/10 K5: the caller's readable collections with `schema` and `schemaHash`, field security applied, spec p2/24 D2), paging with `page[size]=200` up to `maxCollections` (C17), and `GET /api/me/permissions` (spec p2/04: `objectPermissions`, which for a delegated request is already the two-sided meet, spec p5/01 C11). From those it builds the seven tools of C12, each `collection` argument an `enum` of the collections that tool may act on for this caller: read tools the readable ones; `create_record` those with `create`; `update_record` `edit`; `delete_record` `delete`. A tool whose enum would be empty is left out. System collections are in the enums only where the caller may act on them and `includeSystem` (C17) is on. Nothing is kept after the request, so a collection, field or grant change is in the next request's catalog, and rule 3 has nothing to broadcast. | yes | README design call 8: generated from metadata at run time, one endpoint for every caller. Reading as the caller makes the reference's per-profile servers (`user`, `admin`) unnecessary |
| C12 | **Seven generic tools with generated arguments** (names in MCP's snake_case convention; no aliases, README design call 8). Each has `title`, `description`, `inputSchema` (JSON Schema 2020-12, `additionalProperties: false`) and annotations (`openWorldHint: false` on all):<br>- `list_collections` `{includeSystem?: boolean}` (read-only, idempotent): per collection `name`, `displayName`, `description`, `system`, `schemaHash` and the caller's `actions`.<br>- `describe_collection` `{collection}` (read-only, idempotent): the collection's `collection-definitions` resource (its `schema` in the caller's view, its fields, its `relatedLists`).<br>- `list_records` `{collection, filter?, sort?, fields?, include?, page?: {number?, size?}}` (read-only, idempotent): `GET /api/{collection}`. `filter` is an object `{field: value}` or `{field: {operator: value}}`, sent as `filter[field]=value` or `filter[field][operator]=value` (kn-core `docs/query.md` → The list grammar); an array value is joined with commas (for `in`). `sort` and `include` are arrays of strings (`-` prefix for descending), `fields` an array of field names (sent as `fields[<collection>]`). kn-mcp does not check operators or fields: core does, and its `400` reaches the agent (C13).<br>- `get_record` `{collection, id, fields?, include?}` (read-only, idempotent): `GET /api/{collection}/{id}`; `id` is a UUID or the display-field value (core's get).<br>- `create_record` `{collection, attributes, relationships?}`: `POST /api/{collection}`.<br>- `update_record` `{collection, id, attributes?, relationships?}` (destructive, idempotent), at least one of the two: `PATCH`.<br>- `delete_record` `{collection, id}` (destructive, not idempotent: a second delete is `404`): `DELETE`.<br>`attributes` is `{type: object}` and `relationships` `{type: object}` whose values are a UUID or `null`, sent as JSON:API linkage `{data: {type: <x-kn-ref.type>, id}}`; each description says the collection's schema (`describe_collection` or the resource `kn://collections/{name}`) names every field, and that references are relationships (spec p2/10 K7). | yes | R8, R9. A fixed set of seven tools keeps the catalog small for every tenant (D1); the enums and the schemas carry the tenant's shape. The reference's `idempotent` delete contradicted its `404` |
| C13 | **Results.** `tools/call` arguments are validated against the tool's `inputSchema` first (the enum included); a failure is a tool result with `isError: true` and `structuredContent: {status: 400, errors: [{code: "INVALID_ARGUMENT", detail, source: {pointer}}]}` (MCP 2025-11-25: input errors are tool errors, so the model can correct them). An unknown tool name is JSON-RPC `-32602`. A platform `2xx` answer is a result with `structuredContent` = the JSON:API document (a `204` delete: `{deleted: {type, id}}`) and one `text` content item holding the same JSON (MCP → Tools → Structured content, for clients that read text only). A platform `4xx` or `5xx` is `isError: true` with `structuredContent: {status, errors}` (the JSON:API `errors` array as core sent it, spec p2/40) and the same JSON as text (R10). A transport failure or a deadline is `isError: true` with `{status: 502 \| 504, errors: [{code: "PLATFORM_UNAVAILABLE" \| "PLATFORM_TIMEOUT"}]}`. A result larger than `maxResultBytes` (C17) is `isError: true` with `{status: 413, errors: [{code: "RESULT_TOO_LARGE", meta: {maxBytes}}]}`, whose detail asks for `fields`, a smaller `page.size` or fewer `include` paths. No result holds a token or a header value. | yes | R7, R10. One error shape for local and platform errors (the reference had two); a bound on what reaches a model's context |
| C14 | **Writes are the caller's, through kn-mcp.** A record created, updated or deleted through a tool has `createdBy`/`updatedBy` the caller and `changedVia` the install's principal (spec p5/01 C17); its audit entries carry `via` (spec p5/01 C18). | yes (history, audit) | R12; README design call 7: audit shows "user via module" |

### kn-mcp: resources (`mcp.resources`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Resources.** `resources/list` lists the docs (below) and `kn://collections` (`application/json`, the `list_collections` answer for `includeSystem: false`); `resources/templates/list` lists `kn://collections/{name}` (`application/json`, the `describe_collection` answer). `resources/read` of a collection resource reads it as the caller, through the delegated token, so a collection the caller cannot read, or one of another tenant, is JSON-RPC `-32002` (Resource not found) exactly as an unknown name is; a hidden field is absent. **Docs** are package data, not code: kn-mcp's `docs/agents/index.json` (`[{topic, title, description, file}]`) and its markdown files, embedded in the binary; each is `kn://docs/{topic}` (`text/markdown`). This slice ships three topics, written for an agent: `api` (the record API: list grammar, operators, sort, sparse fieldsets, include, pages and clamps, the error envelope), `records` (the record form: attributes, relationships, the audit four, display-value lookup) and `collections` (reading a collection schema: `x-kn-type`, `x-kn-ref`, `readOnly`, `required`, picklists). Slice 15 adds the configuration topics. An unknown URI is `-32002`. | yes | R11. Fixes the reference's resources, which read without the caller's token and failed (`GatewayHttpClient.java:88-90`); one copy of the docs, beside the module that serves them |
| C16 | **`openapi.json` is not served** and there is no `describe_api` tool: there is no per-tenant OpenAPI (`core.query.openapi` is `later`, README → Rows moved out). The collection schemas are the API's description (spec p2/10 C1). | yes | README → Rows moved out |

### kn-mcp: settings, limits, build

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **Module settings** (`module-settings.json`, resolved per install and read from each call's `settings`, spec p4/04 C21, p4/10 C25; an admin edits them on the install, `PATCH /api/tenant-modules/{id}` `settings`): `maxResultBytes` (65536–4194304, default 1048576), `maxCollections` (1–2000, default 500: the most collections a catalog reads; past it the catalog keeps the first by name and `list_collections` says `truncated: true`), `includeSystem` (boolean, default `false`: whether system collections join the tools' enums), `instructions` (a string of 1–8000 characters, or null for the packaged `instructions.md`, which tells the agent what the tools and resources are and that it acts as the user). | yes (install settings) | Rule 1: the tenant tunes them without a deploy |
| C18 | **Limits are the platform's.** kn-mcp has no rate limiter, no per-token bucket and no session map: the edge's rate limits (spec p2/18), the module route caps (spec p4/06 C17) and the API's own budgets govern. Each platform call's deadline is the least of `KN_MODULE_API_TIMEOUT_MS` and the call's remaining time (spec p4/10 C24), so the route's 120 s always bounds a tool call. | no | The reference's per-PAT bucket was never evicted and keyed by the raw token (`M/observe/RateLimiter.java`) |
| C19 | **Telemetry.** `kn_mcp_requests_total{method, outcome}` (`method` one of C9's seven or `other`), `kn_mcp_tool_calls_total{tool, outcome}` (`outcome` `ok`, `tool_error`, `platform_error`), `kn_mcp_tool_call_duration_seconds{tool}`. No label carries a tenant, a user, a collection or an argument. A span records the method and the tool name, never arguments, results or headers. Logs never hold a body. | no | R7; bounded label sets |
| C20 | **`kn-mcp/` in kn-dev** (spec ops/monorepo D2): `kn-mcp/crates/kn-mcp/` (`lib.rs` with `service()` and `config::VARS`, `main.rs`, `transport.rs` (C8, C9), `catalog.rs` (C11, C12), `tools.rs` (C13), `resources.rs` (C15), `migrate.rs` (`seed-mcp-module`), `metrics.rs`), `kn-mcp/docs/agents/`, `kn-mcp/instructions.md`, `kn-mcp/kn-conformance.json`, `kn-mcp/Dockerfile` (context the kn-dev root, as kn-core's), `kn-mcp/CLAUDE.md`. Its crate joins the root Cargo workspace and `monorepo/affects.toml`; its image `ghcr.io/kelta-io/kn-mcp:<commit>` is pushed from `main` like the others. It depends on `kn-module`, `kn-service` and `kn-config` only: no database, no NATS, no `KN_INTERNAL_TOKEN`. It verifies calls with the public module JWKS (`Jwks::Public`, spec p4/10 C4) and reaches the API at `KN_MODULE_API_BASE`. | no | README: "a new repo on `kn-module`" becomes a directory of the monorepo |
| C21 | **`kn` and the stacks.** `kn` composes `kn_mcp::service` like kn-notify: `config::VARS` in `DECLARED_VARS`, its service name in `SPLIT_BINARIES`, its migrate step after notify's, its route listener on the loopback, its native address `{loopback}/modules/kn-mcp` handed to core (an explicit `KN_NATIVE_MODULE_URLS` stays refused), and `KN_MODULE_API_BASE` the edge's own public listener on loopback. The split stack: `compose.split.p5.yaml` adds `kn-mcp` (`KN_MCP_IMAGE`, listener 8081, `KN_MODULE_API_BASE: http://kn-edge:8080`, `KN_MODULE_ISSUER` the stack's module issuer) and `kn-mcp=http://kn-mcp:8081/modules/kn-mcp` in both `kn-core` replicas' `KN_NATIVE_MODULE_URLS` (the overlay sets the whole value, every native module of the phase, since compose cannot merge one entry). `kn-mcp migrate` runs as `kn-mcp-migrate` after `kn-core-migrate`. `distribution.yaml` pins the image by digest. | no | README → Platform modules: `kn` runs every platform module on its loopback listener, the split stack its image |
| C22 | **Gate fixtures.** With `KN_PHASE=5`, `acceptance/gate/fixtures.sh` installs kn-mcp in tenant A (plan, then apply with the plan's digest, as tenant A's admin with its session) and writes nothing when it is installed; `acceptance/gate/env.sh kn-platform-modules` passes `API_BASE_URL`, `API_TOKEN`, `API_PAT`, `MEMBER_TOKEN` and `TENANT_B_*` as today. The cases install it themselves when the fixture did not (a local stack). | no | Every case needs an install; the gate installs once |
| C23 | **Conformance.** kn-mcp's CI calls `module-conformance.yml` (spec p4/10 C32) with `native: kn-mcp` and `kn-mcp/kn-conformance.json`, whose route fixtures send `initialize`, `tools/list` and a `tools/call` of `list_collections` against the recording platform (C3), with every check `passed` except those the version does not need (`skipped`). | no | README → Definition of done: every platform module passes `kn-conformance` |
| C24 | **Rule 10.** kn-mcp's code acts as each caller with their delegated token, so `kn-mcp/crates/` joins `.github/security-paths.yaml` (spec p5/14, reason: "a module that acts as every caller: a mistake leaks one caller's data to another") in the build PR, beside the amended paths above (already listed). | no | README → Security slices |

### Implementation design calls

None yet: the implementer records here each call this spec leaves open.

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| Two servers per tenant, `/{slug}/mcp/user` and `/{slug}/mcp/admin` | One endpoint: tools follow the caller's permissions (README design call 8). Today's URL is not kept (Guiding rule 1); slice 22's `kn mcp install` writes the new one into a client's config | `M/transport/KeltaMcpController.java:233-246`; `M/config/McpServerConfig.java:236-285` |
| `PatSessionStore` and `PatSessionStore.evictIdle`, `session-ttl-minutes`, `mcp.sessions.active` | Stateless (C8). Dead code: nothing ever writes the store | `M/auth/PatSessionStore.java:490-499` |
| The `klt_` prefix check and tenant/user header stripping in the module | The edge authenticates (C10); no such header reaches a module (spec p5/01 → Not ported) | `M/auth/McpAuthFilter.java:351-397` |
| The per-PAT rate limiter | C18 | `M/observe/RateLimiter.java` |
| `tool-timeout-ms` (never read) and gateway calls with no timeout | Rule 8: every platform call has C18's deadline. A reference bug | `M/client/GatewayHttpClient.java` |
| The `ping` tool | MCP's own `ping` method does the job (C9) | `tools-list-user.json` |
| `bulk_apply` (`POST /api/operations`) | JSON:API Atomic Operations are `later` (`core.query.atomic-operations`, spec p2/40 D9); an agent sends one call per record. Comes back with that row | `M/tool/user/BulkApplyTool.java` |
| `describe_api` and `kelta://openapi.json` | C16 | `DescribeApiTool.java`, `OpenApiSpecResource.java` |
| `search`, `semantic_search`, `execute_flow`, `get_flow_run`, `list_approvals`, `submit_for_approval` | Slice 16; `semantic_search` with kn-ai (not planned) | README rows 16, Rows moved out |
| `list_notifications`, `mark_notification_read` | With `notify.in-app-notifications` (`later`) | README → Rows moved out |
| The doc topics `page-layouts`, `list-views`, `dashboards`, `ui-pages`, `ui-menus`, `flows`, `packages` | Configuration authoring is slice 15's tools and docs | `DocResourcesConfig.java` |
| `get_collection_schema`'s merge of validation rules | The collection schema is the one description (spec p2/10 K3); rules are configuration (slice 15) | `GetCollectionSchemaTool.java` |
| Resources that read without the caller's token (and fail) | Reference bug, fixed by C15 | `GatewayHttpClient.java:88-90`; `CollectionsResourceTest.java:34` |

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
  freshness and no `ConfigChanged` consumer in a module that has no NATS; a cache keyed by caller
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
| C1, C5 | `› kn-mcp is a platform version a tenant installs, and its plan shows the acting route and the user-collection grant` | acceptance |
| C11, C12 | `› tools/list lists seven tools whose collection enums name the caller's collections` | acceptance |
| C11 | `› a collection created a moment ago is in the next catalog` | acceptance |
| R6, C11 | `› as a Standard User › a field the caller cannot read is absent from the schema, the records and the filter` | acceptance (member) |
| R6, C11 | `› as a Standard User › the member's write tools leave out a collection the member may only read` | acceptance (member) |
| R8, C12 | `› list_records passes filter, sort, fields and page` | acceptance |
| R8, C12 | `› get_record, update_record and delete_record round-trip one record` | acceptance |
| R10, C13 | `› a platform 400 is a tool error with the JSON:API errors` | acceptance |
| C13 | `› an argument outside the schema is a tool error and an unknown tool is -32602` | acceptance |
| C13, C17 | `› a result over maxResultBytes is RESULT_TOO_LARGE` | acceptance |
| R12, C14 | `› a record created through a tool is the caller's, via kn-mcp, in its history` | acceptance |
| R5, C11 | `› another tenant's collection is in no enum and its record is not found` | acceptance |
| R11, C15 | `› resources list the docs and the collections, and a template names each collection` | acceptance |
| R11, C15 | `› a doc reads as markdown` | acceptance |
| C15 | `› a collection resource is the caller's view, and an unknown one is -32002` | acceptance |
| R9 | `kn_mcp::catalog::tests::annotations` | kn-mcp |
| R7, C19 | `kn_mcp::tools::tests::no_result_or_log_holds_the_token`, `kn_mcp::metrics::tests::labels_are_bounded` | kn-mcp |
| C9 | `kn_mcp::transport::tests::{version_negotiation, header_rules, batch_refused, http_refusals}` | kn-mcp |
| C11 | `kn_mcp::catalog::tests::{enums_follow_object_permissions, empty_enum_drops_the_tool, max_collections_truncates}` | kn-mcp |
| C12 | `kn_mcp::tools::tests::{filter_translation, relationships_as_linkage, update_needs_one_member}` | kn-mcp |
| C15 | `kn_mcp::resources::tests::index_equals_the_files` | kn-mcp |
| C17 | `kn_mcp::tests::module_settings_parse` (the package's `module-settings.json` against `module-settings.v1`) | kn-mcp |
| C18 | `kn_mcp::tools::tests::platform_deadline_is_the_route_remaining` | kn-mcp |
| C1 | `core_modules::seed::tests::{a_tenant_tier_native_version_seeds, a_fetched_native_version_is_refused}`; `kn_core::modules_it::native_installs::{installs_with_no_notice, active_at_apply, no_health_probe}` | kn-core |
| C2 | `core_modules::native::tests::installed_route_call_claims` (`aud`, `htu`, `tenant_module`, `ath`); `kn_core::modules_it::native_installs::{route_call_reaches_the_native_address, acting_route_carries_the_delegated_token, not_deployed_is_502}` | kn-core |
| C3 | `kn_module::verify::tests::{native_with_token_needs_ath, native_without_token_keeps_p4_07}`; `kn_conformance` self-test against the stub as a native tenant version | kn-sdk-rust |
| C4 | `kn_routes::module::tests::{request_headers_refuse_denied_names, request_headers_bounds}`; `kn_core::module_routes::headers::tests::{listed_header_is_forwarded, long_value_is_dropped}`; `core_modules::plan::tests::route_widening_table` (a new header widens) | kn-sdk-rust, kn-core |
| C5 | `core_modules::installs::grants::tests::{user_collections_needs_view_and_modify_all, user_collections_only_delegated}`; `core_authz::delegated::tests::{user_collections_covers_a_new_collection, never_a_system_collection, caller_side_still_decides_fields}`; `core_modules::plan::tests::user_collections_widens` | kn-core |
| C6, C7 | `kn_mcp::tests::version_files` (the manifest, routes and package equal kn-protocol's `modules/kn-mcp/`) | kn-mcp |
| C20, C21 | `kn::tests::kn_mcp_is_composed` (services, split binaries, migrate order, native address on the loopback, explicit value refused); `kn/tests/modules.rs › mcp_initialize_through_the_edge`; `kn/tests/compose.rs` (the split service and its native entry) | kn |
| C22 | `scripts/gate_test.sh` (fixtures install kn-mcp once at `KN_PHASE=5`) | kn-dev |
| C23 | `module-conformance.yml` run in kn-mcp's CI job | kn-dev CI |

## 7. Contracts touched

- **kn-protocol `modules/kn-mcp/`** (new): `kn-module.json` (C6), `package/` (permission, profile
  grants, `module-routes.json`, `module-settings.json`), the generated `kn-package.json`.
- **`schemas/module/module-routes.v1.schema.json`**: `requestHeaders` (C4).
- **`schemas/module/manifest.v2.schema.json`**: `permissions.delegated.userCollections` (C5).
- **`schemas/modules/tenant-module-plan.v1`**: the `userCollections` delegated consent entry, a
  route capability's `requestHeaders` (C4, C5).
- **`errors.yaml`**: `MODULE_UNREACHABLE`'s reason `NOT_DEPLOYED` (C2).
- **`openapi/modules/kn-mcp.yaml`** (new): the endpoint's HTTP surface (methods, statuses, media
  types); the JSON-RPC methods are MCP's and are referenced, not redefined.

## 8. Docs to update

- `kn-mcp/CLAUDE.md` (new): the crate map, the tool catalog, how to add a doc topic, tests.
- kn-core `docs/modules.md` → Native installs (C1, C2), Module routes (`requestHeaders`, C4),
  `docs/authorization.md` → Delegated requests (`userCollections`, C5).
- kn-sdk-rust `crates/kn-module` docs (C3); kn-protocol module docs (C4, C5).
- Root `CLAUDE.md`: All-in-one binary (kn-mcp in `kn`); rule 10's list (C24, through
  `.github/security-paths.yaml`).
- `specs/p5/README.md` row 14: status; the inventory rows `mcp.transport`,
  `mcp.user-record-tools`, `mcp.resources` turn green when the cases pass.
- `acceptance/platform-modules/README.md`: the file table, the environment, the inventory table.

## 9. Reviewer bot

Requested on the spec PR. Findings and answers go here.
