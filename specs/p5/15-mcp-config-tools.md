# P5.15 — kn-mcp: configuration and package tools

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-19: "continue the plan and approve everything for
> me"; drafted 2026-11-18). The open questions are decided as recommended under that approval (§5).
> **Security slice.** Its code lands in `kn-mcp/crates/` (spec p5/14 C24) and widens kn-mcp's
> delegated consent with setup-grade permissions (C1), so the reviewer bot read this spec (§9) and
> its build PR waits for Craig's review (CLAUDE.md rule 10). The spec PR itself touches no
> security path.
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/`, kn-protocol (`modules/kn-mcp/`),
> kn-core (`core-authz` config plan), kn-cli (`kelta config approve`),
> `acceptance/platform-modules/` · **Extractor session:** the p5/15 extractor session, 2026-11-18
> · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (checkout `~/GitHub/emf`). Trust the code at that
> SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `M/` =
`kelta-mcp/src/main/java/io/kelta/mcp/` and `A/` =
`kelta-mcp/src/main/java/io/kelta/mcp/tool/admin/`. "Spec pN/NN" is an earlier slice, and its
terms are used as defined there: config type, item, item form, natural key, provenance, in-tree,
plan, step, destructive, digest, approval (spec p2/08, p2/31), items form, item entry, delete
entry (spec p5/20), caller, tool catalog, endpoint (spec p5/14), delegated token, the two sides
(spec p5/01). The README's design calls 7 and 8 bind this spec.

## 1. Scope

Inventory rows: `mcp.admin-schema-tools`, `mcp.admin-ui-tools`, `mcp.admin-flow-tools`,
`mcp.admin-package-tools`.

An agent working for a tenant admin reads and changes the tenant's configuration through kn-mcp:
it lists the config types and reads each one's schema, lists and reads items, plans a change of
any set of items (collections, fields, picklists, validation rules, views and record pages, list
views, menus, flows, and every other config type the tenant has, module types included), shows
the plan to the person, and applies exactly that plan. It exports a selection of the tree, plans
and applies a tree or a bundle, and seeds records. Every call is the caller's, through the
delegated token: an agent never reaches a type, item or field its user cannot, and the engine of
spec p2/31 decides every write, with its consent rules, destructive flags, cascades, history and
`config-applies` log. A destructive step needs a signed-in person's approval of the plan's digest
(spec p5/01 C12), which kelta gives (C11).

The tools are generated per request from `GET /api/admin/config/types` and the plan request
schema, never one hand-written tool per type (README design call 8). Their black-box cases are
`acceptance/platform-modules/tests/mcp-config.spec.ts` (`forSlice('p5/15')`). Slice 23 adds the
suite to Phase 5's gate.

Not here: flow runs, approvals, search and module actions (slice 16); dashboards and reports
(dropped rows); API-spec import (`mcp.admin-api-spec-tools`, `later`).

### Terms

| Term | Meaning |
|---|---|
| config tools | The eight tools of C3, beside spec p5/14's seven record tools. |
| setup caller | A caller whose request, on both sides, holds `VIEW_SETUP` (C2). |
| plan request | The attributes of `POST /api/admin/config/plans`: kn-protocol `config-plan.v1` `PlanRequestAttributes` (files form, items form, or a bundle). |
| apply request | The attributes of `POST /api/admin/config/applies`: `ApplyRequestAttributes` (a plan request plus `planDigest`, `allowDestructive`, `touchesAdministrators`). |

## 2. Behavior to keep

Each row is a job today's MCP admin tools do. §3 says how Kelta Next does it.

| # | Rule | Reference |
|---|---|---|
| R1 | List the collections and read one collection's full schema, fields and rules included. | `A/GetCollectionSchemaTool.java` (via `ListCollectionsTool` in the user profile); `tools-list-admin.json` |
| R2 | Create, update and delete a collection, and apply one idempotently by name. | `A/CreateCollectionTool.java`, `UpdateCollectionTool.java`, `DeleteCollectionTool.java`, `ApplyCollectionTool.java` |
| R3 | Add, update and remove a field of a collection. | `A/AddFieldTool.java`, `UpdateFieldTool.java`, `RemoveFieldTool.java`, `FieldBodyBuilder.java` |
| R4 | Create, read, list, delete and apply a global picklist; add, update and deactivate one value; apply a field's own picklist. | `A/CreatePicklistTool.java` … `ApplyPicklistTool.java`, `PicklistValueApplier.java`, `ApplyFieldPicklistTool.java` |
| R5 | Create, update, delete and list validation rules and unique constraints of a collection. | `A/CreateValidationRuleTool.java` … `ListUniqueConstraintsTool.java` |
| R6 | Apply, create, update and delete page layouts, list views, menus and pages; list list views. | `A/ApplyLayoutTool.java`, `ApplyListViewTool.java`, `ApplyMenuTool.java`, `ApplyPageTool.java`, `*ListView*Tool.java` |
| R7 | Create, update, delete and list flows. | `A/CreateFlowTool.java`, `UpdateFlowTool.java`, `DeleteFlowTool.java`, `ListFlowsTool.java` |
| R8 | Export the tenant's metadata (optionally a selection), diff a package with the tenant without writing, and apply a package with a dry run. | `A/ExportMetadataTool.java`, `DiffMetadataTool.java`, `ApplyMetadataTool.java` |
| R9 | Seed up to 1000 records of one collection from plain attribute objects, resolving each reference field from the parent's natural key before anything is written. | `A/SeedRecordsTool.java:1-120` |
| R10 | The admin tools act only for an admin: today a separate `admin` server profile behind the caller's PAT. | `M/config/McpServerConfig.java:236-285` |
| R11 | Every platform error reaches the agent as a tool error with the HTTP status and the JSON:API errors (as spec p5/14 R10). | `M/error/McpErrorMapper.java` |

## 3. Deliberate changes

### Consent (kn-protocol `modules/kn-mcp/`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **kn-mcp 1.1.0 asks for setup grants on its acting route.** The manifest's `permissions.delegated.system` lists `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_WORKFLOWS` and `MANAGE_LISTVIEWS` (each `delegationGrantable: true`, spec p5/01 C2), beside 1.0.0's `objects` and `userCollections`. These are the `readPermission` and `writePermission` of the types this slice covers: `collections`, `fields`, `global-picklists`, `validation-rules`, `ui-views`, `ui-slot-assignments`, `ui-routes`, `ui-menus`, `ui-messages`, `ui-themes` (`CUSTOMIZE_APPLICATION`), `list-views` (`MANAGE_LISTVIEWS`), `flows`, `flow-tools`, `scheduled-jobs` (`MANAGE_WORKFLOWS`), and the config API itself (`VIEW_SETUP`, spec p2/08). No permission that `delegationGrantable: false` refuses is asked for (`MODIFY_ALL_DATA`, `MANAGE_USERS`, `MANAGE_CONNECTED_APPS`, `MANAGE_CREDENTIALS`, …), so grant rows, users, sign-in methods, connected apps and credentials stay out of an agent's reach whatever its user holds; a plan step on such a type is the platform's own refusal (C6). The consent shows each one flagged setup-grade (spec p4/03), and the consenting admin must hold all four (`CONSENT_EXCEEDS_CALLER`). It is a new version: the manifest's `version` and kn-mcp's `Cargo.toml` move together, the route table is 1.0.0's (spec p5/14 C1: it only grows), and an install on 1.0.0 gets the config tools only after its admin upgrades (spec p4/03 C25), seeing the widening. | yes (consent, upgrade) | Spec p5/01 Q2 (decided): a module may act for an admin with setup-grade permissions through `permissions.delegated`. Four named grants, not a wildcard, so the consent says exactly what an agent may configure |

### The catalog (kn-mcp)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C2 | **The config tools are generated per request, for setup callers only.** Spec p5/14 C11's catalog read gains one step: when the caller's `/api/me/permissions` (already the two-sided meet for a delegated request, spec p5/01 C11) lists `VIEW_SETUP` in `systemPermissions`, kn-mcp reads `GET /api/admin/config/types` (every page, `page[size]=1000`) with the same token and adds the eight tools of C3. Otherwise it adds none and reads nothing more: a member, or an install still on 1.0.0, lists the seven record tools only. Each `type` argument is an `enum` of the listed type names; the type of an item entry and of a delete entry is an `enum` of the types whose `readOnly` is `false`. A tool whose enum would be empty is left out. Nothing is cached (spec p5/14 D2): a type a package or module installs is in the next request's catalog. A failure of the types read drops the config tools for that request and keeps the record tools; the failure is counted (C10), never shown as a catalog error. | yes | README design call 8: one endpoint, tools follow the caller. The types list is the tenant's data; a per-request read keeps rule 3 out of kn-mcp |
| C3 | **Eight generic config tools, not four per type** (D1). Names in MCP's snake_case; no aliases (README design call 8). Each has `title`, `description`, `inputSchema` (JSON Schema 2020-12, `additionalProperties: false` on every object kn-mcp defines) and annotations (`openWorldHint: false`):<br>- `list_config_types` `{}` (read-only, idempotent): `GET /api/admin/config/types`; per type `name`, `displayName`, `description`, `package`, `readOnly`, `naturalKey`.<br>- `describe_config_type` `{type}` (read-only, idempotent): `GET /api/admin/config/types/{type}` (its `schema`, natural key, references).<br>- `list_config_items` `{type, key?, provenance?, inTree?, page?: {number?, size?}}` (read-only, idempotent): `GET /api/admin/config/types/{type}/items` with `filter[key]`, `filter[provenance]`, `filter[inTree]`, `page[number]`, `page[size]` (server clamps, spec p2/08). The result is the server's page; its `links.next` stays in the document.<br>- `get_config_item` `{type, key}` (read-only, idempotent): the item of `filter[key]=<key>`; the result is `{type, key, provenance, modified, inTree, personal, content}` with `content` the item form, so `get` then `plan_config` of that content is an empty plan. No match is a tool error `{status: 404, errors: [{code: "CONFIG_ITEM_NOT_FOUND"}]}`.<br>- `plan_config` (read-only, idempotent: a plan writes nothing, spec p2/31): its input is a plan request (C4). `POST /api/admin/config/plans`; the result is the plan document (`digest`, `empty`, `destructive`, `touchesAdministrators`, `steps` with each step's action, type, key, `destructive`, `blocked`, cascade and changes, `unwritable`).<br>- `apply_config` (destructive, not idempotent: the same digest twice is `409 PLAN_STALE` once the first applied): its input is an apply request (C4), `planDigest` required. `POST /api/admin/config/applies`; the result is the apply document (counts, the `config-applies` id).<br>- `export_config` `{roots?, closure?, excludeTypes?, environment?}` (read-only, idempotent): `POST /api/admin/config/exports` (kn-protocol `config-export.v1` `RequestAttributes`, verbatim), the file set as the server answers it; past `max-result-bytes` it is spec p5/14 C13's `RESULT_TOO_LARGE`, whose detail asks for `roots` with a closure.<br>- `seed_records` (C8; not read-only, not destructive, not idempotent).<br>Descriptions say: read `describe_config_type` before writing a type; an item is named by its natural key, never an id; a write is `plan_config`, showing the plan to the person, then `apply_config` with its `digest`; a destructive plan needs the person's approval (C7); the authoring guides are the `kn://docs/*` resources (C9). | yes | R1–R8. The reference's 50 admin tools become eight: the types carry the tenant's shape |
| C4 | **The write tools' input is the contract.** `plan_config`'s `inputSchema` is kn-protocol's `PlanRequestAttributes` and `apply_config`'s is `ApplyRequestAttributes`, embedded in kn-mcp at build time from `schemas/config/config-plan.v1.schema.json` (and `bundle.v1` for `bundle`), with the per-request enums of C2 placed on `items[].configType` and `deletes[].type` (rule 9: one shape, the server's; kn-mcp renames nothing). An agent may send the items form (`items`, `deletes`: spec p5/20 C1–C3, always `merge`), the files form (`files`, `mode`, `environment`: a tree it exported and edited, spec p2/31) or a `bundle` (spec p2/36: a template with its seed records). kn-mcp validates arguments against the schema (spec p5/14 C13's `INVALID_ARGUMENT`) and sends the request as the `config-plans` or `config-applies` resource; the server's refusals (`INVALID_PAYLOAD` for both forms, `TREE_EMPTY`, `TREE_INVALID`, `ITEM_NOT_WRITABLE`, `IN_USE`, `PLAN_STALE`, `DESTRUCTIVE_NOT_ALLOWED`, …) reach the agent as tool errors with their pointers. A request body over the route's `maxBodyBytes` (1 MiB, spec p5/14 C6) is the platform's `413`: a larger tree is `kn config apply` (spec p5/20 D1). | yes | Same jobs, one engine: R2–R8 are all plan and apply; a hand-made per-type body builder (`FieldBodyBuilder.java`) is a second schema |
| C5 | **Plan, then apply exactly the plan.** `apply_config` without `planDigest` is a tool error before any request (`INVALID_ARGUMENT` at `/planDigest`): every write repeats a plan the agent read, and the engine recomputes it under its locks (`PLAN_STALE` when the tenant moved). The packaged instructions and the `configuration` doc tell the agent to show the person the plan's steps, with every destructive one, before it applies. `apply_config` sends `allowDestructive` only as the agent passes it (default `false`), so a plan that turned destructive is `409 DESTRUCTIVE_NOT_ALLOWED` with `meta.steps`. A deadline during an apply (`PLATFORM_TIMEOUT`, spec p5/14 C18) says in its detail that the apply may have committed and that a new `plan_config` of the same request tells: empty means applied. | yes | R2–R8's dry run is the plan; the digest binds consent to the steps (spec p2/31 R24) |

