# P8.05 — kn-mcp: generated operation tools

> **Status:** ✅ Built (implementer, 2026-12-01: every §6 rule outside C9 has a test; C9 and the
> `files` toolset built 2026-12-08 with p8/06 R7, on Craig's design call of §10 N1, and every C9 row
> of §6 has a test). §5 answered (extractor, 2026-12-01; revised the same day for the reviewer
> bot's findings on #908, §9; Craig answered Q1–Q4 as recommended, 2026-12-01). **Security slice:** kn-mcp's crates are a security path whole (spec p5/14 C24), and
> C9 and C10 amend kn-core's module-host and authz paths and kn-sdk-rust's platform client, so Craig
> **Amended by p8/41** ([kn-dev spec p8/41](41-mcp-small-tool-list.md), 2026-12-30): C2: a description is the operation's `about` when it has one (R13); C3: a schema keeps its `$defs`, checked whole and listed short (R1–R7); C5: a write whose answer is too large answers `omitted` (R20); C7 and D1: a toolset is on one address, `max-operation-tools` defaults to 200, and a byte budget bounds the list (R10–R12, R15, R30).
reviews this spec and its code PRs never auto-merge (CLAUDE.md rule 10).
> **Depends on:** [p8/04](04-agent-parity-guard.md) (the tags) and [p8/06](06-mcp-admin-read-plan.md)
> (its module-route consent R7, its permission rules R1–R4, its plan tools R18 and its Q5).
> **Repos:** kn-dev (`kn-mcp/`, `kn-protocol/`, `kn-core/`, `kn-sdk-rust/`, `kn-files/`,
> `acceptance/platform-modules/`, `inventory/`, `.github/`) · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow)
> **Reference:** none for the mechanism. Today's Kelta has 69 hand-written MCP tool classes
> (`kelta-mcp/src/main/java/io/kelta/mcp/tool/`), which show the jobs: record history, approval
> decisions, flow cancels, personal list views. Nothing there generates a tool. Every claim about
> kn-dev was checked at `8456197f` (`main`, with p8/04 and p8/06 merged).

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. Spec p5/14's rules
C8–C19 (transport, bearer tokens, per-request catalog, results, settings, limits, telemetry) bind
every tool this slice adds unless a rule here says otherwise. "Tag" is p8/04's `x-kn-agent`; "tier",
"agent path" and "agent surface" are p8/04's terms; "read-only set" and `agentTier` are p8/06's.

## 0. Why

ROADMAP line 267 says kn-mcp's tools are generated from metadata. Line 288 says everything is
agent-operable the day it exists. kn-mcp 1.4.0 has 22 hand-written tools: 7 record tools (p5/14),
8 config tools (p5/15) and 7 automation tools (p5/16), plus one tool per direct module action
(p5/16 C17). p8/04 tags every API operation with its agent path. This slice builds the generator
that turns tagged operations into MCP tools, and serves the read and write rows p8/04 assigns to
p8/05. Once this ships, an operation tagged `tool` in an enabled toolset becomes a tool on the next
build, with no hand-written code.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| Embedding a kn-protocol schema through a link and inlining every `$ref` once per process | `kn-mcp/crates/kn-mcp/src/config_schema.rs` (`inline`, `published`, `TOP_LEVEL_COMBINATORS`) | the generated tools' input schemas (C3) |
| The per-request catalog from `/api/me/permissions`, already the two-sided meet for a delegated request (spec p5/01 C11) | `catalog.rs`; `automation.rs` (flow tools gated on `MANAGE_WORKFLOWS`) | the gate (C4) |
| Tools generated from served data, bounded by a setting | `automation.rs:513` `action_tool` and `action_schema`, `max-action-tools` | the shape of a generated tool and its cap (C2, C7) |
| One argument check, one result shape, one size bound | `tools.rs:164` `call` and `run`, `sized`, `platform_error` | every generated call (C5) |
| Plan, digest, then the person's approval | p5/15 C5 and C10 (`tools.rs:189`: `apply_config` refuses without `planDigest`); p8/06 R8–R18 (operation plans) | the `plan` tier (C8) |
| A module route a delegated token may read | `delegatedCallers` and `moduleRoutes` (C9, with p8/06 R7) | kn-files' reads (C9) |
| The operations list with parameters and families | `kn-protocol/generated/jsonapi-operations.json`; p8/04 R6 `generated/agent-operations.json` | the generator's input (C1) |

### Terms

| Term | Meaning |
|---|---|
| operation tool | an MCP tool generated from one tagged OpenAPI operation (C2) |
| claimed operation | an operation a hand-written tool already serves; the closed map `CLAIMS` in kn-mcp names each one (C6) |
| gate | the permission a caller's meet must hold for an operation tool to be listed (C4) |
| toolset | a named group of operation tools. Only operations in a toolset are generated, and an install can switch a toolset off (C7) |

## 1. Scope

Inventory rows: `mcp.operation-tools` (new), `mcp.agent-parity` (p8/04's row: the p8/05 rows of its
table turn served).

kn-mcp lists one operation tool for each tagged operation in one of this slice's toolsets that no
hand-written tool claims, when its tier is `read` or `write` and the caller's meet passes its gate.
The rows served are the p8/05 rows of p8/04's table, listed with their tools in C11:

- record history, versions, diff, revert and `_aggregate`;
- the config reads the config tools leave out: graph, dependants, dependencies, packaged item,
  state, applies, audit and git pushes;
- approvals get, decide, recall and cancel;
- flow-run cancel, aggregate, step and signal reads, and flow signals;
- documents, formula checks and document previews;
- `me/*`: the caller, list views, menus, setting values and settings;
- kn-files attachments, read only, through its module route (C9).

New black-box cases are `acceptance/platform-modules/tests/mcp-operations.spec.ts`
(`forSlice('p8/05')`). No earlier gate suite moves. The 22 hand-written tools are unchanged (C6).

