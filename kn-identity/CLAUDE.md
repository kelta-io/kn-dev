# kn-identity — agent guide

`kn-identity/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). The platform guide
is the root [`CLAUDE.md`](../CLAUDE.md): read it first. Git, CI and releases follow the root guide
and [`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to kn-identity.
Paths below are relative to `kn-identity/` unless they start at the kn-dev root. The slice specs
are [`specs/p1/09a-identity-core.md`](../specs/p1/09a-identity-core.md) and
[`specs/p1/09b-identity-sessions.md`](../specs/p1/09b-identity-sessions.md).

**Security path** (rule 10). All of `kn-identity/` is listed in the root
`.github/security-paths.yaml`, so every PR that touches it gets Craig's review and never
auto-merges.

## Package map

| Crate / path | Owns | Spec |
|---|---|---|
| `crates/kn-identity` | `service()` (the identity `Service` value, used by `kn-identity serve` and kn-dev's `kn`), `cli` (`serve`/`migrate`), the `kn-identity` binary | p1/09a, p1/01 |
| `crates/kn-identity` `config` | the bootstrap values (`KELTA_AUTH_ISSUER_URI`, `JWK_SET`, `KN_IDENTITY_HASH_KEY`, `KN_CORE_URL` (core's internal routes, the port broker included; there is no `KN_NOTIFY_INTERNAL_URL`, spec p4/07 C25), `KN_IDENTITY_INTERNAL_PORT`, `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`, the `KN_BOOTSTRAP_*` values (`KN_BOOTSTRAP_LOCAL_PASSWORD` and `KN_BOOTSTRAP_APP_URL`: kn-dev spec ops/dev-quickstart C1, C4), and core's field-key ring `KELTA_ENCRYPTION_KEY` and `KELTA_ENCRYPTION_KEY_PREVIOUS` for the TOTP seeds, spec p5/05 C5), declared as data in `VARS` (`kn_config::ServiceVars`): a binary that runs kn-identity passes `&[VARS]` to `kn_config`'s readers (`from_env_with`, `from_vars_with`) and reads `IdentityConfig` from the same environment (`IdentityConfig::from_env`) | p1/09a → Bootstrap config, §9 item 1 |
| `routes`, `internal` | the public router (`/{slug}/…`, route-table snapshot; the two JSON:API routes `JSON_API_PATHS` added with `post_api` and a kn-jsonapi `Policy`, checked by `api_routes_have_a_policy`; `CREDENTIALS`, the credential each public route takes, checked by `no_bearer_route_admits_delegated`: only `internal` access tokens are bearers) and the internal listener (`GET /internal/jwks`, `POST /internal/oauth2/token` and `POST /modules/kn-identity/jobs/authorization.retention`, on `KN_IDENTITY_INTERNAL_PORT`; `route_table_is_the_key_set_and_the_service_token_grant`) | rule 7; spec 10 X8; p4/02 C19 |
| `authority`, `operation_plans` | kn-dev spec p8/06: `authority::read`, the one caller read (a session: core's principal; a delegated request, `amr` `delegated`: `?via=<act.sub>`, the meet, its read-only set apart, never a platform admin) and R4's intent (`GET`/`HEAD` pass on `readOnlySystemPermissions` too); `operation_plans::gate`, the route layer over every public route: a delegated request to a `plan`-tier route is `403 OPERATION_NEEDS_APPROVAL` (`meta.operation`) before the handler, and a request with `Kn-Operation-Plan` on one reserves its request digest (`kn_service::operation_plan`) with core first (`core_client::plans`: `POST /internal/operation-plans/{id}/reservations`, then `…/outcomes` with the status and at most 20 codes); core's `409` is `409 PLAN_MISMATCH`, the header on any other route `409 PLAN_MISMATCH` `operation`. `routes::AGENT_TIERS` (each tiered route, `agent_tier_matches_the_contract` against kn-protocol `generated/agent-operations.json`) and `routes::DELEGATED_READS` (`getUserDeliveryWork`, `listConnectedAppGrants`, `getConnectedAppGrant`: the only `Credential::DelegatedRead` routes; a foreign `tenantId` is `403`). `authority::other_user`, the per-user routes' other-user branch (`I/mfa-factors` list and reset, `I/federated-identities` list and unlink, `I/device-sessions`, `I/user-sign-outs`): core's identity-security admission (`MFA_RESET`, `FEDERATED_IDENTITY`, `DEVICE_SESSIONS`) for the credential's bound assignment (`orgAssignmentId`) and kind (`OIDC` or `PAT`), root or not; a refused list is empty, a refused get or command `404`; no local `MANAGE_USERS` check (kn-dev spec p9/07 R24, R25; `it::routes::other_user_branches_ask_core`). Tests: `routes::tests::{agent_tier_matches_the_contract, only_listed_reads_admit_delegated, a_delegated_plan_operation_is_operation_needs_approval, a_plan_header_reserves_the_request_digest}`, `scans::delegated_reads_use_via`, `authority::tests` | p8/06; p9/07 R24, R25 |
| `service_token`, `core_keys` | the service-token grant (`POST /internal/oauth2/token`, RFC 7523: checks (1)–(10), the mint under the user lock, the `kn-module-host` grant and its `grant_token` rows, the `service token cleanup` task) and the acting principal token (kn-dev spec p5/01 C24: `acting` checked, both users locked, `exp` capped at `max_exp`, `acting-principal-token.issued`) and core's `principal-grant` keys (kn-jose's `JwksCache` over core's `GET /internal/modules/principal-grant-jwks`, refetched on `module-signing-keys`); `.claude/docs/service-tokens.md` | p4/02 C19–C21, C25; p5/01 C24 |
| `delegation` | the delegation grant on the same internal endpoint (kn-jose `verify_any` dispatches on `typ`): checks (6)–(12), the mint under both users' locks, the access-token source check, the delegated token (`claims::issue_delegated`, `auth_method` `delegated`, `act`, `source`), the one live delegated grant per `(caller, principal, source)`, `delegated-token.issued`; `.claude/docs/service-tokens.md` → Delegated tokens | p5/01 C7–C9, C16, C18 |
| `connected_apps/*`, `retention` | connected apps (kn-dev spec p5/08): the app registry over core's `connected-apps` (changed only in its config handler; the startup task `connected apps`; the reconcile that revokes what an app no longer allows), client secrets as HMAC verifiers (`kcs_…`, migrated bcrypt rehashed), the JSON:API routes `I/connected-app-secrets` and `I/connected-app-grants` (session only, `MANAGE_CONNECTED_APPS`; kn-dev spec p8/06 R5(c): the grants' two `GET`s also admit a delegated read through `authority::read`, and the edge row `identity.connected-app-grant.revoke` keeps the `DELETE` `session-only`), `grant_type=client_credentials` (one grant per issue, the live-grant cap), the `connected-app.*` audit and its windows; `retention`, the native job `authorization.retention` core calls on the internal listener (core's signed module call, the bounded expired-grant sweep); `.claude/docs/connected-apps.md` | p5/08 |
| `consent`, `consent/*` | consent for third-party apps (kn-dev spec p5/09): `consent::step`, the only function that issues a code (the authorization endpoint's session branch and `oidc::signin::finish_sign_in`, which password, federation, the forced change and MFA end in); the consent request `c.<sha256(id)>` in `KN_IDENTITY_PENDING`, bound to the session cookie; `GET`/`POST I/consent` (the page, the decision: the upsert under the user lock before the code, the denial's `access_denied`); the token endpoint's re-check at every redemption and refresh (`consent-missing`); `api` (`GET`/`DELETE I/app-consents`, a user's code-flow token only, the withdrawal revokes that app's grants, `consent-withdrawn`); `audit` (`consent.granted`, `.denied`, `.withdrawn`); the reconcile and the user rule delete consents; `.claude/docs/connected-apps.md` → Consent | p5/09 |
| `clients::url`, URL clients | OAuth Client ID Metadata Documents and resource tokens (kn-dev spec p8/07): `clients::url` (the id's shape, `admit`, `Documents`: the bounded fetch through kn-egress, its cache, single flight and caps; C9's document checks, which require `authorization_code` in `grant_types` and ignore every other grant listed; the redirect rule; `log_id`, the only form of a URL client id a log shows), `resource` at authorize (no redirect before consent for a URL client), consent's `read_resource` (core's `GET /internal/oauth-resources/{tenantId}`, `core_client::oauth_resource`) and the request's snapshot, the resource token (`claims::issue_resource`), the refresh re-checks (`client-not-allowed`, `resource-gone`), the delegation source check (C21); migration `0017`; `it::oauth_resources`, `it::consent::url_clients`; `.claude/docs/connected-apps.md` → URL clients | p8/07 |
| `assignments`, `assignments/picker` | the org assignment a grant is bound to (kn-dev spec p9/02): `Bound`, `Pick`, `Chosen`; `judge` (live, and bound after the effective cutoff in whole seconds, equal is dead, R34) for every re-check; `default_pick` and `non_interactive` (R11, R15); `allowed`, `needs_step_up` (R33); `record_use` (R16, core's `lastUsedAt`, a failure logged); `picker` (the pick in `consent::step`, `GET`/`POST I/assignment-picker`, the request `a.<sha256(id)>`, the step-up sign-in; kn-dev spec p9/09: `verdict` (R18, R26: the method's node on the assignment's path, the node's `allowedMethods`), `target_of` (R27: a node that requires MFA), `picker::method_of` (R34: the session's or grant's method by recorded id and node), `picker::other` (R28: `GET I/assignment-picker/other`, the sign-in page at the row's node)). The binding is on the code's subject, the grant row (migration `0019`) and every user token (`org_node`, `org_assignment`); redemption, refresh (R23), the switch (`org_assignment` on the refresh grant, R19 to R22), the device redemption and the sweeps (`assignment_rule`, `node_rule`) re-check it; `.claude/docs/oidc.md` → The assignment pick, Sign-in by node, `refresh.md` → Assignments and the switch | p9/02, p9/09 |
| `federation/*` | OIDC federation, kn-identity as the relying party of a tenant's OpenID Provider: `flow` (`POST I/federation/start` and `idp_hint` on authorize, `GET I/federation/callback/<provider>`, `POST I/federation/confirm`; the KV state `f.<sha256(state)>` and link request `l.<sha256(id)>`, each taken once; the federation cookie `<session cookie>-fed`, `SameSite=Lax`, `Path=/`), `token` (the token request through kn-egress), `idtoken` (the C9 checks), `jwks` (the providers' keys per (tenant, `jwksUri`)), `link` (C10–C13, the user check `check_user` and the offer check, the one `TenantTx` under the user lock), `provision` (just-in-time provisioning: core's create and reapply through `core_client::provisioning`, the refusal map, the `jit` link, the pending notice), `api` (`GET`/`DELETE I/federated-identities`); `backchannel` (kn-dev spec p10/14 R18–R27: `POST I/federation/backchannel-logout/<provider>`, the logout token ends sessions by `idp-logout`); `discover` (kn-dev spec p9/09 R20–R23: `POST I/federation/discover`, `form#home-realm`, the `login_hint` start, one page for every miss); node-bound providers (R15's `link::domain_rule` on the subtree's `emailDomains`, R18's `link::method_check` before and after the reapply, R35's link node `federated_identity.org_node_id`); core's `identity.oidc-client` capability read is `core_client::oidc_client_secret`; `.claude/docs/federation.md` | p5/06, p5/07, p9/09, p10/14 |
| `mfa/*` | multi-factor authentication (kn-dev spec p5/05): `mfa::decide` and the `SecondFactorDone` guard every session start takes, `rule` (the per-profile rule and `acceptAmr`), `flow` (the challenge, enrolment and codes pages, `POST I/mfa/{challenge,recovery,enrol,continue,cancel}`, the completion), `ticket` (`m.<sha256(ticket)>` in `KN_IDENTITY_TICKETS`), `totp` (RFC 6238), `recovery` (HMAC-stored codes), `qr` (inline SVG), `seal` (`SeedKeys`, AES-GCM under the field-key ring), `store`, `api` (`GET`/`DELETE I/mfa-factors`, `MFA_RESET`, `REAUTHENTICATION_REQUIRED`), `ops` (the runners' work: `rewrap_tenant`, `operator_reset`); `lib::operator_state` builds the state the reset runner needs; `.claude/docs/mfa.md` | p5/05 |
| `impersonation/` | staff impersonation (kn-dev spec p10/14 R38 to R58): `api` (`POST`, `GET` and `DELETE I/impersonations`: a code-flow caller of a first-party unnarrowed client, the step-up on the caller's grant `auth_time` (`identity.impersonation.max-auth-age-seconds`), core's decision `core_client::impersonation` (`POST /internal/tenants/{tenantId}/impersonation-checks`), then the mint under both users' advisory locks: one `identity.grant` of the reserved client `kn-impersonation` (`source_type` `impersonation`, `actor_user_id` the staff user, `source_grant_id` theirs), one `grant_token`, no refresh token, `exp` the least of the ask, `max-ttl-seconds` and the staff grant's end; the oldest beyond `max-concurrent-per-actor` is `superseded`), `sweep` (ends are re-checked with core each pass and `impersonation.ended` audited once, `store::sql::impersonation`, migration `0070`), `notice` (R52: the "someone is acting as you" mail, sent after the mint's commit in its own transaction as the delivery intent `Purpose::ImpersonationNotice`, migration `0080`; `.claude/docs/impersonation.md`), audit `impersonation.started`/`ended`/`refused`/`notice-failed`; tests `it::impersonation::*`, `impersonation::tests` | p10/14 |
| `oidc/dpop`, `oidc/device`, `device_sessions` | native sign-in (kn-dev spec p8/03): `oidc::dpop` (RFC 9449 proofs at the token endpoint, the `jti` once in `KN_IDENTITY_CHALLENGES` `p.<sha256>`), the `kelta-native` client's `native-app-scheme` redirect over kn-edge's `native.apple.app-ids` and `native.android.app-ids`, the bound family's key check (`dpop-mismatch`) and retry (`superseded_at`, `identity.refresh.retry-window-seconds`) in `oidc::refresh`; `oidc::device` (RFC 8628: `POST I/oauth2/device_authorization`, `POST I/device-approvals`, the `device_code` grant; codes as SHA-256 in `KN_IDENTITY_PENDING`, `identity.device-code.*`); `device_sessions` (`GET`/`DELETE I/device-sessions`, `POST I/user-sign-outs`, core's `DEVICE_SESSIONS` admission, `store::sql::device`); migration `0016`; `.claude/docs/native.md` | p8/03 |
| `preflight` | the CORS preflight routes (`OPTIONS` on token, revocation, userinfo, `auth/password/change`, `claim-links`, `account-unlocks`, `email-verifications`, `sign-in-links`, `portal-signups`, `bot-challenges`): `204`, `Allow`, and for a listed origin the CORS headers, the methods and the request headers; on token, revocation, userinfo and the headless routes an active portal app's redirect-URI origin too, never with credentials (`web::portal_cors`, spec p5/11) | p1/09a R24, §9 item 4; p1/09b; p1/11 X20 |
| `web` | the state (`Identity`), the tenant from the edge's `Kn-Assertion` (`resolve`: 401 without it, 404 for an unknown slug), CORS, the JSON answers, the JSON:API documents through kn-jsonapi (`create_attributes`: rule 6's type and id checks; `api_errors`, `api_error`: `meta.requestId`, `meta.path`; `api_created`: `201` without `Location`), form parsing (`pairs`, `single`, `take_secret`) | p1/09a → Topology; p2/40 |
| `oidc/*` | discovery, JWKS, `authorize` (the session read at the tenant's idle limit and the throttled touch), `signin` (the form, the shared password check `check_credential`, `check_password`'s re-check and `Proven` transaction under the user lock, `start_session`, the forced-change branch, `finish_sign_in`), `token` (code + PKCE, client auth, the cookie client's `Origin` rule, redemption under the user lock), `claims` (ID and access tokens; `issue_service`, a service principal's access token), `userinfo` (bearer verification), `logout` (end-session: the hint checks, the post-logout rule, the revoke and purge under the user lock) | p1/09a → OIDC contract; p1/09b → End-session |
| `oidc/refresh` | refresh tokens (`new_token`, `hash_of`, `lifetimes`), the refresh grant (steps 2–10: lookup, reuse, the user check against core, rotation under the user lock), the refresh cookie (`RefreshCookie::new`/`of`, `origin_allowed`), `token_answer`, `revoke_in_own_tx` | p1/09b → Refresh grant, Refresh cookie |
| `oidc/revocation` | `POST I/oauth2/revoke` (RFC 7009: the token's grant by `jti` or hash, the foreign-client rule, the whole grant revoked; a read refresh cookie cleared on every answer) | p1/09b → Revocation endpoint |
| `store/revoke` | the revoke procedure (`Revocations::revoke` under a `UserLock`, `Selector`, `Reason`): grants revoked, one `KN_REVOCATIONS` marker per live access token on kn-identity's outbox, `Revocations::commit` | p1/09b → The revoke procedure |
| `method_removal` | kn-dev spec p9/09 R34: a deleted node-bound `auth-methods` row revokes every grant that recorded it and purges its sessions (`ended`: one `TenantTx` per user under the user lock, reason `method-removed`), run only from the `auth-methods` `ConfigChanged` handler on `Deleted` (`wiring::method_removal_handler`, the security line `auth-method.removed`); a tenant-wide method's removal ends nothing | p9/09 |
| `metrics` | kn-identity's counters (`identity_refresh_total`, `identity_grants_revoked_total`, `identity_sessions_ended_total`, `identity_revocation_markers_total`, `identity_sweep_runs_total`; `kn_identity_service_tokens_total{outcome}`, `kn_identity_core_keys_refresh_failed_total` and the gauge `kn_identity_core_keys_age_seconds`; `kn_identity_federated_sign_ins_total{outcome}`, `kn_identity_federated_identities_linked_total{via}`, `kn_identity_federated_identities_unlinked_total{reason}`; `identity_magic_link_floor_overrun_total`, `identity_sign_in_links_deleted_total`, no labels; `identity_bot_challenge_total{route,outcome}`, `identity_portal_signup_work_dropped_total`; `kn_identity_client_documents_total{outcome}`, `kn_identity_client_document_fetch_seconds`) | p1/09b → Logs and metrics; p4/02 C26 |
| `keys` | `SigningKeys` (today's `JWK_SET`, RS256 through `aws-lc-rs`), the public set | p1/09a → Keys |
| `password/*` | (a loopback-only credential, kn-dev spec ops/dev-quickstart C2, is judged in `oidc::signin::check_credential`) `verify` (`{argon2}` argon2id, `{bcrypt}` and bare bcrypt), `policy` (length, `data/common-passwords.txt`, personal data, the required character classes), `Hasher` (the bounded hashing pool, equal work for every failure; `hash_unless_used`, the history check's one job), `change` (`POST I/auth/password/change`: bearer authentication, JSON:API errors, the guarded write and revocations under the user lock, `201` with a `password-changes` resource), `forced` (the change ticket and `POST I/change-password`; the ticket's `expired`), `history` (the history check on every set: the refusal limit, the read under the lock, verification outside it, the `Snapshot` guard; `Prunes`, the background task `history prune`), `expiry` (`identity.password.max-age-days` at sign-in); kn-dev spec p9/09 R29: a person's policy is the tenant's tightened by every live assignment's node policy (`policy::tightened`, `expiry::max_age_for`, `history::kept`); `.claude/docs/passwords.md` | p1/09a → Passwords; p1/09b → Password change, Forced change at sign-in; p5/04 |
| `unlock` | `POST I/account-unlocks` (kn-dev spec p5/04 C10, C11): only a user's code-flow token (`delivery::commands::code_flow_caller`, which spec p2/17's commands share), core's `ACCOUNT_UNLOCK` admission, the decision under the user lock, the `ACCOUNT_UNLOCKED` notice, `account.unlocked` | p5/04 |
| `session` | the per-tenant session cookie and its KV record: `touchedAt`, the idle and absolute limits on every read, the touch, the user's session listing, `create` and the unconditional `purge` under the user lock | p1/09a → Sessions; p1/09b → Browser sessions |
| `delivery` | P2/17: retained work, purpose-bound sealed intents, current A/B commands/manual handoff/work GET/redemption, automatic/dispatch consumer and fair recovery, atomic linkless transition notices. Fault-map proofs are `it::delivery` and `it::delivery::faults`. Mail goes through core's port broker (`delivery::notify`, below). `delivery::node` (kn-dev spec p9/08 R17, C8): every intent records the recipient's default node (02 R15's rule over core's live assignments, `core_identity_data::assignments::live_of`, read in the queueing transaction under the user lock), frozen in `org_node_id` and sent as `orgNode`; each mailed link to an identity page carries `kn_org_node`; the root is never sent, and the asking page's node never decides it (`it::delivery::{mail_takes_the_recipients_default_node, links_carry_the_node, the_page_node_never_brands_mail, the_intents_node_is_frozen}`) Kn-dev spec p9/07 R22: an `identity.invitation-requested` with origin `NODE_INVITATION` is verified against core's invitation read (`core_client::security::node_invitation`, `GET /internal/tenants/{tenantId}/org-node-invitations/{id}`, the receipt carries the node's name), never the creation receipt; `automatic::node_invitation` decides it without policy P: an `ACTIVE` target gets the first-password link (`INTERNAL`, no password, no federated identity, no open link), the portal invite (an offered `PORTAL` user; `delivery::node::invitee_live` reads a pending invitee's assignments and their node paths under the lock, so a node-bound magic link is judged on the path, kn-dev spec p9/09 R18) or the linkless `ACCESS_GRANTED` notice (`user.access_granted`: `nodeName`, `signInUrl`); a `PENDING_ACTIVATION` user the invitation created (the read's `existingUser: false`; `fence::Current::invitee_pending`, not a self-signup user) gets the link alone, minted with `claim_link.activates_user` (migration `0050`, frozen), and the dispatcher admits it (decided, Craig, 2026-12-13); any other target gets nothing; a PAT never issues a link. Redeeming an activating link (`delivery::redeem` for `FIRST_PASSWORD`, `magic_link` for `PORTAL_INVITE`) takes the exclusive metadata guard (`fence::lock_activating`: the status change moves the identity coordination) and moves the user to `ACTIVE` in the transaction that sets the password or starts the session (`core_identity_data::signin::activate_invitee`), audited `user.status-changed` (kn-identity is its second producer), with no password-changed notice; the claim sweep keeps an activating link while the user is pending (`sql::revoke_open_links_but`). The mail is branded at the invited node (`Trigger::invited_node`, kn-dev spec p9/08 R17's exception), the root none. Migration `0021` adds the origin, the purpose and a work per invitation. Tests `it::delivery::{node_invitation_purposes, node_invitation_ignores_auto_invite, two_invitations_of_one_user_deliver_twice, invitation_mail_is_branded_at_the_invited_node, an_invitation_link_activates_its_internal_invitee, an_invitation_link_activates_nobody_else, the_sweep_keeps_an_invitees_link}`, `it::portal::{a_portal_invite_activates_its_invitee, a_portal_invite_activates_no_suspended_invitee}` | p2/17; p4/07 C25; p9/07 R22; p9/08 |
| `delivery::notify`, `delivery::crypto` | mail through the broker: each attempt is one `POST {KN_CORE_URL}/internal/port-calls` (`KN_INTERNAL_TOKEN` plus a `Kn-System-Call` signed per attempt with the ring's signing key, kn-jose `system_call`: `sub` `kn-identity`, the intent's `tenant_id`, `aud` `kn-internal://kn-core/internal/port-calls`) for `kn-notify.send`/`send`, the idempotency key the intent's UUID and `timeoutMs` the attempt's budget; only `outcome: output` confirms, every other answer is retried (kn-notify is an optional requirement: absent, mail stays pending). The sealed request is envelope version 2: the port-call body (`port`, `op`, `input`, `idempotencyKey`), tenant and intent bound by the AAD; a pending version-1 row is mapped once at send (`tests/fixtures/intent-v1-vectors.json`, `intent-v2-vectors.json`) | p4/07 C9, C25 |
| `recovery` | password recovery and email verification (kn-dev spec p5/03): `GET`/`POST I/forgot-password` (the detached attempt, the floor, the refusal reasons, the mint under a bounded user lock), `GET`/`POST I/verify-email`, the stamp after every mailed link's redemption, the same-browser resume notice, the `recovery link cleanup` task; the JSON:API command `POST I/email-verifications` is `delivery::commands::verify` | p5/03 |
| `claim` | claim links: the mint route, the claim page, redemption, revocation on `kn.inval.principal.>` and the gap sweep; `run_revocations` (09a's consumer `kn-identity-claim-links`, which now hands each event to `sweeps`) | p1/09a → Claim links |
| `magic_link`, `magic_link/store`, `magic_link/cleanup` | portal sign-in (kn-dev spec p5/10): `POST I/magic-link` (one detached attempt at the failure floor: the pending request bound to this browser, the offer, the user lock, the per-window throttle `created_within`, the mint with its sealed mail intent; one page for every address, `identity_magic_link_floor_overrun_total` when the mint ends after the floor), `GET I/magic-link/continue` (the landing: the token from the fragment, the landing cookie `<session cookie>-ml`, `SameSite=Strict`; a `GET` never redeems), `POST I/magic-link/redeem` (the landing cookie's digest, the link in the issuer tenant, eligibility under the lock, the other-browser confirmation, the redeem, a new session, `303` to the resumed request or the shell, else the signed-in page); the `sign-in link cleanup` task (hourly, `identity.sign-in-link.retention-days`). A portal invite is a `PORTAL_INVITE` link to the same landing (`delivery::commands`, `delivery::automatic`) | p5/10 |
| `headless/*`, `bot_challenge` | the headless portal (kn-dev spec p5/11): `headless` (steps 1–3 shared by both routes: the shape, `INVALID_CLIENT`, the bot challenge; `POST I/sign-in-links`, one `202` at the floor, a `MAGIC_LINK` link-code `ksl_…` minted with its headless request (`delivery::store::Headless`) and mailed as the app's redirect URI with `#code=…&state=…&iss=…`), `headless::signup` (`POST I/portal-signups`: the work detached on the bounded pool `Identity::signup_work`, the throttles before core, core's create through `headless::core::SignupCore` (`HttpSignups`; tests run `StubCore`), the mint under the tenant's signup lock and the user lock), `headless::token` (a `ksl_` code at `POST I/oauth2/token`: portal apps only, the stored request's client, redirect URI and PKCE, reuse by its own app revokes, a signup's activation at core first, the redeem and the grant without a session under the user lock), `headless::store` (the link-code SQL); `bot_challenge` (`POST I/bot-challenges`, ALTCHA, HKDF key from `KN_IDENTITY_HASH_KEY`, one use in `KN_IDENTITY_CHALLENGES`); C10's reconcile revokes link-codes of apps that stop being portal apps (`connected_apps::registry`); `.claude/docs/claim-links.md` → Link-codes, `.claude/docs/connected-apps.md` → Portal apps | p5/11 |
| `sweeps` | ending access on status changes: the user rule (`kn.inval.principal.>`; an `ANONYMIZED` user loses every grant, `user-anonymized`, and in the same transaction `store::sql::erase::anonymized` deletes its password, history, MFA factor and recovery codes, federated identities, consents, links, delivery intents and work, kn-dev spec p9/12 R50), the tenant rule (the durable consumer `kn-identity-tenant-sweep` on `kn.config.tenants.>`, with progress acks, and the tenant part on a `reloaded` delivery), the gap sweep (beside the consumer); one `TenantTx` under each user's lock; a failed user or tenant is counted and left for the next run (`Swept`) | p1/09b → Ending access, Missed events; p9/12 R50 |
| `direct` | `POST I/auth/direct-login` (test only: `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` and the setting; a flagged credential is `403` `credentials_expired`); `/actuator/info` shows both switches (`identity.directLogin.allowed`, `.enabled`; `wiring::info`) | p1/09a → Direct login, finding 24; p1/09b C17 |
| `clients` | `identity.clients`: the client object, the validator's problems (the reserved id `kn-module-host`, `RESERVED_CLIENT_IDS`), the redirect URI rules, the post-logout rule (`post_logout_allowed`). The seed holds two public clients: `kelta-platform` (the shell: refresh by cookie, access 3600 s) and `kelta-cli` (loopback redirect, access 900 s, refresh tokens in the body since kn-dev spec p5/19 C11, no refresh cookie, no post-logout redirect; `settings::tests::seeded_clients_refresh_fields`). Tests that need a client without refresh tokens use `testing::NO_REFRESH_CLIENT` | p1/09a → Clients; p1/09b → Clients; p4/02 C21; p5/19 C11 |
| `settings` | the `identity.*` definitions (`package/platform/setting-definitions.json`, compiled in as the fallback; kn-protocol's file, read through the link `package`, `x-kn-check` included) and typed readers over `kn_settings` (core's `/internal/settings/layers`; `Values::of_registry` for a one-shot job) | p1/09a → Settings |
| `hosts`, `oidc::redirect` | the platform's own address as a sign-in, sign-out and CORS origin of the shell's client (kn-dev spec ops/dev-quickstart C3: `Values::platform_origin`, `redirect::platform_callback`, `platform_post_logout`); custom hosts (kn-dev spec p9/10 R19, R27–R31): `hosts::Hosts`, every `ACTIVE` custom host from core's `GET /internal/custom-hosts` (`core_client::custom_hosts`, paged, 1 MiB a page), loaded in `settings load` (not ready before) and changed only by its `kn.config.custom-hosts.changed` handler (`wiring::custom_hosts_handler`, the domain's host re-read); every lookup takes the issuer's tenant. `oidc::redirect`: the shell's (first-party `origin-tenant-callback`) redirect to `https://<host>/auth/callback` and its post-logout URIs on the tenant's hosts; `Grant.host_node` and `host_hint` (never a token, grant row or audit); the tenant's host origins on token, revocation, userinfo, discovery, JWKS and the refresh cookie's `Origin` rule (`web::tenant_origins`, `refresh::origin_allowed`); the refresh cookie at `Path=/oauth2/` when `X-Forwarded-Host` names one (`TenantCtx.custom_host`); R31's pick and picker order (`picker::host_nodes`); `it::hosts`, `it::picker::{host_node_orders_the_picker, the_hint_never_picks}`; `.claude/docs/oidc.md` → Custom hosts | p9/10 |
| `registry`, `core_client` | the tenant registry (core's `/internal/tenants`, changed only by `tenants` deliveries) and every call to core (`KN_INTERNAL_TOKEN`, a live timeout); `core_client::sign_in` reads a tenant's sign-in data (`GET /internal/identity/sign-in/{tenantId}`: methods, theme, copy; 256 KiB cap, the two `404`s told apart); `core_client::provisioning` calls `POST /internal/tenants/{tenantId}/federated-users` (kn-dev spec p5/07: the SHA-256 of `sub` and the named claims only, a 64 KiB answer cap) | p1/09a → Internal calls; p5/02 → Sign-in data; p5/07 |
| `store/sql`, `store/kv` | every SQL statement (schema `identity`, `migrations/`: `0001` the tables, `0002` kn-identity's outbox, `0005` `grant_token.assertion_jti` and the service-token window details, `0006` the delegated grant's `actor_user_id`, `source_type`, `source_ref`, `0007` `connected_app_secret` and `grant.grant_type`, `0008` `federated_identity`; `sql::federation`, the links; `0009` `password_history` and the `ACCOUNT_UNLOCKED` purpose; `sql::history`; `0010` `linked_via` `jit`; `0011` the `PASSWORD_RESET` and `EMAIL_VERIFICATION` purposes and the open-link index by class; `0012` the sign-in link purposes `MAGIC_LINK`, `PORTAL_INVITE` and the confirmation columns; `0013` `mfa_factor`, `mfa_recovery_code`, `grant.amr`; `mfa::store`; `0014` `app_consent` and the `consent-withdrawn`, `consent-missing` revoke reasons; `sql::consent`; `0015` the link-code columns of `claim_link` (`client_id`, `redirect_uri`, `scope`, `state`, `nonce`, `code_challenge`) and the `PORTAL_SIGNUP` purpose; `headless::store`; `0016` `grant.dpop_jkt`, `user_agent`, `last_used_at`, `refresh_token.superseded_at`, the `device_code` grant type; `sql::device`; `0017` `app_consent.resources`, `.client_name`, the 512-character `client_id`, `grant.resource` and the `client-not-allowed`, `resource-gone` reasons; `0019` the grant's `org_assignment_id`, `org_node_id`, `bound_at`, `sign_in_method`, `grant_token.revoked_at`, `revoke_reason`, the assignment reasons, and every grant live before it revoked `binding-missing`; `0020` `delivery_intent.org_node_id`, frozen by `immutable_delivery_identity`; `0021` the `NODE_INVITATION` origin (its one-work-per-generation key only for the creation origins) and the `ACCESS_GRANTED` purpose; `0023` (kn-dev spec p9/09) `grant.sign_in_method_id`, `sign_in_method_node` and their backfill by name, the `method-removed` reason, `federated_identity.org_node_id`, `password_credential.node_history_depth`; `0040` the `user-anonymized` reason (keeping `0023`'s `method-removed`) and the deferrable references between `delivery_work` and `delivery_intent`, `sql::erase`; `0050` `claim_link.activates_user`, only on a `FIRST_PASSWORD` or `PORTAL_INVITE` link, never changed; `0060` the `idp-logout` reason; `0090` (kn-dev spec ops/dev-quickstart C2) `password_credential.loopback_only`), the user lock (`UserLock`, `lock_user`), grants and their tokens (`insert_grant`, `refresh_token`, `rotate`; the service grants `live_service_grant`, `insert_service_grant`, `insert_service_token`, `delete_expired_service_tokens`), and the five KV buckets (`KN_IDENTITY_PENDING`, `_CODES`, `_SESSIONS`, `_TICKETS`, `_CHALLENGES`; a session is purged only through `purge_session`, which needs a `UserLock`); `Kv::keys`, the headers-only key listing (`Listing::Tenant` has its own bound, `TENANT_LISTING_TIMEOUT`) | p1/09a → Storage; p1/09b → Storage |
| `store` (`outbox_schema`, `outbox`) | kn-identity's own outbox: kn-outbox's `Outbox` over `QueueSchema::named("identity")` | p1/09b → kn-identity's outbox |
| `audit` | the security audit log's kn-identity side: the audit queue, `Staged`, the catalog's producer entries (`events`), `PreAuthAdmission`/`LocalAdmission` (`admission`), the detached attempt and its floor (`attempt`), the outcome write (`outcome`), coalescing windows (`coalesce`), capacity levels (`capacity`), the pending pass (`pending`), link events (`links`); `.claude/docs/audit.md` | p2/11 |
| `migrate`, `wiring` | `kn-identity migrate` (migrations + the `provision-identity-buckets` step, which sizes each bucket with the platform value of `identity.stream.<slug>.max-bytes` through core's job reader and also provisions `KN_REVOCATIONS`) and the lifecycle parts: schema and bucket checks, the `KN_REVOCATIONS` check, the outbox partitions, settings load, config events, kn-identity's outbox relay, claim-link revocations, the tenant sweep, NATS health, the `/actuator/info` entry (`info`), shutdown | p1/02, p1/05; p1/09b → kn-identity's outbox |
| `it`, `it/*` | integration tests over a migrated database and the served routes (`Stack`): `it::refresh`, `it::revoke`, `it::store`, `it::outbox`, `it::sessions`, `it::logout`, `it::password`, `it::sweeps`, `it::secrets`, `it::delivery`, `it::delivery::faults`, `it::connected_apps`, `it::consent`, `it::portal`, `it::federation` (a local HTTPS test IdP), `it::provisioning` (its harness, a core stand-in for the federated-users route), `it::dpop`, `it::device`, `it::audit` (kn-dev spec p8/03), `it::routes` (the per-user routes' other-user branch at a node and at the root, through core's admission, spec p9/07 R25), `retention::it`, `mfa::it` (the MFA step, locks, storage, the reset; `it::federation::mfa`, the federated cases), kn-dev spec p9/09's `it::federation::node`, `it::federation::discover`, `it::assignments` (node policy at sign-in) | p1/09a §6; p1/09b §6; p9/09 |
| `pages`, `templates/` | the seeded sign-in, claim, change-password, message, signed-out and sign-out error pages (autoescaped) and their security headers; per render the tenant's look and copy: `pages::read` (the sign-in data read per request, fail closed or open, throttled logs), `pages::theme` (re-checked tokens, `#kn-theme`, logo, CSP hashes and `img-src`), `pages::copy` (`ui-messages` keys, the embedded package copy, locale normalization), `pages::branding` (kn-dev spec p9/08 R15, R16: `branding_node`, the one pick of the node a page is branded by: the picked assignment's, the request's `kn_org_node`, a page's own `kn_org_node`, the root, with kn-dev spec p9/10 R30's host node after the request's hint; sent to core as `orgNode`, never to a token, grant or audit; `brandName` names the page; `it::branding`); `pages::discovery_node` (kn-dev spec p9/09 R20: the host node, else the other-method link's node, else the root; never the hint) and `SignInData::page_methods`; `.claude/docs/pages.md` | p1/09a → Security headers; p1/09b C7, C16; p5/02; p9/08; p9/09 |
| `crates/kn-identity-admin` | `kn bootstrap` (`bootstrap::main`/`run`: first `kn_core::module_seed::load_distribution`, the registry's distribution set, as core's serve and commands load it, so a module that registered itself, such as kn-notify, is in the package hash; `bootstrap_works_after_a_non_core_module_registered`; kn-dev spec ops/dev-quickstart: the local stack's loopback-only password, and `platform.public-base-url` through core's `SettingsService`) `kn identity-client-secret` (`clients::main`/`set_secret`), and `kn identity-mfa-rewrap` and `kn identity-mfa-reset` (`mfa`, kn-dev spec p5/05; the work is `kn_identity::mfa::ops`); only kn-dev's `kn` links it, through `kn/src/identity_commands.rs`, which only parses arguments | p1/09a → Bootstrap, Clients; p4/07 C28; p5/05 |
| `docs/asvs.json`, `crates/asvs-map` | the OWASP ASVS 5.0.0 L2 map (every id of Q15's chapters → tests, files, planned or not applicable) and its check: tests only, run in CI's `identity` shard (under `Quality Gate`) | p1/09a Q15; `.claude/docs/asvs.md` |
| `crates/kn-identity-conformance` | test only, never deployed: the OpenID conformance harness `kn-identity-conformance` (`migrate`, `bootstrap`, `seed-clients`, `client-secret`, `serve`: core and identity in one process behind `edge`, a TLS test edge signing `Kn-Assertion` with a per-process `TestSigner`) | p1/09a Q2 |
| `conformance/` | `run.sh` (the whole run on a throwaway Docker network: the Basic, RP-Initiated Logout and Config OP plans), `pins.env` (every image and the suite's runner commit), the suite's `clients.json`, `plan-config.json` and `expected-skips.json`, `first_sign_in.py` (the bootstrap admin's forced change before the plans), `summarize.py` (the gate); the root `.github/workflows/identity-conformance.yml` runs it nightly and on demand | p1/09a Q2; p1/09b Q17 |

Deep dives in [`.claude/docs/`](.claude/docs/): `oidc.md`, `pages.md` (sign-in methods, the
tenant theme and copy on every page, fail closed), `keys.md`, `passwords.md`,
`claim-links.md`, `kv.md`, `secrets.md`, `asvs.md`, `conformance.md`, `service-tokens.md` (the
internal service-token grant, core's grant keys, the mint, cleanup), `sessions.md` (browser
sessions, end-session and the status sweeps), `audit.md` (audit emission, admission, coalescing, capacity), `refresh.md` (grants, rotation, reuse, the user
check, the refresh cookie and its `Origin` rule), `revocation.md` (the revoke procedure, the
revocation endpoint, markers and their bound), `locking.md` (the user lock and who takes it),
`outbox.md` (kn-identity's own outbox, its relay, settings and operations), `mfa.md` (the MFA
step, the ticket, storage, key rotation and rewrap, the admin reset and break-glass), `connected-apps.md`
(the app registry, secrets, consent, `client_credentials`, the grants routes, retention, and the
operations: rotating an app secret, revoking an app's tokens, and why rotating
`KN_IDENTITY_HASH_KEY` invalidates every app secret), `federation.md` (OIDC federation: the start,
the callback's steps, the ID token checks, the JWKS cache, links, the confirmation, the unlink), `native.md` (the native client, DPoP, the retry, the device grant, device sessions).

## Binaries and wiring

- `kn-identity` (`src/main.rs` → `cli::main()`): `serve` (default) or `migrate`. `serve` reads
  `kn_config::Bootstrap::from_env_with(&[config::VARS])`, then `IdentityConfig::from_env` (exit
  `78` on any problem, never a value), and runs `kn_service::serve` with
  `service(b, &identity, Topology::Split, "kn-identity", "kn-identity migrate")`.
- kn-dev's `kn` calls the same `service()` with `Topology::AllInOne`, `"kn"` and `"kn migrate"`,
  and core's loopback address as `KN_CORE_URL`. In the all-in-one binary the internal route
  joins the process's one listener (next to core's `/internal/**`); a set
  `KN_IDENTITY_INTERNAL_PORT` also starts the separate listener.
- Two listeners in the split binary: the public one (`SERVER_PORT`, every `/{slug}/…` route and
  `/actuator/**`) and the internal one (`KN_IDENTITY_INTERNAL_PORT`: `GET /internal/jwks` for the
  edge and `POST /internal/oauth2/token`, the service-token grant core calls; each behind
  `KN_INTERNAL_TOKEN`, `Cache-Control: no-store`). Neither serves the other's routes (tested).
- `migrate` is the only schema and bucket writer. It reads `DATABASE_*` and `NATS_*` only and
  accepts the variables of `config::VARS` next to them (one env file for `serve` and `migrate`).
  `serve` never migrates: its `schema check` and `bucket check` startup tasks keep it not ready
  and name the migrate command.
- Startup: `schema check`, `bucket check`, `revocations bucket check` (`KN_REVOCATIONS` exists),
  `outbox partitions` (kn-identity's outbox), `audit outbox partitions` (the audit queue), `settings load` (subscribe to `KN_CONFIG` first, then
  load the tenant registry, the custom-host registry (kn-dev spec p9/10 R19) and the settings), `connected apps` (every tenant's apps from core,
  then the reconcile). Background: `settings events` (critical),
  `identity outbox relay` (critical; `.claude/docs/outbox.md`),
  `audit outbox relay`, `audit pending pass`, `audit window closer` (`.claude/docs/audit.md`),
  `claim-link revocations` (restartable: the gap sweep, then the durable consumer on
  `KN_INVAL`: the user rule, then the claim-link rule), `tenant sweep` (restartable: the durable
  consumer `kn-identity-tenant-sweep` on `kn.config.tenants.>`, and the tenant part when the
  config dispatcher sees a `reloaded` delivery), `identity delivery work` (restartable durable consumer plus separately owned fair retained-intent recovery; no automatic expiry for linkless notices), the `internal listener` (critical, when its
  port is set), `service token cleanup` (restartable: at start, then hourly, one `TenantTx` per
  tenant; `.claude/docs/service-tokens.md`), `history prune` (restartable: the tenants a settings
  change enqueued, one `TenantTx` each; `.claude/docs/passwords.md` → History), `recovery link cleanup` (restartable: hourly, one `TenantTx` per
  tenant; `.claude/docs/claim-links.md`), `sign-in link cleanup` (restartable: at start, then hourly, one `TenantTx` per tenant, bounded
  batches; spec p5/10 → Retention; it also calls core's expired-signup route per routable tenant
  while core answers `more`, spec p5/11 → Cleanup). The config dispatcher also refetches core's
  `principal-grant` keys on `module-signing-keys` and on every `reloaded` delivery. Shutdown joins
  the detached sign-in attempts, drains NATS, then closes the pool.
- `/actuator/info` carries one entry next to `build`: `identity.directLogin` with `allowed`
  (`KN_IDENTITY_DIRECT_LOGIN_ALLOWED`) and `enabled` (the setting's current value), read at each
  request (`wiring::info`, kn-service's `InfoEntry`). It never shows a secret or another
  bootstrap value. A binary that runs `service()` gets it without wiring of its own.
- Every `/{slug}/…` route reads the tenant only from the edge's `Kn-Assertion` (audience
  `kn-identity`); the URL's slug must be that tenant's.

## Rules of kn-identity

- **No secret in a log, a snapshot, a commit or a PR.** Server-only values are `Secret<T>`
  (no `Serialize`): password hashes, token and code hashes, the client-secret hash, the hash key,
  the private key. The integration test `full_flow_and_no_secret_reaches_tracing` and the
  bootstrap test `link_never_reaches_stdout_or_stderr` capture every tracing event and refuse any
  value of `.claude/docs/secrets.md`. A claim link or a client secret goes only to a new `0600`
  file (`kn-identity-admin::out_file`).
- **Grants end only through the revoke procedure, under the user lock.** `Revocations::revoke`
  and `session::purge` take a `UserLock` (`.claude/docs/locking.md`); a new path that ends access
  takes `sql::lock_user` first in its `TenantTx` and commits through `Revocations::commit`, so its
  markers go out through kn-identity's outbox (`.claude/docs/revocation.md`).
- **Refresh tokens, codes and session ids are stored only as SHA-256**: the refresh and code
  hashes in Postgres are `Secret<[u8; 32]>` (no `Serialize`), the KV keys hold the hex digest. At
  the refresh grant `invalid_grant` means dead and any transient failure is `503`
  (`.claude/docs/refresh.md`).
- **Tenant tables only in a `TenantTx`** (`store::scope(tenant)`: data schema `identity`);
  `identity.client_secret` only in a `PlatformTx`. kn-identity's services read core tables only
  through kn-core's `core_identity_data` in their own `TenantTx`, where a read must share the
  transaction and the user lock (the delivery fences: `security`, `signin`, and
  `assignments::live_of` for a mail's node, kn-dev spec p9/08 R17); all other core data comes
  through `core_client` (spec 06's internal routes). The one exception is the
  migrate step `provision-identity-buckets`, which runs before core serves and reads the platform
  settings through core's own job reader (`core_settings::layers::job_registry`), the only kn-core
  crate kn-identity links. `kn-identity-admin` links kn-core for bootstrap's provisioning and
  grant; provisioning reserves core's segments and the issuer base's path segment
  (`CoreSegments::new(Some(issuer.path()))`, spec p1/10 Q7), as kn-core's own `service()` does.
- **Equal work for every sign-in failure**: one argon2id and one bcrypt verification, then the
  failure floor `identity.sign-in.min-failure-ms` plus jitter. A change to `password/` or
  `oidc/signin.rs` keeps `it::failure_timing_is_equal` green (it runs alone, the root
  `.config/nextest.toml`).
- **Every remote call is bounded**: a federation token request or JWKS fetch by
  `identity.federation.token-timeout-ms` and `max-response-bytes`, through kn-egress with core's
  `net.egress.*` policy, never with a transaction open; core calls by `identity.core-call.timeout-ms` (core's
  `principal-grant` JWKS also by a 64 KiB answer cap), a port call by the attempt's budget
  (`identity.delivery.call-timeout-ms`, also sent as `timeoutMs`) and a 16 KiB answer cap, KV calls by
  `identity.kv.timeout-ms`, the settings layers call by `wiring::SETTINGS_CALL_TIMEOUT`.
- **Settings change only in `ConfigChanged` handlers** (`wiring::dispatcher`). `identity.*`
  definitions live in `package/platform/setting-definitions.json`; `package` is a link to
  kn-protocol `modules/kn-identity/package/` (kn-dev spec ops/monorepo D6), so there is one file.
- **Add a route**: `routes::table()` (public) or `internal::table()` (internal), then accept the
  `route_table` snapshot (`cargo insta review`). No route under `/api`; no catch-all. A route that
  takes or answers JSON:API documents (rule 2) is added with `post_api` (or `get_api`, …) and a
  kn-jsonapi `Policy`, and joins `routes::JSON_API_PATHS`. A route a
  browser calls from the app origin with a bearer token or a JSON body also gets its `OPTIONS`
  route in `preflight`.
- **Add a bootstrap variable** only when spec p1/04 Q14 allows one: its constant and `VarSpec`
  join `config::VARS` (the test `the_declaration_lists_every_variable` lists them), and `kn`
  needs no change.
- **Keep `docs/asvs.json` true** (`.claude/docs/asvs.md`): a renamed or removed test fails the
  `asvs-map` check until its entry follows; a test that holds an ASVS requirement joins that
  entry; a change that closes a `planned` entry replaces it with its tests.
- **Add a migration**: `crates/kn-identity/migrations/<head + 1>_<description>.sql`, the
  conventions of `kn-core/docs/schema.md` (tenant tables: `tenant_id`, `tenant_isolation`, RLS
  forced). Never edit an applied file.

- **Keep the conformance job true.** A change to discovery, `authorize`, the sign-in or change
  form's field ids or texts, `token`, `userinfo`, `revoke` or end-session (its pages' texts
  included) runs `conformance/run.sh` locally (below) or the workflow by hand, and updates
  `conformance/` and `.claude/docs/conformance.md` with it. A new
  expected skip names its reason; a FAILURE or WARNING is fixed, or listed as expected only with
  Craig's approval.

## Test commands

From the kn-dev root, one crate at a time (never the whole workspace locally;
`python3 scripts/affected.py --base origin/main` prints what a change affects):

```bash
eval "$(scripts/test-db.sh up)"   # Postgres + PgBouncer, exports DATABASE_URL
cargo fmt --all -- --check
cargo clippy --locked --all-targets -p kn-identity -p kn-identity-admin -p kn-identity-conformance -p asvs-map -- -D warnings
cargo nextest run --locked -p kn-identity -p kn-identity-admin -p kn-identity-conformance -p asvs-map
cargo test --locked --doc -p kn-identity -p kn-identity-admin
cargo deny check
scripts/test-db.sh down
```

The database tests copy one migrated template per Postgres server
(`TestDatabase::provision_from_template`, in `kn-identity`'s `it::migrated` and
`kn-identity-admin`'s `testing::migrated`): the first test migrates, each later one copies in about
60 ms. Copies share the template's app role, so a test must never alter that role. A test of the
migrations themselves uses `TestDatabase::provision`. A test's database (about 28 MB) is dropped with its
last `TestDatabase` handle, so a fixture keeps one; only a panicking test leaves its database.

OpenID conformance (Docker, git, openssl, python3; about 4 minutes; output in `conformance-out/`,
never committed), from the kn-dev root:

```bash
cargo build --locked -p kn-identity-conformance
kn-identity/conformance/run.sh target/debug/kn-identity-conformance conformance-out
```

The NATS tests (`it::provisions_identity_buckets`, `it::nats_kv_*`, `it::sweep_runs_at_start_*`,
`it::sessions::nats_listing_*`, `it::sweeps::reloaded_*`, `it::sweeps::tenant_reactivated_*`,
`it::outbox::bucket_failure_stalls_only_the_identity_relay`)
start their own NATS 2.11 container through `kn_nats::testing::NatsServer` (Docker). CI runs
these crates as the `identity` shard of the root `.github/workflows/ci.yml`, with Postgres. The
root `nightly.yml` runs the whole workspace with the `#[ignore]`d tests
(`it::failure_rate_is_equal`, spec p2/11 → Equal timing; not a required check).
`identity-conformance.yml` runs the OpenID conformance plans nightly and on demand (not a
required check; `.claude/docs/conformance.md`).

## Dependencies

kn-sdk-rust and kn-core are path dependencies of the one kn-dev workspace (root `Cargo.toml`), so
the build links one `kn_service`, `kn_db` and `kn_config`, and a change to either reaches
kn-identity in the same commit. `kn` links this directory's crates the same way.

## Image

The image build holds an exclusive target-cache mount through source-input refresh, Cargo
build and binary copy. All context files except cached target artifacts get fresh mtimes, so
another branch's newer fingerprints cannot select stale local code (kn-dev p2/39).

`Dockerfile` builds the `kn-identity` image (kn-dev spec p1/12, D4): the split binary `kn-identity`
(`serve` by default; `migrate`) as a static musl binary on distroless, plus busybox's `wget` for a
compose healthcheck; it exposes 8080 and the internal 8081. A split install and kn-dev's split and
gate stacks run it; `distribution.yaml` pins it by digest.

- **CI:** the root `ci.yml`'s `Images` job builds it with the kn-dev root as the context and, on a
  push to `main` that changed its inputs, pushes `ghcr.io/kelta-io/kn-identity:<commit sha>`. The
  service has no version or tag of its own: a platform release (`release.yml`, kn-dev spec
  ops/monorepo D8) is one kn-dev commit plus its image digests.
- **No private dependencies:** every input is in the tree or on crates.io, so the build needs no
  SSH key and no token.
- **Locally**, from the kn-dev root:

```bash
docker build -f kn-identity/Dockerfile -t kn-identity .
```

## Phase 2 live operational settings

`identity.password.hash-workers` resizes the shared FIFO hashing pool after each settings
load/change; zero selects half the available CPUs, at least one. Running hashes finish when
the pool shrinks. Sweep read concurrency and failed-message retry delay come from
`identity.sweep.principal-reads-in-flight` and `identity.sweep.retry-delay-ms`.
Internal HTTP calls, including settings loads, use the live timeout. Shutdown drains NATS
within the process deadline. Access-token revocation selection uses the shared bucket margin.

The service-wide body limit uses `edge.request.max-body-bytes` with URL-tenant settings and
returns JSON:API 413 with no-store and Connection: close before OAuth/page dispatch.
Known-tenant HTML pages use only the committed tenant display name as their escaped title;
tenantless pages keep their generic purpose title. Claim links fall back from `platform.ui-base-url`
to `platform.public-base-url`.

Admin environment entry points accept service declarations through `main_with` and
`Config::from_env_with`/`from_vars_with`; `run` continues to consume an already parsed Config.
