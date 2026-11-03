# P2.17 — Invitations and administrator password reset

> **Status:** Draft extraction in progress; not approved or implemented. Acceptance cases and independent security review are required before Craig's spec review.
> **Repos:** kn-core, kn-identity, kn-notify, kn-protocol, kn-shell, kn-dev.
> **Extractor session:** root orchestration, 2026-11-03. This session read the Java reference and must not implement this slice's Rust.
> **Implementer session:** required, distinct from extractor.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`; historical reference acceptance at `2c8c3436c7ffe3aae68c976b26f1679e15080484`.

## 1. Scope

Inventory row: `core.identity-data.invites-resets`. Its `status: complete` describes the reference, per inventory/README.md; it is not evidence that Next implements this slice.

An authorized administrator invites or reinvites an eligible user, requests a password reset that ends that user's sessions, and hands a newly provisioned tenant's first administrator their first access. Password changes and committed account-lock transitions send the approved system notifications through Notify. Keep the existing offline/bootstrap claim-file flow. Public forgot-password and portal sign-in remain Phase 5; do not add anonymous recovery endpoints here.

Dependencies: approved 07 notification templates/idempotent internal delivery; identity claim links and forced-change/revocation (p1/09a, p1/09b); runtime authorization14; tenant provisioning and users. A merged Notify library without a running, wired service is not sufficient deployed evidence.

## 2. Behavior to keep

| # | Rule | Reference / Next seam |
|---|---|---|
| R1 | A tenant manager needs current `MANAGE_USERS` for the target tenant. Cross-tenant actions and actions on effective platform-admin grant holders require an effective platform admin. Missing caller is 401; denied permission is 403 before target disclosure; unknown target is 404 after authorization. Unavailable current authorization fails closed. | AdminInviteController; PasswordResetAdminController; Next claim::decide and p2/14. |
| R2 | Invitations target ACTIVE INTERNAL users with a usable normalized email and no password credential. SERVICE, inactive and PORTAL users are ineligible. A cross-tenant UUID never selects a row in the caller's tenant or changes tenant context globally. | UserInviteService; Next p1/09a claim eligibility; portal sign-in deferred. |
| R3 | Each successful explicit invite/resend creates one new first-password link and supersedes the previous open link atomically. The response reports delivery intent, never the token or URL. Old links cannot redeem after resend. | UserInviteService#inviteUser; Next claim::mint and unique open-link constraint. |
| R4 | The action URL uses the configured target tenant issuer, existing `/claim#<token>` fragment flow, and configured claim TTL. Request Host/forwarded-host/body cannot choose the destination origin, recipient or issuer. | Reference UserInviteService; Next claim::url and p1/09a. |
| R5 | An admin reset requires an existing credential, atomically marks it force-change and revokes the user's sessions/refresh grants with reason `admin-reset`. The old password can only reach the existing forced-change flow. No ordinary application session is issued until a policy-compliant new password is committed. | PasswordResetAdminController#resetPassword; p1/09b forced-change. |
| R6 | Recommended reset mail additionally carries a purpose-bound, single-use reset link, usable despite the existing credential. Redeeming either that link or the forced-change flow invalidates all outstanding reset links for the user and commits the new credential/revocations atomically. An invitation token cannot act as a reset token. | Roadmap17 mailed claim job; proposed deliberate change C2, subject to Q1. |
| R7 | User creation automatically invites eligible users when the tenant's runtime `identity.auto-invite-on-create` boolean setting is true (recommended default true); false suppresses only automatic invitation. An explicit authorized resend still works. Read/config failure does not silently default to sending. | UserInviteService#isAutoInviteEnabled and ScimUserService create hook; settings p1/04. |
| R8 | A runtime-provisioned tenant's first admin gets one eligible first-access invitation after the tenant/user commit, without an in-request cross-service call or dependence on Notify availability. Bootstrap reruns do not resend or replace existing credentials. Explicit offline password/claim-file bootstrap remains available. | TenantAdminInviteService; Next Provisioner and bootstrap first_access. |
| R9 | `user.invite` and `user.password_reset` include optional firstName, secret actionUrl and expiresAt. Password changes send `user.password_changed(firstName?,changedAt)` once per committed change; a committed lock transition sends `user.account_locked(firstName?,unlockAt)` once, not on each later refused attempt. | Reference PasswordResetService/PasswordPolicyService; approved07 system-template keys. |
| R10 | Credential/link state, a durable delivery intent and its ID-only outbox notification commit together in a target TenantTx under the existing per-user lock. Rollback creates neither usable link nor eventual mail. Normal tenant work never uses a PlatformTx or sentinel elevation. | Next identity/user locks; shared agent rules4/8. |
| R11 | Intent payloads containing the link are AEAD sealed at rest; only hashes persist in the claim/reset credential table. Outbox/NATS/logs/traces/audit/HTTP responses contain no token, URL, ciphertext dump or secret variables. AAD binds tenant, intent, link, purpose, template/source and format version. | Next Secret<T>, hash-only claims, existing KELTA_ENCRYPTION_KEY; recommended C3. |
| R12 | The delivery worker rechecks current tenant/user/email/link eligibility, supersession and expiry before sending. It passes a stable intent UUID as Notify's tenant+source idempotency key. A crash before/after acceptance retries safely; confirmed acceptance clears sealed payload. Cancellation/expiry clears sealed payload; unavailable dependencies and decryption failures retain retryable evidence without leaking secrets. | Notify07 idempotent internal send; transactional outbox. |
| R13 | Changing email/status/type, deleting the user, acquiring a platform-admin grant requiring a stronger minter, password change or resending invalidates inappropriate pending links and cancels their unsent intents. Already queued mail may arrive, but its obsolete link cannot redeem. | Next claim-link user/grant revocations; realistic asynchronous mail boundary. |
| R14 | Concurrent invites/resets/redemptions serialize on the user lock and cannot leave two usable same-purpose links, resurrect an old password, issue stale authorized sessions or send a transaction that rolled back. Expiry and eligibility are checked again at redemption, not only at mint. | Next claim::mint/redeem invariants and reference reset job. |
| R15 | Setup user actions expose Invite/Resend and Reset password according to current permissions, confirm the reset's session-ending effect, and show queued/unavailable outcomes without displaying a secret URL. UI visibility never replaces backend enforcement. | Reference admin-user actions; p2/09a shared setup components. |
| R16 | Both topologies deliver only to the disposable Mailpit sink during acceptance. Tests inspect actual messages, follow their real links, assert password policy and session revocation, and scan retained evidence for secrets. An HTTP202 or mocked Notify call alone is not slice completion. | Historical admin-users/password-policy acceptance; user full-gate requirement. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Preserve the existing Next ACTIVE INTERNAL/no-credential invitation model and issuer fragment link; do not copy the reference reset-column plaintext token or request routes. | yes | Hash-only credentials, independent Next contracts, no secret in ordinary URL query logs. |
| C2 | Recommend a distinct admin-reset link purpose while retaining immediate force-change and session revocation. | yes | Provides the mailed reset job without weakening first-password invitation eligibility. Requires Q1 approval. |
| C3 | Keep a sealed delivery intent, ID-only outbox and stable Notify idempotency key; do not place a plaintext actionUrl in an event or rely on fire-and-forget mail. | operational | Reliable delivery after commit without credential leakage. |
| C4 | Use a runtime boolean setting for auto-invite; config/read errors retain work and fail closed rather than the reference catch-all default true. | yes | Config changes broadcast, predictable tenant control and no accidental mail on read failures. |
| C5 | Do not revoke a Next permanent platform-admin grant merely because a first-admin email was claimed. Reference temporary bootstrap tokens have no proven equivalent in Next. | yes | Preserve break-glass access; any future temporary credential must have explicit ownership/revocation semantics. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Public forgot-password/anonymous email lookup | Phase 5 feature, not removed | inventory identity.forgot-password; p2 roadmap. |
| Reference reset-token cleartext columns and tenant-context rebinding | Replaced by typed target transactions/hash-only tokens | Next TenantTx and existing claim model. |
| Legacy controller URL compatibility | Next contracts define the new interface | ROADMAP guiding rule1. |

