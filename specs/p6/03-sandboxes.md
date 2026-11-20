# P6.03 — Sandboxes (security)

> **Status:** ⚪ Draft, 2026-11-19, for Craig's review. Craig approved the Phase 6 slice list on
> 2026-11-19, with Q2–Q4 as recommended (`README.md` → Decisions). Q1 there (which tenants move
> first) is open; sandboxes are wave 1. **Security slice**: the reviewer bot reviews this spec on
> its PR, and §9 answers each finding. Its code PRs create a tenant and its first admin from a
> tenant admin's request, so they touch security paths: kn-core's sandbox provisioning (§7 →
> Security paths, new entries in `.github/security-paths.yaml`, added by the PR that adds the
> files) and `core-authz`. They wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-sdk-rust, kn-shell, kn-cli, kn-dev (monorepo directories) ·
> **Extractor session:** p6/03 extraction, 2026-11-19 · **Implementer session:** a later session,
> not this one.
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
config tree, made by plan and apply. The admin who asked is invited to it as its first admin, signs
in there with a password of their own, and changes the sandbox freely. Later the admin
**refreshes** it: the parent's current tree is planned onto the sandbox, the plan is shown, and
only a confirmed plan applies. When it is no longer needed the admin **archives** it: the sandbox
tenant is decommissioned and its slug stays taken. Moving a change from a sandbox to the parent is
the git workflow (design call 10): export the sandbox, open a pull request, and CI plans and
applies it to the parent (specs p2/37, p3/15).

A sandbox holds **no records, no users and no secrets** of its parent. Its only user at creation
is the invited admin. Its credentials exist by name with no secret value.

The slice adds:

- the core permission `MANAGE_SANDBOXES` (kn-environments is core, no module: `README.md` →
  Each module), granted to the System Administrator profile by the core package;
- the kernel collection `sandboxes` in the parent, read-only to the records API, and the routes
  `/api/admin/sandboxes/**` that change it;
- the job types `core.sandboxes.provision` and `core.sandboxes.archive`;
- sandbox provisioning in core-tenancy: the one code path that creates a tenant for a tenant
  admin, reachable only through a typed capability (→ Isolation);
- the quota `quota.max-sandboxes` and the setting `sandboxes.excluded-types`;
- the schema annotation `x-kn-principal-email` and the copy's principal rebinding;
- routability through the parent: a sandbox answers only while its parent does;
- the seeded setup page `core.sandboxes`, and `kn sandbox …` in kn-cli (spec p5 → Rows moved out).