### The engine for a delegated caller (kn-core `core-authz` config plan; security path)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **A delegated plan and apply decide on the two-sided principal, step by step.** Spec p2/31's admission already reads a delegated caller two-sided (`config_plan::active_principal`, spec p5/01 C11), and its writes run on the principal pinned at admission. This slice makes it complete and tested for every type of C1: (a) a step whose type's `writePermission` the meet lacks is in the plan's `unwritable` (outside the digest, as spec p2/31 R49) and `422 ITEM_NOT_WRITABLE` at apply, with `meta.reason: "permission"`; (b) the view writers' checks on an apply (`ui-views`, `ui-slot-assignments`, `ui-routes`: author limits, setup grade, view ceilings, spec p2/29, p2/34, p2/41) read the pinned two-sided principal, never the caller's own profile in SQL; a check that cannot is `ITEM_NOT_WRITABLE` with `meta.reason: "delegated"`, never a one-sided pass (the record routes' refusal of a delegated `ui-views` write, spec p5/01, stays as it is); (c) a source scan test fails the build if a hook bound on a C1 type reads the caller's raw profile on an apply. | yes | Spec p5/01 C11's one choke point, applied to the config engine; an agent configures exactly where its user and the consent both may |
| C7 | **Activation stays a person's act, visibly.** A delegated save of `flows` and `scheduled-jobs` is written inactive (spec p5/01 C12, the `delegated-draft` hook). So that a plan never promises what the apply will not do, a delegated plan reports an item of those types whose desired `active` is `true` (a create, or an update of an active row that keeps it on) in `unwritable` with `meta.reason: "activation-needs-session"`, and the apply refuses it `422 ITEM_NOT_WRITABLE` at that pointer, before any write; `active: false` plans and applies. The types are the hook's own bound list, one constant read by both (rule 1), never a second list. So an agent drafts a flow inactive, and a signed-in person switches it on. | yes | Without it the hook's `false` and the desired `true` differ, and the apply ends `APPLY_NOT_CONVERGED` after the work |
| C8 | **A destructive plan needs a person's approval.** A delegated apply of a destructive plan (a delete, a replace, a cascade member, an access step, spec p2/31 R18) needs a live approval of its digest (spec p2/31 R50): `config.apply.destructive-by-pat` never extends to a delegated token (spec p5/01 C12). Without one the platform answers `403 DESTRUCTIVE_NEEDS_SESSION`; kn-mcp's tool error adds, beside `status` and `errors`, `approval: {digest, command}` where `command` is `kelta config approve --digest <digest> -f <file>`, and its detail asks the agent to write the request it sent (the `apply_config` arguments without `planDigest`, `allowDestructive` and `touchesAdministrators`) to that file and ask the person to run the command, then call `apply_config` again. The approval is consumed by that apply (R50: once, rechecked, restored on rollback). | yes | R2–R7's deletes stay possible for an agent, with the person's consent on exactly the plan's steps. Q1 |

