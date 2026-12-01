# P8.06 — kn-mcp admin read and plan: security administration an agent reads, and changes a person approves

> **Status:** ⚪ Draft (extractor, 2026-12-01). **Security slice:** it changes kn-mcp's delegated grant,
> core-authz's two-sided decision, kn-identity's bearer rule (spec p5/01 C12), the edge's route check and
> kn-cli's approve command. The reviewer bot reads this spec, and Craig reviews it (CLAUDE.md rule
> 10). Every code PR waits for Craig.
> **Depends on:** [p8/04](04-agent-parity-guard.md) (kelta-io/kn-dev#906, not merged yet; this spec
> is written against that branch's text, including Craig's §5 answers of 2026-12-01). It also depends
> on p8/05 (generated operation tools). p8/05 has no spec yet, so §0 → Assumptions about p8/05 states
> what this spec takes from it.
> **Repos (directories of kn-dev):** `kn-protocol/`, `kn-core/` (core-authz, core-modules, a new
> `core-plans` module, system metadata), `kn-identity/`, `kn-edge/`, `kn-notify/` (tags only),
> `kn-observability/` (route data only), `kn-mcp/`, `kn-cli/`, `acceptance/platform-modules/`.
> **Extractor session:** the p8/06 extractor session, 2026-12-01. **Implementer session:** a
> different session (CLAUDE.md → Spec workflow).
> **Reference:** none. Today's Kelta has no agent path to security administration. The jobs kept are
> the admin jobs the shell does today (p8/04 §0). Every claim about kn-dev was checked at `cbccd6dc`.

## 0. Why

Craig decided on 2026-12-01 (p8/04 D-A):

- agents may read security administration and draft changes to it as plans;
- a person approves each apply;
- secrets, tokens and passwords stay human-only.

kn-mcp 1.4.0 cannot do the first half. Its delegated grant reads three system collections
(`collections`, `fields`, `users`) and holds three setup permissions (`VIEW_SETUP`,
`CUSTOMIZE_APPLICATION`, `MANAGE_WORKFLOWS`). Three rules shut the rest of security administration
off:

1. **The permissions are not delegable.** Every admin read in scope needs a permission that the
   catalog marks `delegationGrantable: false`: `MANAGE_USERS`, `MANAGE_CONNECTED_APPS`,
   `MANAGE_SANDBOXES`, `MANAGE_EGRESS` (spec p5/01 C2, Q3). Q3 made them non-delegable because each
   can mint a credential or a standing authority. That reason covers their **writes**. Reading what
   they guard mints nothing.
2. **kn-identity admits no delegated token.** Every bearer route in kn-identity admits
   `auth_method: internal` only (p5/01 C12). So `GET connected-app-grants` and
   `GET user-delivery-work` are closed to an agent, even for a caller who holds the permission.
3. **Module routes refuse a delegated token** at the edge and in core (p5/01 C12). That closes
   kn-observability's reads.

The second half has three plan → apply flows already, each with a digest:

- the config plan (p2/31, with the C10 approval of p5/15);
- the module plan (`tenant-module-plans`, p4/03);
- the sandbox refresh plan (`refresh-plans`, p6/03).

Every other admin write has no plan: the identity admin actions, a credential delete, a setting
write, a reindex, a test send, a dead-letter replay, a grant revoke. This slice adds the reads, and
one generic plan for every `plan`-tier operation.

### The design in one paragraph

A delegated token gets a second, smaller grant set: **read-only delegated permissions**. A read-only
permission satisfies a check only on an operation that p8/04 tags `tier: read`, and never on a
write. Core, kn-identity and the edge enforce this with the same generated list of operations. A
`plan`-tier operation is never performed by a delegated token. The agent's call stores an
**operation plan**: the operation's id, its parameters and its body. That changes nothing. The
person runs `kelta approve <plan>` on a signed-in session. The CLI builds the request from its own
copy of the contract, shows it, and on a yes **sends it with the person's own session**. The platform
then decides that request as for any other request from that person. So the agent never holds a
write it could misuse, and a credential the operation returns (a claim link) reaches only the
person's terminal. The PAT refusal on credential-issuing routes (`pat-no-credential-issuance`)
applies unchanged, because the person's request is an OIDC session request.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| The tags, the agent surface and the security areas | p8/04 R1–R11: `generated/agent-operations.json`, `generated/agent-surface.json`, `schemas/agent/security-areas.json` | which operations are read and which are plan (R1, R6); the generated grant (R2) |
| The two-sided decision and its one choke point | p5/01 C11, kn-core `core-authz` (`Caller` built once at admission) | the read-only set (R4) |
| `delegationGrantable` in the permission catalog | kn-core `metadata/system/records/permissions.json` | its sibling `delegationReadable` (R3) |
| Config plan → digest → apply, and C10's approval | p2/31 R24, R50; p5/15 C5, C10, C14 (`kelta approve --digest`) | the `basis` of a config operation plan (R11); the existing approve command, which this slice extends (R13) |
| `tenant-module-plans`, `tenant-module-applies` | p4/03 C5–C9 | the `basis` of a module operation plan (R11) |
| `refresh-plans`, `refreshes` | p6/03 | the `basis` of a sandbox refresh operation plan (R11) |
| `credential-issuance` route tag, the policy `pat-no-credential-issuance` | p2/01 C2; kn-edge `route-policies.cedar` | the approval route (R12); the person's request (R15) |
| p5/14's record read tools, p8/05's generated tools | kn-mcp `catalog.rs` | reading system collections (R6); the plan-tier tools (R9) |

