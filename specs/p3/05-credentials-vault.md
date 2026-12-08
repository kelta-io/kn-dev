# P3.05 — Credentials vault: `credential-types`, `credentials`, platform credentials, read capabilities

> **Status:** ✅ Built 2026-11-09. Merged and released: kelta-io/kn-protocol#146 and #155;
> kelta-io/kn-sdk-rust#66 (v0.24.0, `kn-egress`); kelta-io/kn-edge#55 (v0.6.6, `session-only`) and
> #57 (v0.6.7); kelta-io/kn-core#172 (v0.37.0); kelta-io/kn-notify#41 (v0.2.0);
> kelta-io/kn-identity#64 (v0.6.9, pins only); kelta-io/kn-shell#86 (the vault blocks); kn-dev
> #434 (`kn` wiring, build note B22; CI budget kn-dev#431). Every internal test of §6 passes in
> its repo, and all 23 black-box cases passed twice on a local all-in-one test stack with Phase 2's
> overlay. Open: the split topology run and the Phase 3 gate (slice p3/16); no gate run is implied.
> Spec reviewed (Craig, 2026-11-08: "i approve them all"; drafted 2026-11-08). Security slice. Reviewed by the reviewer bot on 2026-11-08
> (kn-dev#419 comment 6725749198: 3 blockers, 9 major, 9 minor); every finding is accepted and
> answered in this revision (§9). The code PRs touch security paths: the vault's sealing and read
> capabilities (kn-core), `kn-egress` (kn-sdk-rust), the `session-only` policy (kn-edge) and
> kn-notify's SMTP authentication.
> **Repos:** kn-core (the `credential-types` catalog, the `credentials` config type, platform
> credentials, sealing, read capabilities, the test action, the `github-token` type, the seeded
> vault views), kn-sdk-rust (new crate `kn-egress`: the outbound guard), kn-edge (the
> `session-only` route policy), kn-notify (SMTP authentication through the vault, the `smtp-login`
> type and its test), kn-sdk-web and kn-shell (only for a view block p2/41 lacks, C21), kn-protocol
> (schemas and vectors, as spec text until Craig approves), kn-dev (`kn` wiring,
> `acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-08 ·
> **Implementer session:** the p3/05 implementer session, 2026-11-08
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`, `UI/` = `kelta-ui/app/src/`. "Spec p1/NN" and
"spec p2/NN" are earlier slices; their terms (`TenantTx`, `PlatformTx`, `ConfigChanged`, package,
natural key, config type, tree, plan/apply, outbox, `Secret<T>`, key ring, `kid`, guard setting, PAT
consent) are used as defined there. The README's Definition of done ("catalog entries join with
their engines") and Decisions Q5 and Q6 apply.

## 1. Scope

Inventory rows: `core.tenancy.credentials-vault`. Carried from Phase 2: SMTP authentication through
a vault credential (spec p2/07 design call 1, `notify.smtp.credential`) and secret references as
`x-kn-ref` to `credentials` (spec p2/08).

Today a tenant keeps the secrets its integrations need (API keys, basic-auth logins, OAuth clients)
in typed, encrypted credentials, tests them, and names them from flows, external-data calls and
modules (7 tenants, 14 credentials, no requests in 30 days). Kelta Next keeps that job, makes every
secret write-only, and binds each secret to where it may be sent:

- **`credential-types`**: a read-only catalog of what can be stored: each type's non-secret
  `propertiesSchema`, write-only `secretSchema`, the properties that bind the secret to its
  destination, the scopes it may be used in, and whether it has a test. Entries join with their
  consumers. This slice ships two: `github-token` (tenant; a fine-grained personal access token
  for one repository, Q5; slice 15's git connector consumes it) and `smtp-login` (platform;
  kn-notify's SMTP authentication).
- **`credentials`**: a tenant config type. Its name, type, description and properties are in the
  tenant's tree like any config; its secret is not in the item at all. The secret arrives only on
  the resource route, leaves the request before any pipeline stage, is sealed with the key ring of
  spec p2/21 under its own key domain, and is never served, logged, exported, evented or versioned.
- **Platform credentials** (`/api/admin/platform-credentials`): the same shape for the platform
  admin, in platform tables, for values the operator configures (the platform relay's login).
- **Read capabilities**: the only way a secret leaves the vault for use. A closed, reviewed list in
  kn-core: each names its consumer, how the credential is chosen, the types it accepts, and the
  destination check core makes before opening it. This slice adds `notify.smtp`; slices 14 and 15
  add theirs with their review.
- **Tests**: `POST /api/credential-tests` (and the platform route) runs the type's test and keeps
  the result.
- **`kn-egress`** (kn-sdk-rust): the one outbound guard for calls to a destination a tenant chose
  (a test now; slice 15's GitHub calls, later callouts).
- **The vault pages**: seeded views (README design call 8).

It moves no gate suite. Its cases are `acceptance/automation/tests/credentials.spec.ts`
(`forSlice('p3/05')`), which the Phase 3 gate runs.

### Terms

| Term | Meaning |
|---|---|
| credential | A `credentials` row (tenant) or a `platform-credentials` row (platform): a name, a type, properties and at most one secret. |
| properties | The non-secret part, validated by the type's `propertiesSchema`. In the tree (tenant rows). |
| secret | The write-only part, validated by the type's `secretSchema`. Only in the vault. |
| binding properties | The properties a type marks `x-kn-secret-binding` (a host, a base URL, a repository). The sealed secret is bound to their normalized values. |
| capability | A reviewed read path: consumer, how the credential is chosen, accepted types, destination check. |
| test | A type's check that a credential works against its destination, run on request. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A credential has a name unique in its tenant, a type, non-secret metadata and its secret fields, which the server stores encrypted as one value. | `MIG/V1__baseline.sql:493-534`, `:4726` (`uq_credential_tenant_name`); `W/listener/CredentialEncryptionHook.java:125-140` |
| R2 | A credential's type decides its fields and which of them are secret, and validates them; the types are served to the UI, which renders one form per type. | `RC/credential/types/` (8 types), `credential-schemas/*.input.json`; `W/controller/CredentialController.java:90`; `UI/pages/CredentialsPage/CredentialsPage.tsx:367-380` |
| R3 | No read answers a secret. | `RC/model/system/IntegrationSystemCollections.java:78-80` (`dataEnc` server-only); `ServerOnlyFieldScenarioTest:41` |
| R4 | An edit that leaves the secret blank keeps the stored secret; a new secret replaces every secret field together. | `CredentialsPage.tsx:408-411`; `CredentialEncryptionHook.java:114-121` |
| R5 | A saved credential can be tested against its destination; the answer says whether it worked, and the credential keeps its last test's status and time. | `CredentialController.java:123`; `W/service/credential/CredentialTestService.java:76-79` |
| R6 | Viewing credentials needs `VIEW_CREDENTIALS`; creating, editing and deleting them needs `MANAGE_CREDENTIALS`. Today only the UI checks this (C9). | `UI/App.tsx:1392`; `CredentialsPage.tsx:87`, `:279`; `W/listener/TenantProvisioningHook.java:206`, `:213` |
| R7 | A tenant's credentials are invisible to every other tenant. | `MIG/V1__baseline.sql:513`, `:9041`; `W/repository/CredentialRepository.java:38-62` |
| R8 | A consumer names a credential, and the platform decrypts it only to use it; each use is audited. | `W/service/credential/CredentialResolverImpl.java:180-207` (`CREDENTIAL_RESOLVE`); consumers in §4 |
| R9 | A call to a credential's destination goes through an outbound guard (private and embedded-IPv4 addresses refused, connect and total timeouts, a response cap). Today only the OAuth token calls do. | `RC/outbound/OutboundUrlGuard.java:21-23`, `:71`, `:103-152`; `RC/credential/types/OAuthTokenEndpointClient.java:21-23`, `:35-40` |
| R10 | A change to a credential reaches every pod, so no pod keeps using an old secret. | `W/listener/CredentialEventPublisher.java:23-75`; `CredentialResolverImpl.java:55` (a 300 s cache) |
| R11 | A credential can be switched off without losing it: an inactive credential is not used. | `MIG/V1__baseline.sql:506`; `CredentialResolverImpl.java:88-90` |

## 3. Deliberate changes

### The types and the config type

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`credential-types` is a catalog**, not Java classes: `key`, `displayName`, `description`, `owner` (`core` \| `module:<id>`), `scopes` (`tenant`, `platform`), `propertiesSchema`, `secretSchema`, `testable`, `since`. Core's package and a system module's package add entries (kn-notify's `smtp-login` now); protocol v2 modules add theirs in Phase 4. Read-only to tenants (`403`/`405` on writes). A type's set of binding properties never changes: a package check refuses an entry whose `x-kn-secret-binding` set differs from the installed entry's (a different set is a new key), so a catalog update never orphans a sealed secret. Every write of an entry keeps the entry contract (`credential-type-schema.v1`; a member `format` is only `uri` or `hostname`): the validator `vault-type-rules` answers `400 credentialTypeInvalid` at the member's pointer below `/data/attributes`, and a module's plan refuses the package with `MODULE_CREDENTIAL_TYPE_INVALID` (`meta.pointer`); a credential write whose stored type breaks the contract answers `400 credentialTypeInvalid` at `/data/attributes/credentialType`, never `500` (kn-dev fix 2026-11-22). | yes | ROADMAP → Catalogs; rule 1 |
| C2 | **`credentials` is a config type** with natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`, the grammar `notify.smtp.credential` already uses), `displayName`, `credentialType` (`x-kn-ref` to `credential-types`: `by: key`, `scope: tenant` (the catalog is a tenant collection, like every catalog; build note B1), `onDelete: restrict`; `x-kn-immutable`; JSON:API forbids an attribute named `type`), `description`, `active` (default `true`; R11), and `properties` (`x-kn-schema-from` the type's `propertiesSchema`, so its annotations, `x-kn-env` included, apply). Computed read-only attributes live outside the item (no `ConfigChanged`, no version, no plan digest, never in the tree): `secretSet`, `secretUpdatedAt` and `secretUpdatedBy` (both `null` while no secret is set), `lastTestedAt`, `lastTestStatus`, `lastTestCode`, `lastUsedAt`. | yes | Spec p2/08 (secret references), p2/20 R7, p2/31 R9 |
| C3 | **The secret is input only.** `secret` is a member of the `credentials` and `platform-credentials` resource routes' input schemas, never of the item schema, so P10 holds and plan, apply, bundles and the items API cannot carry one. It is an object validated by the type's `secretSchema`. A refused secret answers `400` with the generic code (spec p1/03 R9) at `/data/attributes/secret/<name>` (a member the schema does not name: at `/data/attributes/secret`, never by its name; build note B6) and a static detail: never the value, a deserializer message, or the schema's `pattern`, `enum` or example. `secret` is not a readable field: in `fields[…]`, `filter[…]` or `sort` it is `400 INVALID_QUERY`. No answer carries it: not attributes, `meta`, errors, `included`, `_history`, versions or diffs, events, audit data, logs, traces, the tree, bundles, plans or test results. | yes | Rule 5; spec p2/08 P10. Today the API hides a server-only column the entity still holds |
| C4 | **Extraction and storage.** At the route's entry, before any pipeline stage (validation, hooks, diffs, history, `#[instrument]` spans), `secret` leaves the body into a `Secret<…>`, as spec p2/21 R5 and R7 do for protected values; only the vault's store step receives it. It is stored as a row of `credential_secret (tenant_id, credential_id, envelope bytea, kid, updated_at, updated_by)` under RLS (platform: `platform_credential_secret`), read by no generic path. Omitted `secret` keeps the stored one, so an apply `update` of a credential (a new description) keeps its secret; `secret: null` clears it; a secret is replaced whole, never merged (R4). Every supplied secret is a write: a fresh nonce, a new `secretUpdatedAt`, an audit entry, and no comparison with the stored value, so the API is no equality oracle (spec p2/21 R7). | yes | Spec p2/21 R5, R7; p2/31 R12 (an omitted attribute is not a field here) |
| C5 | **Sealing.** AES-256-GCM, fresh CSPRNG 12-byte nonce, under a new domain of `KELTA_ENCRYPTION_KEY`: HKDF-SHA256 salt `kn-core/vault/v1`, info `aes-256-gcm` ‖ `00` ‖ tenant UUID (tenant rows) or `aes-256-gcm` ‖ `01` (platform rows), 32 bytes. `kid` is spec p2/21's key id of the ring key (`kn-core/field-protection/key-id/v1`), so one `kid` names one master key everywhere. Envelope: ASCII `KV`, version `1`, `kid` (8), nonce (12), ciphertext, tag (16). AAD, exact concatenation: ASCII `KN-VAULT` ‖ `00`, u8 envelope version, `kid`, u8 scope (`0` tenant, `1` platform), tenant UUID (16 zero bytes for platform), credential UUID, u8 length ‖ type key (UTF-8), SHA-256 of the RFC 8785 (JCS) form of `{property: normalized value}` over the type's binding properties, u8 codec version (`1`). Plaintext codec 1: the JCS form of `secret`, at most `vault.secret.max-bytes`. A copied envelope, another credential's secret, or a secret whose destination changed underneath it fails to open. Vectors are published with the contract (kn-protocol `schemas/vault/envelope-vectors.json`, recomputed by `scripts/vault-contract.test.mjs`) before code. | no | Spec p2/21 R3, R18 and Annex A ("a new domain is added here"). Today `enc:v1` has no key id, no binding and no rotation (`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/crypto/EncryptionService.java:22-25`, `:63-66`) |
| C6 | **Rotation.** Vault rows join `kn protection status` (rows per `kid`, `scope: vault`), `rewrap` (re-sealed under the current key with a fresh nonce; `secretUpdatedAt`, versions and events unchanged) and `clear` (only a row that fails to open: its secret is removed, `secretSet` becomes `false`, audited `secret-cleared` with reason `unopenable`), as spec p2/21 Annex C: a `TenantTx` per tenant of any status, `DECOMMISSIONED` included, and one labelled `PlatformTx` for platform rows. | no (operator) | Spec p2/21 Annex C: one ring, one runbook, step 5 reachable |
| C7 | **Binding.** A type marks destination properties `x-kn-secret-binding: true` (`github-token`: `apiBaseUrl`, `repository`; `smtp-login`: `host`). Values are normalized before they are hashed or compared: a host lowercased without a trailing dot; a URL in WHATWG form without a default port or trailing slashes (every one trimmed, so normalizing twice changes nothing). A write that changes a binding property without supplying `secret` clears the secret and answers `meta.secretCleared: true`; with `secret`, the new secret is sealed under the new binding. In a plan, every step that changes a credential's binding property is destructive (spec p2/31 R18, amended here: the plan reads the annotation, whatever `secretSet` is, since `secretSet` is outside `baseDigest`). Binding protects the secret; it does not protect what a consumer does with a destination someone may change with a secret they supplied (C10). | yes | Today an admin who cannot read a secret can point it at their own host and test it |
| C8 | **The type is fixed at create**: `credentialType` is `x-kn-immutable`, so a change answers `400 immutable` (spec p1/03 R7) and a plan treats it as a `replace` (spec p2/31 R16). A type whose `scopes` lack the row's scope answers `400` `credentialTypeNotAllowed` (a constraint code, `errors.yaml` → `constraints`) at `/data/attributes/credentialType`. | yes | One shape per row; a reference that accepts a type stays true |

### Who may do what

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **Permissions, enforced in core.** Reading `credentials` and `credential-tests` needs `VIEW_CREDENTIALS` or `MANAGE_CREDENTIALS` (the type's `readPermission`, data; spec p2/04); create, update, delete and test need `MANAGE_CREDENTIALS` (`writePermission`). A plan or export that covers `credentials` needs the read, an apply that writes them the write (spec p2/31 R11). Today the backend checks neither, and every viewer sees the Test button. | yes | Spec p2/04's catalog: `VIEW_CREDENTIALS` "See stored credentials' names and metadata, never their secrets", `MANAGE_CREDENTIALS` "Create, rotate and delete stored credentials"; R6 |
| C10 | **PATs.** With `amr=pat` (a missing `amr` counts as one, spec p2/31 R32), a write that sets or clears a secret or changes a binding property needs PAT consent, as a delete already does (spec p2/31 R49): `403 DESTRUCTIVE_NEEDS_SESSION` unless the tenant setting `config.apply.destructive-by-pat` allows it. Other credential writes (`description`, `displayName`, `active`) and tests are allowed on a PAT. So a stolen PAT cannot set a secret of its own and repoint a consumer (slice 15's pushes, slice 14's signatures) unless the tenant opted in. | yes | The reviewer's major 4: binding alone does not cover a consumer's data |
| C11 | **Platform credentials** are `platform-credentials` resources at `/api/admin/platform-credentials[/{id}]`, in `platform_credential` and `platform_credential_secret`, written in a `PlatformTx`, for the platform admin only (`MANAGE_TENANTS` through the grant, spec p1/06). Their routes carry the new route tag `session-only`; kn-edge's Cedar policy `pat-no-session-only` (like spec p2/01's `pat-no-credential-issuance`) refuses `amr=pat` and a missing `amr` (fails closed, as spec p2/31 R32), and core checks again. Same attributes, rules and errors as C2–C8; only types with `platform` in `scopes`. Not in any tenant tree. `notify.smtp.host`, `notify.smtp.port`, `notify.smtp.tls`, `notify.smtp.credential` and every `net.egress.*` setting are guard settings (`guard: true`, spec p2/31 R49: the platform settings routes refuse a guard key on a PAT), so a platform admin's PAT cannot repoint the relay or open egress. | yes | Rule 4: a platform value is not a sentinel tenant's row |
| C12 | **References.** A config item or setting definition references a credential with `x-kn-ref` (all four members: `type: credentials`, `by: key`, `scope: tenant`, `onDelete: restrict`) and may add `credentialTypes: [...]`. G1 (spec p2/08) refuses a missing credential or one of another type with `400 reference` at the referencing pointer (the detail names the accepted types); G2 refuses deleting a referenced one with `409 IN_USE`. `notify.smtp.credential` (platform scope only, spec p2/07) gets `x-kn-ref` `{type: platform-credentials, by: key, scope: platform, onDelete: restrict, credentialTypes: ["smtp-login"]}`; deleting a platform credential that its platform value names answers `409 IN_USE`. A new package check refuses an `x-kn-ref` to `platform-credentials` from any position a tenant can write (a tenant config type, a tenant-, profile- or user-scope setting definition), so a tenant cannot make the platform open a platform secret for it. | yes | Spec p2/08 G1, G2; p2/31 R9. Today a delete never checks, and the UI only warns that flows naming it will fail (`CredentialsPage.tsx:184`) |

### Reading a secret

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **Read capabilities** are the only way a secret is opened for use (besides rewrap and the test). A capability is code in kn-core (a security path, CODEOWNERS) with: a key, the consumer service, how the credential is chosen (a setting or a field of the consumer's own row, never a caller-supplied name), the accepted types, the scope, and its **destination check**: core reads the consumer's destination from its own source and opens the credential only when it equals the credential's normalized binding properties. It refuses an inactive credential. It returns the properties and a `Secret<T>`, sets `lastUsedAt` at most once a minute, counts `kn_vault_reads_total{capability,outcome}` and audits (C19). There is no generic "read a secret" route. A refusal is `CREDENTIAL_UNAVAILABLE` (missing, inactive, no secret, wrong type, cannot open) or `CREDENTIAL_BINDING_MISMATCH`, with the reason in the log, never the value. A capability may instead be verify-only (spec p3/14 C5, amended 2026-11-09): it takes the material to check and answers `Verified` or `Refused`, never returning the secret, which is zeroized in `core-vault`; only `Verified` sets `lastUsedAt`, counts `outcome="ok"` and audits, and `Refused` counts `outcome="refused"` and writes nothing. | no | Rule 5. Today any handler, and any flow author through `credentialRef`, can decrypt any credential of the tenant |
| C14 | **`notify.smtp`**, the first capability. kn-notify calls core's internal route `POST /internal/vault/capabilities/notify.smtp/reads` (the internal token, `notify.core-call.timeout-ms`). Core opens the platform credential that `notify.smtp.credential` names, if its type is `smtp-login`, `notify.smtp.tls` is `starttls` or `tls` (else `CREDENTIAL_NEEDS_TLS`), and its `host` equals `notify.smtp.host` (else `CREDENTIAL_BINDING_MISMATCH`). The answer carries `Cache-Control: no-store`, the route is tagged so no layer logs its body, and kn-notify deserializes the secret straight into `Secret<T>`. kn-notify connects to the credential's `host`; `starttls` means required STARTTLS (a relay that does not offer it fails); the certificate is verified against `host` with the webpki roots plus the optional bootstrap file `KN_TLS_EXTRA_CA_FILE` (rule 6; for test stacks), and no setting skips verification. It authenticates with AUTH PLAIN or LOGIN as the relay offers, reads the credential per delivery attempt, and keeps the secret only for that attempt. A core timeout, `5xx` or malformed answer is a transient delivery failure (`lastError` `CREDENTIAL_UNAVAILABLE`, spec p2/07's backoff); a refusal is a permanent `FAILED` with its code (spec p2/07 C12's vocabulary; an unknown refusal code counts as `CREDENTIAL_UNAVAILABLE`). With `notify.smtp.tls` `none` and a credential named, the attempt fails `CREDENTIAL_NEEDS_TLS` in kn-notify without calling core, so the secret is never opened; a relay that does not offer STARTTLS fails `TLS_FAILED` (build note B10). | yes (delivery codes) | Spec p2/07 design call 1; a password never crosses a plaintext or unverified session |

### Tests

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Tests are `credential-tests` resources**: `POST /api/credential-tests` with the relationship `credential` answers `201` (with `Location`) and `status` (`PASSED` \| `FAILED`), `code`, `httpStatus` (when an HTTP answer arrived), `durationMs`, `testedAt`, `testedBy`, and copies `status`, `code` and `testedAt` to the credential. A credential the caller cannot see is `404`. Rows refuse edits and deletes, go with their credential when it is deleted, and only the last `vault.tests.keep-per-credential` per credential are kept. A type without a test answers `422 CREDENTIAL_TYPE_NOT_TESTABLE`. A second test of one credential within `vault.test.min-interval-seconds`, or a test past the tenant's `vault.test.max-per-minute`, answers `429 CREDENTIAL_TEST_TOO_SOON` with `Retry-After`. Platform tests are `GET\|POST /api/admin/platform-credential-tests` and `GET …/{id}`, `session-only`. | yes | p2/40: an action is a resource write; outbound calls are budgeted per tenant, not only per credential |
| C16 | **Test codes**: `PASSED` has `code: OK`; `FAILED` has one of `SECRET_MISSING` (no network call), `SECRET_UNAVAILABLE` (the envelope does not open), `TLS_REQUIRED` (the configured transport is plaintext; nothing is sent), `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, `REJECTED` (the destination refused the secret: HTTP `401`/`403`, SMTP `535`), `INSUFFICIENT_ACCESS` (accepted, without the access the type needs), `UNEXPECTED_ANSWER`. A test never stores or answers the destination's body or reply text: it is untrusted and may echo the secret. | yes | Today the SMTP test's message carries the username and an OAuth error quotes 1000 characters of the token endpoint's body into `last_test_error` (`CredentialTestService.java:144-145`; `RC/credential/types/OAuth2AuthorizationCodeCredentialType.java:147-150`) |
| C17 | **Where a test runs**: a type's test is its owner's. Core runs `github-token`'s: `GET {apiBaseUrl}/repos/{repository}` with `Authorization: Bearer <token>` through `kn-egress`; `PASSED` when the answer is `200` and `permissions.push` is `true`, `INSUFFICIENT_ACCESS` when it is `false`. (Assumption to confirm against GitHub with a fine-grained token: `permissions` reflects the token's grant, not only the user's role. Slice 15's connector does not rely on it, and its stand-in models the documented behavior until the check is run: spec p3/15 D6.) kn-notify runs `smtp-login`'s on its internal route `POST /internal/notify/credential-tests` (core sends properties and secret; loopback in `kn serve`): with `notify.smtp.tls` `none` it answers `TLS_REQUIRED` without connecting; else it connects to `host` on `notify.smtp.port` with C14's TLS rules, EHLO, AUTH, NOOP, QUIT, within `vault.test.timeout-ms`; only SMTP `535` is `REJECTED`, any other refusal `UNEXPECTED_ANSWER`. While kn-notify is unreachable (core has no `KN_NOTIFY_INTERNAL_URL`, or kn-notify fails, times out or answers outside its contract) the test answers `503 SERVICE_UNAVAILABLE` with `Retry-After` and records nothing (build note B17). Amended by spec [p4/07](../p4/07-ports-notify.md) C23: the test is a native call of kn-notify's `POST /credential-tests/smtp-login` at its native address. | yes (codes) | Catalog entries join with their engines |
| C18 | **`kn-egress`** (kn-sdk-rust) is the client every call to a tenant-chosen destination uses. It accepts `https` URLs without userinfo, on a port in `net.egress.allowed-ports`. It resolves the host once and refuses unless every address is allowed: each address is checked as itself and, for IPv6, as the IPv4 it embeds (IPv4-mapped `::ffff:0:0/96`, IPv4-compatible `::/96`, NAT64 `64:ff9b::/96` and `64:ff9b:1::/48`, 6to4 `2002::/16`; Teredo `2001::/32` is refused outright) against `net.egress.denied-cidrs`, unless the exact `host:port` is in `net.egress.allowed-hosts`. It connects to a checked address only (no second lookup, so DNS rebinding cannot reach a blocked one), ignores proxy environment variables, verifies TLS against the hostname with the webpki roots plus `KN_TLS_EXTRA_CA_FILE`, follows no redirect (a `3xx` is the answer), enforces connect and total timeouts and the caller's response cap (rule 8), and sends no ambient credentials. A refusal is `DESTINATION_BLOCKED`. The platform relay (`notify.smtp.host`) is operator-chosen and does not use it. | yes (codes) | R9 for every call, not only OAuth's; today the SMTP test reaches any host and port (`CredentialTestService.java:115-150`) |

### Audit, events, UI, limits

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **Audit** (spec p2/11): security `event-types` rows (kn-protocol's catalog, vendored by kn-audit; category `vault`): `vault-credential.created`, `vault-credential.updated` (names the changed attributes), `vault-credential.secret-set`, `vault-credential.secret-cleared` (`reason`: `explicit`, `binding-changed`, `unopenable`), `vault-credential.deleted`, `vault-credential.tested` (status and code), `vault-credential.read` (capability, consumer service, and the acting principal when there is one), and the `platform-credential.*` equivalents. (`credential.*` is identity's password category, `credential.reset`; build note B3.) Reads use spec p2/11's coalescing window: the first read in a window is an entry, and the window closes with an entry carrying `repeats`, per credential, capability and principal, over `vault.read-audit-window-seconds`. An entry never holds the secret; property values are not secret and are recorded. | yes (audit log) | R8; rule 5. Today every resolve is audited, and no write, delete or test is |
| C20 | **Events**: `credentials` changes broadcast `ConfigChanged` like every config type (rule 3) with the item's form, which holds no secret; the computed attributes change nothing there (C2). A consumer caches no secret beyond one operation (one delivery attempt, one sync), so a new or cleared secret takes effect on the next operation with no cache to invalidate. | no | R10; rule 3 |
| C21 | **The vault pages** are seeded `ui-views` rows of spec p2/41's admin blocks: at the setup route `credentials`, the list (name, type, last test, `active`), the generated editor of spec p2/19 with p2/21's write-only secret control (blank, "leave blank to keep"), and a Test action that posts `credential-tests`; platform credentials are a second view, shown to the platform admin. A block the views need and p2/41 lacks is added in kn-sdk-web and kn-shell by this slice. | yes | README design call 8; the inventory row's `ui-route:/:tenantSlug/credentials` |
| C22 | **Limits are settings**: `vault.secret.max-bytes` (256–65536, default 16384, platform), the count quota `quota.credentials` (default 200, platform/tier; `409 QUOTA_EXCEEDED`, spec p2/06's mechanism; build note B5), `vault.test.timeout-ms` (1000–30000, default 10000, platform), `vault.test.min-interval-seconds` (0–3600, default 10, platform), `vault.test.max-per-minute` (1–600, default 30, platform/tier), `vault.tests.keep-per-credential` (1–100, default 20, platform), `vault.read-audit-window-seconds` (60–86400, default 3600, platform); `net.egress.allowed-ports` (platform, default `[443]`), `net.egress.allowed-hosts` (platform; exact `host:port`, default empty; a test stack lists its stand-ins), `net.egress.denied-cidrs` (platform; default `0.0.0.0/8`, `10.0.0.0/8`, `100.64.0.0/10`, `127.0.0.0/8`, `169.254.0.0/16`, `172.16.0.0/12`, `192.0.0.0/24`, `192.0.2.0/24`, `192.168.0.0/16`, `198.18.0.0/15`, `198.51.100.0/24`, `203.0.113.0/24`, `224.0.0.0/4`, `240.0.0.0/4`, `::/128`, `::1/128`, `100::/64`, `2001:db8::/32`, `fc00::/7`, `fe80::/10`, `ff00::/8`). | yes | Rule 1 |
| C23 | **`smtp-login`'s `username` is a property**, not a secret: it names the account and is shown in the platform list. Today it is a secret field. | yes | A login name is not a credential; the password is |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| OAuth 2.0 credential types (`oauth2_client_credentials`, `oauth2_authorization_code`), `credential_oauth_token`, `/api/credential-oauth-tokens`, `authorize-url`, `oauth/complete` | Q6 (Craig, 2026-11-08): they join with their first consumer as a `credential-types` entry plus a refresh job type. Today no token is ever refreshed, client credentials never mint one (CALL_API fails `Credential.NoAccessToken`), and the connect UI is unbuilt | `W/service/credential/CredentialResolverPortAdapter.java:58-61`; `CredentialsPage.tsx:644-649`; 0 requests in 30 days |
| `api_key`, `basic_auth`, `bearer_token`, `custom` | each joins `credential-types` with its consumer: CALL_API (`external-data.call-api`, `later`), external collections, the support module's mailbox HMAC. None has a Phase 3 consumer. **Joined:** `api-key`, `basic-auth` and `bearer-token` with kn-dev spec p6/10 C6 (the api tools' capability `flows.api-operation`) | `CallApiActionHandler.java:381-416`; `RC/storage/ExternalRestStorageAdapter.java:312-344`; `W/controller/MailboxWebhookController.java:215-217` |
| `smtp` (tenant) | a tenant's own relay is Phase 5 (`notify.tenant-email-settings`, a `providers` entry); this slice's `smtp-login` is the platform relay's | `W/service/email/DefaultEmailService.java:409-424` |
| `stripe` and module reads of declared credentials (`GET /api/modules/self/credentials/{name}`) | Phase 4: a module's types join through its package, and its reads become a capability kind declared in its manifest (D2) | `W/module/ModuleCredentialService.java:134-163` |
| Provider templates (salesforce, slack, github, stripe, google) | a type's schema defaults do the job (`github-token`'s `apiBaseUrl`) | `RC/credential/CredentialTemplateRegistry.java:21-23` |
| `POST /api/credentials/test` (testing an unsaved credential) | save, then test: an unsaved test sends a secret to any host with no row, no binding and no audit | `CredentialController.java:138` |
| `GET /api/credentials/templates`, `/types` | the `credential-types` catalog (C1) | `CredentialController.java:90`, `:106` |
| `display_name` as a separate required label | kept as the optional `displayName`; the name is the key | `MIG/V1__baseline.sql:497` |
| `environment.credential_ref` (remote promotion) | promotion is plan/apply and the git workflow (specs p2/31, p2/37) | `W/service/RemotePromotionClient.java:197-211` |
| The per-pod resolve cache (300 s) | C20: no secret cache | `CredentialResolverImpl.java:55` |
| Writers that bypass the vault (`TenantEmailSettingsController`'s raw SQL; mailbox secrets as malformed `custom` rows) | reference bugs: every write goes through the `credentials` routes (C3, C4) | `W/controller/TenantEmailSettingsController.java:142`, `:150`; `W/service/mailbox/MailboxSecretService.java:56`, `:114` |
| Inline secrets in step or collection config (the `bearerToken` fallback, auth headers in HTTP callout steps) | rule 5: a secret is only a vault credential, named by reference | `ExternalRestStorageAdapter.java:341` |
| Decrypting today's `enc:v1` secrets in the vault | Phase 7's importer opens them with `core_protection::legacy::open_enc_v1` (spec p2/21) and writes through the vault's routes; it also maps today's free-text names (`varchar(200)`) onto C2's grammar (lowercased, other characters to `-`, a numeric suffix on a clash) and lists each change | spec p2/21 Annex A table |

## 5. Open questions

None for Craig: Q5 and Q6 (README → Decisions) settle the product calls. Design calls this spec
makes, open to review:

- **D1. `github-token` ships here, with its test and `kn-egress`.** The tenant scope needs one real
  type to be built and tested end to end, Q5 chose this one, and the outbound guard is shared by
  14, 15 and later callouts, so it is reviewed once with the vault. Slice 15 adds only the
  connector and its `config.git` capability, whose destination check is the credential's own
  `repository` (README row 15). A passing GitHub test needs 15's stand-in; until then it is a
  kn-core integration test against a local HTTPS server whose CA is `KN_TLS_EXTRA_CA_FILE` and
  whose `host:port` is in `net.egress.allowed-hosts`.
- **D2. Capabilities are code, not data.** A capability decides who receives a plaintext secret,
  so each is a reviewed security change, not a row an admin can add. Phase 4 generalizes it: a
  module manifest declares its credential reads, consent approves them, and core serves only
  those.
- **D3. The internal token stays the gate for `notify.smtp` until Phase 4.** Every holder of
  `KN_INTERNAL_TOKEN` (edge, identity, notify) could call the route. The edge never forwards
  `/internal/**` from outside (spec p1/10), the route answers only the one credential the platform
  setting names and only for the relay host that setting names, and Phase 4's per-caller
  credentials (spec p2/07) restrict it to kn-notify.
- **D4. A secret is bound to its destination, not to a set of readers.** Binding (C7) closes the
  "edit the host, then test" path for every type with one rule, where per-credential reader lists
  would need a policy per consumer. What binding cannot cover (someone with the right to set a
  secret repointing a consumer) is C10's PAT consent and `MANAGE_CREDENTIALS`.
- **D5. `VIEW_CREDENTIALS` reads credentials, as its catalog entry says.** Standard User holds it
  today (spec p2/41), so a member sees names, types and properties, never a secret. Testing is a
  write (`MANAGE_CREDENTIALS`): it makes an outbound call and changes the credential's last test.

## 6. Test map

### Black-box (`acceptance/automation/tests/credentials.spec.ts`, `forSlice('p3/05')`)

| Rule | Test |
|---|---|
| R2, C1 | `credentials.spec.ts › the credential-types catalog lists github-token and smtp-login with their schemas` |
| R1, R3, C2, C3 | `credentials.spec.ts › a saved secret is never served on any read path` |
| C3 | `credentials.spec.ts › secret is not a readable field` |
| C3, C4 | `credentials.spec.ts › the tree export holds the credential by name without its secret` |
| C3 | `credentials.spec.ts › a refused secret is reported at its pointer without echoing it` |
| C2, C7 | `credentials.spec.ts › properties outside the type's schema are refused at their pointer` |
| C8 | `credentials.spec.ts › a platform-only type is refused in a tenant` |
| C8 | `credentials.spec.ts › the credential type cannot change after create` |
| R4, C4 | `credentials.spec.ts › an update without a secret keeps it` |
| C4 | `credentials.spec.ts › the same secret again is a new write` |
| C7 | `credentials.spec.ts › changing a binding property without a new secret clears the secret` |
| C4 | `credentials.spec.ts › secret null clears the secret` |
| R5, C15, C16 | `credentials.spec.ts › a test without a secret fails SECRET_MISSING and is recorded` |
| R9, C17, C18 | `credentials.spec.ts › a test whose destination is private fails DESTINATION_BLOCKED` |
| C15 | `credentials.spec.ts › a second test inside the cooldown is 429 CREDENTIAL_TEST_TOO_SOON` |
| C15 | `credentials.spec.ts › credential tests refuse edits and deletes` |
| R1 | `credentials.spec.ts › credential names are unique per tenant` |
| R6, C9 | `credentials.spec.ts › a member can read credentials but not write or test them` |
| R7, C15 | `credentials.spec.ts › another tenant's credentials are invisible` |
| C11 | `credentials.spec.ts › a platform admin keeps a write-only SMTP login` |
| C8, C11 | `credentials.spec.ts › a tenant-only type is refused as a platform credential` |
| C11 | `credentials.spec.ts › a tenant admin cannot reach platform credentials` |
| C14, C16, C17 | `credentials.spec.ts › a platform SMTP test over a plaintext relay fails TLS_REQUIRED` (every stack runs `notify.smtp.tls none`, spec p2/07) |

### Internal (unit and integration tests)

The kn-core integration tests live in `kn_core::authz_it::vault` (`core-vault` is pure: sealing and the type catalog), next to the record routes they drive.

| Rule | Test | Where |
|---|---|---|
| C5 | `core_vault::seal::tests::vectors` (kn-protocol's `vault-envelope-vectors.json`: key, nonce, AAD, envelope bytes) | kn-core |
| C5 | `core_vault::seal::tests::a_copied_envelope_fails_to_open` (another credential, another tenant, platform ↔ tenant, another type) | kn-core |
| C5, C7 | `core_vault::seal::tests::a_changed_binding_fails_to_open`, `::normalization_vectors` (host case and trailing dot, URL default port and slash) | kn-core |
| C3, C4 | `kn_core::authz_it::vault::the_secret_reaches_no_stage_event_history_audit_or_log` (a canary through create, update, test, delete; grep the outbox, `KELTA_RECORDS`, config versions, the audit queue, captured logs and spans) | kn-core integration |
| C3 | `kn_core::authz_it::vault::secret_errors_carry_no_value_or_schema_detail` (wrong type, too long, pattern miss) | kn-core integration |
| C4 | `kn_core::authz_it::vault::no_generic_read_selects_credential_secret` (the query engine and the items API over every table) | kn-core integration |
| C3, C4 | `kn_core::authz_it::vault::apply_that_changes_a_description_keeps_the_secret`, `::the_item_schema_has_no_secret` (package check P10 over the published schema) | kn-core integration |
| C1 | `core_metadata::loader::tests::a_changed_binding_set_is_refused`, `core_vault::types::tests::a_changed_binding_set_is_refused`, `core_vault::types::tests::an_unsupported_format_is_refused_at_its_pointer`, `core_modules::contributors::credentials::tests::a_packaged_type_with_an_unsupported_format_is_refused`, DB test `authz_it::module_installs::credential_reads::a_packaged_type_with_an_unsupported_format_is_refused` | kn-core |
| C6 | `kn_core::protection::it::status_counts_vault_rows_per_kid`, `::rewrap_reseals_vault_rows_without_touching_secret_updated_at`, `::clear_removes_only_an_unopenable_vault_secret`, `::rewrap_reaches_platform_and_decommissioned_rows` | kn-core integration |
| C7 | `kn_core::authz_it::vault::a_plan_that_changes_a_binding_property_is_destructive` (with and without a secret set) | kn-core integration |
| C8 | `kn_core::authz_it::vault::a_plan_that_changes_the_type_is_a_replace` | kn-core integration |
| C9 | `kn_core::authz_it::vault::apply_without_manage_credentials_refuses_a_credentials_step`, `::view_credentials_reads_and_cannot_test` | kn-core integration |
| C10 | `kn_core::authz_it::vault::a_pat_needs_consent_to_set_clear_or_rebind`, `::a_pat_may_change_a_description_and_test` | kn-core integration |
| C11 | `kn_edge_core::policies::pat_and_missing_amr_are_refused_on_session_only`; `kn_core::authz_it::vault::platform_credentials_refuse_a_pat_in_core_too`; `core_settings::seed::tests::notify_smtp_and_egress_settings_are_guards` | kn-edge, kn-core |
| C12 | `core_metadata::guards::tests::a_referenced_credential_cannot_be_deleted` (a fixture config type with an `x-kn-ref`), `::a_reference_to_another_type_is_400_reference`; `kn_core::authz_it::vault::a_platform_credential_named_by_notify_smtp_credential_is_in_use`; `core_metadata::checks::tests::a_tenant_position_cannot_reference_platform_credentials`, `core_settings::definitions::tests::a_tenant_setting_cannot_reference_platform_credentials` | kn-core |
| R8, R11, C13 | `kn_core::authz_it::vault::reads_only_the_credential_its_setting_names`, `::refuses_another_type`, `::refuses_an_inactive_credential`, `::refuses_a_destination_mismatch`, `::sets_last_used_at_at_most_once_a_minute` | kn-core |
| R10, C14, C20 | `kn_notify::delivery::it::smtp_auth_uses_the_vault_credential` (an SMTP test server with STARTTLS and AUTH), `::tls_none_never_sends_auth`, `::starttls_not_offered_fails`, `::a_bad_certificate_fails`, `::a_core_timeout_is_transient`, `::a_refusal_is_permanent_with_its_code`, `::a_rotated_secret_is_used_on_the_next_attempt` | kn-notify integration |
| C14 | `kn_core::authz_it::vault::notify_smtp_answer_is_no_store_and_unlogged`; `kn/tests/notify.rs › notify_reads_its_smtp_credential_through_the_loopback_listener` | kn-core; kn integration |
| C15, C17 | `kn_core::authz_it::vault::github_token_test_passes_against_a_local_https_server`, `::push_false_is_insufficient_access`, `::a_401_is_rejected`, `::the_answer_body_is_never_stored`, `::an_unopenable_secret_is_secret_unavailable`, `::the_tenant_test_budget_is_enforced`, `::platform_smtp_tests_run_through_kn_notify`, `::an_smtp_test_without_kn_notify_is_unavailable` (`503`, no row) | kn-core integration |
| C9, C15 | `kn_core::authz_it::vault::a_test_runs_only_where_an_update_is_admitted` (a test takes the record update admission a `PATCH` takes) | kn-core integration |
| C17 | `kn_notify::credential_test::it::smtp_login_test_codes` (passed, `REJECTED` on 535, `TLS_REQUIRED`, `TLS_FAILED`, `TIMEOUT`) | kn-notify integration |
| R9, C18 | `kn_egress::tests::refuses_denied_cidrs_after_resolution`, `::refuses_ipv4_embedded_in_ipv6` (mapped, compatible, NAT64, 6to4, Teredo), `::connects_to_the_checked_address_only` (a resolver that answers differently the second time), `::ignores_proxy_environment`, `::verifies_tls_with_extra_ca_only`, `::refuses_userinfo_and_other_ports`, `::follows_no_redirect`, `::http_is_refused`, `::caps_the_response`, `::times_out_connect_and_total`, `::allowed_hosts_bypass_only_the_listed_host_and_port` | kn-sdk-rust |
| R8, C19 | `kn_core::authz_it::vault::secret_writes_clears_deletes_and_tests_are_audited`, `::capability_reads_are_audited_once_per_window_with_repeats` | kn-core integration |
| C21 | `kn_core::authz_it::views::the_vault_views_validate` | kn-core |
| C22 | `kn_core::authz_it::vault::quota_credentials_is_quota_exceeded`, `::an_oversized_secret_is_refused` | kn-core integration |
| C23 | `kn_notify::credential_types::smtp_login_username_is_a_property` | kn-notify |

The `metadata-contract/` suite iterates every registered config type and catalog, so
`credential-types`, `credentials` and `credential-tests` are checked there by rule, the round trip
included (its count moves with the Phase 3 gate list, slice 16).

## 7. Contracts touched

kn-protocol (spec text here until Craig approves; then one kn-protocol PR):

- `schemas/config/types/credentials.v1.schema.json` (the item): `name`, `displayName`,
  `credentialType` (`x-kn-ref` as C2, `x-kn-immutable`), `description`, `active`, `properties`
  (`x-kn-schema-from` `{ref: "credentialType", pointer: "/propertiesSchema"}`). No `secret`.
- `schemas/vault/credential.v1.schema.json` (the `credentials` and `platform-credentials`
  resources): the item's attributes, the computed attributes (C2) as `readOnly`, and `secret`
  (`writeOnly`, nullable, validated by the type's `secretSchema`) in the input only.
- `schemas/vault/credential-type-schema.v1.schema.json` (C1): the subset a `propertiesSchema` or
  `secretSchema` uses, with `x-kn-secret-binding` allowed on a property of `propertiesSchema`;
  `schemas/config/types/credential-types.v1.schema.json` is the catalog's config type.
- Annotations: `x-kn-ref` gains the optional `credentialTypes` (string array, only when `type` is
  `credentials` or `platform-credentials`); `x-kn-secret-binding` (boolean).
- `schemas/vault/credential-test.v1.schema.json` (`credential-tests` and `platform-credential-tests`, with the code list).
- `schemas/internal/vault-capability-read.v1.schema.json` (request: empty object; answer:
  `credential` (name), `credentialType`, `properties`, `secret`; or an error with `code`
  `CREDENTIAL_UNAVAILABLE`, `CREDENTIAL_NEEDS_TLS` or `CREDENTIAL_BINDING_MISMATCH`) and
  `schemas/internal/notify-credential-test.v1.schema.json` (request: `properties`, `secret`;
  answer: C16's `status`, `code`, `durationMs`).
- `schemas/vault/envelope-vectors.json` (C5).
- `openapi`: generic config CRUD for `/api/credentials…`; `GET /api/credential-types[/{id}]`;
  `GET|POST /api/credential-tests`, `GET /api/credential-tests/{id}`;
  `GET|POST /api/admin/platform-credentials`, `GET|PATCH|DELETE /api/admin/platform-credentials/{id}`,
  `GET|POST /api/admin/platform-credential-tests`, `GET /api/admin/platform-credential-tests/{id}`
  (all `session-only`); internal `POST /internal/vault/capabilities/{key}/reads` and kn-notify's
  `POST /internal/notify/credential-tests`. Every route `x-kn-caller` as spec p2/40.
- Route tag `session-only` and kn-edge's policy `pat-no-session-only`.
- `errors.yaml`: constraint `credentialTypeNotAllowed` (400); `CREDENTIAL_TYPE_NOT_TESTABLE` (422),
  `CREDENTIAL_TEST_TOO_SOON` (429); kn-notify's delivery codes `CREDENTIAL_NEEDS_TLS`,
  `CREDENTIAL_BINDING_MISMATCH`.
- `credential-types` entries:
  - `github-token` (core): `propertiesSchema` `apiBaseUrl` (`format: uri`,
    `^https://[^/@?#]+(/[^?#]*)?$`, default `https://api.github.com`, binding) and `repository`
    (`^[A-Za-z0-9][A-Za-z0-9-]{0,38}/(?!\.\.?$)[A-Za-z0-9._-]{1,100}$`, binding); `secretSchema`
    `token` (string, 1–255).
  - `smtp-login` (kn-notify's package): `propertiesSchema` `host` (hostname, binding) and
    `username`; `secretSchema` `password` (string, 1–1024).
- Settings (C22) in core's package, `guard: true` on C11's settings; security `event-types` rows
  (C19); `notify.smtp.credential`'s definition gains its `x-kn-ref` (C12).
- Bootstrap: `KN_TLS_EXTRA_CA_FILE` (optional, kn-core and kn-notify `ServiceVars`; declared in
  `kn::DECLARED_VARS`).

## 8. Docs to update

kn-core `CLAUDE.md` (crate map: `core-vault`; security paths: sealing, capabilities), `docs/vault.md`
(types, binding, capabilities), `docs/runbooks/field-keys.md` (vault rows in `status`, `rewrap` and
`clear`), `docs/errors.md`; kn-sdk-rust `CLAUDE.md` (the `kn-egress` row); kn-edge `CLAUDE.md`
(`session-only`); kn-notify `CLAUDE.md` and its delivery codes; kn-dev `CLAUDE.md` (the `kn`
section: the capability route on the loopback listener, `KN_TLS_EXTRA_CA_FILE`; rule 10's security
path list gains the vault's sealing and capabilities and `kn-egress`); spec p2/21 Annex A's domain
table (adds `kn-core/vault/v1`) and spec p2/31 R18's destructive list (adds C7's binding change),
each with a pointer here; `inventory/features.yaml` `core.tenancy.credentials-vault` (green when
built); this status line.

## 9. Review

The reviewer bot's findings (kn-dev#419 comment 6725749198) and where each is answered:

| Finding | Answer |
|---|---|
| B1 `secret` in the item schema; apply nulls every secret; no extraction point | C3 (input schema only), C4 (extraction at the route's entry, apply keeps the secret); tests `::apply_that_changes_a_description_keeps_the_secret`, `::the_item_schema_has_no_secret` |
| B2 SMTP AUTH over plaintext or a downgraded, unverified session | C14 (required STARTTLS, verified certificate, `KN_TLS_EXTRA_CA_FILE`), C17 (`TLS_REQUIRED` without connecting) |
| B3 `kn-egress` bypassable through IPv4 embedded in IPv6, undefined ranges, proxies, TLS | C18, C22 (exact ranges, embedded IPv4, no proxy, TLS verification, ports) |
| M1 statuses against platform conventions | C3 (`400` codes, `INVALID_QUERY`), C8 (`400 immutable`, `replace`), C12 (`400 reference`); the cases assert `400` |
| M2 errors as a leak path; equality oracle | C3 (static detail), C4 (every secret is a write); canary cases for a wrong type and a long value |
| M3 the PAT refusal had no mechanism; guard settings | C11 (`session-only`, `pat-no-session-only`, guard settings) |
| M4 binding overstated against a PAT | C10 (PAT consent), D4 |
| M5 binding enforced only by the consumer | C13 (core's destination check), C14, D1; README row 15 aligned |
| M6 rotation and envelope under-specified | C1 (binding set frozen), C5 (AAD encoding, JCS, `kid`, codec, vectors), C6 (`clear`), C16 (`SECRET_UNAVAILABLE`), §8 (p2/21 Annex A) |
| M7 missing cross-repo contracts; transient failures; confused deputy | §7 internal schemas; C14 (`no-store`, unlogged, transient vs permanent); C12 (package check) |
| M8 outbound abuse limited only per credential; ports | C15 (`vault.test.max-per-minute`), C18 and C22 (`allowed-ports`) |
| M9 the page, `active`, `display_name` dropped | C21; C2 and R11 (`active`); C2 and §4 (`displayName`) |
| m1 `x-kn-ref` members; scope of `notify.smtp.credential` | C12 |
| m2 audit entries are `event-types`; window shape | C19 |
| m3 R18 is closed; the plan reads the annotation | C7, §8 |
| m4 where computed attributes live; test rows on delete | C2, C15 |
| m5 URL userinfo, `..` in repository, host normalization | §7 patterns, C7 normalization, C18 |
| m6 test statuses and coverage | cases: `404` across tenants, `localhost` and a private address, `secretUpdatedAt: null` defined in C2, delete status checked, the platform test case |
| m7 citations, design call 4, module types now, SMTP username | header and C5 paths; Definition of done; C1; C23 |
| m8 `GET` by id for platform tests | C15, §7 |
| m9 `permissions.push` unverified; Phase 7 names | C17 (assumption), §4 |

## 10. Build notes

Design calls the build made where the spec left a question open; each is reflected in the text
above.

- **B1.** `credentials.credentialType`'s `x-kn-ref` has `scope: tenant`: `credential-types` is a
  tenant read-only catalog collection like `permissions` and `event-types`, whose rows come from
  core's and the system modules' packages.
- **B2.** Contract paths: `schemas/vault/` (resource, test, type-schema subset, envelope vectors)
  instead of `schemas/resources/`, `schemas/catalogs/` and `fixtures/`. A published config type
  embeds no `$ref` (kn-protocol's compound rule), so `credential-types`' `propertiesSchema` and
  `secretSchema` are JSON fields whose description names the subset schema; core validates them
  at package install.
- **B3.** Audit event types are `vault-credential.*` (category `vault`): `credential.*` already
  names identity's password events (`credential.reset`). Both `*.read` entries are coalesced.
- **B4.** `kn-egress`: an exact `host:port` of `net.egress.allowed-hosts` skips both the port and
  the address check for that destination only (a test stack's stand-in on its own port). The
  local-use NAT64 prefix `64:ff9b:1::/48` has no fixed prefix length, so its embedded IPv4 is
  checked at every RFC 6052 position (/48 to /96). The lookup counts toward the total timeout,
  and no connection is pooled past one call.
- **B5.** `vault.max-credentials` is the existing count quota `quota.credentials` (spec p2/06),
  answering `409 QUOTA_EXCEEDED` like every count quota, instead of a new `422 LIMIT_EXCEEDED`.
- **B6.** A secret member the type's `secretSchema` does not name is reported at
  `/data/attributes/secret`, never at a pointer that names it: the name is caller input and may
  be the secret itself pasted as a key.
- **B7.** Platform tables (`platform_credential*`) have RLS enabled and forced with no policy, the
  platform-table convention (only `kn_platform` in a `PlatformTx` reaches them), rather than "no
  RLS". `platform_credential_test_budget` is keyed by a uuid with a unique always-true
  `singleton` column, since a defaulted non-uuid key breaks the id convention. Every side table
  carries `created_at`.
- **B8.** `credential.credential_type` has no database foreign key to `credential_type.key`
  (catalog keys are not the uuid primary key); the `x-kn-ref` reference guard restricts it, the
  metadata loader's removal of a catalog entry included.
- **B9.** `name` and `credentialType` are both `x-kn-immutable`, as kn-protocol's config type
  schema says; a rename is a delete and a create (a new secret).
- **B10.** kn-notify delivery: a core timeout, `5xx` or malformed capability answer is transient
  (`CREDENTIAL_UNAVAILABLE`, retried); an unknown refusal code is a permanent
  `CREDENTIAL_UNAVAILABLE`; `notify.smtp.tls none` with a credential fails `CREDENTIAL_NEEDS_TLS`
  before core is called; STARTTLS not offered is `TLS_FAILED`. The relay error mapping, which
  had swapped its codes, now reads: connection errors `CONNECTION_FAILED`, client and response
  errors `RELAY_PROTOCOL`, handshake failures `TLS_FAILED`.
- **B11.** kn-notify's `smtp-login` test sends EHLO, AUTH, NOOP, QUIT (the SMTP client's
  connection test); only `535` is `REJECTED`, any other SMTP status `UNEXPECTED_ANSWER`.
- **B12.** `x-kn-schema-from` supplies the schema to the item form and validates no values, so the
  C2 properties check is the vault's own validator stage (`vault-rules`) on every write path,
  config apply included. It runs after base field validation, so a request with a base field
  error reports that error first and no secret error.
- **B13.** `meta.secretCleared: true` answers every write that removed a stored secret: an
  explicit `secret: null` as well as C7's binding change. A rebind that brings a new secret
  audits only `secret-set`. The plan compares binding values after C7's normalization, so
  `Example.COM.` → `example.com` is no destructive step.
- **B14.** The computed attributes follow sparse fieldsets: `fields[credentials]` that names none
  of them answers none.
- **B15.** A credential-type entry a package drops is kept as `Orphaned` by the metadata loader,
  never deleted, so a credential that references it never dangles.
- **B16.** A credential test takes the record-level update admission a `PATCH` of that credential
  takes (spec p2/24), shared with the record pipeline (`core_api::records::admit_update`), so a
  caller who may not update a credential cannot test it, spend the tenant's budget or move its
  `lastTest*`. `422 CREDENTIAL_TYPE_NOT_TESTABLE` is checked before the cooldown and the budget, and
  a `429` rolls back, so neither spends anything. Test rows are written by the vault's store, like
  the other log collections, not through the record pipeline.
- **B17.** Core reaches kn-notify's test route at the optional bootstrap value
  `KN_NOTIFY_INTERNAL_URL` (`kn serve`: the loopback listener; split: kn-notify's internal
  listener), with its own deadline (`timeoutMs` + 5 s), no redirect and a 4 KiB answer cap. A
  code outside `credential-test.v1`'s list is recorded `UNEXPECTED_ANSWER`.
- **B18.** The platform routes refuse any caller whose `amr` is not `oidc` with `403 FORBIDDEN` in
  core as well as at the edge; platform tests record `testedBy: null`. The capability's read audit
  actor is the system, the consumer kn-notify; a read window outlives its credential's delete.
- **B19.** `kn protection clear` gains `--credential <id>` with `--tenant <slug>` or `--platform`
  (same refusals as a field, audit `*.secret-cleared` with `reason: unopenable`); `status --json`
  adds the vault line form of kn-protocol `metadata/protection-status-line.v1`. Protection reads
  each binding from the embedded credential types; an unknown type is reported unreadable and
  never rewrapped.
- **B20.** The setup routes `core.credentials*` require `MANAGE_CREDENTIALS` (a setup row lists
  setup-grade permissions only); a `VIEW_CREDENTIALS` holder reads through the API.
  `core.platform-credentials` requires `MANAGE_TENANTS`.
- **B21.** The editor is one block, `kn.credential-editor`, built from the type's
  `propertiesSchema` and `secretSchema` (each secret member p2/21's write-only control: blank keeps,
  Clear sends `null`), for both `credentials` (the tenant's new and detail views) and
  `platform-credentials`; it offers only types whose `scopes` hold the resource's scope. A new
  type needs no UI code. The test action is `core.credentials.test`; the platform list is
  `kn.platform-credentials`.
- **B22.** `kn serve` (kn-dev): `kn_core::service` takes `config::Outbound`, whose `egress_roots`
  are read once in `config_from` from `KN_TLS_EXTRA_CA_FILE` (a bad file is reported once, by
  core's reader, though kn-notify reads it too) and whose `notify_internal_url` is the loopback
  listener. `kn::DECLARED_VARS` takes `kn_core::config::VARS` in place of `kn`'s own
  `KN_NOTIFY_INTERNAL_URL` entry; kn-core and kn-identity both declare that name, which kn-config
  allows across services, and `kn serve` still refuses an explicit value (`78`). kn-notify's relay
  roots are `kn_egress::Roots`: lettre takes no rustls `ClientConfig`, so kn-notify adds
  `Roots::extra()` to lettre's webpki roots. The split stack's `KN_NOTIFY_INTERNAL_URL` for
  `kn-core` is a new Phase 3 overlay, `compose/overlays/split.p3.yaml`, not `compose/overlays/split.p2.yaml`: a
  released Phase 2 kn-core refuses the unknown name. `kn/tests/notify.rs ›
  notify_reads_its_smtp_credential_through_the_loopback_listener` runs a STARTTLS relay with
  kn-notify's test-only CA (`kn/tests/fixtures/`).