### Package tools (`mcp.admin-package-tools`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **Seed records.** `seed_records` `{collection, records, references?}`: `collection` an `enum` of the collections the caller may create in (spec p5/14 C11's `create_record` enum); `records` 1 to `max-seed-records` (C10) attribute objects; `references` an object `{<field>: "<collection>.<keyField>"}`, each `<field>` a by-id `x-kn-ref` property of the collection's schema (else `INVALID_ARGUMENT` at `/references/<field>`). kn-mcp first resolves every reference value: one `GET /api/<collection>?filter[<keyField>]=<value>&fields[<collection>]=<keyField>&page[size]=2` per distinct value, as the caller; no match is `REFERENCE_UNRESOLVED`, more than one `REFERENCE_AMBIGUOUS`, each at `/records/<n>/<field>`, and nothing is written. Then it creates the records in order, one `POST /api/<collection>` each (references as JSON:API linkage, spec p5/14 C12), and stops at the first failure. The result is `{created: [{index, id}], failed: null}` or, on a failure, a tool error `{status, errors, created, failed: {index}}` with the platform's errors, so the agent knows exactly which records exist. It is not atomic (D3). A template's seed records with their config come in a `bundle` (C4), which is spec p2/36's atomic install with seed provenance. | yes | R9 |
| C10 | **Settings, limits, telemetry.** kn-mcp's `module-settings.json` gains `max-seed-records` (1–1000, default 200). Config tool results obey `max-result-bytes` (spec p5/14 C13). `kn_mcp_tool_calls_total{tool, outcome}` and `kn_mcp_tool_call_duration_seconds{tool}` take the eight new tool names (a closed set, spec p5/14 C19); `kn_mcp_catalog_reads_total{part, outcome}` (`part` `definitions`, `permissions`, `config-types`) counts C2's reads. No label carries a type, a key or an argument. | no | Rule 1; bounded labels |

