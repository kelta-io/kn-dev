# Credentials vault (spec p3/05)

The vault stores credentials a tenant or the platform hands to Kelta Next for use against another
system: a GitHub token, an SMTP relay login. A credential is a config item with a sealed secret
beside it. The secret is written through the API, used by named capabilities and tests, and never
read back. Contract: kn-protocol `schemas/vault/*`, `schemas/internal/vault-capability-read.v1`,
`schemas/internal/notify-credential-test.v1`. Runbook for the keys: `runbooks/field-keys.md`.

## Shape

| Piece | Where | What |
|---|---|---|
| `credential-types` | catalog (`metadata/system/records/credential-types.json`, plus each module's own: kn-notify's `smtp-login`) | `key`, `owner`, `scopes` (`tenant`, `platform`), `propertiesSchema` (properties marked `x-kn-secret-binding` form the binding), `secretSchema`, `testable` |
| `credentials` | a tenant's config type (`/{slug}/api/credentials`, the tree, plan and apply) | `name`, `displayName`, `credentialType` (immutable), `description`, `active`, `properties`; computed `secretSet`, `secretUpdatedAt`, `lastUsedAt`, `lastTestStatus`, `lastTestCode`, `lastTestedAt`. Never `secret` |
| `credential_secret` | the tenant's table | the `KV` envelope of one credential |
| `credential-tests` | a tenant's read-only log collection | one row per test: `status`, `code`, `durationMs`, `testedAt`, `testedBy` |
| `platform_credential*` | platform tables | the same shape for the platform: no tree, no collection, `/{slug}/api/admin/platform-credentials` |

Only `kn_core::vault::store` names the secret tables in Rust. A test
(`no_generic_read_selects_credential_secret`) fails when any other source does.

## Writing a secret

`secret` is an input-only attribute: the record route takes it out of the body before any pipeline
stage (`core_api::extension`), so it never reaches a stage, the stored record, an event, a version,
the tree or an answer. The `vault-store` hook seals it into `credential_secret` in the write's own
`TenantTx`. `null` clears it. Validation errors against the `secretSchema` and
`vault.secret.max-bytes` have static details.

- A write that sets or clears a secret, or changes a binding property, needs a session or the
  tenant's PAT consent (C10). A PAT may still change a description or run a test.
- A change to a binding property without a new secret clears the secret (`meta.secretCleared`): a
  token is never carried to a new destination. A plan shows that change as destructive.
- A changed `credentialType` is a replace in a plan.
- Every write is audited (`vault-credential.created`, `.updated`, `.secret-set`,
  `.secret-cleared`, `.deleted`), never with a value.

## Sealing (C5, C7)

A secret is sealed with the field key ring (`KELTA_ENCRYPTION_KEY`) under the vault's own HKDF
domain `kn-core/vault/v1` (`core_protection::vault`). The `KV` envelope's AAD binds it to its
owner (a tenant id or the platform), credential id, credential type and binding digest: the
SHA-256 of the RFC 8785 form of the binding properties after normalization (host lowercase without
a trailing dot, a URL without its default port or trailing slash). A copied envelope does not open
under another credential, owner or type, or after a binding change. `core-vault` (`seal`, `types`)
is pure: no database, no HTTP.

## Tests (C15–C17)

`POST /{slug}/api/credential-tests` (and `…/admin/platform-credential-tests` for the platform)
with a `credential` relationship runs the type's test. Needs `MANAGE_CREDENTIALS`; a PAT may test.

1. One transaction locks the credential's state row and checks the cooldown
   (`vault.test.min-interval-seconds`) and the owner's budget (`vault.test.max-per-minute`): either
   is `429 CREDENTIAL_TEST_TOO_SOON` with `Retry-After`. A type without a test is
   `422 CREDENTIAL_TYPE_NOT_TESTABLE` before this. No secret is `SECRET_MISSING`, one that does not
   open `SECRET_UNAVAILABLE`: both record a row and make no call.