### Terms

| Term | Meaning |
|---|---|
| read-only delegated permission | A system permission that the install's delegation side holds for read-tier operations only (R3, R4). |
| read-tier operation | An operation whose `x-kn-agent.tier` is `read` (p8/04 R2, R3), as listed in `generated/agent-operations.json`. Every other operation, tagged or not, is a write for this rule. |
| operation plan | A row of the new system collection `operation-plans`: one plan-tier operation, its parameters and its body, waiting for a person (R7). |
| basis | The digest of an existing plan that an operation plan applies: a config plan, a module plan or a refresh plan (R11). |
| approver | The signed-in person who runs `kelta approve` on an operation plan (R12). |

### Assumptions about p8/05

p8/05 (generated operation tools) is being specced in parallel. This spec assumes:

- **A1.** p8/05 generates one MCP tool for each operation tagged `expose: tool`, from
  `generated/agent-operations.json`. The tool's input schema comes from the operation's parameters
  and body. The tool is listed only when the caller's meet passes the operation's permission check,
  read-only set included (R4).
- **A2.** For `tier: read` and `tier: write`, the tool calls the operation with the delegated token.
  This slice adds nothing to that path. It only makes the reads in scope pass authz.
- **A3.** For `tier: plan`, the tool's call is `POST /api/operation-plans` (R9), never the
  operation. If p8/05 lists no plan-tier tool, this slice's build adds that branch to p8/05's
  generator. It does not write a second generator.
- **A4.** kn-mcp's platform seam (`platform::Api`, p5/14 design call 8) can call kn-identity's
  issuer base and module routes as well as `/api/**`, always with the call's delegated token.

If p8/05 lands with a different mechanism, the build PR maps R6, R9 and R10 onto it and fixes this
section in the same PR. The assumptions are in the shared notes for p8/05's session.

## 1. Scope

Inventory rows:

- `mcp.admin-read` (new): an agent reads security administration as its caller.
- `mcp.operation-plans` (new): plan-tier writes become operation plans, and a person approves them.
- `identity.delegated-read` (new): kn-identity's read-tier routes admit a delegated token.
- `mcp.agent-parity` (p8/04): the p8/06 rows of its table turn ✓.

This slice serves the "→ p8/06" rows of p8/04's tag table:

| Area | Reads (tool, read) | Plans (tool, plan) |
|---|---|---|
| Search (`core/search.yaml`) | `listSearchIndexes`, `getSearchReindex` | `startSearchReindex` |
| Admin settings (`core/settings.yaml` `admin/*`) | `listAdminSettings`, `getAdminSetting`, `listSettingValues`, `getSettingValue` | `createSettingValue`, `updateSettingValue`, `deleteSettingValue` |
| Credentials (`core/credentials.yaml`) | `listCredentialTypes`, `getCredentialType`, `listCredentials`, `getCredential`, `listCredentialTests`, `getCredentialTest` | `deleteCredential`, `createCredentialTest` (§5 Q1) |
| Tenant modules (`core/tenant-modules.yaml`, tenant `module-versions.yaml`, `module-events.yaml` dead letters) | `listTenantModules`, `getTenantModule`, `planTenantModule` (compute-only), `listTenantModuleApplies`, `getTenantModuleApply`, `listModuleVersions`, `getModuleVersion`, `listTenantModuleDeadLetters`, `getTenantModuleDeadLetter` | `updateTenantModule`, `applyTenantModulePlan`, `fetchModuleVersion`, `deleteModuleVersion`, `deleteTenantModuleDeadLetter`, `createTenantModuleDeadLetterReplay` |
| Sandboxes, OIDC discovery (`core/sandboxes.yaml`, `oidc-provider-discoveries.yaml`) | `listSandboxes`, `getSandbox`, `planSandboxRefresh` (compute-only) | `createSandbox`, `updateSandbox`, `deleteSandbox`, `refreshSandbox`, `archiveSandbox`, `createOidcProviderDiscovery` |
| Notify (`notify/email-messages.yaml`) | `listEmailMessages`, `getEmailMessage` | `sendEmailMessage` (the test send) |
| Identity admin (`identity/admin.yaml`) | `user-delivery-work` GET | `mintClaimLink`, `requestUserInvitation`, `requestAdminPasswordReset`, account unlocks, email verifications |
| Connected apps (`identity/connected-apps.yaml`) | `listConnectedAppGrants`, `getConnectedAppGrant` | `revokeConnectedAppGrant` (secrets stay `never` `secret`) |
| Observability (`modules/kn-observability.yaml`) | all six GETs | — |
| System collections | every one with `agent.read: true` (R2) | writes of every one with `agent.write: plan`, through the records operations (R8) |

