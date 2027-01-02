# OIDC provider

Spec: kn-dev `specs/p1/09a-identity-core.md` → OIDC contract. The contract is external
(ROADMAP Guiding rule 1); kn-protocol `openapi/identity/oidc.yaml` is its machine form.

## Issuer and routes

Each tenant has its own issuer `I = {KELTA_AUTH_ISSUER_URI}/{slug}`. The edge strips the issuer
base's path, so kn-identity's router serves `/{slug}/…` (`routes::table()`; snapshot
`src/snapshots/kn_identity__routes__tests__route_table.snap`):

| Route | Module |
|---|---|
| `GET I/.well-known/openid-configuration`, and the RFC 8414 path-inserted form | `oidc::discovery` |
| `GET I/oauth2/jwks` | `oidc::jwks` (the public set; every tenant serves the same set in Phase 1) |
| `GET`/`POST I/oauth2/authorize` | `oidc::authorize` |
| `GET`/`POST I/login` | `oidc::signin` |
| `POST I/oauth2/token` | `oidc::token` |
| `GET`/`POST I/userinfo` | `oidc::userinfo` |
| `POST I/auth/direct-login` | `direct` (test only) |
| `GET`/`POST I/claim`, `POST I/claim-links` | `claim` |

The tenant comes only from the edge's `Kn-Assertion` (`web::resolve`): no assertion, a bad one,
or a `tid` that is not the URL's tenant is `401`; an unknown or unroutable slug is `404`.

## Authorization endpoint

Checks in spike e's order: request size, then the client and its redirect URI (a `400` page
until both hold; never a redirect to an unchecked URI), then `response_type=code`, PKCE `S256`
(required unless a confidential client sets `requirePkce: false`), scope, `prompt`, `max_age`.
A valid request is stored in `KN_IDENTITY_PENDING` (key: the request id's SHA-256) and the
browser goes to the sign-in form, or straight back with a code when its session is good
(`session_user_check`: the user is still `ACTIVE` and the session is newer than its
`statusChangedAt`).

`idp_hint=<method name>` (kn-dev spec p5/06) names an offered `oidc` method: after the pending
request is stored the browser goes straight to that provider (the federation start), skipping
the sign-in form; an unknown or unready method shows the form. `prompt=login` and `max_age` are
kept on the pending request and forwarded to the provider, whose `auth_time` must then be fresh
(`.claude/docs/federation.md`).

### The platform's own address (kn-dev spec ops/dev-quickstart C3)

The shell's client (first party, `origin-tenant-callback`, in `identity.clients`) signs in at the
platform's own address without being listed. `settings::Values::platform_origin` is
`platform.ui-base-url`, or `platform.public-base-url` when that is blank, and counts only as a bare
origin on `https` or a loopback host. Then `oidc::redirect::platform_callback` accepts exactly
`{origin}/{slug}/auth/callback` for the issuer's tenant, `platform_post_logout` accepts any address
of that origin after a sign-out, and `Values::cors_origins` lists it, for every CORS answer and the
refresh cookie's `Origin` rule. `kn bootstrap` writes the setting from `KN_BOOTSTRAP_APP_URL`.

### Custom hosts (kn-dev spec p9/10 R19, R27–R31)

A tenant may serve the shell on its own custom hosts (core's domains, `GET
/internal/custom-hosts`). kn-identity keeps every `ACTIVE` one in the registry `hosts::Hosts`
(host → tenant, domain, host node): loaded at startup in `settings load` (kn-identity is not
ready until it loads), changed only by its `kn.config.custom-hosts.changed` handler
(`wiring::custom_hosts_handler`: the delivery's `recordId` is the domain; the handler re-reads
that domain's host with `filter[domain]` and replaces or drops its entries; `reloaded` reloads
all), each read bounded by `identity.core-call.timeout-ms` and a 1 MiB page cap. A custom host is
only ever **its own tenant's**: every lookup takes the issuer's tenant (`Hosts::node_of`).

- **Redirect URI (R27)** (`oidc::redirect::callback_node`): a first-party
  `origin-tenant-callback` client of `identity.clients` (the shell; never a connected app, a URL
  client, a loopback or native client) may also redirect to exactly
  `https://<host>/auth/callback`: `https`, no port, no query or fragment, none of 09a's refused
  spellings, `<host>` an `ACTIVE` custom host of the issuer's tenant. It is judged before the
  client's own rule, which can never match it.
- **`host_node` (R29)**: the host's node is kept on the grant (`Grant.host_node`, in the pending
  request, the picker and consent requests and the code; never on a grant row, a token or the
  audit log), apart from 08's `kn_org_node` hint. At authorize, a hint is read against it once:
  `Grant.host_hint` is the hint when it names the host node or a node below it (core's
  `org-node-subtree`; a failed read leaves it out), else none.
- **The pick (R31)**: on a custom host, R11 (b) and (c) consider only the live assignments at or
  below the host node (`assignments::picker::host_nodes`); none there is the picker, which shows
  every row, those at or below the host node first, then R12's order. `prompt=none` that needs
  the picker is `account_selection_required`. The hint never picks.
- **`iss` (C7)** is always `I`: a custom host never becomes an issuer.

### The assignment pick (kn-dev spec p9/02 R11 to R15, R33)

Every code is bound to one org assignment. `consent::step` picks it before consent
(`assignments::picker::pick`), from the user's live assignments in core's lookup answer
(`user-lookup.v1` `assignments`) and the session's sign-in method (`Session.auth_method`, else
the `password` row): with `prompt=select_account` the picker; else the one used last, when the
method allows it; else the only one the method allows; else the picker. None the method allows
redirects with `access_denied` "No active assignment"; `prompt=none` that needs the picker is
`account_selection_required`. A pick whose profile's MFA rule the session's `amr` has not met
signs in again for it: a new pending request with `orgAssignment` and `prompt_login`, whose MFA
step is judged on that profile (with `prompt=none`, `interaction_required`).