### kn-cli and docs

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **`kelta config approve --digest <digest> -f <file>`** (kn-cli `src/commands/config/approve.ts`). The file holds one plan request (JSON; `-` is stdin, read up to 32 MiB). The command needs a session (spec p5/19), plans the request first and prints the plan as `apply` does (spec p5/20 C16), refuses a plan whose digest differs (`PLAN_CHANGED`, exit 5: the tenant moved, the agent plans again), asks on a terminal (`--yes` skips it; off a terminal without `--yes` it is `CONFIRMATION_REQUIRED`, exit 2, before any request), then sends `POST /api/admin/config/approvals` with the request and `planDigest`. It prints the approval's expiry (`config.apply.approval-ttl-seconds`). A PAT profile is refused by the edge's `credential-issuance` tag and core (spec p2/31 R50), printed as the server's error, exit 1. New CLI error code `PLAN_CHANGED` (5). | yes | C8 needs a person's client that sends any plan request; `kn config approve` takes only a directory tree |
| C12 | **Authoring docs as resources.** kn-mcp's `docs/agents/` gains six topics, package data like spec p5/14 C15's: `configuration` (types, item forms, natural keys, plan and apply, digests, destructive steps, approvals, `unwritable`, the deadline rule of C5), `views` (`ui-views` definitions, record pages and `ui-slot-assignments`, `ui-routes`), `list-views`, `menus`, `flows` (the flow language of spec p3/02, triggers, why a saved flow is inactive) and `packages` (export, the files form, bundles and seed records, `seed_records`). Each names the config types it covers and points to `describe_config_type` for the schema; no doc copies a schema. `resources/templates/list` gains `kn://config-types/{type}` (`application/json`, the `describe_config_type` answer), read as the caller; a type the caller cannot read and an unknown one are `-32002` alike. | yes | R1–R7 need authoring guidance; the reference's doc topics (`DocResourcesConfig.java`) were deferred here by spec p5/14 §4 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The `admin` server profile and its own URL | One endpoint; the config tools follow the caller's permissions (C2, README design call 8) | `M/config/McpServerConfig.java:236-285` |
| One tool per kind and verb (`create_collection`, `add_field`, `apply_listview`, …) and today's names as aliases | C3: eight generic tools; no aliases (README design call 8) | `A/*.java` |
| `add_picklist_value`, `update_picklist_value`, `deactivate_picklist_value`, `create_unique_constraint` as their own tools | They edit one attribute of an item: `get_config_item`, edit, `plan_config`; the plan shows the change | `A/PicklistValueApplier.java`, `CreateUniqueConstraintTool.java` |
| `create_layout` (already a deprecated alias of `apply_layout`) | A layout is a `ui-views` item (spec p2/34) | inventory `mcp.admin-ui-tools` notes |
| `apply_dashboard`, `validate_dashboard`, `dashboard_data` | `analytics.dashboards` is a `drop` row; a view's validation is spec p2/29's route | inventory `analytics.dashboards` |
| `import_api_spec`, `materialize_api_collection` | `mcp.admin-api-spec-tools` is `later` | inventory |
| Writes by id | Items are named by natural key (spec p2/31 R12) | `A/AdminLookups.java` |
| `conflictMode` (`skip`/`overwrite`) on the package apply | A plan is the diff and a merge plan overwrites the named items; `keep-*` provenance rules are the bundle's (spec p2/36) | `A/ApplyMetadataTool.java:78-80` |
| `seed_records` through `POST /api/operations` in atomic batches | Atomic operations are `later` (spec p2/40 D9); C9 creates in order and reports what exists, and a bundle is the atomic form | `A/SeedRecordsTool.java` |