Out of scope:

- platform operations (`never` `platform`; p8/04 Q1, decided);
- personal `me/*` state (p8/05; p8/04 Q2, decided);
- everything tagged `never`: secrets, the caller's own credentials, module principals, transport.

The black-box cases are `acceptance/platform-modules/tests/mcp-admin.spec.ts` (`forSlice('p8/06')`)
and `acceptance/platform-modules/tests/cli-approve.spec.ts`. No earlier gate suite moves. The Phase
8 gate list gains both files.

## 2. Behavior to keep

These are the rules this slice must not break, with where each is defined now.

| # | Rule | Where it is today |
|---|---|---|
| K1 | The agent reaches only what both sides allow: the caller as themself, and the install's delegation grant set. Rows, owner scope and sharing are the caller's alone. | p5/01 C11 |
| K2 | A delegated token never issues a credential, opens a session, approves a plan, writes a guard setting or activates a flow. Every rule written `amr != oidc` binds it. | p5/01 C12, p5/15 C7, C9 |
| K3 | A PAT never issues a credential: a route tagged `credential-issuance` refuses `amr: pat`. | p2/01 C2 |
| K4 | A config apply applies exactly the plan its digest names. A destructive delegated apply consumes only an approval that its own person made in a session. | p2/31 R24, R50; p5/15 C5, C10 |
| K5 | A module apply and a sandbox refresh apply only a plan they recompute and match. | p4/03 C9; p6/03 |
| K6 | A secret never reaches a generic read path. `credentials` serves no secret. | rule 5; p3/05 C9 |
| K7 | kn-mcp keeps nothing between requests, holds no credential of its own and never widens what its caller may do. | p5/14 C11, C18; `kn-mcp/CLAUDE.md` → Rules |
| K8 | A new delegated grant is a consent change: the upgrade lists it as `consent.widened`, and the consenting admin must hold it (`CONSENT_EXCEEDS_CALLER`). | p4/03 C9, C25; p5/01 C5 |

## 3. Deliberate changes

