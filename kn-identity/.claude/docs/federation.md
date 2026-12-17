# OIDC federation (kn-identity side)

Spec: [`specs/p5/06-oidc-federation.md`](../../../specs/p5/06-oidc-federation.md). kn-identity is
the relying party of a tenant's OpenID Provider; core owns the `oidc-providers` rows, discovery
and the client secret (vault capability `identity.oidc-client`). Code: `src/federation/`.

## The flow

| Step | Route | Module |
|---|---|---|
| Start | `POST I/federation/start` (form `auth_request`, `authorize_url`, `method`), or `idp_hint=<method>` on authorize | `flow::start`, `flow::hinted`, `flow::begin` |
| Callback | `GET I/federation/callback/<provider name>?code\|error, state, iss` | `flow::callback` |
| Confirmation | `POST I/federation/confirm` (form `link_request`, `password`) | `flow::confirm` |

Each runs as a detached attempt (`audit::attempt::detach`), like the password post: every refusal
waits for `identity.sign-in.min-failure-ms` plus jitter and writes `sign-in.failed` through its
coalescing window (`outcome::settle_federation`).

**Start.** The pending request must be this browser's (session-cookie binding). The method must
be an enabled `oidc` row with a ready provider in the sign-in data (`SignInData::oidc_method`).
kn-identity writes `f.<sha256(state)>` (`FedState`: method, provider, issuer, client id, the
pending request's id, `sha256(federation cookie)`, nonce, PKCE verifier, `fresh_auth_after`) to
`KN_IDENTITY_PENDING` with TTL `min(pending left, identity.federation.state-ttl-seconds)`, sets the
federation cookie and answers `303` to the authorization endpoint with `response_type=code`,
`client_id`, `redirect_uri` (`I/federation/callback/<provider>`), `scope`, `state`, `nonce`,
`code_challenge` (S256), and `prompt=login` / `max_age` when the pending request asked. Nothing of
the pending request (its state, nonce, challenge, client) reaches the IdP.

**The federation cookie** (`federation::set_cookie`): the session cookie's name plus `-fed`
(`__Host-<name>-<tenant id>-fed` on https), `Path=/`, no `Domain`, `HttpOnly`, `SameSite=Lax`
always (the callback is a top-level navigation from the IdP's site), `Max-Age` the state's TTL.
One start per browser and tenant: a second start replaces the cookie, so the first state no
longer matches.

**Callback**, in order (spec → Callback):

1. `state` read from KV (`federation-state-invalid` when absent).
2. Tenant, provider path segment and cookie binding must match; a mismatch does not spend the state.
3. The state is taken (single use; a race loses with `Conflict`).
4. RFC 9207: `iss` must equal the state's issuer; missing when the provider supports it is
   `idp-mix-up`.
5. `error` from the IdP: `idp-error` with the RFC 6749 code (else `other`). `error_description`
   is never read.
6. The method is still offered with the same provider, issuer and client id (`method-not-offered`).
7. The client secret: core's capability read, no transaction open (rule 8).
8. The token request (`token::exchange`) through kn-egress (`Client::outbound`: the `net.egress.*`
   policy, `identity.federation.token-timeout-ms`, `identity.federation.max-response-bytes`, no
   redirect). Basic (RFC 6749 §2.3.1, form-encoded parts) or `client_secret_post`. Only `id_token`
   and `token_type` are read; the IdP's access and refresh tokens are discarded unread.
9. The ID token checks (`idtoken`): `alg` (listed, never `none` or `HS*`, no `crit`), `signature`
   (JWKS cache, below), `iss`, `aud` (the client alone), `azp`, `exp`, `iat` (within
   `max-id-token-age-seconds`, skew `clock-skew-seconds`), `nonce` (constant time), `auth_time`
   (integer; at or after `fresh_auth_after` when the start asked for fresh authentication), `sub`
   (1–255 ASCII). The first failed check is `id-token-invalid` with `check`.
10. Link resolution (`link::resolve`), reads only.
11. The offer check on the resolved user (`link::admit_user`): `ACTIVE`, no platform-admin grant
    (`grant-holder`), the method offered to the user's type and profile.

**Success** (`flow::sign_in` → `complete`): one `TenantTx` under the user's `UserLock` re-reads the
link (an unlink that committed first wins: `no-account`), writes the link (new) or stamps it
(`lastSignInAt`, `provider` rewritten), stages `federated-identity.linked` and `sign-in.succeeded`
(`method` `federation`, `authMethod`, `provider`), creates the session
(`Session::federated`: `authMethod`, `federatedIdentity`, the IdP's `auth_time` capped at now, no
`acr`), takes the pending request and commits. Then 09a's end of a sign-in (`finish_sign_in`) and
the federation cookie is cleared.

## JWKS cache

`jwks::Cache`, one per process, keyed by (tenant, `jwksUri`). Keys: RSA ≥ 2048 bits and EC P-256,
`use` `sig` or absent. A set is kept `identity.federation.jwks-max-age-seconds`; an unknown `kid`
refetches at most once per `jwks-min-refetch-seconds`; a failed fetch keeps the old set. An
unreachable JWKS with no usable set is `provider-unavailable`.

## Links (C10–C14)

`identity.federated_identity` (migration `0008`, RLS like `password_credential`): unique
(tenant, issuer, subject) and (tenant, issuer, user). SQL in `store/sql/federation.rs`.

- A linked identity signs in by its link alone.
- An unlinked one needs an email: `email_verified` true, or the provider's `emailTrust`
  `asserted`. Otherwise `email-unverified`.
- The email must match the user's, ASCII case-insensitively. A lookup that folds more is no match
  (`no-account`).
- Link rule `verified-email` links at once. `confirm-password` shows the confirmation page. `never`
  is `link-not-allowed`.
- One link per user per issuer: `already-linked`.
- A grant holder never signs in by federation (C13), even by a link made before the grant.
- The subject is the IdP's identifier for the person. It is read only to find or write a link.
  It is never logged, audited or served.

**Confirmation** (C12). The link request `l.<sha256(id)>` holds the verified identity, the user and
the pending request. It also holds the cookie binding and lives `link-confirm-ttl-seconds`.

- The callback keeps the federation cookie for it.
- The post takes the request (single use) and checks the binding.
- It runs the password path of 09a/p5/02 exactly (`check_password` with `SignInHow.federation`):
  the same dummy hashes, the failure count, the lockout and the floor.
- A wrong password renders a new request until the account locks. A right one links
  (`linked_via` `confirm-password`) in the `Proven` transaction.

**Routes** (`federation::api`, JSON:API, type `federated-identities`):

- `GET I/federated-identities?filter[user]=` and `DELETE I/federated-identities/{id}`.
- The caller signs in with a session or a PAT (`Credential::UserAssertion`). Another user's
  identities need core's `FEDERATED_IDENTITY` admission for the credential's binding (kn-dev spec
  p9/07 R24, R25: at the root `MANAGE_USERS` or a platform admin, below it an owned user only).
  A refused list is empty (`200`); a refused unlink, or an unknown id, is `404`.
- A grant holder's link is removed only by the holder or a platform admin (`403`).
- An unlink runs under the user's lock. It ends the sessions whose `federatedIdentity` is the row:
  `Reason::IdentityUnlinked`, purge plus the edge's markers. It writes
  `federated-identity.unlinked`.

**Anonymization**: kn-identity's user rule (`sweeps::apply_user_rule`) deletes an `ANONYMIZED`
user's links in the transaction that ends their access.

## Just-in-time provisioning (kn-dev spec p5/07)

The provider's `provisioning` arrives in the sign-in data (v1.2, `core_client::provisioning::
Provisioning`). kn-identity reads only `create`, `reapply` and the claim pointers the rules name;
core evaluates the rules from its own row. The call is `POST /internal/tenants/{tenantId}/
federated-users` (`core_client::provisioning::provision`: `KN_INTERNAL_TOKEN`, the live core
timeout, a 64 KiB answer cap). Its body holds the SHA-256 of `sub` (never `sub`) and the value of
each named pointer, and nothing else (`Provisioning::claims`). No transaction or lock is held
across it. `federation/provision.rs` holds the call, the refusal map and the `jit` link.

- **Create**: where the lookup finds no `ACTIVE` user and `create` is true, `mode: create` with
  the verified email (`Resolved::Provisioned`). On `created` or `existing`, `provision::link`
  writes the link in its own `TenantTx` under the user's lock: it re-reads (`issuer`, `sub`),
  inserts `linked_via` `jit` (migration `0010`) and stages `federated-identity.linked` `via: jit`,
  whatever the user's status. Another user's link, or another link of the issuer, is
  `already-linked`. Then `admit_user`, and the session in a second `TenantTx` by
  `Plan::Existing` (an unlink in between wins). `existing` is core's receipt: a link write lost
  after a create is written at the next callback.
- **Reapply** (`link::reapply_and_offer`): on `Resolved::Linked` and on the `verified-email` link
  (`Resolved::Link`, p5/07 D4: every user of the provider) with `reapply` true, after `check_user`
  (`ACTIVE`, no grant) and before the offer check, `mode: reapply` with the user. The offer check
  uses the answered profile. A `confirm-password` link and its confirmation post never reapply.
- **Pending**: a `PENDING_ACTIVATION` user (`check_user`, on every path) is `pending-activation`:
  the sign-in page with `#federation-pending` (`SignInForm.federation_pending`), status `200`,
  after the failure floor, no session.
- **Refusals** (`provision::refusal`): core's code to the reason; `code` and, for
  `PROVISIONING_CONDITION`, `claim` go into `sign-in.failed` (`Extra.code`, `Extra.claim`). An
  unknown code is `provisioning-refused` without `code`. Unavailable or a timeout is the `503`
  page.
- `sign-in.succeeded` carries `provisioned` `created` or `updated` (`events::federated_sign_in_succeeded`).

## Pages

- The sign-in page renders each ready `oidc` method as a form posting to `I/federation/start`
  (`#method-<name>`, button `method-<name>-submit`).
- A refused callback re-renders the page with `#federation-failed` naming the method; a
  `pending-activation` one with `#federation-pending`.
- The CSP's `form-action` adds each oidc authorization endpoint's origin.
- The confirmation page is `templates/federation-confirm.html`. It shows the user's masked email
  and has one password field.

## The MFA step (kn-dev spec p5/05)

A federated sign-in goes through the MFA step like a password one (`.claude/docs/mfa.md`):

- An `oidc` method's `mfa.acceptAmr` lists the second-factor `amr` values the IdP may report
  (`otp`, `hwk`, `mfa`, …; never a single-factor value such as `pwd`). When the ID token's `amr`
  holds one, a user without a factor needs no enrolment; the ID token gets the IdP's values and
  `mfa`.
- An enrolled user is always challenged, whatever the IdP's `amr`.
- When the step is due, the ticket holds the federated identity and its link (`Federated`). A
  pending link (`verified-email` or `confirm-password`) is written only at the completion.
- The completion re-reads an existing link: an identity unlinked meanwhile restarts the sign-in.

## Node-bound providers (kn-dev spec p9/09)

A method and its provider may be bound to one org node (`orgNodeId`; `None` is tenant-wide).
Sign-in data v1.6 lists each method's `orgNodeId` and, on a node-bound provider, `emailDomains`:
the `ACTIVE` email domains of the node's subtree (core computes them; kn-identity reads no
domain table). The callback adds three refusals, each on `sign-in.failed` with no email, domain
or claim value:

- **`email-domain-not-verified` (R15, `link::domain_rule`).** A node-bound method signs in only
  an email whose domain (`discover::domain_of`, the part after the last `@`, ASCII case-folded)
  is in `emailDomains`. An unlinked identity is judged on the ID token's verified email right
  after the `email_verified` check, before the lookup, so a JIT create, a `verified-email` link
  and the `confirm-password` page are all refused before anything is written (the refusal names
  no user). A linked identity is judged on the user's current email. The confirm post re-checks
  with the request's email, and the MFA completion of a federated ticket re-checks it too (a miss
  restarts the sign-in, `Stop::Changed`). Core's create maps `PROVISIONING_DOMAIN_NOT_VERIFIED` to
  this reason; `PROVISIONING_CEILING` is `provisioning-refused` with its code.