## 5. Open questions

Decided as recommended (Craig, 2026-11-19: "continue the plan and approve everything for me").

- **Q1. How does an agent make a destructive change?** (C8) *Recommendation:* it plans, the person
  approves the digest with `kelta config approve` on a signed-in session, and the agent applies.
  The alternatives: let `config.apply.destructive-by-pat` cover delegated tokens (which spec p5/01
  C12 refuses: a stolen PAT would delete config through kn-mcp), or ship config tools that cannot
  delete. A shell screen to approve a pending digest is a later convenience; the CLI covers it
  now. **Decided:** as recommended.
- **Q2. Which setup grants does kn-mcp ask for?** (C1) *Recommendation:* `VIEW_SETUP`,
  `CUSTOMIZE_APPLICATION`, `MANAGE_WORKFLOWS`, `MANAGE_LISTVIEWS`: what the row's types need.
  `MANAGE_APPROVALS` (approval processes) and `MANAGE_GROUPS`/`MANAGE_SHARING` are left out until a
  slice needs them; each would be a visible consent widening then. **Decided:** as recommended.

Design calls this spec makes, open to review:

- **D1. Generic tools, not per-type tools.** A tenant has 35 core config types plus module ones;
  four tools per type would list 140 or more tools on every request, which costs every client's
  context, as spec p5/14 D1 found for collections. The types' schemas carry the shape on demand
  (`describe_config_type`, `kn://config-types/{type}`), the enums carry the tenant's type list, and
  the engine's `422` names the pointer to fix.