### A. Reads (`mcp.admin-read`, `identity.delegated-read`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R1 | **The route table knows each operation's tier.** The generated `agent-operations.json` (p8/04 R6) is compiled into every service's route table as one member per route, `agentTier` (`read`, `write`, `plan` or absent for `never`). Core's router, kn-identity's router and the edge's registry rows carry it. A route-table snapshot test (rule 7) in each service fails when a route's `agentTier` differs from the contract's tag. An untagged route has no `agentTier` and counts as a write. | no | One source for "is this a read", so the three enforcement points cannot disagree. Absent means write, which fails closed |
| R2 | **kn-mcp's grant is generated from p8/04's collection tags.** A new script, `node kn-protocol/scripts/agent-grant.mjs`, reads `generated/agent-surface.json` and the permission catalog, and writes into `kn-protocol/modules/kn-mcp/kn-module.json`:<br>• `permissions.delegated.objects`: `read` on every system collection with `agent.read: true`, sorted by name. Today that is `collections`, `fields` and `users`.<br>• `permissions.delegated.readOnlySystem` (R3): the permissions that a `read`-tier operation in scope, or an `agent.read` collection's `readPermission`, needs and the catalog marks `delegationGrantable: false`.<br>• `permissions.delegated.system`: unchanged (`VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_WORKFLOWS`), plus the delegable read permissions the same reads need (`VIEW_CREDENTIALS`, kn-notify's email-log read permission, `KN_OBSERVABILITY__READ`).<br>`userCollections` and `directActions` stay as written. `--check` fails when the manifest is stale. The script also fails when a needed permission is neither delegable nor `delegationReadable`. That makes the decision visible in the PR that adds the read. The Protocol job runs it beside p8/04's surface check. The manifest's `description` and `docs/agents/configuration.md` name the read-only grants. kn-core's `config_types_opened_by_kn_mcps_grants` gains the readable-type list. | yes (consent) | Scope 1: a grant generated from data, so a newly tagged collection does not need a hand edit in kn-mcp (rule 1). The script picks; Craig reviews the diff |
| R3 | **`delegationReadable` in the permission catalog, and `readOnlySystem` in the manifest** (kn-protocol `manifest.v2`, permission catalog schema; amends p5/01 C2). This is a new boolean catalog attribute, default `false`. The seed sets it `true` for `MANAGE_USERS`, `MANAGE_CONNECTED_APPS`, `MANAGE_SANDBOXES` and `MANAGE_EGRESS`. It stays `false` for `MODIFY_ALL_DATA`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_TENANTS`, every `platformOnly` permission and `MANAGE_MODULES`, which no read needs. `permissions.delegated.readOnlySystem` lists 0–16 permission names, each `delegationReadable: true` and not also in `delegated.system`. Otherwise the plan refuses it `PERMISSION_NOT_GRANTABLE` with `meta.reason: "delegated-read"`. **Consent** lists it as `{kind: "readOnlySystem", permissions, setupGrade}` with the disclosure "This module may read what these permissions show, for each signed-in caller who holds them. It can never use them to change anything." The consenting admin must hold each one (K8). Adding one widens the consent. It is stored as a `delegation` profile attribute, `delegatedReadOnlySystem` (read-only, written only by `MODULE_HOST`). | yes (consent, modules) | Q3 of p5/01 made these permissions non-delegable because their writes mint credentials. A read mints nothing. A separate list, rather than a flag on `system`, keeps every existing check of `system` unchanged |
| R4 | **The read-only set in the two-sided decision** (core-authz; amends p5/01 C11). The delegation side's grant set gains `read_only_system`. A permission check carries the operation's intent: `Read` when the matched route's `agentTier` is `read`, and `Write` otherwise. A record route's `readPermission` check is `Read`. Every `writePermission`, action, setting and hook check is `Write`. On the delegation side, a `Read` check passes when the permission is in `system` or in `read_only_system`, and a `Write` check consults `system` only. The `Caller` is still built once at admission (p5/01 C11's choke point), with the two sets kept apart. A delegated request whose route has no `agentTier`, or a `plan`/`write` one, therefore never sees a read-only permission. A source scan test fails the build if any reader of held grants merges the two sets. `GET /api/me/permissions` serves the meet as today, plus `readOnlySystemPermissions` for a delegated caller, so kn-mcp's catalog can list a read tool. | yes (`/api/me/permissions`) | One choke point (K1). The intent comes from the route row (R1), not from the handler, so a handler cannot widen it |
| R5 | **kn-identity admits a delegated token on its read-tier routes** (amends p5/01 C12; kn-identity's router). A bearer route of kn-identity admits `auth_method: delegated` exactly when its `agentTier` is `read` (R1). Today those routes are `GET user-delivery-work/{operationId}`, `GET connected-app-grants` and `GET connected-app-grants/{id}`. Every other bearer route keeps `internal` only. The route-table test `no_bearer_route_admits_delegated` becomes `only_read_tier_routes_admit_delegated`. kn-identity reads the caller's authority from core as today, sending the token's `act.sub`, so core answers the meet with the read-only set (R4). The routes' "Not an OIDC session" refusal becomes "not an OIDC session or a delegated read". The edge rule from p5/01 C12, a delegated token refused on session-only routes, is unchanged: no read-tier route is session-only. | yes | Rule 2 above. Admin reads in kn-identity are reads like core's, and the same table decides them |
| R6 | **System collections in kn-mcp's read tools** (amends p5/14 C11, C12, C15). `list_records`, `get_record`, `describe_collection` and the resource `kn://collections/{name}` take, in their `collection` enum, every system collection that the caller may read (its `readPermission` on the meet, read-only set included) and that the delegated grant reads (R2). The write tools' enums stay user collections only. `list_collections` without `includeSystem` is unchanged, and with it, it marks each system collection `agentRead: true` or `false`. `max-collections` bounds the sum. | yes | Scope 1. p5/14's enums held user collections only because the grant reached no other |
| R7 | **kn-observability's reads through an opt-in on the module route** (kn-protocol `module-routes.v1`; amends p4/06 C10, C13 and p5/01 C12). A module route entry may declare `agentRead: true` when its `methods` are `GET` only, `auth` is `required` and it has no `actsFor`. Otherwise the package check refuses it `INVALID_PACKAGE` `ROUTES` at `/routes/<n>/agentRead`. The edge and core admit a delegated token on such a route, decide its `permission` on the meet (R4, `Read`), and forward it as today: a platform native route call with no delegated token, so the module acts as itself for the caller's tenant (p5/17 C11, C15). kn-observability's six routes declare it (a new module minor version). A route without it keeps the `403`. `agentRead` joins the route's consent capability. p8/04's lint checks that every `agentRead` route is tagged `tool` `read`. | yes (modules) | Rule 3 above. kn-observability already scopes every query to the signed call's tenant and checks its permission. An opt-in per route keeps "a module never makes another act for the user" true for every route that did not choose it |