- **`method-not-allowed` (R18, `link::method_check`).** The method must allow one of the user's
  live assignments: its node is the assignment's node or an ancestor (`assignments::allowed`),
  and the node's `allowedMethods` names it. Its node half (`link::node_check`) runs before the
  reapply, so a person no node allows is refused before any write; the whole check runs after
  it, on the re-read assignments (p5/07 C8: the reapply may map the profile the method is
  offered to, and creates no assignment). A user with no live assignment is judged by user type only, then gets
  02 R13's `access_denied` at the pick. `not-offered` stays the reason when no assignment's profile
  is offered the method.
- **`link-node-mismatch` (R35, `link::link_node`).** A link records its provider's node
  (`federated_identity.org_node_id`, migration `0023`) and is used only by a method at that same
  node (strict `Option` equality): a provider re-created elsewhere for the same issuer adopts
  none of its links. `link::write` and `provision::link` re-check an existing link's node under
  the user lock.

A grant holder (`platform_admin`) is refused `grant-holder` by every method, node-bound included
(R19, `check_user`).

**Home-realm discovery (R20–R23, `federation::discover`).** The sign-in page's discovery node is
the custom host's node, else the node a picker's "Sign in another way" link named, else the
root; the `kn_org_node` hint brands the page but never chooses its methods
(`pages::discovery_node`). Core answers the node's path (`discoveryPath`) and the page lists the
tenant-wide methods plus the node-bound ones at the discovery node or an ancestor
(`SignInData::page_methods`); any enabled method can still be started by name. When the tenant
has a discoverable domain (`homeRealmForm`) the page shows `form#home-realm`, posting `email` to
`POST I/federation/discover`, bound to the browser as the start is. Only the domain reaches core
(`homeRealmDomain`); core answers the method of an `ACTIVE` domain at or below the discovery
node (`homeRealm`), and kn-identity starts it only when its sign-in data names it enabled and
ready (`SignInData::oidc_method`). Every miss (no `@`, over 320 characters, an unknown, pending
or lapsed domain, no method, outside the node, a broken method) is the same `200` page with
`#username` filled and `#home-realm-none`. An authorization with `login_hint` and no `idp_hint`
whose domain discovers a method starts it without the page (R22); `idp_hint` wins, a session
signs in without discovery, and `prompt=none` never redirects to a provider.