## 5. Open questions and recommendations

**Q1 — Admin reset email.** Recommend a purpose-bound reset link as described in R6, alongside the existing forced-change sign-in path. This lets a user who has forgotten the old password complete an administrator-assisted reset; it does not add anonymous recovery. Alternative is guidance-only mail, preserving the reference controller's force-change job but not providing emailed credential recovery. Craig approval required after the complete spec/tests/security review are ready.

**Q2 — Auto-invite default.** Recommend true for eligible runtime-created users, preserving the reference job. Explicit bootstrap/file flows stay explicit and idempotent. The setting applies to tenant user creation; no invitation is created for SERVICE/PORTAL/inactive users.

Technical recommendations (independent security review required): derive a purpose-separated AEAD key from the existing 32-byte KELTA_ENCRYPTION_KEY using the existing crypto stack; do not add a redundant bootstrap secret or invent a hand-rolled cipher. Retain the immutable packaged secret-variable floor from07. A single-master key rotation must first quiesce producers and drain/cancel sealed intents while the old key remains available; never silently discard undecryptable intents. General vault/keyring rotation belongs to its own reviewed slice.

## 6. Test map — extraction still in progress

Initial command-boundary cases are in `acceptance/identity/tests/invitation-commands.spec.ts`: both proposed commands reject anonymous callers before target lookup and return 404 for authorized missing targets without exposing a link (R1). These four cases typecheck and are discoverable with the p2/17 tag; they have not run against a deployed implementation. Two proposed Mailpit cases in `invitation-delivery.spec.ts` cover automatic first access, actual issuer-bound emailed fragments, single use/sign-in and resend supersession (R2–R4,R7,R9,R16,C1). The pure Node Mailpit reader avoids recording credential-bearing mail bodies in Playwright network traces and never includes links in assertion messages. All six cases typecheck and are discoverable, but none is deployed evidence. Remaining acceptance cases must be written before this draft is submitted for approval. Required black-box groups: invite/resend/real Mailpit redemption (R2–R4,R9,R16,C1); tenant/grant-holder/current permission boundaries (R1,R13); forced change, reset purpose, session/refresh revocation and concurrent redemption (R5,R6,R14,C2); automatic create/first-admin/bootstrap rerun and off setting (R7,R8,C4,C5); setup actions (R15). Internal fault tests must cover atomic intent rollback, AEAD/AAD tampering/cross-tenant substitution, unknown-key retention, intent cancellation, duplicate worker/Notify retry and process death after remote acceptance (R10–R14,C3). These are requirements, not existing passing evidence.

