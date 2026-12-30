# P2/17 first-admin creation work reference and authorized progress reads

**Craig approved Q1/Q2/Q3 on 2026-11-03:** single-use ADMIN_RESET mail with immediate force-change/session revocation; ordinary auto-invite default true; runtime first-admin invitation independent of the ordinary switch. PAT-origin automatic credential issuance remains prohibited. Built; the slice's §6 records the evidence and the phase gate is pending.

Built design; [the slice's §6](17-invites-admin-reset.md#6-test-map) records the evidence. Complements [17](17-invites-admin-reset.md); first-admin invitation is approved independent of ordinary auto-off. Publish the reviewed protocol before implementation.

## Exact existing seam

`core-tenancy::Provisioner::provision` owns one labelled `tenant-provision` PlatformTx and returns ProvisionedTenant {tenant, admin_user_id, pending}. It installs tenant package, creates the first user through the ordinary pipeline and returns the receipts for the caller to commit. `core-authz/api.rs:create_tenant` commits that transaction then returns201 `data: tenants` with document `meta.adminUserId`. Published `openapi/core/platform-admin.yaml#/components/schemas/TenantCreated` requires that existing metadata. It does not currently expose a creation-work reference.

Do not put user-work identity in `data.meta.identityWork` of the tenant resource: ordinary user-create metadata identifies that user, not the tenant. Do not replace adminUserId, rewrite tenant JSON:API identity or include a synthetic user whose projection has not passed the relevant read policy.

## Recommended response addition

Add document `meta.adminIdentityWork: {id: UUID, subjectGeneration: opaque nonempty bounded string}` beside existing `meta.adminUserId` on successful **runtime** POST `/api/admin/tenants`. `data.id` is the target tenant UUID; adminUserId is the target user UUID; the new reference belongs to exactly that pair. The reference shape is shared with ordinary runtime user-create `data.meta.identityWork`; the protocol must publish one shared reference shape before implementation. Do not duplicate recipient/origin/URL/state in the reference. Opaque id is not a capability or confirmation of mail.

After17 is implemented on the whole supported cohort, require adminIdentityWork on successful runtime provision201 even if automatic sending will be suppressed. Ordinary user-create201 similarly requires its work reference. Offline bootstrap return/reporting is a different path and does not create/expose this runtime work. Until cohort compatibility is established, missing reference must be an explicit unsupported/incomplete implementation outcome in the acceptance test, not permission to fabricate an id or pass after merely seeing mail.

Mint canonical creation operation UUID and subjectGeneration ONCE in Core, in the transaction that creates the user. The user-create trigger builder returns a private typed creation result/reference alongside its existing pending receipts; provision consumes that exact result, not a second “first-admin” UUID. Classify origin at the trusted orchestration boundary before calling the generic user pipeline, so a runtime-first-admin origin does not also emit the ordinary-runtime-user trigger. Caller JSON cannot select origin or work identity. Offline bootstrap explicitly opts out before creation, rather than compensating by deleting a runtime event afterward.

The underlying identity `(tenant,user,creationGeneration,FIRST_PASSWORD)` is a second uniqueness/dedup fence, in addition to `(tenant,operationId)`, for duplicate routing/bootstrap replay/accidental dual-source delivery. Persist link and sealed intent once under Identity's metadata/user locks. A duplicate broker message returns its existing decision and never supersedes a later explicit resend. No HTTP/Notify call occurs in Core's provisioning transaction; Notify may be down and201 still returns a valid committed reference.

Only committed responses expose the reference. Rollback creates neither user nor canonical event; no work GET may mint missing work. If commit succeeds but HTTP response is lost, creation is ambiguous to the caller; POST is not newly idempotent and a duplicate slug response does not imply a second provision. Recovery may use operator/user lookup if separately authorized, but this proposal adds no enumeration or implicit resend endpoint. Ordinary GET-user persistence/exposure of its original creation reference is optional separate scope; don't claim current tables already support it.

## Progress GET targeting and authentication

Recommend one explicit route under the **caller's** issuer:

`GET I/user-delivery-work/{operationId}?tenantId={targetTenantUUID}`

`tenantId` is optional and defaults to the asserted URL/caller tenant. This mirrors existing command targeting without putting a body on GET or using a target-tenant issuer to pretend the platform caller's token was issued there. Example: caller issuer `/platform`, target tenant T; request `/platform/user-delivery-work/W?tenantId=T`. The optional query is new protocol work; currently no such endpoint is published. Unknown query keys/duplicate target parameters/malformed UUIDs are400 INVALID_QUERY with source.parameter, never ignored. A noncanonical/malformed operationId answers404 NOT_FOUND only after coarse caller/target authorization; never attempt another tenant or UUID coercion. This keeps invalid path identifiers indistinguishable from unknown work while query syntax has an explicit400 contract.

Authentication uses the existing issuer bearer verification and trusted Edge assertion. For the initial17 projection use OIDC-session caller semantics as on the new administrator-assisted commands; no new PAT scope/read capability is implied. The projection is read-only and should not falsely be tagged as performing credential issuance; publish an explicit route auth policy rather than inheriting anonymous issuer-page access. If approved01 already permits the exact intended PAT read operation, reconcile that scope explicitly before publication; don't lift the PAT command prohibition accidentally by sharing middleware.

Admission order:

1. Verify authenticated current ACTIVE INTERNAL caller, caller tenant and credential kind.401 for missing/invalid caller;503 for unavailable authoritative state. Parse bounded path/query syntax; syntax validation must not query work/target rows.
2. Decide coarse caller authority BEFORE lookup: effective platform admin may select another target tenant; a nonplatform caller must select their own tenant and currently hold MANAGE_USERS there. Foreign selection403 even for unknown work/tenant. No request/body flag can supply platform authority. Resolve authority from the same usable current14 input/compiled view, not a cached permission bag. Do not promote Actor::User.
3. Open only the explicit target tenant read context after authorized targeting. Enforce target tenant existence/routability through the normal rules. Query work by BOTH target tenant and operationId. Missing/not-yet-materialized/foreign id gives404 NOT_FOUND; a work UUID in another tenant does not cause a fallback lookup. No tenant enumeration or accidental global-table read.
4. Before returning existing work, apply stronger target protection consistently: if current effective platform-admin membership or the trusted immutable creation classification requires a platform caller, nonplatform receives403 without work details. Read trusted Core target facts using the reviewed fenced/strict observation seam, not unsafe historical JSON. Any unavailable protection fact is503, never defaultfalse. Caller admission is separately bounded; no late pool acquire while holding another final transaction. The immutable protection classification is an additional conservative floor, not a way for a tenant to confer platform membership.
5. Return the closed secret-free projection with Cache-Control:no-store. The id must match the requested canonical work. Never include recipient/email, action URL/token, ciphertext, variables, raw transport diagnostics, claim hash or a historical snapshot. User/tenant ids, opaque generations/revision, enum decision/reason and opaque intent/message ids are allowed as specified in220. Labels must come from separately authorized current data or be omitted.

The final exact same-tenant manager permission versus nonplatform target stronger floor belongs in the protocol/security test map. Existing no-delete user behavior allows status changes, but future deletion cannot be handled by inventing ownership from an absent row. If target protection cannot be proven current, fail closed; retention of nonsecret progress must not create an authorization bypass.

### Status semantics

404 during bounded polling means not materialized yet or not found, not a request to create work.200 PENDING means actual persisted work exists with no final decision.503 is genuine unavailable state, never translated to PENDING. Poller has fixed deadline and no unbounded retry. Monotonic work revision cannot regress within the same identity/generation. INTENT_COMMITTED is not SMTP delivered; confirmed Notify messageId means logical Notify acceptance, not exactly-once wire mail. Final reason/state enums follow the closed slice17 contract; root should keep one schema rather than introduce a separate first-admin status model.

First-admin and ordinary-create progress expose the same work type. Superseded generation and false auto-invite decisions are real committed decisions, not mailbox absence. Cross-tenant platform creator can observe the exact first-admin work through caller-issuer targeting above without credentials in the new tenant. Tenant manager sees own allowed work only; knows no secret from possessing W.

## Sandbox initial-copy finalization (approved 2026-12-30)

P6/03 creates a sandbox administrator before copying configuration in a separate tenant
transaction. Source creation persists an immutable, single operation authority tied to the
sandbox, parent row, original subject generation, initial provision run, user and initiating
credential. A sandbox without an initial copy uses the ordinary creation transaction trigger.

Capture the original authority in the initial copy's exclusive metadata guard before writing
any security effects. Finalize the normal P2/17 creation receipt and outbox against the current
subject generation in that same copy transaction, including an empty plan. The user and grant
epochs, assigned profile, tenant incarnation, recipient and eligibility must remain unchanged;
only the copied tenant/profile metadata can advance the generation. The initial operation id
is reused exactly once. A terminal copy failure commits a private unschedulable follow-up job
with the parent's failed row. The job requires the original parent, row, requester and current
original generation in the separate labelled target transaction. Existing receipts and stale
authorities cannot produce a second invitation. Identity's PAT prohibition, producer receipt
checks, delivery and redemption generation fences all continue to apply.

## Approved first-admin policy

Craig approved Q3 on2026-11-03: eligible trusted runtime first-admin work sends independently
of ordinary auto-invite false. Commit its canonical work and independent-first-admin policy
receipt, then one intent/Notify acceptance; never record SUPPRESSED_AUTO_DISABLED for that
origin. PAT-origin work still terminates SUPPRESSED_INELIGIBLE/PAT_ORIGIN without an intent.
Offline bootstrap remains excluded. Provision201 is unchanged apart from the work reference.

## Exact protocol changes to prepare after review

- Add shared IdentityWorkReference schema and TenantCreated.meta.adminIdentityWork; keep adminUserId required and preserve existing tenant resource/Location behavior.
- Document ordinary runtime user-create201 metadata and offline exclusion in the record response contract, without making every GET/user record carry a new mutable attribute.
- Add Identity progress GET path/optional target query/current-auth/error/no-store/closed-resource schema; route descriptor must be authenticated and owned by Identity, with proper Edge forwarding/prefix validation.
- Define canonical ID-only trigger origin/generation and per-creation uniqueness; change no secret-bearing NATS payload or Core-owned Identity writes.
- Extend provisioning's typed result internally to carry the canonical reference and return it only after the existing commit. No protocol schema can prove that SQL ordering; real transaction tests must.

## Required acceptance/internal tests

1. Runtime tenant-create201 preserves existing adminUserId and returns canonical reference; inspect exact type/UUID/generation and target binding, never secret attributes.
2. Caller-issuer platform progress read with explicit target succeeds for that exact creation; its expected/decided generation matches the response. Same-tenant MANAGE_USERS read succeeds for eligible unprotected target, plain member fails before lookup, nonplatform foreign target fails for real/random W alike.
3. Unknown/malformed/foreign work and target syntax are distinguished only as permitted above; GET changes no row/revision and cannot trigger invitation. Stale/unavailable current auth closes.
4. One provision transaction → one canonical user-trigger identity → one Identity decision/intent → one logical Notify acceptance; duplicate broker events and overlapping first-admin/ordinary hook dispatch do not mint again. Actual Mailpit may contain at-least-once copies of that one link, never assert exactly one SMTP transmission.
5. Provision rollback after user creation yields no event/work/mail intent; Notify outage does not block Core commit, later delivery succeeds. Offline CLI creates no runtime trigger/work/intent on initial/rerun and preserves its existing claim-file/password behavior.
6. F08 must pause first-admin processing before P, hold ordinary auto-invite false, and prove an independent-first-admin positive policy receipt and accepted canonical intent. This is an implementation barrier test, not a fabricated public fault API.


## Preparation refresh — 2026-11-03

Rebased onto Dev main32e8f52, including the independently merged browser credential-capture
hardening. Delivery-action tests use the captured manual-context factory. UI and Identity
TypeScript checks pass; actual UI discovery is154 (main150 plus these four proposed cases).
The official Phase1 UI selection remains108 all-in-one/109 split through the gate parser.
These checks do not establish invitation delivery, runtime work progression or spec approval.

## Review closure refresh — 2026-11-03

Integrated main4196c92 (official execution seals255 and status256). Current discovery is
Identity144 and UI158; Phase1 selections remain Identity121 and UI108/109. The implemented
milestone explicitly excludes the new p2/17 UI cases while preserving its frozen identity
snapshot. Shared UI setup credential capture is already implemented; the new setup canary
protects its import/issuance boundary. These are tooling checks, not provision/mail proofs.
The [concrete security review packet](17-security-review-contract.md) now supplies policy
admission, sealed envelope, fault ownership and the consolidated Q1/Q2/Q3 decision table.

Credential provenance is independent of Q3: propagate verified initiating credentialKind
into the canonical creation trigger. A PAT-origin runtime provision commits the ordinary
provision/reference but terminates identity work as SUPPRESSED_INELIGIBLE/PAT_ORIGIN,
without link/intent/Notify. Neither first-admin origin nor an absent actor/amr upgrades it to
OIDC. Trusted noninteractive provisioning must have an explicitly authenticated producer;
unknown provenance is quarantined, not silently admitted. Offline bootstrap remains excluded.

Security follow-up discovery on this branch: Identity146 total, including23 p2/17 cases;
with the four proposed UI cases the slice has27 cases. The earlier144 count above is a
historical refresh, not the current discovery result. Identity TypeScript and diff checks
pass; no new invitation runtime or F14/F15 execution is claimed.

CI count correction: the official Identity catalog excludes the separate direct-login-off
case, so its `p1.yaml` discovery count is145 (146 total discovery minus that one case).
Actual official count validation passes with Phase1 eligible121/121 unchanged; named
milestone count validation also passes against the existing exact frozen case identities.
Current main dfbbea7 is merged; no frozen snapshot or eligibility selector was changed by
this correction. These remain tooling results, not runtime invitation evidence.