## Metrics

| Metric | Labels |
|---|---|
| `kn_identity_federated_sign_ins_total` | `outcome`: `succeeded`, `provisioned` (created or reapplied), or a reason (`pending-activation` among them) |
| `kn_identity_federated_identities_linked_total` | `via`: `verified-email`, `confirm-password` or `jit` |
| `kn_identity_federated_identities_unlinked_total` | `reason`: `self`, `admin` or `anonymized` |

## Tests

`it::federation` drives every case against a local HTTPS test IdP: kn-egress's test-only
`localhost` certificate, ES256 keys made per test, and a token endpoint that checks PKCE. The
harness's federation client trusts that CA (`testing::test_idp_roots`). Each stack lists
`localhost:<port>` in `net.egress.allowed-hosts`.

`it::provisioning` (kn-dev spec p5/07) reuses that harness with a core stand-in for the
federated-users route (`StubCore::answer_provisioning`, `provision_requests`): the receipt, the
claims sent, and the reapply before the offer check.

`it::federation::node` (kn-dev spec p9/09 R15, R18, R19, R32, R33, R35) and
`it::federation::discover` (R21–R23) bind the harness's method to a node
(`StubCore::put_email_domain`, `add_node`).

`it::federation::mfa` holds the federated MFA cases (`acceptAmr`, the challenge, the link at
completion, an unlink meanwhile).

