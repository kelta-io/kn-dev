# P10.14 — Federated sign-in through one upstream OIDC broker

> **Status:** 🟡 Built, with DB cases still to run (2026-12-16): G1 to G7 are built: core `activate` and
> placement, identity `activatePending`, `acr`, the `sid` session cap, back-channel logout, the example flow,
> the impersonation mint, list, end and sweep, the R52 notice mail, kn-edge admission, `Amr::Impersonation`,
> the read-only refusal, the `impersonation-checks` route, the shell banner and Start dialog, contracts,
> events, settings and tests. The broker-down rules R59 to R65 are unit tests. **Not done:** kn-core's
> `authz_it::federated_users::activate_*` cases are written and compile but did not run where the author
> worked (the oidc discovery job never ran there; the existing `authz_it::oidc_discovery::*` ITs failed the
> same way), so CI is their first run; `activate_runs_under_the_user_lock`,
> `placement_sends_one_more_pointer_and_never_reads_the_tree` and R54's anonymize DB case have no DB test
> yet (the placement and ceiling rules are `core-metadata` unit tests: `placement_rules`,
> `activate_pending_needs_verified_email`). Design records of the last pass: **R52** is sent after the mint's
> commit in its own transaction (`impersonation/notice.rs`; a crash between the commits loses the notice,
> the `started` audit entry is in the mint's), as the delivery intent `Purpose::ImpersonationNotice` (tag 15,
> template `user.impersonation_notice`, migration `0080`, variables `openedAt`, `until`, `mode`), admitted by
> the `active_password_user` fence (decided by `user_type`, so a federated user is told too), the setting
> `identity.impersonation.notify-user` turns it off, and a failure writes `impersonation.notice-failed`
> (`recipient-missing`, `not-deliverable`, `unavailable`); **R62** was fixed in `federation/jwks.rs`: with the
> provider down a known `kid` still verifies and an unknown one is `unavailable`, no longer
> `id-token-invalid`; **the shell's Start flow**: the user-menu action `shell.impersonate` (needs
> `IMPERSONATE_USERS`) opens a dialog (exact email, reason, mode), the token is held in tab memory only and
> answered by `createApiSession`, and the shell boots again in place (`retry`), so the in-memory token
> survives; a `401` drops the impersonation and keeps the person's session. Test names that differ from the
> map: R17 `audit::tests::acr_value_is_never_logged`, R26 `federation::tests::sign_out_does_not_call_the_provider`,
> R59 `oidc::refresh::tests::no_provider_call`, R60/R65 `federation::tests::broker_outage_reasons_are_closed_audit_reasons`,
> R61 `a_failure_keeps_the_last_good_endpoints` (core IT), R62 `federation::jwks::tests::an_unknown_kid_with_the_provider_down_is_unavailable`,
> `KI-it::backchannel` is `it::federation::backchannel::*`, R53 is `it::impersonation::each_cascade_reason_writes_a_marker`.
> Deviations: R3 reuses core's existing `anyStatus`
> lookup (`lookup_any`) instead of a new `statuses` member; the migration numbers are kn-core `0400` and
> kn-identity `0060`/`0070`; `/api/me`'s `meta.impersonation` omits `expiresAt` (no assertion names it;
> the opening tab has it from the `201`); staff attribution rides in `actor.via` of requests, and the
> three lifecycle events name the staff user as actor; read-only rides in the `credential` Amr variant
> and core treats an impersonation write as a delegated write; `impersonation.refused` is written plain,
> not coalesced; cascade endings (R53) are audited by the sweep through `impersonation_ended_audited_at`
> and permission loss is found by the sweep's core re-check each `identity.impersonation.sweep-seconds`,
> not by a principal-event hook; the manager's list and end use `DEVICE_SESSIONS` admission; R56's per-user
> rate admission is the edge's generic one. (Was ⚪ Draft 2026-12-15.) **Security slice**: it changes who may sign in, how a broker's
> claims become a profile and an assignment, how sessions end, and adds a token that acts as
> another user. Craig reviews the spec; the reviewer bot reviews it too. Its code PRs touch
> security paths (all of `kn-identity/` and `kn-edge/`; kn-core `crates/core-authz/`,
> `crates/core-metadata/src/oidc_providers.rs`, `crates/kn-core/src/federation/`; kn-sdk-rust
> `crates/kn-service/src/assertion.rs`) and wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-edge, kn-sdk-rust, kn-shell (one chrome entry),
> kn-dev (acceptance, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta federates per provider and has no impersonation,
> back-channel logout or directory deprovisioning. This spec reads Kelta Next as built at
> `origin/main` `2112f4cbd`: specs p5/05, p5/06, p5/07, p9/02, p9/07, p9/09, p3/14, p1/09b, and
> kn-identity's `federation/`, `connected_apps/registry.rs`, `.claude/docs/` and conformance notes.

"Spec pN/NN" names another slice and its terms are used as defined there. In this spec:

| Term | Meaning |
|---|---|
| broker | One external OpenID Provider that fronts every upstream identity a tenant's people use (an enterprise single sign-on, a directory, a social login). The tenant registers it once, as one tenant-wide `oidc-providers` row (spec p5/06; p9/09 R12 calls a row with no node tenant-wide). kn-identity stays the issuer of every token Kelta Next accepts. |
| directory sync | The broker's own feed of user changes (created, updated, removed) from the directories behind it, sent as signed webhook calls or read by polling its API. |
| impersonation | A short, audited token that lets a staff user act as another user of the same tenant (§2.H). |
| staff | A tenant user whose profile holds the permissions of §2.H. A staff user is an ordinary user of the tenant, not a platform admin (spec p1/06: no tenant confers platform authority). |

## 1. Scope

Inventory rows: new `identity.upstream-broker` (placement, authentication context, lifetime cap,
activation, the broker-down rules), `identity.backchannel-logout`, `identity.impersonation`;
`identity.oidc-federation` and `identity.jit-provisioning` gain notes.

**The job.** A tenant sends every sign-in of every person through one upstream broker. The broker
holds the customers' enterprise single sign-on connections and directory sync, and enforces its own
second factor. The tenant's people are created first (an invitation, an admin, an import) and then
sign in through the broker. The platform stays the issuer: sessions, refresh, revocation, profiles
and assignments are Kelta Next's. Staff also sign in through the broker, and a support person
sometimes needs to see exactly what one user sees.

**The finding.** Most of the job is already built. Spec p5/06 (federation), p5/07 (JIT and reapply),
p5/05 (`acceptAmr`), p9/02 and p9/09 (assignments, per-node providers and methods) and p3/14 (signed
inbound webhooks) cover it. §2.A lists, row by row, what already works and the test that proves it,
so the implementer does not rebuild it. The genuine gaps are seven:

| Gap | What is missing | Rules |
|---|---|---|
| G1 | An invited user (`PENDING_ACTIVATION`) cannot be linked by a broker sign-in: the lookup matches `ACTIVE` users only (spec p5/06 §10, "Unlinked user not `ACTIVE`"). | R1–R4 |
| G2 | A tenant-wide provider can place a user only at the root (spec p9/09 R16: "a tenant-wide provider creates as p5/07 does"). One broker for a whole tree needs the node from the broker's claims. | R5–R12 |
| G3 | The broker's `acr` is not read, and no `acr_values` is sent (spec p5/05 C3; p5/06 start step 5). | R13–R17 |
| G4 | No back-channel logout: spec p1/09b lists "front- and back-channel logout" as "Later", and kn-identity's ASVS map records none for a federated session (`kn-identity/docs/asvs.json`, a `notApplicable` row for upstream logout: a federated session ends only by Kelta's own sign-out, the unlink or the status sweeps). | R18–R27 |
| G5 | No per-provider cap on how long a federated session and its refresh family live. | R28–R30 |
| G6 | Directory deprovisioning works by data (a webhook flow and a users write) but is not specified or tested as one job. | R31–R37 |
| G7 | No impersonation. Delegated tokens (spec p5/01) act through a module, not as a user for staff. | R38–R58 |

