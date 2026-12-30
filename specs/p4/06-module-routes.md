# P4.06 — Module routes through the edge

> **Status:** ✅ Built and verified (kn-protocol kelta-io/kn-protocol#193; kn-sdk-rust v0.30.0,
> kelta-io/kn-sdk-rust#79; kn-edge v0.8.0, kelta-io/kn-edge#65; kn-core kelta-io/kn-core#232 and
> #234, 2026-11-12). The black-box cases run in the Phase 4 gate's `kn-modules` entry,
> `kn/tests/modules.rs` runs `http`, `sse` and `ws` routes through `kn serve`, and the metric
> values and a socket to a module that offers `h2` are tested (2026-12-06). What the build
> changed or left is in "As built". Spec reviewed (Craig, 2026-11-11:
> "Auto-approve everything"; drafted 2026-11-11).
> Security slice: the reviewer bot reviewed the spec, and its findings and answers are in §9. Code
> PRs touch security paths: all of kn-edge (module routes in the tenant document, the
> `module-routes` handler, the `module` header profile, `cexp`/`cjti` on `sse` routes); kn-sdk-rust
> `crates/kn-routes/` (the `module-routes` handler, the owner rule and the new `src/module.rs`:
> the routes file's checks and its derived routes) and `crates/kn-egress` (the streaming send and
> the WebSocket upgrade); kn-core `crates/core-modules/` (the routes contributor, route calls
> through the call client), the new `crates/kn-core/src/module_routes.rs` and `module_routes/`
> (the route proxy, its streams and sockets), `crates/kn-core/src/edge/internal.rs`
> (`moduleRoutes` in the tenant document) and `crates/core-authz/` (`tenant-modules` as an
> input, the permission check). They merge on green under rule 10's Phase 4 exception, and each
> PR body names the security paths it touches.
> **Repos:** kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev (`acceptance/modules/`) ·
> **Extractor session:** the p4/06 extractor session, 2026-11-11 · **Implementer session:** the p4/06 implementer session, 2026-11-12
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).
>
> **Amended by p5/17** (kn-dev spec p5/17 C20, C21): a native, platform-tier **distribution**
> version may hold `module-routes.json` (every route `required` and `http`, no `actsFor` or
> `answer`, else `MODULE_ROUTE_NOT_ALLOWED`). Its seeder writes the derived rows into `edge_route`
> (owner `module:<id>`) in the version's transaction, a withdrawal deletes them, and core's route
> check serves them to every tenant with no install, through a signed native call to
> `{native address}/routes{rest}`. Tenant-tier versions keep this spec's rules unchanged.
> **Amended by p8/07** ([kn-dev spec p8/07](../p8/07-mcp-oauth-discovery.md)): C1, C9 and R2: a route entry may set `oauthResource: true`, only on a required acting route with a literal path. Adding the flag is a consent widening, and the derived route carries it. An anonymous caller now learns that a tenant offers such a route: its protected-resource metadata answers `200`, and its `401` names it (C1–C4).
> **Amended by p5/01 C22–C28** ([kn-dev spec p5/01](../p5/01-delegated-tokens.md), 2026-12-13): C1 (`principal: true` on an acting `http` route), C5 and C6 (its consent disclosure and widening), C14 (`Kn-Principal-Token` is reserved and never forwarded).
> **Amended by p8/41** ([kn-dev spec p8/41](../p8/41-mcp-small-tool-list.md), 2026-12-30): C1: an entry with `oauthResource` may have a `title`, the resource's name on the consent page (R27).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `GW/` =
`kelta-gateway/src/main/java/io/kelta/gateway/`, `GWY` =
`kelta-gateway/src/main/resources/application.yml`, `BILL/` = `kelta-modules/billing/src/`.
"Spec p1/NN" to "p4/NN" are earlier slices, and their terms are used as defined there: `TenantTx`,
`ConfigChanged`, `Kn-Assertion`, route, route table, tenant document (the edge's per-tenant route
policy document, spec p2/14), header profile, install, `active`, contributor, consent, widening,
module call, assertion, principal token, base URL, call client, `kn-egress`. The README's design
call 7 and its Decisions Q1 and Q2 apply.

## 1. Scope

Inventory row: `core.modules.invocation` (the routes half: today's
`/api/modules/{moduleId}/x/**` and `/api/modules/webhooks/{tenantId}/{moduleId}`; slices 04 and 11
build the rest).

Today a module declares HTTP routes in its manifest. A signed-in caller reaches them under
`/api/modules/{moduleId}/x/…`, the worker checks the install and the route's permission when it
declares one, and calls the module with a signed assertion and the principal token. A module can
also take inbound webhooks on one public path per tenant, and verifies the provider's signature
itself. Kelta Next keeps those jobs and changes where they are declared, who checks what, and what
passes back to the caller:

- **The routes file** (kn-protocol `module-routes.v1`, kn-sdk-rust `kn-routes`): a module
  version's package holds `module-routes.json`. Each route declares its methods and either
  `required` with a permission or `public` (an inbound webhook). Today's routes declare none.
  Streams (`sse`) and sockets (`ws`) are route kinds.
- **The routes contributor** (kn-core `core-modules`): install, upgrade and uninstall write the
  install's routes into the tenant table `tenant_module_route`. The plan shows each route for
  consent, and a new or widened route is a widening.
- **The edge** (kn-edge): each tenant document carries the tenant's module routes. The edge
  matches them under `/{slug}/modules/{moduleId}/…`, checks the credential and the permission,
  and forwards to kn-core like any route. It never connects to a module, so `kn-routes`' closed
  `Service` enum stays closed (D1).
- **The route proxy** (kn-core): core checks the install and the route again, and calls the module
  through spec p4/02's call client, with a new `route` claim. It streams the module's answer back
  through a narrow header and media type allowlist, under the edge's new `module` header profile.

It moves no gate suite. Its black-box cases are `acceptance/modules/tests/module-routes.spec.ts`
(`forSlice('p4/06')`), which the Phase 4 gate runs (slice 15). Every case that installs a module
also waits for slice p4/03 (§6). This slice is built after p4/03, since its contributor runs in
p4/03's apply (the README's wave table moves it to wave 3).

### Terms

| Term | Meaning |
|---|---|
| module route | One entry of a module version's `module-routes.json`: a path below the module's prefix, its methods, kind and access. |
| route call | One module call that core makes for one request to a module route. |
| module prefix | `/{slug}/modules/{moduleId}`: the public path every route of one install lives under. |
| derived route | The kn-routes `Route` a module route compiles to (C3), as the edge and core match it. |
| rest | The request path below the module prefix, raw: `/plans` for `/{slug}/modules/acc-x/plans`, empty for the prefix itself. |
| stream | An `sse` route call while its response is open, or a `ws` route call while its socket is open. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A module declares HTTP routes: a path, its methods (default `GET`) and an optional permission. A route is reachable only below the module's own prefix, and a path that leaves it is refused. | `RC/module/ExternalModuleManifest.java:156`; `RC/module/ModuleManifestParser.java:386-418`; `W/controller/ModuleHttpController.java:50`, `:162-174` |
| R2 | A route call reaches the module only when the install is callable and the path and method are declared. Otherwise the answer is `404`, the same for an unknown module, a disabled one, an undeclared route and an undeclared method. | `W/module/ExternalModuleProxy.java:90-99`, `:155-164`; `W/module/ExternalModuleInvoker.java:124-127` |
| R3 | A route that declares a permission refuses a caller who does not hold it: `403`. | `ExternalModuleProxy.java:100-103`; `ModuleHttpController.java:130-133`, `:148-154` |
| R4 | Every caller of an authenticated module route holds `API_ACCESS`. | `GW/service/RouteConfigService.java:190`, `:371-382`; `GW/authz/RouteAuthorizationFilter.java:187-188` |
| R5 | The module receives the method, the path below its route prefix, the raw query, the body and its content type. The call is signed by the platform, names the caller as the actor, and carries the principal token. The caller's own token never reaches the module. | `ExternalModuleProxy.java:104-108`; `W/module/ModuleHttpClient.java:51`, `:281-282`, `:307-321`; `ExternalModuleInvoker.java:144-165` |
| R6 | The caller gets the module's status and body, never sniffed (`nosniff`) and never cached (`no-store`). A module `5xx` or a timeout is `502` to the caller. A module that cannot be called is `503`. A module answer is capped. | `ModuleHttpController.java:119-145`; `ModuleHttpClient.java:58`, `:300-303` |
| R7 | A route call has a deadline, and so does a webhook call. | `ExternalModuleProxy.java:46-48`; `ModuleHttpClient.java:64` |
| R8 | A module can take inbound webhooks on a public path. The module gets the raw body bytes and the headers a signature scheme needs; the caller's credential never reaches it. The platform verifies nothing: the module checks the provider's signature over the raw body. The caller gets the module's status, and no body. | `W/controller/ModuleWebhookController.java:29-36`, `:46`, `:65-82`; `ExternalModuleProxy.java:50-56`, `:118-135`; `GWY:236`; `BILL/lib.rs:230-234`; `BILL/stripe.rs:19`, `:162-172` |
| R9 | The tenant in a webhook's path is untrusted input. It selects which tenant's module is called, and a forged request fails the module's own signature check. | `ModuleWebhookController.java:34-36` |
| R10 | Public webhook paths are rate-limited per client address. | `GWY:154` |
| R11 | Every module call goes through the host guard: the module's address is checked on each call. | `ModuleHttpClient.java:25-29`, `:159-166` (kept by spec p4/02 C11) |
| R12 | The billing module's routes are `plans` (`GET`), `me` (`GET`), `checkout-sessions` (`POST`) and `portal-sessions` (`POST`), plus one Stripe webhook. None declares a permission. | `BILL/manifest.rs:78-83`; `BILL/lib.rs:124-128`, `:200`, `:230` |

## 3. Deliberate changes

