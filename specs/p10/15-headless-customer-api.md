# P10.15 — Headless customer apps: what the public API must give a first-party app

> **Status:** 🟢 Built (2026-12-16, third pass): R1-R32 are built. Not run: the app-profile suite on a stack (`acceptance/app-profile` typechecks and its cases are written; see Implementation notes, third pass) and the stack-level deprecated-fixture case (`DEPRECATED_FIXTURE`). **Security slice**: it changes which tokens an app receives,
> which origins may call the identity endpoints, which callers may open the realtime socket, and
> adds a claim to the signed assertion and a budget to the edge. Craig reviews the spec; the
> reviewer bot reviews it too. Its code PRs touch security paths (all of `kn-identity/` and
> `kn-edge/`; kn-core `crates/core-authz/`; kn-sdk-rust `crates/kn-service/src/assertion.rs`) and
> wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-edge, kn-sdk-rust, kn-sdk-web (`@kn/sdk`
> codegen), kn-dev (acceptance, inventory) · **Extractor session:** the session that adds this
> file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta serves its own shell and has no profile for
> an outside app. This spec reads Kelta Next as built at `origin/main` `2112f4cbd`: specs p5/08,
> p5/09, p5/11, p8/03, p9/02, p9/10, p2/02, p2/10, p2/18, p2/40, p6/04, kn-protocol's
> `openapi/core/me.yaml`, `openapi/notify/push.yaml`, `errors.yaml` and README rules,
> kn-identity's `connected_apps/registry.rs`, `.claude/docs/refresh.md`, kn-sdk-rust's
> `kn-service/src/assertion.rs`, and the kn-sdk-web `@kn/sdk` package.

"Spec pN/NN" names another slice and its terms are used as defined there. In this spec:

| Term | Meaning |
|---|---|
| customer app | A web app (a single-page app on its own origin) or a native app (iOS, Android) that the tenant builds and runs for its own users, outside the platform shell, using only the public API. |
| first-party | The tenant states that it builds and operates the app. It is a tenant's statement about its own app, not a platform trust level. |
| app profile | The set of `connected-apps` settings, endpoints, headers and behaviors a customer app uses, written once in kn-protocol (R30) and tested by a reference client. |

## 1. Scope

Inventory rows: new `api.app-profile`, `api.tenant-openapi`, `api.deprecation`,
`realtime.app-tokens`, `edge.app-rate-limits`; `identity.connected-app-oauth`,
`identity.native-auth` and `identity.headless-portal-auth` gain notes.

**The job.** A tenant's apps (a web app and iOS and Android apps for its employees and managers)
are built outside the platform shell, view builder and apple renderer. They sign in, switch their
working context, read and write every collection including the tenant's own, upload and download
files, subscribe to changes, register for push, and handle errors, limits and API changes, using
the public API alone, with a typed contract that matches the tenant's collections.

**The finding.** Much of the contract exists. §2.A lists what, with its source, so the implementer
builds none of it. The genuine gaps are nine, each small and generic:

| Gap | What is missing | Rules |
|---|---|---|
| G1 | A `connected-apps` public client has none of the native options a platform client has: no DPoP-bound refresh, no `firstParty`, grants always tied to a browser session, no per-app refresh limits (`kn-identity/crates/kn-identity/src/connected_apps/registry.rs`, `client_of`: `first_party: false`, `require_dpop: false`, `browser_session_bound: true`). | R1–R7 |
| G2 | Identity endpoints answer CORS only for **portal** apps' origins (`registry.rs`: `TenantApps::insert` collects origins only when `is_portal()`), so a web app on the plain code flow cannot call the token endpoint from the browser. | R8–R10 |
| G3 | The realtime socket admits `amr` `oidc` only; an app's token is `amr` `app`, and `kn-service`'s assertion parser rejects `cexp`/`cjti` on `app` without `rsrc` (`assertion.rs`, check 14). | R11–R14 |
| G4 | No budget per app. The edge keys budgets by tenant, member and address (spec p2/18), and the assertion's `capp` is present only on `credential-source` routes. | R15–R18 |
| G5 | No per-tenant OpenAPI document. `GET /api/collection-definitions` serves JSON Schemas and `kn-sdk-types` makes TypeScript types only (spec p2/10); nothing serves an OpenAPI 3.1 document of the tenant's own collections for Swift, Kotlin or any generator. | R19–R25 |
| G6 | No deprecation signal and no written policy for an API change an installed app must survive (kn-protocol README: "no breaking changes in place" says what a major is, not how an app learns). | R26–R29 |
| G7 | Push registration is `apple` only, with app ids from a platform setting (`notify.push-devices`, `native.apple.app-ids`). | R30 (a dependency on spec p10/13) |
| G8 | No normative "app profile" and no reference client that proves the pieces work together. | R31–R32 |
| G9 | A web origin must be listed twice (the app's redirect URI and the tenant API's CORS patterns) and nothing says when one is missing. | R9 |

**Gate suites moved:** none. Black-box cases in a new suite `acceptance/app-profile/`, tagged
`forSlice('p10/15')`, driven by a headless reference client (R32).

## 2. Behavior

### A. What already works (no change; the implementer builds none of this)

