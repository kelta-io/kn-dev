# P2.11 — Security audit log (security): the `event-types` catalog, audit events through the outbox, the audit log and sign-in history

> **Status:** ✅ Built 2026-11-06 (extended by [p10/19](../p10/19-audit-store-and-touch.md): actor kind, leaf and signed blocks, append-only privileges, whole-block retention) (see Validation status: what ran and what did not). Approved: Craig merged PR 221 on 2026-11-06. Seven independent reviews ran; the fixes for the last one (at 8643578) were not re-reviewed.
> Craig chose the recommendations for Q1–Q5 on 2026-11-05 and reaffirmed Q5 on 2026-11-06. Craig chose Q6's recommendation on 2026-11-06 and, once the fifth review showed a member can reach the watermark, added the member limit. Revised 2026-11-05 for the
> blocking security review on kn-dev PR 221 (B1, B2, M1–M7, m1–m6). No runtime implementation or
> live pass yet.
> Security slice (Phase 2 README → Security slices; agent guide rule 10). The security paths are:
> kn-identity's audit emission and pre-authentication admission on its sign-in, session, password
> and claim-link paths (preserving public reason indistinguishability; audited SQL actions fail 503
> on persistence/backpressure failure as specified below); kn-edge's denial reporter and `cip`
> assertion claim; kn-core's internal intake `POST /internal/audit-events`, the audit writer and the
> `audit-events` read gate; kn-sdk-rust's `kn-audit` crate, its `cip` verifier field and the new work
> consumer `kn_nats::work`. During Phase 2 their PRs merge with
> squash auto-merge once green (rule 10's Phase 2 exception); each PR body names the paths it
> touches. The shell's routes are data rows, not a rule-10 path. This spec gets the reviewer bot.
> **Repos:** kn-core, kn-identity, kn-edge, kn-sdk-rust, kn-protocol, kn-sdk-web (three `RecordList`
> props); tests in kn-dev `acceptance/` · **Extractor session:** subagent of the kn-dev
> orchestrator session, 2026-11-02 · **Implementer session:** a session started from the Phase 2 status review, 2026-11-06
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
  21 audit types below. It replaces `SecurityAuditLogger`'s enum; the `security` log lines stay beside the
  events (The catalog, `security` log lines).
- **Audit events through the outbox**: kn-core and kn-identity enqueue an audit event in the
  transaction of the action it records; kn-edge reports its denials to core, which enqueues them.
  Every audit event is a `PlatformEvent<AuditEvent>` on the new stream `KN_AUDIT` (Producers,
  Stream).
- **The audit writer**: kn-core's audit work consumer (spec p1/05 Q11) stores each audit event once
  in the tenant's `audit_event` table or the platform's `platform_audit_event` table (Writer,
  Storage). This slice adds the shared runtime `kn_nats::work` to kn-sdk-rust and decides spec
  p1/05 Q30 (Worker ownership).
- **The read APIs**: the `audit-events` log collection on the generic record API (filters, sort,
  paging, `include`), and `GET /api/admin/audit-events` for platform admins (Read API).
- **Login history as a filtered list**: sign-ins are audit events of category `sign-in`, recorded
  by kn-identity when they happen, failures and lockouts included. There is no login-history
  table (README → Cut or merged).
- **Two setup pages as data**: `ui-routes` rows that point `kn.record-list` at `audit-events`
  (Pages).
- **Settings**: `audit.retention-days` (the sweep is `core.audit.retention`, spec p3/04 C10), the coalescing windows,
  sign-in admission, the capacity lanes, the storage watermark and the edge's report buffer
  (Settings).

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
- **Audit queue.** A source's own outbox tables for audit events, in a schema of their own, with a
  relay of their own (Durable transfer). Never the source's ordinary outbox.
- **Lane.** A per-tenant, per-source share of pending-audit capacity: `ordinary`, `containment` or
  `intake`. The catalog entry names its event's lane (Audit capacity).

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
| `lane` | `STRING` | `ordinary`, `containment` or `intake`; required when `audit` with scope `tenant`, else null: the capacity lane its events draw on (Audit capacity) |
| `detailsSchema` | `JSON` | required when `audit`, else null: a JSON Schema (spec p1/04's definition subset) that the event's `details` object validates against |
| `since` | `STRING` | the slice that added it (`p2/11`) |

- **One list.** kn-protocol's `schemas/events/event-types.v1.yaml` stays the single list of the
  platform's event types; its entries gain the fields above. kn-core vendors it and generates
  core's package records `metadata/system/records/event-types.json` from it; a kn-core unit test
  fails when they differ. In Phase 2 core's package holds every entry, kn-identity's and kn-edge's
  included, because core loads their packages anyway (spec p1/10 → Sources); `producers` says who
  emits each one. Phase 4's protocol v2 moves module-owned entries into module packages
  (Follow-ups).
- **What reads it.** The audit writer (an audit event's type must be an `audit` entry, and its
  `Kelta-Audit-Producer` header must be in the entry's `producers`), core's internal intake (an
  edge-reported type must name `kn-edge` in `producers`), `kn-audit` (the event's lane), the pages
  (labels), and kn-protocol's check (every golden example validates against its entry). Each Rust
  producer's `details` type derives its JSON Schema; a unit test in that repo compares it with the
  catalog's `detailsSchema`, so a producer cannot drift from the catalog.
- **The closed list.** Core's writer reads `kn_audit::catalog`, a compiled list that matches the
  package records (`core_catalogs::event_types`); no tenant can change it, so there is no registry to
  refresh and rule 3 holds trivially.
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
  control characters replaced by U+FFFD; `null` on an aggregate window (Coalescing). Amended by spec [p5/01](../p5/01-delegated-tokens.md) C18:
  `actor` gains `via` (`{type: "module", userId: <principal id>}` on an event a delegated request
  causes, else `null`; column `actor_via_id`), and the catalog gains `delegated-token.issued`.
- **Who the platform admin was.** A tenant event with `actor.type` `platform-admin` also carries
  the required header `Kelta-Audit-Platform-Actor` (`<homeTenantId>:<userId>`, from
  `Actor::PlatformAdmin`, or the caller's verified assertion in kn-identity). It is part of the
  receipt digest and never of the payload, so the tenant row stays free of another tenant's user
  id (spec p1/06 C26). The writer turns it into a paired platform row (Writer). A header on any
  other actor type, or that type without the header, is dead-lettered.
- `user`: the account the event is about (Terms), or `null`.
- `target`: `{type, id, name}` (each a string; `name` may be `null`), or `null`. Types: `pat`,
  `claim-link`, `oauth-client`, `grant`, `route`, `tenant`, `user`.
- `client`: the request's client address and `User-Agent` (at most 512 bytes, cut at a character
  boundary), or `null` for work with no request (`kn bootstrap`, a sweep). The address is the
  edge's resolved one (spec p1/10 → Forwarding) read from the new signed `Kn-Assertion` claim `cip`,
  never from a header: `X-Forwarded-For` is outside the assertion's signature, so a caller with
  network reach to a service could otherwise choose it. kn-core and kn-identity read `cip` from the
  verified assertion; without one (`kn bootstrap`, a sweep) `client` is `null`. The edge's own
  denials use the address it resolved. Geolocation is not recorded: `edge.geo` is `later`; it would
  add a `geo` member to `client`.
- `details`: an object valid against the entry's `detailsSchema`; `{}` when it has no members.
  It never holds a password, token, hash, link or secret (rule 5).

### The audit entries

Scope `tenant` unless the table says `platform`. Stream `KN_AUDIT`. "Repeats" means the entry is
coalesced: its `details` also carry `coalescing`, and on the closed event `repeats` (Coalescing →
Window shape).

| `name` | Category | Severity | Producer | Actor | `user` | `target` | `details` | Emitted |
|---|---|---|---|---|---|---|---|---|
| `sign-in.succeeded` | `sign-in` | info | kn-identity | `user` | the account | `oauth-client` | `method` (`password`, `direct-login`), `forcedChange` (bool), and from spec p5/02 `authMethod` (the `auth-methods` row's `name`), and from spec [p5/07](../p5/07-jit-provisioning.md) `provisioned` (`created`, `updated`), and from spec [p5/05](../p5/05-mfa.md) C15 `secondFactor` (`totp`, `recovery-code`, `enrolled`, `idp`; absent when no step ran) with `recoveryCodesLeft` (int) on `recovery-code`, written at the MFA completion | a password check passes and the code flow continues, or direct login answers `200` (spec p1/09a → Passwords, Direct login), in the transaction that resets the failure count |
| `sign-in.failed` | `sign-in` | warning | kn-identity | `anonymous` with `login` | the account, or `null` for `unknown-login` | `oauth-client` | `reason` (`wrong-password`, `unknown-login`, `no-credential`, `inactive-user`, `locked`, `stale-credential`, and from spec p5/02 `method-not-offered`; from spec [p5/07](../p5/07-jit-provisioning.md) `pending-activation`, `provisioning-not-allowed`, `provisioning-conflict`, `profile-unmapped`, `provisioning-refused`, with core's `code` and, for a failed condition, its `claim` pointer; from spec [p5/05](../p5/05-mfa.md) C15 `mfa-wrong-code`, `mfa-replayed`, `mfa-locked`, `mfa-recovery-wrong`, `mfa-recovery-none`, `mfa-enrol-wrong`, `mfa-required`, each with `authMethod` and never coalesced); repeats except for `wrong-password` | any failed password check whose outcome write commits, even one answered `503` because the write outran the floor |
| `account.locked` | `sign-in` | warning | kn-identity | `anonymous` | the account | — | `failedAttempts`, `lockedUntil` | the attempt that reaches `identity.password.lockout-threshold` |
| `account.unlocked` | `sign-in` | info | kn-identity | `user` or `platform-admin` | the account | — | `wasLocked` (bool) | an admin unlock commits (spec [p5/04](../p5/04-password-policy.md) C10, C14); triggerable, `readPermission` `MANAGE_USERS` |
| `mfa.enrolled` | `sign-in` | info | kn-identity | `user` | the account | `oauth-client` | `kind` (`totp`), `recoveryCodes` (int), `authMethod` | an enrolment commits (spec [p5/05](../p5/05-mfa.md) C8, C15) |
| `mfa.locked` | `sign-in` | warning | kn-identity | `anonymous` | the account | `oauth-client` | `failedAttempts`, `lockCount`, `lockedUntil`, `noticeStaged` (bool) | a second-factor lock is set (spec [p5/05](../p5/05-mfa.md) C7, C15); triggerable, `readPermission` `MANAGE_USERS` |
| `mfa.reset` | `user` | warning | kn-identity | `user`, `platform-admin` or `operator` | the account | `user` | `sessionsEnded` (int) | a factor reset commits, or `kn identity-mfa-reset` (spec [p5/05](../p5/05-mfa.md) C11, C15); triggerable, `readPermission` `MANAGE_USERS` |
| `password.expired` | `sign-in` | info | kn-identity | `anonymous` | the account | `oauth-client` | `passwordSetAt` (RFC 3339) | a correct password of a credential older than `identity.password.max-age-days` (spec [p5/04](../p5/04-password-policy.md) C8, C14) |
| `federated-user.provisioned` | `sign-in` | info | kn-core | `system` | the created user | — | `provider`, `status` (`ACTIVE`, `PENDING_ACTIVATION`), `profile` (name or `null`), `skipped` (attributes left out) | a JIT create commits (spec [p5/07](../p5/07-jit-provisioning.md) C14); never a claim, email, subject hash or name |
| `federated-user.remapped` | `sign-in` | info | kn-core | `system` | the user | — | `provider`, `changed`, `fromProfile`, `toProfile`, `skipped` | a reapply that changed the user commits (spec [p5/07](../p5/07-jit-provisioning.md) C8, C14) |
| `session.ended` | `session` | info | kn-identity | `user` | the account | `oauth-client` | `sessions`, `grantsRevoked` (counts) | sign-out (`end_session.completed`, spec p1/09b) that ended a session or revoked a grant; a replayed hint ends nothing and emits nothing |
| `token.reuse-detected` | `session` | warning | kn-identity | `anonymous` | the grant's user | `grant` | `clientId`, `grantsRevoked` | refresh-token reuse ends the grant's session and revokes its grants (C19; spec p1/09b, `refresh.reuse_detected`) |
| `password.changed` | `credential` | info | kn-identity | `user` or `operator` | the account | — | `forced` (bool), `initial` (bool: the first password, set by `kn bootstrap`), `sessionsEnded` | a password change commits (spec p1/09b), and `kn bootstrap` with a password |
| `password.change-failed` | `credential` | warning | kn-identity | `user` | the account | — | `reason` (`current-password-invalid`, `policy`, `conflict`) | `password.change_refused` (spec p1/09b): its `rule` and `reused` map to `policy`; `confirmation`, a typing mismatch, emits nothing; `locked` read on the change path records `conflict` |
| `claim-link.created` | `credential` | info | kn-identity | `user`, `platform-admin`, `operator` or `system` (an automatic mint without an actor) | the link's user | `claim-link` | `expiresAt` | a mint commits (spec p1/09a → Claim links) |
| `claim-link.redeemed` | `credential` | info | kn-identity | `user` (the redeemer) | the link's user | `claim-link` | — | a redeem commits; it emits no `password.changed` |
| `claim-link.revoked` | `credential` | info | kn-identity | `user`, `platform-admin`, `operator` or `system` | the link's user | `claim-link` | `reason` (spec p1/09a's revoke reasons) | a revoke commits |
| `claim-link.redeem-failed` | `credential` | warning | kn-identity | `anonymous` | the link's user, or `null` | `claim-link` or `null` | `reason` (`unknown`, `expired`, `revoked`, `redeemed`, `policy`); repeats | a refused redeem: a malformed token records `unknown`, an open link refused on its subject `expired`, a confirmation mismatch `policy` |
| `credential.reset` | `credential` | warning | kn-identity | `operator` (slice 17 adds `user`) | the account | — | — | `kn bootstrap --reset-admin-credential` (`bootstrap.credential_reset`); an admin reset today emits claim-link events only |
| `pat.created` | `api-token` | info | kn-core | `user` or `platform-admin` | the owner | `pat` (id, name) | `expiresAt` | a mint commits (spec p2/01) |
| `pat.revoked` | `api-token` | info | kn-core | `user`, `platform-admin` or `system` | the owner | `pat` | `reason` (`self`, `admin`, `user-inactive`) | a revoke commits, and each token a deactivation revokes |
| `user.profile-changed` | `user` | info | kn-core | `user`, `platform-admin`, `operator` or `system` | the user | `user` | `from`, `to` (profile names; `null` for none) | a users write that changes `profileId` |
| `user.status-changed` | `user` | info | kn-core | `user`, `platform-admin`, `operator` or `system` | the user | `user` | `from`, `to` | a users write that changes `status` |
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
pub fn enqueue(queue: &AuditQueue, tx: &mut TenantTx, event: AuditEvent) -> Result<PendingReceipt>;
pub fn enqueue_decided(queue: &AuditQueue, tx: &mut TenantTx, event: AuditEvent, decided: LaneDecided) -> Result<PendingReceipt>;
pub fn enqueue_platform(queue: &AuditQueue, tx: &mut PlatformTx, event: PlatformAuditEvent) -> Result<PendingReceipt>;
pub fn enqueue_intake(queue: &AuditQueue, tx: &mut TenantTx, id: Uuid, event: AuditEvent) -> Result<Intake>;
```

`Intake` is `Accepted(PendingReceipt)` or `Dropped`. Each builds the envelope (a UUIDv7 `eventId`, except
`enqueue_intake`, which takes the item's), the subject and the partition key, `enqueue` checks
the event's lane in the in-memory view (Audit capacity), and each enqueues through `kn-outbox` on the
source's audit queue in the caller's transaction (rule 8), so mandatory individual action evidence
commits with that action. `enqueue_decided` skips the lane check: only an attempt's step 2 (One answer
for every failure) and the window closer can mint a `LaneDecided`. An `AuditQueue` wraps an `Outbox::in_schema` handle and the capacity view.
Repeat summaries and Edge observations have their separately stated loss/transaction boundaries;
there is no blanket exactly-once claim. The producer also writes its bounded pending-delivery
evidence in that transaction; a bare ordinary outbox receipt alone is not the end-to-end guarantee.
`Outbox::commit` wakes only its own relay, so a transaction that wrote both queues commits through
a new kn-outbox call that wakes each. After commit, the caller's safe-ID security line is written
from the same typed value.

- **kn-core** enqueues on its audit queue, in the action's `TenantTx` (`pat.*`, `user.*`) or
  `PlatformTx` (`platform` entries, `EventScope::Platform`).
- **kn-identity** enqueues on its own audit queue (spec p1/09b C18's pattern), in the transaction
  of the action. Its relay publishes to `KN_AUDIT`. Its NATS permissions (spec p1/05 Q12) gain
  publish on exactly its entries' subjects, never `kn.audit.>`: `kn.audit.*.sign-in.>`,
  `kn.audit.*.account.>`, `kn.audit.*.session.>`, `kn.audit.*.token.>`,
  `kn.audit.*.password.>`, `kn.audit.*.claim-link.>`, `kn.audit.*.credential.>`. A sign-in
  failure's event goes in the outcome write (One answer for every failure). **Equal timing** (spec
  p1/09a → Passwords): the bar is `it::failure_timing_is_equal`'s, and Equal timing below extends it.
- **kn-edge** has no database and no outbox. It reports `access.denied` to core (Edge reports).
- **`kn bootstrap`** (kn-identity-admin) enqueues in the transactions it already runs, with actor
  `operator`: `tenant.created` and `platform-admin.granted` (platform, on core's audit queue through
  the core crates it links, so their producer is `kn-core`), `password.changed` (`initial: true`) or
  `claim-link.created`, `credential.reset` (on kn-identity's audit queue). Its rows wait for the
  serving processes' relays.
- **Event failures.** An enqueue that fails rolls the action back, as any write in the
  transaction does: an action never commits without its audit event. A closed lane is such a
  failure: `503`, nothing committed (Q5).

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
  Graceful shutdown flushes once within the shutdown deadline. Under `kn serve` the flush cannot
  reach core, whose loopback listener stops with the intake call: those items are lost and counted,
  as for `core-unavailable`. A split install flushes.
- **Core's intake** (`POST /internal/audit-events`, kn-protocol `openapi/internal/audit.yaml`):
  body `{"events": [...]}`, at most 1000 items, else `400`. For each item: the type must be an
  `audit` catalog entry of scope `tenant` whose `producers` holds `kn-edge`, the tenant must exist,
  and the payload must validate against `audit-event.v1` and the entry's `detailsSchema`. Past the
  schema, the item must be what the edge can observe: `actor.type` `user`, `actor.userId` equal to
  `user` and the envelope's `userId`, and `target.type` `route`. An item that fails is skipped and
  counted (`kn_core_audit_intake_rejected_total{reason}`) and logged at WARN. Core stamps the
  producer header `kn-edge` itself. The rest are grouped by tenant and enqueued in one `TenantTx`
  per tenant through `enqueue_intake`: it takes the item's `eventId` as the outbox message id, stamps the
  producer, checks only the `intake` lane and answers `Intake::Dropped` per item, so a dropped item
  leaves the rest of the group committing. `access.denied` is always `intake`, whatever its actor, and
  never meets the member limit. Answer `204`; a malformed body
  `400`; a wrong token `401`. The edge counts a `400` answer as `malformed` and an item core skipped
  as `invalid`. Separate tenant groups are not globally atomic. A storage failure
  returns 503; groups already committed remain committed, and the identical retry is idempotent. A
  compact source acceptance key binds tenant+eventId to the canonical payload digest; an identical
  retry reuses the result, a conflicting payload is rejected/counted without overwriting it. NATS
  duplicate windows are an optimization, never the durable uniqueness boundary.
- **Intake sub-budget.** Intake draws only on the tenant's `intake` lane. A tenant whose lane is
  closed drops the item and counts it (`reason="budget"`) and the answer stays `204`: edge reports
  are best-effort (Q5), so they never answer 503 for capacity. The lane bounds pending bytes only.
  Accepted edge rows count toward stored bytes, so `intake` closes early, at
  `audit.storage.intake-close-percent` of the watermark (Audit capacity), and edge traffic cannot take
  the stored bytes above that from a Core or Identity action.
- **Loss window.** A denial lives only in the edge's memory until core commits its batch: an edge
  crash or a long core outage loses it (counted). It records a lossy observation, not a committed write. A process crash may lose buffered
  denials without incrementing a volatile drop counter; a counter cannot prove crash losses.
  Once Core commits intake, durable pending-delivery guarantees below apply. Transport is
  at least once; final row/receipt uniqueness is idempotency, never exactly-once transport.

### Coalescing — bounded observations, committed window lifecycle

Keep all 21 event jobs. Only three outcomes coalesce: `sign-in.failed` except `wrong-password`,
`claim-link.redeem-failed` and `access.denied`. Mandatory credential and state-change events and
a known, unlocked account's wrong password stay individual committed events; lockout bounds those
(at most `identity.password.lockout-threshold` per account per lockout).

**Window shape.** A window has a server UUID, a deadline fixed at open and stable first and closed
event UUIDs. All three entries use these `details` members, which replace the `repeats` and
`windowEndsAt` members of kn-protocol's current entries:

- first event: `details.coalescing = {windowId, phase: "first", windowEndsAt}`, no `details.repeats`;
- closed event: `details.coalescing = {windowId, phase: "closed", windowEndsAt, firstEventId}`,
  with `aggregate: true` or `lostRepeats: true` inside `coalescing` when they apply, and
  `details.repeats` (integer ≥ 0, EXCLUDING the first event).

The closed event is emitted even for zero repeats: it is a real operator-visible completion of that
bounded window, not a test flush/ACK-all endpoint. Only that first/closed pair is legal for one
window; source SQL uniqueness (Identity), Core intake uniqueness for accepted Edge phases and writer
receipt validation reject a second distinct phase event. These additions are protocol-first.

**Source windows live in SQL.** A kn-identity window is a row of `identity.audit_window` (Storage).
The attempt's outcome write (One answer for every failure) upserts it under the unique index on the
key; a closed window's row is gone. The first attempt inserts the row, the first event and its pending record; a repeat
increments `observed`. Losing the insert race makes an attempt a repeat, a rollback removes both the
count and any first event, and no window can outlive a rolled-back first event. The supervised
`audit window closer` loops tenants, one `TenantTx` each: for each row past its deadline it commits
the closed event, its pending record and the row's deletion, and the row's attribution values go
with it. Retries use the same event UUID and payload. So `repeats` is exact for attempts that
committed, replicas share one window, and a restart or shutdown loses nothing: the closer resumes.
A repeat that lands after the deadline but before the closer commits counts in that window;
`windowEndsAt` is the deadline, not the close. The closer sleeps until the earliest deadline it read,
at most `audit.capacity.refresh-ms`. A changed window size applies to new windows only. `repeats` counts every attempt whose write
committed, even one answered 503 because the write outran the floor. It never counts an attempt
refused at admission or at the lane, and it does not claim that each attempt has its own durable row.

**Keys.** A key holds every attribution dimension that the closed event repeats: tenant, event type
and reason, account or target identity, normalized login (existing account lookup rules, not a new
login policy), and normalized client IP. For `access.denied` it also holds the current route, method,
authMethod, and permission or policy fingerprint. `User-Agent` is never a key dimension: a caller
could rotate it to open a window per request. The first event records its own `User-Agent`; the
closed event's `client.userAgent` is `null`, since its repeats may have sent others.

**Aggregate window.** `identity.audit.max-open-windows` caps a tenant's open identified windows. Past
it, an attempt that would open a new window joins the tenant's one aggregate window for that event
type and reason. An aggregate window's first and closed events have `actor.login`, `user`, `target`
and `client` `null`, and `coalescing.aggregate` `true`. They never copy any attempt's values. The cap
is soft by the attempts in flight. A tenant's anonymous flood therefore stores at most about
`2 × (max-open-windows + aggregate keys)` rows per window length, whatever the login cardinality.

**Q4 narrows under flood.** Q4 stores the typed unknown login, and that holds until the tenant has
`identity.audit.max-open-windows` open windows. Past that cap the attempt is counted in the aggregate
window and its typed login, account and address are NOT stored. Under a flood, the log shows that the
flood happened and how large it was, not who each attempt named. This also lets an attacker hide a
real typed login behind a flood. Windows already open keep their identities.

**Edge windows are volatile.** The edge has no SQL. Its windows follow the same shape in memory, at
most `edge.audit.max-open-windows` per process (eviction closes a window; it is not flood protection,
which is the `intake` lane). Its first phase becomes locally open only after a successful buffer
reservation. A dropped first buffer item cannot suppress later denials as if it had committed: retry
the first observation or label the loss. Core intake records stable accepted Edge phase/digest keys
transactionally. A crash before intake can lose first, summary and repeats, so an Edge `repeats` is a
per-process lower bound, and `lostRepeats: true` marks what the edge knows it lost. A summary whose
first observation was lost is labelled incomplete and cannot satisfy complete-window acceptance. The
edge cannot always know: Core may drop a first item for `budget` and still answer `204`. So Core labels a
summary whose window has no accepted first phase in `audit_intake_key`, whatever the edge sent, with
`coalescing.incomplete: true`; the digest in the key is taken over the item as received, before the
label, so a retry still matches. `lostRepeats` may be set beside it. Do
not manufacture a SQL-backed Edge-window guarantee. Graceful shutdown closes safe edge windows within
its common deadline.

### Pre-authentication admission (kn-identity)

kn-identity and kn-edge have no pre-authentication limiter today, and slice 18 is unbuilt. kn-identity
therefore admits each anonymous attempt in memory, before any SQL, Core call or hash.

```rust
pub trait PreAuthAdmission: Send + Sync {
    async fn admit(&self, tenant: TenantId, client: Option<IpAddr>) -> Option<AdmissionPermit>; // None: refuse
}
```

- **`LocalAdmission`** is this slice's implementation: two in-flight counts, per tenant
  (`identity.audit.admission.tenant-in-flight`) and per tenant and address
  (`identity.audit.admission.address-in-flight`). A permit belongs to the attempt, not to the handler:
  after `admit`, the attempt runs as one task detached from the request, and the handler only waits for
  its answer. The task holds the permit until the later of the floor and the end of any hash or outcome
  write. A client that disconnects cancels the handler (the edge's `abort_on_close`, hyper's default),
  which ends only that wait: the task, its floor and its write go on. There is no clock, bucket or
  eviction: an entry exists only while an attempt is in flight. A failing attempt
  holds its permit for at least the floor, so admitted failures, sign-ins and refused redeems together,
  are at most `tenant-in-flight / identity.sign-in.min-failure-ms` per process: 20 a second at the
  seeded 8 and 400 ms, or 6,000 observations per 300 s window against the 65,536 charges `ordinary`
  holds while delivery keeps up.
- **Address.** The signed `cip` claim, so a caller cannot choose its key. An IPv6 address counts by
  its /64. A request without `cip` (not reachable through the edge) uses one shared key per tenant.
- **Scope.** Every path that takes a hash slot: sign-in (form and direct login), claim-link redeem,
  password change and forced change. The last two have a caller or a ticket, but locked accounts still
  hash there, so they make the same call. On those two, admission comes after the caller or ticket is
  authenticated and before the hash: a refused caller (`401`) or bad ticket is no password attempt, holds
  no permit and waits for no floor. "Before any SQL or Core call" holds for sign-in and redeem. Every attempt is
  admitted before its outcome is known, so admission says nothing about an account.
- **Refusal** is the existing answer of a full hashing queue: `503` with `Retry-After` and the same
  body or page, and it counts nothing. It is Q5's "audit capacity unavailable" for anonymous traffic.
- **What this isolates.** The hashing pool and `identity.password.hash-queue` are process-wide. A
  tenant holds at most `tenant-in-flight` of those slots, so at the seeded 8 of 64, floods at up to
  seven tenants leave room for an eighth. Floods at eight or more tenants on one process fill the
  queue, and then every tenant's sign-in answers 503. A flood from
  `tenant-in-flight / address-in-flight` addresses or /64s, two as seeded, fills a tenant's count on a
  process and refuses its real users, malformed redeems included, with no hash, at about 20 requests a
  second. That refuses password change and forced change too, so a victim cannot evict a thief; an
  admin's containment in Core is unaffected. No zero availability cost is claimed under an unbounded attack.
- **Per process.** With N replicas a tenant's in-flight limit, and that rate, is N × the setting.

**Boundary with slice 18.** Slice 11 depends on nothing from slice 18 and ships with `LocalAdmission`
as the only implementation. Slice 18 does not replace it (spec p2/18 → Boundary with slice 11): `LocalAdmission` stays, and
`identity.rate-limit.login-page-per-minute` is slice 18's, enforced at the edge. Windows and lanes
are audit durability and stay. This is audit backpressure, not slice 18's API quota.

### Audit capacity

Capacity is per tenant, per source and per lane. Requests share no platform budget.

| Lane | Entries (the catalog's `lane`) | Limit, per tenant and source | Closed means |
|---|---|---|---|
| `ordinary` | every tenant entry not listed below, and the `containment` entries when the actor is the event's own `user` | `audit.pending.max-bytes` | the action answers 503, commits nothing (Q5) |
| `containment` | `token.reuse-detected`, `pat.revoked`, `user.status-changed`, `claim-link.revoked`, `password.changed` | `audit.pending.containment-bytes` | the action answers 503, commits nothing (Q5) |
| `intake` | `access.denied` | `audit.intake.max-pending-bytes` (Core only) | the item is dropped and counted (Edge reports) |

- **Containment lane.** These actions end an attacker's access, so an admin or the platform must be
  able to do them under attack. One rule keeps sign-in floods and self-service out of the lane: an event whose
  actor is its own `user` draws on `ordinary`. A stolen credential can sign out, change a password or
  revoke its own token in a loop, but only in `ordinary`; a member's own sign-out or password change
  therefore fails when `ordinary` is closed, and the admin's revoke or deactivation does not.
  `session.ended` is always self-acted, so it is `ordinary`; `password.changed` reaches the lane only from
  `kn bootstrap`.
  `token.reuse-detected` is the lane's one anonymous entry: it needs a spent refresh token and fires
  once per session: `reuse()` ends the grant's session and revokes every grant bound to it (C19). The
  event depends on the revoke's count under the user lock, not on refresh's unlocked read: a presentation
  whose revoke finds no live grant writes no event, so concurrent replays make one. A new session needs a
  sign-in, which the member limit counts, so a session cannot mint grants to replay. The order under the
  lock is in spec p1/09b, refresh step 6: revoke, enqueue, purge, commit. The purge cannot roll back, so it
  comes after the lane check, and a failed listing or purge fails the reuse. The lane stays inside Q5: if it is full or storage is gone, the action answers 503 and
  commits nothing. For reuse, that leaves the grant live until the next presentation of the spent
  token retries the revoke. That failure writes an ERROR `security` line with safe ids and counts
  `kn_audit_containment_refused_total`, which alerts.
- **With `ordinary` closed** nobody signs in at that tenant, an admin included (step 2), so containment
  serves only those already in. The exits are a live session's refresh, a platform admin signed in at
  another tenant, and the operator, who restores delivery or raises a limit.
- **Member limit.** One member's own audited work is capped, so a stolen or hostile account cannot
  walk a tenant to its watermark. The rule uses the containment lane's test: an event whose actor is its
  own `user` counts against `audit.member.max-per-minute`, per tenant and actor, per source and process.
  `access.denied` does not count: it is `intake`, not a member's write.
  Actions on someone else, and `operator`, `system` and `platform-admin` actors, never count, so an
  admin's bulk import, a bundle apply and containment are untouched. `session.ended` does not count:
  sign-out must work, and each one needs a session, which needs a counted sign-in.
  - **Check.** `kn_audit::enqueue` counts in memory beside the lane check. `password.change-failed` is
    counted at step 2 instead, with the lane decision, since it uses `enqueue_decided`. A successful
    change counts twice, there and in `enqueue` for `password.changed`. The count is a
    fixed 60 s window: one map, cleared whole when the window rolls, so nothing needs eviction and an
    entry exists only for an actor who wrote in this window. An action that later rolls back stays
    counted. A process restart resets it.
  - **Over the limit** the action commits nothing and answers `429` with `Retry-After` set to the
    window's end: `AUDIT_LIMIT_EXCEEDED` on a JSON:API route, direct login's own JSON error shape there,
    and the existing unavailable page's content, at `429`, on a form.
    A right password over the limit answers it after the hash, which tells nothing to someone who
    already holds that password. Wrong passwords have no account actor, so they never reach it and the
    answers of One answer for every failure do not change.
  - **Evidence.** A refusal writes no audit event, since that row is what the limit bounds. It counts
    `kn_audit_member_limited_total` and writes one `security` line per actor and window.
  - **Bound.** At the seeded 120, one member adds at most 2 counted events a second per source and
    process. Each counted sign-in can add one uncounted event, `session.ended` or `token.reuse-detected`,
    so Identity adds 4 a second and Core 2. On two replicas that is 12 a second, about 10 days to 10 GiB
    at 1 KiB a row, with the 80 % alert days before. These are estimates, not measurements.
- **When it is checked.** `kn_audit::enqueue` checks the lane in memory, so every path is covered. Edge reports use `enqueue_intake`. Only
  a failed attempt's outcome write, decided once before lookup (One answer for every failure), and the
  window closer use `enqueue_decided`: a closed event's charge was taken with its repeats, so a closed
  lane cannot strand a window. Platform entries have no lane and are not gated: they are few and need
  a platform admin or the operator.
- **Other anonymous paths.** `/oauth2/token` reuse and `/connect/logout` by hint write only by
  `enqueue`, in the transaction of their action, and each needs a spent token or a live session, so
  neither needs a floor. Forced change needs a ticket and keeps its floor. `GET /claim`,
  `/oauth2/revoke`, `/oauth2/authorize` and an unknown refresh token write no audit.
- **The pending pass.** One supervised task per source runs every `audit.capacity.refresh-ms`, one
  `TenantTx` per tenant under RLS (rule 4), for tenants with audited work since the last pass and
  tenants with a closed lane, and for every tenant once per `audit.pending.republish-seconds`. It sums
  the lanes into an in-memory view and ends that transaction. It then asks for receipts, holding no
  transaction (Durable transfer), and a new `TenantTx` deletes what is STORED and re-publishes what is
  due. Core's pass also takes one labelled `PlatformTx` for `platform_audit_pending`,
  a platform table (rule 4), and does the same there. A due record the running version cannot read as
  an audit event (one written before a payload change) fails alone: it is kept as evidence, waits the
  interval like any other, is never re-published, and each interval writes one `WARN` with its event id
  and producer, never its payload, and counts in `kn_audit_pending_malformed_total`. The pass still
  deletes and re-publishes the others; kn-identity has no platform records. A lane's level is the sum of its records' `charged_bytes` plus open windows'
  repeats. Each source enforces its own lanes. A tenant with no view yet is open.
- **The limits are not exact.** A lane can overshoot by what a process admits between passes. For
  anonymous traffic admission bounds that; authenticated work has no such bound in this slice.
  Overshoot is committed evidence kept, never loss.
- **No reservations.** A request holds no capacity, so a disconnect leaks nothing (D11). It also
  shortens nothing: the attempt task keeps its permit through the floor (Pre-authentication admission).
- **The stream is shared.** Per-tenant limits do not isolate `KN_AUDIT` or Postgres. Two tenants at
  their limits exceed the seeded `audit.queue.max-bytes`, and a stream that is full, or a slow writer,
  holds up every tenant's delivery: an innocent tenant's records wait for STORED, and if the wait is
  long enough its lanes close and it answers 503. What the separate audit queue does guarantee is that
  revocation, config and invalidation delivery continue and that evidence stays in pending SQL. Total
  pending SQL is bounded only per tenant, so the sum is tenants × limits on shared Postgres: a capacity
  plan, alerted on `kn_audit_pending_bytes` summed across tenants.
- **Storage watermark.** `audit.storage.max-bytes` bounds what a tenant has stored: `audit_event`
  rows, receipts and intake keys, as counted in `audit_storage_usage`. The writer and intake update that row in
  the transaction of their insert. `intake` closes at `audit.storage.intake-close-percent` of the
  watermark, 50 as seeded, and that alerts. At the watermark `ordinary` closes; `containment` stays
  open for a further `audit.pending.containment-bytes` of stored bytes. kn-identity learns both states
  from the receipt-lookup answer (Durable transfer), so it sees them once it has something pending.
- **Recovery.** Phase 2 has no retention job and no receipt GC, so a tenant at its watermark stays at
  503 until an operator raises `audit.storage.max-bytes` for it or moves it to a tier with more. Phase
  3's sweep (`core.audit.retention`, spec p3/04 C10) frees stored rows, never tombstones (Q6). The sum across tenants is a capacity plan against
  the disk, measured by `kn_core_audit_storage_bytes`; a full disk still fails writes 503.

With coalescing, an anonymous flood's growth is bounded by windows, not attempts: at the seeded 100
windows and 300 s, about 58,000 rows a day per tenant. Individual wrong-password events at known
accounts are outside that figure, up to the admission rate.

**Accepted residuals.** These limits are stated, not solved, in this slice:

- Floods at eight or more tenants on one process fill the hash queue, and every tenant answers 503.
- A flood from `tenant-in-flight / address-in-flight` addresses, two as seeded, refuses a tenant's
  real users, password change and forced change included.
- `KN_AUDIT` and pending SQL are shared: a capacity plan, not isolation.
- Re-publication can add duplicates, capped only by `audit.queue.max-bytes` (Durable transfer).
- `identity.audit.admission.tenant-in-flight` at or above `identity.password.hash-queue` voids tenant
  isolation; the bounds allow it, and setting it is an operator error.
- Q4 narrows under flood.
- A compromised admin can fill `containment`. So can a member, by signing in and replaying a spent
  token, one event per counted sign-in: 2 a second per process, so about 68 minutes to fill the seeded
  16 MiB on two replicas if delivery has stalled, sooner with several accounts.
- Containment of a detected reuse depends on NATS KV, because it ends a session. During a KV outage a
  spent token answers 503, the grant stays live, and the newest token keeps rotating.
- Anyone who knows a tenant's logins can reach the storage watermark without an account. Each wrong
  password at a known account is an individual row, bounded by lockout and the admission rate of 20 a
  second per process. A tenant of 10,000 known logins reaches that rate, about 3 to 6 days to 10 million
  rows on one or two replicas (an estimate). The lockouts themselves are visible well before that.
- Closing `intake` is permanent in Phase 2, since stored bytes never fall. A member rotating addresses
  can bring it about with edge traffic alone, which ends `access.denied` for the whole tenant until an
  operator acts. It is best-effort by Q5, and it alerts.
- A tenant with `ordinary` closed keeps only the named exits.
- A fault that fails outcome writes leaves wrong guesses uncounted, at the admission rate at worst.
- The member limit slows a member's walk to the watermark and does not stop it: about 10 days for one
  member at the seeded values, shorter for several accounts together or with more replicas. Recovery is
  manual (Q6), so the effect outlasts the attack. An admin with a live session can still deactivate the
  member, through `containment`.
- A thief who holds a member's credential can spend that member's limit, refusing the member's own
  sign-in and password change for as long as it keeps writing. An admin's containment is unaffected.
- A deactivated user's failed sign-ins are under their typed login, not their `user` (C17).

### One answer for every failure

A known account and an unknown login must fail alike, whatever the database or Core is doing. Every
sign-in attempt takes these steps in this order.

1. `PreAuthAdmission::admit`: memory.
2. The `ordinary` lane: memory, and the one lane decision for every failed outcome. Closed answers
   503. The outcome write uses `enqueue_decided`, since a coalesced repeat enqueues nothing and could
   not fail alike. A successful attempt's `sign-in.succeeded` goes through `enqueue`, which checks again.
3. Core lookup, one credential read, one argon2id and one bcrypt: unchanged.
4. **The outcome write**, for every failed outcome, in the attempt's task, under the
   existing `identity.delivery.decision-deadline-ms` and joined at shutdown: the `security_subject`
   call, then one `TenantTx`, one row lock, one commit. Every outcome makes the call, so a slow or
   failed Core stalls all alike. An unknown login calls with a fresh random non-nil UUID, never
   `NO_USER` (Core refuses a nil id with `400`, before any lookup), and proceeds only on `NotFound`; for
   it and for every other outcome, any other non-success answer fails the write. A wrong password of a usable credential takes the user fence
   and writes the count, its event and its pending record (and the lock transition's). Every other
   failure (unknown login, no credential, locked) takes the window row's lock and writes the upsert. A
   coalesced repeat is a real commit, at the cost of one row against the two hashes before it.
   - **An inactive login is an unknown login.** Core's lookup returns `ACTIVE` users only, and that
     filter is the only status gate on the password path: `check_credential` reads no status on a
     match. It stays as it is, and `user-lookup.v1` does not change. So a deactivated user's failed
     sign-in records `unknown-login` with `user` null, under its typed login (C17).
   - **Reclassified at the fence.** The user fence can find that the attempt changed class. The
     attempt rolls back the count and writes the window upsert instead, in the same task and deadline:
     locked records `locked`; a user deactivated or deleted after the lookup, a tenant no longer active
     or a changed user type records `inactive-user`, the only way that reason arises; a credential row
     now missing records `no-credential`; a hash that changed since the read, on a right or a wrong
     password, records `stale-credential`. None counts a failure. For a known id, Core's `NotFound` from
     `security_subject` is that deleted case, not a failed write. On password change and forced change
     the attempt opens no window: every such case records `password.change-failed` with `conflict`.
   - **`Replan`.** A fence `Replan` re-reads the subject and tries again inside the deadline, as
     `delivery/fence.rs` documents; `check_credential` adds that loop. `Unavailable`, or the deadline,
     fails the write. `conflict` on the change path is not floored: its write runs to its end inside the
     deadline, then pads.
5. The attempt answers, and the task's permit may end, no sooner than `started` + queue wait + the failure floor. `started` is
   set at handler entry, so the lookup and credential read sit under the floor; queue wait is the same
   for every kind. A failed or unfinished write answers the same `503` then, never `401`. An unfinished
   write may still commit, so a wrong guess stays counted though it answered 503. A write that fails
   or reaches its deadline stays uncounted, as today; its permit holds until then, so at most
   `tenant-in-flight` such guesses per process are in flight.

**Redeem takes the same steps.** Every redeem that does not change the password (a malformed, unknown,
expired, revoked or redeemed link, a policy refusal, a store failure) holds its permit through the same
floor, and step 2 comes before its first read. Its outcome write is the window upsert, without the Core
call: a secret link decides, not a login. A closed lane answers 503 to a valid link too. `open_link`
answers nothing for an expired, revoked or redeemed link, as for an unknown one, so `claim-link.redeem-failed`
needs a new read that tells them apart and yields the link's user; it runs under the same floor.

`check_credential` also serves password change and forced change. Those callers name their outcome:
a wrong current password records an individual `password.change-failed` and never opens a window or
emits `sign-in.failed`. They need a caller or a sign-in ticket, and their hashes take a permit like any
other. `password.change-failed` takes step 2's decision and `enqueue_decided`, like any failed outcome.

**Charge.** Every observation charges `audit.event.charge-bytes` and holds it until its event has a
STORED receipt: a first or individual event in its own pending record, a repeat on its window row and
then on the closed event's pending record. So backlog drains at the same pace whether a login exists
or not. A known account differs from an unknown login only by the individual events before lockout.

**Equal timing.** The bar is `it::failure_timing_is_equal`'s, not a median: every kind's work stays
under `identity.sign-in.min-failure-ms` at the 99th percentile, and the trimmed means (10 % cut at
each end) of the answers agree within 10 ms. Medians within 5 ms were rejected there because they
fail about one run in seven on jitter alone. The real oracle is overrunning the floor, since padding
hides everything under it. The same bar extends to first, coalesced and aggregate outcomes, and to SQL
contention, slow Core, a pool of one, a closing lane, a lookup that finds or misses, and a full tenant
in-flight count on the aggregate row. An overrun does not show in time: step 5 turns it into a `503` at
the floor, and a trimmed mean ignores a tail. So the bar also compares each kind's rate of `503`: under
each load that makes `503`s, tuned to a rate between 20 % and 80 %, 2,000 attempts per kind with the
kinds randomly interleaved in one load phase, and a two-sided two-proportion test for every pair. The
confidence is Bonferroni-corrected over every pair and load, so a whole run fails on noise about one
night in a hundred. At about 90 comparisons that detects a gap of about 8 points at 80 % power. It is a
nightly suite (`#[ignore]`), not a pull request test. kn-identity gains `nightly.yml` for it.
The slow-Core load runs twice (Craig, 2026-11-06), because a wrong password has two shapes. With 2,000
wrong passwords on one account, its counter reset before every attempt, the bar failed (48.7 % against
38.6 % for an unknown login), but no client can make that load: past the lock's threshold the account
is the locked kind, and the reset itself contended on the row. So `it::failure_rate_is_equal` spreads the wrong passwords over 260 accounts,
none reaching the threshold, which measures the kinds without row contention. And
`it::failure_rate_on_one_account_is_equal` measures that contention as far as it can go: bursts of the
threshold's count of wrong passwords on one fresh account, all in flight together, the last reaching
the lock, with the other kinds' attempts between bursts. It asserts that bursts did reach the lock. The test raises `identity.audit.admission.tenant-in-flight` so that it fits the
template's 30-minute step, or splits by load if it cannot. A permit lasts until its write ends, so that count also bounds how many attempts can queue on the aggregate row, so it is one row, not
shards. Failure of this bar blocks implementation, never widens it.

### Durable transfer, stream and writer

**Source SQL is the durable handoff authority.** In the same action/intake TenantTx (or
labelled PlatformTx for true platform events), store a bounded canonical pending-audit record
with eventId, producer, tenant/scope, lane, charge, payload digest and payload, and enqueue the full
validated audit event on that source's audit queue, with the same eventId. The stored payload
contains only the approved audit projection, never credential-source secrets. Identity writes only
its own schema; Core owns its own pending records. The pending pass (Audit capacity) re-publishes only
through that source's audit queue, reusing eventId/payload; no request-side Core/NATS RPC. A record is
due when `next_attempt_at` has passed. The pass moves that time on by
`audit.pending.republish-seconds` in the transaction that enqueues, so concurrent passes cannot both
enqueue, and each record has at most one attempt per interval. It re-publishes nothing while a head
row of the audit queue is older than the interval: a full stream stalls the relay, those rows stay, and
re-publication stops without reading the stream's state. The relay is in order and the queue key is
the only index, so the check is one probe per partition of both queue tables, tenant and platform,
once per pass. The read belongs to the relay (`Relay::oldest_age`, under its own label through
`begin_platform_read`, returning ages only, as `record_stats` reads across tenants); the pass consumes
the age and never opens that transaction. A failed or timed-out probe skips re-publication for that
pass, and a stalled partition pauses every tenant's re-publication. A copy inside the duplicate window is
dropped by NATS; a later one reaches the writer, whose receipt makes it a no-op, so the interval needs
no relation to that window. Deletion of the outbox row after PubAck does NOT delete pending-audit
evidence. A broker crash cannot erase source SQL authority.

**Audit has its own queue.** The relay never skips a failed row, and every publish failure except
`MaxPayloadExceeded` is transient, so a full stream stops a partition until it drains. If audit rows
shared a queue with other events, a full `KN_AUDIT` would stall `KN_CONFIG` and `KN_INVAL` in core,
and revocation markers in kn-identity, and revoked tokens would stay valid at the edge. So each
source keeps audit rows in their own schema, `audit_queue` in core and `identity_audit_queue` in
kn-identity: the five kn-outbox tables, opened with `Outbox::in_schema(QueueSchema::named(..))`,
drained by a relay of their own (`audit outbox relay`), listed by `kn outbox dead`. An audit row is
never written to `public.outbox` or `identity.outbox`. A stalled audit relay delays audit only, but
kn-outbox's relay holds a pool connection across each publish, so each audit relay needs its own
connection in the pool's sizing, and pool-of-one tests include it.

`KN_AUDIT` has one durable pull consumer `kn-core-audit-writer`, explicit ack, multiple Core
workers, WorkQueue retention, FileStorage, max_age0/no message-count expiry and DiscardNew
at bounded configured bytes. These require an explicit migration-owned stream declaration/
startup check like07, not the generic TTL stream helper. A full broker refuses publication;
source pending work remains in its audit queue (Audit capacity → The stream is shared). 7-day TTL/automatic eviction is removed: an alert is not durability.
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
The lookup is `POST /internal/audit-receipts/lookup`, one batch per tenant per pass, under the
caller's internal-call timeout (rule 8). Its answer also carries both storage states: at the
watermark, and past the containment margin. A tenant with a closed lane and nothing pending sends an
empty lookup, so a raised limit reopens kn-identity's lanes.

Writer processing: validate full envelope, payload and versioned details; parse the subject's
exact tenant/platform token and event-type suffix, cross-check header/envelope/actor IDs,
catalog scope and audit flag. Existing SDK check_tenant alone does not parse subject tenant.
Require `Kelta-Audit-Producer` to be in the entry's `producers`; a mismatch is a permanent failure
(dead letter), so a compromised or buggy producer cannot record another producer's event type.
Use typed producer construction and semantic actor/null invariants; do not require historical
users/targets still exist or are currently eligible. For tenant events use one TenantTx;
platform events one labelled PlatformTx. Insert audit row AND compact durable receipt
(eventId+scope+producer+digest, and coalescing window/phase uniqueness if applicable) and update
`audit_storage_usage` atomically, then commit, then ACK. Identical replay returns existing receipt;
mismatched digest/scope fails without overwrite. No normal write pipeline/history/realtime event for
this immutable log insert.

**Paired platform row.** A tenant event with `Kelta-Audit-Platform-Actor` also needs a row in
`platform_audit_event`, and one transaction cannot write both (`platform_outbox` and the platform
table refuse a `TenantTx`). So the writer inserts the platform row first, in a `PlatformTx`, keyed by
the event id and idempotent, then the tenant row and receipt, then ACKs. A crash between them
replays onto the existing platform row. A receipt exists only after both, so STORED implies both. The
platform row copies the event type, category, severity, target, client, details and occurred time,
and adds `actor_user_id`, `actor_tenant_id` and `target_tenant_id`. This needs no new catalog entry:
all 21 stay as they are. Only platform admins read it (spec p1/06 C26 holds: the tenant's row has no
ids).

Malformed/permanently unknown events move to durable tenant/platform dead letters before ACK.
That includes every `Verdict::Discard` from `check_tenant`: its contract is "ack, drop, count", and
the writer never takes that branch, since a tenant mismatch is evidence of a fault, not noise. An
event whose tenant cannot be trusted goes to `platform_event_dead_letter`. Transient storage,
unavailable catalog/bootstrap/resync and handler failures NAK with bounded backoff/lease heartbeat.
Exhausted delivery moves durable failure evidence, not silent success; source pending evidence
remains until a STORED receipt. So a refused event comes back at every
`audit.pending.republish-seconds`, for as long as it is refused. That is wanted: once the cause is
fixed, the next copy is stored with no operator step.

**One dead letter per refused event.** Each re-published copy is a new stream message, so a dead letter
is identified by what was sent, not by where it lay in the stream: `UNIQUE (consumer, fingerprint)`, with
`tenant_id` first in the tenant table. `fingerprint` is the SHA-256 of the message's subject, its headers
and its payload, without `Kelta-Outbox-Seq`, which the relay writes anew on every publication. A copy
refused again adds no row: it raises `attempts`, sets `last_attempt_at` and replaces `stream_seq`,
`deliveries` and `last_error`. The same stream message filed twice (the ack was lost) changes nothing.
Two different messages under one event id keep two rows, since a conflicting copy is evidence. Growth is
therefore bounded by distinct refused messages, not by time. A replay or discard deletes the row only if
no later refusal changed it since the command read it. Operator replay preserves identity/digest, is authorized and emits
its own safe operator trail. No service acquires Core RPC/another pool connection while holding an
Identity user transaction.

**Worker ownership.** `kn_nats::work` does not exist on kn-sdk-rust `main`: kn-notify (`queue.rs`)
and kn-identity (`delivery/worker.rs`) each run a private pull consumer. Slice 11 owns adding
`kn_nats::work` to kn-sdk-rust, the runtime spec p1/05 specifies, taking its explicit-ack, lease and
settlement shape from kn-notify's `queue.rs`. kn-core's writer is its first user. Moving kn-notify
and kn-identity onto it is not this slice's work.

Receipts contain no raw login/address/user-agent/payload. Retention may remove stored PII rows
but must retain compact event/digest tombstones so an old retry cannot resurrect expired PII.
**No online receipt/tombstone or phase-dedup GC in Phase2.** These compact rows are append-only,
including after payload retention, producer restarts, tenant deactivation and broker replay.
Do not TTL/delete them because an individual producer currently reports no pending work.
The backlog/queue/window bounds above do NOT bound cumulative dedup state; its storage cost
is proportional to accepted unique events and must be capacity-planned, measured and alerted.
The per-tenant storage watermark (Audit capacity) is the bound: it applies Q5's common 503 well
before disk-full, and it never silently discards dedup evidence. Audit capacity → Recovery states
what clears it. A future maintenance/deletion design needs separately reviewed fencing of every old
producer, pending source, broker/DLQ replay and restore generation; no safe online GC mechanism is
claimed here and Phase2 has no operator command that clears this ledger to recover disk space.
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
need a separate common sequence. Metrics cover source pending age/bytes per lane, receipt age, work
lag, backpressure, admission refusals, containment refusals, stored bytes, total pending bytes, aggregate windows, coalesced
lost repeats, conflicting replay and durable dead letters; alerting is operational evidence, never a
substitute for retention or commit proof.

### Storage

kn-core and kn-identity migrations (next free number when built). Every tenant table below carries
spec 02's `tenant_isolation` policy and every platform table has RLS forced and no policy, so a
pending pass reads one tenant in that tenant's `TenantTx`.

| Table | Tenancy (spec 02) | Columns | Indexes |
|---|---|---|---|
| `audit_event` | tenant | `id uuid` (the `eventId`), `tenant_id uuid NOT NULL` (FK `tenant`, `ON DELETE RESTRICT`), `occurred_at timestamptz NOT NULL` (envelope `timestamp`), `event_type text NOT NULL`, `category text NOT NULL`, `severity text NOT NULL`, `actor_type text NOT NULL`, `actor_id uuid`, `actor_login text`, `user_id uuid`, `target_type text`, `target_id text`, `target_name text`, `client_ip text`, `user_agent text`, `correlation_id text`, `details jsonb NOT NULL`, spec 03's audit columns (`created_at` = the store time, `updated_at` = `created_at`, `created_by` and `updated_by` null). No foreign key on `actor_id` or `user_id` (spec 03's audit reference rule) | primary key `(tenant_id, id)`; `(tenant_id, occurred_at DESC, id DESC)`; `(tenant_id, user_id, occurred_at DESC)`; `(tenant_id, category, occurred_at DESC)` |
| `platform_audit_event` | platform | the same without `tenant_id`, plus `actor_user_id uuid`, `actor_tenant_id uuid` and `target_tenant_id uuid` (a paired row: the tenant acted in; else `null`); `target_id` holds the tenant or user id, or on a paired row the tenant event's target id | primary key `id`; `(occurred_at DESC, id DESC)` |
| `audit_pending` | tenant | `event_id uuid`, `tenant_id uuid NOT NULL`, `lane text NOT NULL`, `producer text NOT NULL`, `schema_version text NOT NULL` (re-publication sends it unchanged, so the digest holds across a producer upgrade), `digest bytea NOT NULL`, `payload bytea NOT NULL`, `platform_actor text`, `charged_bytes bigint NOT NULL`, `next_attempt_at timestamptz NOT NULL`, `created_at timestamptz NOT NULL` | primary key `(tenant_id, event_id)`; `(tenant_id, lane)`; `(tenant_id, next_attempt_at)` |
| `platform_audit_pending` | platform | the same without `tenant_id` and `platform_actor` | primary key `event_id` |
| `identity.audit_pending` | tenant, kn-identity's schema | as `audit_pending` | as `audit_pending` |
| `identity.audit_window` | tenant, kn-identity's schema | `window_id uuid`, `tenant_id uuid NOT NULL`, `key_hash bytea NOT NULL`, `event_type text NOT NULL`, `reason text`, `aggregate boolean NOT NULL`, `login text`, `user_id uuid`, `target jsonb`, `client_ip text`, `first_event_id uuid NOT NULL`, `closed_event_id uuid NOT NULL`, `observed bigint NOT NULL`, `ends_at timestamptz NOT NULL`. Deleted when its closed event commits | primary key `(tenant_id, window_id)`; `UNIQUE (tenant_id, key_hash)`; `(tenant_id, ends_at)` |
| `audit_receipt` | tenant | `event_id uuid`, `tenant_id uuid NOT NULL`, `producer text NOT NULL`, `digest bytea NOT NULL`, `window_id uuid`, `phase text`, `stored_at timestamptz NOT NULL`. No raw login, address, user agent or payload | primary key `(tenant_id, event_id)`; `UNIQUE (tenant_id, window_id, phase)` where `window_id` is set |
| `platform_audit_receipt` | platform | the same without `tenant_id` | primary key `event_id` |
| `audit_intake_key` | tenant | `event_id uuid`, `tenant_id uuid NOT NULL`, `digest bytea NOT NULL`, `window_id uuid`, `phase text`, `accepted_at timestamptz NOT NULL` | primary key `(tenant_id, event_id)`; `UNIQUE (tenant_id, window_id, phase)` where `window_id` is set |
| `audit_storage_usage` | tenant | `tenant_id uuid`, `stored_bytes bigint NOT NULL`, `stored_rows bigint NOT NULL`, `updated_at timestamptz NOT NULL`. Written by the writer and by intake, each in the transaction of its insert (`audit_intake_key` is intake's) | primary key `tenant_id` |

`audit_queue` (core) and `identity_audit_queue` (kn-identity) each hold kn-outbox's five queue
tables (`kn_outbox::testing::check_queue_tables_in`, `catalog_exceptions_in`), as `identity`'s
`0002_identity_outbox.sql` does, with `outbox_partition` seeded 0–15.

`audit_event` rows are inserted, never updated; deleted only by the retention sweep (Phase 3) and
the tenant-deletion job. A pinned role (spec 02 Q3) gets no privilege on any table above. All pass
`check_catalog`, the queue tables as its exceptions.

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
attributes of `audit-events` plus `actorUserId`, `actorTenantId` and `targetTenantId`, no relationships
(the actor is a user of another tenant); `links.self` `/{slug}/api/admin/audit-events/{id}`. Besides
platform events the log holds the paired row of every action a platform admin took in a tenant
(Writer), so `pat.*`, `user.*` and `claim-link.*` done by a platform admin are attributable here while
the tenant's own row keeps `actorType` `platform-admin` and no id. Admitted parameters:
`filter[eventType][eq]`, `filter[targetId][eq]`, `filter[targetTenantId][eq]`,
`filter[occurredAt][gte]`, `filter[occurredAt][lt]`, `sort` (`occurredAt` or `-occurredAt`, default
`-occurredAt`), `page[number]`, `page[size]` (spec p1/08's clamp); anything else `400 INVALID_QUERY`
(spec p2/40 rule 2). The page for it joins slice 19's platform pages (Follow-ups).

### Pages

Two `ui-routes` rows in core's package (data; no page code), setup category `administration`,
visibility bound to current effective Read capability for audit-events (MANAGE_USERS fallback
OR explicit14 object Read grant), both on the shell's `kn.record-list` (`@kn/blocks` `RecordList`):

| `name` | `path` | `title` | Params beyond `collection: "audit-events"` |
|---|---|---|---|
| `core.security-audit` | `/security-audit` | Security audit log | `columns` `occurredAt`, `eventType`, `user`, `actorType`, `targetName`, `clientIp`; `filters`: `category` (select of the seven audit categories), `severity` (select), `eventType` (text, `eq`), `user` (text, `eq`); `defaultSort` `-occurredAt`; `routes.detail` `core.security-audit.event` |
| `core.login-history` | `/login-history` | Sign-in history | `fixedFilters` `[{field: "category", op: "eq", value: "sign-in"}]`; `columns` `occurredAt`, `eventType`, `user`, `actorLogin`, `clientIp`, `userAgent`; `filters` `user`; `defaultSort` `-occurredAt`; `routes.detail` `core.security-audit.event` |
| `core.security-audit.event` | `/security-audit/:id` | Audit event | `kn.record-detail` of the event (`details` rendered as JSON) |

`RecordList` gains three generic props (kn-sdk-web), each data on any route: `title` (the list's
heading), `defaultSort` (a `sort`
value used until the user sorts) and `fixedFilters` (filter pairs always sent and never shown).
The shell's route-params validation (`src/router/params.ts`) admits them. A user's sign-in history
on the user page waits for slice 34's `detail.tab` slot; until then the list's `user` filter does
the job. Every page is a seeded view whose blocks ship in the `setup` bundle (README → Setup code
is bundle code from 09a on; setup screens are views from 41 on).

### Settings

`audit.storage.max-bytes`, `audit.storage.intake-close-percent` and `audit.member.max-per-minute` are
`protected: true`, as a quota is (`quota.max-users`): a value may live at tier or tenant scope, but only a
platform admin writes it. A tenant admin who could raise the watermark would have an unbounded write
path to shared Postgres, and a setting change is not an audit event. `audit.retention-days` is not
protected (Q3).

All new defaults below are technical recommendations awaiting root review, not approved service
limits or measured throughput. Admission and capacity settings apply before lookup and follow
normal coherent startup/ConfigChanged guards; no request reads a setting from a stale snapshot. Every
`max`, `limit` and rate below applies per tenant unless it says process, and a value of scope
`platform` is one value applied to each tenant separately, never a budget tenants share.
The default coalescing window remains300s. The disposable HTTP fixture configures10s through
normal settings writes BEFORE producer startup/restart and uses the normal readiness barrier;
it does not mutate values immediately before an attempt and hope a broadcast already arrived.


| Key | Owner | Schema | Default | Scopes | Use |
|---|---|---|---|---|---|
| `audit.retention-days` | core | integer 30–3650 | 365 | platform, tier, tenant | how long audit rows are kept; read by Phase 3's `audit-retention` job type. Rows accrue until then (README design call 5's rule for record versions) |
| `audit.queue.max-bytes` | core | integer 1048576–4294967296 | 268435456 | platform | migration-owned WorkQueue DiscardNew bound; no TTL eviction |
| `events.stream.kn-audit.duplicate-window-ms` | core | integer 1000–31536000000 (no `window-of` check: `KN_AUDIT` has no max age) | 120000 | platform | |
| `audit.pending.max-bytes` | core, read by kn-identity | integer 1048576–4294967296 | 67108864 | platform | `ordinary` lane, per tenant and source |
| `audit.pending.containment-bytes` | core, read by kn-identity | integer 1048576–1073741824 | 16777216 | platform | `containment` lane, per tenant and source; also its margin past the storage watermark |
| `audit.intake.max-pending-bytes` | core | integer 1048576–1073741824 | 16777216 | platform | `intake` lane, per tenant |
| `audit.storage.max-bytes` | core | integer 1073741824–1099511627776 | 10737418240 | platform, tier, tenant | per-tenant storage watermark (Q6) |
| `audit.member.max-per-minute` | core, read by kn-identity | integer 1–100000 | 120 | platform, tier, tenant | a member's own audited events a minute, per tenant, source and process (Member limit) |
| `audit.storage.intake-close-percent` | core | integer 10–100 | 50 | platform, tier, tenant | stored bytes, as a percent of `audit.storage.max-bytes`, at which `intake` closes |
| `audit.capacity.refresh-ms` | core, read by kn-identity | integer 100–60000 | 1000 | platform | how often the pending pass runs; the closer's longest sleep |
| `audit.pending.republish-seconds` | core, read by kn-identity | integer 60–86400 | 600 | platform | least time between a pending record's publication attempts |
| `audit.event.charge-bytes` | core, read by kn-identity | integer 256–65536 | 1024 | platform | charge per observation (One answer for every failure) |
| `identity.audit.admission.tenant-in-flight` | kn-identity | integer 1–1024 | 8 | platform | a tenant's password attempts in flight, per process |
| `identity.audit.admission.address-in-flight` | kn-identity | integer 1–1024 | 4 | platform | one address's attempts in flight at a tenant, per process |
| `identity.audit.max-open-windows` | kn-identity | integer 10–100000 | 100 | platform | open identified windows; past it, the aggregate window |
| `events.consumer.*` | core | spec p1/05 → Settings (handler timeout, ack wait, max deliver, nak delay) | spec p1/05's | platform | the work consumer |
| `identity.audit.coalesce-seconds` | kn-identity | integer 10–3600 | 300 | platform | Coalescing |
| `edge.audit.coalesce-seconds` | kn-edge | integer 10–3600 | 300 | platform | Coalescing |
| `edge.audit.max-open-windows` | kn-edge | integer 100–1000000 | 10000 | platform | open windows, per process |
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
Known/unknown/locked/no-credential must remain indistinguishable at the public failure boundary,
503 included (One answer for every failure). The exact stage of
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
provenance, not caller authorization or cryptographic per-service authentication; Phase 4's
per-service NATS credentials are what authenticate it. The writer checks it against `producers`. Protocol
specifies deterministic typed serialization (normalized timestamps, fixed fields/ordering,
checked exact numbers), and golden bytes/digests; arbitrary JSON serialization is not a digest
contract. Missing headers/unsupported versions cannot be accepted by guessing a producer.
Phase7 migration must use a separate explicitly cataloged historical-activity event contract;
`sign-in.succeeded` does not allow method api-activity and must not mislabel API activity as a
real sign-in. Migration details remain a Phase7 follow-up, not an executable current promise.

### Technical contract changes requiring protocol-first review

Protocol35 is not implementation approval. Amend its intake OpenAPI to the explicit retry-once/
drop-new bounded Edge policy, add 503/partial-group semantics, the `budget` drop and exact replay
digest rules. Add the source pending/receipt schemas, the bounded authenticated read-only receipt
lookup, coalescing first/closed details with stable identities (replacing
`repeats` ≥ 1 and top-level `windowEndsAt` in the three entries), the `lane` catalog field, WorkQueue
no-expiry configuration, per-tenant capacity settings, schema version, the `Kelta-Audit-Platform-Actor`
header, the `cip` assertion claim and semantic actor/scope tests. Do not change protocol silently from
a consumer implementation. These are technical proposals still awaiting root review; no Craig Q1–Q5
approval or runtime permission is inferred.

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
| C4 | Every audit event is stored through a transactional audit queue, in the transaction of its action (core, identity) or of core's intake (edge); the writer stores it once. | no | Rule 8; today's insert is outside any business transaction and swallows errors (`LoginTrackingFilter.java:108-117`) |
| C5 | Reading uses current14 object Read grant OR the Q1 permission fallback. | yes: `403` for others | F4: today any `API_ACCESS` caller reads every user's addresses |
| C6 | Signed-in callers refused at the edge are audit events (`access.denied`, coalesced); unauthenticated refusals stay log lines and metrics. | yes | The tenant admin can see who tried what; volume stays bounded (Coalescing) |
| C7 | Repeated failures an attacker can repeat are coalesced into one window with a `repeats` count, capped per tenant; past the cap they join one aggregate window with identities cleared. | yes | Log growth under a flood is bounded by windows, not attempts. The log can still grow; the bound is stated (Audit capacity) |
| C8 | Platform actions (tenant create and status, platform-admin grants) are durable rows in a platform log that platform admins read (`/api/admin/audit-events`), not only log lines. | yes: new route | Spec p1/06 C26 asked for a trail that outlives the 24 h event |
| C9 | No geolocation fields (`geo_*`). | yes | `edge.geo` is `later`; `client` has room for it |
| C10 | `audit.retention-days` (default 365) bounds the log once Phase 3's sweep exists. | operators: yes | Today rows are kept forever; a setting, not a constant (rule 1) |
| C11 | The audit row's actor is never another tenant's user id: a platform admin acting in a tenant is `actorType` `platform-admin` with no id. A paired platform row records who it was. | yes: the platform log | Spec p1/06 C26 |
| C13 | Audited Core/Identity actions may now answer 503 for audit persistence or capacity failure; Edge's existing denial answer is unchanged. | yes | Explicit Q5 product choice; durable evidence cannot be guaranteed while silently dropping on full storage |
| C12 | Slice 11 adds `kn_nats::work` and `Relay::oldest_age` to kn-sdk-rust, the audit receipt lifecycle and split durable dead letters. | no | The writer needs them; slice 07's worker is private to kn-notify |
| C14 | Sign-in, claim-link redeem, password change and forced change pass per-tenant, per-address in-flight admission, before any SQL on the first two and after the caller or ticket is authenticated on the last two; a refusal is the existing `503`. A refused redeem now answers at the failure floor. `tenant-in-flight / address-in-flight` addresses, two as seeded, fill a tenant's count, and that refuses all four paths. | yes | No limiter exists; without one, anonymous traffic spends audit capacity (Pre-authentication admission) |
| C15 | Capacity is per tenant, in lanes; actions on someone else, and refresh-token reuse, keep a lane that sign-in floods, self-service and edge traffic do not draw on (a sign-in can reach it once, by replaying a spent token, C19), and a tenant at its storage watermark answers 503. | yes | A flood at one tenant must not spend another's lanes; revoking an attacker must outlast the attack; a full disk fails every write |
| C16 | The signed assertion carries the client address (`cip`); audit reads it from there. | no | `X-Forwarded-For` is outside the signature |
| C17 | A deactivated user's failed sign-in records `unknown-login` with `user` null, so `filter[user][eq]` misses it and `filter[actorLogin][eq]=<login>` finds it. | no | Core's `ACTIVE` lookup is the only status gate on the password path; widening it to name the account would remove that gate. Narrowed from the first draft's `inactive-user` |
| C18 | A member's own audited work is limited: past `audit.member.max-per-minute` the action answers `429 AUDIT_LIMIT_EXCEEDED` and commits nothing. | yes | Without it one member can walk a tenant to its watermark at will, and recovery is manual (Q6) |
| C19 | Refresh-token reuse ends the grant's session and revokes every grant bound to it, not the grant alone (spec p1/09b). | yes | Otherwise a live session mints grants with no audited step and replays each one, past the member limit. Session-wide revocation is this project's choice, beyond RFC 9700's one family. Costs: a holder of a spent token can sign the session out once, and an honest client's retry of a lost refresh response now ends the SSO session and its sibling clients' grants, so the user signs in again |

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
choice: an audited action commits nothing while its audit capacity or storage is unavailable. The
2026-11-05 review revision keeps all five; it narrows Q4 under flood (below) and changes how Q5 is
built, not what it answers. Craig chose Q6's recommendation on 2026-11-06; after the fifth review
he added the member limit to it (below).

Craig reaffirmed Q5 on 2026-11-06, after the fourth review, with its costs stated. Two addresses
can fill a tenant's in-flight count on a process, which refuses sign-in, password change and forced
change; admin containment in Core is unaffected. With `ordinary` closed, an admin without a live
session cannot sign in; the exits are refresh, a platform admin from another tenant, and an
operator. Whether the failure floor holds at p99 is unmeasured.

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
  retention). **Under flood this narrows** (review PR 221, B1): past
  `identity.audit.max-open-windows` a tenant's further unknown logins are counted in one aggregate
  window, and their typed login, account and address are not stored (Coalescing → Q4 narrows).

- **Q5. May an audited Core/Identity action fail503 when its audit capacity or durable storage
  is unavailable?** This changes the original preserve-answers premise and affects sign-in,
  credentials and admin writes. *Recommendation:* yes: the pre-lookup audit capacity gate fails 503
  without committing a mandatory audited action; keep the existing public reason/floor contract and
  the failure-timing bar (`it::failure_timing_is_equal`: p99 work under the floor, trimmed means
  within 10 ms; this text said a 5 ms median, which that test rejected). Edge reports
  remain explicitly best-effort and never change an already-decided denial. This availability
  cost is a product choice, NOT covered by approving Q1–Q4 or by technical D calls. Alternative:
  preserve successful/failed answers during audit outage by accepting an explicitly bounded-loss
  audit product with visible gaps, requiring a separately reviewed revision of the durability/
  atomicity promises and tests. Finite storage cannot guarantee both uninterrupted actions and
  lossless audit under an unbounded outage. No implementation may silently choose that alternative.
- **Q6. What happens to a tenant at its audit storage watermark before Phase 3?** Phase 2 has no
  retention sweep and no receipt GC, so `audit.storage.max-bytes` is a hard stop: every audited
  ordinary action of that tenant, sign-in included, answers 503 until an operator raises the value.
  Q5 already says the action fails; what it does not say is that recovery is manual, or how much room
  a tenant gets. *Recommendation:* accept manual recovery in Phase 2, with a default of 10 GiB per
  tenant (settable per tier and tenant, about 10 million rows) and an alert at 80 %. Today's whole log
  is 54,616 rows across 23 tenants, though it records less than this one will. Alternatives: bring the retention
  sweep forward from Phase 3, or make the watermark alert-only and accept disk-full as the stop, which
  takes every tenant down together. **Craig chose the recommendation on 2026-11-06.** The fifth review
  then showed the watermark is not only organic growth: one signed-in member can reach it (Accepted
  residuals), and recovery stays manual. Edge traffic can no longer do so, since `intake` closes at half
  the watermark. **Told this, Craig kept manual recovery and added the member limit (Audit capacity,
  C18) on 2026-11-06.** The sixth review corrected the figures that choice used: about 10 days for one
  member, not 15, and an anonymous route of 3 to 6 days on a large tenant (Accepted residuals).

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
  a per-tenant window cap and a repeat count at the window's end. kn-identity's windows are SQL rows
  (D13); the edge's are per-process and honest about being a lower bound: exact cross-process counts
  there would need shared state (NATS KV) for a number that only has to show "this happened a lot".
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
- **D11. A capacity gate, not reservations** (review PR 221, B1, M4, M5). The previous draft reserved
  capacity in SQL per request. That added two commits ahead of the hash queue's shed for anonymous
  traffic, could leak on disconnect, needed a table, a deadline and a cleanup order, and created M5's
  failed-release oracle. It bought an exact bound on a number whose overshoot harms nobody: pending
  evidence over the limit is kept evidence. An in-memory gate gives the same Q5 answer with no
  request-path SQL, nothing to release and nothing to leak.
- **D12. Audit gets its own queue, not a priority** (B2). The relay's in-order rule stays intact; only
  the rows move. `Outbox::in_schema` already exists for this.
- **D13. Source windows are SQL rows** (B1, M5, M6). A coalesced attempt must commit something anyway
  so that it fails like a known account's attempt. Counting in that write also removes the in-memory
  candidate window, its race rules and `lostRepeats` on source windows, and makes replicas share one
  window.
- **D14. The writer writes the paired platform row** (M7). A `TenantTx` cannot reach platform tables,
  so an action cannot enqueue a platform event atomically. One event with a header keeps the action's
  single transaction, keeps the tenant payload free of foreign ids, and adds no 22nd catalog entry.
- **D15. A signed `cip` claim** (m2), not a stated boundary: the per-address limit needs an address the
  caller cannot choose, and it costs one claim on a value the edge already resolves before signing.
- **D16. In-flight counts, not rates** (F1). The scarce resource is hash-queue slots. A count held
  through the floor caps slots and, for failures, rate, with two settings and no clock or eviction.
- **D17. No cross-key settings** (F5). `CHECKS` has no check that spans keys or prefixes, so the spec
  drops the relations instead of adding one: the outcome write has no deadline setting, and the lanes
  need no sum under the queue, since that sum never gave isolation.

### Follow-ups for other slices

- **17**: adds `user.invited`, the admin's `credential.reset` (actor `user`) and the reset's
  session end; the password-changed and account-locked mails can subscribe to these events later
  (Phase 3 flows) instead of being wired in code.
- **18**: rate-limit refusals stay metrics and log lines; if a tenant needs them, a coalesced
  `rate-limit.exceeded` entry is one row and the edge's existing reporter. It replaces
  `LocalAdmission` through `PreAuthAdmission` (Pre-authentication admission → Boundary with slice 18);
  slice 11 needs nothing from it.
- **19**: the platform log page (`/api/admin/audit-events`) beside the tenants page; the setup
  audit trail stays the metadata history.
- **32**: may reuse the reviewed worker/dead-letter mechanisms;07 already has production work.
- **34**: the user page's sign-in history tab as a `detail.tab` slot assignment of the
  `core.login-history` list filtered by the record's id.
- **Phase 3**: the `audit-retention` job type (reads `audit.retention-days`, lowers
  `audit_storage_usage`); flows triggered by event types; tenant entries (custom topics).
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
| R6 | `audit-events.spec.ts › a password change and a refused change are recorded` (`password.changed`, `password.change-failed`) | Kelta Next suite |
| R3, C16 | `audit-events.spec.ts › a client-sent X-Forwarded-For is never the recorded client address`; kn-edge `assertion::tests::signs_the_resolved_client_address`; kn-sdk-rust `kn_service::assertion::tests::cip_is_read_from_the_signed_claims` | Kelta Next suite; unit |
| R6 | `audit-events.spec.ts › a profile change is recorded with both profile names` | Kelta Next suite |
| C6 | `audit-events.spec.ts › a signed-in caller refused at the edge is recorded once per window` | Kelta Next suite |
| R1, R5 | `audit-events.spec.ts › the log is a read-only JSON:API list, newest first, paged` | Kelta Next suite |
| C5 | `audit-events.spec.ts › a caller without MANAGE_USERS cannot read the log` | Kelta Next suite |
| R4 | `audit-events.spec.ts › another tenant cannot read the tenant's events` | Kelta Next suite |
| C8 | `audit-events.spec.ts › a platform-admin grant is in the platform log, and only platform admins read it` (also `platform-admin.revoked`) | Kelta Next suite |
| C8 | `audit-events.spec.ts › a tenant create and status change are in the platform log` (`tenant.created`, `tenant.status-changed`); kn-identity-admin `bootstrap::tests::first_tenant_records_tenant_created_and_the_grant` | Kelta Next suite; kn-identity integration |
| C11 | `audit-events.spec.ts › a platform admin acting in another tenant is named only in the platform log`; kn-core `audit_writer::it::paired_row_survives_a_crash_between_the_two_writes`, `::platform_actor_header_on_another_actor_is_dead_lettered`, `::platform_admin_without_the_header_is_dead_lettered`, `::missing_producer_or_schema_version_is_dead_lettered` | Kelta Next suite; kn-core integration |
| C14, C15 | `audit-events.spec.ts › a sign-in flood on one tenant leaves another tenant able to sign in` (one address: it reaches the address count only; the tenant count and the hashing queue are the C14 integration tests) | Kelta Next suite |
| R1 | `acceptance/ui/tests/admin/security-audit.spec.ts › an admin reviews the security audit log` | Kelta Next suite |
| R2 | `acceptance/ui/tests/admin/security-audit.spec.ts › sign-in history lists only sign-ins` | Kelta Next suite |
| C5 | `acceptance/ui/tests/admin/security-audit.spec.ts › a member cannot open the security audit log` | Kelta Next suite |
| C4 | `kn_audit::tests::enqueue_writes_envelope_subject_and_key` (golden); kn-core `audit::it::rolled_back_action_leaves_no_event`; kn-identity `audit::it::sign_in_event_commits_with_the_failure_count` | unit, integration |
| C4 | `audit_writer::it::duplicate_event_is_stored_once`; `::unknown_type_is_dead_lettered`; `::non_audit_type_is_dead_lettered`; `::tenant_mismatch_is_dead_lettered`; `::every_discard_verdict_is_dead_lettered`; `::platform_event_goes_to_the_platform_table`; `::producer_not_in_the_entry_is_dead_lettered`; `::a_refused_event_keeps_one_dead_letter_across_republications`; `::a_refused_platform_event_keeps_one_dead_letter`; `::a_redelivered_refusal_is_counted_once`; `audit_writer::dead::tests::a_delete_spares_a_row_refused_again` | kn-core integration |
| R6 | kn-identity `audit::it::sign_out_records_session_ended`; `::refresh_reuse_records_and_revokes_in_one_transaction`; `::forced_and_bootstrap_password_changes_are_recorded`; `::claim_link_revoke_records_each_reason`; `::refused_redeem_records_each_reason`; kn-identity-admin `bootstrap::tests::reset_admin_credential_records_credential_reset` | kn-identity integration |
| C13, Q5 | `audit::it::capacity_unavailable_before_lookup_has_uniform_503`; `::audit_persistence_failure_rolls_back_action`; `::edge_report_loss_preserves_original_denial` | Core and Identity integration; kn-edge `audit::reporter` tests cover the report's loss |
| C14 | kn-identity `audit::admission::tests::refuses_before_any_sql_or_core_call`, `::a_permit_lasts_through_the_floor_and_the_detached_write`, `::a_disconnect_keeps_the_permit_through_the_floor` (redeem and sign-in), `::address_cannot_take_the_tenant_count`, `::ipv6_counts_by_its_64`, `::no_cip_shares_one_key`, `::keys_on_the_signed_address`; `audit::it::many_addresses_at_one_tenant_leave_hash_slots_for_another` (many `cip` values, a full tenant count, the seeded queue); `::eight_flooded_tenants_fill_the_queue_as_stated`; `::redeem_shares_the_admission`; `::refused_redeem_holds_the_floor_and_checks_the_lane` (malformed, unknown, expired, revoked, redeemed, policy); `::change_paths_take_the_tenant_count` | unit, integration |
| C15 | kn-core and kn-identity `audit::capacity::tests::tenants_do_not_share_a_lane`, `::lane_level_counts_pending_and_open_windows`, `::tenant_with_no_view_is_open`, `::platform_events_have_no_lane`; `audit::capacity::it::pass_runs_in_one_tenant_tx_each` | unit, integration |
| C15 (containment), C19 | kn-identity `audit::it::reuse_ends_the_session_and_every_grant_bound_to_it`, `::concurrent_replays_across_two_grants_emit_one_event` (held behind the user lock), `::reuse_purges_only_after_the_lane_check`, `::failed_purge_fails_the_reuse_and_the_next_presentation_retries`, `::session_already_gone_is_not_an_error`, `::reuse_revokes_while_ordinary_is_closed`, `::reuse_answers_503_and_keeps_the_grant_when_the_lane_is_full`, `::spent_token_retries_the_revoke_after_a_503`, `::refused_containment_logs_and_counts`, `::replayed_logout_hint_emits_no_session_ended`, `::self_service_events_draw_on_ordinary`, `::refresh_passes_with_ordinary_closed`; kn-core `audit::it::admin_revoke_and_deactivation_pass_while_ordinary_is_closed`, `::self_revoke_loop_cannot_reach_containment`, `::platform_admin_acts_with_ordinary_closed`; `audit::capacity::tests::only_reuse_is_anonymous_in_containment` | integration, unit |
| Settings | kn-core `audit::it::a_tenant_admin_cannot_write_the_capacity_settings` (each protected key answers `403` without the platform-admin grant) | integration |
| C18 | `kn_audit::tests::self_acted_events_count_and_others_do_not`, `::session_ended_never_counts`, `::the_window_clears_whole`; kn-core `audit::it::pat_churn_past_the_limit_answers_429_and_commits_nothing`, `::bulk_user_writes_by_an_admin_are_not_limited`, `::refusal_writes_no_event_and_counts`; kn-identity `audit::it::right_password_over_the_limit_answers_429_after_the_hash`, `::wrong_password_never_meets_the_member_limit`, `::sign_out_passes_over_the_limit`, `::change_failed_counts_at_step_two` | unit, integration |
| C15 (storage) | kn-core `audit_writer::it::usage_counts_rows_receipts_and_keys_in_the_insert_transaction`; `audit::it::watermark_closes_ordinary_then_raising_it_reopens`; `::intake_closes_at_its_percent_and_ordinary_stays_open`; `::containment_passes_the_watermark_by_its_margin`; kn-identity `audit::it::empty_lookup_reopens_lanes_after_the_limit_is_raised`, `::containment_closes_only_past_the_margin` | integration |
| C6, M2 | kn-core `audit::intake::it::closed_intake_lane_drops_counts_and_answers_204`, `::summary_without_an_accepted_first_is_labelled_incomplete`, `::a_member_over_the_limit_keeps_denials_recorded`, `::a_dropped_item_keeps_the_rest_of_its_group`, `::intake_never_charges_ordinary`; kn-edge `audit::coalesce::tests::rotating_user_agent_opens_no_window` | integration, unit |
| B2 | kn-identity `audit::it::revocation_marker_is_published_with_kn_audit_full`; kn-core `audit::it::config_and_inval_are_published_with_kn_audit_full`; `audit::it::no_audit_row_reaches_the_ordinary_outbox`; kn-outbox `it::commit_wakes_both_relays`; kn-identity `audit::tests::publish_subjects_cover_exactly_its_entries` | integration, unit |
| Pending pass | kn-core and kn-identity `audit::pending::it::pass_loops_tenants_one_tx_each`, `::concurrent_passes_enqueue_one_attempt`, `::republishes_nothing_while_a_queue_head_is_old` (tenant and platform tables), `::failed_probe_skips_republication`, `::pending_row_is_deleted_only_on_stored`, `::republish_after_a_producer_upgrade_keeps_the_digest`, `::no_transaction_is_held_across_the_receipt_lookup`; `kn_audit::tests::a_malformed_record_blocks_no_other_record`, `::a_malformed_platform_record_blocks_no_other_record`; `audit::coalesce::it::closer_counts_a_repeat_after_the_deadline`, `::closed_lane_does_not_strand_a_window`; kn-core `audit::pending::it::platform_records_are_looked_up_and_republished`, `audit::receipts::it::stored_only_for_a_matching_digest`, `::lookup_writes_nothing`, `::batch_limits_are_enforced`, `::answer_carries_both_storage_states` | integration |
| C12 | `kn_nats::work::it::*` (spec p1/05 R16, R17, C18: redelivery, nak delay, handler timeout, last delivery dead-letters and acks, durable keeps its position) | kn-sdk-rust integration |
| C7 | kn-identity `audit::coalesce::it::first_at_once_repeats_at_window_end`, `::wrong_password_never_coalesced`, `::concurrent_first_attempts_make_one_window`, `::rollback_leaves_no_window_or_count`, `::repeats_survive_a_restart`, `::closer_loops_tenants_one_tx_each`, `::past_the_cap_attempts_join_the_aggregate`, `::aggregate_events_hold_no_identity`; kn-edge `audit::coalesce::tests::*` | integration, unit |
| Equal answers | kn-identity `audit::it::failed_outcome_write_answers_503_for_every_outcome` (fault injection at the commit of known, first, coalesced and aggregate outcomes; a lane closing during hashing; slow and failing Core); `::core_error_answers_alike_for_known_and_unknown`; `::unknown_login_answers_401_against_real_core`; `::unfinished_write_answers_503_at_the_floor_and_still_counts`; `::detached_write_is_joined_at_shutdown`; `::backlog_charge_is_held_until_stored_for_every_outcome`; `::change_and_forced_paths_never_emit_sign_in_failed`; `::inactive_user_with_the_right_password_does_not_sign_in_and_records_unknown_login`; `::fence_reclassifies_each_outcome` (locked, inactive, deleted, stale); `::fence_replan_retries_within_the_deadline`; `::redeem_failed_names_each_link_state` | kn-identity integration |
| Equal timing | kn-identity nightly `it::failure_rate_is_equal` (the `503` rate bar over 260 accounts, Equal timing) and `it::failure_rate_on_one_account_is_equal` (the same bar in bursts on one account, up to the lock's threshold); `it::failure_timing_is_equal` extended: every kind's p99 work under `identity.sign-in.min-failure-ms` and trimmed means within 10 ms, over first, coalesced and aggregate outcomes, under SQL contention, slow Core, a pool of one, a closing lane, a lookup that finds or misses and a full tenant count on the aggregate row | kn-identity integration |
| D2 | kn-edge `audit::reporter::tests::flushes_on_interval_and_batch_max`, `::retries_once_then_drops_and_counts`, `::buffer_full_drops_and_counts`, `::flushes_on_shutdown`; kn-core `audit::intake::it::refuses_type_without_edge_producer`, `::skips_unknown_tenant`, `::retried_batch_stores_once`, `::refuses_an_item_the_edge_cannot_observe` | unit, integration |
| R7 | kn-identity: no sign-in-success event for PAT/service-principal API access (`audit::tests::service_api_token_has_no_sign_in_succeeded_event`); actual failed credential attempts remain auditable; the edge reports no `access.denied` for an anonymous refusal (`audit::tests::anonymous_refusal_not_reported`) | unit |
| R8 | kn-edge `audit::reporter::tests::core_down_never_delays_the_answer` | unit |
| C11 | kn-identity `audit::tests::platform_admin_actor_has_no_ids_in_tenant_event` | unit |

### Mandatory revised fault/security test matrix (not implemented or run)

- Source first-window races, failed first enqueue, repeat rollback, a crash with an open window,
  deadline setting changes and the aggregate cap.
- Unique-login/IP/UA/target flood at maximum cardinality: exact event/byte/backlog bounds,
  first/closed phase uniqueness, common 503 gate before account lookup, unchanged public
  reason/timing contract, no dropped committed mandatory actions and no cross-tenant effect.
- Action+pending+outbox SQL rollback; locked lower sequence vs later commit; two services and
  two partitions; no global-order inference. Broker PubAck then data loss/restart must recover
  from pending SQL; writer store then crash before ACK/receipt reply; duplicate/conflicting
  event IDs; row retention followed by old replay never resurrects payload. Include SQL action rollback
  before/after receipt publication, source restarts from old pending state AFTER retention,
  repeated broker/DLQ replay and an old producer continuing after a newer cohort starts;
  append-only event/phase tombstones must prevent reinsertion every time. Unsupported historical
  database rollback stays fenced unavailable, never recreates empty dedup state. Measure
  cumulative receipt growth; do not claim durable dedup storage is bounded by the live backlog.
- Partial tenant intake commit/503/retry; full broker DiscardNew with non-audit delivery continuing;
  unavailable registry vs poison schema; durable dead-letter+replay/discard authority; source
  media/rollback recovery closure.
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
  - `openapi/internal/audit.yaml`: corrected retry/drop/503/partial intake semantics, the `budget`
    drop;
  - bounded internal receipt-lookup schema/OpenAPI (`POST /internal/audit-receipts/lookup`):
    tenant/source/eventId/digest request, STORED/missing results and both storage states, read-only
    authenticated, no advance/drain/force-success operation;
  - required audit producer/schema-version headers, the `Kelta-Audit-Platform-Actor` header and
    canonical digest golden bytes;
  - coalescing first/closed phase/window schema (replacing `repeats` ≥ 1 and `windowEndsAt` in
    `sign-in.failed`, `claim-link.redeem-failed` and `access.denied`) and compact non-PII
    receipt/tombstone contract;
  - `event-types.v1`: the `lane` field, and `stale-credential` in `sign-in.failed`'s reasons;
  - `schemas/internal/kn-assertion.v1.schema.json`: the optional claim `cip`;
  - `asyncapi/internal.v1.yaml`: `KN_AUDIT` and its subjects;
  - kn-edge's package: the five `edge.audit.*` settings; kn-identity's package:
    `identity.audit.coalesce-seconds`, `identity.audit.max-open-windows` and the two
    `identity.audit.admission.*` settings.
- **kn-core**: the `event-types` and `audit-events` collections and records, the two `ui-routes`
  rows and the detail route, `audit.retention-days`, `audit.pending.*`, `audit.intake.*`,
  `audit.storage.*`, `audit.member.*`, `audit.capacity.*`, `audit.event.charge-bytes`, `events.stream.kn-audit.*`, `events.consumer.*`
  setting definitions; the migration (Storage's core tables, the schema `audit_queue`,
  `event_dead_letter`, `platform_event_dead_letter`); `kn events dead`; the pending pass and the audit
  relay.
- **kn-identity**: its migration (`identity.audit_pending`, `identity.audit_window`, the schema
  `identity_audit_queue`); `audit.` in `settings.rs` `PREFIXES`; `PreAuthAdmission` and `LocalAdmission`
  with the attempt task; the outcome write in `check_credential` and its callers, with the `Replan`
  loop; the failed-link read; `session.ended` only when `end()` ended something; the window
  closer, pending pass and audit relay.
- **kn-edge**: the reporter, its windows, and `cip` in `Claims`.
- **kn-sdk-rust**: `kn-audit`; `kn_nats::work`, which does not exist yet; a kn-outbox commit that wakes
  two relays; `Relay::oldest_age`; `cip` in `kn_service::assertion::Assertion`; explicit migration-owned KN_AUDIT WorkQueue
  configuration, not generic TTL stream defaults.
- **kn-dev**: `kn outbox dead` and `kn::services()` gain the two audit queues and their relays.
- **kn-sdk-web**: `RecordList` `title`, `defaultSort` and `fixedFilters`.
- One new error code: `AUDIT_LIMIT_EXCEEDED` (`429`, with `Retry-After`), in kn-protocol.

## 8. Docs to update

- kn-core `docs/schema.md` (Storage's tables and the schema `audit_queue`), `docs/events.md`
  (`KN_AUDIT`, the writer, the catalog), `docs/runbooks/outbox.md` (`kn events dead`, the audit queues);
  a runbook for a closed lane and the storage watermark; kn-identity and kn-edge `CLAUDE.md`
  (audit emission, admission, coalescing, the reporter); kn-sdk-rust `kn-audit` and `kn-nats` docs.
- kn-dev `CLAUDE.md`: `kn events dead` beside `kn outbox dead`; the `kn` binary embeds it.
- `specs/p1/05-outbox-events.md` Q11 and Q30: built and decided by slice p2/11.
- `specs/p2/01-pats.md` → `security` log lines: done by p2/11.
- README: slice 11 spec link and actual 07/11 worker ownership; no stale first-consumer claim.
- `specs/p1/09a-identity-core.md` test map row R11 still says "the medians within 5 ms"; correct it.
- `specs/p1/10-edge.md` → Forwarding and spec p1/06's assertion contract: the `cip` claim.
- Inventory: both rows' notes name this spec; they turn green when the cases pass.
- This status line.

### As built

What the implementer settled that the text above leaves open, or does differently:

- **Writer.** A created user records no `user.*` event. `Actor::Platform` maps to `system` on a tenant
  event and to `operator` on a platform event. `targetTenantId` is `null` on a platform row that is
  not paired. A dead letter whose tenant cannot be trusted goes to `platform_event_dead_letter`.
- **Dead letters grew without bound until 2026-12-27.** They were keyed by stream sequence, so each
  re-published copy added a row. On staging 989 `platform-credential.read` events, refused by a schema
  error, made 1.48 million rows (1.7 GB) between 2026-11-22 and 2026-12-12, one per event every 600 s.
  The rows stopped when the schema fix (PR 1031) was deployed: the pending pass delivered all 989 within ten
  minutes. Migration `0439` adds the fingerprint. It leaves older rows as they are, without one; removing them
  is an operator's step.
- **`tenant.status-changed`** is enqueued on the preparing transaction's platform half, before it
  narrows to the tenant (`SecurityPreparingTx::platform`).
- **Usage** counts the body plus 96 bytes for a receipt, or 96 bytes for an intake key.
- **The `security` lines** of `user.*` hooks have no post-commit line yet; PATs and grants keep theirs.
- **C14.** The permit is held to the failure floor on success too, which caps successes near 20 a second
  per tenant per process at the seeded values. The admission settings read the platform value.
- **Sign-in.** Direct login with a forced credential emits no `sign-in.succeeded`. Closed events carry
  the normalized login, first events the typed one.
- **The fixture** sets the coalescing settings in `acceptance/gate/fixtures.sh`, ahead of every suite,
  not before producer startup: a change applies to windows opened after it, so the suites see the
  10 s window either way.

Known gaps:

- The pages' visibility is `MANAGE_USERS` only: the shell's `mayOpen` checks system permissions, and
  a route row has no field for an object Read grant. The API read path has the same rule until
  slices 24/25.
- The catalog's `detailsSchema` for `access.denied` does not require `coalescing`.
- The golden closed event in kn-protocol has `eventId` equal to `windowId`; the two are distinct UUIDs
  in real events.
- The `RecordList` end-user JS budget has a 73-byte margin.
- `kn-audit`: `LaneDecided` is single-use (kn-identity mints decisions with `decide_window_close`),
  `CapacityView::touch` is crate-private (coalesced repeats reach the level only at the next pass),
  and `build()` does not validate `details` against the schema.

### Validation status

The `forSlice('p2/11')` cases passed on 2026-11-06 on the all-in-one gate stack (`kn` ×2) with locally
built images: 20 API cases and 3 audit UI cases (5 with sign-in setup). That run ended with no dead
letter in `kn events dead list` or `kn outbox dead list` and no `ERROR` log line. It is evidence, not a
gate pass; the split topology did not run. Unit and integration suites pass in each repo's CI.

The `503` rate bar passed on slow Core, 2,000 attempts per kind (unknown login, wrong password,
locked, no password, window):

| Load | Rates (%) |
|---|---|
| 260 accounts | 39.9, 43.45, 41.1, 42.1, 40.7 |
| One account, run 1 | 42.2, 43.45, 41.7, 43.1, 41.85 |
| One account, run 2 | 42.3, 42.2, 42.1, 40.55, 40.85 |

Both tests passed again in their merged form, which prints no rates. Each burst reached the lock.

Not run or weak:

- `it::failure_timing_is_equal` has not gained SQL contention, slow Core, a pool of one, a closing
  lane, a lookup that finds or misses, or a full tenant count. The rate bar ran on slow Core only.
- The mandatory fault matrix did not run as a matrix. OpenID conformance did not run.
- The gate fixture sets `audit.coalesce-seconds` after startup, not before it.
- `refused_containment_logs_and_counts` asserts the `ERROR` line only.
  `revocation_marker_is_published_with_kn_audit_full` has no live relay.
  `pass_runs_in_one_tenant_tx_each` is a weak assertion.
- kn-core's `admin_revoke_and_deactivation…` enqueues directly, not through the pipeline's prepared
  write. `a_tenant_admin_cannot_write_the_capacity_settings` uses `may_write`, not HTTP.
  `capacity_unavailable…` runs at the PAT layer.

Reviews of PR 221 on 2026-11-05 are resolved in this text; independent security approval is pending.