## 7. Contracts touched — proposed, not approved

Keep existing `POST I/claim-links` and its explicit secret handoff unchanged. Propose authenticated JSON:API commands at `POST I/user-invitations` and `POST I/admin-password-resets`, using the existing userId/optional target tenant model and current principal lookup. Responses contain an opaque intent id, state and expiry only; no URL/token/recipient override. Proposed request resource `data.type` equals the command name; `data.attributes.userId` is required UUID and optional `tenantId` follows existing claim-link targeting. Recipients/URLs/template variables and client ids are not accepted. Authorized absent users return 404 `NOT_FOUND`; absent authentication returns 401 `UNAUTHORIZED`; permission failures return 403 `FORBIDDEN` before target lookup. Incorrect resource type follows JSON:API40's 409 `TYPE_CONFLICT`; invalid/missing attributes return 400 `INVALID_PAYLOAD` with pointers. Ineligible users return 400 at `/data/attributes/userId`; an invite targeting an existing credential returns 409 `CREDENTIAL_EXISTS`, and reset without a credential returns 409 `CREDENTIAL_MISSING`. A successful command commits an opaque durable intent and answers 202 with the command resource type/id, `state: PENDING` and `expiresAt`; this is not a delivery confirmation. Apply `Cache-Control: no-store` and never echo input secrets. Final schemas, reset-link purpose/redeem contract, runtime setting definition and ID-only event contract remain extraction work before review. Core creation hooks and Identity's durable consumer must handle provisioning/bootstrap order without exposing identity schema writes to Core.

## 8. Docs to update

Complete the traceable acceptance/test map and contract proposals; obtain independent security review and Craig's spec decisions; then link this spec in p2/README. Implementation must update all owning guides, inventory Next-test mappings and actual merged/deployed evidence. Do not change the inventory's reference `status` to represent Next completion.