Black-box cases: `acceptance/config/tests/sandboxes.spec.ts` (the lifecycle through the API) and
`acceptance/auth/tests/sandbox-admin.spec.ts` (the invitation and the admin's first sign-in), both
`forSlice('p6/03')`: 27 and 10 cases, drafts that typecheck and list. Routes, attribute names and
error codes are this spec's; the implementer may correct a case in the slice's PR with the spec. They join the Phase 6 gate through slice 11.

### Terms

| Term | Meaning |
|---|---|
| parent | The tenant a sandbox was created from. Its tenant row has no `parent_tenant_id`. |
| sandbox | A tenant whose `parent_tenant_id` names its parent (spec p1/06 → Tables). A sandbox has no sandboxes (R4). |
| sandbox row | The parent's `sandboxes` record of one sandbox: its name, slug, tenant id, status and history. Parent data, never in the parent's tree. |
| copy | The tree a create or a refresh plans onto the sandbox: the parent's export (spec p2/20) made by the caller, without the excluded types (C10), after principal rebinding (C11). |
| member | The caller's own user in the sandbox: the `ACTIVE` `INTERNAL` user of the sandbox whose email equals the caller's email in the parent. Every write in the sandbox acts as the member (C6). |
| first admin | The user provisioning creates in the sandbox: the requesting admin's email, names and the profile `tenancy.admin-profile` (spec p1/06 C8). It is the member of its requester. |
| `SandboxRequest`, `SandboxTarget` | The typed capabilities of §1 → Isolation. Only core-tenancy's `sandboxes` module constructs them, from a sandbox row read in the parent's `TenantTx`. |

### The `sandboxes` collection

A kernel collection in core's package (spec p1/03 → Kernel), tenant-scoped, `readOnly` for API
callers (spec p1/03 R4): the records API serves its reads to holders of `MANAGE_SANDBOXES` and
refuses its writes; only the routes below write it, as trusted writes. It is not an in-tree type
(spec p2/08 → Tree membership): a sandbox row is parent data and never travels in an export, a
bundle or a copy. Its rows are never deleted.

| Attribute | Type | Rule |
|---|---|---|
| `name` | string | Required. `^[a-z][a-z0-9-]*[a-z0-9]$`, 2 to `61 − len(parent slug) − 2` characters, no `--`. Unique in the tenant across every status, archived included (R7). Immutable. |
| `description` | string or null | ≤ 500 characters. The only attribute `PATCH` changes. |
| `slug` | string | Set by the server: `<parent slug>--<name>`. The sandbox tenant's slug (C3). |
| `sandboxTenantId` | uuid | Set by the server at create (UUIDv7), before the tenant exists. |
| `copyConfig` | boolean | Set at create, default `true`. `false` makes a sandbox that holds only the core package (C9). |
| `status` | enum | `PROVISIONING`, `ACTIVE`, `FAILED`, `ARCHIVING`, `ARCHIVED` (→ Lifecycle). |
| `failure` | object or null | `{code, detail}` of the last failed step: a code of §7's list and a bounded detail with no config content, value, email or token. Cleared by the next success. |
| `adminUserId` | uuid or null | The first admin's id in the sandbox, set when provisioning commits. |
| `requestedBy` | uuid | The parent user who created it (a reference to `users`). |
| `lastAppliedAt`, `lastApplyId` | timestamp, uuid, or null | The last copy that committed in the sandbox: its time and the sandbox's `config-applies` id (spec p2/31 R39). |
| `archivedAt`, `archivedBy` | timestamp, uuid, or null | Set when the archive commits. |

The record-change events of spec p1/05 carry every write of a row, so a flow of the parent can
start on a sandbox becoming `ACTIVE` or `FAILED` (→ Events).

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
holds `MANAGE_SANDBOXES` (R1). The writes also need a signed-in session: a PAT is `403
SANDBOX_NEEDS_SESSION` (C7).

| Method | Path | Does |
|---|---|---|
| GET | `/api/admin/sandboxes` | The rows, newest first; `filter[status][eq]`, `page[number]`, `page[size]`. Also served read-only at `/api/sandboxes` by the records API, for the seeded list view. |
| GET | `/api/admin/sandboxes/{id}` | One row, or `404`. |
| POST | `/api/admin/sandboxes` | Create (→ Create). `201` with the row, `status: PROVISIONING`. |
| PATCH | `/api/admin/sandboxes/{id}` | `description` only. Any other attribute is `400 immutable` at its pointer. |
| POST | `/api/admin/sandboxes/{id}/refresh-plans` | The plan of a refresh, type `sandbox-refresh-plans`; writes nothing (→ Refresh). `200`. |
| POST | `/api/admin/sandboxes/{id}/refreshes` | Applies a refresh whose plan the caller saw, type `sandbox-refreshes` (→ Refresh). `200` with the apply's result. |
| POST | `/api/admin/sandboxes/{id}/archives` | Archive, type `sandbox-archives` (→ Archive). `202` with the row, `status: ARCHIVING`. |
| POST | `/api/admin/sandboxes/{id}/invitations` | Invites the first admin again, type `sandbox-invitations` (→ Invitation). `202`, spec p2/17's command answer. |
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
   `requestedBy`.
6. In the same transaction, the enqueue of one `core.sandboxes.provision` run (spec p3/01) with
   `{sandboxId}` and the request's verified initiator (spec p2/17: `OIDC` with the caller's tenant
   and user), written by the server, never read from a body.
7. Commit. `201` with the row.

**The provision run** (`core.sandboxes.provision`, `runsAs: user`, the requester; spec p3/01 C16).
Each step is idempotent, so a retried or resumed run finishes the create and never makes a second
tenant or a second admin:

1. **Parent, `TenantTx`, as the requester.** Re-read the row (still `PROVISIONING`) and the
   requester's admission (R1); a requester who lost it fails the run `SANDBOX_REQUESTER_REVOKED`.
   Read the parent's tier and its tenant-scope values of every `protected` setting definition (C4).
   When `copyConfig`, export the parent's tree as the requester (spec p2/20), without the excluded
   types (C10); an export the requester cannot see whole fails the run
   `EXPORT_INCOMPLETE_VISIBILITY` (spec p2/31 R11). Construct the `SandboxRequest` from the row.