2. The call runs outside any transaction, with an enforced timeout (`vault.test.timeout-ms`):
   - `github-token` (core, `vault::github`): `GET <apiBaseUrl>/repos/<repository>` through
     `kn-egress` (`net.egress.*` settings, `KN_TLS_EXTRA_CA_FILE`), passed when `permissions.push`
     is true. The answer body is read for that one flag and dropped.
   - A type owned by `module:<id>` (kn-dev spec p4/07 C23; `smtp-login`, kn-notify's): a native
     call `POST {native address}/credential-tests/{type}` (`vault::native`,
     `docs/modules.md` → Native calls), platform-scope for a `platform` type (no tenant claim,
     `scope: "platform"`), body `credential-test-call.v1` (`credentialType`, `properties`,
     `secret`, `timeoutMs`), answer `{status, code, durationMs}`, never logged. The owner must
     have a non-withdrawn distribution version that declares a native capability and an address
     in `KN_NATIVE_MODULE_URLS`; else, or on a transport failure or a bad answer, `503` and no
     row.
3. A second transaction stores the row, copies `status`, `code` and `testedAt` to the credential,
   keeps the newest `vault.tests.keep-per-credential` rows, and audits `*.tested` with the status
   and code.

The answer is `201` with the row, `Cache-Control: no-store`. The destination's body is never
stored or echoed.

## Platform credentials (C11, C12)

`/{slug}/api/admin/platform-credentials[/{id}]` (list with `filter[name]`, get, create, update,
delete) and `/{slug}/api/admin/platform-credential-tests[/{id}]`. A platform admin only, and only
on a signed-in session: the edge routes are tagged `session-only` (kn-edge's `pat-no-session-only`
refuses a PAT or a missing `amr`), and core refuses anything but `amr: oidc` again. A type must
list `platform` in its `scopes`. Deleting a credential a platform setting names
(`notify.smtp.credential`, or any setting whose `x-kn-ref` is `platform-credentials`) is
`409 IN_USE`. Audits are `platform-credential.*` in the platform audit stream.

## Capabilities (C13, C14)

A capability is the only way a stored secret is opened for use, and the only answer that holds
one. It is code, not data: it names its consumer, picks the credential from its own source and
checks it. The platform's capability is `notify.smtp`:

`POST /internal/vault/capabilities/notify.smtp/reads` (internal token; kn-notify only) answers the
platform credential `notify.smtp.credential` names: `credential`, `credentialType`, `properties`
and `secret`, with `Cache-Control: no-store`. It refuses with `422`:

- `CREDENTIAL_NEEDS_TLS`: `notify.smtp.tls` is not `starttls` or `tls`.
- `CREDENTIAL_BINDING_MISMATCH`: the credential's `host` is not `notify.smtp.host` after
  normalization.
- `CREDENTIAL_UNAVAILABLE`: no setting, no such credential, inactive, another type, no secret, or
  an envelope that does not open.

No handler or layer logs a request or answer body. A read sets `lastUsedAt` at most once a minute
and counts `kn_vault_reads_total{capability, outcome}`.

`notify.relay` (spec p5/12 C7) is the tenant's counterpart:
`POST /internal/vault/capabilities/notify.relay/reads` (internal token; kn-notify only), body
exactly `{"tenantId": "<uuid>"}` (an object, no other member; anything else is `400
INVALID_PAYLOAD`). The request names the tenant, never a credential. In one `TenantTx` of that
tenant core refuses a tenant that is unknown or not `ACTIVE`, reads the tenant's effective
`notify.relay.host` and `notify.relay.credential`, opens the tenant credential that setting names
(active, `smtp-login`, a secret whose envelope opens) and checks its normalized `host` is
`notify.relay.host`. A failing step is `422 CREDENTIAL_UNAVAILABLE`, the host check `422
CREDENTIAL_BINDING_MISMATCH`. The answer is `notify.smtp`'s shape, `no-store`; a read sets
`lastUsedAt`, counts `kn_vault_reads_total{capability="notify.relay"}` and is audited
`vault-credential.read` in the tenant through the read window (consumer `kn-notify`, principal
`system`), closed with the tenant's other windows. Since p5/12 C11 a tenant's `smtp-login` test is
a tenant-scope native call to kn-notify, which tests against that tenant's relay port and TLS.

`notify.apns` (kn-dev spec p8/02 R52, `vault::apns`) answers the APNs token-signing key of one
native Apple app: `POST /internal/vault/capabilities/notify.apns/reads` (internal token; kn-notify
only), body exactly `{"appId": "<TEAMID>.<bundle id>"}`. The request names the app, never a
credential. In one `PlatformTx` core refuses an app id outside the platform setting
`native.apple.app-ids`, finds the active platform credentials of kn-notify's type `apns` whose
binding property `appId` is that app id, refuses unless there is exactly one, and opens its
secret (the `.p8` key). Every refusal is `422 CREDENTIAL_UNAVAILABLE`. The answer is
`notify.smtp`'s shape (`properties` `teamId`, `keyId`, `appId`; `secret.authKey`), `no-store`;
a read sets `lastUsedAt`, counts `kn_vault_reads_total{capability="notify.apns"}` and is audited
`platform-credential.read` through the read window.

`notify.fcm` (kn-dev spec p10/13 R40, `vault::fcm`) is `notify.apns`'s twin for Android:
`POST /internal/vault/capabilities/notify.fcm/reads` (internal token; kn-notify only), body exactly
`{"appId": "<android application id>"}`. Core refuses an app id outside the platform setting
`native.android.app-ids`, finds the active platform credentials of kn-notify's type
`fcm-service-account` whose binding property `appId` is that app id, refuses unless there is exactly
one, and opens its secret. The answer carries `properties` (`appId`, `projectId`, `clientEmail`) and
`secret.privateKey`; every refusal is `422 CREDENTIAL_UNAVAILABLE`. Counted as
`kn_vault_reads_total{capability="notify.fcm"}` and audited `platform-credential.read` through the
read window. The credential's test is kn-notify's native one (C23 of p4/07): it exchanges a token and
sends a `validate_only` message.

`notify.web-push` (kn-dev spec p6/14 R1/R7, `vault::web_push`) checks one tenant's active
public authorization-code connected app and its registered HTTPS redirect origin. A tenant-only
`web-push-vapid` credential binds `appId` (the immutable connected-app client id), `origin`,
`keyVersion`, `publicKey` and `contact`; its `state` is `current` or `retiring`. The private
scalar is a write-only 32-byte unpadded base64url value. Credential writes validate the EC pair
and reject changes to the app, origin, version or public key; create a new version to rotate.
Changing a bound contact without supplying the matching private scalar clears the secret.

The internal request to `POST /internal/vault/capabilities/notify.web-push/reads` is exactly
`{"tenantId":"<uuid>","appId":"<connected app client id>"}` for current-key discovery. The
answer has public properties and an empty secret object. An exact `keyVersion` additionally
selects an active current or retiring key for delivery; the internal answer then carries its
private scalar. Credential names never come from the request. Inactive or unknown tenants/apps,
nonregistered origins, disabled push, absent/duplicate keys, mismatched EC pairs and unavailable
secrets fail closed. Each key read uses the tenant vault scope and coalesced `vault-credential.read`
audit window. The separately verified external app-key read receives only `appId`, `keyVersion`
and `publicKey`. The internal protected device registry uses the same tenant vault DEK with a
revision-bound slot.

`notify.web-push-delivery` (kn-dev spec p6/14 R13, `vault::web_push_delivery`) opens one browser
subscription for one send. `POST /internal/vault/capabilities/notify.web-push-delivery/reads`
(internal token) takes exactly `{tenantId, memberId, deviceId, revision}` and answers, `no-store`, the
subscription, the key's public properties and its private scalar. The device, revision, member, app
and key are all checked again; a retiring key still answers. Every refusal is the same
`404 NOT_FOUND`. A read counts in the credential's read window. Tests: `authz_it::web_push`.

**Browser enrollment** (kn-dev spec p6/14 amendment A1–A8, `vault::web_enrollment`): one internal
`POST` that takes the caller's original edge assertion beside the internal token. Core verifies the
assertion for kn-notify's exact route and body digest, reads the member, assignment, app and key
again under their locks, and commits the device, the used nonce's receipt and the audit row in one
transaction. A replay is refused. Receipts are deleted once they expire, a tenant's whole backlog per
tick (`CLEANUP_BATCH` rows a statement); enrollment stops when the oldest expired receipt is more
than ten minutes old. The push services are `core_vault::web_push::provider::PROVIDERS`;
`KN_WEB_PUSH_STANDIN` replaces them on a local test stack only (exit `78` elsewhere).

`identity.oidc-client` (kn-dev spec p5/06 C3) answers the client secret of a tenant's OpenID
Provider: `POST /internal/vault/capabilities/identity.oidc-client/reads` (internal token;
kn-identity only), body exactly `{"tenantId": "<uuid>", "provider": "<name>"}` (an object, no
other member, `provider` on the natural key's pattern; anything else is `400 INVALID_PAYLOAD`).
The request names the provider, never a credential. In one `TenantTx` core refuses a tenant that
is unknown or not `ACTIVE`, a provider that is missing or not ready (no `discoveredAt`) or that no
enabled `oidc` method names, then opens the credential the row names (active, `oidc-client`, a
secret whose envelope opens): each `422 CREDENTIAL_UNAVAILABLE`. The credential's binding
(`issuer`, `clientId`) must equal the row's: `422 CREDENTIAL_BINDING_MISMATCH` (after an issuer
change, until the credential is rebound). The answer is `notify.smtp`'s shape (`credential`,
`credentialType`, `properties`, `secret`), `no-store`; a read sets `lastUsedAt`, counts
`kn_vault_reads_total{capability="identity.oidc-client"}` and is audited `vault-credential.read`
through the tenant read window (consumer `kn-identity`, principal `system`).

