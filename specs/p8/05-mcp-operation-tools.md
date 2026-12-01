# P8.05 — kn-mcp: generated operation tools

> **Status:** ⚪ Draft (extractor, 2026-12-01). **Security slice:** kn-mcp's crates are a security
> path whole (spec p5/14 C24), and C9 and C10 amend kn-core's module-host and authz paths, so Craig
> reviews this spec and the reviewer bot reads it before any code. Its code PRs never auto-merge
> (CLAUDE.md rule 10).
> **Depends on:** [p8/04](04-agent-parity-guard.md) (kelta-io/kn-dev#906, not merged when this was
> written; this spec is written against that branch's text at `docs/p8-04-agent-parity-guard`).
> **Repos:** kn-dev (`kn-mcp/`, `kn-protocol/`, `kn-core/`, `kn-files/`, `acceptance/platform-modules/`,
> `inventory/`) · **Extractor session:** the session that adds this file · **Implementer session:**
> a different session (CLAUDE.md → Spec workflow)
> **Reference:** none for the mechanism. Today's Kelta has 69 hand-written MCP tool classes
> (`kelta-mcp/src/main/java/io/kelta/mcp/tool/`), which show the jobs: record history, approval
> decisions, flow cancels, personal list views. Nothing there generates a tool. Every claim about
> kn-dev was checked at `cbccd6dc` (`main`) and p8/04's branch.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. Spec p5/14's rules
C8–C19 (transport, bearer tokens, per-request catalog, results, settings, limits, telemetry) bind
every tool this slice adds unless a rule here says otherwise. "Tag" is p8/04's `x-kn-agent`; "tier",
"agent path" and "agent surface" are p8/04's terms.

## 0. Why

ROADMAP line 267 says kn-mcp's tools are generated from metadata. Line 288 says everything is
agent-operable the day it exists. kn-mcp 1.4.0 has 22 hand-written tools: 7 record tools (p5/14),
8 config tools (p5/15) and 7 automation tools (p5/16), plus one tool per direct module action
(p5/16 C17). p8/04 tags every API operation with its agent path. This slice builds the generator
that turns `expose: tool` operations into MCP tools, and serves the read and write rows p8/04
assigns to p8/05. Once this ships, a new operation tagged `tool` becomes a tool on the next build,
with no hand-written code.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| Embedding a kn-protocol schema through a link and inlining every `$ref` once per process | `kn-mcp/crates/kn-mcp/src/config_schema.rs` (`inline`, `published`, `TOP_LEVEL_COMBINATORS`) | the generated tools' input schemas (C3) |
| The per-request catalog from `/api/me/permissions`, already the two-sided meet for a delegated request (spec p5/01 C11) | `catalog.rs`; `automation.rs` (flow tools gated on `MANAGE_WORKFLOWS`) | the gate (C4) |
| Tools generated from served data, bounded by a setting | `automation.rs:513` `action_tool` and `action_schema`, `max-action-tools` | the shape of a generated tool and its cap (C2, C7) |
| One argument check, one result shape, one size bound | `tools.rs:174` `call` and `run`, `sized`, `platform_error` | every generated call (C5) |
| Plan, digest, then the person's approval | p5/15 C5 and C10 (`tools.rs:188`: `apply_config` refuses without `planDigest`) | the boundary for `plan`-tier operations (C8) |
| The operations list with parameters and families | `kn-protocol/generated/jsonapi-operations.json`; p8/04 R6 `generated/agent-operations.json` | the generator's input (C1) |

### Terms

| Term | Meaning |
|---|---|
| operation tool | an MCP tool generated from one tagged OpenAPI operation (C2) |
| claimed operation | an operation a hand-written tool already serves; the closed map `CLAIMS` in kn-mcp names each one (C6) |
| gate | the permission a caller's meet must hold for an operation tool to be listed (C4) |
| toolset | a named group of operation tools that an install can switch off (C7) |

## 1. Scope

Inventory rows: `mcp.operation-tools` (new), `mcp.agent-parity` (p8/04's row: the p8/05 rows of its
table turn served).

kn-mcp lists one operation tool for each tagged operation that no hand-written tool claims and whose
tier is `read` or `write`, when the caller's meet passes the operation's gate. The rows served are the
p8/05 rows of p8/04's table, listed with their tools in C11:

- record history, versions, diff, revert and `_aggregate`;
- the config reads the config tools leave out: graph, dependants, dependencies, packaged item,
  state, applies, audit and git pushes;
- approvals get, decide, recall and cancel;
- flow-run cancel, aggregate, step and signal reads, and flow signals;
- documents, formula checks and view checks;
- `me/*`: the caller, list views, menus, setting values and settings;
- kn-files attachments, through its module route (C9).

New black-box cases are `acceptance/platform-modules/tests/mcp-operations.spec.ts`
(`forSlice('p8/05')`). No earlier gate suite moves. The 22 hand-written tools are unchanged (C6).

Not in this slice:
- `plan`-tier operations (C8 → p8/06);
- system collections in the record tools' enums (p8/06);
- OAuth discovery (p8/07).

## 2. Behavior to keep

The jobs today's Kelta's tool classes do for an agent, and p8/04's audit found kn-mcp missing.

| # | Rule | Reference |
|---|---|---|
| R1 | An agent reads a record's history: the versions of a record and of a collection, one version, and the diff between two versions, each projected to what the caller may read. | `tool/user/GetRecordHistoryTool.java`; kn-protocol `records.yaml` `_history`, `_diff` |
| R2 | An agent reverts a record to a version as an ordinary update by the caller. | `records.yaml` `revertRecord` |
| R3 | An agent counts and measures records per group (`_aggregate`) instead of paging every row. | `records.yaml` `aggregateRecords` |
| R4 | An agent reads one approval request or assignment, and as the approver approves or rejects an assignment; as the submitter it recalls a request. | `tool/user/ApproveRecordTool.java`; `approvals.yaml` |
| R5 | An agent cancels a flow run that has not ended, sends a signal to a waiting run, and reads a run's signals and steps. | `tool/admin/CancelFlowRunTool.java`; `flow-runs.yaml` |
| R6 | An agent generates, lists and reads a record's documents, and checks a formula, a view definition or a document template without saving. | `documents.yaml`, `formulas.yaml`, `views.yaml` |
| R7 | An agent reads and changes the caller's own UI state: saved list views, favorites menu, own setting values. | `me` routes in `ui.yaml`, `settings.yaml` |
| R8 | An agent lists, reads and deletes the attachments of a record it can read. | `tool/user/ListAttachmentsTool.java`; `openapi/modules/kn-files.yaml` |
| R9 | Everything is done as the caller: what the caller cannot do, the tool cannot do, and audit shows the caller via kn-mcp. | spec p5/14 R6, C14 |

## 3. Deliberate changes

### The generator

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The contract input: `generated/agent-tools.json`.** kn-protocol's `scripts/agent-surface.mjs` (p8/04 R9) also writes `kn-protocol/generated/agent-tools.json`, and `--check` fails when it is stale. It lists every operation tagged `expose` `tool`, `records` or `config` (p8/04 R2) with any tier: `operationId`, `server` (`/{tenantSlug}` or a module route base, `/{tenantSlug}/modules/kn-files`), `method`, `path`, `tag` (the `x-kn-agent` object as written), `summary`, `description` (cut at 1000 characters), the parameters (`name`, `in`, `required`, `schema`), the request body's media type and schema, the success status and the success media type (JSON:API or the `x-kn-file-representations` type). Every `$ref` stays a `$ref`, and every schema it reaches is copied under the file's `components`, keyed by its source file and pointer, so the file is the only input. kn-mcp embeds it with `include_str!` through a link, `kn-mcp/crates/kn-mcp/agent` → `kn-protocol/generated/` (`monorepo/symlinks.txt`). There is no YAML parser in kn-mcp and nothing is read at run time. | no | Rule 9: generated contracts are written into kn-protocol and diffed in the same PR. The script already walks every tagged operation (p8/04 R9), so one walk feeds both the surface and the tools |
| C2 | **One tool per operation, named from its `operationId`.** The name is the `operationId` in snake_case (`listRecordVersions` → `list_record_versions`). `title` is the `summary` (at most 200 characters); `description` is the summary, then the cut description, then one line naming the tier ("Reads only." / "Changes data as you."). Annotations follow the tier and method:<br>• `read`: `readOnlyHint: true`, `idempotentHint: true`;<br>• `write` `PATCH` or `DELETE`: `destructiveHint: true`, `idempotentHint` true for `PATCH`;<br>• `write` `POST`: `destructiveHint: false`, `idempotentHint: false`.<br>Every tool has `openWorldHint: false`. kn-protocol's script refuses an `operationId` whose snake_case form equals another one, or equals a hand-written tool's name (`kn-mcp/tools.json`, C6). | yes | MCP's snake_case convention (spec p5/14 C12). The `operationId` is unique by OpenAPI rule, so the name needs no second registry |
| C3 | **The input schema comes from the parameters and the body**, inlined by `config_schema.rs`'s `inline`, moved into a module `schema_deref.rs` that takes a document set: the three config schemas and `agent-tools.json`'s `components`. It is built once per process. The schema is JSON Schema 2020-12 with `additionalProperties: false`, and its members are:<br>• each **path parameter** as a required property of its name;<br>• each **plain query parameter** (no family) as an optional property;<br>• the JSON:API families as one member each, from the operation's `familyParameters` (p2/40): `filter` an object whose keys are the listed `filter[…]` names, `sort` an array of strings, `fields` an array of field names, `include` an array of paths, `page` `{number?, size?}`;<br>• a JSON:API body as `attributes` (the body's `data.attributes` schema) and `relationships` (each relationship's value a UUID, an array of UUIDs for a to-many, or `null`). kn-mcp builds the linkage `{data: {type, id}}` from the schema's `type` `const`. A body whose `data.type` is not a `const` adds a required `type` argument with its `enum`.<br>The published copy drops top-level combinators, as C4 of p5/15 does. A generated tool that needs one checks it locally and answers `INVALID_ARGUMENT`. No generated schema keeps a `$ref`; a unit test walks every generated tool to check that. | yes | Not every MCP client resolves a `$ref` or a top-level combinator (spec p5/15 C4). One dereferencer for every contract schema kn-mcp publishes |
| C4 | **The gate, as data in the tag.** This amends p8/04 R2. `x-kn-agent` gains an optional member `gate`: `{system: <permission>}`, or `{collection: <name>, action: read \| create \| edit \| delete}`, or both (both must hold). The lint (p8/04 R1) refuses an `expose: tool` operation whose `x-kn-caller` is `admin` and that has no `gate`. kn-mcp lists an operation tool for a caller only when the meet from `/api/me/permissions` (already read per request, spec p5/14 C11) holds the gate: `systemPermissions[<p>] === true`, or `objectPermissions[<collection>][<action>]`, where a missing entry reads as allowed (spec p5/14 design call 10). An operation with no gate is listed for every caller who reaches kn-mcp: personal routes (`me/*`) and routes scoped by participants (approvals). **Records family:** a records-family operation with a `{collection}` path parameter (the `_history`, `_diff`, `_aggregate`, `_revert` tools) gets a `collection` `enum` built as spec p5/14 C11 builds it. Read tiers use the readable collections, and `revert_record` uses those the caller may `edit`. A tool whose enum would be empty is left out. The gate never widens anything: a listed tool's call is still decided by the platform, and its `403` is a tool error (spec p5/14 C13). The gate only keeps the catalog from listing a tool that always answers `403` (spec p5/15 C2's rule). | yes | Rule 1: the permission an operation needs is data beside the operation, not a table in kn-mcp. Today it is only prose in each description ("Needs `CUSTOMIZE_APPLICATION`") |
| C5 | **One call path.** A generated call:<br>1. checks its arguments against the generated schema (spec p5/14 C13 `INVALID_ARGUMENT` at the argument pointer);<br>2. builds one request: path parameters percent-encoded into the path; `filter`, `sort`, `fields`, `include` and `page` sent as their JSON:API parameters (spec p5/14 C12's translation, shared code); the body sent as `{data: {type, attributes, relationships}}` with the JSON:API media type;<br>3. sends it through `platform::Api` with the delegated token and the route deadline (spec p5/14 C18).<br>The result is spec p5/14 C13's:<br>• a JSON:API document as `structuredContent` and text;<br>• `204` as `{done: {operation, id?}}`;<br>• a non-JSON success (a PDF, attachment bytes) as one MCP `resource` content item: `blob` base64, its `mimeType`, a `uri` of `kn://operations/<operationId>/<id>`, and `structuredContent` `{mediaType, bytes}`;<br>• anything over `max-result-bytes` as `RESULT_TOO_LARGE`, whose detail asks for `fields` or a smaller `page.size`.<br>A redirect is never followed (spec p4/10 C24). | yes | Same results as every other tool. Bytes bounded like JSON |
| C6 | **The 22 hand-written tools stay, and claim their operations.** kn-mcp holds the closed map `CLAIMS`: hand-written tool → the `operationId`s it serves:<br>• `list_collections` → `listCollectionDefinitions`;<br>• `describe_collection` → `getCollectionDefinition`;<br>• the five record CRUD tools → `listRecords`, `getRecord`, `createRecord`, `patchRecord`, `deleteRecord`;<br>• `list_config_types` → `listConfigTypes`, `describe_config_type` → `getConfigType`, `list_config_items` and `get_config_item` → `listConfigItems`;<br>• `plan_config` → `planConfigTree`, `apply_config` → `applyConfigTree`, `export_config` → `exportConfigTree`;<br>• `run_flow` → `createFlowRun`, `get_flow_run` → `getFlowRun` and `listFlowRunSteps`, `list_flow_runs` → `listFlowRuns`;<br>• `submit_for_approval` → `createApprovalRequest`, `list_approvals` → `listApprovalRequests` and `listApprovalAssignments`;<br>• `search` → `search`.<br>`seed_records` and `describe_flow` claim nothing: they compose records calls. A claimed operation gets no operation tool. The kn-mcp test `every_tagged_operation_has_one_tool` reads `agent-tools.json` and fails when a `tool`, `records` or `config` operation of tier `read` or `write` is neither claimed nor generated, or is both. kn-mcp writes `kn-mcp/tools.json` (every hand-written name, checked by the same test) for C2's collision check. A new hand-written tool needs a spec row that says what it adds over the generated one. | yes (none changes) | Each hand-written tool adds something the operation alone cannot: an enum from the catalog read, a wait, a pairing check, the plan digest. Their names are in clients' prompts and in three acceptance suites. Replacing `get_flow_run` with a generated `get_flow_run` would lose its `steps` merge for nothing |
| C7 | **Toolsets and the count bound** (D1).<br>• `x-kn-agent` gains `toolset` (this amends p8/04 R2 too), required on `expose: tool`. Its value is a name from the closed list `kn-protocol/schemas/agent/toolsets.json`, each entry with a `title` and `description`. The records and config families are the toolsets `records` and `config`.<br>• This slice's toolsets are `records`, `config`, `approvals`, `flows`, `documents`, `checks`, `me` and `files`.<br>• Two new module settings: `operation-toolsets` (an array of toolset names; default every toolset; `[]` lists no operation tool), and `max-operation-tools` (0–200, default 100). Past that bound the catalog keeps tools in the toolset list's order, then by name, and the instructions say the list was cut.<br>• The test `admin_catalog_fits_the_budget` builds the catalog of a caller holding every gate and fails when hand-written plus generated tools exceed 120. A slice that grows the surface past it raises the budget in its spec, or groups tools.<br>• `tools/list` orders the hand-written tools first, then operation tools by toolset and name. | yes (install settings) | p5/14 D1 rejected a 500-tool list. This slice's admin catalog is about 85 tools, and a member's about 50 (C11). The budget makes growth a reviewed decision. Rule 1: a tenant trims its catalog without a deploy |
| C8 | **A `plan`-tier operation gets no operation tool here** (D2). The generator skips `tier: plan` and records each skipped operation in the surface as "→ p8/06". p8/06 designs the platform's approval of one operation request, which p5/15 C10 has only for config applies. In the p8/05 files, that leaves out `createConfigGitPush` and `createConfigItemReset`; spec p5/01 already refuses a delegated git push. `approveConfigPlan` is the person's attestation and gets no tool at all (§5 Q4). Unit test: `kn_mcp::operations::tests::plan_tier_is_never_generated`. | yes | An agent must never reach a `plan` operation's effect without a person's approval (D-A). In kn-mcp the only safe default is no tool, until the platform enforces the approval |

### The rows this slice serves

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **kn-files attachments through a delegated module route** (amends spec p5/01 C12; §5 Q2). Today a module route is `403` to a delegated token at the edge and in core, "so a module never makes another module act for the user". Change: a module route may declare `delegatedCallers: true` in `module-routes.v1`, and an install may consent to it with `permissions.delegated.moduleRoutes: [{module, routes: [<key>]}]`. That entry shows in consent as "This module may call <module>'s <routes> as each signed-in caller". The edge and core admit a delegated token on such a route only when both hold. Core forwards the route call with the delegated token as `Kn-Access-Token` (spec p5/01 C10's acting-route path), and the target module's record-access check (`POST /internal/modules/record-access`) is decided two-sided, as any delegated request. The entry's consent covers the routes' own `permission` (`KN_FILES__USE`) on the delegation side, so the meet holds it exactly when the caller does. kn-files declares it on `attachments`, `attachment` and `content`. Its tools are `list_attachments`, `get_attachment`, `delete_attachment` and `get_attachment_content` (a blob, C5). Uploads and links stay out (§5 Q2): `createAttachment`, `completeAttachment` and `createAttachmentDownloadLink` answer a presigned link, a bearer capability (kn-files.yaml), and D-A keeps tokens human-only. p8/04's tags for those three become `never` `secret`. | yes (consent; module routes) | The job is "see a record's files" (R8). Opting in per route, and consenting per install, keeps p5/01 C12's guarantee for every module that does not ask |
| C10 | **kn-mcp's manifest** (a new version, 1.5.0; amends p5/16 C8). `permissions.delegated.system` gains `GENERATE_DOCUMENTS` (delegation-grantable): it opens `generate_document` and `list_documents`. `delegated.moduleRoutes` gains `kn-files` `[attachments, attachment, content]` (C9). The consent disclosure for approvals changes from "submit, read and answer approvals" to name deciding: "This module can submit, read, recall and decide approvals assigned to each caller, as that caller." `DELETE_DOCUMENTS` and `BULK_RECORD_JOBS` are not delegation-grantable (spec p6/12 C34, p6/09 C4), so the meet never holds them. `delete_document`, `create_bulk_job` and `list_bulk_job_results` are generated but never listed (§5 Q1). The `me/*` routes and approvals need no grant, as the build confirms (spec p5/01 lists the raw-SQL paths that refuse a delegated request, `setting-values` among them). A build that finds a further grant, or a refusal, amends this list in its PR, never the code alone (spec p5/14 C6's rule). | yes (consent at upgrade) | Every grant named with its reason. The upgrade shows the widening to the admin (spec p4/03 C25) |
| C11 | **The tools, by toolset** (gate in brackets; ✗ = never listed under C10's grants):<br>• `records`: `aggregate_records`, `list_collection_versions`, `list_record_versions`, `get_record_version`, `diff_record_versions` (readable enum); `revert_record` (edit enum).<br>• `config` [`VIEW_SETUP`]: `get_config_graph`, `list_config_item_dependants`, `list_config_item_dependencies`, `get_packaged_config_item`, `get_config_state`, `list_config_applies`, `get_config_apply`, `list_config_audit_entries`, `get_config_audit_entry`, `list_config_git_pushes`, `get_config_git_push`.<br>• `approvals`: `get_approval_request`, `get_approval_assignment`, `decide_approval_assignment`, `update_approval_request` (no gate: participants scope, p3/11 C13).<br>• `flows` [`MANAGE_WORKFLOWS`]: `cancel_flow_run`, `aggregate_flow_runs`, `get_flow_run_step`, `list_flow_run_signals`, `list_flow_signals`, `get_flow_signal`, `create_flow_signal`.<br>• `documents`: `list_document_template_options`, `list_documents`, `get_document`, `get_document_page`, `update_document`, `generate_document` [`GENERATE_DOCUMENTS`]; `delete_document` [`DELETE_DOCUMENTS`] ✗.<br>• `checks` [`CUSTOMIZE_APPLICATION`]: `create_formula_check`, `create_ui_view_validation`, `preview_document`; `render_ui_view` (no gate).<br>• `me`: `get_me`, `get_my_permissions`, `list_my_settings`, `get_my_setting`, and the five list-view, five menu and five setting-value tools (`list_own_list_views` … `delete_own_setting_value`).<br>• `files` [`KN_FILES__USE`]: C9's four.<br>• bulk jobs [`BULK_RECORD_JOBS`] ✗ (toolset `records`).<br>The gates are written into the tags by this slice's PR, read from each operation's description. A tag that does not fit is raised in the PR. | yes | The p8/05 rows of p8/04's table. Retrying a flow run stays closed to a delegated request (p5/16 C8 `delegatedRetry`): p8/04's table names "PATCH (cancel, retry)", but a retry is a `POST` with `retryOf`, served by `run_flow`'s operation and refused there. This PR fixes p8/04's row |
| C12 | **Docs, instructions, telemetry.**<br>• `docs/agents/` gains the topic `operations`. It covers how generated tools are named, their arguments (path parameters, families, `attributes` and `relationships`), bytes as blobs, toolsets, the cut list, and that a decision on an approval is the caller's own (C10).<br>• `instructions.md` gains one sentence: tools named after API operations act exactly as that operation does for you.<br>• Metrics: `tool` in `kn_mcp_tool_calls_total` and `kn_mcp_tool_call_duration_seconds` is a hand-written name, `module_action`, or the toolset name prefixed `operation:` (`operation:records`). That keeps the label set closed, as spec p5/16 C19 does.<br>• A span records the `operationId`. | yes (docs); no (metrics) | Bounded labels; docs are package data (spec p5/14 C15) |

### Design calls

- **D1. Toolsets and a budget, not per-collection or per-operation grouping.** Folding each
  resource's CRUD into one tool with an `operation` argument would shorten the list. It would also
  turn five typed schemas into one loose schema, and the model would lose the operation's own
  description. Toolsets keep one typed tool per operation. They let a tenant drop whole groups, and
  the budget test makes every growth past 120 a spec decision. MCP's `listChanged` cannot help: the
  server is stateless (spec p5/14 C9).
- **D2. Plan tier waits for p8/06.** A safe generic plan needs the platform to bind a person's
  approval to one exact request and consume it in the operation's own transaction, in core, in
  kn-identity and in kn-notify. That is p8/06's job, since nearly every `plan` operation is admin.
  A `plan` tool in kn-mcp alone would make kn-mcp the gate. The platform must be the gate, so
  kn-mcp lists none until then.
- **D3. Generated in kn-protocol, dereferenced in kn-mcp.** kn-protocol's script writes the
  operations and their schemas as JSON, the same walk that writes the surface. kn-mcp reuses its
  config-schema inliner. Neither side hand-keeps a list of operations.
- **D4. The claim map lives in kn-mcp.** Only kn-mcp knows which operation a hand-written tool
  serves. The test that every operation has exactly one tool lives there too.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Today's per-concern tool classes, one class per job | Generated from the tags (C2), as ROADMAP line 267 says | `kelta-mcp/src/main/java/io/kelta/mcp/tool/` |
| An upload tool (`createAttachment`, `completeAttachment`) and download links | They answer presigned links, bearer capabilities that D-A keeps out of an agent's context (§5 Q2) | `openapi/modules/kn-files.yaml` → Access |
| A flow-run retry tool | A delegated retry acts as the original run's actor; refused by design | spec p5/16 C8 |
| Per-collection typed tools | spec p5/14 D1 | — |

## 5. Open questions

For Craig. Each has the extractor's recommendation.

- **Q1. Bulk jobs through an agent.** `BULK_RECORD_JOBS` is not delegation-grantable (p6/09 C4: "a
  file of ten thousand deletes is a different risk from one delete"). p8/04 tags bulk jobs `tool`.
  *Recommendation:* keep it non-delegable. The tools are generated but never listed, and
  `reports/agent-parity.md` shows the row as gated. If tenants ask, p8/06 can serve bulk-job create
  as a `plan`: the agent's dry run is the plan, and a person runs the job. The alternative makes the
  permission delegable now, against p6/09's reasoning.
- **Q2. kn-files through a delegated module route** (C9). *Recommendation:* yes, opt-in per route
  plus per-install consent, for list, get, delete and content only. Uploads come later, through a
  kn-files route that takes the bytes itself (no link in the model's context), if wanted. The
  alternative keeps p5/01 C12 whole, and agents then see no attachments.
- **Q3. Approval decisions by an agent.** p5/16 Q1 (decided) left decisions out, because an
  approval is a person's attestation. p8/04 tags `decideApprovalAssignment` `tool` `write`.
  *Recommendation:* serve it as tagged. The decision is the approver's own (the caller is the
  assignee), it is recorded with `via` kn-mcp (spec p5/01 C21), and the consent disclosure names
  it (C10). The alternative makes it `plan` and waits for p8/06.
- **Q4. `approveConfigPlan`'s tag.** p8/04 tags it `config` `plan`. An agent's tool for it would
  approve its own plan. *Recommendation:* retag it `never` with a new reason `attestation` (a
  person's approval of a digest). A new reason needs Craig (p8/04 R4). The alternative,
  `caller-credential`, stretches that reason's meaning.

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp-operations.spec.ts`
(`P8.05 kn-mcp operation tools › …`), as tenant A's admin unless marked member.

| Rule | Test | Where |
|---|---|---|
| C1 | `agent-surface › writes agent-tools with every tool, records and config operation and its components`; `--check` on a stale file fails | `kn-protocol/scripts/agent-surface.test.mjs` |
| C2 | `agent-surface › a snake_case collision with another operation or a hand-written tool fails` | same |
| C4 | `jsonapi-lint › agent › an admin tool operation without gate fails; an unknown gate member fails` | `kn-protocol/scripts/jsonapi-lint.test.mjs` |
| C7 | `jsonapi-lint › agent › a tool operation without toolset, or with an unlisted one, fails` | same |
| C2, C3 | `kn_mcp::operations::tests::{names_are_snake_case_operation_ids, annotations_follow_tier_and_method, schemas_have_no_ref, path_params_required, families_from_family_parameters, body_as_attributes_and_relationships, non_const_type_is_an_argument}` | kn-mcp |
| C3 | `kn_mcp::schema_deref::tests::{config_schemas_unchanged, operation_schemas_inline}` (the moved inliner gives the config tools the same schemas as before) | kn-mcp |
| C4 | `kn_mcp::operations::tests::{gate_system, gate_collection_action, no_gate_lists_for_everyone, records_enum_by_tier, empty_enum_drops_the_tool}` | kn-mcp |
| C5 | `kn_mcp::operations::tests::{request_from_arguments, no_content_is_done, binary_is_a_blob, blob_over_max_result_bytes, redirect_not_followed}` | kn-mcp |
| C6 | `kn_mcp::operations::tests::every_tagged_operation_has_one_tool`; `kn_mcp::tests::tools_json_is_current` | kn-mcp |
| C7 | `kn_mcp::operations::tests::{toolsets_setting_filters, max_operation_tools_cuts_in_order, zero_lists_none, admin_catalog_fits_the_budget}`; `kn_mcp::tests::module_settings_parse` | kn-mcp |
| C8 | `kn_mcp::operations::tests::plan_tier_is_never_generated` | kn-mcp |
| C4, C11 | `› an admin's catalog lists the operation tools after the 22, by toolset` | acceptance |
| C4, C11 | `› as a Standard User › the catalog has the me, approvals, records and documents tools and no config, flows or checks tool` | acceptance (member) |
| R1, C11 | `› list_record_versions and diff_record_versions read a record's history in the caller's view` | acceptance |
| R1, R9 | `› as a Standard User › a hidden field is absent from a version and its diff` | acceptance (member) |
| R2, R9 | `› revert_record writes the version as the caller via kn-mcp` | acceptance |
| R3 | `› aggregate_records counts per group` | acceptance |
| R4, C10 | `› as a Standard User › decide_approval_assignment approves the member's own assignment, recorded via kn-mcp` | acceptance (member) |
| R4 | `› decide_approval_assignment on another approver's assignment is a 403 tool error` | acceptance |
| R5 | `› cancel_flow_run cancels a waiting run and create_flow_signal resumes another` | acceptance |
| R6 | `› generate_document then get_document_page returns a blob; create_formula_check reports an invalid formula` | acceptance |
| R7 | `› as a Standard User › create_own_list_view and update_own_menu change only the member's rows` | acceptance (member) |
| R8, C9 | `› list_attachments and get_attachment_content read a record's file; a record the caller cannot read is not found` | acceptance |
| C9 | `› an uninstalled or unconsented module route is still 403 to a delegated token` | acceptance |
| C9 | `kn_routes::module::tests::delegated_callers_member`; `kn_core::module_routes::tests::{delegated_route_needs_route_and_consent, delegated_route_carries_the_delegated_token}`; `kn_edge_core::…::delegated_module_route_admitted_only_when_declared`; `core_modules::plan::tests::module_routes_consent_widens`; `kn_core::authz_it::delegated::record_access_is_two_sided` | kn-sdk-rust, kn-core, kn-edge |
| C10 | `kn_mcp::tests::version_files`; `› the install's consent shows GENERATE_DOCUMENTS and kn-files' routes` | kn-mcp; acceptance |
| C7 | `› operation-toolsets [] lists only the 22 and the action tools` (settings restored) | acceptance |
| C12 | `kn_mcp::resources::tests::index_equals_the_files`; `kn_mcp::metrics::tests::labels_are_bounded` (an operation tool is `operation:<toolset>`) | kn-mcp |

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/generated/agent-tools.json`; `kn-protocol/schemas/agent/toolsets.json`; `kn-mcp/crates/kn-mcp/agent` (link) |
| Changed | `kn-protocol/schemas/agent/agent-exposure.v1.schema.json` (`gate`, `toolset`; p8/04 R2); `kn-protocol/scripts/agent-surface.mjs`, `jsonapi-lint.mjs` and their tests; the tags of the C11 operations (`gate`, `toolset`) and kn-files' three upload and link operations (`never` `secret`); `config-plans.yaml` `approveConfigPlan` (Q4); `schemas/module/module-routes.v1` (`delegatedCallers`); `schemas/module/manifest.v2` (`permissions.delegated.moduleRoutes`); `schemas/modules/tenant-module-plan.v1` (the consent entry); `kn-protocol/modules/kn-mcp/` (manifest 1.5.0, `module-settings.json`); `kn-protocol/modules/kn-files/package/module-routes.json`; `monorepo/symlinks.txt` |

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the package map (`operations.rs`, `schema_deref.rs`, `tools.json`), the
  catalog order, the new settings and grants.
- `kn-mcp/docs/agents/operations.md` and `index.json`; `instructions.md`.
- `kn-protocol/README.md`: `agent-tools.json`, `toolsets.json`, `gate` and `toolset`.
- kn-core `docs/modules.md` (delegated module routes) and `docs/authorization.md` (C9).
- `specs/p5/01-delegated-tokens.md` C12 and `specs/p5/16-mcp-automation-tools.md` Q1: notes that
  this spec amends them.
- `specs/p8/04-agent-parity-guard.md`: the flow-runs row (C11), kn-files' three tags (C9) and R2's
  new members, in this slice's PR if #906 has merged; otherwise in #906.
- `inventory/features.yaml`: the new row `mcp.operation-tools`; `reports/agent-parity.md`
  regenerated.
- `acceptance/platform-modules/README.md`: the new suite.
- `specs/p8/README.md` row and this status line.