2. **`PlatformTx` labelled `sandbox-provision`.** `Provisioner::provision_sandbox(tx, request)`
   (→ Isolation). When a tenant with `sandboxTenantId` exists and its parent is this parent, the
   step is done. Else, as spec p1/06's create steps 1–6 with these values: the id is
   `sandboxTenantId`, the slug the row's, the name `<parent name> (<sandbox name>)`, the edition
   the parent's tier, `parent_tenant_id` the parent, the first admin the requester's email, first
   and last name, `userType: INTERNAL`, `status: ACTIVE`, no credential. The provisioning
   transaction commits the first-admin invitation trigger (spec p2/17 → Automatic first-access
   trigger: origin `RUNTIME_FIRST_ADMIN`, the run's initiator) and writes the parent's protected
   values as the sandbox's tenant-scope values (C4). Events: `ConfigChanged` `created` on
   `kn.config.tenants.changed.<sandbox id>`, the package install's, the admin's record events, the
   platform audit event `tenant.created` with `details.parentTenantId` (→ Events). One `security`
   log line (spec p1/06 → Security log).
3. **Sandbox, `TenantTx`, as the member** (when `copyConfig`). Resolve the member (C6): at create
   it is the first admin. Plan the copy in `full` mode over the copied types (C10) and apply it
   (spec p2/31 R29–R37) with consent (C12). A sandbox whose `config-applies` already holds a
   committed copy of this run skips the apply. A refused or unconverged apply fails the run with
   the apply's error code (`PLAN_BLOCKED`, `ITEM_NOT_WRITABLE`, `APPLY_NOT_CONVERGED`, …), and the
   sandbox keeps the core package only.
4. **Parent, `TenantTx`.** The row becomes `ACTIVE` with `adminUserId`, `lastAppliedAt` and
   `lastApplyId`; `failure` is cleared. The audit event `sandbox.created`.

A run that fails after its retries (the job type's `retry`: 2 attempts, 60 s backoff; timeout 900
s) writes, in a last parent `TenantTx`, `status: FAILED` and `failure` from the failing step, and
the audit event `sandbox.failed`. A failure in step 3 leaves the tenant and its invited admin in
place, so the admin can sign in and a refresh can retry the copy (R15).

### Refresh

A refresh is a plan of the parent's current tree onto the sandbox. The caller sees the plan before
anything applies (R13). Both routes need the sandbox `ACTIVE` or `FAILED` with its tenant created
(else `409 SANDBOX_BUSY` while `PROVISIONING` or `ARCHIVING`, `409 SANDBOX_ARCHIVED` when
archived, `409 SANDBOX_NOT_PROVISIONED` when `FAILED` before step 2).

**`POST …/refresh-plans`**, attributes none:

1. Parent `TenantTx`, as the caller: admission (R1), then the export of the copy (C10), with the
   caller's export authority (spec p2/20 R8): `403 EXPORT_INCOMPLETE_VISIBILITY` when the caller
   cannot see the parent's tree whole.
2. Sandbox `TenantTx`, as the member (C6): `403 SANDBOX_MEMBER_REQUIRED` when the caller has no
   member. Principal rebinding (C11) and the plan (spec p2/31), `full` mode over the copied
   types, with the member's plan admission (spec p2/31 R11).
3. The answer is spec p2/31's plan document (steps, cascades, `access`, `destructive`,
   `selfLockout`, `unwritable`, `digest`, `touchesAdministrators`) with type
   `sandbox-refresh-plans`, plus `rebound` (C11: `{type, key, attribute}` per rebound value, no
   value), `excludedTypes` and `memberUserId`. Nothing is written in either tenant.

**`POST …/refreshes`** with `planDigest`, `touchesAdministrators` and `allowDestructive`
(default `false`), as spec p2/31 R29:

1. Parent `TenantTx`: admission, then the export of the copy again.
2. Sandbox `TenantTx`, as a typed platform writer `sandboxes.limits`: the parent's tier and
   protected values again (C4), so a raised parent limit reaches the sandbox before its plan.
   Idempotent; it commits on its own.
3. Sandbox `TenantTx`, as the member: rebinding and spec p2/31's apply (R30–R37). The digest
   binds the parent's tree and the sandbox's state: a change to either since the plan is `409
   PLAN_STALE` with `meta.currentPlanDigest` (spec p2/31 R31). Destructive steps need
   `allowDestructive` (R18 there).
4. Parent `TenantTx`: the row's `lastAppliedAt` and `lastApplyId`; a `FAILED` row becomes
   `ACTIVE` and `failure` is cleared. The audit event `sandbox.refreshed`.

The answer is the sandbox's `config-applies` result (spec p2/31 R39) with type
`sandbox-refreshes`. Step 4 failing after step 3 committed leaves the row's `lastApplyId` behind;
the next plan of the same parent tree is empty, and a later refresh writes it.

A refresh in `full` mode removes in the sandbox what the parent does not have: the sandbox's own
changes. The plan lists each one as a destructive `delete`, `reset` or `replace`, so nothing is
lost without the caller's consent. A change worth keeping goes to the parent by git first.

### Archive

`POST …/archives`, attributes none. Parent `TenantTx`: admission, the session rule, the row
`ACTIVE` or `FAILED` (`409 SANDBOX_BUSY` while `PROVISIONING` or `ARCHIVING`; `409
SANDBOX_ARCHIVED` when archived), then `status: ARCHIVING` and the enqueue of one
`core.sandboxes.archive` run (`runsAs: user`, the caller). `202` with the row.

The run, idempotent:

1. Parent `TenantTx`: re-read the row and construct a `SandboxTarget`.
2. Sandbox `TenantTx`, as the typed platform writer `sandboxes.lifecycle`, holding the sandbox's
   tenant guard exclusive (spec p2/20 annex §2), so an apply in flight finishes first: spec p1/06's
   status write to `DECOMMISSIONED`, with its `ConfigChanged` and `security` log line, and its
   `LAST_PLATFORM_ADMIN` refusal (a platform admin's grant on a sandbox user is the one way a
   sandbox user holds platform authority). A tenant already `DECOMMISSIONED` is done.
3. Parent `TenantTx`: `status: ARCHIVED`, `archivedAt`, `archivedBy`, and the audit event
   `sandbox.archived`.