Plus **R59–R65**, the rules for a broker that is down, which are mostly existing behavior made
testable as one set.

**Gate suites moved:** none. Black-box cases in `acceptance/auth/tests/upstream-broker.spec.ts`,
`backchannel-logout.spec.ts` and `impersonation.spec.ts` (all `forSlice('p10/14')`), with the Phase
5 test IdP of spec p5/06 as the broker.

## 2. Behavior

### A. What already works (no change; the implementer builds none of this)

| # | Job | Where it is built | Proved by |
|---|---|---|---|
| W1 | **Sign-in at the tenant level, not per node.** An `oidc-providers` row with no `orgNodeId` is tenant-wide; its `oidc` method's node is the root, so it binds every assignment of every user. One issuer per provider; the broker is one issuer. | p5/06 §1; p9/09 R12, R18 | p5/06's `fed › sign-in › a linked user signs in at the test IdP and gets a code`; p9/09 R18's cases |
| W2 | **Link to a pre-created user by verified email, never a duplicate.** `linkRule: verified-email` links an unlinked identity to the existing `ACTIVE` user whose email equals the ID token's `email` (ASCII case-insensitive) when the token says `email_verified: true`, or when the admin set `emailTrust: asserted` for a broker that sends no such claim. JIT never creates a second user beside an existing one and never links an existing user. | p5/06 C11; p5/07 §1 | `fed › linking › verified-email links on the first sign-in`; `› an unverified email never links`; `› emailTrust asserted links an address the IdP did not verify` |
| W3 | **The link is (issuer, `sub`), not the email.** A later email change at the broker does not unlink or re-link. One identity per user per issuer. | p5/06 C10, D5 | `fed › linking › a linked identity stays linked when its email changes at the IdP` |
| W4 | **Claims to profile at sign-in, as data.** `provisioning.profile.rules` (first match), `default`, `attributes` and `require` are on the provider; `reapply: true` runs them at every sign-in of a linked user, with `create: false` valid. | p5/07 §1, R-table | p5/07's `jit` cases (create, reapply, `PROVISIONING_UNMAPPED`) |
| W5 | **Broker second factor accepted.** `auth-methods.mfa.acceptAmr` lets an `oidc` method skip Kelta's enrolment when the verified ID token's `amr` holds a listed second-factor value; the session records `secondFactor: idp` and the ID token Kelta issues carries `amr`. An enrolled user is always challenged. | p5/05 C3, C4, C18 | `it::federation::mfa::accepted_amr_skips_the_enrolment`; `…::an_enrolled_user_is_challenged_whatever_the_amr` |
| W6 | **Fresh authentication reaches the broker.** `prompt=login` and `max_age` of the pending request are forwarded; the ID token's `auth_time` is checked; the session's `auth_time` is the broker's. | p5/06 start step 5, C8, C9 | `KI-it::max_age_and_prompt_login_require_a_fresh_auth_time` |
| W7 | **Kelta's own password and magic-link sign-in off for the tenant.** An `auth-methods` row's `enabled: false`; an `oidc` method may be the only internal method; `profiles` keeps a break-glass method for an admin profile; the lockout guard refuses a state with no usable method. | p5/02 C3; p5/06 C15, C16 | `fed › sign-in › the only internal method may be a ready oidc method`; `› a write that leaves no method for MANAGE_USERS is a lockout` |
| W8 | **A suspended or deactivated user loses every credential.** A users write that moves a user out of `ACTIVE` publishes `kn.inval.principal`; kn-identity revokes the user's grants (`user-inactive`), writes `j.<jti>` markers the edge reads, and the same write revokes the user's PATs. A refresh by that user is `invalid_grant`. Reactivation does not revive older grants (`UserCreatedBefore(statusChangedAt)`). | p1/09b → The revoke procedure; p2/01; kn-identity `.claude/docs/revocation.md`, `sessions.md` | p1/09b's revocation cases (`revocation.spec.ts`) |
| W9 | **An unlink ends the sessions it opened.** `DELETE I/federated-identities/{id}` revokes the sessions whose `federatedIdentity` is that link (`kn-identity/crates/kn-identity/src/federation/api.rs`, `Selector::Session`). | p5/06 C14 | `fed › linking › unlinking ends the sessions the identity opened` |
| W10 | **A signed inbound webhook starts a flow that writes records.** `webhook` trigger, `webhook-secret` credential, Standard Webhooks signature, one run per delivery id, the run acts as the flow's `runAs`. | p3/14 C1–C12 | `webhooks.spec.ts › a signed delivery starts the flow with its body as input` |
| W11 | **Sessions and refresh do not call the broker.** The refresh grant has no federation step (`kn-identity/crates/kn-identity/src/oidc/refresh.rs` names no provider), so a broker outage ends no live session. | p1/09b; p5/06 | to add (R59) |
| W12 | **A grant holder never signs in by federation.** A user with a platform-admin grant signs in with a non-federated method, whatever the link says. State this to the tenant: platform staff who hold grants keep a local method; ordinary staff (tenant users with ordinary profiles) federate. | p5/06 C13 | `fed › linking › a grant holder never signs in by federation` |
| W13 | **Assignment binding by the method.** A tenant-wide method allows every live assignment, a node-bound one only its subtree; the active assignment is picked at sign-in and switched by a refresh with `org_assignment`. | p9/02 R11, R19, R33; p9/09 R18 | p9/02 `switch.spec.ts`; p9/09 `node-identity.spec.ts` |

### B. G1: an invited user links and activates at the first broker sign-in

A person an admin invited exists as `PENDING_ACTIVATION` until they claim the invitation. The
lookup in p5/06 matches `ACTIVE` users only, so a broker sign-in of that person ends `no-account`.
The broker has already proved the mailbox, which is what the claim link proves.