`flows.webhook` (spec p3/14 C5) is **verify-only**: it takes the material to check and answers
`Verified` or `Refused`, never the secret. The webhook receiver calls it in process
(`kn_core::vault::webhook::Capability`) with the flow from the URL: it opens the credential the
flow's own `trigger.config.secret` names, of type `webhook-secret`, active, with a secret, whose
`flow` is that flow; `core_vault::capabilities::flows_webhook` decodes the key into a zeroized
buffer, compares every `v1` signature in constant time and drops the key. Only `Verified` sets
`lastUsedAt`, counts `outcome="ok"` and is audited (below); `Refused` counts `outcome="refused"`
and writes nothing, so a forged delivery leaves no trace on the credential.
### `config.git` (spec p3/15 C12)

The second capability is in process: its one consumer is kn-core's git connector
(`kn_core::config_git`, [`config-git.md`](config-git.md)), so it has no internal route.
`kn_core::vault::config_git::Capability::open` opens a tenant's `github-token`:

- for a push, the credential the push copied when it was queued (`Which::Copied`, by id), read by
  the push's requester (`Reader::User`);
- for drift, the credential `config.git.credential` names (`Which::Named`: the tenant setting,
  never a caller's choice), read by the drift writer (`Reader::Drift`).

It refuses another type, an inactive credential, a missing secret and an envelope that does not
open, all `CREDENTIAL_UNAVAILABLE`. Its destination check is the credential's own binding: it
answers the normalized `apiBaseUrl` and `repository` beside the token (a `Secret<String>`), and
the connector builds its one client from them, which forms every URL as
`<apiBaseUrl>/repos/<owner>/<name>/<path>` with each segment percent-encoded. Nothing else in
kn-core receives the token, which lives for one push attempt or one drift run.

### `modules.credential` (kn-dev spec p4/04 C24, C25)

The capability of an installed module (`kn_core::vault::module_read`; [`modules.md`](modules.md) →
Invocation). Its consumer is an install's service principal, over the edge route
`core.module-credential-reads`: `POST /{slug}/api/module-credential-reads`, a JSON:API document
with attributes `key` (the credential's name) and an optional `purpose`
(`^[A-Za-z0-9_.:-]{1,64}$`). Any other member is `400` at its pointer. The route has no `admin`,
`session-only` or `credential-issuance` tag: each would deny a service principal.

The checks run in this order, each before anything is opened:

| # | Check | Else |
|---|---|---|
| 1 | the caller is a `SERVICE` user on a principal token (`amr` `service`) and the principal of an install | `403 FORBIDDEN` |
| 2 | the install's `status` is `active` | `409 MODULE_NOT_ACTIVE` |
| 3 | `key` is in the `credentials` of the install's last apply (the consent record; the manifest is never read) | `403 CREDENTIAL_NOT_DECLARED` |
| 4 | the tenant's credential named `key` exists, is active, is of the consented type (a tenant type the catalog holds) and has a secret | `422 CREDENTIAL_UNAVAILABLE` |
| 5 | each host-valued binding property of the type names a consented egress host (`core_modules::contributors::credentials::bound_to`) | `422 CREDENTIAL_BINDING_MISMATCH` |
| 6 | the install's read rate, `modules.credential-reads.max-per-minute` (default 60, 1 to 6000; `tenant_module_budget`) | `429 RATE_LIMIT_EXCEEDED` with `Retry-After` |

Only a tenant credential is readable: the row comes from `credential` in the caller's own
`TenantTx`, and the envelope is opened for that tenant's `VaultScope::Tenant` slot, so no `key`
reaches a platform credential. An envelope that does not open is `CREDENTIAL_UNAVAILABLE`.

The answer is `201` with `key`, `credentialType`, `properties` and `secret`, a fresh id that is
stored nowhere, `Cache-Control: no-store` (on a refusal too) and no `Location`. The secret stays a
`SecretValue` until the one `expose` in `module_read::read`. A read sets `lastUsedAt` and counts
`kn_vault_reads_total{capability="modules.credential",outcome}` (`OK`, the refusal's code, or
`ERROR`). A refusal is logged with its reason, never a value, and commits nothing but a spent
rate's count.

The audit is `vault-credential.read` through the tenant windows below, one per credential,
consumer `module:<moduleId>` and principal `user:<principal id>`: the first event has the
principal as the actor and `tenantModule`, `moduleId` and `purpose` (the first read's); the
closing event, built from the window row, has `moduleId` and `repeats`.

A tenant setting may name a tenant credential (`x-kn-ref` of type `credentials`): the write checks
it exists and has an accepted type, read `FOR SHARE` in the write's `TenantTx`, and deleting a
credential a tenant value names is `409 IN_USE` (the `vault-connected` delete guard).

## Audit of reads (C19)

Reads are audited through a coalescing window (spec p2/11) per credential, capability and consumer
over `vault.read-audit-window-seconds` (`platform_credential_read_window`). The first read writes a
`platform-credential.read` entry with `coalescing.phase: first`. The window closes with a second
entry, `phase: closed`, carrying `repeats` (the reads after the first, `0` included). The read that
finds a window past its end closes it, and the background task `vault read windows` closes the rest.
`consumer` is a service (`kn-notify`) or, for `module.platform-credential`, `module:<module>`; the
catalog's `detailsSchema` takes both, and `capability::read_details` builds both events' details
(`read_window_details_pass_the_writers_schema_check`). Details the schema refuses are dead-lettered
by `kn-core-audit-writer` and their pending rows re-published every interval, never stored.
A tenant credential's reads (`config.git`, and the verified reads of `flows.webhook` with the
principal `system`) use the same windows in the tenant's
`credential_read_window`, one per credential, capability, consumer and principal, audited
`vault-credential.read` in the tenant's audit stream with the acting principal (the push's
requester, or the drift writer). The background task `vault tenant read windows` closes them, one
`TenantTx` per tenant.

## Keys and rotation (C6)

`protection status`, `rewrap` and `clear --credential` cover the vault's rows of every tenant (any
status) and the platform: see `runbooks/field-keys.md`. `rewrap` keeps `secretUpdatedAt`.
Tenant vault status and rewrap include browser subscription envelopes in `notify.push_device`
when migration `0014_web_push_devices.sql` is installed. Their unique slot binds tenant, member,
app, original VAPID version and public point, endpoint digest, device id and revision. The
operator counts include unreadable subscriptions and the DEK destruction check uses those same
counts. Explicit device revocation removes the row; rewrap preserves the enrollment revision and
updated time.