A `LAST_PLATFORM_ADMIN` refusal fails the run and returns the row to its former status with
`failure.code` `LAST_PLATFORM_ADMIN`. Archive keeps the slug (R10): the decommissioned tenant row
stays, so no tenant can take the slug and a stale link to the sandbox never reaches someone else's
tenant. The sandbox's data stays in the database until a later platform job deletes tenants
(spec p1/06 → Not in this slice).

### Invitation

Provisioning invites the first admin (step 2). The mail goes to the requester's own address,
because the first admin's email is the requester's. The link is the sandbox issuer's claim page,
where the admin sets the sandbox's first password (spec p2/17 R4); nothing is shown in the create
answer.

`POST …/invitations` asks again when the mail was lost or the link expired. It acts only on the
row's `adminUserId`, never on another sandbox user. In the sandbox's `TenantTx`, it is spec
p2/17's invitation command with the caller's verified OIDC initiator: `409 CREDENTIAL_EXISTS` once
the admin has a password, `400` at `/data/attributes/userId` when the admin is no longer an `ACTIVE`
`INTERNAL` user, and `202` with the command's intent otherwise. This is the one cross-tenant
invitation a tenant user may ask for (spec p2/17 R1 keeps every other one for platform admins).
The audit event `sandbox.invitation-requested`.

### Isolation (CLAUDE.md rule 4)

No transaction of this slice spans two tenants, and there is no "run as platform" helper:

| Step | Transaction | Actor |
|---|---|---|
| request, row writes, enqueue, export | the parent's `TenantTx` | the caller or the requester (`Actor::User`) |
| tenant row, core package, first admin, its invitation trigger | one `PlatformTx` labelled `sandbox-provision` | `Actor::Platform(PlatformWriter::SANDBOX_PROVISION)` |
| copy plan and apply | the sandbox's `TenantTx` | the member (`Actor::User` of the sandbox) |
| tier and protected values at refresh | the sandbox's `TenantTx` | `PlatformWriter::SANDBOX_LIMITS` |
| decommission | the sandbox's `TenantTx` | `PlatformWriter::SANDBOX_LIFECYCLE` |

The provisioning `PlatformTx` is spec p1/06's provisioning transaction with one more entry point.
It writes only the new tenant: its row, its package and its first admin. `provision_sandbox`
takes a `SandboxRequest`, a type with private fields whose only constructor reads a committed
`PROVISIONING` row in the parent's `TenantTx` and carries the parent id, the row's
`sandboxTenantId`, slug, name and requester, the parent's tier, its protected values and the
initiator. No HTTP body reaches it, and `POST /api/admin/tenants` still ignores
`parentTenantId` (spec p1/06 → Create). The three platform writers are spec p2/24 writers, each
admitted for one effect only: `SANDBOX_PROVISION` writes nothing outside the provisioning
transaction; `SANDBOX_LIMITS` writes only `setting-values` of `protected` definitions and the
tenant's edition; `SANDBOX_LIFECYCLE` writes only the tenant's status to `DECOMMISSIONED`. The
latter two take a `SandboxTarget`, constructed the same way from a row whose tenant's registry
entry names this parent, so no code can point them at a tenant that is not this parent's sandbox.

Every copied item is written by the member, through the write pipeline, as spec p2/31 R33
requires: access, validation, quota, effect, history and events all run, and the sandbox's
history names the member, never the parent's caller. The parent's caller never acts in the
sandbox with the parent's authority, and the member never reads the parent.

### Routability

A sandbox is routable only while its own status is `ACTIVE` **and** its parent is routable.
`TenantStatus::is_routable` (kn-sdk-rust; spec p1/06 Terms) takes the tenant's registry entry,
which gains `parentTenantId`, and answers from both, so core and the edge decide alike. A
suspended or decommissioned parent stops its sandboxes at once with no write to them, and they
answer again when the parent does (C5).

### The setup page and the CLI

- **Setup page.** The seeded view `core.sandboxes` (route `/setup/sandboxes`, setup category
  `environments`) is a list view of `sandboxes`, placed in the setup micro-frontend like the other
  admin pages (it is metadata, reconfigurable like any view). Seeded actions: **New sandbox** (a
  form of `name`, `description`, `copyConfig`), **Refresh**, **Archive** (a confirm dialog naming
  the slug) and **Invite again**. **Refresh** opens the setup block `kn-setup.sandbox-refresh`,
  which posts `refresh-plans`, shows the plan with the plan rendering of the packages page (spec
  p2/36: the steps, the destructive tick, the access section, `rebound`) and posts `refreshes`
  with the plan's digest. A stale apply shows the new plan. The page and the block load only in the
  setup bundle (shell rule: a non-admin browser never loads them). The list shows `failure.code`
  with its catalog message.