| # | Rule |
|---|---|
| R1 | `oidc-providers` gains `activatePending` (boolean, default `false`, an access attribute: spec p2/31 R21, so a plan shows its change as an access step). It needs `linkRule: verified-email` (`400 OIDC_PROVIDER_ACTIVATE_NEEDS_VERIFIED_EMAIL` at `/data/attributes/activatePending`): a confirm-by-password link cannot prove an account that has no password. |
| R2 | With `activatePending: true`, an unlinked identity whose verified email (p5/06 C11's proof, `emailTrust` included) equals the email of exactly one `PENDING_ACTIVATION` user is linked to it and the user is made `ACTIVE`, in the callback's one `TenantTx` under the user's `UserLock`. Exceptions, each refused as p5/06 refuses: a grant holder (`grant-holder`); a signup user, a `PORTAL` self-signup waiting on its link-code (`signupPendingUntil` set, spec p5/11), which only that link-code activates (`no-account`); a user whose type or profile the method does not offer (`method-not-offered`); a second match (`no-account`, nothing written). |
| R3 | Core does the activation: `POST /internal/tenants/{tenantId}/federated-users` (spec p5/07) gains `mode: activate` with `userId`, evaluated under the same checks as `create` steps 1–3, then writes `status: ACTIVE` through the pipeline as `PlatformWriter::FEDERATION` (which gains `status` on update), source `FEDERATION`. It sets `emailVerifiedAt` when null (spec p5/03). Open claim links of the user are revoked by the users write's existing principal event (spec p2/17). Refusals map to p5/07's reasons. The lookup kn-identity uses gains a `statuses` member (`ACTIVE` by default); kn-identity asks for `PENDING_ACTIVATION` only when the provider has `activatePending`. |
| R4 | Audit (spec p2/11): `federated-user.activated` (provider, user; never the email or subject) in the write's transaction, `sign-in.succeeded` with `provisioned: activated`, `federated-identity.linked` with `via: verified-email`. Without `activatePending` the sign-in is `no-account`, unchanged. |

### C. G2: place broker users in the tree from the broker's claims

p9/09 builds this only for a node-bound provider: its JIT creates one assignment at the email
domain's node (R16), its reapply writes the assignment at that node (R17). A tenant-wide provider
keeps p5/07's behavior, which writes the root assignment: `users.profileId` is the root assignment
(spec p9/02 R3), so a reapply by a tenant-wide broker would give every customer user a root
assignment. One broker for a whole tree needs the node from a claim, by data.

| # | Rule |
|---|---|
| R5 | `oidc-provider-provisioning` (spec p5/07, as p9/09 R14 extends it) gains the optional member `placement`: `{"by": "root" \| "emailDomain" \| "claim", "claim": "<claim pointer>"}`. Absent or `{"by": "root"}` is p5/07's behavior. `claim` is required with `by: claim` (an RFC 6901 pointer into the ID token, p5/07's claim pointer, ≤ 255 characters) and refused otherwise. `placement` is refused on a node-bound provider (`400 notApplicable` at `/data/attributes/provisioning/placement`): its placement is p9/09 R15–R17. |
| R6 | **The node.** `by: emailDomain`: the node of the user's `ACTIVE` `org-node-email-domains` row (spec p9/09 R1, R15), none when the domain is missing or lapsed. `by: claim`: the one node of the tenant whose `externalKey` equals the claim's string value (spec p9/01 C12: unique in the tenant), none when the claim is absent, not a string, or no node has that key. No node: `409 PROVISIONING_NODE_UNRESOLVED` (reason `provisioning-not-allowed`, detail `code`, spec p5/07's refusal table). The root, a suspended node and a node of another tenant never resolve: `409 PROVISIONING_NODE_UNRESOLVED`. The broker cannot place anyone at the root. |
| R7 | **The ceiling is required.** With `by` other than `root`, `provisioning.ceiling` is required and judged exactly as p9/09 R14 judges it (`400 OIDC_PROVIDER_CEILING_REQUIRED`, `400 OIDC_PROVIDER_PROFILE_ABOVE_CEILING`, `meta.reason` as there). Every create and reapply judges again (p9/09 R16, R17). A broker that is compromised or misconfigured places people only below the ceiling profile, never above it. |
| R8 | **Create** by a placed provider behaves as p9/09 R16 with the resolved node in place of the email domain's: the user is created with no root assignment (`profileId` null) and one `ACTIVE` assignment at the node with the profile the rules give; no mapped profile creates the user `PENDING_ACTIVATION` with no assignment; `409 PROVISIONING_CEILING` writes nothing. `federated-user.provisioned` carries `orgNode` and `assignment`. |
| R9 | **Reapply** behaves as p9/09 R17 with the resolved node: it writes the profile of the user's assignment at that node (judged against the ceiling) and never writes the root assignment or one at another node, and never creates, removes, suspends or resumes one. When the user has no assignment at the node the profile is left alone (`changed` lacks `profile`). The mapped `users` attributes are written only when every live assignment of the user lies at or below the resolved node. A user pre-created with their assignment (the common case: `create: false`, `reapply: true`) keeps it; the broker only keeps the profile and names current. |
| R10 | **Which assignment the session binds** is unchanged (spec p9/02 R11): the one used last, else the only one, else the picker. Placement writes the assignment; it does not pick it. A person who works for two customers holds two assignments, and the claim names the one the broker is signing in for; a reapply touches only that one. |
| R11 | The sign-in data (`sign-in-data.v1.x`, spec p5/07) carries `placement`; core resolves the node (kn-identity sends the claim value for the one pointer, as it sends `claims` for the other pointers: `claims` gains the pointer; at most 71 pointers). kn-identity never sees the tree. |
| R12 | The internal route's answer for a placed provider carries `orgNode` and `assignment` (ids) so kn-identity can bind the grant to the assignment that was just written without a second read. |

### D. G3: the broker's authentication context

p5/05 C3 left `acr` unread because its values are not registered, so a rule could not name them
portably. A tenant that fronts everything through one broker names that broker's own values, so a
per-tenant list is portable enough.

| # | Rule |
|---|---|
| R13 | `auth-method-mfa.v1` gains `acceptAcr`: 1–8 unique strings of 1–255 characters, sorted on write, compared byte for byte. Valid on the rule of an `oidc` method only (`400` on a `password` method, as `acceptAmr` is refused there: p5/05 C3). A rule may hold `acceptAmr`, `acceptAcr` or both. |
| R14 | After an `oidc` method, a user who is **not enrolled** and whom the rule requires needs no enrolment when the verified ID token's `amr` holds an `acceptAmr` value **or** its `acr` is a string equal to an `acceptAcr` value. The session records `secondFactor: idp` and `idpAcr` (the string, ≤ 255). The ID token Kelta issues gains `mfa` in `amr` (p5/05 C18's rule for `idp`) and no `acr` of the broker's: Kelta's own `acr` stays what `acr_values` asks (kn-identity `oidc/authorize.rs`, `acr_is_asked_by_acr_values_only`). An enrolled user is always challenged (p5/05 finding 1, unchanged: a tenant that runs all MFA at the broker enrols no Kelta factor, and an admin resets a stray one with `DELETE I/mfa-factors/{id}`). |
| R15 | `oidc-providers` gains `acrValues`: 0–5 unique strings of 1–255 characters, default `[]`. When non-empty, every start sends them space-joined as `acr_values` (OIDC Core 3.1.2.1: a voluntary request). It is a constant of the provider: nothing of the pending request's own `acr_values` reaches the broker (p5/06 C8 keeps "nothing else of the pending request"). |
| R16 | **Step-up.** A federated session satisfies a node's MFA requirement (spec p9/09 R27) when its `secondFactor` is `idp` (to confirm in `mfa/rule.rs` that the node rule reads the session's recorded factor and not only a Kelta factor; if it does not, this rule makes it). A re-authorization for a stricter node starts the broker again with R15's `acr_values` and `max_age` as p5/06 start step 5 sends `max_age`. If the broker's answer matches neither list, p5/05 C4 step 2 applies as it does today: Kelta enrols a factor. |
| R17 | Audit: `sign-in.succeeded` gains `idpAcrMatched` (boolean, never the value). The `acr` value is not logged or shown. |

### E. G4: back-channel logout

OpenID Connect Back-Channel Logout 1.0: when a person ends their broker session (or the directory
removes them), the broker posts a signed `logout_token` to the relying party, which ends its own
session for that person. kn-identity is that relying party.

