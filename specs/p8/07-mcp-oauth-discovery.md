# P8.07 — MCP OAuth discovery: protected-resource metadata, client ID metadata documents, resource-bound tokens (security)

> **Status:** ✅ Built ([#919](https://github.com/kelta-io/kn-dev/pull/919), merged 2026-12-01; drafted 2026-12-01; Craig, 2026-12-01: "Accept your
> recommendations on Q1–Q5"; Q6 and Q7 decided as recommended, Craig, 2026-12-01). The reviewer
> bot's review (kelta-io/kn-dev#907) is answered in §9. Built in one PR in the C22 order; where the
> build departs from the text above, §10 says so and wins. **Amended 2026-12-02**, built in one PR
> (§10 → Amendment 2026-12-02): Claude's connector, the first real client, failed on staging twice,
> so C8's URL-client budget is no longer seeded finite and C9 ignores grant types kn-identity does
> not offer instead of refusing the client. **Amended and built 2026-12-03** (§10 → Amendment
> 2026-12-03), in one PR: C11 ignores a URL client's `scope` instead of refusing it, since Claude's
> connector sends one.
> **Security slice**: its code PR touches security paths and waits for Craig's review (CLAUDE.md
> rule 10): all of `kn-identity/` (URL clients, the document fetch, `resource` at authorize and
> token, the consent additions, the grant and consent columns, the delegation source rule in
> `delegation.rs`); all of `kn-edge/` (the metadata
> route, the challenge header, the resource audience); kn-core `crates/core-modules/` (the
> `oauthResource` flag, the internal resource read, the acting-route source rule) and
> `crates/core-authz/` if the `app` source rule lands there; kn-sdk-rust
> `crates/kn-service/src/assertion.rs` (the `rsrc` claim) and `crates/kn-routes/` (the flag's
> check, `cors: public`, the handler, `normalize_resource`); kn-shell `src/account/AppConsents.tsx`
> (the publisher line); kn-protocol `modules/kn-mcp/` (the route flag, a new kn-mcp version). The PR body names
> the security paths it touches.
> **Repos (directories of the kn-dev monorepo):** kn-identity, kn-edge, kn-core, kn-sdk-rust,
> kn-protocol, kn-shell (one account page line), kn-mcp (its package only), `acceptance/auth/`, `acceptance/platform-modules/`,
> `compose/` (one static test service) · **Extractor session:** p8/07 extraction, 2026-12-01 ·
> **Implementer session:** p8/07 implementation, 2026-12-01
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (as spec p5/14). Today's Kelta has no OAuth
> discovery for MCP: `kelta-mcp/…/auth/McpAuthFilter.java:351-382` answers a missing token with
> `WWW-Authenticate: Bearer` and nothing else, so every client pastes a PAT. The jobs come from
> the MCP specification, not from the reference.
> **Amended by p8/41** ([kn-dev spec p8/41](41-mcp-small-tool-list.md), 2026-12-30): C11, C12, C18: kn-mcp has two protected resources, `mcp` and `mcp-admin`, each with its own title, consent and token audience (R25–R27).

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
| C1 | **`oauthResource` on a module route** (kn-protocol `schemas/module/module-routes.v1.schema.json`; kn-sdk-rust `kn_routes::module::check`). An entry may set `oauthResource: true` only when it is `auth: required`, `actsFor: "caller"`, and its `path` holds no `*` and no `**` (a resource has one URI, RFC 9728 §3.3); else `INVALID_PACKAGE` `ROUTES` at `/routes/<n>/oauthResource`, `meta.constraint: "notAllowed"` (invalid examples `oauth-resource-not-acting.json`, `oauth-resource-on-wildcard.json`). It joins the route's consent capability (`oauthResource`), and adding it widens (spec p4/06 C6): the admin's plan shows "People can connect agents to this route by signing in with OAuth, without a token. Anyone can see that this workspace offers it." Core stores it with the install's route (`tenant_module_route.definition`), and the derived route carries it as `edge-route.v1` `$defs/route` `oauthResource`, serialized only when `true` (C22). | yes (modules, consent) | Rule 0 and 1: a generic flag in route data, not a kn-mcp special case. Only an acting route can take a user's OAuth token, since only there core turns it into a delegated token |
| C2 | **The resource URI** of a resource route is `{platform.public-base-url}/{slug}/modules/{module id}{route path}`, with a route path of `/` written as nothing (kn-mcp's is `https://<base>/<slug>/modules/kn-mcp`): lower-case scheme and host, no default port, no trailing `/`, no query, no fragment (MCP → Canonical server URI). **One normalization everywhere**: an inbound value (the authorize and token `resource`, the PRM path's rest, the `rsrc` comparison) has exactly one trailing `/` removed and is then compared by simple string comparison; nothing else is normalized (an upper-case host, a default port or a dot segment does not match). Which request paths reach the route is spec p4/06's matching, unchanged; this rule governs only the resource identifier. One function builds and normalizes (kn-sdk-rust `kn_routes::module::{resource_uri, normalize_resource}`), used by the edge, core and kn-identity, with shared test vectors in kn-protocol `schemas/module/resource-uri-vectors.json` (trailing slash, upper case, default port, dot segment, query, fragment). Custom domains (`edge.custom-domain-routing`, later) would add URIs and amend this rule. | yes | RFC 9728 §3.3: the PRM's `resource` must be the URL the client called; one builder keeps the three services equal |
| C3 | **The PRM route** (kn-edge; kn-routes `Handler` gains `protected-resource-metadata`; core's route table gains `core.oauth.protected-resource`, `base: root`, `tenant: false`, path `/.well-known/oauth-protected-resource/**`, `auth: public`, `cors: public` (a new `edge-route.v1` value, allowed only with this handler: the edge's CORS stage never refuses the route and answers `Access-Control-Allow-Origin: *` with no credentials, a preflight included), `GET` only, in the route-table snapshot). The edge answers it itself from the tenant document **as held**, never calling an upstream and **never refreshing the document** (no `authz-head` call: an anonymous request must not drive one, spec p4/06 C9; the `kn.config.tenant-modules.changed` broadcast brings the document current within seconds). The rest, normalized (C2), must be `{slug}/modules/{module id}{route path}` naming a resource route of that tenant's `moduleRoutes` (an `active` install, the flag set), else `404 NOT_FOUND` (an unknown slug, module, route, an unflagged route and a disabled install look the same). The answer: `200`, `application/json`, `Cache-Control: public, max-age=300`, the module profile's other headers (spec p4/06 C11), and `{resource, authorization_servers: [I], bearer_methods_supported: ["header"]}` with `resource` the C2 URI. No `resource_name` (optional in RFC 9728; the derived route holds no title, and the consent page names the module from core, C11) and no `scopes_supported` (C11). `GET /.well-known/oauth-protected-resource` (the origin root) is `404`: the origin is not one resource. | yes | MCP → Protected resource metadata discovery: the client tries the path-inserted URL. Rule 7: the answer comes from registry data the edge already holds |
| C4 | **The challenge.** Every `401` on a request whose path and method match a resource route carries `WWW-Authenticate: Bearer resource_metadata="<PRM URL>"`, plus `error="invalid_token"` when a token was sent (the edge's rule today, `errors.rs`). This covers the edge's `401`s (no credential, a bad, expired, revoked or other tenant's token; spec p4/06 C9 (b), p5/14 C10) and core's (a revoked PAT source, a source too short-lived to mint, spec p5/01 C10 (3), p5/14 design call 22), which core builds with the same C2 function. A `401` on any other route is unchanged. No `scope` is named (C11). | yes | MCP → Authorization server location: a client that gets the header needs no well-known guess |
| C5 | **The resource audience at the edge** (amends spec p1/10 check 6a and spec p5/08 C17). A token whose `aud` names a resource URI passes 6a only when all hold: the route is that URI's resource route, the token's `auth_method` is `app`, and its `aud` is exactly `[<that URI>]`. Any other token naming a resource URI (another `auth_method`, an `aud` that also holds `I/api` or a second value) is `401 invalid_token` everywhere. Everywhere else 6a is unchanged, so a resource token is `401 invalid_token` on `/api/**`, on every other module route, on the realtime socket and on kn-identity's bearer routes. On a **resource route**, an `app` token must be a resource token of that route, else `403 FORBIDDEN` (an acting route already refuses `app` today, spec p5/01 C10 (1)); an `app` token on any other module route is unchanged (spec p5/08 C17, p4/06 C10: a connected app's user token with `api` still reaches a `required`, non-acting route on the user's grants). The edge signs the URI it checked into the `Kn-Assertion` as the new claim `rsrc`, only for a resource token (kn-protocol `schemas/internal/kn-assertion.v1`; kn-sdk-rust `kn_service::assertion`: `rsrc` needs `amr` `app` and `cjti`, else `Malformed`). | yes | MCP → Token audience binding: the server must refuse a token not issued for it. A token in an agent's config reaches kn-mcp and nothing else; the exact shape fails closed |
| C6 | **Core admits the resource token as a source** (amends spec p5/01 C10 (1) and C13 step 14). On an acting route the caller's `amr` is `oidc`, `pat`, or `app` with `rsrc` equal to this route's resource URI (C2, built from core's own route row) **and** that row carrying `oauthResource: true`; an `app` caller failing either is `403 FORBIDDEN` (core checks what the edge checked, from the database at the moment of the call, so a downgrade to a version without the flag closes the route while the edge's document lags). Step 14 becomes: `cexp` with `cjti` needs `amr` `oidc` or `app`; `cexp` with `cpid` needs `pat`. Core's delegation grant request carries the URI (kn-protocol `schemas/modules/delegation-grant.v1.schema.json` `claims.resource`, present exactly when the source is a resource token), and kn-identity checks it (C21). The delegated token's source is `{type: "access-token", jti}`; its cache key, its drop on the source's marker and its `min_lifetime` rule are spec p5/01 C10's, unchanged. The delegated token itself is unchanged (`auth_method` `delegated`), so every rule of spec p5/01 C12 binds what kn-mcp does with it. | yes (modules) | One path from credential to module: kn-mcp needs no change, and the resource token never leaves the edge-to-core hop (MCP → Token passthrough) |

### The authorization server (kn-identity)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C7 | **URL clients.** At a tenant's issuer, a `client_id` that starts with `https://` is a URL client: it is never looked up in `identity.clients` or among connected apps. The `identity.clients` validator (`clients::problems`) gains one refusal, an id holding `:` or `/`, so no platform client can ever be read as a URL client (connected-app ids are `kca_…`, spec p5/08 C2). A URL client is accepted only when `identity.client-metadata-documents.enabled` is on for the tenant (C17) and its host matches `identity.client-metadata-documents.allowed-hosts` (empty: any host); else the authorize endpoint answers its `400` error page (never a redirect: the redirect URI is not trusted, C11) and the token endpoint `invalid_client`. The `client_id` must be at most 512 characters; `https`; a DNS host name of at least two labels (no IP literal, no `localhost`, no single-label name, no trailing dot, lower case); no userinfo, no port, no query, no fragment; a non-empty path with no dot segment and no percent-encoded `/` or `\` (spec p1/09a finding 19's refusals); else as above. It is a public client: token endpoint auth method `none`, PKCE S256 required, grant types `authorization_code` and `refresh_token`, never `client_credentials`, and `resource` required (C11). The issuer metadata (`/{slug}/.well-known/openid-configuration` and the RFC 8414 document, kn-protocol `oidc.yaml` `Discovery`) gains `client_id_metadata_document_supported`: the tenant's setting, `false` when it is off. | yes | MCP → Client registration: CIMD is the registration the MCP spec prefers after pre-registration, and needs no table an anonymous caller can write. Q1 |
| C8 | **The fetch.** kn-identity fetches the client document at the authorize endpoint only (never at the token endpoint: C13 needs nothing from it), after C7's shape, setting and host checks pass: `GET <client_id>` through `kn-egress`, `Accept: application/json`, no redirect followed, no cookie, timeout `identity.client-metadata-documents.fetch-timeout-ms`, body cap `…max-bytes`. **Public addresses only**: the fetch uses `net.egress.*`'s address rules but never its `allowed-hosts` exceptions (spec p3/05 C18 lets an exact `host:port` there skip `denied-cidrs`; those are operator-chosen private destinations such as spec p5/06's Keycloak, which an anonymous fetch must never reach); the one exception is the platform-only `identity.client-metadata-documents.private-hosts` (exact `host:port`, default `[]`), for a test stack whose document host is private. **Bounds**, each a setting (C17): single-flight per URL (a second authorize for a URL being fetched waits for that fetch); at most `max-concurrent-fetches` per replica and `max-concurrent-per-host` per host (over either: the error page, counted `busy`, no fetch); at most `per-host-fetches-per-minute` fetches per host per replica, cache misses only (over: the error page, `busy`); and the authorize endpoint's p2/18 admission offers the budget `identity.authorize-url-client` keyed by client address (an `edge.rate-limit.ip-path-budgets` rule `{surface: issuer, pathPrefix: "/oauth2/authorize", urlClient: true, …}` applied to requests whose `client_id` starts with `https://`). It is **not seeded**: `ip-path-budgets`' default stays `[]`, so, as spec p2/18 requires, no budget is finite on a fresh install. A finite budget needs an installed rate admission authority (p2/18, kn-core `docs/runbooks/rate-admission.md`); without one the edge answers `503 RATE_LIMIT_UNAVAILABLE` to every request the rule matches, so a seeded rule refuses every URL client on a deployment without the authority (seen on staging, 2026-12-02). An operator who has installed the authority adds the rule; the runbook recommends `requestsPerMinute: 30, burst: 30`. Without it, the per-URL single-flight, the two concurrency caps and `per-host-fetches-per-minute` still bound what anonymous authorize requests can make kn-identity fetch, so varying the URL's path cannot turn kn-identity into a request reflector. A `2xx` other than `200`, a redirect, a non-JSON `Content-Type`, an over-cap body or any egress refusal fails the client (the `400` page, C7). Results are cached per replica, keyed by the URL: a valid document for its `Cache-Control: max-age` clamped to 60–`cache-max-seconds` (no header: 300 s, `no-store`: 60 s), a failure for `negative-cache-seconds`; at most `cache-entries`, least recently used out. The cache is not configuration (rule 3 does not apply): it is a copy of a third party's public document, and two replicas holding different revisions for a few minutes changes only which version of the client's own description a sign-in shows. | no | SSRF and amplification: public addresses only, single-flight, the per-host bounds and the caps limit what an anonymous authorize request can make kn-identity fetch; the per-address budget adds to them where the operator runs the authority |
| C9 | **The client document's checks** (kn-identity `clients::url::Document`; failures fail the client as C7 says, and count `kn_identity_client_documents_total{outcome}`): a JSON object; `client_id` equal to the fetched URL by simple string comparison; `client_name` a string of 1–100 characters after trimming, with no control character; `redirect_uris` 1–10 distinct strings, each allowed by C10; `token_endpoint_auth_method` absent or `none` (`private_key_jwt` and every secret method are refused: kn-identity holds no client key); `grant_types` absent, or an array of strings that holds `authorization_code` (any other value, `refresh_token`, `urn:ietf:params:oauth:grant-type:jwt-bearer` or one kn-identity has never heard of, is ignored: the client gets the code and refresh grants and nothing else, whatever the document lists, because `client_of` builds every URL client as a public client with exactly those two and no device grant); `response_types` absent or `["code"]`; `client_uri`, if present, an `https` URL on the same site as the `client_id` (C10's host rule; else ignored, never shown). Every other member (`logo_uri`, `jwks`, `jwks_uri`, `scope`, `contacts`, …) is ignored: kn-identity never fetches a logo (a tracking pixel at a consent screen) and offers no scope (C11). | yes | The MCP spec's required members; the rest are refused or ignored so a document cannot widen what the client gets. `grant_types` says what a client may ask for, not what it gets (RFC 7591 §2: the server may ignore values it does not support); refusing an extra value only locked out Claude's connector, whose document lists `jwt-bearer` (2026-12-02), and granted nothing |
| C10 | **Redirect URIs of a URL client** are matched exactly (simple string comparison), except a loopback one, whose port may differ (RFC 8252 §7.3; the draft's loopback exception). Allowed: an `https` URI whose host equals the `client_id`'s host or ends with `.` followed by it (a subdomain of the `client_id`'s own host, on a label boundary; Q2, narrowed: no Public Suffix List is needed, and `a.github.io` never vouches for `b.github.io`); and loopback `http` on `127.0.0.1`, `[::1]` or `localhost` (Q3: `localhost` only for URL clients) with any path. Never a private-use scheme (a URL client is not an installed app kn-identity can name). Spec p1/09a's refusal list applies to each. | yes | The code goes only where the document's publisher controls, or to the user's own device |
| C11 | **The authorization request with `resource`** (RFC 8707; amends spec p1/09a's authorize checks). **Order**: (1) C7's client shape, setting and host checks, the fetch (C8), the document (C9), the redirect URI (C10), PKCE; (2) the `resource` shape: at most one value, which normalized (C2) must equal a resource URI C2 can build for this tenant; (3) sign-in, when the user has no session; (4) kn-identity asks core `GET /internal/oauth-resources/{tenantId}?resource=<uri>&caller=<userId>` (new; internal listener, `KN_INTERNAL_TOKEN`, one `TenantTx`; deadline `identity.core-call.timeout-ms`; answer `schemas/internal/oauth-resource.v1`: `resource`, `moduleId`, `installId`, `title`, `permission`, `callerHolds`): no active install or no flagged route is `invalid_target`; `callerHolds` false (the user lacks the route's `permission`, e.g. `KN_MCP__USE`, or `API_ACCESS`) is `access_denied`, so a user is never asked to approve what will be `403`; core down is `temporarily_unavailable`; (5) the consent step (C12). **No redirect before consent**: for a URL client every error of steps 1–4 and `prompt=none`'s `consent_required` (spec p5/09 C4) answers the `400` error page and never the redirect URI, since only the document's anonymous publisher vouches for it (RFC 9700 §4.11.2); only the user's decision on the consent page (approve with the code, deny with `access_denied`) goes to the redirect URI, with `state` and `iss`. `resource` is required for a URL client (absent: the error page). A connected app or a platform client (`identity.clients`) that sends `resource` gets `invalid_target` at its redirect URI (a trusted, registered one): pre-registered agents are §5 Q6. A URL client's `scope` is **ignored**, whatever it holds (absent, empty, `openid`, a value kn-identity has never heard of): it is never checked, stored on the pending request, shown on the consent page or written to the grant, the code or the consent row. A resource token carries no scope, so there is no `openid` and no ID token; the edge's 6a and core's route checks are the gate, not scopes. A URL client therefore never gets `invalid_scope`. (Amended 2026-12-03: C11 first refused any scope with `invalid_scope`; §10 → Amendment 2026-12-03.) | yes | MCP → Resource parameter: clients must send it; it is what binds the token's audience. No scope keeps one decision (the route's permission) instead of two. MCP clients that find no `scopes_supported` in the resource's metadata ask for the authorization server's (Claude's connector sends `openid profile email api`), and RFC 6749 §3.3 lets the server ignore what it does not grant; refusing only locked the client out, while ignoring grants nothing. No pre-consent redirect keeps the issuer from being an open redirector |
| C12 | **Consent for a resource** (amends spec p5/09 C1, C3, C5–C8, C10, C11). A URL client always requires consent (`consent: true`, no switch). **The consent request** (p5/09 C5) also holds the `resource`, the module's `title`, the document's `client_name` and its `redirect_uris` as fetched (a snapshot); the page's `GET` and `POST` re-checks (p5/09 C6, C8) use that snapshot and never refetch, and re-check `enabled`, `allowed-hosts` and the resource (core's C11 read again). **The consent row** (`identity.app_consent`, migration head + 1) gains `resources text[] NOT NULL DEFAULT '{}'` and `client_name text NULL` (a URL client's `client_name` at approval, 1–100 characters); `client_id`'s `CHECK` widens to 1–512 characters; the `scopes` `CHECK` becomes 0–4 distinct values with a new `CHECK` that `scopes` or `resources` is non-empty; the same migration drops and re-adds `grant_revoke_reason_check` with `client-not-allowed` and `resource-gone` (C13), as p5/09 C10 did. The step asks when the requested resource is not in the row's `resources`, and an approval adds it (union, as scopes). A URL client whose redirect URI is loopback asks every time, as spec p5/09 C3 asks a public app with a non-`https` redirect. **The page** adds, for a URL client: the client's name with "published by" and the ASCII host of its `client_id`, shown as prominently as the name, and the notice that the name is the publisher's own claim; for a resource: "Act as you through {title} in {tenant}: it can do what you can do there, within what your administrator allowed {title}" (copy in `ui-messages` under `module.kn-identity.consent.resource.*` and `module.kn-identity.consent.publisher.*`, p5/09 C7's namespace). **The list** (amends p5/09 C11, whose rule "a row whose client id the registry does not know is not listed" would hide every URL client): a row whose `client_id` starts with `https://` is listed, with `appName` its `client_name`, `clientId` the URL and the relationship `connectedApp` `null`; every row gains `resources`. Withdrawal is spec p5/09 C12 (`Selector::UserClient` on the URL). kn-shell's account page (`src/account/AppConsents.tsx`) shows "published by {host}" for such a row. | yes | The consent screen is where a phishing client is stopped: the user sees who publishes it and where the code goes (MCP → Security considerations: show the client's host, warn on loopback-only clients) |
| C13 | **Codes and tokens** (amends spec p1/09a's code redemption and p1/09b's refresh). The code and its grant bind the resource (`identity.grant` gains `resource text NULL`; the pending request and the code hold it). At the token endpoint a URL client sends `client_id` and no secret; a `resource` in the request, when present, normalized (C2), must equal the code's (`invalid_target`); absent, the code's is used. Spec p5/09 C9's consent re-check at redemption and at refresh also checks the resource. The access token is a resource token: `typ` `at+jwt`, `aud` `[<resource URI>]`, `scope` `[]`, `auth_method` `app`, `client_id` the URL, the user's `sub`, `tenant_id`, `profile_id`, `profile_name`, `user_type`, `iat`, `exp` (lifetime `identity.oauth-resources.access-token-ttl-seconds`), `jti`; no `email`, no ID token. A refresh token is issued (rotation, reuse detection, idle and absolute limits: spec p1/09b). The grant is **browser-session bound** (spec p8/03 R11: a URL client has no DPoP key, so `browserSessionBound: false` is not open to it): it records the session it came from, ends when that session signs out or is revoked, and is listed with that session in spec p8/03's device sessions. **Grant cap**: a new grant that would give a user more than `identity.oauth-resources.max-live-grants-per-client` live grants of one URL client revokes the oldest first (`grant-limit`, as spec p5/08 C12). Every refresh re-checks, under the user lock: the consent (spec p5/09 C9); for a URL client the setting and `allowed-hosts` (off or outside: `invalid_grant`, family revoked `client-not-allowed`); and the resource, by core's C11 read without `caller`'s grants (no active install or no flagged route: `invalid_grant`, family revoked `resource-gone`; core down: `temporarily_unavailable`, nothing revoked). A different `resource` at refresh is `invalid_target`. So an uninstall, a disable or a downgrade without the flag ends each family at its next refresh, and its access tokens are refused at once (the edge's `401`: their audience names no resource any more, C5; any other caller gets `404`). `POST I/oauth2/revoke` takes a URL client's `client_id` as a public client's. | yes | One grant model for every client; a family cannot outlive the tenant's decision to stop URL clients or the route it was issued for |
| C14 | **What a resource token cannot do.** It is an `app` token (spec p5/08 C17), so every rule written `amr != Oidc` binds it: no PAT mint, no `session-only` route, no config-plan approval, no guard setting, no realtime socket, no claim link or invitation. It reaches no API route at all (C5), so even the routes that admit `app` are closed to it; it reaches the platform only as the delegated token kn-mcp is given, which spec p5/01 C12 bounds. Secrets, tokens and passwords therefore stay with the person: an agent signed in this way cannot read a vault credential, mint a token or change a password, whatever tools a later slice adds (p8/05, p8/06). | yes | Craig's rule for the agent surface: credentials stay human-only |

### Settings, audit, telemetry, kn-mcp

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Audit** (core's `event-types` rows, `producers: ["kn-identity"]`): spec p5/09 C13's `consent.granted`, `consent.denied` and `consent.withdrawn` gain `resource` and, for a URL client, `clientName` and `clientHost`, with `appId` null; `consent.granted`'s `added` lists scopes only, never a resource, and an approval that adds a resource is never coalesced, as one that adds a scope, so an entry with `resource` and no `coalescing` is one that added it (each row's details schema makes `appId` nullable and adds the three, in the build PR). `oauth.client-refused` is not an event: an anonymous authorize request with a bad client is counted only (`kn_identity_client_documents_total{outcome}`, `outcome` one of `ok`, `cached`, `fetch-failed`, `invalid`, `not-allowed`, `disabled`, `busy`), so it cannot fill a tenant's audit. Token issues are audited as spec p5/08 C22 audits an app's user tokens, in the same windows, keyed for a URL client by (`clientId`, user, reason) in place of the app id. | yes (audit) | An admin sees which agents act for whom; no secret or token in any entry |
| C16 | **Telemetry.** `kn_identity_client_documents_total{outcome}`, `kn_identity_client_document_fetch_seconds`; `kn_edge_protected_resource_metadata_total{outcome}` (`ok`, `not-found`). No label holds a URL, a host, a tenant or a user. Logs and spans never hold a `client_id` URL's path or a document body (a path can carry a user's identifier). | no | Bounded labels; privacy |
| C17 | **Settings** (rule 1; each a guard setting, spec p2/31 R49): `identity.client-metadata-documents.enabled` (P T, default `true`; Q4), `identity.client-metadata-documents.allowed-hosts` (P T, 0–100 host patterns, `example.com` or `*.example.com`, default `[]` = any; a tenant list applies on top of the platform's: a host must pass both), `…private-hosts` (P, 0–20 exact `host:port`, default `[]`; C8), `…fetch-timeout-ms` (P, 500–10000, 3000), `…max-bytes` (P, 1024–16384, 5120), `…cache-max-seconds` (P, 60–86400, 3600), `…negative-cache-seconds` (P, 0–600, 30), `…cache-entries` (P, 100–100000, 10000), `…max-concurrent-fetches` (P, 1–1000, 50), `…max-concurrent-per-host` (P, 1–100, 4), `…per-host-fetches-per-minute` (P, 1–6000, 60), `identity.oauth-resources.access-token-ttl-seconds` (P T, 300–3600, 900; a tenant value may only lower the platform's), `identity.oauth-resources.max-live-grants-per-client` (P T, 1–100, 10; a tenant value may only lower the platform's). The edge's budget `identity.authorize-url-client` (C8) is an `edge.rate-limit.ip-path-budgets` entry an operator adds and tunes like every p2/18 budget; it is not seeded. | yes (settings) | A tenant can turn URL clients off or keep them to known publishers without a deploy; every bound on the anonymous fetch is data |
| C18 | **kn-mcp's route sets `oauthResource: true`** (kn-protocol `modules/kn-mcp/package/module-routes.json`), a new minor kn-mcp version; its route key, path, methods and kind are unchanged, so `route_table_only_grows` holds. An install gets it only by the admin's upgrade, whose plan shows the widening (C1); an install on an older version keeps PATs and `kelta mcp serve`, and its `401` has no `resource_metadata`. kn-mcp's code is unchanged; kn-protocol `openapi/modules/kn-mcp.yaml` documents the challenge and the PRM URL. | yes | Nothing reaches a tenant's users before its admin consents to it |
| C19 | **`listChanged` stays `false`, and kn-mcp sends no `notifications/tools/list_changed`** (spec p5/14 C9 kept). kn-mcp is stateless: `GET` is `405`, there is no server stream to send a notification on, and each `POST` stream carries exactly one response. The catalog is rebuilt on every request, so `tools/list` is never stale, and a call to a tool the caller lost is `-32602`, after which a client lists again. Advertising `listChanged: true` with no way to send would tell clients to wait for a notice that never comes. Revisit when kn-mcp adopts a protocol revision with a stateless change signal. *Revisited by [p8/12](12-mcp-2026-07-28.md) C12:* the 2026 era's stateless signal is `ttlMs` (C7); `subscriptions/listen` acknowledges no notification type. | yes | D2 |
| C20 | **MCP prompts are not built** (`prompts` stays out of `capabilities`). Prompts are user-picked templates a client shows as commands. Today's Kelta has none, and no user job needs one that the tools, the resources' docs and the install's `instructions` setting (spec p5/14 C17) do not already serve. If tenants ask for their own agent commands, they are metadata: a config type of prompt templates that kn-mcp lists per request, a slice of its own (§5 Q5). | yes | Same jobs, best design: no job, no feature |
| C21 | **kn-identity accepts a resource token as a delegation source** (amends spec p5/01 C8 (11), which refuses a third-party or narrowed source "so no module turns a scoped token into the caller's full reach"; kn-identity `delegation.rs` `source_*`). An `access-token` source whose client is not first-party, or whose token is narrowed, is still refused, **except** a resource token whose grant's `resource` equals the grant request's `claims.resource` (C6), and that URI is a flagged acting route of the install whose principal is the request's `act.sub` (kn-identity reads it with C11's internal call, without `caller`, under the same deadline; core down: `temporarily_unavailable`, so core answers `503 MODULE_TOKEN_UNAVAILABLE` as for any failed delegation). A grant request whose `claims.resource` is present for any other source, or absent for a resource token, is `invalid_grant`. This keeps p5/01's reason: the resource token is narrowed to exactly "this module acting for me", which is what the delegated token is, bounded by the install's consent and the user's grants; it reaches nothing beyond that install. | yes (modules) | B1: without it the main path is `invalid_grant`. kn-identity checks the binding itself instead of trusting core alone |
| C22 | **Rollout order.** The new members are refused by older parsers (`edge-route.v1` and kn-routes `Route` refuse unknown members; a member the edge refuses makes every module route of that tenant `503`, kn-protocol `tenant-edge-route-policies.v1` `moduleRoutes`), so: (1) a kn-sdk-rust release with `oauthResource`, `cors: public`, the handler, `rsrc` and `normalize_resource`; (2) kn-edge on it (the edge deploys first, as the tenant document already requires); (3) kn-core (the flag in derived routes, C6, the internal read, the route row); (4) kn-identity (URL clients, `resource`, C21); (5) the kn-mcp version with the flag (C18). Each step is safe without the next: until (5) no route carries the flag, so no resource token can be issued. | no | A mixed rollout must never take a tenant's module routes down |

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
  arm, except the three this spec names (C5, C6, C21). A new method would have to be added to every
  exhaustive match and could be admitted by accident.
- **D4. No admin list of URL-client grants.** An admin's kill switches are the install's disable
  (every request refused at once: `401` for a resource token, `404` for any other caller), `enabled: false` or `allowed-hosts` (no new sign-in, no refresh,
  access tokens gone within their TTL), and the audit shows each approval. An uninstall, a disable
  or an upgrade to a version without the flag refuses every access token at once (the edge's
  `401`, C5) and ends each refresh family at its next refresh (`resource-gone`, C13); a
  family that is not refreshed while the route is gone could work again after a reinstall, which
  is the admin consenting to the same module again, with each user's own consent still standing. Connected-app grants
  (spec p5/08 C20) stay the place for a tenant's own registered apps. An admin list keyed by URL
  can follow if a tenant needs one.
- **D5. Fetch at authorize only.** The token endpoint needs only what the code holds, so a
  client's document host being down never breaks a refresh, and an anonymous token request can
  never trigger a fetch. (The refresh's resource check, C13, is an internal call to core, not a
  fetch.)

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Dynamic client registration (RFC 7591 `registration_endpoint`) | Q1. MCP `2026-07-28` deprecates it; it is an anonymous write of client rows that need cleanup and that phishing clients can fill. A client that speaks only DCR keeps the PAT header or `kelta mcp serve` | MCP 2025-11-25 and 2026-07-28 → Client registration |
| `private_key_jwt` URL clients | kn-identity would fetch and cache client keys for one more auth method; MCP clients use `none` | MCP 2025-11-25 → CIMD example |
| Scopes on resource tokens, `insufficient_scope` step-up | C11: the route's permission decides; there is nothing to step up to | — |
| `scopes_supported` / `scope` in the PRM and the challenge | No scope to request (C11) | — |
| An `offline_access` scope | Every URL client gets a refresh token (C13); MCP `2026-07-28` says servers should not advertise it | MCP 2026-07-28 → Refresh tokens |
| The OIDC path-inserted alias `/.well-known/openid-configuration/{slug}` | The client tries the RFC 8414 path-inserted form first, which the edge already maps (kn-protocol `oidc.yaml`), and `I/.well-known/openid-configuration` third | MCP → Authorization server metadata discovery |
| A connected app naming `resource` (a tenant pre-registering an agent) | §5 Q6: a connected app's grants and scopes were set for other jobs, so naming a resource would widen it without its admin choosing that; `invalid_target` until an opt-in exists | reviewer B2 |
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
  sending codes to another. **Decided:** as recommended. Narrowed after review (N6, §9): the `client_id`'s own host or
  its subdomains, so no Public Suffix List is needed.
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

Raised by the reviewer bot (§9); decided as recommended (Craig, 2026-12-01: "Accept both"):

- **Q6. May a tenant pre-register an agent as a connected app that gets resource tokens?** (B2)
  MCP lists pre-registration first, and a tenant might register its own in-house agent.
  *Recommendation:* not in this slice: a connected app sending `resource` is `invalid_target`
  (C11). URL clients cover every published client. If a tenant needs it, a later change adds an
  opt-in field on `connected-apps` (`resources`, `x-kn-access`, turning it on widens and needs a
  signed-in admin, as spec p5/09 C2), so no existing app widens when kn-mcp is upgraded. **Decided (Craig, 2026-12-01):** as recommended.
- **Q7. Does signing out of the web sign the agent out too?** (N2) A URL client has no device key,
  so spec p8/03 R11 binds its grant to the browser session it came from. *Recommendation:* yes,
  keep it bound (C13): a web sign-out, "sign out everywhere" and a session revoke end the agent's
  sign-in, and the device-sessions list shows it under that session. The cost: a user who signs
  out of the browser re-connects the agent. The alternative (an unbound grant) needs DPoP, which
  MCP clients do not send. **Decided (Craig, 2026-12-01):** as recommended.

## 6. Test map

Black-box: `acceptance/auth/tests/mcp-oauth.spec.ts` (`P8.07 MCP OAuth › …`) and
`acceptance/platform-modules/tests/mcp.spec.ts` (`P5.14 kn-mcp › OAuth › …`, `forSlice('p8/07')`).
Both files' new cases are `forSlice('p8/07')`, so the Phase 5 gate's `auth` and
`platform-modules` counts do not move. The stack gains `client-docs`, a static HTTPS service on
port 443 under the test CA, reached as `client-docs.test` (a two-label DNS name, so the `client_id`
passes C7), serving `acceptance/auth/fixtures/client-docs/` (valid, wrong `client_id`, over-cap,
redirecting, `private_key_jwt`, foreign redirect, loopback-only documents, and a large-path
family for the bounds). It is listed in `identity.client-metadata-documents.private-hosts` (C8),
not in `net.egress.allowed-hosts`. The suites' `beforeAll` upgrades tenant A's kn-mcp install to
the version with the flag through the admin's plan and apply (C18) when it is older. Unit and
integration tests are in the named crate.

| Rule | Test | Where |
|---|---|---|
| R1, C4 | `mcp.spec.ts › OAuth › a request without a token is 401 with resource_metadata` | acceptance |
| C4 | `› OAuth › a bad or expired token's 401 carries invalid_token and resource_metadata` | acceptance |
| C3 | `› OAuth › the protected resource metadata names the resource and the tenant issuer` (`resource` equals the endpoint URL, `authorization_servers` is `[I]`, CORS `*`, no `scopes_supported`) | acceptance |
| C3 | `› OAuth › an unknown module, an unflagged route, another slug and the root are 404` | acceptance |
| C3, C18 | `› OAuth › a disabled install's metadata is 404` | acceptance |
| C7 | `mcp-oauth.spec.ts › the issuer metadata says client ID metadata documents are supported, and false when the tenant turns them off` | acceptance |
| C7, C9 | `› a URL client signs in with PKCE and resource and gets a resource token` (claims: `aud` the URI, `scope` `[]`, `auth_method` `app`, no ID token) | acceptance |
| C5, C6, R2, R3 | `mcp.spec.ts › OAuth › a resource token calls tools as the user` (tools/list and a `create_record` whose `createdBy` is the user, `changedVia` kn-mcp) | acceptance |
| C5 | `mcp-oauth.spec.ts › a resource token is refused on the API, the realtime socket and userinfo` | acceptance |
| C5 | `› a connected app's API token is 403 on the MCP endpoint and still reaches a non-acting module route` | acceptance |
| C11, Q6 | `› a connected app that sends resource gets invalid_target` | acceptance |
| C11 | `› a URL client's errors before consent are the error page, never a redirect` (`invalid_target`, `access_denied`, `prompt=none`) | acceptance |
| C8, C9 | `› a document with a wrong client_id, a redirect, an over-cap body or private_key_jwt fails on the error page` | acceptance |
| C10 | `› a redirect URI not in the document or on another site is refused` | acceptance |
| C10 | `› a loopback redirect may change its port` | acceptance |
| C11 | `› authorize without resource, with two, or with an unknown resource is invalid_target` | acceptance |
| C11 | `› a user without KN_MCP__USE gets access_denied and no consent page` | acceptance (member without the grant: a custom profile the case creates) |
| C11 | `› a URL client's scope is ignored` (authorize with `scope=openid profile email api` and `resource` reaches the consent page; the token's `scope` is `[]` and there is no ID token) | acceptance |
| C12 | `› the consent page shows the publisher's host and the resource` | acceptance |
| C12 | `› a loopback URL client asks every time` | acceptance |
| C12, R4 | `› a URL client is listed under connected apps and withdrawing it ends its tokens` | acceptance |
| C13 | `› a token request with another resource is invalid_target` | acceptance |
| C13 | `› refresh rotates and keeps the resource` | acceptance |
| C13, C17 | `› turning URL clients off refuses the next refresh` | acceptance |
| C17 | `› a host outside allowed-hosts is refused` | acceptance |
| C13, C17 | `› a host removed from allowed-hosts refuses the next refresh` | acceptance |
| C13 | `› disabling the install refuses the token at once and the next refresh` | acceptance |
| C14 | `› a resource token cannot mint a PAT` (at the edge, `401` on `/api/me/tokens`) | acceptance |
| C1 | `kn_routes::module::tests::{oauth_resource_needs_required_acting_route, oauth_resource_refused_on_a_wildcard_path, oauth_resource_widens, oauth_resource_serialized_only_when_true}` (the invalid examples); `core_modules::plan::tests::route_widening_table` (the flag widens) | kn-sdk-rust, kn-core |
| C2 | `kn_routes::module::tests::resource_uri_vectors` (kn-protocol `resource-uri-vectors.json`), and the same vectors in kn-edge and kn-identity tests | kn-sdk-rust, kn-edge, kn-identity |
| C3 | `kn_edge_core::routing::tests::{protected_resource_metadata_from_the_document, unflagged_and_disabled_are_404, anonymous_prm_never_calls_authz_head, prm_trailing_slash_is_one_document, cors_public_is_never_refused}`; `kn_edge_core::metrics::tests::prm_metric_is_registered`; `kn_core::routes::tests::route_table` (`core.oauth.protected-resource`) | kn-edge, kn-core |
| C4 | `kn_edge_core::errors::tests::resource_route_challenge_names_metadata`; `kn_core::module_routes::tests::core_401_on_a_resource_route_names_metadata` | kn-edge, kn-core |
| C5 | `kn_edge_core::jwt::tests::{resource_audience_passes_only_on_its_route, resource_audience_needs_app_and_exact_aud, app_token_with_api_audience_is_403_on_resource_routes_only}`; `kn_service::assertion::tests::{rsrc_round_trips, rsrc_needs_app_and_cjti}` | kn-edge, kn-sdk-rust |
| C6 | `kn_core::modules_it::route_calls::{an_app_source_with_rsrc_mints_a_delegated_token, an_app_source_without_rsrc_is_403, rsrc_of_another_route_is_403, an_app_source_on_an_unflagged_route_is_403, the_grant_request_carries_the_resource}`; `kn_service::assertion::tests::step_14_admits_cjti_with_app` | kn-core, kn-sdk-rust |
| C7 | `kn_identity::clients::url::tests::{client_id_shape, refusal_vectors, never_resolved_from_clients_or_apps}`; `kn_identity::clients::tests::platform_id_refuses_url_characters` | kn-identity |
| C8 | `kn_identity::clients::url::it::{fetch_goes_through_egress, private_address_is_refused, allowed_hosts_exception_is_not_used, private_hosts_setting_admits_the_test_host, no_redirect_followed, cap_and_timeout, cache_clamps_max_age, negative_cache, cache_is_bounded, single_flight_per_url, concurrency_caps_are_busy, per_host_rate_is_busy, never_fetched_when_disabled_or_not_allowed}`; `kn_edge_core::admission::it::authorize_url_client_budget_keys_by_address` (the rule set by the test); `kn_rate` `ip_path_budgets_default_is_empty` and `rate-limits.spec.ts › every budget defaults to unlimited…` (no rule: `[]`); `mcp-oauth.spec.ts › a URL client signs in on a stack with no rate admission authority` (not `503`) | kn-identity, kn-edge, kn-sdk-rust, acceptance |
| C9 | `kn_identity::clients::url::tests::{document_checks, unknown_members_ignored, client_uri_shown_only_on_same_site, unsupported_grant_types_ignored}` (the last with Claude's document's members: `authorization_code`, `refresh_token`, `urn:ietf:params:oauth:grant-type:jwt-bearer`, accepted, and the client built with the code and refresh grants only; `["refresh_token", "jwt-bearer"]` without `authorization_code` still refused) | kn-identity |
| C10 | `kn_identity::clients::url::tests::{redirect_same_host_or_subdomain, sibling_subdomain_is_refused, loopback_port_varies, localhost_only_for_url_clients}` | kn-identity |
| C11 | `kn_identity::it::oauth_resources::{resource_required_for_url_clients, connected_app_and_platform_client_resource_is_invalid_target, trailing_slash_is_trimmed, checks_run_in_order, pre_consent_errors_never_redirect, caller_without_permission_is_access_denied, core_down_is_temporarily_unavailable, url_client_scope_is_ignored}` (the last: no scope, an empty one, `openid profile email api` and an unknown value all reach consent, and the pending request, the code, the grant and the consent row hold no scope); `kn_core::internal_it::oauth_resources::{answers_an_active_flagged_route, unflagged_or_disabled_is_404, caller_holds_follows_the_route_permission}` | kn-identity, kn-core |
| C12 | `kn_identity::it::consent::{url_client_always_consents, resource_not_approved_asks, approval_unions_resources, loopback_url_client_asks_every_time, request_holds_the_document_snapshot, rechecks_never_refetch, list_shows_url_clients, redemption_and_refresh_recheck_the_resource}`; `kn_identity::pages::tests::{consent_shows_publisher_host_and_resource, consent_copy_keys_are_seeded}`; `kn_identity::it::consent::migrate_url_client_rows` (a 512-character `client_id`, `resources` without `scopes`, both reasons in the revoke check); kn-shell `src/account/appConsents.test.tsx › shows a URL client's publisher` | kn-identity, kn-shell |
| C13 | `kn_identity::it::oauth_resources::{code_binds_resource, token_resource_must_match, token_resource_trailing_slash_matches, resource_token_claims, refresh_keeps_resource, refresh_rechecks_setting_and_hosts, refresh_without_the_route_revokes_resource_gone, refresh_core_down_revokes_nothing, grant_is_browser_session_bound, grant_cap_revokes_the_oldest, revoke_takes_url_client}` | kn-identity |
| C14 | `kn_core::authz_it::modules::amr_app_is_bound_by_every_pat_rule` (unchanged, now also for a resource token's delegated calls) | kn-core |
| C15 | `kn_identity::consent::audit::tests::{url_client_details, url_client_window_key, no_secret_in_any_entry, a_resource_approval_fits_the_catalog_schema}`, `kn_identity::it::consent::url_clients::resource_decisions_fit_the_audit_catalog`; `kn_core` `event_types` seed check (nullable `appId`) | kn-identity, kn-core |
| C16 | `kn_identity::metrics::tests::client_document_labels_are_bounded`; `kn_identity::clients::url::tests::client_id_path_never_logged` (a capturing subscriber) | kn-identity |
| C17 | `core_settings::seed::tests::{client_metadata_settings_are_guards, tenant_allowed_hosts_narrow, oauth_resource_tenant_values_only_lower}` | kn-core |
| C18 | `kn_mcp::tests::{version_files, route_table_only_grows}` (the new version) | kn-mcp |
| C19 | `kn_mcp::transport::tests::capabilities_list_changed_false` (unchanged rule, named) | kn-mcp |
| C21 | `kn_identity::delegation::tests::{resource_source_admitted_for_its_install, resource_source_of_another_install_refused, resource_claim_without_a_resource_token_refused, third_party_source_still_refused}` | kn-identity |
| C22 | `kn_routes::tests::oauth_resource_serialized_only_when_true` (an older edge loads a document from a core without flagged routes); `scripts/gate_test.sh` order unchanged | kn-sdk-rust |

## 7. Contracts touched

- `kn-protocol/schemas/module/module-routes.v1.schema.json`: `oauthResource` (C1), with invalid
  examples `oauth-resource-not-acting.json` and `oauth-resource-on-wildcard.json`;
  `schemas/module/resource-uri-vectors.json` (new, C2).
- `kn-protocol/schemas/modules/tenant-module-plan.v1.schema.json`: the route capability `oauthResource` (C1).
- `kn-protocol/schemas/internal/kn-assertion.v1.schema.json`: `rsrc` (C5).
- `kn-protocol/schemas/internal/edge-route.v1.schema.json`: `$defs/route` `oauthResource`
  (serialized only when `true`), the `cors` value `public` and the handler
  `protected-resource-metadata` (C1, C3, C22). `tenant-edge-route-policies.v1` is unchanged: its
  `moduleRoutes` items are that `$defs/route`.
- `kn-protocol/schemas/modules/delegation-grant.v1.schema.json`: `claims.resource` (C6, C21).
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
- core's `event-types` rows `consent.*`: nullable `appId`, `clientName`, `clientHost`, `resource` (C15).
- `kn-protocol/errors.yaml`: nothing new (`invalid_target` is an OAuth error, not a JSON:API code).

## 8. Docs to update

- `kn-identity/CLAUDE.md` and `.claude/docs/`: URL clients, the fetch and its cache, `resource`.
- kn-core `docs/runbooks/rate-admission.md`: the optional URL-client rule and its recommended
  values, for an operator who has installed the authority (C8, amendment 2026-12-02).
- `kn-edge/CLAUDE.md`: the PRM route, the challenge, check 6a's resource audience.
- kn-core `docs/modules.md` → Module routes (`oauthResource`), internal routes.
- `kn-mcp/CLAUDE.md` → Connecting a client: a third way, add the URL in the client and sign in.
- `specs/p5/14-mcp.md` §4's OAuth row and C10's last sentence, `specs/p5/01` C8 (11), C10 and
  C13, `specs/p5/08` C17, `specs/p5/09` C1, C4, C5–C8, C10, C11, `specs/p1/10` check 6a and
  `specs/p4/06` C9 and R2 (an anonymous caller now learns that a tenant offers a resource route:
  its PRM is `200` and its `401` names it; the plan text of C1 says so): a note naming this spec's
  amendments, in the build PR.
- kn-shell `src/account/AppConsents.tsx`: the publisher line (C12).
- `.github/security-paths.yaml`: no new path (every touched path is listed already).
- Inventory: `mcp.oauth-discovery` turns green when the cases pass; `mcp.transport` and
  `identity.consent` notes; this status line and `specs/p8/README.md` row 07.

## 9. Review answers

The reviewer bot's review of `108ecae4` (kelta-io/kn-dev#907, comment 7321714731): 8 blocking, 13
non-blocking. Each finding was checked against the cited spec, contract or code before it was
answered (B1: `kn-identity/src/delegation.rs:193-205`; B6: migrations `0014`, `0016`; B7:
`edge-route.v1`, kn-routes `deny_unknown_fields`; B8: kn-files' and kn-observability's route paths;
N8: `clients::problems`).

| Finding | Disposition | Where |
|---|---|---|
| B1 kn-identity refuses a resource token as a delegation source | Accepted. p5/01 C8 (11) is amended narrowly: a resource token is admitted only for the install whose route its resource names, which the grant request carries and kn-identity checks | C6, C21, §6 C21, §7 |
| B2 a connected app gains resource tokens without opting in | Accepted by removal: a connected app sending `resource` is `invalid_target`; pre-registered agents are a product question | C11, §4, Q6 |
| B3 pre-consent errors redirect to an anonymous publisher's URI | Accepted. Every URL-client error before the consent decision is the error page; the check order is stated | C11, §6 C11 |
| B4 the document fetch is unbounded and inherits `allowed-hosts` | Accepted. Public addresses only (a platform-only `private-hosts` for the test stack), single-flight, concurrency and per-host caps, a per-address authorize budget | C8, C17, §6 C8 |
| B5 the anonymous PRM refreshes the document | Accepted. It answers from the document as held | C3, §6 C3 |
| B6 consent and grant storage cannot hold a URL client; the list hides it | Accepted. `client_id` 1–512, both new revoke reasons in the check, p5/09 C11 lists URL clients | C12, C13, §6 C12 |
| B7 the edge's route contract and `resource_name` | Accepted. `edge-route.v1` in §7, rollout order stated; `resource_name` dropped (optional) | C1, C3, C22, §7 |
| B8 the flag on a wildcard route | Accepted. Refused on a path with `*` or `**` | C1, §6 C1 |
| N1 core does not re-check the flag; refresh does not check the route | Accepted. Core requires the flag; refresh reads the route and revokes `resource-gone` | C6, C13, D4 |
| N2 session binding, device sessions, grant cap | Accepted. Bound to the browser session (Q7 for Craig), listed with it, a per-client cap | C13, C17, Q7 |
| N3 the `403` covers every module route | Accepted. Only resource routes; other module routes keep spec p5/08 C17 | C5, §6 C5 |
| N4 the audience rule should fail closed on shape | Accepted. `app` and an `aud` of exactly the URI | C5, §6 C5 |
| N5 trailing slash differs between places | Accepted. One normalization in one function, with vectors | C2, C13, §6 C2, C3, C13 |
| N6 "registrable domain" needs a suffix list | Accepted by narrowing: the `client_id`'s host or its subdomains, no suffix list; single-label hosts are refused | C7, C9, C10 |
| N7 the consent request and its re-checks for URL clients | Accepted. The request holds a document snapshot; re-checks never refetch | C12, §6 C12 |
| N8 the validator claim was wrong | Accepted. Written as a change to `clients::problems` | C7 |
| N9 the PRM route's `cors` mode | Accepted. A new `cors: public`, allowed only with this handler | C3, §7 |
| N10 copy namespace | Accepted. `module.kn-identity.consent.*` | C12 |
| N11 tests and stack details | Accepted. The missing cases and units are added; both files' cases are `forSlice('p8/07')`; `client-docs.test` on 443; the upgrade in `beforeAll` | §6 |
| N12 kn-shell, nullable `appId`, the audit window key | Accepted | header, C12, C15, §7 |
| N13 anonymous callers learn what a tenant installed | Accepted. p4/06 R2 is amended, and the plan text says so | C1, §8 |

## 10. Build notes

Decisions the build took where the text above left a choice or did not fit the code. Each is the
rule now.

- **The PRM route is kn-edge's** (C3): the package route `edge.oauth-protected-resource` in
  kn-protocol `modules/kn-edge/package/routes.json`, the precedent of spec p8/02's
  `apple-app-site-association` handler, not a core route `core.oauth.protected-resource`. kn-edge
  1.11.0. It looks a slug up only in the held tenant registry (`Tenants::routable`): an unknown or
  not yet loaded slug is `404` and is never learned, so the route never waits or calls core.
  `cors: public`'s preflight allows `GET` only.
- **The resource base is `platform.public-base-url`**, read live by the edge (C2). While it is
  blank no route is a resource: no metadata, no challenge, no resource audience. Resource URIs
  may be `http://` when the base is (dev and test stacks), so kn-assertion.v1 `rsrc`,
  delegation-grant.v1 `claims.resource`, oauth-resource.v1, app-consents and the consent event
  types take `^https?://`.
- **`oauthResource: false`** in a module routes file is refused (`const`), as `true` on a route
  that may not carry it is `notAllowed` (C1). `kn_routes::module::tests::oauth_resource_widens` is
  core's: `core_modules::plan::tests::oauth_resource_widens`.
- **An `app` source with `cjti` needs `rsrc`** (C6, step 14 in kn-service's verifier).
- **oauth-resource.v1 carries `principalId`** (the install's service principal), for C21's check.
  Its `title` is the install's module name, else the module id, at most 200 characters. A route
  that names no permission is checked against `API_ACCESS`. An unknown `caller` is `404`.
- **The URL-client budget** (C17, C8's admission bound at the edge) is a member
  `urlClient: true` of an `edge.rate-limit.ip-path-budgets` rule (kn-sdk-rust `kn_rate`,
  `rate-admission.v1` `urlClient`): it matches a `GET` or `HEAD` whose decoded `client_id`
  starts with `https://`, and every `POST`, since the edge never reads a body. The rule an
  operator adds is `{"surface": "issuer", "pathPrefix": "/oauth2/authorize", "urlClient": true,
  "requestsPerMinute": 30, "burst": 30}`; it was seeded until the amendment of 2026-12-02.
- **kn-identity:**
  - The token endpoint builds a URL client from its id without fetching its document (the name is
    the host).
  - A refresh takes a URL client by its id's shape. Under the user lock it checks the setting and
    `allowed-hosts` again and revokes `client-not-allowed` when either fails. Core's resource read
    runs before that lock, so no remote call holds a database lock.
  - For a URL client every error before consent is the error page `NOT_VALID` (`access_denied`
    included); core down is the `503` page.
  - `connected-app.token-issued` is not audited for a URL client: its details require a `kca_` id.
  - The consent snapshot keeps the checked redirect URI only, not the document's list.
  - `resources` holds at most 32 URIs.
- **Test paths:** C12's kn-identity cases are `kn_identity::it::consent::url_clients::…`; C11's
  core cases are `kn_core::internal_it::oauth_resources::…`; the C2 vectors are read in place from
  kn-protocol by kn-routes (a copy under `tests/`), kn-edge (`resource::tests::resource_uri_vectors`)
  and kn-identity.
- **Acceptance:** the `client-docs` host is `compose/client-docs.yaml` in the new overlay
  `compose/overlays/p8.test.yaml` (its CA is the test CA bundle's sixth, and `/compose/client-docs/` is a
  security path). For a URL client every refusal before consent is the same error page, so the
  black-box cases cannot tell `invalid_target` and `access_denied` apart; the
  unit tests do. The fetch bounds, cache lifetimes, the budget and Q7's session binding are unit
  tests only. Since 2026-12-31 the cases are `acceptance/gate/p8.yaml`'s group `mcp-oauth`; the gate
  stacks run the host with its files by content (`compose/overlays/p8.gate.yaml`).

- **kn-mcp is 1.6.0** (C18). p8/05 (kelta-io/kn-dev#920) merged first with 1.5.0, so this slice
  takes the next minor (p8/05 N6); its acceptance cases upgrade an older install to 1.6.0.
- ~~**The seeded `urlClient` rule is `ip-path-budgets`' default**~~ (C8). Undone by the
  amendment of 2026-12-02: `ip-path-budgets`' default is `[]` again, and spec p2/18's "every
  budget defaults to unlimited" case (`acceptance/platform/tests/rate-limits.spec.ts`) expects
  `[]` again.
- **The `rsrc` scheme is never compared** (C2, C6): kn-service refuses an `rsrc` whose scheme is
  not the lower-case `https://` or `http://` the edge writes as a malformed assertion (`401`), so
  core's string comparison (`403` for another spelling) sees only an upper-case host or path.

### Amendment 2026-12-02

Found when Claude Desktop's connector, the first real URL client, signed in to staging. Built in
one kn-dev PR, a security PR: the default lives in kn-protocol's kn-edge package
(`modules/kn-edge/package/platform/setting-definitions.json`, kn-edge 1.12.0), which `kn_rate`'s
`ip_path_budgets_default_is_empty` reads in place; kn-identity `clients::url`; the two acceptance
cases; the runbook.

1. **No seeded URL-client budget** (C8, C17). Staging runs no rate admission authority (no clock
   provider, `edge.rate-limit.authority-installed: false`). The seeded finite rule made the edge
   answer `503 RATE_LIMIT_UNAVAILABLE` to every authorize request whose `client_id` is a URL,
   before any call to core, while a registered client's authorize answered `302`. Spec p2/18
   says no budget is finite on a fresh install; this slice's seed broke that. The default is `[]`
   again, and the rule is one an operator adds after installing the authority. Staging runs with
   a platform value of `[]` until the build lands.
2. **Unsupported grant types are ignored** (C9). Claude's client document lists
   `["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:jwt-bearer"]`, and
   C9 refused it (`grant_types holds a grant other than authorization_code and refresh_token`),
   so no Claude connector could sign in anywhere. `client_of` already gives every URL client the
   code and refresh grants only, so the document's list never widened anything; refusing extras
   protected nothing. `authorization_code` stays required.

### Amendment 2026-12-03

Found when the same connector, after the 2026-12-02 build, signed in to staging again. Built
in one kn-dev PR, a security PR: kn-identity's authorize path for a URL client and its tests, the
acceptance case, kn-identity's `.claude/docs/connected-apps.md` → URL clients.

1. **A URL client's scope is ignored** (C11). The connector's authorize request carried
   `scope=openid profile email api`: kn-mcp's protected-resource metadata names no scope (C3, by
   design), so the client asked for the issuer's whole `scopes_supported`. C11 refused any scope
   next to `resource` with `invalid_scope`, on the `400` error page ("The sign-in request is not
   valid"), so the connector could not sign in. The same request with no `scope` reached sign-in.
   A resource token never carries a scope and its route's permission is the only gate, so the
   requested scope could never widen anything: kn-identity now ignores it (never checked, stored,
   shown or granted) instead of refusing it. This adds no scope to the protected-resource
   metadata or the challenge (§4 stays as it is). A connected app or platform client's scope rules
   are unchanged.