## Platform keys of custom hosts (kn-dev spec p9/10 R15)

Two more platform slots, sealed with `core_vault::seal` in the platform envelope (`VaultScope::Platform`,
credential = the row's id) like the module signing keys (spec p4/02), and kept in core's own
platform tables, never in `platform_credential`: no credentials API, page, flow or capability can
name them. Their only Rust is `crates/kn-core/src/certificates/store.rs`.

| Slot (type) | Table | Binding | Holds |
|---|---|---|---|
| `kn-core/acme-account-key` | `acme_account` | `{directoryUrl}` | the platform's ACME account key, one per directory, created under an advisory lock |
| `kn-core/custom-host-tls-key` | `custom_host_key` | `{host, generation}` | a certificate's P-256 key, new per order; deleted with the host's `custom_host` row (release, takeover), by a renewal (the previous key) and by a failed or outlived order |

The sealed document is `{"pkcs8": <base64url>}`. kn-edge receives a key only through
`GET /internal/custom-hosts/{host}/certificate` (the token and kn-edge's `Kn-System-Call`), audited
`domain-certificate.key-read`. Not yet in `protection status` or `rewrap`.

## Pages (C21)

Seeded views: `core.credentials` (list, `kn.record-list`), and `core.credentials.new` and
`core.credentials.detail`, both kn-shell's `kn.credential-editor` with `resource: credentials`, under
the administration menu for `MANAGE_CREDENTIALS` holders. The editor is the credential type's
schemas: `propertiesSchema` members as fields, `secretSchema` members as write-only masked inputs
(blank keeps the stored secret, Clear sends `secret: null`), only types whose `scopes` hold the
resource's scope, and the type fixed after create; a credential's screen also has Test and Delete.
The record action `core.credentials.test` stays in the catalog for authored record pages. The
platform's view `core.platform-credentials` (`kn.platform-credentials`, which embeds the same form)
is for `MANAGE_TENANTS` holders. `VIEW_CREDENTIALS` holders read through the API only: setup routes
list setup-grade permissions alone.

## Rule 5

No secret is in a response other than the capability's, a log, a span, an event, an error, the
tree, a version or a test row. `authz_it::vault::the_secret_reaches_no_stage_event_history_audit_or_log`
sends canaries through create, update, test and delete and greps every place a value could land.

## Envelope keys (kn-dev spec p10/18)

Every vault credential is sealed with a per-tenant data key (DEK, purpose `vault`; the platform's own
has owner `platform`), itself wrapped by a key-encryption key: the `local` ring (HKDF of
`KELTA_ENCRYPTION_KEY`) or an external KMS through the adapter protocol
(`kn-protocol/openapi/external/kms-adapter.v1.yaml`). A revoked tenant key makes the tenant's
credentials unreadable (`KEY_REVOKED`) without touching other tenants. `protection status`,
`rewrap` and `rewrap-keys` cover the key rows; the admin routes are `data-keys` and
`data-key-actions` (`openapi/core/data-keys.yaml`, platform admin, session-only). Startup steps that
seal read the key cache only, so the platform's vault key is warmed first. See
`runbooks/field-keys.md`.