| # | Rule |
|---|---|
| R18 | `oidc-providers` gains `backchannelLogout` (boolean, default `false`, an access attribute), the computed attribute `backchannelLogoutUri` (`I/federation/backchannel-logout/<name>`, like `redirectUri`, spec p5/06), and the system-maintained `backchannelLogoutSupported` and `backchannelLogoutSessionSupported` (from the discovery document's members of those names, written by `PlatformWriter::OIDC_DISCOVERY`). Enabling it on a broker whose discovery says unsupported is allowed; the edit view shows the discovered value. |
| R19 | **The endpoint** is `POST I/federation/backchannel-logout/<provider name>`, form `logout_token`, public (the existing route `identity.tenant` covers it; no edge change), no cookie read, no CORS, body cap `identity.federation.backchannel.max-bytes` (integer 512–65536, platform, default 8192). Pre-authentication admission applies (spec p2/11 permit). `Cache-Control: no-store`. |
| R20 | **The checks**, in order, as p5/06's ID token checks and OIDC Back-Channel Logout §2.6: the provider is ready, enabled by a method, and has `backchannelLogout: true`; `alg` in the provider's `idTokenSigningAlgs`, never `none` or `HS*`, no `crit`; signature under the provider's JWKS (the same cache); `iss` equals the provider's `issuer`; `aud` is the client id; `iat` a number within `clock-skew-seconds` of now and not older than `identity.federation.backchannel.max-age-seconds` (integer 30–3600, platform, default 120); `exp`, when present, not past; `events` is an object with the member `http://schemas.openid.net/event/backchannel-logout` holding an object; **`nonce` absent**; `jti` a string of 1–255 characters taken once (`KN_IDENTITY_CHALLENGES` key `bl.<sha256(jti)>`, TTL twice the max age; a replay is a failure); `sub` or `sid`, at least one, each a string of ≤ 255 characters. |
| R21 | **Every failure answers `400`** with `{"error": "invalid_request"}` and no other detail (no oracle for which check failed or whether a user exists), after the failure floor `identity.sign-in.min-failure-ms`. A KV or database failure is `503`. Success is `200`, an empty body. A token naming no known identity or session is a success (nothing is revealed, nothing changes). |
| R22 | **Effect.** The identity is the link of (`issuer`, `sub`) when `sub` is present. With `sid`, kn-identity ends only the sessions of that link whose `idpSid` equals it; with `sub` only, every session of that link; with `sid` only, every session whose `idpSid` equals it at that provider. A session value gains the optional `idpSid` (the ID token's `sid`, ≤ 255 characters; absent when the broker sends none). "End" is the revoke procedure by `Session(public_sid)` (the selector `unlink` uses, W9) with the new reason `idp-logout`, under the user's lock, with the markers the edge reads. Refresh families of those sessions end with them. The user, the link, other sessions of the user and sessions opened by another method are untouched. |
| R23 | A link whose provider is deleted is not reachable by this endpoint (the endpoint names a provider). A grant holder's link is found like any other; ending its sessions is allowed. |
| R24 | Audit (spec p2/11): one security entry `federation.backchannel-logout` per accepted token (provider, the user when one was found, `sessions` ended, `sidPresent`), coalesced per (provider, user) over the existing audit window; never the token, `jti`, `sub` or `sid`. A refused token is a `sign-in.failed`-style entry with reason `backchannel-logout-invalid` coalesced per (tenant, provider). Metric `kn_identity_federation_backchannel_total{outcome}` (`ended`, `none`, a refusal reason), no tenant label. |
| R25 | The CSP, `form-action` and the provider's `redirectUri` rules are unchanged. The admin registers `backchannelLogoutUri` at the broker; the edit view shows it with `redirectUri`. |
| R26 | Front-channel logout and an RP-initiated logout **to** the broker are not built (§4). Kelta's own sign-out ends Kelta's session only, as spec p5/06 decided. |
| R27 | A token received for a provider whose sessions have `idpSid` unset (the broker sent no `sid` at sign-in) and with `sid` only ends nothing. |

### F. G5: a cap on how long a federated session lives

Kelta's session and refresh lifetimes are tenant-wide (`identity.session.max-age-seconds`,
`identity.refresh.max-age-seconds` 90 days, kn-identity `sessions.md`, `refresh.md`). A tenant that
wants the broker (and so the directory) to be re-asked more often than that has no knob.

| # | Rule |
|---|---|
| R28 | `oidc-providers` gains `sessionMaxAgeSeconds`: null (default) or an integer 300–31536000. Null changes nothing. |
| R29 | A session opened through the provider ends at most `sessionMaxAgeSeconds` after it was opened: its absolute `expiresAt` is the earlier of the tenant's value and that (kn-identity `sessions.md`: "Absolute: `expiresAt` = sign-in + max-age"). A refresh family opened through it ends at the earlier of `identity.refresh.max-age-seconds` and the cap, measured from the family's first issue: `grant.refresh_expires_at` is stored when the family starts (kn-identity `refresh.md` → Lifetimes), so the cap is stored there too; a refresh past it is `invalid_grant`, as past the existing family limit. As every lifetime there, a changed cap applies to families and sessions started after the change. |
| R30 | The cap never extends a limit (the earlier wins) and is not an access token lifetime (access tokens stay `accessTokenTtlSeconds`). An unlink, a deleted provider or a lowered cap does not shorten a live family; to end live ones now an admin unlinks (W9), deprovisions (G6) or the broker sends a back-channel logout (G4). |

### G. G6: directory deprovisioning, specified and tested as one job

No new service is built. The job is configuration of what exists (W8, W10), with one worked
example in the protocol package and a test of the whole chain.

| # | Rule |
|---|---|
| R31 | **The recipe.** A `flows` item with a `webhook` trigger (spec p3/14 C1: a `webhook-secret` credential bound to the flow, a `runAs` user whose profile holds `MANAGE_USERS`) receives the broker's directory event, queries `users` by the event's email (`record.query`, equality, spec p3/06), and sets `status` to `INACTIVE` (`record.update`). A removed-then-recreated person is a new `PENDING_ACTIVATION` user or a reactivation by an admin. kn-protocol ships it as an example item (`examples/flows/directory-deprovision.json`) with a README section: it is documentation and a test fixture, not seeded into any tenant (rule 1). |
| R32 | **The effect is W8's, end to end.** After the flow's write commits: the user's live grants and PATs are revoked, the edge refuses their access tokens by marker, their refresh is `invalid_grant`, the realtime socket ends (spec p2/02), delegated grants where they are the actor end (spec p5/01 C16), and impersonation tokens of or by the user end (R53). The test of §6 measures the bound from the webhook's acceptance to the edge's `401`. |
| R33 | **A poll variant** is a scheduled flow (spec p3/01 scheduled trigger) that reads the broker's directory API through an `api-operation` with a vault credential (spec p6/10, p3/05; the destination in `net.egress.allowed-hosts`) and applies the same two steps for each removed person. It is idempotent (setting `INACTIVE` on an `INACTIVE` user is a no-op, spec p2/30: no version for no change). |
| R34 | **Reactivation.** `status: ACTIVE` again re-admits the user at the next broker sign-in, by the existing link; no grant, session or token revoked before the change revives (W8). |
| R35 | **A sign-in racing a deprovision loses.** The callback re-reads the user's status under the user lock before a session is written (p5/06 callback, link resolution): a deprovision that committed first ends the sign-in as `user-not-active`. |
| R36 | **What is not promised.** The directory event names a person by email. Kelta Next matches by the user's current email; a person whose email changed at the broker after the link, and in Kelta not, is not found by the recipe, and R28's cap or the backchannel logout of R18 ends the session instead (§5 Q7). |
| R37 | **The broker's signature scheme.** p3/14 verifies Standard Webhooks only. A broker that signs differently needs an inbound verification scheme, which spec p10/16 (vendor connectors) owns; this spec depends on it only for such a broker and builds none. |

### H. G7: staff impersonation

A support person needs to see and sometimes reproduce what one user sees, without that user's
credentials, with a record of who did what, for a limited time. Spec p5/01's delegated token is
the closest existing mechanism (a module acts through `act`), but it is not available to people
and is not a user acting as a user. Impersonation reuses its parts: the `act` claim, the `via`
attribution on records and audit (p5/01 C17, C18), the revoke cascade (C16), and the
"every rule written `amr != Oidc` binds it" fence (C12).

**Scope: one tenant.** Impersonation is within a tenant and bounded by the staff user's reach in
the org tree. A platform admin's work across tenants stays on the platform routes (spec p1/06) and
is not impersonation.

| # | Rule |
|---|---|
| R38 | **Permissions and settings.** Two system permissions (catalog entries, `setupGrade: true`, `dataActions` empty, held by no seeded profile): `IMPERSONATE_USERS` (open a read-only impersonation) and `IMPERSONATE_USERS_WRITE` (also open a read-write one). Settings (kn-identity, `identity.impersonation.*`, each `guard: true` so a PAT or an impersonation cannot change it, spec p2/31 R49): `enabled` (boolean, platform and tenant scope, **default `false`**), `max-ttl-seconds` (integer 60–3600, default 900), `max-auth-age-seconds` (integer 30–3600, default 300), `allowed-modes` (array of `read-only`, `read-write`, default `["read-only"]`), `notify-user` (boolean, default `true`, §5 Q1), `max-concurrent-per-actor` (integer 1–5, default 1). A setting is a tenant's choice (rule 1): nothing here is a constant. |
| R39 | **The request.** `POST I/impersonations` (JSON:API 1.1, type `impersonations`, on the issuer base like `federated-identities`; kn-protocol `openapi/identity/impersonations.yaml`). Attributes: `reason` (required, 10–500 characters, plain text), `mode` (`read-only` or `read-write`, default `read-only`), `ttlSeconds` (optional integer, 60 to the setting). Relationships: `user` (required, the target), `assignment` (optional: the target's assignment to bind, else the target's most recently used live one). The caller is a signed-in **user session**: a user code-flow access token with `amr` `oidc` (never a PAT, an app, a delegated or an impersonation token: `403 FORBIDDEN`), from a first-party client, whose `auth_time` is within `max-auth-age-seconds` (else `403 REAUTHENTICATION_REQUIRED`, the shell re-authenticates, spec p5/05 C13). `201` answers the resource with `meta.token` (the access token, shown once, `Cache-Control: no-store`) and `expiresAt`. |
| R40 | **The decision is core's.** kn-identity calls core's `POST /internal/tenants/{tenantId}/impersonation-checks` (kn-protocol `openapi/internal/impersonation-checks.yaml`, `KN_INTERNAL_TOKEN`, `identity.core-call.timeout-ms`) with the actor id, the actor's binding (`nid`, `aid` of the request's credential), the target id, the optional assignment and the mode. In one `TenantTx` core answers allow with the target's binding, or refuses: (1) the setting `enabled` (`409 IMPERSONATION_DISABLED`); (2) the actor is `ACTIVE`, `INTERNAL`, holds the permission at the bound assignment (`IMPERSONATE_USERS`, and `IMPERSONATE_USERS_WRITE` for `read-write`: `403 IMPERSONATION_NOT_PERMITTED`); (3) the mode is in `allowed-modes` (`400 IMPERSONATION_MODE_NOT_ALLOWED`); (4) the target is `ACTIVE`, of type `INTERNAL` or `PORTAL`, not the actor, not a `SERVICE` user, not a grant holder, not a holder of either impersonation permission (no chains, `403 IMPERSONATION_TARGET_INVALID`), and has a live assignment at a node **within the actor's reach** (spec p9/03: the actor's binding node and its subtree); a target outside reach is `404`, as any record outside reach is; (5) the target's profile at the bound assignment is within the **actor's ceiling**: spec p9/07 R6 with the actor's profile as the granting profile and the target's as the granted one (`403 PROFILE_NOT_ASSIGNABLE`, `meta.reason` as there), so staff cannot act as a user who holds more than they could grant. Anything else, core answers `404`. |
| R41 | **The token.** kn-identity mints an `at+jwt` (RS256, the tenant's keys): `sub` the target; `act` `{"sub": <actor id>}` only; `auth_method` `impersonation`; `client_id` the platform client `kn-impersonation` (seeded, public, `apiAccess`, no refresh, no cookie, no consent); `nid`/`aid` the target's binding; `profile_id`, `profile_name`, `user_type` the target's; `scope` `[]`; the claim `mode`; `exp` the earlier of now plus `ttlSeconds` and the actor's own **grant's** limit (never past the actor's session: R53); a fresh `jti`. **No refresh token and no extension**: when it ends, the actor asks again (R39 re-checks everything). |
| R42 | **A grant row.** The impersonation is one `identity.grant` with `actor_user_id` the actor (the column spec p5/01 C16 added) and `source_grant_id` the actor's grant, a `reason` text and `mode`; it is listed by the actor's `GET I/impersonations` (own, live) and by `GET I/impersonations?filter[user]=<id>` for a caller who holds `MANAGE_USERS` with reach over that user. It appears in the target's `I/device-sessions`? **No**: it is not the target's device session (R51). |
| R43 | **One live impersonation per actor** by default (`max-concurrent-per-actor`): opening another ends the oldest (reason `superseded`). |
| R44 | **Ending.** `DELETE I/impersonations/{id}` by the actor, or by a caller with `MANAGE_USERS` and reach over the target, revokes the grant (reason `impersonation-ended`) with its marker; `204`. It ends by itself at `exp` (audit `impersonation.ended`, reason `expired`, written by kn-identity's sweep within `identity.impersonation.sweep-seconds`, platform, default 60; the token is dead at `exp` whether or not the entry exists). |
| R45 | **The edge admits it** (amends spec p5/01 C14). For `auth_method` `impersonation`: `act` has only `sub`, a UUID different from `sub`; `mode` is `read-only` or `read-write`; the principal of `sub` is `INTERNAL` or `PORTAL` and `ACTIVE`; the principal of `act.sub` is `ACTIVE` and `INTERNAL`; `iat` is not before either principal's `statusChangedAt`; else `401`. The assertion is signed with the new `Amr::Impersonation` (kn-sdk-rust `kn_service::assertion`, with `act` as for `delegated`, and the claim `ro`: true for `read-only`). An older assertion parser refuses the unknown `amr`, which fails closed (spec p5/08 C17's rollout: the SDK release first, then every consumer, then the edge, then kn-identity). |
| R46 | **Read-only is enforced twice.** The edge answers `403 IMPERSONATION_READ_ONLY` to every method but `GET`, `HEAD` and `OPTIONS` on a `read-only` token, and core's write pipeline refuses any write whose `Actor` is an impersonation with `ro`, whatever the route (a flow, a module call, a record write): `403 IMPERSONATION_READ_ONLY`. To confirm while implementing: whether any `GET` route writes (it must not, JSON:API); the tagged exceptions, if any, are a closed list in `openapi/` (`x-kn-impersonation: safe`). |
| R47 | **What an impersonation can never do**, whatever the target holds (every rule written `amr != Oidc` already binds it, spec p5/01 C12, p5/08 C17): mint a PAT, a claim link, an invitation, a password reset or change, an MFA reset, a connected-app secret or consent; open a `session-only` route; approve a config plan; change a `guard` setting; read the userinfo endpoint; open the realtime socket; open another impersonation; call a module route that acts for the caller (`actsFor`, spec p5/01) or create a delegated token. Each refusal is `403 IMPERSONATION_FORBIDDEN_ACTION` with the route's own code in `meta.reason` where one exists. |
| R48 | **Attribution.** The request is decided as the **target** (their profile and grants at the bound assignment, owner scope, shares) minus R46 and R47: impersonation adds no permission. A write is the target's (`createdBy`, `updatedBy`, default `ownerId` the target, as p5/01 C17) with `changedVia` the **actor** and `changeSource` `API`; `record-version` serves the relationship `changedVia` (p5/01 C17's, extended: the `via` on `Actor::User` carries a kind, `module` or `staff`). A record event's `RecordChanged` carries `via` with the kind. A flow run started by an impersonation records `actorVia` and runs as the target, two-sided as p5/01 C21 (the actor's own grants do not widen it). |
| R49 | **Audit** (spec p2/11), never coalesced: `impersonation.started` (security, category `session`; actor the staff user, target the user; details `reason`, `mode`, `assignment`, `expiresAt`, `ttlSeconds`), `impersonation.ended` (`reason`: `expired`, `ended`, `superseded`, `actor-ended`, `actor-inactive`, `target-inactive`, `actor-session-ended`, `permission-lost`), `impersonation.refused` (reason code; coalesced per actor per minute). `audit-event.v1`'s `actor.via` gains the kind: `{type: "staff", userId: <actor>}` on every event caused by a request with `amr` `impersonation`. The edge's request log and `access.denied` record `amr` and the actor id. No entry holds a token or its `jti`. |
| R50 | **`/api/me`** (spec p9/02 R27; kn-protocol `principal.v1`) gains `meta.impersonation` for an impersonation token: `{by: {id, displayName}, mode, expiresAt}`, absent otherwise. A seeded chrome entry (`shell.impersonation-banner`, a `ui-routes`/chrome record in core's package, data, spec p2/41) shows a persistent banner "Acting as {user}, for {minutes} min, by {actor}" and an end action that calls R44; the shell holds the token in memory of the tab it was opened in and never writes it to storage (kn-shell `src/auth/`). |
| R51 | The target's `I/device-sessions`, `I/app-consents` and sign-in history do not list the impersonation, and it does not bump the target's `lastSignInAt`. The target is told by the audit trail and, when `notify-user` is true, by a mail (R52). |
| R52 | **Notice.** With `notify-user: true`, kn-identity sends the target one message through delivery intents (spec p2/17, kn-notify): "A member of this organization's staff opened a support session as you on {date}. They could {view only \| view and change} your data until {time}." Never the reason or the actor's name unless the tenant's template says so (templates are data, `message-templates`). A delivery failure does not block the impersonation (it is audited `impersonation.notice-failed`). The channel for a non-email notice is spec p10/13's. |
| R53 | **Revocation cascade.** An impersonation grant ends, with a `j.<jti>` marker, when: the actor's source grant ends (sign-out, `user-inactive`, `password-change` of the actor, `assignment-removed` or `assignment-suspended` of the bound assignment, `node-suspended`); the actor's status leaves `ACTIVE`; the target's status leaves `ACTIVE`, their bound assignment is removed or suspended, or their node is suspended; the actor loses either permission (a profile change on the actor's bound assignment: kn-identity's principal-event rule re-checks live impersonation grants against core's `impersonation-checks`, reason `permission-lost`; to confirm that the existing rule fires on a profile change, as spec p9/02 R31 says a profile change revokes nothing: this rule adds the one revocation); the setting `enabled` is turned off (every live one ends, reason `disabled`); or the actor ends it (R44). All under the actor's user lock where the actor's grant is touched, and the target's where the target's is. |
| R54 | **Account deletion and anonymization** of either user ends their impersonation grants (reasons `user-anonymized`, p9/12 R50's path). |
| R55 | **Tenant isolation.** The impersonation token is the tenant's: the issuer, `iss`/`aud` and `tenant_id` are the URL tenant's; another tenant's user is `404`; the check and the grant are in the tenant's `TenantTx`. No platform-wide or cross-tenant impersonation exists. |
| R56 | Rate: `POST I/impersonations` is a command under the post-authentication per-user admission (spec p2/18), and `identity.impersonation.max-concurrent-per-actor` bounds live ones. `GET I/impersonations` lists at most 100. |
| R57 | **A pending user is not impersonated.** A user who has not been activated (`PENDING_ACTIVATION`) is refused by R40 (4) (`403 IMPERSONATION_TARGET_INVALID`): support reproduces a first-sign-in problem with the user's own invitation, or with a test user. |
| R58 | **Metrics.** `kn_identity_impersonations_total{outcome}` (`opened`, `ended`, a refusal code) and `kn_edge_impersonation_refused_total{reason}` (`read-only`, `actor-inactive`, `target-inactive`, `malformed`); no label carries a tenant, a user or an actor. |

### I. When the broker is down

| # | Rule |
|---|---|
| R59 | **Live sessions and refresh keep working** while the broker is unreachable or has no service: no session, refresh, revocation or token path calls the broker (W11). `kn_identity_refresh_total{outcome}` shows no `provider` failure. |
| R60 | **A new broker sign-in fails closed and visibly.** The start redirects to the broker; the broker's own error is what the person sees there. If the callback cannot reach the token endpoint or the JWKS, the sign-in page renders `#federation-failed` and writes `sign-in.failed` with reason `idp-token-refused` or `provider-unavailable` (spec p5/06 §10, "Network failures"), after the failure floor. No partial session is written. |
| R61 | **Discovery failure never makes a ready provider unready** (spec p5/06 C4: the last good endpoints are kept). A broker whose discovery fails after being ready stays offered. |
| R62 | **An unknown signing key** with the broker down is `provider-unavailable`: the JWKS cache serves a known `kid` for `jwks-max-age-seconds` and refetches an unknown one at most once per `jwks-min-refetch-seconds` (spec p5/06). It is never skipped. |
| R63 | **Break-glass** is data: a `password` method whose `profiles` names the admin profile(s), kept `enabled` (spec p5/06 C15; the lockout guard counts it as usable only while some `ACTIVE` `MANAGE_USERS` holder holds the profile). With the broker down, an admin of that profile signs in with the password; every other user cannot sign in until the broker returns. The setup page for `auth-methods` warns when the last method for admins is the broker (spec p5/06). |
| R64 | **Back-channel logout and deprovisioning while the broker is down** are not received; sessions end at R29's cap, the tenant's limits, or an admin's users write. The provider's `sessionMaxAgeSeconds` is the tenant's bound on this window (§5 Q3). |
| R65 | The broker being unreachable is visible: `kn_identity_federated_sign_ins_total{outcome}` (spec p5/06 §1) and the audit reasons above are the alert sources; a provider's discovery status is on the row (`discoveryStatus`, `discoveryError`). No new health table. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `oidc-providers` gains `activatePending`, `acrValues`, `backchannelLogout`, `sessionMaxAgeSeconds`; the computed `backchannelLogoutUri`; the system-maintained `backchannelLogoutSupported` and `backchannelLogoutSessionSupported`. The first four are access attributes. | yes | G1, G3, G4, G5: the broker's behavior is data on its row (rule 1). |
| C2 | `provisioning.placement`; `claims` may carry one more pointer; the federated-users route's `mode: activate` and its `orgNode`/`assignment` answer. | yes | G1, G2. |
| C3 | `auth-method-mfa.v1` gains `acceptAcr`. | yes | G3. |
| C4 | The session value gains `idpSid`; the grant carries its provider's cap source (R30). | no | G4, G5. |
| C5 | A new revoke reason `idp-logout`, and impersonation reasons (R49, R53). | yes (audit) | One reason per path (kn-identity `revocation.md`). |
| C6 | **Impersonation:** the `impersonations` resource, the permissions `IMPERSONATE_USERS` and `IMPERSONATE_USERS_WRITE`, the platform client `kn-impersonation`, the `impersonation` authentication method and `Amr::Impersonation` with the claim `ro`, the `IMPERSONATION_*` error codes, `meta.impersonation` on `/api/me`, and `via` with a kind on actors and audit. | yes | G7. |
| C7 | `identity.impersonation.*` settings, all `guard: true`; default `enabled: false`. | yes | A tenant opts in; no deploy needed to turn it off. |
| C8 | `identity.federation.backchannel.*` settings (R19, R20). | no | Rule 1. |
| C9 | The example flow `directory-deprovision` in kn-protocol (R31), as documentation and a test fixture. | no | G6 is configuration, not code. |

## 4. Not ported

Nothing: no reference exists. Not built here, on purpose:

| What | Why |
|---|---|
| SAML, and a SCIM server in Kelta Next | The broker speaks OIDC to Kelta and keeps SAML and SCIM on its side. A SCIM server stays the `later` row of spec p6 (README Q2); R31 and R33 cover directory events without it. |
| Front-channel logout, RP-initiated logout to the broker | R26. Back-channel is the reliable one. |
| Cross-tenant impersonation | Platform admins' routes (spec p1/06); R55. |
| Impersonating a platform admin, a service user, another staff user, or a pending user | R40 (4), R57. |
| Several brokers per tenant with different roles | One tenant-wide provider is this job; spec p5/06 already serves several providers, each with its own method. |
| Matching a directory event by anything but the user's email | §5 Q7. |

## 5. Open questions

For Craig. Each has my recommendation.

1. **Tell the impersonated user?** (R52.) *Recommend a setting, default `true`, one message per
   impersonation, without the reason or the actor's name.* A tenant that does not want customers
   mailed turns it off; the audit trail is the same either way.
2. **Read-only by default, write as a second permission?** (R38.) *Recommend yes.* Most support work
   is looking. `IMPERSONATE_USERS_WRITE` is a separate grant and `allowed-modes` lets a tenant
   forbid write altogether.
3. **A default for `sessionMaxAgeSeconds`.** (G5.) *Recommend null (no cap)*: a tenant chooses. A
   tenant that wants the directory re-asked daily sets 86400, and the broker's back-channel logout
   covers the rest.
4. **Where staff live.** (§2.H.) *Recommend: staff are users of the same tenant as the customers
   they support, bounded by org-tree reach.* A provider that runs its staff in a separate tenant
   would need cross-tenant impersonation, which stays a platform-admin path and is not designed here.
5. **Forward the request's `acr_values`, or a constant per provider?** (R15.) *Recommend the
   constant.* Mapping Kelta's request vocabulary to a broker's would be a second per-provider table
   for no tenant that has asked.
6. **Activate an invited user from a broker sign-in?** (G1.) *Recommend yes, behind the explicit
   `activatePending` flag and `verified-email` only.* The broker has proved the mailbox, which is what
   the invitation's claim link proves. Without the flag nothing changes.
7. **Match directory events by a stable identifier.** (R36.) *Recommend defer.* Email matching works
   for the common case; a `users.externalId` is a generic field a tenant can add as data
   (spec p2/05) and a flow can match on, so no platform code is needed until a tenant asks.

## 6. Test map

`ub` = `acceptance/auth/tests/upstream-broker.spec.ts`, `bcl` = `backchannel-logout.spec.ts`, `imp` =
`impersonation.spec.ts` (all `forSlice('p10/14')`). KI-it = kn-identity integration tests with the
local HTTPS test IdP of spec p5/06; KC-it = kn-core DB tests.

| Rule | Test | Where |
|---|---|---|
| W1–W13 | the existing cases named in §2.A (listed, not rewritten); `ub › the broker as one tenant-wide provider signs in a pre-created user at their assignment` runs W1, W2, W4, W5, W7 once as a chain | black-box |
| R1, R2, R4 | `ub › an invited user is linked and activated by the first broker sign-in`; `› activatePending off leaves no-account`; `› a signup user is not activated by the broker`; `› two pending users with one email activate nobody`; `› a grant holder is refused`; `KI-it::activate_runs_under_the_user_lock` | black-box; kn-identity |
| R1 | `kn_core::authz_it::oidc_providers::activate_pending_needs_verified_email` | kn-core |
| R3 | `KC-it::federated_users::activate_writes_status_and_verified_at`, `::activate_revokes_open_claim_links`, `::activate_refuses_a_user_that_is_not_pending` | kn-core |
| R5, R7 | `kn_core::authz_it::oidc_providers::placement_needs_a_ceiling`, `::placement_refused_on_a_node_bound_provider`, `::a_rule_above_the_ceiling_is_refused` | kn-core |
| R6, R8 | `ub › a claim places a created user at the node with that externalKey`; `› an unknown or absent claim is refused`; `› the root and a suspended node never resolve`; `› the email-domain placement uses an ACTIVE domain`; `KC-it::federated_users::placement_resolves_by_external_key` | black-box; kn-core |
| R9, R10, R12 | `ub › reapply writes the profile at the claim's node only`; `› a user's other assignments are untouched`; `› a pre-created user keeps their assignment`; `› attributes are written only when every assignment is below the node` | black-box |
| R11 | `KI-it::placement_sends_one_more_pointer_and_never_reads_the_tree` | kn-identity |
| R13, R14 | kn-protocol `auth_method_mfa_refuses_acceptacr_on_a_password_method`; `KI-it::mfa::accepted_acr_skips_the_enrolment`; `…::an_enrolled_user_is_challenged_whatever_the_acr`; `…::acr_must_equal_byte_for_byte` | kn-protocol; kn-identity |
| R15 | `KI-it::federation::the_start_sends_acr_values_from_the_provider_only`; `ub › the pending request's acr_values is never forwarded` | kn-identity; black-box |
| R16 | `ub › an idp second factor satisfies a node that requires MFA`; `KI-it::mfa::node_rule_reads_the_recorded_factor` | black-box; kn-identity |
| R17 | `kn_identity::audit::tests::acr_value_is_never_logged` | kn-identity |
| R18, R25 | `kn_core::authz_it::oidc_providers::backchannel_fields_and_uri`; `ub › backchannelLogoutUri is computed and discovery fills the supported flags` | kn-core; black-box |
| R19, R20, R21 | `bcl › a valid logout token with sid ends only that session`; `› sub only ends every session of the link`; `› each check fails with the same 400` (one case per check: `alg`, signature, `iss`, `aud`, `iat` old and future, `exp`, `events`, `nonce` present, `jti` replay, neither `sub` nor `sid`, an oversized body); `› a token for another provider or tenant is 400`; `KI-it::backchannel::cases_cover_every_check` | black-box; kn-identity |
| R22, R27 | `bcl › other sessions and other methods of the user survive`; `› the refresh family of the ended session is invalid_grant`; `› a sid-only token with no idpSid ends nothing`; `› an unknown subject answers 200 and changes nothing` | black-box |
| R23, R24 | `bcl › the audit entry holds no token, sub, sid or jti`; `kn_identity::audit::tests::backchannel_entries_hold_no_secret` | black-box; kn-identity |
| R26 | `kn_identity::federation::tests::sign_out_does_not_call_the_provider` | kn-identity |
| R28, R29, R30 | `ub › a provider's cap ends the session and the refresh family early`; `› a lowered cap applies to families started after it`; `› null changes nothing`; `› the cap never extends a limit`; `KI-it::refresh::federated_cap_is_the_earlier_limit` | black-box; kn-identity |
| R31, R32, R34, R35 | `ub › a signed directory webhook deprovisions a user and every credential stops`; `› the bound from acceptance to the edge's 401`; `› reactivation re-admits by the link and revives nothing`; `› a sign-in racing a deprovision is refused`; the example item validates against `flows.v1` in kn-protocol's `scripts/examples.test.mjs` | black-box; kn-protocol |
| R33 | `ub › a scheduled poll applies the same deprovisioning idempotently` | black-box |
| R36, R37 | docs only (§8); `ub › a webhook with a bad signature starts nothing` | black-box |
| R38 | `imp › the settings default to off and are guarded`; kn-protocol `setting-definitions` lint; `core_authz::tests::impersonation_permissions_are_setup_grade` | black-box; kn-core |
| R39, R41 | `imp › a staff user opens a read-only impersonation and gets a token with act`; `› the token has no refresh token`; `› a PAT, an app token, a delegated token and a stale session are refused`; `› REAUTHENTICATION_REQUIRED after max-auth-age` | black-box |
| R40 | `imp › a target outside the actor's reach is 404`; `› a target above the actor's ceiling is refused`; `› no impersonation of a grant holder, a service user, oneself, a staff user or a pending user`; `› another tenant's user is 404`; `KC-it::impersonation_checks::each_refusal_in_order` | black-box; kn-core |
| R42, R43, R44 | `imp › the actor lists their own and a manager lists a user's`; `› a second one ends the first`; `› ending it kills the token at the edge`; `› it ends at exp`; `KI-it::impersonation::sweep_writes_ended_once` | black-box; kn-identity |
| R45 | `kn_edge_core::auth::tests::impersonation_claims_are_checked`; `kn_service::assertion::tests::impersonation_needs_act_and_ro`; `…::an_older_parser_refuses_the_unknown_amr` | kn-edge; kn-sdk-rust |
| R46 | `imp › a read-only token cannot write through the edge`; `› nor through a flow or a module call`; `KC-it::impersonation::pipeline_refuses_a_read_only_actor`; kn-protocol lint `x-kn-impersonation_safe_list_is_closed` | black-box; kn-core |
| R47 | `imp › an impersonation cannot mint credentials, open the socket, reach userinfo, approve a plan or change a guard setting` (one case per route class) | black-box |
| R48 | `imp › writes are the target's with changedVia the actor`; `› record events and flow runs carry via with the kind`; `› no permission is added` | black-box |
| R49 | `imp › started, ended and refused are audited with actor via and no token`; `kn_identity::audit::tests::impersonation_entries_hold_no_token` | black-box; kn-identity |
| R50 | `imp › /api/me carries meta.impersonation`; kn-shell `src/chrome/ImpersonationBanner.test.tsx › shows the target and the end action`, `› the token is never written to storage` | black-box; web unit |
| R51, R52 | `imp › the target's device sessions do not list it`; `› the notice mail is sent once and its failure does not block`; kn-notify template case | black-box |
| R53, R54 | `imp › the cascade: actor sign-out, actor or target suspended, assignment removed or suspended, permission lost, setting turned off, anonymization`; `KI-it::impersonation::each_cascade_reason_writes_a_marker` | black-box; kn-identity |
| R55, R56, R58 | `imp › isolation across tenants`; `› the post is admitted per user`; `› the list is capped` | black-box |
| R59, R60, R61, R62 | `ub › a broker outage leaves live sessions and refresh working`; `› a new sign-in fails closed and is audited`; `› a failed discovery keeps a ready provider ready`; `› an unknown kid with the broker down is provider-unavailable`; `kn_identity::oidc::refresh::tests::no_provider_call` | black-box; kn-identity |
| R63, R64, R65 | `ub › with the broker blocked by egress policy only the break-glass profile signs in with a password`; `› the guard refuses a state with no usable admin method` | black-box |
| C1–C9 | the `errors.yaml` and event-type checks, `kn-protocol` schema tests (`oidc-providers.v1`, `auth-method-mfa.v1`, `oidc-provider-provisioning.v1`, `principal.v1`), `core_authz::compiler::tests::bundle_is_unchanged` (snapshot) | kn-protocol, kn-core |

Every rule in §2 and every change in §3 has a
test above before the slice is built. kn-identity's `docs/asvs.json` rows for V51 and the logout
rule gain the new cases.

## 7. Contracts touched

kn-protocol (first, rule 9): `packages/core/collections/oidc-providers.json` and the generated
`schemas/config/types/oidc-providers.v1` (the members of C1); `schemas/identity/oidc-provider-provisioning.v1`
(`placement`); `schemas/identity/auth-method-mfa.v1` (`acceptAcr`, minor version);
`schemas/internal/sign-in-data.v1.x` (the provider members, `placement`); `openapi/internal/federated-users.yaml`
and `schemas/internal/federated-user.v1` (`mode: activate`, `orgNode`, `assignment`, one more claim
pointer); `openapi/identity/oidc.yaml` (the back-channel route, a non-JSON:API standard route);
`openapi/identity/impersonations.yaml` and `schemas/identity/impersonation.v1` (new);
`openapi/internal/impersonation-checks.yaml` (new); `schemas/core/principal.v1` (`meta.impersonation`);
`schemas/audit` (`actor.via.type`), `schemas/events/event-types.v1.yaml` (`federated-user.activated`,
`federation.backchannel-logout`, `impersonation.started`, `impersonation.ended`,
`impersonation.refused`, `impersonation.notice-failed`, `sign-in.failed` reasons
`backchannel-logout-invalid`); `errors.yaml` (`OIDC_PROVIDER_ACTIVATE_NEEDS_VERIFIED_EMAIL`,
`PROVISIONING_NODE_UNRESOLVED`, `IMPERSONATION_DISABLED`, `IMPERSONATION_NOT_PERMITTED`,
`IMPERSONATION_MODE_NOT_ALLOWED`, `IMPERSONATION_TARGET_INVALID`, `IMPERSONATION_READ_ONLY`,
`IMPERSONATION_FORBIDDEN_ACTION`); `modules/kn-identity/package/` (settings `identity.impersonation.*`,
`identity.federation.backchannel.*`, the client `kn-impersonation`, `ui-messages`, a message template
for R52); core's `metadata/system/records/permissions.json` (the two permissions); `examples/flows/directory-deprovision.json`;
the generated types (`pnpm generate`).

kn-core: `core-metadata` (`oidc_providers.rs`, the pipeline's `Actor` with a `via` kind and the
read-only refusal), `core-authz` (the impersonation check, the permissions, the `via` kind),
`crates/kn-core/src/federation/` (activate, placement), a migration for the `oidc_provider` members.
kn-identity: `federation/` (back-channel, `acr`, activation, the cap), `oidc/` (the
`impersonation` grant, `kn-impersonation`), `store/revoke.rs` (the new reasons), settings. kn-edge:
`impersonation` admission and the read-only method rule. kn-sdk-rust: `kn-service` `Amr`, `ro`,
`act`'s kind. kn-shell: one chrome entry and the in-memory token (`src/auth/`, a listed security
file). kn-dev: acceptance suites, the Phase 5 test overlays unchanged (the same test IdP).

## 8. Docs to update

kn-identity `CLAUDE.md` and `.claude/docs/federation.md` (back-channel, the cap, `acr`),
`revocation.md` (reasons), `sessions.md` (`idpSid`), a new `impersonation.md`; `docs/asvs.json`.
kn-core `docs/config-types.md` (`oidc-providers`, `auth-methods` mfa), `docs/authorization.md`
(the impersonation check), `docs/system-collections.md` (the permissions). kn-edge `docs/` (the
admission). A runbook section for the tenant: "One broker for the whole tenant" (the provider's
settings, break-glass, directory events, R36's limit) in `.claude/docs/`. Specs: p5/05, p5/06, p5/07,
p9/09 (pointers and the amended rules), p5/01 (the `via` kind), `specs/p10/README.md` (the lead).
`inventory/features.yaml` (three new rows, two notes). This status line. A **security PR**: it
changes all of kn-identity and kn-edge and the paths above, so it waits for Craig's review.
