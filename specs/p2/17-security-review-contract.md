# P2/17 security review contract and fault map

Draft technical recommendation, complementary to [the slice](17-invites-admin-reset.md).
No approval, implementation or passing runtime evidence is recorded here. Review this
contract before publishing protocol schemas or starting the separate implementation session.
Q1 (mailed reset), Q2 (ordinary default) and Q3 (first-admin auto-off) remain product decisions.

## Wire and persistence boundary

Publish shared IdentityWorkReference, UserInvitation, AdminPasswordReset,
UserDeliveryWork and IdentityInvitationRequested schemas in kn-protocol. Commands accept
only userId and optional tenantId; reject unknown attributes rather than accepting a future
recipient/origin/purpose override. Resource types, JSON:API media negotiation, error pointers,
no-store, 202 versus delivery status and caller-issuer targeting follow the main spec and
[the first-admin contract](17-first-admin-work.md). UUID possession never grants authority.

The trigger has schemaVersion=1, operationId, tenantId, userId, subjectGeneration, a closed
origin (RUNTIME_USER or RUNTIME_FIRST_ADMIN), and trusted initiating actor tenant/user IDs. It also carries a closed credentialKind
(OIDC, PAT or TRUSTED_PROVISIONER), populated only from Core's verified authenticated
credential or an explicitly authenticated provisioning producer. Actor IDs, absent amr,
request JSON and origin labels cannot establish credential provenance. Unknown/missing
provenance fails closed and is quarantined. PAT-origin ordinary user creation and runtime
provisioning remain ordinary authorized CRUD, but their canonical work terminates as
SUPPRESSED_INELIGIBLE with reason PAT_ORIGIN, with no link, intent or Notify request.
This prohibition precedes policy P and applies to either Q3 outcome. OIDC automatic creation
is the positive control; offline bootstrap creates no runtime work.
An actor may be absent only for a separately specified trusted provisioning producer; absence
never means platform authority. No email, name, token, policy boolean or serialized principal
is present. Unknown version/origin or malformed identity is quarantined with secret-free
reason and opaque event identity; do not acknowledge as a successful suppressed decision.
Canonical creation uniqueness is (tenant,user,creationGeneration,FIRST_PASSWORD), independent
of broker delivery ID. Validate both canonical identity and operationId on duplicate delivery;
a conflicting tuple is an integrity fault, not permission to overwrite an earlier decision.

UserDeliveryWork has independent decision and delivery fields. Decision is PENDING,
SUPPRESSED_AUTO_DISABLED, SUPPRESSED_INELIGIBLE, SUPERSEDED or INTENT_COMMITTED. Only the last
has an intentId. Delivery is absent until an intent exists, then PENDING, RETRYING, ACCEPTED,
CANCELED or EXPIRED. ACCEPTED requires the confirmed messageId; cancellation with ambiguous
acceptance preserves that ambiguity internally and never proves absence of mail. No raw
transport error is public. Revision increases on every committed projection change; accepted
identity/message IDs are immutable. Final retention and polling bounds must be catalogued
operator settings with reviewed defaults, not literals copied into service code.

## Policy admission and clock

Automatic invitation policy is admitted at P, after a durable trigger is recognized and
before final target decision B. Resolve through the ordinary authoritative settings reader
outside Identity's final transaction; capture tenant, resolved boolean, source scope,
resource identity/strong revision (or packaged-default identity/version), and bounded request
deadline. No missing/read-error fallback to true or false is allowed. Keep pending work and
retry on unavailable/malformed observations. Settings changes after P affect newly admitted
work; they do not retroactively revoke an admitted bounded decision. Once the deadline expires,
discard the observation and read again before B. Record the actual observation on the durable
decision. Tests must pause on both sides of P; setting GET before creation alone does not prove
what the consumer admitted. False-setting acceptance holds that exact override until the
matching canonical work commits its decision. A later true value never replays terminal work.

Caller permission admission A is separate from automatic policy P and target fence B.
Explicit commands require A and ignore the automatic switch. First-admin processing must
record the selected Q3 policy once approved; neither transport nor tests decide it implicitly.
The policy used for new-password validation is likewise target-bound and bounded across
hashing; tightening after admission follows the explicitly reviewed admission semantics.
Expiry at B and redemption uses a fresh database clock after locks, never transaction-start
now(). Missing clock/policy/protection observations fail closed.

## Concrete sealed intent recommendation

Use the existing Identity aws-lc-rs crypto stack (workspace Cargo.toml), not a new cipher
implementation. Recommend HKDF-SHA256 over the decoded 32-byte KELTA_ENCRYPTION_KEY with
fixed public salt `kn-identity/delivery-intent/v1` and info `aes-256-gcm`; output 32 bytes.
These are domain-separation constants, not tenant settings or additional secrets. Independent
crypto review must verify compatibility with other master-key uses before publication.