| # | Job | Where it is built | Proved by |
|---|---|---|---|
| W1 | **Native sign-in: authorization code with PKCE `S256`, a custom-scheme redirect, refresh with rotation.** A `connected-apps` item of `clientType: public` takes `authorization_code` and `refresh_token`, redirect URIs that are `https`, a literal loopback `http` URI (any port) or a **private-use scheme** of reverse-domain form (RFC 8252 §7.1); PKCE is required of every client; redirect URIs match exactly; `iss` is returned (RFC 9207); a refresh token is single use, reuse revokes the family. | p5/08 C1, C3, C9, C16, C18; p1/09b | p5/08 `connected-apps.spec.ts`; the OIDF conformance plans (kn-identity `conformance.md`) |
| W2 | **The platform's own native client** (`kelta-native`): `<scheme>:/<slug>/auth/callback`, DPoP-bound refresh families, a safe retry of a lost rotation, grants not tied to a browser session, `I/device-sessions`, the device grant. Its app ids come from the platform settings `native.apple.app-ids` and `native.android.app-ids` (operator scope), so an operator who runs the one app of its tenant adds the id with no deploy. | p8/03 R1–R15 | p8/03 `native-client.spec.ts`, `device-sessions.spec.ts` |
| W3 | **A "me" endpoint with the signed-in user's context.** `GET /api/me` (a `principals` resource: `email`, `displayName`, `userType`, `status`, `platformAdmin`; relationships `profile`, `tenant`, `permissions`, `orgAssignment`, `orgNode`), `GET /api/me/permissions`, and `GET /api/me/org-assignments?include=orgNode,profile` (the caller's live assignments, most recently used first, needs only `API_ACCESS`, passes the edge at a non-root binding). | `kn-protocol/openapi/core/me.yaml`; p9/02 R27, R28 | p9/02 `switch.spec.ts` |
| W4 | **A context switch with no re-login.** `POST I/oauth2/token` with `grant_type=refresh_token` and `org_assignment` rebinds the same grant to another live assignment; a target that the sign-in method or `amr` does not satisfy is `400 insufficient_user_authentication` (RFC 9470), and the app re-authorizes with `prompt=select_account`; any other value is `400 invalid_target`. The switch revokes the grant's live access tokens by marker. | p9/02 R19–R21 | p9/02 `switch.spec.ts` |
| W5 | **Every collection is a JSON:API 1.1 resource**, the tenant's own included, with filters, sort, sparse fieldsets, `include`, pagination links, `ETag`/`If-Match`, `_aggregate`, `_history`; every error is a JSON:API error object with a catalog `code` and `meta.requestId`. | p1/08; p2/40; `openapi/core/records.yaml`; `errors.yaml` | `acceptance/metadata-contract/`, p2/40 conformance |
| W6 | **Collection schemas as data, and TypeScript from them.** `GET /api/collection-definitions[/{name}]` serves each collection's active fields, types, constraints, references and (per profile) field security; `kn-sdk-types --base-url … --out …` generates `CollectionTypes` for a tenant's collections and fails a CI check when the file is stale. | p1/07 R23; p2/10 G1–G10 | `@kn/sdk` codegen tests |
| W7 | **Files by presigned links.** Create an attachment (name, size, type, SHA-256), receive a one-write presigned `PUT`, confirm, and download by a presigned `GET`; the bytes never pass the platform. Limits are settings. | p6/04 C3–C9; `openapi/modules/kn-files.yaml` | p6/04 `attachments.spec.ts` |
| W8 | **Realtime.** `wss://<api origin>/{slug}/ws/realtime`, the token in the `kn.bearer.<token>` subprotocol (or `Authorization` header), the versioned subprotocol `kn.realtime.v1`, re-authenticate on close `4001`, limits per tenant and per user. | p2/02 E1–E10; `asyncapi/realtime.v1.yaml` | p2/02 `realtime.spec.ts` |
| W9 | **Push registration (APNs).** `POST /api/notify/push-devices` registers the caller's device (`appId`, `environment`, `locale`, token write-only); a device the provider reports dead is deleted. | p8/02 R52–R54; `openapi/notify/push.yaml` | p8/02 push cases |
| W10 | **Stable errors and rate answers.** `errors.yaml` is a machine-readable catalog (code, status, `since`, description) and `RATE_LIMIT_EXCEEDED` answers `429` with `Retry-After` and `X-RateLimit-*` where finite. A validation rule's refusal is `422 VALIDATION_RULE_FAILED` with `meta.rule` the rule's stable name. | `errors.yaml`; p2/18; p2/26 | `rate-limits.spec.ts`; `validation-rules.spec.ts` |
| W11 | **CORS for the tenant API** is a tenant-writable setting, `edge.cors.allowed-origin-patterns` (exact origins or one leading `*.` label; `Origin: null` never allowed; no credentials); a preflight answers before any credential is read. | p1/10 → CORS | p1/10 CORS cases |
| W12 | **A passwordless web flow for outside people**: a connected app with `signInLinks` (headless sign-in by mailed link, an authorization code redeemed with PKCE), self-signup, a bot challenge. | p5/11 | `headless-portal.spec.ts` |
| W13 | **Per-customer hosts.** A custom host bound to a node serves the API and the issuer on the customer's own name. | p9/10 (🔵 building at `origin/main`) | p9/10's `domains` overlay cases |

### B. G1: the native options for a customer app

A tenant that builds its own app should get the properties the platform's native client has,
by data on the app's `connected-apps` item, without an operator touching a platform setting.
`connected-apps` is a config type (p5/08 C1); each member below is an access attribute
(spec p2/31 R21) and, as p5/08 C3a says, a change that widens an app needs a signed-in admin
session (`amr` `oidc`, `403 CONNECTED_APP_NEEDS_SESSION` otherwise).