- **CLI** (kn-cli; spec p5 → Rows moved out moved `sandbox *` here). API calls with the profile's
  OAuth session (spec p5/19 C1); a PAT profile is refused by the server (C7):
  - `kn sandbox list [--status S]`, `kn sandbox show <name>`;
  - `kn sandbox create <name> [--description D] [--empty] [--wait]`: `--wait` polls the row
    until `ACTIVE` or `FAILED` within `--timeout` (default 900 s), exit 0 or 1;
  - `kn sandbox refresh <name> [--plan-only] [--allow-destructive] [--yes]`: prints the plan as
    `kn config plan` does; applies only with `--yes`, or after the person types `yes` on a
    terminal; a stale plan exits 1 with the new plan printed;
  - `kn sandbox archive <name> [--yes]`, `kn sandbox invite <name>`.

  `kn promote …` is not built: promotion is `kn config export` from the sandbox, a pull request,
  and CI's apply (`README.md` → Cut or merged).

### Events

| Event | Where | When |
|---|---|---|
| record-change events of `sandboxes` (spec p1/05) | the parent's tenant subjects | every row write: create, status, refresh, archive |
| `ConfigChanged` on `kn.config.tenants.changed.<sandbox id>` | platform | the sandbox tenant is created; its status changes |
| audit `tenant.created` (platform scope, `details.parentTenantId`) | `KN_AUDIT` | provisioning commits; actor `system` |
| audit `sandbox.created`, `sandbox.failed`, `sandbox.refreshed`, `sandbox.archived`, `sandbox.invitation-requested` (tenant scope, `audit: true` rows of the `event-types` catalog) | `KN_AUDIT`, the parent | each step above; actor the caller or requester; target `{type: tenant, id: <sandbox id>, name: <slug>}`; details `{sandboxId}`, plus `applyId` on `sandbox.refreshed` and `failureCode` on `sandbox.failed` |
| the sandbox's own `config-applies` row, history and record events | the sandbox | each committed copy, naming the member |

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
| R8 | The sandbox inherits the parent's edition and limits. | `SandboxProvisioningService.java:149-151` |
| R9 | The requesting admin gets a working admin account in the sandbox, and the create answers with the sandbox's sign-in URL and API base. | `SandboxProvisioningService.java:165-201` (`hardenSandboxAdmin`, `signInUrl`, `apiBaseUrl`) |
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
| C1 | **The copy is the config tree, by plan and apply** (design call 10). The parent's export (spec p2/20) is planned onto the sandbox and applied in one transaction through the write pipeline (spec p2/31). Today: a package export imported with `OVERWRITE`, item by item, async, with per-item failures. Every in-tree type travels, profiles and grants included; today's export list was fixed in code (`exportAllOptions`). | yes | One config format and one engine (memory: tenant config is code). A half-copied sandbox cannot happen. |
| C2 | **The requesting admin is invited; no one-time password** (`README.md` row 03). The first admin is the requester's own email, invited by spec p2/17's first-admin trigger, and sets a password on the sandbox's claim page. Today: an admin `<slug>-admin` with a placeholder address and a random password returned once in the create answer. | yes | A password in a JSON answer reaches logs, terminals and scripts. The invite is the platform's one first-access path, with its expiry and single use. |
| C3 | **The name is the slug suffix, refused rather than normalized.** `name` must already be lower-case letters, digits and single hyphens; `description` is the free text. Today the name was free text, normalized into the slug, so two names could map to one slug (`rejectSlugInUse`). | yes | One value, one meaning; no hidden collision. |
| C4 | **Tier and protected values follow the parent at create and at every refresh**, written by typed platform writers. Protected values (quotas and other platform-managed limits) never travel in a tree (spec p2/31 R14), so without this a parent with a raised `quota.max-collections` could not copy into its sandbox. Today `edition`, `settings` and `limits` were copied once at create. | yes | R8, kept for the life of the sandbox. |
| C5 | **A sandbox is routable only while its parent is** (→ Routability). Today a suspended parent's sandboxes kept answering. | yes | A sandbox is part of its parent's account. No cascade of writes is needed. |
| C6 | **Every write in the sandbox acts as the member**: the caller's own `ACTIVE` `INTERNAL` user in the sandbox, found by the caller's email. A caller with no member cannot refresh (`403 SANDBOX_MEMBER_REQUIRED`); the requester is always the first admin, and a sandbox admin adds other parent admins as sandbox users. Today the clone ran with no sandbox principal at all. | yes | A real principal with real authority in each tenant: the parent's export authority to read, the sandbox's apply authority to write. No platform actor writes config (spec p2/31 R33). |
| C7 | **Sandbox writes need a signed-in session.** A PAT on any write route is `403 SANDBOX_NEEDS_SESSION`. Reads take a PAT. | yes | A create issues a credential to a new admin (spec p2/01 C2: a PAT never issues credentials), and a refresh writes as the caller in a second tenant. kn-cli signs in with OAuth (spec p5/19 C1), so the CLI is unaffected. |
| C8 | **A quota: `quota.max-sandboxes`** (spec p2/06 → Seeded definitions): owner `core`, category `quota`, exposure `admin`, `protected: true`, scopes P T N, `count` `sandboxes` where `status` ∈ [`PROVISIONING`, `ACTIVE`, `FAILED`, `ARCHIVING`]. Default 3; tier values FREE 0, PROFESSIONAL 3, ENTERPRISE 10, UNLIMITED `null` (§5 Q2). Today there was no limit. | yes | Each sandbox is a tenant with its own storage; rule 1 makes its limit data. |
| C9 | **An empty sandbox can be refreshed.** `copyConfig: false` skips the copy; a later refresh shows the whole parent tree as creates and applies it like any refresh. Today `EMPTY_SANDBOX_REFRESH` refused it. | yes | The plan is shown first, so nothing arrives unseen; the refusal guarded against a blind overwrite that no longer exists. |
| C10 | **Excluded types are a setting: `sandboxes.excluded-types`** (owner `core`, exposure `admin`, scopes P T, `writePermission: CUSTOMIZE_APPLICATION`, schema an array of config type names, unique; default `["auth-methods"]`). The copy leaves out every item of those types and their dependants (spec p2/20 R2 closure `dependants`), and the refresh plan compares only the copied types, so the sandbox's own items of an excluded type are never deleted. Default reason: the sandbox has no secrets, so a parent whose sign-in is federated only would leave the sandbox with no usable method, and spec p5/06's guard would refuse the copy. With `auth-methods` left out the sandbox keeps the core package's password method, and the invited admin can sign in. Today the export list was code. | yes | Rule 1: two tenants may want a different list. |
| C11 | **Principal rebinding.** A new schema annotation `x-kn-principal-email: true` marks an attribute whose value is a user's email: `flows.runAs`, `scheduled-jobs.runAs` and the approver email of `approval-processes` (the implementer marks every other such attribute it finds). In the copy, each marked value that names no `ACTIVE` user of the sandbox becomes the member's email, and the plan lists it in `rebound`. Without it, any parent with a user-run job could not copy, since its `runAs` names a parent user the sandbox lacks (spec p3/01 → `400 reference`). Today `runAs` was not checked on import. | yes | Users never cross (R16), so a reference to one must be resolved, and openly. |
| C12 | **Consent at create.** The create's copy applies with `allowDestructive` on its own authority only while the sandbox holds nothing but the core package (no committed `config-applies` row): its destructive steps are then access steps on grants no one but the first admin holds, and resets of package rows no one edited. Every refresh needs the caller's consent. | no | A fresh sandbox has nothing to lose; a used one does. |
| C13 | **One archive route, and no delete.** `POST …/archives` replaces `DELETE /api/environments/{id}` and its alias `POST …/archive`. `DELETE` answers `405`. | yes | One verb per job; nothing is deleted. |
| C14 | **Routes and errors are JSON:API**: `/api/admin/sandboxes`, error objects with codes from `P/errors.yaml` (§7), pointers on every attribute error. Today: `/api/environments`, mixed `{"error": …}` bodies. | yes | CLAUDE.md rule 2. |
| C15 | **The create answers `201` at once, and the provision is a job** (spec p3/01): crash-safe, retried, its state on the row. Today an `@Async` method with no recovery: a pod restart left a sandbox `PROVISIONING` for ever. | yes | Rule 8: work enqueued in the transaction that commits the row is never lost. |
| C16 | **Events through the outbox**: the row's record-change events and the audit events of §1 → Events replace `kelta.config.environment.changed.<tenant>.<env>` published after commit, best-effort. | yes | Rule 8. |
| C17 | **Platform admins see sandboxes in the tenant list**: `GET /api/admin/tenants` gains `filter[parentTenantId][eq]`; `parentTenantId` is already an attribute (spec p1/06 → Platform tenant API). | yes | An operator finds a parent's sandboxes without reading the parent. |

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
| IP allow-list inheritance | `edge.ip-allowlist` is `later` in Kelta Next. When it is built as a tenant setting it travels in the copy, or as a protected value under C4. | inventory `edge.ip-allowlist` |
| `kn promote …` | Git (→ The setup page and the CLI). | spec p5 → Rows moved out |

