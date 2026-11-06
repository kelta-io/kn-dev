# P2.11 — Security audit log (security): the `event-types` catalog, audit events through the outbox, the audit log and sign-in history

> **Status:** Unapproved technical revision — draft for independent review.
> Craig chose the recommendations for Q1–Q5 on 2026-11-05. Security approval remains pending;
> no runtime implementation/live pass.
> Security slice (Phase 2 README → Security slices; agent guide rule 10). The security paths are:
> kn-identity's audit emission on its sign-in, session, password and claim-link paths (preserving public reason indistinguishability; audited SQL actions fail503 on
> persistence/backpressure failure as specified below); kn-edge's denial reporter; kn-core's internal intake
> `POST /internal/audit-events`, the audit writer and the `audit-events` read gate; kn-sdk-rust's
> `kn-audit` crate and its work consumer (`kn_nats::work`). During Phase 2 their PRs merge with
> squash auto-merge once green (rule 10's Phase 2 exception); each PR body names the paths it
> touches. The shell's routes are data rows, not a rule-10 path. This spec gets the reviewer bot.
> **Repos:** kn-core, kn-identity, kn-edge, kn-sdk-rust, kn-protocol, kn-sdk-web (two `RecordList`
> props); tests in kn-dev `acceptance/` · **Extractor session:** subagent of the kn-dev
> orchestrator session, 2026-11-02 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code
> at that SHA over any doc.

Reference paths are relative to that checkout. Abbreviations:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`,
`SYS/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/model/system/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`,
`UI/` = `kelta-ui/app/src/`.
"Spec p1/NN" is a Phase 1 spec in `specs/p1/`; "README" is `specs/p2/README.md`. Usage numbers are
the inventory's aggregates (`core.audit.security-audit-log`: 23 tenants, 54,616 rows;
`core.audit.login-history`: 23 tenants, 54,738 rows); no identifier is copied here.

## 1. Scope

Inventory rows: `core.audit.security-audit-log`, `core.audit.login-history`.

### What today's Kelta does (the jobs)

The extractor read the reference to find the jobs; the shapes are not kept.

1. **An admin reviews the tenant's security events**: the Security Audit page lists
   `security_audit_log` rows newest first, 50 a page (`UI/pages/SecurityAuditPage/SecurityAuditPage.tsx:60-62`).
2. **An admin reviews sign-ins**: the Login History page lists `login_history` rows newest first
   with time, IP, place, user agent, type and status (`UI/pages/LoginHistoryPage/LoginHistoryPage.tsx:61-62`),
   and the user page has a login-history tab filtered by the user
   (`UI/pages/UserDetailPage/UserDetailPage.tsx:138-148`).
3. **Operators search security lines in Loki**: `SecurityAuditLogger` writes a structured
   `security_event=…` log line (`W/service/SecurityAuditLogger.java:72-97`), the gateway logs every
   `401`, `403` and `429` (`G/filter/SecurityAuditFilter.java:36-50`), and 43 hand-written
   `security_event=` literals log the rest.

Findings that shape the design:

- **F1. The table holds one event type.** The only writer of `security_audit_log` and
  `login_history` is `W/filter/LoginTrackingFilter.java:171-175`, which writes `LOGIN_SUCCESS`
  (and a `login_history` row with `OAUTH`, `SUCCESS`) for the first API request of a user per
  30 minutes (`:62`, `:139-143`). Both tables hold the same events (54,616 and 54,738 rows), and
  neither holds a sign-in: they record API activity. Every other "security event" is a log line.
- **F2. Failures are recorded nowhere a tenant can see.** The Login History page knows `FAILED`
  and `LOCKED_OUT` (`LoginHistoryPage.tsx:14`), but nothing writes them. A wrong password only
  increments a counter (`A/service/AuthenticationEventListener.java:53-86`).
- **F3. The enum is not a catalog.** `SecurityAuditLogger.EventType` has 38 values, 11 with no use
  site; modules' chat and video values live in core (`SecurityAuditLogger.java:22-61`).
- **F4. The read gate is the route table.** `security-audit-logs` and `login-history` are static
  gateway routes (`G/service/RouteConfigService.java:203-204`) and skip record authorization
  (`W/interceptor/CerbosRecordAuthorizationAdvice.java:607`); any caller with `API_ACCESS`
  reaches them.

### What this slice delivers

- **The `event-types` catalog** as data: a package collection that lists every event the platform
  publishes, with its payload schema, scope, producers and, for audit events, category, severity
  and the JSON Schema of its `details`. Its first entries are Phase 1's five event types and the
  21 audit types below. It replaces `SecurityAuditLogger`'s enum and the `security_event=`
  literals (The catalog).
- **Audit events through the outbox**: kn-core and kn-identity enqueue an audit event in the
  transaction of the action it records; kn-edge reports its denials to core, which enqueues them.
  Every audit event is a `PlatformEvent<AuditEvent>` on the new stream `KN_AUDIT` (Producers,
  Stream).
- **The audit writer**: kn-core's audit work consumer (spec p1/05 Q11) stores each audit event once
  in the tenant's `audit_event` table or the platform's `platform_audit_event` table (Writer,
  Storage). It builds the work consumer runtime and decides spec p1/05 Q30.
- **The read APIs**: the `audit-events` log collection on the generic record API (filters, sort,
  paging, `include`), and `GET /api/admin/audit-events` for platform admins (Read API).
- **Login history as a filtered list**: sign-ins are audit events of category `sign-in`, recorded
  by kn-identity when they happen, failures and lockouts included. There is no login-history
  table (README → Cut or merged).
- **Two setup pages as data**: `ui-routes` rows that point `kn.record-list` at `audit-events`
  (Pages).
- **Settings**: `audit.retention-days` (the sweep is a Phase 3 job type), the coalescing windows
  and the edge's report buffer (Settings).

### Terms

- **Audit event.** An event whose catalog entry has `audit: true`. It records a security-relevant
  action for later review and is stored in the audit log.
- **Audit log.** The stored audit events: the tenant table `audit_event` (collection
  `audit-events`) and the platform table `platform_audit_event`.
- **Producer.** A service that emits an event type, named in the entry's `producers`.
- **Actor.** Who acted: a user of the tenant, a platform admin, the operator (`kn bootstrap`),
  the platform itself (`system`), or nobody signed in (`anonymous`).
- **Account.** The user the event is about (the `user` of the event): the account signed into,
  the owner of a token, the user whose password changed. It may differ from the actor (an admin
  revoking a member's token) or be unknown (a sign-in with an unknown login).
- **Coalescing window.** A period in which repeats of one failure key are counted instead of
  stored one by one (Coalescing).

### What is an audit event (the rule)

An action is an audit event when a tenant admin, or a platform admin for platform actions, must be
able to review it later: sign-ins and their failures, sessions ended by the user or by a detected
attack, credentials and tokens created or removed, privilege changes of users, a signed-in caller
refused at the edge, and platform-level grants and tenant changes. These stay operator telemetry
(a `security` log line and a metric, never an audit row):

- refusals with no authenticated principal: the edge's `auth.refused`, `cors.refused`,
  `proxy.refused`, `request.refused` (spec p1/10 → Observability); their volume is the
  attacker's choice and they name no account;
- protocol diagnostics: kn-identity's `refresh.revoked_grant_presented`,
  `refresh.client_mismatch`, `revocation.foreign_client`, `code.concurrent_redemption`,
  `grant.revoked` (one per grant; the user-level event is `session.ended` or
  `token.reuse-detected`), `assertion.refused`;
- platform setting changes (`clients.changed`, `direct_login.enabled_changed`): they are setting
  values, and setting history is the settings' own (spec p1/04).

Configuration changes (profiles, grants, collections, routes) are not audit events either: the
metadata history records who changed what (spec p1/03), and slice 19 lists it across collections
as the setup audit trail.

### The `event-types` catalog

A package collection of the core package (`metadata/system/collections/event-types.json`), kind
`config`, table `event_type`, `readOnly: true`, natural key `["name"]`, display field
`displayName`. No `readPermission`: every caller past the edge reads it (the pages show its
labels). Only packages write it (trusted writes, spec p1/08 Terms). Fields:

| Field | Type | Rules |
|---|---|---|
| `name` | `STRING` | required, unique, at most 100, `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$` (the envelope's `eventType` pattern); immutable |
| `displayName` | `STRING` | required, at most 100 |
| `description` | `STRING` | required, at most 500 |
| `category` | `STRING` | required, at most 50, `^[a-z][a-z0-9-]*$`: `record`, `config`, `cache`, and for audit entries `sign-in`, `session`, `credential`, `api-token`, `user`, `access`, `platform` |
| `scope` | `STRING` | required, one of `tenant`, `platform`, `tenant-or-platform` |
| `stream` | `STRING` | required, the stream it is published on |
| `subject` | `STRING` | required, the subject pattern, as documentation |
| `payloadSchema` | `STRING` | required, the kn-protocol schema file of the payload (`audit-event.v1.schema.json`) |
| `producers` | `JSON` | required, a non-empty array of distinct service ids (`kn-core`, `kn-identity`, `kn-edge`; a module's id from Phase 4) |
| `audit` | `BOOLEAN` | default false. True: stored in the audit log |
| `severity` | `STRING` | `info` or `warning`; required when `audit`, else null |
| `detailsSchema` | `JSON` | required when `audit`, else null: a JSON Schema (spec p1/04's definition subset) that the event's `details` object validates against |
| `since` | `STRING` | the slice that added it (`p2/11`) |

- **One list.** kn-protocol's `schemas/events/event-types.v1.yaml` stays the single list of the
  platform's event types; its entries gain the fields above. kn-core vendors it and generates
  core's package records `metadata/system/records/event-types.json` from it; a kn-core unit test
  fails when they differ. In Phase 2 core's package holds every entry, kn-identity's and kn-edge's
  included, because core loads their packages anyway (spec p1/10 → Sources); `producers` says who
  emits each one. Phase 4's protocol v2 moves module-owned entries into module packages
  (Follow-ups).
- **What reads it.** The audit writer (an audit event's type must be an `audit` entry), core's
  internal intake (an edge-reported type must name `kn-edge` in `producers`), the pages (labels),
  and kn-protocol's check (every golden example validates against its entry). Each Rust producer's
  `details` type derives its JSON Schema; a unit test in that repo compares it with the catalog's
  `detailsSchema`, so a producer cannot drift from the catalog.
- **The registry.** Core keeps the tenant's entries in a config registry that mutates only in its
  `ConfigChanged` handler (rule 3), like the `permissions` catalog (spec p2/04).
- **Tenant entries** (custom `PUBLISH_EVENT` topics, ROADMAP → Catalogs) come with flows in
  Phase 3; `readOnly` stays until then.
- **Replaces** `SecurityAuditLogger.EventType` (`W/service/SecurityAuditLogger.java:22-61`) and
  the `security_event=` literals that name an audit action (F3). The module values (chat, video,
  archive, legal hold) are not core entries: their modules add them in Phase 6.

### Audit event (payload contract)

Envelope: spec p1/05's `PlatformEvent`. `eventType` is the catalog name; `tenantId` the tenant
(`null` on a platform event); `correlationId` the request id; `userId` the actor's id when the
actor is a user of that tenant, else `null` (never another tenant's user id: spec p1/06 C26);
`timestamp` when the action happened.

Payload `audit-event.v1` (kn-protocol `schemas/events/audit-event.v1.schema.json`), keys in this
order:

```json
{"actor":{"type":"user","userId":"<uuid>","tenantId":null,"login":null},"user":"<uuid or null>","target":{"type":"pat","id":"<id>","name":"nightly export"},"client":{"ip":"203.0.113.7","userAgent":"Mozilla/5.0 …"},"details":{}}
```

- `actor.type`: `user` (a user of the event's tenant: `userId` set), `platform-admin` (on a tenant
  event `userId` and `tenantId` are `null`; on a platform event both are set), `operator`
  (`kn bootstrap`), `system` (the platform's own work), `anonymous` (nobody signed in).
  `actor.login` is set only on `sign-in.failed`: the login as submitted, at most 320 characters,
  control characters replaced by U+FFFD.
- `user`: the account the event is about (Terms), or `null`.
- `target`: `{type, id, name}` (each a string; `name` may be `null`), or `null`. Types: `pat`,
  `claim-link`, `oauth-client`, `grant`, `route`, `tenant`, `user`.
- `client`: the request's client address (the edge's resolved `X-Forwarded-For`, spec p1/10
  → Forwarding; one value) and `User-Agent` (at most 512 bytes, cut at a character boundary), or
  `null` for work with no request (`kn bootstrap`, a sweep). Geolocation is not recorded:
  `edge.geo` is `later`; it would add a `geo` member to `client`.
- `details`: an object valid against the entry's `detailsSchema`; `{}` when it has no members.
  It never holds a password, token, hash, link or secret (rule 5).

### The audit entries

Scope `tenant` unless the table says `platform`. Stream `KN_AUDIT`. "Repeats" means the entry is
coalesced (Coalescing) and `details` may carry `repeats` (integer ≥ 0) and `windowEndsAt`.

| `name` | Category | Severity | Producer | Actor | `user` | `target` | `details` | Emitted |
|---|---|---|---|---|---|---|---|---|
| `sign-in.succeeded` | `sign-in` | info | kn-identity | `user` | the account | `oauth-client` | `method` (`password`, `direct-login`), `forcedChange` (bool) | a password check passes and the code flow continues, or direct login answers `200` (spec p1/09a → Passwords, Direct login), in the transaction that resets the failure count |
| `sign-in.failed` | `sign-in` | warning | kn-identity | `anonymous` with `login` | the account, or `null` for `unknown-login` | `oauth-client` | `reason` (`wrong-password`, `unknown-login`, `no-credential`, `inactive-user`, `locked`); repeats except for `wrong-password` | any failed password check that counts as an attempt (not a `503`) |
| `account.locked` | `sign-in` | warning | kn-identity | `anonymous` | the account | — | `failedAttempts`, `lockedUntil` | the attempt that reaches `identity.password.lockout-threshold` |
| `session.ended` | `session` | info | kn-identity | `user` | the account | `oauth-client` | `sessions`, `grantsRevoked` (counts) | sign-out (`end_session.completed`, spec p1/09b) |
| `token.reuse-detected` | `session` | warning | kn-identity | `anonymous` | the grant's user | `grant` | `clientId`, `grantsRevoked` | refresh-token reuse revokes the grant (spec p1/09b, `refresh.reuse_detected`) |
| `password.changed` | `credential` | info | kn-identity | `user` or `operator` | the account | — | `forced` (bool), `initial` (bool: the first password, set by `kn bootstrap`), `sessionsEnded` | a password change commits (spec p1/09b), and `kn bootstrap` with a password |
| `password.change-failed` | `credential` | warning | kn-identity | `user` | the account | — | `reason` (`current-password-invalid`, `policy`, `conflict`) | `password.change_refused` (spec p1/09b) |
| `claim-link.created` | `credential` | info | kn-identity | `user`, `platform-admin` or `operator` | the link's user | `claim-link` | `expiresAt` | a mint commits (spec p1/09a → Claim links) |
| `claim-link.redeemed` | `credential` | info | kn-identity | `user` (the redeemer) | the link's user | `claim-link` | — | a redeem commits |
| `claim-link.revoked` | `credential` | info | kn-identity | `user`, `platform-admin`, `operator` or `system` | the link's user | `claim-link` | `reason` (spec p1/09a's revoke reasons) | a revoke commits |
| `claim-link.redeem-failed` | `credential` | warning | kn-identity | `anonymous` | the link's user, or `null` | `claim-link` or `null` | `reason` (`unknown`, `expired`, `revoked`, `redeemed`, `policy`); repeats | a refused redeem |
| `credential.reset` | `credential` | warning | kn-identity | `operator` (slice 17 adds `user`) | the account | — | — | `kn bootstrap --reset-admin-credential` (`bootstrap.credential_reset`) |
| `pat.created` | `api-token` | info | kn-core | `user` or `platform-admin` | the owner | `pat` (id, name) | `expiresAt` | a mint commits (spec p2/01) |
| `pat.revoked` | `api-token` | info | kn-core | `user`, `platform-admin` or `system` | the owner | `pat` | `reason` (`self`, `admin`, `user-inactive`) | a revoke commits, and each token a deactivation revokes |
| `user.profile-changed` | `user` | info | kn-core | `user`, `platform-admin`, `operator` or `system` | the user | `user` | `from`, `to` (profile names; `null` for none) | a users write that changes `profileId` |
| `user.status-changed` | `user` | info | kn-core | as above | the user | `user` | `from`, `to` | a users write that changes `status` |
| `access.denied` | `access` | warning | kn-edge | `user` | the caller | `route` (route id) | `method`, `permission` (or `null` when a policy denied), `authMethod` (`jwt`, `pat`); repeats | the edge's route check denies a principal (`authz.denied`, spec p1/10 → Route check) |
| `tenant.created` | `platform` | info | kn-core | `platform-admin` or `operator` | — | `tenant` (id, slug) | — | scope `platform`: a tenant is provisioned (API or `kn bootstrap`) |
| `tenant.status-changed` | `platform` | warning | kn-core | `platform-admin` | — | `tenant` | `from`, `to` | scope `platform` |
| `platform-admin.granted` | `platform` | warning | kn-core | `platform-admin` or `operator` | — | `user` (id; `name` the email) | `granteeTenantId` | scope `platform` |
| `platform-admin.revoked` | `platform` | warning | kn-core | `platform-admin` | — | `user` | `granteeTenantId` | scope `platform` |

The users write emits `user.*` from its validator hook in the write's `TenantTx` (spec p1/06 →
Users contract), so every write path (the API, a bundle apply, a deactivation by a sweep) records
it. A deactivation emits `user.status-changed` and one `pat.revoked` (`user-inactive`) per token it
revokes, all in one transaction.

Later slices add entries as data: slice 17 (`user.invited`, `credential.reset` by an admin, the
admin-reset session end), Phase 5 (MFA, federation, portal sign-in methods), Phase 6 modules
(chat, video, archive).

### Producers

One crate, **`kn-audit`** (kn-sdk-rust), holds the payload types (generated from kn-protocol),
`AuditEvent::builder`, and:

```rust
pub fn enqueue(outbox: &Outbox, tx: &mut TenantTx, event: AuditEvent) -> Result<PendingReceipt>;
pub fn enqueue_platform(outbox: &Outbox, tx: &mut PlatformTx, event: PlatformAuditEvent) -> Result<PendingReceipt>;
```

Each builds the envelope (a UUIDv7 `eventId`), the subject and the partition key, and enqueues
through `kn-outbox` in the caller's transaction (rule 8), so mandatory individual action evidence commits with that action. Repeat summaries and
Edge observations have their separately stated loss/transaction boundaries; there is no blanket
exactly-once claim. The producer also writes its bounded pending-delivery evidence in that
transaction; a bare ordinary outbox receipt alone is not the end-to-end guarantee. After commit,
the caller's safe-ID security line is written from the same typed value.

- **kn-core** enqueues in its own outbox, in the action's `TenantTx` (`pat.*`, `user.*`) or
  `PlatformTx` (`platform` entries, `EventScope::Platform`).
- **kn-identity** enqueues in its own outbox (schema `identity`, spec p1/09b C18), in the
  transaction of the action. A failed sign-in for an unknown login has no row to write; identity
  opens a `TenantTx` for the event alone. Its relay publishes to `KN_AUDIT`; its NATS permissions
  (spec p1/05 Q12) gain publish on `kn.audit.>`. **Equal timing** (spec p1/09a → Passwords): the
  common pre-lookup audit capacity gate and bounded failure path preserve the existing public
  reason/floor contract. An in-memory coalescing decision is NOT itself a timing proof; preserve
  the existing5ms median comparison and extend it under SQL contention, full capacity and first/
  coalesced/known/unknown states. Failure of that oracle blocks implementation, never widens it.
- **kn-edge** has no database and no outbox. It reports `access.denied` to core (Edge reports).
- **`kn bootstrap`** (kn-identity-admin) enqueues in the transactions it already runs, with actor
  `operator`: `tenant.created` and `platform-admin.granted` (platform), `password.changed`
  (`initial: true`) or `claim-link.created`, `credential.reset`.
- **Event failures.** An enqueue that fails rolls the action back, as any write in the
  transaction does: an action never commits without its audit event.

### Edge reports

The edge records a denial in memory and sends batches to core:

- **Buffer.** Each denial becomes an item `{eventId, eventType: "access.denied", tenantId,
  correlationId, occurredAt, payload}` with a UUIDv7 `eventId` made at the denial. The buffer holds
  at most `edge.audit.buffer-max` items; a denial that finds it full is dropped and counted
  (`kn_edge_audit_dropped_total{reason="buffer-full"}`). Coalescing runs before the buffer.
- **Flush.** Every `edge.audit.flush-ms`, or at `edge.audit.batch-max` items, one
  `POST /internal/audit-events` with `KN_INTERNAL_TOKEN`, under the edge's internal-call timeout
  (rule 8). A failed or timed-out call is retried once with the same items (their `eventId`s make
  it idempotent); a second failure drops the batch and counts it (`reason="core-unavailable"`).
  Graceful shutdown flushes once within the shutdown deadline.
- **Core's intake** (`POST /internal/audit-events`, kn-protocol `openapi/internal/audit.yaml`):
  body `{"events": [...]}`, at most 1000 items, else `400`. For each item: the type must be an
  `audit` catalog entry of scope `tenant` whose `producers` holds `kn-edge`, the tenant must exist,
  and the payload must validate against `audit-event.v1` and the entry's `detailsSchema`; an item
  that fails is skipped and counted (`kn_core_audit_intake_rejected_total{reason}`) and logged at
  WARN. The rest are grouped by tenant and enqueued in one `TenantTx` per tenant with the item's
  `eventId` as the outbox message id. Answer `204`; a malformed body `400`; a wrong token `401`.
  Separate tenant groups are not globally atomic. A storage failure returns503; groups
  already committed remain committed, and the identical retry is idempotent. A compact
  source acceptance key binds tenant+eventId to the canonical payload digest; an identical
  retry reuses the result, a conflicting payload is rejected/counted without overwriting it.
  NATS duplicate windows are an optimization, never the durable uniqueness boundary.
- **Loss window.** A denial lives only in the edge's memory until core commits its batch: an edge
  crash or a long core outage loses it (counted). It records a lossy observation, not a committed write. A process crash may lose buffered
  denials without incrementing a volatile drop counter; a counter cannot prove crash losses.
  Once Core commits intake, durable pending-delivery guarantees below apply. Transport is
  at least once; final row/receipt uniqueness is idempotency, never exactly-once transport.

### Coalescing — bounded observations, committed window lifecycle

Keep all21 event jobs. Only repeated `sign-in.failed` except wrong-password,
`claim-link.redeem-failed` and `access.denied` may coalesce. Mandatory credential/state-change
and known unlocked-account wrong-password events remain individual committed events.
A repeat count is a lower bound: process death may lose unpersisted repeat observations.
It never claims that every repeated attempt has its own durable row.

A source window has a server UUID, fixed policy epoch/deadline and stable first/summary event
UUIDs. The first event includes `details.coalescing={windowId,phase:"first",windowEndsAt}`;
the optional summary includes phase `closed`, firstEventId, repeats (EXCLUDING the first)
and the same deadline. The closed summary is emitted even for zero repeats: it is a real
operator-visible completion of that bounded window, not a test flush/ACK-all endpoint.
These details additions require protocol-first schemas/examples. Only that first/closed
pair is legal for one source window; source SQL uniqueness (Core/Identity), Core intake uniqueness for accepted Edge phases,
and writer receipt validation
reject a second distinct phase event, rather than trusting an in-memory timer alone.

Reserve a candidate window under a local mutex, but publish its open state only AFTER the
first event/pending-delivery transaction commits. Failed/aborted first enqueue removes the
reservation; concurrent attempts wait boundedly/re-evaluate, never disappear into a window
whose first event rolled back. Count repeat observations only after their own relevant action
committed. A deadline/eviction closes admission to that window once, snapshots its count and
commits the summary plus pending-delivery evidence; retries use the same event UUID/payload.
A restart recovers committed window first records and closes abandoned windows with explicit
`lostRepeats:true` rather than inventing an exact count. No summary of a rolled-back action. Edge has no SQL: its first phase becomes locally open
only after a successful buffer reservation, and its window state remains explicitly volatile.
A dropped first buffer item cannot suppress later denials as if it had committed; retry the
first observation or label loss. Core intake records stable accepted Edge phase/digest keys
transactionally. A crash before intake can lose first/summary/repeats; do not manufacture a
SQL-backed Edge-window guarantee. A summary whose first observation was lost is labelled
incomplete and cannot satisfy complete-window acceptance.

Keys include every retained attribution dimension: tenant, event type/reason, account/target
identity, normalized semantic login, normalized client IP/UA fingerprint, and for access the
current route/method/authMethod/permission/policy fingerprint. A summary cannot attribute
other users/targets/client addresses to the first event. If dimensions are deliberately
aggregated, clear those identities and label the aggregate; never copy misleading first values.
Raw login normalization follows existing account lookup rules; it is not a new login policy.
Window size changes apply only to new windows; graceful shutdown closes safe windows within
its common deadline, otherwise recovery marks lost repeat counts.

Memory is capped at10,000 windows/process; eviction alone is NOT flood protection. Add a
bounded event/byte producer budget before identity lookup, shared by all sign-in outcomes,
and a bounded pending-audit backlog. The production availability gate reserves worst-case
first-event+lock-transition capacity before hashing/lookup, and rejects503 consistently when
unavailable, independent of whether an account exists; no count or security action commits
without its required individual event. Release unused reservations after the outcome.
Before account lookup, a short source TenantTx reserves worst-case bounded backlog capacity
under a tenant/source audit-capacity guard, persists an opaque reservation id/deadline, and
COMMITs/releases the connection. A labelled platform reservation is used only for genuine
platform actions. The typed proof binds source, tenant/scope and request nonce, not caller JSON.
The later action transaction consumes its OWN reservation row under the normal metadata/UserLock
order, checks active state/server-clock expiry after all waits and inserts pending evidence
atomically. It never acquires the shared capacity guard while holding action rows/UserLock.
No-event/coalesced outcomes release capacity after their decision; failed release stays
conservatively reserved until recovery. Cleanup takes capacity guard then reservation rows,
never action/UserLock/metadata guards afterward. It may expire only unused reservations; a
paused request resumed afterward fails its conditional consume and cannot exceed capacity.
Consumed reservations remain charged until matching Core receipt; restart reconstructs them
from SQL, never resets the backlog. Test reserve/consume/expire/crash races and pool1. Core
writes follow the same short-reservation-before-final-write pattern; lack of capacity is503. This is audit backpressure, not18's API quota
and not permission to fail open/drop committed security actions. Edge observations remain
bounded/lossy as above. Defaults, limits and metrics are settings/operational contract below;
maximum-cardinality/flood/equal-answer measurements are mandatory before implementation passes.
No claim of zero availability cost under an unbounded attack is made.

### Durable transfer, stream and writer

**Source SQL is the durable handoff authority.** In the same action/intake TenantTx (or
labelled PlatformTx for true platform events), store a bounded canonical pending-audit record
with eventId, producer, tenant/scope, payload digest and payload, and enqueue the full validated audit event
through that source's normal outbox, with the same eventId. The stored payload contains only the approved audit
projection, never credential-source secrets. Identity writes only its own schema; Core owns
its own pending records. A supervised background reconciler retries only through that source outbox, reusing
eventId/payload; no request-side Core/NATS RPC. Keep at most one queued publication attempt
per pending event: a typed outbox reference/conditional source transaction prevents concurrent
reconcilers from enqueueing duplicate attempts or amplifying the backlog. Lost acknowledgments
reconcile the existing attempt before retry, never allocate an unbounded new one. Deletion of
the ordinary outbox row after PubAck does NOT delete pending-audit evidence.
Recovery scans pending records; a broker crash cannot erase their source SQL authority.

`KN_AUDIT` has one durable pull consumer `kn-core-audit-writer`, explicit ack, multiple Core
workers, WorkQueue retention, FileStorage, max_age0/no message-count expiry and DiscardNew
at bounded configured bytes. These require an explicit migration-owned stream declaration/
startup check like07, not the generic TTL stream helper. A full broker refuses publication;
source pending work remains.7-day TTL/automatic eviction is removed: an alert is not durability.
Future flow consumers need a separately reviewed fanout contract; they cannot consume this
writer's unique WorkQueue copy or retroactively rely on its already-acked work.

The source periodically sends a bounded authenticated **read-only receipt lookup** to Core,
scoped by tenant+source+eventId+digest. Core answers STORED only for its committed matching
writer receipt; missing/pending is not acceptance. The source deletes its pending payload
only after that answer in a source transaction. Lost replies retry identically; missing receipt
causes supervised re-publication with the same eventId after backoff, even if the broker
previously acknowledged. NATS de-duplication may delay the retry but cannot replace SQL proof.
No endpoint creates receipts, forces handlers, advances ACKs or accepts a caller-selected success.
Shared internal authentication is the current trusted-service boundary, not per-service identity;
scoped credentials remain Phase4. Define closed request counts/byte limits/timeouts in protocol.

Writer processing: validate full envelope, payload and versioned details; parse the subject's
exact tenant/platform token and event-type suffix, cross-check header/envelope/actor IDs,
catalog scope and audit flag. Existing SDK check_tenant alone does not parse subject tenant.
Use typed producer construction and semantic actor/null invariants; do not require historical
users/targets still exist or are currently eligible. For tenant events use one TenantTx;
platform events one labelled PlatformTx. Insert audit row AND compact durable receipt
(eventId+scope+producer+digest, and coalescing window/phase uniqueness if applicable) atomically,
then commit, then ACK. Identical replay returns existing receipt; mismatched digest/scope fails
without overwrite. No normal write pipeline/history/realtime event for this immutable log insert.

Malformed/permanently unknown events move to durable tenant/platform dead letters before ACK;
transient storage, unavailable catalog/bootstrap/resync and handler failures NAK with bounded
backoff/lease heartbeat. Exhausted delivery moves durable failure evidence, not silent success;
source pending evidence remains until a STORED receipt. Operator replay preserves identity/digest,
is authorized and emits its own safe operator trail. No service acquires Core RPC/another pool
connection while holding an Identity user transaction. Reuse existing07 lease/fencing lessons;
this is not the platform's first durable worker anymore.

Receipts contain no raw login/address/user-agent/payload. Retention may remove stored PII rows
but must retain compact event/digest tombstones so an old retry cannot resurrect expired PII.
**No online receipt/tombstone or phase-dedup GC in Phase2.** These compact rows are append-only,
including after payload retention, producer restarts, tenant deactivation and broker replay.
Do not TTL/delete them because an individual producer currently reports no pending work.
The backlog/queue/window bounds above do NOT bound cumulative dedup state; its storage cost
is proportional to accepted unique events and must be capacity-planned, measured and alerted.
Capacity exhaustion applies Q5's common503 admission, never silently discards dedup evidence.
A future maintenance/deletion design needs separately reviewed fencing of every old producer,
pending source, broker/DLQ replay and restore generation; no safe online GC mechanism is claimed
here and Phase2 has no operator command that clears this ledger to recover disk space.
A duplicate arriving after row retention is acknowledged as previously stored, never reinserted.
Dead-letter list exposes safe metadata only; replay/discard are explicit operator actions.

Supported durability assumes PostgreSQL fsync/full_page_writes and synchronous_commit on,
flush-honoring persistent storage, and no asynchronous failover losing acknowledged commits.
Verify these before advertising durable audit. Pinned NATS2.11.9 PubAck may precede fsync;
source-SQL pending records deliberately survive that broker-loss case. Source/writer SQL media
loss, historical snapshot rollback and Byzantine infrastructure are outside transparent recovery;
restore requires fenced operator recovery, never silently recreating empty pending/receipt state.
DB or disk capacity exhaustion fails new audited actions503; it does not drop committed rows.
Edge pre-intake memory and volatile coalesced repeat counts remain the EXPLICIT loss boundaries.

Partitioning provides per-source/key relay ordering only, not global commit order across Core
and Identity. Presentation sorts `(occurredAt,id)` deterministically; stronger causal claims
need a separate common sequence. Metrics cover source pending age/bytes, receipt age, work lag,
backpressure, coalesced lost repeats, conflicting replay and durable dead letters; alerting
is operational evidence, never a substitute for retention or commit proof.

### Storage

kn-core migration (next free number when built).

| Table | Tenancy (spec 02) | Columns | Indexes |
|---|---|---|---|
| `audit_event` | tenant | `id uuid` (the `eventId`), `tenant_id uuid NOT NULL` (FK `tenant`, `ON DELETE RESTRICT`), `occurred_at timestamptz NOT NULL` (envelope `timestamp`), `event_type text NOT NULL`, `category text NOT NULL`, `severity text NOT NULL`, `actor_type text NOT NULL`, `actor_id uuid`, `actor_login text`, `user_id uuid`, `target_type text`, `target_id text`, `target_name text`, `client_ip text`, `user_agent text`, `correlation_id text`, `details jsonb NOT NULL`, spec 03's audit columns (`created_at` = the store time, `updated_at` = `created_at`, `created_by` and `updated_by` null). No foreign key on `actor_id` or `user_id` (spec 03's audit reference rule) | primary key `(tenant_id, id)`; `(tenant_id, occurred_at DESC, id DESC)`; `(tenant_id, user_id, occurred_at DESC)`; `(tenant_id, category, occurred_at DESC)` |
| `platform_audit_event` | platform | the same without `tenant_id`, plus `actor_tenant_id uuid`; `target_id` holds the tenant or user id | primary key `id`; `(occurred_at DESC, id DESC)` |

Rows are inserted, never updated; deleted only by the retention sweep (Phase 3) and the
tenant-deletion job. `audit_event` carries spec 02's `tenant_isolation` policy;
`platform_audit_event` has RLS forced and no policy. A pinned role (spec 02 Q3) gets no privilege
on either. Both pass `check_catalog`.

### Read API

**The `audit-events` collection.** A package collection of the core package, kind `log`, table
`audit_event`, `readOnly: true`, `readPermission` `[MANAGE_USERS]` (Q1), no natural key (log
rows are not configuration and are never in a config tree). Fields, each mapped to its column:

| Field | Type | Notes |
|---|---|---|
| `eventType` | `STRING` | a catalog name |
| `category`, `severity` | `STRING` | copied from the entry when stored |
| `occurredAt` | `DATETIME` | |
| `actorType` | `STRING` | |
| `actor` | `LOOKUP` → `users` | a relationship (spec p2/40 D6); `null` unless `actorType` is `user` |
| `actorLogin` | `STRING` | `sign-in.failed` only |
| `user` | `LOOKUP` → `users` | the account |
| `targetType`, `targetId`, `targetName` | `STRING` | |
| `clientIp`, `userAgent`, `correlationId` | `STRING` / `TEXT` | |
| `details` | `JSON` | |

It is served by the generic record API (spec p1/08, as slice 40 makes it JSON:API 1.1): `GET
/api/audit-events` and `GET /api/audit-events/{id}`, with every filter operator of the field
types (`filter[category][eq]=sign-in`, `filter[user][eq]=<id>`, `filter[occurredAt][gte]=…`,
`filter[severity][eq]=warning`), `sort` (the pages use `-occurredAt`), `page[number]`,
`page[size]`, sparse fieldsets and, from slice 03, `include=actor,user`. A write answers `403
READ_ONLY_COLLECTION` (spec p1/08 stage 6). A caller without MANAGE_USERS AND without an explicit14 Read object grant gets403.
The existing Cedar compiler is authoritative; no extra hardcoded permission gate may override it.
Login history is `GET /api/audit-events?filter[category][eq]=sign-in&sort=-occurredAt`, and a
user's sign-in history adds `filter[user][eq]=<id>`.

Read paths (README → Every read path): list, get, `include` of `actor` and `user` (the users
collection's own read rules apply to the included users). Current14 authorization already covers this collection;24/25 extend it later: a profile grant on `audit-events`
can replace `MANAGE_USERS` for a tenant that wants a dedicated auditor.

**The platform log.** `GET /api/admin/audit-events` and `GET /api/admin/audit-events/{id}` (kn-core,
kn-protocol `openapi/core/audit.yaml`), reached under the caller's own slug through `core.api.admin`.
The caller must hold the platform-admin grant, else `403 FORBIDDEN` `Platform admin required`
(spec p1/06's wording for `/api/admin/tenants`). Resource type `platform-audit-events`: the
attributes of `audit-events` plus `actorUserId` and `actorTenantId`, no relationships (the actor
is a user of another tenant); `links.self` `/{slug}/api/admin/audit-events/{id}`. Admitted
parameters: `filter[eventType][eq]`, `filter[targetId][eq]`, `filter[occurredAt][gte]`,
`filter[occurredAt][lt]`, `sort` (`occurredAt` or `-occurredAt`, default `-occurredAt`),
`page[number]`, `page[size]` (spec p1/08's clamp); anything else `400 INVALID_QUERY` (spec p2/40
rule 2). The page for it joins slice 19's platform pages (Follow-ups).

### Pages

Two `ui-routes` rows in core's package (data; no page code), setup category `administration`,
visibility bound to current effective Read capability for audit-events (MANAGE_USERS fallback
OR explicit14 object Read grant), both on the shell's `kn.record-list` (`@kn/blocks` `RecordList`):

| `name` | `path` | `title` | Params beyond `collection: "audit-events"` |
|---|---|---|---|
| `core.security-audit` | `/security-audit` | Security audit log | `columns` `occurredAt`, `eventType`, `user`, `actorType`, `targetName`, `clientIp`; `filters`: `category` (select of the seven audit categories), `severity` (select), `eventType` (text, `eq`), `user` (text, `eq`); `defaultSort` `-occurredAt`; `routes.detail` `core.security-audit.event` |
| `core.login-history` | `/login-history` | Sign-in history | `fixedFilters` `[{field: "category", op: "eq", value: "sign-in"}]`; `columns` `occurredAt`, `eventType`, `user`, `actorLogin`, `clientIp`, `userAgent`; `filters` `user`; `defaultSort` `-occurredAt`; `routes.detail` `core.security-audit.event` |
| `core.security-audit.event` | `/security-audit/:id` | Audit event | `kn.record-detail` of the event (`details` rendered as JSON) |

`RecordList` gains two generic props (kn-sdk-web), each data on any route: `defaultSort` (a `sort`
value used until the user sorts) and `fixedFilters` (filter pairs always sent and never shown).
The shell's route-params validation (`src/router/params.ts`) admits them. A user's sign-in history
on the user page waits for slice 34's `detail.tab` slot; until then the list's `user` filter does
the job. Every page is setup code, so it ships in the `setup` bundle (README → Setup pages are
bundle code from 09a on).

### Settings

All new defaults below are technical recommendations awaiting root review, not approved service
limits or measured throughput. Source admission/backlog settings apply before lookup and follow
normal coherent startup/ConfigChanged guards; no request reads a setting from a stale snapshot.
The default coalescing window remains300s. The disposable HTTP fixture configures10s through
normal settings writes BEFORE producer startup/restart and uses the normal readiness barrier;
it does not mutate values immediately before an attempt and hope a broadcast already arrived.


| Key | Owner | Schema | Default | Scopes | Use |
|---|---|---|---|---|---|
| `audit.retention-days` | core | integer 30–3650 | 365 | platform, tier, tenant | how long audit rows are kept; read by Phase 3's `audit-retention` job type. Rows accrue until then (README design call 5's rule for record versions) |
| `audit.queue.max-bytes` | core | integer1048576–4294967296 | 268435456 | platform | migration-owned WorkQueue DiscardNew bound; no TTL eviction |
| `events.stream.kn-audit.duplicate-window-ms` | core | as above | 120000 | platform | |
| `audit.producer.events-per-second` | core/shared producers | integer10–100000 | 500 | platform | bounded source admission, measured before account lookup |
| `audit.producer.burst-events` | core/shared producers | integer2–200000 | 1000 | platform | must cover two-event lockout transition |
| `audit.producer.bytes-per-second` | core/shared producers | integer4096–16777216 | 1048576 | platform | checked canonical payload capacity reservation |
| `audit.pending.max-bytes` | core/shared producers | integer1048576–4294967296 | 536870912 | platform | transactional source backlog bound, reserve worst-case before action |
| `events.consumer.*` | core | spec p1/05 → Settings (handler timeout, ack wait, max deliver, nak delay) | spec p1/05's | platform | the work consumer |
| `identity.audit.coalesce-seconds` | kn-identity | integer 10–3600 | 300 | platform | Coalescing |
| `edge.audit.coalesce-seconds` | kn-edge | integer 10–3600 | 300 | platform | Coalescing |
| `edge.audit.flush-ms` | kn-edge | integer 200–60000 | 1000 | platform | Edge reports |
| `edge.audit.batch-max` | kn-edge | integer 1–1000 | 500 | platform | Edge reports |
| `edge.audit.buffer-max` | kn-edge | integer 100–100000 | 10000 | platform | Edge reports |

The `audit` namespace is already core's (spec p1/04). A changed value applies in the owner's
settings `ConfigChanged` handler; a coalescing change applies to windows opened after it.

### `security` log lines (kept)

Each audit event also writes one `tracing` event with target `security` after its transaction
commits (INFO, WARN for `warning` entries), named by the catalog name, with the ids of the
payload and never a token, password, hash or link. The Phase 1 and p2/01 lines that an audit
event replaces keep their information under the new name (`pat.created` keeps its name); the
telemetry lines of "What is an audit event" stay as they are. Operators' log pipelines see every
security action as before.

### Producer/atomicity and privacy proof obligations

All21 catalog jobs remain required. Before runtime merge, a checked matrix names the exact
production entry, typed Actor provenance, transaction and pending-delivery commit for each:
Core PAT self/admin/revoke/deactivation, user profile/status (API, batch, import, package,
revert, cascade, provisioning), tenant create/status and grants/revoke/bootstrap; Identity
password/direct/browser/forced sign-in, failure count/lock transition, session end/reuse,
password self/forced/bootstrap, legacy/manual claim mint/redeem/revoke/failure and reset.
Every no-op or rollback is explicitly classified; a validator being called is not proof a
change committed. Source tests inject failure before/after every mutation/enqueue/commit.

Identity failure counting must return typed reason and unlocked→locked transition under the
same UserLock before credential rows; enqueue sign-in.failed and account.locked before its
commit. Do not append an audit transaction after the current internal count_failure commit.
Known/unknown/locked/no-credential must remain indistinguishable at the public failure boundary;
503 overload/storage states apply before account lookup uniformly. The exact stage of
sign-in.succeeded is **accepted credential/proven sign-in step**, including forced-change
continuation; it is not a promise that a later authorization code/token delivery succeeded.
Its details records forcedChange explicitly. Existing-session SSO without password is not
another password-check event. Required tests cover later code/session failure and no premature
usable session on SQL/audit rollback. Preserve the actual safe orphan-KV-session cleanup model.

SQL audit is atomic with SQL grant/credential/link/count state, not KV/SMTP. KV session purges
may log users out even if later SQL/audit rolls back; document/test that safe partial outcome.
Count sessions/grants from actual mutation results under the existing procedure, not a later
RPC/count. Reuse17's user/metadata fence contract when it lands, never an inverted second lock.
The caller must not hold a scarce transaction while calling Core for labels/grant observations;
all-in-one pool capacity1 is a required real test.

Edge access.denied means an actual current14 route-policy false decision, with verified current
caller binding. Upstream Core object403s, read-only errors and disconnected/stale503s are NOT
Edge route denials. If Core object denial review is wanted later, add a typed Core producer
explicitly; do not classify arbitrary response codes as Cedar evidence. Metadata histories
remain separate; current events catalog must define which private work/control events it lists,
including07 notify work. The old five non-audit entries are not a completeness proof.

Payload constructors validate actor/scope/tenant/null relationships and bounded exact UTF-8
bytes, with strict schemas and no generic JSON details accepted from API callers. No password,
credential hash, token, claim URL or credential-source secret is copied. Submitted login/UA/
PAT names are explicitly untrusted display data and may contain a caller-pasted secret; no
honest mechanism can guarantee arbitrary free text never resembles one. Q4 is the bounded
login PII choice, not permission to serialize password fields. Sanitize controls, render escaped,
never dump rejected payload/DB errors, and keep security tracing to safe IDs/codes. User-agent
limit512 means BYTES at a character boundary; schema maxLength alone is not sufficient.

Retention access/erasure covers source pending payload, broker, dead letters, audit rows and
retained diagnostics separately. Phase2 does not yet execute the proposed Phase3 row-retention
job, so Q3's365days is a future policy, NOT a current erasure SLA. Compact receipt tombstones
outlive payload retention to prevent resurrection; they contain opaque ids/digests only.
Every surface needs secrets/PII-safe tooling and explicit operational documentation.

Catalog contracts are versioned/backward compatible: delayed/replayed event details remain
valid under the event's recorded schema version; a new tenant registry snapshot cannot rewrite
old meanings/category/severity or dead-letter a valid old event. Unknown temporary registry
state is unavailable/retryable. No request-side schema compile or last-good authorization fallback. Wire provenance uses
required closed `Kelta-Audit-Producer` and `Kelta-Audit-Schema-Version` outbox headers, included
with the canonical typed envelope in the SHA-256 receipt digest. This is trusted-service
provenance, not caller authorization or cryptographic per-service authentication. Protocol
specifies deterministic typed serialization (normalized timestamps, fixed fields/ordering,
checked exact numbers), and golden bytes/digests; arbitrary JSON serialization is not a digest
contract. Missing headers/unsupported versions cannot be accepted by guessing a producer.
Phase7 migration must use a separate explicitly cataloged historical-activity event contract;
`sign-in.succeeded` does not allow method api-activity and must not mislabel API activity as a
real sign-in. Migration details remain a Phase7 follow-up, not an executable current promise.

### Technical contract changes requiring protocol-first review

Protocol35 is not implementation approval. Amend its intake OpenAPI to the explicit retry-once/
drop-new bounded Edge policy, add503/partial-group semantics and exact replay digest rules.
Add the source pending/receipt schemas and bounded authenticated read-only receipt lookup,
coalescing first/closed details with stable identities, WorkQueue no-expiry configuration,
per-source capacity settings, schema version and semantic actor/scope tests. Do not change
protocol silently from a consumer implementation. These are technical proposals still awaiting
root review; no Craig Q1–Q5 approval or runtime permission is inferred.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An admin lists the tenant's security events newest first, paged. | `UI/pages/SecurityAuditPage/SecurityAuditPage.tsx:60-62` |
| R2 | An admin lists sign-ins newest first with time, client address and user agent, for the tenant and for one user. | `UI/pages/LoginHistoryPage/LoginHistoryPage.tsx:61-62`; `UI/pages/UserDetailPage/UserDetailPage.tsx:138-148` |
| R3 | A sign-in event records the user, the client address (the gateway-resolved one, never a client-supplied header) and the user agent. | `W/filter/LoginTrackingFilter.java:166-175`, `:420-433` |
| R4 | The log is tenant-scoped: a tenant sees only its own rows (RLS). | `MIG/V1__baseline.sql:2459` (`FORCE ROW LEVEL SECURITY`) |
| R5 | The log is read-only through the API. | `SYS/AuditLogSystemCollections.java:26` (`readOnlySystemBuilder`) |
| R6 | Security actions (token mint and revoke, admin password reset, invitations, policy changes) are recorded with actor, target, tenant and result, and logged as structured security lines. | `W/service/SecurityAuditLogger.java:72-97` |
| R7 | A service principal's API calls are not sign-ins. | `W/filter/LoginTrackingFilter.java:144-150` |
| R8 | An audit failure never fails the user's request in the edge's path. | `W/filter/LoginTrackingFilter.java:108-117` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Audit types are entries of the `event-types` catalog (data), not an enum and log literals. | yes: `/api/event-types` | Rule 1; README → Cut or merged (`audit-event-types` is not a separate catalog); F3 |
| C2 | Sign-in history records sign-ins when they happen (kn-identity), successes and failures (with a reason) and lockouts, not the first API request per 30 minutes. | yes | F1, F2: today's "login history" is API activity and never shows a failure |
| C3 | One log: no `login_history` table, no `security-audit-logs` or `login-history` routes; sign-in history is `audit-events` filtered by category `sign-in`. | yes: paths and shapes | README → Cut or merged (Q1c) |
| C4 | Every audit event is stored through the transactional outbox, in the transaction of its action (core, identity) or of core's intake (edge); the writer stores it once. | no | Rule 8; today's insert is outside any business transaction and swallows errors (`LoginTrackingFilter.java:108-117`) |
| C5 | Reading uses current14 object Read grant OR the Q1 permission fallback. | yes: `403` for others | F4: today any `API_ACCESS` caller reads every user's addresses |
| C6 | Signed-in callers refused at the edge are audit events (`access.denied`, coalesced); unauthenticated refusals stay log lines and metrics. | yes | The tenant admin can see who tried what; volume stays bounded (Coalescing) |
| C7 | Repeated failures an attacker can repeat are coalesced into one event per window with a `repeats` count. | yes | The log cannot be flooded |
| C8 | Platform actions (tenant create and status, platform-admin grants) are durable rows in a platform log that platform admins read (`/api/admin/audit-events`), not only log lines. | yes: new route | Spec p1/06 C26 asked for a trail that outlives the 24 h event |
| C9 | No geolocation fields (`geo_*`). | yes | `edge.geo` is `later`; `client` has room for it |
| C10 | `audit.retention-days` (default 365) bounds the log once Phase 3's sweep exists. | operators: yes | Today rows are kept forever; a setting, not a constant (rule 1) |
| C11 | The audit row's actor is never another tenant's user id: a platform admin acting in a tenant is `actorType` `platform-admin` with no id. | yes | Spec p1/06 C26 |
| C13 | Audited Core/Identity actions may now answer503 for audit persistence or reserved-capacity failure; Edge's existing denial answer is unchanged. | yes | Explicit Q5 product choice; durable evidence cannot be guaranteed while silently dropping on full storage |
| C12 | Slice11 adds the audit worker/receipt lifecycle and split durable dead letters, reusing current07 worker lessons. | no | The writer needs it, and slice 11 is wave 1 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `LoginTrackingFilter`'s throttle cache, auto-provisioning of users on an API call, group-to-profile sync and welcome mail | Auto-provisioning and group sync are federation (Phase 5, JIT); a request filter is not a sign-in (C2) | `W/filter/LoginTrackingFilter.java:131-159`, `:360-392` |
| `login_history.login_type` (`UI`, `API`, `OAUTH`, `SERVICE_ACCOUNT`) and `status` | Every row is `OAUTH`, `SUCCESS` (F1); `details.method` and the event type say it now | `LoginTrackingFilter.java:399-405` |
| `geo_*` columns | C9 | `MIG/V176__login_history_geo.sql` |
| The 11 enum values with no use site and the module values (chat, video, archive, legal hold, retention) | Dead (F3), or their modules add entries in Phase 6 | `SecurityAuditLogger.java:22-61` |
| The observability audit search that merges setup and security rows (`ObservabilityController.searchAudit`) | Setup history is slice 19's metadata history; the security half is this collection's filters | `W/service/AuditQueryService.java:26-55` |
| The gateway's `RATE_LIMIT_HIT` line | Slice 18's rate limiter logs and counts its refusals; no account to attribute | `G/filter/SecurityAuditFilter.java:48-49` |

## 5. Open questions

### Questions for Craig

Craig chose the recommendation for each of Q1–Q5 on 2026-11-05. For Q5 that is the fail-503
choice: an audited action commits nothing while its audit capacity or storage is unavailable.

- **Q1. Who reads a tenant's audit log by permission fallback?** Today anyone with `API_ACCESS` (F4). *Recommendation:*
  `MANAGE_USERS` (the readPermission of `audit-events` and the pages), the permission of the people
  who act on what the log shows (users, tokens, sign-in links). Alternatives: `VIEW_SETUP` (wider:
  every setup viewer sees every user's addresses), or a new `VIEW_AUDIT_LOG` permission entry
  (one more catalog row; slice 14's object grant on `audit-events` already gives a dedicated
  auditor the same).
- **Q2. Sign-in history means sign-ins.** Today's page shows the first API request per user per 30
  minutes (F1). *Recommendation:* record real sign-ins with failures and lockouts (C2); a user's
  last activity stays `lastLoginAt` (spec p1/06) and a token's `lastUsedAt` (p2/01).
- **Q3. Retention.** *Recommendation:* `audit.retention-days`, default 365, bounds 30–3650,
  settable by tenant within the bounds (a tenant with a compliance need keeps longer); the sweep
  is Phase 3's job type, so rows accrue until then.
- **Q4. Failed sign-ins with an unknown login store the typed login.** It helps spot credential
  stuffing and typos, but it may be a mistyped address of a real person. *Recommendation:* store
  it (at most 320 characters, coalesced, readable only with Q1's permission, removed by
  retention).

- **Q5. May an audited Core/Identity action fail503 when its audit capacity or durable storage
  is unavailable?** This changes the original preserve-answers premise and affects sign-in,
  credentials and admin writes. *Recommendation:* yes: the shared pre-lookup audit availability
  gate and reserved-capacity protocol fail503 without committing a mandatory audited action;
  keep the existing public reason/floor contract and unchanged5ms timing oracle. Edge reports
  remain explicitly best-effort and never change an already-decided denial. This availability
  cost is a product choice, NOT covered by approving Q1–Q4 or by technical D calls. Alternative:
  preserve successful/failed answers during audit outage by accepting an explicitly bounded-loss
  audit product with visible gaps, requiring a separately reviewed revision of the durability/
  atomicity promises and tests. Finite storage cannot guarantee both uninterrupted actions and
  lossless audit under an unbounded outage. No implementation may silently choose that alternative.

### Design calls (recommended; the reviewer may overturn)

- **D1. One log, one stream, one writer.** Every producer emits the same envelope to `KN_AUDIT`
  through an outbox; core alone stores. The alternative, each service writing its own table,
  splits the read API and the retention, and kn-identity writes no core table (spec p1/09a).
  Phase3 flows require an explicit separately reviewed fanout after this durable writer boundary.
- **D2. The edge reports to core; it does not publish to NATS.** Protocol35 retry-until-full/
  drop-oldest wording must change to retry-once/drop-new to match this proposal; no runtime
  consumer ships until that explicit contract correction merges. Rule 8 holds for every message on
  the stream (each leaves an outbox), the edge needs no publish permission, and the batching
  pattern is p2/01's `last-used` report. The cost is the edge's memory as a loss window, stated in
  Edge reports.
- **D3. Coalescing at the producer**, with commit-aware windows, stable first/closed phases,
  bounded capacity admission and a repeat count at the window's end. Exact cross-process counts would need shared state (NATS KV) for a number that
  only has to show "this happened a lot"; the per-process count is honest about being a lower
  bound per window.
- **D4. A `log` collection on the generic record API**, not a custom endpoint: filters, sort,
  paging, sparse fieldsets, `include` and JSON:API (slice 40) come for free, and slice 14's grants
  apply. The writer's insert is a trusted platform write outside the pipeline (no record event,
  no history): an audit row is itself the record of an event.
- **D5. One catalog list in kn-protocol, loaded by core in Phase 2.** The YAML already is the
  event contract; core's package records are generated from it and checked. Module packages own
  their entries from Phase 4.
- **D6. Spec p1/05 Q30: split durable dead-letter tables** (`event_dead_letter` tenant,
  `platform_event_dead_letter` platform), the same tenancy split as the outbox, which the Phase 1
  review leaned to. The writer handles both kinds of event.
- **D7. Pages are data**: two `ui-routes` rows on `kn.record-list`, plus two generic props
  (`defaultSort`, `fixedFilters`) any route can use. No audit page code.
- **D8. The account and the actor are separate fields** (`user`, `actor`), so one filter
  (`filter[user]`) answers "what happened to this account" for sign-ins, tokens and admin changes
  alike.
- **D9. Unprocessed audit work does not expire.** Source SQL pending records plus durable Core
  receipts preserve transfer across broker loss; bounded WorkQueue DiscardNew protects old work.
- **D10. Platform log behind its own route.** Platform rows have no tenant, so the tenant record
  API cannot serve them; the route admits a fixed, small parameter set. Its page is slice 19's.

### Follow-ups for other slices

- **17**: adds `user.invited`, the admin's `credential.reset` (actor `user`) and the reset's
  session end; the password-changed and account-locked mails can subscribe to these events later
  (Phase 3 flows) instead of being wired in code.
- **18**: rate-limit refusals stay metrics and log lines; if a tenant needs them, a coalesced
  `rate-limit.exceeded` entry is one row and the edge's existing reporter.
- **19**: the platform log page (`/api/admin/audit-events`) beside the tenants page; the setup
  audit trail stays the metadata history.
- **32**: may reuse the reviewed worker/dead-letter mechanisms;07 already has production work.
- **34**: the user page's sign-in history tab as a `detail.tab` slot assignment of the
  `core.login-history` list filtered by the record's id.
- **Phase 3**: the `audit-retention` job type (reads `audit.retention-days`); flows triggered by
  event types; tenant entries (custom topics).
- **Phase 4**: module packages carry their own `event-types` entries; per-service NATS
  credentials restrict each producer to its catalog's subjects.
- **Phase 5**: MFA, federation and portal sign-in entries (`sign-in.succeeded` gains methods).

## 6. Test map

Black-box cases are Kelta Next cases tagged `forSlice('p2/11')`.

| Rule | Test | Where |
|---|---|---|
| C1 | `acceptance/api/tests/audit-events.spec.ts › the event-types catalog lists the audit entries with their category, severity and details schema` | Kelta Next suite |
| C1 | `acceptance/api/tests/audit-events.spec.ts › the event-types catalog is read-only` | Kelta Next suite |
| C1 | `core_catalogs::event_types::tests::package_records_match_protocol_catalog`; kn-identity `audit::tests::details_schemas_match_catalog`; kn-core `audit::tests::details_schemas_match_catalog`; kn-edge `audit::tests::details_schema_matches_catalog` | unit (each repo) |
| R2, R3, C2 | `audit-events.spec.ts › a sign-in records sign-in.succeeded for the account with its client address and user agent` | Kelta Next suite |
| C2 | `audit-events.spec.ts › a wrong password records sign-in.failed for the account` | Kelta Next suite |
| C2, Q4 | `audit-events.spec.ts › an unknown login records sign-in.failed with the typed login and no account` | Kelta Next suite |
| C2 | `audit-events.spec.ts › reaching the lockout threshold records account.locked` | Kelta Next suite |
| R6 | `audit-events.spec.ts › a claim link's mint and redeem are recorded` | Kelta Next suite |
| R6 | `audit-events.spec.ts › a token mint and revoke are recorded with the actor and the owner` | Kelta Next suite |
| R6 | `audit-events.spec.ts › a deactivation records the status change and each token it revokes` | Kelta Next suite |
| R6 | `audit-events.spec.ts › a profile change is recorded with both profile names` | Kelta Next suite |
| C6 | `audit-events.spec.ts › a signed-in caller refused at the edge is recorded once per window` | Kelta Next suite |
| R1, R5 | `audit-events.spec.ts › the log is a read-only JSON:API list, newest first, paged` | Kelta Next suite |
| C5 | `audit-events.spec.ts › a caller without MANAGE_USERS cannot read the log` | Kelta Next suite |
| R4 | `audit-events.spec.ts › another tenant cannot read the tenant's events` | Kelta Next suite |
| C8 | `audit-events.spec.ts › a platform-admin grant is in the platform log, and only platform admins read it` | Kelta Next suite |
| R1 | `acceptance/ui/tests/admin/security-audit.spec.ts › an admin reviews the security audit log` | Kelta Next suite |
| R2 | `acceptance/ui/tests/admin/security-audit.spec.ts › sign-in history lists only sign-ins` | Kelta Next suite |
| C5 | `acceptance/ui/tests/admin/security-audit.spec.ts › a member cannot open the security audit log` | Kelta Next suite |
| C4 | `kn_audit::tests::enqueue_writes_envelope_subject_and_key` (golden); kn-core `audit::it::rolled_back_action_leaves_no_event`; kn-identity `audit::it::sign_in_event_commits_with_the_failure_count` | unit, integration |
| C4 | `audit_writer::it::duplicate_event_is_stored_once`; `::unknown_type_is_dead_lettered`; `::non_audit_type_is_dead_lettered`; `::tenant_mismatch_is_discarded`; `::platform_event_goes_to_the_platform_table` | kn-core integration |
| C13,Q5 | `audit::it::capacity_unavailable_before_lookup_has_uniform_503`; `::audit_persistence_failure_rolls_back_action`; `::edge_report_loss_preserves_original_denial`; existing failure-timing5ms oracle under first/coalesced/known/unknown/full-capacity states | Required Core/Identity/Edge fault tests, unimplemented/unrun |
| C12 | `kn_nats::work::it::*` (spec p1/05 R16, R17, C18: redelivery, nak delay, handler timeout, last delivery dead-letters and acks, durable keeps its position) | kn-sdk-rust integration |
| C7 | kn-identity `audit::coalesce::tests::first_at_once_repeats_at_window_end`, `::wrong_password_never_coalesced`, `::open_keys_bounded`; kn-edge `audit::coalesce::tests::*` | unit |
| Equal timing | kn-identity `identity_password::it::failure_timing_is_equal` extended: stored and coalesced unknown-login failures within 5 ms of each other's median | kn-identity integration |
| D2 | kn-edge `audit::reporter::tests::flushes_on_interval_and_batch_max`, `::retries_once_then_drops_and_counts`, `::buffer_full_drops_and_counts`, `::flushes_on_shutdown`; kn-core `audit::intake::it::refuses_type_without_edge_producer`, `::skips_unknown_tenant`, `::retried_batch_stores_once` | unit, integration |
| R7 | kn-identity: no sign-in-success event for PAT/service-principal API access (`audit::tests::service_api_token_has_no_sign_in_succeeded_event`); actual failed credential attempts remain auditable; the edge reports no `access.denied` for an anonymous refusal (`audit::tests::anonymous_refusal_not_reported`) | unit |
| R8 | kn-edge `audit::reporter::tests::core_down_never_delays_the_answer` | unit |
| C11 | kn-identity `audit::tests::platform_admin_actor_has_no_ids_in_tenant_event` | unit |

### Mandatory revised fault/security test matrix (not implemented or run)

- Source first-window reserve rollback/concurrent first attempts, failed first enqueue, repeat
  rollback, crash/recovered lostRepeats summary, eviction and deadline setting changes.
- Unique-login/IP/UA/target flood at maximum cardinality: exact event/byte/backlog bounds,
  first/closed phase uniqueness, common503 gate before account lookup, unchanged public
  reason/timing contract and no dropped committed mandatory actions.
- Action+pending+outbox SQL rollback; locked lower sequence vs later commit; two services and
  two partitions; no global-order inference. Broker PubAck then data loss/restart must recover
  from pending SQL; writer store then crash before ACK/receipt reply; duplicate/conflicting
  event IDs; row retention followed by old replay never resurrects payload. Include SQL action rollback
  before/after receipt publication, source restarts from old pending state AFTER retention,
  repeated broker/DLQ replay and an old producer continuing after a newer cohort starts;
  append-only event/phase tombstones must prevent reinsertion every time. Unsupported historical
  database rollback stays fenced unavailable, never recreates empty dedup state. Measure
  cumulative receipt growth; do not claim durable dedup storage is bounded by the live backlog.
- Partial tenant intake commit/503/retry; full broker DiscardNew; unavailable registry vs poison
  schema; durable dead-letter+replay/discard authority; source media/rollback recovery closure.
- Current14 object-only auditor + no grants, list/get/count/filter/sort/sparse/include scopes,
  read-only protection even CRUD grants, wrong tenant, current grant/profile revocation and
  disconnected/gap503; platform log current-grant and query grammar, pool1 both topologies.
- All21 producer paths, lockout once under concurrent attempts, session/KV safe partial effects,
  actual proxy client-IP trust, actor tenant/scope substitution, UTF-8 bytes, payload-size limits,
  all secret-bearing response/outbox/broker/DLQ/log/artifact canaries and cleanup failures.

Public draft tests are only executable proposed requirements. Closed-window summary visibility
is a causal producer completion barrier; tests must wait for that matching event rather than
sleep briefly and infer no future work. Positive UI tests must create selected current evidence
and wait for its durable row before navigation. All required fixtures fail when absent once11
is selected; zero selected skips, both topologies and exact candidate provenance remain mandatory.
No fault result is claimed by typecheck/discovery.

## 7. Contracts touched

- **kn-protocol** (rule 9; this slice's contracts PR):
  - `schemas/events/audit-event.v1.schema.json` (the payload: tenant and platform events);
  - `schemas/events/event-types.v1.schema.json` gains `displayName`, `description`, `category`,
    `producers`, `audit`, `severity`, `detailsSchema` (required on audit entries);
    `event-types.v1.yaml` gains the 21 audit entries, and its five Phase 1 entries their new
    fields; one golden example per audit entry under `schemas/events/examples/`;
    `scripts/validate.mjs` checks each example's `details` against its entry;
  - `schemas/core/audit-event.v1.schema.json`: the `audit-events` and `platform-audit-events`
    resources;
  - `openapi/core/audit.yaml`: `GET /api/admin/audit-events`, `GET /api/admin/audit-events/{id}`;
  - `openapi/internal/audit.yaml`: corrected retry/drop/503/partial intake semantics;
  - bounded internal receipt-lookup schema/OpenAPI: tenant/source/eventId/digest request and
    STORED/missing result, read-only authenticated, no advance/drain/force-success operation;
  - required audit producer/schema-version headers and canonical digest golden bytes;
  - coalescing first/closed phase/window schema and compact non-PII receipt/tombstone contract;
  - `asyncapi/internal.v1.yaml`: `KN_AUDIT` and its subjects;
  - kn-edge's package: the four `edge.audit.*` settings; kn-identity's package:
    `identity.audit.coalesce-seconds`.
- **kn-core**: the `event-types` and `audit-events` collections and records, the two `ui-routes`
  rows and the detail route, `audit.retention-days`, `events.stream.kn-audit.*`, `events.consumer.*`
  setting definitions; the migration (`audit_event`, `platform_audit_event`, `event_dead_letter`,
  `platform_event_dead_letter`); `kn events dead`.
- **kn-sdk-rust**: `kn-audit`; shared work/receipt dispatch mechanisms as reviewed; explicit
  migration-owned KN_AUDIT WorkQueue configuration, not generic TTL stream defaults.
- **kn-sdk-web**: `RecordList` `defaultSort` and `fixedFilters`.
- No new error code.

## 8. Docs to update

- kn-core `docs/schema.md` (the four tables), `docs/events.md` (`KN_AUDIT`, the writer, the
  catalog), `docs/runbooks/outbox.md` (`kn events dead`); kn-identity and kn-edge `CLAUDE.md`
  (audit emission, coalescing, the reporter); kn-sdk-rust `kn-audit` and `kn-nats` docs.
- kn-dev `CLAUDE.md`: `kn events dead` beside `kn outbox dead`; the `kn` binary embeds it.
- `specs/p1/05-outbox-events.md` Q11 and Q30: built and decided by slice p2/11.
- `specs/p2/01-pats.md` → `security` log lines: done by p2/11.
- README: slice11 spec link and actual07/11 worker ownership; no stale first-consumer claim.
- Inventory: both rows' notes name this spec; they turn green when the cases pass.
- This status line.

### Local technical-revision validation (2026-11-03)

API and UI TypeScript typechecks passed. Discovery lists15 audit API cases and3 audit UI cases
(plus2 UI auth setup prerequisites). No new test count, live execution, runtime fault success,
Craig approval or independent security approval is claimed. All21 original audit jobs remain
in the catalog/test obligations. Revised protocol, producer/backpressure/receipt mechanisms,
pre-start10s fixture wrapper, complete producer matrix and fault suites remain unimplemented.
Root reviewed local coherence and authorized a draft technical-review PR only. Q1–Q5 and
independent security review remain pending; no spec approval, merge or runtime work is authorized.

Root correction validation: four actual pagination-guard canaries passed. A selected11 run with
its platform fixture deliberately absent failed (one failure, zero skips); the corresponding
Phase1 later-slice run remained one excluded/skipped case without fixture access. These are
local harness guard checks, not deployed audit behavior. API/UI typechecks and18-case discovery
remain unchanged. Explicit Q5/C13, append-only/no-online-GC Phase2 dedup cost and old-producer/
retention/rollback fault obligations require review alongside the other technical corrections.
