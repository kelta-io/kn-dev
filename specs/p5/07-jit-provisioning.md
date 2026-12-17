# P5.07 — JIT provisioning (security)

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-17: "approve everything and continue on the plan";
> drafted 2026-11-17). ✅ Built (2026-11-18; [#651](https://github.com/kelta-io/kn-dev/pull/651); §10
> records the build's departures). **Security slice**: the reviewer bot reviews this spec on its PR, and §9
> answers each finding. Its code PRs touch security paths (all of `kn-identity/`; kn-core's
> `crates/core-metadata/src/oidc_providers.rs` and `oidc_providers/`, `crates/kn-core/src/federation.rs`
> and `federation/`, `crates/core-authz/src/internal/sign_in.rs`, and the new internal route
> `crates/kn-core/src/federation/provision.rs`, which is under `federation/` and so already listed)
> and wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-dev (monorepo directories) ·
> **Extractor session:** p5/07 extraction, 2026-11-17 · **Implementer session:** p5/07 build, 2026-11-17
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc.
> **Extended by** [p9/09](../p9/09-customer-identity.md): R14, R16, R17: a node-bound provider provisions at the email domain's node under `provisioning.ceiling`; its `emailDomains` is refused, its verified domains are the list.

Reference prefixes: A = `kelta-auth/src/main/java/io/kelta/auth`, W =
`kelta-worker/src/main/java/io/kelta/worker`, M = `kelta-worker/src/main/resources/db`. Kelta Next
prefixes: KI = `kn-identity/crates/kn-identity/src`, I = a tenant issuer (`<issuer base>/<slug>`).
This spec extends [spec p5/06](06-oidc-federation.md) (OIDC federation) and changes nothing it does
not name.

## 1. Scope

Inventory row: `identity.jit-provisioning`.

A tenant that federates with its own IdP no longer has to create every user by hand. A verified
first federated sign-in that matches no Kelta user creates one: its email from the ID token, its
names and its profile from the ID token's claims, by rules the tenant admin writes as data on the
provider. The user is created `ACTIVE` or `PENDING_ACTIVATION`, as the provider says. When the
provider asks for it, the same rules run again at each sign-in, so a change of groups at the IdP
changes the user's profile in Kelta. The slice adds:

- the member `provisioning` of `oidc-providers` (schema `oidc-provider-provisioning.v1`): create on
  or off, the created status, the allowed email domains, required claim conditions, ordered profile
  rules with a default, the attribute claims, and `reapply`;
- core's internal route `POST /internal/tenants/{tenantId}/federated-users`, which evaluates the
  rules against its own provider row and writes the user through the pipeline in one `TenantTx`
  (kn-protocol `openapi/internal/federated-users.yaml`);
- in kn-identity's callback (spec p5/06 → Callback step 10): creation where p5/06 answers
  `no-account`, the `jit` link, the reapply on a linked sign-in, and the pending-activation notice;
- sign-in data `v1.2` (each `oidc` method's provider carries its `provisioning`).

A sign-in that finds a user by link or by email takes p5/06's path unchanged: JIT never creates a
second user beside an existing one, and never links an existing user. The slice moves no gate
suite. Its cases are in `acceptance/auth/` (README → Definition of done), with Keycloak as the
external IdP (spec p5/06 → The test IdP).

### Terms

| Term | Meaning |
|---|---|
| provisioning | A provider's `provisioning` value; null means the provider provisions nothing (p5/06's behavior). |
| claim pointer | An RFC 6901 JSON Pointer into the verified ID token's payload, such as `/groups` or `/realm_access/roles`. |
| claim value | The value a pointer selects, when it is a string of 1–1024 characters or an array of 1–500 such strings (other elements of an array are ignored); anything else, or a missing member, is *absent*. |
| create | Making a new user for a verified identity that matches no user (C3). |
| reapply | Running the profile and attribute rules again on the linked user at a sign-in (C8). |
| receipt | Core's record that an identity created a user (`federated_user_receipt`), which makes create idempotent (C6). |
| grant holder | As in spec p5/06: a user with an effective platform-admin grant. |

### The `provisioning` member of `oidc-providers`

`provisioning` is a `JSON` field of `oidc-providers` with schema `oidc-provider-provisioning.v1`,
nullable, default null, and an **access attribute** (`x-kn-access`): creating, changing or clearing
it makes a plan step an access step, which a PAT applies only under
`config.apply.destructive-by-pat` (spec p2/31 R49). It is in the config tree and the generated
editor (the `JSON` field's schema-driven block, spec p2/19).

```json
{
  "create": true,
  "status": "ACTIVE",
  "emailDomains": ["example.com"],
  "require": [{"claim": "/hd", "oneOf": ["example.com"]}],
  "profile": {
    "rules": [
      {"claim": "/groups", "oneOf": ["kelta-admins"], "profile": "System Administrator"},
      {"claim": "/groups", "oneOf": ["kelta-sales", "kelta-support"], "profile": "Standard User"}
    ],
    "default": "Minimum Access"
  },
  "attributes": {"firstName": "/given_name", "lastName": "/family_name"},
  "reapply": true
}
```

| Member | Rules |
|---|---|
| `create` | required boolean. Whether a verified first sign-in that matches no user creates one. |
| `status` | `ACTIVE` or `PENDING_ACTIVATION`, default `ACTIVE`: the status of a created user. |
| `emailDomains` | 1–50 unique ASCII lower-case DNS names (`^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$`), sorted on write. **Required when `create` is true** (`400` `OIDC_PROVIDER_PROVISIONING_DOMAINS` at `/data/attributes/provisioning/emailDomains`). A created user's email domain must equal one exactly; there is no wildcard and no subdomain match. |
| `require` | 0–10 conditions `{claim, oneOf}`: `claim` a claim pointer (≤ 255 characters), `oneOf` 1–100 unique strings of 1–1024 characters. Every condition must hold, at create and at reapply. A condition holds when the claim value is one of `oneOf`, or, for an array, holds one of them. An absent claim fails it. |
| `profile.rules` | 0–50 rules `{claim, oneOf, profile}`, in order: the first rule whose condition holds names the profile. `profile` is a profile's `name`: `x-kn-ref {type: profiles, by: key, onDelete: restrict}`, so a profile a rule names cannot be deleted (`409` `IN_USE`, `meta.dependants`). |
| `profile.default` | required, a profile `name` (the same reference) or null: the profile when no rule holds. |
| `attributes` | optional object, default `{"firstName": "/given_name", "lastName": "/family_name"}`. Keys from the closed set `firstName`, `lastName`, `locale`, `timezone` (the `users` fields an IdP standardly asserts: OIDC Core 5.1's `given_name`, `family_name`, `locale`, `zoneinfo`); each value a claim pointer. `{}` maps nothing. |
| `reapply` | required boolean. Whether the profile and attribute rules run again at each sign-in of a user linked through this provider (C8). |

- **Profiles a rule may name** (hook `oidc-provider-rules`, the field's checks): not a service
  profile, not a delegation profile, not the guest profile (spec p4/02 C15, p5/01 C6, p2/25): `400`
  `OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE` at the rule's pointer. Every other profile is one a
  `MANAGE_USERS` admin may give a user by hand today, which is the authority the provider's
  `writePermission` already requires (spec p5/06 C2), so no other author limit applies.
- **`create: false` with `reapply: true`** is valid: users are made by hand or by invite, and the IdP
  keeps their profile and names current.
- **Nothing else maps.** The email is always the ID token's verified `email` (p5/06 C11's proof),
  never a mapped claim, and neither create nor reapply changes a user's `email`, `username`,
  `userType`, `managerId` or `status` after creation.

### Sign-in data (extends p5/06)

`GET /internal/identity/sign-in/{tenantId}`, schema `sign-in-data.v1.1` → `v1.2` (an added member):
each `oidc` method's `oidc` object gains `provisioning`, the provider's value or null. kn-identity
reads it per step, as p5/06 reads the rest, and takes from it only which call to make and which
pointers to send; core evaluates the rules (C4).

### The internal route (core)

`POST /internal/tenants/{tenantId}/federated-users` (`KN_INTERNAL_TOKEN`, checked before the body is
read; kn-protocol `openapi/internal/federated-users.yaml`, schema
`schemas/internal/federated-user.v1.schema.json`; body cap
`federation.provisioning.max-request-bytes`, `413` past it):

```json
{"mode": "create", "provider": "acme", "issuer": "https://login.example.com/acme",
 "subjectSha256": "9f2c…(64 hex)", "email": "ada@example.com",
 "claims": {"/groups": ["kelta-sales"], "/given_name": "Ada", "/family_name": "Lovelace"}}
```

- `mode` `create` or `reapply`; `reapply` also carries `userId`.
- `subjectSha256` is the lower-case hex SHA-256 of the ID token's `sub` (UTF-8). Core never
  receives `sub` itself.
- `email` (create only) is the verified email, as p5/06 C11 judged it (`email_verified: true`, or
  `emailTrust: asserted`).
- `claims` holds the claim value of each pointer the provider's `provisioning` names in `require`,
  `profile.rules` and `attributes`, and no other: kn-identity sends only those (at most 70
  pointers). An absent claim is left out. A pointer the current row names and the body lacks is
  absent; a body member the current row does not name is ignored.

In one `TenantTx` of that tenant, in order:

1. The tenant is `ACTIVE`, else `404` `TENANT_NOT_FOUND`.
2. The provider row named `provider` exists, is ready (p5/06 C4), its `issuer` equals the body's
   byte for byte, and some enabled `oidc` method names it; else `404` `PROVIDER_NOT_FOUND`.
3. `provisioning` is not null, and has `create: true` for `create` or `reapply: true` for
   `reapply`; else `409` `PROVISIONING_OFF`.
4. **Create:** the `email` (ASCII lower-cased) has a domain in `emailDomains`, else `409`
   `PROVISIONING_DOMAIN`. Every `require` condition holds, else `409` `PROVISIONING_CONDITION` with
   `meta.claim` (the first failed pointer). The receipt of (`issuer`, `subjectSha256`) is read
   under a transaction advisory lock on it: a receipt whose user exists and is not `ANONYMIZED`
   answers that user (`outcome: existing`, nothing written). Otherwise a user whose email equals
   `email` ignoring ASCII case, in any status, is `409` `PROVISIONING_EMAIL_TAKEN`. Otherwise the
   rules (C5) give the profile, and the user is created through the pipeline (below) with
   `userType` `INTERNAL`, `email`, the mapped attributes, the profile, and `status`: the
   provider's, or `PENDING_ACTIVATION` when no profile is mapped. The receipt is inserted in the
   same transaction. `outcome: created`.
5. **Reapply:** the user `userId` exists in the tenant, is `ACTIVE`, not `SERVICE`, and holds no
   platform-admin grant; else `409` `PROVISIONING_USER`. Every `require` condition holds, else
   `409` `PROVISIONING_CONDITION`. The rules give a profile, else `409` `PROVISIONING_UNMAPPED`.
   The profile and every mapped attribute that differ from the row are written through the
   pipeline in one update (`outcome: updated`); when none differs, nothing is written
   (`outcome: unchanged`).
6. The pipeline's own refusals answer as `409` with its code: `QUOTA_EXCEEDED` (`quota.max-users`,
   spec p2/06), `AUTH_METHODS_LOCKOUT` (a reapply that takes the last usable method's
   `MANAGE_USERS` profile from its last holder, spec p5/06 C15), and a `users` field rule
   (`PROVISIONING_INVALID`, `meta.pointer`). Nothing is committed.

The answer (`200`, `Cache-Control: no-store`): `{"outcome": …, "user": {…}}`, where `user` is the
`user-lookup.v1` object plus `status`. A `400` is a body that breaks the schema. `401` without the
token (no body); `503` for the database or a busy lock (`Retry-After`).

- **The writer** is `PlatformWriter::FEDERATION` (new, spec p2/24 Q3: `users` only, the fields
  `email` (create), `userType` (create), `status` (create), `profileId`, `firstName`, `lastName`,
  `locale`, `timezone`). Every other stage of the `users` pipeline runs: the `users` hooks
  (`service-users`: no service or delegation profile), validation, the quota, history (source
  `FEDERATION`, `meta.provider` the provider's name), the record event, the outbox, and the
  `kn.inval.principal.<userId>` of a profile change (so the edge and core re-read the principal at
  once, spec p1/10).
- **Attribute values** are written only when they pass the `users` field's own rules (length,
  locale and IANA zone forms); a value that does not is treated as absent and its key is listed in
  the audit entry's `skipped`. An absent attribute is left unset at create and unchanged at reapply:
  the IdP's silence never clears a value.
- **Audit** (spec p2/11, in the write's transaction): `federated-user.provisioned` (`provider`,
  `status`, `profile`, the created user; `outcome: existing` writes none) and
  `federated-user.remapped` (`provider`, `changed`: the field names, `fromProfile`, `toProfile`
  when the profile changed, `skipped`). Actor `system`, the user as the entry's user. Neither ever
  holds a claim value, the email, `subjectSha256` or a name.
- **Metric** `kn.core.federated_users{mode,outcome}` (`created`, `existing`, `updated`,
  `unchanged`, a refusal code), no tenant label.

### The receipt (core)

`federated_user_receipt` (kn-core migration, a tenant table, RLS forced): `tenant_id`, `issuer`
(text ≤ 500), `subject_sha256` (`bytea`, 32 bytes), `user_id`, `provider`, `created_at`.
`PRIMARY KEY (tenant_id, issuer, subject_sha256)`; `FOREIGN KEY (tenant_id, user_id) REFERENCES
platform_user (tenant_id, id) ON DELETE CASCADE`. A user's anonymization deletes its receipts in
the same transaction (a `users` effect). It is never served: it exists so a create that committed
in core and failed before kn-identity wrote the link (a crash, a timeout) answers the same user to
the next attempt, instead of `PROVISIONING_EMAIL_TAKEN` forever (C6).

### The callback (kn-identity, extends p5/06 → Callback)

Step 10 (link resolution) gains two branches. No transaction or lock is held across the core call
(rule 8); it is bounded by `identity.core-call.timeout-ms`.

**Create.** Where p5/06 would refuse `no-account` (an unlinked identity whose verified email matches
no `ACTIVE` user) and the provider's `provisioning` has `create: true`:

1. kn-identity calls the route with `mode: create`. A `503` or a timeout is the `503` page; a
   refusal is the sign-in failure of its reason (below).
2. On `created` or `existing`, one `TenantTx` under the user's `UserLock` re-reads the link of
   (`issuer`, `sub`) and inserts the link with `linked_via` `jit` when none exists (one per user per
   issuer, p5/06 D5: a conflicting link is `already-linked`), stages `federated-identity.linked`
   (`via: jit`), and commits. The link is written whatever the user's status, so the identity stays
   bound to the user it created.
3. The answered user then takes p5/06's checks: a `PENDING_ACTIVATION` user is refused
   `pending-activation` (below); otherwise `admit_user` (`ACTIVE`, no grant, the offer check:
   `method-not-offered` when the mapped profile is outside the method's `profiles`). Success opens
   the session as p5/06's success does, in a second `TenantTx` under the lock that re-reads the
   link (an unlink that committed in between wins, `no-account`).

`create: false` or a null `provisioning` keeps p5/06's `no-account`.

**Reapply.** On a linked sign-in (p5/06 `Resolved::Linked`) whose provider has `reapply: true`,
after the user check (`ACTIVE`, no grant) and before the offer check:

1. kn-identity calls the route with `mode: reapply` and the link's `userId`.
2. `updated` or `unchanged`: the offer check runs on the answered user (its new profile), then the
   session as p5/06. A refusal is the sign-in failure of its reason; nothing of the sign-in is
   written.

Reapply runs for every user who signs in through the provider, however their link was made
(`verified-email`, `confirm-password` or `jit`), and never on a `confirm-password` confirmation
post's first link (the user just proved a Kelta password; the next sign-in reapplies). The
confirmation is a password check, not a federated sign-in of a known identity.

**Pending activation.** A sign-in that ends on a `PENDING_ACTIVATION` user (just created, or linked
earlier) renders the sign-in page for the pending request with `.alert-info`
`#federation-pending` and `module.kn-identity.sign-in.federation-pending` ("Your account was
created. An administrator must activate it before you can sign in."), status `200`, waits for
`identity.sign-in.min-failure-ms`, writes `sign-in.failed` reason `pending-activation` with the
user, and opens no session. An admin activates the user through the `users` API (status `ACTIVE`
and, when none was mapped, a profile); the next sign-in signs in by the link.

**Refusals** map core's answers to `sign-in.failed` reasons (each renders `#federation-failed`, as
p5/06's refusals do, and names the user when one was identified):

| Core answer | Reason | Detail |
|---|---|---|
| `404` `TENANT_NOT_FOUND`, `PROVIDER_NOT_FOUND` | `provider-unavailable` | — |
| `409` `PROVISIONING_OFF` | `no-account` (create), `provisioning-refused` (reapply) | `code` |
| `409` `PROVISIONING_DOMAIN`, `PROVISIONING_CONDITION` | `provisioning-not-allowed` | `code`; `claim` for a condition |
| `409` `PROVISIONING_EMAIL_TAKEN` | `provisioning-conflict` | — |
| `409` `PROVISIONING_UNMAPPED` | `profile-unmapped` | — |
| `409` `PROVISIONING_USER` | `user-not-active` | — |
| `409` `QUOTA_EXCEEDED`, `AUTH_METHODS_LOCKOUT`, `PROVISIONING_INVALID` | `provisioning-refused` | `code` |

`sign-in.succeeded` gains `provisioned`: `created` (a created user's first sign-in) or `updated` (a
reapply that wrote), absent otherwise. `kn_identity_federated_sign_ins_total{outcome}` gains the
outcomes `provisioned` and `pending-activation`;
`kn_identity_federated_identities_linked_total{via}` gains `jit`.

### Settings

Core's (`federation` namespace, platform): `federation.provisioning.max-request-bytes` (integer
4096–262144, default 65536). No new identity setting: the call uses `identity.core-call.timeout-ms`.

### How later slices extend this one

| Slice | Adds | Changes nothing of |
|---|---|---|
| 05 MFA | the MFA rule after a created or reapplied sign-in | the rules, the route |
| 10 Portal sign-in | `userType` `PORTAL` creation, if a tenant's portal federates | the member's shape |
| later `core.authz.groups` | group memberships as a second rule target (`groups` beside `profile`) | profile rules |
| later SCIM (`scim.*`) | deprovisioning between sign-ins | reapply at sign-in |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A federated sign-in whose identity matches no user creates the user in the tenant, with the email, first and last name from the IdP's claims, and signs them in. | `A/federation/FederatedUserMapper.java:64-85, 133-191`; `W/controller/InternalBootstrapController.java:397-485`; kn-acceptance `identity/tests/oidc-federation.spec.ts › JIT provisioning › the first federated sign-in provisions an ACTIVE user with the fallback profile, once` |
| R2 | A second sign-in of the same identity reuses the user: no second user. | as R1 (`for (let signIn = 0; signIn < 2; …)`, one user) |
| R3 | The profile comes from the IdP's groups claim through the provider's group-to-profile mapping; a mapped name that is no profile is skipped. | `A/federation/FederatedUserMapper.java:271-328` |
| R4 | When no group maps, a fallback profile is assigned (today the seeded "Minimum Access"). | `A/federation/FederatedUserMapper.java:41-46, 135-143` |
| R5 | With no profile at all, the user is created `PENDING_ACTIVATION` and cannot sign in until an admin activates them. | `A/federation/FederatedUserMapper.java:169-172`; `W/controller/InternalBootstrapController.java:458` |
| R6 | A created user that is not `ACTIVE` gets no session. | `A/federation/FederatedUserMapper.java:174-177` |
| R7 | A `SERVICE` user is never signed in or provisioned over by federation. | `W/controller/InternalBootstrapController.java:425-435` |
| R8 | Provisioning happens in the worker (core), called by the auth service over an internal route, in the tenant's scope. | `W/controller/InternalBootstrapController.java:397-415`; `A/service/WorkerClient.java:356-390` |
| R9 | A provisioned user's sign-in is recorded (last login, login count). | `W/controller/InternalBootstrapController.java:438-441` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Provisioning is data on the provider** (`provisioning`, an access attribute in the tree, plans and history), off by default. Today every provider provisions, always. | yes | README design call 1; rule 1. A tenant decides per IdP, and turning creation on is a reviewed access change. |
| C2 | **Creation needs a verified email in an allowed domain** (`emailDomains`, required with `create`), and optional `require` claim conditions. Today any email claim creates a user. | yes | One issuer serves many organizations at some IdPs (every Google account has the issuer `https://accounts.google.com`): without a domain list anyone with an account there gets a user in the tenant. A verified email is p5/06 C11's proof; the email is the user's login and where their mail goes. |
| C3 | **JIT never touches an existing user.** An identity that matches a user by link or email takes p5/06's path (link rules, confirmation, refusals); a user with that email in any other status is `provisioning-conflict`. Today the worker matches an existing user by email, or by username, in any status, and signs them in. | yes | Account takeover by email (p5/06 C10, C11); the username fallback let an email claim `admin` sign in as the user named `admin`. |
| C4 | **Core evaluates the rules from its own row, in the write's transaction**; kn-identity sends only the claims the rules name and never a profile. Today kelta-auth resolves the profile and the worker writes what it is told. | no | The rules are core's data; one evaluator; a provider change mid-flow takes effect at the next step; minimal data leaves kn-identity. |
| C5 | **Profile rules are ordered and general**: any claim pointer, any values, first match wins, an explicit `default` (a profile or null). Today one groups claim, a JSON map whose order is the map's, "System Administrator" tried first by name, and a hardcoded fallback name. | yes | Rule 0 and 1: no profile name in code; Entra `roles`, Okta `groups`, Keycloak's nested `realm_access/roles` all work; the order is the admin's, explicit. |
| C6 | **Create is idempotent by a receipt** keyed by (issuer, SHA-256 of `sub`), written with the user; a retry after a partial failure finds the same user. | no | Core and kn-identity commit separately: without it, a crash between the two leaves a user no identity can reach. |
| C7 | **The created identity is linked** (`linked_via` `jit`), whatever the user's status, so the next sign-in signs in by `sub`, not by email. | yes (`federated-identities`) | p5/06 C10: `sub` is the stable identifier; a `PENDING_ACTIVATION` user activated later signs in by the same link. |
| C8 | **Reapply** (`reapply: true`): at each sign-in through the provider, the rules run again and the profile and names follow the IdP; a sign-in whose claims map no profile, or fail `require`, is refused and changes nothing. Today an existing user is never updated. | yes | The README row's job; an IdP group removal must take the access away at the next sign-in, not keep it. |
| C9 | **`PENDING_ACTIVATION` has its own notice** (`#federation-pending`) and audit reason, and the status is the provider's choice (`status`) or the result of no mapped profile. Today the user sees the generic failure. | yes | The user learns to wait for an admin rather than retry; spec p1/06 deferred `PENDING_ACTIVATION` to this slice. |
| C10 | **Mapped attributes are a closed set** (`firstName`, `lastName`, `locale`, `timezone`) and never clear a value; email, username, type, manager and status are not mapped. Today first and last names are derived by splitting `name` on the first space. | yes | A name split guesses wrong for many names; the standard claims exist. Mapping the email or the type would let the IdP move a login or a user's kind. |
| C11 | **Profiles a rule names are references**: a missing one is refused at save, and a profile in use cannot be deleted; service, delegation and guest profiles are refused. Today a missing name is skipped at sign-in with a warning. | yes | The admin sees the mistake when they make it; no IdP can confer a profile no user may hold. |
| C12 | **Writes go through the pipeline** as `PlatformWriter::FEDERATION`: the `users` hooks, `quota.max-users`, the lockout guard, history, the record event and the principal invalidation all apply. Today a raw `INSERT` and `UPDATE`. | yes (`409`s, history) | Rule: every system-collection write through the pipeline; a JIT user counts against the seat quota like any other. |
| C13 | **No invite mail on creation.** | yes | Today's mail carries a token nothing redeems: the user already signed in. A tenant that wants a welcome mail or an admin notice for pending users writes a record flow on `users` creation (spec p3/07, `notify.email`): data, not code. |
| C14 | **Audit** (spec p2/11): `federated-user.provisioned` and `federated-user.remapped` from core; the `sign-in.failed` reasons `pending-activation`, `provisioning-not-allowed`, `provisioning-conflict`, `profile-unmapped`, `provisioning-refused`; `sign-in.succeeded`'s `provisioned`; `federated-identity.linked`'s `via: jit`. No entry holds a claim value, `sub`, its hash or an email. | yes (audit API) | README → Definition of done: each sign-in outcome is an audit entry. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET /internal/user-identity` | Replaced in Phase 1 by `POST /internal/users/lookup` (spec p1/06); p5/06 uses it | `W/controller/InternalBootstrapController.java:212-235` |
| `GET /internal/profile/by-name` | Core resolves the rules' profile names itself (C4) | `A/service/WorkerClient.java:196-210` |
| The username fallback of the JIT match | C3 | `W/controller/InternalBootstrapController.java:417-421` |
| "System Administrator first" in the group mapping | C5: the rule order is the admin's | `A/federation/FederatedUserMapper.java:298-304` |
| The fallback profile name "Minimum Access" in code | C5: `profile.default` | `A/federation/FederatedUserMapper.java:46` |
| Splitting `name` into first and last name | C10 | `A/federation/FederatedUserMapper.java:330-350` |
| `rolesClaim`, `rolesMapping`, `usernameClaim`, `nameClaim`, `emailClaim`, `groupsClaim`, `groupsProfileMapping` columns | One `provisioning` object (C1, C5); the email is never mapped (C10) | `M/migration-archive/V6__add_oidc_claim_mapping.sql` |
| The invite email after creation | C13 | `A/federation/FederatedUserMapper.java:155-167` |
| SAML JIT (`mapSamlUser`, `profileAttribute`, NameID as email) | SAML is `later` (README Q2) | `A/federation/FederatedUserMapper.java:102-125, 193-227` |
| Group memberships | `core.authz.groups` is `later` (2 tenants, 2 groups; a group grants nothing by itself); "groups" in the README row are the IdP's group claim, which the profile rules read | inventory `core.authz.groups` |

## 5. Open questions

No product decision is open. The README row and design calls 1 and 6 settle the job; the
recommendations below are design calls (no decision needed unless Craig disagrees):

- **D1. `emailDomains` is required to create.** The alternative, any verified email, is unsafe at
  IdPs whose one issuer serves every customer (C2), and a tenant with many domains lists them (up
  to 50).
- **D2. Core evaluates, kn-identity forwards** (C4). kn-identity could compute the profile from the
  sign-in data, but core would then write a profile it was told; core holds the rules and the user
  and evaluates both in the write's transaction.
- **D3. Reapply refuses rather than keeps** (C8). A reapply whose claims map no profile, fail
  `require`, or whose write is refused (the lockout guard, a field rule) refuses the sign-in: letting
  the user in with the old profile would keep access the IdP just withdrew. A tenant that wants
  "keep the old profile" sets a `default`.
- **D4. Reapply runs for every user of the provider**, not only those it created: the tenant turned
  it on to make the IdP the source of truth. Grant holders never sign in by federation (p5/06 C13),
  and the lockout guard keeps the last `MANAGE_USERS` holder.
- **D5. The receipt lives in core**, beside the user it made, and holds only a hash of `sub`: core
  still never reads kn-identity's link table, and kn-identity still never writes a core table.
- **D6. No new identity setting.** Creation is bounded by sign-ins at the IdP, the sign-in failure
  floor, and `quota.max-users`.

## 6. Test map

`jit` = `acceptance/auth/tests/jit-provisioning.spec.ts` (`forSlice('p5/07')`), with
`acceptance/auth/support/provisioning.ts` (Keycloak groups and the groups claim mapper, the
`provisioning` value, the created user's reads) on p5/06's `support/federation.ts`. KC-it =
`kn_core::authz_it::federated_users` (the internal route over HTTP with the internal token, on
`postgres` and `nats`). KI-it = `kn_identity::it::provisioning` (p5/06's local HTTPS test IdP, with
a stand-in of core's route where a fault is needed).

| Rule | Test | Where |
|---|---|---|
| R1, C7 | `jit › create › a first sign-in creates an ACTIVE user from the claims and signs in`; `jit › create › the created identity is linked by jit` | black-box |
| R2, C6 | `jit › create › a second sign-in reuses the user`; `KC-it::create_is_idempotent_by_receipt` (a retry with the same identity answers `existing`, writes nothing), `::concurrent_creates_make_one_user`; `KI-it::a_lost_link_write_is_recovered_by_the_receipt` | black-box; kn-core; kn-identity |
| R3, C5 | `jit › rules › the first rule that holds names the profile`; `jit › rules › a nested claim pointer selects the claim`; `KC-it::rules_in_order` (string and array claims, absent claims, an over-long value or array is absent) | black-box; kn-core |
| R4, C5 | `jit › rules › no rule holding gives the default profile` | black-box |
| R5, C9 | `jit › pending › status PENDING_ACTIVATION creates a pending user who waits for an admin`; `jit › pending › no mapped profile and no default creates a pending user without a profile`; `jit › pending › an activated user signs in by the link` | black-box |
| R6 | as R5; `jit › reapply › a user made inactive is not signed in or reapplied` | black-box |
| R7 | `KC-it::reapply_refuses_a_service_user`; `KC-it::create_never_answers_a_service_user` | kn-core |
| R8, C4 | `KC-it::needs_the_internal_token` (`401` before the body); `KC-it::evaluates_its_own_row` (a body naming a profile is `400`; a pointer the row does not name is ignored); `KC-it::checks_in_order` (each `404` and `409` code); `KC-it::every_statement_carries_the_tenant`; `KI-it::sends_only_the_named_claims` | kn-core; kn-identity |
| R9 | `jit › create › a first sign-in creates an ACTIVE user from the claims and signs in` (`lastLoginAt`, `loginCount` 1) | black-box |
| C1 | `jit › config › provisioning round-trips through the config tree and is an access step`; `jit › config › provisioning off keeps no-account` | black-box |
| C1, C2, C10, C11 | `jit › config › malformed provisioning is refused` (no `emailDomains` with `create`, a wildcard or upper-case domain, a bad status, a pointer without `/`, an empty `oneOf`, an unknown or guest profile, `email` or `userType` as an attribute); `jit › config › a profile a rule names cannot be deleted`; `KC-it::service_delegation_and_guest_profiles_are_not_assignable` | black-box; kn-core |
| C2 | `jit › create › an email outside emailDomains is not provisioned`; `jit › create › a require condition that fails is not provisioned`; `jit › create › an unverified email is never provisioned` | black-box |
| C3 | `jit › create › an existing user is linked by p5/06's rules, never duplicated`; `jit › create › an inactive user's email is a conflict` | black-box |
| C8 | `jit › reapply › a group change at the IdP changes the profile at the next sign-in`; `jit › reapply › a sign-in whose claims map no profile is refused and changes nothing`; `jit › reapply › reapply off leaves the user as it is`; `jit › reapply › reapply also follows a user the provider did not create` (D4); `jit › reapply › a user made inactive is not signed in or reapplied`; `KC-it::reapply_unchanged_writes_nothing`; `KC-it::reapply_that_locks_out_is_refused` (`AUTH_METHODS_LOCKOUT`); `KI-it::reapply_runs_before_the_offer_check` | black-box; kn-core; kn-identity |
| C10 | `jit › create › an absent claim leaves the attribute unset and never clears it`; `KC-it::an_invalid_attribute_is_skipped` (`skipped` in the audit entry); `KC-it::email_and_status_are_never_mapped` | black-box; kn-core |
| C12 | `jit › create › the seat quota refuses a created user`; `KC-it::audit_and_events_name_the_federation_writer` (§10: users keep no history); `KC-it::a_profile_change_invalidates_the_principal` | black-box; kn-core |
| C13 | `jit › create › a first sign-in creates an ACTIVE user from the claims and signs in` (Mailpit receives nothing for the address when `MAILPIT_URL` is set) | black-box |
| C14 | `jit › audit › each provisioning outcome is audited without claims`; `kn_core::federation::provision::tests::audit_entries_hold_no_claim_or_subject`; `kn_identity::audit::tests::provisioning_entries_hold_no_claim_or_subject` | black-box; unit |
| Isolation | `KC-it::another_tenants_provider_is_not_found` (the route's tenant is the URL's, the provider is read in that tenant's `TenantTx`); `KC-it::another_tenants_receipt_is_not_read`; p5/06's `fed › refusals › a callback at another tenant's issuer is refused` | kn-core; black-box |

kn-identity's `docs/asvs.json`: V6.8.1 and V10.5.2 (federated identity) gain the KI-it cases (§10).

## 7. Contracts touched

kn-protocol (first, rule 9):

- `packages/core/collections/oidc-providers.json` (`provisioning`, `x-kn-access`);
  `schemas/config/types/oidc-providers.v1.schema.json` regenerated;
  `schemas/identity/oidc-provider-provisioning.v1.schema.json` (new, with the profile `x-kn-ref`s);
- `schemas/internal/sign-in-data.v1.2` (`oidc.provisioning`);
- `openapi/internal/federated-users.yaml` and `schemas/internal/federated-user.v1.schema.json`
  (new: `$defs/request`, the answer, the error codes);
- `errors.yaml`: `OIDC_PROVIDER_PROVISIONING_DOMAINS`, `OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE`,
  `PROVIDER_NOT_FOUND`, `PROVISIONING_OFF`, `PROVISIONING_DOMAIN`, `PROVISIONING_CONDITION`,
  `PROVISIONING_EMAIL_TAKEN`, `PROVISIONING_UNMAPPED`, `PROVISIONING_USER`, `PROVISIONING_INVALID`;
- `modules/kn-identity/package/`: `records/ui-messages.json`
  (`module.kn-identity.sign-in.federation-pending`), `kn-module.json` (version, digest);
- core's `setting-definitions.json` (`federation.provisioning.max-request-bytes`);
- the `event-types` rows and attribute schemas of C14.

kn-core: the field and its hook rules (`crates/core-metadata/src/oidc_providers.rs`),
`PlatformWriter::FEDERATION`, the route `crates/kn-core/src/federation/provision.rs` (under the
listed `federation/`), the migration (`oidc_provider.provisioning`, `federated_user_receipt`), the
anonymization effect, sign-in data v1.2 (`crates/core-authz/src/internal/sign_in.rs`), history
source `FEDERATION`. kn-identity: `federation/link.rs` (create, reapply, pending),
`core_client` (the route), `pages` (the notice), `store/sql/federation` (`linked_via` `jit`: a
migration widening the column's check). kn-dev: `acceptance/auth/` (the spec, `support/provisioning.ts`,
a `provisioning` pass-through in `support/federation.ts`'s `provider`).

## 8. Docs to update

- kn-identity `CLAUDE.md` (the `federation/*` row) and `.claude/docs/federation.md` (create,
  reapply, pending); `docs/asvs.json`.
- kn-core `CLAUDE.md` (the p5/06 row gains the route and the writer), `docs/config-types.md`
  (`oidc-providers` → Provisioning), `docs/schema.md` (the receipt table).
- kn-dev: `specs/p5/06-oidc-federation.md` (its "How later slices extend this one" row 07 points
  here); `specs/p1/06-tenants-users-me.md` (`PENDING_ACTIVATION` is set by this slice);
  `specs/p2/11-security-audit-log.md` (the reasons and events); `acceptance/auth/README.md`; this
  status line; `specs/p5/README.md` row 07; the inventory row's notes.

## 9. Review dispositions

Reviewer bot findings and their dispositions go here.

## 10. Build notes

What the build decided where this spec was open or did not match the code (2026-11-17).

| Topic | As built | Why |
|---|---|---|
| History (C12) | A JIT write keeps no `users` history: `users` is a kernel `data` collection with no versions. The test `history_and_events_name_the_federation_writer` is `KC-it::audit_and_events_name_the_federation_writer`: the audit entry's actor is `system` (no actor id), and the record event is published with `userId` null. | `RecordChanged` has no writer field, and a platform writer stamps no user (rule: only `Actor::User` is stamped). The audit entries carry the writer. |
| Claim values (C4) | A claim value that is not a string of 1–1024 characters or an array of 1–500 such strings is absent (it holds no condition and maps no attribute), not a `400`. | The test map's `rules_in_order` ("an over-long value or array is absent"); a too-long group claim must not lock a user out of signing in. `federated-user.v1`'s `claims` says so. |
| Answer `userType` | `federated-user.v1`'s `user.userType` is `INTERNAL` or `PORTAL`. kn-identity signs in only an `INTERNAL` answer and treats any other as unavailable. | A reapply may answer an existing portal user the link names; the schema describes the row, kn-identity decides the sign-in. |
| Attribute checks (C10) | An attribute is checked against constants that mirror the kernel `users` fields (names 1–100, `locale` ≤ 10 in `language[-_]subtags` form, `timezone` ≤ 50 and an IANA zone `jiff` knows); a value that fails is skipped. | The pipeline would refuse the whole write; C10 skips one attribute instead. |
| `SERVICE` receipts (R7) | The receipt lookup skips a `SERVICE` user as it skips an `ANONYMIZED` one; the create goes on and re-points the receipt. | `KC-it::create_never_answers_a_service_user`. |
| `linkedVia` | kn-protocol `openapi/identity/federated-identities.yaml` gains `jit`. | The served link of a JIT user; §7 did not list the file. |
| ASVS | The KI-it cases map to V6.8.1 and V10.5.2, not V3.5. | V3.5 is browser origin and CSRF; federated identity is V6.8 and V10.5. |
| `oidc-providers` description | Shortened to stay within the 500-character limit of a collection description. | Package check. |

> **Later:** p10/14 R3 adds `mode: activate` (an invited user's activation by a provider with `activatePending`) and R5–R8 `provisioning.placement` with a required `ceiling`.
