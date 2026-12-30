# P5.15 — kn-mcp: configuration and package tools

> **Status:** ✅ Built (2026-11-19, [#679](https://github.com/kelta-io/kn-dev/pull/679)). Spec
> reviewed (Craig, 2026-11-19: "continue the plan and approve everything for me"; drafted
> 2026-11-18). The build's departures are in §10. The open questions are decided as recommended under that approval (§5).
> **Security slice.** Its code lands in `kn-mcp/crates/` (spec p5/14 C24) and in kn-core's
> `core-authz` config engine, and it widens kn-mcp's delegated consent with setup-grade
> permissions (C1). The reviewer bot read this spec, and its findings are answered in §9. The
> build PR waits for Craig's review (CLAUDE.md rule 10). This spec PR touches no security path.
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/`, kn-protocol (`modules/kn-mcp/`,
> `schemas/config/`), kn-core (`core-authz` config plan and read API, a migration), kn-cli
> (`kelta approve`), `acceptance/platform-modules/` · **Extractor session:** the p5/15 extractor
> session, 2026-11-18 · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (checkout `~/GitHub/emf`). Trust the code at that
> SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02).
> **Amended by p8/41** ([kn-dev spec p8/41](../p8/41-mcp-small-tool-list.md), 2026-12-30): C2: the config tools are on the admin address (R15); C4: the write schemas keep their `$defs`, and the list shows `files` and `items` short (R1–R3, R7); C13: results also obey `max-model-result-bytes` (R18).

Reference paths are relative to the `kelta-io/kelta` checkout. `M/` =
`kelta-mcp/src/main/java/io/kelta/mcp/` and `A/` =
`kelta-mcp/src/main/java/io/kelta/mcp/tool/admin/`. "Spec pN/NN" is an earlier slice, and its
terms are used as defined there: config type, item, item form, natural key, provenance, in-tree,
plan, step, destructive, access step, digest, approval (spec p2/08, p2/31), items form, item
entry, delete entry (spec p5/20), caller, tool catalog, endpoint (spec p5/14), delegated token,
the two sides, the meet (spec p5/01). The README's design calls 7 and 8 bind this spec.

## 1. Scope

Inventory rows: `mcp.admin-schema-tools`, `mcp.admin-ui-tools`, `mcp.admin-flow-tools`,
`mcp.admin-package-tools`.

An agent working for a tenant admin reads and changes the tenant's configuration through kn-mcp.
It lists the config types and reads each one's schema, lists and reads items, and plans a change
of any set of items: collections, fields, picklists, validation rules, views and record pages,
list views, menus, flows, and every other config type its consent opens (C1). It shows the plan
to the person and applies exactly that plan. It exports a selection of the tree, plans and applies
a tree or a bundle, and seeds records. Every call is the caller's, through the delegated token:
an agent never reaches a type, item or field that its user and the install's consent cannot both
reach. Spec p2/31's engine decides every write, with its consent rules, destructive flags,
cascades, history and `config-applies` log, which records the agent as `via` (C9). A destructive
step needs the same person's signed-in approval of the plan's digest (C10), which `kelta approve`
gives (C14).

The tools are generated per request from `GET /api/admin/config/types` and the plan request
schema, never one hand-written tool per type (README design call 8). Their black-box cases are
`acceptance/platform-modules/tests/mcp-config.spec.ts` (`forSlice('p5/15')`). Slice 23 adds the
suite to Phase 5's gate.

Not here: flow runs, approvals of records, search and module actions (slice 16, which claims the
tools `run_flow`, `describe_flow`, `get_flow_run`, `list_flow_runs`, `submit_for_approval`,
`list_approvals`, `search`, the dotted module-action tools, `kn://flows/{name}` and
`kn://docs/automation`); dashboards and reports (dropped rows); API-spec import
(`mcp.admin-api-spec-tools`, `later`).

### Terms

| Term | Meaning |
|---|---|
| config tools | The eight tools of C3, beside spec p5/14's seven record tools. |
| config reader | A caller whose meet holds `VIEW_SETUP` (`systemPermissions.VIEW_SETUP` is `true` in `/api/me/permissions`). |
| config writer | A config reader whose meet also holds `CUSTOMIZE_APPLICATION`: what plan, apply, approval and export admit (spec p2/31 R11, p2/20 R8). |
| plan request | The attributes of `POST /api/admin/config/plans`: kn-protocol `config-plan.v1` `PlanRequestAttributes` (files form, items form, or a bundle). |
| apply request | The attributes of `POST /api/admin/config/applies`: `ApplyRequestAttributes` (a plan request plus `planDigest`, `allowDestructive`, `touchesAdministrators`). |
| opened types | The config types whose `writePermission` the meet holds, when C1's grants are the delegation side: C1's list. |

## 2. Behavior to keep

Each row is a job today's MCP admin tools do. §3 says how Kelta Next does it.

| # | Rule | Reference |
|---|---|---|
| R1 | List the collections and read one collection's full schema, fields and rules included. | `A/GetCollectionSchemaTool.java`; `src/test/resources/mcp/tools-list-admin.json` |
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
| C1 | **kn-mcp asks for three setup grants on its acting route.** The manifest's `permissions.delegated.system` lists `VIEW_SETUP`, `CUSTOMIZE_APPLICATION` and `MANAGE_WORKFLOWS`, all `delegationGrantable: true` and `setupGrade: true` (spec p5/01 C2), beside 1.0.0's `objects` and `userCollections`. Slice 16 also asks for `MANAGE_WORKFLOWS`: one entry serves both. A write permission is "any of" its list (core-authz `records.rs`, `access.rs`), so at today's seed these grants open exactly these config types for writing: **`CUSTOMIZE_APPLICATION`**: `collections`, `field-types` (a tenant's own `CUSTOM_` rows; core and module rows are read-only), `fields`, `global-picklists`, `validation-rules`, `list-views`, `member-quotas`, `message-templates` (transactional mail copy included), `metrics` (kn-dev spec p8/09, from kn-mcp 1.8.0), `document-templates` and `document-assets` (kn-dev spec p6/12, from kn-mcp 1.3.0), `ui-hierarchies` (kn-dev spec p2/42, from kn-mcp 1.4.0), `ui-menus`, `ui-messages`, `ui-routes`, `ui-setup-categories`, `ui-slot-assignments`, `ui-themes`, `ui-views`; **`MANAGE_WORKFLOWS`**: `flows`, `flow-tools`, `scheduled-jobs`, and `apis`, which C7 refuses for a delegated caller (kn-dev spec p6/10 C15); **`VIEW_SETUP`**: `setting-values`, which C7 refuses for a delegated caller. This list is the consent's meaning, and kn-mcp's package `description` and the `configuration` doc state it. A kn-core test pins it: `config_types_opened_by_kn_mcps_grants` derives the set from the compiled definitions and the manifest, and fails when a definition change moves a type in or out, so the spec and the docs change in that PR. No permission that `delegationGrantable: false` refuses is asked for (`MODIFY_ALL_DATA`, `MANAGE_USERS`, `MANAGE_CONNECTED_APPS`, `MANAGE_CREDENTIALS`, …). So grant rows, users, sign-in methods, OIDC providers, connected apps and credentials can be neither written nor read through kn-mcp (C6), whatever its user holds. The consenting admin must hold all three (`CONSENT_EXCEEDS_CALLER`, spec p4/03 C9). This is a new minor version. The manifest's `version` and kn-mcp's `Cargo.toml` move together, and if slice 16's build lands first, this one takes the next minor after it. The route table is 1.0.0's (spec p5/14 C1: it only grows). An install on an older version gets the config tools only after its admin upgrades (spec p4/03 C25), and the upgrade's `consent.widened` lists the added grants. | yes (consent, upgrade) | Spec p5/01 Q2 (decided): a module may act for an admin with setup-grade permissions through `permissions.delegated`. Three named grants, not a wildcard. `MANAGE_LISTVIEWS` adds nothing next to `CUSTOMIZE_APPLICATION` (`list-views` is written by either), so it is not asked for |

