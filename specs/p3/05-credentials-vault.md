# P3.05 — Credentials vault: `credential-types`, `credentials`, platform credentials, read capabilities

> **Status:** ⚪ Draft (2026-11-08). Security slice: the reviewer bot reviews this spec, and its code
> PRs touch security paths (the vault's sealing, its read capabilities, `kn-egress`).
> **Repos:** kn-core (the `credential-types` catalog, the `credentials` config type, platform
> credentials, sealing, read capabilities, the test action, the `github-token` type), kn-sdk-rust
> (new crate `kn-egress`: the outbound guard), kn-notify (SMTP authentication through the vault,
> the `smtp-login` type's test), kn-protocol (schemas, as spec text until Craig approves), kn-dev
> (`kn` wiring, `acceptance/automation/`) · **Extractor session:** the Phase 3 planner session,
> 2026-11-08 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`, `UI/` = `kelta-ui/app/src/`. "Spec p1/NN" and "spec p2/NN" are earlier slices;
their terms (`TenantTx`, `PlatformTx`, `ConfigChanged`, package, natural key, config type, tree,
plan/apply, outbox, `Secret<T>`, key ring, `kid`) are used as defined there. Design call 4 of
[`README.md`](README.md) and Decisions Q5 and Q6 apply.

## 1. Scope

Inventory rows: `core.tenancy.credentials-vault`. Carried from Phase 2: SMTP authentication through
a vault credential (spec p2/07 design call 1, `notify.smtp.credential`) and secret references as
`x-kn-ref` to `credentials` (spec p2/08).

Today a tenant keeps the secrets its integrations need (API keys, basic-auth logins, OAuth clients)
in typed, encrypted credentials, tests them, and names them from flows, external-data calls and
modules (7 tenants, 14 credentials, no requests in 30 days). Kelta Next keeps that job and makes
every secret write-only:

- **`credential-types`**: a read-only catalog of what can be stored: each type's non-secret
  `propertiesSchema`, write-only `secretSchema`, which properties bind the secret to its destination,
  the scopes it may be used in, and its test. Entries join with their consumers (README → Definition
  of done). This slice ships two: `github-token` (tenant; a fine-grained personal access token for
  one repository, Q5; slice 15's git connector consumes it) and `smtp-login` (platform; kn-notify's
  SMTP authentication).
- **`credentials`**: a tenant config type. Its name, type, description and properties are in the
  tenant's tree like any config; its secret is not. The secret is written through the attribute
  `secret`, sealed with the key ring of spec p2/21 under its own key domain, and never served,
  logged, exported, evented or versioned.
- **Platform credentials** (`/api/admin/platform-credentials`): the same shape for the platform
  admin, in a platform table, for values the operator configures (the platform SMTP relay's login).
- **Read capabilities**: the only way a secret leaves the vault. A closed, reviewed list in
  kn-core: each capability names its consumer, the credential it may read and the types it accepts.
  This slice adds `notify.smtp`; slices 14 and 15 add theirs with their review.
- **Tests**: `POST /api/credential-tests` (and the platform route) runs the type's test and keeps
  the result.
- **`kn-egress`** (kn-sdk-rust): the one outbound guard for calls to a destination a tenant chose
  (a test now; slice 15's GitHub calls, later callouts): blocked private ranges, HTTPS only, no
  redirects, pinned DNS answers, enforced timeouts and size caps.

It moves no gate suite. Its cases are `acceptance/automation/tests/credentials.spec.ts`
(`forSlice('p3/05')`), which the Phase 3 gate runs.

### Terms

| Term | Meaning |
|---|---|
| credential | A `credentials` row (tenant) or a `platform-credentials` row (platform): a name, a type, properties and at most one secret. |
| properties | The non-secret part, validated by the type's `propertiesSchema`. In the tree. |
| secret | The write-only part, validated by the type's `secretSchema`. Only in the vault. |
| binding properties | The properties a type marks `x-kn-secret-binding` (a destination: a host, a base URL, a repository). The sealed secret is bound to their values. |
| capability | A reviewed read path: consumer, how the credential is chosen, accepted types. |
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
| R9 | A call to a credential's destination goes through an outbound guard with connect and total timeouts and a response cap. Today only the OAuth token calls do. | `RC/credential/types/OAuthTokenEndpointClient.java:21-23`, `:35-40` |
| R10 | A change to a credential reaches every pod, so no pod keeps using an old secret. | `W/listener/CredentialEventPublisher.java:23-75`; `CredentialResolverImpl.java:55` (a 300 s cache) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`credential-types` is a catalog**, not Java classes: `key`, `displayName`, `description`, `owner` (`core` \| `module:<id>`), `scopes` (`tenant`, `platform`), `propertiesSchema`, `secretSchema`, `testable`, `since`. A module adds types in its package (Phase 4). Read-only to tenants (`403`/`405` on writes). | yes | ROADMAP → Catalogs; rule 1 |
| C2 | **`credentials` is a config type** with natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`, the grammar `notify.smtp.credential` already uses), `credentialType` (`x-kn-ref` to `credential-types` by `key`; JSON:API forbids an attribute named `type`), `description`, `properties` (`x-kn-schema-from` the type's `propertiesSchema`, so its annotations, `x-kn-env` included, apply), and the write-only `secret`. Computed, read-only, never in the tree: `secretSet`, `secretUpdatedAt`, `secretUpdatedBy`, `lastTestedAt`, `lastTestStatus`, `lastTestCode`, `lastUsedAt`. | yes | Spec p2/08 (secret references), p2/20 R7, p2/31 R9 |
| C3 | **The secret is write-only.** `secret` is an object validated by the type's `secretSchema` (errors at `/data/attributes/secret/<name>`). It is in the input and never in an answer: not in attributes (sparse fieldsets included), `meta`, errors, `_history`, config versions or diffs, events, the audit log's data, logs, traces, the tree, bundles or plans. `secret: null` clears it. An update without `secret` keeps it. A secret is replaced whole, never merged. The SDK's input type has `secret`, its read type does not; the generated editor (spec p2/19) renders it with p2/21's write-only control (blank, "leave blank to keep"). | yes | Rule 5; spec p2/21 R7 and the SDK's `writeOnly` rule. Today the API masks, but the entity holds the value |
| C4 | **Storage.** The secret is not a field of the config row. It is a row of a separate tenant table `credential_secret (tenant_id, credential_id, envelope bytea, kid, updated_at, updated_by)` under RLS, read by no generic path, written by the `credentials` store step only. The config item (and so the tree, the plan's digest and P10) never holds it. | no | P10 (spec p2/08): no secret position in a config item |
| C5 | **Sealing**: AES-256-GCM in the envelope of spec p2/21 Annex A with the magic `KV`, under a new domain of `KELTA_ENCRYPTION_KEY`: HKDF salt `kn-core/vault/v1`, info `aes-256-gcm` ‖ scope byte (`00` tenant ‖ tenant UUID, `01` platform). The AAD binds `KN-VAULT` ‖ `00`, envelope version, `kid`, scope, tenant UUID (zeros for platform), credential UUID, the type key, and the SHA-256 of the canonical JSON of the binding properties. A copied envelope, another credential's secret, or a secret whose destination changed underneath it fails to open. The plaintext is the canonical JSON of `secret`, at most `vault.secret.max-bytes`. | no | Spec p2/21 R3, R18 (one AEAD, context-bound); Annex A "a new domain is added here". Today `enc:v1` has no key id, no binding and no rotation (`RC/crypto/EncryptionService.java:22-25`, `:63-66`) |
| C6 | **Rotation.** Vault envelopes join `kn protection status` (rows per `kid`, `scope: vault`) and `rewrap` (re-sealed under the current key with a fresh nonce; `secretUpdatedAt`, versions and events unchanged), in a `TenantTx` per tenant and one labelled `PlatformTx` for platform rows. | no (operator) | Spec p2/21 Annex C: one ring, one runbook |
| C7 | **Binding.** A type marks destination properties `x-kn-secret-binding: true` (`github-token`: `apiBaseUrl`, `repository`; `smtp-login`: `host`). A write that changes a binding property without supplying `secret` clears the secret and answers `meta.secretCleared: true`; a plan step that does so is `destructive` (spec p2/31 R18). So whoever may edit a credential still cannot send its secret somewhere new without knowing it. | yes | Today an admin who cannot read a secret can point it at their own host and test it |
| C8 | **The type is fixed at create**: changing `credentialType` answers `422 CREDENTIAL_TYPE_IMMUTABLE` at `/data/attributes/credentialType`. A type whose `scopes` lack the row's scope answers `422 CREDENTIAL_TYPE_NOT_ALLOWED` there. | yes | One shape per row; a reference that accepts a type stays true |
| C9 | **Permissions, enforced in core.** Reading `credentials` and `credential-tests` needs `VIEW_CREDENTIALS` or `MANAGE_CREDENTIALS` (the type's `readPermission`, data; spec p2/04); create, update, delete and test need `MANAGE_CREDENTIALS` (`writePermission`). A plan or export that covers `credentials` needs the read, an apply that writes them the write (spec p2/31 R11). A PAT may write credentials (CI provisioning is a job); C7 keeps a stolen one from exfiltrating. Today the backend checks neither permission, and every viewer sees the Test button. | yes | Spec p2/04's catalog: `VIEW_CREDENTIALS` "See stored credentials' names and metadata, never their secrets", `MANAGE_CREDENTIALS` "Create, rotate and delete stored credentials"; reference finding (R6) |
| C10 | **Platform credentials** are `platform-credentials` resources at `/api/admin/platform-credentials[/{id}]`, in a platform table `platform_credential` with `platform_credential_secret`, written in a `PlatformTx`, for the platform admin only (`MANAGE_TENANTS` through the grant), with a signed-in session (`amr` ≠ `pat`), like `/api/admin/platform-admins` (spec p1/06, p1/10 X7). Same attributes, rules and errors as C2–C8; only types with `platform` in `scopes`. Not in any tenant tree. | yes | Rule 4: a platform value is not a sentinel tenant's row |
| C11 | **References.** A config item or setting definition references a credential with `x-kn-ref` (`type: credentials`, `by: key`, `onDelete: restrict`) and may add `credentialTypes: [...]`; G1 (spec p2/08) refuses a missing credential or another type with `422` at the referencing pointer, and G2 refuses deleting a referenced one with `409 IN_USE`. Today a delete never checks, and the UI only warns that flows naming it will fail (`CredentialsPage.tsx:184`). `notify.smtp.credential`'s definition gets `x-kn-ref` to `platform-credentials` with `credentialTypes: ["smtp-login"]`; deleting a platform credential that a platform- or tier-scope value names answers `409 IN_USE`. | yes | Spec p2/08 G1, G2; p2/31 R9 |
| C12 | **Read capabilities** are the only way a secret is opened outside rewrap and the test. A capability is code in kn-core (a security path, CODEOWNERS) with: a key, the consumer service, how the credential is chosen (a setting or a field of the consumer's own row, never a caller-supplied name), the accepted types, and the scope. It returns the properties and a `Secret<T>`, updates `lastUsedAt` at most once a minute, and counts `kn_vault_reads_total{capability,outcome}`. There is no generic "read a secret" route. A failed read is `CREDENTIAL_UNAVAILABLE` to the consumer (missing, no secret, wrong type, cannot open), with the reason in the log, never the value. | no | Rule 5. Today any handler, and any flow author through `credentialRef`, can decrypt any credential of the tenant |
| C13 | **`notify.smtp`** (the first capability): kn-notify calls core's internal route `POST /internal/vault/capabilities/notify.smtp/reads` (the internal token, `notify.core-call.timeout-ms`), and core answers the platform credential that `notify.smtp.credential` names, if its type is `smtp-login`. kn-notify then refuses to authenticate unless `notify.smtp.tls` is `starttls` or `tls` (`CREDENTIAL_NEEDS_TLS`) and the credential's `host` equals `notify.smtp.host` (`CREDENTIAL_BINDING_MISMATCH`), each a permanent `FAILED` code (spec p2/07 C12's vocabulary), and uses AUTH PLAIN or LOGIN as the relay offers. It reads per delivery attempt and keeps the secret only for that attempt. | yes (delivery codes) | Spec p2/07 design call 1; a password never crosses a plaintext SMTP session |
| C14 | **Tests** are `credential-tests` resources: `POST /api/credential-tests` with the relationship `credential` answers `201` with `status` (`PASSED` \| `FAILED`), `code`, `httpStatus` (when an HTTP answer arrived), `durationMs`, `testedAt` and `testedBy`, and copies `status`, `code` and `testedAt` to the credential. Rows refuse edits and deletes; the last `vault.tests.keep-per-credential` per credential are kept. A type without a test answers `422 CREDENTIAL_TYPE_NOT_TESTABLE`. A test without a secret is `FAILED` `SECRET_MISSING`, made without a network call. A second test of one credential within `vault.test.min-interval-seconds` answers `429 CREDENTIAL_TEST_TOO_SOON` with `Retry-After`. Platform tests are `/api/admin/platform-credential-tests`. | yes | p2/40: an action is a resource write; one readable vocabulary |
| C15 | **Test codes**: `PASSED` has `code: OK`; `FAILED` has one of `SECRET_MISSING`, `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, `REJECTED` (the destination refused the secret: HTTP `401`/`403`, SMTP `535`), `INSUFFICIENT_ACCESS` (accepted, but without the access the type needs), `UNEXPECTED_ANSWER`. A test never stores or answers the destination's body or reply text: it is untrusted and may echo the secret. | yes | Today the SMTP test's message carries the username and an OAuth error quotes 1000 characters of the token endpoint's body into `last_test_error` (`CredentialTestService.java:144-145`; `RC/credential/types/OAuth2AuthorizationCodeCredentialType.java:147-150`) |
| C16 | **Where a test runs**: a type's test is its owner's. Core runs `github-token`'s: `GET {apiBaseUrl}/repos/{repository}` with `Authorization: Bearer <token>` through `kn-egress`, `PASSED` when the answer is `200` and `permissions.push` is `true` (contents and pull requests are slice 15's needs; the fine-grained token's own scope list is not readable), `INSUFFICIENT_ACCESS` when `push` is `false`. kn-notify runs `smtp-login`'s on its internal route `POST /internal/notify/credential-tests` (core sends properties and secret over the internal API; loopback in `kn serve`): connect to `host` with the platform's `notify.smtp.port` and `notify.smtp.tls`, EHLO, AUTH, QUIT, within `vault.test.timeout-ms`. | yes (codes) | Design call 4: a catalog entry and its engine land together |
| C17 | **`kn-egress`** (kn-sdk-rust) is the client every tenant-directed outbound call uses. It accepts `https` only; resolves the host once and refuses unless every address is outside `net.egress.denied-cidrs` or the host is in `net.egress.allowed-hosts`, then connects to a checked address (no second lookup, so DNS rebinding cannot reach a blocked address); follows no redirect (a `3xx` is the answer); enforces `connect` and total timeouts and a response-size cap given by the caller (rule 8); sends no ambient credentials. A refusal is `DESTINATION_BLOCKED`. The platform relay (`notify.smtp.host`) is operator-chosen and does not use it. | yes (codes) | R9 for every call, not only OAuth's: today the SMTP test reaches any host and port (`CredentialTestService.java:115-150`) |
| C18 | **Audit** (spec p2/11): `credential.created`, `credential.updated` (names the changed properties), `credential.secret-set`, `credential.secret-cleared` (with `reason`: `explicit`, `binding-changed`), `credential.deleted`, `credential.tested` (status and code), `credential.read` (capability, consumer service, and the acting principal when there is one), and the `platform-credential.*` equivalents, as `audit-events` entries in core's package. Reads are coalesced: one entry per credential, capability and principal per `vault.read-audit-window-seconds`, with a count, so an SMTP relay does not write one per message. An entry never holds the secret; property values are not secret and are recorded. | yes (audit log) | R8; rule 5. Today every resolve is audited, and no write, delete or test is |
| C19 | **Events**: `credentials` changes broadcast `ConfigChanged` like every config type (rule 3) with the item's non-secret form. A consumer caches no secret beyond one operation (one delivery attempt, one sync), so a rotated secret takes effect on the next operation without a cache to invalidate. | no | R10 without a cache to invalidate; rule 3 |
| C20 | **Limits are settings**: `vault.secret.max-bytes` (256–65536, default 16384, platform), `vault.max-credentials` (1–10000, default 200, platform/tier; `422 LIMIT_EXCEEDED` with the key), `vault.test.timeout-ms` (1000–30000, default 10000, platform), `vault.test.min-interval-seconds` (0–3600, default 10, platform), `vault.tests.keep-per-credential` (1–100, default 20, platform), `vault.read-audit-window-seconds` (60–86400, default 3600, platform); `net.egress.denied-cidrs` (platform; default loopback, `0.0.0.0/8`, RFC 1918, `100.64.0.0/10`, `169.254.0.0/16`, `::1/128`, `fc00::/7`, `fe80::/10`, multicast and reserved ranges), `net.egress.allowed-hosts` (platform; exact `host[:port]`, default empty; the test stacks list their stand-ins). | yes | Rule 1 |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| OAuth 2.0 credential types (`oauth2_client_credentials`, `oauth2_authorization_code`), `credential_oauth_token`, `/api/credential-oauth-tokens`, `authorize-url`, `oauth/complete` | Q6 (Craig, 2026-11-08): they join with their first consumer as a `credential-types` entry plus a refresh job type. Today no token is ever refreshed, client credentials never mint one (CALL_API fails `Credential.NoAccessToken`), and the connect UI is unbuilt | `CredentialResolverPortAdapter.java:58-61`; `CredentialsPage.tsx:644-649`; 0 requests in 30 days |
| `api_key`, `basic_auth`, `bearer_token`, `custom` | each joins `credential-types` with its consumer: CALL_API (`external-data.call-api`, `later`), external collections, the support module's mailbox HMAC. None has a Phase 3 consumer | `CallApiActionHandler.java:381-416`; `RC/storage/ExternalRestStorageAdapter.java:312-344`; `W/controller/MailboxWebhookController.java:215-217` |
| `smtp` (tenant) | a tenant's own relay is Phase 5 (`notify.tenant-email-settings`, a `providers` entry); this slice's `smtp-login` is the platform relay's | `W/service/email/DefaultEmailService.java:409-424` |
| `stripe` and module reads of declared credentials (`GET /api/modules/self/credentials/{name}`) | Phase 4: a module's types join through its package, and its reads become a capability kind declared in its manifest (D2) | `W/module/ModuleCredentialService.java:134-163` |
| Provider templates (salesforce, slack, github, stripe, google) | a type's schema defaults do the job (`github-token`'s `apiBaseUrl`) | `RC/credential/CredentialTemplateRegistry.java:21-23` |
| `POST /api/credentials/test` (testing an unsaved credential) | save, then test: an unsaved test sends a secret to any host with no row, no binding and no audit | `CredentialController.java:138` |
| `GET /api/credentials/templates`, `/types` | the `credential-types` catalog (C1) | `CredentialController.java:90`, `:106` |
| `environment.credential_ref` (remote promotion) | promotion is plan/apply and the git workflow (specs p2/31, p2/37) | `W/service/RemotePromotionClient.java:197-211` |
| The per-pod resolve cache (300 s) | C19: no secret cache | `CredentialResolverImpl.java:55` |
| Writers that bypass the vault (`TenantEmailSettingsController`'s raw SQL; mailbox secrets as malformed `custom` rows) | reference bugs: every write goes through the `credentials` pipeline (C3, C4) | `W/controller/TenantEmailSettingsController.java:142`, `:150`; `W/service/mailbox/MailboxSecretService.java:56`, `:114` |
| Inline secrets in step or collection config (`bearerToken` fallback, auth headers in HTTP callout steps) | rule 5: a secret is only a vault credential, named by reference | `ExternalRestStorageAdapter.java:341` |
| Decrypting today's `enc:v1` secrets in the vault | Phase 7's importer opens them with `core_protection::legacy::open_enc_v1` (spec p2/21) and writes through the vault's sealing; the vault stores only its own envelope | spec p2/21 Annex A table |

## 5. Open questions

None for Craig: Q5 and Q6 (README → Decisions) settle the product calls. Design calls this spec
makes, open to review:

- **D1. `github-token` ships here, with its test and `kn-egress`.** The tenant scope needs one real
  type to be built and tested end to end, Q5 chose this one, and the outbound guard is shared by
  14, 15 and later callouts, so it is reviewed once with the vault. Slice 15 adds only the
  connector and its `config.git` capability. A passing GitHub test needs 15's stand-in; until then
  it is a kn-core integration test against a local HTTPS server listed in `net.egress.allowed-hosts`.
- **D2. Capabilities are code, not data.** A capability decides who receives a plaintext secret,
  so each is a reviewed security change, not a row an admin can add. Phase 4 generalizes it: a
  module manifest declares its credential reads, consent approves them, and core serves only
  those.
- **D3. The internal token stays the gate for `notify.smtp` until Phase 4.** Every holder of
  `KN_INTERNAL_TOKEN` (edge, identity, notify) could call the route. The edge never forwards
  `/internal/**` from outside (spec p1/10), the route answers only the one credential the platform
  setting names, and Phase 4's per-caller credentials (spec p2/07) restrict it to kn-notify.
- **D4. A secret is bound to its destination, not to a set of readers.** Binding (C7) closes the
  "edit the host, then test" path for every type with one rule, where per-credential reader lists
  would need a policy per consumer.
- **D5. `VIEW_CREDENTIALS` reads credentials, as its catalog entry says.** Standard User holds it
  today (spec p2/41), so a member sees names, types and properties, never a secret. Testing is a
  write (`MANAGE_CREDENTIALS`): it makes an outbound call and changes the credential's last test.

## 6. Test map

### Black-box (`acceptance/automation/tests/credentials.spec.ts`, `forSlice('p3/05')`)

| Rule | Test |
|---|---|
| R2, C1 | `credentials.spec.ts › the credential-types catalog lists github-token and smtp-login with their schemas` |
| R3, C2, C3 | `credentials.spec.ts › a saved secret is never served on any read path` |
| C3, C4 | `credentials.spec.ts › the tree export holds the credential by name without its secret` |
| C3 | `credentials.spec.ts › a secret outside the type's secret schema is refused at its pointer` |
| C2 | `credentials.spec.ts › properties outside the type's schema are refused at their pointer` |
| C8 | `credentials.spec.ts › a platform-only type is refused in a tenant` |
| C8 | `credentials.spec.ts › the credential type cannot change after create` |
| R4, C3 | `credentials.spec.ts › an update without a secret keeps it` |
| C7 | `credentials.spec.ts › changing a binding property without a new secret clears the secret` |
| C3 | `credentials.spec.ts › secret null clears the secret` |
| R5, C14, C15 | `credentials.spec.ts › a test without a secret fails SECRET_MISSING and is recorded` |
| R9, C16, C17 | `credentials.spec.ts › a test whose destination is a private address fails DESTINATION_BLOCKED` |
| C14 | `credentials.spec.ts › a second test inside the cooldown is 429 CREDENTIAL_TEST_TOO_SOON` |
| C14 | `credentials.spec.ts › credential tests refuse edits and deletes` |
| R1 | `credentials.spec.ts › credential names are unique per tenant` |
| R6, C9 | `credentials.spec.ts › a member can read credentials but not write or test them` |
| R7 | `credentials.spec.ts › another tenant's credentials are invisible` |
| C10 | `credentials.spec.ts › a platform admin keeps a write-only SMTP login` |
| C8, C10 | `credentials.spec.ts › a tenant-only type is refused as a platform credential` |
| C10 | `credentials.spec.ts › a tenant admin cannot reach platform credentials` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C5 | `core_vault::seal::vectors` (fixed key, nonce and AAD: envelope bytes) | kn-core |
| C5 | `core_vault::seal::a_copied_envelope_fails_to_open` (another credential, another tenant, platform ↔ tenant) | kn-core |
| C5, C7 | `core_vault::seal::a_changed_binding_fails_to_open` | kn-core |
| C3, C4, C18, C19 | `core_vault::it::the_secret_is_in_no_event_history_audit_or_log` (a canary through create, update, test, delete; grep the outbox, `KELTA_RECORDS`, config versions, the audit queue and captured logs) | kn-core integration |
| C4 | `core_vault::it::no_generic_read_selects_credential_secret` (the query engine and the items API over every table) | kn-core integration |
| C6 | `core_protection::it::status_counts_vault_rows_per_kid`, `::rewrap_reseals_vault_rows_without_touching_secret_updated_at` | kn-core integration |
| C7 | `core_vault::it::a_plan_that_changes_a_binding_property_is_destructive` | kn-core integration |
| C9 | `core_vault::it::apply_without_manage_credentials_refuses_a_credentials_step` | kn-core integration |
| C10 | `core_vault::it::platform_credentials_need_a_session_not_a_pat` | kn-core integration |
| C11 | `core_vault::it::a_referenced_credential_cannot_be_deleted` (a fixture config type with an `x-kn-ref`), `::a_reference_to_another_type_is_refused`, `::a_platform_credential_named_by_notify_smtp_credential_is_in_use` | kn-core integration |
| R8, C12 | `core_vault::capability::reads_only_the_credential_its_setting_names`, `::refuses_another_type`, `::sets_last_used_at_at_most_once_a_minute` | kn-core |
| R10, C13, C19 | `kn_notify::delivery::it::smtp_auth_uses_the_vault_credential` (an SMTP test server with STARTTLS and AUTH), `::a_credential_without_tls_fails_credential_needs_tls`, `::a_host_mismatch_fails_credential_binding_mismatch`, `::an_unavailable_credential_fails_credential_unavailable`, `::a_rotated_secret_is_used_on_the_next_attempt` | kn-notify integration |
| C13 | `kn/tests/notify.rs › notify_reads_its_smtp_credential_through_the_loopback_listener` | kn integration |
| C14, C16 | `core_vault::it::github_token_test_passes_against_a_local_https_server` (listed in `net.egress.allowed-hosts`), `::push_false_is_insufficient_access`, `::a_401_is_rejected`, `::the_answer_body_is_never_stored` | kn-core integration |
| C16 | `kn_notify::credential_test::it::smtp_login_test_codes` (passed, `REJECTED` on 535, `TLS_FAILED`, `TIMEOUT`) | kn-notify integration |
| R9, C17 | `kn_egress::tests::refuses_denied_cidrs_after_resolution`, `::connects_to_the_checked_address_only` (a resolver that answers differently the second time), `::follows_no_redirect`, `::http_is_refused`, `::caps_the_response`, `::times_out_connect_and_total`, `::allowed_hosts_bypass_only_the_listed_host_and_port` | kn-sdk-rust |
| R8, C18 | `core_vault::it::secret_writes_clears_deletes_and_tests_are_audited`, `::capability_reads_are_audited_once_per_window_with_a_count` | kn-core integration |
| C20 | `core_vault::it::max_credentials_is_limit_exceeded`, `::an_oversized_secret_is_refused` | kn-core integration |

The `metadata-contract/` suite iterates every registered config type and catalog, so
`credential-types`, `credentials` and `credential-tests` are checked there by rule, the round trip
included (its count moves with the Phase 3 gate list, slice 16).

## 7. Contracts touched

kn-protocol (spec text here until Craig approves; then one kn-protocol PR):

- `schemas/config/types/credentials.v1.schema.json`: `name`, `credentialType` (`x-kn-ref` to
  `credential-types` by `key`, `scope: platform`), `description`, `properties` (`x-kn-schema-from`
  `{ref: "credentialType", pointer: "/propertiesSchema"}`), `secret` (`writeOnly: true`,
  `x-kn-schema-from` `/secretSchema`, nullable). The computed attributes are in the resource schema,
  not the item schema.
- `schemas/catalogs/credential-types.v1.schema.json` (C1), with `x-kn-secret-binding` allowed on a
  property of `propertiesSchema`.
- `schemas/config/annotations`: `x-kn-ref` gains the optional `credentialTypes` (string array; only
  when `type` is `credentials` or `platform-credentials`), `x-kn-secret-binding` (boolean).
- `schemas/resources/credential-tests.v1.schema.json`, `platform-credentials.v1.schema.json`,
  `platform-credential-tests.v1.schema.json`.
- `openapi`: generic config CRUD for `/api/credentials…`; `GET /api/credential-types[/{id}]`;
  `GET|POST /api/credential-tests`, `GET /api/credential-tests/{id}`;
  `GET|POST /api/admin/platform-credentials`, `GET|PATCH|DELETE /api/admin/platform-credentials/{id}`,
  `GET|POST /api/admin/platform-credential-tests`; internal `POST
  /internal/vault/capabilities/{key}/reads` and kn-notify's `POST /internal/notify/credential-tests`.
  Every route `x-kn-caller` as spec p2/40.
- `errors.yaml`: `CREDENTIAL_TYPE_IMMUTABLE` (422), `CREDENTIAL_TYPE_NOT_ALLOWED` (422),
  `CREDENTIAL_TYPE_NOT_TESTABLE` (422), `CREDENTIAL_TEST_TOO_SOON` (429); kn-notify's delivery codes
  `CREDENTIAL_NEEDS_TLS`, `CREDENTIAL_BINDING_MISMATCH`.
- `credential-types` entries: `github-token` (core; `propertiesSchema` `apiBaseUrl` (`format: uri`,
  `^https://`, default `https://api.github.com`, binding) and `repository` (`^[A-Za-z0-9-]+/[A-Za-z0-9._-]+$`,
  binding); `secretSchema` `token` (string, 1–255)); `smtp-login` (kn-notify's package;
  `propertiesSchema` `host` (hostname, binding) and `username`; `secretSchema` `password`).
- Settings (C20) in core's package; `audit-events` entries (C18); `notify.smtp.credential`'s
  definition gains its `x-kn-ref` (C11).

## 8. Docs to update

kn-core `CLAUDE.md` (crate map: `core-vault`; security paths: sealing, capabilities), `docs/vault.md`
(types, binding, capabilities), `docs/runbooks/field-keys.md` (vault rows in `status` and `rewrap`),
`docs/errors.md`; kn-sdk-rust `CLAUDE.md` (the `kn-egress` row); kn-notify `CLAUDE.md` and its
delivery codes; kn-dev `CLAUDE.md` (the `kn` section: the capability route on the loopback
listener; rule 10's security path list gains the vault's sealing and capabilities and `kn-egress`);
`inventory/features.yaml` `core.tenancy.credentials-vault` (green when built); this status line.
