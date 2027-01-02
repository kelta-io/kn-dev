# P10.16 — Vendor connectors: calling outside systems, and hearing back from them

> **Status:** ✅ Built. All 28 outbound, configuration and signed inbound cases passed on the Linux vendor overlay on 2026-12-18. **Security slice.** It adds vault credential types and a verify-only
> vault capability (kn-core `core-vault`), a public unauthenticated inbound route (kn-core internal
> routes and the receiver), and a new caller of outbound destinations chosen by a tenant
> (`kn-sdk-rust` `kn-egress`): all paths in `.github/security-paths.yaml` (kn-core's vault, internal
> routes and webhook paths, spec p5/06; `kn-egress`). Craig reviews the spec; the reviewer bot reads it.
> **Repos:** kn-protocol, kn-core (`core-vault`, a new crate `core-connectors`, the system collections,
> the receiver route), kn-sdk-rust (`kn-egress` unchanged API; `kn-conformance` gains a connector
> kit), kn-notify (a caller, spec p10/13), kn-sdk-web (generated types), kn-dev (acceptance, the
> vendor stand-in, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta calls APIs from flow steps only (the reference's
> `CALL_API`, studied by spec p6/10) and has no inbound match, no request record and no OAuth 2.0
> credential (`inventory/features.yaml`, `external-data.call-api`). This spec reads Kelta Next as
> audited at `origin/main` `2112f4cbd`: specs p3/05, p3/08, p3/09, p3/14, p4/04–p4/07, p4/10,
> p6/10; `kn-sdk-rust/crates/kn-egress`, `kn-conformance`, `kn-module-stub`;
> `kn-core/metadata/system/collections/{apis,egress-hosts,credentials,flow-signals}.json`.

"Spec pN/NN" names another slice and its terms are used as defined there: `apis`, approved hosts
(`egress-hosts`), `api-operation` tools, `Idempotency-Key`, the call budget (p6/10); credential types,
binding, read capability, verify-only capability (p3/05, p3/14); signals (p3/08); port, broker,
provider, native module (p4/07). **p10/13** (notification channels) is the first consumer: an SMS or chat
company is a connector operation. **p10/07** (snapshots) and **p10/12** (LLM step) are not used here.

## 1. Scope

Inventory rows: new `connectors.framework`, `connectors.inbound`, `connectors.oauth2-credential`,
`connectors.request-log`; extends `external-data.call-api`.

**The job.** A tenant's process needs a fact or an action from a system outside the platform: check a
person's identity, order a background check, verify a bank account, collect evidence of a signature,
send a payment instruction, post a journal to an accounting system. These calls share a shape that no
single flow step should own:

- the call must be **safe to repeat** (a timeout cannot mean a second payment);
- many such systems answer "accepted" now and the **result later** by a signed message to us, which
  must find the request it belongs to;
- the credentials are OAuth 2.0 client credentials or an API key, rotated by the tenant;
- what was sent and received must be **recorded**, with personal data and secrets left out;
- the tenant can **switch a vendor on or off**, cap its rate, and **test the process without it**.

**What exists.** `apis` (spec p6/10): a base URL on an approved host, an optional credential bound to
it, operations with method, path, parameters and body; each operation is a flow tool
`api.<api>.<operation>` that sends through `kn-egress` with an enforced timeout, a replay-safe
`Idempotency-Key`, a redacted result and a per-tenant call budget (`apis.call.max-per-minute`). Vault
types `api-key`, `basic-auth`, `bearer-token` (p6/10 C6). Signed inbound webhooks start a *flow* (p3/14),
checked by a verify-only capability. A flow can wait for a named signal (p3/08). A tenant module takes
its own provider's webhook on a public route and checks the signature itself (p4/06 R8). OAuth 2.0
credential types are named as unbuilt in p6/10 §4. No request is recorded, no inbound message is bound
to a request, and an `apis` operation cannot be called by anything but a flow.

**What this slice makes work.**

1. A **`connector`**: a named set of operations over an outside system, either **api-backed** (an
   `apis` item, so configuration only) or **module-backed** (a tenant module does the work, for systems
   that need more than JSON over HTTPS), with per-tenant enablement, limits, retry and a record policy.
2. The vault type **`oauth2-client-credentials`** with a sealed, single-flight token, and the path-secret
   form of `api-key` (R5–R9).
3. A **request record** for every call (`connector-requests`): status, idempotency key, external
   reference, redacted exchange (R10–R19).
4. A **signed inbound receiver** that verifies a vendor's message, binds it to the pending request by
   its external reference and finishes the request (R20–R24).
5. Integration with **flows** (a tool that can wait for the result), **events**, and with other
   callers (kn-notify, modules) through one call function (R25–R30).
6. **Rate limits** per connector and a **test double** with a conformance kit (R31–R38).

**Not in this slice.** Any particular vendor (an adapter for a named company is a tenant's or a module
author's, never the platform's); user-delegated OAuth 2.0 (authorization code) against a vendor
(open question 4); SFTP and file-drop vendors (a module-backed connector, spec p4/04; the platform keeps
only the framework); money movement logic and the ledger (p10/04).

**Gate suites moved:** none. Black-box cases in `acceptance/automation/tests/connectors.spec.ts`,
`connectors-inbound.spec.ts`, `acceptance/modules/tests/connector-modules.spec.ts` (needs the vendor
stand-in, R36).

### Two patterns, one framework

| Pattern | Example (generic) | Shape |
|---|---|---|
| **Answer now** | Post a ledger journal; look up a rate | one call, a definite answer, `SUCCEEDED` or `FAILED` |
| **Answer later** | Start an identity check; order a screening; ask a bank to verify an account | the call returns "accepted" and a vendor reference; the result arrives as a signed inbound message (or is polled), `PENDING` until then |

### Terms

| Term | Meaning |
|---|---|
| connector | A `connectors` config item: name, kind, operations, limits, retry, inbound settings, enablement. |
| operation | One named call of a connector with an input schema, an output schema and a record policy. |
| request | One `connector-requests` row: one operation call and everything that happened to it. |
| external reference | The vendor's own id for a request (a check id, a transfer id), read from the vendor's answer and used to match a later inbound message. |
| inbound event | A message the vendor sends us (`connector-events` row). |
| correlation | An opaque `{kind, id}` the caller sets on a request so its own record is found when the request completes (p10/13 uses `notify.delivery`). |
| caller | A flow, a tenant module, or a system module that calls an operation (R29). |

## 2. Behavior

### The connector

| # | Rule |
|---|---|
| R1 | **`connectors` is a tenant config type** (`kind: config`, natural key `name` `^[a-z][a-z0-9-]{0,39}$`; core's package; plan, apply, bundles and history as every config type, specs p2/08, p2/31, p2/36). Attributes: `displayName`, `description`, `kind` (`api` or `module`, immutable), `api` (kind `api`: `x-kn-ref` to `apis` by `name`, `onDelete: restrict`), `module` and `port` (kind `module`: the provider module's id and its port `<module-id>.connector`, R4), `operations` (kind `module` only: R4), `enabled` (default **false**), `mode` (`live` or `double`, default `live`, R35), `allowedCallers` (R29), `retry` (R14), `limits` (R31), `record` (R17), `inbound` (R20), `callbackTimeoutSeconds` (R18). A connector item holds no secret (CLAUDE.md rule 5): credentials are named by the `apis` item or the module's consent, and by `inbound.secret` (R24). |
| R2 | **Enablement is per tenant and defaults off.** A connector that arrives in a bundle or a git apply is `enabled: false` unless the item says otherwise **and** the writer holds `MANAGE_CONNECTORS` (R42); enabling needs the connector to be complete (its credential active with a secret set, its host approved, its inbound secret set when `inbound.enabled`), else `400 connectorIncomplete` at `/data/attributes/enabled` with each missing piece in `meta.missing`. A disabled connector's calls fail `Connector.Disabled` at once, writing a request row of status `FAILED`, and its inbound route answers as an unknown connector (R21). Turning it off never deletes requests. |
| R3 | **Api-backed.** The connector's operations are the `apis` item's operations (p6/10 C1) and nothing else: no operation is declared twice. The request, the path, the credential injection, the response mapping and the approved-host checks are p6/10's (C5, C7, C10), run by one shared function so a connector call and a flow's `api.*` call cannot differ. The connector adds what p6/10 does not: records (R10), the inbound match (R20), limits (R31) and retry (R14). |
| R4 | **Module-backed.** A tenant module that provides the port `<module-id>.connector` at version 1 can be named by a connector. The port has one operation `call` (kn-protocol `schemas/ports/connector.v1`): input `{operation, input, idempotencyKey, requestId, timeoutMs}`, answer `{output}` or `{error: {name, cause?, retryable?}}` (spec p4/07 C12's envelope). The connector item lists `operations` as data (`{key, description, inputSchema, outputSchema, idempotent, timeoutSeconds, reference?, record?}`), so core validates input and output, applies redaction and limits, and writes the request record, whatever the module does inside. A module-backed connector reaches its vendor with the module's own egress (spec p4/04); core does not see its credentials. The module is found per call as spec p4/07 C10 finds a provider; `PORT_PROVIDER_UNAVAILABLE` maps to `Connector.Unavailable`. |

### Credentials

| # | Rule |
|---|---|
| R5 | **`oauth2-client-credentials`**, a `credential-types` entry of core's package (tenant scope, `testable: true`). Properties: `tokenUrl` (an `https` URL on an approved host and allowed port, stored in WHATWG form, **binding**: `x-kn-secret-binding`, spec p3/05 C7), `clientId` (not a secret: it names the account, as `smtp-login`'s username does, p3/05 C23), `scope` (space-separated, optional, ≤ 1000), `audience` (optional), `authMethod` (`client_secret_basic` or `client_secret_post`, default basic), `apiBaseUrl` (binding: the base URL whose calls the token authorizes, so a token is never sent to another host). Secret: `clientSecret` (256–65536 bytes limit as p3/05 C22). `private_key_jwt` is not offered (open question 4). A credential of this type is used by an `apis` item exactly as `bearer-token` is (p6/10 C6), with the token minted by R6. |
| R6 | **The token is minted by core and stored sealed, never cached per pod.** On a call that needs a token, core opens the credential through the read capability `connectors.oauth2` (code in `core-vault`; p3/05 C13: the credential is the one the `apis` item names, never a caller-supplied name; destination check: `apiBaseUrl` equals the API's base URL). If the stored token (`credential_token`, sealed with the vault envelope of p3/05 C5, bound to the credential id and version) is absent, or its expiry is within `connectors.oauth2.skew-seconds` (default 60), core takes a per-credential advisory lock, **re-reads** (another pod may have refreshed), and only then calls `tokenUrl` through `kn-egress` (`grant_type=client_credentials`, the connect and total limits of `apis.call.*`, a response cap of 64 KiB, `Cache-Control: no-store` honoured). The answer's `access_token` is held as a `Secret<T>`, sealed, stored with `expiresAt = now + min(expires_in, connectors.oauth2.max-ttl-seconds)` (default cap 3600; a missing `expires_in` is `300`); a `token_type` other than `Bearer` (case-insensitive) is `CREDENTIAL_UNAVAILABLE`. One refresh serves every pod. The token appears in no log, span, run state, error, record or event. |
| R7 | **A secret in a path segment.** Some vendors carry the key in the URL path. The `api-key` credential's `in` gains `path`, with `name` the placeholder (`^[a-z][a-z0-9_]{0,30}$`) of one `{name}` segment of the operation's path template; core fills it percent-encoded as one segment (p6/10 C5's encoding), refuses an operation whose template lacks the placeholder, and adds the value (raw, JSON-escaped, percent-encoded, base64) to p6/10 C12's redaction set. The binding still pins the base URL. A path that echoes the secret in a vendor's `Location` header is not followed (`kn-egress` follows no redirect). |
| R8 | **Other credential types are unchanged**: `api-key` (`header` or `query` as before), `basic-auth`, `bearer-token` (p6/10 C6), `webhook-secret` stays the flow trigger's (p3/14 C2). The inbound secret of a connector is a different type (R24). |
| R9 | **The test of an `oauth2-client-credentials` credential** (`credential-tests`, spec p3/05 C15–C17): core requests a token and reports `PASSED` when the answer is `200` with a bearer `access_token`; `REJECTED` for `400/401` (`invalid_client`), `UNREACHABLE`, `TIMEOUT`, `DESTINATION_BLOCKED`, `TLS_FAILED` (the existing code vocabulary). The test token is discarded, not stored. Never a call to the vendor's API. |

### Calls and the request record

| # | Rule |
|---|---|
| R10 | **`connector-requests` is a system collection** (`kind: data`, route `/api/connector-requests`, read `VIEW_CONNECTOR_LOG`, no write by any caller; `PlatformWriter` only, as `credential-tests`). Fields: `connector`, `operation`, `status` (R18), `idempotencyKey`, `externalReference`, `correlation` (`{kind, id}`), `callerKind` (`flow`, `module`, `system`), `caller` (the flow run, install or module id), `mode`, `attempts`, `httpStatus`, `error` (`{name, cause?}`), `request` and `response` (the redacted exchange, R17), `requestBytes`, `responseBytes`, `durationMs`, `createdAt`, `sentAt`, `completedAt`, `expiresAt`. No secret, token, header value or raw body is a field. |
| R11 | **Call order.** `core_connectors::call(tenant, caller, connector, operation, input, options)` does, in order: (1) the connector exists and is `enabled` (else `Connector.Disabled`); (2) the caller is allowed (R29); (3) the operation exists; (4) `input` validates against the operation's input schema (`Connector.InputInvalid`, `cause` the first pointer, never a value); (5) limits (R31–R34); (6) in one short `TenantTx` the request row is inserted (`SENDING` for a synchronous call, `QUEUED` for an asynchronous one, R18) and the idempotency key is claimed (R12); (7) the send, **outside any database transaction**, with the enforced timeout (R13); (8) a second short `TenantTx` writes the outcome, the redacted exchange and the outbox event (R10, R27). Nothing remote happens inside a transaction (rule 8). |
| R12 | **Idempotency.** Every call carries an idempotency key: the caller's (`^[A-Za-z0-9_.:-]{1,200}$`) or, for a flow, the visit's call id (p3/10 C3). `(connector, operation, idempotencyKey)` is unique on `connector-requests`: a repeat returns the stored outcome (`replayed: true`) when it is definite, and **resumes** (re-sends with the same key to the vendor) when the stored status is `UNKNOWN` (R18). The key reaches the vendor in the header named by the operation's `idempotencyHeader` (default `Idempotency-Key`, p6/10 C9; `null` for a vendor with none: then a replay of an `UNKNOWN` request does **not** re-send and the status stays `UNKNOWN` until the vendor's callback or a poll settles it). A different input under a used key is `409 IDEMPOTENCY_KEY_REUSED` (`Connector.IdempotencyConflict` for a tool), compared by a SHA-256 of the canonical input stored on the row. Keys expire with the row (R19). |
| R13 | **Timeouts are enforced.** The call's timeout is the operation's `timeoutSeconds`, else the connector's, else `connectors.call.default-timeout-seconds` (default 30), at most `connectors.call.max-timeout-seconds` (default 120); a larger value is refused on save (`maximum`). It is the `kn-egress` total limit (api-backed) or the port call's deadline (module-backed) and an outer timer. Expiry is `Connector.Timeout` with the request `UNKNOWN`, never `FAILED` (the vendor may have acted). Connect timeout, byte caps and TLS are p6/10 C8, C14's. |
| R14 | **Retry and backoff are connector data.** `retry`: `{maxAttempts (1–10, default 1), initialSeconds (1–3600), factor (1–10), maxSeconds (1–86400), jitter (0–1), on: [classes]}` with classes from `unreachable`, `timeout`, `rate-limited`, `server-error` (a `4xx` other than `429` is never retried). A call with `maxAttempts` above 1 is **asynchronous** (R15). A synchronous call (the default) makes one attempt and answers a retryable error with `retryable: true` and `retryAfterSeconds`, so a flow's `Retry` (p3/02) or kn-notify's own queue (p10/13 R5) does the waiting. A repeat of an operation that is not `idempotent` and has no `idempotencyHeader` is refused on save when `maxAttempts` > 1 (`400 retryNeedsIdempotency`). `Retry-After` of a `429`/`503` overrides the computed delay up to `maxSeconds`. |
| R15 | **Asynchronous calls and polling.** `options.mode: "async"` (or `maxAttempts` > 1) inserts the request `QUEUED` and returns it at once (`202`-style for the public route, an `output` of `{requestId, status: "QUEUED"}` for a tool); a job of type `connector.attempt` (spec p3/01, `kn-jobs`: lease, run-at, attempts, per-tenant claim in the tenant's `TenantTx`) makes each attempt under R11 steps (7)–(8) and re-queues itself at the backoff. An operation with `poll: {operation, everySeconds, maxSeconds}` is checked by the same job type: after the vendor accepts, the named read operation runs every `everySeconds` (≥ 5, `connectors.poll.min-seconds`) until its answer maps to a terminal status (`statusMap`, R22) or `maxSeconds` passes (`EXPIRED`). A poll counts against limits like a call. |
| R16 | **Error names** (catchable by a flow, spec p3/03 C6; the derived tools' `errors`): `Connector.Disabled`, `Connector.InputInvalid`, `Connector.RateLimited` (our limit or a vendor `429`), `Connector.Rejected` (a definite `4xx` refusal; `cause` the vendor's allowlisted code if the operation's `errorCodePath` finds one), `Connector.ServerError`, `Connector.Unreachable`, `Connector.Timeout`, `Connector.Unavailable` (module-backed provider down), `Connector.CredentialUnavailable` (p6/10 `Api.CredentialUnavailable`'s role), `Connector.DestinationBlocked`, `Connector.IdempotencyConflict`. Each carries `cause` ≤ 1000 characters of static text and the codes above only. A vendor's error body is **never** copied into `cause`. |
| R17 | **What is recorded is an allowlist.** The operation's `record` is `{request: [pointers], response: [pointers]}`: RFC 6901 pointers into the operation's input and into the parsed response. Only members at those pointers are stored in `request` and `response` (default `[]`: the row holds status, sizes, timing and the error name only). A pointer that reaches a member whose input-schema property is `x-kn-classification: secret` or `sensitive` is refused on save (`400 recordClassified`); a `pii` member is allowed only when the connector's `record.allowPii` is true (default false). Even then p6/10 C12's value redaction (every injected secret in every encoding) runs over the stored text. Each stored side is at most `connectors.record.max-bytes` (default 16 KiB); over it the side is stored as `{"truncated": true, "bytes": n}`. The raw request and response are never persisted. |
| R18 | **Status.** `QUEUED` (async, not yet attempted), `SENDING` (leased by a worker), `PENDING` (the vendor accepted and a result is expected: the operation has `awaitsCallback` or `poll`), `SUCCEEDED`, `FAILED` (a definite refusal or exhausted retries), `UNKNOWN` (sent, no definite answer: timeout, connection lost), `EXPIRED` (`PENDING` past `callbackTimeoutSeconds`, default 86400, ≤ `connectors.callback.max-timeout-seconds` 2592000), `CANCELLED` (the caller's flow or an admin ended it). Transitions only forward: `QUEUED → SENDING → (PENDING \| SUCCEEDED \| FAILED \| UNKNOWN)`, `UNKNOWN → (SENDING \| PENDING \| SUCCEEDED \| FAILED \| EXPIRED)`, `PENDING → (SUCCEEDED \| FAILED \| EXPIRED \| CANCELLED)`; a terminal row never changes (a late callback for it is stored as an inbound event, R22, and changes nothing). The write is a conditional update on the old status (spec p6/02 C21's `If-Match` style), so two writers cannot both finish a request. |
| R19 | **Retention.** A request row expires at `createdAt + connectors.requests.retention-days` (tenant tier, default 90, 7–3650) and the job `connectors.requests.retention` (a `job-types` row, spec p3/04) deletes it, dry-run until armed. A non-terminal row is never deleted. Idempotency keys are kept as long as their row, so a key repeated after expiry is a new call (documented in the connector runbook). |

### Inbound messages

| # | Rule |
|---|---|
| R20 | **The route** `POST /{slug}/connector-events/{connector}`: a `public` route of core's package (spec p1/10; `base: root`, `tenant: true`, `auth: public`: no credential read, a `tid`-only assertion, the caller's `Authorization` and `Cookie` never reach core, as p3/14 C6; `maxBodyBytes` `connectors.inbound.max-body-bytes` default 262144). `connector-events` joins the reserved path segments (`core_model::ui_routes`, as `hooks`). A connector enables it with `inbound: {enabled, scheme, signatureHeader, timestampHeader?, eventIdPath, referencePath, statusPath?, statusMap, secret, toleranceSeconds}`. A module-backed connector with its own signature scheme instead receives the vendor on its own public route (spec p4/06 R8) and reports through R23's `POST /api/connector-inbound`. |
| R21 | **Checks come in this order, with one answer for every failure to authenticate.** (a) Body size (`413`); content type `application/json` (`415`); then, before the body is read, one of the tenant's `connectors.inbound.max-concurrent-verifications` slots on this replica (platform, 1–256, default 16; none free is `503` with `Retry-After: 1`, before any lookup, as p3/14 C8 b); (b) the connector name resolves to an `enabled` connector with `inbound.enabled` in this tenant's registry, **read from a snapshot refreshed on `ConfigChanged`** (rule 3; an unknown, disabled or foreign name takes the same path as a bad signature); (c) the signature headers parse (each exactly once, the timestamp in `toleranceSeconds` of now, default 300, ≤ `connectors.inbound.max-tolerance-seconds`) ; (d) the verify-only capability `connectors.inbound` (R24) answers `Verified`. Anything else is **one** `401` with `application/problem+json`, identical in status, headers and body (p3/14 C8, C11), after no database write and no lookup that varies by name; only `Verified` reaches (e). (e) The body is an I-JSON object (`400` otherwise). Per-connector `limits.inboundPerMinute` (R31) answers `429` here, after authentication so it cannot be used to probe. |
| R22 | **Matching.** From the verified body core reads, by the connector's JSON pointers, `eventId` (the vendor's delivery id), `reference` (the external reference) and `status` (mapped through `statusMap`: an object from vendor values to `SUCCEEDED`, `FAILED` or `PENDING` (a progress notice); an unmapped value is stored and changes nothing). The body, redacted by the **operation's** response allowlist, is stored as a `connector-events` row (`eventId`, `reference`, `statusRaw`, `matched`, `requestId`, `receivedAt`, `redacted`), unique on `(connector, eventId)`: a redelivery changes nothing and answers `202` (p3/14 C10's rule). The request is the one with that `externalReference` on this connector in a non-terminal status; two matches are impossible (`(connector, externalReference)` is unique among non-terminal rows). Where `eventIdPath` finds nothing, the delivery id is the SHA-256 of the body. |
| R23 | **Effect.** A matched event with a mapped status moves the request by R18 in one `TenantTx` (conditional update), stores the redacted response, sets `completedAt`, writes the outbox events of R27 and, for a request a flow waits on, delivers its signal (R26). An event for a **terminal** request is stored `matched: true, requestId, ignored: true` and changes nothing. A **module-backed** connector's module reports the same through `POST /{slug}/api/connector-inbound` (JSON:API, the install's principal with `CALL_CONNECTORS`, spec p4/07 C8's style of check): attributes `connector`, `reference`, `status`, `eventId`, `output?` (validated against the operation's output schema and redacted); the same function runs. An event that matches no request is stored `matched: false` (an **orphan**) and answered `202`: a vendor retries a non-2xx forever, and the message may have arrived before the call's own answer committed. |
| R24 | **Verification is a verify-only capability.** The credential type `connector-webhook-secret` (core's package, tenant scope, `testable: false`): properties `connector` (the connector's name, **binding**), `scheme` (`standard-webhooks`, `hmac-sha256-header` or `shared-secret-header`, a closed catalog `signature-schemes`), `encoding` (`hex` or `base64`, for the hmac scheme), `signedPayload` (`body` or `timestamp.body`); secret `{key, previousKey?}` (rotation: both verify, p3/14 D7). The capability `connectors.inbound` takes the material (headers named by the connector, the raw body bytes) and answers `Verified` or `Refused`, never the key (p3/05 C13's verify-only kind, as `flows.webhook`); comparison is constant-time; `Verified` sets `lastUsedAt` at most once a minute and counts, `Refused` counts and writes nothing. `standard-webhooks` is p3/14 C8's check; `hmac-sha256-header` signs the raw body (or `<timestamp>.<body>`); `shared-secret-header` compares one header. A scheme the catalog lacks (a JWT-signed message, a vendor-specific canonical string) is a module-backed connector's job, not a platform scheme. Setting or clearing the secret needs `MANAGE_CONNECTORS` and, on a PAT, consent (spec p3/05 C10). |

### Flows, events and the other callers

| # | Rule |
|---|---|
| R25 | **Each operation is a derived `flow-tools` row**, key `connector.<connector>.<operation>`, `kind: connector-operation`, `owner: core`, `category: connector` (p6/10 C3's mechanism: written in the same `TenantTx` as the connector, removed with the operation, `409 IN_USE` for one a flow still uses). Its `inputSchema` is the operation's; its output is `{requestId, status, output?, externalReference?, replayed}`; its `errors` are R16; `idempotent` and `retry` come from R14. The task's parameters are `.$` queries over the run state (p3/02 C2). The flow's visit call id is the idempotency key (R12). |
| R26 | **A flow may wait for the result.** An operation with `awaitsCallback` and a task with `await: true` makes the task start the request and then **wait** (p3/08): the run is `WAITING` with `waiting.signal = {name: "connector-result", key: <requestId>}`; when the request becomes terminal, core delivers that signal (internal delivery as the platform, p3/08 C9; the sender recorded as the connector) with payload `{status, output, externalReference}` and the task's result is the payload; `callbackTimeoutSeconds` is the wait's `timeoutSeconds` (raising `States.Timeout`, p3/08 C11). A run cancelled while waiting cancels its `PENDING` request (`CANCELLED`, R18), and the vendor is not told (an operation with a `cancelOperation` is called by the job, best effort). |
| R27 | **Events through the outbox** (rule 8), `event-types` rows of core's package with `audit: false`: `connector-request.created`, `connector-request.updated` (every status change) and `connector-request.completed` (terminal), subjects `kelta.event.<tenantId>.connector-request.<kind>` on `KELTA_EVENTS` (the existing events stream; no new stream); the payload is ids, names, `status` and `error.name`, never the exchange. They are triggerable (spec p3/09): a flow can start when a request completes. A connector change broadcasts `ConfigChanged` like any config type (rule 3); the inbound registry of R21(b) and the limits are rebuilt only there. |
| R28 | **A managed API is called through its connector only.** An `apis` item named by a connector has its `api.<api>.<operation>` flow tools refused with `Api.Managed` at run time (and the designer hides them), so a flow author cannot go around enablement, limits and records. An `apis` item no connector names behaves as in p6/10. |
| R29 | **Who may call.** `allowedCallers` on the connector: `{flows: bool (default true), modules: [module ids], system: [module ids]}`. A flow caller needs the flow's run-as to hold `CALL_CONNECTORS` (R42); a tenant module is an install's service principal listed in `modules` and holding `CALL_CONNECTORS` through consent; a **system** module (kn-notify) must be listed in the connector's `system` **and** in the platform guard setting `connectors.system-callers` (platform scope, default `[]`, seeded `["kn-notify"]` by kn-notify's package), so a tenant admin alone cannot make a system module call a vendor. A user's session token calls nothing directly (as a port, p4/07 C8). |
| R30 | **One call function, three doors.** (a) The flow tool (R25). (b) `POST /{slug}/api/connector-calls` (JSON:API, `openapi/core/connector-calls.yaml`, a tenant module's install principal with `CALL_CONNECTORS`; attributes `connector`, `operation`, `input`, `idempotencyKey` (required), `correlation?`, `mode?`, `timeoutMs?`; answer `201` of type `connector-calls` with `requestId`, `status`, `output`, `error`, `replayed`, `Cache-Control: no-store`; the caller is checked against R29 in the order of p4/07 C8 (principal, install active, body, then permission, then rate)). (c) `POST /internal/connector-calls` on core's internal listener for system modules, authorized by the signed system call of p4/07 C9 (`typ` `kn-system-call+jwt`, `body_sha256`, single-use `jti`; the module id and tenant come from the assertion, never the body), with p4/07 C9's answers. All three call `core_connectors::call` (R11). **Amendment (p10/13 R6, 2026-12-16):** kn-notify holds no key to sign a `Kn-System-Call`, so for it (c) is `POST /internal/notify/connector-calls`, authorized by the internal token alone as the vault capability reads are, with the tenant in the body (`tenantId`) and the caller fixed as `kn-notify`. R29 is unchanged: the connector's `allowedCallers.system` and `connectors.system-callers` must both list it. The signed `/internal/connector-calls` stays for a system module that can sign. |

### Limits

| # | Rule |
|---|---|
| R31 | **Per-connector limits** (`limits`): `perMinute` (1–100000), `perDay` (1–10,000,000), `concurrent` (1–1000: in-flight requests, `SENDING` rows), `inboundPerMinute` (1–100000). Each is optional (unset = only the tenant's), counted in one row per (tenant, connector, window) under the row's lock in its own short `TenantTx` (the pattern of spec p6/10 C13, p10/13 R49), so every pod shares it. A call over a limit is `Connector.RateLimited` with `retryAfterSeconds`, request row `FAILED` (not recorded when the limit is the tenant's budget, R32); an **async** call over a limit is re-queued for the next window without spending an attempt (p6/10 C13). |
| R32 | **The tenant's budget stays.** Every connector call also consumes `apis.call.max-per-minute` (p6/10 C13) when api-backed, and `connectors.call.max-per-minute` (tenant tier, default 3000, 1–100000) always, so one noisy connector cannot starve the rest. |
| R33 | **A vendor's own limit pauses the connector.** A `429` or `503` with `Retry-After` (seconds or an HTTP date) sets `pausedUntil` on the connector's usage row (at most `connectors.call.max-pause-seconds`, default 300); calls in that time fail fast with `Connector.RateLimited` and the remaining seconds, without contacting the vendor (`connectors.call.honor-retry-after`, default true). |
| R34 | **Concurrency is bounded per process too**: at most `connectors.call.max-in-flight` (platform, default 256) calls per process, so a slow vendor holds no more than that many tasks; excess calls wait for the call timeout and then fail `Connector.RateLimited`. |

### The test double and conformance

| # | Rule |
|---|---|
| R35 | **`mode: double`.** A connector in `double` mode never leaves the platform: core answers from the operation's `double` data, `{examples: [{when: [{pointer, equals}], status, body, error?, callback?: {afterSeconds, status, body, deliveryId?}}], default}`, matched in order against the input. `callback` makes core deliver an inbound event to itself through R22–R23 after the delay (a job, no HTTP), signed by no one and marked `source: double`. The request row carries `mode: double`, the tool output `double: true`. The double's bodies obey R17's redaction when stored. `mode: double` is refused unless `connectors.double.allowed` (tenant tier, default true; a platform operator turns it off for a production tier) and flips with `MANAGE_CONNECTORS`; switching a connector to or from `double` is a config change in the audit (R40). |
| R36 | **A vendor stand-in** for the test stacks (`compose/vendor-stand-in/`, beside `github-stand-in/`, a new host name on the stand-in's certificate as p6/10 C20 did for `api.stand-in.test`): an HTTPS server that answers `POST /accept` with a reference, `POST /echo-idempotent` (the same answer for the same key, `409` for a different body), `GET /status/{ref}`, a token endpoint (`POST /oauth/token`: client-credentials with basic or post auth, `expires_in` from a query parameter, a counter of how many tokens were minted), `429` with `Retry-After`, a configurable delay and failure count (`failTimes=n`, `delayMs`), and a **signed callback** to a URL given in the request (`callbackAfterMs`), signed with each scheme of R24 and with a wrong key on request. It is test-only: its CA joins the Phase test CA bundle (a security path, p4/15's list). |
| R37 | **`kn-conformance` gains a `connector` kit** (kn-sdk-rust `kn-conformance`, spec p4/10 C27–C31's report format `conformance-report.v1`). For a module-backed connector's module it checks: the `call` operation validates the envelope; a repeat with the same `idempotencyKey` and input returns the same answer and performs the vendor effect once (counted by the stand-in); a different input under a used key is `Connector.IdempotencyConflict`; every declared error name is in R16's list; the module times out inside the call's `timeoutMs`; no answer, error `cause` or log line holds a canary secret planted in the credentials; and its reported inbound events carry the fields of R23. `kn-module-stub`'s conformance stub gains a `conformance-stub.connector` port to run the kit against. |
| R38 | **A config connector's self-test.** `POST /api/connector-tests` (JSON:API, `MANAGE_CONNECTORS`, rate-limited like `credential-tests`, p3/05 C15) runs, for the named connector, (1) the credential test (R9 for OAuth 2.0), (2) one operation marked `safeToTest: true` against the vendor in `live` mode (its input from the operation's `testInput`), (3) a signed message of the connector's own scheme sent to the connector's inbound route from core (with the connector's `connector-webhook-secret`, verify only: core signs through the same capability's twin `connectors.inbound-selftest`, so the key still never leaves the vault, to confirm) and answers `{credential, operation, inbound}` each `PASSED` or a code. A connector with no `safeToTest` operation tests the credential and the inbound only. |

### Security, audit and operations

| # | Rule |
|---|---|
| R39 | **Tenant isolation by type.** Every statement runs in a `TenantTx`; the unauthenticated receiver binds only after authentication, to the tenant of the slug with a labelled `NodeBinding::root` listed in core's scan test (p9/03 R38); connector records are `treeScope: tenant` and read by an admin binding. The idempotency key, the reference and `(connector, eventId)` are unique **per tenant**, so one tenant's key can never replay or match another's. |
| R40 | **Audit.** Security `event-types` rows (spec p2/11, category `connector`, `audit: true`): `connector.enabled`, `connector.disabled`, `connector.mode-changed`, `connector-webhook-secret.set` (the credential's own `vault-credential.*` events also fire), and `connector-inbound.refused` **coalesced** per connector over `connectors.inbound.audit-window-seconds` (default 300) with a `repeats` count (spec p5/08's token-issue coalescing), so a flood cannot fill the audit log. Request rows are not audit events. |
| R41 | **Metrics, no tenant, vendor-name or reference label** (spec p5/13 C22): `kn_connector_calls_total{kind,outcome}` (`kind` `api` or `module`; `outcome` the R16 name or `ok`), `kn_connector_call_duration_seconds{kind}`, `kn_connector_inbound_total{outcome}` (`verified`, `refused`, `duplicate`, `orphan`, `matched`, `ignored`), `kn_connector_token_refreshes_total{outcome}`, `kn_connector_requests_pending` (gauge). Spans carry the route and the outcome, never the body, headers, query or reference. |
| R42 | **Permissions** (new, in core's package, `setupGrade: true` for the first two): `MANAGE_CONNECTORS` (write connectors, their secrets, mode; PAT writes of secrets, `mode` and `enabled` need consent as p3/05 C10), `CALL_CONNECTORS` (call an operation: a flow's run-as, a module install), `VIEW_CONNECTOR_LOG` (read requests and events). Holding `MANAGE_EGRESS` (p6/10 C2) is still required to approve a vendor's hosts; the three roles stay three: hosts, credentials, connectors. A flow author needs `MANAGE_WORKFLOWS` and a run-as that holds `CALL_CONNECTORS`; a run-as without it fails `Connector.Forbidden` (p3/06 C17's coverage test for what the run-as may do). |
| R43 | **Pages are seeded views** (p3 design call 8): a connector list and detail (`/setup/connectors`, `setupCategory: automation`, `VIEW_SETUP`), the request log with filters on `connector`, `status`, `externalReference`, `correlation`, the orphan events list, an enable switch and a mode switch, and a test button (R38). No UI code. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `connectors` is a new config type above `apis`, not a new kind of API; api-backed connectors reuse p6/10's operations, hosts and credentials. | yes (new type) | One request builder, one egress path; a connector adds only what p6/10 lacks. |
| C2 | Module-backed connectors through one port `<module-id>.connector` and a data list of operations. | yes | The platform validates, limits and records whatever the module does; a vendor adapter needs no platform change. |
| C3 | The `oauth2-client-credentials` type with a sealed, single-flight token store (R5, R6), and `api-key` `in: path` (R7). | yes | p6/10 §4 listed them as "when a tenant needs it". A per-pod cache would break p3/05 C20's no-secret-in-memory rule and multiply token calls. |
| C4 | Every call writes a `connector-requests` row with an allowlisted record. | yes | The tenant can answer "what did we ask, what came back". p6/10's result lived in the run state only. |
| C5 | Inbound messages are verified (one scheme catalog, a verify-only capability), matched to a request by external reference and stored, with orphans kept. | yes | p3/14 starts flows only; vendors answer later about a specific request. |
| C6 | Flows can wait on a request through a signal (R26). | yes | Uses p3/08 as built; no poller in the flow engine. |
| C7 | Connectors default `enabled: false`; a bundle cannot turn one on. | yes | Per-tenant enablement is a decision with a consent (R2). |
| C8 | `api.*` tools of a managed `apis` item are refused (R28). | yes | One controlled path. |
| C9 | New route `connector-events/{connector}` and reserved segment; new public route `connector-calls`; new internal route. | yes | Three doors, one function. |
| C10 | New settings `connectors.*` (call, record, poll, callback, inbound, oauth2, double, requests retention, system-callers). | no | Rule 1; seeded defaults in core's package. |
| C11 | New permissions `MANAGE_CONNECTORS`, `CALL_CONNECTORS`, `VIEW_CONNECTOR_LOG`. | yes | R42. |
| C12 | New vault types `oauth2-client-credentials`, `connector-webhook-secret`; new capabilities `connectors.oauth2`, `connectors.inbound` (verify-only), `connectors.inbound-selftest`. | no | R5, R6, R24. |
| C13 | `kn-conformance` connector kit and `kn-module-stub` port; the vendor stand-in. | no | R36, R37. |
| C14 | `kn-notify` manifest `requires` the connector call (the platform setting `connectors.system-callers`). | no | p10/13's providers. |

## 4. Not ported

Nothing is ported. What this slice does **not** take on:

| What | Why |
|---|---|
| Any named vendor adapter (identity, screening, banking, signature evidence, payments, accounting) | A tenant's configuration or a module author's code (spec p4/10 SDK); CLAUDE.md rule 0. |
| User-delegated OAuth 2.0 (authorization code, refresh tokens) against a vendor | Needs a browser redirect and a per-user token store; open question 4. |
| `private_key_jwt` and mutual-TLS client authentication | Open question 4; a module-backed connector does either with its own key. |
| SFTP or file drops | A module-backed connector; the framework only wraps the call, request and callback. |
| Ledger and money semantics of a payment instruction | p10/03 and p10/04; a connector sends an instruction and records the answer. |
| A generic "poll everything" scheduler | Only `poll` on an operation (R15), per request. |

## 5. Open questions

For Craig. Each has my recommendation.

1. **Is a connector a new type or an extension of `apis`?** R1/C1 make a new type over `apis`. *Recommend as written*: `apis` stays a plain outbound description a flow can use alone; the connector layer is only worth its weight where a result comes later or records are needed.
2. **Raw payload storage.** R17 stores nothing unless listed. Some tenants will want the full vendor answer for disputes. *Recommend keep the allowlist*: store a document through the files module (p6/04) from a flow when a tenant needs the raw answer, with that module's own retention and encryption, not in a log table.
3. **Refuse `mode: double` on production?** R35 lets a platform operator turn it off per tier. *Recommend that*, default on, because tenants without a vendor sandbox need the double.
4. **Authorization-code, `private_key_jwt`, mTLS.** Deferred (§4). *Recommend `private_key_jwt` next* (a vault key type reusing `kn-jose`): several vendors require it for server-to-server access.
5. **One scheme catalog or open?** R24 offers three schemes. *Recommend closed*: a signature scheme is a security mechanism; a new one is code in the verify-only capability and a security review.
6. **Self-test signed message (R38).** Signing in the vault so the key stays put needs a second capability. *Recommend allowing it*; otherwise the inbound path is only testable by a real vendor.
7. **Which system module may call connectors?** R29 requires a platform setting and the connector's list. *Recommend both*: a tenant admin must not be able to make a system module call a destination alone.
8. **Orphans (R23).** Keep them, bounded (`connectors.events.max-orphans` per connector, default 1000, oldest dropped), visible in a view. *Recommend yes*; the race between a vendor's fast callback and our own commit is real.

## Build status (2026-12-16)

**Built and tested:** the vault types `oauth2-client-credentials` and `connector-webhook-secret`, `api-key` with
`in: path`, the verify-only `connectors.inbound` capability and its self-test (R5-R9, R24, R38 core);
`core-connectors` (the call function, status machine, retry and backoff, idempotency, record allowlist,
double mode, inbound matching, limits; R11-R18, R22, R31-R35, R41); the `connectors`, `connector-requests` and
`connector-events` collections, migration `0320`, permissions and `connectors.*` settings (R1, R10, R42);
the SQL request store with outbox events and the inbound decision in kn-core (R12, R18, R22, R23, R27, R31-R33);
the `connector-rules` validation hook (R1-R3, R13, R15, R17, R35 on save); the inventory rows.

**Built since (2026-12-16, second session):** the api-backed sender over `api_calls::Caller::prepare_entry` (idempotency key and minted bearer injected; Api.* mapped to Connector.* with static causes) and the module sender (port `<module>.connector`, op `call`; a module's error cause is never copied) (R4, R30); the OAuth 2.0 token mint with single-flight refresh under a per-credential advisory lock, held across the bounded egress call (R6, R9); the public route `/{slug}/connector-events/{*connector}`, its rule-3 registry fed by `ConfigChanged`, the reserved UI segment and the body cap (R20, R21); the `connector.attempt` job (attempt, `poll`, `expire`, `double-callback`) with the request's input in the job payload (8 KiB cap, no raw input is persisted), and `core.connectors.retention` (dry run until the scheduled job's `armed` parameter is true) (R14, R15, R19); the doors `POST /{slug}/api/connector-calls`, `POST /{slug}/api/connector-inbound`, `POST /{slug}/api/connector-tests` and `POST /internal/connector-calls` (R23, R29 doors, R30, R38); the contracts `openapi/core/connector-calls.yaml`, `connector-events.yaml`, `openapi/internal/connectors.yaml`, `schemas/connectors/connector-calls.v1`, the `connector-request.*` event types (subjects moved to `kelta.event.<tenantId>.connector-request.<kind>` on `KELTA_EVENTS`: no new stream); the runbook `kn-core/docs/runbooks/connectors.md`.

**Built since (2026-12-16, third session):** R25: the derived `flow-tools` rows `connector.<c>.<op>` (kind `connector-operation`, a new `flow_tool.connector` column and the `flow_tool_derived` check, migration `0350`), written by the `connectors` effect hook as the API tools writer; api-backed connectors re-derive only on the connector's own save. R26: the task member `await`; the engine's `ConnectorSlot`/`ConnectorTool`; a pending request that a task awaits (`connector_request.awaited`) parks the run on a `connector-result` signal keyed by the request id, sent by `TenantStore::finish` and `inbound::receive` as a direct signal row (`core_flow_runs::deliver_signal`); a run that ends cancels its awaited `PENDING` requests (events `connector-request.updated/.completed` emitted). R28: `Api.Managed` (definite) from the api tool for an item a connector manages. R27: the three `connector-request.*` events are triggerable (`readPermission` `VIEW_CONNECTOR_LOG`, generated `inputSchema`). R40: `connector.enabled/.disabled/.mode-changed` (an effect hook and delete guard), `connector-webhook-secret.set` (from the vault credential hook) and the coalesced `connector-inbound.refused` (`connectors/refused.rs`: the window row of `connector_inbound_audit`, the first event, and a `connector.attempt` task `refused-close` at the window's end writing the closed event with the count; written after the answer is decided, only for a known connector; window `connectors.inbound.audit-window-seconds`, default 300); catalogs, `kn-audit` entries and details, examples and the `connector` audit target.

**Built since (2026-12-16, fourth session):** R36, R37: the `kn-conformance` connector kit (seven checks, `connector.envelope-validated`, `.idempotent-replay`, `.key-conflict`, `.error-names`, `.timeout-inside`, `.no-canary`, `.inbound-fields`, listed in `checks.rs` and in every golden), the `conformance-stub.connector` port (`kn-module-stub`, op `call` and an `effects` read, one in-memory effect per idempotency key) and a `connector` fixture in `conformance-fixtures.v1`; the port's `errorName` enum gained `Connector.InputInvalid` and `Connector.IdempotencyConflict`. The vendor stand-in is `compose/vendor-stand-in` (HTTPS on 443 for `vendor.stand-in.test`, admin HTTP on 8080, the overlay `compose/overlays/connectors.yaml`, `KN_CONNECTORS=1` in `scripts/stack-origin.sh`); its name-constrained CA is the seventh in `compose/test-ca-bundle.test-only.pem` and, with the overlay, a listed security path. C14: realized as the seeded default of `connectors.system-callers`, `["kn-notify"]`: a module package seeds only setting definitions and a manifest `requires` names ports only, so the kn-notify manifest is unchanged and p10/13 consumes the setting. R43: the views `core.connectors`, `core.connectors.new`, `core.connectors.edit` and the routes `/connectors`, `/connectors/new`, `/connectors/:id` (setup category automation). R29: a flow run's call is checked against the run-as identity's `CALL_CONNECTORS` (`Connector.Forbidden`, definite), in `connectors/flow_tool.rs`. The acceptance specs `connectors.spec.ts`, `connectors-inbound.spec.ts` and `connector-modules.spec.ts` carry the stand-in and module cases, gated by `forSlice('p10/16')`; the stand-in cases skip without `VENDOR_STAND_IN_ADMIN`.

**Built since (2026-12-16, fifth session):** R38's UI half: the record action `core.connectors.test` (kn-shell's setup bundle, `core/connectorTest.tsx`, offered to `MANAGE_CONNECTORS` holders) on the seeded `core.connectors.edit` view through `kn.config-editor`'s `actions` prop: one confirm posts one `connector-tests`, and the dialog shows the credential, operation and inbound parts as closed words, never a vendor answer or a server detail; copy is `core.connectorTest.*` in the setup messages and kn-core's `ui-messages`. R26: a user's cancel of a flow run (a `PATCH` of `status: CANCELLED`, a path the engine's own finish does not see) cancels the run's and its subflows' awaited `PENDING` requests through the effect hook `connector-run-cancel` on `flow-runs`, with both request events. DB tests: `authz_it::connector_audit::{a_run_as_without_call_connectors_is_forbidden, enable_disable_and_mode_changes_are_audited, the_webhook_secret_set_is_audited_without_the_key, refused_deliveries_are_coalesced_per_window}` (R29, R40, through the real write path and the audit relay), `authz_it::connectors::cancelling_a_pending_request_moves_only_pending_rows` (R26), and the engine's `records_it::flow_runs::connector_wait::{an_awaiting_task_parks_and_resumes_with_the_result, a_cancelled_run_cancels_the_requests_it_awaited}` (R26, with a test connector runtime over the real engine and queue).

**Vendor overlay verification (2026-12-18).** All 28 cases in `connectors.spec.ts` and
`connectors-inbound.spec.ts` passed on the rebuilt all-in-one Linux image with PostgreSQL, NATS
and the HTTPS vendor stand-in. The fixture used a separate flow launcher with `CALL_CONNECTORS`,
a standard member and a second tenant. It verified OAuth token reuse, request and response
redaction, timeout to `UNKNOWN`, vendor `Retry-After` pausing, local doubles, signed callbacks and
audit events. API-backed operation resolution carries the connector's timeout and double data.
The module-backed suite and a browser test of the self-test dialog remain separate verification work.

**Open questions resolved in code:** Q1-Q8 as recommended. Additions the spec lacked: a request may move
`SENDING -> QUEUED` (an async retry requeue) and `QUEUED -> FAILED/CANCELLED`; an api-backed connector keeps the
per-operation extras (`reference`, `record`, `awaitsCallback`, `poll`, `errorCodePath`, `safeToTest`, `testInput`, `timeoutSeconds`, `double`)
in an `operationSettings` member keyed by operation, because `apis` items cannot carry them (R3); a replay of a
terminal request answers its allowlisted `response`, since no raw body is stored (R11, R17); the tenant's call
budget (R32) lives in `connector_call_budget`.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R3 | `connectors.spec.ts › an api-backed connector names an apis item and shows its operations`; `› a module-backed connector lists operations as data` | `acceptance/automation` (black-box) |
| R2 | `connectors.spec.ts › a connector from a bundle lands disabled`; `› enabling an incomplete connector is 400 connectorIncomplete naming what is missing`; `› a disabled connector fails Connector.Disabled and records it` | black-box |
| R4, R30 | `connector-modules.spec.ts › a module provides the connector port and core records the call`; `› a provider that is down is Connector.Unavailable` | `acceptance/modules` |
| R5, R9 | `connectors.spec.ts › an API can use an OAuth credential bound to its own base URL (R5)` and `credentials.spec.ts › oauth2-client-credentials binds tokenUrl and apiBaseUrl`; `› its test passes with a good secret and answers REJECTED for invalid_client`; `core_vault::oauth2::tests::{token_type_must_be_bearer, response_cap}` | black-box; kn-core |
| R6 | `connectors.spec.ts › two calls in a minute mint one token`; `kn_core::authz_it::connectors::two_pods_refresh_once_under_the_lock`; `::the_token_reaches_no_log_span_event_or_record` (canary); `::a_rotated_secret_drops_the_stored_token` | black-box; kn-core integration |
| R7 | `connectors.spec.ts › a path-placed key is filled into the template and redacted from the answer`; `core_vault::api_key::tests::path_placeholder_is_required` | black-box; unit |
| R8 | `credentials.spec.ts` (unchanged cases) | black-box |
| R10, R17 | `connectors.spec.ts › the request row holds only allowlisted members`; `› a pointer to a secret-classified member is refused on save`; `› a stored exchange never holds the injected secret`; `core_connectors::record::tests::{allowlist_only, truncation, pii_needs_allowPii}` | black-box; unit |
| R11, R12 | `connectors.spec.ts › the same key replays the stored outcome`; `› a different input under a used key is 409`; `› an UNKNOWN request is re-sent with the same key`; `kn_core::authz_it::connectors::concurrent_calls_with_one_key_send_once` | black-box; kn-core integration |
| R13 | `connectors.spec.ts › a call past its timeout is Connector.Timeout and the row is UNKNOWN`; `› a timeout above the maximum is refused on save` | black-box |
| R14, R15 | `connectors.spec.ts › an async call retries with backoff and honours Retry-After`; `› a non-idempotent operation cannot retry`; `› a poll operation settles a pending request`; `core_connectors::retry::tests::{backoff_with_jitter, retry_after_overrides}` | black-box; unit |
| R16 | `connectors.spec.ts › error names are catchable and carry no vendor body`; `core_connectors::errors::tests::cause_is_static` | black-box; unit |
| R18 | `core_connectors::status::tests::transitions_only_forward`; `kn_core::authz_it::connectors::two_writers_cannot_both_finish`; `connectors-inbound.spec.ts › a late callback for a terminal request changes nothing` | unit; kn-core; black-box |
| R19 | `core_connectors::retention::tests::dry_run_until_armed_and_never_deletes_nonterminal` | unit |
| R20, R21 | `connectors-inbound.spec.ts › every unauthenticated delivery answers the same 401`; `› an unknown, a disabled and a foreign connector answer the same 401`; `› a body over the cap is 413, a non-JSON body 415`; `› a stale timestamp is the same 401`; `kn_core::authz_it::connectors::nothing_is_written_before_authentication` | black-box; kn-core |
| R22, R23 | `connectors-inbound.spec.ts › a signed event finishes the request it names`; `› a redelivery of one event id changes nothing`; `› an event with no matching request is stored as an orphan and answered 202`; `› an orphan is adopted when its request records the reference` | black-box |
| R23 | `connector-modules.spec.ts › a module reports an inbound result through connector-inbound` | `acceptance/modules` |
| R24 | `connectors-inbound.spec.ts › each scheme verifies and the wrong key is refused`; `› a rotated key verifies with both`; `core_vault::capabilities::tests::connectors_inbound_never_returns_the_key`; `::compares_in_constant_time`; `::the_secret_binds_to_one_connector` | black-box; kn-core |
| R25, R26, R28 | `connectors.spec.ts › each operation is a connector tool`; `› an awaiting task waits and resumes with the result`; `› a cancelled run cancels its pending request`; `› a managed api tool is Api.Managed` | black-box |
| R27 | `connectors.spec.ts › request events reach a flow trigger`; `kn_core::authz_it::connectors::events_go_through_the_outbox` | black-box; kn-core |
| R29 | `connectors.spec.ts › a flow whose run-as lacks CALL_CONNECTORS fails Connector.Forbidden`; `connector-modules.spec.ts › a module not listed is 403`; `kn_core::authz_it::connectors::a_system_caller_needs_both_the_setting_and_the_connector_list` | black-box; kn-core |
| R30 | `connectors.spec.ts › the internal route answers with a signed system call and refuses a replayed jti` | black-box (split stack) |
| R31, R32, R33, R34 | `connectors.spec.ts › perMinute, perDay and concurrent refuse with retryAfterSeconds`; `› a vendor 429 pauses the connector`; `kn_core::authz_it::connectors::two_pods_share_one_window` | black-box; kn-core |
| R35 | `connectors.spec.ts › a double answers from data and delivers its callback`; `› double is refused when the tier forbids it`; `› a double's record says mode double` | black-box |
| R36, R37 | `kn-conformance connector › idempotent replay performs the effect once`; `› a planted canary secret appears nowhere`; `kn_conformance::connector::tests::*` | kn-sdk-rust (the kit against `kn-module-stub`) |
| R38 | `connectors.spec.ts › the self-test reports credential, operation and inbound separately` | black-box |
| R39 | `connectors.spec.ts › another tenant's key, reference and event id never match`; `core_connectors::scan::tests::root_binding_sites_listed` | black-box; unit |
| R40 | `connectors.spec.ts › enable, disable and mode changes are audit events`; `› refused inbound deliveries are coalesced` | black-box |
| R41 | `core_connectors::metrics::tests::no_tenant_vendor_or_reference_label` | unit |
| R42 | `connectors.spec.ts › a member can neither read nor write connectors`; `› a PAT cannot set a secret or enable without consent` | black-box |
| R43 | `connectors.spec.ts › the seeded pages render the list, the log and the orphans` (`acceptance/ui`) | black-box |
| C1–C14 | route-table snapshot (`connector-events`, `connector-calls`, internal); `core_model::ui_routes::tests::connector_events_is_a_reserved_segment`; schema and OpenAPI validation in `kn-protocol`; `check_catalog` for the new tables | unit; protocol |

Every rule and change above has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/connectors.v1`; `schemas/connectors/{connector-request,connector-event,connector-call}.v1`;
`schemas/ports/connector.v1`; `schemas/vault/` credential types (`oauth2-client-credentials`,
`connector-webhook-secret`, `api-key` `in: path`); `schemas/catalogs/signature-schemes.v1`;
`openapi/core/connector-calls.yaml`, `connector-inbound.yaml`, `connector-tests.yaml`; the public route
`connector-events/{connector}` and the internal route in `openapi/internal/connectors.yaml`;
`schemas/catalogs/flow-tools.v1` (`kind: connector-operation`); event types; `errors.yaml`
(`IDEMPOTENCY_KEY_REUSED`, `connectorIncomplete`, `retryNeedsIdempotency`, `recordClassified`; the
`Connector.*` and `Api.Managed` error names); settings definitions; generated types. kn-core:
`core-connectors` (new crate: the call function, the request writer, retry jobs, the receiver),
`core-vault` (types and three capabilities), `core-flows` (the tool kind, the managed-api check, the
signal delivery), core's package (collections, permissions, views, routes, event types), the reserved
segment in `core-model`. kn-sdk-rust: `kn-conformance` connector kit, `kn-module-stub` port, `kn-jose`
(no change; `private_key_jwt` is later). kn-notify: its manifest and package (spec p10/13). kn-dev:
`compose/vendor-stand-in/`, the test CA bundle, acceptance suites, inventory.

## 8. Docs to update

`kn-core/docs/` (a connectors page; `config-types.md`, `system-collections.md`, `errors.md`);
`kn-core/CLAUDE.md` package map (`core-connectors`); `kn-sdk-rust/CLAUDE.md` (`kn-conformance`);
`.claude/docs/stacks.md` (the vendor stand-in); `kn-protocol/README.md`; a runbook
`docs/runbooks/connectors.md` (rotating a vendor credential and an inbound key, what an orphan is, how
to read the request log); `inventory/features.yaml` (the four new rows; `external-data.call-api`);
`specs/p10/README.md` index; this status line. A **security PR** (`core-vault`, the receiver, internal
routes, `kn-egress` callers), so it waits for Craig's review.