| # | Rule |
|---|---|
| R1 | `connected-apps` gains `firstParty` (boolean, default `false`). `true` needs `clientType: public` and `authorization_code` (`400 FIRST_PARTY_NEEDS_PUBLIC_CODE` at `/data/attributes/firstParty`). The app's client then asks **no consent** (as a portal app's does, `registry.rs` `consent: app.require_consent && !app.is_portal()`, whatever `requireConsent` says) and its live refresh families are listed in the user's `GET I/device-sessions` (spec p8/03 R21 lists first-party clients). Its grants stay `amr` `app`: nothing here gives it the `oidc` authentication method (spec p5/08 C17 stands). |
| R2 | `connected-apps` gains `requireDpop` (boolean, default `false`). `true` needs `clientType: public`, `authorization_code` and `refresh_token` (`400 REQUIRE_DPOP_NEEDS_PUBLIC_REFRESH`). It maps onto the client's `requireDpop`, and **spec p8/03 R4–R9 apply as written**: the authorization request carries `dpop_jkt`, the code is redeemed with a DPoP proof by that key, the refresh family is bound to the key (another key on a live token revokes the family, `dpop-mismatch`), and a lost rotation is retried safely for the bound family. This is the app's device binding: the key lives in the device's secure hardware (Secure Enclave, Android Keystore). The access token stays a bearer token (p8/03 C3). |
| R3 | `connected-apps` gains `browserSessionBound` (boolean, default `true`). `false` needs `requireDpop` (p8/03 R2's rule, `400 SESSION_UNBOUND_NEEDS_DPOP`) and means the grant is not tied to a browser session (p8/03 R11): signing out of the browser does not end the app. |
| R4 | **No widening of the platform's own trust.** A connected app with `firstParty` is not a platform client: `POST I/device-approvals` (spec p8/03 R17) still requires a token of the platform's own first-party clients and refuses an app's token (`403 FORBIDDEN`), and `I/device-sessions` lists the app's families only to their own user. |
| R5 | `connected-apps` gains `refreshIdleTimeoutSeconds` and `refreshMaxAgeSeconds` (integers 300–31536000, default null). They are **shortened only**: the family's limits are the smaller of the tenant's `identity.refresh.idle-timeout-seconds` and `max-age-seconds` and the app's (kn-identity `refresh.md` → Lifetimes, `Values::shortened`). A web app on a shared computer wants hours, a phone app weeks, and both are one tenant. As every lifetime there, a change applies to families started after it. |
| R6 | Native redirect URIs of a connected app are its own `redirectUris` (the private-use scheme of its reverse domain, exact match, p5/08 C3); the platform settings `native.*.app-ids` remain only the platform's native client's (W2). A tenant's app never needs an operator. |
| R7 | The plan of a connected app shows the new members in its access section (spec p2/31 R21). The validator is core's `connected-app-rules` (spec p5/08), the registry mapping is kn-identity's `client_of`: both change in the same PR; `kn-protocol`'s `connected-app.v1` (the internal row) gains the members. |

### C. G2, G9: CORS for a web app

| # | Rule |
|---|---|
| R8 | kn-identity's CORS for `POST I/oauth2/token`, `POST I/oauth2/revoke`, `GET`/`POST I/userinfo` and their `OPTIONS` preflights allows, per tenant, the origins (`https`, or literal-loopback `http`) of the `redirectUris` of **every active `public` app** with `authorization_code`, not only portal apps (today `TenantApps::insert` collects origins only for `is_portal()`; p5/11 C10). **Never with credentials**, as p5/11 C10: a public app keeps its refresh token in the body (`refreshTokenCookie` is false, p5/08 C9). The set is rebuilt in the registry's `ConfigChanged` handler (rule 3). A confidential app's origins are not added (it has a server). |
| R9 | The tenant API's own CORS stays the tenant setting `edge.cors.allowed-origin-patterns` (W11; the edge holds no app registry, p5/11 D6). To stop the common mistake, a read of a `connected-apps` item carries `meta.warnings` with `API_ORIGIN_NOT_ALLOWED` and the origin for each of the app's web redirect origins that the tenant's effective patterns do not match; the item's setup view shows it. Computed by core when the item is served (core holds the settings); never a refusal, since the API origin of a native app is not a web origin. |
| R10 | A custom host (p9/10) that is `ACTIVE` for the tenant is an allowed identity origin already (p9/10 R28); it is not an API origin for R9's check unless the pattern setting lists it. Stated so the two are not confused. |

### D. G3: realtime for a first-party app

Spec p2/02 admits `amr` `oidc` on the socket; p5/08 C17 kept the `app` method off it ("slice 11
may admit it for portal apps; no portal frontend uses it"). A customer app is the case that does.

| # | Rule |
|---|---|
| R11 | `connected-apps` gains `realtime` (boolean, default `false`, an access attribute). `true` needs `firstParty` (`400 REALTIME_NEEDS_FIRST_PARTY`). |
| R12 | **The edge** signs `cexp` and `cjti` for a `ws` route when the token's `auth_method` is `app` and the app is known to admit it. The edge holds no app registry (p5/11 D6), so the assertion carries `capp` (R15) and **core decides**: kn-sdk-rust's `kn_service::assertion` check 14 admits `cexp`+`cjti` for `amr` `app` on a `ws` route (a `route` claim kind `ws`), in addition to `oidc` and to `app` with `rsrc`; every other combination stays malformed. An older parser refuses the new combination, which fails closed (rollout as p5/08 C17: SDK release, consumers, edge, then identity). |
| R13 | **Core's handshake** (spec p2/02 → Handshake) takes `amr` `oidc`, or `amr` `app` whose `capp` names an **active** connected app of the tenant with `realtime: true`; any other `app` caller is `403 FORBIDDEN`. It reads the app row from core's own registry, changed only in its `ConfigChanged` handler (rule 3). The principal, the limits, the per-event check as the user and the `4001` re-authentication are unchanged. |
| R14 | An app that is deactivated, loses `realtime`, or is deleted ends its sockets: core's reconcile (p5/08 C10) already revokes its grants, the revocation marker (`j.<jti>`) reaches the socket's `cjti` check, and the socket closes `4001`. A socket past `cexp` closes as for any token. |

### E. G4: a budget per app

Spec p2/18 decided, on 2026-11-06, that every budget has a seeded default of **unlimited** and an
override; no tiers. A per-app budget follows that rule.

| # | Rule |
|---|---|
| R15 | **The assertion names the app on every route** for `amr` `app`: `capp` (today only on `credential-source` routes, `assertion.rs` field `app`) is present on every route the edge forwards for an `app` token, signed with the rest. It is an identifier, not a secret; no log or metric label carries it except R17's. |
| R16 | `connected-apps` gains `rateLimitPerMinute` (integer 1–1000000 or null, default null: no per-app cap, an access attribute). The platform setting `edge.rate-limit.app-per-minute` (platform and tenant scope, default **null**, spec p2/18's definition rules: a number or null, never `0` as "off") is the default for every app that sets none. |
| R17 | **Admission.** (Resolved, second pass: the setting `edge.rate-limit.app-per-minute` is the switch and the default. The edge, which holds no app registry, calls admission for an `app` token only when the setting is a number, sending `appId`; core adds the key from its registry's value, else the default. An app's own `rateLimitPerMinute` on a tenant whose setting is `null` does nothing, so the edge never needs the registry.) A finite per-app budget is a budget key `(tenant, app)` in spec p2/18's synchronous admission, taken in the same Core call as the tenant and member keys (no extra call), after authentication, for requests whose assertion has `capp`. Past it the answer is `429 RATE_LIMIT_EXCEEDED` with `Retry-After` and `X-RateLimit-Remaining: 0`, and `meta.budget` `app`. An unlimited path makes no admission call (p2/18's rule stands). Core reads the app's value from its own registry (rule 3). To confirm while implementing: p2/18's "at most two Core calls" bound still holds with the added key. Metric `kn_edge_rate_limited_total{budget}` gains the label value `app`; no label carries an app id. |
| R18 | The app's budget never raises the tenant's or the member's: all applicable keys must admit (p2/18). Turning `rateLimitPerMinute` to null removes only the app key. |

### F. G5: a typed contract per tenant

W6 gives TypeScript. A Swift or Kotlin client, an API gateway, or a test tool needs the standard
format. One generated document serves them all and is derived from the data that already drives
the record API.

| # | Rule |
|---|---|
| R19 | **`GET /{slug}/api/openapi.json`** answers an OpenAPI 3.1 document of the tenant's API **as the caller may use it**, `Content-Type: application/vnd.oai.openapi+json;version=3.1.0` (`406` for an `Accept` that excludes it and `application/json`), needing `API_ACCESS` (any signed-in user, portal users included, and an `app` token). The dotted name cannot collide with a collection (`^[a-z][a-z0-9_-]*$`), but it is a new static `/api` route in kn-core's one router and the route-table snapshot test must show it registered ahead of the `/api/{collection}` parameter (CLAUDE.md pitfall: a catch-all under `/api` shadows more specific GETs). It joins `x-kn-tree: {scope: self}` and is not an agent tool (`x-kn-agent: {expose: never}`). |
| R20 | **Content.** (a) For every **data** collection the caller may read (collection read permission, spec p2/04; a system data collection included, config types excluded): `GET`/`POST /api/{name}`, `GET`/`PATCH`/`DELETE /api/{name}/{id}` with the operations the caller's write permission allows; a resource schema built from the collection's `schema` (`collection-type-schema.v1`, which `collection-definitions` already serves per collection, spec p2/10: the field types, `required`, `enum` from picklists, the constraints, `readOnly`), embedded under `components.schemas` and wrapped in the JSON:API resource envelope, with `deprecated` added (R27); references as relationships with the target `type`; the list parameters (`filter[<field>][<op>]` with the operators of that field's type from `openapi/core/records.yaml`'s matrix, `sort`, `fields[<type>]`, `include` with an `enum` of the relationship paths, `page[…]`). (b) A field the caller's profile has `HIDDEN` (field security, spec p2/24) is **absent**, a `READ_ONLY` one is `readOnly` (to confirm whether `schema` is already filtered per caller; if not, the document applies the record API's own field-read rule). (c) The platform operations an app calls: the operations of kn-protocol's `openapi/**` tagged `x-kn-app-surface: true` (`me`, `me/org-assignments`, `me/permissions`, the files routes, the push device routes, `collection-definitions`, `settings`) merged by `$ref` from a generated `kn-protocol/generated/app-surface.json` (the pattern of `agent-surface.json`). (d) `components.schemas.Error` with the error object and `code` an `enum` of the catalog's codes, `x-kn-error-catalog` a link to `errors.yaml`'s published form. (e) For each collection, `x-kn-validation-rules`: the names of its active validation rules and their `errorField` (never a formula or message), so an app maps `meta.rule` to its own localized text. |
| R21 | **Identity.** `info.version` is `<contract major>+<definitionVersion>` where `definitionVersion` is the SHA-256 of the served collections' `schemaHash` values (`collection-schema.v1`, each the hash of the collection's schema) in name order; `ETag` is that value; `If-None-Match` answers `304`. `Cache-Control: private, max-age=0, must-revalidate`. A schema change in a collection changes the version, and nothing else does. |
| R22 | **Same data, one source.** The document is generated from the same collection definitions as `collection-definitions` and from the same permission and field-security filters, by one function in `core-api`; a test fails when a field the schema endpoint serves is missing from the document or the reverse (the agreement `acceptance/metadata-contract/` already checks between the collection schema and the record API, spec p2/10 → Scope). |
| R23 | **Limits.** The document is served from core's in-memory definitions (no per-request database walk beyond what `collection-definitions` does), capped at `api.openapi-max-bytes` (setting, platform, 262144–33554432, default 8388608); past it `413 OPENAPI_TOO_LARGE` with `meta.hint` "request one collection with `?collection=<name>`". `?collection=<name>` (repeatable) narrows the document to named collections, `404` for one the caller cannot read. |
| R24 | **Generators.** kn-sdk-web's `kn-sdk-types` gains `--from-openapi <url>` (the document in place of `collection-definitions`), producing the same `CollectionTypes`; a recipe in kn-protocol `docs/app-profile.md` names the generators for Swift and Kotlin from the document. CI validates the document with an OpenAPI 3.1 validator and runs `openapi-typescript` over it for the fixture tenant (R32); a Swift or Kotlin generation is documented, not a CI gate (§5 Q6). |
| R25 | The document never carries a value, a record, a secret, another tenant's name, an org node's id or a setting's value; it describes shapes. A `PORTAL` caller's document lists only what that caller may read (the same filters). |