## 5. Open questions

Product calls only. Every other call above is a design call.

- **Q1. Does copied automation run in a sandbox?** The copy holds the parent's flows (scheduled,
  record and event triggers), scheduled jobs and their egress allow-list. They run there as the
  member (C11) on the sandbox's own records only, and every call that needs a credential fails
  until a sandbox admin sets its secret. An unauthenticated outbound call, such as an HTTP step
  to an open endpoint, would still be sent. Today a clone copied flows as they were and did not
  copy scheduled jobs. *Recommendation:* copy them as they are, as today. A sandbox is for trying
  the parent's real configuration, and a tenant that wants something off in a sandbox turns it off
  there, or authors that in its git tree for the sandbox. The alternative is a copy that sets every
  flow and scheduled job inactive, which a sandbox admin then turns on one by one.
- **Q2. The default number of sandboxes per tier** (C8). *Recommendation:* FREE 0, PROFESSIONAL 3,
  ENTERPRISE 10, UNLIMITED no limit, default 3. Prod has 19 sandbox rows in 3 tenants, 15 of them
  decommissioned, so no tenant has more than 3 active. A platform admin raises one tenant's value
  through its protected setting.

## 6. Test map

Black-box cases: `C` = `acceptance/config/tests/sandboxes.spec.ts`, `A` =
`acceptance/auth/tests/sandbox-admin.spec.ts` (describe titles in `›`). Unit and integration
tests: kn-core crates; `CT-it` = `kn-core/crates/kn-core/src/tenancy/it.rs` and its siblings,
real Postgres.

