# P6.03 — Sandboxes (security)

> **Status:** ✅ Built 2026-11-20: kelta-io/kn-dev#724, merged after Craig's review (security). Craig decided §5 Q1–Q3 on 2026-11-19, as recommended; §10 lists what the code PR changed in this spec. Craig approved the Phase 6 slice list on
> 2026-11-19, with Q2–Q4 as recommended (`README.md` → Decisions). Q1 there (which tenants move
> first) is open; sandboxes are wave 1. **Security slice**: the reviewer bot reviewed this spec on
> kelta-io/kn-dev#694, and §9 answers each finding. Its code PRs create a tenant and its first
> admin from a tenant admin's request and act in a second tenant, so they touch security paths:
> kn-core's sandbox provisioning and owner evidence, the shared routability function in
> kn-sdk-rust (§7 → Security paths: new entries in `.github/security-paths.yaml`, added by the PR
> that adds or first changes the files), `core-authz`, and kn-edge and kn-identity (listed whole).
> They wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-sdk-rust, kn-edge, kn-identity, kn-shell, kn-cli, kn-dev
> (monorepo directories) · **Extractor session:** p6/03 extraction, 2026-11-19 · **Implementer
> session:** a later session, not this one.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` (checkout
> `~/GitHub/emf`; the sandbox files are unchanged at `59f778dc9`). Trust the code at that SHA over
> any doc. It shows what users need done, not how Kelta Next does it.

Reference prefixes: W = `kelta-worker/src/main/java/io/kelta/worker`, M =
`kelta-worker/src/main/resources/db/migration`. Kelta Next prefixes: CT =
`kn-core/crates/core-tenancy/src`, KC = `kn-core/crates/kn-core/src`, P = `kn-protocol/`.

## 1. Scope

Inventory row: `environments.sandboxes`. The two `later` rows `environments.promotions` and
`environments.snapshots-diff` are done by the git workflow (`README.md` → Cut or merged) and get
nothing here.

A tenant admin creates a **sandbox**: a child tenant whose configuration is a copy of the parent's
config tree, made by plan and apply. The admin who asked becomes the sandbox's **owner**: they are
invited to it as its first admin, set a password of their own there, and change the sandbox
freely. Later the owner **refreshes** it: the parent's current tree is planned onto the sandbox,
the plan is shown, and only a confirmed plan applies. When it is no longer needed an admin
**archives** it: the sandbox tenant is decommissioned and its slug stays taken. Moving a change
from a sandbox to the parent is the git workflow (design call 10): export the sandbox, open a pull
request, and CI plans and applies it to the parent (specs p2/37, p3/15).

A sandbox holds **no records, no users and no secrets** of its parent. Its only user at creation
is the invited admin. Its credentials exist by name with no secret value.

The slice adds:

- the core permission `MANAGE_SANDBOXES` (kn-environments is core, no module: `README.md` →
  Each module), granted to the System Administrator profile by the core package;
- the kernel collection `sandboxes` in the parent, read-only to the records API, and the routes
  `/api/admin/sandboxes/**` that change it;
- the job types `core.sandboxes.provision` and `core.sandboxes.archive`, which nothing can
  schedule;
- sandbox provisioning in core-tenancy: the one code path that creates a tenant for a tenant
  admin, reachable only through a typed capability (→ Isolation);
- the owner evidence: the one way core acts as a sandbox user for a parent caller (→ Owner);
- the quota `quota.max-sandboxes`, the settings `sandboxes.excluded-types` and
  `sandboxes.excluded-settings`, and the setting definition flag `sandboxInherit`;
- a scoped `full` plan in spec p2/31's engine (C18);
- the schema annotation `x-kn-principal-email` and the copy's principal rebinding;
- routability through the parent, decided by one shared function in core, kn-edge and kn-identity;
- the seeded setup page `core.sandboxes`, and `kelta sandbox …` in kn-cli (spec p5 → Rows moved out).

Black-box cases: `acceptance/config/tests/sandboxes.spec.ts` (the lifecycle through the parent's
API) and `acceptance/auth/tests/sandbox-admin.spec.ts` (the invitation, the owner's first sign-in
and what the sandbox holds), both `forSlice('p6/03')`: drafts that typecheck and list. Routes,
attribute names and error codes are this spec's; the implementer may correct a case in the slice's
PR with the spec. They join the Phase 6 gate through slice 11.

### Terms

| Term | Meaning |
|---|---|
| parent | The tenant a sandbox was created from. Its tenant row has no `parent_tenant_id`. |
| sandbox | A tenant whose `parent_tenant_id` names its parent (spec p1/06 → Tables). A sandbox has no sandboxes (R4). |
| sandbox row | The parent's `sandboxes` record of one sandbox: its name, slug, tenant id, status, owner and history. Parent data, never in the parent's tree. |
| owner | The pair (`requestedBy`, `adminUserId`) on the sandbox row: the parent user who created the sandbox, and the first admin provisioning created for them in the sandbox. Both are user ids, written once by provisioning and never changed; no email is ever matched (C6). |
| owner evidence | `SandboxOwnerEvidence`, the request evidence core builds to act in the sandbox as `adminUserId` for the owner (→ Owner). The only cross-tenant evidence in the slice. |
| copy | The tree a create or a refresh plans onto the sandbox: the parent's export (spec p2/20) made by the owner, without the excluded types and setting keys (C10), after principal rebinding (C11). |
| first admin | The user provisioning creates in the sandbox: the owner's email, names and the profile `tenancy.admin-profile` (spec p1/06 C8). |
| `SandboxRequest`, `SandboxTarget` | The typed capabilities of §1 → Isolation. Only core-tenancy's `sandboxes` module constructs them, from a sandbox row read in the parent's `TenantTx`. |

### The `sandboxes` collection

A kernel collection in core's package (spec p1/03 → Kernel), tenant-scoped, `readOnly` for API
callers (spec p1/03 R4): the records API serves its reads to holders of `MANAGE_SANDBOXES` and
refuses its writes; only the routes below and the two job handlers write it, as trusted writes.
It is not an in-tree type (spec p2/08 → Tree membership): a sandbox row is parent data and never
travels in an export, a bundle or a copy. Its rows are never deleted.

| Attribute | Type | Rule |
|---|---|---|
| `name` | string | Required. `^[a-z][a-z0-9-]*[a-z0-9]$`, no `--`, 2 to `61 − len(parent slug)` characters, so the whole slug is at most 63 (R5). Unique in the tenant across every status, archived included (R7). Immutable. |
| `description` | string or null | ≤ 500 characters. The only attribute `PATCH` changes. |
| `slug` | string | Set by the server: `<parent slug>--<name>`. The sandbox tenant's slug (C3). |
| `sandboxTenantId` | uuid | Set by the server at create (UUIDv7), before the tenant exists. |
| `copyConfig` | boolean | Set at create, default `true`. `false` makes a sandbox that holds only the core package (C9). |
| `status` | enum | `PROVISIONING`, `ACTIVE`, `FAILED`, `ARCHIVING`, `ARCHIVED` (→ Lifecycle). |
| `failure` | object or null | `{code, detail}` of the last failed step: a code of §7's list and a bounded detail with no config content, value, email or token. Cleared by the next success. |
| `requestedBy` | uuid | The owner's parent user (a reference to `users`). |
| `adminUserId` | uuid or null | The owner's sandbox user, set when provisioning commits. |
| `lastAppliedAt`, `lastApplyId` | timestamp, uuid, or null | The last copy that committed in the sandbox: its time and the sandbox's `config-applies` id (spec p2/31 R39). |
| `archivedAt`, `archivedBy` | timestamp, uuid, or null | `archivedBy` is the caller, set when the archive is requested; `archivedAt` is set when it commits. |

Two server-only fields are never served and never in an event: `runToken` (a random 256-bit value
the route that enqueues a run writes, and the run must present; B5) and `initiator` (the create
request's verified OIDC initiator of spec p2/17, kept for the provision run).

The record-change events of spec p1/05 carry every served write of a row, so a flow of the parent
can start on a sandbox becoming `ACTIVE` or `FAILED` (→ Events).

### Lifecycle

```
POST create ──► PROVISIONING ──job──► ACTIVE ◄──── refresh (plan, then apply)
                     │                  │  ▲
                     └──job fails──► FAILED ┘ (a refresh that commits)
ACTIVE or FAILED ── POST archive ──► ARCHIVING ──job──► ARCHIVED (terminal; slug kept)
```

`FAILED` means the last create step or copy did not commit. A `FAILED` sandbox whose tenant exists
can be refreshed (a committed refresh makes it `ACTIVE`) or archived. A `FAILED` sandbox whose
tenant was never created can only be archived, which marks the row `ARCHIVED` with nothing to
decommission.

### Routes

All under the parent's tenant base, JSON:API 1.1 (CLAUDE.md rule 2), resource type `sandboxes`
unless named. Every route needs a current, `ACTIVE`, `INTERNAL` caller of a routable tenant who
holds `MANAGE_SANDBOXES` (R1). Every `POST`, `PATCH` and `DELETE` also needs `amr` `oidc`, a
signed-in session: a PAT, a delegated, service or app token is `403 SANDBOX_NEEDS_SESSION` (C7).
Every answer is `Cache-Control: no-store`.

| Method | Path | Does |
|---|---|---|
| GET | `/api/admin/sandboxes` | The rows, newest first; `filter[status][eq]`, `page[number]`, `page[size]`. Also served read-only at `/api/sandboxes` by the records API, for the seeded list view. |
| GET | `/api/admin/sandboxes/{id}` | One row, or `404`. |
| POST | `/api/admin/sandboxes` | Create (→ Create). `201` with the row, `status: PROVISIONING`. |
| PATCH | `/api/admin/sandboxes/{id}` | `description` only. Any other attribute is `400 immutable` at its pointer. |
| POST | `/api/admin/sandboxes/{id}/refresh-plans` | The plan of a refresh, type `sandbox-refresh-plans`; the owner only; writes nothing (→ Refresh). `200`. |
| POST | `/api/admin/sandboxes/{id}/refreshes` | Applies a refresh whose plan the owner saw, type `sandbox-refreshes` (→ Refresh). `200` with the apply's result. |
| POST | `/api/admin/sandboxes/{id}/archives` | Archive, type `sandbox-archives` (→ Archive). `202` with the row, `status: ARCHIVING`. |
| DELETE | `/api/admin/sandboxes/{id}` | `405`: a sandbox is archived, never deleted. |

### Create

`POST /api/admin/sandboxes` with `name`, optional `description` and optional `copyConfig`.

**The request**, one `TenantTx` of the parent:

1. Admission (R1) and the session rule (C7), before the body is read past its type.
2. The parent is not a sandbox: a caller in a sandbox gets `409 SANDBOX_OF_SANDBOX` (R4).
3. Validation (R5, R6): the name's pattern and length, the derived slug against the kernel slug
   rules and the reserved slugs (`Provisioner::reserved_slugs`, spec p1/06 C6), a name used by any
   row of the tenant (`409 unique` at `/data/attributes/name`, `meta.conflicting` `{id, name,
   status}`, R7), and a slug any tenant already holds, read from the tenant registry (`409 unique`
   at `/data/attributes/name`, with no `meta`).
4. The quota `quota.max-sandboxes` (C8), through the write pipeline's quota stage (spec p2/06):
   `409 QUOTA_EXCEEDED` past the limit.
5. A trusted insert of the row: `status: PROVISIONING`, a new `sandboxTenantId`, the slug,
   `requestedBy`, a new `runToken`, and `initiator` from the request's verified assertion (spec
   p2/17: `OIDC` with the caller's tenant and user). Neither comes from a body.
6. In the same transaction, the enqueue of one `core.sandboxes.provision` run (spec p3/01) whose
   parameters are `{sandboxId, runToken}`.
7. Commit. `201` with the row.

**The provision run** (`core.sandboxes.provision`, `runsAs: user`, the requester; spec p3/01 C16;
`scopes: []`, so no `scheduled-jobs` row can name it, and it is run only by this enqueue; B5). Each
step is idempotent, so a retried or resumed run finishes the create and never makes a second
tenant or a second admin:

1. **Parent, `TenantTx`, as the requester.** Re-read the row. The run does nothing unless the row
   is `PROVISIONING` and its `runToken` equals the run's. Re-check the requester's admission (R1);
   a requester who lost it fails the run `SANDBOX_REQUESTER_REVOKED`. Read the parent's tier and
   its tenant-scope values of every setting definition flagged `sandboxInherit` (C4). When
   `copyConfig`, export the parent's tree as the requester (spec p2/20), without the excluded
   types and keys (C10); an export the requester cannot see whole fails the run
   `EXPORT_INCOMPLETE_VISIBILITY` (spec p2/31 R11). Construct the `SandboxRequest` from the row.
2. **`PlatformTx` labelled `sandbox-provision`.** `Provisioner::provision_sandbox(tx, request)`
   (→ Isolation). When a tenant with `sandboxTenantId` exists and its parent is this parent, the
   step is done. Else, as spec p1/06's create steps 1–6 with these values: the id is
   `sandboxTenantId`, the slug the row's, the name `<parent name> (<sandbox name>)`, the edition
   the parent's tier, `parent_tenant_id` the parent, the first admin the requester's email, first
   and last name, `userType: INTERNAL`, `status: ACTIVE`, no credential. The provisioning
   transaction commits the first-admin invitation trigger when `copyConfig` is false. With an
   initial copy, it instead commits the immutable first-admin invitation authority (the same
   single operation id, original generation and trusted `initiator`, bound to the sandbox, the
   parent row and the run). It writes the inherited values
   as the sandbox's tenant-scope values (C4). Its actor is
   `Actor::Platform(PlatformWriter::SANDBOX_PROVISION)`. Events: `ConfigChanged` `created` on
   `kn.config.tenants.changed.<sandbox id>`, the package install's, the admin's record events, the
   platform audit event `tenant.created` (→ Events). One `security` log line (spec p1/06 →
   Security log). A slug another tenant took since the request fails the run `unique`.
3. **Parent, `TenantTx`.** The row's `adminUserId` is set; from here the owner exists.
4. **Sandbox, `TenantTx`, with the owner evidence** (when `copyConfig`). Plan the copy as a scoped
   `full` plan (C18) and apply it (spec p2/31 R29–R37). Consent is C12's, decided in this
   transaction under the tenant guard. A sandbox whose `config-applies` holds a committed row whose
   request id is this run's id has its copy already and skips the step (N3). A refused or
   unconverged apply fails the run with the apply's error code (`PLAN_BLOCKED`,
   `ITEM_NOT_WRITABLE`, `APPLY_NOT_CONVERGED`, `DESTRUCTIVE_NOT_ALLOWED`, …), and the sandbox keeps
   the core package only. Under the same exclusive metadata guard, capture the original
   invitation authority before any copy writes. Finalize its normal P2/17 receipt and outbox
   trigger in the transaction that commits the initial copy (including an empty plan), using the
   post-copy subject generation. The original user and grant epochs, profile assignment, tenant
   incarnation, recipient and eligibility must still match. A previously completed receipt is
   never repeated.
5. **Parent, `TenantTx`.** The row becomes `ACTIVE` with `lastAppliedAt` and `lastApplyId`;
   `failure` is cleared. The audit event `sandbox.created`.

A run that fails after its retries (the job type's `retry`: 2 attempts, 60 s backoff; timeout 900
s) writes, in a last parent `TenantTx`, `status: FAILED` and `failure` from the failing step, and
the audit event `sandbox.failed`. A failure in step 4 leaves the tenant and its invited admin in
place, so the owner can sign in and a refresh can retry the copy (R15). On a terminal initial-copy
failure, the parent transaction enqueues the unschedulable `core.sandboxes.first-admin` job. It
reads the failed parent row and still-eligible requester, then in a separate labelled provisioning
transaction finalizes the initial authority only if the target generation is still exactly the
original one. A stale authority cannot be finalized. The usual lost or stale link recovery remains
available.

### Owner

Every write in the sandbox on a parent caller's behalf acts as the owner's sandbox user
(`adminUserId`), and only the owner can ask for one (C6). A refresh route checks, in the parent's
`TenantTx`, that the caller's user id is the row's `requestedBy`; anyone else, a second admin with
`MANAGE_SANDBOXES` included, is `403 SANDBOX_OWNER_REQUIRED`. Ids never change, so renaming an
email in either tenant moves nothing (B1).

`SandboxOwnerEvidence` (core-tenancy `sandboxes`) is the `UserAuthorization` of the write
(`core-metadata/src/actor.rs`): a type with private fields whose only constructor takes a
`SandboxTarget` and the parent caller's verified evidence:

- `tenant()` is the sandbox and `user()` is `adminUserId`. The sandbox user must be `ACTIVE` and
  `INTERNAL`, read in the sandbox's `TenantTx` (else `403 SANDBOX_OWNER_INACTIVE`).
- `amr()` is the parent caller's `amr`, which the session rule makes `oidc` on every route (C7).
  For the provision run it is `oidc` from the row's `initiator`, whose request was an OIDC
  session. Nothing else can make it.
- `platform_admin()` is always false.
- The permissions are pinned from the sandbox's compiled bundle for `adminUserId`'s profile at
  admission, with the sandbox's authorization revision, as `begin_write` pins them (spec p2/31
  R30).
- The write's request evidence records the parent caller's tenant and user, so the sandbox's
  history and `config-applies` row name `adminUserId` and say the write came from the parent
  (`origin: sandbox-owner`); `createdBy` and `updatedBy` stay the sandbox user (actor.rs `stamp`).

The owner is one person holding two accounts, one per tenant. The parent account's session proves
who asks; the sandbox account's grants decide what may be written. A sandbox admin who lowers
`adminUserId`'s profile limits what a refresh can write, and one who deactivates it stops refreshes.
The parent caller never acts in the sandbox with the parent's authority, and the sandbox user never
reads the parent.

### Refresh

A refresh is a plan of the parent's current tree onto the sandbox. The owner sees the plan before
anything applies (R13). Both routes need the sandbox `ACTIVE` or `FAILED` with its tenant created
(else `409 SANDBOX_BUSY` while `PROVISIONING` or `ARCHIVING`, `409 SANDBOX_ARCHIVED` when
archived, `409 SANDBOX_NOT_PROVISIONED` when `FAILED` before provisioning committed).

**`POST …/refresh-plans`**, attributes none:

1. Parent `TenantTx`, as the caller: admission (R1), the session rule, the owner check, then the
   export of the copy (C10), with the caller's export authority (spec p2/20 R8): `403
   EXPORT_INCOMPLETE_VISIBILITY` when the caller cannot see the parent's tree whole.
2. Sandbox `TenantTx`, with the owner evidence: principal rebinding (C11) and the scoped `full`
   plan (C18), with spec p2/31 R11's plan admission for `adminUserId`.
3. The answer is spec p2/31's plan document (steps, cascades, `access`, `destructive`,
   `selfLockout`, `unwritable`, `digest`, `touchesAdministrators`) with type
   `sandbox-refresh-plans`, plus `rebound` (C11: `{type, key, path}` per rebound value, `path` a
   JSON pointer into the item; no value), `excludedTypes` and `excludedSettings` (the copy's
   `sandboxes.excluded-settings` plus every `sandboxInherit` key, C4: the platform writes those,
   so a refresh neither compares nor binds them). Nothing is written in either tenant.

**`POST …/refreshes`** with `planDigest`, `touchesAdministrators` and `allowDestructive`
(default `false`), as spec p2/31 R29:

1. Parent `TenantTx`: admission, the session rule, the owner check, then the export of the copy
   again.
2. Sandbox `TenantTx`, as the typed platform writer `SANDBOX_LIMITS`: the parent's tier and
   inherited values again (C4), so a raised parent limit reaches the sandbox before its plan.
   Idempotent; it commits on its own.
3. Sandbox `TenantTx`, with the owner evidence. Under the tenant guard, the sandbox tenant's
   status is read again: anything but `ACTIVE` is `409 SANDBOX_ARCHIVED` and nothing is written
   (S5). Then rebinding and spec p2/31's apply (R30–R37). The digest binds the parent's tree, the
   exclusions and the sandbox's state: a change to any of them since the plan is `409 PLAN_STALE`
   with `meta.currentPlanDigest` (spec p2/31 R31). Destructive steps need `allowDestructive`
   (R18 there).
4. Parent `TenantTx`: when the row is still `ACTIVE` or `FAILED`, its `lastAppliedAt` and
   `lastApplyId`; a `FAILED` row becomes `ACTIVE` and `failure` is cleared. The audit event
   `sandbox.refreshed`. A row that became `ARCHIVING` meanwhile is left alone.

The answer is the sandbox's `config-applies` result (spec p2/31 R39) with type
`sandbox-refreshes`. Step 4 failing after step 3 committed leaves the row's `lastApplyId` behind;
the next plan of the same parent tree is empty, and a later refresh writes it.

A refresh removes in the sandbox what the parent does not have, among the copied types: the
sandbox's own changes. The plan lists each one as a destructive `delete`, `reset` or `replace`, so
nothing is lost without the owner's consent. A change worth keeping goes to the parent by git first.

### Archive

`POST …/archives`, attributes none. Any holder of `MANAGE_SANDBOXES` with a session may archive.
Parent `TenantTx`: admission, the session rule, the row `ACTIVE` or `FAILED` (`409 SANDBOX_BUSY`
while `PROVISIONING` or `ARCHIVING`; `409 SANDBOX_ARCHIVED` when archived), then `status:
ARCHIVING`, a new `runToken`, and the enqueue of one `core.sandboxes.archive` run (`runsAs: user`,
the caller; `scopes: []`) with `{sandboxId, runToken}`. `202` with the row.

The run, idempotent:

1. Parent `TenantTx`: re-read the row. The run does nothing unless the row is `ARCHIVING` and its
   `runToken` equals the run's. Construct a `SandboxTarget`.
2. Sandbox `TenantTx`, as the typed platform writer `SANDBOX_LIFECYCLE`, holding the sandbox's
   tenant guard exclusive (spec p2/20 annex §2), so an apply in flight finishes first: spec p1/06's
   status write to `DECOMMISSIONED`, with its `ConfigChanged` and `security` log line. A tenant
   already `DECOMMISSIONED` is done. No sandbox user holds a platform-admin grant (C19), so
   `LAST_PLATFORM_ADMIN` cannot refuse it.
3. Parent `TenantTx`: `status: ARCHIVED`, `archivedAt`, and the audit event `sandbox.archived`
   (`archivedBy` was written with `ARCHIVING`).

Archive keeps the slug (R10): the decommissioned tenant row stays, so no tenant can take the slug,
and no plain tenant can take a `--` slug at all (C20), so a stale link to a sandbox never reaches
someone else's tenant. The sandbox's data stays in the database until a later platform job deletes
tenants (spec p1/06 → Not in this slice).

### Invitation and first sign-in

Provisioning invites the first admin. Craig approved the initial-copy finalization amendment on
2026-12-30. An initial copy can change profile permissions and thereby the subject generation.
The only creation authority is recorded with the provisioned user; its single invitation is
finalized after the initial copy commits, or after terminal failure against the original
generation. The existing Identity delivery and redemption fences apply to the resulting receipt.
The mail goes to the owner's own address, because the first
admin's email is the owner's. The link is the sandbox issuer's claim page, where the owner sets the
sandbox's first password (spec p2/17 R4); nothing is shown in the create answer.

A lost mail or an expired link needs no route of its own. The sandbox keeps the core package's
`password` sign-in method (C10), and spec p5/03 makes a user without a password recoverable: the
owner uses "Forgot password?" on the sandbox's sign-in page, and the mailed link sets the first
password (p5/03 R5). The expired claim page already links there. So the platform keeps one
cross-tenant credential rule: only a platform admin issues one into another tenant (spec p2/17 R1).

### Isolation (CLAUDE.md rule 4)

No transaction of this slice spans two tenants, and there is no "run as platform" helper:

| Step | Transaction | Actor |
|---|---|---|
| request, row writes, enqueue, export | the parent's `TenantTx` | the caller or the requester (`Actor::User`) |
| tenant row, core package, first admin, its invitation trigger, inherited values | one `PlatformTx` labelled `sandbox-provision` | `Actor::Platform(PlatformWriter::SANDBOX_PROVISION)` |
| copy plan and apply | the sandbox's `TenantTx` | `Actor::User` of the sandbox (`adminUserId`), with `SandboxOwnerEvidence` |
| tier and inherited values at refresh | the sandbox's `TenantTx` | `PlatformWriter::SANDBOX_LIMITS` |
| decommission | the sandbox's `TenantTx` | `PlatformWriter::SANDBOX_LIFECYCLE` |

The provisioning `PlatformTx` is spec p1/06's provisioning transaction with one more entry point.
It writes only the new tenant: its row, its package, its first admin and its inherited values.
`provision_sandbox` takes a `SandboxRequest`, a type with private fields whose only constructor
reads a committed `PROVISIONING` row with a matching `runToken` in the parent's `TenantTx` and
carries the parent id, the row's `sandboxTenantId`, slug, name and requester, the parent's tier,
its inherited values and the initiator. No HTTP body reaches it. `POST /api/admin/tenants` still
ignores `parentTenantId` (spec p1/06 → Create) and refuses a `--` slug (C20).

The three platform writers are spec p2/24 writers, each admitted for one effect only:
`SANDBOX_PROVISION` writes nothing outside the provisioning transaction; `SANDBOX_LIMITS` writes
only `setting-values` of `sandboxInherit` definitions and the tenant's edition; `SANDBOX_LIFECYCLE`
writes only the tenant's status to `DECOMMISSIONED`. The latter two, and the owner evidence, take a
`SandboxTarget`, constructed the same way from a row whose tenant's registry entry names this
parent, so no code can point them at a tenant that is not this parent's sandbox.

Every copied item is written through the write pipeline with the owner evidence, as spec p2/31 R33
requires: access, validation, quota, effect, history and events all run.

### Routability

A sandbox is routable only while its own status is `ACTIVE` **and** its parent is routable (C5).
Today each service decides alone: `TenantStatus::is_routable(self)` in kn-sdk-rust
(`kn-service/src/tenancy.rs`), core's registry (`core-tenancy/src/registry.rs`), kn-edge's tenant
table (`kn-edge-core/src/tenant.rs`) and kn-identity's core client (`kn-identity/src/core_client.rs`,
`status == "ACTIVE"`). The slice makes one function, `kn_service::tenancy::routable(entry,
parent)`, over registry entries that carry `parentTenantId`, and all three services call it. The
internal tenant read (`P/openapi/internal/tenancy.yaml`) gains `parentTenantId`.

A parent status change writes nothing to its sandboxes, but its transaction also emits a derived
`ConfigChanged` `updated` on `kn.config.tenants.changed.<sandbox id>` for each sandbox. The edge's,
core's and kn-identity's caches then re-decide, and kn-identity's tenant sweep ends the sandbox's
sessions and refresh grants as for any suspended tenant (spec p1/09b → Ending access). They answer
again when the parent does.

### The setup page and the CLI

- **Setup page.** The seeded view `core.sandboxes` (route `/setup/sandboxes`, setup category
  `environments`) places the setup block `kn.sandboxes` (kn-shell's component catalog), in the
  setup micro-frontend like the other admin pages (it is metadata, reconfigurable like any view).
  The block lists `sandboxes` newest first and holds **New sandbox** (a form of `name`,
  `description`, `copyConfig`), **Refresh** (shown to the owner: the block compares the row's
  `requestedBy` with `GET /api/me`) and **Archive** (a confirm dialog naming the slug). **Refresh**
  posts `refresh-plans`, shows the plan with the packages page's plan rendering (spec p2/36: the
  steps, the destructive tick, the access section, `rebound`; the component moved to
  `blocks/pages/packages/PlanView.tsx` so both share it) and posts `refreshes` with the plan's
  digest. A stale apply shows the new plan. The page and the block load only in the
  setup bundle (a non-admin browser never loads them). The list shows `failure.code` with its
  catalog message.
- **CLI** (kn-cli, binary `kelta`; spec p5 → Rows moved out moved `sandbox *` here). API calls
  with the profile's OAuth session (spec p5/19 C1); a PAT profile is refused by the server (C7).
  The commands are kn-cli's own (`kn-cli/docs/commands.md`); there is no `P/cli/` contract file:
  - `kelta sandbox list [--status S]`, `kelta sandbox show <name>`;
  - `kelta sandbox create <name> [--description D] [--empty] [--wait]`: `--wait` polls the row
    until `ACTIVE` or `FAILED` within `--timeout` (default 900 s), exit 0 or 1; a row that turns
    `ARCHIVING` during the wait exits 1;
  - `kelta sandbox refresh <name> [--plan-only] [--allow-destructive] [--yes]`: prints the plan as
    `kelta config plan` does; applies only with `--yes`, or after the person types `y` or `yes`
    on a terminal; a stale plan (`409 PLAN_STALE`) exits 1 with the new plan printed (CLI code
    `REFRESH_PLAN_STALE`);
  - `kelta sandbox archive <name> [--yes]`.

  `kn promote …` is not built: promotion is `kn config export` from the sandbox, a pull request,
  and CI's apply (`README.md` → Cut or merged).

### Events

| Event | Where | When |
|---|---|---|
| record-change events of `sandboxes` (spec p1/05) | the parent's tenant subjects | every row write: create, status, refresh, archive (no server-only field) |
| `ConfigChanged` on `kn.config.tenants.changed.<sandbox id>` | platform | the sandbox tenant is created; its status changes; its parent's status changes (derived) |
| audit `tenant.created` (platform scope) | `KN_AUDIT` | provisioning commits; actor `Actor::Platform(SANDBOX_PROVISION)`, rendered `actor.type: system`; details `{parentTenantId}` |
| audit `sandbox.created`, `sandbox.failed`, `sandbox.refreshed`, `sandbox.archived` (tenant scope, `audit: true` rows of the `event-types` catalog) | `KN_AUDIT`, the parent | each step above; actor the caller or requester; target `{type: tenant, id: <sandbox id>, name: <slug>}`; details `{sandboxId}`, plus `applyId` on `sandbox.refreshed` and `failureCode` on `sandbox.failed` |
| the sandbox's own `config-applies` row, history and record events | the sandbox | each committed copy, naming `adminUserId`, `origin: sandbox-owner` |

Every event goes through the outbox in its transaction (rule 8). No event carries config content,
an email or a token.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Every sandbox route needs `MANAGE_SANDBOXES` on the caller's profile; a caller without it is `403` before any lookup; anonymous is `401`. | `W/controller/EnvironmentController.java:39`, `:322-333`; M `V1__baseline.sql:3483` (granted to the admin profile only) |
| R2 | A sandbox is a real tenant linked to its parent by `parent_tenant_id`; the parent comes from the caller's tenant, never from a body. | `W/service/SandboxProvisioningService.java` class doc, `:96-104`; `V1__baseline.sql:2551` |
| R3 | A create copies the parent's configuration into the new tenant; a sandbox may instead be created with no copy. | `SandboxProvisioningService.java:189`, `:192-240`; `EnvironmentController.java:90-118` (`cloneMetadata`) |
| R4 | No sandbox of a sandbox. | `SandboxProvisioningService.java:124` |
| R5 | The sandbox's slug is the parent's slug, `--`, and the name; the whole slug obeys the tenant slug rule (≤ 63 characters), and a name that does not fit is refused with a pointer to `name`. | `SandboxProvisioningService.java:129-136`, `SLUG_PATTERN` |
| R6 | A slug another tenant holds is refused. | `SandboxProvisioningService.java:496-517` (`rejectSlugInUse`) |
| R7 | Names are unique in the tenant across every status, archived included; the refusal is `409` with a pointer to `name` and names the conflicting sandbox's id, name and status. | `SandboxProvisioningService.java:456-469`; `EnvironmentController.java:125-143` |
| R8 | The sandbox inherits the parent's edition and the limits its copy needs. | `SandboxProvisioningService.java:149-151` |
| R9 | The requesting admin gets a working admin account in the sandbox. | `SandboxProvisioningService.java:165-201` (`hardenSandboxAdmin`) |
| R10 | Archive decommissions the sandbox tenant and keeps its row, so its slug stays taken; the sandbox is listed as archived. | `SandboxProvisioningService.java:314-322`, `:443-447`; spec p1/06 R10 |
| R11 | A refresh replaces the sandbox's configuration with the parent's current configuration. | `SandboxProvisioningService.java:294-312` (`OVERWRITE`) |
| R12 | A failed copy marks the sandbox failed and records what failed, without config content. | `SandboxProvisioningService.java:230-259`, `:609-622` |
| R13 | Lifecycle changes are published as events: created, copied, copy failed, refreshing, archived. | `SandboxProvisioningService.java:624-636` (`environment.changed`) |
| R14 | List and get return only the caller's tenant's sandboxes; another tenant's id is `404`. | `EnvironmentController.java:59-80` (`findByIdAndTenant`) |
| R15 | The copy runs after the create answers, so a large tenant does not hold the request. | `SandboxProvisioningService.java:204-212` (`@Async`), `EnvironmentController.java:113` (`202`) |
| R16 | Records, users and secrets of the parent are never copied; credentials travel by name only. | `PackageService.java:69-93` (`exportAllOptions`: config ids only); spec p2/20 R1, R7 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The copy is the config tree, by plan and apply** (design call 10). The parent's export (spec p2/20) is planned onto the sandbox and applied in one transaction through the write pipeline (spec p2/31). Today: a package export imported with `OVERWRITE`, item by item, async, with per-item failures. Every in-tree type travels, profiles and grants included, except the exclusions (C10); today's export list was fixed in code (`exportAllOptions`). | yes | One config format and one engine (memory: tenant config is code). A half-copied sandbox cannot happen. |
| C2 | **The requesting admin is invited; no one-time password** (`README.md` row 03). The first admin is the requester's own email, invited by spec p2/17's first-admin trigger, and sets a password on the sandbox's claim page. A lost link is spec p5/03's "Forgot password?". Today: an admin `<slug>-admin` with a placeholder address and a random password returned once in the create answer. | yes | A password in a JSON answer reaches logs, terminals and scripts. The invite is the platform's one first-access path, with its expiry and single use. |
| C3 | **The name is the slug suffix, refused rather than normalized.** `name` must already be lower-case letters, digits and single hyphens; `description` is the free text. Today the name was free text, normalized into the slug, so two names could map to one slug (`rejectSlugInUse`). | yes | One value, one meaning; no hidden collision. |
| C4 | **Inherited limits are data: the setting definition flag `sandboxInherit`** (spec p1/04 Definition contract). A tenant-scope value of a flagged definition is copied from the parent at create and at every refresh by a typed platform writer; every other value in the sandbox is its tier's default. Seeded on `quota.max-collections` and `quota.max-fields-per-collection`, the protected limits a copy of the parent's collections needs. Protected values never travel in a tree (spec p2/31 R14), so without the flag a parent with a raised `quota.max-collections` could not copy. Per-tenant allowances (`quota.api-calls-per-day`, audit storage, request concurrency, …) are not flagged, so sandboxes do not multiply them, and no future protected value crosses unless its definition says so. Today `edition`, `settings` and `limits` were all copied once at create. | yes | R8, kept for the life of the sandbox, as data (rule 1). |
| C5 | **A sandbox is routable only while its parent is**, decided by one shared function in core, kn-edge and kn-identity, with a derived `ConfigChanged` per sandbox (→ Routability). Today a suspended parent's sandboxes kept answering. | yes | A sandbox is part of its parent's account. No cascade of status writes. |
| C6 | **Only the owner refreshes, and every write in the sandbox is the owner's sandbox user** (→ Owner). The owner is two user ids bound at provisioning, never an email match. Another parent admin is `403 SANDBOX_OWNER_REQUIRED` (§5 Q3). Today the clone ran with no sandbox principal at all. | yes | A real principal with real authority in each tenant: the parent session to ask and read, the sandbox grants to write. No platform actor writes config (spec p2/31 R33), and a parent admin who can edit emails cannot borrow another admin's sandbox account. |
| C7 | **Sandbox writes need a signed-in session.** Every `POST`, `PATCH` and `DELETE` needs `amr` `oidc`; a PAT, delegated, service or app token is `403 SANDBOX_NEEDS_SESSION`. `refresh-plans` is included: it exports the parent's tree into a second tenant's plan. Reads take a PAT. | yes | A create issues a credential to a new admin (spec p2/01 C2: a PAT never issues credentials), a refresh writes in a second tenant, and the owner evidence carries the caller's `amr` into the sandbox. kn-cli signs in with OAuth (spec p5/19 C1), so the CLI is unaffected. |
| C8 | **A quota: `quota.max-sandboxes`** (spec p2/06 → Seeded definitions): owner `core`, category `quota`, exposure `admin`, `protected: true`, scopes P T N, `count` `sandboxes` where `status` ∈ [`PROVISIONING`, `ACTIVE`, `FAILED`, `ARCHIVING`]. Default 3; tier values FREE 0, PROFESSIONAL 3, ENTERPRISE 10, UNLIMITED `null` (§5 Q2). Today there was no limit. | yes | Each sandbox is a tenant with its own storage; rule 1 makes its limit data. |
| C9 | **An empty sandbox can be refreshed.** `copyConfig: false` skips the copy; a later refresh shows the whole parent tree as creates and applies it like any refresh. Today `EMPTY_SANDBOX_REFRESH` refused it. | yes | The plan is shown first, so nothing arrives unseen; the refusal guarded against a blind overwrite that no longer exists. |
| C10 | **Exclusions are settings.** `sandboxes.excluded-types` (an array of config type names, default `["auth-methods"]`) and `sandboxes.excluded-settings` (an array of setting keys, default `["config.managed-by-git"]`); both owner `core`, exposure `admin`, scopes P T, `writePermission: CUSTOMIZE_APPLICATION`. The copy leaves out every item of an excluded type and its dependants (spec p2/20 R2 closure `dependants`), and every `setting-values` item of an excluded key. The scoped plan (C18) compares only what the copy holds, so the sandbox's own items of an excluded type or key are never deleted. `auth-methods`: the sandbox has no secrets, so a parent whose sign-in is federated only would leave it with no usable method, and spec p5/06's guard would refuse the copy; without it the sandbox keeps the core package's password method. `config.managed-by-git`: a git-managed parent's `block` would otherwise reach the sandbox, where its admin could never leave it (spec p2/37 R16, R17); a sandbox is where the UI is used freely. The git connection itself is local and never in a tree (spec p3/15 D3). Today the export list was code. | yes | Rule 1: two tenants may want a different list. |
| C11 | **Principal rebinding.** A new schema annotation `x-kn-principal-email: true` marks a value that is a user's email: `flows.runAs`, `scheduled-jobs.runAs` and the approver email in `approval-processes` `steps[].approvers[]` (the implementer marks every other such value it finds). In the copy, each marked value that names no `ACTIVE` user of the sandbox becomes `adminUserId`'s email, and the plan lists it in `rebound` as `{type, key, path}` with a JSON pointer (`/steps/0/approvers/1/email`). Without it, any parent with a user-run job could not copy, since its `runAs` names a parent user the sandbox lacks (spec p3/01 → `400 reference`). Today `runAs` was not checked on import. | yes | Users never cross (R16), so a reference to one must be resolved, and openly. |
| C12 | **Consent at create, only on a pristine sandbox.** The create's copy applies with `allowDestructive` on its own authority only when, in the copy's own transaction under the tenant guard, the sandbox holds nothing but the core package: no committed `config-applies` row, and spec p2/37's `changesSinceApply` is zero (no config version written by anything but the package install). Its destructive steps are then access steps on grants no one but the first admin holds, and resets of package rows no one edited. An owner who signed in and changed config before the copy ran withdraws that consent: the run fails `SANDBOX_CHANGED_BEFORE_COPY`, and a refresh with the owner's consent does the copy. Every refresh needs the owner's consent. | no | A fresh sandbox has nothing to lose; a used one does. |
| C13 | **One archive route, and no delete.** `POST …/archives` replaces `DELETE /api/environments/{id}` and its alias `POST …/archive`. `DELETE` answers `405`. | yes | One verb per job; nothing is deleted. |
| C14 | **Routes and errors are JSON:API**: `/api/admin/sandboxes`, error objects with codes from `P/errors.yaml` (§7), pointers on every attribute error, `Cache-Control: no-store`. Today: `/api/environments`, mixed `{"error": …}` bodies. | yes | CLAUDE.md rule 2. |
| C15 | **The create answers `201` at once, and the provision is a job** (spec p3/01): crash-safe, retried, its state on the row. Both job types have `scopes: []` and a run acts only on a row in its route's status with its route's `runToken`. Today an `@Async` method with no recovery: a pod restart left a sandbox `PROVISIONING` for ever. | yes | Rule 8: work enqueued in the transaction that commits the row is never lost; no schedule or run-now can start one. |
| C16 | **Events through the outbox**: the row's record-change events and the audit events of §1 → Events replace `kelta.config.environment.changed.<tenant>.<env>` published after commit, best-effort. | yes | Rule 8. |
| C17 | **Platform admins see sandboxes in the tenant list**: `GET /api/admin/tenants` gains `filter[parentTenantId][eq]`; `parentTenantId` is already an attribute (spec p1/06 → Platform tenant API). | yes | An operator finds a parent's sandboxes without reading the parent. |
| C18 | **A scoped `full` plan** (amends spec p2/31 R2, R13, R24). Today R2 makes a sealed tree with excluded types a `merge`, and a merge never deletes, so a refresh could not remove what the parent removed. The engine gains a `scope` input (`excludedTypes`, `excludedSettings`, server-set, never from the generic plan routes): the comparison covers every in-tree item except those, `full` deletes and resets within it, the scope is part of the plan digest, and a delete or replace whose cascade reaches an excluded item refuses the plan `409 EXCLUDED_ITEM_IN_CASCADE` with `meta.dependants`. Owned by this slice, in kn-core `core-config`. | yes | R11 and C10 both hold. |
| C19 | **No platform-admin grant on a sandbox user.** `POST /api/admin/platform-admins` for a grantee whose tenant has a parent is `400` at `/data/attributes/granteeTenantId`, code `SANDBOX_USER`. | yes | Platform authority belongs in a production tenant; and a parent's suspension would otherwise make a grant ineffective unseen by spec p1/06's `LAST_PLATFORM_ADMIN` guard. |
| C20 | **The `--` slug space is the sandboxes'.** `POST /api/admin/tenants` refuses a slug containing `--` (`400` at `/data/attributes/slug`, code `reserved`); only `provision_sandbox` creates one. | yes | A plain tenant could otherwise look like another tenant's sandbox, or block its name. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Remote environments (`remoteBaseUrl`, `remoteTenantSlug`, `credentialRef`, `POST …/test`) | Moving config to another installation is the git workflow: export, pull request, CI's apply with that installation's token (specs p2/37, p3/15). | `environments.promotions` 0 requests, 0 promotions (`README.md` → Cut or merged) |
| Snapshots and diff (`…/snapshots`, `…/diff`) | A snapshot is an export or a commit; a diff is a plan, which the refresh shows. | `environments.snapshots-diff`, 0 requests |
| Promotions (`/api/promotions/**`, four-eyes, rollback) | A promotion is a pull request; its review is the four eyes; a revert is the rollback. | 0 rows; `README.md` → Cut or merged |
| `type` (`SANDBOX`, `STAGING`, `PRODUCTION`) and the implicit production environment row | No behavior hangs on them; the parent is the production tenant. | `SandboxProvisioningService.java:160-166`; `SandboxEnvironmentService.ensureProductionEnvironment` |
| `PATCH` of `name` and a free `config` JSON blob | The name is the slug (C3); `config` held only `cloneMode` and `cloneError`, now `copyConfig` and `failure`. | `EnvironmentController.java:210-238` |
| The one-time admin password, `adminUsername`, the `<slug>-admin@…` address | C2. | `SandboxProvisioningService.java:196-199` |
| `signInUrl` and `apiBaseUrl` in the create answer | The tenant base is the slug, which the row holds; the shell and the CLI build the URLs from the configured base, as for any tenant. | `SandboxProvisioningService.java:200-201` |
| A "send the invitation again" route | Spec p5/03's recovery sets a first password for a user without one (→ Invitation and first sign-in); a second route would be a second cross-tenant credential path. | review B3 on kelta-io/kn-dev#694 |
| IP allow-list inheritance | `edge.ip-allowlist` is `later` in Kelta Next. When it is built as a tenant setting it travels in the copy, or is flagged `sandboxInherit`. | inventory `edge.ip-allowlist` |
| `kn promote …` | Git (→ The setup page and the CLI). | spec p5 → Rows moved out |

## 5. Decisions

Product calls only; every other call above is a design call. Craig decided all three on
2026-11-19 ("Yes, as recommended").

- **Q1. Does copied automation run in a sandbox?** **Decided: copied as it is.** The copy holds
  the parent's flows (scheduled, record and event triggers), scheduled jobs and their egress
  allow-list. They run there as the sandbox's users (C11) on the sandbox's own records only, and
  every call that needs a credential fails until a sandbox admin sets its secret. An
  unauthenticated outbound call, such as an HTTP step to an open endpoint, is still sent. A sandbox
  admin turns off there what should not run. Today a clone copied flows as they were and did not
  copy scheduled jobs. Not taken: a copy that sets every flow and scheduled job inactive.
- **Q2. The default number of sandboxes per tier** (C8). **Decided:** FREE 0, PROFESSIONAL 3,
  ENTERPRISE 10, UNLIMITED no limit, default 3. Prod has 19 sandbox rows in 3 tenants, 15 of them
  decommissioned, so no tenant has more than 3 active. A platform admin raises one tenant's value
  through its protected setting.
- **Q3. Who may refresh a sandbox?** **Decided: the owner only** (C6), the admin who created it;
  any `MANAGE_SANDBOXES` holder lists and archives. Today any holder could re-clone any of the
  tenant's sandboxes; here a refresh writes in the sandbox as one sandbox user, so it must be the
  owner. A team that shares a sandbox refreshes it through its owner, or each admin creates their
  own. A "transfer owner" action, made by the new owner signed in to both tenants, is a later
  follow-up if teams need it.

## 6. Test map

Black-box cases: `C` = `acceptance/config/tests/sandboxes.spec.ts`, `A` =
`acceptance/auth/tests/sandbox-admin.spec.ts` (describe titles in `›`). Integration tests:
`CT-it` = kn-core `authz_it::sandboxes` (`kn-core/crates/kn-core/src/authz_it/sandboxes.rs`),
real Postgres and NATS, the job workers running.

| Rule | Test | Where |
|---|---|---|
| R1 | `C › admission › a member without MANAGE_SANDBOXES is refused`, `› anonymous is refused`; `CT-it::admission_needs_manage_sandboxes` | black-box, unit |
| R2 | `C › create › the sandbox is a tenant whose parent is the caller's`; `CT-it::a_body_cannot_name_the_parent`, `::the_copy_is_one_apply_as_the_owner` | black-box, unit |
| R14 | `A › first sign-in › the parent's sandbox row is not found from the sandbox` | black-box |
| R3, C1 | `C › create › a new sandbox plans empty against the parent`; `CT-it::the_copy_is_one_apply_as_the_owner` | black-box, unit |
| R4 | `A › first sign-in › a sandbox cannot create a sandbox`; `CT-it::a_sandbox_cannot_create_a_sandbox` | black-box, unit |
| R5, C3 | `C › create › the slug is the parent's slug and the name`, `› a name that does not fit the slug is refused`, `› a name that is not already a slug suffix is refused`, `› the longest name that fits is accepted`; `CT-it::names_fit_the_slug_and_stay_taken`; core-authz `sandboxes::tests::a_name_is_a_slug_suffix_that_fits` | black-box, unit |
| R6 | `CT-it::a_slug_taken_after_the_request_fails_unique` | unit |
| R7 | `C › archive › an archived name stays taken`, `C › create › a used name is refused with the sandbox it conflicts with`; `CT-it::names_fit_the_slug_and_stay_taken` | black-box, unit |
| R8, C4 | `CT-it::only_flagged_values_follow_the_parent` (a raised parent quota reaches the sandbox at a refresh; an unflagged protected value stays the sandbox's own) | unit |
| R9, C2 | `A › first sign-in › the requester is invited to the sandbox`, `› the admin sets a password and signs in`, `› the admin is the sandbox's only user`, `› a lost invitation is recovered by forgot password`; `C › create › the answer holds no password` | black-box |
| R10, C13 | `C › archive › archive decommissions the sandbox`, `› an archived name stays taken`, `› delete is not allowed`; `A › first sign-in › an archived sandbox stops answering`; `CT-it::the_lifecycle_orders_runs` | black-box, unit |
| R11, C18 | `C › refresh › a parent change shows in the plan and applies`, `› a parent deletion is a destructive delete in the sandbox and needs consent`; `core-config::plan::tests::scoped_full_deletes_within_scope`, `::scope_is_in_the_digest`, `::an_excluded_item_is_outside_the_base`, `::a_cascade_into_an_excluded_item_is_refused` | black-box, unit |
| R12 | `CT-it::a_slug_taken_after_the_request_fails_unique` (the row's `failure` is `{code, detail}` only) | unit |
| R13, C16 | `CT-it::audit_events_name_the_sandbox` (record-change events of a row are spec p1/05's, covered by its suites) | unit |
| R15, C15 | `C › create › create answers at once and the row becomes ACTIVE`; `CT-it::a_resumed_run_makes_no_second_tenant` (a run whose token is not its row's does nothing; a run again after its steps committed makes no second tenant, admin or copy), `::neither_job_type_can_be_scheduled`; core-authz `sandboxes::tests::the_run_parameters_are_the_row_and_its_token` | black-box, unit |
| R16 | `A › first sign-in › no record of the parent is in the sandbox`, `› a credential exists without its secret`; `C › create › the sandbox row is not in the parent's export` | black-box |
| C5 | `CT-it::a_suspended_parent_stops_its_sandboxes`, kn-sdk-rust `kn-service::tenancy::tests::routable_needs_the_parent`, kn-edge `kn-edge-core tenant::tests::a_sandbox_of_a_suspended_parent_is_not_routed`, kn-identity `registry::tests::a_sandbox_follows_its_parent`, `it::sweeps::a_parent_suspension_ends_the_sandbox_sessions` | unit |
| C6 | `C › owner › only the owner refreshes` (needs `SECOND_ADMIN_TOKEN`); `CT-it::only_an_active_owner_refreshes` (another admin is refused, the owner's sandbox user never reads the parent, an inactive owner user stops refreshes), `::the_copy_is_one_apply_as_the_owner` (the apply names the owner's sandbox user and origin `sandbox-owner`) | black-box, unit |
| C7 | `C › admission › a PAT cannot create, plan, refresh or archive`, `› a PAT can list`; `CT-it::a_pat_can_list_but_not_write` | black-box, unit |
| C8 | `C › quota › the quota counts sandboxes that are not archived` | black-box |
| C9 | `C › create › an empty sandbox refreshes into a copy`; `CT-it::the_copy_is_one_apply_as_the_owner` | black-box, unit |
| C10 | `A › refresh › an excluded type is neither copied nor deleted`, `› a git-managed parent's mode is not copied`; `C › create › a new sandbox plans empty against the parent` (the two default exclusions) | black-box |
| C11 | `C › refresh › a runAs naming a parent user is rebound to the owner`; `core-config::copy::tests::rebinding_only_touches_marked_values`, `::a_present_user_is_not_rebound`, `::a_nested_approver_is_named_by_pointer` | black-box, unit |
| C12 | `CT-it::a_resumed_run_makes_no_second_tenant` (a resumed create's copy does not apply again) | unit |
| C14 | every `C` case checks the JSON:API error object; `KC::routes::tests::route_table` (the snapshot gains the routes) | black-box, unit |
| C17 | `C › create › the platform admin finds the sandbox by its parent` | black-box |
| C19 | `CT-it::a_sandbox_user_cannot_hold_a_platform_grant` | unit |
| C20 | `C › create › a plain tenant cannot take a sandbox slug` (needs `PLATFORM_TOKEN`); `CT-it::the_tenant_api_ignores_parent_tenant_id` | black-box, unit |
| Refresh digest | `C › refresh › a parent change after the plan makes it stale`, `› a plan writes nothing`; `A › refresh › a sandbox change after the plan makes it stale` | black-box |
| Lifecycle | `C › lifecycle › refresh and archive wait while provisioning` (best-effort: it skips when provisioning already finished); `CT-it::the_lifecycle_orders_runs` (busy while provisioning, a failed row refreshes to `ACTIVE`, archive decommissions, a refresh after archive is refused, delete is `405`) | black-box, unit |
| Isolation | `CT-it::the_tenant_api_ignores_parent_tenant_id`; the typed writers' scopes: kn-core `core-metadata::pipeline` `sandbox_scope` and the scans test `platform_writers_are_used_only_by_their_owners` | unit |
| Page | `kn-shell mfe/setup … blocks/sandboxes/SandboxRefresh.test.tsx` (plan shown before apply, destructive tick, stale plan, `rebound`), `blocks/sandboxes/sandboxes.test.ts`; `CT-it::the_sandboxes_page_is_seeded` | unit |
| CLI | `kn-cli src/commands/sandbox.test.ts` (refresh prints the plan and applies only with `--yes`, `--wait` exit codes, a stale plan exits 1) | unit |

## 7. Contracts touched

- **`P/openapi/core/sandboxes.yaml`** (new): the seven operations of §1 → Routes; resources
  `sandboxes`, `sandbox-refresh-plans` (spec p2/31's plan schema plus `rebound`,
  `excludedTypes`, `excludedSettings`), `sandbox-refreshes` (its apply result),
  `sandbox-archives`.
- **`P/openapi/core/platform-admin.yaml`**: `filter[parentTenantId][eq]` on `GET
  /api/admin/tenants` (C17); the `--` refusal (C20); the sandbox-user refusal on `POST
  /api/admin/platform-admins` (C19).
- **`P/openapi/internal/tenancy.yaml`**: `parentTenantId` on the internal tenant read (C5).
- **`P/errors.yaml`**: `SANDBOX_OF_SANDBOX`, `SANDBOX_BUSY`, `SANDBOX_ARCHIVED`,
  `SANDBOX_NOT_PROVISIONED`, `SANDBOX_OWNER_REQUIRED`, `SANDBOX_OWNER_INACTIVE`,
  `SANDBOX_NEEDS_SESSION`, `SANDBOX_REQUESTER_REVOKED`, `SANDBOX_CHANGED_BEFORE_COPY`,
  `SANDBOX_USER`, `EXCLUDED_ITEM_IN_CASCADE`; reused: `unique`, `reserved`, `immutable`,
  `QUOTA_EXCEEDED`, `PLAN_STALE`, `PLAN_BLOCKED`, `DESTRUCTIVE_NOT_ALLOWED`, `ITEM_NOT_WRITABLE`,
  `APPLY_NOT_CONVERGED`, `EXPORT_INCOMPLETE_VISIBILITY`.
- **Core package (kn-core `core-model`)**: the kernel collection `sandboxes`; the permission
  `MANAGE_SANDBOXES` (granted on System Administrator); the setting definitions
  `quota.max-sandboxes` (C8), `sandboxes.excluded-types` and `sandboxes.excluded-settings` (C10)
  with their tier values; the `job-types` rows `core.sandboxes.provision` and
  `core.sandboxes.archive` (`scopes: []`, parameters `{sandboxId, runToken}`); the `event-types`
  rows of §1 → Events; the view `core.sandboxes`, its `ui-routes` row, setup category and actions;
  `ui-messages` for the page and every new error code.
- **`P/schemas/settings/definition-schema.v1.schema.json`** (and spec p1/04's definition
  contract): the flag `sandboxInherit` (C4), allowed only on `protected` definitions of tenant scope.
- **`P/schemas/config/config-type-schema.v1.schema.json`**: `x-kn-principal-email` (C11), and the
  three type schemas that use it.
- **`P/schemas/config/config-plan.v1.schema.json`** and kn-core `core-config`: the plan's `scope`
  (C18), bound in the digest's canonical form (a new digest domain version, spec p2/31 R24).
- **`P/schemas/events/audit-event.v1.schema.json`** and kn-sdk-rust `kn-audit` details:
  `TenantCreated` gains optional `parentTenantId` (a details schema version bump, with its golden
  vector), `SandboxCreated`, `SandboxFailed`, `SandboxRefreshed`, `SandboxArchived`.
- **kn-sdk-rust `kn-service`**: `tenancy::routable(entry, parent)` (C5), used by kn-core,
  kn-edge and kn-identity.
- kn-cli: the `kelta sandbox` command tree (`kn-cli/docs/commands.md`; no kn-protocol file).

### Security paths

Added to `.github/security-paths.yaml` by the code PR that adds or first changes the files
(`scripts/codeowners.py` refuses an entry that matches no file), each with `spec: p6/03`:

| Path | Reason |
|---|---|
| `/kn-core/crates/core-tenancy/src/sandboxes.rs`, `/kn-core/crates/core-tenancy/src/sandboxes/` | sandbox provisioning: the `SandboxRequest` and `SandboxTarget` capabilities, `SandboxOwnerEvidence`, the three platform writers and the copy's rebinding; the one path that creates a tenant and an admin for a tenant admin, and the one evidence that acts in a second tenant |
| `/kn-core/crates/core-tenancy/src/provision.rs` | provisioning itself, now reachable from a tenant admin's request through `provision_sandbox` |
| `/kn-core/crates/core-config/src/copy.rs` | the copy's rebinding: which values a sandbox copy writes as the owner |

The sandbox routes, their admission, session and owner rules and the two job handlers are
core-authz `sandboxes.rs` (already listed whole): they need `AuthzState`'s provisioner, registry
and plan internals. kn-core only wires the routes and the handlers.
| `/kn-sdk-rust/crates/kn-service/src/tenancy.rs` | `routable`: whether a tenant answers requests and signs users in, in every service |

Already listed: `core-authz`, `core-metadata/src/actor.rs` (the new writers), and kn-edge and
kn-identity whole.

## 8. Docs to update

- `kn-core/CLAUDE.md` and its `.claude/docs/`: the sandbox lifecycle, the owner evidence, the three
  writers, the isolation table.
- Root `CLAUDE.md` rule 4: name `sandbox-provision` beside spec p1/06's provisioning transaction,
  and the owner evidence as the one cross-tenant evidence.
- `specs/p1/06-tenants-users-me.md` → What other slices get: kn-environments is core
  (`MANAGE_SANDBOXES` in the core package, not a module's); C19, C20.
- `specs/p2/31-plan-apply.md`: an amendment line for C18.
- `specs/p6/README.md`: row 03's Spec column; this status line.
- Inventory `environments.sandboxes`: the note names this spec; green when the Phase 6 gate group
  that includes it passes (`README.md` → The gate).
- `acceptance/config/README.md`, `acceptance/auth/README.md`: the files and their environment.

## 9. Review dispositions

Reviewer bot on kelta-io/kn-dev#694 (review of `28e00344`). Every finding is accepted.

| Finding | Disposition |
|---|---|
| B1 blocker: acting "as the member" has no defined evidence, and the member was matched by a mutable email | The owner is two user ids bound at provisioning (Terms, → Owner); only the owner refreshes (C6, `SANDBOX_OWNER_REQUIRED`; product side is §5 Q3). `SandboxOwnerEvidence` is specified: the sandbox tenant and user, the caller's `amr` (`oidc` by C7; the row's OIDC `initiator` for the run), never platform admin, permissions pinned from the sandbox bundle. Tests `an_email_change_never_moves_the_owner`, `owner_evidence_is_oidc_never_platform_admin`, `owner_evidence_pins_the_sandbox_grants`, `C › owner › only the owner refreshes`. The pull alternative was not taken: it needs the owner signed in to both tenants in one step to carry a parent export into the sandbox, the same two accounts this design binds once. |
| B2 blocker: a tree with excluded types is `merge`, which never deletes | C18: a scoped `full` plan in the p2/31 engine, the scope in the digest, a cascade into an excluded item refused; §7, §8; tests `scoped_full_deletes_within_scope`, `scope_is_in_the_digest`, `a_cascade_into_an_excluded_item_is_refused`. |
| B3 blocker: "invite again" cannot run identity's command from core and breaks p2/17 R1 | The route is removed (§4). A lost or expired link is p5/03's "Forgot password?", which sets a first password for a user without one; the sandbox keeps the password method (C10). Test `A › first sign-in › a lost invitation is recovered by forgot password`. |
| B4 blocker: routability through the parent changes one of four implementations | → Routability: one `kn_service::tenancy::routable(entry, parent)` used by core, kn-edge and kn-identity; a derived `ConfigChanged` per sandbox on a parent status change, so identity's sweep ends the sessions; C19 refuses platform grants on sandbox users. kn-edge and kn-identity join Repos; `kn-service/src/tenancy.rs` joins the security paths. Tests in kn-sdk-rust, kn-edge, kn-identity. |
| B5 blocker: the job types could be scheduled or run on demand with chosen parameters | Both have `scopes: []`; the initiator is a server-only field of the row, never a parameter; a run acts only on a row in its route's status holding its `runToken` (C15). Tests `neither_job_type_can_be_scheduled`, `a_run_without_its_row_status_and_token_does_nothing`. |
| S1: every protected value copied | C4: the definition flag `sandboxInherit`, seeded on `quota.max-collections` and `quota.max-fields-per-collection` only; per-tenant allowances are not multiplied. Not a product question: the flag's seed is the copy's need, and a platform admin still sets any sandbox's own value. Tests `only_flagged_values_follow_the_parent`, `an_unflagged_protected_value_is_the_tier_default`. |
| S2: a git-managed parent's `block` traps the sandbox | C10: `sandboxes.excluded-settings`, default `["config.managed-by-git"]`; the git connection is local and never in a tree (p3/15 D3). Test `A › refresh › a git-managed parent's mode is not copied`. |
| S3: create consent can apply over the owner's own edits | C12: consent only on a pristine sandbox, checked in the copy's transaction under the tenant guard (`changesSinceApply` zero); else `SANDBOX_CHANGED_BEFORE_COPY` and a consented refresh. Test `an_edit_before_the_create_copy_withdraws_its_consent`. |
| S4: the session rule named only PATs; `refresh-plans` inconsistent | C7 and → Routes: `amr` `oidc` on every `POST`, `PATCH`, `DELETE`, `refresh-plans` included. The PAT case covers create, plan, refresh and archive; `a_delegated_caller_is_refused`. |
| S5: a refresh racing an archive | Refresh step 3 re-reads the sandbox tenant's status under the guard; step 4 updates only a row still `ACTIVE` or `FAILED`. Test `a_refresh_after_archive_writes_nothing`. |
| S6: the `--` slug space is not reserved; slug race code | C20: the platform tenant API refuses `--`; provision step 2's race fails `unique`. Tests `C › create › a plain tenant cannot take a sandbox slug`, `a_slug_taken_after_the_request_fails_unique`. |
| S7: cases that cannot fail | R14 moved to `A › first sign-in › the parent's sandbox row is not found from the sandbox`; the exclusion case moved to A: the owner changes the sandbox's own `auth-methods` label and it survives a refresh; the parent case compares `parentTenantId` with the parent's id; `no-store` is now in → Routes and C14; the provisioning race case is marked best-effort and backed by `refresh_and_archive_are_busy_while_provisioning`. |
| S8: security paths and Repos incomplete | Header, Repos and §7 → Security paths updated. |
| N1: name length formula | `61 − len(parent slug)`; case `the longest name that fits is accepted`. |
| N2: `rebound` cannot locate a nested value | `{type, key, path}` with a JSON pointer (C11). |
| N3: "a committed copy of this run" has no key | The `config-applies` row whose request id is the run's id (Create step 4); test `a_committed_copy_is_found_by_the_run_id`. |
| N4: `tenant.created`'s actor and the details change | `Actor::Platform(SANDBOX_PROVISION)`, rendered `system`; `TenantCreated.parentTenantId` is a details schema version bump with its golden vector (§7). |

## 10. What the code PR changed in this spec

The implementer's amendments, each where the code answered a question the spec left open or the
spec's shape did not build:

- **Where the code lives.** The routes, their admission, session and owner rules and both run
  handlers are core-authz `sandboxes.rs` (they need `AuthzState`'s provisioner, registry and plan
  internals); kn-core only wires the routes and registers the two job kinds. The rows, the
  request and target types and the inherited keys are core-tenancy `sandboxes.rs`. §7's security
  path list is the one in `.github/security-paths.yaml`.
- **The parent link.** The kernel `tenants` collection is self-scoped, so the record pipeline
  cannot see the parent's row from the new tenant's write. Provision step 2 writes
  `parent_tenant_id` with one statement in the same `PlatformTx`, after the tenant's create; the
  parent was checked when its row was read, and `POST /api/admin/tenants` ignores the attribute.
- **The copy's scope also excludes the `sandboxInherit` keys** (C4, C18): `SANDBOX_LIMITS` writes
  them, never the copy. A scoped plan's base digest binds only the items within its scope, so
  refresh step 2's limits write does not make the owner's plan stale
  (`core-config::plan::tests::an_excluded_item_is_outside_the_base`). A sandbox copy's sealed tree
  skips the sealed-mode check, as a bundle's does: `Scope::narrow` makes it `full`.
- **An empty refresh.** A refresh whose plan is empty writes no `config-applies` row and no
  `sandbox.refreshed` event; step 4 still makes a `FAILED` row `ACTIVE`. The answer is
  `{"data": null, "meta": {"outcome": "no-changes"}}`.
- **A resumed provision** finds the sandbox tenant made and takes its earliest user as
  `adminUserId`.
- **The setup page** is the view `core.sandboxes` placing kn-shell's block `kn.sandboxes`; the plan
  rendering moved to `blocks/pages/packages/PlanView.tsx`, shared with the packages page.
- **The CLI** is `kelta sandbox …`, documented in `kn-cli/docs/commands.md`; there is no
  `P/cli/` file. Its stale-plan exit is the CLI code `REFRESH_PLAN_STALE` over the server's
  `409 PLAN_STALE`; confirmation accepts `y` or `yes`; a row that turns `ARCHIVING` during
  `--wait` exits 1.
- **The test map** (§6) names the tests that exist: kn-core's are `authz_it::sandboxes::*`, not
  `tenancy::it`. Several §6 and §9 unit names were merged into fewer tests:
  `a_slug_another_tenant_holds_is_refused` (the registry check has no unit test; the race is
  `a_slug_taken_after_the_request_fails_unique`), `failure_holds_no_config_content`,
  `each_step_commits_its_events_in_its_transaction`, the crash points of
  `a_crash_after_any_step_resumes_without_a_second_tenant` (one resume after the last step:
  `a_resumed_run_makes_no_second_tenant`), `a_retried_run_makes_one_admin`,
  `a_committed_copy_is_found_by_the_run_id`, the owner-evidence names of C6
  (`only_an_active_owner_refreshes`), `a_delegated_caller_is_refused` (a delegated token without its
  module claims is refused before the route; the session rule refuses any `amr` but `oidc`),
  `a_federated_only_parent_copies_with_the_default_exclusion`, `archive_waits_for_an_apply_in_flight`
  and the isolation names other than `the_tenant_api_ignores_parent_tenant_id`. Every rule keeps at
  least one passing test.