### G. G6: how an installed app learns of a change

Nothing is in production yet. The policy starts with the first shipped app, and the mechanism is
small.

| # | Rule |
|---|---|
| R26 | **The policy** is written in kn-protocol `docs/app-profile.md` and enforced by lint where it can be: within one contract major, a change to what an app sees is **additive** (a new optional attribute, a new operation, a new error code, a new enum value, a new field type); an app must tolerate unknown attributes, enum values and codes. A removal or a meaning change ships as a new major beside the old (kn-protocol README rule), and the old one is **deprecated** for at least 180 days before it is removed, by R27. |
| R27 | **Deprecation is data.** An OpenAPI operation in kn-protocol may carry `deprecated: true`, `x-kn-sunset` (an RFC 3339 date) and `x-kn-replaced-by` (an `operationId`). A response of such an operation carries `Deprecation: true` (RFC 9745's boolean form), `Sunset: <HTTP-date>` (RFC 8594) and `Link: <…>; rel="successor-version"`, added by the service that owns the route from the generated `kn-protocol/generated/deprecations.json`. A kn-protocol lint refuses `x-kn-sunset` fewer than 180 days after the commit date that introduced `deprecated`, and refuses removing an operation whose sunset has not passed. A tenant's **collections and fields** gain the optional boolean `deprecated` (collection and field definitions, default `false`; display only: no behavior changes), served by `collection-definitions` and as `deprecated: true` in R20. |
| R28 | Metric `kn_api_deprecated_calls_total{operation}` (no tenant or app label) counts calls of deprecated operations, and the audit "access" log of the edge carries the operation id when the route is deprecated, so an operator finds which apps still call it from the request log. No app version is sent or asked by the platform: a tenant that wants a minimum app version defines a client-exposed setting (`exposure: client`, spec p1/04, read at `/api/me/settings`) and the app reads it (§5 Q5). |
| R29 | The contract major of the public API is the kn-protocol `openapi/core` `info.version` major; `GET /api/openapi.json`'s `info.version` carries it (R21). A change of major is announced in `docs/app-profile.md`'s changelog in the PR that makes it. |

### H. G7: push

| # | Rule |
|---|---|
| R30 | **A dependency, not a design.** Spec p10/13 (notification channels) owns push delivery, Android (FCM) and the device registry's contract. This spec requires of it, and tests only at the seam: (a) registration is admitted from an `amr` `app` token of a `firstParty` app (kn-notify's `push-devices` routes are `x-kn-caller: member`; to confirm that the edge's `app` admission reaches them); (b) a tenant's own app ids for push come from the app's `connected-apps` item or a tenant-scope setting, not only from the platform setting `native.apple.app-ids`, so a tenant that is not the operator can register its app; (c) the registration's `platform` enum grows to `android`. Until p10/13 builds them, this spec's reference client skips the push step (R32). |

### I. G8: the app profile and the reference client

| # | Rule |
|---|---|
| R31 | **`kn-protocol/docs/app-profile.md`** is the normative profile of a customer app, short and checkable: (1) register the app (`connected-apps`: `clientType: public`, `grantTypes: ["authorization_code","refresh_token"]`, `redirectUris`, `firstParty`, `requireDpop`, `browserSessionBound`, `scopes` `openid profile email api`, `realtime`, `rateLimitPerMinute`); (2) sign in (the authorization request with PKCE `S256` and `dpop_jkt` where DPoP is required, the redirect forms for web and native, `iss` and `state` checks, the token request with the DPoP proof); (3) the boot reads (`/api/me`, `/api/me/org-assignments`, `/api/openapi.json`) and the context switch (W4); (4) the headers an app sends and reads (`Authorization`, `Accept: application/vnd.api+json`, `If-Match`, `X-Request-Id`; `Retry-After`, `X-RateLimit-*`, `Deprecation`, `Sunset`); (5) refresh handling (single flight, a lost answer retried only with DPoP, `invalid_grant` ends the session); (6) files, realtime and push; (7) the error `code` and `meta.rule` rules; (8) CORS (R8, R9); (9) deprecation (R26–R28). It states what an app must not do (keep a refresh token in a cookie it can read, put a token in a URL). It is the document an app team reads. |
| R32 | **A reference client** (`acceptance/app-profile/support/reference-client.ts`, Node, no browser) implements R31 end to end against a stack and is the suite's driver: register an app as an admin, sign in with a loopback or private-use redirect and PKCE (and DPoP), read `/api/me`, switch assignments, create a tenant collection, fetch `/api/openapi.json`, validate it, generate types with `openapi-typescript` and compile a typed call, upload and download a file by presigned link, open the socket, read a push registration (skipped until p10/13), exceed a per-app budget, call a deprecated fixture operation, and run a CORS preflight from the app's origin. The suite is the executable form of the profile; a profile change without a suite change fails review. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `connected-apps` gains `firstParty`, `requireDpop`, `browserSessionBound`, `refreshIdleTimeoutSeconds`, `refreshMaxAgeSeconds`, `realtime` and `rateLimitPerMinute` (all access attributes); the internal row `connected-app.v1` carries them. | yes | G1, G3, G4: a customer app's properties are data on its item (rule 1), as the platform client's are. |
| C2 | Identity CORS covers every active public code-flow app's origins, without credentials. | yes | G2. Today a plain web app cannot call the token endpoint from a browser. |
| C3 | Assertion: `capp` on every route for `amr` `app`; `cexp`/`cjti` admitted for `amr` `app` on a `ws` route. | no (services) | G3, G4. |
| C4 | Core's realtime handshake admits `amr` `app` of an active `realtime` app. | yes | G3. |
| C5 | A per-app budget key and the setting `edge.rate-limit.app-per-minute`, default unlimited. | yes | G4; p2/18's decision. |
| C6 | `GET /api/openapi.json`, the generated `app-surface.json`, `kn-sdk-types --from-openapi`, the setting `api.openapi-max-bytes`, the error code `OPENAPI_TOO_LARGE`. | yes | G5. |
| C7 | `Deprecation`, `Sunset` and `Link` headers from `x-kn-sunset`; the `deprecated` attribute of collections and fields; the deprecation lint. | yes | G6. |
| C8 | `meta.warnings` `API_ORIGIN_NOT_ALLOWED` on a connected app. | yes | G9. |
| C9 | `docs/app-profile.md` and `acceptance/app-profile/`. | no | G8. |

## 4. Not ported

Nothing: no reference exists. Not built here, on purpose:

| What | Why |
|---|---|
| Device attestation (App Attest, Play Integrity) | DPoP binds the refresh family to a hardware key (R2). Attestation proves which binary holds it; no tenant asked (§5 Q4). |
| Swift and Kotlin generators in the platform | Standard generators read R19's document (R24). |
| Multipart or resumable upload | Spec p6/04's single presigned `PUT` with `files.max-upload-bytes` (25 MiB default) is the contract. |
| Cookie-based sessions for a customer web app | A cross-origin app keeps its refresh token in the body (W1); a same-site backend-for-frontend is the app's own server and uses a confidential app. |
| A "minimum app version" check | R28: a client-exposed setting the tenant defines. |
| Universal-link or app-link hosting (`apple-app-site-association`, `assetlinks.json`) | The app's own web host. A mailed sign-in link needs an `https` redirect URI (p5/11), which the app registers. |
| A new authentication method for customer apps | `app` stays; `oidc` is the shell's (p5/08 C17). |

## 5. Open questions

For Craig. Each has my recommendation.

1. **Should a first-party app skip the consent screen?** (R1.) *Recommend yes, by the explicit
   `firstParty` flag only a signed-in admin can set* (p5/08 C3a), as a portal app already skips it.
   The tenant is saying it owns the app. A third-party app keeps `requireConsent`.
2. **Do first-party apps stay `amr` `app` (restricted) or become `oidc` (like the shell)?**
   *Recommend `app`, with opt-in `realtime`.* `app` already forbids PAT minting, session-only routes
   and config-plan approval for a token an app holds, which is right for a customer app.
3. **A default per-app budget.** (R16.) *Recommend null (unlimited)*, as p2/18's decision of
   2026-11-06; a tenant sets `edge.rate-limit.app-per-minute` or one app's value.
4. **Device attestation.** (§4.) *Recommend defer.* DPoP gives key binding; attestation needs a
   per-store verifier service and a credential, a slice of its own if a tenant needs it.
5. **A forced-upgrade mechanism.** (R28.) *Recommend no platform feature*: a tenant-defined
   client-exposed setting plus the app's own check is data and needs no deploy.
6. **Swift and Kotlin generation in CI.** (R24.) *Recommend documented recipe only*: the CI cost
   (toolchains) buys little over the validator and the TypeScript smoke, and the document is
   standard OpenAPI 3.1.
7. **Serve the document to portal users too.** (R19.) *Recommend yes*, with the same permission and
   field-security filters: it describes only what that caller may read, and a portal app needs it.

## 6. Test map

`app` = `acceptance/app-profile/tests/` (the reference client of R32, `forSlice('p10/15')`); KI-it =
kn-identity integration tests; KC-it = kn-core DB tests.

| Rule | Test | Where |
|---|---|---|
| W1–W13 | the existing cases named in §2.A (listed, not rewritten); `app › profile › the whole profile runs end to end` is the chain of R32 | black-box |
| R1 | `app › connected apps › firstParty asks no consent and lists in device sessions`; `› firstParty needs a public code app`; `kn_core::authz_it::connected_apps::first_party_validation` | black-box; kn-core |
| R2 | `app › dpop › a bound app's code needs a proof, its refresh is bound, another key revokes the family, a lost rotation is retried`; `KI-it::connected_apps::require_dpop_maps_onto_the_client`; `kn_core::authz_it::connected_apps::dpop_needs_public_refresh` | black-box; kn-identity; kn-core |
| R3 | `app › dpop › an unbound-session app survives a browser sign-out`; `› browserSessionBound false needs DPoP` | black-box |
| R4 | `app › connected apps › an app token cannot approve a device`; `› device sessions list only the caller's own` | black-box |
| R5 | `app › refresh › an app's limits only shorten the tenant's`; `KI-it::refresh::app_limits_are_shortened_only` | black-box; kn-identity |
| R6 | `app › native › a private-use scheme redirect signs in with no platform setting` | black-box |
| R7 | `kn_identity::connected_apps::registry::tests::maps_the_native_members`; `kn_core::config_it::connected_apps_plan_shows_the_new_members_as_access` | kn-identity; kn-core |
| R8 | `app › cors › a public app's origin gets CORS on token, revoke and userinfo without credentials`; `› another origin gets none`; `› a confidential app's origin gets none`; `kn_identity::connected_apps::registry::tests::public_origins_are_collected`, `::reload_only_in_handler` | black-box; kn-identity |
| R9, R10 | `app › cors › a web redirect origin the tenant patterns do not match shows API_ORIGIN_NOT_ALLOWED`; `› listing the origin clears it` | black-box |
| R11 | `app › realtime › realtime needs firstParty` | black-box |
| R12 | `kn_service::assertion::tests::app_with_ws_route_admits_cexp_and_cjti`, `::app_on_a_non_ws_route_with_cexp_is_malformed`, `::an_older_parser_refuses_it`; `kn_edge_core::auth::tests::app_ws_carries_capp` | kn-sdk-rust; kn-edge |
| R13, R14 | `app › realtime › an app token opens the socket only when the app is active and realtime`; `› another app, an inactive app, a non-realtime app are refused`; `› deactivating the app closes its sockets`; `KC-it::realtime::app_handshake_reads_the_registry` | black-box; kn-core |
| R15 | `kn_edge_core::assertion::tests::capp_on_every_app_route`; `kn_service::assertion::tests::capp_needs_amr_app` | kn-edge; kn-sdk-rust |
| R16, R17, R18 | `app › limits › a per-app budget answers 429 with Retry-After and meta.budget app`; `› unlimited by default makes no admission call`; `› the tenant and member budgets still apply`; `› clearing the app budget removes only its key`; `kn_core::authz_it::rate_limits::app_key_shares_the_one_admission_call` | black-box; kn-core |
| R19, R21 | `app › openapi › the document is served, versioned, conditional and content-negotiated`; `kn_core::routes::tests::route_table_snapshot` (the static route ahead of the collection parameter) | black-box; kn-core |
| R20 | `app › openapi › every readable collection has its operations, typed attributes, relationships, filters and includes`; `› a field hidden by field security is absent`; `› a read-only profile has no write operations`; `› validation rule names are listed, formulas never`; `› the platform operations tagged x-kn-app-surface are present`; `› the Error schema's code enum is the catalog's` | black-box |
| R22 | `core_api::openapi::tests::agrees_with_collection_definitions` (field by field) | kn-core |
| R23 | `app › openapi › a narrow request returns one collection`; `› past the cap is 413 OPENAPI_TOO_LARGE`; `› an unreadable collection is 404` | black-box |
| R24 | kn-sdk-web `codegen/cli.test.ts › from-openapi equals from-definitions for the fixture tenant`; `app › openapi › the document validates as OpenAPI 3.1 and openapi-typescript compiles it`; docs link check | kn-sdk-web; black-box |
| R25 | `app › openapi › the document holds no record, setting value, node id or other tenant's name`; `› a portal caller's document is the portal profile's` | black-box |
| R26 | kn-protocol lint `app_profile_policy_is_linked_from_readme`; the docs check | protocol |
| R27 | kn-protocol `scripts/deprecations.test.mjs › sunset is 180 days after, removal waits for sunset`; `app › deprecation › a deprecated fixture operation answers Deprecation, Sunset and Link`; `› a deprecated field is marked in the document and the API is unchanged` | protocol; black-box |
| R28 | `app › deprecation › the metric counts and the request log names the operation`; `› a client-exposed setting is readable at /api/me/settings` | black-box |
| R29 | `app › openapi › info.version carries the contract major` | black-box |
| R30 | `app › push › registration is admitted for a first-party app token` (skipped until p10/13 builds it; the skip is listed in the suite README) | black-box |
| R31, R32 | `app › profile › the whole profile runs end to end`; a docs lint that every `app-profile.md` section names its test | black-box; protocol |
| C1–C9 | kn-protocol schema tests (`connected-app.v1`, `connected-apps` collection, `deprecations.json`, `app-surface.json` regenerated and checked by diff), `errors.yaml` checks, `core_authz::compiler::tests::bundle_is_unchanged` | protocol; kn-core |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol (first, rule 9): `packages/core/collections/connected-apps.json` and the generated
`schemas/config/types/connected-apps.v1` (C1); `schemas/internal/connected-app.v1` (the members);
`openapi/core/openapi.yaml` (new: `GET /api/openapi.json`); `x-kn-app-surface` on the operations of
R20 (c) and the generated `generated/app-surface.json` and `generated/deprecations.json` (new scripts
beside `agent-surface.json`'s); `x-kn-sunset`, `x-kn-replaced-by` in the OpenAPI vocabulary
(`docs/`); `schemas/metadata/collection-definition.v1` and `collection-schema.v1` (`deprecated`);
`errors.yaml` (`FIRST_PARTY_NEEDS_PUBLIC_CODE`, `REQUIRE_DPOP_NEEDS_PUBLIC_REFRESH`,
`SESSION_UNBOUND_NEEDS_DPOP`, `REALTIME_NEEDS_FIRST_PARTY`, `OPENAPI_TOO_LARGE`, the warning
`API_ORIGIN_NOT_ALLOWED`); `asyncapi/realtime.v1.yaml` (the admitted authentication methods);
`modules/kn-edge/package/platform/setting-definitions.json` (`edge.rate-limit.app-per-minute`);
core's settings (`api.openapi-max-bytes`); `docs/app-profile.md` (new). kn-sdk-rust: `kn-service`
assertion (`capp` on every `app` route, `cexp`/`cjti` on a `ws` route for `app`).

kn-core: the config type's members and validator (`connected-app-rules`), the realtime handshake,
the admission's app key, `core-api`'s OpenAPI generator and route, the `meta.warnings`, the
`deprecated` attributes, a migration for the `connected_app` and definition columns. kn-identity:
`connected_apps/registry.rs` (`client_of`, the origin set), the validator mapping, the grant limits.
kn-edge: `capp` and the `ws` admission, the deprecation headers (a route-owner concern: core and
kn-identity add them for their own routes). kn-sdk-web: `@kn/sdk` codegen `--from-openapi`. kn-dev:
`acceptance/app-profile/`, the inventory rows.

## 8. Docs to update

kn-protocol `docs/app-profile.md` (new, R31), `README.md` (the rule's link to R26). kn-core
`CLAUDE.md` package map and `docs/config-types.md` (connected apps), `docs/realtime.md`,
`docs/errors.md`. kn-identity `CLAUDE.md`, `.claude/docs/native.md` (a connected app is the
tenant's way; `kelta-native` is the platform's), `refresh.md`, `docs/asvs.json`. kn-edge `docs/`
(`capp`, the app budget). kn-sdk-web `@kn/sdk` README (`--from-openapi`). `acceptance/app-profile/README.md`.
Specs: p5/08, p5/11 (C10's pointer), p8/03, p2/02, p2/18 (the app key), p2/10 (the document),
`specs/p10/README.md` (the lead). `inventory/features.yaml` (five new rows, three notes). This
status line. A **security PR**: it changes kn-identity and kn-edge whole, `core-authz` and the
assertion parser, so it waits for Craig's review.

## Implementation notes (2026-12-16, first implementer pass)

Built, with tests named in the §6 map unless noted:

- R1-R7: `connected-apps` members and migration `0410_headless_app_profile.sql`; validator codes
  `FIRST_PARTY_NEEDS_PUBLIC_CODE`, `REQUIRE_DPOP_NEEDS_PUBLIC_REFRESH`, `SESSION_UNBOUND_NEEDS_DPOP`,
  `REALTIME_NEEDS_FIRST_PARTY`; `firstParty`, `realtime` widen an app and `browserSessionBound=false`
  unbinds one (core-authz `APP_SWITCHES`, `APP_UNBINDERS`); kn-identity maps the members into
  `ClientConfig`/`AppLink`, per-app refresh limits only shorten (`refresh::tests::app_limits_are_shortened_only`),
  and device sessions list a first-party app's sessions.
- R8: the origin set of the identity CORS answer includes the redirect origins of every active
  public code-flow app (never credentials): `preflight::tests::public_app_origins_get_cors_without_credentials`.
- R12 resolved: no route claim existed, so the assertion gains the optional signed claim `rk`
  (`"ws"`), signed by the edge for an `app` token on a `ws` route and required by the parser for
  `cexp`/`cjti` with amr `app`; `capp` is signed on every `app` route. Tests live in
  `kn_edge_core::assertion::tests` (`capp_on_every_app_route`, `app_ws_carries_capp`) and
  `kn_service::assertion::tests`.
- R13-R15: core `AppRegistry` (`kn-core/src/app_registry.rs`), refreshed only by `ConfigChanged`
  (rule 3), consulted by `RecordGate::admit_socket`; R14 needs nothing new (the reconcile revokes
  the app's grants and the marker closes the socket with 4001).
- R19-R23, R25: `core_api::openapi` (pure generator, unit-tested incl. `agrees_with_collection_definitions`
  and the version rule) and `GET /api/openapi.json` in core-authz (`collections::openapi`), setting
  `api.openapi-max-bytes`, `OPENAPI_TOO_LARGE`, edge route `core.api.openapi`; `app-surface.json` is
  generated by `kn-protocol/scripts/app-surface.mjs` and embedded through a listed symlink.
- R26, R27, R29, R31: `kn-protocol/docs/app-profile.md`, the `x-kn-sunset` lint and
  `generated/deprecations.json` (`scripts/deprecations.test.mjs`).

Not built (each needs a decision or work beyond this pass; the rows stay planned or partial):

- R9: the `meta.warnings` `API_ORIGIN_NOT_ALLOWED` on `connected-apps` reads (needs a read hook and
  the `edge.cors.allowed-origin-patterns` setting in core). The error code is not yet in `errors.yaml`.
- R16-R18 (per-app admission budget): needs `kn_rate` app key, the ledger's `Postauth` bundle, the
  `rate-admission.v1` schema's optional `appId` and the setting `edge.rate-limit.app-per-minute`.
  Open decision (R17): the edge has no app registry, so "unlimited makes no admission call" cannot see
  a per-app override; the recommended resolution is that the edge calls admission for every `app`
  token when the setting or any app override is non-null, signalled by a tenant flag in the bundle.
- R24 (`kn-sdk-types --from-openapi`), R28 (metric and the headers), the `deprecated` attribute on
  collection and field definitions, R30 (push seam, depends on p10/13), R32 (the reference client in
  `acceptance/app-profile/`: written as a plan in `docs/app-profile.md` tests, not yet executable).
- Tests of the §6 map that need a database or the compose stack (`authz_it::connected_apps::first_party_validation`
  as a DB test, `realtime::app_handshake_reads_the_registry`, `it::connected_apps::require_dpop_maps_onto_the_client`).

## Implementation notes (2026-12-16, second implementer pass)

Built, with the tests named:

- **R16-R18, R17's open decision.** Resolved as above: no flag in a bundle and no registry in the
  edge; the setting is the switch (`edge.rate-limit.app-per-minute`, kn-edge package 1.15.0, default
  `null`, platform and tenant scope). kn-rate gains `KeyKind::App`, `LimitingKey::App`, `app_key`
  (per minute, `burst_seconds` of burst, hashed client id) and `Postauth.appId`;
  `rate-admission.v1` gains `appId` and the limiting key `app`; migration `0415_rate_app_key.sql`
  widens the head table's `key_kind`. Core's ledger reads the setting in the admission transaction
  and the app's own number from `AppRegistry` (rule 3) through the `AppBudgets` trait; a tenant with
  no daily budget still admits the app key alone (`app_key_alone_on_an_unlimited_tenant`). "At most
  two Core calls" holds: the app key joins the one postauth call. A `429` of the app's key carries
  `meta.budget: app` (`errors.yaml` meta `budget`; kn-edge-core `errors::tests::an_app_denial_names_its_budget`).
  Tests: kn-core `admission::it::app_key_shares_the_one_admission_call`,
  `::app_budget_is_off_while_the_setting_is_null`, `::app_key_alone_on_an_unlimited_tenant`;
  kn-rate `keys::tests::an_app_key_is_per_minute_and_per_client`. Not tested: the edge's choice to
  call (an `app` token with the setting a number and an unlimited tenant) in a pipeline test; the
  black-box case `app › limits` covers it.
- **R9, R10.** `kn-core/src/app_origin_warnings.rs`, a `RecordMeta` (`meta.warnings`) of a
  single-record read of `connected-apps`, from the tenant's effective `edge.cors.allowed-origin-patterns`
  (tenant, else platform, else default) read in the read's transaction; `API_ORIGIN_NOT_ALLOWED` is a
  `findings` code of `errors.yaml`. Units: `app_origin_warnings::tests`. The black-box cases are in
  the suite.
- **R24.** `kn-sdk-types --from-openapi <workspace url>` (like `--base-url`, token from
  `--token-env`) rebuilds each collection's schema from the document: `<Type>Attributes` now carries
  `x-kn-type`, `x-kn-schema-hash` and `x-kn-relationship-properties`. Test:
  `codegen/sources.test.ts › tenant OpenAPI source`. The fixture-tenant equality case needs a stack
  and is in the suite.
- **R28 (all but the attribute).** `kn_service::Deprecations` (`kn-service/src/deprecation.rs`):
  a layer inside the trace layer adds `Deprecation: true`, `Sunset` (HTTP-date) and
  `Link: <successor>; rel="successor-version"` from `generated/deprecations.json` (symlinked into
  kn-core and passed with `Service::deprecations`), counts `kn_api_deprecated_calls_total{operation}`
  and records `kn.api.deprecated` on the service's request span; the edge records the route of a
  deprecated answer on its entry span (`kn.api.deprecated`, `audit::REQUEST_SPAN_FIELDS`). Test:
  `deprecation::tests`. The edge names its route label, not the operation id, because it holds no
  operation ids: the service's span names the operation.
- **R30.** Checked against kn-notify as built: (a) the edge admits an `app` token on a `member`
  route, and kn-notify takes it, so registration is admitted (not yet run on a stack); (c) the
  `android` platform and `native.android.app-ids` exist. **Not built (b):** a tenant's own app ids.
  `native.apple.app-ids` and `native.android.app-ids` are platform-scope and are also the platform
  client's redirect-scheme list (spec p8/03 R3), so widening them to tenants would let a tenant
  extend the platform client's schemes. It needs its own key read by kn-notify's registration
  check (`push/api.rs`, a listed path); left to a slice that touches kn-notify.
- **R32.** `acceptance/app-profile/` (package, config, `support/reference-client.ts`,
  `tests/profile.spec.ts`): written, not typechecked with an install and not run on a stack. It
  borrows the org-tree suite's sign-in driver. The DPoP and private-use-scheme cases of the profile
  are not in the file yet.
- **Fixed on the way:** the setting `core.openapi.max-bytes` was in a namespace the core package does
  not own (`core`), which failed `migrate` in every DB test; it is `api.openapi-max-bytes` (fixed upstream in the same way).

**Remains:** R28's `deprecated` attribute on collection and field definitions (a column on
`collection` and `field`, the kernel spec, `collection-definitions`, config plan and the
generated types; the document generator already reads it from the served definition); R30 (b);
running the suite; `x-kn-sunset` fixture operations to prove the headers on a stack.

## Implementation notes (2026-12-16, third pass)

- R28 `deprecated`: a boolean on `collections` and `fields` (migration `0416_deprecated_attribute.sql`,
  kernel members, `define.rs` key lists, the served definition and its two JSON Schemas). The OpenAPI
  generator already read it; `authz_it::definition_reads::deprecated_is_served_and_drawn_into_the_document`
  proves the flag reaches the document. The deprecated fixture operation is a test on the listener
  router (`kn-service router::tests`), not a production route; the stack-level case runs only when
  `DEPRECATED_FIXTURE` names an operation.
- R30 (b): the tenant setting `notify.push.app-ids` (array, tenant scope, admin exposure) extends
  the registration check of `native.apple.app-ids` and `native.android.app-ids` for that workspace
  only (`Values::registration_app_ids`). The platform lists also hold the platform client's redirect
  schemes, so they are not widened. Sending to a tenant's own app id still needs a platform
  credential bound to that id: the sender and the vault read the platform lists only.
- R9's `app_origin_warnings.rs` is advisory (`meta.warnings` on a read) and enforces nothing, so it is
  not a security path and is not added to `.github/security-paths.yaml`.
- R16-R18: `kn_edge_core::pipeline::tests::an_app_token_asks_core_for_its_budget_only_when_the_setting_is_a_number`
  is the edge-decision pipeline test of the app admission call.
- R24: `--from-openapi` read the document through the JSON:API client, which refuses the
  `application/vnd.oai.openapi+json` media type; it now downloads the file and parses it. CLI cases:
  `kn-sdk-web/packages/sdk/src/codegen/sources.test.ts`.
- R32: the suite gained the DPoP cases (bound code needs a proof; refresh is bound; another key revokes
  the family; an unbound-session app survives sign-out), the private-use native scheme case, and the
  push registration case. Typechecked with `tsc --noEmit`; not run on a stack.
