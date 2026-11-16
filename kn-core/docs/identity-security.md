# Invitation source security (P2/17)

The approved kn-dev17 contract separates bounded caller admission, authoritative automatic
creation proof, policy observation and final target commit. None is a bearer credential.
Creation-receipt protocol is kn-protocol bd7e51b; catalog71 is d64878b and the
automatic-invite MANAGE_USERS setting correction is64042dd. SDK source is mergedb4be2b69 (preparation41, RO-RC observations42 and bounded test fixtures43). Runtime
slice acceptance and the complete phase gate remain required; this is not a release claim.

Core's internal-only POST endpoints under `/internal/identity-security` require the existing
internal service credential before parsing, closed version1 requests and `Cache-Control:
no-store`. `admissions` reads active caller/current profile permissions from a usable complete
bundle, compares its stamp to authoritative SQL revision under metadata guards, and reads
effective platform membership on that same labelled connection. `subjects` supplies required
current target protection and the semantic generation without sending email/name. Policy
endpoints select values and exact persisted/default provenance in one SQL statement, including
password tier precedence. Fresh database clocks bound observations to30 seconds; consuming
Identity shortens that bound to its original request deadline.

`creation-receipts` validates an immutable operation/tenant/user row committed alongside the
source user and outbox. Identity must compare its generation/origin/verified initiator to the
event before recognizing automatic work. Claimed event producer headers/bodies are not proof.
Core preserves signed assertion.amr before Actor conversion: PAT remains PAT even for an
administrator. A service principal's `service` (spec p4/02 C18) binds every rule a PAT does:
each check reads `amr != Oidc`, and a service caller starts no invitation. No callback from Core
writes Identity tables or depends on Notify availability.
Ordinary user201 exposes `data.meta.identityWork`; runtime provision201 adds document
`meta.adminIdentityWork` alongside adminUserId. Offline Provisioner/CLI emits no runtime work.

Private semantic rows preserve tenant incarnation/eligibility, user identity, profile grants
and grantee history independently of broad coordination revision. Rollback changes no epoch;
away-and-back edits cannot restore a prior capability. Fixed97-byte subject generations use
a paired nil profile/zero profile epoch only for actual optional-profile absence. No profile
absence can supply current caller authority or default platform protection.

All source security mutations acquire the reserved SDK exclusive metadata guard before row
locks. SQL triggers atomically maintain counters and reject unguarded writers without acquiring
late locks. Effective-admin-changing writes additionally require the preheld existing global
last-admin guard. A PostgreSQL superuser, already able to disable triggers/RLS, is reserved for
quiescent migration/operator/test setup; runtime application and platform roles are nonsuper.
Counters/receipts are private security state, not importable/history-revert configuration.
Creation receipts are immutable and retained without user-delete cascade.

Normal user writes use Core's private completed single-user preparation: current actor facts,
complete target footprint and prospective effective-admin count are read on one preparing
connection before narrowing. Hooks receive only request-bound immutable evidence, same TxId
and normal tenant RLS; no late grant pool acquisition or actor promotion. Unknown nested user
footprints fail. Tenant-status writes and labelled grant writes obey the same metadata→global→
row order. Definition/package paths take early metadata guards while retaining ordinary DDL
ordering; narrowed security user/tenant writes cannot perform DDL.

Required validation includes real PostgreSQL RLS/pool1/rollback/ABA/current-permission tests,
production hook/last-admin races and schema/protocol checks. Cross-service capability creation,
actual delivery/redemption, fault recovery and both deployed candidate topologies belong to
Identity/Notify/Dev integration and remain separate evidence from a passing Core unit suite.

The minimum usable-administrator predicate includes a live profile granting a currently
grantable API_ACCESS, not just a retained grant plus active user/tenant.14 rejects a complete
tenant bundle if any retained system grant names an unknown/platform-only permission or
MANAGE_TENANTS; prospective counts exclude that invalid tenant input too. A package cannot
strand the last administrator by making another retained grant ungrantable while leaving its
API_ACCESS row intact. User/profile assignment, profile permission,
profile deletion, grant and tenant/user lifecycle writers serialize metadata→global→rows.
Private preparation captures the current tenant's grantees and other tenants' usable count;
a final same-TenantTx check evaluates the complete prospective local profile/user state.
Permission/profile loss that would strand the last administrator rolls back all state,
epochs and outbox. Labelled package installation likewise protects a previously nonempty
usable set while preserving initial offline bootstrap from an empty set. No Identity
credential read or request-time authorization compilation is involved.

Malformed work IDs use the VIEW_DELIVERY_WORK / DELIVERY_WORK_COLLECTION coarse admission
variant: no actual work lookup or read capability may follow it; Identity may produce only
authorized404. Valid work IDs retain exact DELIVERY_WORK UUID binding.

