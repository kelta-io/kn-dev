# P8.06 — kn-mcp admin read and plan: security administration an agent reads, and changes a person approves

> **Status:** ✅ Built: [#922](https://github.com/kelta-io/kn-dev/pull/922), merged 2026-12-02 after Craig's review; R7 built 2026-12-08 with p8/05 C9, on Craig's design call (§10 D4). §5
> answered (extractor, 2026-12-01; revised the same day for the reviewer bot's review of
> kelta-io/kn-dev#909, §9). §10 lists where the build differs from this text and why. R18 amended and R18a added 2026-12-31 (D14). **Security
> slice:** it changes kn-mcp's delegated grant, core-authz's two-sided decision, kn-identity's and
> kn-notify's admission of a delegated token (spec p5/01 C11, C12), core's internal principal read,
> kn-sdk-rust's `PlatformClient` reach and kn-cli's approve command. Craig reviews this spec
> (CLAUDE.md rule 10). Every code PR waits for Craig.
> **Depends on:** [p8/04](04-agent-parity-guard.md) (the tags; on main) and
> [p8/05](05-mcp-operation-tools.md) (the generated tools, `agent-tools.json`, `gate`,
> `delegatedCallers`; on main). This slice amends both where §3 says so, and lands those amendments
> in its own build PRs.
> **Repos (directories of kn-dev):** `kn-protocol/`, `kn-core/` (core-authz, core-modules, a new
> `core-plans` module, system metadata), `kn-identity/`, `kn-notify/`, `kn-edge/` (route rows
> only), `kn-observability/` (route data only), `kn-sdk-rust/` (`kn-module`'s `PlatformClient`),
> `kn-mcp/`, `kn-cli/`, `acceptance/platform-modules/`.
> **Extractor session:** the p8/06 extractor session, 2026-12-01. **Implementer session:** a
> different session (CLAUDE.md → Spec workflow).
> **Reference:** none. Today's Kelta has no agent path to security administration. The jobs kept are
> the admin jobs the shell does today (p8/04 §0). Every claim about kn-dev was checked at `8456197f`.
> **Amended by p8/41** ([kn-dev spec p8/41](41-mcp-small-tool-list.md), 2026-12-30): R6: configuration and log collections are named on the admin address only (R16); R17 and D9: the `admin` toolset and its drafts are on the admin address, within its own budget (R10, R15).

## 0. Why

Craig decided on 2026-12-01 (p8/04 D-A):

- agents may read security administration and draft changes to it as plans;
- a person approves each apply;
- secrets, tokens and passwords stay human-only.

kn-mcp 1.4.0 cannot do the first half. Its delegated grant reads three system collections
(`collections`, `fields`, `users`) and holds three setup permissions (`VIEW_SETUP`,
`CUSTOMIZE_APPLICATION`, `MANAGE_WORKFLOWS`). Four things shut the rest of security
administration off. Each was checked in the code:

1. **The permissions are not delegable.** Every admin read in scope needs a permission that the
   catalog marks `delegationGrantable: false`: `MANAGE_USERS`, `MANAGE_CONNECTED_APPS`,
   `MANAGE_SANDBOXES`, `MANAGE_EGRESS` (`kn-core/metadata/system/records/permissions.json`;
   spec p5/01 C2, Q3). Q3 made them non-delegable because each can mint a credential or a
   standing authority. That reason covers their **writes**. Reading what they guard mints nothing.
   The compile and each decision withhold a non-delegable grant (core-authz `principal.rs`,
   `DELEGATED_PERMISSIONS`).
2. **kn-identity's admin reads take a signed-in session only.** `GET connected-app-grants`,
   `GET connected-app-grants/{id}` and `GET user-delivery-work/{operationId}` are
   `Credential::OidcAssertion` routes (kn-identity `routes.rs`). They refuse `amr != oidc`
   (`connected_apps/routes.rs`). The edge rows `identity.connected-app-grants` and
   `identity.connected-app-grant` are also tagged `session-only`, and the second row serves the
   revoke (`DELETE`) too.
3. **kn-identity and kn-notify decide from the user's own profile.** Both read the caller's
   authority from core's `GET /internal/principals/{tenantId}/{userId}` (core-authz
   `internal.rs`, `get_principal`), which reads the user's raw profile and knows no install. A
   delegated request decided there would ignore the install's grant set (p5/01 C11).
4. **Module routes refuse a delegated token** at the edge and in core (p5/01 C12). That closes
   kn-observability's reads. p8/05 C9 adds a consented opt-in, `delegatedCallers`, which this slice
   reuses.

The second half has three plan → apply flows already, each with a digest:

- the config plan (p2/31, with the C10 approval of p5/15);
- the module plan (`tenant-module-plans`, p4/03);
- the sandbox refresh plan (`refresh-plans`, p6/03). Only a signed-in owner may compute it
  (core-authz `sandboxes.rs`, `session()`), so an agent cannot.

Every other admin write has no plan: the identity admin actions, a credential delete, a setting
write, a reindex, a test send, a dead-letter replay, a grant revoke. p8/05 generates no tool for
any `plan`-tier operation. Its D2 leaves the design to this slice: "the platform to bind a person's
approval to one exact request and consume it in the operation's own transaction, in core, in
kn-identity and in kn-notify".

### The design in one paragraph

A delegated token gets a second, smaller grant set: **read-only delegated permissions**. A read-only
permission satisfies a check only on a read: a `GET` or `HEAD`, or a compute-only `POST` named in
one code-side list. It never satisfies a write. A delegated token never performs a `plan`-tier
operation. Instead, the agent stores an **operation plan**: the operation, its parameters and its
body, with the digest of that exact request. Storing it changes nothing else. The person runs
`kelta approve <plan>` at a terminal on their signed-in session. The CLI builds the request from
its own copy of the contract, shows it, and on a typed yes **sends it as the person** with the
header `Kn-Operation-Plan`. The service that owns the operation consumes the plan in its own
transaction, or under a reservation for kn-identity and kn-notify. It checks the person, the
operation and the request digest, and it refuses a mismatch before any effect. That service, not
the CLI, records the outcome. No plan-tier operation returns a secret: a claim link is `never`
`secret`. The PAT refusal on credential-issuing routes (`pat-no-credential-issuance`) applies
unchanged, because the person's request is an OIDC session request.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| The tags, the agent surface and the security areas | p8/04 R1–R11 | which operations are read, write or plan (R1, R8) |
| `generated/agent-tools.json`: every `tool`, `records` and `config` operation with its server, path, parameters, request schema and `components` | p8/05 C1 | the plan's request check (R9), the CLI's request build (R13), the secret lint (R16) |
| `gate` in `x-kn-agent` | p8/05 C4 | who may create a plan (R9); listing read and plan tools (R18) |
| `delegatedCallers` and `permissions.delegated.moduleRoutes` | p8/05 C9 | kn-observability's reads (R7) |
| The two-sided decision and its one choke point | p5/01 C11, kn-core `core-authz` | the read-only set (R4); the via-keyed principal read (R5) |
| `delegationGrantable` in the permission catalog | `permissions.json` | its sibling `delegationReadable` (R3) |
| Config plan → digest → apply, and C10's approval | p2/31 R24, R50; p5/15 C5, C10, C14 | the `basis` of a config plan (R11); `kelta approve`, which R13 extends |
| `tenant-module-plans`, `tenant-module-applies` | p4/03 C5–C9 | the `basis` of a module plan (R11) |
| `refresh-plans`, `refreshes` | p6/03 | the refresh the CLI plans as the person (R11) |
| `credential-issuance` route tag, the policy `pat-no-credential-issuance` | p2/01 C2; kn-edge `route-policies.cedar` | the person's request (R15) |

### Terms

| Term | Meaning |
|---|---|
| read-only delegated permission | A system permission that the install's delegation side holds for reads only (R3, R4). |
| read | A `GET` or `HEAD`, or a `POST` in core-authz's `COMPUTE_ONLY` list (R4). Everything else is a write. |
| operation plan | A row of `operation-plans`: one plan-tier operation, its parameters, its body and its request digest, waiting for its person (R9). |
| request digest | SHA-256 over the canonical form of one request (R9). |
| basis | The digest of an existing plan that an operation plan applies: a config plan or a module plan (R11). |

## 1. Scope

Inventory rows:

- `mcp.admin-read` (new): an agent reads security administration as its caller.
- `mcp.operation-plans` (new): plan-tier writes become operation plans that the person performs.
- `identity.delegated-read` (new): kn-identity's admin reads admit a delegated token, decided two-sided.
- `mcp.agent-parity` (p8/04): the p8/06 rows of its table turn ✓.

This slice serves the "→ p8/06" rows of p8/04's tag table:

| Area | Reads (tool, read) | Plans (tool, plan) |
|---|---|---|
| Search (`core/search.yaml`) | `listSearchIndexes`, `getSearchReindex` | `startSearchReindex` |
| Admin settings (`core/settings.yaml` `admin/*`) | `listAdminSettings`, `getAdminSetting`, `listSettingValues`, `getSettingValue` | `createSettingValue`, `updateSettingValue`, `deleteSettingValue` |
| Credentials (`core/credentials.yaml`) | `listCredentialTypes`, `getCredentialType`, `listCredentials`, `getCredential`, `listCredentialTests`, `getCredentialTest` | `deleteCredential`, `createCredentialTest` (§5 Q1) |
| Tenant modules (`core/tenant-modules.yaml`, tenant `module-versions.yaml`, `module-events.yaml` dead letters) | `listTenantModules`, `getTenantModule`, `planTenantModule` (compute-only), `listTenantModuleApplies`, `getTenantModuleApply`, `listModuleVersions`, `getModuleVersion`, `listTenantModuleDeadLetters`, `getTenantModuleDeadLetter` | `updateTenantModule`, `applyTenantModulePlan`, `fetchModuleVersion`, `deleteModuleVersion`, `deleteTenantModuleDeadLetter`, `createTenantModuleDeadLetterReplay` |
| Sandboxes, OIDC discovery (`core/sandboxes.yaml`, `oidc-provider-discoveries.yaml`) | `listSandboxes`, `getSandbox` | `createSandbox`, `updateSandbox`, `deleteSandbox`, `refreshSandbox`, `archiveSandbox`, `createOidcProviderDiscovery` |
| Notify (`notify/email-messages.yaml`) | `listEmailMessages`, `getEmailMessage` | `sendEmailMessage` (the test send) |
| Identity admin (`identity/admin.yaml`) | `getUserDeliveryWork` | `requestUserInvitation`, `requestAdminPasswordReset`, account unlocks, email verifications. `mintClaimLink` becomes `never` `secret` (R16) |
| Connected apps (`identity/connected-apps.yaml`) | `listConnectedAppGrants`, `getConnectedAppGrant` | `revokeConnectedAppGrant` (secrets stay `never` `secret`) |
| Observability (`modules/kn-observability.yaml`) | all eight routes, the two span routes included once they have operations (R7) | — |
| System collections | every one with `agent.read: true` that the grant can reach (R2) | writes of every one with `agent.write: plan`, through the records operations (R8) |

Out of scope:

- platform operations (`never` `platform`; p8/04 Q1, decided);
- personal `me/*` state (p8/05; p8/04 Q2, decided);
- everything tagged `never`: secrets, the caller's own credentials, module principals, transport;
- an approval page in the shell (§4).

The black-box cases are `acceptance/platform-modules/tests/mcp-admin.spec.ts` (`forSlice('p8/06')`)
and `acceptance/platform-modules/tests/cli-approve.spec.ts`. No earlier gate suite moves. The Phase
8 gate list gains both files.

## 2. Behavior to keep

| # | Rule | Where it is today |
|---|---|---|
| K1 | The agent reaches only what both sides allow: the caller as themself, and the install's delegation grant set. Rows, owner scope and sharing are the caller's alone. | p5/01 C11 |
| K2 | A delegated token never issues a credential, opens a session, approves a plan, writes a guard setting or activates a flow. Every rule written `amr != oidc` binds it. | p5/01 C12, p5/15 C7, C9 |
| K3 | A PAT never issues a credential: a route tagged `credential-issuance` refuses `amr: pat`. | p2/01 C2 |
| K4 | A config apply applies exactly the plan its digest names. A destructive delegated apply consumes only an approval that its own person made in a session. | p2/31 R24, R50; p5/15 C5, C10 |
| K5 | A module apply and a sandbox refresh apply only a plan they recompute and match. A sandbox change needs its signed-in owner. | p4/03 C9; p6/03, core-authz `sandboxes.rs` |
| K6 | A secret never reaches a generic read path. `credentials` serves no secret. | rule 5; p3/05 C9 |
| K7 | kn-mcp keeps nothing between requests, holds no credential of its own and never widens what its caller may do. | p5/14 C11, C18; `kn-mcp/CLAUDE.md` → Rules |
| K8 | A new delegated grant is a consent change: the upgrade lists it as `consent.widened`, and the consenting admin must hold it (`CONSENT_EXCEEDS_CALLER`). | p4/03 C9, C25; p5/01 C5 |
| K9 | p8/05 generates no tool for a `plan`-tier operation, and its call path is the only operation-tool path. | p8/05 C5, C8 |

## 3. Deliberate changes

### A. Reads (`mcp.admin-read`, `identity.delegated-read`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R1 | **The service route tables know each operation's tier.** The build compiles p8/04's `x-kn-agent.tier` into the route tables of core, kn-identity and kn-notify as one member per route, `agentTier` (`read`, `write`, `plan`, or absent for `never` and untagged). A route-table snapshot test (rule 7) in each service fails when a route's `agentTier` differs from the contract's tag. `agentTier` decides one thing only: R8's plan-tier refusal. It never grants a read (R4 does that from code). The edge carries no tier: its rows are coarse prefixes such as `core.api` (`/api/**`, every method), so one row covers every tier. | no | One source for "this is a plan operation", in each service that owns plan operations. Answers B5 |
| R2 | **kn-mcp's grant is generated from p8/04's collection tags.** A new script, `node kn-protocol/scripts/agent-grant.mjs`, reads `generated/agent-surface.json` and the permission catalog. It writes into `kn-protocol/modules/kn-mcp/kn-module.json`:<br>• `permissions.delegated.objects`: `read` on each system collection with `agent.read: true` whose `readPermission` the grant can meet. Sorted by name.<br>• `permissions.delegated.readOnlySystem` (R3).<br>• the read permissions it needs in `permissions.delegated.system`.<br>**Meeting a `readPermission`** (an any-of list):<br>1. An empty list, or one with a member already in `delegated.system`, adds nothing.<br>2. Otherwise a member that is `delegationGrantable` is added to `system`. The first one in catalog order is used.<br>3. Otherwise a member that is `delegationReadable` (R3) is added to `readOnlySystem`. The first one in catalog order is used.<br>4. Otherwise the collection is left out of `objects`, and the surface report (p8/04 R9) lists it as "not reachable by delegation". At `8456197f` that is `bulk-jobs` and `bulk-job-results` (`BULK_RECORD_JOBS` only; p8/05 Q1).<br>The plan-tier and read-tier operations in scope add their `gate` the same way. A read-tier operation behind a module route adds its gate only when a route of its module serves its path with `GET` and declares `delegatedCallers` (R7); the script then writes that route's key into `permissions.delegated.moduleRoutes` (sorted by module, then key). One without such a route is listed as "not reachable by delegation" (needs "a delegatedCallers GET route").<br>`userCollections` and `directActions` stay as p8/05 C10 writes them. `--check` fails when the manifest is stale. The Protocol job runs it beside p8/04's surface check. The manifest's `description` and `docs/agents/configuration.md` name the read-only grants. kn-core's `config_types_opened_by_kn_mcps_grants` gains the readable-type list. | yes (consent) | Scope 1: a grant generated from data, so a newly tagged collection needs no hand edit in kn-mcp (rule 1). The generated manifest is a security path (R19), so every widening is reviewed. Answers N3 |
| R3 | **`delegationReadable` in the permission catalog, and `readOnlySystem` in the manifest** (kn-protocol `manifest.v2`, permission catalog schema; amends p5/01 C2). This is a new boolean catalog attribute, default `false`. The seed sets it `true` for `MANAGE_USERS`, `MANAGE_CONNECTED_APPS`, `MANAGE_SANDBOXES` and `MANAGE_EGRESS`. It stays `false` for `MODIFY_ALL_DATA`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_TENANTS`, `BULK_RECORD_JOBS`, `DELETE_DOCUMENTS`, every `platformOnly` permission and `MANAGE_MODULES`.<br>`permissions.delegated.readOnlySystem` lists 0–16 permission names, each `delegationReadable: true` and not also in `delegated.system`. Otherwise the plan refuses it `PERMISSION_NOT_GRANTABLE` with `meta.reason: "delegated-read"`.<br>**Consent** lists it as `{kind: "readOnlySystem", permissions, setupGrade}` with the disclosure "This module may read what these permissions show, for each signed-in caller who holds them. It can never use them to change anything." The consenting admin must hold each one (K8, §5 Q4). Adding one widens the consent.<br>It is stored as grant rows of the install's `delegation` profile with `read_only = true` (a new column on `profile_system_permission`), written only by `MODULE_HOST`. Each decision filters them by `delegation_readable` from the catalog, as `DELEGATED_PERMISSIONS` filters `delegation_grantable` today. So a catalog change that turns the flag off withholds the grant at the next decision. Grant rows recompile the bundle as any profile change does (p5/01 C11). | yes (consent, modules) | p5/01 Q3 made these permissions non-delegable because their writes mint credentials. A read mints nothing. Grant rows, rather than a profile attribute, reuse the existing filter and cache invalidation. Answers N4 |
| R4 | **The read-only set in the two-sided decision** (core-authz; amends p5/01 C11). The delegation side's grant set gains `read_only_system`, kept apart from `system`. A permission check carries an intent:<br>• `Read`, when the request's method is `GET` or `HEAD`, or it is a `POST` whose route is in core-authz's constant `COMPUTE_ONLY` (`planTenantModule`, the config plan, export and check routes that p8/04 R3 names, and nothing else);<br>• `Write` otherwise. Every `writePermission`, action, setting and hook check is `Write`.<br>On the delegation side, a `Read` check passes on `system` or `read_only_system`, and a `Write` check consults `system` only.<br>The intent comes from the method and a list in code, never from a tag, so a mistagged `POST` cannot widen a read. The `Caller` is still built once at admission (p5/01 C11's choke point). A source scan test fails the build if any reader of held grants merges the two sets. The one sanctioned union is R9's plan-creation gate, which the test names.<br>`GET /api/me/permissions` serves the meet as today, plus `readOnlySystemPermissions` for a delegated caller. | yes (`/api/me/permissions`) | One choke point (K1). Answers B6's intent point |
| R5 | **The via-keyed principal read, and delegated reads in kn-identity and kn-notify** (amends p5/01 C12; core-authz `internal.rs`; kn-identity `routes.rs`; kn-notify `api.rs`; kn-identity's edge rows).<br>(a) Core gains `GET /internal/principals/{tenantId}/{userId}?via=<principal id>`. With `via` it answers the two-sided principal: the user's side, the install's grant set, `read_only_system` apart, and `platform_admin: false`. A `via` that is not an active install's principal in that tenant is `404`.<br>(b) kn-identity and kn-notify call it with `via` = the token's `act.sub` on every delegated request, and decide the request on that answer with R4's intent rule. A source scan test in each fails the build if a delegated request reaches a decision through the read without `via`.<br>(c) kn-identity admits `amr: delegated` on exactly its `GET` `OidcAssertion` routes that are read-tier: `getUserDeliveryWork`, `listConnectedAppGrants`, `getConnectedAppGrant`. The list is a constant in `routes.rs`, which the route-table test checks against the tags. Every other route keeps `amr: oidc` only. The admin's ability to act on `tenantId` other than the URL's is never admitted to a delegated request (`403`).<br>(d) The edge row `identity.connected-app-grant` splits in two. `GET` has no `session-only` tag, and `DELETE` keeps it. `identity.connected-app-grants` (`GET` only) drops the tag.<br>(e) kn-notify admits a delegated request only on its read-tier routes, decided through (a). Every other kn-notify route refuses it `403`, and the plan-tier ones refuse it with R8's code. | yes | Rules 2 and 3 of §0. A delegated read in another service is decided on the same two-sided grant set as in core. Answers B3 and N7 |
| R6 | **System collections in kn-mcp's read tools** (amends p5/14 C11, C12, C15). `list_records`, `get_record`, `describe_collection` and the resource `kn://collections/{name}` take, in their `collection` enum, every system collection that the caller may read (its `readPermission` on the meet, read-only set included) and that the grant reads (R2). The write tools' enums stay user collections only. `list_collections` with `includeSystem` marks each system collection `agentRead: true` or `false`. `max-collections` bounds the sum. | yes | Scope 1. p5/14's enums held user collections only because the grant reached no other |
| R7 | **kn-observability's reads use p8/05 C9's `delegatedCallers`** (Craig's design call, 2026-12-08, §10 D4). kn-observability's eight `GET` routes declare `delegatedCallers: true` (kn-observability 1.3.0), and `KN_OBSERVABILITY__READ` becomes `delegationGrantable`. kn-mcp's `permissions.delegated.moduleRoutes` gains `kn-observability` with those route keys, and `delegated.system` gains `KN_OBSERVABILITY__READ` (Q5), both generated by R2 from the module-route reads that `agent-tools.json` lists in a toolset. A delegated token reaches only the `GET` of a route the install's stored `moduleRoutes` names, at the edge and in core. **No token is forwarded:** core calls kn-observability as for any caller, signs the acting install into the assertion's `caller.via`, and decides `KN_OBSERVABILITY__READ` two-sided (the caller's side and the delegation side, through R5(a)). kn-observability decides nothing per user, so it needs no change. `request-spans` and `request-span` gain OpenAPI operations in `modules/kn-observability.yaml`, so p8/04's lint tags them and `agent-tools.json` lists them (rule 9). The first draft's `agentRead` is dropped. | yes (consent, modules) | One opt-in for delegated module routes, consented per install. Answers B2 and N5 |

### B. Plans (`mcp.operation-plans`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R8 | **A delegated token never performs a plan-tier operation.** Core, kn-identity and kn-notify refuse a delegated request whose route has `agentTier: plan` with `403 OPERATION_NEEDS_APPROVAL`, before the handler. `meta` holds `{operation: <operationId>}`, and the detail says to create an operation plan. The generic records routes are decided per collection: a delegated create, update or delete of a system collection tagged `agent.write: plan` gets the same refusal with `meta.collection`.<br>**One exception:** the config routes (`expose: config`, p8/04 R5) keep p5/15's rules unchanged (K4). A config apply of types the agent may write still applies with its digest, under C10 when destructive. A config step on a security type whose `writePermission` the meet lacks is already `unwritable` with reason `permission` (p5/15 C8). Its apply goes through R11. | yes | D-A: an agent drafts and a person applies. A refusal that names the operation lets the agent turn it into a plan without guessing. Answers N8 |
| R9 | **`POST /api/operation-plans` stores a plan and changes nothing else** (kn-protocol `openapi/core/operation-plans.yaml`, `schemas/agent/operation-plan.v1.schema.json`; tags `tool` `write`, `gate` none: any caller may draft). The attributes:<br>• `operation`: an `operationId` that `agent-tools.json` lists with `tier: plan`, or a records operation on a collection whose `agent.write` is `plan`. Anything else is `422 OPERATION_NOT_PLANNABLE`, a `never` operation included.<br>• `parameters`: the operation's path and query parameters, by name, each checked against its schema in `agent-tools.json`. `slug` is the URL's tenant and is refused as a parameter. A parameter or body attribute named `tenantId` must equal the URL's tenant, else `422 CROSS_TENANT_PLAN` with its pointer.<br>• `body`: the request document, at most `operations.plans.max-body-bytes` (setting, 1024–262144, default 65536), checked against the operation's request schema in `agent-tools.json`. A bad body is `400` with `source.pointer` under `/data/attributes/body`.<br>• `basis`: required for the two operations with a plan of their own (R11), otherwise absent.<br>• `note`: the agent's explanation, 0–2000 characters, shown to the person as the agent's words.<br>**Who may create one:** a caller whose meet holds the operation's `gate` (p8/05 C4). For this check only, `system` and `read_only_system` count together. This is R4's one sanctioned union: drafting is not performing, and the person's own authority decides the request at R15.<br>**The request digest** is computed at creation: SHA-256 over the JSON Canonicalization Scheme (RFC 8785) form of `{tenantId, operation, method, pathTemplate, parameters, body}`. For an operation with a basis, `body` is taken with its digest member removed. The digest is stored with the row.<br>The answer is `201` with the plan: `state: pending`, `expiresAt`, `requestDigest`, `requestedBy` the caller, `via` the install's principal, and `approveCommand` (`kelta approve <id>`).<br>A caller has at most `operations.plans.max-pending` (1–1000, default 50) plans pending, else `429 TOO_MANY_PENDING_PLANS`. A plan expires after `operations.plans.ttl-seconds` (300–86400, default 3600). These settings are tenant scope with platform defaults (rule 1). | yes | Scope 3: one plan shape for every operation without one, built from the contract, so a new plan-tier operation needs no code here. Answers B1's schema and gate points and N2 |
| R10 | **`operation-plans` is a table with its own routes, not a system collection** (kn-core `core-plans`; migration). RLS by tenant; its writer is closed (R9, the withdraw below, R12 and R14's expiry task). Routes:<br>• `GET /api/operation-plans` and `GET /api/operation-plans/{id}` (`tool` `read`): a delegated caller sees only plans where `requestedBy` is its user. A session caller sees its own plans, and with `VIEW_SETUP` every plan of the tenant.<br>• `PATCH /api/operation-plans/{id}` `{state: "withdrawn"}` (`tool` `write`): the requester withdraws a `pending` plan, by any `amr`, delegated included.<br>State moves only forward: `pending` → `reserved` → `applied`, `failed` or `unknown`; or `pending` → `withdrawn` or `expired`. No route writes `reserved`, `applied`, `failed` or `unknown`: only R12 does. Rows hold no secret: no plan-tier operation carries one (R16). | yes | A plan reads back through a generated tool. A table, like `config_plan_approval` (p2/31 R50), needs no collection tag, so no new `never` reason. Answers N6 and N9 |
| R11 | **An existing plan is the basis, never a copy.**<br>• `applyConfig` (`POST /api/admin/config/applies`): basis kind `config`, digest member `planDigest`. The agent made the plan with `plan_config` (a read).<br>• `applyTenantModulePlan`: basis kind `tenant-module`, digest member `planDigest`. The agent made the plan with `planTenantModule` (a read).<br>The body is the apply's own request. At approval the CLI recomputes the plan as the person (R13), refuses a changed digest (`PLAN_CHANGED`, as p5/15 C14), and sends the apply with the agent's digest. The apply recomputes under its own locks (K4, K5).<br>**A sandbox refresh has no basis.** `planSandboxRefresh` needs the signed-in owner (K5), and this slice does not change that. The plan holds `refreshSandbox`'s parameters and its body without the digest: `draft_refresh_sandbox` offers no `planDigest`, and core checks the rest of the body. At approval the CLI calls `planSandboxRefresh` as the person, prints the plan, and sends `refreshSandbox` with that digest. R9 removes the digest member before hashing, so the request still matches the plan.<br>For a config basis, `allowDestructive` is in the body, so the person sees it. A person's session apply needs no R50 approval (p2/31 R32). | yes | Scope 3: reuse the digests where an agent may plan. Answers B4 |
| R12 | **The owning service consumes the plan, in its own transaction or under a reservation.** A request that carries `Kn-Operation-Plan: <id>`, on a route with `agentTier: plan` or a records write of an `agent.write: plan` collection, is accepted only when all of these hold:<br>• the plan is of this tenant and `pending`, and not expired;<br>• the caller's `amr` is `oidc` (so a PAT or delegated token is refused, K2, K3);<br>• the caller is the plan's `requestedBy` (§5 Q2);<br>• the matched route's `operationId` is the plan's `operation`;<br>• the request digest of the received request (R9's rule, computed by the service on the request as parsed) equals the plan's `requestDigest`.<br>Otherwise the answer is `409 PLAN_MISMATCH` with `meta.reason` (`state`, `actor`, `operation`, `digest`, `session`), and nothing runs.<br>**In core** the consumption (`pending` → `applied`) is in the operation's transaction, so a rollback leaves the plan `pending`.<br>**In kn-identity and kn-notify** the service first calls core's `POST /internal/operation-plans/{id}/reservations` (the internal token) with `{tenantId, actor, operation, requestDigest}`. Core checks the rules above and moves the plan to `reserved` (`409` on a race, so one request wins). After its own commit or rollback, the service calls `…/outcomes` with `{status, errorCodes}` (at most 20 codes). A `reserved` plan with no outcome after `operations.plans.reservation-seconds` (30–600, default 120) becomes `unknown`.<br>A request without the header is an ordinary request from the person. It consumes nothing, and R8 still refuses it to a delegated token. | yes | p8/05 D2: the platform binds the person's request to the plan and consumes it once, where the effect happens. The services record the outcome, not the client. Answers B1's gate point and N1 |
| R13 | **`kelta approve <plan-id>`** (kn-cli `src/commands/approve.ts`; extends p5/15 C14, whose `--digest -f` form stays). With a plan id, the CLI:<br>1. needs a session profile, and refuses a PAT profile with exit 1 before any request;<br>2. needs an interactive terminal on stdin and stdout. Otherwise it is `CONFIRMATION_REQUIRED` (exit 2) before any request. There is no `--yes` for this form;<br>3. reads the plan;<br>4. builds the request from its own bundled copy of `agent-tools.json`: server, method and path template by `operation`, parameters substituted and percent-encoded, the profile's own origin and slug. It never uses a URL, path or method from the row. An operation it does not know, or one that is not plan-tier, is `PLAN_UNKNOWN_OPERATION` (exit 5): a newer server needs a newer CLI. It computes the request digest itself and refuses a plan whose digest differs (`PLAN_CHANGED`, exit 5);<br>5. prints the operation's summary, the target tenant, the method and path, and the body. It also prints the display values of the records the request names: each `x-kn-ref` id in the request schema, read as the person. It prints the `note` under a heading that says it is the agent's text;<br>6. for a basis, recomputes the plan as the person and prints it as `kelta config apply` does (p5/20 C16); for a sandbox refresh, plans it as the person (R11);<br>7. asks the person to type the plan's first eight characters. Anything else ends with exit 1 and nothing sent;<br>8. sends the request with the person's session and `Kn-Operation-Plan: <id>`, and prints the status and any error to the terminal.<br>`kelta approve <id> --reject` withdraws it. `kelta approve --list` lists the person's pending plans. | yes | The person performs the change with their own authority. A row cannot steer their session anywhere else. The typed confirmation and the terminal rule stop a script from approving. Answers B7's CLI points |
| R14 | **Expiry and audit.** Creating, withdrawing, expiring, reserving, applying and failing a plan, and an `unknown` outcome, are audit events `operation-plan.created`, `.withdrawn`, `.expired`, `.reserved`, `.applied`, `.failed` and `.unknown`. Each carries `actor`, `actor.via` (p5/01 C18), `operation`, `requestDigest`, the basis digest, and never the body. They go through the transactional outbox (rule 8). `operation-plan.applied` names the plan, the operation and the person; the audit event of the operation itself does not name the plan (D10). A header that did not match is not recorded, because the request was refused. Expiry is a job-queue task per tenant, under that tenant's `TenantTx` (rule 4). | yes (audit) | An admin can see what agents drafted and which request carried out each plan. Answers N1 |
| R15 | **The person's request is an ordinary request.** The services decide it as for any request on that session. The person's own permissions apply, `pat-no-credential-issuance` applies (an OIDC session passes it, K3), and session-only rules apply. R50 is not needed for a session. Audit records `actor` the person. The edge forwards `Kn-Operation-Plan` as an end-to-end header. It grants nothing: R12 only adds checks. | yes (audit) | Scope 4: the credential-issuing routes keep their refusal word for word, because the plan path adds no new caller kind |
| R16 | **Secrets stay human-only, checked on the contract** (extends p8/04 R11's lint). An operation tagged `plan` must not have a request or success response schema with a `writeOnly` member, an `x-kn-secret` member, or a member the contract describes as a token, link or secret. The lint reads a closed list of names in `schemas/agent/secret-members.json`: `url` on `claim-links`, `token`, `secret`, `password`, and the presigned `href`. A `plan` operation whose request schema names a record id without `x-kn-ref` also fails, so R13 can show the person what it targets. **Retags** (amends p8/04's table): `mintClaimLink` becomes `never` `secret`, because its answer is a bearer link. An agent asks for an invitation instead. A `never` operation is refused by R9 as not plannable. | no | D-A: secrets, tokens and passwords stay human-only, checked on the contract and not trusted to a reviewer. Answers B7's claim-link point |

### C. kn-mcp, the SDK and the review rule

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| R17 | **The catalog** (amends p8/05 C4, C8).<br>• p8/05 C4's gate check also passes on `readOnlySystemPermissions[<p>]` for an operation whose method R4 calls a read. So the reads in scope are listed for a caller who holds them.<br>• p8/05 C8 changes: a `plan`-tier operation in `agent-tools.json` gets one generated tool, `draft_<snake operationId>`. Its input schema is the operation's, built as p8/05 C5 builds it, plus `note`. Its call is `POST /api/operation-plans`, never the operation. It is listed when the meet holds the operation's gate under R9's union.<br>• Its annotations are `readOnlyHint: false`, `destructiveHint: false` and `idempotentHint: false`. Its description starts "Drafts a change for your person to approve; it changes nothing until they run kelta approve".<br>• Its result is the created plan plus `approval: {command}`.<br>• The test `plan_tier_is_never_generated` becomes `plan_tier_generates_only_a_draft_tool`, which fails if a plan-tier tool's call path is anything but `POST /api/operation-plans`.<br>• The plan routes themselves (R10) are generated tools (`list_operation_plans`, `get_operation_plan`, `withdraw_operation_plan`).<br>• A call refused with R8's `OPERATION_NEEDS_APPROVAL` names in its tool error the draft tool to use.<br>• The budget test `admin_catalog_fits_the_budget` (p8/05 C7) is rerun. The draft tools join a new toolset, `admin`, which the install can drop (`operation-toolsets`). | yes | p8/05 D2's condition holds: the platform is the gate (R12), so kn-mcp may list draft tools. Answers B1's A1 and A3 points |
| R18 | **Where kn-mcp sends the token** (kn-sdk-rust `kn-module` `PlatformClient`; amends p5/14 design call 8 and p8/05 C9; the issuer's address: Craig, 2026-12-31, §10 D14).<br>• **One destination.** For every operation the client connects only to `KN_MODULE_API_BASE`'s origin, the edge. No redirect is followed (p4/10 C24). It never connects to the public issuer URL.<br>• **An operation of server `/{tenantSlug}`** is `{api base}/{slug}/api/…`, through `PlatformClient::request`.<br>• **An operation of server `{issuer}`** goes through `PlatformClient::issuer_request`, in the form in which the edge serves the issuer base (p1/10, Matching 1). All-in-one, the base has a path: `{api base}/auth/{slug}/…`, with the API base's own `Host`. Split, the base is an origin of its own (an empty path): `{api base}/{slug}/…`, with the issuer base's host and port as `Host`. The client speaks HTTP/1.1, so the edge reads one `Host`.<br>• **Where the issuer base comes from.** Only the bootstrap value `KELTA_AUTH_ISSUER_URI`, which the edge, core and kn-identity read too, checked by the same rules (p1/09a). The split `kn-mcp` requires it (exit `78` without it); `kn` has it. It is never taken from a request, a token, a setting or an answer, and no caller of the client can name a host. A module that configures none gets a refusal before any request.<br>• **The path** is the part after the slug. It is refused before any request unless it is absolute, has no empty, `.` or `..` segment and no encoded separator, and does not begin with `/modules/`. kn-mcp passes only paths built from `agent-tools.json`'s `server` and `path` (p8/05 C5).<br>• If a TLS front in front of the edge ties `Host` to its certificate, it refuses the split form and the tool answers an error: point `KN_MODULE_API_BASE` at the edge's internal address. | no | kn-identity's reads live on the issuer base. Where a delegated token may go is an SDK security rule. Answers B1's A4 point |
| R18a | **A connected app is named by its wire id** on kn-identity's routes (part of p10/09 R40; Craig, 2026-12-31). `filter[connectedApp]` and the mint body's `connectedApp` take the `coa_…` id core serves, and a secret, a grant and a consent serve it in their `connectedApp` linkage. A bare UUID or another type's id names no app: `404 NOT_FOUND` in the filter, `400` at `/data/relationships/connectedApp` in the body. The secrets', grants' and consents' own ids, and the grant's `user`, stay UUIDs until p10/09 converts them. | yes | An agent and the shell hold the id core gave them. Both sent it unchanged and kn-identity refused it |
| R19 | **The files that now decide what an agent may do are security paths** (`.github/security-paths.yaml`, in the build PR that adds each): `kn-protocol/modules/kn-mcp/` (the generated grant and its consent), `kn-protocol/schemas/agent/` (the security areas, the secret members), `kn-protocol/generated/agent-*.json`, `kn-protocol/scripts/agent-grant.mjs`, `kn-protocol/scripts/agent-surface.mjs`, kn-core's `core-plans`, and `kn-cli/src/commands/approve.ts`. The tags in `openapi/**` and `agent.read` in `kn-core/metadata/system/collections/` are not listed: R4 takes the read intent from code, and a tag or collection change that widens the grant changes the generated manifest, which is listed. | no | A widening of what an agent may do cannot merge without Craig. Answers B6 |
| R20 | **Docs and instructions.** A new agent doc topic, `administration` (`kn://docs/administration`), explains these points:<br>• the read-only grants;<br>• that a draft changes nothing;<br>• that the agent shows the person the plan and the command, then reads the plan's state;<br>• that no secret comes back to it.<br>It also says plainly that a plan protects nothing when the agent runs on the person's machine with the person's own CLI profile, because the agent is then the person (§5 Q3). The packaged `instructions.md` adds two sentences. | yes | p5/14 C15: docs are package data. Answers B7's residual-risk point |
| R21 | **Version.** kn-mcp's next minor version after p8/05's 1.5.0 and p8/07's, whichever lands last. The manifest and `Cargo.toml` move together, and the route table is unchanged (it only grows). An install upgrades by its admin's plan and apply, and `consent.widened` lists the new `objects`, `system`, `readOnlySystem` and `moduleRoutes` entries (K8). | yes (consent) | p4/03 C25: nothing upgrades on its own |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A core service that performs the approved operation for the person | It would carry the person's credential from core to kn-identity and kn-notify, and make core a proxy for every plan-tier route. R12 gets the binding p8/05 D2 asks for without that, because the owning service consumes the plan where the effect happens. | p8/05 D2; p5/15 C14 already sends from the CLI |
| Approval in the shell | A later slice. The routes (R10, R12) are what a shell page would call, and a browser page would also close §5 Q3 | — |
| Claim links drafted by an agent | Its answer is a bearer link (R16). An invitation does the job and mails the link to the user | `identity/admin.yaml` `mintClaimLink` |
| Sandbox refresh plans computed by an agent | `planSandboxRefresh` needs the signed-in owner (K5). The CLI plans it as the person at approval (R11) | core-authz `sandboxes.rs` `refresh_plan` |
| The first draft's `agentRead` module-route flag and its client-reported outcome | Replaced by p8/05 C9's consented `delegatedCallers` (R7) and the service-reported outcome (R12) | §9 B2, N1 |
| Platform-tier admin (tenants, tiers, platform credentials and admins, signing keys, platform audit) | `never` `platform` (p8/04 Q1, decided) | p8/04 §5 |

## 5. Open questions

Craig answered all five on 2026-12-01: "Accept all (Recommended)".

- **Q1. Credential tests: `write` or `plan`?** p8/04's table tags `POST credential-tests` as `write`.
  That route needs `MANAGE_CREDENTIALS`, which is not delegable. It also spends the stored secret
  against an outside host, and `credentials` is one of p8/04 R11's security areas, whose lint
  refuses `write`. **Decided (Craig, 2026-12-01): as recommended.** *Recommendation:* `plan`. p8/04's tag changes with this answer.
- **Q2. Who may carry out an operation plan?** **Decided (Craig, 2026-12-01): as recommended.** *Recommendation:* only the person whose agent drafted
  it (R12). This matches p5/15 C10's binding. The alternative is any person whose own authority
  passes the request, which gives a four-eyes flow but lets one user's agent queue work for another
  user. If wanted, it is a setting later (`operations.plans.approver`).
- **Q3. An agent that runs with the person's own CLI profile.** The usual setup, `kelta mcp serve`
  (p5/22), runs the agent's MCP client on the person's machine. An agent with a shell there can
  drive the person's session directly, for example with `kelta api`, so no plan design stops it.
  The typed confirmation and the terminal rule (R13) stop only casual scripting. **Decided (Craig, 2026-12-01): as recommended.** *Recommendation:*
  accept this for now and say it plainly (R20). The plan protects every agent confined to MCP's
  delegated token, which includes every remote client from p8/07. A strong gate would need either
  a fresh interactive sign-in for each approval (an `auth_time` bound, which needs kn-identity's
  `max_age` support and a browser round trip), or the shell's approval page. Both are product
  choices for a later slice.
- **Q4. The consent bound on read-only grants.** The consenting admin must hold every read-only
  grant (K8). A custom admin profile without `MANAGE_SANDBOXES` could then no longer upgrade
  kn-mcp. **Decided (Craig, 2026-12-01): as recommended.** *Recommendation:* keep the bound. System Administrator holds all four. Optional consent
  per grant would be a new generic consent feature.
- **Q5. Delegating kn-notify's email-log permission.** R2 puts kn-notify's `VIEW_EMAIL_LOG` in
  kn-mcp's `delegated.system`, because kn-notify's routes are `/api/notify/**`, not module routes,
  so p8/05 C9's consent does not cover them. **Decided (Craig, 2026-12-01): as recommended.** *Recommendation:* allow a manifest to delegate a
  `delegationGrantable` permission of another module. That module's catalog row decides, so it
  stays data. If p4/02 refuses foreign names today, the build amends that check in its PR.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| K1–K9 | The p5/01, p5/14, p5/15, p2/01, p6/03 and p8/05 suites stay green (p8/05's `plan_tier_is_never_generated` becomes R17's test) | existing |
| R1 | `kn_core::routes::tests::agent_tier_matches_the_contract`; `kn_identity::routes::tests::agent_tier_matches_the_contract`; `kn_notify::routes::tests::agent_tier_matches_the_contract` | kn-core, kn-identity, kn-notify unit |
| R2 | `agent-grant › writes objects, system, readOnlySystem and moduleRoutes from the surface`; `› a module route without delegatedCallers, or not a GET, is unreachable (p8/06 R7)`; `› an any-of list with a delegable member adds nothing new`; `› an unreachable collection is reported, not granted` (bulk-jobs); `--check` on a stale manifest fails | `kn-protocol/scripts/agent-grant.test.mjs`; CI Protocol job |
| R3 | `core_modules::plan::tests::read_only_system_needs_delegation_readable`, `::read_only_system_is_consented_and_widens`; `kn_core::authz_it::read_only::{read_only_grants_are_consented_and_stored, a_read_only_grant_passes_reads_only, read_only_grant_drops_when_delegation_readable_turns_false}` (the consent bound `CONSENT_EXCEEDS_CALLER` is `read_only_system_is_consented_and_widens`: every seeded admin holds the four names) | kn-core |
| R4 | `core_authz::delegated::tests::{read_only_passes_a_get, read_only_never_passes_a_write_check, read_only_never_passes_a_post_outside_the_compute_only_list, read_permission_of_a_record_list_is_read}`; `core_authz::delegated::tests::no_reader_merges_the_sets` (source scan; R9's gate is its one allowed union) | kn-core unit |
| R4 | `mcp-admin.spec.ts › as tenant A's admin › list_records of connected-apps, sandboxes and egress-hosts returns rows`; `› update_record of profiles is refused, and a delegated write is OPERATION_NEEDS_APPROVAL` (R6's enum refuses it before any request; R8's refusal is core's) | acceptance |
| R5 | `kn_core::authz_it::read_only::principal_with_via_is_two_sided`, `::an_unknown_via_is_404`; `kn_identity::routes::tests::only_listed_reads_admit_delegated`; `kn_identity::scans::delegated_reads_use_via`; `kn_notify::scans::delegated_reads_use_via`; `kn_edge_core::registry::tests::connected_app_grant_get_and_delete_are_split` | kn-core, kn-identity, kn-notify, kn-edge |
| R5 | `mcp-admin.spec.ts › lists a connected app's grants and reads delivery work`; `› a delegated read without the install's read-only grant is 403`; `› a delegated DELETE connected-app-grants/{id} is refused at the edge and in kn-identity`; `› a delegated POST user-invitations is refused`; `› a delegated read with another tenantId is 403` | acceptance |
| R6 | `kn_mcp::catalog::tests::{system_collections_in_read_enums_only, list_collections_marks_agent_read}` | kn-mcp unit |
| R7 | `mcp-admin.spec.ts › reads the request log and a request's spans through kn-observability`; `› an install without the moduleRoutes consent is 403 on kn-observability`; `kn_mcp::operations::tests::p8_06_reads_are_admin_tools`; p8/05 C9's tests (the mechanism is one for both) | acceptance; kn-mcp; kn-core, kn-edge |
| R8 | `kn_core::authz_it::delegated::{a_plan_tier_route_is_operation_needs_approval, a_plan_collection_write_is_operation_needs_approval, config_routes_keep_p5_15}` (the unwritable security step is p5/15's `authz_it::config_items::item_not_writable_meta_has_reasons`); `kn_notify::api::tests::a_delegated_post_email_messages_is_operation_needs_approval`; `mcp-admin.spec.ts › a direct reindex is refused with the draft tool named` | kn-core, kn-notify; acceptance |
| R9 | `kn_core::plans_it::{create_stores_and_changes_nothing, not_plannable_operation_is_422, never_operation_is_not_plannable, a_body_against_the_schema, cross_tenant_plan_is_422, too_many_pending_is_429, gate_counts_read_only_for_drafting, digest_is_canonical}`; `mcp-admin.spec.ts › an invitation draft changes nothing until carried out` | kn-core; acceptance |
| R10 | `kn_core::plans_it::{a_delegated_caller_reads_only_its_plans, view_setup_session_reads_all, withdraw_only_pending, states_move_forward_only}` | kn-core |
| R11 | `kn_core::plans_it::basis_required_for_config_and_module_applies`; `kn_core::operation_plans::tests::a_refresh_is_drafted_without_a_digest`; `kn_mcp::operations::tests::a_refresh_is_drafted_without_a_digest`; `cli-approve.spec.ts › a module plan whose digest moved is PLAN_CHANGED`; `› a config plan of profiles applies as the person`; `› a sandbox refresh is planned as the person and carried out`; `kn_core::authz_it::sandboxes::a_delegated_refresh_plan_stays_refused` | kn-core; acceptance |
| R12 | `kn_core::plans_it::{a_success_is_applied_with_its_outcome, a_failure_is_failed_never_pending, mismatch_reasons}`; `kn_core::plans_it::reservation::{one_wins_a_race, unknown_after_reservation_seconds}`; `cli-approve.spec.ts › a PAT with the plan header is PLAN_MISMATCH session`; `› another user's session is PLAN_MISMATCH actor`; `› an edited body is PLAN_MISMATCH digest`; `› a second request with the header is PLAN_MISMATCH state`; `› kn-identity reports the outcome of an approved invitation` | kn-core; acceptance |
| R13 | `kn-cli approve.test.ts › builds the request from the bundled contract, never the row`; `› refuses a digest it computes differently`; `› an unknown operation is PLAN_UNKNOWN_OPERATION`; `› no terminal is CONFIRMATION_REQUIRED`; `› --yes is refused for a plan id`; `› a wrong confirmation sends nothing`; `› prints the note as the agent's text and the target tenant`; `› --reject and --list` | kn-cli unit |
| R14 | `kn_core::audit_writer::it::operation_plan_events_carry_via_and_no_body`; `cli-approve.spec.ts › the carried-out invitation is audited with the person as actor and the plan id`; `› a forged plan header is refused and not recorded`; `kn_core::plans_it::expiry_runs_per_tenant` | kn-core; acceptance |
| R15 | `cli-approve.spec.ts › a person without MANAGE_USERS carries out an invitation draft and gets 403` | acceptance |
| R16 | `jsonapi-lint › agent › a plan operation with a secret member fails`; `› a plan operation without x-kn-ref on a record id fails`; `› mintClaimLink is never secret`; `kn_core::plans_it::a_claim_link_draft_is_not_plannable` | kn-protocol; kn-core |
| R17 | `kn_mcp::operations::tests::{plan_tier_generates_only_a_draft_tool, draft_tool_annotations, gate_passes_on_read_only_for_reads, needs_approval_names_the_draft_tool}`; p8/05's `admin_catalog_fits_the_budget`; `mcp-admin.spec.ts › get_operation_plan shows applied after kelta approve` | kn-mcp; acceptance |
| R18 | `kn_module::client::tests::{token_only_to_the_api_base_origin, no_dot_segments, issuer_paths_use_the_issuer_path, issuer_host_on_its_own_origin, no_issuer_base_is_refused, unlisted_module_path_refused}`, `kn_module::config::tests::issuer_base_is_a_path_or_a_host`; `kn_mcp::config::tests::the_issuer_base_is_required_in_split`; `kn_edge_core::pipeline::tests::issuer_reads_at_the_edges_own_address` (both topologies); black-box: "lists a connected app's grants and reads delivery work" | kn-sdk-rust, kn-mcp, kn-edge, acceptance |
| R18a | `kn_identity::connected_apps::routes::tests::mint_body_needs_the_app_relationship`, kn-identity's `it::connected_apps` and `it::consent`; the auth suite's connected-app and consent cases | kn-identity, acceptance |
| R19 | `scripts/codeowners.py --check` (the generated CODEOWNERS holds the new paths); review | CI; PR |
| R20 | `kn_mcp::resources::tests::administration_doc_is_listed`; review | kn-mcp; PR |
| R21 | `kn_mcp::tests::version_files`, `route_table_only_grows`; `mcp-admin.spec.ts › the upgrade's consent lists the read-only grants and kn-observability's routes` | kn-mcp; acceptance |

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/openapi/core/operation-plans.yaml`; `schemas/agent/operation-plan.v1.schema.json`; `schemas/agent/secret-members.json`; `scripts/agent-grant.mjs` and its test; the internal routes `GET /internal/principals/{tenantId}/{userId}?via=` and `POST /internal/operation-plans/{id}/reservations`, `…/outcomes` (kn-protocol `openapi/internal/`); the settings `operations.plans.ttl-seconds`, `.max-pending`, `.max-body-bytes`, `.reservation-seconds`; the errors `OPERATION_NEEDS_APPROVAL`, `OPERATION_NOT_PLANNABLE`, `CROSS_TENANT_PLAN`, `TOO_MANY_PENDING_PLANS`, `PLAN_MISMATCH` (`errors.yaml`); the header `Kn-Operation-Plan` |
| Changed | `modules/kn-mcp/kn-module.json` (generated grant, version); `schemas/modules/manifest.v2` (`readOnlySystem`); the permission catalog schema and `kn-core/metadata/system/records/permissions.json` (`delegationReadable`); `modules/kn-observability/package/module-routes.json` (`delegatedCallers` on eight routes; version) and `openapi/modules/kn-observability.yaml` (the two span operations); `modules/kn-identity/package/routes.json` (the split row, `session-only`); `openapi/core/me.yaml` (`readOnlySystemPermissions`); `openapi/identity/admin.yaml` (`mintClaimLink` `never` `secret`) and `connected-apps.yaml` (descriptions of R5); `openapi/core/credentials.yaml` (§5 Q1); `schemas/agent/security-areas.json` and the lint (R16); p8/05's `agent-tools.json` generator (draft tools, R17); `cli/` error codes (`PLAN_UNKNOWN_OPERATION`); the route tables of core, kn-identity and kn-notify (`agentTier`) |

The kn-mcp, kn-observability and kn-identity package digests move
(`node kn-protocol/scripts/module-packages.mjs`). `kn-core/scripts/precheck.sh` catches a stale pin.

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the catalog (R17), the generated grant (R2), the draft rule.
- `kn-mcp/docs/agents/administration.md` (new) and `instructions.md`.
- `kn-core/CLAUDE.md`: the read-only set and `COMPUTE_ONLY`, the via-keyed principal read, `operation-plans`.
- `kn-identity/CLAUDE.md` and `kn-notify/CLAUDE.md`: delegated reads through the via-keyed read (R5), and plan consumption (R12).
- `kn-sdk-rust` `kn-module` docs: `PlatformClient`'s reach (R18). `kn-identity` docs: the app's wire id (R18a).
- `kn-cli/CLAUDE.md`: `kelta approve <id>`.
- `kn-protocol/README.md`: rows for `operation-plans.yaml`, the plan schema, `secret-members.json` and `agent-grant.mjs`.
- `.github/security-paths.yaml`: R19's paths.
- `specs/p8/05-mcp-operation-tools.md`: C4 and C8 as amended by R17, in the build PR.
- `specs/p8/04-agent-parity-guard.md`: the `mintClaimLink` retag (R16), and Q1's answer.
- `inventory/features.yaml`: the three new rows; `mcp.agent-parity`'s p8/06 rows.
- `specs/p8/README.md` row; this status line.

## 9. Review answers

The reviewer bot reviewed the first draft at `9e3ab107`
([comment](https://github.com/kelta-io/kn-dev/pull/909#issuecomment-7321760733)). Each finding was
checked against the code or spec it cites, at `8456197f`, before being accepted or declined.

| Finding | Checked | Answer |
|---|---|---|
| B1. The p8/05 assumptions are false; the generated file lacks schemas and permissions | True. p8/05 is on main: it uses `agent-tools.json` and `gate`, generates no plan tool (C8), and asks the platform to be the gate (D2). `platform.rs` reaches `/{slug}/api/` only. `agent-operations.json` holds parameter names and no schemas | **Accepted.** §0 no longer assumes: it builds on p8/05's text. R9, R13 and R16 read `agent-tools.json`. R9's creation check reads `gate`, and R4's scan test names it as the one union. R12 makes the platform the gate, as p8/05 D2 asks, so R17 amends p8/05 C4 and C8 to generate draft tools. R18 states the SDK's new reach as a rule with tests |
| B2. `agentRead` and p8/05's `delegatedCallers` are opposite opt-ins | True (p8/05 C9) | **Accepted.** R7 uses `delegatedCallers` with per-install `moduleRoutes` consent. `agentRead` is dropped |
| B3. kn-identity's change rests on false claims and ignores the grant set | True: the routes are `OidcAssertion`, the grant rows are `session-only` and one serves `DELETE`, and `get_principal` reads the raw profile | **Accepted.** R5 adds the via-keyed principal read, admits delegated on three listed `GET` routes, splits the edge row, and tests each refusal |
| B4. An agent cannot make a sandbox-refresh basis | True: `refresh_plan` calls `session()`, which refuses a delegation | **Accepted.** R11 drops the `sandbox-refresh` basis: the CLI plans the refresh as the person. p6/03 is not amended |
| B5. The edge's rows cannot carry a tier | True: `core.api` is `/api/**` with every method | **Accepted.** R1 drops the edge. The tier is read only where operations are routed (core, kn-identity, kn-notify), and only for R8's refusal |
| B6. Authorization comes from files outside the security-path list | True: none of the agent files is listed | **Accepted.** R4 takes the read intent from the method and a code-side `COMPUTE_ONLY` list, never from a tag. R19 lists the generated manifest, the agent schemas, the generated lists, the scripts, `core-plans` and `approve.ts` |
| B7. `--yes` and a shared CLI profile let an agent approve; a claim link reaches it | True for `--yes` and the claim link. The shared-profile risk holds for any design, because an agent with the person's session is the person | **Accepted in part.** R13 removes `--yes` for a plan id, needs a terminal and a typed confirmation. R16 makes `mintClaimLink` `never` `secret`. R20 states the residual risk. A fresh sign-in per approval is a product choice, now §5 Q3 |
| N1. The plan header and the outcome are client claims | True | **Accepted.** R12: the owning service checks the header and records the outcome. R14: audit records `operationPlanId` only for a consumed plan |
| N2. Cross-tenant targets | True: `getUserDeliveryWork` and the claim-link body take `tenantId` | **Accepted.** R9 refuses a foreign `tenantId` (`CROSS_TENANT_PLAN`), R5(c) refuses it to a delegated read, and R13 prints the target tenant |
| N3. "Needed" undefined for any-of lists | True: `bulk-jobs` reads with `BULK_RECORD_JOBS` only | **Accepted.** R2 defines the four steps and reports unreachable collections instead of failing |
| N4. A catalog change must revoke a read-only grant | True: `DELEGATED_PERMISSIONS` filters at each decision | **Accepted.** R3 stores read-only grants as flagged grant rows, filtered by `delegation_readable` the same way, so the bundle recompiles as for any grant |
| N5. kn-observability has eight routes | True: `request-spans` and `request-span` have no operation | **Accepted.** R7 covers all eight and adds the two operations (rule 9) |
| N6. Two new `never` reasons for one idea; p8/04 R8 blocks R10's tag | True | **Accepted.** R10 makes `operation-plans` a table with routes, not a collection, and the approval is the person's own request (R12). p8/06 needs no new reason. p8/05 Q4's `attestation` stays p8/05's |
| N7. kn-notify is not "tags only" | True: `caller_with` reads the raw principal and checks no `amr` | **Accepted.** R1, R5(e), R8 and R12 cover kn-notify, and the repos line lists it. Whether a delegated token reaches kn-notify today and is decided on the raw profile is a possible existing gap. The build checks this first, and fixes it in its first PR if it is real |
| N8. Wrong reason named | True: p5/15 C8's `permission` is the reason | **Accepted.** R8 names `permission` |
| N9. An admin's agent reads every user's plans | True under the first draft | **Accepted.** R10: a delegated caller reads only its own plans |

## 10. Build notes

The build follows §3 except where this section says. Each item is a design call made in the build,
and Craig decides on it at the code PR's review.

- **D1. Read-only grants are a profile attribute, not flagged grant rows (R3).** The delegation
  profile's `delegatedReadOnlySystem` holds them, like `delegatedUserCollections` (migration
  `0119`, written only by `MODULE_HOST`). A flagged `profile_system_permission` row would be read as
  a full grant by every existing reader of that table, so one missed reader would turn a read into a
  write. Each decision still filters the names by the catalog's `delegation_readable` (and not
  `platform_only`) when it reads them: the admission read (`principal::delegate`) and the bundle
  build (`loader`). So N4 holds: a catalog change withholds the grant at the next decision.
- **D2. Where the read-only set is read (R4).** `Principal.read_only_system` and
  `Principal.read_intent` are set once in `Authenticator::signed_in`. `Principal::has` passes a
  read-only name only under read intent; `Principal::has_write` and `Principal::granted` never do.
  The bundle's `ProfileInput.read_only` is read only on `Action::Read` of a system collection's
  `readPermission`; `access::Grants.read_only` does the same for `/api/me/permissions`.
  `core_authz::delegated::COMPUTE_ONLY` lists paths, not operation ids: the tenant module plans,
  the config plans and exports, formula checks, document previews and module health checks. The
  scan test `no_reader_merges_the_sets` names every file that reads the set.
- **D3. Drafting can still miss some plans (R9).** Drafting needs the operation's `gate` on the
  meet under R4's union. `MANAGE_MODULES` and `MANAGE_CREDENTIALS` are neither
  `delegationGrantable` nor `delegationReadable`, so an agent cannot draft a module or credential
  operation. A person's session can. R3's lists are kept as written. Opening them is a product
  call for a later slice.
- **D4. R7: Craig's design call (2026-12-08).** R7 was first deferred with p8/05 C9 (p8/05 §10
  N1): the two texts named each other's mechanism and differed on whether a delegated token
  leaves core. **Decided (Craig, 2026-12-08): the merged design.** It uses `delegatedCallers`, which
  admits a delegated token on the route's `GET` only. Each install consents through
  `permissions.delegated.moduleRoutes`, and the route's permission must also be in
  `delegated.system` (Q5). The token is never forwarded: core signs `caller.via` into the
  module-call assertion. R7 above is written to match, and p8/05 §10 N1 records the same call.
  The two kn-observability acceptance cases run. `PlatformClient::issuer_request` refuses
  `/modules` too (R18); kn-mcp reaches a module route only through `module_get` and `module_bytes`.
- **D5. R16's lint.** `planSecretProblems` walks a plan-tier operation's request and 2xx responses.
  It treats a member named in `schemas/agent/secret-members.json` as a secret. A record id needs
  `x-kn-ref`, a linkage (`type` and `id`) counts as a reference, and `tenantId` is exempt.
  kn-identity's delivery and unlock `userId` members gained `x-kn-ref`. `mintClaimLink` is
  `never` with reason `secret` (amends p8/04).
- **D6. Toolsets.** Every §1 read and plan operation is tagged `toolset: admin`, `applyConfigTree`
  included. The draft tools take their operation's toolset.
- **D7. Test names.** R18's tests are `kn_module::client::tests::…`: the method is
  `PlatformClient::issuer_request` in `client.rs` (`request_path` until D14). R3's and R5 (a)'s DB tests are in
  `kn_core::authz_it::read_only`.

- **D8. The generated grant (R2).** `kn-protocol/scripts/agent-grant.mjs` writes kn-mcp's
  `delegated` from the collection tags: `system` is p5/15's four grants plus `VIEW_CREDENTIALS`,
  `VIEW_EMAIL_LOG` and `SEND_EMAIL`; `readOnlySystem` is `MANAGE_USERS`, `MANAGE_CONNECTED_APPS` and
  `MANAGE_SANDBOXES`; `objects` is `read` on every system collection an agent may read whose gate
  is reachable. `bulk-jobs` and `bulk-job-results` (`BULK_RECORD_JOBS`) are reported as unreachable,
  never granted. `SEND_EMAIL` is reached as the gate of the plan-tier send. A delegated direct send
  is still refused by R8, so it only lets the agent draft. `--check` runs in kn-protocol's `check`.
- **D9. The tool budget (R17).** For a caller who holds every gate, the `admin` toolset adds 64
  operation tools (56, plus R7's eight kn-observability reads). With it on, the default `max-operation-tools` (100) cuts the list, so the default
  instructions carry the may-be-cut line. `admin_catalog_fits_the_budget` checks the 140 budget
  without `admin`, and the default bound with it. `admin` is last in `toolsets.json`, so the cut
  drops admin tools before p8/05's. `admin` stays on by default, as R17 says ("which the install
  can drop"). The other choice is to turn it off by default, so the admin reads and draft tools
  become an opt-in per install.
- **D10. Core's plan gate is one route layer (R8, R12).** Core keeps the plan tier only:
  `core_authz::agent_tier::PLAN_ROUTES`, checked against `agent-tools.json`. One layer covers every
  plan-tier route, so the 23 handlers stay unchanged. Core reserves the plan before the handler and
  records the outcome after it, by the answer's status, as kn-identity and kn-notify do. So a failed
  operation leaves the plan `failed`, never `pending`, and a plan runs at most once. This differs
  from R12's "in the operation's transaction": a crash between the handler's commit and the outcome
  leaves the plan `reserved`, and the expiry sweep turns it `unknown`. The tests are
  `plans_it::{a_success_is_applied_with_its_outcome, a_failure_is_failed_never_pending}`. R8 lets
  the four `expose: config` operations (`applyConfigTree`, `createConfigItemReset`,
  `createCollectionDefinition`, `createConfigGitPush`) through to p5/15's rules. A plan's audit
  events have no target, and the operation's own audit event does not name the plan.
- **D11. The edge forwards `Kn-Operation-Plan` (R12).** The edge strips every `kn-` request
  header, so R12 could never fire. `kn_edge_core::strip::END_TO_END` exempts `kn-operation-plan`
  alone. A `Connection` nomination still removes it, and `Kn-Assertion` and every other `kn-`
  header are still stripped (`strip::tests::the_operation_plan_header_is_forwarded_end_to_end`).
- **D12. kn-identity and kn-notify decide delegated requests themselves (N7).** Their routes are
  owned by the service, not by module routes, so the edge's module-route refusal never applies to
  them, and a delegated token reached them on the raw profile. Each now has a tier table
  (`agent_tier_matches_the_contract`). A delegated request reaches only a read-tier route, decided
  on the `?via=` meet (`scans::delegated_reads_use_via`), and a plan-tier route without a plan
  header answers `OPERATION_NEEDS_APPROVAL`. So the `SEND_EMAIL` grant (D8) lets an agent draft a
  send, never send. The plan gate is copied in each service. It could move to kn-service later.
  The admission request of a delegated read keeps `credentialKind: OIDC`, the only value
  `identity-security.v1` allows; the delegated check runs first.
- **D13. An agent cannot plan a security type (R11).** `plan_config` names only the config types
  the agent may write (p5/15 C2), so an agent makes no plan of `profiles`, for example, and has no
  digest to draft `applyConfigTree` with. The person plans and drafts it. Opening `plan_config` to
  such types is a product decision.
- **D14. The issuer's address (R5, R18, R18a; Craig, 2026-12-31).** As first built, `PlatformClient`
  sent an issuer operation to `{KN_MODULE_API_BASE}/{slug}/…`. The edge serves the shell there in
  both topologies, so `list_connected_app_grants`, `get_connected_app_grant` and
  `get_user_delivery_work` answered `502 PLATFORM_UNAVAILABLE`. R18 now says how the edge is asked for
  the issuer. The alternative, connecting to the public issuer URL, was refused: it is a second
  destination for the token, it needs a route from the cluster out and back in, and in the split
  compose stack `auth.app.localhost` is the container itself. R18a came with it: the tools could
  not name an app, because kn-identity took the stored UUID.