**The method check and the MFA rule on every sign-in path (R33).** One function decides whether
a method is offered: `assignments::method_allows` (with `allowed`, `allows_any` and
`SignInData::magic_link_allowing` built on it). It passes when the method's `profiles` allows at
least one of the user's live assignments; the root profile counts only as the root assignment's,
so a user without a live root assignment signs in by any method that allows one of theirs. A
user with no live assignment is judged by the user type alone, as a user without a profile was
(a method that names profiles refuses them): an unrestricted method authenticates, and the pick
answers R13's `access_denied` "No active assignment". The password form, the MFA flow's re-check, recovery (the
request and the redeem's `unrecoverable`), the hosted magic link (request and redeem), the
headless link-code request, the portal invite (automatic and command), federation (every
resolve branch and the `confirm-password` page) and the switch all take it; the live assignments
come from core's lookup (`assignments::live_of`, read before the user lock). Headless signup
judges the app's signup profile, the new user's one assignment.

The MFA rule is judged by `assignments::mfa_profile`: the assignment the grant will be bound to,
which is the preselected one (`Pending.orgAssignment`, a step-up sign-in) when the method allows
it, else R11's default pick, else the root profile. Every sign-in path runs before the picker, so
a path where the default rule leaves the choice to the picker (several allowed, none used last)
cannot know the pick yet: it is judged like the password form, on the root profile, and the pick
itself then signs in again if its profile's rule is unmet (above). The headless link-code request
judges R15's non-interactive pick, which its redemption binds; the redemption judges the chosen
one. A headless link code with no allowed live assignment at redemption answers `invalid_grant`
and stays open; a hosted magic link is revoked as ineligible.

The picker is `GET`/`POST I/assignment-picker` (`templates/assignment-picker.html`): one radio
row per live assignment (node, node type, profile; a row the method does not allow is disabled),
the form `form#assignment-picker` posting `org_assignment` and `assignment_request`. The request
is `a.<sha256(id)>` in `KN_IDENTITY_PENDING`, bound to the session cookie with consent's browser
checks (`consent::browser_session`); a choice that is not a live allowed assignment, another
browser's request or an expired one is the `400` page and spends nothing; the request is taken
once, then the step runs with the choice. The page's copy keys are `assignment-picker.*` with
English defaults.

The code's subject carries the pick (`Subject.binding`: assignment, node, when it was read);
redemption re-reads it under the user lock (`principal_at`, `assignments::judge`) and answers
`invalid_grant` when it is not live or the pick is not after its cutoff (R34). The grant row
stores `org_assignment_id`, `org_node_id`, `bound_at` and `sign_in_method` (migration `0019`).
After the commit the use is recorded with core (`POST /internal/org-assignments/{t}/{id}/uses`);
a failure is only logged. Direct login and the headless link code take the default rule without
a picker (the first created allowed one last); the device grant takes the approving token's
grant's binding, recorded with the approval and re-read at redemption.

### Sign-in by node (kn-dev spec p9/09)

- **The node check (R18, R26).** `assignments::allowed` passes when the method offers the
  assignment's profile, the method's node is the assignment's node or an ancestor
  (`orgNodePath`, nearest first; a tenant-wide method passes everywhere), and the node's
  `signInPolicy.allowedMethods` (core's combination along the path, `null` for all) names it.
  `assignments::verdict` answers `Allowed`, `NotOffered` or `NotAllowed`; a password sign-in
  refused `NotAllowed` fails like a wrong password (`method-not-allowed`, equal work, not counted
  toward the lockout).
- **The recorded method (R34).** A session and a grant record the method by id and node
  (`Session.auth_method_id`, `auth_method_node`; `grant.sign_in_method_id`, `sign_in_method_node`,
  migration `0023`, the tenant's id for a tenant-wide method). The picker, a silent sign-in and a
  switch find the method again by that record (`picker::method_of`, `MethodRecord::matches`),
  never by name: a method re-created under the same name allows nothing (a switch is
  `400 insufficient_user_authentication`, a silent sign-in shows the sign-in page, `prompt=none`
  `login_required`). A session older than the slice (no id) is matched by name to a tenant-wide
  method only; migration `0023` fills every live grant's id by name. Deleting a node-bound method
  revokes its grants and purges its sessions (`method_removal::ended`, reason `method-removed`)
  from the `auth-methods` `ConfigChanged` handler on `Deleted` (`wiring::method_removal_handler`).
- **The other-method link (R28).** A picker row the session's method does not allow is disabled
  and links to `GET I/assignment-picker/other?request=&assignment=`. Bound to the picker's
  browser, it sets the session aside (nothing is purged) and shows the sign-in page discovering
  at that assignment's node, so its node-bound method is offered; an id that is not a live
  assignment of the request's user discovers at the root.
- **Policy at a bind only (R30).** The node policy is judged at a sign-in's pick, a non-interactive
  default pick and a switch. A refresh re-checks liveness only.

## Sign-in form

`I/login` reads the tenant's sign-in data per request (spec p5/02): its methods, theme and copy.
A failed read answers `503`, as the post and direct login do. The form shows one section per
offered method. Details are in `pages.md`.

A method that succeeds goes through the MFA step before any session starts (kn-dev spec p5/05,
`.claude/docs/mfa.md`): the step is nothing, a challenge or an enrolment, and the session starts
only at the step's completion. Direct login answers `mfa_required` whenever the step is not
nothing.

## Token endpoint

`grant_type=authorization_code`, and `refresh_token` for a client with `refreshTokens`
(`refresh.md`; the revocation endpoint: `revocation.md`). Client authentication: `none` for public clients;
`client_secret_basic` or `client_secret_post` for confidential ones, as the client lists, against
the HMAC in `identity.client_secret` (constant-time compare). Redemption runs under the user
lock: the code's KV entry moves `issued` → `redeemed` by compare-and-swap; a reuse or a lost
race revokes the grant (`identity.grant` by `code_hash`) and answers `invalid_grant`. A code
older than 300 s, from a purged session, or of a user whose status changed after the session is
`invalid_grant`.

The public endpoint also serves `client_credentials` for a confidential connected app (kn-dev
spec p5/08 C11, `connected-apps.md`) and no other grant: any other `grant_type`, the JWT bearer
grant included, is `400` `unsupported_grant_type` before client authentication, and discovery's
`grant_types_supported` is `["authorization_code", "refresh_token", "client_credentials"]` and
`scopes_supported` adds `api`. A service principal's token
comes from the internal listener's `POST /internal/oauth2/token` (`service-tokens.md`).

## Tokens and userinfo

RS256 compact JWS. The access token has `typ: at+jwt`, `aud` `I/api` (client `apiAccess`) or
`I/userinfo`, `client_id`, the scope as an array and today's tenant and user claims. The ID
token has the ID-token claims (`iss`, `sub`, `aud`, `azp`, `auth_time`, `at_hash`, `iat`,
`exp`, `jti`, `nonce` and `sid` when there are any, `acr` when `acr_values` asks for
`password`) and the client's `idTokenClaims`, nothing else: the scope's claims are userinfo's
(C12; claim decisions, Craig 2026-11-01). After a second factor the ID token also carries `amr` (spec p5/05 C18): `otp` and `mfa`
after a TOTP code or an enrolment, `mfa` after a recovery code, the IdP's accepted values and
`mfa` after a federated sign-in that satisfied the rule. The access token's `amr` is unchanged. The `claims` request parameter is not supported
(`claims_parameter_supported: false`): authorize checks that it is a JSON object (else
`invalid_request`) and ignores it. Userinfo verifies the bearer (`typ`, `alg`, `kid`, signature,
issuer, expiry, the grant still live in Postgres) and reads the user by email from core. It does
not check `aud`: every access token of the issuer, `I/api` or `I/userinfo`, reaches it (spec
→ Userinfo); the edge requires `I/api`. Its answer (`userinfo::answer`) is `sub`, then for
`email` the `email` and `email_verified` (core's principal `emailVerified`, kn-dev spec p5/03; also an `idTokenClaims` value), and for `profile` `name`, `given_name` and
`family_name` when held, `preferred_username` and `updated_at` (epoch seconds), from the lookup
answer's `displayName`, `firstName`, `lastName` and `updatedAt`. The three name fields are
optional, so an older core's answer still reads.

Every user access token carries `org_node` and `org_assignment` (kn-dev spec p9/02 R18), and
`profile_id`/`profile_name` are that assignment's; a service or machine token's is its
principal's root assignment (a principal without a live root one gets no token), a delegated
token's the source's (the request's `org_assignment` must equal the source grant's binding, and
a source token revoked by token is refused). The ID token carries them when `idTokenClaims` lists
them; discovery's `claims_supported` names both. `verify_bearer` refuses a token without them
(`401`); it reads nothing of the tree. The caller reads (`authority::read`, `authority::bound`)
pass the assertion's `aid` to core's principal read: a principal read without it has no profile,
permissions or platform-admin flag (C14).

## CORS and preflights

Discovery, JWKS, token, userinfo, revocation, the password change and the claim-link mint answer
CORS for the origins in `identity.cors.allowed-origins` and the platform's own (`web::cors`, R24;
above): a listed `Origin`
gets `Access-Control-Allow-Origin` (that origin) and `Vary: Origin`; any other origin gets no
CORS header at all. Only token and revocation add `Access-Control-Allow-Credentials: true`, for
the refresh cookie (spec 09b). `https://<host>` of each `ACTIVE` custom host of the issuer's
tenant (kn-dev spec p9/10 R28; `web::tenant_origins`, `Hosts::is_origin_of`) is allowed as a
listed origin is, on discovery and JWKS (`tenant_origins`) and on token, revocation, userinfo
and their preflights (`web::portal_cors`, with credentials on token and revocation); another
tenant's host never is.

A browser preflights a call with a non-safelisted header (a bearer token, a JSON body).
`crate::preflight` answers `OPTIONS` on token, revocation, userinfo, `auth/password/change` and
`claim-links`: the edge forwards a preflight without a credential (spec 10 → Preflights on
`upstream` routes), so the route resolves the tenant from the assertion like every route (`401`
without it, `404` for an unknown slug), then answers `204` with `Allow`. A listed origin also
gets the path's methods (`Access-Control-Allow-Methods`), `Access-Control-Allow-Headers:
Authorization, Content-Type` and, on token and revocation only, the credentials header. No
`Access-Control-Max-Age` is sent, so browsers keep their own short default. Any other path
answers `OPTIONS` with `405`.