Local validation also exercises production quota and user-default callbacks with a single
shared pool slot. Those callbacks read their tenant settings layer on the already-held
transaction; an empty or invalidated settings cache cannot create a nested pool acquisition
under the security guard. This preserves normal setting precedence and sees uncommitted
provisioning settings in that transaction.

## Core's F01–F18 proof boundary

The subject RPC is facts-only for any existing user, including inactive/non-INTERNAL users
and inactive tenants. Its required conservative unrevoked-grant fact is not issuance authority.
Identity B rechecks tenant/user eligibility on its guarded connection; automatic suppression
and obsolete-intent cleanup must not be blocked by an early subject-RPC eligibility rejection.
Missing/malformed semantic state returns503 without manufacturing a counter. Causal receipt
reads require canonical97-byte target-bound generations and nonnil verified initiator IDs;
malformed stored provenance returns503, never an authoritative200.

| Contract | Core evidence / remaining owner |
|---|---|
| F01 | Warm A refuses current profile loss and an exact SQL-head mismatch while real outbox relay rows delay API_ACCESS revocation delivery. Identity still proves the bounded same-action lease after A. |
| F02/F03 | Actual RPC waits behind the writer guard, then sees its committed RC generation; SQL rollback/ABA, overflow rollback, missing state503, profileless pair and explicit incarnation rotation are tested. Silent out-of-band restore cannot be detected from the restored DB alone: the quiescent restore/readiness hold and rotation procedure remains an operational prerequisite shared with20. |
| F05/F06 | Public signed PAT and OIDC ordinary-user AND first-admin creation retain exact verified provenance in immutable receipts; final generation and mismatch404 are tested. Identity owns suppression, canonical decisions, replay/outage and Notify proofs. |
| F07 | Offline Provisioner does not call runtime trigger finalization; Identity bootstrap/file/password mode tests must prove no runtime work/mail across initial/rerun paths. |
| F08 | Core policy RPC tests use current persisted source IDs/strong ETags and prove ordinary false versus independent first-admin true. Identity owns paused-before-P, expiry/reread and terminal suppression proofs. |
| F14 | Merged SDK preparation tests plus actual production pool1 exercise role/RLS/TxId/lock/deadline mechanics. Read-only observation mode requires the separately tested SDK API; it is not20 RR or29 UI preparation. |
| F15 | Actual production two-of-two status/profile/API_ACCESS races and a forced simultaneous disable/grant-revoke leave one semantically usable administrator. A genuine identified/prepared gate rejects a late user footprint and rolls back prior source/counter effects. |
| F16/F17 | Durable source receipt survives relay deletion; strict exact/coarse work admission and current caller checks are covered. Identity/Dev still own exact canonical-work polling, GET disclosure and broker replay/gap proofs. |
| F04/F09–F13/F18 | Identity/Notify/SDK/Dev own link/intent/outbox atomicity, crypto/send/redeem/session faults and captured-secret evidence boundaries. No Core unit result claims these passed. |

A passing Core CI is necessary but does not mark17 Built or the phase gate complete. Native
and deployed cross-service evidence, independent implementation review and the coherent
consumer source cohort remain required.


Current automatic producers attest only unprotected creation. Ordinary creation combines a
pipeline-minted, nonserializable CreationIdentity with Core's private pre-narrow grantee
snapshot under the same exclusive metadata guard, exact physical TxId and tenant. The normal
narrowed role cannot add a platform grant; other writers remain fenced. Provisioning reads the
exact final target protection on its already-guarded privileged connection after all effects.
Both refuse missing/protected/mismatched source proof before finalizing the receipt/event.
They do not require grant_epoch1, infer initiating platform authority from OIDC/actor IDs, or
repeat A during delayed automatic work. Later grants change subjectGeneration and supersede
old automatic work. A future protected-target producer needs separately reviewed immutable
causal authority proof. No security mutation may follow final source generation/protection
checks and precede receipt/outbox commit.

The current internal A/subject/policy/creation-receipt and platform-caller observations use
SDK begin_platform_read, establishing READ COMMITTED READ ONLY before setup queries on the
existing pool. This is not the proposed20 RO-RR snapshot or29 UI-input preparation.

The same guarded target projection also supplies typed current user and tenant
`status_changed_at` timestamps. Identity's final credential transaction must recheck these
facts rather than relying only on the authentication-time lifecycle observation. Missing,
nonfinite or unrepresentable stored timestamps refuse the projection; no epoch fallback is
allowed. These stored timestamps use PostgreSQL transaction-start `now()` in the existing
lifecycle trigger. They are not commit ordering or an ABA generation proof: operations that
must reject changes across password hashing retain/recompare the semantic generation as well.
No lifecycle timestamps are added to the subject-facts RPC or public record attributes.
