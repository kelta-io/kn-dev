# P8.07 — MCP OAuth discovery: protected-resource metadata, client ID metadata documents, resource-bound tokens (security)

> **Status:** ⚪ Draft, §5 answered (drafted 2026-12-01; Craig, 2026-12-01: "Accept your
> recommendations on Q1–Q5"). Waits for the reviewer bot on the spec.
> **Security slice**: its code PR touches security paths and waits for Craig's review (CLAUDE.md
> rule 10): all of `kn-identity/` (URL clients, the document fetch, `resource` at authorize and
> token, the consent additions, the grant and consent columns); all of `kn-edge/` (the metadata
> route, the challenge header, the resource audience); kn-core `crates/core-modules/` (the
> `oauthResource` flag, the internal resource read, the acting-route source rule) and
> `crates/core-authz/` if the `app` source rule lands there; kn-sdk-rust
> `crates/kn-service/src/assertion.rs` (the `rsrc` claim) and `crates/kn-routes/` (the flag's
> check); kn-protocol `modules/kn-mcp/` (the route flag, a new kn-mcp version). The PR body names
> the security paths it touches.
> **Repos (directories of the kn-dev monorepo):** kn-identity, kn-edge, kn-core, kn-sdk-rust,
> kn-protocol, kn-mcp (its package only), `acceptance/auth/`, `acceptance/platform-modules/`,
> `compose/` (one static test service) · **Extractor session:** p8/07 extraction, 2026-12-01 ·
> **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (as spec p5/14). Today's Kelta has no OAuth
> discovery for MCP: `kelta-mcp/…/auth/McpAuthFilter.java:351-382` answers a missing token with
> `WWW-Authenticate: Bearer` and nothing else, so every client pastes a PAT. The jobs come from
> the MCP specification, not from the reference.

Terms of earlier slices are used as defined there: endpoint, caller, tool catalog (spec p5/14);
delegated token, acting route, source (spec p5/01); app, user token, the `app` authentication
method (spec p5/08); consent step, consent row, withdrawal (spec p5/09); derived route, the tenant
document's `moduleRoutes` (spec p4/06); grant, refresh family, revoke procedure, marker (spec
p1/09b). `I` is a tenant's issuer, `{issuer base}/{slug}` (spec p1/09a C1). **MCP** is the Model
Context Protocol, revision `2025-11-25` → Authorization, which kn-mcp speaks (spec p5/14 C9); the
`2026-07-28` revision's authorization rules are the same for everything this spec builds, except
that it deprecates dynamic client registration and requires the client to check `iss` (RFC 9207),
which kn-identity already sends (`authorization_response_iss_parameter_supported: true`).

## 1. Scope

Inventory rows: `mcp.oauth-discovery` (new), and additions to `mcp.transport` and
`identity.consent`.