Not in this slice:
- the p8/06 rows (admin reads, kn-identity's issuer routes, kn-observability, plan-tier tools): they
  get their toolsets, their `server` and their plan branch in p8/06 (C1, C7, C8);
- system collections in the record tools' enums (p8/06 R6);
- attachment uploads, deletes and links (§5 Q2);
- OAuth discovery (p8/07).

## 2. Behavior to keep

The jobs today's Kelta's tool classes do for an agent, and p8/04's audit found kn-mcp missing.

| # | Rule | Reference |
|---|---|---|
| R1 | An agent reads a record's history: the versions of a record and of a collection, one version, and the diff between two versions, each projected to what the caller may read. | `tool/user/GetRecordHistoryTool.java`; kn-protocol `records.yaml` `_history`, `_diff` |
| R2 | An agent reverts a record to a version as an ordinary update by the caller, in a collection with a `DEFINED_VALUES` field. In any other data collection the operation is `404` (specs p2/30 § 4, p10/11 R32), and the tool's text says so. | `records.yaml` `revertRecord` |
| R3 | An agent counts and measures records per group (`_aggregate`) instead of paging every row. | `records.yaml` `aggregateRecords` |
| R4 | An agent reads one approval request or assignment, and as the approver approves or rejects an assignment; as the submitter it recalls a request. | `tool/user/ApproveRecordTool.java`; `approvals.yaml` |
| R5 | An agent cancels a flow run that has not ended, sends a signal to a waiting run, and reads a run's signals and steps. | `tool/admin/CancelFlowRunTool.java`; `flow-runs.yaml` |
| R6 | An agent generates, lists and reads a record's documents, and checks a formula or a document template without saving. | `documents.yaml`, `formulas.yaml` |
| R7 | An agent reads and changes the caller's own UI state: saved list views, favorites menu, own setting values. | `me` routes in `ui.yaml`, `settings.yaml` |
| R8 | An agent lists and reads the attachments of a record it can read. | `tool/user/ListAttachmentsTool.java`; `openapi/modules/kn-files.yaml` |
| R9 | Everything is done as the caller and within kn-mcp's consent: what either side cannot do, the tool cannot do, and audit shows the caller via kn-mcp. | spec p5/14 R6, C14; p5/01 C11 |

## 3. Deliberate changes

### The generator

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The contract input: `generated/agent-tools.json`.** kn-protocol's `scripts/agent-surface.mjs` (p8/04 R9) also writes `kn-protocol/generated/agent-tools.json`, and `--check` fails when it is stale. It lists every operation tagged `expose` `tool`, `records` or `config` (p8/04 R2) with any tier: `operationId`, `server`, `method`, `path`, `tag` (the `x-kn-agent` object as written), `summary`, `description` (cut at 1000 characters), the parameters (`name`, `in`, `required`, `schema`), the request body's media type and schema, the success status and the success media type (JSON:API, or the `x-kn-file-representations` type). Every `$ref` stays a `$ref`, and every schema it reaches is copied under the file's `components`, keyed by its source file and pointer, so the file is the only input. kn-mcp embeds it with `include_str!` through a link, `kn-mcp/crates/kn-mcp/agent` → `kn-protocol/generated/` (`monorepo/symlinks.txt`). There is no YAML parser in kn-mcp and nothing is read at run time. **Servers:** this slice's kn-mcp generates only operations whose `server` is `/{tenantSlug}` (paths under `/api/`) or a `GET` read of a module route of this tenant (`/{tenantSlug}/modules/<id>`) of a module whose routes kn-mcp's manifest consents to in `permissions.delegated.moduleRoutes` (C9). Any other server is never generated: the unit test `other_servers_are_never_generated` checks the kn-identity issuer base (`{issuer}`), which p8/06 R5 adds. | no | Rule 9: generated contracts are written into kn-protocol and diffed in the same PR. One walk feeds both the surface and the tools |
| C2 | **One tool per operation, named from its `operationId`.** The name is the `operationId` in snake_case (`listRecordVersions` → `list_record_versions`). `title` is the `summary` (at most 200 characters); `description` is the summary, then the cut description, then one line naming the tier ("Reads only." / "Changes data as you."). **Annotations:** `read` operations get `readOnlyHint: true` and `idempotentHint: true`. `write` operations get `readOnlyHint: false` and `destructiveHint` from the tag's new optional `destructive` boolean (C4). Without it, `PATCH` and `DELETE` are destructive and `POST` is not. `idempotentHint` is true for `PATCH` and false for `POST` and `DELETE` (a second delete is `404`, as for `delete_record`, spec p5/14 C12). Every tool has `openWorldHint: false`. **Collisions:** kn-protocol's script refuses two operations whose snake_case forms are equal. kn-mcp's test `generated_names_never_collide` refuses an *unclaimed* operation whose name equals a hand-written tool's or a module-action key. kn-protocol never reads kn-mcp. | yes | MCP's snake_case convention (spec p5/14 C12). The `operationId` is unique by OpenAPI rule. The name check against hand-written tools belongs where the hand-written names and the claims live (D4), and keeps kn-protocol upstream of kn-mcp in the affected set |
| C3 | **The input schema comes from the parameters and the body.** `config_schema.rs`'s `inline` moves into a module `schema_deref.rs` that takes a document set: the three config schemas and `agent-tools.json`'s `components`. Its output is built once per process. The schema is JSON Schema 2020-12 with `additionalProperties: false`, and its members are:<br>• each **path parameter** as a required property of its name;<br>• each **plain query parameter** (no family) as an optional property;<br>• the **JSON:API families** as one member each, from the operation's `familyParameters` (p2/40). `filter` is an object whose keys are the listed `filter[…]` names. `sort` is an array of strings, `fields` an array of field names, `include` an array of paths, and `page` is `{number?, size?}`. A templated family (`filter[{field}]`, `filter[{field}][{op}]`, `fields[{type}]`) is p5/14 C12's open `filter` object, sent with p5/14 C12's translation. A records-family tool (`aggregate_records`, …) reuses p5/14 C12's `filter`, `sort` and `fields` members and their descriptions exactly;<br>• a **JSON:API body** as `attributes` (the body's `data.attributes` schema) and `relationships`. Each relationship's value is a UUID, an array of UUIDs for a to-many, or `null`. kn-mcp builds the linkage `{data: {type, id}}` from the schema's `type` `const`. A body whose `data.type` is not a `const` adds a required `type` argument with its `enum`. `data` is found through an `allOf`: the members' `properties` are merged and their `required` lists are joined. A body that is a `oneOf` of two `data` shapes publishes both members' properties as optional, and kn-mcp checks the branch.<br>The published copy drops top-level combinators, as p5/15 C4 does. A generated tool that needs one checks it locally and answers `INVALID_ARGUMENT`. No generated schema keeps a `$ref`; a unit test walks every generated tool to check that. | yes | Not every MCP client resolves a `$ref` or a top-level combinator (spec p5/15 C4). One dereferencer for every contract schema kn-mcp publishes |
| C4 | **The gate and the hints, as data in the tag.** This amends p8/04 R2. `x-kn-agent` gains:<br>• **`gate`** (required on every operation with `expose` `tool`, `records` or `config`): `"none"`, `{system: <permission>}`, `{collection: <name>, action: read \| create \| edit \| delete}`, or both members (both must hold). `collection` may be the path template `"{collection}"`, meaning the operation's own `{collection}` path parameter.<br>• **`destructive`** (an optional boolean, only on `write`): it overrides C2's method default.<br>The lint (p8/04 R1) refuses a missing `gate` and an unknown permission name (checked against the permission catalogs, core's and each module package's). kn-mcp lists an operation tool for a caller only when the meet from `/api/me/permissions` (already read per request, spec p5/14 C11; read-only set included for a `read` operation, p8/06 R4) holds the gate. That means `systemPermissions[<p>] === true`, or `objectPermissions[<collection>][<action>]`, where a missing entry reads as allowed (spec p5/14 design call 10). `"none"` is listed for every caller who reaches kn-mcp: personal routes (`me/*`) and routes scoped by participants (approvals). **Collection gates:** a `"{collection}"` gate turns the tool's `collection` argument into an `enum` of the collections whose action the meet holds, built as spec p5/14 C11 builds its enums. So `revert_record` is `{collection: "{collection}", action: edit}` and the history tools are `read`, with no tool-name special case. A tool whose enum would be empty is left out. The gate never widens anything: the platform still decides each call, and its `403` is a tool error (spec p5/14 C13). The gate only keeps the catalog from listing a tool that always answers `403` (spec p5/15 C2's rule). | yes | Rule 1: the permission an operation needs, and whether it destroys data, is data beside the operation, not a table in kn-mcp. Today both are only prose in each description |
| C5 | **One call path, two answer kinds.** A generated call:<br>1. checks its arguments against the generated schema (spec p5/14 C13 `INVALID_ARGUMENT` at the argument pointer);<br>2. builds one request: path parameters percent-encoded into the path; `filter`, `sort`, `fields`, `include` and `page` sent as their JSON:API parameters (spec p5/14 C12's translation, shared code); the body sent as `{data: {type, attributes, relationships}}` with the JSON:API media type;<br>3. sends it through `platform::Api` with the delegated token and the route deadline (spec p5/14 C18).<br>**`platform::Api` gains two calls**, on two new `PlatformClient` methods in kn-sdk-rust `kn-module` (amends p4/10 C24 and p4/02 M13's token destination):<br>• `module_get(module, path, query)` sends the call's token to `{api_base}/{tenant_slug}/modules/<module><path>`, with `GET` only: there is no other method. A module id or path that breaks `request_path`'s rules (p8/06 R18) is refused before a request (`ClientError::Request`), and `request_path` still refuses `/modules`. Which routes a delegated token reaches is the platform's decision: the edge and core admit it only on the `GET` of a consented `delegatedCallers` route (C9).<br>• `module_bytes(module, path, query, max_bytes)` reads a non-JSON success, with `Accept: */*`. It refuses a `Content-Length` over the bound before it reads, and stops reading at the bound. The bound is `floor(max-result-bytes × 3 / 4)` raw bytes, so the base64 text never exceeds `max-result-bytes`. It returns the bytes and the answer's `Content-Type`.<br>**Results** are spec p5/14 C13's:<br>• a JSON:API document as `structuredContent` and text;<br>• `204` as `{done: {operation, id?}}`;<br>• a non-JSON success (attachment bytes) as one MCP embedded `resource` item: `blob` base64, `mimeType` the answer's `Content-Type` exactly (never a `contentType` attribute, a declared type or a file name, so a client cannot be steered into rendering sniffed HTML or SVG), `uri` `kn://operations/<operationId>/<id>`, and `structuredContent` `{mediaType, bytes}`. That `uri` is a label: `resources/read` of it answers `-32002`, like any URI kn-mcp does not serve;<br>• anything over the bound as `RESULT_TOO_LARGE`, whose detail asks for `fields` or a smaller `page.size` (for bytes: that the file is larger than the install's `max-result-bytes`). `sized` measures the serialized result, `content` included, not only `structuredContent`.<br>A redirect is never followed (spec p4/10 C24). | yes | Same results as every other tool. The token reaches only the destinations a rule names. Bytes are bounded like JSON and labeled by the server, not by the uploader |
| C6 | **The 22 hand-written tools stay, and claim their operations.** kn-mcp holds the closed map `CLAIMS`: hand-written tool → the `operationId`s it serves:<br>• `list_collections` → `listCollectionDefinitions`;<br>• `describe_collection` → `getCollectionDefinition`;<br>• the five record CRUD tools → `listRecords`, `getRecord`, `createRecord`, `patchRecord`, `deleteRecord`;<br>• `list_config_types` → `listConfigTypes`; `describe_config_type` → `getConfigType`; `list_config_items` and `get_config_item` → `listConfigItems`;<br>• `plan_config` → `planConfigTree`; `apply_config` → `applyConfigTree`; `export_config` → `exportConfigTree`;<br>• `run_flow` → `createFlowRun`; `get_flow_run` → `getFlowRun` and `listFlowRunSteps`; `list_flow_runs` → `listFlowRuns`;<br>• `submit_for_approval` → `createApprovalRequest`; `list_approvals` → `listApprovalRequests` and `listApprovalAssignments`;<br>• `search` → `search`;<br>• the module-action tools (`<module>.<key>`, p5/16 C17) → `listModuleActions`, `getModuleAction`, `createModuleActionCall`.<br>`seed_records` and `describe_flow` claim nothing: they compose records calls. A claimed operation gets no operation tool, so no generic `create_module_action_call` can bypass `max-action-tools` or the per-action listing. The kn-mcp test `every_tagged_operation_has_one_tool` reads `agent-tools.json` and fails when an operation of tier `read` or `write` in an enabled toolset is neither claimed nor generated, or is both. A new hand-written tool needs a spec row that says what it adds over the generated one. | yes (none changes) | Each hand-written tool adds something the operation alone cannot: an enum from the catalog read, a wait, a pairing check, the plan digest, one tool per action. Their names are in clients' prompts and in three acceptance suites |
| C7 | **Toolsets select what is generated, and bound the count** (D1).<br>• `x-kn-agent` gains `toolset` (amends p8/04 R2), allowed only on `expose` `tool`, `records` or `config`. Its value is a name from the closed list `kn-protocol/schemas/agent/toolsets.json`, each entry with a `title` and `description`.<br>• **Only an operation with a toolset is generated.** An operation without one is listed in the surface as unserved, with its slice. This slice's toolsets are `records`, `config`, `approvals`, `flows`, `documents`, `checks`, `me` and `files`. The p8/06 rows get their toolsets in p8/06's PR, so they cannot appear in kn-mcp before their authz and their plan branch do. The test `no_p8_06_operation_is_generated` checks the p8/06 rows of p8/04's table.<br>• Two new module settings: `operation-toolsets` (an array of toolset names; default every toolset; `[]` lists no operation tool) and `max-operation-tools` (0–200, default 100). Past that bound the catalog keeps tools in the toolset list's order, then by name, and the instructions say the list was cut.<br>• The test `admin_catalog_fits_the_budget` builds the catalog of a caller holding every gate, with `max-action-tools` at its default (50) filled. It fails when hand-written, action and operation tools together exceed 140. Today they come to about 130: 22, plus 50 actions, plus about 58 operation tools. A member's catalog is about 45, before action tools. A slice that grows the surface past the budget raises it in its spec, or groups tools.<br>• `tools/list` orders the hand-written tools first, then the action tools, then the operation tools by toolset and name. | yes (install settings) | p5/14 D1 rejected a 500-tool list. An explicit selector keeps each slice's tools behind its own spec. The budget makes growth a reviewed decision. Rule 1: a tenant trims its catalog without a deploy |
| C8 | **A `plan`-tier operation gets no tool from this slice.** The generator skips `tier: plan`. p8/06 R18 adds the plan branch to this generator: a plan-tier tool posts `/api/operation-plans` and never performs the operation (p8/06 A3). Until then no plan tool exists. The platform refuses a delegated plan-tier request anyway (p8/06 R8), so the skip is a second barrier, not the only one. Two checks are compiled into kn-mcp and hold after p8/06 too: an operation with `tier: plan` is never called directly, and an operation in one of p8/04 R11's security areas (`schemas/agent/security-areas.json`, embedded through the same link) with a tier other than `read` is never generated as a direct-call tool. Unit tests: `kn_mcp::operations::tests::{plan_tier_is_never_called, security_area_writes_are_never_generated}`. | yes | An agent must never reach a `plan` effect without a person's approval (D-A). The platform is the gate (p8/06 R8); kn-mcp's own refusal means a wrong tag alone cannot open one |

### The rows this slice serves

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **kn-files attachments, read only, through `delegatedCallers` routes** (with p8/06 R7; §5 Q2; Craig's design call, 2026-12-08, §10 N1).<br>• **Opt-in per route, `GET` only.** A module route may declare `delegatedCallers: true` when it is `auth: required`, `kind: http`, has no `actsFor`, and its methods contain `GET` (kn-protocol `module-routes.v1`; kn-routes checks the same). It admits a delegated token for the route's `GET` only. Every other method of the route, and every other module route, stays `403 FORBIDDEN` to a delegated token at the edge and in core, so a delegated `POST /attachments` (an upload, whose answer is a presigned link) is refused at the platform, not only in kn-mcp. A delegated request learns nothing of what is installed: a missing module or route is `403` too.<br>• **Consent per install.** The acting install consents to each route in `permissions.delegated.moduleRoutes` (`[{module, routes: [key…]}]`, manifest.v2), and the route's permission must also be in `delegated.system` (p8/06 Q5). Core reads the install's stored delegated grants (`installs::store::by_principal` of the assertion's `act`) and refuses a route they do not name. A route key added to `moduleRoutes`, or a route that newly declares `delegatedCallers`, is a plan widening. The consent shows `moduleRoutes` with its disclosure. kn-mcp's `moduleRoutes` is generated by `agent-grant.mjs` from the module-route reads in a toolset.<br>• **No token is forwarded.** Core calls the module as for any caller, with the module's own token. The module-call assertion's `caller` carries `sub` and, for a delegated call, the acting install in `caller.via` (`{type: module, userId}`, p5/16 C2's member). Core decides the route's permission two-sided (step 5: the caller's side and the install's delegation side, p5/01 C11). kn-files' parent check, `POST /internal/modules/record-access`, reads `caller.via` from the same signed assertion and decides two-sided, so kn-files cannot leave it out. A record the caller reads but kn-mcp's consent does not cover is `404`, as for any unreadable parent.<br>• **Audit.** kn-files' audit events of a delegated call carry `actor.via` (the install principal), so R9 holds for files.<br>• kn-files declares `delegatedCallers` on `attachments`, `attachment` and `content` (kn-files 1.2.0), and `KN_FILES__USE` becomes `delegationGrantable`. Its tools are `list_attachments`, `get_attachment` and `get_attachment_content` (a blob, C5).<br>• Out: `createAttachment`, `completeAttachment` and `createAttachmentDownloadLink` answer presigned links, bearer capabilities (kn-files.yaml → Access), which D-A keeps human-only; p8/04's tags for those three are `never` `secret`. `deleteAttachment` stays `tool` `write` with no toolset (§5 Q2). | yes (module routes; consent) | The job is "see a record's files" (R8). One opt-in for every delegated module route (p8/06 R7 uses it for kn-observability). Deciding the parent check on both sides from a signed claim, and never forwarding the token, keeps p5/01 C10's "one token per call" and C12's guarantee: kn-files never holds kn-mcp's grants |
| C10 | **kn-mcp's grant and consent** (a new version after p8/06's and p8/07's; amends p5/16 C8). If p8/06 R2's grant generator has landed, this slice adds these entries through it; otherwise by hand, and p8/06's generator must reproduce them.<br>• `permissions.delegated.system` gains `GENERATE_DOCUMENTS` (delegation-grantable) for `generate_document` and `list_document_template_options`.<br>• It gains `KN_FILES__USE` for the files tools. The kn-files package's `records/permissions.json` marks it `delegationGrantable: true`. Naming another module's permission in a manifest is p8/06 Q5's mechanism, so this depends on that answer.<br>• The consent disclosure for approvals changes from "submit, read and answer approvals" to "This module can submit, read, recall and decide approvals assigned to each caller, as that caller."<br>• The manifest `description`'s "setting-values, which an agent can never write" becomes "setting values other than the caller's own, which an agent can never write".<br>`DELETE_DOCUMENTS` and `BULK_RECORD_JOBS` are not delegation-grantable (spec p6/12 C34, p6/09 C4), so the meet never holds them, and bulk jobs get no toolset (§5 Q1). A build that finds a further grant, or a refusal, amends this list in its PR, never the code alone (spec p5/14 C6's rule). | yes (consent at upgrade) | Every grant named with its reason. The upgrade shows the widening to the admin (spec p4/03 C25) |
| C11 | **The tools, by toolset** (gate in brackets):<br>• `records` [`{collection: "{collection}", action: read}`]: `aggregate_records`, `list_collection_versions`, `list_record_versions`, `get_record_version`, `diff_record_versions`; `revert_record` [`… action: edit`, `destructive: true`].<br>• `config` [`VIEW_SETUP`]: `get_config_graph`, `list_config_item_dependants`, `list_config_item_dependencies`, `get_packaged_config_item`, `get_config_state`, `list_config_applies`, `get_config_apply`, `list_config_audit_entries`, `get_config_audit_entry`, `list_config_git_pushes`, `get_config_git_push`.<br>• `approvals` [none: participants scope, p3/11 C13]: `get_approval_request`, `get_approval_assignment`, `decide_approval_assignment`, `update_approval_request`.<br>• `flows`: `aggregate_flow_runs` [none: the generic aggregate's read scope decides]; `cancel_flow_run`, `get_flow_run_step`, `list_flow_run_signals`, `list_flow_signals`, `get_flow_signal`, `create_flow_signal` [`MANAGE_WORKFLOWS`; `create_flow_signal` `destructive: true`, since it resumes a run].<br>• `documents`: `list_documents`, `get_document`, `get_document_page` [none: the record's read decides]; `list_document_template_options`, `generate_document` [`GENERATE_DOCUMENTS`].<br>• `checks` [`CUSTOMIZE_APPLICATION`]: `create_formula_check`, `preview_document`.<br>• `me` [none]: `get_me`, `get_my_permissions`, `list_my_settings`, `get_my_setting`, and the five list-view, five menu and five setting-value tools (`list_own_list_views` … `delete_own_setting_value`).<br>• `files` [`KN_FILES__USE`]: C9's three.<br>**Not generated, because the platform refuses them to a delegated caller (or to everyone)**: `renderUiView` and `createUiViewValidation` (a view admission proves the caller's own profile, `core-authz/src/records.rs:524-527`; p5/01 C11), `updateDocument` ("Always refused", `documents.yaml:166`), `deleteDocument` (`DELETE_DOCUMENTS`), and the bulk-job operations. Their tags change per §5 Q4. The `me` setting-value tools are generated only if the build's delegated test passes (`setting-values` is in `REFUSED_TYPES` on the record routes, `core-authz/src/delegated.rs:47`). Otherwise they get Q4's tag too.<br>The gates are written into the tags by this slice's PR, read from each operation's description and checked by C4's lint. A tag that does not fit is raised in the PR. | yes | The p8/05 rows of p8/04's table. Retrying a flow run stays closed to a delegated request (p5/16 C8 `delegatedRetry`). p8/04's table says "PATCH (cancel, retry)", but a retry is a `POST` with `retryOf`, served by `run_flow`'s operation and refused there. This PR fixes p8/04's row |
| C12 | **Docs, instructions, telemetry, security paths.**<br>• `docs/agents/` gains the topic `operations`. It covers how generated tools are named, their arguments (path parameters, families, `attributes` and `relationships`), bytes as blobs and their bound, toolsets, the cut list, and that a decision on an approval is the caller's own (C10).<br>• `instructions.md` gains one sentence: tools named after API operations act exactly as that operation does for you.<br>• Metrics: `tool` in `kn_mcp_tool_calls_total` and `kn_mcp_tool_call_duration_seconds` is a hand-written name, `module_action`, or the toolset name prefixed `operation:` (`operation:records`). That keeps the label set closed, as spec p5/16 C19 does. A span records the `operationId`.<br>• **Rule 10.** The tags decide what an agent reaches, so `.github/security-paths.yaml` gains entries (spec p8/05, reason "decides which operations an agent may call, and how") for `/kn-protocol/generated/agent-operations.json`, `/kn-protocol/generated/agent-tools.json`, `/kn-protocol/schemas/agent/` and `/kn-protocol/modules/kn-mcp/`. Every tag change moves a generated file (its `--check`), so a retag cannot merge without Craig, while other contract edits stay unreviewed. `scripts/codeowners.py` regenerates CODEOWNERS. | yes (docs); no (metrics) | Bounded labels. Docs are package data (spec p5/14 C15). A retag from `plan` to `write` is a security change |

### Design calls

- **D1. Toolsets and a budget, not per-collection or per-operation grouping.** Folding each
  resource's CRUD into one tool with an `operation` argument would shorten the list. It would also
  turn five typed schemas into one loose schema, and the model would lose the operation's own
  description. Toolsets keep one typed tool per operation, let a tenant drop whole groups, and
  select what each slice exposes. The budget test makes every growth past 140 a spec decision. MCP's
  `listChanged` cannot help: the server is stateless (spec p5/14 C9).
- **D2. The plan branch is p8/06's.** p8/06 designs the operation plan and the platform's refusal
  of a delegated plan-tier request. This slice's generator leaves the branch out, and its compiled
  checks (C8) keep holding after p8/06 adds it.
- **D3. Generated in kn-protocol, dereferenced in kn-mcp.** kn-protocol's script writes the
  operations and their schemas as JSON, in the same walk that writes the surface. kn-mcp reuses its
  config-schema inliner. Neither side keeps a list of operations by hand.
- **D4. Claims and name checks live in kn-mcp.** Only kn-mcp knows which operation a hand-written
  tool serves, so the one-tool test and the check against hand-written names live there. kn-protocol
  checks operations against each other only.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Today's per-concern tool classes, one class per job | Generated from the tags (C2), as ROADMAP line 267 says | `kelta-mcp/src/main/java/io/kelta/mcp/tool/` |
| An upload tool (`createAttachment`, `completeAttachment`) and download links | They answer presigned links, bearer capabilities that D-A keeps out of an agent's context (§5 Q2) | `openapi/modules/kn-files.yaml` → Access |
| A flow-run retry tool | A delegated retry acts as the original run's actor; refused by design | spec p5/16 C8 |
| The document PDF (`downloadDocument`, `GET /api/documents/{id}/file`) | `x-kn-jsonapi: false`, so it is not in the operations list p8/04 tags. A later slice can tag the lint's non-JSON:API routes; `get_document_page` reads the pages meanwhile | `documents.yaml:199-203` |
| Per-collection typed tools | spec p5/14 D1 | — |

## 5. Open questions

For Craig. Each has the extractor's recommendation. Craig answered all four on 2026-12-01: "Accept all (Recommended)".

- **Q1. Bulk jobs through an agent.** `BULK_RECORD_JOBS` is not delegation-grantable (p6/09 C4: "a
  file of ten thousand deletes is a different risk from one delete"). p8/04 tags bulk jobs `tool`.
  *Recommendation:* keep the permission non-delegable, and give the bulk-job operations no toolset
  and Q4's tag. If tenants ask, a later slice can serve bulk-job create as a `plan` (p8/06): the
  agent's dry run is the plan, and a person runs the job. The alternative makes the permission
  delegable now, against p6/09's reasoning. **Decided (Craig, 2026-12-01): as recommended.**
- **Q2. kn-files beyond reads** (C9). *Recommendation:* reads only in this slice. A delegated
  delete would need a second per-method opt-in (`agentWrite`) and its consent. An upload needs a
  kn-files route that takes the bytes itself, so no presigned link reaches the model's context.
  Both can come later, if wanted. The alternative opens delete now, behind an `agentWrite: [DELETE]`
  opt-in. **Decided (Craig, 2026-12-01): as recommended.**
- **Q3. Agent decisions that stand for a person.** p5/16 Q1 (decided) left approval decisions out,
  because an approval is a person's attestation. It also named a fallback: a decision tool behind
  its own permission. p8/04 tags `decideApprovalAssignment` `tool` `write`. `create_flow_signal`
  raises the same question when the run waits for a person.
  *Recommendation:* serve both as tagged. The decision is the caller's own (the caller is the
  assignee), it is recorded with `via` kn-mcp (spec p5/01 C21), and the consent names it (C10).
  *Alternatives:* (a) p5/16's fallback, a delegation-grantable permission (for example
  `DECIDE_APPROVALS_BY_AGENT`) that the gate names, so a tenant opts in per profile; or (b) tag
  `decideApprovalAssignment` `plan`, so a person approves each decision through p8/06. **Decided (Craig, 2026-12-01): as recommended.**
- **Q4. A tag for operations the platform refuses to a delegated caller.** `renderUiView`,
  `createUiViewValidation`, `updateDocument`, `deleteDocument`, the bulk-job operations (and the
  `me` setting-value operations, if refused) fit none of p8/04 R4's `never` reasons. With
  `expose: tool` they would be tools that always answer `403`. *Recommendation:* add the reason
  `refused`: "the platform refuses this operation to a delegated caller, or to every caller". Its
  `detail` names the rule (p5/01 C11's profile proof, p6/12 C22, a non-delegable permission). Also
  tag `approveConfigPlan` `never` `human-approval`, the reason p8/06 Q3 proposes: p5/01 C12 already
  refuses a delegated config plan approval, so the tag matches the platform. **Decided (Craig, 2026-12-01): as recommended.**

## 6. Test map

Black-box cases are `acceptance/platform-modules/tests/mcp-operations.spec.ts`
(`P8.05 kn-mcp operation tools › …`), as tenant A's admin unless marked member.

| Rule | Test | Where |
|---|---|---|
| C1 | `agent-surface › writes agent-tools with every tool, records and config operation and its components`; `--check` on a stale file fails | `kn-protocol/scripts/agent-surface.test.mjs` |
| C1 | `kn_mcp::operations::tests::other_servers_are_never_generated` | kn-mcp |
| C2 | `agent-surface › two operations with one snake_case name fail`; `kn_mcp::operations::tests::generated_names_never_collide` | kn-protocol; kn-mcp |
| C4 | `jsonapi-lint › agent › a generated operation without gate fails; an unknown permission in a gate fails; destructive on a read fails` | `kn-protocol/scripts/jsonapi-lint.test.mjs` |
| C7 | `jsonapi-lint › agent › an unlisted toolset fails; a toolset on never fails` | same |
| C2, C3 | `kn_mcp::operations::tests::{names_are_snake_case_operation_ids, annotations_follow_tier_method_and_destructive, schemas_have_no_ref, path_params_required, families_from_family_parameters, templated_families_reuse_p5_14_filter, body_as_attributes_and_relationships, body_through_all_of, non_const_type_is_an_argument, reference_attributes_are_relationships}` | kn-mcp |
| C3 | `kn_mcp::schema_deref::tests::{config_schemas_unchanged, operation_schemas_inline}` (the moved inliner gives the config tools the same schemas as before) | kn-mcp |
| C4 | `kn_mcp::operations::tests::{gate_none, gate_system, gate_collection_action, collection_template_gate_is_an_enum, read_gate_counts_the_read_only_set, empty_enum_drops_the_tool}` | kn-mcp |
| C5 | `kn_mcp::operations::tests::{request_from_arguments, no_content_is_done, redirect_not_followed, binary_is_a_blob_with_the_answers_content_type, blob_uri_reads_32002, sized_counts_the_blob}` | kn-mcp |
| C5 | `kn_module::client::tests::{module_route_needs_get, module_route_refuses_other_methods, unlisted_module_path_refused, bytes_refuses_a_long_content_length, bytes_stops_at_the_bound, bytes_keeps_content_type}` | kn-sdk-rust |
| C6 | `kn_mcp::operations::tests::{every_tagged_operation_has_one_tool, module_action_operations_are_claimed}` | kn-mcp |
| C7 | `kn_mcp::operations::tests::{only_toolset_operations_are_generated, no_p8_06_operation_is_generated, toolsets_setting_filters, max_operation_tools_cuts_in_order, zero_lists_none, admin_catalog_fits_the_budget}`; `kn_mcp::tests::module_settings_parse` | kn-mcp |
| C8 | `kn_mcp::operations::tests::{plan_tier_is_never_called, security_area_writes_are_never_generated}` | kn-mcp |
| C4, C11 | `› an admin's catalog lists the operation tools after the hand-written and action tools, by toolset` | acceptance |
| C4, C11 | `› as a Standard User › the catalog has the me, approvals, records and documents tools and no config, flows or checks tool` | acceptance (member) |
| C11 | `› no refused operation is listed` (`render_ui_view`, `update_document`, `delete_document`, bulk jobs); `kn_core::authz_it::delegated::{a_delegated_view_render_is_denied, a_delegated_view_validation_is_denied}` | acceptance; kn-core |
| R1, C11 | `› list_record_versions and diff_record_versions read a record's history in the caller's view` | acceptance |
| R1, R9 | `› as a Standard User › a hidden field is absent from a version and its diff` | acceptance (member) |
| R2, R9 | `› revert_record writes the version as the caller via kn-mcp` | acceptance |
| R3 | `› aggregate_records counts per group` | acceptance |
| R4, C10 | `› as a Standard User › decide_approval_assignment approves the member's own assignment, recorded via kn-mcp` | acceptance (member) |
| R4 | `› decide_approval_assignment on another approver's assignment is a 403 tool error` | acceptance |
| R5 | `› cancel_flow_run cancels a waiting run and create_flow_signal resumes another` | acceptance |
| R6 | `› generate_document then get_document_page reads the page; create_formula_check reports an invalid formula` | acceptance |
| R7 | `› as a Standard User › create_own_list_view, update_own_menu and create_own_setting_value change only the member's rows` (or, if the build finds setting values refused, `› the setting-value tools are not listed`) | acceptance (member) |
| R8, C9 | `› list_attachments and get_attachment_content read a record's file, its mimeType the answer's Content-Type; a record the caller cannot read is not found` | acceptance |
| C9 | `› a delegated POST /attachments and DELETE /attachments/{id} are 403 at the platform` | acceptance |
| C9 | `kn_routes::module::tests::delegated_callers_admit_get_only` and the route vectors `delegated-callers*.json`; `kn_core::modules_it::route_calls::{delegated_get_on_delegated_callers_carries_via_not_the_token, delegated_post_on_delegated_callers_is_403, delegated_without_consent_is_403}`; `kn_edge_core::pipeline::tests::delegated_callers_admit_a_delegated_get_only`; `kn_core::authz_it::record_access::module_record_access_is_two_sided` (an install whose grant is narrower than the caller's: the parent is unreadable); `kn_files::api::it::delegated_call_audits_via`, `kn_files::api::tests::a_delegated_call_reaches_get_only` | kn-sdk-rust, kn-core, kn-edge, kn-files |
| C9 | `core_modules::installs::grants::tests::module_routes_are_stored_and_consented`; `core_modules::plan::tests::module_routes_widen`; `kn_mcp::operations::tests::{other_servers_are_never_generated, consented_module_reads_are_generated}`; `› kn-mcp's consent names KN_FILES__USE and kn-files' routes` | kn-core; kn-mcp; acceptance |
| C10 | `kn_mcp::tests::version_files`; `› the install's consent shows GENERATE_DOCUMENTS and the decide disclosure` | kn-mcp; acceptance |
| C7 | `› operation-toolsets [] lists only the hand-written and action tools` (settings restored) | acceptance |
| C12 | `kn_mcp::resources::tests::index_equals_the_files`; `kn_mcp::metrics::tests::labels_are_bounded` (an operation tool is `operation:<toolset>`); `scripts/codeowners.py --check` (the new security paths) | kn-mcp; kn-dev |

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/generated/agent-tools.json`; `kn-protocol/schemas/agent/toolsets.json`; `kn-mcp/crates/kn-mcp/agent` (link) |
| Changed | `kn-protocol/schemas/agent/agent-exposure.v1.schema.json` (`gate`, `toolset`, `destructive`, the reason `refused`; p8/04 R2, R4); `kn-protocol/scripts/agent-surface.mjs`, `jsonapi-lint.mjs` and their tests; the tags of the C11 operations, kn-files' three upload and link operations (`never` `secret`), the refused operations (§5 Q4) and `approveConfigPlan`; `schemas/module/module-routes.v1` and `schemas/internal/edge-route.v1` (`delegatedCallers`, C9) and their route vectors; `schemas/module/manifest.v2` (`permissions.delegated.moduleRoutes`); `kn-protocol/modules/kn-mcp/` (manifest, `module-settings.json`); `kn-protocol/modules/kn-files/` (`module-routes.json`, `records/permissions.json`, version); `kn-protocol/modules/kn-observability/` (the same, p8/06 R7). The module-call assertion and record-access are unchanged: `caller.via` already exists (p5/16 C2); `monorepo/symlinks.txt`; `.github/security-paths.yaml` |

## 8. Docs to update

- `kn-mcp/CLAUDE.md`: the package map (`operations.rs`, `schema_deref.rs`), the catalog order, the
  new settings and grants.
- `kn-mcp/docs/agents/operations.md` and `index.json`; `instructions.md`.
- kn-sdk-rust `crates/kn-module` docs: `module_get` and `module_bytes` (C5).
- `kn-protocol/README.md`: `agent-tools.json`, `toolsets.json`, `gate`, `toolset`, `destructive`.
- kn-core `docs/modules.md` (a delegated `delegatedCallers` call's `caller.via`) and
  `docs/authorization.md` (two-sided module record access).
- `kn-files/CLAUDE.md`: `delegatedCallers`, `via` in its audit.
- `specs/p5/01-delegated-tokens.md` C12, `specs/p5/16-mcp-automation-tools.md` Q1 and
  `specs/p8/06-mcp-admin-read-plan.md` R7: notes that this spec amends them.
- `specs/p8/04-agent-parity-guard.md`: the flow-runs row (C11), kn-files' tags (C9), R2's new
  members.
- `inventory/features.yaml`: the new row `mcp.operation-tools`; `reports/agent-parity.md`
  regenerated.
- `acceptance/platform-modules/README.md`: the new suite.
- `specs/p8/README.md` row and this status line.

## 9. Review answers

The reviewer bot reviewed `00d8859e` (kelta-io/kn-dev#908, comment 7321690255): 8 blocking, 12
non-blocking. Each finding was checked against the code at `8456197f` before it was answered.

| Finding | Disposition | Where |
|---|---|---|
| B1 the platform seam reaches only `/api/**` and reads JSON only; blobs unbounded | Accepted. Confirmed at `kn-module/src/client.rs:5`, `:28`, `:368`. Two new `PlatformClient` calls (`module_route` for `agentRead` `GET` only, built as `module_get` on `delegatedCallers`, §10 N1; `bytes` with a `Content-Length` check and a bound derived from `max-result-bytes`); `sized` counts `content`; kn-sdk-rust listed | C5, §6, §7, §8 |
| B2 forwarding the delegated token is a confused deputy; the record check is one-sided | Accepted. No token is forwarded (p8/06 R7). The assertion carries `caller.amr` and `caller.act`, kn-files passes `act` to record-access, core decides two-sided, kn-files audits `via` | C9, §6, §7 |
| B3 consent per route key admits a delegated `POST` | Accepted. `agentRead` (built as `delegatedCallers`, §10 N1) admits `GET` only, per method, at the edge and in core (amends p8/06 R7). Delete moved to Q2 | C9, §5 Q2, §6 |
| B4 `KN_FILES__USE` cannot reach the meet | Accepted. Confirmed: kn-files' `permissions.json` has no `delegationGrantable`. It becomes delegable and kn-mcp names it, through p8/06 Q5's mechanism; the implicit cover is gone | C10 |
| B5 the generator serves p8/06's rows and unreachable servers | Accepted. Only operations in a toolset are generated, and the p8/06 rows get theirs in p8/06; servers are limited to `/{tenantSlug}` and consented module routes (`delegatedCallers`, §10 N1) | C1, C7, §6 |
| B6 module-action operations unclaimed | Accepted. Confirmed: p8/04 tags them `tool`. The action tools claim all three | C6, §6 |
| B7 the collision check refuses claimed names | Accepted. kn-protocol checks operation against operation; kn-mcp checks unclaimed names against hand-written names and action keys | C2, D4, §6 |
| B8 tags are not security paths | Accepted. Confirmed: `security-paths.yaml` lists no agent file. The generated files, `schemas/agent/` and `modules/kn-mcp/` become security paths; kn-mcp's compiled checks refuse plan calls and security-area writes | C8, C12 |
| N1 `get_document_page` is JSON, not a blob | Accepted. The test reads the page; the PDF route is in §4 | §4, §6 R6 |
| N2 tools that always answer `403` | Accepted. Confirmed for `updateDocument` (`documents.yaml:166`) and the view admission (`records.rs:524-527`). Neither is generated; a reason for their tag is Q4; a kn-core test pins the delegated render denial | C11, §5 Q4, §6 |
| N3 consent text on setting values | Accepted. The description changes; the setting-value tools get a delegated test, and fall back to Q4's tag if refused (`REFUSED_TYPES`, `delegated.rs:47`) | C10, C11, §6 R7 |
| N4 documents gates | Accepted. `list_documents` has no gate; `list_document_template_options` is gated on `GENERATE_DOCUMENTS` | C10, C11 |
| N5 method-derived hints mislead | Accepted. The tag's `destructive` overrides; `revert_record` and `create_flow_signal` set it. `DELETE` is not idempotent, as p5/14 C12 decided for `delete_record`, and says so | C2, C4, C11 |
| N6 gates only partly required | Accepted. `gate` is required on every generated operation, with `"none"` explicit; the config gate is written; revert uses the `"{collection}"` template; `aggregate_flow_runs` has no gate | C4, C11 |
| N7 templated families and `allOf` | Accepted | C3 |
| N8 the budget omits action tools | Accepted. The budget counts the action tools at their default and is 140 | C7 |
| N9 Q3's missing fallback; Q4's reason | Accepted. Q3 lists p5/16's permission fallback and the signal case; `approveConfigPlan` takes p8/06 Q3's `human-approval` | §5 Q3, Q4 |
| N10 the blob's media type | Accepted. `mimeType` is the answer's `Content-Type` only. kn-files' audit of a read that kn-mcp then cuts at the bound is the platform's record of a read, which is correct | C5 |
| N11 citations | Accepted. Lines are `tools.rs:164` and `:189`; the checked commit is stated; p8/04 has merged, so its fixes land in this slice's PR | header, §0, §8 |
| N12 the blob's `uri` is not readable | Accepted. It is a label, and `resources/read` of it is `-32002` | C5, §6 |

## 10. Implementation notes

Where the build and this spec differed (implementer, 2026-12-01). Each is a design call inside the
spec's rules, or a deferral; none is a product decision.

- **N1. C9 and p8/06 R7: one design, Craig's call (2026-12-08).** The first texts disagreed. C9
  built on p8/06 R7's `agentRead` opt-in, with no token forwarded and `caller.act` in the
  assertion. p8/06 R7 as merged (#913, #916) built on "p8/05 C9's `delegatedCallers`", consented
  through `permissions.delegated.moduleRoutes`, with core forwarding the delegated token. So this
  slice first shipped without C9 (2026-12-01). **Decided (Craig, 2026-12-08): the merged design.**
  - The opt-in is `delegatedCallers` (p8/06's name), which admits a delegated token on the
    route's `GET` only (p8/05's rule).
  - Each install consents through `permissions.delegated.moduleRoutes`, and the route's permission
    must also be in `delegated.system` (p8/06 + its Q5).
  - The token is never forwarded (p8/05's rule). Core signs `caller.via` into the module-call
    assertion, so kn-files' parent check decides two-sided from a signed claim rather than a body
    member.
  - kn-observability needs no code change: core's step-(5) permission check is already two-sided
    for a delegated identity.

  C9 and the C9 rows of §6 are built on it. Build notes:
  - Core checks consent at call time (the route named in the install's stored `moduleRoutes`). The
    plan checks neither that the module is installed nor that the key is a `delegatedCallers`
    route: a module installed later works without a new consent, and a key that names no such
    route is refused at the call (`403`).
  - kn-mcp generates a tool for a module route's `GET` read only when its manifest's `moduleRoutes`
    names the module. The SDK calls are `module_get` and `module_bytes`; `request_path` still
    refuses `/modules`.
  - kn-files audits only its download (`files.attachment.download-link-issued`) on a read, so that
    is the event that carries `actor.via`. A list or a get writes no audit event, delegated or not.
  - The tool budget: kn-observability's eight reads join `admin`, so a caller holding every gate
    has more than `max-operation-tools` (100) and the list is cut, as p8/06 §10 D9 accepts for
    `admin`.
- **N2. `fields` on a tool that is not about records.** A templated `fields[{type}]` is p5/14 C12's
  array of field names only on a records-family operation, where the type is the collection. On
  any other operation it is an object `{type: [field, …]}` by resource type, since such an
  operation may include several types. `kn-mcp/docs/agents/operations.md` says so.
- **N3. Header parameters are not arguments.** An `If-Match` or other header parameter of an
  operation is not part of the tool's input; kn-mcp sends none. An operation that requires one
  still works only if the platform does not insist.
- **N4. The own setting-value tools are generated.** C11 asked for a delegated test because
  `setting-values` is in `REFUSED_TYPES`. That list is the record routes' (`core-authz`
  `records.rs`); `/api/me/setting-values` is core-settings' own route, which refuses a delegated
  request only when the install, principal or delegation profile fails (`core-settings`
  `api.rs` `Refusal::Forbidden`). So the five tools stay in `me`, and the R7 acceptance case
  checks them.
- **N5. The manifest description.** Its limit is 1000 characters, so C10's wording is shortened:
  "search, module-action and API-operation tools", "GENERATE_DOCUMENTS: generating documents.
  Approval decisions are the caller's own.", and "(tenant CUSTOM_ field types)" dropped. The
  setting-values clause stays as it was (it already names the one type an agent never writes).
- **N6. The version.** kn-mcp's manifest and crate are 1.5.0. p8/07 (kelta-io/kn-dev#919) also
  takes 1.5.0; whichever merges second takes the next minor.
- **N7. The dereferencer's depth.** `schema_deref::MAX_DEPTH` (32) counts nested references, not
  object nesting: kn-protocol's document-template schema nests deeper than 32 objects.
- **N8. A reference attribute is a relationship argument.** A generated `*-attributes` schema (for
  example `list-views-attributes.v1`) lists a reference field such as `collectionId` as a required
  attribute, though the wire sends it as a relationship. When a body declares a relationship of
  the same name, kn-mcp leaves it out of the `attributes` argument and out of the checked body's
  `attributes`, so the agent passes it once, as a relationship
  (`kn_mcp::operations::tests::reference_attributes_are_relationships`).
- **N9. The view render and validation routes refused a delegated caller only on record pages.**
  C11 cites `core-authz/src/records.rs:524-527`, the record routes' view decision. The routes
  `GET /api/ui-views/{name}/render` and `POST /api/ui-view-validations` built their subject
  without the delegation, so a delegated call was admitted on the caller's own profile alone.
  kn-mcp generates neither tool, so no agent reached them through it, but the platform must refuse
  them anyway: both handlers now refuse a delegated caller before the admission, a render as the
  admission's `404 VIEW_NOT_FOUND` and a validation as `403 FORBIDDEN`
  (`kn_core::authz_it::delegated::{a_delegated_view_render_is_denied, a_delegated_view_validation_is_denied}`).
- **Amended by p8/06 R17** (built with p8/06): C4's gate check also passes on
  `readOnlySystemPermissions[<p>]` for an operation whose method p8/06 R4 calls a read. C8's
  plan-tier operations are no longer left out: each gets one `draft_<snake operationId>` tool that
  calls `POST /api/operation-plans` and never the operation (`plan_tier_generates_only_a_draft_tool`
  replaces `plan_tier_is_never_generated`).