## Upstream broker additions (kn-dev spec p10/14)

- **activatePending (R2-R4).** On the `verified-email` link path, `link::activate_pending` asks core
  `mode: activate` for a `PENDING_ACTIVATION` user when the provider has `activatePending`; the
  sign-in then records `provisioned: activated`. A grant holder is never activated.
- **acr.** The provider's `acrValues` join the authorization request's `acr_values`. An ID token's
  `acr` equal (byte for byte) to a node rule's `mfa.acceptAcr` counts like `acceptAmr`
  (`mfa::rule::Idp`); `sign-in.succeeded` then carries `idpAcrMatched: true`. Nothing logs `acr`.
- **Session cap.** `Upstream{acr, sid, cap_seconds}` rides the callback and the MFA ticket;
  `Session::with_provider` records `idp_sid` and caps `expires_at` at `touched_at + sessionMaxAgeSeconds`;
  the code and the refresh family carry `refresh_cap_seconds`.
- **Back-channel logout (R18-R27).** `federation/backchannel.rs`: `POST /{slug}/federation/backchannel-logout/{provider}`.
  `idtoken::check_logout` checks the token; the `jti` is taken once in KV (`bl.<sha256(jti)>`,
  twice `identity.federation.backchannel.max-age-seconds`). A named session ends by
  `Selector::Session` with reason `idp-logout` (migration `0060`), under the user lock. Every failure
  is `400 {"error":"invalid_request"}`; a storage failure is `503`. Audit `federation.backchannel-logout`
  (counts only) and `sign-in.failed` reason `backchannel-logout-invalid`; metric
  `kn_identity_federation_backchannel_total{outcome}`.