Today an MCP client reaches kn-mcp only with a bearer header the user pastes (a PAT) or through
`kelta mcp serve` (spec p5/22). Many clients (Claude's web and desktop connectors, IDEs) speak
only OAuth: they are given a URL, find the authorization server from it, register themselves,
send the user to a browser sign-in and keep the tokens. This slice makes that work for every
tenant, with nothing per-tenant to set up beyond installing kn-mcp:

1. **Discovery.** A `401` from the endpoint names its RFC 9728 protected-resource metadata, which
   names the tenant's issuer. The issuer's metadata already exists (RFC 8414 path-inserted form,
   spec p1/09a); it gains `client_id_metadata_document_supported`.
2. **Registration without a registry.** The client's `client_id` is an `https` URL of a JSON
   document it publishes (OAuth Client ID Metadata Document, "CIMD"). kn-identity fetches it
   through `kn-egress`, checks it, and treats the client as a public client for that request.
   Nothing is written until the user consents. Dynamic client registration (RFC 7591) is not
   built (§5 Q1).
3. **Sign-in.** The authorization-code flow with PKCE S256 and the RFC 8707 `resource` parameter,
   through the existing consent step: the user always approves a URL client, and sees who
   publishes it and that it will act as them through the module.
4. **A token that reaches one thing.** The access token's `aud` is the endpoint's resource URI,
   not `I/api`. The edge admits it on that module route only; core mints the caller's delegated
   token from it (spec p5/01 C10) exactly as from a session token, so kn-mcp never sees it and
   nothing in kn-mcp's code changes.

It is generic: the mechanism is a flag on a module route (`oauthResource`), so any acting route
of any module becomes an OAuth protected resource the same way; kn-mcp's route is the first that
sets it. It moves no earlier gate suite. Its black-box cases are a new
`acceptance/auth/tests/mcp-oauth.spec.ts` and new cases in
`acceptance/platform-modules/tests/mcp.spec.ts` (`forSlice('p8/07')`). It is independent of p8/04–06.

### Terms

| Term | Meaning |
|---|---|
| resource route | A derived route whose module route declares `oauthResource: true` (C1). |
| resource URI | A resource route's RFC 8707 identifier (C2), e.g. `https://kelta.example.com/acme/modules/kn-mcp`. |
| PRM | The RFC 9728 protected-resource metadata document of a resource route (C3). |
| URL client | A client whose `client_id` is an `https` URL of its client ID metadata document (C7). |
| client document | The JSON document at a URL client's `client_id` (C9). |
| resource token | An access token whose `aud` is a resource URI (C13). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A request to the endpoint without a token is `401` with a `WWW-Authenticate: Bearer` challenge; a PAT or a session access token still works as today. | `McpAuthFilter.java:351-382`; spec p5/14 R4, C10 |
| R2 | Whatever the credential, the agent acts as the user and reaches no more than the user (and the install's consent) allows. | spec p5/14 R6; p5/01 C11 |
| R3 | The user's credential never reaches kn-mcp. | spec p5/14 C10, p4/06 R5 |
| R4 | A user lists the apps they let act for them and withdraws one; a withdrawal ends its tokens at once. | spec p5/09 C11, C12 |

## 3. Deliberate changes

### The protected resource (kn-protocol, kn-sdk-rust, kn-core, kn-edge)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`oauthResource` on a module route** (kn-protocol `schemas/module/module-routes.v1.schema.json`; kn-sdk-rust `kn_routes::module::check`). An entry may set `oauthResource: true` only when it is `auth: required` and `actsFor: "caller"` (else `INVALID_PACKAGE` `ROUTES` at `/routes/<n>/oauthResource`, `meta.constraint: "notAllowed"`). It joins the route's consent capability (`oauthResource`), and adding it widens (spec p4/06 C6): the admin's plan shows "People can connect agents to this route by signing in with OAuth, without a token". Core stores it with the install's route (`tenant_module_route.definition`) and the edge's derived route carries it in `moduleRoutes`. | yes (modules, consent) | Rule 0 and 1: a generic flag in route data, not a kn-mcp special case. Only an acting route can take a user's OAuth token, since only there core turns it into a delegated token |
| C2 | **The resource URI** of a resource route is `{platform.public-base-url}/{slug}/modules/{module id}{route path}`, with a route path of `/` written as nothing (kn-mcp's is `https://<base>/<slug>/modules/kn-mcp`): lower-case scheme and host, no default port, no trailing `/`, no query, no fragment (MCP → Canonical server URI). One function builds it (kn-sdk-rust `kn_routes::module::resource_uri`), used by the edge, core and kn-identity, with shared test vectors in kn-protocol `schemas/module/resource-uri-vectors.json`. Custom domains (`edge.custom-domain-routing`, later) would add URIs and amend this rule. | yes | RFC 9728 §3.3: the PRM's `resource` must be the URL the client called; one builder keeps the three services equal |
| C3 | **The PRM route** (kn-edge; kn-routes `Handler` gains `protected-resource-metadata`; core's route table gains `core.oauth.protected-resource`, `base: root`, `tenant: false`, path `/.well-known/oauth-protected-resource/**`, `auth: public`, `GET` only, in the route-table snapshot). The edge answers it itself from the tenant document, never calling an upstream: the rest must be `{slug}/modules/{module id}{route path}` naming a resource route of that tenant's `moduleRoutes` (an `active` install, the flag set), else `404 NOT_FOUND` (an unknown slug, module, route, an unflagged route and a disabled install look the same). The answer: `200`, `application/json`, `Cache-Control: public, max-age=300`, `Access-Control-Allow-Origin: *` (no credentials), the module profile's other headers (spec p4/06 C11), and `{resource, authorization_servers: [I], bearer_methods_supported: ["header"], resource_name}` with `resource` the C2 URI and `resource_name` the module version's `title`. No `scopes_supported` (C11). `GET /.well-known/oauth-protected-resource` (the origin root) is `404`: the origin is not one resource. A document behind its head refreshes once, as a route miss does (spec p4/06 C9), only for a known slug. | yes | MCP → Protected resource metadata discovery: the client tries the path-inserted URL. Rule 7: the answer comes from registry data the edge already holds |
| C4 | **The challenge.** Every `401` on a request whose path and method match a resource route carries `WWW-Authenticate: Bearer resource_metadata="<PRM URL>"`, plus `error="invalid_token"` when a token was sent (the edge's rule today, `errors.rs`). This covers the edge's `401`s (no credential, a bad, expired, revoked or other tenant's token; spec p4/06 C9 (b), p5/14 C10) and core's (a revoked PAT source, a source too short-lived to mint, spec p5/01 C10 (3), p5/14 design call 22), which core builds with the same C2 function. A `401` on any other route is unchanged. No `scope` is named (C11). | yes | MCP → Authorization server location: a client that gets the header needs no well-known guess |
| C5 | **The resource audience at the edge** (amends spec p1/10 check 6a and spec p5/08 C17). On a resource route, a token passes 6a when its `aud` names `I/api` or that route's resource URI. Everywhere else 6a is unchanged, so a resource token (whose `aud` is only its URI, C13) is `401 invalid_token` on `/api/**`, on every other module route, on the realtime socket and on kn-identity's bearer routes. An `app` token reaches a module route only as a resource token of that route: an `app` token with `aud` `I/api` there is `403 FORBIDDEN`. The edge signs the resource it checked into the `Kn-Assertion` as the new claim `rsrc` (the URI), only for a resource token (kn-protocol `schemas/internal/kn-assertion.v1`; kn-sdk-rust `kn_service::assertion`: `rsrc` needs `amr` `app` and `cjti`, else `Malformed`). | yes | MCP → Token audience binding: the server must refuse a token not issued for it. A token in an agent's config reaches kn-mcp and nothing else |
| C6 | **Core admits the resource token as a source** (amends spec p5/01 C10 (1) and C13 step 14). On an acting route the caller's `amr` is `oidc`, `pat`, or `app` with `rsrc` equal to this route's resource URI (C2, from core's own route row); an `app` caller without that `rsrc` is `403 FORBIDDEN` (core checks what the edge checked). Step 14 becomes: `cexp` with `cjti` needs `amr` `oidc` or `app`; `cexp` with `cpid` needs `pat`. The delegated token's source is `{type: "access-token", jti}`; its cache key, its drop on the source's marker and its `min_lifetime` rule are spec p5/01 C10's, unchanged. The delegated token itself is unchanged (`auth_method` `delegated`), so every rule of spec p5/01 C12 binds what kn-mcp does with it. | yes (modules) | One path from credential to module: kn-mcp needs no change, and the resource token never leaves the edge-to-core hop (MCP → Token passthrough) |

### The authorization server (kn-identity)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C7 | **URL clients.** At a tenant's issuer, a `client_id` that starts with `https://` is a URL client: it is never looked up in `identity.clients` or among connected apps (whose ids are slugs and `kca_…`; the `identity.clients` validator refuses an id with `:` or `/`). It is accepted only when `identity.client-metadata-documents.enabled` is on for the tenant (C17) and its host matches `identity.client-metadata-documents.allowed-hosts` (empty: any host); else the authorize endpoint answers its `400` error page (never a redirect: the redirect URI is not yet trusted) and the token endpoint `invalid_client`. The `client_id` must be at most 512 characters; `https`; a DNS host name (no IP literal, no `localhost`, no trailing dot, lower case); no userinfo, no port, no query, no fragment; a non-empty path with no dot segment and no percent-encoded `/` or `\` (spec p1/09a finding 19's refusals); else as above. It is a public client: token endpoint auth method `none`, PKCE S256 required, grant types `authorization_code` and `refresh_token`, never `client_credentials`, and `resource` required (C11). The issuer metadata (`/{slug}/.well-known/openid-configuration` and the RFC 8414 document, kn-protocol `oidc.yaml` `Discovery`) gains `client_id_metadata_document_supported` (the tenant's setting). | yes | MCP → Client registration: CIMD is the registration the MCP spec prefers after pre-registration, and needs no table an anonymous caller can write. Q1 |
| C8 | **The fetch.** kn-identity fetches the client document at the authorize endpoint only (never at the token endpoint: C13 needs nothing from it): `GET <client_id>` through `kn-egress` with the `net.egress.*` policy (spec p3/05 C18, which refuses private and loopback addresses), `Accept: application/json`, no redirect followed, no cookie, timeout `identity.client-metadata-documents.fetch-timeout-ms`, body cap `identity.client-metadata-documents.max-bytes`. A `2xx` other than `200`, a redirect, a non-JSON `Content-Type`, an over-cap body or any egress refusal fails the client (the `400` page, C7). Results are cached per replica, keyed by the URL: a valid document for its `Cache-Control: max-age` clamped to 60–`cache-max-seconds` (no header: 300 s, `no-store`: 60 s), a failure for `negative-cache-seconds`; at most `cache-entries`, least recently used out. The cache is not configuration (rule 3 does not apply): it is a copy of a third party's public document, and two replicas holding different revisions for a few minutes changes only which version of the client's own description a sign-in shows. The fetch never runs for a tenant with the setting off or a host outside `allowed-hosts`. | no | SSRF and amplification: the egress policy, the caps and both caches bound what an anonymous authorize request can make kn-identity fetch |
| C9 | **The client document's checks** (kn-identity `clients::url::Document`; failures fail the client as C7 says, and count `kn_identity_client_documents_total{outcome}`): a JSON object; `client_id` equal to the fetched URL by simple string comparison; `client_name` a string of 1–100 characters after trimming, with no control character; `redirect_uris` 1–10 distinct strings, each allowed by C10; `token_endpoint_auth_method` absent or `none` (`private_key_jwt` and every secret method are refused: kn-identity holds no client key); `grant_types` absent or a subset of `authorization_code`, `refresh_token` that holds `authorization_code`; `response_types` absent or `["code"]`; `client_uri`, if present, an `https` URL whose host is the `client_id`'s host or a subdomain of its registrable domain (else ignored, never shown). Every other member (`logo_uri`, `jwks`, `jwks_uri`, `scope`, `contacts`, …) is ignored: kn-identity never fetches a logo (a tracking pixel at a consent screen) and offers no scope (C11). | yes | The MCP spec's required members; the rest are refused or ignored so a document cannot widen what the client gets |
| C10 | **Redirect URIs of a URL client** are matched exactly (simple string comparison), except a loopback one, whose port may differ (RFC 8252 §7.3; the draft's loopback exception). Allowed: an `https` URI whose host is the `client_id`'s host or a subdomain of its registrable domain (Q2: no third-party `https` host); and loopback `http` on `127.0.0.1`, `[::1]` or `localhost` (Q3: `localhost` only for URL clients) with any path. Never a private-use scheme (a URL client is not an installed app kn-identity can name). Spec p1/09a's refusal list applies to each. | yes | The code goes only where the document's publisher controls, or to the user's own device |
| C11 | **The authorization request with `resource`** (RFC 8707; amends spec p1/09a's authorize checks, after the client and the redirect URI are trusted, so each error below goes to the redirect URI with `state` and `iss`): `resource` is required for a URL client and optional for a connected app with `authorization_code` (spec p5/08: a tenant may pre-register an agent, MCP's first registration choice); a platform client (`identity.clients`) that sends it gets `invalid_target`. At most one `resource` (more: `invalid_target`). Its value, with one trailing `/` removed, must equal a resource URI built by C2 for this tenant; kn-identity then asks core `GET /internal/oauth-resources/{tenantId}?resource=<uri>&caller=<userId>` (new; internal listener, `KN_INTERNAL_TOKEN`, one `TenantTx`; deadline `identity.core-call.timeout-ms`; answer `schemas/internal/oauth-resource.v1`: `resource`, `moduleId`, `installId`, `title`, `permission`, `callerHolds`), after sign-in, when the user is known. No active install or no flagged route: `invalid_target`. `callerHolds` false (the user lacks the route's `permission`, e.g. `KN_MCP__USE`, or `API_ACCESS`): `access_denied`, no consent page, so a user is never asked to approve what will be `403`. Core down: `temporarily_unavailable`. With `resource`, `scope` must be absent or empty (`invalid_scope` otherwise): a resource token carries no scope, so there is no `openid` and no ID token; the edge's 6a and core's route checks are the gate, not scopes. | yes | MCP → Resource parameter: clients must send it; it is what binds the token's audience. No scope keeps one decision (the route's permission) instead of two |
| C12 | **Consent for a resource** (amends spec p5/09 C1, C3, C7, C10, C11). A URL client always requires consent (`consent: true`, no switch), and a connected app sending `resource` follows its `requireConsent`. The consent row gains `resources text[] NOT NULL DEFAULT '{}'` and `client_name text NULL` (a URL client's `client_name` at approval); its `scopes` `CHECK` becomes 0–4 distinct values with a new `CHECK` that `scopes` or `resources` is non-empty. The step asks when the requested resource is not in the row's `resources`, and an approval adds it (union, as scopes). A URL client whose redirect URI is loopback asks every time, as spec p5/09 C3 asks a public app with a non-`https` redirect. The page adds, for a URL client: the client's name with "published by" and the ASCII host of its `client_id`, shown as prominently as the name, and the notice that the name is the publisher's own claim; for a resource: "Act as you through {title} in {tenant}: it can do what you can do there, within what your administrator allowed {title}" (copy in `ui-messages`, `identity.consent.resource.*`). `I/app-consents` resources gain `clientName`, `clientId` and `resources`, and their `app` relationship is `null` for a URL client; withdrawal is spec p5/09 C12 (`Selector::UserClient` on the URL), so the account page lists and withdraws URL clients with no change of its own beyond showing `clientName`. | yes | The consent screen is where a phishing client is stopped: the user sees who publishes it and where the code goes (MCP → Security considerations: show the client's host, warn on loopback-only clients) |
| C13 | **Codes and tokens** (amends spec p1/09a's code redemption and p1/09b's refresh). The code and its grant bind the resource (`identity.grant` gains `resource text NULL`; the pending request and the code hold it). At the token endpoint a URL client sends `client_id` and no secret; a `resource` in the request, when present, must equal the code's (`invalid_target`); absent, the code's is used. Spec p5/09 C9's consent re-check also checks the resource. The access token is a resource token: `typ` `at+jwt`, `aud` `[<resource URI>]`, `scope` `[]`, `auth_method` `app`, `client_id` the URL or the app's `clientId`, the user's `sub`, `tenant_id`, `profile_id`, `profile_name`, `user_type`, `iat`, `exp` (lifetime `identity.oauth-resources.access-token-ttl-seconds`), `jti`; no `email`, no ID token. A refresh token is issued (rotation, reuse detection, idle and absolute limits: spec p1/09b), and every refresh re-checks, under the user lock: the consent (spec p5/09 C9), the setting and `allowed-hosts` for a URL client (off or outside: `invalid_grant` and the family is revoked, reason `client-not-allowed`), and keeps the grant's resource (a different `resource`: `invalid_target`). `POST I/oauth2/revoke` takes a URL client's `client_id` as a public client's. | yes | One grant model for every client; a family cannot outlive the tenant's decision to stop URL clients |
| C14 | **What a resource token cannot do.** It is an `app` token (spec p5/08 C17), so every rule written `amr != Oidc` binds it: no PAT mint, no `session-only` route, no config-plan approval, no guard setting, no realtime socket, no claim link or invitation. It reaches no API route at all (C5), so even the routes that admit `app` are closed to it; it reaches the platform only as the delegated token kn-mcp is given, which spec p5/01 C12 bounds. Secrets, tokens and passwords therefore stay with the person: an agent signed in this way cannot read a vault credential, mint a token or change a password, whatever tools a later slice adds (p8/05, p8/06). | yes | Craig's rule for the agent surface: credentials stay human-only |

### Settings, audit, telemetry, kn-mcp

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Audit** (core's `event-types` rows, `producers: ["kn-identity"]`): spec p5/09 C13's `consent.granted`, `consent.denied` and `consent.withdrawn` gain `resource` and, for a URL client, `clientName` and `clientHost` (`appId` null). `oauth.client-refused` is not an event: an anonymous authorize request with a bad client is counted only (`kn_identity_client_documents_total{outcome}`, `outcome` one of `ok`, `cached`, `fetch-failed`, `invalid`, `not-allowed`, `disabled`), so it cannot fill a tenant's audit. Token issues are audited as spec p5/08 C22 audits an app's user tokens, in the same windows. | yes (audit) | An admin sees which agents act for whom; no secret or token in any entry |
| C16 | **Telemetry.** `kn_identity_client_documents_total{outcome}`, `kn_identity_client_document_fetch_seconds`; `kn_edge_protected_resource_metadata_total{outcome}` (`ok`, `not-found`). No label holds a URL, a host, a tenant or a user. Logs and spans never hold a `client_id` URL's path or a document body (a path can carry a user's identifier). | no | Bounded labels; privacy |
| C17 | **Settings** (rule 1; each a guard setting, spec p2/31 R49): `identity.client-metadata-documents.enabled` (P T, default `true`; Q4), `identity.client-metadata-documents.allowed-hosts` (P T, 0–100 host patterns, `example.com` or `*.example.com`, default `[]` = any; a tenant list applies on top of the platform's: a host must pass both), `…fetch-timeout-ms` (P, 500–10000, 3000), `…max-bytes` (P, 1024–16384, 5120), `…cache-max-seconds` (P, 60–86400, 3600), `…negative-cache-seconds` (P, 0–600, 30), `…cache-entries` (P, 100–100000, 10000), `identity.oauth-resources.access-token-ttl-seconds` (P T, 300–3600, 900; a tenant value may only lower the platform's). | yes (settings) | A tenant can turn URL clients off or keep them to known publishers without a deploy |
| C18 | **kn-mcp's route sets `oauthResource: true`** (kn-protocol `modules/kn-mcp/package/module-routes.json`), a new minor kn-mcp version; its route key, path, methods and kind are unchanged, so `route_table_only_grows` holds. An install gets it only by the admin's upgrade, whose plan shows the widening (C1); an install on an older version keeps PATs and `kelta mcp serve`, and its `401` has no `resource_metadata`. kn-mcp's code is unchanged; kn-protocol `openapi/modules/kn-mcp.yaml` documents the challenge and the PRM URL. | yes | Nothing reaches a tenant's users before its admin consents to it |
| C19 | **`listChanged` stays `false`, and kn-mcp sends no `notifications/tools/list_changed`** (spec p5/14 C9 kept). kn-mcp is stateless: `GET` is `405`, there is no server stream to send a notification on, and each `POST` stream carries exactly one response. The catalog is rebuilt on every request, so `tools/list` is never stale, and a call to a tool the caller lost is `-32602`, after which a client lists again. Advertising `listChanged: true` with no way to send would tell clients to wait for a notice that never comes. Revisit when kn-mcp adopts a protocol revision with a stateless change signal. | yes | D2 |
| C20 | **MCP prompts are not built** (`prompts` stays out of `capabilities`). Prompts are user-picked templates a client shows as commands. Today's Kelta has none, and no user job needs one that the tools, the resources' docs and the install's `instructions` setting (spec p5/14 C17) do not already serve. If tenants ask for their own agent commands, they are metadata: a config type of prompt templates that kn-mcp lists per request, a slice of its own (§5 Q5). | yes | Same jobs, best design: no job, no feature |

### Design calls, open to review

- **D1. A resource-bound token, not an `I/api` token.** The client could get an ordinary `app`
  user token with scope `api`. That token would reach the whole tenant API from an agent's config
  directory, and kn-mcp's endpoint would accept a token not issued for it (MCP requires the
  audience check). A resource token reaches one route, and the edge already holds everything it
  needs to check it (C5).
- **D2. No `listChanged`.** See C19. A server-sent change notice needs a stream per client, and a
  stream per client is the session state p5/14 design call 8 removed.
- **D3. The `app` method, not a new one.** A person acting through a client is exactly what
  `app` means (spec p5/08 C17), and every existing `amr != Oidc` rule binds it with no new match
  arm, except the two this spec names (C5, C6). A new method would have to be added to every
  exhaustive match and could be admitted by accident.
- **D4. No admin list of URL-client grants.** An admin's kill switches are the install's disable
  (every request `404` at once), `enabled: false` or `allowed-hosts` (no new sign-in, no refresh,
  access tokens gone within their TTL), and the audit shows each approval. Connected-app grants
  (spec p5/08 C20) stay the place for a tenant's own registered apps. An admin list keyed by URL
  can follow if a tenant needs one.
- **D5. Fetch at authorize only.** The token endpoint needs only what the code holds, so a
  client's document host being down never breaks a refresh, and an anonymous token request can
  never trigger a fetch.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Dynamic client registration (RFC 7591 `registration_endpoint`) | Q1. MCP `2026-07-28` deprecates it; it is an anonymous write of client rows that need cleanup and that phishing clients can fill. A client that speaks only DCR keeps the PAT header or `kelta mcp serve` | MCP 2025-11-25 and 2026-07-28 → Client registration |
| `private_key_jwt` URL clients | kn-identity would fetch and cache client keys for one more auth method; MCP clients use `none` | MCP 2025-11-25 → CIMD example |
| Scopes on resource tokens, `insufficient_scope` step-up | C11: the route's permission decides; there is nothing to step up to | — |
| `scopes_supported` / `scope` in the PRM and the challenge | No scope to request (C11) | — |
| An `offline_access` scope | Every URL client gets a refresh token (C13); MCP `2026-07-28` says servers should not advertise it | MCP 2026-07-28 → Refresh tokens |
| The OIDC path-inserted alias `/.well-known/openid-configuration/{slug}` | The client tries the RFC 8414 path-inserted form first, which the edge already maps (kn-protocol `oidc.yaml`), and `I/.well-known/openid-configuration` third | MCP → Authorization server metadata discovery |
| `kelta mcp install --oauth` and an OAuth variant of the created-token dialog | A user adds the endpoint URL in the client and signs in; the CLI catalog can gain an OAuth entry per client later | kn-protocol `cli/mcp-clients.json` |

## 5. Open questions

Decided as recommended (Craig, 2026-12-01: "Accept your recommendations on Q1–Q5").

- **Q1. Client ID metadata documents only, or also dynamic client registration?**
  *Recommendation:* CIMD only (C7–C10). It needs no client table, nothing is written before a
  user consents, the client's identity is a URL its publisher controls (which the consent screen
  shows), and MCP's own priority puts it before DCR, which `2026-07-28` deprecates. The cost: a
  client that supports only DCR cannot use OAuth and keeps the PAT or `kelta mcp serve`. **Decided:** as recommended.
- **Q2. May a URL client's `https` redirect URI be on another site than its `client_id`?**
  *Recommendation:* no (C10): the same host or its registrable domain. A publisher that hosts its
  callback elsewhere moves its document there. It stops a document published on one site from
  sending codes to another. **Decided:** as recommended.
- **Q3. `localhost` loopback redirects for URL clients.** Spec p1/09a refuses `localhost` (only
  `127.0.0.1` and `[::1]`) for platform clients. The CIMD draft's example and desktop MCP clients
  register `http://localhost:<port>/…`. *Recommendation:* accept `localhost` for URL clients only,
  port-variant, with the consent asked every time (C12). Browsers resolve `localhost` to the
  loopback interface, PKCE binds the code to the client that started the flow, and the consent
  shows "an app on this device". Refusing it would leave the desktop clients out. **Decided:** as recommended.
- **Q4. On by default?** *Recommendation:* `enabled: true` as the platform default (C17). It does
  nothing until an admin installs or upgrades kn-mcp with the flag's consent (C18), each user
  must hold `KN_MCP__USE` (C11) and approve the client, and the token reaches kn-mcp only. A
  tenant turns it off or lists its allowed publishers. The alternative, off by default, means
  each tenant's admin finds and flips a setting before any OAuth client works. **Decided:** as recommended.
- **Q5. Tenant-authored MCP prompts?** *Recommendation:* not now (C20); if wanted, a later slice
  of prompt templates as tenant metadata. **Decided:** as recommended.

## 6. Test map

Black-box: `acceptance/auth/tests/mcp-oauth.spec.ts` (`P8.07 MCP OAuth › …`) and
`acceptance/platform-modules/tests/mcp.spec.ts` (`P5.14 kn-mcp › OAuth › …`, `forSlice('p8/07')`).
The stack gains `client-docs`, a static HTTPS service under the test CA serving
`acceptance/auth/fixtures/client-docs/` (valid, wrong `client_id`, over-cap, redirecting,
`private_key_jwt`, foreign redirect, loopback-only documents), listed in `net.egress.allowed-hosts`
by exact host and port as spec p5/06 lists Keycloak. Unit and integration tests are in the named
crate.

| Rule | Test | Where |
|---|---|---|
| R1, C4 | `mcp.spec.ts › OAuth › a request without a token is 401 with resource_metadata` | acceptance |
| C4 | `› OAuth › a bad or expired token's 401 carries invalid_token and resource_metadata` | acceptance |
| C3 | `› OAuth › the protected resource metadata names the resource and the tenant issuer` (`resource` equals the endpoint URL, `authorization_servers` is `[I]`, CORS `*`, no `scopes_supported`) | acceptance |
| C3 | `› OAuth › an unknown module, an unflagged route, another slug and the root are 404` | acceptance |
| C3, C18 | `› OAuth › a disabled install's metadata is 404` | acceptance |
| C7 | `mcp-oauth.spec.ts › the issuer metadata says client ID metadata documents are supported` | acceptance |
| C7, C9 | `› a URL client signs in with PKCE and resource and gets a resource token` (claims: `aud` the URI, `scope` `[]`, `auth_method` `app`, no ID token) | acceptance |
| C5, C6, R2, R3 | `mcp.spec.ts › OAuth › a resource token calls tools as the user` (tools/list and a `create_record` whose `createdBy` is the user, `changedVia` kn-mcp) | acceptance |
| C5 | `mcp-oauth.spec.ts › a resource token is refused on the API, the realtime socket and userinfo` | acceptance |
| C5 | `› a connected app's API token is 403 on the MCP endpoint` | acceptance |
| C8, C9 | `› a document with a wrong client_id, a redirect, an over-cap body or private_key_jwt fails on the error page` | acceptance |
| C10 | `› a redirect URI not in the document or on another site is refused` | acceptance |
| C10 | `› a loopback redirect may change its port` | acceptance |
| C11 | `› authorize without resource, with two, or with an unknown resource is invalid_target` | acceptance |
| C11 | `› a user without KN_MCP__USE gets access_denied and no consent page` | acceptance (member without the grant: a custom profile the case creates) |
| C11 | `› a scope with resource is invalid_scope` | acceptance |
| C12 | `› the consent page shows the publisher's host and the resource` | acceptance |
| C12 | `› a loopback URL client asks every time` | acceptance |
| C12, R4 | `› a URL client is listed under connected apps and withdrawing it ends its tokens` | acceptance |
| C13 | `› a token request with another resource is invalid_target` | acceptance |
| C13 | `› refresh rotates and keeps the resource` | acceptance |
| C13, C17 | `› turning URL clients off refuses the next refresh` | acceptance |
| C17 | `› a host outside allowed-hosts is refused` | acceptance |
| C14 | `› a resource token cannot mint a PAT` (at the edge, `401` on `/api/me/tokens`) | acceptance |
| C1 | `kn_routes::module::tests::{oauth_resource_needs_required_acting_route, oauth_resource_widens}`; `core_modules::plan::tests::route_widening_table` (the flag widens) | kn-sdk-rust, kn-core |
| C2 | `kn_routes::module::tests::resource_uri_vectors` (kn-protocol `resource-uri-vectors.json`), and the same vectors in kn-edge and kn-identity tests | kn-sdk-rust, kn-edge, kn-identity |
| C3 | `kn_edge_core::routing::tests::{protected_resource_metadata_from_the_document, unflagged_and_disabled_are_404, behind_head_refreshes_once}`; `kn_core::routes::tests::route_table` (`core.oauth.protected-resource`) | kn-edge, kn-core |
| C4 | `kn_edge_core::errors::tests::resource_route_challenge_names_metadata`; `kn_core::module_routes::tests::core_401_on_a_resource_route_names_metadata` | kn-edge, kn-core |
| C5 | `kn_edge_core::jwt::tests::{resource_audience_passes_only_on_its_route, app_token_with_api_audience_is_403_on_module_routes}`; `kn_service::assertion::tests::{rsrc_round_trips, rsrc_needs_app_and_cjti}` | kn-edge, kn-sdk-rust |
| C6 | `kn_core::modules_it::route_calls::{an_app_source_with_rsrc_mints_a_delegated_token, an_app_source_without_rsrc_is_403, rsrc_of_another_route_is_403}`; `kn_service::assertion::tests::step_14_admits_cjti_with_app` | kn-core, kn-sdk-rust |
| C7 | `kn_identity::clients::url::tests::{client_id_shape, refusal_vectors, never_resolved_from_clients_or_apps}`; `kn_identity::clients::tests::platform_id_refuses_url_characters` | kn-identity |
| C8 | `kn_identity::clients::url::it::{fetch_goes_through_egress, private_address_is_refused, no_redirect_followed, cap_and_timeout, cache_clamps_max_age, negative_cache, cache_is_bounded, never_fetched_when_disabled_or_not_allowed}` | kn-identity |
| C9 | `kn_identity::clients::url::tests::{document_checks, unknown_members_ignored, client_uri_shown_only_on_same_site}` | kn-identity |
| C10 | `kn_identity::clients::url::tests::{redirect_same_site_or_loopback, loopback_port_varies, localhost_only_for_url_clients}` | kn-identity |
| C11 | `kn_identity::it::oauth_resources::{resource_required_for_url_clients, platform_client_resource_is_invalid_target, trailing_slash_is_trimmed, caller_without_permission_is_access_denied, core_down_is_temporarily_unavailable, scope_with_resource_is_invalid_scope}`; `kn_core::internal_it::oauth_resources::{answers_an_active_flagged_route, unflagged_or_disabled_is_404, caller_holds_follows_the_route_permission}` | kn-identity, kn-core |
| C12 | `kn_identity::it::consent::{url_client_always_consents, resource_not_approved_asks, approval_unions_resources, loopback_url_client_asks_every_time}`; `kn_identity::pages::tests::consent_shows_publisher_host_and_resource`; `kn_identity::it::consent::migrate_scopes_or_resources_check` | kn-identity |
| C13 | `kn_identity::it::oauth_resources::{code_binds_resource, token_resource_must_match, resource_token_claims, refresh_keeps_resource, refresh_rechecks_setting_and_hosts, revoke_takes_url_client}` | kn-identity |
| C14 | `kn_core::authz_it::modules::amr_app_is_bound_by_every_pat_rule` (unchanged, now also for a resource token's delegated calls) | kn-core |
| C15 | `kn_identity::consent::audit::tests::{url_client_details, no_secret_in_any_entry}` | kn-identity |
| C16 | `kn_identity::metrics::tests::client_document_labels_are_bounded`; `kn_identity::clients::url::tests::client_id_path_never_logged` (a capturing subscriber) | kn-identity |
| C17 | `core_settings::seed::tests::{client_metadata_settings_are_guards, tenant_allowed_hosts_narrow}` | kn-core |
| C18 | `kn_mcp::tests::{version_files, route_table_only_grows}` (the new version) | kn-mcp |
| C19 | `kn_mcp::transport::tests::capabilities_list_changed_false` (unchanged rule, named) | kn-mcp |

## 7. Contracts touched

- `kn-protocol/schemas/module/module-routes.v1.schema.json`: `oauthResource` (C1);
  `schemas/module/resource-uri-vectors.json` (new, C2).
- `kn-protocol/schemas/modules/tenant-module-plan.v1.schema.json`: the route capability `oauthResource` (C1).
- `kn-protocol/schemas/internal/kn-assertion.v1.schema.json`: `rsrc` (C5).
- `kn-protocol/schemas/internal/oauth-resource.v1.schema.json` (new) and `openapi/internal/modules.yaml`:
  `GET /internal/oauth-resources/{tenantId}` (C11).
- `kn-protocol/openapi/modules/oauth-protected-resource.yaml` (new): `GET
  /.well-known/oauth-protected-resource/{slug}/modules/{rest}` and its `ProtectedResourceMetadata`
  schema (C3).
- `kn-protocol/openapi/identity/oidc.yaml`: `Discovery.client_id_metadata_document_supported`;
  `resource` on `/oauth2/authorize` and `/oauth2/token`; `invalid_target`; URL `client_id`s
  (C7, C11, C13). This is external contract (its header): Craig's review covers it.
- `kn-protocol/openapi/identity/app-consents.yaml`: `clientName`,
  `clientId`, `resources`, nullable `app` (C12).
- `kn-protocol/modules/kn-mcp/`: the new version, `oauthResource` on `mcp` (C18);
  `openapi/modules/kn-mcp.yaml`: the challenge (C4).
- `kn-protocol/errors.yaml`: nothing new (`invalid_target` is an OAuth error, not a JSON:API code).

## 8. Docs to update

- `kn-identity/CLAUDE.md` and `.claude/docs/`: URL clients, the fetch and its cache, `resource`.
- `kn-edge/CLAUDE.md`: the PRM route, the challenge, check 6a's resource audience.
- kn-core `docs/modules.md` → Module routes (`oauthResource`), internal routes.
- `kn-mcp/CLAUDE.md` → Connecting a client: a third way, add the URL in the client and sign in.
- `specs/p5/14-mcp.md` §4's OAuth row and C10's last sentence, `specs/p5/01` C10 and C13,
  `specs/p5/08` C17 and `specs/p5/09` C1, C10, C11: a note naming this spec's amendments, in the
  build PR.
- `.github/security-paths.yaml`: no new path (every touched path is listed already).
- Inventory: `mcp.oauth-discovery` turns green when the cases pass; `mcp.transport` and
  `identity.consent` notes; this status line and `specs/p8/README.md` row 07.
