# P8.04 — Agent parity guard: every API operation and system collection states its agent path

> **Status:** 🟢 Built (implementer, 2026-12-01: every rule of §6 passes; §2 updated where the code needed it, see the notes under the tag table). §5 answered (extractor, 2026-12-01; Craig answered Q1 and Q2 as recommended, 2026-12-01). Not a security slice by path. It tags kn-identity's
> operations in kn-protocol but changes no behavior. Slices p8/05 and p8/06, which act on the tags,
> are security slices.
> **Repos:** kn-dev (`kn-protocol/`, `kn-core/metadata/system/`, `kn-core/crates/core-model/`,
> `inventory/`, `ROADMAP.md`) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow)
> **Reference:** none. Today's Kelta has 69 hand-written MCP tool classes and nothing that ties
> them to the UI. The job kept is "an agent can do what the person can do". Every claim about
> kn-dev was checked at `23e68447`.

## 0. Why

ROADMAP makes this promise at line 288: *every collection, exposed flow, module action and config
type is agent-operable the day it exists*. It names the means at line 267: tools generated from
metadata. kn-mcp (specs p5/14–16, module 1.4.0) has 22 generic tools and one tool per direct module
action. The UI reaches far more than that. The audit of 2026-12-01 found these gaps:

| Area | Missing from MCP |
|---|---|
| Record depth | history, versions, diff, revert; `_aggregate`; bulk jobs; documents; kn-files attachments |
| Automation | approval decide, recall and cancel; run cancel and retry |
| Personal | `me/list-views`, `me/ui-menus`, `me/setting-values` |
| Every system collection outside the grant's `collections`, `fields` and `users` read | profiles and permissions, credentials metadata, audit events, tenant modules, dead letters, email suppressions, … |
| Admin operations | identity admin actions, module install plans, search reindex, observability reads, sandboxes, settings |

Nothing makes a new UI feature decide its agent path. This slice adds that decision as data on
the two things the UI can reach:

- **API operations.** Rule 9 puts every one in kn-protocol's OpenAPI. `x-kn-agent` is the
  decision.
- **System collections.** The UI reaches them through the generic records API
  (`/api/{collection}`). `agent` in the collection's definition is the decision.

A guard fails when either decision is missing. Slices p8/05 (generated operation tools) and p8/06
(admin read + plan) then build kn-mcp's surface from these tags. This slice changes no runtime
behavior.

Craig's decisions (2026-12-01):

- **D-A.** Agents may read security administration and draft changes to it as plans. A person
  approves each apply (`kelta approve`, as for destructive config applies, p5/15 C10). Secrets,
  tokens and passwords stay human-only.
- **D-B.** A CI guard on the contracts enforces parity from now on.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| The JSON:API lint: every `/api/**` operation (222 today) needs `x-kn-caller`; it writes `generated/jsonapi-operations.json` | `kn-protocol/scripts/jsonapi-lint.mjs`, `pnpm --filter kn-protocol run check` | the new `agent` rule, and the `agent` member in the operations list |
| The lint's tests, one failing fixture per rule | `kn-protocol/scripts/jsonapi-lint.test.mjs` | the new rule's fixtures |
| The system collections' metadata files, parsed by core-model | `kn-core/metadata/system/collections/*.json`, `kn-core/crates/core-model/src/package.rs` | the `agent` member and its check |
| Plan → digest → approve | p5/15 C10 (`apply_config` refuses without `planDigest`); p4/03 (`tenant-module-plans`); p6/03 (`refresh-plans`) | the meaning of tier `plan` |

### Terms

| Term | Meaning |
|---|---|
| agent path | how an agent does what an operation or collection lets a person do: a generated **tool** (p8/05), the generic **records** tools (p5/14), the **config** tools (p5/15), or **never** |
| tier | `read`; `write`, which an agent does directly as the caller; or `plan`, where the agent's call produces a plan and a person's approval applies it (D-A) |
| agent surface | the generated list of every tagged operation and system collection with its path and tier (R9) |

## 1. Scope

Inventory rows:
- `mcp.user-record-tools`, `mcp.user-automation-tools`, `mcp.user-search-tools`: the stale `why`
  text (R12).
- `mcp.agent-parity` (new): this guard and the surface.

The slice adds the `x-kn-agent` vocabulary and tags all 232 linted operations (222 at `23e68447`; 247 with the module routes). It also tags the
operations of `openapi/modules/kn-files.yaml` and `kn-observability.yaml`. kn-mcp's own endpoint is
`never`, with reason `transport`. The slice adds `agent` to every system collection and the two
checks, and writes the agent surface. No gate suite moves.

