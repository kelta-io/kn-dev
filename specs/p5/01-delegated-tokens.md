# P5.01 — Delegated tokens

> **Status:** ✅ Built (2026-11-17, [#631](https://github.com/kelta-io/kn-dev/pull/631)). Spec reviewed (Craig, 2026-11-14; drafted 2026-11-14). Q1 and Q2 are decided as
> recommended ("i will accept your recommendations"), and Q3, raised by the reviewer bot's B1, too
> ("Accept Q3"); §5. Craig reviews every Phase 5 spec
> (specs/p5/README.md → Decisions Q5); the Phase 4 auto-approve exception does not apply. Security slice: the reviewer
> bot reviews this spec before Craig, and its findings and answers go in §9. Code PRs will touch
> security paths: all of kn-identity (the delegation grant, the delegated token, the revoke
> cascade); all of kn-edge (`auth_method` `delegated`, the source check, the actor's principal
> check); kn-core `crates/core-authz/` (the two-sided decision), `crates/core-modules/` (the token
> client's delegation request, route calls that act for the caller, the contributor's consent
> entries), `crates/core-identity-data/src/pats.rs` (the `pid.` marker), `crates/core-metadata/`
> (`Actor`, `changedVia`); kn-sdk-rust `crates/kn-service/src/assertion.rs` (`Amr::Delegated`, `act`),
> `crates/kn-routes/` (`actsFor`), `crates/kn-revocation` (the `pid.` key), `crates/kn-jose/` and
> `crates/kn-module/` (the route call's token); kn-dev `kn/src/serve.rs` only if wiring changes.
> They never auto-merge (CLAUDE.md rule 10 as written, Q5).
> **Repos:** kn-identity, kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev (`acceptance/auth/`) ·
> **Extractor session:** the p5/01 extractor session, 2026-11-14 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).
> **Amended by p8/07** ([kn-dev spec p8/07](../p8/07-mcp-oauth-discovery.md)): C8 (11), C10 (1) and C13 step 14: on an acting route whose row carries `oauthResource`, an `app` source is admitted when it holds the edge's `rsrc` claim equal to that route's resource URI; else it is `403`. `cexp` with `cjti` now needs `amr` `oidc` or `app`, and `app` with `cjti` needs `rsrc`. Core's grant request carries `claims.resource`, and kn-identity admits such a source only for that install (C6, C21).
> **Amended 2026-12-13 (C22–C28, §5 Q4–Q9, §9 A1–A6): the install principal's token on an acting route.** Craig decided (2026-12-13) that core also sends the install's principal token on an acting route that declares `principal: true`, as a second header (`Kn-Principal-Token`) bound by its own assertion claim (`pth`), so kn-billing's node routes (spec p9/11 R42, R43) can read the module's own rows. The amendment is 🟡 built (2026-12-13) in [#1066](https://github.com/kelta-io/kn-dev/pull/1066), awaiting Craig's review; its SDK half ships in kn-sdk-rust `v0.47.0`. The review findings R1–R11 (§9) are adopted under Craig's standing approval of 2026-12-13, and §5 Q10 is Craig's decision. Its code PRs touch security paths (kn-identity, kn-core `crates/core-modules/`, kn-sdk-rust `crates/kn-jose/`, `crates/kn-module/`, `crates/kn-routes/`) and wait for Craig (CLAUDE.md rule 10).

Reference paths are relative to the `kelta-io/kelta` checkout. `MCP/` =
`kelta-mcp/src/main/java/io/kelta/mcp/`, `W/` = `kelta-worker/src/main/java/io/kelta/worker/`.
"Spec p1/NN" to "p4/NN" are earlier slices, and their terms are used as defined there: `TenantTx`,
`Kn-Assertion`, grant, grant token, revocation marker, `statusChangedAt`, install, module call,
assertion, service principal, service profile, principal token, grant request, module route, route
call, consent, widening. The README's design calls 4 and 7 bind this spec.

## 1. Scope

Inventory rows: none of its own. The README maps no row to slice 01: it is the mechanism kn-mcp
(slice 14) needs to act as its caller, and kn-ai's agents reuse later (README → Not in Phase 5).
The rows it unblocks are `mcp.transport`, `mcp.user-record-tools` and every other `mcp.*` row.

Today the MCP server receives the user's own personal access token, keeps it in memory per MCP
session, and forwards it on every API call (`MCP/auth/PatSessionStore.java`,
`MCP/observe/PatPropagatingToolDecorator.java`). A module installed by URL is untrusted (spec p4
Q1), so Kelta Next never hands it a user's credential (spec p4/06 R5). Phase 4 modules act only as
their install's service principal, whose grants are its own. This slice adds the one other way: a
module acts **for the user who called it**, through a token that:

- kn-identity mints, on core's signed request, as it mints principal tokens (spec p4/02 C19–C22);
- names the user as `sub` and the install's principal as `act.sub` (RFC 8693 §4.1);
- reaches only what the user may do **and** what the admin consented the module may do for a user;
- lives minutes, never past the user's own credential, and ends when that credential, the user or
  the install ends;
- is sent to the module only on a route call of a route that declares `actsFor: "caller"`, which
  the install's consent shows.

Audit, record history and the edge's log name both actors.

It moves no gate suite. Its black-box cases are the new suite `acceptance/auth/`
(`tests/delegated-tokens.spec.ts`, `forSlice('p5/01')`), which the Phase 5 gate runs (slice 23).

### Terms

| Term | Meaning |
|---|---|
| caller | The signed-in user whose request to a module route caused the route call: `sub` of the edge's `Kn-Assertion`, `amr` `oidc` or `pat`. |
| source credential | The caller's credential the edge verified for that request: an access token (its `jti` and `exp`) or a PAT (its `id` and `expiresAt`). |
| delegated token | An access token kn-identity mints for a caller and an install's principal together: `auth_method` `delegated`, `sub` the caller, `act.sub` the principal. |
| delegation grant request | Core's signed request to kn-identity for a delegated token (C7). |
| delegated grants | The grants an install's consent allows a module to use for a caller (C2): the ceiling of every delegated token of the install. |
| acting route | A module route that declares `actsFor: "caller"` (C1). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An agent's tools act as the signed-in user: every API call made for a tool runs with that user's own access, so the agent can do exactly what the user can, no more. | `MCP/observe/PatPropagatingToolDecorator.java` (the PAT set per call); `MCP/auth/McpAuthFilter.java` |
| R2 | The tenant comes from the URL, never from a header the client sends: client tenant and user headers are dropped. | `MCP/auth/McpAuthFilter.java` (`SanitizedRequest`) |
| R3 | The credential is never logged and never persisted. | `MCP/auth/PatSessionStore.java` header; `MCP/observe/PatRedactionFilter.java` |
| R4 | A revoked or expired credential stops working at the next API call. | the gateway's PAT check on each forwarded call (`McpAuthFilter.java` header) |
| R5 | Writes made through the agent are the user's: `createdBy` is the user. | the forwarded PAT authenticates as its owner |

## 3. Deliberate changes

### Declaring and consenting

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`actsFor` in `module-routes.json`** (kn-protocol `module-routes.v1`, amends spec p4/06 C1). A route entry gains `actsFor`, optional, one value: `"caller"`. Allowed only on an `auth: required` route of `kind` `http` or `sse`; on a `public` route (no caller) or a `ws` route (no token on a socket, spec p4/06 C19) it is `notAllowed`, so the fetch is `422 INVALID_PACKAGE` with `meta.problem: "ROUTES"`, `meta.pointer` `/routes/<n>/actsFor`, `meta.constraint: "notAllowed"`. The derived edge route (spec p4/06 C3) carries `actsFor` too, so the edge knows to sign the source credential (C13). Without `permissions.delegated` (C2) an acting route's delegated grants are `API_ACCESS` alone. | yes (modules) | README design call 7: declared per route. A route is the one module call a user causes and waits on; actions, jobs and event deliveries have no caller in the room (spec p4/04 C8, p4/05 X4), and a socket gets no token |
| C2 | **`permissions.delegated` in the manifest** (kn-protocol `manifest.v2`, amends spec p4/02 C15a). A closed object of the same shape as `permissions` (`system`, `objects`, `fields`, the same bounds and the same no-wildcard rule), default absent. It is what a module may use **for a caller**, never what its principal holds: the principal's profile keeps exactly `permissions` plus `API_ACCESS`. `API_ACCESS` is implied here too and refused in the list. The plan (spec p4/03 C9) checks each name as it checks `permissions` (unknown names, `objects` collections, `SYSTEM_COLLECTION_WRITE` on a system collection's write action, except a `kind: data` collection with `agent.write: direct`, which a delegated grant may write as the caller (p8/25 R16); fields), with one difference in the grantable rule (Q3): a delegated system permission is checked against the catalog attribute **`delegationGrantable`** (spec p4/03 C4's catalog, data, rule 1) instead of `serviceGrantable` and `system-write`. A permission whose `delegationGrantable` is `false` is refused, `PERMISSION_NOT_GRANTABLE` with `meta.reason: "delegated"`. The seed sets it `false` for every `platformOnly` permission, `MANAGE_TENANTS`, and each permission that lets its holder create a credential or a standing authority that outlives the token (Q3's list: `MANAGE_USERS`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_CONNECTED_APPS`, `MANAGE_CREDENTIALS`, `MODIFY_ALL_DATA`), and `true` for the rest, among them `CUSTOMIZE_APPLICATION` and `VIEW_SETUP`; a permission a later slice adds declares it. The consent flags a delegated grant `setupGrade` as before. The consent bound applies unchanged: the consenting admin holds every delegated grant at install, at enable and at every upgrade (spec p4/03 C9, C23, C25). A version with `delegated` and no acting route is the warning `DELEGATED_UNUSED`. | yes (modules, consent) | README design call 7: the token is "the user's grants intersected with the install's consent". A separate list keeps the principal's own access small while a module like kn-mcp (slice 15) can apply configuration for an admin, which needs `CUSTOMIZE_APPLICATION`, a permission no principal may hold (spec p4/03 C4). One list for both would either give the principal setup-grade access of its own or make the module unable to act for an admin. Q2 confirms the product call |
| C3 | **What the plan shows** (amends spec p4/03 C5, Annex B; spec p4/06 C5). `consent.delegated`: each delegated grant with its flags (`setupGrade`, `dataWide`), separate from `consent.grants`. Each acting route's capability entry gains `actsFor: "caller"` and the disclosure: "This route acts for each signed-in caller: the module uses the caller's own access, limited to the delegated grants above. It never gets more than the caller has." The plan's `access` section is unchanged: a delegated grant gives no profile anything. The install's page (spec p4/09) shows the acting routes, so an admin can see which modules act as their users. | yes | README design call 7: "an admin knows which modules can act as their users" |
| C4 | **The digest** (spec p4/03 C13) covers `consent.delegated` and each route's `actsFor`, through `consent`. The apply row (`tenant-module-applies`) records the delegated grants beside the grants. A `delegatedGrantsDigest` joins `install` in the digest input, as `grantsDigest` is. | yes | What the admin consented to is what the apply wrote |
| C5 | **Widening** (amends spec p4/03 C25 and p4/06 C6): a route that gains `actsFor`; an added delegated system permission or object action; a delegated field whose visibility relaxes. Removing any of them does not widen. Until the upgrade applies, the install acts for callers with the old version's delegated grants and acting routes. Once it applies, the narrower grants hold on the next request, because C11 reads the delegation profile at each decision; a token minted for a route the new version no longer marks acting stays valid until its `exp` (at most `identity.delegated-tokens.ttl-seconds`), within the new grants. | yes | A module that starts acting for users must be seen before it does |
| C6 | **Storage.** The delegated grants are stored like the principal's, in a second profile of the install: `profile.service_principal = true`, `profile.delegation = true` (a new read-only attribute, `delegation`), name `module-<install id>-delegated`, held by no user (a `CHECK` and the validator: a `delegation` profile has no holder). Only `PlatformWriter::MODULE_HOST` writes it, as spec p4/02 C15's service profile, through a new lifecycle function `set_delegated_grants(install, grants)` called at install and upgrade apply; uninstall retires it with the principal. The Cedar bundle compiles it as any profile (spec p2/14, p2/24), so C11's second side is an ordinary profile decision. The principal read (`schemas/internal/principal.v1`, spec p1/10) answers `delegationProfileId` beside `profileId` for a `SERVICE` row; the edge and core take the second side from it, server-side, never from the token and never from the principal's own `profileId`. It is not in the config tree, a plan or a bundle. | no | One compiler and one store for every grant set; a profile with no holder grants nobody anything by itself |

### The token

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C7 | **The delegation grant request** (kn-protocol `schemas/modules/delegation-grant.v1.schema.json`). Core sends it to kn-identity's internal `POST /internal/oauth2/token` exactly as spec p4/02 C19 sends a principal grant request (`grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer`, `KN_INTERNAL_TOKEN`, no other parameter). It is a JWT signed with the `principal-grant` ring's `current` key, header `typ` `kn-delegation-grant+jwt`, claims: `iss` `kn-core`; `sub` the caller; `act` `{sub: <principal id>}`; `aud` the tenant's issuer; `tenant_id`; `tenant_module_id`; `source` (C9: `{type: "access-token", jti, exp}` or `{type: "pat", id, exp}`); `min_lifetime` (seconds, C9); `iat`; `exp` (`iat + 30`, spec p4/02 C19's fixed request lifetime, a protocol constant like the assertion's); `jti`. kn-identity dispatches on `typ`: a `kn-principal-grant+jwt` keeps spec p4/02 C20's checks, and any other `typ` is `invalid_grant`. The public token endpoint still refuses `jwt-bearer` (`unsupported_grant_type`) and discovery does not advertise it. | no | README design call 4: every token comes from the one token endpoint. RFC 7523 for the reason spec p4/02 C19 gives: core holds no token of the caller (the edge never forwards it), so RFC 8693's `subject_token` would be a JWT core makes up. RFC 8693 §4.1's `act` claim is still the standard way to name the actor, in the request and in the token. The `principal-grant` ring already signs only core-to-identity requests and never reaches a module; `typ` keeps the two requests apart (RFC 8725 §3.11) |
| C8 | **kn-identity's checks**, in order, each failure `invalid_grant` with no detail unless stated. (1)–(8) as spec p4/02 C20 (internal token, form, `typ` and `alg` before the key, `kid`, signature, `iss` and `aud`, lifetime and skew, the tenant `ACTIVE` and named by `tenant_id`). (9) `act.sub` is a `SERVICE` user of that tenant, `ACTIVE`, not retired, and the principal of `tenant_module_id` (`/internal/principals/{tenantId}/{id}` answers `tenantModuleId`, a new member). (10) `sub` is an `INTERNAL` or `PORTAL` user of that tenant, `ACTIVE`, and not a `SERVICE` user; `act.sub` differs from `sub`; `act` has no nested `act`. (11) The source: an `access-token` source names a `grant_token` of a grant of `sub` in that tenant that is live (not revoked, `expires_at` after now and equal to `exp`), whose client is first-party (`identity.clients.first_party`, a new attribute, data: seeded `true` for the shell's and kn-cli's public clients, `false` for `kn-module-host` and every client slices 08 and 09 register) and whose token carries no `scope` or `aud` narrower than the client's default; a `pat` source is core's to check (C10 (3)), and kn-identity takes its `exp`. A narrowed or third-party source is refused, so no module turns a scoped token into the caller's full reach; slice 09 may lift the rule by carrying the source's scope into C11. (12) The mint, in one transaction under the advisory locks of both user ids (lower id first), which `user-inactive` takes too: both users are read again under the locks, `iat` is the database's `now()`, and an `iat` before either user's `statusChangedAt` answers `503 temporarily_unavailable`. It finds or creates the one live delegated grant of `(sub, act.sub, source)` and inserts its `grant_token` with the unique `assertion_jti`. A core lookup failure is `503`. Each refusal writes the `security` line `delegated_token.refused` with the reason and counts `kn_identity_delegated_tokens_total{outcome}`. | no | One issuer and one revoke model (spec p4/02 C21). Both users under the same lock as their revoke, so no mint outlives a suspend of either. kn-identity owns grants, so it checks an access-token source itself; core owns PATs |
| C9 | **The delegated token** (kn-identity's `at+jwt`, RS256, `JWK_SET`). `iss` the tenant's issuer; `sub` the caller; `aud` `["{issuer}/api"]`; `client_id` `kn-module-host`; `scope` `[]`; `tenant_id`; `profile_id`, `profile_name` and `user_type` the caller's; `auth_method` `delegated`; `act` `{sub: <principal id>}`; `source` `{type: "access-token", jti}` or `{type: "pat", id}` (no `exp`: the token's own `exp` bounds it); `iat`, `nbf`, `exp`, `jti`. No `email` or `preferred_username`, no ID token, no refresh token. `exp` is the earlier of `iat + identity.delegated-tokens.ttl-seconds` (120–900, default 300; the minimum is the largest route `timeoutMs`, so a token always outlives its route call) and the source's `exp`; a source whose remaining life is less than the request's `min_lifetime` (C7: core sends the route's `timeoutMs`, rounded up to seconds) is refused (`invalid_grant`), and core then fails the route call (C10 (5)). The answer is RFC 6749 §5.1 with `Cache-Control: no-store`. Storage: `identity.grant` gains `actor_user_id uuid NULL` (the principal), `source_type text NULL` and `source_ref text NULL`, with a unique partial index on `(tenant_id, user_id, actor_user_id, source_type, source_ref)` where not revoked. Migration `0006_delegated_tokens.sql` (the next number on kn-identity's main). The background task `service token cleanup` (spec p4/02 C21) also deletes expired delegated `grant_token` rows after `identity.delegated-tokens.retention-hours` (1–720, default 24) and revoked delegated grants left without one. | yes (modules) | R1, R3. A token per caller and principal, never the caller's own. Short-lived, since a route call lasts seconds and an `sse` stream does its later API work through actions (spec p4/10 C18). No email: the module learns who called from `caller` and `GET /api/me`, which the caller's own grants govern |
| C10 | **Core's route call on an acting route** (amends spec p4/06 C13, C14; p4/02 C11, C22). After spec p4/06 C13's checks and before signing: (1) the caller's `amr` is `oidc` or `pat` (anything else never reaches here: C12); (2) the `Kn-Assertion` carries the source (C13 below); (3) a `pat` source is live in core's PAT table under the request's `TenantTx` (not revoked, `expiresAt` after now) and its `userId` is the caller, else `401 UNAUTHORIZED`; (4) core takes a delegated token from its per-replica cache keyed by `(install, caller, source)`, or requests one (C7) through spec p4/02 C22's token client, with its deadline `modules.principal-token.timeout-ms`, no redirect and its answer cap; a cached token is reused while its remaining life is more than half its lifetime and more than the route's `timeoutMs`; the cache holds at most `modules.delegated-token.cache-entries` (100–100000, default 10000), evicting the least recently used, and drops an entry on `kn.inval.principal.<id>` of either user, on the install's `ConfigChanged`, on the source's revocation marker (core's realtime revocation view) and on any `401` from kn-identity; (5) a request that fails, times out or is refused fails the call with `503 MODULE_TOKEN_UNAVAILABLE` and `Retry-After: 1`, and the call is never sent without its token. The call then carries the delegated token as `Kn-Access-Token`, **in place of** the principal token, and `ath` binds it. The assertion's `route` claim gains `actsFor: "caller"`. `caller` is set as on every `required` route. A route without `actsFor` is unchanged: the principal token. *Amended by C22–C28 (2026-12-13):* an acting `http` route that declares `principal: true` also carries the install's principal token, as `Kn-Principal-Token` bound by `pth`, minted and cached with the delegated token; `Kn-Access-Token` stays the delegated token. | yes (modules) | One token per call: a handler that held both could act for a user with the principal's grants, which is the confused deputy design call 7 closes. A module that needs its own access does that work in an action or a job (spec p4/04) |
| C11 | **The two-sided decision** (kn-core `core-authz`). A request with `amr` `delegated` passes only where both sides pass: the caller as themself (their profile, groups, shares, owner scope and data actions), and the install's `delegation` profile (C6) as a **grant set only**: its system permissions, object actions and field visibilities, with no owner scope, groups or shares of its own. Concretely: a route's or a check's permission needs both; a collection action needs both; a record list's rows are the caller's (row predicates, owner scope and sharing come from the caller's side alone) on a collection whose action the delegation side grants; each field's visibility is the more restrictive of the two (`HIDDEN` over `READ_ONLY` over `VISIBLE`), and a field is writable only if both may write it. `API_ACCESS` holds on the delegation side always. **One choke point:** admission builds the request's `Caller` once, with the intersected grant set, and every reader of held grants (`granted()`, `pinned_permissions()`, the field map, the route and setting checks, the module contributors' checks) sees only that set; no code reads the caller's raw profile when `amr` is `delegated` (a source scan test fails the build if one does). **Never a platform admin:** a delegated request's `Caller` and the edge's principal have `platform_admin = false` whatever the caller holds, as a run identity does (spec p3/06 C2). Guest admission (spec p2/25) never applies: the caller is a user. The bundle cache keys both profiles, and either one's change recompiles as any profile change does (spec p2/14). | yes | README design call 7. Each side is the ordinary decision of an existing actor, so field security, owner scope and every later rule apply without a second rule set |
| C12 | **What a delegated token cannot do, whatever both sides hold.** Every rule that limits `amr` `pat` or `service` limits `delegated`, because each is written `amr != Oidc` (spec p4/02 C18): no `session-only` route, no PAT mint, no claim link, invitation or reset, no config plan approval (spec p2/31), no guard setting, no destructive config apply by PAT consent (`config.apply.destructive-by-pat` never extends to it). A flow, schedule or trigger a delegated request saves or edits is saved inactive, and activating it needs `amr` `oidc` (Q3). The realtime socket is `403` at the edge. A module route (`/{slug}/modules/**`) is `403 FORBIDDEN` at the edge and again in core (spec p4/06 C10, C13), so a module never makes another module act for the user. In kn-identity, every route that takes a bearer token admits `auth_method` `internal` only (userinfo `401`, `auth/password/change`, claim links, and every route slices 02–11 add: sessions, MFA, consent withdrawal); a route-table test enforces it, so a new route cannot forget. The token cannot be refreshed or exchanged: kn-identity's public token endpoint has no grant that takes it. *Amended by kn-dev spec p5/16 C6, C8:* through a direct action call a delegated request makes another module act, as that module's principal, never as the user, only through p5/16 C4's checks and `delegated::may_call_direct` (module routes stay `403`); and a delegated test run (`test: true`, `meta.reason` `delegatedTestRun`) or retry (`retryOf`, `delegatedRetry`) is `403 FORBIDDEN` whatever both sides hold, while a cancel stays allowed.<br>**Note (p8/05, p8/06):** p8/05 C9 and p8/06 R7 plan a per-route opt-in that lets a delegated token read a module route. It is not built yet (p8/05 §10 N1), so this rule holds unchanged. | yes | A module acting for a user must not gain a credential, a session or another module's trust that outlives the call |

### The edge and the services

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **The source in the `Kn-Assertion`** (kn-sdk-rust `kn-service`, kn-edge). On a derived route with `actsFor`, the edge signs the source credential into the assertion: `cexp` and `cjti` for an access token (spec p2/02 E10, extended from `ws` and `sse` routes), and `cexp` and the new `cpid` (the PAT's id, from the PAT lookup the edge already makes, `pat-lookup.v1`) for a PAT. kn-service's `Credential` becomes an enum, `AccessToken { jti, expires_at } | Pat { id, expires_at }`, and verifier step 14 becomes: `cexp` with `cjti` needs `amr` `oidc`, `cexp` with `cpid` needs `amr` `pat`, anything else is `Malformed`. No other route carries `cpid`. An acting `sse` route admits a PAT (amends spec p4/06 C10 and spec p2/02 E10, which keep refusing a PAT on every other `sse` route); core ends such a stream on the `pid.<id>` marker as it ends an access-token stream on `j.<jti>`. kn-mcp (slice 14) needs it: MCP clients hold PATs. | no | Core and kn-identity can bind the token to the credential without ever seeing it |
| C14 | **The edge admits a delegated token** (amends spec p1/10's checks; p4/02 C23). For `auth_method` `delegated`: `act.sub` is a UUID different from `sub`, `act` has only `sub`, and `source` is present and well-formed, else `401`. The principal of `sub` must be `INTERNAL` or `PORTAL` and `ACTIVE`, with `iat` not before its `statusChangedAt`; the principal of `act.sub` must be `SERVICE`, `ACTIVE` and not retired, with `iat` not before its `statusChangedAt`; both through the principal cache of spec p1/10, each invalidated on its own `kn.inval.principal.<id>`; the route check's second side is the principal's `delegationProfileId` (C6). Besides the token's own `j.<jti>` marker, the edge refuses it while the source's marker is in its revocation view: `j.<source.jti>` for an access-token source, `pid.<source.id>` for a PAT source. Each failure is `401` with spec p1/10's `WWW-Authenticate`. The route check (spec p2/14) evaluates the route's permission for both sides (C11). The edge signs `Kn-Assertion` with `amr` `delegated` and the new claim `act` (the principal's id). kn-service's `Amr` gains `Delegated`, and its verifier's check 11 becomes: `sub` and `amr` are both present or both absent, and `act` (a UUID, not `sub`) is present exactly when `amr` is `delegated`. kn-edge's audit coalescing labels `delegated` as itself. | yes | R4. The marker of the source is written whenever the source is revoked (spec p1/09b C5, C10; spec p2/01 Lifecycle and C15 below), and it lives until the source's `exp`, which is never before the delegated token's (a marker's life is capped by `KN_REVOCATIONS`' `max_age`, 86 520 s, spec p2/01 Lifecycle; the cap is safe because a delegated token lives at most 900 s, C9). So a sign-out, a PAT revoke or a grant revoke ends every delegated token minted from it within the edge's 1 s bound, with no list of children to keep |
| C15 | **`pid.` markers** (kn-core `core-identity-data` `pats.rs`; kn-sdk-rust `kn-revocation`). Every path that writes a PAT's `pat.<sha256>` marker (self revoke, admin revoke, the users write that revokes a deactivated user's tokens, spec p2/01 Lifecycle) also writes `pid.<id>` with the same expiry, as a second outbox message in the same transaction (two `KN_REVOCATIONS` keys need two messages; the transaction makes them commit together). `kn-revocation` gains `pat_id_key(id)`. The edge reads `pid.` keys only for C14's source check. | no | The edge holds a PAT's hash only while a request carries the PAT; a delegated token names the PAT by id |
| C16 | **The revoke cascade** (kn-identity, spec p1/09b's revoke procedure). `user-inactive` of a user revokes the delegated grants where that user is `user_id` **or** `actor_user_id`, and writes a `j.<jti>` marker for each live token, through kn-identity's outbox, in the same transaction as the user's other grants. So suspending a caller, and disabling or uninstalling an install (which suspends or retires its principal, spec p4/02 C24), end every delegated token of either. Revoking a source grant (sign-out, refresh reuse, RFC 7009 revocation) also revokes the delegated grants whose `source_ref` names one of its `grant_token` rows. A tenant leaving `ACTIVE` ends them through spec p1/09b's tenant sweep. | no | Belt and braces with C14: the edge's source and actor checks are the 1 s path, the markers make every replica agree without its principal cache, and the grant rows follow the live tokens |

### Who did it

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **Writes name the caller, history names both** (kn-core `core-metadata`, spec p2/30). A write made with a delegated token is the caller's: `createdBy`, `updatedBy` and a default `ownerId` are the caller (R5), and `changeSource` is `API`. `Actor::User` gains `via: Option<UserId>` (the principal), set only from a verified `act` claim. `data_record_version` gains `changed_via uuid NULL`, and `record-version.v1` the optional relationship `changedVia` (a `users` identifier, beside `changedBy`), readable exactly when `changedBy` is (spec p2/30 C10). A record event's envelope keeps `userId` the caller and its `RecordChanged` payload gains `via` (the principal). | yes | Audit names both actors (README row 01): a reader sees "the user, through module X" |
| C18 | **Audit** (spec p2/11). `audit-event.v1`'s `actor` gains `via`: `{type: "module", userId: <principal id>}` on an event caused by a request with `amr` `delegated`, else `null`; `audit_event` gains `actor_via_id uuid NULL`. The API serves the actor and `via` as the relationships `actor` and `actorVia` (spec p2/40 C6, `audit-event.v1`). A new security `event-types` row, category `module`: `delegated-token.issued` (kn-identity; actor `user` the caller with `via` the principal; target `{type: "grant", id: <delegated grant id>}`; details `tenantModule`, `source.type`, `jti`, `exp`), coalesced per `(caller, principal, source.type)` over `identity.delegated-tokens.audit-window-seconds` (60–86400, default 3600) with `repeats`, as `service-token.issued` is. The edge's `access.denied` and request log record `amr` `delegated` and the actor. No entry holds a token or a source `jti`. | yes (audit log) | R3; an admin can see who acted through which module |
| C19 | **Metrics and settings.** `kn_module_delegated_tokens_total{outcome}` (core: `cached`, `minted`, `failed`), `kn_identity_delegated_tokens_total{outcome}`, `kn_edge_delegated_refused_total{reason}` (`source-revoked`, `actor-inactive`, `subject-inactive`, `malformed`); no label carries a tenant, a user or a module. Settings, platform scope, each `guard: true` (spec p2/31 R49): kn-identity `identity.delegated-tokens.ttl-seconds`, `identity.delegated-tokens.audit-window-seconds`, `identity.delegated-tokens.retention-hours`; kn-core `modules.delegated-token.cache-entries`. | no | Rule 1; a PAT or a delegated token cannot lengthen its own life |
| C20 | **`kn-module` and `kn-conformance`** (kn-sdk-rust, spec p4/10). `RouteCall::acts_for()` is `true` when the `route` claim says `actsFor: "caller"`, and then `platform()` is a client with the delegated token (`sse` too, for the token's lifetime, never the stream's). `kn-module.src.json`'s routes and manifest take the new members, checked by `kn_module::pack`. `kn-conformance` adds: an acting route's call carries `route.actsFor` and a `Kn-Access-Token` whose `ath` matches; the module refuses (`401`) an acting call whose `route` claim drops `actsFor` and the reverse. M13 is unchanged: the module never parses the token. *Amended by C27 (2026-12-13):* on a route that declares `principal`, `RouteCall::principal()` is a second client with the install's principal token; `platform()` stays the delegated token. | yes (module authors) | Spec p4/10's one SDK; a module cannot mistake which token it holds |
| C21 | **Work a delegated request starts stays two-sided** (amends spec p3/06 C2, p3/07). A flow run that a delegated request starts, directly (an exposed flow) or through a record event with `via`, records `actorVia` (the principal) beside its actor, and every step of it is decided as C11 decides a delegated request: the run's identity and the install's delegation profile. A waiting run keeps it for its life; if the install is disabled or uninstalled, the next step is refused (`403`) and the run fails as spec p3/06 fails a step its actor may not take. An approval answered with a delegated token is the caller's answer and records `via`. Nothing a delegated request starts runs with more than C11 allows. | yes (flow runs, history) | Without it a module with `create` on one collection reaches every grant of an admin's flow, and the reach outlives the token |

### The principal token on an acting route (amendment, 2026-12-13)

C10 gave an acting route one token, the caller's delegated token, so a handler could never act for
a caller with the principal's grants (D4). Spec p9/06 R46 then made every route opened below the
root (`tree: self`) an acting route, and spec p9/11 R42 and R43 found a job it cannot do: kn-billing's
node checkout must read kn-billing's **own** rows (plans, customers, subscriptions, passes) and the
node's type, which the caller's delegated token cannot see, and must not answer "none" from a read
that came back empty only because the caller may not read it (spec p9/11 §9 finding 3). Craig decided
(2026-12-13, §5 Q4) that core also sends the install's principal token on such a route. C22–C28 say
how. D4 still holds by default: a route gets the second token only when it declares it, and a
handler reaches it only through a client of its own (`RouteCall::principal()`), never through
`platform()`.

**What this hands over, plainly.** On a route that declares `principal: true`, a request a signed-in
caller makes causes the module to hold, for that call, a token with the module's **full service
access**: every grant of the install's `permissions` (spec p4/02 C15a), at the principal's root
assignment (spec p9/06 DC 8), so across the whole tenant, whoever the caller is and wherever they are
bound. Core does not narrow that token to the caller. What stops a node-bound caller from reading the
whole tenant through it is the module's own logic, which the consent names (C23), plus C22–C28's
guardrails. That is the trade-off spec p9/11 §9 finding 3 was answered with, and §9 A1–A6 records
it.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C22 | **`principal: true` on a module route** (kn-protocol `module-routes.v1`, amends spec p4/06 C1 and C1 above). A route entry gains `principal`, optional, one value: `true`. Allowed only on an `auth: required` route of `kind` `http` that declares `actsFor: "caller"`, does not declare `oauthResource` (spec p8/07 C1) and whose `permission` is not `API_ACCESS` (§9 R3: every signed-in caller, portal users too, holds it, so such a route would hand the module's access to anyone who can sign in; a `PORTAL` caller is still admitted on a route whose permission a portal profile holds, and the disclosure names portal users). Anywhere else it is `notAllowed`: the fetch or registration is `422 INVALID_PACKAGE` with `meta.problem: "ROUTES"`, `meta.pointer` `/routes/<n>/principal`, `meta.constraint: "notAllowed"`. The one check is kn-sdk-rust `kn_routes::module::check`, so `kn_module::pack` (an author's build), core's fetch and register (spec p4/01) and kn-protocol's `scripts/module-routes.mjs` refuse the same entries. It lives in `package/module-routes.json` beside `actsFor`, not in `kn-module.src.json`'s manifest: it is a property of one route. Core reads it from the installed version's routes, as it reads `actsFor`; the derived edge route does not carry it, because the edge has nothing to do with it. A version with a `principal` route and an empty `permissions` (the principal holds `API_ACCESS` only) is the plan warning `PRINCIPAL_UNUSED`. A version with a `principal` route, `tree: self` and a grant in `permissions` on a collection its package does not own is the plan warning `PRINCIPAL_PLATFORM_REACH` (`meta.collections`, §5 Q10). | yes (modules) | §5 Q4 (Craig). Declared per route, so D4 still holds on every route that does not ask. `http` only and never with `oauthResource` (§5 Q8): an `sse` stream outlives its tokens, and an OAuth resource route is called by third-party clients whose narrowed tokens (spec p8/07) must not trigger the module's full access |
| C23 | **The consent shows it** (amends C3 and spec p4/06 C5, C6; spec p9/06 R46's consent text). An acting route's capability entry in the plan gains `principal: true` and the disclosure: "On this route the module also uses its own access (the grants above) while it serves each signed-in caller, portal users included. The platform does not limit that access to the caller: the module promises to use it only for its own records, scoped to the caller and the caller's node, and to act on the caller's data with the caller's access." The digest covers it through `consent` (C4). **Widening:** a route that gains `principal`, and an added grant in `permissions` of a version that has a `principal` route, widen (spec p4/03 C25); removing either does not. The install's page (spec p4/09) lists each `principal` route under the acting routes. | yes (consent) | An admin must see, before the module can do it, that a caller's request runs with the module's access. The disclosure names the promise the module makes, so the admin knows what they are trusting |
| C24 | **The acting principal grant request** (kn-protocol `principal-grant.v1`, amends spec p4/02 C20, C21). Core asks for the token with an ordinary principal grant request (`typ` `kn-principal-grant+jwt`, `sub` the install's principal) that carries one new optional claim, `acting`: `{caller, tenant_module_id, route, max_exp}`: the caller's user id, the install, the route's key, and the latest `exp` the token may have. kn-identity runs spec p4/02 C20's checks (1)–(9), then, when `acting` is present: (a) `sub` is the principal of `acting.tenant_module_id` (`/internal/principals/{tenantId}/{id}` answers `tenantModuleId`, C8 (9)); (b) `acting.caller` is an `INTERNAL` or `PORTAL` user of the tenant, `ACTIVE`, not a `SERVICE` user, and not `sub`; (c) `acting.max_exp` is after `iat` and no later than `iat + identity.delegated-tokens.ttl-seconds` plus 5 s of skew (§9 R6), so a core that asked for more never gets a principal token that outlives every delegated token; (e) `acting.route` is 1 to 64 characters. Each failure is `invalid_grant`. (d) The mint runs as C8 (12)'s: one transaction under the advisory locks of both user ids (lower id first), both users read again under the locks, `iat` the database's `now()`, and an `iat` before either user's `statusChangedAt` answers `503 temporarily_unavailable`. The token is an ordinary principal token (spec p4/02 C21: `auth_method` `service`, `sub` the principal, `user_type` `SERVICE`, the principal's profile and root assignment), with one difference: `exp` is the earlier of `iat + identity.service-tokens.ttl-seconds` and `acting.max_exp`. It carries no claim that names the caller or the route, so the edge and core treat it as any principal token, and its reach is exactly the principal's. Its `grant_token` row belongs to the principal's one live grant (spec p4/02 C21), so the principal's `user-inactive` revokes it with the rest. A request without `acting` is unchanged. | no | One issuer and one revoke model for every principal token (spec p4/02 D1). Checking the caller under the same locks as C8 means no acting principal token is minted for a caller who is already suspended. `max_exp` lets core tie the token to the delegated token it travels with (C25) without a second TTL setting |
| C25 | **Core's route call on a `principal` route** (amends C10 and spec p4/02 C11, C22; spec p5/14 C2 for an installed native version's route). After C10 (1)–(4) has the delegated token: (1) core takes the acting principal token from the **same** cache entry as the delegated token (C10 (4), keyed by `(install, caller, source)`), or requests one (C24) with `acting.max_exp` the delegated token's expiry as core recorded it (the time core sent the delegation request plus the answer's `expires_in`, never later than the token's real `exp`). Each call checks only the halves it sends (§9 R8): a `principal` call reuses a half while it has more than half its own lifetime left and more than the route's `timeoutMs`; a stale delegated half is minted again first, then the principal half; a stale principal half alone is minted again under the entry's single flight, with `max_exp` the entry's delegated expiry. A call of an acting route without `principal` uses the delegated half only. Core never sends a principal token when `max_exp − now ≤ timeoutMs` (§9 R6): the call is (2). Every C10 (4) drop (either user's `kn.inval.principal.<id>`, the source's marker, a `401` from kn-identity) drops both. Whether a call carries the principal token comes from the route row core reads for that call (`tenant_module_route.principal`), never from a cached pair (§9 R7). The acting principal token never comes from, or goes into, spec p4/02 C22's per-install principal cache. (2) A request that fails, times out or is refused fails the call with `503 MODULE_TOKEN_UNAVAILABLE` and `Retry-After: 1`, as C10 (5): the call is never sent with only one of the two tokens. (3) The call carries the delegated token as `Kn-Access-Token` (bound by `ath`, unchanged) and the acting principal token as the new header **`Kn-Principal-Token`**, bound by the new claim **`pth`**: the base64url (unpadded) SHA-256 of the header's value, as `ath` is (RFC 9449 §4.2). `pth` is present exactly when the header is. (4) **Never offered** anywhere else: not on an acting route without `principal`, not on a route without `actsFor` (its `Kn-Access-Token` is already the principal token, C10), not on `sse` or `ws` routes, not on an `oauthResource` route, not on actions, jobs, deliveries, port calls, lifecycle notices or direct action calls (each already carries the principal token as `Kn-Access-Token`, spec p4/02 C11, p5/16 C2), not on a native module's own call (spec p4/07 C15, no token at all), and never inside a wasm contributor (spec p4/11: a guest gets no token). A run, schedule or trigger with `runAs` never reaches a module route, so it never carries one. A sandbox tenant (spec p6/03) follows the same rules as any tenant. (5) **Headers:** `kn-principal-token` joins the call client's `RESERVED` names (a caller's header of that name is never forwarded), spec p4/06 C14's `public`-route denylist, and the names spec p5/14 C4's `requestHeaders` refuses (it matches `*-Token` already). `Kn-Principal-Token` is redacted in every log and span, as `Kn-Access-Token` is (spec p4/02 C11). (6) **Reflected tokens** (§9 R2): core refuses a module answer to a call that carried the principal token when its headers (`Location` included) or its buffered body hold the bytes of either token: `502 MODULE_ANSWER_REFUSED` with the route's key, counted in `kn_module_route_reflected_tokens_total`, and a `security` log line `module_answer.token_reflected` (caller, route, module, the principal token's `jti`; never a token). A `responseMode: stream` download's headers are checked; its body is not buffered. | yes (modules) | Minting the pair together and caching them as one entry makes the principal token's life the delegated token's: it never outlives the token it travels with, and every reason core drops the delegated token drops it too. A second header with its own hash keeps `ath` and `Kn-Access-Token` exactly as every module verifies them today, and the module tells the two tokens apart from the call assertion's `ath` and `pth` claims. Reusing p4/02 C22's cached principal token would hand a caller-triggered call a token of up to an hour (§5 Q5) |
| C26 | **What the module may do with it** (amends spec p9/06 R46 for a `principal` route). The acting principal token reaches what the install's principal reaches: its service grants (spec p4/02 C15a, C15), at its root assignment, across the whole tenant. Core does not narrow it to the caller and cannot, since a module's own rows are the module's to scope (spec p9/04 C3). So: (1) the module uses it only to read and write **its own state**: the collections its package owns and the platform rows its own logic needs to decide (spec p9/11 R42: the node's type); (2) every row it reads with it is filtered by the module's own logic to the caller (`caller.sub`) or the caller's node (`Caller::node()`, spec p9/06 R47) **before** the module answers, acts on it or decides from it; (3) every read or write of the **caller's** data stays on `platform()`, the delegated token, so core enforces the caller's reach (spec p9/06 R46); (4) it never answers the caller with a row it read through the principal token that its filter did not pass. Rules (1)–(4) are the module's promise, which the consent states (C23); the platform enforces the guardrails around it: the per-route declaration (C22), the consent and widening (C23), a caller who must be live (C24 (b), (d)), a lifetime tied to the delegated token (C25 (1)), the `pth` binding (C25 (3), C27), a client separate from `platform()` (C27), the audit (C28), and kn-conformance's checks (C27). Any module the admin consents to may declare `principal` (§5 Q10); one that reaches beyond its own collections below the root gets the plan warning `PRINCIPAL_PLATFORM_REACH` (C22), so the admin sees it before consenting. A platform module states in its spec which rows it reads through the token and how it filters them (spec p9/11 R42 for kn-billing). | yes (module authors) | The plain statement Craig asked for: a caller-triggered request gets the module's full service access, and only the module's filter stands between a node-bound caller and the whole tenant's module rows. The guardrails make that access declared, consented, short, bound to one call, separately reached in code and audited; they do not make it the caller's |
| C27 | **`kn-jose`, `kn-module` and `kn-conformance`** (kn-sdk-rust `v0.47.0`, amends C20 and spec p4/10 C9, C24; the module verification M10, M13 and M14 in `module/openapi.yaml`). **Verification:** `kn_jose::call` gains the claim `pth`, and M10 gains: `pth` equals the base64url SHA-256 of `Kn-Principal-Token`, each present exactly when the other is, compared in constant time. A call with `pth` whose `route` claim is absent or has no `actsFor` fails (`Malformed`, `401`), so `pth` is never valid on a lifecycle notice, an action, a job, a delivery, a port call, a non-acting route call or a native module's own call. **The module:** `CallContext` keeps the header as a `Secret<String>` beside `access_token`. The router refuses (`401`) a route call whose `pth` presence differs from the route's `principal` declaration, either way, as it refuses an `actsFor` mismatch (C20). `RouteCall::principal()` returns a `PlatformClient<'_>` with the acting principal token, `Some` exactly when the route declares `principal` and the call carries the verified header; its deadline is `platform()`'s. Like every `PlatformClient<'call>` it borrows the call, so it cannot outlive the handler (spec p4/10 C24); the token is a `Secret` and never logged. `platform()` is unchanged: on an acting route it is always the delegated token. `testing::CallOptions` gains `principal_token: bool`. M13 is unchanged: the module never parses either token, never sends either anywhere but the platform's API, and never keeps either past the call. **Conformance:** `kn-conformance` adds `route.principal-token` (a `principal` route's call carries `Kn-Principal-Token` bound by `pth`, and the module answers it), `route.principal-token-binding` (the module refuses, `401`, a call whose `Kn-Principal-Token` does not match `pth`, one with `pth` and no header, and one with the header and no `pth`), and `route.principal-token-undeclared` (the module refuses, `401`, a `pth` on a route that does not declare `principal` and on a non-acting route, and a `principal` route's call without `pth`). `pth` and M12 stop one thing: someone handing the module a token that is not this call's (another call's hash fails `pth`, a replayed assertion fails M12). They do not constrain the token at the platform's API: there it is a bearer token until its `exp`, like every principal token. What bounds a captured one is the `exp` cap (C24 (c), C25 (1)), M13 (the module keeps neither token), the `Secret` type (never logged or serialized), the reflected-token refusal (C25 (6)) and revoking the principal (disable, uninstall). Sender-constraining the token (DPoP or mTLS) is a later slice (§9 R1). M10 also refuses `pth` equal to `ath` (§9 R10). | yes (module authors) | Spec p4/10's one SDK. A separate method keeps the principal's access out of `platform()`, so a handler written for an acting route cannot use it by accident, and a reviewer can grep for every use |
| C28 | **Audit, metrics, version.** **Audit** (spec p2/11): a new security `event-types` row, category `module`, `acting-principal-token.issued` (kn-identity; actor `user` the caller with `via` the principal, as C18; target `{type: "grant", id: <the principal's grant id>}`; details `tenantModule`, `route`, `jti`, `exp`), coalesced per `(caller, principal, route)` over `identity.delegated-tokens.audit-window-seconds` with `repeats`. No entry holds a token. A refusal writes the `security` line `service_token.refused` with the reasons `acting-wrong-install`, `acting-caller-inactive`, `acting-max-exp` or `acting-route`. Core's route-call log line and span for a call that carried the principal token record the caller, the route and the token's `jti` (§9 R5). **Metrics:** core `kn_module_acting_principal_tokens_total{outcome}` (`cached`, `minted`, `failed`) and `kn_module_route_reflected_tokens_total` (C25 (6)); no label carries a tenant, a user, a module or a route. **No new setting:** the token's life is bounded by the delegated token's (C25), which `identity.delegated-tokens.ttl-seconds` already governs. **Version:** kn-sdk-rust `v0.47.0` (a minor release: `kn-jose`'s `pth`, `kn-routes`' `principal`, `kn-module`'s `RouteCall::principal()` and router check, `kn-conformance`'s three checks). Core sends `pth` only to a route whose own version declares `principal`, which only an SDK at `v0.47.0` or later can build and verify, so no module on an older SDK ever receives it. | yes (audit log) | An admin can see which callers' requests ran with which module's own access. The module manifest's own version effects are the implementer's to record |

### Implementation design calls (2026-11-16)

Calls the implementer made where this spec left the choice open; each is recorded here, not asked.

- **TTL minimum 120 s.** `identity.delegated-tokens.ttl-seconds` is 120–900, not 60–900: a module
  route's `timeoutMs` is at most 120000, so a delegated token can never expire inside the route
  call it was minted for. `min_lifetime` still bounds only the source (C7, C9).
- **`MANAGE_MODULES` is not delegation-grantable** (C2). A module that installs modules for a caller
  creates service principals, a standing authority beyond the token.
- **`consent.delegated` and the digest member are conditional** (C3, C4): present only when the
  version declares `permissions.delegated` or has an acting route, so every other plan keeps its
  consent, its digest and kn-protocol's `module-plan-vectors.json`.
- **Two markers, one transaction** (C15): `pid.<id>` is a second outbox message beside
  `pat.<sha256>` in the revoking transaction, not one entry.
- **The edge** (C12–C14):
  - a token that is not `delegated` but carries `act` or `source` is refused as malformed;
  - `source.jti` and `source.id` are UUIDs;
  - a delegated token is `403` on every `sse` route (step 14 cannot bind it) and on every module path, matched or not;
  - the delegation side uses the caller's `userType` and the actor's id, never platform admin, and `API_ACCESS` is always added;
  - a principal with no `delegationProfileId` is `403`;
  - a failed actor check is the existing `401` (`Invalid or expired JWT token`, metric reason `actor-inactive`);
  - a delegated assertion never carries `cexp`, `cjti` or `cpid`.
- **The install's change reaches the delegated cache through its principal** (C10 (4)): a disable
  suspends and an uninstall retires the install's service principal, each a `users` write that
  sends `kn.inval.principal.<id>`, and `TokenClient::drop_principal` drops every entry whose caller
  or principal is that user. A grant change needs no drop: the edge and core decide both sides
  live on each request. No separate `ConfigChanged` handler is wired (`drop_install` stays the
  `401` path's).
- **A PAT source's marker is checked before its row** (C10 (3), (4)): a revoked PAT drops its
  cached delegated tokens and answers `401`; a PAT id that is unknown or another user's answers
  `401` and drops nothing, so a request cannot empty another user's cache.
- **The two-sided principal is built once, at admission** (C11): `core_authz::principal::delegate`
  reads the delegation profile from the enabled install whose active `SERVICE` principal is the
  verified `act`, never from the token, and stores only the intersected system permissions in the
  request's principal, with `platform_admin` `false`. Every `has()`, pinned check and hook re-read
  therefore sees only what both sides hold. The bundle compiles a delegation profile by
  `delegationGrantable` and `platformOnly`, not by `serviceGrantable`. A missing or disabled install
  is `403`.
- **Paths that prove access by reading the caller's profile in raw SQL refuse a delegated request**
  (C11, C12): view writes, `users` and profile-grant writes, and generic `setting-values`. A queued
  git push refuses one too: it runs later as the requester and would outlive the token.
- **A hook's reads count on the delegation side** (C11): a module that saves flows declares `users`
  read among its delegated grants, or the create is refused (kn-core `docs/authorization.md`).
- **`via` is a member of the `RecordChanged` payload**, after `approvalRequest`, as `flowRun` and
  `approvalRequest` are, not a member of the platform-event envelope (C17). `changedVia` on
  `record-version.v1` is a to-one `users` relationship beside `changedBy`, not an attribute.
- **Event-trigger (`runAs`) and inbound-webhook runs carry no `via`** (C21): they run as the flow's
  own identity, not as a delegated request.
- **Activation needing `oidc` applies to delegated saves only** (C12): a delegated save of a flow
  or scheduled job is written `active: false` by the `delegated-draft` normalize hook; a PAT save is
  unchanged.
- **Untested sub-cases, left to a follow-up** (C21): an install disabled while a run waits, and an
  approval answered with a delegated token end to end. Both are wired (`flow_run.actor_via`, the
  approval's `via`); the test covers a launch refused for a disabled install and a step the
  delegation side lacks failing the run.
- **Docs**: kn-identity's delegation is documented in its `.claude/docs/service-tokens.md` →
  Delegated tokens (there is no `docs/tokens.md`).

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| The module receives the user's PAT and keeps it per MCP session | The user's credential never reaches a module (spec p4/06 R5); C9's token replaces it. kn-mcp is stateless (README design call 8) | `MCP/auth/PatSessionStore.java`, `MCP/auth/RequestPatHolder.java` |
| PAT-only bearers at the MCP endpoint (`klt_` required) | A module route admits whatever spec p4/06 admits, and C13 binds either credential | `MCP/auth/McpAuthFilter.java` (`invalid_token_prefix`) |
| `X-Tenant-ID` / `X-User-Id` stripping in the module | No such header reaches a module: spec p4/06 C14's allowlist sends none on a `required` route | `MCP/auth/McpAuthFilter.java` (`SanitizedRequest`) |
| Per-user consent before a module first acts for a user | Not built in Phase 5 (Q1): the admin's install consent covers it | — |

## 5. Open questions

Product calls for Craig, each with a recommendation. All are decided as recommended (Craig,
2026-11-14: Q1 and Q2 "i will accept your recommendations"; Q3 "Accept Q3").

- **Q1. Does a user consent before a module first acts for them?** Today any MCP user hands their
  PAT to the MCP server; there is no per-user step. Third-party OAuth apps get a consent screen in
  slice 09. *Recommendation:* no per-user consent in Phase 5. The admin consents at install, sees
  each acting route (C3), and every delegated token is bounded by the user's own grants (C11), so
  it never lets a module do what the user could not. History and audit show "via module" (C17,
  C18). A user who does not want a module to act for them does not call its routes. If a
  third-party module later needs it, slice 09's consent records extend to `(user, install)`.
  **Decided (Craig, 2026-11-14):** as recommended, no per-user consent in Phase 5.
- **Q2. May a module act for a user with setup-grade permissions?** kn-mcp's configuration tools
  (slice 15) apply collections, layouts and flows for an admin, which needs
  `CUSTOMIZE_APPLICATION`; no principal may hold it (spec p4/03 C4). *Recommendation:* yes, through
  `permissions.delegated` (C2): the admin consents to each one, the consent flags it setup-grade,
  the admin must hold it, and each token is bounded by the caller. Credential issuance, sessions,
  plan approval and guard settings stay refused whatever the grants (C12). The alternative is that
  kn-mcp's configuration tools ship read-only, and admins configure through the shell or kn-cli.
  **Decided (Craig, 2026-11-14):** as recommended, yes, through `permissions.delegated`.
- **Q3. Which setup-grade permissions does Q2's "yes" cover?** (The reviewer bot's B1.) A module
  acting for an admin with some permissions could create something that outlives the token: a
  user's email or profile (`MANAGE_USERS`), a connected app's secret (`MANAGE_CONNECTED_APPS`), a
  vault credential, grant rows (`MODIFY_ALL_DATA`), or a flow that later runs as a user
  (`MANAGE_WORKFLOWS`). *Recommendation:* a catalog attribute `delegationGrantable` (C2), `false`
  for `MANAGE_USERS`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_CONNECTED_APPS`, `MANAGE_CREDENTIALS`,
  `MODIFY_ALL_DATA`, `MANAGE_TENANTS` and every platform permission; `true` for the rest,
  `CUSTOMIZE_APPLICATION`, `VIEW_SETUP` and `MANAGE_WORKFLOWS` among them, so kn-mcp can still
  configure collections, layouts and flows for an admin. A flow a delegated request saves or edits
  is saved inactive, and activating it needs a signed-in session (`amr` `oidc`), so an agent
  drafts and a person switches it on; C21 bounds any run it starts. The alternative is to refuse
  `MANAGE_WORKFLOWS` too, and kn-mcp's flow tools ship read-only.
  **Decided (Craig, 2026-11-14: "Accept Q3"):** as recommended. `delegationGrantable` is `false`
  for `MANAGE_USERS`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_CONNECTED_APPS`, `MANAGE_CREDENTIALS`,
  `MODIFY_ALL_DATA`, `MANAGE_TENANTS` and every platform permission, and `true` for the rest.

Questions raised by the 2026-12-13 amendment (C22–C28). Q4 is Craig's decision; Q5–Q9 are decided
as recommended under Craig's standing approval of 2026-12-13.

- **Q4. How does an acting route read the module's own rows?** Spec p9/11 R42 and R43 read
  kn-billing's own rows "as its install principal", but C10 gives an acting route only the
  delegated token, kn-sdk-rust `kn-module` `v0.46.0` offers no principal client inside a route
  call, and M13 forbids keeping a token past its call (so a token from an earlier action cannot be
  saved for later). **Decided (Craig, 2026-12-13):** core also sends the install's principal token
  on an acting route: a second token, bound to that call by the module-call assertion, exposed as
  `RouteCall::principal()`, valid only for the call. M13 still holds. C22–C28.
- **Q5. Is the acting principal token minted per call or taken from core's principal-token
  cache?** *Recommendation:* minted with the delegated token and cached in the same entry,
  `(install, caller, source)`, with `exp` capped at the delegated token's (C24, C25). Spec p4/02
  C22's cached token lives up to `identity.service-tokens.ttl-seconds` (up to 3600 s) and is
  reused for half of it, so a call would hand the module a token that outlives the delegated one
  by many minutes. The cost is one more kn-identity request per new `(install, caller, source)`,
  only on `principal` routes. A strict per-call mint was rejected: it doubles the identity round
  trips of every call and buys nothing the `pth` binding and the cap do not already give.
  **Decided as recommended (Craig's standing approval, 2026-12-13).**
- **Q6. How does the token travel?** *Recommendation:* a second header, `Kn-Principal-Token`,
  bound by its own claim `pth`, the same pattern as `Kn-Access-Token` and `ath` (C25, C27).
  Rejected: swapping which token rides in `Kn-Access-Token` (every module and C20's conformance
  check assume it is the delegated token on an acting route), and putting both tokens in one header
  (a format of our own where RFC 9449's `ath` pattern already fits). **Decided as recommended
  (Craig's standing approval, 2026-12-13).**
- **Q7. Does revoking the caller end the acting principal token?** *Recommendation:* not by itself
  (C24, C25). The token is the principal's, not the caller's, so the edge's source and subject
  checks (C14) do not apply to it. What bounds it: kn-identity refuses to mint one for a caller who
  is not `ACTIVE` (C24 (b), (d)); core drops the pair on the caller's invalidation, so no later
  call carries it; and its `exp` is never after the delegated token's, which is at most
  `identity.delegated-tokens.ttl-seconds` (900 s). Suspending, disabling or uninstalling the
  install revokes it at once, as every principal token (spec p4/02 C24). Binding it to the source
  as well would give a principal token a source marker, a second revoke path the edge would have
  to check for `service` tokens. **Decided as recommended (Craig's standing approval,
  2026-12-13).**
- **Q8. On which acting routes may `principal` be declared?** *Recommendation:* `http` routes
  only, and never with `oauthResource` (C22). An `sse` stream (kn-mcp's) lives longer than its
  tokens, so "valid only for the call" would mean "for the token's lifetime" there; no module asks
  for it. An `oauthResource` route is called by third-party clients with narrowed resource tokens
  (spec p8/07), and the principal token would let such a client's request run with the module's
  whole access. Either can be opened by a later amendment when a module needs it. **Decided as
  recommended (Craig's standing approval, 2026-12-13).**
- **Q9. Should core narrow the acting principal token** (to the module's own collections, or to
  the caller's node)? *Recommendation:* no, not now (C26). A narrowed principal token is a third
  token kind with its own decision path in core and the edge; spec p9/11 R42 needs a platform row
  that is not the module's own (the node's type), and a node-scoped principal could not read the
  root plans it sells. The guardrails of C22–C28, the module's stated filter (C26) and the consent
  with its `PRINCIPAL_PLATFORM_REACH` warning (Q10) answer the risk; a later slice can add a
  narrowed token if admins need one. **Decided as recommended (Craig's standing approval,
  2026-12-13).**
- **Q10. Which modules may declare `principal`?** (§9 R4.) Limiting it to reviewed or platform
  modules would make "reviewed" a platform state the registry does not have; letting any module
  declare it puts the trust where the rest of the module model puts it, in the admin's consent.
  **Decided (Craig, 2026-12-13): any consented module may declare `principal`, with a warning.**
  The plan warns `PRINCIPAL_PLATFORM_REACH` when a version has a `principal` route, `tree: self`
  and principal grants on collections its package does not own (C22): the case where a node-bound
  caller's request reaches platform rows across the tenant.

Design calls this spec makes, open to review:

- **D1. RFC 7523 with an `act` claim, not RFC 8693 token exchange.** C7's Why. The edge never
  forwards the caller's token (it is the caller's credential, and a module must not receive it), so
  core has no subject token to exchange. kn-identity verifies the access-token source against its
  own grant rows (C8 (11)), which is what a `subject_token` would have given it.
- **D2. Bound to the source credential, checked at the edge.** A delegated token names its source,
  and the edge refuses it while the source's marker is held (C14). Every revocation already writes
  that marker, so nothing tracks children. The alternative, revoking children in kn-identity only,
  cannot see a PAT revoke, which is core's.
- **D3. Delegated grants are their own list** (C2, C6), not the principal's grants. Q2 is the
  product half.
- **D4. One token per route call.** C10's Why. *Amended by D8 (2026-12-13):* one token per client; a route that declares `principal` also gets the principal's token, through its own client.
- **D5. Routes only.** Actions run in flows as the run's identity (spec p3/06, p4/04 C7), jobs and
  deliveries have no caller, and a socket carries no token. A later slice that lets an action act
  for the run's identity reuses C7–C16 with a `source` of type `run`; that is not this slice.
- **D6. The caller's profile claims, not their email.** The token says who the caller is and which
  profile they hold (the edge's principal check needs it); a module that needs more reads
  `GET /api/me`, which the caller's grants govern.
- **D7. Short-lived and cached per replica.** Default 300 s, never past the source. A cached token
  is bound to one caller, one install and one source credential, so caching adds no reach; it
  saves a kn-identity round trip per call (spec p4/02 D4's reasoning).
- **D8. Two tokens, two clients** (C25, C27). D4's one-token rule becomes one token per client:
  `platform()` stays the delegated token on every acting route, and the principal's access is
  reached only through `principal()`, on a route that declared it. The confused deputy D4 closes
  stays closed for every route that does not declare `principal`, and is a named, reviewed choice
  for each route that does.
- **D9. The acting principal token is an ordinary principal token** (C24). Nothing in it names the
  caller or the route, so the edge, core's decision and the revoke model treat it as any principal
  token, and its reach is never more than what the module already holds on an action or a delivery.
  The caller and the route are recorded where they matter: in the grant request kn-identity checks
  and in the audit (C28).
- **D10. Audited at the mint, in kn-identity** (C28), as `delegated-token.issued` is (C18): one
  place sees every issue, under the locks that check both users.

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 14 (kn-mcp)** declares its MCP route `actsFor: "caller"` (`http` and `sse`), and its
  tools call the API with `RouteCall::platform()` (C20). Its record and schema tools need the
  matching `permissions.delegated` entries; its tool list follows the two-sided decision (C11),
  so a tool the module cannot use for the caller is not listed.
- **X2. Slice 15** lists `CUSTOMIZE_APPLICATION`, `VIEW_SETUP` and
  `MANAGE_WORKFLOWS` (Q3) in kn-mcp's `permissions.delegated` (Q2 is decided yes).
- **X3. Slice 09** may extend its consent records to `(user, install)` if Q1 changes.
- **X4. Slice 23** lists `acceptance/auth/` in `acceptance/gate/p5.yaml` and maps its variables in
  `acceptance/gate/env.sh` (the module fixture, as `kn-modules`; the identity values, as
  `kn-identity`).
- **X5. Phase 7** (`kn-migrate-from-kelta`): today's MCP clients keep their PATs; they call kn-mcp's
  route, and nothing is imported.

## 6. Test map

### Black-box (`acceptance/auth/tests/delegated-tokens.spec.ts`, `forSlice('p5/01')`)

The cases install the module fixture (`acceptance/modules/support/`) with routes, as spec p4/06's
cases do, and verify every route call (M1–M12). A case reads the delegated token the fixture
received and then calls the API with it, as the module would, within the token's lifetime. The
member case needs `MEMBER_TOKEN` and the userinfo check `OIDC_ISSUER`. No tenant route is
`session-only` today (every one is a platform-admin route), so C12's session-only rule is the edge's
unit test. The session and
deactivation case needs a disposable signed-in user (`SESSION_TOKEN`, `SESSION_CLIENT_ID`) and
`OIDC_ISSUER`, and skips without them (`acceptance/auth/README.md`).

| Rule | Test |
|---|---|
| C1 | `delegated-tokens.spec.ts › actsFor on a public or ws route is refused at fetch` |
| C2, C3, C4 | `delegated-tokens.spec.ts › the plan shows the delegated grants and each acting route with its disclosure` |
| C2 | `delegated-tokens.spec.ts › a platform-only or non-delegation-grantable permission blocks the plan` |
| C5 | `delegated-tokens.spec.ts › an upgrade that adds actsFor or a delegated grant widens consent` |
| C7, C9, C10, C13 | `delegated-tokens.spec.ts › an acting route call carries a delegated token for the caller in place of the principal token` |
| C10 | `delegated-tokens.spec.ts › a route without actsFor still carries the principal token` |
| R1, C9, C14 | `delegated-tokens.spec.ts › the delegated token reaches the API as the caller` |
| C11 | `delegated-tokens.spec.ts › the delegated token reaches only what the delegated grants allow` |
| C11 | `delegated-tokens.spec.ts › the delegated token reaches only what the caller may do` |
| R5, C17 | `delegated-tokens.spec.ts › a delegated write is the caller's and its history names the module` |
| C18 | `delegated-tokens.spec.ts › the issue is audited with the caller and the module` |
| C12 | `delegated-tokens.spec.ts › a delegated token cannot mint a PAT, reach a module route, open the realtime socket or read userinfo` |
| C13 | `delegated-tokens.spec.ts › an acting sse route takes a PAT and carries a delegated token minted from it` |
| R4, C14, C15 | `delegated-tokens.spec.ts › revoking the caller's PAT ends the delegated tokens minted from it` |
| R4, C14, C16 | `delegated-tokens.spec.ts › ending the caller's session ends only its delegated tokens, and deactivating the caller ends the rest` |
| C14, C16 | `delegated-tokens.spec.ts › disabling the install ends its delegated tokens` |
| C14, C16 | `delegated-tokens.spec.ts › uninstalling the install ends its delegated tokens` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | `kn_routes::module::tests::acts_for_only_on_required_http_and_sse`; kn-protocol `schemas/module/examples/module-routes/invalid/acts-for-on-public.json`, `acts-for-on-ws.json`, `valid/acts-for-caller.json` (`scripts/module-routes.mjs`) | kn-sdk-rust, kn-protocol |
| C2 | kn-protocol `schemas/module/examples/` `valid/with-delegated`, `invalid/delegated-api-access`; `core_modules::manifest::tests::delegated_shape`; `core_modules::installs::grants::tests::delegated_checks_delegation_grantable_not_service_grantable`, `::delegated_refuses_platform_only_and_q3_list`, `::delegated_keeps_system_collection_write`, `::delegated_is_bound_by_the_consenting_user`, `::delegated_unused_warns`; `core_model::registry::tests::every_permission_declares_delegation_grantable` | kn-protocol, kn-core |
| C3, C4, C5 | `core_modules::installs::grants::tests::consent_lists_delegated_and_acting_routes`; `core_modules::plan::tests::digest_covers_delegated_and_acts_for`, `::widening_table_delegated`; `core_modules::contributors::routes::tests::an_acting_route_discloses_that_it_acts_for_callers` | kn-core |
| C6 | `kn_core::authz_it::module_principals::delegation_profile_has_no_holder`, `::only_module_host_writes_the_delegation_profile`, `::uninstall_retires_the_delegation_profile`, `::principal_read_answers_delegation_profile_id` | kn-core integration |
| C7, C8 | `kn_identity::delegation::tests::refuses_wrong_typ_alg_iss_aud_lifetime`, `::refuses_a_principal_of_another_install_or_tenant`, `::refuses_an_inactive_or_service_subject`, `::refuses_nested_act_and_act_equal_to_sub`, `::refuses_a_revoked_or_foreign_access_token_source`, `::refuses_a_kn_module_host_source`, `::refuses_a_third_party_or_narrowed_source`, `::min_lifetime_is_enforced`, `::a_mint_racing_a_suspend_of_either_user_never_outlives_it`, `::refuses_a_replayed_jti`; `kn_identity::oidc::token::tests::jwt_bearer_is_unsupported_on_the_public_endpoint` (kept) | kn-identity integration |
| C9 | `kn_identity::delegation::tests::claims` (no `email`, `auth_method` `delegated`, `act`, `source`), `::exp_is_the_earlier_of_ttl_and_source`, `::a_source_about_to_expire_is_refused`, `::one_live_grant_per_user_actor_and_source`, `::no_id_or_refresh_token`, `::cleanup_deletes_expired_delegated_rows` | kn-identity integration |
| C10 | `kn_core::modules_it::route_calls::an_acting_route_sends_the_delegated_token_not_the_principal_token`, `::a_revoked_pat_source_is_401_before_any_call`, `::a_failed_delegation_is_503_and_nothing_is_sent`, `::the_cache_is_keyed_by_install_caller_and_source`, `::the_cache_drops_on_either_users_invalidation_and_on_the_source_marker`, `::the_cache_is_bounded`, `::a_pat_source_of_another_user_is_401`, `::a_cached_token_shorter_than_the_route_timeout_is_not_reused`; `kn_core::module_routes::tests::route_claim_carries_acts_for` | kn-core integration |
| C11 | `core_authz::delegated::tests::both_sides_must_permit_a_route_and_an_action`, `::row_predicates_are_conjoined`, `::field_visibility_is_the_stricter`, `::rows_and_owner_scope_are_the_callers`, `::never_platform_admin`, `::guest_admission_never_applies`, `::either_profile_change_recompiles`; `core_authz::delegated::tests::no_raw_profile_read_for_delegated` (source scan); `kn_core::authz_it::delegated::both_sides_decide_a_record_route`, `::a_missing_or_disabled_install_fails_closed` | kn-core |
| C12 | `kn_core::authz_it::delegated::a_module_route_refuses_a_delegated_caller`, `::a_delegated_flow_is_saved_inactive`; `kn_edge_core::pipeline::tests::a_delegated_token_is_refused_on_session_only_module_and_realtime_routes`; `kn_identity::routes::tests::no_bearer_route_admits_delegated` | kn-core, kn-edge, kn-identity |
| C13 | `kn_service::assertion::tests::cpid_round_trips`, `::cjti_and_cpid_together_are_refused`; `kn_edge_core::assertion::tests::an_acting_route_signs_the_source` (access token and PAT), `::no_other_route_signs_cpid`, `::only_acting_sse_routes_admit_a_pat`; `kn_service::assertion::tests::step_14_pairs_cjti_with_oidc_and_cpid_with_pat`; `kn_core::modules_it::route_calls::a_pat_sse_stream_ends_on_its_pid_marker` | kn-sdk-rust, kn-edge, kn-core |
| C14 | `kn_service::assertion::tests::act_exactly_with_amr_delegated`, `::amr_delegated_round_trips`; `kn_edge_core::jwt::tests::delegated_needs_an_active_subject_and_an_active_service_actor`, `::delegated_iat_before_either_status_change_is_refused`, `::delegated_with_a_revoked_source_is_refused` (`j.` and `pid.`), `::delegated_malformed_act_or_source_is_refused`; `kn_edge_core::authz::tests::route_check_decides_both_sides`, `::route_check_uses_the_delegation_profile_not_the_principals`, `::never_platform_admin`; `kn_edge_core::audit::coalesce::tests::delegated_is_labelled_delegated` | kn-sdk-rust, kn-edge |
| C15 | `kn_core::authz_it::pats::every_revoke_writes_pid_and_pat_markers`; `kn_revocation::tests::pat_id_key` | kn-core, kn-sdk-rust |
| C16 | `kn_identity::delegation::tests::revoke::user_inactive_revokes_delegated_grants_as_subject_and_actor`, `::revoking_a_source_grant_revokes_its_delegated_grants`, `::a_tenant_sweep_revokes_delegated_grants`; at the edge, C14's `kn_edge_core::jwt::tests::delegated_needs_an_active_subject_and_an_active_service_actor` and `::delegated_iat_before_either_status_change_is_refused` (a suspended caller, and a disabled install, whose principal is suspended, both end the token before its `exp`) | kn-identity, kn-edge |
| C17 | `kn_core::authz_it::delegated::a_delegated_write_records_changed_via`; `core_metadata::actor::tests::via_only_from_a_verified_act`; `core_outbox::tests::record_event_carries_via` | kn-core |
| C21 | `kn_core::authz_it::delegated::a_delegated_run_records_actor_via_and_decides_each_step` | kn-core integration |
| C18 | `kn_identity::delegation::tests::issues_are_audited_once_per_window_and_source_type_with_repeats`; `kn_core::audit_writer::it::a_delegated_event_stores_actor_via`; kn-protocol `audit-event.v1` vectors | kn-identity, kn-core, kn-protocol |
| C19 | `core_settings::seed::tests::delegated_token_settings_are_guards`; `kn_identity::settings::tests::delegated_token_settings_are_guards` | kn-core, kn-identity |
| C20 | `kn_module::routes::tests::acts_for_gives_the_delegated_platform_client`, `::acts_for_claim_must_match_the_declaration`; `kn_conformance::tests::stub_passes_every_check` and `::each_check_fails_against_a_module_that_breaks_it` (the `route.acts-for` check) | kn-sdk-rust |
| R2, R3 | spec p4/06's `required_routes_forward_only_the_allowlist` and `headers_are_redacted_in_logs_and_spans` (kept); `kn_core::modules_it::route_calls::the_delegated_token_is_redacted` | kn-core integration |

### The amendment (C22–C28)

Black-box: `acceptance/auth/tests/acting-principal-token.spec.ts` (`forSlice('p5/01')`), with the
module fixture as above. The fixture declares one acting `http` route with `principal: true`, one
acting route without it and one route without `actsFor`, and a `permissions` grant on a collection
the delegated grants do not hold. A case reads the two tokens the fixture received and calls the
API with each, as the module would. Conformance: kn-conformance's checks run against
`kn-module-stub` in kn-sdk-rust's CI and against every module through `module-conformance.yml`.

| Rule | Test | Where |
|---|---|---|
| C22 | `acting-principal-token.spec.ts › principal on a public, ws, sse, non-acting or oauthResource route is refused at fetch` | black-box |
| C22 | `kn_routes::module::tests::principal_only_on_acting_http_without_oauth_resource`; kn-protocol `schemas/module/examples/module-routes/valid/acts-for-principal.json`, `invalid/principal-without-acts-for.json`, `invalid/principal-on-sse.json`, `invalid/principal-with-oauth-resource.json`, `invalid/principal-with-api-access.json` (`scripts/module-routes.mjs`); `kn_module::pack::tests::pack_refuses_an_undeclarable_principal`; `core_modules::installs::grants::tests::principal_unused_warns`, `::principal_platform_reach_warns_only_off_the_packages_collections` | kn-sdk-rust, kn-protocol, kn-core |
| C23 | `acting-principal-token.spec.ts › the plan discloses a principal route and an upgrade that adds one widens consent` | black-box |
| C23 | `core_modules::plan::tests::digest_covers_principal`, `::widening_table_principal` (gaining `principal` widens, losing it does not; a grant added beside a `principal` route widens); `core_modules::contributors::routes::tests::a_principal_route_discloses_the_modules_own_access` | kn-core |
| C24 | `kn_identity::service_token::tests::acting::refuses_a_principal_of_another_install`, `::refuses_an_inactive_suspended_or_service_caller`, `::refuses_a_caller_equal_to_sub`, `::refuses_max_exp_not_after_iat`, `::refuses_max_exp_beyond_the_delegated_ttl`, `::exp_is_capped_by_max_exp_and_claims_are_an_ordinary_principal_tokens` (no caller, no route, `auth_method` `service`; the row belongs to the principal's live grant), `::a_mint_racing_a_suspend_of_either_user_never_outlives_it`, `::without_acting_nothing_changes`; kn-protocol `principal-grant.v1` vectors (with and without `acting`) | kn-identity, kn-protocol |
| C25 | `acting-principal-token.spec.ts › a principal route's call carries the principal token beside the delegated token, bound by pth` | black-box |
| C25 | `acting-principal-token.spec.ts › an acting route without principal, and a route without actsFor, carry no principal token` | black-box |
| C25 | `acting-principal-token.spec.ts › the principal token expires no later than the delegated token` | black-box |
| C25 | `acting-principal-token.spec.ts › a caller's Kn-Principal-Token header never reaches the module` | black-box |
| C25 | `kn_core::modules_it::route_calls::a_principal_route_sends_both_tokens_bound_by_ath_and_pth`, (also: minted delegated first, `max_exp` the delegated expiry, never in the install cache), `::no_principal_token_without_the_declaration` (an acting route without `principal`, a route without `actsFor`), `::the_pair_is_cached_and_dropped_together` (each call checks only the halves it sends), `::a_principal_token_too_short_for_the_route_is_not_sent`, `::a_failed_principal_mint_is_503_and_nothing_is_sent`, `::a_route_that_loses_principal_stops_carrying_it_with_a_cached_pair`, `::kn_principal_token_is_reserved` (a principal, a plain and a public route), `::a_module_answer_reflecting_a_token_is_refused`; `core_modules::call::tests::pth_is_the_hash_of_the_header`, `::reflected_tokens_are_found_in_bodies_and_headers`; `core_modules::token::tests::a_principal_token_must_outlive_the_route`. Off a route call, `call::sign` refuses a principal delegation (`MODULE_CALL_INVALID`), and only `module_routes` sets one, on an `http` route call | kn-core integration |
| C26 | `acting-principal-token.spec.ts › the principal token reaches the API as the install principal within its service grants only` (a read the delegated token is refused succeeds; a read the principal's grants lack is refused) | black-box |
| C26 | `acting-principal-token.spec.ts › disabling the install ends the principal token`; `› uninstalling the install ends the principal token` (the token captured during a call is `401` at the edge after each) | black-box |
| C27 | `kn_jose::call::tests::pth_round_trips`; `kn_jose::verify::tests::module_call_vectors` with the new vectors: `pth` mismatch, `pth` without the header, the header without `pth`, `pth` without `route.actsFor`, `pth` on a non-route path, another call's principal token with this call's `pth` (all `401`) | kn-sdk-rust |
| C27 | `kn_module::routes::tests::principal_gives_a_separate_client`, `::platform_stays_the_delegated_token_on_a_principal_route`, `::pth_must_match_the_declaration` (both ways), `::principal_is_none_without_the_declaration`; `kn_module::client::tests::principal_client_cannot_outlive_the_call` (a `compile_fail` doctest); `kn_module::call::tests::the_principal_token_is_kept_redacted` | kn-sdk-rust |
| C27 | `kn_conformance::tests::stub_passes_every_check` and `::each_check_fails_against_a_module_that_breaks_it` (the `route.principal-token`, `route.principal-token-binding` and `route.principal-token-undeclared` checks) | kn-sdk-rust |
| C28 | `acting-principal-token.spec.ts › the issue is audited with the caller, the module and the route` | black-box |
| C28 | `kn_identity::service_token::tests::acting::issues_are_audited_once_per_window_caller_principal_and_route_with_repeats`; the refusal tests above check each `security` line's reason; `kn_audit::catalog` (152 entries); kn-protocol `event-types.v1.yaml` lint (the new row) | kn-identity, kn-core, kn-protocol |

The negative paths, each with its test: a hash mismatch (C27 vectors, `route.principal-token-binding`);
a route that did not declare it (`no_principal_token_without_the_declaration`,
`pth_must_match_the_declaration`, `route.principal-token-undeclared`); a non-acting route (C22's
fetch case, `no_principal_token_without_the_declaration`, the `pth`-without-`actsFor` vector); a
suspended install or a retired principal (the
disable and uninstall cases, `refuses_a_principal_of_another_install`); a suspended caller
(`refuses_an_inactive_suspended_or_service_caller`); expiry (`exp_is_capped_by_max_exp_and_…`, "the
principal token expires no later than the delegated token", `a_principal_token_too_short_for_the_route_is_not_sent`); a
token reused after its call (another call's token against this call's `pth`, a replayed assertion
under M12, and `principal_client_cannot_outlive_the_call`).

## 7. Contracts touched

kn-protocol:

- `schemas/module/module-routes.v1.schema.json`: `actsFor` (`const: "caller"`), with the
  `notAllowed` rule in `scripts/module-routes.mjs` and the vectors above.
- `schemas/module/manifest.v2.schema.json`: `permissions.delegated`.
- `schemas/modules/delegation-grant.v1.schema.json` (new, C7).
- `schemas/modules/module-call-assertion.v1.schema.json`: `route.actsFor`; `module/openapi.yaml`
  → Routes and "Calling the platform": the delegated `Kn-Access-Token` on an acting route.
- `schemas/modules/tenant-module-plan.v1.schema.json`: `consent.delegated`, the route capability's
  `actsFor`; `tenant-module-apply.v1`: the delegated grants; `schemas/modules/module-plan-vectors.json`.
- `schemas/identity/access-token-claims.v1.schema.json`: `auth_method` `delegated`, `act`, `source`,
  no `email` for `delegated`.
- `schemas/internal/principal.v1.schema.json`: `tenantModuleId` and `delegationProfileId` on a
  `SERVICE` answer.
- The permission catalog: `delegationGrantable` (C2); `identity.clients`: `firstParty` (C8).
- `schemas/events/record-changed.v1.schema.json`: `via` (C17); the `flow-runs` collection: `actorVia` (C21).
- `openapi/identity/internal.yaml`: `POST /internal/oauth2/token` takes either request.
- `schemas/events/audit-event.v1.schema.json` and `schemas/core/audit-event.v1.schema.json`:
  `actor.via`. `schemas/events/event-types.v1.yaml`: `delegated-token.issued`.
- `schemas/metadata/record-version.v1.schema.json`: `changedVia`.
- The profile schema: `delegation` (read-only).
- `errors.yaml`: `DELEGATED_UNUSED` (a plan warning); `PERMISSION_NOT_GRANTABLE` gains
  `meta.reason: "delegated"`.
- Settings: C19's definitions in kn-identity's and kn-core's packages, `guard: true`.

kn-sdk-rust: `kn-service` (`Amr::Delegated`, `act`, `cpid`), `kn-routes` (`actsFor`), `kn-revocation`
(`pat_id_key`), `kn-module` and `kn-conformance` (C20).

The amendment (C22–C28), kn-protocol:

- `schemas/module/module-routes.v1.schema.json`: `principal` (`const: true`), `notAllowed` unless
  `auth: required`, `kind: http`, `actsFor: "caller"` and no `oauthResource`; the vectors above.
- `schemas/modules/module-call-assertion.v1.schema.json`: the claim `pth` (pattern as `ath`),
  allowed only with `route.actsFor`; `schemas/modules/module-call-vectors.json`: C27's vectors;
  `module/openapi.yaml`: M10 (`pth` ↔ `Kn-Principal-Token`), the route call's `Kn-Principal-Token`
  header parameter, "Calling the platform" (`RouteCall::principal()` and the module's duties of
  C26).
- `schemas/modules/principal-grant.v1.schema.json`: the optional `acting` claim
  (`caller`, `tenant_module_id`, `route`, `max_exp`).
- `schemas/modules/tenant-module-plan.v1.schema.json`: the route capability's `principal`;
  `schemas/modules/module-plan-vectors.json`.
- `schemas/events/event-types.v1.yaml`: `acting-principal-token.issued`.
- `errors.yaml`: `PRINCIPAL_UNUSED` (a plan warning).
- `schemas/modules/conformance-report.v1.schema.json`: the three new check names, if the report
  enumerates them.

kn-sdk-rust `v0.47.0`: `kn-jose` (`pth`, M10), `kn-routes` (`principal`), `kn-module`
(`RouteCall::principal()`, the router check, `testing::CallOptions::principal_token`),
`kn-conformance` (C27's checks).

## 8. Docs to update

- kn-identity `CLAUDE.md`, `docs/tokens.md` (the delegation grant, the delegated token, the revoke
  cascade), `docs/asvs.json` (V3 and V10 rows this slice tests).
- kn-core `CLAUDE.md` and `docs/modules.md` (acting routes, the delegation profile, the two-sided
  decision), `docs/errors.md`.
- kn-edge `CLAUDE.md` (`auth_method` `delegated`, the source and actor checks, `cpid`).
- kn-sdk-rust `CLAUDE.md` (`Amr::Delegated`, `pid.` markers, `RouteCall::acts_for`).
- kn-dev `CLAUDE.md` rule 10: kn-core `crates/core-identity-data/src/pats.rs` is already listed; add
  kn-sdk-rust `crates/kn-revocation` and `crates/kn-routes/src/module.rs` if the build touches them.
  The acceptance section lists the suite `auth`.
- Specs amended, each with a pointer here: p4/02 C8 (`caller` adds no authority except on an acting
  route, where the token is the caller's delegated one), C11 (a module receives a user's delegated
  token, never the user's own), C15a, C20, C21 (delegated grants share `client_id` `kn-module-host`;
  the one-live-grant rule is per principal grant, not per delegated grant), C22 and M13's note;
  p4/03 C4 (`delegationGrantable`), C5, C9, C13, C25; p4/06 C1, C3, C5, C6, C10 (a PAT on an acting
  `sse` route), C14; p4/10 C17; p1/09a's claims table (`delegated`); p1/10's checks; p2/02 E10
  (`cexp`/`cjti`/`cpid` on acting routes, a PAT on an acting `sse` route); kn-service's verifier
  step 14; p2/11's payload; p2/30's version shape; p3/06 C2 and p3/07 (C21).
- **The amendment (C22–C28):** kn-identity `.claude/docs/service-tokens.md` (the `acting` claim,
  the cap, the audit); kn-core `docs/modules.md` (a `principal` route, the paired cache) and
  `docs/errors.md` (`PRINCIPAL_UNUSED`); kn-sdk-rust `CLAUDE.md` (`RouteCall::principal()`, `pth`)
  and its `CHANGELOG` for `v0.47.0`. Specs amended, each with a pointer here: p4/02 C11 and M13
  (the second header), C20 and C21 (the `acting` claim); p4/06 C1, C5, C6, C14 (the denylist);
  p4/10 C24 (`principal()`); p5/14 C4 (the name joins the refused names by its pattern); p9/06 R46;
  p9/11 R42, R43, R46, R48.
- This status line, and the README row 01.

## 9. Review

The reviewer bot reviewed commit `786b1e0` (kelta-io/kn-dev#574, comment 6881253103: 3 blockers,
6 major, 8 minor). Every finding is accepted. B1 changes the scope of a decided question, so it is
answered as the recommendation of a new question, Q3, which Craig decided as recommended
(2026-11-14: "Accept Q3").

| # | Finding | Answer |
|---|---|---|
| B1 | C2 dropped p4/03 C9's grantable rules for delegated grants without saying which apply; either reading is wrong (standing authority, or Q2 defeated) | C2: a `delegationGrantable` catalog attribute replaces `serviceGrantable` and `system-write` for delegated system permissions; `SYSTEM_COLLECTION_WRITE` is kept. C12: a flow saved by a delegated request is inactive until a session activates it. The list is Q3, decided as recommended |
| B2 | A platform-admin caller's delegated token keeps platform-admin authority | C11: `platform_admin = false` for every delegated request, at the edge and in core; tests `never_platform_admin` |
| B3 | A scoped or third-party source yields the caller's full reach | C8 (11): only a first-party client's unnarrowed token is a source (`identity.clients.first_party`, data); test `refuses_a_third_party_or_narrowed_source` |
| M1 | Which profile is the second side, and whose id, was undefined | C6: `principal.v1` answers `delegationProfileId`, read server-side; C11: the second side is a grant set only, rows and owner scope are the caller's; C14 |
| M2 | No single choke point for the intersection | C11: admission builds the `Caller` once with the intersected set; a source scan test; tests for settings, installs and contributor checks |
| M3 | Delegated writes start runs as the caller with full grants | C21 (new): runs started by a delegated request carry `actorVia` and are decided two-sided for life; record events carry `via` (C17) |
| M4 | PATs on acting `sse` routes contradicted p4/06 C10 and E10; `Credential` could not carry them | C13: `Credential` is an enum, step 14 pairs `cjti`/`oidc` and `cpid`/`pat`, an acting `sse` route admits a PAT and its stream ends on `pid.`; amendments in §8; black-box case added |
| M5 | Three black-box cases failed or passed vacuously | The plan case no longer republishes a version (C4 is the unit test's); the bound case tests `MANAGE_TENANTS` and `MANAGE_USERS` (the consent bound is the unit test's, since a hidden field is auto-hidden, not blocked); the C12 case drops the platform-only route and adds a positive control for the PAT mint (no tenant route is `session-only`, so that rule is the edge's unit test) |
| M6 | C12 was a denylist for kn-identity | C12: every kn-identity bearer route admits `internal` only, enforced by a route-table test |
| m1 | C10 (3) did not check the PAT's owner | C10 (3): the PAT's `userId` is the caller; test added |
| m2 | Narrowing upgrades left live tokens | C5: the narrower grants hold on the next request (C11 reads the profile live); a de-acting route's tokens last at most the TTL, within the new grants |
| m3 | Hardcoded bounds unrelated to the route deadline | C7/C9: `min_lifetime` is the route's `timeoutMs`; C10: reuse needs more than the route's `timeoutMs` left; `iat + 30` is p4/02's protocol constant |
| m4 | Coalescing hid PAT-sourced issues | C18: coalesced per `(caller, principal, source.type)` |
| m5 | §8's amendment list was incomplete | §8 adds p4/02 C8, C11, C21, p2/02 E10, step 14, p3/06 C2 and p3/07 |
| m6 | The C1 case tested a wrong value the spec does not define | The entry is dropped; the schema's `const` covers it (kn-protocol vectors) |
| m7 | Black-box gaps | Added: uninstall, acting `sse` with a PAT. Left to internal tests, each named in the map: tenant suspend (destructive on a shared stack), a call right after a source revoke (the edge refuses the revoked source before core's cache is reached), a platform-admin caller (`API_TOKEN` is not one), a scoped source (slice 08 builds scoped tokens) |
| m8 | The marker-lifetime claim relied on the `max_age` cap | C14 states the dependency on the 900 s TTL bound |

### The amendment (2026-12-13)

The amendment re-opens a trade-off two earlier reviews closed. Each row records what it re-opens
and why C22–C28's guardrails answer it. The reviewer bot reviews the amendment before Craig, as
for the rest of this security spec, and its findings join this table.

| # | What it re-opens | Answer |
|---|---|---|
| A1 | Spec p9/11 §9 finding 3 (subscription and customer lookups on the delegated token read "none"). Its accepted fix, "read kn-billing's own rows as its install principal, filtered by `Caller::node()`", needed a principal client inside a route call that `kn-module` `v0.46.0` did not offer and C10 did not allow. Giving it re-opens the trade-off: a caller's request now runs with the module's full service access. | Accepted as Craig's decision (§5 Q4). The access is declared per route (C22), disclosed and consented, with widening (C23), minted only for a live caller and bound to the delegated token's life (C24, C25), bound to one call by `pth` (C25, C27), reached only through `principal()` (C27), audited per caller and route (C28) and checked by conformance (C27). The module's filter is a stated promise (C26) that spec p9/11 R42 tests in kn-billing (`own_rows_read_as_install_principal`) |
| A2 | D4 and C10's Why: one token per call, so a handler cannot act for a user with the principal's grants (the confused deputy). | D8: one token per client. `platform()` is unchanged and always the delegated token on an acting route; the principal's access is a separate method on declared routes only, so every use is a visible, reviewable line. Routes that do not declare `principal` keep D4 exactly |
| A3 | Spec p9/06 R46 and DC 8: a route opened below the root is safe because every core call it makes carries the caller's binding. The principal holds a root assignment, so a node-bound caller's request can now reach the whole tenant's rows the module's grants cover. | C26 says so plainly. The module reads only its own state with it and filters by `Caller::node()` before it answers or decides; the caller's data stays on the delegated token, where core enforces reach. The consent names the promise (C23). A narrowed principal token is left to a later slice (§5 Q9) |
| A4 | M13: no token kept past its call. | M13 is unchanged and holds for both tokens, and the client borrows the call (C27). `pth` and M12 only stop someone handing the module a foreign token; at the platform's API the principal token is a bearer token until `exp` (§9 R1). The mitigations are the `exp` cap (never after the delegated token's, and within the delegated TTL, C24 (c)), M13, the `Secret` type, the reflected-token refusal (C25 (6)) and revoking the principal. Sender-constraint (DPoP or mTLS) is a later slice |
| A5 | Spec p4/02 C24 and C16 above: disable, uninstall and a suspended user end every token. | The principal token is the principal's: disable and uninstall revoke it with every principal token (spec p4/02 C24). A suspended caller gets none minted (C24) and core drops the pair (C25); a token minted before the suspend lives at most to the delegated token's `exp` (§5 Q7) |
| A6 | Spec p8/07: third-party clients reach acting routes through resource tokens; spec p5/14: kn-mcp's acting `sse` route. | `principal` is refused with `oauthResource` and on `sse` (C22, §5 Q8), so neither a third-party client nor a long stream ever triggers the module's own access |

### The amendment's review (2026-12-13)

Findings on C22–C28, adopted under Craig's standing approval of 2026-12-13 (R4 is Craig's own
decision, §5 Q10). Each names its fix and its test.

| # | Finding | Fix |
|---|---|---|
| R1 | C27 and A4 overstated replay protection: `pth` and M12 bind the token to the call at the module, not at the platform's API. | C27 and A4 say so: a bearer token until `exp`; the mitigations are the `exp` cap, M13, the `Secret` type, the reflected-token refusal and revoking the principal. Sender-constraint (DPoP or mTLS) is a later slice |
| R2 | A module could hand a token back to the caller in its answer. | C25 (6): core refuses an answer whose headers or buffered body hold either token, `502 MODULE_ANSWER_REFUSED`, a metric and a `security` line. Tests: `kn_core::modules_it::route_calls::a_module_answer_reflecting_a_token_is_refused`, `core_modules::call::tests::reflected_tokens_are_found_in_bodies_and_headers` |
| R3 | `API_ACCESS` is held by every signed-in caller, portal users included. | C22: `principal` is `notAllowed` with `permission: API_ACCESS` (kn-routes vector `invalid/principal-api-access.json`); `PORTAL` callers stay allowed and C23's disclosure names portal users. Tests: `kn_identity::service_token::tests::acting::refuses_an_inactive_suspended_or_service_caller` (a portal caller passes) |
| R4 | Which modules may declare `principal`? | §5 Q10, Craig's decision: any consented module, with the plan warning `PRINCIPAL_PLATFORM_REACH`. Test: `core_modules::installs::grants::tests::principal_platform_reach_warns_only_off_the_packages_collections` (the warning and its absence) |
| R5 | C28 claimed the audit names the route the access ran through; the coalesced event names the route of the mint only. | C28 drops "and through which route"; core's route-call log line and span record the caller, the route and the token's `jti` |
| R6 | Nothing capped `max_exp`, and a token could reach the module with less life than the route's timeout. | C24 (c): kn-identity refuses `max_exp > iat + delegated TTL + 5 s`; C25 (1): core does not send when `max_exp − now ≤ timeoutMs`. Tests: `kn_identity::service_token::tests::acting::refuses_max_exp_beyond_the_delegated_ttl`, `kn_core::modules_it::route_calls::a_principal_token_too_short_for_the_route_is_not_sent`, `core_modules::token::tests::a_principal_token_must_outlive_the_route` |
| R7 | C25 dropped the pair on `ConfigChanged`, which core does not wire; a cached pair could outlive a route's `principal`. | C25 drops the `ConfigChanged` drop; the decision to send comes from the route row read for each call. Test: `kn_core::modules_it::route_calls::a_route_that_loses_principal_stops_carrying_it_with_a_cached_pair` |
| R8 | One cache entry for two tokens: a delegated-only call must not re-mint the principal half, and a stale principal half must not re-mint the delegated one. | C25 (1): each call checks only the halves it sends; the principal half is minted under the entry's single flight with `max_exp` the entry's delegated expiry. Test: `kn_core::modules_it::route_calls::the_pair_is_cached_and_dropped_together` |
| R9 | C25's Why said the module tells the tokens apart "from the claims alone". | Reworded: "from the call assertion's `ath` and `pth` claims" |
| R10 | M10 accepted `pth == ath`, and the vectors lacked swapped headers. | M10 refuses `pth` equal to `ath`; vectors "headers swapped" and "same token in both" (kn-protocol `module-call-vectors.json`, `kn_jose::verify::tests::module_call_vectors`) |
| R11 | §6 lacked tests for a caller of another tenant, the principal token's `exp` with a cached delegated token, a caller's `Kn-Principal-Token` on a public route, and the `API_ACCESS` and `PORTAL` cases. | Added: `kn_identity::service_token::tests::acting::refuses_an_inactive_suspended_or_service_caller` (another tenant's caller), `kn_core::modules_it::route_calls::the_pair_is_cached_and_dropped_together` (a principal half minted against a cached delegated half), `::kn_principal_token_is_reserved` (a public route too), R3's vector and portal case |