### B. Plans (`mcp.operation-plans`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R8 | **A delegated token never performs a plan-tier operation.** Core, kn-identity and kn-notify refuse a delegated request whose route has `agentTier: plan` with `403 OPERATION_NEEDS_APPROVAL`, before the handler. `meta` holds `{operation: <operationId>}`, and the detail says to create an operation plan. The generic records routes are decided per collection: a delegated create, update or delete of a system collection tagged `agent.write: plan` gets the same refusal with `meta.collection`. **One exception:** the config routes (`expose: config`, p8/04 R5) keep p5/15's rules unchanged (K4). A config apply of types the agent may write still applies with its digest, under C10 when destructive. A config step on a security type is already `unwritable` with reason `delegated`, and its apply goes through R11. The grant (R2) already refuses most of these writes. This rule makes the refusal one named code that does not depend on a grant list. | yes | D-A: an agent drafts and a person applies. A refusal that names the operation lets the agent turn it into a plan without guessing |
| R9 | **`POST /api/operation-plans` stores a plan and changes nothing else** (kn-protocol `openapi/core/operation-plans.yaml`, `schemas/agent/operation-plan.v1.schema.json`; tag `tool` `write`). The body's attributes:<br>• `operation`: an `operationId` from `agent-operations.json` with `tier: plan`. For the records operations, a collection whose `agent.write` is `plan`. Anything else is `422 OPERATION_NOT_PLANNABLE`.<br>• `parameters`: the operation's path and query parameters, by name. Each is checked against the contract's parameter schema. `slug` is not accepted: it is the URL's tenant.<br>• `body`: the request document, at most `operations.plans.max-body-bytes` (setting, 1024–262144, default 65536). Core checks it against the operation's request schema from the generated list, so a malformed plan fails now and not at approval: `400` with `source.pointer` under `/data/attributes/body`.<br>• `basis`: required for the three operations with a plan of their own (R11). Otherwise absent.<br>• `note`: the agent's explanation, 0–2000 characters, shown to the person as the agent's words (R13).<br>The answer is `201` with the plan: `state: pending`, `expiresAt`, `requestedBy` the caller, `via` the install's principal (the `actorVia` relationship), and `approveCommand`, which is `kelta approve <id>`. Who may create one: any caller of the tenant, delegated or not, for an operation they could call **except** for its tier. For a delegated caller that means the operation's permission on the meet, read-only set included. The plan never confers that permission, because the person's own request is decided at apply (R15). A caller has at most `operations.plans.max-pending` (1–1000, default 50) plans pending, else `429 TOO_MANY_PENDING_PLANS`. A plan expires after `operations.plans.ttl-seconds` (300–86400, default 3600). These settings are tenant scope with platform defaults (rule 1). | yes | Scope 3: one plan shape for every operation that has none, built from the contract, so a new plan-tier operation needs no code here |
| R10 | **`operation-plans` is a system collection** (kn-core `metadata/system/collections/operation-plans.json`; `readOnly` to the generic record routes; `readPermission: []`, with owner scope `requestedBy`, so a caller reads their own plans). An admin with `VIEW_SETUP` reads them all. `agent: {read: true, write: never, reason: human-approval}` (§5 Q3). Its rows hold no secret: every plan-tier operation is one p8/04 R4 keeps out of `secret` (R16 checks this). State moves only forward: `pending` → `approved` → `applied`, `failed` or `unknown`; `pending` → `rejected` or `expired`. Its writer is closed: only R9, R12 and R14 write it, under RLS. Its history is the audit (R17). | yes | A row the agent can read back ("was it approved?") through the same record tools, with nothing new to cache |
| R11 | **An existing plan is the basis, never a copy.** `applyConfig` (`POST /api/admin/config/applies`), `applyTenantModulePlan` and `refreshSandbox` take `basis: {kind: "config" \| "tenant-module" \| "sandbox-refresh", digest}`. The agent made that plan first with the compute-only operation, which is a read: `plan_config`, `planTenantModule`, `planSandboxRefresh`. The body is the plan request itself, as the apply takes it. At approval the CLI recomputes that plan as the person (R13) and refuses a digest that differs (`PLAN_CHANGED`, as p5/15 C14). The apply then recomputes it under its own locks, as K4 and K5 already require. For a config basis, `allowDestructive` is in the body, so the person sees it. A person's session apply needs no R50 approval (p2/31 R32). | yes | Scope 3: reuse the three digests. The basis binds the person's yes to the steps the agent showed |
| R12 | **`POST /api/operation-plans/{id}/approvals` marks one plan approved, once** (tags `credential-issuance` and `session-only`; agent tag `never` `human-approval`). It needs `amr: oidc`: the edge's `pat-no-credential-issuance` policy refuses a PAT, p5/01 C12 refuses a delegated token, and core checks again. The approver must be the plan's `requestedBy` (§5 Q2), else `403 FORBIDDEN`. The plan must be `pending` and unexpired, else `409 PLAN_NOT_PENDING` with `meta.state`. A second approval is that same `409`, so a plan is approved at most once. The answer is the plan, now `approved` with `approvedAt`. Core does not perform the operation. | yes | A person's yes, recorded where a PAT, a delegated token and a different user cannot make it (K2, K3) |
| R13 | **`kelta approve <plan-id>`** (kn-cli `src/commands/approve.ts`; extends p5/15 C14, whose `--digest -f` form stays). With a plan id, the CLI:<br>1. needs a session profile, and refuses a PAT profile with exit 1 before any request;<br>2. reads the plan;<br>3. builds the request from the CLI's own bundled copy of `agent-operations.json`: method and path template by `operation`, parameters substituted and percent-encoded, the profile's own origin and slug. It never uses a URL, path or method from the row. An operation it does not know, or one that is not `tier: plan`, is `PLAN_UNKNOWN_OPERATION` (exit 5): a newer server needs a newer CLI;<br>4. prints the operation's summary, the method and path, the body, and the referenced records' display values. These are read as the person for each `x-kn-ref` id in the request schema, such as the user of an invitation. It prints the `note` under a heading that says it is the agent's text;<br>5. for a basis, recomputes the plan as the person, prints it as `kelta config apply` does (p5/20 C16), and refuses a changed digest (`PLAN_CHANGED`, exit 5);<br>6. asks on a terminal. `--yes` skips the question. Off a terminal without `--yes`, it is `CONFIRMATION_REQUIRED` (exit 2) before any write;<br>7. sends R12's approval, then the request with the person's session and the header `Kn-Operation-Plan: <id>`;<br>8. prints the answer to the terminal only, and sends R14's outcome.<br>`kelta approve <id> --reject` sets `rejected`. `kelta approve --list` lists the person's pending plans. | yes | The person performs the change with their own authority on their own device. A row cannot steer their session anywhere else, because the CLI builds the request from the contract it ships with |
| R14 | **`PATCH /api/operation-plans/{id}` records the outcome** (session only, approver only, `approved` state only; agent tag `never` `human-approval`). The body is `{outcome: {status, errorCodes}}` and nothing else: the HTTP status and the JSON:API error `code`s, at most 20. Any other member is `400`. `2xx` sets `applied`. Anything else sets `failed`. An `approved` plan with no outcome after `operations.plans.ttl-seconds` more becomes `unknown`, and the CLI says so: the operation may have run. The answer body of the person's request, such as a claim link's `url`, is never sent to the platform. | yes | The agent can read whether its plan ran, and nothing an operation returned to the person reaches the agent |
| R15 | **The person's request is an ordinary request.** The services that perform the operation decide it as for any request on that session. The person's own permissions apply, `pat-no-credential-issuance` applies (an OIDC session passes it, K3), session-only rules apply, R50 is not needed for a session, and audit records `actor` the person. Each service that serves a plan-tier operation writes `Kn-Operation-Plan`, when it holds a UUID, into that request's audit event as `operationPlanId`. The header is evidence only and grants nothing. The edge forwards it as an end-to-end header. | yes (audit) | Scope 4: the credential-issuing routes keep their refusal word for word, because the plan path adds no new caller kind |
| R16 | **The tag rules that keep secrets human-only** (extends p8/04 R11's lint). An operation tagged `plan` must not have a response schema with `writeOnly` secret members other than the claim link `url`, and it must not carry `x-kn-secret` in its request. The claim link is allowed because R13 prints it to the terminal only. The lint also fails a `plan` operation whose request schema has no `x-kn-ref` on an id that names a record, so R13 can always show the person what it targets. A `never` `secret` or `caller-credential` operation is refused by R9 as not plannable. | no | D-A: secrets, tokens and passwords stay human-only, checked on the contract and not trusted to a reviewer |
| R17 | **Events and audit.** Creating, approving, rejecting and expiring a plan, and its outcome, are audit events `operation-plan.created`, `.approved`, `.rejected`, `.expired`, `.applied`, `.failed` and `.unknown`. Each carries `actor`, `actor.via` (p5/01 C18), `operation`, the basis digest, and never the body. They go through the transactional outbox (rule 8). Expiry is a job-queue task per tenant, under that tenant's `TenantTx` (rule 4). | yes (audit) | An admin can see what agents proposed and who approved it |

### C. kn-mcp

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R18 | **The catalog.** The reads in scope are p8/05's generated tools (A1, A2), listed when the meet, read-only set included, passes them. Each plan-tier operation is one generated tool (A3) whose description starts "Drafts a change for your person to approve" and whose annotations are `readOnlyHint: false`, `destructiveHint: false` and `idempotentHint: false`. Its result is the created plan, and it adds `approval: {command}` with `kelta approve <id>`. Two fixed tools read the plans back: `list_operation_plans` and `get_operation_plan` (read-only). A call refused with R8's `OPERATION_NEEDS_APPROVAL` names in its tool error the plan-tier tool to use instead. | yes | One place the agent learns "you draft, the person applies" |
| R19 | **Docs and instructions.** A new agent doc topic, `administration` (`kn://docs/administration`), explains: the read-only grants; that a plan changes nothing; that the agent shows the person the plan and the command; that it reads the plan's state; and that a secret never comes back to it. The packaged `instructions.md` says the same in two sentences. | yes | p5/14 C15: docs are package data |
| R20 | **Version.** kn-mcp's next minor version (1.5.0, or the one after p8/05's or p8/07's if either lands first). The manifest and `Cargo.toml` move together, and the route table is unchanged (only grows). An install upgrades by its admin's plan and apply, and `consent.widened` lists the new `objects`, `system` and `readOnlySystem` entries (K8). | yes (consent) | p4/03 C25: nothing upgrades on its own |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A server that performs the approved operation for the person | It would need to carry the person's credential from the approval to another service (kn-identity, kn-notify) and would make core a proxy for every plan-tier route. The person's CLI already holds a session (R13). | p5/15 C14 already sends the approval from the CLI |
| Approval in the shell | The shell's approval UI is a later slice. `kelta approve` covers the job now, and the routes (R12, R14) are what a shell page would call | — |
| An approval by a person other than the requester | §5 Q2 | — |
| Platform-tier admin (tenants, tiers, platform credentials and admins, signing keys, platform audit) | `never` `platform` (p8/04 Q1, decided) | p8/04 §5 |

## 5. Open questions

For Craig. Each has the extractor's recommendation.

- **Q1. Credential tests: `write` or `plan`?** p8/04's table tags `POST credential-tests` as `write`.
  That route needs `MANAGE_CREDENTIALS`, which is not delegable. It also uses the stored secret
  against an outside host, and `credentials` is one of p8/04 R11's security areas, whose lint
  refuses `write`. *Recommendation:* `plan`. The test changes no setting, but it spends the secret
  on the network. p8/04's tag changes with this answer.
- **Q2. Who may approve an operation plan?** *Recommendation:* only the person whose agent made it
  (R12). This matches p5/15 C10's binding: a person approves for their own agent, never for another
  user's. The alternative is any person who could perform the operation, with the approver's own
  authority deciding at apply (R15). That gives a four-eyes flow for free, but it lets one user's
  agent queue work in another user's inbox. If wanted, it is a setting later
  (`operations.plans.approver`).
- **Q3. A new `never` reason, `human-approval`.** The approval and outcome routes (R12, R14) and the
  `operation-plans` collection's writes fit none of p8/04 R4's reasons. p8/04 says a new reason
  needs Craig. *Recommendation:* add it, defined as "the operation is a person's approval of an
  agent's plan".
- **Q4. The consent bound on read-only grants.** The consenting admin must hold every read-only
  grant (K8). A custom admin profile without `MANAGE_SANDBOXES` could then no longer upgrade
  kn-mcp. *Recommendation:* keep the bound. System Administrator holds all four. An admin who lacks
  one is exactly the person who should not hand an agent its reads. Optional consent per grant
  would be a new generic consent feature, and is a separate slice if wanted.
- **Q5. Delegating another module's permission.** R2 puts `KN_OBSERVABILITY__READ` and kn-notify's
  email-log permission in kn-mcp's `delegated.system`. *Recommendation:* allow a manifest to
  delegate a `delegationGrantable` permission of another module. That module's catalog row decides,
  so it stays data. If p4/02 refuses foreign names today, the build amends that check in its PR.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| K1–K8 | The p5/01, p5/14, p5/15 and p2/01 suites stay green (unchanged) | existing |
| R1 | `kn_core::routes::tests::agent_tier_matches_the_contract`; `kn_identity::routes::tests::agent_tier_matches_the_contract`; `kn_edge_core::registry::tests::rows_carry_agent_tier` | kn-core, kn-identity, kn-edge unit |
| R2 | `agent-grant › writes objects, system and readOnlySystem from the surface`; `› fails a needed permission that is neither delegable nor readable`; `--check` on a stale manifest fails | `kn-protocol/scripts/agent-grant.test.mjs`; CI Protocol job |
| R3 | `core_modules::plan::tests::read_only_system_needs_delegation_readable`, `::read_only_system_is_consented_and_widens`; `kn_core::authz_it::delegated::consent_exceeds_caller_on_a_read_only_grant` | kn-core |
| R4 | `core_authz::delegated::tests::{read_only_passes_a_read_tier_route, read_only_never_passes_a_write_check, an_untagged_route_is_a_write, read_permission_of_a_record_list_is_read}`; `core_authz::delegated::tests::no_reader_merges_the_sets` (source scan) | kn-core unit |
| R4 | `mcp-admin.spec.ts › as tenant A's admin › list_records of connected-apps, sandboxes and egress-hosts returns rows`; `› update_record of profiles is OPERATION_NEEDS_APPROVAL` | acceptance |
| R5 | `kn_identity::routes::tests::only_read_tier_routes_admit_delegated`; `mcp-admin.spec.ts › lists a connected app's grants and reads delivery work`; `› a delegated token on POST user-invitations is refused` | kn-identity unit; acceptance |
| R6 | `kn_mcp::catalog::tests::{system_collections_in_read_enums_only, list_collections_marks_agent_read}` | kn-mcp unit |
| R7 | `kn_routes::module::tests::agent_read_needs_get_required_and_no_acts_for`; `kn_core::modules_it::route_calls::a_delegated_get_on_an_agent_read_route_is_forwarded`, `::a_route_without_agent_read_stays_403`; `mcp-admin.spec.ts › reads the request log through kn-observability` | kn-sdk-rust, kn-core; acceptance |
| R8 | `kn_core::authz_it::delegated::a_plan_tier_route_is_operation_needs_approval`, `::a_plan_collection_write_is_operation_needs_approval`, `::config_routes_keep_p5_15`; `mcp-admin.spec.ts › a direct reindex is refused with the plan tool named` | kn-core; acceptance |
| R9 | `kn_core::plans_it::{create_stores_and_changes_nothing, not_plannable_operation_is_422, a_body_against_the_schema, too_many_pending_is_429, slug_is_the_urls}`; `mcp-admin.spec.ts › an invitation plan changes nothing until approved` | kn-core; acceptance |
| R10 | `core_model::package::tests::operation_plans_is_read_only_to_records`; `kn_core::plans_it::{a_caller_reads_only_their_plans, states_move_forward_only}` | kn-core |
| R11 | `kn_core::plans_it::basis_required_for_the_three_applies`; `cli-approve.spec.ts › a module plan whose digest moved is PLAN_CHANGED`; `› a config plan of profiles applies as the person` | kn-core; acceptance |
| R12 | `cli-approve.spec.ts › a PAT profile is refused`; `› a second approval is PLAN_NOT_PENDING`; `› another user cannot approve`; `kn_core::plans_it::a_delegated_approval_is_refused` | acceptance; kn-core |
| R13 | `kn-cli approve.test.ts › builds the request from the bundled contract, never the row`; `› an unknown operation is PLAN_UNKNOWN_OPERATION`; `› off a terminal without --yes is CONFIRMATION_REQUIRED`; `› prints the note as the agent's text`; `› --reject and --list` | kn-cli unit |
| R14 | `kn_core::plans_it::{outcome_takes_status_and_codes_only, unknown_after_ttl}`; `cli-approve.spec.ts › a claim link plan prints the link to the terminal and the plan holds no url` | kn-core; acceptance |
| R15 | `cli-approve.spec.ts › the approved invitation is audited with the person as actor and the plan id`; `› a person without MANAGE_USERS approves and the request is 403` | acceptance |
| R16 | `jsonapi-lint › agent › a plan operation with a secret member fails`; `› a plan operation without x-kn-ref on a record id fails` | `kn-protocol/scripts/jsonapi-lint.test.mjs` |
| R17 | `kn_core::audit_writer::it::operation_plan_events_carry_via_and_no_body`; `kn_core::plans_it::expiry_runs_per_tenant` | kn-core |
| R18 | `kn_mcp::catalog::tests::{plan_tools_post_operation_plans, plan_tool_annotations, needs_approval_names_the_plan_tool}`; `mcp-admin.spec.ts › get_operation_plan shows applied after kelta approve` | kn-mcp; acceptance |
| R19 | `kn_mcp::resources::tests::administration_doc_is_listed`; review | kn-mcp; PR |
| R20 | `kn_mcp::tests::version_files`, `route_table_only_grows`; `mcp-admin.spec.ts › the upgrade's consent lists the read-only grants` | kn-mcp; acceptance |

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/openapi/core/operation-plans.yaml`; `schemas/agent/operation-plan.v1.schema.json`; `scripts/agent-grant.mjs` and its test; `kn-core/metadata/system/collections/operation-plans.json`; the settings `operations.plans.ttl-seconds`, `.max-pending`, `.max-body-bytes` (kn-core's setting definitions); the errors `OPERATION_NEEDS_APPROVAL`, `OPERATION_NOT_PLANNABLE`, `TOO_MANY_PENDING_PLANS`, `PLAN_NOT_PENDING` (`errors.yaml`) |
| Changed | `modules/kn-mcp/kn-module.json` (generated grant, version); `schemas/modules/manifest.v2` (`readOnlySystem`); the permission catalog schema and `kn-core/metadata/system/records/permissions.json` (`delegationReadable`); `schemas/modules/module-routes.v1` (`agentRead`); `modules/kn-observability/package/module-routes.json` (`agentRead` on six routes; version); `openapi/core/me.yaml` (`readOnlySystemPermissions`); `openapi/identity/admin.yaml` and `connected-apps.yaml` (descriptions of R5); `schemas/agent/security-areas.json` and the lint (R16); `cli/` error codes (`PLAN_UNKNOWN_OPERATION`); the route tables of core, kn-identity and kn-edge (`agentTier`) |

The kn-mcp and kn-observability package digests move (`node kn-protocol/scripts/module-packages.mjs`).
The system package's `sha256` pins move for the new collection. `kn-core/scripts/precheck.sh` catches
a stale pin.

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the catalog (R18), the grant is generated (R2), the plan rule.
- `kn-mcp/docs/agents/administration.md` (new) and `instructions.md`.
- `kn-core/CLAUDE.md`: the read-only set, the `agentTier` route member and `operation-plans`.
- `kn-identity/CLAUDE.md`: the read-tier delegated rule (R5).
- `kn-cli/CLAUDE.md`: `kelta approve <id>`.
- `kn-protocol/README.md`: rows for `operation-plans.yaml`, the plan schema and `agent-grant.mjs`.
- `.github/security-paths.yaml`: `kn-cli/src/commands/approve.ts` (it performs a person's request
  from a row an agent wrote), and kn-core's `core-plans` module (spec p8/06).
- `inventory/features.yaml`: the three new rows; `mcp.agent-parity`'s p8/06 rows.
- `specs/p8/README.md` row; this status line.