| Rule | Test | Where |
|---|---|---|
| R1 | `C › admission › a member without MANAGE_SANDBOXES is refused`, `› anonymous is refused` | black-box |
| R2, R14 | `C › create › the sandbox is a tenant whose parent is the caller's`, `C › admission › another tenant's sandbox is not found`; `CT-it::sandboxes::a_body_cannot_name_the_parent` | black-box, unit |
| R3, C1 | `C › create › a new sandbox plans empty against the parent`; `CT-it::sandboxes::the_copy_is_one_apply_as_the_member` | black-box, unit |
| R4 | `A › first sign-in › a sandbox cannot create a sandbox`; `CT-it::sandboxes::a_sandbox_cannot_create_a_sandbox` | black-box, unit |
| R5, C3 | `C › create › the slug is the parent's slug and the name`, `› a name that does not fit the slug is refused`, `› a name that is not already a slug suffix is refused` | black-box |
| R6 | `CT-it::sandboxes::a_slug_another_tenant_holds_is_refused` | unit |
| R7 | `C › archive › an archived name stays taken`, `C › create › a used name is refused with the sandbox it conflicts with` | black-box |
| R8, C4 | `CT-it::sandboxes::tier_and_protected_values_follow_the_parent`, `::a_raised_parent_quota_reaches_the_sandbox_at_refresh` | unit |
| R9, C2 | `A › first sign-in › the requester is invited to the sandbox`, `› the admin sets a password and signs in`, `› the admin is the sandbox's only user`; `C › create › the answer holds no password` | black-box |
| R10, C13 | `C › archive › archive decommissions the sandbox`, `› an archived name stays taken`, `› delete is not allowed`; `A › first sign-in › an archived sandbox stops answering` | black-box |
| R11 | `C › refresh › a parent change shows in the plan and applies`, `› a parent deletion is a destructive delete in the sandbox and needs consent` | black-box |
| R12 | `CT-it::sandboxes::a_refused_copy_fails_the_row_with_its_code`, `::failure_holds_no_config_content` | unit |
| R13, C16 | `CT-it::sandboxes::each_step_commits_its_events_in_its_transaction`, `::audit_events_name_the_sandbox` (record-change events of a row are spec p1/05's, covered by its suites) | unit |
| R15, C15 | `C › create › create answers at once and the row becomes ACTIVE`; `CT-it::sandboxes::a_crash_after_any_step_resumes_without_a_second_tenant` (a crash point after each of steps 1–4), `::a_retried_run_makes_one_admin` | black-box, unit |
| R16 | `A › first sign-in › no record of the parent is in the sandbox`, `› a credential exists without its secret`; `C › create › the sandbox row is not in the parent's export` | black-box |
| C5 | `CT-it::sandboxes::a_suspended_parent_stops_its_sandboxes`, `kn-sdk-rust kn-service::tenant_status::tests::routable_needs_the_parent` | unit |
| C6 | `CT-it::sandboxes::the_member_is_found_by_email_and_must_be_active_internal` (a second parent admin with no sandbox user is `403 SANDBOX_MEMBER_REQUIRED`), `::history_names_the_member`, `::the_member_never_reads_the_parent` | unit |
| C7 | `C › admission › a PAT cannot create, refresh or archive`, `› a PAT can list` | black-box |
| C8 | `C › quota › the quota counts sandboxes that are not archived` | black-box |
| C9 | `C › create › an empty sandbox refreshes into a copy` | black-box |
| C10 | `C › refresh › an excluded type is neither copied nor deleted`; `CT-it::sandboxes::a_federated_only_parent_copies_with_the_default_exclusion` | black-box, unit |
| C11 | `C › refresh › a runAs naming a parent user is rebound to the member`; `core-config::copy::rebinding_only_touches_marked_attributes`, `::a_present_user_is_not_rebound` | black-box, unit |
| C12 | `CT-it::sandboxes::the_create_copy_consents_only_on_a_fresh_sandbox` | unit |
| C14 | every `C` case checks the JSON:API error object; `KC::routes::tests::route_table` (the snapshot gains the six routes) | black-box, unit |
| C17 | `C › create › the platform admin finds the sandbox by its parent` | black-box |
| Refresh digest | `C › refresh › a parent change after the plan makes it stale`, `› a plan writes nothing`; `A › refresh › a sandbox change after the plan makes it stale` | black-box |
| Lifecycle | `C › lifecycle › refresh and archive wait while provisioning`; `CT-it::sandboxes::archive_waits_for_an_apply_in_flight`, `::a_failed_row_refreshes_to_active`, `::last_platform_admin_keeps_the_sandbox` | black-box, unit |
| Invitation | `A › invitation › invite again sends a new link`, `› invite again after the password is refused`; `CT-it::sandboxes::invite_again_acts_only_on_the_first_admin` | black-box, unit |
| Isolation | `CT-it::sandboxes::provision_sandbox_needs_a_request_from_a_committed_row`, `::limits_and_lifecycle_writers_refuse_another_tenant`, `::no_transaction_spans_two_tenants` (each step's `TenantTx` sees only its tenant's rows), `::the_tenant_api_ignores_parent_tenant_id` | unit |
| Page | `kn-shell mfe/setup … SandboxRefresh.test.tsx` (plan shown before apply, destructive tick, stale plan, `rebound`); `kn-core ui_manifest_it::sandboxes_page_is_seeded` | unit |
| CLI | `kn-cli … sandbox.test.ts` (refresh prints the plan and applies only with `--yes`, `--wait` exit codes, a stale plan exits 1) | unit |

## 7. Contracts touched

- **`P/openapi/core/sandboxes.yaml`** (new): the eight operations of §1 → Routes; resources
  `sandboxes`, `sandbox-refresh-plans` (spec p2/31's plan schema plus `rebound`,
  `excludedTypes`, `memberUserId`), `sandbox-refreshes` (its apply result).
- **`P/openapi/core/platform-admin.yaml`**: `filter[parentTenantId][eq]` on `GET
  /api/admin/tenants` (C17).
- **`P/errors.yaml`**: `SANDBOX_OF_SANDBOX`, `SANDBOX_BUSY`, `SANDBOX_ARCHIVED`,
  `SANDBOX_NOT_PROVISIONED`, `SANDBOX_MEMBER_REQUIRED`, `SANDBOX_NEEDS_SESSION`,
  `SANDBOX_REQUESTER_REVOKED`; reused: `unique`, `immutable`, `QUOTA_EXCEEDED`, `PLAN_STALE`,
  `PLAN_BLOCKED`, `DESTRUCTIVE_NOT_ALLOWED`, `ITEM_NOT_WRITABLE`, `APPLY_NOT_CONVERGED`,
  `EXPORT_INCOMPLETE_VISIBILITY`, `CREDENTIAL_EXISTS`, `LAST_PLATFORM_ADMIN`.
- **Core package (kn-core `core-model`)**: the kernel collection `sandboxes`; the permission
  `MANAGE_SANDBOXES` (granted on System Administrator); the setting definitions
  `quota.max-sandboxes` (C8) and `sandboxes.excluded-types` (C10) with their tier values; the
  `job-types` rows `core.sandboxes.provision` and `core.sandboxes.archive`; the `event-types` rows
  of §1 → Events; the view `core.sandboxes`, its `ui-routes` row, setup category and actions;
  `ui-messages` for the page and every new error code.
- **`P/schemas/config/config-type-schema.v1.schema.json`**: `x-kn-principal-email` (C11), and the
  three type schemas that use it.
- **`P/schemas/events/audit-event.v1.schema.json`** and kn-sdk-rust `kn-audit` details:
  `TenantCreated.parentTenantId` (optional), `SandboxCreated`, `SandboxFailed`,
  `SandboxRefreshed`, `SandboxArchived`, `SandboxInvitationRequested`.
- **kn-sdk-rust `kn-service`**: `TenantStatus::is_routable` reads the parent (C5); the internal
  tenant read (`P/openapi/internal/tenancy.yaml`) gains `parentTenantId`.
- **`P/cli/`**: the `kn sandbox` command tree.

### Security paths

Added to `.github/security-paths.yaml` by the code PR that adds the files (`scripts/codeowners.py`
refuses an entry that matches no file), each with `spec: p6/03`:

| Path | Reason |
|---|---|
| `/kn-core/crates/core-tenancy/src/sandboxes.rs`, `/kn-core/crates/core-tenancy/src/sandboxes/` | sandbox provisioning: the `SandboxRequest` and `SandboxTarget` capabilities, the three platform writers, the member resolution and the copy's rebinding; the one path that creates a tenant and an admin for a tenant admin |
| `/kn-core/crates/core-tenancy/src/provision.rs` | provisioning itself, now reachable from a tenant admin's request through `provision_sandbox` |
| `/kn-core/crates/kn-core/src/sandboxes.rs`, `/kn-core/crates/kn-core/src/sandboxes/` | the sandbox routes, their admission and session rule, and the two job handlers |

`core-authz` (the routes' admission) and `core-metadata/src/actor.rs` (the new writers) are already
listed.

## 8. Docs to update

- `kn-core/CLAUDE.md` and its `.claude/docs/`: the sandbox lifecycle, the three writers, the
  isolation table.
- Root `CLAUDE.md` rule 4: name `sandbox-provision` beside spec p1/06's provisioning transaction.
- `specs/p1/06-tenants-users-me.md` → What other slices get: kn-environments is core
  (`MANAGE_SANDBOXES` in the core package, not a module's).
- `specs/p6/README.md`: row 03's Spec column; this status line.
- Inventory `environments.sandboxes`: the note names this spec; green when the Phase 6 gate group
  that includes it passes (`README.md` → The gate).
- `acceptance/config/README.md`, `acceptance/auth/README.md`: the files and their environment.

## 9. Review dispositions

The reviewer bot's findings on this spec's PR, each with its disposition, are recorded here.