## 2. Behavior to keep

### The operation tag

| # | Rule |
|---|---|
| R1 | Every operation the JSON:API lint checks, and every operation in `openapi/modules/*.yaml`, carries `x-kn-agent`. The lint's new rule `agent` fails an operation without it and names the file, method and path. |
| R2 | `x-kn-agent` is an object with members `expose`, `tier`, `reason` and `detail`, and nothing else:<br>• `expose` is `tool`, `records`, `config` or `never`;<br>• `tier` is `read`, `write` or `plan`, required unless `expose` is `never` and absent when it is;<br>• `reason` is required when `expose` is `never` and absent otherwise;<br>• `detail` is optional free text.<br>The schema is `kn-protocol/schemas/agent/agent-exposure.v1.schema.json`, and the lint validates against it.<br>**Amended by p8/05 C4, C7:** three more members. `gate` is required unless `expose` is `never`. `toolset` and `destructive` are optional and absent on `never`, and `destructive` is allowed only on tier `write`. |
| R3 | `tier` agrees with the method: a `GET` is `read`, and any other method is `write` or `plan`. One exception: a `POST` that only computes and stores nothing may be `read` if `detail` says so (`formula-checks`, `document-previews`, `admin/config/plans`, `admin/config/exports`, `tenant-module-plans`, `refresh-plans`, `tenant-module-health-checks`, kn-files' `download-links`). A `PATCH` or `DELETE` is never `read`. |
| R4 | `reason` is a closed enum, so a lazy `never` cannot hide a gap:<br>• `secret`: the request or answer carries a secret value;<br>• `caller-credential`: the caller's own sign-in material (tokens, password, MFA, consents, federated links);<br>• `module-principal`: called by a module's own principal, never by a person;<br>• `public`: no caller;<br>• `platform`: a platform-tier operation; kn-mcp is tenant-tier (§5 Q1);<br>• `transport`: the MCP endpoint itself;<br>• `refused`: the platform refuses the operation to a delegated caller, or to every caller, and `detail` names the rule (p5/01 C11's profile proof, p6/12 C22, a permission that is not delegation-grantable);<br>• `human-approval`: the operation is a person's own approval, which no agent gives (p5/01 C12).<br>`refused` and `human-approval` were added by Craig, 2026-12-01 (p8/05 Q4). A new reason needs Craig, as a new `api-prefixes` entry does. |
| R5 | `expose: records` is allowed only on `openapi/core/records.yaml`'s generic operations. `expose: config` is allowed only on `openapi/core/config*.yaml` and `openapi/core/collections.yaml` (the tag table gives `collection-definitions` to the config tools' `describe_collection`). The config tools already map those operations one to one; `expose: tool` there would make a second tool. |
| R6 | The lint adds `agent` (the tag as written) to each entry of `generated/jsonapi-operations.json`. It writes `generated/agent-operations.json`: every tagged operation, the module-route files' too, each `{server, method, path, operationId, caller, file, agent}`. `--check` fails when either file is stale. |

### The collection tag

| # | Rule |
|---|---|
| R7 | Every system collection definition carries `agent: {read, write, reason?, detail?}`. That covers each file in `kn-core/metadata/system/collections/` and each system collection core-model defines elsewhere: the six kernel collections of `core_model::kernel` (`tenants`, `users`, `profiles`, `collections`, `fields`, `field-types`). Platform resources are not tenant collections and carry none.<br>• `read` is a boolean.<br>• `write` is `direct`, `plan` or `never`.<br>• `reason` (R4's enum) is required when `read` is false or `write` is `never`.<br>core-model's package check refuses to load a system package with a collection that lacks it (`Package::parse_system`, which `core_model::package::core()` loads the embedded package with; a test fixture's plain `Package::parse` is not checked). The test is `core_model::package::tests::system_collection_needs_agent`. |
| R8 | A `readOnly` system collection is never `write: direct`. Unless it is `write: never` with reason `module-principal` or `public`, its `detail` says who writes it (the platform, packages, or its own routes: `tenant-modules`, `tenant-module-dead-letters` and `sandboxes` are `write: plan`, written through their routes, which are plan-tier). For a collection, reason `platform` means only the platform writes it (core, its package, the module host). User collections are not tagged: they are `read: true, write: direct`, as p5/14 serves them today. |

### The surface and the guard

| # | Rule |
|---|---|
| R9 | `node kn-protocol/scripts/agent-surface.mjs` reads `generated/agent-operations.json` (R6) and `generated/system-collection-agents.json` (every system collection with its `agent`, the kernel's included; written by core-model's test `package::tests::system_collection_agents_are_generated`, which fails when it is stale) and writes `generated/agent-surface.json`: every operation (R6) and every system collection (R7) with its path and tier, sorted. It also writes `reports/agent-parity.md`, a table grouped by area. `--check` fails when either file is stale. |
| R10 | The guard runs where its inputs change. kn-protocol's `check` runs R1–R6 and R9 in the Protocol job. core-model's test runs R7 and R8. `monorepo/affects.toml` makes a change under `kn-core/metadata/system/` affect kn-protocol's check, so the surface never goes stale. A new UI feature either adds an operation (rule 9) or a system collection, and neither lands untagged. |
| R11 | The tags follow D-A:<br>• no operation or collection on a security-administration area is `write`/`direct`: it is `plan`;<br>• anything that carries a secret or the caller's own credential is `never`.<br>The lint enforces the first with a closed list of security areas. Each entry is an OpenAPI file or path prefix and a collection list, in `kn-protocol/schemas/agent/security-areas.json`: identity admin, connected apps, profiles and permissions, auth methods, OIDC providers, credentials, APIs, egress hosts, tenant modules, settings, sandboxes. |
| R12 | Docs fixed in the same PR:<br>• `openapi/modules/kn-mcp.yaml`'s description lists the 22 tools and the module-action tools;<br>• the three inventory rows' `why` say "generic tools from the caller's view, no per-collection tools or aliases" (p5/14 D1);<br>• `mcp.user-automation-tools` names the manifest member `direct`, not `mcp`. |

### The tags, by file

This table is the review surface for Craig: the implementer applies it, and a row that does not fit
an operation is raised in the PR. "→ p8/05" or "→ p8/06" names the slice that serves the path. A
path already served today is marked ✓.

| File | Tag | Served by |
|---|---|---|
| `core/records.yaml` | all `records`. GET is `read`; POST, PATCH and DELETE are `write`; `_revert` is `write` | CRUD ✓; `_aggregate`, `_history`, `_diff`, `_revert` → p8/05 |
| `core/collections.yaml` | GET `config` `read` (✓ `describe_collection`); POST `config` `plan` | ✓ |
| `core/config*.yaml` | `config`; GET `read`; plans and exports `read` (R3); applies, item-resets and git pushes `plan`; approvals (`approveConfigPlan`) `never` `human-approval` (Craig, 2026-12-01); tenant `item-resets` `never` `platform` | ✓ except graph, dependants, audit, git → p8/05 |
| `core/approvals.yaml` | all `tool`; GET `read`; POST and PATCH `write` (decide, recall and cancel are PATCH, done as the caller, who is the assignee) | submit and list ✓; get and decide → p8/05 |
| `core/flow-runs.yaml` | `tool`; GET `read`; POST `flow-runs` `write` (✓ `run_flow`, and a retry, which is a `POST` with `retryOf`); PATCH (cancel) `write`; `flow-signals` POST `write` | → p8/05 |
| `core/formulas.yaml`, `documents.yaml` | `tool`; R3 for the compute-only POSTs; the rest by method; `updateDocument` and `deleteDocument` `never` `refused` (p6/12 C22; Craig, 2026-12-01) | → p8/05 |
| `core/bulk-jobs.yaml` | `createBulkJob` and `listBulkJobResults` `never` `refused`: a bulk job's caller is a user, never a delegation (p6/09); the rest by method (Craig, 2026-12-01) | → p8/05 |
| `core/views.yaml` | `renderUiView` and `createUiViewValidation` `never` `refused`: they prove on the caller's own profile (p5/01 C11; Craig, 2026-12-01) | — |
| `core/search.yaml` | `_search` `tool` `read` ✓; index status `read`, reindex `plan` | → p8/06 |
| `core/me.yaml`, `core/ui.yaml` `me/*`, `core/settings.yaml` `me/*` | `tool` by method (the `me/setting-values` routes do not refuse a delegated caller: `REFUSED_TYPES` holds on the record gate and the config plan only) | → p8/05 |
| `core/ui.yaml` `ui/manifest`, `ui/messages`, `ui/safe/*` | `never` `transport`: the shell's boot reads, which no agent needs | — |
| `core/settings.yaml` `admin/*` | GET `read`; writes `plan` (settings stay unwritable directly, p5/15) | → p8/06 |
| `core/credentials.yaml` | types and credential GETs `read`; credential tests POST `plan`: the test calls an outside host with the stored secret (p8/06 Q1; Craig, 2026-12-01), and `/api/credential-tests` is in the credentials area; credential POST and PATCH `never` `secret` (the body holds the secret); DELETE `plan` | → p8/06 |
| `core/module-actions.yaml`, `module-action-calls.yaml` | `tool` `read` and `write` | ✓ (`<module>.<action>` tools) |
| `core/tenant-modules.yaml`, `module-versions.yaml` (tenant), `module-events.yaml` (dead letters) | GET `read`; plans `read` (R3); applies, PATCH, DELETE and replays `plan` | → p8/06 |
| `core/module-events.yaml` `POST module-events`; `module-tasks.yaml`; `module-quota-consumptions.yaml`; `port-calls.yaml` | `never` `module-principal` | — |
| `core/tokens.yaml` | `never` `caller-credential` | — |
| `core/sandboxes.yaml`, `oidc-provider-discoveries.yaml` | GET and refresh plans `read`; other writes `plan` | → p8/06 |
| `core/audit.yaml`, `platform-admin.yaml`, `platform-credentials.yaml`, `tenant-settings.yaml`, `tiers.yaml`, `module-versions.yaml` `admin/*` | `never` `platform` (§5 Q1) | — |
| `notify/email-messages.yaml` | GET `read`; POST (the test send) `plan` | → p8/06 |
| `identity/admin.yaml` | `user-delivery-work` `read`; invitations, password resets, unlocks and email verifications `plan`; claim links `plan`, **amended by p8/06 §10 D5:** `mintClaimLink` is `never` `secret` (its answer is a bearer link) | → p8/06 |
| `identity/connected-apps.yaml` | grants GET `read`, DELETE `plan`; secrets all `never` `secret` | → p8/06 |
| `identity/account.yaml`, `app-consents.yaml`, `federated-identities.yaml`, `mfa-factors.yaml` | `never` `caller-credential` | — |
| `identity/headless.yaml` | `never` `public` | — |
| `modules/kn-files.yaml` | `tool`; list, get and download links `read`; create, complete and delete `write` | → p8/05 |
| `modules/kn-observability.yaml` | `tool` `read` | → p8/06 |
| `modules/kn-mcp.yaml` | `never` `transport` | — |
| `core/config-audit.yaml`, `config-exports.yaml`, `config-git.yaml` | `config` (the `config*.yaml` row): GET `read`; exports `read` (R3); git pushes `plan` | ✓ except audit, git → p8/05 |
| `core/module-tasks.yaml` `tenant-module-health-checks` | `tool` `read` (R3: a probe answered, not persisted; `VIEW_SETUP`) | → p8/06 |
| `notify/push.yaml` | `push-devices` `never` `caller-credential` (the caller's own devices and push tokens); `push-messages` GET `read`, POST `plan` (as the email test send) | → p8/06 |
| `identity/device-sessions.yaml` | `never` `caller-credential` (the caller's own sessions, device approvals, sign-out everywhere) | — |

Implementer's notes (2026-12-01): the last four rows were not in the table; they are raised in the
PR for Craig. `oidc-provider-discoveries` has only its `POST` (it records the request and enqueues
the discovery), so it is `plan`.

System collections follow the same split. Each is `read: true` unless its rows hold a secret:
- `credentials` keeps `read: true`, because the secret is server-only (rule 5). Its writes are
  `never`.
- `write` is `direct` for the builder and record-like collections the delegated grant already
  writes through config (p5/15's list in `kn-protocol/modules/kn-mcp/kn-module.json`), for
  `approval-requests`, `bulk-jobs` and `flow-runs`.
- `write` is `plan` for every R11 security area (`profiles`, `profile-*-permissions`,
  `auth-methods`, `oidc-providers`, `connected-apps`, `apis`, `egress-hosts`, `setting-values`,
  `tenant-modules`, `sandboxes`, `users`).
- `write` is `never` for `readOnly` and log collections (`audit-events`, `flow-run-steps`,
  `job-runs`, `config-applies`, `module-tasks`, `bulk-job-results`, `credential-tests`).

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The guard extends the existing JSON:API lint instead of adding a Python script beside it | no | One walk over the OpenAPI, one fixture style; the lint already owns the operations list |
| C2 | Collections are tagged in their metadata, not in OpenAPI | no | The UI reaches system collections through one generic route; the per-collection decision is data (rule 1) |
| C3 | `never` takes a closed reason | no | It makes "no agent path" a decision with a category Craig can audit, not an escape hatch |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A static map from each UI route to the endpoints it calls | Views reach the API through block props and the generic records route; a static map would be guesswork. The two tags cover everything the UI can reach (R10) | `kn-core/metadata/system/records/ui-views.json` |
| Today's 69 per-concern MCP tool classes | Replaced by generated tools (p8/05), as ROADMAP line 267 says | ROADMAP |

## 5. Open questions

- **Q1. Platform operations** (`admin/tenants`, tiers, platform credentials, platform admins,
  module signing keys, platform audit). kn-mcp is a tenant-tier module whose tokens are tenant
  delegated tokens (p5/14 C10), so it cannot act as a platform admin.
  **Decided (Craig, 2026-12-01): as recommended.** *Recommendation:* tag them `never` `platform` now. A platform agent path, if wanted, is a
  separate platform-tier endpoint, and kn-cli already covers operators (p5/21).
  Note that `admin/audit-events` is caller `platform` in the contract while the shell shows a
  tenant audit page: the implementer checks whether a tenant-scoped read exists. If one does, it is
  tagged `tool` `read` (→ p8/06).
  *Implementer (2026-12-01):* the tenant read is the system collection `audit-events` through the
  generic records route (`readPermission` `MANAGE_USERS`), not an OpenAPI operation; its collection
  tag is `read: true, write: never` (`platform`), and `admin/audit-events` stays `never` `platform`.
- **Q2. Personal UI state** (`me/ui-menus` favorites, `me/list-views`).
  **Decided (Craig, 2026-12-01): as recommended.** *Recommendation:* `tool` `write`. It is the caller's own state, which the caller can change in
  the UI with no approval.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `jsonapi-lint › agent › an operation without x-kn-agent fails` | `kn-protocol/scripts/jsonapi-lint.test.mjs` |
| R2 | `jsonapi-lint › agent › tier with never fails; never without reason fails; an extra member fails` | same |
| R3 | `jsonapi-lint › agent › GET with write fails; compute-only POST read needs detail` | same |
| R4 | `jsonapi-lint › agent › an unknown reason fails` | same |
| R5 | `jsonapi-lint › agent › records outside records.yaml fails; config outside config*.yaml fails` | same |
| R6 | `jsonapi-lint › the operations list carries agent`; `--check` on a stale file fails | same; CI Protocol job |
| R7 | `core_model::package::tests::system_collection_needs_agent`, `…::agent_reason_required` | kn-core unit |
| R8 | `core_model::package::tests::read_only_collection_never_writes` | kn-core unit |
| R9 | `agent-surface › writes operations and collections sorted`; `--check` stale fails | `kn-protocol/scripts/agent-surface.test.mjs` |
| R10 | `test_affected › system metadata affects kn-protocol` | `scripts/test_affected.py` |
| R11 | `jsonapi-lint › agent › a security-area write that is not plan fails`; `core_model::…::security_area_write_is_plan` | kn-protocol test; kn-core unit |
| R12 | review; the inventory check of `inventory/` | PR |
| C1–C3 | covered by R1–R5 and R7 | — |

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/schemas/agent/agent-exposure.v1.schema.json` (the operation tag and the collection tag as `$defs`); `kn-protocol/schemas/agent/security-areas.json`; `kn-protocol/scripts/agent-surface.mjs` and its test; `kn-protocol/generated/agent-operations.json`, `system-collection-agents.json`, `agent-surface.json`; `reports/agent-parity.md` |
| Changed | every `kn-protocol/openapi/{core,identity,notify,modules}/*.yaml` operation (the tag only); `kn-protocol/scripts/jsonapi-lint.mjs` and its test; `generated/jsonapi-operations.json`; every `kn-core/metadata/system/collections/*.json` and the code-defined collections; `kn-core/crates/core-model/src/package.rs`; `monorepo/affects.toml`; `kn-protocol/openapi/modules/kn-mcp.yaml` (description) |

The system package's `sha256` pins change wherever the collections file is pinned. The implementer
regenerates them with the existing tooling, and `kn-core/scripts/precheck.sh` catches a stale pin.
*Implementer:* core's package is not pinned by digest (its hash is computed at startup and written by
`migrate`); `schemas/metadata/package.v1.schema.json` gains `agent` (generated from `CollectionSpec`).

## 8. Docs to update

- `kn-protocol/README.md`: rows for the agent schema, the surface and the lint's new rule.
- `kn-core/CLAUDE.md`: a system collection needs `agent`.
- `kn-mcp/CLAUDE.md`: the surface is the plan for p8/05 and p8/06.
- `.claude/docs/ci.md`: the guard's place.
- `inventory/features.yaml`: the new `mcp.agent-parity` row and R12.
- `specs/p8/README.md` row; `ROADMAP.md` Phase 8 list.
- This status line.