- **D2. The plan request is the tool input.** One schema (kn-protocol's) serves kelta, `kn config`
  and kn-mcp, so the items form, trees and bundles arrive with no translation layer and a contract
  change reaches the tool by rebuilding kn-mcp.
- **D3. `seed_records` is ordered, not atomic.** Atomic batches wait for `core.query.atomic-operations`;
  resolving every reference first and stopping at the first failure with the created ids keeps the
  reference's "nothing written on an unknown key" and makes a partial run recoverable. A bundle is
  the atomic route.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp-config.spec.ts` (`P5.15 kn-mcp
configuration tools › …`), as tenant A's admin through kn-mcp unless named. Unit and integration
tests are in the named directory.

| Rule | Test | Where |
|---|---|---|
| C2, C3 | `› an admin lists the eight config tools whose type enums name the tenant's types` | acceptance |
| C2 | `› as a Standard User › a member without VIEW_SETUP lists no config tool` | acceptance (member) |
| C2 | `› a read-only type is in the read enums and in no write enum` | acceptance |
| R1, C3 | `› list_config_types and describe_config_type answer the types and a schema` | acceptance |
| C3, C12 | `› list_config_items and get_config_item read an item by natural key, and a missing key is CONFIG_ITEM_NOT_FOUND` | acceptance |
| R2, R3, R4, C4, C5 | `› plan_config of a collection, a field and a picklist writes nothing, and apply_config of its digest creates them` | acceptance |
| C5 | `› get then plan of the same item is an empty plan` | acceptance |
| C5 | `› apply_config without planDigest is a tool error and a stale digest is PLAN_STALE` | acceptance |
| R5, R6 | `› a validation rule, a list view, a menu and a view apply in one plan` | acceptance |
| R7, C7 | `› a flow applies inactive, and a flow planned active is unwritable` | acceptance |
| C4 | `› the engine's refusals reach the agent with their pointers` (both forms, an unknown type, `TREE_EMPTY`) | acceptance |
| C6 | `› a type the consent does not grant is unwritable` (a `profile-system-permissions` item: `ITEM_NOT_WRITABLE`, `meta.reason: "permission"`) | acceptance |
| C8, C11 | `› a delete is DESTRUCTIVE_NEEDS_SESSION with the approve command, and applies after a session's approval` | acceptance (the approval sent with the admin's session, as `kelta config approve` sends it) |
| R8, C3 | `› export_config answers a selection, and its files plan empty` | acceptance |
| R9, C9 | `› seed_records resolves references by natural key and creates in order` | acceptance |
| R9, C9 | `› an unresolved reference writes nothing, and a failing record reports what was created` | acceptance |
| C12 | `› the configuration docs are resources, and a config type resource is the caller's` | acceptance |
| R11 | covered by the refusal cases above (spec p5/14 C13's shape) | acceptance |
| R10 | covered by the member case (C2) | acceptance |
| C1 | `kn_mcp::tests::version_files` (the 1.1.0 manifest, routes and package equal kn-protocol's), `route_table_only_grows` (1.0.0's table kept); `core_modules::plan::tests::delegated_setup_grants_are_setup_grade_and_bound` | kn-mcp, kn-core |
| C2 | `kn_mcp::catalog::tests::{config_tools_need_view_setup, write_enums_leave_out_read_only_types, a_types_failure_keeps_the_record_tools, types_are_read_every_page}` | kn-mcp |
| C3 | `kn_mcp::catalog::tests::config_annotations`; `kn_mcp::tools::tests::{get_config_item_by_key, get_config_item_missing_is_404}` | kn-mcp |
| C4 | `kn_mcp::catalog::tests::write_schemas_are_the_protocols` (the embedded schema equals kn-protocol's `PlanRequestAttributes` and `ApplyRequestAttributes` except the enums); `kn_mcp::tools::tests::plan_request_is_sent_verbatim` | kn-mcp |
| C5 | `kn_mcp::tools::tests::{apply_needs_plan_digest, timeout_detail_says_plan_again}` | kn-mcp |
| C6 | `kn_core::authz_it::delegated::{a_delegated_plan_reports_an_ungranted_type_unwritable, a_delegated_apply_writes_a_view_on_the_two_sided_principal, a_delegated_view_check_never_passes_one_sided}`; `core_authz::field_access::scans::apply_hooks_on_delegated_types_read_the_pinned_principal` | kn-core |
| C7 | `kn_core::authz_it::delegated::{a_delegated_plan_of_an_active_flow_is_unwritable, a_delegated_inactive_flow_applies}`; `core_authz::delegated::tests::draft_types_are_one_list` | kn-core |
| C8 | `kn_core::authz_it::delegated::{a_delegated_destructive_apply_needs_an_approval, destructive_by_pat_never_covers_delegated}`; `kn_mcp::tools::tests::destructive_needs_session_adds_the_approve_command` | kn-core, kn-mcp |
| C9 | `kn_mcp::tools::tests::{seed_resolves_before_writing, seed_ambiguous_reference, seed_stops_at_first_failure, seed_references_must_be_by_id_refs, seed_bound_is_the_setting}` | kn-mcp |
| C10 | `kn_mcp::tests::module_settings_parse` (with `max-seed-records`), `kn_mcp::metrics::tests::labels_are_bounded` | kn-mcp |
| C11 | `commands/config/approve.test.ts › plans first and shows the plan`, `› a changed digest is PLAN_CHANGED`, `› no terminal and no --yes sends nothing`, `› sends the request and planDigest`, `› stdin once and the 32 MiB cap`; `errors.test.ts › PLAN_CHANGED exits 5`; `credentials/leaks.test.ts` gains `config approve` | kn-cli |
| C12 | `kn_mcp::resources::tests::{index_equals_the_files, config_type_template_reads_as_the_caller}` | kn-mcp |

## 7. Contracts touched

- **kn-protocol `modules/kn-mcp/`**: `kn-module.json` 1.1.0 (`permissions.delegated.system`, C1),
  `package/module-settings.json` (`max-seed-records`, C10), the regenerated `kn-package.json`
  (`node kn-protocol/scripts/module-packages.mjs`).
- **`schemas/config/config-plan.v1.schema.json`**: no change; kn-mcp embeds it (C4). The
  descriptions of `unwritable` name the reasons `permission`, `delegated` and
  `activation-needs-session` (C6, C7).
- **`errors.yaml`**: no new server code (`ITEM_NOT_WRITABLE`, `DESTRUCTIVE_NEEDS_SESSION` are
  spec p2/31's); `meta.reason` values documented on `ITEM_NOT_WRITABLE`.
- **kn-cli `errors.ts`**: `PLAN_CHANGED` (5).

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the config tools in the package map, the setup-caller rule, the new docs.
- Spec p5/14's case `› tools/list lists seven tools …` now asserts the seven record tools are
  present, not that they are all: the admin's catalog also holds the config tools (this PR).
- kn-core `docs/authorization.md` → Delegated requests (C6, C7, C8) and `docs/config-types.md` →
  Plan and apply (`unwritable` reasons).
- kn-cli `CLAUDE.md` and `README.md` (`config approve`, `PLAN_CHANGED`).
- `acceptance/platform-modules/README.md`: the file table and the inventory table (this PR).
- Inventory rows `mcp.admin-schema-tools`, `mcp.admin-ui-tools`, `mcp.admin-flow-tools`,
  `mcp.admin-package-tools`: `built:` notes when built; their `why` reads generic tools, no aliases
  (this PR).
- This status line; `specs/p5/README.md` row 15.

## 9. Reviewer bot

Filled in after the review of this spec (see the spec PR).