Use AES-256-GCM with a fresh CSPRNG 96-bit nonce for every seal, including reseals. Never derive
nonce from UUID or retry count. Persist version=1, nonce and authenticated ciphertext/tag in
server-only Secret types; no Serialize implementation or generic API field exposure. Reject
unknown versions, nonce/tag lengths and malformed ciphertext before delivery. Recommend
length-prefixed binary AAD in this exact order: format version, tenant UUID bytes, intent UUID
bytes, a presence tag followed by link UUID bytes only for link-bearing purposes, closed purpose, template key and source. Linkless password_changed/account_locked intents use the absent tag, never a fabricated UUID. Define UTF-8 lengths and enum
encodings in the reviewed protocol/internal format; JSON map iteration is not canonical AAD.
All AAD comes from immutable trusted row identity, never caller JSON. Swapping any bound field
must fail authentication. Decryption/unknown-key faults retain sealed evidence and retry state
without credential logging; no automatic mint/replacement or plaintext fallback.

Seal the complete immutable Notify22582bd request once: tenantId, to, templateKey,
optional locale, variables, source, idempotencyKey and optional record. Do not send a
caller-selected templateVersion: the current internal API rejects that field. Notify chooses
and persists the template version on first acceptance; an idempotency replay returns that
existing message before rendering again. Any recorded version is acceptance evidence,
not an additional producer request field. Use source kn-identity and intent UUID as the
idempotency key. Retry that identical logical request
outside SQL/user locks. Revalidation that changes any semantic field cancels the old capability;
it cannot mutate the request under an already-used idempotency key. Successful remote acceptance
is recorded locally before payload erasure; a crash between those operations recovers with the
same key/request. Key rotation retains the existing quiesce/drain requirement; no unsupported
keyring or silent destructive retry budget is implied.

## Required internal implementation fault map

These are named obligations for the implementer; no synthetic passing tests are supplied.
Use actual PostgreSQL, production hook paths and explicit barriers, plus faulting Notify/KV
adapters. Run pool1 all-in-one and split-pool variants where applicable.

| ID | Fault/barrier | Required observable invariant | Owner |
|---|---|---|---|
| F01 | Caller permission/grant revoked before A; after A | Before denies without lookup; after permits only the same bounded admitted action, new command denies | Core/Identity |
| F02 | User email/type/status/profile/grants edit before/after metadata guard | B sees current fenced generation or rolls back/replans outside transaction; away-and-back does not restore link validity | Core/Identity/SDK |
| F03 | Missing epoch/incarnation, overflow, restored backup | Fail closed; no intent; restore requires new incarnation and capability invalidation before readiness | Core/Identity |
| F04 | SQL failure after link, intent, decision or outbox insertion | All SQL effects roll back together; no usable link or eventual delivery for failed transaction | Identity |
| F05 | PAT ordinary user/provision creation, OIDC positive control; two automatic deliveries plus later explicit resend, reordered replay | PAT commits SUPPRESSED_INELIGIBLE/PAT_ORIGIN with no intent/Notify; OIDC commits accepted canonical intent; one canonical automatic decision; replay neither remints nor supersedes explicit link | Core/Identity |
| F06 | Provision rollback after user hook; Notify unavailable; duplicate provision response | Rollback has no event/work; outage permits committed provision/reference then recovery; lost response is not new POST idempotency | Core/Identity |
| F07 | Offline bootstrap initial/rerun, with file/password modes | No runtime trigger/work/mail; existing credential/file behavior remains idempotent and secrets remain private | CLI/Core |
| F08 | Read policy failure, stale policy cache, change before/after P, deadline expiry | Pending on unavailable; recorded exact admitted source/revision; expired admission rereads; terminal suppression never replays | Core settings/Identity |
| F09 | Nonce/ciphertext/tag/AAD tamper and cross-tenant/link/purpose/template swap | No Notify call or fallback mint; retained secret-safe fault evidence, no plaintext/ciphertext in artifacts | Identity |
| F10 | Concurrent workers, lost Notify response, crash after acceptance/local confirmation | Stable identical request/key, one logical Notify message ID, eventual confirmation/erasure; duplicate physical SMTP allowed | Identity/Notify |
| F11 | Eligibility revoked after pre-send check, during remote send, before redeem | Queued obsolete mail may arrive; redemption always refuses canceled/superseded capability | Core/Identity |
| F12 | Lock wait crosses link expiry; reset races forced ticket/password change | Fresh expiry/credential epoch wins under lock; no stale ticket overwrites winning password | Identity |
| F13 | KV purge failure or SQL rollback after successful purge | Never claim distributed atomicity; safe possible logout is recorded, old SQL credential remains on rollback | Identity |
| F14 | Narrowing cancellation/reset/savepoint/pool reuse, privileged prepared statement | Poison/rollback on incomplete reset; RLS/no-DDL/TxId/lock retention proven; next borrower clean | SDK/Core |
| F15 | Two-of-two last-admin removal and mixed disable/revoke; discovered late footprint | Exact prospective effective-admin set protected; late footprint rolls back/replans without new late guard | Core |
| F16 | Paused relay/consumer, unrelated marker, duplicate/gapped messages | No fabricated terminal progress; only exact canonical decision satisfies fixed bounded poll | Core/Identity |
| F17 | Work GET foreign/unknown ID, protected target, stale auth, malformed targeting | Authorization before disclosure, no scope fallback, no mutation/mint on GET, unavailable facts fail closed | Identity/Core |
| F18 | Setup project issues/rotates credentials; malformed/oversized capture; slow response | Shared captured fixture registers issuance before evidence release; incomplete marker blocks artifacts | Dev gate/UI |

