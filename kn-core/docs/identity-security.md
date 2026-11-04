# Invitation source security (P2/17)

The approved kn-dev17 contract separates bounded caller admission, authoritative automatic
creation proof, policy observation and final target commit. None is a bearer credential.
Creation-receipt protocol is kn-protocol bd7e51b; catalog71 is d64878b and the
automatic-invite MANAGE_USERS setting correction is64042dd. SDK preparation is merged0cbcce17. Runtime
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
administrator. No callback from Core writes Identity tables or depends on Notify availability.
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

The minimum usable-administrator predicate includes a live profile granting API_ACCESS, not
just a retained grant plus active user/tenant. User/profile assignment, profile permission,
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