### The catalog (kn-mcp)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C2 | **The config tools are generated per request, by the caller's meet.** Spec p5/14 C11's catalog read gains one step. When `/api/me/permissions` (already the meet for a delegated request, spec p5/01 C11) has `systemPermissions.VIEW_SETUP === true`, kn-mcp reads `GET /api/admin/config/types` once, with no query parameter (the route takes none and answers every type in one document), with the same token. For a config reader it adds `list_config_types`, `describe_config_type`, `list_config_items` and `get_config_item`. For a config writer (`CUSTOMIZE_APPLICATION === true` too) it adds `plan_config`, `apply_config`, `export_config` and `seed_records`. Otherwise it adds none and reads nothing more: a member, or an install still on 1.0.0, lists the seven record tools only. Enums are data the types read serves (C6): each `type` argument of a read tool is an `enum` of the types the caller may read (`readable: true`); `items[].configType` and `deletes[].type` are an `enum` of the types the caller may write (`writable: true`). A tool whose enum would be empty is left out. Nothing is cached (spec p5/14 D2). A failure of the types read drops the config tools for that request and keeps the record tools; `kn_mcp_catalog_reads_total` counts it (C13). | yes | README design call 8: one endpoint, tools follow the caller. The tool gate is the write gate, so no listed tool always answers `403` |
| C3 | **Eight generic config tools, not four per type** (D1). Names in MCP's snake_case, no aliases (README design call 8). Each has `title`, `description`, `inputSchema` (JSON Schema 2020-12, C4) and annotations (`openWorldHint: false`). Results are the server's JSON:API documents unchanged (spec p5/14 C13): kn-mcp renames and drops nothing.<br>- `list_config_types` `{}` (read-only, idempotent): `GET /api/admin/config/types`; the document as served (each type's `naturalKey`, `naturalKeySeparator`, `displayField`, `personalField`, `readOnly`, `readable`, `writable`, `package`, …).<br>- `describe_config_type` `{type}` (read-only, idempotent): `GET /api/admin/config/types/{type}` (its `schema`, natural key, references).<br>- `list_config_items` `{type, key?, provenance?, inTree?, page?: {number?, size?}}` (read-only, idempotent): `GET /api/admin/config/types/{type}/items` with `filter[key]`, `filter[provenance]`, `filter[inTree]`, `page[number]`, `page[size]` (server clamps, spec p2/08); its `links.next` stays in the document.<br>- `get_config_item` `{type, key}` (read-only, idempotent): `filter[key]=<key>`; the result is the one `config-items` resource as served (`configType`, `key`, `content`, `provenance`, `modified`, `inTree`, `personal`, `packageUpdate`, …). No match, or a match with `deleted: true` (a package row the tenant deleted, spec p2/41), is the tool error `{status: 404, errors: [{code: "CONFIG_ITEM_NOT_FOUND"}]}`, so `get` then `plan_config` never re-creates a deleted row. A `get` then a plan of that `content` is an empty plan.<br>- `plan_config` (read-only, idempotent: a plan writes nothing, spec p2/31): input a plan request (C4). `POST /api/admin/config/plans`; the result is the plan document (`digest`, `empty`, `destructive`, `touchesAdministrators`, `steps`, `unwritable` with reasons, C8).<br>- `apply_config` (destructive, not idempotent: the same digest twice is `409 PLAN_STALE` once the first applied): input an apply request (C4), `planDigest` required. `POST /api/admin/config/applies`; the result is the apply document (counts, the `config-applies` row with `actorVia`).<br>- `export_config` `{roots?, closure?, excludeTypes?, environment?}` (read-only, idempotent): `POST /api/admin/config/exports` (kn-protocol `config-export.v1` `RequestAttributes`, dereferenced as C4 says), the file set as served. Past `max-result-bytes` it is spec p5/14 C13's `RESULT_TOO_LARGE`, whose detail asks for `roots` with a closure.<br>- `seed_records` (C11; not read-only, not destructive, not idempotent).<br>Descriptions say: read `describe_config_type` before writing a type; an item is named by its natural key (joined by the type's `naturalKeySeparator`), never by an id; a write is `plan_config`, then showing the plan to the person, then `apply_config` with its `digest`; a destructive plan needs the person's approval (C10); the guides are the `kn://docs/*` resources (C15). | yes | R1–R8. The reference's 50 admin tools become eight: the types carry the tenant's shape |
| C4 | **The write tools' input is the contract, dereferenced.** `plan_config`'s `inputSchema` is kn-protocol's `PlanRequestAttributes` and `apply_config`'s is `ApplyRequestAttributes` (`schemas/config/config-plan.v1.schema.json`, with `bundle.v1`'s `BundleRequest`). kn-mcp's build generates a self-contained copy: every local and external `$ref` is inlined, and the top-level `allOf`/`oneOf` (files form or items form, never both) is removed from the published schema and checked by kn-mcp instead (`INVALID_ARGUMENT`). Not every MCP client resolves a `$ref` or a top-level combinator in a tool's input schema. Per request, kn-mcp writes C2's enums at `properties.items.items.properties.configType` and `properties.deletes.items.properties.type`. Member names are the server's (rule 9): kn-mcp renames nothing. An agent may send: the items form (`items`, `deletes`: spec p5/20 C1–C3, always `merge`); the files form (`files`, `mode`, `environment`: a tree it exported and edited, spec p2/31); or a `bundle` (spec p2/36: a template with its seed records). kn-mcp validates the arguments (spec p5/14 C13's `INVALID_ARGUMENT`) and sends the request as the `config-plans` or `config-applies` resource. The server's refusals reach the agent as tool errors with their pointers (`INVALID_PAYLOAD`, `TREE_EMPTY`, `TREE_INVALID`, `ITEM_NOT_WRITABLE`, `IN_USE`, `PLAN_STALE`, `DESTRUCTIVE_NOT_ALLOWED`, …). **Pointers**: kn-mcp's own errors point into the tool arguments (`/planDigest`, `/records/<n>/<field>`). The engine's point into the request document (`/data/attributes/items/<n>/…`), whose `attributes` are the tool arguments; the `configuration` doc says so, and kn-mcp passes them unchanged. A request body over the route's `maxBodyBytes` (1 MiB, spec p5/14 C6) is the platform's `413`: a larger tree is `kn config apply` (spec p5/20 D1). | yes | Same jobs, one engine. R2–R8 are all plan and apply, and a hand-made per-type body builder (`FieldBodyBuilder.java`) is a second schema |
| C5 | **Plan, then apply exactly the plan.** `apply_config` without `planDigest` is a tool error before any request (`INVALID_ARGUMENT` at `/planDigest`). So every write repeats a plan the agent read, and the engine recomputes it under its locks (`PLAN_STALE` when the tenant moved). The packaged instructions and the `configuration` doc tell the agent to show the person the plan's steps, every destructive and unwritable one included, before it applies. `apply_config` sends `allowDestructive` only as the agent passes it (default `false`), so a plan that turned destructive is `409 DESTRUCTIVE_NOT_ALLOWED` with `meta.steps`. A deadline during an apply (`PLATFORM_TIMEOUT`, spec p5/14 C18) says in its detail that the apply may have committed, and that a new `plan_config` of the same request tells: an empty plan means it applied. | yes | R2–R8's dry run is the plan; the digest binds consent to the steps (spec p2/31 R24) |

### The engine for a delegated caller (kn-core `core-authz`; security path)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **Config reads follow the type's read permission, and the types list says so.** (amends spec p2/08's read API.) For a delegated caller, `GET /api/admin/config/types/{type}`, `…/items`, `…/items/{key}/packaged`, `…/dependants`, `…/dependencies` and `…/graph` (`filter[type]`) need the type's collection `readPermission` on the meet, as the record API does, else `403 FORBIDDEN`. The graph leaves out the nodes and edges of a type the caller cannot read. A caller who is not delegated keeps spec p2/08's `VIEW_SETUP` rule. `GET /api/admin/config/types` serves, per type, two caller-dependent booleans (kn-protocol `config-types` resource, outside any hash): `readable` (the rule above) and `writable` (`readOnly` is false, the meet holds the type's `writePermission`, and, for a delegated caller, the type is not one C7 refuses). kn-mcp's enums are those two values, so no type list lives in kn-mcp (rule 1). | yes | Without it `VIEW_SETUP` alone would hand an agent the grant rows, OIDC providers, connected apps and credentials metadata, which the record API refuses the same meet |
| C7 | **Writes whose proofs read the caller's own profile refuse a delegated caller, on every path.** The record routes already refuse a delegated write of `setting-values`, `ui-views` and `ui-slot-assignments` (core-authz `records.rs`, spec p5/01), because the settings writer's and the view writer's proofs read the caller's own profile. The config apply must not be a way around that. (a) `setting-values` stays refused: a delegated plan reports each `setting-values` step in `unwritable` with `reason: "delegated"`, and the apply refuses it `422 ITEM_NOT_WRITABLE`. (b) `ui-views`, `ui-slot-assignments` and `ui-routes` on a config apply decide every check (author limits, setup grade, view ceilings; spec p2/29, p2/34, p2/41) on the meet pinned at admission, never on the caller's own profile in SQL. A check that cannot is `unwritable` with `reason: "delegated"`, never a one-sided pass. The record routes' refusal stays. (c) The types each refusal covers are one constant in core-authz, read by the record gate, the plan and `writable` (C6). (d) A source scan test fails the build if a hook bound on an opened type reads the caller's raw profile on an apply. | yes | Spec p5/01 C11's one choke point, applied to the config engine |
| C8 | **`unwritable` and `ITEM_NOT_WRITABLE` carry a reason, and writability is checked before consent.** (amends spec p2/31 R49; kn-protocol `config-plan.v1`.) Each `unwritable` entry is `{type, key, reason}`, and `ITEM_NOT_WRITABLE`'s `meta.items[]` entries carry the same `reason`, one of: `setting` (R49's settings rule), `permission` (the meet lacks the type's `writePermission`), `delegated` (C7), `activation-needs-session` (C9). An apply checks writability before destructive consent (R32): a plan with an unwritable step is `422 ITEM_NOT_WRITABLE` whatever `allowDestructive` says. | yes | A plan must say why a step will be refused, and an agent must not be sent to a person for an approval that cannot help |
| C9 | **Activation and deactivation stay a person's act; the agent is recorded.** A delegated save of `flows` and `scheduled-jobs` is written inactive (spec p5/01 C12, the `delegated-draft` hook). So that a plan never promises what the apply will not do: (a) a delegated plan reports an item of the hook's types whose desired `active` is `true` (a create, or an update of an active row that keeps it on) in `unwritable` with `reason: "activation-needs-session"`, and the apply refuses it at that pointer before any write; (b) a delegated step that turns `active` from `true` to `false` is destructive (R18), so it needs C10's approval: an agent never switches off a running flow or schedule on its own. The types are the hook's bound list, one constant read by the hook, the plan and the destructive rule. (c) **`via`** (spec p5/01 C17, C18): a delegated apply's writes carry `Actor::User { via: <the install's principal> }`, so history shows `changedVia`. `config_apply` gains `actor_via_id` (migration), served as the `actorVia` relationship of `config-applies`. The audit events of the apply carry `actor.via`. | yes | Without (a) the hook's `false` and the desired `true` differ, and the apply ends `APPLY_NOT_CONVERGED` after the work. Without (c) the log shows the person, not the agent acting for them |
| C10 | **A destructive plan needs the same person's approval.** (amends spec p2/31 R32, R50.) A delegated apply of a destructive plan (a delete, a replace, a cascade member, an access step such as a `collections.ownerScope` change or a webhook trigger, a deactivation (C9 b); spec p2/31 R18) needs a live approval of its digest. `config.apply.destructive-by-pat` never extends to a delegated token (spec p5/01 C12). **Binding:** a delegated apply consumes only an approval whose approver is the delegated caller themself: a person approves for their own agent, never for another user's. A PAT apply keeps R50 unchanged (a person approves for CI). Without a matching approval the platform answers `403 DESTRUCTIVE_NEEDS_SESSION`. kn-mcp's tool error then adds `approval: {digest, command}` beside `status` and `errors`, where `command` is `kelta approve --digest <digest> -f <file>`. Its detail asks the agent to write the request it sent (the `apply_config` arguments without `planDigest`, `allowDestructive` and `touchesAdministrators`) to that file, ask the person to run the command, then call `apply_config` again. The approval is consumed by that apply (R50: once, rechecked, restored on rollback, `config.apply.approval-ttl-seconds`). | yes | R2–R7's deletes stay possible for an agent, with the person's consent on exactly the plan's steps. The binding keeps an approval from serving any other credential in the tenant for its lifetime. Q1 |
| C11 | **A merge plan's visibility rule covers what it compares.** (amends spec p2/31 R11.) `check_visibility` today needs the caller to read every field of every type with an in-tree item in the tenant, for every plan. A caller who cannot read the grant rows, connected apps or credentials (every delegated caller, C6) could therefore never plan. For a `merge` request (the items form, a merge tree, a bundle), the rule covers the types the request names, its deletes' types, and the types of every cascade member and dependant the plan lists. A `full` plan keeps today's whole-tree rule, since it deletes what it omits. The approval and the apply run the same rule. | yes | R11 exists so that a plan never acts on what its caller cannot see. A merge plan acts only on what it names and on its listed cascade |

### Package tools (`mcp.admin-package-tools`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C12 | **Seed records.** `seed_records` `{collection, records, references?}`. `collection` is an `enum` of the collections the caller may create in (spec p5/14 C11's `create_record` enum). `records` holds 1 to `max-seed-records` (C13) attribute objects. `references` is an object `{<field>: "<collection>.<keyField>"}`, where each `<field>` is a by-id `x-kn-ref` property of the collection's schema (else `INVALID_ARGUMENT` at `/references/<field>`). kn-mcp first resolves every reference value, as the caller: one `GET /api/<collection>?filter[<keyField>]=<value>&fields[<collection>]=<keyField>&page[size]=2` per distinct value. No match is `422 SEED_REFERENCE_UNRESOLVED`, more than one is `422 SEED_REFERENCE_AMBIGUOUS`, each at `/records/<n>/<field>`, and nothing is written. Then it creates the records in order, one `POST /api/<collection>` each (references as JSON:API linkage, spec p5/14 C12), and stops at the first failure. The result is `{created: [{index, id}], failed: null}`. On a failure it is a tool error `{status, errors, created, failed: {index}}` with the platform's errors, so the agent knows exactly which records exist. The tool is not atomic (D3). | yes | R9 |
| C13 | **Settings, limits, telemetry.** kn-mcp's `module-settings.json` gains `max-seed-records` (1–1000, default 200). Config tool results obey `max-result-bytes` (spec p5/14 C13). `kn_mcp_tool_calls_total{tool, outcome}` and `kn_mcp_tool_call_duration_seconds{tool}` take the eight new tool names (a closed set, spec p5/14 C19). `kn_mcp_catalog_reads_total{part, outcome}` (`part` is one of `definitions`, `permissions`, `config-types`) counts C2's reads. No label carries a type, a key or an argument. **Amended by kn-dev spec [p8/37](../p8/37-mcp-fast-path.md) R24:** the part `definitions` is now `index`, `definition` or `summary`. | no | Rule 1; bounded labels |

### kn-cli and docs

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **`kelta approve --digest <digest> -f <file>`** (kn-cli `src/commands/approve.ts`). It is a top-level command, so it cannot collide with a config type under `kelta config` (spec p5/20 D2). The file holds one plan request (JSON; `-` is stdin, read up to 32 MiB). The command: needs a session (spec p5/19); plans the request first and prints the plan as `apply` does (spec p5/20 C16); refuses a plan whose digest differs (`PLAN_CHANGED`, exit 5: the tenant moved, so the agent plans again); asks on a terminal (`--yes` skips it; off a terminal without `--yes` it is `CONFIRMATION_REQUIRED`, exit 2, before any request); then sends `POST /api/admin/config/approvals` with the request and `planDigest`. It prints the approval's expiry. A PAT profile is refused by the edge's `credential-issuance` tag and by core (spec p2/31 R50), printed as the server's error, exit 1. New CLI error code `PLAN_CHANGED` (5). Spec p5/20 C17's hint for `DESTRUCTIVE_NEEDS_SESSION` becomes `kelta approve --digest <digest> -f <file>`. | yes | C10 needs a client for a person that sends any plan request. `kn config approve` takes only a directory tree |
| C15 | **Authoring docs as resources.** kn-mcp's `docs/agents/` gains six topics, package data like spec p5/14 C15's. `configuration` covers the types C1 opens and what each grant means, item forms, natural keys and their separators, plan and apply, digests, destructive steps, approvals, `unwritable` reasons, both pointer bases (C4) and the deadline rule (C5). `views` covers `ui-views` definitions, record pages, `ui-slot-assignments` and `ui-routes`. Then `list-views`, `menus`, `flows` (the flow language of spec p3/02, triggers, and why a saved flow is inactive) and `packages` (export, the files form, bundles and their seed records, `seed_records`). Each doc names the config types it covers and points to `describe_config_type` for the schema: no doc copies a schema. `resources/templates/list` gains `kn://config-types/{type}` (`application/json`, the `describe_config_type` answer), read as the caller. A type the caller cannot read and an unknown one are both `-32002`. | yes | R1–R7 need authoring guidance; the reference's doc topics (`DocResourcesConfig.java`) were deferred here by spec p5/14 §4 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The `admin` server profile and its own URL | One endpoint; the config tools follow the caller's meet (C2, README design call 8) | `M/config/McpServerConfig.java:236-285` |
| One tool per kind and verb (`create_collection`, `add_field`, `apply_listview`, …) and today's names as aliases | C3: eight generic tools; no aliases (README design call 8) | `A/*.java` |
| `add_picklist_value`, `update_picklist_value`, `deactivate_picklist_value`, `create_unique_constraint` as tools of their own | Each edits one attribute of an item: `get_config_item`, edit, `plan_config`, and the plan shows the change | `A/PicklistValueApplier.java`, `CreateUniqueConstraintTool.java` |
| `create_layout` (already a deprecated alias of `apply_layout`) | A layout is a `ui-views` item (spec p2/34) | inventory `mcp.admin-ui-tools` notes |
| `apply_dashboard`, `validate_dashboard`, `dashboard_data` | `analytics.dashboards` is a `drop` row; a view's validation is spec p2/29's route | inventory `analytics.dashboards` |
| `import_api_spec`, `materialize_api_collection` | `mcp.admin-api-spec-tools` is `later` | inventory |
| Writes by id | Items are named by natural key (spec p2/31 R12) | `A/AdminLookups.java` |
| `conflictMode` (`skip`/`overwrite`) on the package apply | A plan is the diff, and a merge plan overwrites the items it names; the `keep-*` provenance rules are the bundle's (spec p2/36) | `A/ApplyMetadataTool.java:78-80` |
| `seed_records` through `POST /api/operations` in atomic batches | Atomic operations are `later` (spec p2/40 D9). C12 resolves every reference first, creates in order and reports what exists | `A/SeedRecordsTool.java` |

## 5. Open questions

Decided as recommended (Craig, 2026-11-19: "continue the plan and approve everything for me").

- **Q1. How does an agent make a destructive change?** (C10) *Recommendation:* the agent plans,
  the same person approves the digest with `kelta approve` on a signed-in session, and the agent
  applies. Approving needs no new screen. The alternatives: let `config.apply.destructive-by-pat`
  cover delegated tokens, which spec p5/01 C12 refuses (a stolen PAT would delete config through
  kn-mcp); or ship config tools that cannot delete. A shell screen to approve a pending digest is
  a later convenience. **Decided:** as recommended.
- **Q2. Which setup grants does kn-mcp ask for?** (C1) *Recommendation:* `VIEW_SETUP`,
  `CUSTOMIZE_APPLICATION` and `MANAGE_WORKFLOWS`. With them an agent may also change email
  template copy (`message-templates`), member quotas and the tenant's UI copy and themes: all of
  them are `CUSTOMIZE_APPLICATION` writes today, and C1 and the docs list them. Tenant settings
  stay refused (C7). `MANAGE_APPROVALS` (approval processes) and `MANAGE_GROUPS`/`MANAGE_SHARING`
  are left out until a slice needs them, and each would then be a visible consent widening.
  **Decided:** as recommended.

Design calls this spec makes, open to review:

- **D1. Generic tools, not per-type tools.** A tenant has 35 core config types plus module ones.
  Four tools per type would list 140 or more tools on every request, which costs every client's
  context, as spec p5/14 D1 found for collections. The types' schemas carry the shape on demand
  (`describe_config_type`, `kn://config-types/{type}`), the enums carry the tenant's types, and
  the engine's `422` names the pointer to fix.
- **D2. The plan request is the tool input.** One schema, kn-protocol's, serves kelta,
  `kn config` and kn-mcp. So the items form, trees and bundles arrive with no translation layer,
  and a contract change reaches the tool when kn-mcp is rebuilt.
- **D3. `seed_records` is ordered, not atomic.** Atomic batches wait for
  `core.query.atomic-operations`. Resolving every reference first and stopping at the first
  failure with the created ids keeps the reference's "nothing written on an unknown key", and
  makes a partial run recoverable. A bundle's seed records also commit after its config, and a
  failure there resumes on the next apply of the bundle (spec p2/36).
- **D4. Config reads by type permission for delegated callers only** (C6). An ordinary admin with
  `VIEW_SETUP` keeps spec p2/08's reads. Narrowing them is a separate product question nobody has
  asked; an agent's reach is the consent's, so it is narrowed here.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp-config.spec.ts` (`P5.15 kn-mcp
configuration tools › …`), as tenant A's admin through kn-mcp unless named otherwise. Unit and
integration tests are in the named directory.

| Rule | Test | Where |
|---|---|---|
| C1 | `› the upgrade's consent lists the three delegated setup grants` | acceptance |
| C2, C3 | `› an admin lists the eight config tools whose type enums name the tenant's types` | acceptance |
| C2 | `› as a Standard User › a member without VIEW_SETUP lists no config tool` | acceptance (member) |
| C2, C6 | `› a type the caller cannot write is in no write enum, and one it cannot read is in no read enum` | acceptance |
| C6 | `› the grant rows are readable through kn-mcp and never writable` (since spec p8/06 R3, R4 the meet holds `MANAGE_USERS` read-only, which meets the grant rows' `readPermission` for a read: `list_config_items {type: 'profile-system-permissions'}` answers them, and `plan_config`'s write enum leaves the type out) | acceptance |
| R1, C3 | `› list_config_types and describe_config_type answer the types and a schema` | acceptance |
| C3, C15 | `› list_config_items and get_config_item read an item by natural key, and a missing key is CONFIG_ITEM_NOT_FOUND` | acceptance |
| R2, R3, R4, C4, C5, C9 | `› plan_config of a collection, a field and a picklist writes nothing, and apply_config of its digest creates them via kn-mcp` | acceptance |
| C5 | `› get then plan of the same item is an empty plan` | acceptance |
| C5 | `› apply_config without planDigest is a tool error and a stale digest is PLAN_STALE` | acceptance |
| R5, R6, C7 | `› a validation rule, a list view, a menu and a view apply in one plan` | acceptance |
| R7, C9 | `› a flow applies inactive, and a flow planned active is unwritable` | acceptance |
| C4 | `› the engine's refusals reach the agent with their pointers` | acceptance |
| C6, C7 | `› a tenant setting is unwritable for the agent` (`setting-values` is in no write enum, so kn-mcp answers `INVALID_ARGUMENT` before any request; the server's `reason: "delegated"` is C7's kn-core test) | acceptance |
| C6, C8 | `› a type the consent does not open is unwritable before consent` (a delete of an existing `auth-methods` item is `INVALID_ARGUMENT` through kn-mcp, while the admin's own session plans it destructive; the server's `reason: "permission"` and the `422` before consent are C8's kn-core tests) | acceptance |
| C10, C14 | `› a delete is DESTRUCTIVE_NEEDS_SESSION with the approve command, and applies after the person's approval` | acceptance (the approval sent with the admin's session, as `kelta approve` sends it) |
| C10 | `› an access step needs an approval` (a `collections.ownerScope` change) | acceptance |
| C11 | covered by every plan case above: tenant A holds tenant-made grant rows (the p5/14 cases' field grant, the fixtures' profiles) | acceptance |
| R8, C3 | `› export_config answers a selection, and its files plan empty` | acceptance |
| R9, C12 | `› seed_records resolves references by natural key and creates in order` | acceptance |
| R9, C12 | `› an unresolved reference writes nothing, and a failing record reports what was created` | acceptance |
| C15 | `› the configuration docs are resources, and a config type resource is the caller's` | acceptance |
| C6 | `› another tenant's item is not found through this tenant's endpoint` | acceptance (tenant B) |
| R11 | covered by the refusal cases above (spec p5/14 C13's shape) | acceptance |
| R10 | covered by the member case (C2) | acceptance |
| C1 | `kn_mcp::tests::version_files` (the new manifest, routes and package equal kn-protocol's), `route_table_only_grows`; `kn_core::tests::config_types_opened_by_kn_mcps_grants` (C1's list); `core_modules::plan::tests::delegated_setup_grants_are_setup_grade_and_bound` | kn-mcp, kn-core |
| C2 | `kn_mcp::catalog::tests::{config_tools_need_view_setup, write_tools_need_customize_application, enums_are_the_served_flags, a_types_failure_keeps_the_record_tools, types_read_sends_no_query, an_older_install_lists_no_config_tool}` | kn-mcp |
| C3 | `kn_mcp::catalog::tests::config_annotations`; `kn_mcp::tools::tests::{get_config_item_is_the_served_resource, get_config_item_deleted_is_404, get_config_item_missing_is_404}` | kn-mcp |
| C4 | `kn_mcp::catalog::tests::{write_schemas_are_self_contained, write_schemas_validate_like_the_protocols}` (no `$ref`, no top-level combinator; the same verdict as kn-protocol's schema on the p5/20 vectors); `kn_mcp::tools::tests::{files_and_items_together_is_invalid_argument, plan_request_is_sent_verbatim}` | kn-mcp |
| C5 | `kn_mcp::tools::tests::{apply_needs_plan_digest, timeout_detail_says_plan_again}`; the `413` over `maxBodyBytes` is spec p4/06 C13's, `kn_core::modules_it::route_calls::over_max_body_is_413` (unchanged); `kn_mcp::tools::tests::export_over_max_result_bytes` | kn-mcp, kn-core |
| C6 | `kn_core::authz_it::config_api::{a_delegated_read_needs_the_types_read_permission, the_graph_leaves_out_unreadable_types_for_a_delegated_caller, types_serve_readable_and_writable, a_session_caller_keeps_view_setup_reads}` | kn-core |
| C7 | `kn_core::authz_it::delegated::{a_delegated_setting_step_is_unwritable, a_delegated_apply_writes_a_view_on_the_meet, a_delegated_view_check_never_passes_one_sided}`; `core_authz::delegated::tests::one_refused_types_constant`; `core_authz::field_access::scans::apply_hooks_on_opened_types_read_the_pinned_principal` | kn-core |
| C8 | `core_config::plan::tests::unwritable_carries_its_reason`; `kn_core::authz_it::config_items::{item_not_writable_meta_has_reasons, writability_before_consent}`; kn-protocol `config-plan.v1` vectors (an `unwritable` entry with each reason) | kn-core, kn-protocol |
| C9 | `kn_core::authz_it::delegated::{a_delegated_plan_of_an_active_flow_is_unwritable, a_delegated_inactive_flow_applies, a_delegated_deactivation_is_destructive, a_delegated_apply_records_via}`; `core_authz::delegated::tests::draft_types_are_one_list`; `kn_core::audit_writer::it::a_delegated_apply_audits_actor_via` | kn-core |
| C10 | `kn_core::authz_it::delegated::{a_delegated_destructive_apply_needs_an_approval, destructive_by_pat_never_covers_delegated, an_approval_serves_only_its_approvers_agent, a_pat_apply_keeps_any_approval}`; `kn_mcp::tools::tests::destructive_needs_session_adds_the_approve_command` | kn-core, kn-mcp |
| C11 | `core_authz::config_plan::tests::{merge_visibility_covers_named_and_cascade_types, full_visibility_covers_the_tree}`; `kn_core::authz_it::delegated::a_delegated_merge_plan_ignores_unreadable_unnamed_types` | kn-core |
| C12 | `kn_mcp::tools::tests::{seed_resolves_before_writing, seed_ambiguous_reference, seed_stops_at_first_failure, seed_references_must_be_by_id_refs, seed_bound_is_the_setting}` | kn-mcp |
| C13 | `kn_mcp::tests::module_settings_parse` (with `max-seed-records`), `kn_mcp::metrics::tests::labels_are_bounded` | kn-mcp |
| C14 | `commands/approve.test.ts › plans first and shows the plan`, `› a changed digest is PLAN_CHANGED`, `› no terminal and no --yes sends nothing`, `› sends the request and planDigest`, `› stdin once and the 32 MiB cap`; `commands/config/plan.test.ts › DESTRUCTIVE_NEEDS_SESSION prints the kelta approve hint`; `errors.test.ts › PLAN_CHANGED exits 5`; `credentials/leaks.test.ts` gains `approve` | kn-cli |
| C15 | `kn_mcp::resources::tests::{index_equals_the_files, config_type_template_reads_as_the_caller}` | kn-mcp |

## 7. Contracts touched

- **kn-protocol `modules/kn-mcp/`**: `kn-module.json` (next minor version,
  `permissions.delegated.system`, C1), `package/module-settings.json` (`max-seed-records`, C13),
  the regenerated `kn-package.json` (`node kn-protocol/scripts/module-packages.mjs`).
- **`schemas/config/config-plan.v1.schema.json`**: `PlanAttributes.unwritable[]` gains `reason`
  (enum `setting`, `permission`, `delegated`, `activation-needs-session`; C8). `ApplyAttributes`
  (the `config-applies` resource) gains the `actorVia` relationship (C9). Vectors for each.
- **`openapi/core/config.yaml` and the `config-types` resource schema**: `readable` and `writable`
  per type (C6); the delegated `403` on the read routes.
- **`errors.yaml`**: no new server code. `ITEM_NOT_WRITABLE`'s `meta.items[].reason` (C8) and
  `DESTRUCTIVE_NEEDS_SESSION`'s description (C10's binding) are documented.
- **kn-cli `errors.ts`**: `PLAN_CHANGED` (5).

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the config tools in the package map, the reader and writer rules, the new
  docs.
- Spec p5/14's case `› tools/list lists seven tools …` now asserts that the seven record tools are
  present, not that they are the only ones: the admin's catalog also holds the config tools (this
  PR; slice 16 makes the same change).
- Spec p2/31 R11, R32, R49, R50 and spec p2/08's read API: a note naming C6, C8, C10, C11 (in the
  build PR). Spec p5/20 C17: the `kelta approve` hint (C14; in the build PR).
- kn-core `docs/authorization.md` → Delegated requests (C6, C7, C9, C10) and
  `docs/config-types.md` → Plan and apply, The read API.
- kn-cli `CLAUDE.md` and `README.md` (`approve`, `PLAN_CHANGED`).
- `acceptance/platform-modules/README.md`: the file table and the inventory table (this PR).
- Inventory rows `mcp.admin-schema-tools`, `mcp.admin-ui-tools`, `mcp.admin-flow-tools`,
  `mcp.admin-package-tools`: their `why` now says generic tools, no aliases (this PR); `built:`
  notes when they are built.
- This status line; `specs/p5/README.md` row 15.

## 9. Reviewer bot

Review of `cc8f0b22` (kelta-io/kn-dev#673): 8 blocking, 12 non-blocking. Each finding was checked
against the cited code or spec before it was answered.

| Finding | Disposition | Where |
|---|---|---|
| B1 `check_visibility` covers the whole tenant, so no delegated plan passes | Accepted. A merge plan's rule covers what it names and its cascade; `full` is unchanged | C11, §6 C11 |
| B2 the types route takes no page parameter | Accepted. One unparameterised read | C2, §6 C2 |
| B3 `unwritable` has no reason | Accepted. A contract change: `reason` on each entry and on `ITEM_NOT_WRITABLE`'s items; the cases assert it exactly | C8, §7, `mcp-config.spec.ts` |
| B4 the C6 case accepts `403` and has no cleanup | Accepted. The case plans a delete of an existing `auth-methods` item (read with `VIEW_SETUP`, written with `MANAGE_USERS`), so it writes nothing to clean up; the enums keep it from the server, so the exact reasons and the `422` before consent are kn-core tests | §6 C6–C8 |
| B5 the grants open more than C1 listed, `setting-values` included | Accepted. C1 lists every opened type, a kn-core test pins the set, `setting-values` is refused (C7 a), `message-templates` is in scope and in the docs (Q2) | C1, C7, Q2 |
| B6 config reads do not check the type's read permission | Accepted for delegated callers (D4); the types list serves `readable` and `writable` | C6, D4 |
| B7 a delegated apply records no `via` | Accepted | C9 c, §6 C9 |
| B8 the input schema's `$ref`s and combinators | Accepted. A self-contained generated copy; the one-of rule is kn-mcp's check; the read-only case asserts a non-empty enum first | C4, §6 C4 |
| N1 tool gate and write gate differ; `systemPermissions` is a map | Accepted | C2, Terms |
| N2 `MANAGE_LISTVIEWS` is not setup-grade and adds nothing | Accepted. Dropped | C1 |
| N3 an agent can switch off a live flow | Accepted. Deactivation is destructive | C9 b |
| N4 `get_config_item` hides `deleted` and renames members | Accepted. The served resource; `deleted` is `404` | C3 |
| N5 no natural-key separator | Accepted. The served document | C3 |
| N6 two pointer bases | Accepted as documented: `attributes` are the arguments, so both bases name the same members | C4, C15 |
| N7 a bundle is not atomic; reference codes | Accepted. Reworded; `SEED_REFERENCE_*` with `422` | C12, D3 |
| N8 approvals bind to no consumer | Accepted for delegated applies: only the approver's own agent consumes it; PAT applies unchanged | C10 |
| N9 `approve` collides with a type name; p5/20's hint | Accepted. `kelta approve` is top-level; p5/20 C17's hint changes in the build PR | C14, §8 |
| N10 `mcpVersionId` is ambiguous; consent untested black-box | Accepted. It uses the newest version; a case reads the upgrade's consent | `support/mcp.ts`, §6 C1 |
| N11 coverage: isolation, older install, access step, `413` | Accepted: a tenant B case, an access-step case, a unit test for an older install and for `RESULT_TOO_LARGE`; the `413` is the route proxy's existing test | §6 |
| N12 write enums offer types the agent cannot write | Accepted. The served `writable` flag | C2, C6 |

## 10. Departures (build, 2026-11-19)

Design calls the build made where the spec left a question open, and test-map paths that moved.

- **A fifth reason, `read-only`** (C8). The engine's own refusal (a package, platform or read-only
  row, spec p2/31 R7/R14) is `unwritable` and `ITEM_NOT_WRITABLE` with `reason: "read-only"`, so
  every entry has a reason. kn-protocol `config-plan.v1` `UnwritableReason` has five values.
- **`permission` is decided per step action** (C8) with `access::allowed` on the caller's grants
  (the meet for a delegated caller), object grants included: a create needs create, an update or
  reset edit, a replace or delete delete. A grant row of a platform profile is `permission` too.
- **A non-delegated caller reads every type** (C6): `readable` is true for a session or PAT
  caller, who keeps spec p2/08's `VIEW_SETUP` rule.
- **`field-types` is opened** (C1). `CUSTOMIZE_APPLICATION` writes a tenant's own `CUSTOM_` field
  types; `config_types_opened_by_kn_mcps_grants` found it, and C1, the manifest `description` and
  the `configuration` doc list it.
- **C7 (b) on the existing hooks.** The views and slot hooks decide on tenant data and the view
  ceilings pinned at admission; `author.rs` was the one apply hook on an opened type that read
  the raw profile, and it now reads the pinned meet (a delegated write without pinned evidence
  holds nothing). `run_as.rs` still compares the writer's own profile: it is exempt because a
  delegated flow is saved inactive (C9) and activation is the person's own write, which re-runs
  the run-as check on that person's profile. The scan test documents the exemption.
- **One refusal list per path** (C7 (c)). `delegated::REFUSED_TYPES` (`setting-values`) is
  refused on every path; `delegated::PROFILE_PROOF_TYPES` (`ui-views`, `ui-slot-assignments`) only
  on the record routes, whose writers' proofs read the caller's profile; `ui-routes` needed no
  record-route refusal.
- **`actorVia` names a `users` resource** (C9 (c)): the install's service principal, as
  `changedVia` does.
- **Audit events** (C9 (c)). A config apply emits no audit event of its own. The events its hooks
  emit carry `actor.via` from `Actor::User.via`, which spec p5/01 C18 stores and
  `audit_writer::it::a_delegated_event_stores_actor_via` tests. So
  `audit_writer::it::a_delegated_apply_audits_actor_via` is not a separate test: the apply's
  `via` is pinned by `authz_it::delegated::a_delegated_apply_records_via`.
- **Test paths.** `core_config::plan::tests::unwritable_carries_its_reason` is
  `core_authz::config_plan::tests::unwritable_carries_its_reason`: the reason is decided in
  core-authz, the pure planner has none. `compared_kinds` takes the plan's steps.
- **C9 (a) is checked at the plan and the apply** before any write: the step's expected row is
  active, so its apply is `422 ITEM_NOT_WRITABLE`, not a refusal at a pointer inside the write.
- **kn-cli** (C14): `PLAN_CHANGED` uses the shared conflict exit `5` and prints the new digest,
  not the plan; `kelta approve` sets `requiresSession` and does not refuse a PAT on the client.
- **C4, schemas in code.** The write tools' input schemas are dereferenced from the embedded
  kn-protocol contract once per process (`config_schema.rs`, read through the link
  `kn-mcp/crates/kn-mcp/schemas`), not generated at build time; the type enums are written per
  request. `write_schemas_validate_like_the_protocols` checks the dereferenced copy plus kn-mcp's
  form check gives kn-protocol's verdict on the p5/20 vectors and file, bundle and export cases.
  `export_config` loses its "no roots, no closure" combinator; kn-mcp checks it
  (`INVALID_ARGUMENT` at `/closure`).
- **C10, the approval hint** is `{digest, command, file, detail}`: `file` (`plan-request.json`)
  and `detail` (what to tell the person) beside the spec's `{digest, command}`; the platform's
  error stays unchanged.
- **C12, seed references.** A reference's collection must equal the field's `x-kn-ref.type`
  (`INVALID_ARGUMENT` at `/references/<field>`). A resolution failure reports every unresolved or
  ambiguous value at once, each at the first record that uses it, with `created: []` and
  `failed: null`.
- **C2, C13.** `export_config` is listed for every config writer and has no type enum.
  `kn_mcp_catalog_reads_total`'s outcomes are `ok` and `error`, emitted as
  `kn.mcp.catalog_reads` like the other instruments.
- **C15.** The views, list-views and menus docs describe each type broadly and send the agent to
  `describe_config_type` for its members, so no doc copies a schema.
- **A step the caller may not write is refused before any write** (C8). An apply whose caller
  lacks a type's write permission (for example `credentials` without `MANAGE_CREDENTIALS`, spec
  p3/05 C9) was `403 FORBIDDEN` from the write; it is now `unwritable` on the plan with reason
  `permission` and `422 ITEM_NOT_WRITABLE` at apply, before consent and before any write.