## Review readiness boundary

The 27 draft black-box cases remain later-phase cases, outside the implemented milestone.
This matrix makes missing internal/provisioning/current-permission coverage explicit; it does
not turn obligations into executed evidence. Shared UI auth.setup already imports `test` from
support/ui, whose automatic capture registers issuance and refresh cookies; preserve this
boundary with the gate canary. Before product/spec approval, complete the reviewed protocol and internal contracts,
independent security review and named barrier/fault plan, then obtain Craig's Q1/Q2/Q3
choices. F14/F15 require new runtime mechanisms: their actual PostgreSQL/production-hook
execution belongs to the separate implementation's pre-merge and phase-gate validation,
not a circular prerequisite that the unimplemented design already run. The same distinction
applies to other new fault adapters. Proposed tests and compilation are not runtime proof. Do not mark the spec approved, implement runtime or merge the draft from this annex.

## Consolidated product decision packet

| Decision | Recommended choice and user outcome | Alternative and consequence |
|---|---|---|
| Q1 reset mail | Purpose-bound single-use ADMIN_RESET link plus immediate force-change/session revocation. A user who forgot the old password can finish the administrator-assisted reset; no anonymous recovery is added. | Guidance-only mail and existing forced-change login. Users who forgot their password still need another explicitly specified assisted credential path. |
| Q2 ordinary auto-invite default | Seed true as a runtime tenant boolean. Eligible ordinary runtime user creation sends first access; tenant administrators can turn it off; explicit invitation remains available. | Seed false. Each tenant must enable automatic first access or explicitly invite users. Neither choice changes eligibility, failure handling or deduplication. |
| Q3 first-admin with ordinary auto-invite false | Runtime first-admin first access is independent of the ordinary switch, because provisioning deliberately supplies a real administrator email and needs a usable first entry. Record the explicit first-admin policy/origin and one canonical work identity. | Apply ordinary false to first-admin too. Commit SUPPRESSED_AUTO_DISABLED with exact policy revision; a platform operator later explicitly invites. Provision201 still commits and returns the same canonical work reference. |

These three choices are independent. Q1 alters purpose/redemption policy; Q2 selects a seeded
setting default; Q3 selects one trusted origin's policy. Approval of scope or clean CI approves
none of them. Both Q3 outcomes preserve offline claim-file/password bootstrap and permanent
platform-admin grants. Ask Craig this single packet after independent security/spec review;
record each answer explicitly before implementation and remove the unselected branch from
acceptance expectations only then.

## Exact-source review closure and remaining technical gates

Next-only review baseline: SDK486678f, Cored2ebd74, Identityc322372, Notify22582bd.
The PAT provenance, Notify request/version boundary and review-versus-runtime proof
boundary above close concrete review findings. The public PAT-create regression and OIDC
control poll the exact creation work reference; neither infers success from elapsed silence.
Remaining technical contracts must be closed before runtime implementation begins:

- Define a strict versioned caller-admission observation bound to action, target, epoch and
  deadline using current usable compiled permissions. Existing Core get_principal reads the
  grant separately from the tenant principal; Identity's defaulted platformAdmin/permissions
  DTO is not this proof. Missing fields must fail closed, never deserialize as false/empty.
- Specify persistent monotonic subject generation components and their transactional writers
  for email/type/status, profile assignment/permission changes and platform grant changes,
  including away-and-back edits. The tenant coordination epoch alone invalidates unrelated
  users and a value fingerprint permits ABA; neither is the long-lived link generation.
- Publish the exact closed purpose and canonical binary envelope encodings, including the
  tagged absent link for password-change/lock notices; retain the independent crypto review.

These are technical design gates, not additional product choices. SDK F14 and Core F15
execution must use the actual narrowed transaction and current GrantHolders hook paths,
including single-connection pools, after implementation. No runtime pass is claimed here.