### The routes file

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`module-routes.json`** (kn-protocol `schemas/module/module-routes.v1.schema.json`, Annex A) is the file in a module version's package that declares its routes: `{"formatVersion": 1, "routes": [ … ]}`, at most 64 entries, `additionalProperties: false` everywhere. Each entry has: `key` (`^[a-z][a-z0-9-]{0,55}$`, unique in the file); `path`, a kn-routes pattern (literal segments, `*`, a final `**`) relative to the module prefix, `/` for the prefix itself, at most 256 characters; `methods`, required, a non-empty set of `GET`, `HEAD`, `POST`, `PUT`, `PATCH` and `DELETE` (no `OPTIONS`: the edge answers CORS preflights under the module prefix, C9); `auth`, `required` or `public`; `permission`, required exactly when `auth` is `required`, a permission name (`^[A-Z][A-Z0-9_]*$`, at most 100 characters); `kind`, `http` (default), `sse` or `ws`; `timeoutMs`, 1–120000, default 30000; `maxBodyBytes`, 1–4194304, default 262144. A `public` route is `http`. A `ws` route has `methods` exactly `["GET"]`. An `sse` route has no `HEAD`. Nothing else is declared: CORS, the header profile, credential forwarding, tags, the target and the tenant are the platform's (C3). `kn_routes::module::check` also refuses two routes of one file that a request could match both, with the same rule the route table uses (kn-routes `validate`'s ambiguity check), and a pattern kn-routes cannot parse. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C1: a route entry may declare `actsFor: "caller"`, only on an `auth: required` route of `kind` `http` or `sse`; anywhere else it is `notAllowed` (`422 INVALID_PACKAGE`, `meta.problem: "ROUTES"`). | yes (modules) | R1, R12; README row 06 and design call 7: each route declares a permission or `public`. A required permission ends today's gap, where a route without one admitted every API user (R4 only). One closed file the platform derives everything from leaves no field a module could set to widen what the edge does |
| C2 | **Checked at fetch, and the edge's files stay the distribution's** (amends spec p4/01 C8). A fetched or registered version's `module-routes.json` must pass C1's checks, else the fetch is `422 INVALID_PACKAGE` with `meta.file` (the package document's path, as for every package problem), `meta.entry: "module-routes.json"`, `meta.problem: "ROUTES"`, `meta.pointer` (into that file) and the check's detail; nothing is stored. A version whose package holds `module-routes.json` and whose manifest has no `baseUrl` is `ROUTES` too, with no pointer ("Routes need a base URL"): such an install is `active` at once (spec p4/03 C21) and core would have no module to call. A fetched or registered version holding `routes.json` or `route-policies.cedar` is `422 INVALID_PACKAGE` `PLATFORM_CONTENT_NOT_ALLOWED` with `meta.entry` the file, whatever its tier: only `kn migrate`'s `edge-routes` and `edge-route-policies` steps read those, and only from the distribution's seed. A distribution version holds no `module-routes.json` (kn-protocol's `npm run check` and the seed check of spec p4/01 C22). The package loader keeps `module-routes.json` aside, as it keeps the edge's files, in a new `core_model::package::MODULE_FILES` beside `EDGE_FILES`. Amended by spec [p4/07](07-ports-notify.md) C27: a distribution module's own migrate writes its edge routes through `kn_core::module_seed::register`. | yes | A module installed by URL is untrusted (Q1). It must never write a platform route, and a file that only an install reads must fail where the admin sees it, at fetch. Two files with one name and two schemas would leave the reader to guess which applies |
| C3 | **Each module route compiles to one derived route** (`kn_routes::module::compile(module_id, &file)`): `id` `module.<moduleId>.<key>`; `owner` `module:<moduleId>`; `base` `root`; `tenant` `true`; `path` `/modules/<moduleId>` followed by the entry's path (`/` adds nothing); `methods`, `auth`, `permission` and `kind` as declared; `target` `{service: kn-core}`; `cors` `edge`; `responseHeaders` `module` (C11); `forwardCredentials` `false`; `maxBodyBytes` as declared; `tags` empty; `timeouts.readMs` `timeoutMs + 5000`, and on `sse` and `ws` routes `timeouts.idleMs` kn-routes' maximum (86400000), so core's own limits (C17) decide before the edge's. kn-routes' owner rule (`^[a-z][a-z0-9-]{0,63}$`, `validate.rs`) and `edge-route.v1`'s `owner` pattern widen to also accept `module:` followed by a module id (`^module:[a-z][a-z0-9-]{0,62}$`); no other owner takes a colon. The longest id, a 63-character module id and a 56-character key, is 127 characters, within kn-routes' id rule. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C1, C13: the derived route carries `actsFor`, so the edge signs the caller's source credential into the assertion. | no | The edge runs the pipeline it runs for every route, with no module-specific step after the match. The edge's timeouts sit above core's, so the caller gets core's error, not a cut connection. An owner today's grammar accepts cannot hold a 63-character module id and a prefix in 64 characters |
| C4 | **One validator, in kn-routes.** `kn-routes` gains the module `module` (`ModuleRoutesFile`, `check`, `compile`, `check_set`). Core runs `check` at fetch (C2) and at plan, and `check_set` on the tenant's whole set of derived routes in each apply's transaction. The edge runs `check_set` on each tenant document it loads (C8). `check_set` refuses a route whose path is not under its own module's prefix, two installs of one module id, and any route table rule a derived route breaks (kn-routes `validate`). | no | Spec p1/10's rule: no edge pod can meet a table it would refuse. Core checks with the same code in the transaction that writes the rows, so a set the edge refuses cannot commit |

### Install

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **The routes contributor** (spec p4/03 C10; `core_modules::contributors()`, after the wasm bindings). It lifts the blocker `MODULE_CAPABILITY_UNSUPPORTED` for the package's routes, which now names `module-routes.json` (spec p4/03 C10 is amended). **Plan:** each `required` route's permission must resolve in the tenant's `permissions` catalog or the package's own permission rows, else the blocker `PERMISSION_UNKNOWN` at `meta.file: "module-routes.json"`, `pointer` `/routes/<n>/permission`. Each route is a consent capability (Annex B): `{kind: "route", key, path (the public path below the slug, `/modules/<moduleId>…`), methods, routeKind, auth, permission}`. A `public` route adds `disclosure`: "Anyone can call this route without signing in. The module answers it with its own grants, and receives each caller's address and request headers." A route whose permission is `API_ACCESS` adds `disclosure`: "Every user who can use the API can call this route. The module answers it with its own grants." **Apply:** in the apply's `TenantTx`, install and upgrade replace the install's rows with the version's routes, and uninstall deletes them (first, with the bindings). Enable, disable and a settle write nothing here: C7's filter serves only `active` installs' routes. The apply row's `capabilities` lists `{kind: "route", key}`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C3: an acting route's capability entry gains `actsFor: "caller"` and a disclosure that the route acts for each signed-in caller, within the delegated grants. | yes | README design call 7; spec p4/03 X4 (amended: rows are not deleted at disable). The disclosures name what an admin consents to: a route lets its callers make the module act with the principal's grants, which may exceed theirs (spec p4/02 X3's confused deputy), and a public route lets anyone do so |
| C6 | **Widening** (spec p4/03 C25, `kind: "capability"`, `pointer` `/routes/<n>` with `file: "module-routes.json"`): an added route; a route that becomes `public`; a changed `permission`; an added method; a changed `kind`; a changed `path`. A removed route or method, and a changed `timeoutMs` or `maxBodyBytes`, do not widen. Until the upgrade applies, the install serves the old version's routes; after it, the edge serves the new ones once it reloads the tenant's document (C8), and an anonymous caller, who never drives a refresh (C9), may meet the old route until then. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C5: a route that gains `actsFor` widens consent; a route that loses it does not. | yes | R12 has no permissions today, so every billing route that gains one changes consent; a route that a new version opens to the internet must be seen before it opens |
| C7 | **The table** `tenant_module_route` (kn-core migration, tenant-scoped, RLS enabled and forced with spec p1/02's tenant policy): `tenant_id`, `tenant_module_id` (foreign key to `tenant_module`, `ON DELETE CASCADE`), `module_id`, `route_key`, `definition jsonb` (the compiled derived route), primary key `(tenant_module_id, route_key)`. Only the contributor writes it. The served set is the rows whose install's `status` is `active` (spec p4/03 C21), read in one query joined to `tenant_module`. | no | Rule 4: an install is a tenant's, so its routes are tenant rows written in the apply's `TenantTx`, never platform `edge_route` rows. The README's "`edge_route` rows owned by `module:<id>`" would put one tenant's routes in a platform table every tenant's edge reads. A status filter instead of deletes keeps one writer and makes enable, disable and a failed notice take effect with the config event the install already emits |

### The edge

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **The tenant document carries the module routes** (`GET /internal/tenants/{id}/edge-route-policies`, kn-protocol `tenant-edge-route-policies.v1`): a new member `moduleRoutes`, the tenant's served derived routes (C7) sorted by `id`, always present (`[]` when none). `inputHash` covers it. `tenant-modules` joins core's `TenantAuthorization::INPUT_NAMES` and the edge's `tenant_policies::INPUT_NAMES`, so the edge's follower reloads the document on `kn.config.tenant-modules.changed.<tenantId>` and its `reloaded` deliveries (rule 3). The transactions that change the served set, and only those (install, upgrade, uninstall, enable, disable, and a notice settle that changes `status`), also advance the tenant's `authz_revision` (spec p2/14), last in the transaction, so spec p2/14's refresh of a document behind its head covers module routes (C9). As on every authorization change, the tenant's record writes in flight then fail with spec p2/14's retryable `503`. A settle that changes only `acknowledged_version` or `last_error` advances nothing. The edge deploys first: until core serves the member, a document without it loads as `[]`. The edge runs `check_set` on the member (C4). A member it refuses is refused on its own: the rest of the document loads, every request under the tenant's module prefix answers `503 SERVICE_UNAVAILABLE`, the refusal is logged and counted (`kn_edge_module_routes_refused_total`, no tenant label), and each reload checks the member again. A document whose other members fail is refused whole, as today. | no | One feed per tenant that the edge already follows, with its revision, its reload and its failure rule. A module route belongs to one tenant, so it travels with that tenant's policies, never in the platform table every pod loads for every tenant. A module route set the edge's kn-routes refuses (a newer edge than the core that wrote it) must not close the tenant's own API |
| C9 | **The handler `module-routes`.** kn-routes' `Handler` gains `module-routes`, and core's route table gains `core.modules.routes`: `base: root`, `tenant: true`, path `/modules/**`, `target: {handler: module-routes}`, `auth: public`, `cors: edge`, every method. kn-routes `validate` allows one `module-routes` route, `tenant: true`, with a path ending in `/**`. At the pipeline's route step (step 7), a request that matches it is decided against the tenant document's `moduleRoutes`, which the edge holds in memory for every tenant (spec p2/14), and the matched derived route is the route for every later step. In this order: (a) a CORS preflight (`OPTIONS` with `Origin` and `Access-Control-Request-Method`) is answered by step 8 on `core.modules.routes` itself, before any match: every derived route's `cors` is `edge`, and the preflight's answer comes from the CORS settings, not the route; (b) a request with no credential (no `Authorization` and no `kn.bearer.` entry) that no `public` derived route matches by path and method is `401 UNAUTHORIZED`; (c) no derived route matches the path and method: `404 NOT_FOUND`, a method miss included (R2: no `405` and no `Allow` under the module prefix). A miss for a request with a credential refreshes once when the document is behind its head, as a deny does (spec p2/14), and only after the credential verifies, authenticated as a `required` `http` route would be: a request without a verified credential never drives an `authz-head` call. So a signed-in caller reaches a route as soon as its install's apply commits. `modules` joins `core_model::ui_routes::RESERVED_FIRST_SEGMENTS`, so no tenant page takes the segment, and `kn migrate` gains the step `warn-ui-routes-on-reserved-segments`, which warns about each `ui-routes` row whose first segment is reserved (today's `warn-tenants-on-edge-segments` checks slugs only). (Amended 2026-11-13 by spec [p4/14](14-isolated-module-ui.md) C3: `module-ui` joins the reserved first segments, for the isolated file route.) | yes | Rule 7: edge routes come from the registry, never a hand-kept list; the one platform row reserves the segment and hands the rest to registry data. An anonymous caller learns nothing about what a tenant installed beyond its public routes (R2): a `401` for every non-public path, a `404` for a method miss, and a preflight answered without a match |
| C10 | **The derived route through the pipeline.** Every step of spec p1/10's pipeline applies to it as to a table route. **Preauth** (spec p2/18) runs before the tenant is known and sees `core.modules.routes`; it treats a match of the `module-routes` handler as a route that authenticates a PAT, so a `klt_` token spends `pat-ip` on every module path (on a `public` route it spends on a token that is never looked up). A `required` route checks the credential and its `permission` (the route check, spec p2/14), and core checks `API_ACCESS` too (C13). **A module's principal token** (`amr` `service`) is refused on every derived route, as the `service-ws` refusal is (`403 FORBIDDEN`), and core refuses it again (C13): a module reaches another module only through slice 07's consented ports. *Amended by spec [p6/02](../p6/02-alerting-dispatch.md) C6:* the edge refuses a `service` token only when its `client_id` is `kn-module-host`, and core only when the assertion's `sub` is an install's principal, so a connected app's machine token (spec p5/08) reaches a route its `permissions` grant. A `public` route reads no credential. **Admission:** R10 is kept by configuration. The edge's `edge.rate-limit.ip-path-budgets` (spec p2/18) holds no rule by default, as every p2/18 budget, and one rule `{surface: app, pathPrefix: "/modules", …}` limits every tenant's module routes per client address (the path is slug-relative); kn-edge's operator guide gives it as an example. By default, C17's public cap keeps anonymous traffic from taking a tenant's other route calls. Authorization and cookies are removed, since `forwardCredentials` is `false`. The body cap is the route's `maxBodyBytes` (`413 PAYLOAD_TOO_LARGE`). The edge treats a module route as an API route: its own errors are JSON:API error documents, and the tenant's rate admission (spec p2/18) applies (`errors::is_api_target` also takes a second segment `modules`). API call counting (spec p2/06) counts `required` derived routes only: an anonymous call is not the tenant's use of the API, as p3/14's `/hooks` routes are not. A `ws` route takes the credential as the realtime socket does (spec p2/02 E2–E10: an access token in `Authorization` or one `kn.bearer.` subprotocol entry, the upgrade checked first, no extension, `cexp` and `cjti` signed). **An `sse` route takes access tokens only** (a PAT is `401`, as E3), and the edge's signer adds `cexp` and `cjti` on it as on a `ws` route (spec p2/02 E10, extended to `sse` routes; kn-service's verifier already accepts them whenever `amr` is `oidc`). No platform route is `sse` today. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C13: an acting `sse` route admits a PAT, signed with `cexp` and `cpid`, and core ends its stream on the `pid.<id>` marker; every other `sse` route still refuses a PAT. | yes | R3, R4, R10. A long-lived stream must end when its credential does; `cexp` and `cjti` are how core learns that without seeing the token, and the socket already uses them. Every principal holds `API_ACCESS` (spec p4/02 C15a), so without the refusal module A could make module B act with B's grants, outside any consent |
| C11 | **The `module` header profile**, seeded in `edge.response-headers` (kn-edge's package): `Content-Security-Policy: sandbox; default-src 'none'; frame-ancestors 'none'`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Strict-Transport-Security` as the `api` profile's, `Referrer-Policy: no-referrer`, `Permissions-Policy` as the `api` profile's, `Cross-Origin-Resource-Policy: same-origin`, `Cache-Control: no-store`, `Pragma: no-cache`. Spec p1/10's profile rule applies: the profile's headers replace the upstream's of the same name. A platform with a stored `edge.response-headers` value keeps its own profiles, and an unknown profile falls back to `api` (whose CSP has no `sandbox`): `kn migrate` warns when a stored value has no `module` profile, and the operator guide says to add it. | yes | R6. A module answers on the platform's origin, beside the user's session in the shell. A sandboxed, non-sniffed, uncached answer cannot run script as that origin, be framed or be read from another site, whatever the module sends |
| C12 | **The `Service` enum stays closed.** Derived routes target `kn-core`. The edge never resolves, connects to or signs for a module, and has no module upstream. These are corrected to point here: `kn-routes`' comment on `Service` ("The module host widens the list in Phase 3"), kn-core `crates/kn-core/src/tenancy.rs`'s comment that the slug check will read the table "when the module host writes routes", and spec p1/10's lines on the module host as a second writer and a widened enum. Spec p4/02 X5 (edge signing keys, a `signer` column) is withdrawn: one signer, core. | no | D1 |

### The route proxy

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **Core's route** `/{slug}/modules/{*rest}` (kn-core `module_routes`, one handler in core's explicit router, in the route-table snapshot). In order: (1) the `Kn-Assertion` is verified as on every route, and `amr` `service` is `403 FORBIDDEN` (C10); (2) a rest holding `%2F` or `%5C` (either case) is `400 INVALID_PATH` (the edge refuses dot segments already); (3) the replica's and the tenant's in-flight caps (C17) are taken, from the assertion's tenant, else `503 MODULE_BUSY` with `Retry-After: 1`, and they are held to the call's end; (4) one short `TenantTx` reads the install of `moduleId` and its served routes (C7's query) and commits before the call: no `active` install, or no route matching the rest and the method, is `404 NOT_FOUND`; (5) on a `required` route the principal holds `API_ACCESS` and the route's `permission` (core-authz, the principal's effective grants), else `403 FORBIDDEN`; on a `public` route the tenant's public cap is taken too (C17), else `503 MODULE_BUSY`; (6) a request `Content-Encoding` other than none or `identity` is `415 CONTENT_ENCODING_UNSUPPORTED`; (7) the cap is the smaller of the route's `maxBodyBytes` and `modules.routes.max-body-bytes`: a declared `Content-Length` over it is `413 PAYLOAD_TOO_LARGE` before a byte is read; the cap's bytes are reserved from the replica's `modules.routes.max-buffered-bytes`, else `503 MODULE_BUSY`; and the body is read under the route's `timeoutMs`, else `408 REQUEST_TIMEOUT`, and up to the cap, else `413`; (8) slice 04's call admission for the install (its breaker and egress policy) applies once slice 04 is built (X1); (9) the module call is made (C14). Nothing is called before (8) passes. | yes | R2, R3, R4. Core checks what the edge checked, from the database at the moment of the call: the edge's document may lag a disable by its reload, and disable is the kill switch (spec p4/03 C23). The body is held whole because the assertion signs its hash (spec p4/02 C10); the caps come before the read and the body, as p3/14's receiver takes its slot first, so slow anonymous uploads cannot hold a replica's memory |
| C14 | **The route call.** Through spec p4/02's call client, so its signing, principal token, `kn-egress` and redaction apply. `kn-egress` gains a streaming send (a deadline for the response head, an idle timeout between chunks, the byte cap counted while streaming, the address guard on each connection) and a WebSocket upgrade under the same policy and address pinning; the call client gains the streaming form beside `send` (C16, C18, C19). **URL:** `{baseUrl}/routes{rest}`, then `?` and the raw query when the request has one, byte for byte; `htu` is that URL, and spec p4/02 C9's refusals apply. **Method:** the request's. **Body:** the request body's bytes as received, never decoded or re-encoded; `hct` and `body_sha256` as spec p4/02 C8, C10. **Headers to the module, on a `required` route:** only `Content-Type`, `Accept`, `Accept-Language`, `If-Match`, `Idempotency-Key` and `Last-Event-ID` (a socket's subprotocols, C19). **On a `public` route:** every end-to-end request header except `Authorization`, `Cookie`, `Host`, `Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `X-Request-Id`, `Kn-*` (a caller's `Kn-Access-Token` included), `traceparent`, `tracestate`, `Content-Length`, `Transfer-Encoding`, `Expect`, `Accept-Encoding`, `TE`, `Trailer`, `Upgrade`, `Connection` and the headers it names, `Keep-Alive`, `Proxy-*`, `Range`, `If-Range`, `If-None-Match`, `If-Modified-Since` and `Sec-WebSocket-*`, so a provider's signature headers pass as received, whatever their names. Then the call client's own: the assertion, `Kn-Access-Token` on `http` and `sse` calls (none on `ws`, C19), `traceparent`, `Accept-Encoding: identity`, and `Idempotency-Key` when the caller sent one (signed as `idk`). **Claims:** spec p4/02 C8's, plus `route`: `{key, url}`, where `url` is the public URL the caller used (`{platform.public-base-url}` followed by the request target), and on a `public` route also `client`, the client address the edge resolved. `caller` is set on a `required` route (`{sub, user_type}`, no `source`) and absent on a `public` one. kn-protocol `module-call-assertion.v1` gains `route`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C10: on an acting route core checks the source credential and sends a delegated token for the caller as `Kn-Access-Token` in place of the principal token, and the `route` claim gains `actsFor: "caller"`. | yes (modules) | R5, R8, R11. A signed-in caller's browser headers and address are the user's, and a module installed by URL is untrusted (Q1): an allowlist sends what a route needs and nothing more, as the reference sent only the content type (`ExternalModuleProxy.java:104-107`). A public route's caller is a provider: its denylist forwards every signature scheme (Stripe, GitHub, Standard Webhooks, Svix and the rest) without a list of names to keep up, and `url` and `client` are what schemes that sign the URL or allowlist addresses need, without a forwarding header to spoof. Raw bytes fix today's re-encoding of binary bodies (§4) |
| C15 | **M14** (spec p4/02 → Module verification, a new check, with vectors): a call whose path is `{base path}/routes` or below it carries a `route` claim, and a call with a `route` claim has such a path; any other combination is `401`. A module treats a route call's body, query and headers as its caller's input: on a `public` route, as anyone's. | yes (modules) | A route call is the one module call whose content a caller chose, on a public route an anonymous one. Binding the claim to the path keeps a module's router from taking a route call for a lifecycle notice or an action (slices 03–05), and the reverse |
| C16 | **The module's answer.** **Status:** `2xx` and `4xx` pass. A `401` on a `required` route is `502 MODULE_CALL_REFUSED` (the module refused the platform's call; a `401` there would sign the user out of the shell). A `5xx` is `502 MODULE_ERROR` with `meta.status`, and its body is dropped. `1xx` (but a socket's `101`, C19) and `3xx` are `502 MODULE_RESPONSE_INVALID` (`meta.reason: "STATUS"`). **Headers to the caller:** only `Content-Type`, `Content-Length`, `Content-Disposition`, `Content-Language` and `Retry-After`; every other module header is dropped (`Set-Cookie`, `Location`, `Access-Control-*`, `Cache-Control` among them). **Media type:** a non-empty body needs a `Content-Type` whose essence (type and subtype, lower case, parameters ignored) is in `modules.routes.response-media-types`, else `502 MODULE_RESPONSE_INVALID` (`CONTENT_TYPE`). The setting's schema refuses `text/html`, `application/xhtml+xml`, `image/svg+xml`, every `xml` type, every `javascript` type and `text/css`. `text/event-stream` is required on an `sse` route's `2xx` and refused on any other answer. **Disposition:** for every media type but the JSON types, `text/plain`, `text/event-stream` and the image types, core sends `Content-Disposition: attachment`, keeping the module's `filename` parameter when it gave one. **Encoding:** a `Content-Encoding` other than `identity` is `502 MODULE_RESPONSE_INVALID` (`CONTENT_ENCODING`). **Size:** an `http` answer's body is capped by `modules.routes.max-response-bytes`; a `Content-Length` over it is `502 MODULE_RESPONSE_INVALID` (`TOO_LARGE`) before anything is sent, and a body that passes it while streaming is cut (the response is aborted, never completed). The body streams to the edge as it arrives. A `public` route's caller gets the body too (today it got the status only), so a module can answer a provider's verification challenge. | yes | R6, R8. Today every answer is forced to JSON and a module cannot serve a CSV export or a PDF; an allowlist of types with C11's sandbox lets it, without letting it serve a page that runs on the platform's origin. A module's `401` reaching the shell would loop the user through sign-in (Pitfalls: an authenticated API call that answers `401`) |
| C17 | **Limits and errors.** **Deadline:** an `http` call ends at the route's `timeoutMs` after the body is read (C13 (7)), connection, request and the whole answer included; before the status line that is `504 MODULE_TIMEOUT`, after it the response is aborted. A stream waits `timeoutMs` for its status line or handshake (`504`), then C18 and C19 apply. **Caps**, per core replica, counted while a call is open: `modules.routes.max-in-flight` (default 512) and `modules.routes.max-in-flight-per-tenant` (default 64) for every route call; `modules.routes.max-in-flight-public-per-tenant` (default 16) for a tenant's `public` route calls, within its 64; `modules.routes.max-streams` (default 1024) and `modules.routes.max-streams-per-tenant` (default 64) for open streams; and `modules.routes.max-buffered-bytes` (default 268435456) for the request bodies being read and held. A call over any is `503 MODULE_BUSY` with `Retry-After: 1`. **Failures:** a call that cannot be made is `502 MODULE_UNREACHABLE` with `meta.reason` `CONNECT`, `TLS`, `BLOCKED` (refused by `kn-egress`) or `RESET`; spec p4/02's `MODULE_SIGNING_UNAVAILABLE` and `MODULE_TOKEN_UNAVAILABLE` are `503` with `Retry-After: 1`; `MODULE_CALL_INVALID` is `400 INVALID_PATH`. No answer carries the module's address, its body on an error, or a header value. | yes | R6, R7, rule 8. One replica's caps keep one tenant, one slow module or anonymous callers from holding every connection and every byte a replica has; the edge's rate admission (C10) bounds the rest across replicas |
| C18 | **SSE.** On an `sse` route, after a `2xx` with `text/event-stream`, core passes each chunk on as it arrives, unbuffered. The stream ends at the earliest of: the module closing it; no byte from the module for `modules.routes.stream-idle-timeout-ms` (default 300000); `modules.routes.stream-max-seconds` (default 3600) after it opened; the caller's credential expiry (`cexp`) or its revocation marker (`j.<cjti>`, through core's realtime revocation view, spec p2/02); any check of C20 failing; core's shutdown. Core ends it by closing the response, and the client reconnects with `Last-Event-ID`, which C14 forwards. | yes | README row 06: streaming passes through. A stream must not outlive the credential, the grants, the install or the route that admitted it |
| C19 | **WebSocket.** The edge tunnels the socket to core (spec p2/02 E8). Core opens the module's socket first, then answers the caller: a `GET` handshake to `{baseUrl}/routes{rest}` through `kn-egress`'s upgrade (C14), signed with the assertion (`htm` `GET`, `htu` with the base URL's `https` scheme, the empty body's hash, `route` and `caller`), with no `Kn-Access-Token` and no extension, offering the caller's subprotocol entries (the `kn.bearer.` one never reaches core, E9). Core checks the module's answer as RFC 6455 §4.1 has a client do: a `101` with a wrong `Sec-WebSocket-Accept`, a subprotocol the caller did not offer, or any extension is `502 MODULE_RESPONSE_INVALID` (`HANDSHAKE`). A valid `101` and its chosen subprotocol become core's `101` to the caller; any other module answer is mapped by C16 and sent as an ordinary response. Core then relays messages both ways, each leg with its own framing, pings and pongs; a message over `modules.routes.ws-max-message-bytes` (default 1048576) closes both legs with `1009`. The socket ends at the earliest of: either side's close, whose code and reason core passes to the other; `stream-idle-timeout-ms` without a message either way; `stream-max-seconds`; `cexp` or the revocation marker, which close the caller's leg with `4001` as the realtime socket does (spec p2/02); C20's install and route checks failing, `1001`, and its caller checks failing, `4001`; core's shutdown, `1012`. | yes | README row 06. A socket can last an hour and a principal token fifteen minutes, and a module never keeps a token past its call (spec p4/02 M13): a socket gets none. A module that needs the API while a socket is open does that work through its actions (slice 04) |
| C20 | **Streams end with what admitted them.** Core registers each open stream on its own replica with its tenant, install, route and caller, and checks them again, ending every stream that fails within 2 s, as the realtime socket does (spec p2/02): on `kn.config.tenant-modules.changed.<tenantId>` (`ConfigChanged`, rule 3), its install is `active` and its route still served unchanged; on `kn.inval.principal.<userId>` and on any `ConfigChanged` of the tenant, its caller is `ACTIVE` and holds `API_ACCESS` and the route's permission; a tenant that is no longer routable ends all its streams; a `reloaded` delivery checks every stream of the replica again. Disable, uninstall, a failed notice, an upgrade that drops or changes a route, and a caller who loses the grant all reach open streams. | no | Disable is the kill switch (spec p4/03 C23), and a stream is the one module call that outlives its request; its caller's grants can change while it is open |

### Observability and settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **Metrics and traces.** `kn_module_route_calls_total{outcome, kind, auth}` (`outcome` is the answer's class or the error code), `kn_module_route_call_duration_seconds{kind}`, `kn_module_route_streams_open{kind}`, and the edge's existing request metrics for the derived routes under one route label, `module`. No label carries a tenant, a module id or a route key. A span records the route's kind, auth and the answer's status, never a body, a query, a header value or `rest`. A route call is not an audit entry; the edge's refusals are audited as on every route (spec p2/11), and spec p4/02's token issue records apply. | no | Label cardinality must not grow with tenants and installs. A route's query and body are its caller's data |
| C22 | **Settings** (core's package, platform scope, each with its range): `modules.routes.max-body-bytes` (1024–4194304, default 4194304), `modules.routes.max-response-bytes` (1024–67108864, default 16777216), `modules.routes.response-media-types` (default `application/json`, `application/*+json`, `text/event-stream`, `text/plain`, `text/csv`, `application/pdf`, `application/octet-stream`, `image/png`, `image/jpeg`, `image/gif`, `image/webp`; the schema refuses C16's types), `modules.routes.stream-idle-timeout-ms` (1000–3600000, default 300000), `modules.routes.stream-max-seconds` (60–86400, default 3600), `modules.routes.ws-max-message-bytes` (1024–16777216, default 1048576), C17's five call and stream caps (1–65536), and `modules.routes.max-buffered-bytes` (4194304–17179869184, default 268435456). kn-edge's `edge.response-headers` seed gains the `module` profile (C11). | yes (operators) | Rule 1: limits an operator tunes without a deploy. The ranges keep the edge's timeouts above core's (C3) |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| The paths `/api/modules/{moduleId}/x/**` and `/api/modules/webhooks/{tenantId}/{moduleId}` | C9: one module prefix per tenant, `/{slug}/modules/{moduleId}/…`, for routes and webhooks alike; the tenant comes from the URL's slug as on every tenant route. Guiding rule 1: no external path to keep. A tenant's clients and provider webhook endpoints move in its Phase 7 move (X6) | `ModuleHttpController.java:50`; `ModuleWebhookController.java:46`, `:65` |
| Manifest `routes[]` and `webhook.enabled`; the separate webhook call `/kelta/v1/webhooks` | C1: routes are package content (spec p4/01 C2), and a webhook is a `public` route, so one mechanism serves both | `ExternalModuleManifest.java:37-39`, `:59-61`; `ModuleHttpClient.java:51-52` |
| The webhook header allowlist by prefix (`x-`, `stripe-`, `signature`, `digest`, `content-type`, `user-agent`) | C14 forwards every end-to-end header but a fixed denylist; a prefix list misses schemes (`webhook-signature` passes only by luck, `svix-*` not at all) | `ExternalModuleProxy.java:50-56`, `:137-150` |
| Every answer forced to `application/json` | C16: an allowlist of types under C11's sandbox | `ModuleHttpController.java:139-144` |
| The body read as a UTF-8 string and re-encoded | reference bug, fixed by C14 (a §3 change): binary and non-UTF-8 bodies, and so their signatures, were corrupted | `ModuleHttpController.java:91`, `:117`; `.claude/docs/concerns.md:603-607` |
| A route with no permission for a signed-in caller | C1: every `required` route names its permission | `ExternalModuleProxy.java:100-103` |
| `DEGRADED` as a callable status | spec p4/03 C21's `status`; slice 04's breaker decides per call | `ExternalModuleInvoker.java:124-127` |

## 5. Open questions

None for Craig: no product decision is open. Design calls this spec makes, open to review:

- **D1. Core calls the module; the edge never does.** The README's sketch has the edge forward to
  a module as an upstream, with the `Service` enum opened to registry entries. That would put a
  tenant-chosen address, `kn-egress`, the module signing keys (spec p4/02 X5's second signer) and
  the principal-token client into the edge, which has no database, no vault and no egress guard
  today, and whose own upstreams are trusted plaintext services. Core already has all of them in
  one call client that every other module call uses (spec p4/02 C11), and the reference proxied in
  the worker too. The cost is one more hop for module traffic and core's connections held for a
  stream; C17's caps bound that. The edge still does what it does for every route: tenant, path,
  credential, permission, body cap, admission, headers.
- **D2. Routes per install, in the tenant document.** A tenant's module routes are tenant rows
  (C7) that reach the edge in the per-tenant document it already follows (C8), with that
  document's revision, read-your-writes and failure rule. Platform `edge_route` rows would need a
  tenant column on a platform table, written from a tenant apply (rule 4), and would grow every
  pod's platform table with every tenant's installs.
- **D3. `module-routes.json`, not `routes.json`.** The edge's `routes.json` is a platform file that
  only `kn migrate` reads, for distribution modules. A module installed per tenant declares a much
  smaller shape (C1), and a separate name means neither reader can take one file for the other.
- **D4. `required` with a permission, or `public`; nothing in between.** No `optional` (a module
  that serves both is two routes) and no `guest` (spec p2/25 keeps guest admission to core's
  routes). `API_ACCESS` is allowed as a permission, with a disclosure (C5), for a route every API
  user may call.
- **D5. A narrow answer under a sandbox, not forced JSON.** C16's allowlist of statuses, headers
  and media types, with C11's profile, lets a module serve exports and files while nothing it
  sends can set a cookie, redirect, run a script on the platform's origin or be cached.
- **D6. The install is read per call, not cached.** One indexed read in a short `TenantTx` makes a
  disable effective at its commit, with no cache to keep in step (rule 3). Streams, which outlive
  that read, end through the `ConfigChanged` handler (C20).
- **D7. Streams take access tokens only, and end with them.** `sse` and `ws` routes admit what the
  realtime socket admits and end at `cexp`, revocation or a lost grant (C18–C20). A server client that
  holds a PAT uses `http` routes. No derived route admits a module's own principal token (C10).
- **D8. Outside `/api`.** Module routes are the module's interface, not the platform's: rule 2's
  JSON:API binds `/{slug}/api/**`, and a module answers CSV, PDF or an event stream. The edge's and
  core's own errors on module routes are still JSON:API error documents (C10, C13).
- **D9. A signed-in caller's request reaches the module through an allowlist; a provider's through
  a denylist.** A `required` route's module gets the headers a route needs and the caller's id,
  never the user's browser headers or address (C14). A `public` route's caller is a provider whose
  signature scheme the platform cannot list, so it gets every end-to-end header and the client
  address, and the consent says so (C5).
- **D10. Anonymous callers learn only the public routes.** Under the module prefix an anonymous
  request is `401` unless a `public` route matches it, a method miss is `404`, and a preflight is
  answered before any match (C9).

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 04**: its call admission (the install's breaker, the per-install egress policy, the
  consented egress hosts) applies to route calls at C13 (8). No other module call path starts with
  `/routes` (C15).
- **X2. Slice 10**: `kn-module` gives routes typed handlers per `key` (the `route` claim), streams
  and sockets, checks M14, and offers raw-body access for webhook signature checks.
  `kn-conformance` adds: a route call without `route`, or a `route` claim on another path, is
  `401`; a route call's raw body verifies.
- **X3. Slice 12**: kn-billing's `module-routes.json`: `plans` and `me` (`GET`,
  `required`, `API_ACCESS`), `checkout-sessions` and `portal-sessions` (`POST`, `required`, a
  billing permission in its package), and `stripe-webhook` (`POST`, `public`).
- **X4. Slice 09**: the consent dialog lists routes with their disclosures, and the installed
  module's page shows each route's public URL.
- **X5. Slice 15**: `acceptance/gate/p4.yaml` lists `module-routes.spec.ts`.
- **X6. Phase 7** (`kn-migrate-from-kelta`): a tenant's clients of `/api/modules/{id}/x/…` and its
  providers' webhook endpoints move to `/{slug}/modules/{id}/…` during its move; each billing
  route's permission is consented at that install.

## 6. Test map

### Black-box (`acceptance/modules/tests/module-routes.spec.ts`, `forSlice('p4/06')`)

Cases marked † install a module and skip until slice p4/03 is built
(`test.skip(!sliceBuilt('p4/03'), …)`). They install a fixture module whose package holds a
`module-routes.json` and whose base URL is a space of the suite's module fixture, which records
each request, answers what the case serves at `routes/…`, and relays WebSocket messages. The
preflight case also needs `CORS_ORIGIN` (an origin the stack's CORS settings allow for tenant A, as
`acceptance/edge/`), the permission case `MEMBER_TOKEN`, and the isolation case `TENANT_B_*`.

| Rule | Test |
|---|---|
| C1, C2 | `module-routes.spec.ts › an invalid module-routes.json, a routes.json and a route-policies.cedar are refused at fetch` |
| R5, C14, C15 † | `module-routes.spec.ts › a route call reaches the module with its body, query and allowed headers, signed with route and caller claims and the principal token` |
| R3, R4, C10 † | `module-routes.spec.ts › a caller without the route's permission is refused and the module is not called` |
| C9, C10 † | `module-routes.spec.ts › an anonymous caller on a required route is 401 and the module is not called` |
| R8, R9, C14 † | `module-routes.spec.ts › a public route hands the raw body and headers to the module without a credential` |
| C11, C16 † | `module-routes.spec.ts › the module's status and allowed headers pass under the module header profile` |
| C16 † | `module-routes.spec.ts › a module 401 passes on a public route and is 502 on a required one` |
| R6, C16 † | `module-routes.spec.ts › a module 5xx, a redirect or a refused media type is 502` |
| C16 † | `module-routes.spec.ts › a download is served as an attachment` |
| R7, C17 † | `module-routes.spec.ts › a route that does not answer in time is 504` |
| C18 † | `module-routes.spec.ts › an sse route streams events as the module writes them` |
| C19 † | `module-routes.spec.ts › a ws route relays messages both ways with the module's subprotocol` |
| C19 † | `module-routes.spec.ts › a module handshake that picks a subprotocol the caller did not offer is 502` |
| R2, C7, C9 † | `module-routes.spec.ts › a disabled install's routes are 404 until it is enabled again` |
| C5 † | `module-routes.spec.ts › an uninstalled module's routes are 404` |
| C8 † | `module-routes.spec.ts › another tenant reaches none of a tenant's module routes` |
| R2, C9 † | `module-routes.spec.ts › an unknown module, route or method is 404, and an anonymous caller is 401 unless a public route matches` |
| C1, C9 † | `module-routes.spec.ts › a CORS preflight under the module prefix is answered by the edge` |
| C10, C13 † | `module-routes.spec.ts › a module's principal token is refused on a module route` |
| C10, C13 † | `module-routes.spec.ts › a body over the route's cap is 413 and the module is not called` |
| C13 † | `module-routes.spec.ts › an encoded request body is 415 and an encoded slash is 400` |
| C5 † | `module-routes.spec.ts › the plan lists each route for consent with a public route's disclosure` |
| C5 † | `module-routes.spec.ts › an unknown route permission is a blocker` |
| C6 † | `module-routes.spec.ts › an upgrade that opens a public route widens consent` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1, C4 | `kn_routes::module::tests::schema_vectors` (kn-protocol `module-routes.v1` examples), `::public_is_http_only`, `::ws_is_get_and_required`, `::permission_exactly_when_required`, `::ambiguous_routes_are_refused`, `::unparseable_patterns_are_refused` | kn-sdk-rust |
| C3, C12 | `kn_routes::module::tests::compile_derives_every_field` (target `kn-core`, owner, `cors`, profile, `forwardCredentials`, timeouts), `::the_root_path_is_the_prefix`, `::the_longest_module_id_and_key_validate` (a 63-character id and a 56-character key: owner and id pass `validate`); `kn_routes::validate::tests::module_owner_is_the_only_owner_with_a_colon` | kn-sdk-rust |
| C4 | `kn_routes::module::tests::check_set_refuses_a_route_outside_its_prefix`, `::check_set_refuses_two_installs_of_one_module`; `kn_routes::validate::tests::one_module_routes_handler_under_a_tenant_rest_path` | kn-sdk-rust |
| C2 | `core_modules::fetch::tests::invalid_module_routes_is_invalid_package_routes` (`meta.file`, `entry`, `pointer`), `::routes_need_a_base_url`, `::routes_json_and_route_policies_are_platform_content_in_any_fetched_version`; `core_modules::seed::tests::a_distribution_version_holds_no_module_routes` | kn-core |
| C5 | `core_modules::contributors::routes::tests::unknown_permission_is_a_blocker`, `::consent_entries_and_disclosures`, `::module_capability_unsupported_is_lifted_for_routes`; `kn_core::modules_it::routes::install_upgrade_uninstall_write_the_rows`, `::disable_and_enable_write_no_rows`, `::check_set_runs_in_the_apply` | kn-core integration |
| C6 | `core_modules::plan::tests::route_widening_table` (each kind that widens and each that does not) | kn-core |
| C7 | `kn_core::modules_it::routes::rls_scopes_rows_to_their_tenant`, `::served_set_is_active_installs_only` (`pending`, `failed`, `disabled` excluded) | kn-core integration |
| C8 | `kn_core::edge::it::tenant_document_carries_module_routes`, `::input_hash_covers_module_routes`, `::served_set_changes_advance_the_authz_revision` (install, upgrade, uninstall, enable, disable, a settle that changes `status`), `::a_settle_without_a_status_change_advances_nothing`; `core_authz::runtime::tests::tenant_modules_is_an_input`; `kn_edge_core::tenant_policies::tests::a_document_without_module_routes_loads_empty`, `::a_refused_module_route_set_keeps_the_rest_of_the_document` (module paths `503`, `/api/**` served), `::a_refused_module_route_set_is_checked_again_on_reload`, `::tenant_modules_changed_reloads_the_tenant` | kn-core, kn-edge |
| C9 | `kn_edge_core::routing::tests::module_routes_handler_matches_the_tenant_set`, `::a_path_or_method_miss_is_404`, `::an_anonymous_request_is_401_unless_a_public_route_matches`, `::a_preflight_under_the_module_prefix_is_answered_before_the_match`, `::a_miss_refreshes_once_only_after_the_credential_verifies` (no `authz-head` call without a verified credential); `core_model::ui_routes::tests::modules_is_reserved`; `kn_core::migrate::tests::warns_on_ui_routes_under_a_reserved_segment`; `kn_core::routes::tests::route_table` (`core.modules.routes`) | kn-edge, kn-core |
| C10 | `kn_edge_core::pipeline::tests::a_module_route_checks_its_permission`, `::a_pat_on_a_module_route_spends_pat_ip`, `::a_service_token_on_a_module_route_is_refused`, `::a_public_module_route_strips_credentials_and_takes_public_admission`, `::module_route_errors_are_json_api`, `::only_required_module_routes_are_counted`, `::an_sse_route_refuses_a_pat_and_signs_cexp_and_cjti` | kn-edge |
| C11 | `kn_edge_core::headers::tests::module_profile_replaces_upstream_headers`; kn-edge `package` seed test (the `module` profile); `kn_core::migrate::tests::warns_when_stored_response_headers_lack_the_module_profile` | kn-edge, kn-core |
| C13 | `kn_core::modules_it::route_calls::checks_run_in_order_before_any_call` (a recording server sees nothing for each refusal), `::caps_are_taken_before_the_read_and_the_body`, `::a_declared_length_over_the_cap_is_413_before_reading`, `::buffered_bytes_past_the_budget_are_module_busy`, `::a_slow_body_is_408`, `::a_service_principal_is_refused`, `::a_disable_committed_after_the_edge_matched_is_404`, `::api_access_and_the_permission_are_checked_again`, `::encoded_slashes_are_400` | kn-core integration |
| C14 | `kn_core::modules_it::route_calls::url_is_the_base_routes_rest_and_raw_query`, `::binary_body_is_sent_byte_for_byte`, `::required_routes_forward_only_the_allowlist`, `::public_routes_forward_all_but_the_denylist`, `::route_claim_url_and_client_only_on_public_routes`, `::caller_only_on_required_routes`, `::no_token_on_ws`; `kn_egress::tests::the_guard_holds_on_a_streamed_call`, `::the_guard_holds_on_an_upgraded_call`, `::a_streamed_call_counts_its_cap_and_idle_timeout`, `::an_upgrade_negotiates_http1_with_a_server_offering_h2` | kn-core integration, kn-sdk-rust |
| C15 | kn-protocol `module-call-vectors.json` (M14 cases); `kn_jose::verify::tests::module_call_vectors` | kn-protocol, kn-sdk-rust |
| C16 | `core_modules::route_answer::tests::status_mapping`, `::header_allowlist`, `::media_type_essence_and_suffixes`, `::disposition_is_forced_and_keeps_filename`, `::content_encoding_is_refused`; `kn_core::modules_it::route_calls::content_length_over_the_cap_is_502`, `::a_body_over_the_cap_is_cut` | kn-core |
| C17 | `kn_core::modules_it::route_calls::deadline_before_and_after_the_head`, `::caps_answer_module_busy`, `::public_calls_cannot_take_the_tenants_other_slots`, `::unreachable_reasons`, `::no_error_names_the_module_address` | kn-core integration |
| C18 | `kn_core::modules_it::streams::sse_is_unbuffered`, `::sse_ends_at_idle_max_cexp_and_revocation` | kn-core integration |
| C19 | `kn_core::modules_it::streams::ws_handshake_is_signed_without_a_token`, `::ws_refuses_a_bad_module_handshake` (accept key, subprotocol, extension), `::ws_relays_and_passes_close_codes`, `::ws_message_over_the_cap_closes_1009`, `::ws_ends_4001_at_cexp_and_on_revocation` | kn-core integration |
| C20 | `kn_core::modules_it::streams::disable_ends_open_streams_within_2s`, `::an_upgrade_that_drops_a_route_ends_its_streams`, `::losing_the_permission_ends_the_stream`, `::an_unroutable_tenant_ends_its_streams`, `::reloaded_rechecks_every_stream` | kn-core integration |
| C21 | `kn_core::modules_it::route_calls::metrics_carry_no_tenant_or_module_label`, `::metrics_record_each_calls_values` (each call's `outcome`, `kind` and `auth`, one duration per call by kind, the open-stream gauge up and back to zero, read through an in-memory exporter), `::spans_carry_no_query_body_or_header_value`; kn-edge `module_route_metrics::module_routes_record_their_values_under_the_module_label` (`kn_edge_requests_total` and `kn_edge_request_duration_seconds` under `module`, a miss under `core.modules.routes`, `kn_edge_module_routes_refused_total` once per refused member) | kn-core integration, kn-edge |
| C22 | `core_settings::seed::tests::module_route_settings_ranges`, `::response_media_types_refuse_active_content` | kn-core |
| C9, C10, C14, C19 | `kn/tests/modules.rs › a_module_route_through_the_edge_reaches_a_recording_module` (`kn serve`: http, sse and ws, the socket tunnelled through the edge's listener to a module whose TLS offers `h2` and `http/1.1`: its handshake negotiates `http/1.1`, every other call offers no protocol) | kn integration |

## 7. Contracts touched

kn-protocol:

- `schemas/module/module-routes.v1.schema.json` (C1), with `examples/valid/` and
  `examples/invalid/` vectors for each refusal; `npm run check` runs them, and refuses a
  distribution module's `module-routes.json` (C2).
- `schemas/internal/edge-route.v1.schema.json`: `handler` gains `module-routes` (C9), and `owner`'s
  pattern also accepts `module:<moduleId>` (C3), as kn-routes' owner rule does.
- `schemas/internal/tenant-edge-route-policies.v1.schema.json` (served by
  `openapi/internal/edge.yaml`): the tenant document's `moduleRoutes` (C8), an array of
  `edge-route.v1` routes.
- `schemas/modules/module-call-assertion.v1.schema.json`: the `route` claim (`key`, `url`,
  `client`; C14). `schemas/modules/module-call-vectors.json`: M14's cases. `module/openapi.yaml`:
  "Routes" (the call path, the `route` claim, C16's answer rules) and M14 under "Authenticating
  the platform".
- `schemas/internal/kn-assertion.v1.schema.json`: `cexp` and `cjti` described for `sse` routes as for `ws` (C10).
- `errors.yaml`: `CONTENT_ENCODING_UNSUPPORTED` (415), `REQUEST_TIMEOUT` (408), `MODULE_BUSY` (503),
  `MODULE_TIMEOUT` (504), `MODULE_UNREACHABLE` (502, `meta.reason`), `MODULE_ERROR` (502,
  `meta.status`), `MODULE_RESPONSE_INVALID` (502, `meta.reason`: `STATUS`, `CONTENT_TYPE`,
  `CONTENT_ENCODING`, `TOO_LARGE`, `HANDSHAKE`), `MODULE_CALL_REFUSED` (502); `INVALID_PACKAGE`'s
  `meta.problem` gains `ROUTES` (`meta.entry` `module-routes.json`, and `meta.pointer` into it when
  one entry is at fault) and its `PLATFORM_CONTENT_NOT_ALLOWED` covers `routes.json` and
  `route-policies.cedar` in any fetched or registered version; `MODULE_CAPABILITY_UNSUPPORTED` names
  `module-routes.json`.
- The plan document (spec p4/03 Annex B): the `route` capability and its `disclosure`; `widened`'s
  `file`.
- Settings: C22's definitions in core's package; the `module` profile in kn-edge's
  `edge.response-headers` seed (and kn-core's vendored kn-edge package).
- Route rows: `core.modules.routes` in core's `routes.json`.

## 8. Docs to update

- kn-core `CLAUDE.md` (crate map: `module_routes`; security paths) and `docs/modules.md` (routes:
  the file, the contributor, the proxy, streams, sockets, the answer rules), `docs/errors.md`.
- kn-edge `CLAUDE.md` (the `module-routes` handler, `moduleRoutes` in the tenant document, the
  `module` profile, `cexp`/`cjti` on `sse`).
- kn-sdk-rust `CLAUDE.md` (`kn-routes`' `module` module, handler and owner rule; `Service` stays
  closed; `kn-egress`'s streaming send and WebSocket upgrade).
- kn-edge's operator guide: the `ip-path-budgets` rule for `/modules` (C10) and the `module`
  profile for a stored `edge.response-headers` value (C11).
- The comments C12 corrects: kn-sdk-rust `kn-routes`' `Service`, kn-core `tenancy.rs`.
- kn-dev `CLAUDE.md` rule 10's list gains kn-core `crates/kn-core/src/module_routes.rs`,
  `module_routes/` and `crates/kn-core/src/edge/internal.rs`, and kn-sdk-rust `crates/kn-routes/`
  (this PR), with `.github/CODEOWNERS` in the code PRs.
- Spec p1/10 (the module host as a second writer, the enum it widens), spec p2/02 E10 (`cexp` and
  `cjti` on `sse` routes), spec p4/01 C8 (`module-routes.json`, platform content), spec p4/02 X5
  (withdrawn), C8 and C11 (the `route` claim, route calls in the token list) and its module checks
  (M14), spec p4/03 C10, X4 and C23 (the `authz_revision` advance in enable and disable, C8):
  each with a pointer here (this PR).
- `specs/p4/README.md`: row 06 (the spec link, the design: core calls the module, the enum stays
  closed), design call 7, the waves (06 after 03), "Carried from earlier phases" (spec p1/10's
  line) (this PR).
- `inventory/features.yaml`: `core.modules.invocation` notes `planned: slice p4/06` and lists this
  suite file; it stays yellow until slices 04 and 11 build the rest. This status line.

## 9. Review

The reviewer bot reviewed this spec on 2026-11-11 (kn-dev#519, its review comment, then the
dispositions comment): 1 blocker, 12 major and 15 minor findings, each checked against origin/main
of kn-core, kn-edge, kn-sdk-rust and kn-protocol and the reference at `f0d4278`. Every finding is
taken; where the reviewer offered two fixes, the answer names the one taken.

| Finding | Answer |
|---|---|
| B1 the whole body is read before any cap | C13 reordered: the caps (3) before the install read (4) and the body (7); a declared `Content-Length` over the cap is `413` before reading; the body's bytes are reserved from the new `modules.routes.max-buffered-bytes` (C17, C22) and read under the route's `timeoutMs` (`408 REQUEST_TIMEOUT`); tests `caps_are_taken_before_the_read_and_the_body`, `a_declared_length_over_the_cap_is_413_before_reading`, `buffered_bytes_past_the_budget_are_module_busy`, `a_slow_body_is_408` |
| M1 `module:<id>` breaks kn-routes' owner rule | C3: kn-routes' owner rule and `edge-route.v1`'s `owner` pattern accept `module:<moduleId>` (§7); test `the_longest_module_id_and_key_validate` |
| M2 preauth never spends `pat-ip` on module routes | C10: preauth treats a `module-routes` handler match as a PAT-authenticating route; test `a_pat_on_a_module_route_spends_pat_ip` |
| M3 public routes have no default rate limit and share the tenant cap | C17: `modules.routes.max-in-flight-public-per-tenant` (default 16) inside the tenant's 64; C10: R10 is kept by configuration, one `ip-path-budgets` rule for `/modules` in kn-edge's operator guide (§8), off by default as every spec p2/18 budget; test `public_calls_cannot_take_the_tenants_other_slots` |
| M4 kn-egress cannot stream or upgrade; a security path missing | C14: `kn-egress` gains a streaming send and a WebSocket upgrade under the same guard, and the call client a streaming form; the status line and §8 name `crates/kn-egress`; tests `the_guard_holds_on_a_streamed_call`, `the_guard_holds_on_an_upgraded_call`, `a_streamed_call_counts_its_cap_and_idle_timeout` |
| M5 a module's principal token can call another module's routes | C10, C13 (1): `amr` `service` is `403` on every derived route, at the edge and in core; D7; black-box `a module's principal token is refused on a module route`, tests `a_service_token_on_a_module_route_is_refused`, `a_service_principal_is_refused` |
| M6 streams outlive a lost grant and ignore `reloaded` | C20 rewritten as the realtime socket's checks: `kn.inval.principal.<userId>` and the tenant's `ConfigChanged` recheck the caller (`ACTIVE`, `API_ACCESS`, the permission), an unroutable tenant ends its streams, `reloaded` rechecks all; C18, C19 point there; tests `losing_the_permission_ends_the_stream`, `an_unroutable_tenant_ends_its_streams`, `reloaded_rechecks_every_stream` |
| M7 advancing `authz_revision` on every `tenant-modules` event | C8: the second fix. Only the transactions that change the served set advance it, last in the transaction; in-flight record writes then fail with spec p2/14's retryable `503`, as on every authorization change; a settle without a `status` change advances nothing. Spec p4/03 C23 is amended. A separate stamp would need a second head the edge compares, for changes as rare as installs |
| M8 one refused module route set closes the tenant | C8: the `moduleRoutes` member is refused on its own; module paths answer `503`, the rest loads, each reload checks again; tests `a_refused_module_route_set_keeps_the_rest_of_the_document`, `a_refused_module_route_set_is_checked_again_on_reload` |
| M9 a CORS preflight answers `405` | C9 (a): a preflight under the module prefix is answered by step 8 on `core.modules.routes` before any match (its answer comes from the CORS settings, so it reveals no install); black-box `a CORS preflight under the module prefix is answered by the edge`, test `a_preflight_under_the_module_prefix_is_answered_before_the_match` |
| M10 `meta.file` is the package document's path | C2: `meta.file` the package document, `meta.entry` `module-routes.json`, `meta.pointer` into it; §7; the fetch case asserts `entry` |
| M11 a signed-in caller's headers and address reach the module | C14: an allowlist on `required` routes (`Content-Type`, `Accept`, `Accept-Language`, `If-Match`, `Idempotency-Key`, `Last-Event-ID`), the denylist on `public` ones, `route.client` on `public` routes only; C5's public disclosure says the module receives the caller's address and headers; D9; the call case asserts a custom header is dropped |
| M12 an anonymous caller can list a tenant's installs | C9 (b), (c): an anonymous request is `401` unless a `public` route matches path and method; a method miss is `404` (R2 now names it); a miss refreshes only after a credential verifies; D10; black-box `an unknown module, route or method is 404, and an anonymous caller is 401 unless a public route matches` |
| m1 R8 misdescribes the reference | R8 reworded (the caller's credential never reaches the module; the caller got the status and no body, `ModuleWebhookController.java:81-82`); C16 records that a public caller now gets the body |
| m2 R5, R11 citations | Fixed: `ExternalModuleInvoker.java:144-165`, `ModuleHttpClient.java:159-166` |
| m3 `routes[].mount` does not exist at `f0d4278` | The row is dropped from §4 |
| m4 `MODULE_FILES` does not exist | C2: "a new `MODULE_FILES` beside `EDGE_FILES`" |
| m5 the slug step cannot warn about a page | C9: the new step `warn-ui-routes-on-reserved-segments` over `ui-routes`; C12 corrects `tenancy.rs`'s comment; test `warns_on_ui_routes_under_a_reserved_segment` |
| m6 routes on a version without a base URL | C2: `ROUTES` ("Routes need a base URL"); test `routes_need_a_base_url`; the fetch case checks it |
| m7 `Last-Event-ID` as a response header | Dropped from C16 |
| m8 the `module` profile and a stored `edge.response-headers` | C11: `kn migrate` warns when a stored value lacks it; the operator guide says to add it (§8); test `warns_when_stored_response_headers_lack_the_module_profile` |
| m9 anonymous calls counted as API use | C10: only `required` derived routes are counted; test `only_required_module_routes_are_counted` |
| m10 `edge/internal.rs` missing from rule 10 | Added to CLAUDE.md rule 10 and §8 |
| m11 the verifier change does nothing | `crates/kn-service/src/assertion.rs` and its test dropped; C10 says the edge's signer adds the claims and the verifier already accepts them |
| m12 C12 has no test | §6 maps C3, C12 to `compile_derives_every_field` (target `kn-core`); §8 lists the comments C12 corrects |
| m13 the upgrade case races the edge's reload | The case waits for `202` with `until` within 15 s; C6 says an anonymous caller may meet the old route until the reload |
| m14 the invalid-answer case skips `meta.reason` | The case asserts `STATUS` and `CONTENT_TYPE` |
| m15 core does not check the module's handshake | C19: a wrong `Sec-WebSocket-Accept`, an unoffered subprotocol or an extension is `502 MODULE_RESPONSE_INVALID` (`HANDSHAKE`, §7); black-box `a module handshake that picks a subprotocol the caller did not offer is 502`, test `ws_refuses_a_bad_module_handshake` |

## 10. As built

What the build changed or left, each with its reason (2026-11-12).

Not built or not verified (each closed 2026-12-06 unless it says otherwise):

- ~~**`kn/tests/modules.rs`** is not written.~~ Done (kn-dev #538, after the monorepo made the
  pins moot): `a_module_route_through_the_edge_reaches_a_recording_module` installs a module
  through the public API of `kn serve` and calls its `http`, `sse` and `ws` routes through the
  edge to a recording HTTPS module.
- ~~**The black-box cases have not run.**~~ Done: `module-routes.spec.ts` runs in the Phase 4
  gate's `kn-modules` entry (`acceptance/gate/p4.yaml`, and every later phase's list).
- ~~**No run through a real edge and a real module.**~~ Done: the `kn` test above runs every kind
  through the edge's listener and core's proxy, the socket's tunnel included. `kn-egress`'s
  `upgrade` no longer relies on the HTTP client leaving ALPN unset: its TLS handshake now offers
  `http/1.1` alone (reqwest sets no ALPN on a preconfigured TLS config), so a module behind an
  ordinary HTTPS server that offers `h2` first still agrees on the protocol a WebSocket runs on.
  Tested in `kn_egress::tests::an_upgrade_negotiates_http1_with_a_server_offering_h2` (the server
  offers `h2` and `http/1.1`; the upgrade negotiates `http/1.1`, the socket echoes, and an
  ordinary send offers nothing) and in the `kn` test, whose module now offers both: the socket's
  connection negotiates `http/1.1` and every other call none. Nothing failed before the change;
  it removes the dependence on a client default.
- ~~**Metrics tests assert names and label sets**, not exported values.~~ Done: both now read
  values through `opentelemetry_sdk`'s in-memory exporter.
  `kn_core::modules_it::route_calls::metrics_record_each_calls_values` checks one
  `kn.module.route.calls` sample per call by `outcome`, `kind` and `auth` (`2xx`, `4xx`, a refusal's
  code, `1xx` for a socket), one `kn.module.route.call.duration` sample per call by kind, and
  `kn.module.route.streams.open` at one per open `sse` stream and socket and back to zero after
  they end. It installs the global meter provider before core is wired, so it relies on nextest's
  process per test. kn-edge's `module_route_metrics` (a test binary of its own, so its global
  provider is safe under any runner) checks `kn_edge_requests_total` and
  `kn_edge_request_duration_seconds` under the label `module` for a derived route, and
  `kn_edge_module_routes_refused_total` once for a refused member. A path under the module
  prefix that matches no derived route is counted under the table route that matched,
  `core.modules.routes`: no derived route answered it, and the label still names no tenant or
  module.
- **`stream-max-seconds`' 60 s floor is not waited out in a test**, and stays so: the setting's
  minimum is 60 s, so a test of its end would hold a stream open for a minute in every run. On an
  `sse` stream the bound is the same deadline as `cexp` (`until` is the earlier of the stream's
  start plus `stream-max-seconds` and the credential's expiry, one timer), and that timer's end is
  tested over the wire (`sse_ends_at_idle_max_cexp_and_revocation`). On a socket it is its own
  arm of the relay's `select!` beside `cexp`'s, closing `1001` where `cexp` closes `4001`;
  `ws_ends_4001_at_cexp_and_on_revocation` tests the `cexp` arm, and the life arm is the same
  `sleep_until` on a different instant.
- ~~**The X2 hand-off to slice 10** and **X5**.~~ Done: spec p4/10 C30's `auth.route-claim-missing`,
  `auth.route-claim-elsewhere`, `route.raw-body`, `route.answer-media`, `route.sse-stream` and
  `route.ws-handshake` (kn-conformance), and the gate list above.

Changed from the text above:

- **C1, C2.** kn-protocol's vectors are in `schemas/module/examples/module-routes/`. A `ROUTES`
  problem also carries `meta.constraint`: the schema keyword, or `notAllowed`, `unique`, `path`,
  `ambiguous`; a residual route-table rule reports `table`. A stored version is parsed at plan,
  not rechecked: one stored before this slice that holds `routes.json` is the blocker
  `PACKAGE_TYPE_NOT_ALLOWED`, and an invalid stored `module-routes.json` is the blocker
  `INVALID_PACKAGE` (`ROUTES`).
- **C4.** `check_set` takes the tenant's installs (module id and routes), since a flat list cannot
  show two installs of one module, and refuses any route that is not exactly what `compile`
  derives. The edge runs `check_document` on the flat `moduleRoutes`, grouped by owner; it cannot
  see two installs whose keys do not collide. A `check_set` refusal in the apply answers `500`.
- **C5.** The contributor uses two package hooks added to the `Contributor` trait (`plan_package`,
  `apply_package`, on install and upgrade). Consent capabilities are ordered actions, jobs, routes
  (slice 04's come first), and that order is in the plan digest.
- **C7.** `tenant_module_route` (migration `0076`) also has `created_at`, as the catalog convention
  requires.
- **C8.** `tenant-modules` is an input name that reaches the follower but is not a compiler input:
  the bundle rebuilds through the explicit `authz_revision` advance, and a `tenant-modules` event
  without one only revalidates. The schema's `moduleRoutes` is optional (the edge deploys first).
- **C9.** The edge matches on the last loaded document while a tenant's snapshot is closed, so a
  public webhook is not `503` during every reload (`required` routes still need a usable snapshot
  at the route check, and core reads the install again); a tenant with no document yet is `503`
  with `Retry-After: 1`. After the credential verifies the edge matches again before it asks
  `authz-head`. A preflight is answered (`204`) even when the member is refused: (a) comes first.
- **C10.** The PAT refusal and `cexp`/`cjti` apply to every `sse` route, derived or not.
  `is_api_target` takes any second segment `modules`, so the tenantless `/ui/modules/…` (spec
  p4/08) gets JSON:API edge errors too. The client address reaches core as the assertion's `cip`
  claim; core takes `route.client` from it, never from a forwarding header.
- **C11.** The warning is its own migrate step, `warn-response-headers-without-module-profile`.
- **C13 (8).** Built with slice 04's admission (`core_modules::admission::admit`, outcomes recorded
  through its health monitor): an open breaker is `503 MODULE_UNAVAILABLE` and a base URL that is
  not the consented one is `503 MODULE_NOT_CONSENTED` (spec p4/04's codes). The service's global
  body limit applies before the route's cap. A process without the call client answers
  `503 MODULE_SIGNING_UNAVAILABLE`.
- **C14, C15.** `traceparent` is not sent on a route call. `CallClaims::bind` does not enforce M14;
  core checks the claim against the path before it signs. M14 runs after M12, so a refused call's
  `jti` is recorded.
- **C16.** An answer with a refused media type and no `Content-Length` is `502` without reading the
  body; only a declared `0` or a `204` counts as empty. `modules.routes.response-media-types`
  refuses active types through the setting check `passive-media-types`, not schema keywords.
- **C19, C20.** The idle and life limits close a socket with `1001`. A stream check that cannot run
  (a busy database, authorization converging) retries every 100 ms and the stream ends after 2 s
  unchecked. `stream-max-seconds` shares one timer with `cexp`.
- **p4/03 C23.** Enable does not rerun the routes plan check: C23's list does not include it.
- **§7.** `core.modules.routes` is in kn-core's `metadata/system/routes.json` only; kn-protocol
  holds no copy of core's routes and tests that the row validates.

## Annex A — `module-routes.json`

```json
{
  "formatVersion": 1,
  "routes": [
    { "key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS" },
    {
      "key": "checkout-sessions",
      "path": "/checkout-sessions",
      "methods": ["POST"],
      "auth": "required",
      "permission": "ACC_BILLING__CHECKOUT",
      "timeoutMs": 15000,
      "maxBodyBytes": 8192
    },
    { "key": "invoice-pdf", "path": "/invoices/*/pdf", "methods": ["GET"], "auth": "required", "permission": "ACC_BILLING__VIEW" },
    { "key": "events", "path": "/events", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS", "kind": "sse" },
    { "key": "live", "path": "/live", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS", "kind": "ws" },
    { "key": "stripe-webhook", "path": "/webhooks/stripe", "methods": ["POST"], "auth": "public", "maxBodyBytes": 524288 }
  ]
}
```

The derived route of `stripe-webhook` for module `acc-billing` (C3):

```json
{
  "id": "module.acc-billing.stripe-webhook",
  "owner": "module:acc-billing",
  "base": "root",
  "tenant": true,
  "path": "/modules/acc-billing/webhooks/stripe",
  "methods": ["POST"],
  "target": { "service": "kn-core" },
  "auth": "public",
  "kind": "http",
  "timeouts": { "readMs": 35000 },
  "maxBodyBytes": 524288,
  "cors": "edge",
  "responseHeaders": "module"
}
```

A request `POST /{slug}/modules/acc-billing/webhooks/stripe?x=1` becomes the route call
`POST {baseUrl}/routes/webhooks/stripe?x=1`, whose assertion carries `route: {key:
"stripe-webhook", url: "{platform.public-base-url}/{slug}/modules/acc-billing/webhooks/stripe?x=1",
client: "<address>"}` (a `public` route) and no `caller`.

## Annex B — The plan's route capability

```json
{
  "kind": "route",
  "key": "stripe-webhook",
  "path": "/modules/acc-billing/webhooks/stripe",
  "methods": ["POST"],
  "routeKind": "http",
  "auth": "public",
  "permission": null,
  "disclosure": "Anyone can call this route without signing in. The module answers it with its own grants, and receives each caller's address and request headers."
}
```

An upgrade that makes a route public adds to `consent.widened`:
`{"kind": "capability", "file": "module-routes.json", "pointer": "/routes/5", "before": {"auth": "required", "permission": "API_ACCESS"}, "after": {"auth": "public", "permission": null}}`.
