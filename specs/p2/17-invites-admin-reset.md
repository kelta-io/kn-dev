# P2.17 — Invitations and administrator password reset

**Craig approved Q1/Q2/Q3 on 2026-11-03:** single-use ADMIN_RESET mail with immediate force-change/session revocation; ordinary auto-invite default true; runtime first-admin invitation independent of the ordinary switch. PAT-origin automatic credential issuance remains prohibited. Built; the slice's §6 records the evidence and the phase gate is pending.

> **Status:** Built. Identity [#38](https://github.com/kelta-io/kn-identity/pull/38) and [#52](https://github.com/kelta-io/kn-identity/pull/52), Core [#97](https://github.com/kelta-io/kn-core/pull/97) and [#126](https://github.com/kelta-io/kn-core/pull/126), and Shell [#39](https://github.com/kelta-io/kn-shell/pull/39) are merged. The acceptance cases passed on local all-in-one and split stacks with a real Mailpit, 2026-11-06. §6 lists the fault rows still open. No gate run is claimed.
> **Repos:** kn-core, kn-identity, kn-notify, kn-protocol, kn-shell, kn-dev.
> **Extractor session:** root orchestration, 2026-11-03. This session read the Java reference and must not implement this slice's Rust.
> **Implementer session:** required, distinct from extractor.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`; historical reference acceptance at `2c8c3436c7ffe3aae68c976b26f1679e15080484`.

## 1. Scope

Inventory row: `core.identity-data.invites-resets`. Its `status: complete` describes the reference, per inventory/README.md; it is not evidence that Next implements this slice.

An authorized administrator invites or reinvites an eligible user, requests a password reset that ends that user's sessions, and hands a newly provisioned tenant's first administrator their first access. Password changes and committed account-lock transitions send the approved system notifications through Notify. Keep the existing offline/bootstrap claim-file flow. Public forgot-password and portal sign-in remain Phase 5; do not add anonymous recovery endpoints here. (Public forgot password is [spec p5/03](../p5/03-password-recovery.md).)

Dependencies: approved 07 notification templates/idempotent internal delivery; identity claim links and forced-change/revocation (p1/09a, p1/09b); runtime authorization14; tenant provisioning and users. A merged Notify library without a running, wired service is not sufficient deployed evidence.

## 2. Behavior to keep

| # | Rule | Reference / Next seam |
|---|---|---|
| R1 | A tenant manager needs current `MANAGE_USERS` for the target tenant. Cross-tenant actions and actions on effective platform-admin grant holders require an effective platform admin. Missing caller is 401; denied permission is 403 before target disclosure; unknown target is 404 after authorization. Unavailable current authorization fails closed. Both commands carry the existing `credential-issuance` route tag: a PAT is403 even when its owner holds MANAGE_USERS (approved01 C2); a signed-in OIDC session is required. | AdminInviteController; PasswordResetAdminController; Next claim::decide and p2/14. |
| R2 | Invitations target ACTIVE INTERNAL users with a usable normalized email and no password credential. SERVICE, inactive and PORTAL users are ineligible. A cross-tenant UUID never selects a row in the caller's tenant or changes tenant context globally. | UserInviteService; Next p1/09a claim eligibility; portal sign-in deferred. `PORTAL` targets get a `PORTAL_INVITE` sign-in link from spec p5/10 (Portal invites); `INTERNAL` targets are unchanged. |
| R3 | Each successful explicit invite/resend creates one new first-password link and supersedes the previous open link atomically. The response reports delivery intent, never the token or URL. Old links cannot redeem after resend. | UserInviteService#inviteUser; Next claim::mint and unique open-link constraint. |
| R4 | The action URL uses the configured target tenant issuer, existing `/claim#<token>` fragment flow, and configured claim TTL. Request Host/forwarded-host/body cannot choose the destination origin, recipient or issuer. | Reference UserInviteService; Next claim::url and p1/09a. |
| R5 | An admin reset requires an ACTIVE INTERNAL target with an existing credential, atomically marks it force-change and revokes the user's sessions/refresh grants with reason `admin-reset`. The old password can only reach the existing forced-change flow. No ordinary application session is issued until a policy-compliant new password is committed. | PasswordResetAdminController#resetPassword; p1/09b forced-change. |
| R6 | Approved reset mail additionally carries a purpose-bound, single-use reset link, usable despite the existing credential. Redeeming either that link or the forced-change flow invalidates all outstanding reset links for the user and commits the new credential/revocations atomically. An invitation token cannot act as a reset token. | Roadmap17 mailed claim job; proposed deliberate change C2, Q1 approved2026-11-03. |
| R7 | User creation automatically invites eligible users when the tenant's runtime `identity.auto-invite-on-create` boolean setting is true (approved default true); false suppresses only automatic invitation. An explicit authorized resend still works. Read/config failure does not silently default to sending. | UserInviteService#isAutoInviteEnabled and ScimUserService create hook; settings p1/04. |
| R8 | Independently of the ordinary auto-invite switch, a runtime-provisioned tenant's first admin gets one eligible first-access invitation after the tenant/user commit, without an in-request cross-service call or dependence on Notify availability. Bootstrap reruns do not resend or replace existing credentials. Explicit offline password/claim-file bootstrap remains available. | TenantAdminInviteService; Next Provisioner and bootstrap first_access. |
| R9 | `user.invite` and `user.password_reset` include optional firstName, secret actionUrl and expiresAt. Password changes send `user.password_changed(firstName?,changedAt)` once logically per committed change (one intent/Notify acceptance); a committed lock transition sends `user.account_locked(firstName?,unlockAt)` once, not on each later refused attempt. | Reference PasswordResetService/PasswordPolicyService; approved07 system-template keys. |
| R10 | Credential/link state, a durable delivery intent and its ID-only outbox notification commit together in a target TenantTx under the existing per-user lock. Rollback creates neither usable link nor eventual mail. Normal tenant work never uses a PlatformTx or sentinel elevation. | Next identity/user locks; shared agent rules4/8. |
| R11 | Intent payloads containing the link are AEAD sealed at rest; only hashes persist in the claim/reset credential table. Outbox/NATS/logs/traces/audit/HTTP responses contain no token, URL, ciphertext dump or secret variables. AAD binds tenant, intent, link, purpose, template/source and format version. | Next Secret<T>, hash-only claims, existing KELTA_ENCRYPTION_KEY; recommended C3. |
| R12 | The delivery worker rechecks current tenant/user/email/link eligibility, supersession and expiry before sending. It retains the sealed full Notify request, uses `source: kn-identity` and passes a stable intent UUID as Notify's tenant+source idempotency key. On ambiguous acceptance timeout it retries that identical request/key rather than regenerating its variables or recipient; a changed eligibility snapshot cancels the old link/intent instead. Notify07 SMTP remains at least once: a delivery crash may produce duplicate physical mail for that one logical acceptance. Do not promise exactly-once SMTP or reject safe duplicate mail solely by message count. A crash before/after acceptance retries safely; confirmed acceptance clears sealed payload. Cancellation/expiry clears sealed payload; unavailable dependencies and decryption failures retain retryable evidence without leaking secrets. | Notify07 idempotent internal send; transactional outbox. |
| R13 | Changing email/status/type, deleting the user, acquiring a platform-admin grant requiring a stronger minter, password change or resending invalidates inappropriate pending links and cancels their unsent intents. Already queued mail may arrive, but its obsolete link cannot redeem. | Next claim-link user/grant revocations; realistic asynchronous mail boundary. |
| R14 | Concurrent invites/resets/redemptions serialize on the user lock and cannot leave two usable same-purpose links, resurrect an old password, issue stale authorized sessions or send a transaction that rolled back. Expiry and eligibility are checked again at redemption, not only at mint. | Next claim::mint/redeem invariants and reference reset job. |
| R15 | Setup user actions expose Invite/Resend and Reset password according to current permissions, confirm the reset's session-ending effect, and show queued/unavailable outcomes without displaying a secret URL. UI visibility never replaces backend enforcement. | Reference admin-user actions; p2/09a shared setup components. |
| R16 | Both topologies deliver only to the disposable Mailpit sink during acceptance. Tests inspect actual messages, follow their real links, assert password policy and session revocation, and scan retained evidence for secrets. An HTTP202 or mocked Notify call alone is not slice completion. | Historical admin-users/password-policy acceptance; user full-gate requirement. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Preserve the existing Next ACTIVE INTERNAL/no-credential invitation model and issuer fragment link; do not copy the reference reset-column plaintext token or request routes. | yes | Hash-only credentials, independent Next contracts, no secret in ordinary URL query logs. |
| C2 | Recommend a distinct admin-reset link purpose while retaining immediate force-change and session revocation. | yes | Provides the mailed reset job without weakening first-password invitation eligibility. Q1 approved2026-11-03. |
| C3 | Keep a sealed delivery intent, ID-only outbox and stable Notify idempotency key; do not place a plaintext actionUrl in an event or rely on fire-and-forget mail. | operational | Reliable delivery after commit without credential leakage. |
| C4 | Use a runtime boolean setting for auto-invite; config/read errors retain work and fail closed rather than the reference catch-all default true. | yes | Config changes broadcast, predictable tenant control and no accidental mail on read failures. |
| C5 | Do not revoke a Next permanent platform-admin grant merely because a first-admin email was claimed. Reference temporary bootstrap tokens have no proven equivalent in Next. | yes | Preserve break-glass access; any future temporary credential must have explicit ownership/revocation semantics. |
| C6 | The seeded users detail page offers invite, reset and API tokens; the manual "Create sign-in link" record action of p1/11 C19 leaves it. `POST I/claim-links` stays as the API for an operator who hands a link over. | yes | Mail replaces the hand-over, one page action per job, and no link is shown in a browser that does not need it. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Public forgot-password/anonymous email lookup | Phase 5 feature, not removed | inventory identity.forgot-password; p2 roadmap. |
| Reference reset-token cleartext columns and tenant-context rebinding | Replaced by typed target transactions/hash-only tokens | Next TenantTx and existing claim model. |
| Legacy controller URL compatibility | Next contracts define the new interface | ROADMAP guiding rule1. |

## 5. Resolved product decisions — Craig,2026-11-03

Q1 approved: purpose-bound single-use ADMIN_RESET link, immediate force-change and session/
refresh revocation. Guidance-only mail is not the selected behavior.
Q2 approved: ordinary eligible runtime auto-invite setting defaults true; a tenant false
value suppresses ordinary automatic invitation while explicit commands still work.
Q3 approved: eligible runtime first-admin invitation is independent of that ordinary switch.
Canonical work/provenance/deduplication still apply; PAT-origin work is suppressed without
credential issuance, and offline bootstrap remains excluded. No implementation is Built.

Technical recommendations (independent security review required): derive a purpose-separated AEAD key from the existing 32-byte KELTA_ENCRYPTION_KEY using the existing crypto stack; do not add a redundant bootstrap secret or invent a hand-rolled cipher. Retain the immutable packaged secret-variable floor from07. A single-master key rotation must first quiesce producers and drain/cancel sealed intents while the old key remains available; never silently discard undecryptable intents. General vault/keyring rotation belongs to its own reviewed slice.

## 6. Test map

**Local evidence, 2026-11-06.** Images built from the exact pins of `kn/Cargo.toml` and Shell main `547ae211`, real Mailpit, `KN_PHASE=2 KN_SLICES=p2/17`. Local runs are evidence, never a gate pass.

| Run | Identity | UI `@p2-17` | Secret scan |
|---|---|---|---|
| Split | whole suite: 146 passed, 2 skipped | 6 passed | clean |
| All-in-one | `@p2-17` plus the notices: 25 passed | 6 passed | clean |

The all-in-one whole-suite runs had failures, none in a `@p2-17` case. Back-to-back posts met p2/11's seeded `address-in-flight` of 4, so `Browser.postForm` now waits `Retry-After`. Two forced-change cases failed only on a second run against one stack, since their fixture password is single use. `a tenant that leaves ACTIVE loses every grant` once saw 503 from `/api/me` on a new tenant while the edge waited for its policy generation; it passed alone and on split.

**Fault map** ([contract](17-security-review-contract.md)). Tests are kn-identity `it/delivery/faults.rs` unless named.

| Row | Proof | Open |
|---|---|---|
| F01 | `a_caller_revoked_after_admission_finishes_that_command_and_no_other` | — |
| F02 | `a_target_edit_after_the_observation_replans_to_the_current_recipient` | — |
| F03 | `a_new_incarnation_invalidates_an_outstanding_link` | The readiness gate on a restore: needs a restored-backup harness. |
| F04 | `a_sql_fault_after_any_command_insert_rolls_the_whole_command_back` | — |
| F05 | Native creation-receipt cases | Concurrent and broker-delivered replay: needs a broker-driven worker harness. |
| F06 | kn-core `a_failed_provision_leaves_no_trigger_or_receipt` | — |
| F07 | kn-identity-admin `bootstrap_starts_no_runtime_delivery` | — |
| F08 | Pending on an unavailable policy read | Stale cache, a pause around P, and an expired admission reread: no pause seam around P yet. |
| F09 | `a_tampered_stored_envelope_never_reaches_notify` | — |
| F10 | `concurrent_workers_send_one_identical_request` | True process death with a real Notify: needs a kill harness. |
| F11 | `a_superseded_or_revoked_link_never_redeems` | — |
| F12 | `a_link_expiring_during_the_lock_wait_is_refused_on_the_fresh_clock`, `a_paused_forced_ticket_loses_to_the_reset_link`, `a_paused_reset_link_loses_to_the_forced_change` | — |
| F13 | `a_reset_whose_session_purge_fails_leaves_the_old_credential` | — |
| F14, F15, F18 | Native SDK and Core cases, acceptance capture | — |
| F16 | `only_the_exact_creation_decision_satisfies_a_work_poll` | Broker-level duplicates and gaps through the real worker. |
| F17 | `work_reads_refuse_protected_and_unavailable_targets_and_never_change_scope`, kn-core `work_admission_binds_the_exact_id_and_refuses_foreign_tenants` | A plain member's work read refused by Core's 403 is not confirmed at Identity. |

Quarantine paths still open: a malformed existing receipt, broker unavailable, a crash around create, a forged envelope identity, rollup and retention drift, and `UNKNOWN_CREATION_RECEIPT` and `CREATION_BINDING_MISMATCH` through the worker.

**Accepted risk.** `audit::outcome::at_floor` answers 503 when the audit write outlasts the failure floor, so a slow refusal can read "temporarily unavailable" once. It is a refusal either way, and a retry gets the exact answer.

The rest of this section is the extractor's map of the black-box cases.

Initial command-boundary cases are in `acceptance/identity/tests/invitation-commands.spec.ts`: both proposed commands reject anonymous callers before target lookup and return 404 for authorized missing targets without exposing a link (R1). These four cases typecheck and are discoverable with the p2/17 tag; they have not run against a deployed implementation. Two proposed Mailpit cases in `invitation-delivery.spec.ts` cover automatic first access, actual issuer-bound emailed fragments, single use/sign-in and resend supersession (R2–R4,R7,R9,R16,C1). The pure Node Mailpit reader avoids recording credential-bearing mail bodies in Playwright network traces and never includes links in assertion messages. A seventh case in `admin-reset-delivery.spec.ts` specifies the recommended mailed reset: both existing sessions and refresh grants end, the old password reaches only forced change, the mailed link sets a new password once, and the stale forced-change ticket cannot overwrite it (R5,R6,R14,C2). Two more delivery cases require automatic-invite off to suppress create mail while explicit invitation still succeeds, and prove an actual emailed token cannot redeem under another tenant issuer (R1,R7,R13,C4). Three additional cases in `invitation-permissions.spec.ts` enforce both cross-tenant command boundaries and verify an actual signed-in member without MANAGE_USERS cannot invite or reset even their own account (R1). A PAT case first proves ordinary API access and actual MANAGE_USERS authority, then refuses both credential-issuance commands before target lookup, preserving approved01 (R1). Six additional cases in `invitation-eligibility.spec.ts` cover both commands against inactive/PORTAL targets, reset without a credential and invitation with an existing credential (R2,R5). They create actual API users; PORTAL type is set at creation because userType is immutable. SERVICE cannot be created through the ordinary API under p1/06, so its internal eligibility refusal needs a trusted internal unit/integration case rather than a database fixture bypass. A twentieth case races two independent redemption requests for the same real emailed credential, requires one success/one consumed-token refusal and signs in from a fresh jar with the winning password (R14); a loser cannot overwrite or reopen it. A twenty-first case grants a fresh owned target platform-admin protection and refuses both credential commands from a verified nonplatform tenant manager before missing-credential handling, then revokes the owned grant (R1,R13). These twenty-one cases typecheck and are discoverable, but none is deployed evidence. Remaining acceptance cases must be written before this draft is submitted for approval. Required black-box groups: invite/resend/real Mailpit redemption (R2–R4,R9,R16,C1); tenant/grant-holder/current permission boundaries (R1,R13); forced change, reset purpose, session/refresh revocation and concurrent redemption (R5,R6,R14,C2); automatic create/first-admin/bootstrap rerun and off setting (R7,R8,C4,C5); setup actions (R15). Internal fault tests must cover atomic intent rollback, AEAD/AAD tampering/cross-tenant substitution, unknown-key retention, intent cancellation, duplicate worker/Notify retry and process death after remote acceptance (R10–R14,C3). These are requirements, not existing passing evidence.

## 7. Approved contracts

Keep existing `POST I/claim-links` and its explicit secret handoff unchanged. Propose authenticated JSON:API commands at `POST I/user-invitations` and `POST I/admin-password-resets`, using the existing userId/optional target tenant model and current principal lookup. Responses contain an opaque intent id, state and expiry only; no URL/token/recipient override. Proposed request resource `data.type` equals the command name; `data.attributes.userId` is required UUID and optional `tenantId` follows existing claim-link targeting. Recipients/URLs/template variables and client ids are not accepted. Authorized absent users return 404 `NOT_FOUND`; absent authentication returns 401 `UNAUTHORIZED`; permission failures return 403 `FORBIDDEN` before target lookup. Incorrect resource type follows JSON:API40's 409 `TYPE_CONFLICT`; invalid/missing attributes return 400 `INVALID_PAYLOAD` with pointers. Ineligible users return 400 at `/data/attributes/userId`; an invite targeting an existing credential returns 409 `CREDENTIAL_EXISTS`, and reset without a credential returns 409 `CREDENTIAL_MISSING`. A successful command commits an opaque durable intent and answers 202 with the command resource type/id, `state: PENDING` and `expiresAt`; this is not a delivery confirmation. Apply `Cache-Control: no-store` and never echo input secrets. Recommended redemption reuses the existing issuer `/claim#token` page and token POST; the server determines FIRST_PASSWORD versus ADMIN_RESET from the hash-matched row, never a client-supplied purpose. ADMIN_RESET permits an existing credential only while its captured credential generation remains current and forced-change is required; FIRST_PASSWORD still refuses one. Both purposes share the per-user lock and at-most-one-open-link constraint. New password commit invalidates all other links and pending intents. Both new issuer routes must carry `credential-issuance` and preserve approved01's PAT prohibition; no new PAT scopes are introduced. Reset revokes OIDC sessions and refresh grants, not existing PATs (approved01 unaffected-token rule). A properly authorized OIDC manager may reset their own credential; return the committed202 even if that revokes the request's own session. No automatic sign-in is created by redeeming an emailed link. The strict internal DTO/event/generation contracts are pinned in the reviewed annexes; publishing protocol schemas and runtime setting definitions is separate implementation work after product choices. Core creation hooks and Identity's durable consumer must handle provisioning/bootstrap order without exposing identity schema writes to Core.

### Automatic first-access trigger and consistency — reviewed technical contract

Recommend a dedicated ID-only invitation-request event committed with the Core runtime user-create/tenant-provision transaction. The event identifies tenant, user, trigger UUID, expected user generation, origin, initiating actor ids and trusted credentialKind as specified in the security review contract; no email, URL or template variables. The receiver durably deduplicates `(tenant,trigger UUID)` before minting a link and sealed delivery intent in its own TenantTx. Broker redelivery must not supersede a newer explicit invite or mint again after a password was set. Runtime first-admin and ordinary user creation share one trigger per created user; duplicate tenant/user events cannot produce two invitations. Offline/bootstrap first access explicitly opts out, retaining the existing idempotent file/password flow without requiring a running mail service.

The existing principal DTO does not provide firstName or a general user-update generation. The final internal contract must supply optional firstName (omit absent values, never null to Notify) and a stable authoritative security generation/fingerprint, or choose an equally sound typed lookup seam. A user-row timestamp alone is insufficient: the fence must cover user email/type/status, profile assignment and grants, and effective platform-admin target/caller state, with commit-order semantics. A delayed trigger whose expected user generation no longer matches is canceled, not redirected to a changed recipient. Before approval, specify and test the transaction/locking or generation barrier between Core user/status/profile edits and Identity mint/redeem; a fresh HTTP principal read followed by a local credential write is not itself proof against a concurrent change. Async revocation is additional defense, not permission to grant a stale session. The concrete resolution is the strict observation, guarded commit and monotonic generation contract in [the technical annex](17-technical-contracts.md); it must not be replaced by a raw principal DTO or value-only fingerprint.

The Next-only review also requires an explicit credential/reset epoch: current forced-change tickets have no generation and changing only force_change while retaining a hash cannot invalidate pre-reset work. Bind links and forced tickets to the semantic credential/reset epoch; increment it on reset/password replacement, not incidental password rehash or failed-attempt counters. Consolidate *all* credential, old/manual claim, bootstrap, forced/self password-change and lock-transition writes under the typed user lock before row locks. The existing claim mint/credential helpers do not all require that proof today. Account-lock notification requires the failure-count update to return the committed unlocked→locked transition and lockedUntil atomically with its intent/outbox, rather than enqueueing after an already committed failure update. Never acquire the user lock after a row UPDATE; that inverts lock order.

The stale-ticket test preserves existing forced-form presentation (200 error rerender or400 expired). It proves no authorization redirect/session, and that the post-reset password still signs in after the stale submission. A status code alone is not evidence that the credential/grant was protected. Any cross-service coordination design must include lock-order and pool-capacity tests; holding a scarce Identity DB transaction while awaiting a Core HTTP request can deadlock a shared pool in all-in-one and must not be assumed safe.

### Commit fence — reviewed contract, product choices approved 2026-11-03

Use a typed, transaction-scoped shared/exclusive tenant security-metadata fence in `kn-db`.
Every Core security-input writer declares its footprint and acquires exclusive guards before
row locks. Identity acquires shared, then its existing per-user lock, then credential/link/
intent rows, retaining both guards through commit. No shared-to-exclusive upgrades or late
hook acquisition. Atomic batches, imports, revert, cascades and provisioning participate;
an undeclared security mutation fails the transaction. Ordinary record writes do not take
a global fence. Guard proofs bind the physical transaction, tenant and lock mode.

Core owns a tenant coordination epoch changed atomically by all fenced security writers.
The proposed strict labelled Core subject observation (not the raw principal RPC) obtains target tenant/user, platform-grant membership
and epoch in one statement; the required-field observation is not caller-controlled and never
defaults missing target membership to false. Release that connection before Identity starts
its final writable READ COMMITTED TenantTx. After acquiring its shared guard, Identity reads
the epoch on that same connection; mismatch rolls back before one bounded fresh preflight
outside the transaction. Core-owned projection helpers then read the tenant's current user,
profile and eligibility on the same TenantTx. Identity never reads the privileged platform
grant table, opens a second pool connection or calls Core while holding the final transaction.
Absent epochs or unverifiable observations fail closed. Repeatable-read snapshots established
before a lock wait cannot be used for this transition.

For Core writes that already require privileged grant/last-admin reads, recommend a one-way
prepared transaction narrowing rather than a new grant mirror. A Core-private preparation
owns a fresh dedicated SDK preparing transaction with the existing labelled privileged-read
role, declares target tenants, acquires their exclusive guards
in UUID order, then the existing LAST_PLATFORM_ADMIN guard when applicable, and performs only
the required authoritative reads on that connection. A reviewed SDK operation consumes it,
resets to the application role, binds the exact target tenant and restores tenant timeouts,
returning a normal TenantTx with the same transaction identity and held locks. Ordinary user
DML then runs under tenant RLS. There is no reverse conversion, service-level role switching,
new Actor::Platform promotion or caller-supplied preparation flag. A failed narrowing rolls
back/poisons the whole transaction; wrong-target proofs cannot be reused. Trusted existing
grant writes remain explicitly labelled PlatformTx operations and update grant, epoch and
outbox together. They also acquire the target fence before rows and never nest a TenantTx.
Counts under LAST_PLATFORM_ADMIN use that same connection and acquire no further tenant
guards. This is a proposed SDK capability reduction from an already privileged transaction,
not an existing implementation or authorization to bypass the normal tenant write pipeline.

Caller admission and target commit are distinct: current caller permission is admitted at A
for this exact action/target; the fenced target decision is B. Caller revocation after A does
not retroactively undo an admitted in-flight commit. New commands require fresh admission.
At B, validate target eligibility, subject security generation, credential/reset epoch and a
fresh expiry clock after lock waits. Tenant coordination epochs only validate the preflight;
they must not invalidate unrelated users' emailed links. Per-subject semantic generations
cover relevant away-and-back identity edits, while password rehash and failure counts do not
advance the credential/reset epoch. Notify delivery never mints or reauthorizes a capability.

Implementation must prove the complete production write-path coverage, actual role reset/RLS,
guard misuse refusal, last-admin cross-tenant races and lock order with real PostgreSQL tests.
Run all-in-one with an actual shared pool capacity of one, and separately the split pools;
success may not depend on increasing pool capacity. Barrier races must exercise Core edits
before/after Identity preflight, guard acquisition, password hashing and final commit, including
grant changes and stale forced tickets. SQL/outbox rollback leaves no new link/intent. Existing
KV session purges are not rollbackable: failure may log out a user while SQL rolls back to the
old credential, which is a safe partial effect to document/test. Never claim PostgreSQL, KV
and SMTP commit atomically. The independent Next-only [technical contract review](17-technical-contracts.md) recommends
this narrowing boundary and test map for product review. Implementation still requires its
separate capability/RLS/race proof and independent code review before merge.

Independent Next-only review identified the following required refinements. These are part of
the proposed design, not passing implementation evidence:

- LAST_PLATFORM_ADMIN validation covers the complete prospective write set, including earlier
  writes, cascades, user/tenant status changes and grant changes. Two removals cannot each
  reuse the same initial count. Compute the exact final effective-admin predicate under the
  global guard before narrowing, or reject an uncomputable plan. Every effective-admin-changing
  writer participates. Test two-of-two removal in one batch and mixed user-disable/revoke.
- A narrowed TenantTx has one immutable target scope; it cannot be rebound for another item.
  Cross-tenant work loops separate tenant transactions under rule4, without claiming atomic
  multi-tenant completion. Existing legitimate platform operations remain labelled PlatformTx
  operations; sorted guards do not create a general multi-tenant tenant-DML capability.
- The SDK's reviewed TenantTx DDL session can ordinarily elevate for closed DDL operations,
  and the underlying app session remains a NOINHERIT member of the platform role. Narrowing
  is a Rust capability/role-reset boundary, not revocation of SQL-role membership or protection
  from arbitrary malicious service SQL. Narrowed security-write transactions must explicitly
  refuse DDL. Do not remove ordinary DDL support globally. Any workflow genuinely needing
  both prepared security DML and DDL needs a separately reviewed typed write plan before
  being declared supported; it must not silently bypass this restriction or split an atomic
  request. Preserve the physical TxId rather than calling a constructor that allocates a new
  one. Test cancellation at every reset/binding await and actual advisory-lock retention.
- Trusted CallerAdmission replaces *all* late caller platform-grant reads, including Core
  GrantHolders hooks. It binds actor tenant/user, action, target tenant, request/write-plan
  identity and deadline while preserving Actor::User. Equal user UUIDs in different tenants
  are different subjects. No second pool acquisition or caller refresh occurs under the
  target guard. Retry can reuse admission only for that same bounded request/action; a new
  command requires fresh admission. Test caller revocation on both sides of A.
- The coordination version includes a nonreusable incarnation as well as its monotonic
  generation; it cannot be tenant-edited, imported or reverted as configuration. Missing rows,
  generation overflow and mismatched incarnations fail closed. Disaster restore/recreation
  requires quiescence, a new incarnation and invalidation of restored outstanding credential
  capabilities before readiness; an old backup cannot silently become a current bridge.
- Use an audited, reserved two-int advisory-lock class distinct from existing bigint user,
  global and DDL locks; a prefix/hash in the same full bigint space is not a disjoint namespace.
  Hash collisions within the metadata class only serialize unrelated tenants. Proofs retain
  the real tenant identity, and tests cover collisions and lock-domain independence.
- Existing Identity now() intentionally uses transaction-start time. Add a distinct fresh DB
  clock helper for expiry after metadata/user lock waits; never change existing now() users
  silently. Bind the admitted password-policy snapshot to the target tenant and request
  deadline, including tightening during hashing. Missing/malformed policy or clock cannot
  relax enforcement. Test both lock-wait expiry and target-policy isolation.

The second independent Next-only review requires a sealed completed preparation contract:
ordinary hooks cannot supply an arbitrary labelled PlatformTx plus a target UUID to narrow.
The Core-private preparation and SDK mechanism must jointly verify the completed declared
lock/read phase, TxId and exact target, exposing neither PlatformConn nor create_scope to
ordinary hooks. Missing/incomplete/consumed proofs fail. The SDK must reset to the validated
application session role (NOINHERIT, NOBYPASSRLS, non-owner), restore target binding and
statement/idle/lock/search-path settings before exposing the tenant executor, and make commit
impossible on failure or cancellation. A reusable public arbitrary-conversion API is not the
proposed boundary. Final API ownership must be reviewed without moving Core table SQL or
business authorization into the generic SDK.

Additional proof obligations: prepared statements first used under the privileged stage must
obey tenant RLS after narrowing; rollback/savepoint cleanup must not restore an earlier
privileged role after the narrowed handle escapes. No executor borrow survives consumption.
Test subsequent pool borrowers after success, rollback and cancellation for role/binding
cleanup. Exercise actual existing GrantHolders and grant/last-admin production hooks under
pool1, not just new synthetic projection helpers. A footprint discovered after row locking
must roll back/replan outside the transaction, never acquire another late guard.

The subsequent workflow audit and concrete technical annex resolve the restricted DDL/write-plan
envelope and queue/admission contracts for independent design review. Named new runtime fault
proofs belong to the implementation merge/gate boundary, not pre-product approval. No same-session
Rust implementation is allowed.

The subsequent Next-only workflow audit found no existing normal HTTP operation requiring
both privileged grant/last-admin preparation and actual DDL. Keep three independent plan
dimensions: security fence footprint, privileged preparation, and closed DDL. User/status
writes need preparation without DDL. Ordinary profile/permission writes need the early fence;
collection/field definition writes retain their ordinary TenantTx plus reviewed DDL, with
their cascading permission footprint declared before locks. Global-picklist DDL-lock
participation remains intact even without a physical DdlOp. Provisioning and package loading
remain existing explicitly labelled platform paths; reconcile remains separately reported.
Atomic/import APIs are future paths, not evidence that a mixed batch currently exists. These
observations narrow the new capability, not the required existing behavior or test coverage.

Concrete ownership recommendation: bootstrap wiring holds a dedicated SDK preparation
authority that ordinary Db clones, hooks, middleware and modules never receive. It opens a
fresh preparing transaction; arbitrary existing PlatformTx objects cannot be converted because
their prior lock/DML history is unknown. A private Core coordinator owns the closed write plan,
caller admission, SQL and completed handle; its public methods are semantic user/security
operations, not generic seal/mark-complete functions or extensible completion marker traits.
The completed handle owns the transaction rather than being a copyable token. The SDK proves
only mechanical transaction/phase/lock/reset facts, while the private Core routine proves its
business checks actually ran; a stage label is not proof of correct SQL. Only the completed
Core owner consumes the dedicated preparing capability into sticky SecurityNoDdl TenantTx.
Cross-crate public methods must require that contained capability, never arbitrary PlatformTx.

Preserve existing definition parent-row/DDL ordering below the new early metadata guard.
Do not move one DDL lock independently and recreate the existing parent/table lock cycle.
Proof obligations include an actual external hook crate failing to construct/receive authority,
seal completion, clear no-DDL mode, rebind or leak an executor; real definition/unique-key DDL
rollback and cascade behavior; provision/package replay atomicity; global-picklist lock-only
behavior; and both orders of parent/DDL/metadata races. A genuinely located future mixed
security-plus-DDL command needs a separate closed typed plan and review, never silent splitting
or promotion to PlatformFor. The final API implementation remains a different session's work.

### Required retained-evidence and delivery-barrier work

The Next-only delivery review confirms there is no existing end-to-end queue-progress API.
Outbox commit receipts, relay startup drain, queue depth, broker sequence/ack floors or a
later unrelated marker do not prove that this creation reached Identity and Notify. Recommend
a real operator-facing causal work resource rather than a privileged test drain endpoint.
Core's committed user resource exposes an opaque server-created `data.meta.identityWork.id`
and opaque string `subjectGeneration` from its same-transaction ID-only trigger. Offline bootstrap remains explicitly excluded.
Emit that creation trigger even when auto-invite may be false, so Identity can commit a
durable no-send decision; Core never writes Identity tables. First-admin and ordinary-create
triggers share one authoritative creation identity/security generation.

Propose authorized read-only `GET I/user-delivery-work/{operationId}` (optional explicit target tenant query as detailed in the draft [first-admin work contract](17-first-admin-work.md)) with no-store and a
closed secret-free projection: authorized user/tenant identity, expected/decided generation,
monotonic revision, decision/reason, optional intentId and confirmed Notify messageId.
Unknown/not-yet-materialized work is404 within a bounded poll; GET never creates work. Caller
permission precedes lookup and foreign IDs cannot change tenant scope. Decisions distinguish
PENDING, SUPPRESSED_AUTO_DISABLED, SUPPRESSED_INELIGIBLE, SUPERSEDED and INTENT_COMMITTED;
delivery acceptance/retry/cancel/expiry are separate states, not fabricated suppression.
Closed decision/delivery enums are pinned in the security annex; protocol publication and executable
validation follow the selected product branches before implementation merge.

Identity deduplicates both `(tenant,operationId)` and the canonical creation-generation/purpose
before minting, including first-admin/create overlap. Under the final metadata/user locks it
commits either a terminal suppressed decision with no link/intent/delivery outbox, or exactly
one link/intent/outbox plus its committed decision. Only then acknowledge the source event.
The effective auto-invite policy observation must be coherent and versioned; record the
evaluated source/version so a fixture can reject a stale cache decision. Define that policy
admission point explicitly relative to trigger/target decisions; a cached false GET or timed
sleep is insufficient. A later true setting never replays a committed suppressed creation.

An intent uses stable Notify source `kn-identity`, key=intentUUID and the same sealed request
on every retry. Link its message to the opaque intent resource using07's record linkage.
An independently authorized VIEW_EMAIL_LOG query for that exact linkage, with pagination
exhausted, must find one durable message id matching the recorded acceptance. Acceptance
means Notify enqueue, not SMTP delivery; positive tests wait that id to SENT and then observe
actual Mailpit mail. Multiple SMTP copies are allowed but must carry the same credential;
redemption succeeds once, and resend creates a different credential while superseding old
ones. A canceled intent with no recorded message id does not prove an ambiguous remote send
never committed. Notify calls occur outside Identity locks/transactions, including pool1.

Required causal-barrier tests hold the false override until this exact creation receipt
commits SUPPRESSED_AUTO_DISABLED, then corroborate no intent/log/mail. Explicit invite remains
independent. Pausing the real Core relay or Identity decision before commit cannot produce a
terminal receipt; duplicate/reordered events, sequence gaps and unrelated markers cannot
satisfy it. Add rollback, duplicate-creation, lost-Notify-response and post-SMTP crash tests.
Keep one unchanged bounded deadline over a fixed set of work IDs. No SQL-inserted terminal
rows, arbitrary publish, force-send, ACK-all or fixture-only progress endpoint is acceptable.
The draft auto-off browser case now requires that causal receipt and exact creation/decided subject generation and stored false-setting id/strong ETag, exposed as `autoInviteSetting: {id,etag,value:false,scope:"tenant"}`. The fixture reads the committed setting resource revision before creation and keeps the override through the decision. These fields are proposed contracts; the production endpoint and its fault proofs do not exist yet.

Node Mailpit fetch alone is insufficient secret protection: redemption requests/reports may contain newly generated credentials. The draft now registers generated passwords, emailed action tokens, command-test PATs, authorization codes and token-endpoint access/ID/refresh values in the runner's private `.minted` inventory. Its writer rejects symlinks, hard links and unsafe ownership/modes; the file is never copied into artifacts. Local file-safety canaries and identity typecheck passed. Retained ZIP/gzip inspection with ten compressed-content canaries merged separately in [Dev #219](https://github.com/kelta-io/kn-dev/pull/219) after clean CI, including all136 Linux gate-tooling tests; its merge is991cfae87b595550799bb1012aaac2e9f608acf5. HTML reports/traces are currently excluded from retained output; enabling HTML with embedded compressed/base64 payloads would require additional inspection first. These local checks are not a deployed gate result.

Mail retrieval now deduplicates the same credential across SMTP copies and excludes a previous credential when waiting for resend, allowing07's at-least-once delivery. First-message polling still does not prove eventual logical uniqueness. The former two-second auto-off guess has been replaced by the draft causal work/setting-revision requirement, but actual producer/consumer fault tests remain unimplemented. Add logical-intent/Notify acceptance evidence plus a real queue/consumer progress barrier and bounded final mailbox observation. These remain known test gaps, not proof of R7/R12/R16.

## Concrete review contract

The [security review contract and internal fault map](17-security-review-contract.md) fixes proposed trigger/progress fields, policy admission P, crypto envelope and named F01–F18 implementation obligations. These recommendations require independent review; no runtime evidence or product approval is implied. Shared UI setup already uses the captured fixture; its issuance boundary is covered by the setup-specific gate canary.

## 8. Docs to update

Done with the build: the owning guides and inventory Next-test mappings are updated, and §6 records the evidence. Do not change the inventory's reference `status` to represent Next completion.


### Additional draft UI/provisioning acceptance

Four cases in `acceptance/ui/tests/admin/user-delivery-actions.spec.ts` specify explicit
secret-free invitation queueing, a visible pre-dispatch transport failure, reset confirmation
and cancellation, and denied member/setup-bundle access. One case in
`acceptance/identity/tests/runtime-first-admin-delivery.spec.ts` specifies actual runtime
provisioning, Mailpit first access, one-use redemption and fresh sign-in. These extend the
21 earlier cases to 26 proposed slice cases; the later PAT-create regression brings the current total to 27; none has run against an implementation.

The first-admin case exercises the approved independent first-access policy; F08 must additionally prove ordinary false does not suppress it. It does not prove transactional rollback or one logical intent. The proposed
[work reference/progress contract](17-first-admin-work.md) records those missing causal and
authorization requirements, preserving existing `meta.adminUserId` and adding a canonical
`meta.adminIdentityWork` reference rather than inventing a second creation trigger.

UI fixture traffic disables trace/screenshots/video and registers bearer tokens, refresh
cookies and accidental claim fragments with the private gate secret collector. The shared UI auth setup already uses this captured fixture at issuance;
local typechecks/discovery do not prove the retained-evidence scan or any deployed behavior.

### Next-only security review follow-up

Automatic hooks must preserve approved01's credential-origin prohibition: use verified Core
credential provenance, never request JSON, absent amr or actor IDs as a proxy for OIDC.
PAT-origin ordinary create/provision work commits SUPPRESSED_INELIGIBLE/PAT_ORIGIN with
its canonical receipt and no link, intent or Notify call, regardless of auto-invite/Q3 policy.
The proposed public PAT-create case verifies this exact terminal work; the OIDC delivery
control verifies INTENT_COMMITTED and accepted message identity before redeeming mail.
Notify request fields/version selection and outstanding strict admission/generation/crypto
contracts are recorded in the security review annex. The design is approved and built; §6 records the fault proofs.

The [concrete technical contracts](17-technical-contracts.md) pin the versioned current-bundle
caller admission and separate target observation, persistent generation tuple/writer matrix,
and canonical purpose/optional-link AEAD envelope with public synthetic vectors. They replace
the earlier unresolved DTO/fingerprint/encoding alternatives. Product approval is separately recorded above; no new runtime proof follows from contract review.

Profileless target clarification: existing optional users.profileId remains supported. The
technical annex pins the paired nil-profile/zero-profileEpoch encoding within the existing
97-byte tuple, without relaxing required caller profile/current-bundle admission or trusted
platform protection. No new product behavior or Built/runtime evidence is claimed.

Automatic event provenance also requires the authoritative immutable Core creation receipt
specified in the technical annex: current PlatformEvent has no authenticated producer field.
Identity validates the event's exact causal receipt outside B before recognition/issuance;
no claimed producer/header or absent amr supplies authority. Verified signed assertion.amr
is credential origin; Assertion.credential is separate websocket lifetime metadata.