- **Not built yet:** impersonation (spec p10/14 R38-R58).

## One broker for the whole tenant (kn-dev spec p10/14)

Runbook. A tenant that signs in through one upstream OpenID Provider (a broker in front of
its directories) sets this up once, as metadata, and every customer node shares it:

1. Create the provider tenant-wide (no `orgNodeId`), with `linkRule: verified-email`,
   `activatePending: true` to let an invited user's first sign-in activate them, and a
   `provisioning.placement` (`claim` by a pointer, or `emailDomain`) with a `ceiling` profile.
   Placement is refused on a node-bound provider and a rule above the ceiling is refused.
2. Turn `backchannelLogout` on and register the computed `backchannelLogoutUri`
   (`I/federation/backchannel-logout/<provider>`) at the broker. The endpoint ends only the
   sessions the token names (`sid`, or `sub` for all of the link) with the reason `idp-logout`;
   every refusal is one `400` and the audit entry holds no token, subject, `sid` or `jti`.
3. `acr`: an `oidc` method's MFA rule may hold `acceptAcr` (1 to 8 strings, compared byte for
   byte, alone or with `acceptAmr`); the sign-in audits only the boolean `idpAcrMatched`, and the
   `acr` value is never logged (`audit::tests::acr_value_is_never_logged`).
4. **Broker down** (R59 to R65): sign-out never calls the broker; a refresh makes no provider call;
   a failed JWKS fetch keeps the last good keys, a known `kid` still verifies and an unknown
   `kid` answers `unavailable` (never `id-token-invalid`); a provider outage is the audit reason
   `provider-unavailable` or `idp-token-refused`. Back-channel logout and deprovisioning are not
   received meanwhile (R64): sessions end at the cap, the tenant's limits or an admin's write, and
   the provider's `sessionMaxAgeSeconds` bounds the window.
5. Directory deprovisioning is the broker's back-channel logout plus the directory's
   deactivation reaching core; see `revocation.md`.
