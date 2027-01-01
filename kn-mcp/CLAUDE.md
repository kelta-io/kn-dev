# kn-mcp — agent guide

`kn-mcp/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). Read the root
[`CLAUDE.md`](../CLAUDE.md) first. Git, CI and releases follow the root guide and
[`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to kn-mcp. Paths
below are relative to `kn-mcp/` unless they start at the kn-dev root. The approved behavior is
[Phase 5 slice 14](../specs/p5/14-mcp.md) (record tools),
[slice 15](../specs/p5/15-mcp-config-tools.md) (config and package tools),
[slice 16](../specs/p5/16-mcp-automation-tools.md) (automation, approval, search and module-action tools),
[Phase 8 slice 05](../specs/p8/05-mcp-operation-tools.md) (generated operation tools),
[slice 06](../specs/p8/06-mcp-admin-read-plan.md) (admin reads, draft tools, the generated grant),
[slice 08](../specs/p8/08-mcp-view-app.md) (the view app, MCP Apps),
[slice 10](../specs/p8/10-mcp-saved-views.md) (saved views and record pages),
[slice 12](../specs/p8/12-mcp-2026-07-28.md) (MCP 2026-07-28 beside the 2025 revisions),
[slice 17](../specs/p8/17-mcp-view-authoring.md) (view authoring: the component catalog, draft
record pages, the plan's view and field checks),
[slice 21](../specs/p8/21-mcp-load-bounds.md) (load bounds: the View opens once per material change,
per-caller and per-process in-flight bounds),
[slice 37](../specs/p8/37-mcp-fast-path.md) (the fast path: narrow catalog reads, the catalog cache,
`view_open`, compact schemas) and
[slice 41](../specs/p8/41-mcp-small-tool-list.md) (a small tool list: the user and the admin address,
short listed schemas and `describe_tool`, the byte budgets, the bound on what a model reads).

kn-mcp is an MCP server (Streamable HTTP, stateless) for AI agents that act as the signed-in
user: record tools, config tools and their resources generated from the caller's view
of the tenant. It is a **`tenant`-tier native distribution module** on `kn-module` (spec C1, C6): a tenant
admin installs it like any module version, core calls its two routes, `mcp` and `mcp-admin` (`sse`
routes, `actsFor: caller`; two addresses, below), at its native address for that install (C2), and every tool reaches the
platform API at `KN_MODULE_API_BASE` with the caller's delegated token (C11–C14). It needs no
session: any replica answers any call. Between requests it keeps only the parts of a caller's catalog
(the cache, below), never a record; it opens no database in `serve` (C20).

**A new operation tool is a tag, not code.** Tag the operation's `x-kn-agent` with a `gate` and a
`toolset` in kn-protocol, regenerate (`pnpm --filter kn-protocol run check`), and kn-mcp lists it on
the next build, on its toolset's address. A summary of more than 200 characters, or one that names a spec or
another of our documents, needs an `about` too. Never hand-write a tool for one endpoint. A new
hand-written tool needs its row in `servers::ADDRESSES`: without one it is on no address.

**The plan for new tools is the agent surface** (kn-dev spec p8/04): kn-protocol's
`generated/agent-surface.json` (and kn-dev `reports/agent-parity.md`) lists every API operation's
`x-kn-agent` and every system collection's `agent`. Slices p8/05 (generated operation tools) and
p8/06 (admin read and plan) build kn-mcp's tools from those tags; a `plan`-tier write is never
done directly, and a `never` stays out of the catalog.

**Security path** (rule 10): kn-mcp is the security surface of an agent that acts as the user. Its
paths are the entries for `kn-mcp/` in the root `.github/security-paths.yaml`; a PR that touches
one waits for Craig's review.

## Package map

| Path | Owns | Spec |
|---|---|---|
| `crates/kn-mcp/src/lib.rs` | `service(bootstrap, config, topology, binary, migrate_command)`, `SERVICE_NAME` (`mcp`), `SERVICE_NAMES`, `BUILD`; the package tests (`version_files`, `route_table_only_grows`, `module_settings_parse` (with `max-seed-records` and `list-ttl-ms`), `instructions_fit_the_route_settings_bound`, `openapi_versions_match`) | C6, C17, C20; p5/15 C13; p8/12 §7 |
| `src/config.rs` | `VARS` (`KN_CORE_INTERNAL_URL` and the `kn-module` variables; `KN_MODULE_API_BASE` required in split, the edge's own listener in `kn`; `KELTA_AUTH_ISSUER_URI`, the issuer base, required in split and never connected to: p8/06 R18, in `kn` the edge and kn-identity report a bad one; `KN_MODULE_BASE_URL` and any `KN_MCP_*` refused), `Config`, `Topology`, the native `ModuleConfig` (JWKS defaults to core's internal module-call JWKS) | C3, C20, C21 |
| `src/settings.rs` | the platform settings it reads: `platform.public-base-url` (the issuer when `KN_MODULE_ISSUER` is unset), `service.*`, `events.*`, `telemetry.*`, and its own (p8/21 C3, p8/37 C4, the package's `platform/setting-definitions.json`, seeded by `migrate`): `mcp.max-in-flight` (1–1024, 32) and `mcp.max-in-flight-wait-ms` (0–10000, 2000), turned into `InFlightLimits` only in `McpSettings::apply` (a `watch` the limiter reads), and p8/37's `mcp.catalog-cache-max-bytes` (0–268435456, 67108864), `mcp.catalog-cache-max-age-seconds` (0–3600, 60; 0 of either turns the cache off) and `mcp.max-view-cores` (1–16, 2), each its own `watch`; every other knob is a module setting (C17) | C20; p8/21 C3, R7 |
| `src/wiring.rs` | the native mount `BASE_PATH` (`/modules/kn-mcp`), the route paths `/modules/kn-mcp/routes`, `…/routes/` and `…/routes/admin` (`GET`, `POST`; every packaged route needs its path here), the config task (`module-signing-keys` and the settings), the cache's two followers (p8/37 R11–R12: its own `KN_CONFIG` subscription for `cache::CONFIG_NAMES` and `KN_INVAL`, both with `with_discarded`; they alone drop entries), the module task, `CoreTenants`, health, the NATS drain | C3, C20 |
| `src/transport.rs` | Streamable HTTP, stateless, in two eras (p8/12): `VERSIONS` (every version served, `2026-07-28` first) and `LEGACY_VERSIONS` (the 2025 ones `initialize` negotiates; `LATEST` is the newest of them); `parse` in C3's order (`405`/`406`/`415`, the body, `era_of`: `initialize` is 2025's, an unserved header `-32022`, a `_meta` version the header does not match `-32020`, a `2026-07-28` header 2026's, then the 2026 envelope checks and `MODERN_METHODS`' `404` `-32601`); `header_text` (the `=?base64?…?=` form); `Settings::served` (no `list-ttl-ms` in `route.settings`: a 2025-only install, C11); `answer_all` (`server/discover`, `subscriptions/listen`'s two events, `complete`: `resultType` and `serverInfo` merged into `_meta`, `ttlMs` and `cacheScope: private` on the lists and reads); `Mcp::new(version)`, `Mcp::register(builder)`; the log lines `mcp request refused` (status, `parse`'s fixed reason, `code`, `era`, and for `-32022` `requested`'s version shape: `RefusalLog`), `mcp message accepted`, `mcp request answered` (in the `mcp.request` span: method, era, tool; `duration_ms`, `outcome`, the error's code only) and `mcp catalog read` (`duration_ms`, `collections`, `parts`, `cached`); a refusal that rests on a kept part reads the call's parts afresh once and decides again (`decide`, p8/37 R10); p8/21's bounds: after `parse`, `call.admit` takes an in-flight slot (`max-in-flight-per-caller`, else `429` `MCP_BUSY_CALLER`; the process bound, else `503` `MCP_BUSY` after the wait; JSON-RPC `-32000`, `Retry-After: 1`), held by the event stream; `ShedLog` writes one `mcp request shed` per caller per second; `Settings::view_relays_in_flight` (`max-view-relays-in-flight` capped by the caller bound) goes to `show_view`'s `limits` | C8, C9; p8/12 C1–C12; p8/21 R6–R9, R12 |
| `src/platform.rs` | the platform API seam over `kn-module`'s `PlatformClient` (the delegated token, the deadline); `Base` (`Api`: `/api/…`; `Issuer`: kn-identity's routes through `issuer_request`, at the API base's origin under the issuer base's path or `Host`, never `modules/`; `Module`: `/{slug}/modules/{module}{path}`, `GET` only, through `module_get`, and `Api::bytes` through `module_bytes` for a binary answer), `encoded_path` | C11, C13, C18; p8/06 R7, R17; p8/05 C9 |
| `src/parts.rs` | **what a call reads** (p8/37 R1–R5a): `needs(tool)`, the one closed table from a tool to its parts (below); `Source` reads the parts a call needs together, from the cache or the platform, and builds the `Catalog` of them; the index (`INDEX_FIELDS`), summary and definition reads | p8/37 |
| `src/cache.rs` | the catalog cache (p8/37 R7–R15): `Key` (the token's digest, the tenant, the settings that shape a part), `Part` (all an entry can hold), the drops, the race guard's marks, joined reads, the bounds | p8/37 |
| `src/open.rs` | `view_open` (p8/37 R16–R19d): the input's bounds and check by `origin`, `ViewCores` (the places the check and every core step take on blocking threads), `Reads` (the loop: a read-only `kn-ui-core` session's `GET`s, each admitted by `view.rs` `admit`, its slot, the bounds, the answer); embeds `core-catalog.json` (link `view-catalog`) and `view-open.v1` | p8/37 |
| `src/compact.rs` | `describe_collection`'s compact answer (p8/37 R20, R21), built from the served definition | p8/37 |
| `src/fixture.rs` | tests only: `Tenant`, a platform whose catalog reads answer as core's | p8/37 §6 |
| `src/catalog.rs` | the catalog of one call: `TOOL_NAMES` (`RECORD_TOOL_NAMES` then `CONFIG_TOOL_NAMES`; spec p5/16's tools follow, from `automation.rs`), `Limits`, each tool's schema, enums and annotations (a `collection` enum over `max-listed-collection-names` is listed as a described string, `list_enum`; the call checks the names either way, p8/37 R23); `agent_readable` (a system collection tagged `agent.read`, in the manifest's `objects` and whose readPermission the meet holds, `readOnlySystemPermissions` included): only the read tools' enums take it, the write tools take user collections only | C11, C12; p5/15 C2–C4; p8/06 R6 |
| `src/config_schema.rs` | the write tools' input schemas: kn-protocol `config-plan.v1` `PlanRequestAttributes` / `ApplyRequestAttributes` (with `bundle.v1`) and `config-export.v1` `RequestAttributes`, embedded with `include_str!` through the link `crates/kn-mcp/schemas` (kn-protocol `schemas/config/`, `monorepo/symlinks.txt`) and bundled once per process as `describe::Contract`s (shared `$defs`, no top-level combinator); `plan_form_problem`, `export_form_problem` (the removed combinators, checked here); `with_type_enums` | p5/15 C4 |
| `src/tools.rs`, `src/config_tools.rs` | `tools/call`: the argument check, the record tools; the config tools (plan, apply with the approval command and the deadline detail, export, the item reads, `seed_records`) | C12, C13; p5/15 C3–C5, C10, C12 |
| `src/resources.rs` | the docs, `kn://collections`, `kn://components` (p8/17 R5), the templates `kn://collections/{name}`, `kn://components/{key}` and `kn://config-types/{type}`, and spec p5/16's `kn://flows/{name}`; `views.md` is the authoring guide (p8/17 R6): its example definitions are checked by `views_doc_examples_check` | C15; p5/15 C15; p8/17 R6 |
| `src/automation.rs`, `src/automation_tools.rs` | spec p5/16's catalog (`GET /api/me`; for every caller the flows it may launch, `GET /api/launchable-flows?sort=name&page[size]=200` following `links.next` (`page[after]`) up to `max-flows`, kn-dev spec p8/19 R21, never `GET /api/flows`; the direct actions of `GET /api/module-actions`, up to `max-action-tools`) and its calls: `describe_flow` (from that read: `name`, `displayName`, `description`, `collection`, `inputSchema`; without a schema, a `MANAGE_WORKFLOWS` caller's trigger type's run input, a member's the empty object; `kn://flows/{name}` reads `launchable-flows` by name), `run_flow` (a member's `inputSchema` requires `record` of the flow's `collection`; `waitSeconds`: polls at 1 s doubling to 5 s, ends at the route deadline less 1 s; a member polls the projected `GET /api/flow-runs/{id}` with no fieldset), `get_flow_run`, `list_flow_runs` (both `MANAGE_WORKFLOWS` only), `submit_for_approval`, `list_approvals`, `search`, and one `<moduleId>.<key>` tool per direct action (`POST /api/module-action-calls`, `timeoutMs` the route deadline less 2 s). `describe_flow` claims `listLaunchableFlows` and `getLaunchableFlow` (`operations::CLAIMS`) | p5/16 C10–C17; p8/19 R21–R24 |
| `src/operations.rs` (tests `src/operations_tests.rs`) | spec p8/05's generated tools: `AGENT_TOOLS` (kn-protocol `generated/agent-tools.json`, embedded through the link `crates/kn-mcp/agent`) and `TOOLSETS` (`schemas/agent/toolsets.json`, link `crates/kn-mcp/agent-schemas`); `CLAIMS` (the hand-written tools' operations); the generated set (a toolset, tier `read`/`write`, server `/{tenantSlug}` under `/api/`, unclaimed, no security-area write); `Operations::of(catalog, limits)` (the gate on the meet, a `{collection}` gate as an enum, toolset order then name, cut at `max-operation-tools`); `call` (arguments → one request, JSON:API families and `attributes`/`relationships`, the body checked before sending, `204` as `done`, results bounded); p8/06's servers (`{tenantSlug}` under `/api/` and `{issuer}` under `/{slug}/`), a read's gate on `readOnlySystemPermissions` too; p8/05 C9 and p8/06 R7's module reads (server `/{tenantSlug}/modules/{module}`, `GET`, tier `read`, only a module the manifest's `permissions.delegated.moduleRoutes` names: `CONSENTED_MODULES`), a non-JSON:API `successMediaType` answered as a blob (an embedded resource, `mimeType` the answer's `Content-Type`, read up to `blob_bound(max-result-bytes)`), and the drafts: `DRAFTS`, `draft_<snake>` per plan-tier operation, `plan_request` (`POST /api/operation-plans`, `BASES`; `PLANNED_AT_APPROVAL`: a sandbox refresh's draft offers no `planDigest`, which only the person can plan), `name_draft_tools` | p8/05 C1–C8, C11; p8/06 R17 |
| `src/servers.rs` (tests `src/servers_tests.rs`) | the two addresses (a security path): `Address` (`User`, `Admin`; of a route key), `ADDRESSES` (each hand-written tool's, and the two generated ones on both), a toolset's `server`, `addresses(tool)`, `admits`; the refusal that names the other address | p8/41 R14–R17 |
| `src/describe.rs` (tests `src/describe_tests.rs`) | short listed schemas: `Contract` (one packaged schema, bundled once per process: `$defs`, real `$ref`s), `Checked` (what a call is checked against: a contract and the caller's enums), `Definition` (one tool of a list), `fit` (the listed form within `max-listed-tool-bytes`) and `short`; `within` (an operation tool of a toolset with `maxToolBytes`, kn-dev spec p11/06 R31: its largest arguments short, until it fits); `describe_tool`; the check's errors (`problems`, at most 20 and 8 KB, a union narrowed by its constants) and `point_at_describe_tool` (`meta.describe`) | p8/41 R1–R9 |
| `src/results.rs` | the bound of a result: `max-model-result-bytes` for what the model reads, `max-result-bytes` for `WHOLE`, drafts, files and a read with no narrowing argument; `narrowing(tool)` names the arguments; a write over it answers `omitted` | p8/41 R18–R20 |
| `src/tree.rs` | kn-dev spec p9/06 R54, R67 (a security path): `Reach` (`of(tenant, caller.nid)`, `catalog_refused`, `admits_tool`), `TREE_OPERATIONS` (kn-protocol `generated/tree-operations.json` through the link `agent`), `scope_of`, `opens` (`reach` and `self` only), `operations_of` | p9/06 |
| `src/view.rs` | spec p8/10: `show_view {view, params?}` (`saved_views` reads `GET /api/agent-views` with `max-listed-views` for `tools/list` only, into `view`'s enum and the description; `show_saved` reads `GET /api/agent-views/{name}` and checks it with `check_saved`: `navigate` to a listed route, `submitForm` and `invoke` admitted, no `max-view-bytes`, `VIEW_NOT_FOUND`, `VIEW_NOT_SHOWABLE`), `show_record {collection, id, definition?, title?}` (`GET /api/agent-record-pages/{collection}`, reads no record; p8/17 R19–R21: with `definition`, a draft record page checked by `check_draft` (the saved check, `max-view-bytes`, it binds `$route.id`) and drawn with origin `draft`, `view` null, no routes), the result's contract version 3 (`origin`, `view`, `routes`, `readOnly`; `draft` from 3); `refusals` by `Written` (`Agent`, `Saved`, `Draft`): a model-written `kn.record-list` has no `rowActions`; spec p8/08's view app: `show_view` (the input is kn-protocol `view.v1`, bundled once; `check` runs `core_views::validate` published, area `app`, against `ViewCatalog` (the view app's catalog `COMPONENTS` and the caller's non-system readable collections (`user_enum`: `list_records`' enum less the agent-readable system collections p8/06 R6 adds, also the listing's and R14.3's test), typed from their served schema; no routes, adapters, flows or module routes) plus R3's read-only refusals and the unknown-collection refusal; the result `kn-view` with the workspace and the permissions, never record data), `view_request` (the app-only relay: R14's checks in the order 1, 2, 4, 3: `canonical`, `matched` (the most literal segments from the left, a tie is unknown), `tier_and_area`, `relayable` (the claimed `listRecords`, `getRecord`, `getCollectionDefinition`, `search` with their tools' bounds, or an operation tool of `Operations::of` with its collection enum and declared query names); one `GET` through `Api::answer`, the deadline less 2 s; `{status, headers, body}`), `resource` (`ui://kn-mcp/view`, `text/html;profile=mcp-app`, empty CSP lists). Kn-dev spec p11/03 R6–R8: `shown_report` (`show_report`'s result, contract version 4: `report` `{id or definition, page, parameters}` in place of `definition`, origin `report` or `report-draft`, never the page's `summary`) and `admit_computation`, the relay's one `POST`: `COMPUTATIONS`, `previewReport` and `runReport` by exact path, no query, for a caller whose tool list holds the operation, with a document of only the members R8 names (`computation_body`; no `summary`, `mode` only `live`) and at most `MAX_COMPUTE_BYTES`; another `POST` is `write-tier`, a wrong document `body`; `computations_agree` compares the list with core's `COMPUTE_ONLY`, kn-ui-core's `read_only.rs` and the app's `host.ts`. A written view may place no `REPORT_BLOCKS`. Embedded through the links `view-app` (kn-sdk-web `packages/mcp-view/built/`), `view-catalog` (kn-protocol `ui/mcp-view/`), `ui-schemas` (`schemas/ui/`) and `mcp-schemas` (`schemas/mcp/`), all in `monorepo/symlinks.txt` | p8/08 R1–R18; p8/10 R9–R12 |
| `src/components.rs` | spec p8/17 R4, R5: `describe_view_components {keys?, catalog?}` (listed beside `show_view` or to a config reader; `catalog` `tenant`, the caller's `components` rows through `GET /api/admin/config/types/components/items` (one page of 500), only for a config reader and their default, or `view-app`, the view app's `COMPONENTS` named from the tenant rows or kn-shell's seeded catalog, link `shell-catalog`); the index (`entry`: `bindable` as JSON pointers into the props, `*` for any index or key; `setup` for a `bundle: setup` block) or, with `keys`, the descriptors (`propsSchema`, `stateInit`, `a11y`; an unknown key is `COMPONENT_NOT_FOUND` at `/keys/<n>`, all unknown is a `404` tool error); an index over `max-model-result-bytes` is shortened (`shortened: true`: no slots, events or bindable props, and no text for a setup block), then hints `keys` (p8/41 R21); the resources `kn://components` and `kn://components/{key}` (`-32002` for an unknown key); the contract kn-protocol `schemas/mcp/components.v1` (`SCHEMA`) | p8/17 R4, R5, R8 |
| `src/reports.rs` | kn-dev spec p11/03 R2, R6: `describe_report_format {collection}` answers that collection's source card alone (`GET /api/report-sources/{collection}`; `fitted`: at most 16 KB, without help texts, then options, then paths through references, `leftOut` names them); `show_report {report \| definition, parameters?}` (`show`: the saved report's `page`, or `POST /api/report-checks`' `page`, whose problems are the tool's error `REPORT_INVALID`), listed with `run_report` and the view tools; the generated `explain_report_change`; `operations::NOT_FOR_AGENTS` keeps `summary` out of `run_report` (R30). Kn-dev spec p11/01 R47, R47a: `describe_report_format` with no arguments reads nothing: the text of `docs/agents/reports.md`, at most 16 KB, listed right after the operation tools exactly when `preview_report` is. `preview_report` itself is generated; its `definition` stays a plain object, each report tool at most 4 KB and the toolset 20 KB (`operations_tests::report_tools_are_small`); the examples pass `core_reporting::check`. Kn-dev spec p11/02 R43, R44: the toolset also holds `run_report`, `drill_report`, `list_report_grantees` and `draft_share_report`, all generated; a report is saved and changed with `create_record` and `update_record` (`catalog::agent_writes`: `reports` is the one config type the record tools write, the person's own only); no tool transfers, publishes or deletes one. Kn-dev spec p11/06 R31: `draft_create_report_schedule` leaves an operation plan, on the everyday address (`servers_tests`), and nothing tests, sends, changes or stops a schedule; `kelta approve` says in words what the plan would do (kn-cli `scheduleWords.ts`) | p11/01, p11/02, p11/06 |
| `src/schema_deref.rs` | `Resolver`: where a `$ref` points (the config files, or `agent-tools.json`'s components), for `describe::Bundler`; `inline` and `has_ref` are the tests' | p8/05 C3; p5/15 C4 |
| `src/metrics.rs` | the closed-label instruments, `kn_mcp_requests_total{method, era, outcome}` (`era` `2025`, `2026` or `unknown`; p8/12 C10), `kn_mcp_catalog_reads_total{part, outcome}` and p8/08's `kn.mcp.view_requests{outcome}` (`sent` or a refusal reason) and p8/10's `kn.mcp.saved_views{outcome}` (`shown`, `not-found`, `not-showable`, `default-page`, `assigned-page`, p8/17's `draft` and `draft-invalid`) included; the catalog parts (`index`, `definition` and `summary` for p5/15's `definitions`, p8/37 R24; `components`, p8/17 R8); p8/37 R24's `kn.mcp.call_phase.duration{phase}`, `kn.mcp.catalog_cache{part, outcome}`, `kn.mcp.catalog_cache.bytes` and `kn.mcp.view_opens{outcome}`; p8/21's request outcomes `busy-caller` and `busy` and the gauge `kn.mcp.in_flight` | C19; p5/15 C13; p8/10 R13; p8/21 R12 |
| `src/migrate.rs` | `MIGRATE_COMMAND` (`kn-mcp migrate`), the one step `seed-mcp-module` (`kn_core::module_seed`) | C6 |
| `src/package.rs` | the manifest and package (`include_bytes!` through the link), `version_files`, `seed_module` | C6 |
| `crates/kn-mcp/module` | a link to kn-protocol `modules/kn-mcp/` (`monorepo/symlinks.txt`): the manifest and the package | C6 |
| `crates/kn-mcp/kn-conformance.json` | the kit's route fixture (`initialize`) | C23 |
| `crates/kn-mcp/openapi.yaml` | a link to kn-protocol `openapi/modules/kn-mcp.yaml` (`monorepo/symlinks.txt`): `openapi_versions_match` checks its header enum against `VERSIONS` | p8/12 §7 |
| `docs/agents/`, `instructions.md`, `instructions-admin.md` | what agents read, `index.json`'s `addresses` saying on which address each guide is: `api`, `records`, `collections`; `configuration`, `views`, `list-views`, `menus`, `flows`, `packages`; `automation` (p5/16); `operations` (p8/05); `view-app` (p8/08); `metrics` (p8/09 R17: prefer a metric over `aggregate_records`); `reports` (p11/01 R47: write, fix, run and read a report; also `describe_report_format`'s answer; p11/03 R1: the order of the calls); `administration` (p8/06 R20) (p5/15 C15: each names its config types and points to `describe_config_type`, none copies a schema) | C15, C17; p5/15 C15 |
| `Dockerfile` | the split image (module calls on 8080, health on 8081) | C20 |

## Two addresses (p8/41 R14–R17)

One install answers two MCP servers. Core sees the same delegated token from both, so kn-mcp itself
holds the line between them: a tool of the other address is `-32602` before any request.

| | User | Admin |
|---|---|---|
| Route, path | `mcp`, `/modules/kn-mcp` | `mcp-admin`, `/modules/kn-mcp/admin` |
| Permission | `KN_MCP__USE` | `KN_MCP__ADMIN` (System Administrator at first) |
| Tools | record writes, flows, approvals, module actions; toolsets `records`, `approvals`, `flows`, `documents`, `me`, `files`, `metrics` | the config tools; toolsets `config`, `checks`, `admin` |
| Both | `list_collections`, `describe_collection`, `list_records`, `get_record`, `search`, `get_me`, `get_my_permissions`, `show_view`, `show_record`, `view_open`, `view_request`, `describe_view_components`, `describe_tool` | |
| Collections of kind `config` or `log` | never named | named, when the caller may read them |

**The budget** (R10–R12) is a test, `transport::tests::tools_list_fits_the_byte_budget` (the counts are `operations_tests::each_address_fits_the_count`): one tool at most
6,144 bytes; the whole list at most 110,000 bytes on the user address (96,000 for a member) and 152,000
on the admin one; 140 tools on each. If your change breaks it, shorten a text or give a toolset
another home. Raising a number needs a spec.

## The tool catalog

Built from a fresh read at each `tools/list` (p8/37 R8). `transport::definitions` is the one assembly
the list, `describe_tool` and the budget test share: it builds every tool the caller may have in the
order below, then keeps the called address's (below). The order: the seven record tools (spec p5/14 C12), the
config tools (spec p5/15, for a config reader), the view tools (below), then spec p5/16's: `describe_flow` and `run_flow` (for every caller who may launch a flow: kn-dev spec p8/19
R21; the flow enum names at most `max-flows` launchable flows), `get_flow_run` and
`list_flow_runs` (only when the meet holds `MANAGE_WORKFLOWS`), `submit_for_approval`
(only when some user collection grants the caller `edit`), `list_approvals` and `search` (always),
then one tool per direct module action the caller may call, by key (at most `max-action-tools`;
`0` lists none), then spec p8/05's operation tools: one per `x-kn-agent` operation with a toolset
the install keeps (`operation-toolsets`), whose `gate` the meet holds, in toolset order then by
name, at most `max-operation-tools` (the instructions say when the list may be cut). A
`plan`-tier operation gets only its `draft_<snake>` tool (p8/06 R17, toolset `admin`), listed when
the meet holds its gate. An operation
tool's metric label is `operation:<toolset>`; its span records `mcp.operation`. A module-action tool's metric label is `module_action`, never its key. Spec p8/08's `show_view`, p8/10's `show_record`
and `view_request` come right after the config tools (spec p8/08 C5), with p8/37's `view_open` (unless `max-view-open-reads` is 0), then p8/17's
`describe_view_components` (beside `show_view`, or for a config reader), only for a caller whose
non-system read enum is not empty, then p8/41's `describe_tool`, always; `view_request` and `view_open` have `_meta.ui.visibility: ["app"]`, so a host
offers them to the View, not the model. A
`tools/call` reads only its tool's parts, so a lost tool is `-32602` once the drop arrives (p8/37 C2);
until then core refuses the call.

### What a call reads (p8/37 R1–R4)

Every tool reads the **index** (`name`, `displayName`, `systemCollection`: core answers it from the
collection rows alone) and the **permissions**, together, plus:

| Tool | Also |
|---|---|
| `create_record`, `update_record`, `seed_records` | the definition of the collection it writes |
| `list_collections`, `kn://collections` | the summary (`description`, `schemaHash`) |
| `show_view`, `show_record`, `view_open` | the definitions of the collections the view names; reference targets, then all, only when its check finds a problem |
| `list_approvals` | `GET /api/me` |
| `run_flow`, `describe_flow`, `list_flow_runs` | the launchable flows |
| a module-action tool | the module actions |
| the config tools | the config types, once the permissions show `VIEW_SETUP` |
| `describe_tool` | what `tools/list` reads for the tool it names |
| every other tool | nothing |

A new tool needs an arm in `parts::needs`; without one a call of it is unknown.

### The catalog cache (p8/37 R7–R15)

A process keeps each part per delegated token, at most `mcp.catalog-cache-max-age-seconds` and within
`mcp.catalog-cache-max-bytes`. What drops it:

| Broadcast | Drops |
|---|---|
| `authz-generations`, `tenant-modules`, `kn.inval.org-node.*` | everything of the tenant |
| `kn.inval.principal.<user>` | that user's entries |
| `flows` | the tenant's flows parts |
| `module-versions` | every actions part |
| a reload, a platform event of a followed name, an event kn-nats discards, a lost subscription | everything |

While either subscription is not synchronized, kn-mcp stores nothing and reads as if there were no
cache. `tools/list` always reads afresh and stores.

The install's settings (`module-settings.json`): `max-result-bytes`, `max-collections`,
`max-flows` (1–2000, 500), `max-action-tools` (0–200, 50), `max-wait-seconds` (0–60, 30),
`instructions`, `max-seed-records`, `operation-toolsets` (the toolsets, all by default; `metrics` from 1.8.0, `admin` from 1.9.0 and `reports` from 1.35.0, spec p8/09 R16, p11/01 R47: an install with a stored value adds them by hand) and
`max-operation-tools` (0–200, 200, per address), p8/41's `max-listed-tool-bytes` (2048–65536, 6144) and
`max-model-result-bytes` (16384–4194304, 49152), p8/08's `max-view-bytes` (4096–262144, 65536: the
largest `show_view` definition), p8/10's `max-listed-views` (0–200, 50: the offered views
`show_view` names; 0 turns `view` off) and p8/12's `list-ttl-ms` (0–3600000, 60000: the 2026
results' `ttlMs`; an install whose version has no such key is served the 2025 versions only), and
p8/21's `max-in-flight-per-caller` (1–64, 8: one caller's calls at once per process) and
`max-view-relays-in-flight` (1–16, 4: a View's pending relays, never above the caller bound), and p8/37's
`max-view-open-reads` (0–100, 40; 0 stops listing `view_open`), `view-open-wait-ms` (100–10000, 1500) and
`max-listed-collection-names` (1–2000, 60). `resources/read` of `ui://kn-mcp/view` is not bounded by
`max-result-bytes`. The manifest's delegated grants: `system`, `readOnlySystem`
and `objects` are **generated** by kn-protocol `scripts/agent-grant.mjs` (p8/06 R2: the hand
grants `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_WORKFLOWS`, `GENERATE_DOCUMENTS`, `CREATE_REPORTS` (p11/01 R47), plus what
the `agent.read` collections and the `admin` reads and drafts need; `--check` in the Protocol job;
it prints what delegation cannot reach). `userCollections` and `directActions` are hand-written
(spec p5/16 C8; a new hand grant is named in the spec first).

## Below the root (kn-dev spec p9/06 R54, R67)

A call whose `caller.nid` is not the tenant's id is bound below the root (`tree::Reach`, set on
`Settings.reach` from the route call). Then `tools/list` keeps only the tools whose core
operations are all `reach` or `self` in kn-protocol's `generated/tree-operations.json` (embedded
through the link `agent`, read with `kn_routes::tree`): `tree::operations_of` names a tool's
operations (`operations::CLAIMS`, a generated tool's own, a draft's `createOperationPlan` and its
operation); a tool it cannot name is left out (fail closed), and so is a `subtree-admin` one
(R67: node administration is the shell's, never an agent's). While `listCollectionDefinitions`
is `root-only`, the catalog is built from `/api/me/permissions` alone and every record, config
and view tool is left out; a `403` of the automation reads leaves their tools out. A `tools/call`
of a left-out tool is the unknown-tool `-32602`, before any request. The list is a convenience:
core's tree gate still decides every call. Tests: `tools::tests::{left_out_below_the_root,
catalog_refusal_leaves_out_record_tools, subtree_admin_tools_left_out}`.

## Two protocol eras (p8/12)

One endpoint serves MCP **2026-07-28** and the **2025 revisions** (2025-11-25, 2025-06-18,
2025-03-26). A request is 2026's when its `MCP-Protocol-Version` header is `2026-07-28` (and its
`params._meta` says the same): no handshake, each request carries
`_meta["io.modelcontextprotocol/clientCapabilities"]` and the routing headers `Mcp-Method` and, for
`tools/call` and `resources/read`, `Mcp-Name`, which the route forwards (`requestHeaders`) and the
transport checks against the body. The 2026 methods are `server/discover`, the lists, `tools/call`,
`resources/read` and `subscriptions/listen` (acknowledges nothing: kn-mcp sends no notification);
`ping` and anything else is `404` `-32601`. Every 2026 result is `resultType: "complete"` with
`_meta["io.modelcontextprotocol/serverInfo"]`. `initialize` is always 2025's and never answers
`2026-07-28`. The era changes the envelope only: the tools, resources and permission decisions are
the same. kn-mcp never asks the client for input (no MRTR), so it reads nothing from the client's
capabilities.

## Connecting a client

The endpoint is `<origin>/<slug>/modules/kn-mcp` (C6), and for setup `<endpoint>/admin` (`--admin` in the
CLI, a choice in the dialog; p8/41 R29): a client that needs both adds two entries. The ways to
reach one (kn-dev spec p5/22):

- **`kelta mcp install <client>`** writes a stdio entry that runs `kelta mcp serve --profile
  <profile>`: the CLI forwards each message to the endpoint with the profile's session, so the
  client's file holds no token. The clients are kn-protocol `cli/mcp-clients.json`.
- **The created-token dialog** (kn-shell `src/account/ApiTokens.tsx`): with `KN_MCP__USE`, a
  person who mints a personal access token sees an HTTP client's configuration with the endpoint
  and `Authorization: Bearer <token>`, rendered from the same catalog's `http` templates.
- **OAuth sign-in** (kn-dev spec p8/07): the route `mcp` sets `oauthResource: true` (kn-mcp
  1.6.0), so an MCP client that speaks the MCP authorization spec needs only the endpoint URL (`mcp-admin`
  sets it too: each address is its own resource, consent and token, and its `title` names it on the consent page).
  The edge answers an unauthenticated call `401` with `WWW-Authenticate: Bearer
  resource_metadata="<origin>/.well-known/oauth-protected-resource/<slug>/modules/kn-mcp"`; that
  document names the tenant's issuer, where the client signs the user in as a URL client (its
  `client_id` is the URL of its client ID metadata document) with PKCE and `resource`. The token it
  gets is good for this endpoint only, and core turns it into the usual delegated token, so no
  code here knows how the caller signed in. An install on an older version has no flag until the
  admin upgrades it; the flag is a consent widening.

## Record entries (kn-dev spec p8/25 R16)

`create_record` and `update_record` admit `record-entries`, the one system collection whose generated agent row is `write: direct` and whose grant the manifest lists (`permissions.delegated.objects`: read, create, edit; never delete): `catalog::agent_writes`. The call goes through core's record routes, so the caller's gates (create needs update on the record, the author and assignee rules) decide. A polymorphic relationship (`record`) takes `{type, id}`. `seed_records` and `delete_record` never name it. Test: `catalog::tests::the_agent_writes_entries_and_no_other_system_collection`.

## Rules

- **The caller's, never more.** Every platform call carries the call's delegated token; kn-mcp
  holds no credential of its own and never widens what the caller may do.
- **Only catalog parts are kept between requests** (p8/37 R7): no session map, no record, no search
  result, no token. A cache entry changes only by a caller's own fresh read or a broadcast in
  `wiring.rs` (rule 3), and it never decides access: core does, on every read and write (R15). The
  other shared states are the in-flight count (p8/21 R6–R8) and the view cores' places (R17a).
- **A name leaves only through the caller's permissions** (p8/37 R5a). Core's index names every active
  collection: use `Catalog::enum_of` or `list_collections`, never the index itself, in a listing, an
  error or a log.
- **The UI core never runs on an async worker** (p8/37 R17a): everything that parses or steps a
  caller's definition goes through `ViewCores::run`.
- **The route table only grows.** One binary serves every version an install may still be on: a
  route key, path, method or kind never changes or goes (C1, `route_table_only_grows`).
- **Record content is data.** Nothing from a record steers the server; the packaged instructions
  tell the agent so.
- **Config tools follow the meet** (p5/15 C2). A config reader's meet holds `VIEW_SETUP`
  (`systemPermissions.VIEW_SETUP === true`): only then is the types list read, and the four read
  tools listed. A config writer also holds `CUSTOMIZE_APPLICATION`: `plan_config`, `apply_config`,
  `export_config`, `seed_records`. The type enums are the served `readable` / `writable` flags; no
  type list lives in kn-mcp. A types read failure drops the config tools and keeps the record tools.
- **A security-area change is drafted, never made** (p8/06 R17). A `plan`-tier operation's only
  tool is its draft, whose one call is `POST /api/operation-plans`; the person carries it out with
  `kelta approve`. Never add a direct tool for one, and never return a secret member.
- **Plan, then apply exactly the plan** (p5/15 C5). `apply_config` without `planDigest` is refused
  before any request; arguments go to the engine verbatim as the `config-plans` / `config-applies`
  resource, and its refusals come back with their pointers unchanged.
- **The consent's grants** (p5/15 C1, p8/06 R2): the manifest's `permissions.delegated` is
  generated (`node kn-protocol/scripts/agent-grant.mjs`), never hand-edited. The types the system
  grants open, and the read-only grants, are listed in the manifest's `description` and
  `docs/agents/configuration.md`; change both with kn-core's `config_types_opened_by_kn_mcps_grants`.

## Tests

From the kn-dev root:

```bash
cargo nextest run --locked -j 8 -p kn-mcp       # unit tests and the conformance kit in process
cargo clippy --locked --all-targets -p kn-mcp -- -D warnings
cargo nextest run --locked -j 8 -p kn -E 'test(kn_mcp) | test(mcp_initialize_through_the_edge)'
```

The write schemas are read from kn-protocol `schemas/config/` in place: a contract change there
reaches the tools on the next build, and `write_schemas_validate_like_the_protocols` checks that
the dereferenced copy plus the form check gives kn-protocol's verdict.

A change to kn-protocol `modules/kn-mcp/package/` needs `node kn-protocol/scripts/module-packages.mjs`
(the package digest moves) and is a new module version (bump `version` in the manifest and
`Cargo.toml` together).
