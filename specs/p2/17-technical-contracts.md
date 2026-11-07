# P2/17 concrete Next security contracts

**Craig approved Q1/Q2/Q3 on 2026-11-03:** single-use ADMIN_RESET mail with immediate force-change/session revocation; ordinary auto-invite default true; runtime first-admin invitation independent of the ordinary switch. PAT-origin automatic credential issuance remains prohibited. Built; the slice's §6 records the evidence and the phase gate is pending.

Built design; [the slice's §6](17-invites-admin-reset.md#6-test-map) records the evidence. This closes the three technical
contracts identified by the independent Next-only review. Baseline: SDK486678f,
Cored2ebd74, Identityc322372 and Notify22582bd. Q1/Q2/Q3 selected recommendations are approved2026-11-03.
The implementer must not copy the old raw principal RPC into these boundaries.

## A: bounded current caller admission

Add internal-only `POST /internal/identity-security/admissions` in Core. Authenticate the
existing internal service credential before parsing. Identity's private client constructs
this request only from its verified TenantCtx assertion and server-selected operation,
never from public command attributes. The request is not a signed bearer capability and
must never be accepted by a public endpoint. The internal token already trusts Identity to
perform privileged calls; this does not defend against a compromised trusted service.

Closed request v1 (all fields required):

```
schemaVersion: 1
requestId: UUID                 // fresh logical command; stable only across its bounded retry
actor: {tenantId: UUID, userId: UUID, credentialKind: "OIDC"}
action: "INVITE_FIRST_PASSWORD" | "ADMIN_RESET" | "CLAIM_FIRST_PASSWORD" | "VIEW_DELIVERY_WORK"
target: {tenantId: UUID, resource: {kind:"USER", userId: UUID}}
// VIEW_DELIVERY_WORK instead requires resource:{kind:"DELIVERY_WORK",workId:UUID};
// reject userId for that action and workId for every other action.
```

For work GET, admission binds the requested workId and target tenant without reading the
Identity-owned work row in Core. Only after A succeeds may Identity perform its scope-limited
lookup, resolve the stored userId and apply the guarded target observation/B protection
checks before returning any resource. Missing work returns authorized404 after A. Core never
opens Identity tables or asks Identity for a target while holding a connection. Explicit
commands preserve403 before target lookup. PAT assertions are refused before this RPC.

Success is a closed v1 observation with every member required, no serde defaults:

```
schemaVersion, requestId, actor, action, target        // exact echo checked by private client
admissionId: UUID
admittedAt: UTC RFC3339 database timestamp
expiresAt: UTC RFC3339 database timestamp
caller: {
  tenantActive: true, userActiveInternal: true,
  profileId: UUID, manageUsers: boolean, platformAdmin: boolean,
  coordination: {incarnation: UUID, revision: decimal-string},
  authorization: {revision: decimal-string, inputHash: lowercase-hex-64}
}
```

Decimal strings are canonical `0|[1-9][0-9]*`, bounded to PostgreSQL signed bigint;
authorization revision additionally retains P2/14's JSON-safe maximum. Unknown version,
unknown fields, absent/false required eligibility, mismatched echo, invalid timestamps or
expired observation is unavailable/denied, never permission inferred from empty defaults.
The trusted Core client exposes a nonserializable CallerAdmission handle bound to the local
logical request and target; a parsed arbitrary JSON object cannot construct it. HTTP response
cache is disabled. New commands/work GETs always create fresh requests. Existing manual
claim issuance participates so its late protected-target checks cannot bypass this design.

At A Core uses one labelled privileged **read-only** transaction/connection. Acquire shared
metadata guards for actor and target tenants in UUID order before data reads, then read the
active caller tenant/user, current profile assignment and effective platform grant on this
connection. No target user lookup until caller authorization succeeds. Require the current
profile to exist in a usable complete P2/14 bundle even for a platform administrator; obtain
MANAGE_USERS from that bundle, never the principal permission bag. Add a narrow runtime
method that evaluates and returns the same usable bundle's MetadataVersion in one closure
(the present `with_input` discards it). Compare its revision with the authoritative
`authz_revision` read on this transaction under the caller guard. Mismatch, disconnected
follower, invalidated bundle or absent profile returns503; do not rebuild on this RPC.
The current bundle closure is A: invalidation/revocation after A does not retroactively undo
that exact bounded admitted action. Reads and guard placement prove that it was current at A.

Same-tenant commands require current MANAGE_USERS or an effective platform-admin grant;
cross-tenant commands require the latter. Active INTERNAL caller and API_ACCESS/current
route eligibility remain required by approved01/14. The effective platform fact is the
unrevoked grant plus active caller user/tenant, read under the same guards, not a Cedar grant
or inferred MANAGE_TENANTS bit. An invalid caller is401; a valid unauthorized caller403;
unavailable current facts503. Return no target facts on these failures.

Recommended admission TTL is30 seconds, bounded by the incoming request deadline and a
catalogued operator setting permitted only to shorten that bound. Compute both times using
fresh database `clock_timestamp()`; client wall clock is not authority. At B compare expiry
with the same database clock. A retry after expiry must repeat A outside all target locks.
A retry may reuse admission only for identical request/actor/action/target/work identity;
no cross-command or recipient substitution. The existing Actor::User remains a user actor.
Core GrantHolders consumes that typed admission instead of calling held() for the caller
while a row/target lock is held. Internal non-Identity Core write callers obtain the same
in-process admission before their write transaction; labelled platform maintenance remains
an explicit separate trusted entry, never an absent-actor fallback.

## Target observation and B

Add internal-only `POST /internal/identity-security/subjects` with closed required v1
request `{schemaVersion:1, requestId, tenantId, userId}`. This operation returns facts,
not caller authority; only the trusted Identity client may invoke this internal-only path with its internal
credential. Command authorization must finish before it is called. Automatic/redeem paths
have no caller admission but still require this observation and their own purpose checks.

Success requires `{schemaVersion:1, requestId, tenantId, userId, coordination,
subjectGeneration, platformAdmin:boolean, observedAt, expiresAt}` with no optional protection
field/default. Use the same30-second upper bound. Read target tenant/user existence,
effective grant, generation components and coordination from one guarded, labelled
read-only transaction. Inactive/nonroutable target is explicit ineligibility, not a grant
absence fallback. A missing/malformed generation is503, not a freshly assigned generation.

Release that connection. Identity opens final READ COMMITTED TenantTx, takes shared target
metadata guard, then user lock, then rows. Read coordination after the locks on that same
connection; require equal incarnation/revision and unexpired observation. Then Core-owned
same-connection projections read current user/profile/generation and compare the complete
subjectGeneration; no privileged grant-table access, RPC or second connection under B.
The epoch bridge proves the privileged grant fact has not changed. A mismatch rolls back
before bounded replan outside locks. For protected targets require admitted platformAdmin; work reads also enforce the trusted immutable
creation protection classification as a conservative floor, never a tenant-supplied flag.
manual/automatic authority and target eligibility remain separate. Automatic work derives
its authority exclusively from verified producer provenance, never this facts RPC.

Delivery retries and redemption repeat target observation/B. Link generation and credential
epoch are compared under the same lock before changing password or issuing a session.
Delivery may race later revocation and enqueue obsolete mail; redemption still rejects it.
No target observation is itself a capability to send, mint, redeem or create a session.

## Durable subject generation and complete writer matrix

Core owns private nonimportable security rows, not ordinary reversible configuration:

- tenant security row: nonreusable random incarnation, coordination revision and tenantEpoch;
- user security row keyed `(tenant,user)`: userEpoch and grantEpoch, retained as tombstone;
- profile security row keyed `(tenant,profile)`: profileEpoch, retained as tombstone.

Counters are positive signed bigint, initially1. Increment once per physical transaction
that changes that component's security semantics, with transaction-local deduplication.
Overflow aborts; no wrap/reset or timestamp-derived counters. Creation initializes before
its trigger is written. Upgrade initializes existing rows transactionally before readiness;
pre-upgrade outstanding credential capabilities must be invalidated rather than silently
assigned a new matching generation. New UUID entity identity cannot reuse a deleted row.
Restore/recreation changes incarnation during quiescence before any capability is served.

Subject generation v1 is the opaque base64url-without-padding encoding of these fixed bytes:
`u8(1) || incarnation16 || tenantUUID16 || userUUID16 || u64be(tenantEpoch) ||
u64be(userEpoch) || profileUUID16 || u64be(profileEpoch) || u64be(grantEpoch)`.
Reject noncanonical encodings, any decoded length other than97 bytes, nil incarnation/tenant/user IDs and zero/overflow tenant/user/grant epochs. The profile pair alone may be nil UUID plus profileEpoch0 to represent actual absent profile; either partial nil/zero pair is invalid. Entity UUID bytes are network order. This is an identity/version tuple, not a hash
of current field values; away-and-back edits cannot restore validity. The coordination
revision and broad authz revision are deliberately absent: unrelated-user edits do not
invalidate this user's link. Profile edits invalidate only holders of that profile; tenant
eligibility edits legitimately affect all its users. Raw platform grant existence is not
exposed by this tuple; Core's guarded observation provides the effective boolean.

All rows and coordination bumps commit atomically with source writes/outbox; rollback leaves
none. The user-create hook mints the canonical operation identity once but stages its trigger
until the complete source write plan is finalized. Immediately before the source commit,
under the still-held guards, capture the final generation tuple and insert the ID-only outbox
payload; finalize the response work reference from that same tuple. Do not stamp a hook-time
generation before later profile/grant effects in the same provision/batch transaction. A
post-finalization security mutation is forbidden; rollback emits no trigger/reference. This
is a Core coordinator finalization seam, not Core writing Identity work tables. Every footprint takes exclusive target metadata guards before rows, then the existing
global last-admin guard when the prospective effective-admin set may change. Multiple guards
are sorted; no read→write upgrade or late footprint acquisition. New writers must declare
footprints at preparation; reject/replan unknown footprints rather than bypass the fence.

| Current source boundary | Component changed | Required transactional coverage |
|---|---|---|
| Core `core-authz/src/users.rs` changes_principal; ordinary user pipeline | userEpoch for username/email/type/status/profile assignment (also recipient firstName/display-name semantic edits); initialize on create | API, batch, history revert, imports, trusted hook/package writes and provisioning use the same declared pipeline seam; equal normalized values do not bump |
| Core `core-authz/src/profiles.rs` system/object/field grants; cleanup on collection/field/profile deletes | profileEpoch for each affected profile; retain tombstone on deletion | Include GRANT_CLEANUP cascades, bulk grants, package installs/upgrades and revert; deletions must collect affected profile IDs before locking |
| Core permission catalog/security semantics package changes | tenantEpoch when grant meaning/eligibility changes globally | Include permission removal/platformOnly changes; ordinary labels/descriptions do not bump; do not substitute every metadata edit |
| Core `core-authz/src/grant.rs` grant/revoke and bootstrap initial grant | grantEpoch for each grantee | Same transaction as grant/revocation/outbox; keep historical epoch after revoke/regrant. Replace present grantee TenantTx→PlatformTx nesting with prepared single-connection path |
| Core `core-tenancy/src/resources.rs`, lifecycle.rs and provision.rs tenant state/issuer writes | tenantEpoch for status/routability/issuer binding; initialize tenant/user/profile rows for provision | Same-transaction epochs and canonical trigger; offline bootstrap initializes counters but emits no runtime work |
| Core all preceding paths | coordination revision for target tenant, once/transaction | Includes nonpublished paths and privileged grant writes; no dependence on broker delivery timing |
| Identity claim mint/redeem; `password/change.rs`, `password/forced.rs`, credential initialization/bootstrap | separate credentialEpoch | Initialize1; bump on credential establishment/replacement/admin reset, including force-change-only reset; rehash/failure counters do not bump. All use user lock before rows; forced tickets/links/intents capture it |
| Identity `store/sql.rs` failure update | no credentialEpoch for attempt counters; atomic lock-transition notification | Return actual unlocked→locked transition in final SQL transaction and write its linkless intent there; do not enqueue on every failed attempt |

`tenantEpoch` does not replace P2/14 authz_revision. Config publication continues its existing
transactional revision/outbox rules; A additionally checks the authoritative revision. The
new guards must enclose those writers too, so revision comparison cannot race a permissions
commit. Direct SQL maintenance that cannot follow the matrix requires quiescence/invalidation
before readiness, not a hidden runtime bypass.

## Last-admin and narrowing obligations

Use the already specified immutable prospective write plan and one dedicated preparing
connection. Compute the final effective-admin predicate across all planned disable/revoke/
tenant-status effects under LAST_PLATFORM_ADMIN; count effective grants from that same
connection without calling Grants::effective/ensure_one_remains helpers that acquire pools.
Read-only inspection of other tenants under the global guard adds no tenant write footprint.
Every writer that changes effective membership takes that global guard, so the count is
stable without late tenant guards. Include all affected profile cleanup/cascade IDs in the
initial tenant footprint. Same-tenant cascade row identities may be resolved while its guard is held, before freezing the final plan/narrowing; they do not authorize another tenant. An unknown/expanded tenant footprint rolls back and replans before any locks.
No multi-tenant DML is smuggled through one narrowed TenantTx; one immutable target remains.

Source points requiring replacement are Core users.rs GrantHolders caller/target held() and
last_admin_stays (84–151 at baseline), grant.rs grant261–303/revoke310–325, and Identity's
claim.rs313–335 preflight. SDK's current TenantTx/PlatformTx have no safe narrowing operation.
The existing reviewed narrowing plan's poison, no-DDL, same TxId/locks, RLS and reset/savepoint
rules remain mandatory. This is a feasible planned capability reduction, not existing API.

## Canonical sealed intent v1

Closed purpose bytes:1 FIRST_PASSWORD,2 ADMIN_RESET,3 PASSWORD_CHANGED,4 ACCOUNT_LOCKED.
ADMIN_RESET delivery/redemption is enabled by approved Q1. Link is required for purposes1/2 and forbidden for3/4.
Template keys respectively are user.invite, user.password_reset, user.password_changed and
user.account_locked; source is exactly kn-identity.
Record linkage is `{type:"users",id:targetUserUUID}` for all four notices. Notify treats it
as opaque linkage and does not read users. Optional recipient firstName is omitted when
absent; no null template variable. The sealed request must pass current Notify admission.

Intent expiry follows purpose, independently of public work visibility and quarantine capacity.
FIRST_PASSWORD and ADMIN_RESET require the fixed captured link expiry. PASSWORD_CHANGED and
ACCOUNT_LOCKED are linkless facts about an actual committed transition and have no automatic
expiry (`expires_at` is null); neither work-retention, claim-link TTL, changedAt nor unlockAt
supplies an invented notice TTL. An account-lock notice does not require the historical lock
still to be active when a retry finally reaches Notify. Retry never rebuilds its captured
recipient, timestamp or bytes.

All four purposes still compare the captured credential epoch and complete current subject
identity before dispatch. A later actual credential mutation cancels older pending linkless
notices as well as credential-bearing intents in its same transaction, preserving known or
ambiguous prior acceptance evidence. Current tenant/user/email/generation changes and
supersession also cancel; dependency or decryption failure retains retryable evidence.
Confirmed acceptance and cancellation erase ciphertext through the existing durable boundary.
Queue capacity remains bounded with preserving backpressure; absence of notice expiry does
not permit eviction or a successful settlement before durable work/quarantine.

Required native proof covers a committed password/lock transition whose first private Notify
call is unavailable, later identical-byte acceptance with no notice expiry (including after
unlockAt), and a newer committed credential transition canceling an older pending notice
before HTTP. These tests complement the atomic once-per-transition writer tests; helper or
source checks do not establish deployed acceptance or completion of P2/17.

Key: HKDF-SHA256, IKM decoded32-byte master, salt UTF8 `kn-identity/delivery-intent/v1`,
info UTF8 `aes-256-gcm`, output32 bytes. Encrypt AES-256-GCM with fresh CSPRNG12-byte nonce;
tag16 bytes. A production nonce is never taken from these public fixtures or entity IDs.

AAD is the exact concatenation (no alignment/padding):

```
ASCII "KN-ID-INTENT" || 00
u8(1) || tenantUUID16 || intentUUID16
u8(linkPresent) || [linkUUID16 only when tag=1]
u8(purpose) || u32be(templateKey UTF8 byte length) || templateKey UTF8
u32be(source UTF8 byte length) || source UTF8
```

Only linkPresent0/1 is allowed; no nil-link stand-in. Length is bytes, not Unicode codepoints.
Strings must pass the existing closed Notify ASCII key/source grammar before sealing.
Malformed or unsupported versions/purposes/tags/lengths fail closed; parse consumes all input.

Plaintext is exactly one immutable UTF8 JSON request byte string with Notify's supported
fields: tenantId,to,templateKey,optional locale,variables,source,idempotencyKey,record. Omit
absent optional fields; do not add templateVersion. Serialize once and seal those bytes;
retry delivers those exact bytes, never deserialize/reconstruct with changing templates or
variables. Cross-language JSON canonicalization is unnecessary because decryption returns
the original bytes. Reject duplicate/unknown fields on creation; after decrypt validate
that tenant/key/source/record/idempotencyKey match immutable row identity and AAD/purpose.
The GCM tag protects recipient/variables/plaintext record even though they are not in AAD.

Envelope bytes are `u8(1)||nonce12||u32be(ciphertext length)||ciphertext||tag16`; length excludes
tag and no trailing bytes are accepted. Row identity, version and encoded AAD inputs are
immutable trusted storage; envelope/ciphertext never serialize through public APIs/logs.
Key errors retain evidence/retry state without plaintext fallback. Existing quiesce/drain
rotation remains required; no new keyring is assumed. Notify chooses version at first
acceptance and replays existing message ID for the identical source/key before rendering.

Public data-only [vectors](fixtures/17-intent-v1-vectors.json) specify link-bearing and
linkless AAD, HKDF output, ciphertext/tag and full envelope, including a UTF8 plaintext
value. Keys/nonces are synthetic public test values. These pin encoding/library integration;
they neither demonstrate nonce uniqueness nor replace tamper/race/runtime tests.

## Review recommendation and proof boundary

Independent Next-only security review recommends this concrete contract for product review:
the previous strict-admission, monotonic-subject and optional-link encoding design gaps now
have explicit proposed resolutions. No technical design blocker is deferred as an unspecified
implementer choice. The contract recommendation and separate product approval above do not establish runtime proof.
The Q1/Q2/Q3 selected behaviors are recorded above and must be reflected in schemas/tests. A separate implementer must preserve the
extractor/implementer boundary and return for independent implementation review.

Before product approval: review this wire/writer/encoding contract and public vectors,
confirm compatibility against exact Next sources and approved01/04/14 semantics, and review
the named F01–F18 plan. Before implementation PR merge: publish strict kn-protocol schemas,
compile-fail SDK capability tests and run production PostgreSQL F14/F15/pool1 races, current
permission/revoked-grant/ABA tests, AEAD vector/tamper tests and ordinary PAT/OIDC canonical
work controls. Before phase completion: actual Mailpit/redemption, fault/recovery and both
candidate topologies with retained secret-safe evidence. No unrun proof is reported passing.

### Independent review evidence for this contract revision

At the pinned SDK/Core/Identity/Notify sources, searches found master-key bootstrap parsing
but no existing HKDF/AES-GCM delivery-intent domain to collide with this salt/info. This is
exact-source compatibility evidence, not a promise about future unrelated key consumers.
The four data vectors were generated with Node's crypto library, with HKDF independently
composed via HMAC extract/expand, then independently checked using Python cryptography46.0.6:
all AAD, derived-key, ciphertext, tag and envelope bytes matched; all altered-AAD decryptions
failed authentication. Fixed public inputs exercise encoding only; production aws-lc-rs
integration, random nonces, key erasure and Secret/log boundaries still require F09 review.

Review specifically checked that A does not open/read Identity's work tables, raw principal
missing fields cannot create authority, metadata incarnation/coordination cannot become a
broad long-lived link stamp, grant revoke/regrant and profile away/back cannot restore a
capability, and linkless notifications cannot manufacture a link UUID. No further technical
design blocker was identified in this Next-only contract review. That conclusion does not
approve protocol implementation, narrowing runtime or any release; product choices are separately recorded above.

### Profileless target source clarification —2026-11-03

Current Core `crates/core-model/src/kernel.rs`263–265 defines users.profileId as an optional
LOOKUP; `0003_kernel_metadata.sql` stores nullable platform_user.profile_id. Valid ordinary
user creation must remain possible without a profile. The fixed97-byte tuple therefore uses
nil profile UUID and zero profileEpoch exclusively as the paired representation of actual
absence; all other UUIDs/epochs keep their nonnil/positive requirements. A nonnil profile with
zero epoch or nil profile with positive epoch is malformed. Assignment/removal changes
userEpoch, so absence→profile→absence never restores an older capability. This is a source-
derived encoding clarification, not a new product eligibility rule. Caller admission still
requires a current profile and usable bundle; strict required platform protection never
comes from profile absence. Core tests cover the positive absence and malformed partial pairs.

### Authoritative automatic creation receipt —2026-11-03

The current SDK PlatformEvent has eventId/type/tenant/correlation/user/timestamp/payload,
without an authenticated producer field. A subject, body origin, claimed producer or invented
header cannot establish issuance authority. Core must persist immutable operationId,
tenant/user, final creation generation, origin and verified initiating credential in a private
creation-receipt row in the same source transaction as user and ID-only outbox. Retain the
receipt alongside the user security tombstone, with no user-delete cascade, import/revert or
public mutation API. Verified assertion.amr (OIDC/PAT), not the separate websocket
Assertion.credential metadata, supplies authenticated runtime provenance before Actor loses it.

Before Identity recognizes automatic work, its authenticated internal client calls
`POST /internal/identity-security/creation-receipts` outside B with required closed v1
`{schemaVersion,requestId,tenantId,userId,operationId}`. Response is flat: the exact stored
event payload fields plus requestId, observedAt and expiresAt. Require an exact match of
operation/tenant/user/generation/origin/initiator against the event; unknown/mismatch/malformed
proof is quarantined, never treated as OIDC, suppression success or permission to issue.
Unavailable Core retains pending transport/retry without issuance. Core supplies a fresh DB
clock maximum30-second observation; Identity shortens it to its original command/decision
deadline. A subject-facts observation still supplies no automatic authority on its own.

This closes a concrete Next transport source gap without adding producer headers or anonymous
capabilities. Receipt validation does not replace B/current subject-generation and credential
epoch checks. Required implementation tests cover forged PAT→OIDC event relabeling, wrong
origin/operation/tenant/user/generation, absent receipt, SQL rollback, outbox deletion after
publish, immutable receipt refusal, expired observation and exact successful causal replay.

### Durable secret-free transport quarantine —2026-11-03

The existing F04/F08/F16 quarantine obligation requires durable private evidence before a
poison delivery can leave its source transport. It is not successful issuance, suppression,
canonical work, or a public work receipt. The Identity delivery owner specifies a dedicated
private JetStream KV bucket `KN_IDENTITY_DELIVERY_QUARANTINE`; this clarification does not
introduce a new product choice or couple evidence lifetime to work/link retention.

Only validated broker metadata supplies identity: the trusted stream must equal
`KN_IDENTITY_WORK`, its sequence must be positive, and its broker-published timestamp must
parse in the pinned timestamp domain. Never derive a key from the envelope, its claimed IDs,
subject, headers or payload. The deterministic key is
`q.{creation|delivery}.{brokerPublishedUnixNanosDecimal}.{streamSequenceDecimal}`.
The closed v1 value contains only:

- `schemaVersion: 1`;
- `category: CREATION | DELIVERY`;
- `streamSequence`: positive canonical decimal string;
- `publishedUnixNanos`: signed canonical decimal string from trusted broker metadata;
- `reason`: exactly `BAD_CREATION_ENVELOPE`, `BAD_DELIVERY_ENVELOPE`,
  `UNKNOWN_CREATION_RECEIPT` or `CREATION_BINDING_MISMATCH`;
- `recordedAt`: valid UTC-Z timestamp of the first durable observation.

CREATION permits `BAD_CREATION_ENVELOPE`, `UNKNOWN_CREATION_RECEIPT` and
`CREATION_BINDING_MISMATCH`; DELIVERY permits only `BAD_DELIVERY_ENVELOPE`. Sequence strings
are canonical positive u64 decimal. Broker nanos are representable broker DateTime nanos in
signed i128 range, encoded as `0` or `-?[1-9][0-9]*` (no plus, padding or negative zero).
No original body, subject, header, address, tenant/user/work/operation/event ID, credential,
link, ciphertext or parser/transport error text is stored or logged as quarantine evidence.
Malformed/missing broker identity cannot be replaced by untrusted envelope identity: refuse
settlement and retain retryable source transport.

Use create-only persistence (expected last subject sequence zero). On duplicate key, decode
the closed existing receipt and require identical category, trusted broker sequence/time and
reason; retain the first `recordedAt`. Conflicting, malformed or unavailable evidence is not a
successful duplicate. ACK or TERM is permitted only after a successful durable create or a
verified identical existing receipt. Full bucket, failed write/read, conflicting receipt or
unverifiable broker metadata means source NAK/retry with no ACK/TERM. Cancellation or a crash
before durable confirmation likewise cannot consume the source; a crash after persistence
but before ACK is resolved by the same deterministic create/verify path.

The backing stream is file-backed Limits retention with history/max-messages-per-subject one,
`DiscardNew`, zero max age, no per-message TTL or delete-marker TTL, and rollup disabled.
`identity.delivery.quarantine-max-bytes` is the platform-only capacity setting: default
16 MiB (16777216 bytes), inclusive range1–256 MiB (1048576–268435456 bytes), as defined by the
Protocol owner. Capacity exhaustion applies backpressure; it never evicts earlier evidence.
No automatic expiry, eviction, prune, reset, bucket delete/recreate or work-retention cleanup
is allowed. Migrate provisions compatible configuration; readiness checks it read-only.
Irreversibly unsafe existing broker configuration must fail closed for operator repair,
without deletion/recreation or silent evidence loss. No automatic draining/remediation API
is authorized by this clarification.

Required proof remains implementation/native evidence, not this document: real NATS tests
must fill the bucket, preserve the first evidence, and prove the source remains unacknowledged
and redeliverable until quarantine persistence succeeds. Also cover duplicate delivery,
conflicting/malformed existing receipts, unavailable broker, cancellation/crash before and
after durable create, category confusion, forged envelope identity, stream/sequence/time
validation, TTL/rollup/retention drift, read-only readiness, and absence of original secrets
in stored keys/values and diagnostics. Current source owner is Identity `delivery/quarantine.rs`
(implementation in progress); Protocol owns the capacity row. This appendix does not assert
worker wiring, all F01–F18 proof, deployed acceptance or Built status.
