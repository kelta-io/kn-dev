# P8.17 — kn-mcp view authoring: the view language readable, view and field checks at plan, and previews

> **Status:** ✅ Built ([#980](https://github.com/kelta-io/kn-dev/pull/980), 2026-12-05). §5 taken as
> recommended when implementation started; Craig may overrule in review; the differences are in §10. **Security slice:** it changes kn-mcp's tools,
> resources and view app (kn-mcp's crates are a security path whole, spec p5/14 C24), core-authz's
> config plan (`config_plan.rs`, spec p5/15), and what kn-ui-core's read-only session lets the view
> app draw (`read_only.rs`, spec p8/10 R23). Craig reviews this spec; the reviewer bot reviews it
> too. Its code PRs never auto-merge (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-core/` (`core-views`, `core-metadata`,
> `core-authz`, `core-model`, `metadata/system/collections/ui-views.json`), `kn-protocol/`
> (`schemas/config/types/ui-views.v1.schema.json`, `schemas/ui/view-corpus.v1.json`,
> `schemas/mcp/`, `modules/kn-mcp/`, `ui/mcp-view/`), `kn-ui-core/`, `kn-sdk-web/`
> (`packages/mcp-view/`), `kn-mcp/`, `acceptance/platform-modules/`, `inventory/` · **Extractor
> session:** the session that adds this file · **Implementer session:** a different session
> (CLAUDE.md → Spec workflow)
> **Reference:** none. Today's Kelta has no agent that writes views. The jobs come from a tenant
> agent session over kn-mcp (Claude, building quote pages, 2026-12-05) that reported 14 gaps; this
> slice answers three of them (items 12, 13 and 14), all about authoring views. Every claim about
> kn-dev was checked at `2f9f941cb` (`main`).
> **Depends on:** [p8/08](08-mcp-view-app.md) (the view app, the relay, R3's check, R9's catalog),
> [p8/10](10-mcp-saved-views.md) (`show_record`, the read-only session, the saved-view check),
> [p8/11](11-view-check-gaps.md) (the corpus), p2/29 (view admission and the definition checker),
> p2/31 (plan and apply), p5/15 (kn-mcp's config tools, `unwritable` reasons), p8/09 R5 (the first
> check a plan runs).
> **Amended by p8/41** ([kn-dev spec p8/41](41-mcp-small-tool-list.md), 2026-12-30): R4: a block index over `max-model-result-bytes` is shortened (R21); R19: `show_record`'s `definition` is listed short (R2).

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. p8/08's terms (view app,
view tool, relay tool, relayable operation, excluded blocks) and p8/10's (read-only session, origin)
are used as defined there. "The meet" is p5/01 C11's two-sided decision.

## 0. Why

An agent wrote `ui-views` items over kn-mcp for a whole working day and learned the view language
by trial and error. Three things made that slow, each confirmed on `main`:

1. **The language is not readable** (item 12). `ui-views.definition` is typed only as `JSON`, with
   the description "The view: kn-protocol ui/view.v1"
   (`kn-protocol/schemas/config/types/ui-views.v1.schema.json`), so `describe_config_type
   ui-views` and `kn://config-types/ui-views` answer nothing about sources, bindings, actions or
   visibility. `kn://docs/views` (`kn-mcp/docs/agents/views.md`) is 48 lines and points back to
   `describe_config_type`. No tool or resource lists the components and their props: which props
   take a binding (`x-kn-bindable`), which slots and events a block has. So the agent never found
   that `kn.button`'s `click` event can run an `invoke` action with adapter `flow` and operation
   `flow.launch` (view.v1 `$defs/action`, `$defs/flowLaunchInput`). It reported "buttons can only
   open pages", which is not true. And a check's message hid what was wrong: "The action is
   missing a required member" (`core-views/src/definition.rs:1487`) is reported at
   `/actions/<name>`, never at the member. The member was `routeId` or `nodeId`.
2. **`plan_config` does not run the view and field checks** (item 13). A plan only compares
   (spec p2/31 R28: "stage 8 validators … run only at apply"). The view checker runs in the
   `ui-views` validator hook (`core-authz/src/views.rs` `ViewDefinition`), and the field rules in
   the `fields` validator hooks (`core-metadata` `fields.rs`, `formulas/rules.rs`,
   `picklists.rs`, `rollups.rs`, `auto_number.rs`, `owner_rules.rs`). The agent got a clean plan
   three times and then a `422` at apply. `kn://docs/views` says so ("run on the plan's apply").
   p8/09 R5 already runs `metrics`' write check in the plan (`config_plan.rs` `metric_problems`).
   This slice does the same for views and fields.
3. **Nothing previews what the agent is building** (item 14). `show_view` cannot draw a record
   list: `kn.record-list` is an excluded block (`kn-sdk-web/packages/mcp-view/src/excluded.ts`,
   "deletes records and writes its list views"), so it is missing from
   `kn-protocol/ui/mcp-view/catalog.json`. `show_record` (p8/10 R12) draws only the record page
   core resolves for a saved collection. And a model-written definition may not hold `navigate`,
   `submitForm` or `invoke` (p8/08 R3), which every real record page has. So the agent can never
   see a draft record page drawn on a real record before it saves it.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| A JSON field's `schema` (the `$id` of a kn-protocol schema core embeds), which the generated config type schema turns into a `$ref` with the schema in `$defs`, as `components.slots` does | `core_model::FieldSpec.schema` (`spec.rs:617`), `core_metadata::schema::embed`, `core_model::protocol` | R1: the view language inside `describe_config_type ui-views` |
| `describe_config_type` and `kn://config-types/{type}`: core's `getConfigType` as the caller, passed through | kn-mcp `config_tools.rs`, `resources.rs`; spec p5/15 C3, C15 | R1 |
| The view app's catalog in the `Descriptor::from_record` shape | `kn-protocol/ui/mcp-view/catalog.json` (44 blocks), embedded by kn-mcp (`view.rs` `COMPONENTS`) | R4–R5, R19 |
| The tenant's catalog: `components` rows (`displayName`, `description`, `propsSchema` with `x-kn-bindable`, `slots`, `events`, `placements`, `renderers`, `bundle`) | system collection `components` (`agent.read: true`, `kn-protocol/generated/system-collection-agents.json`), read through `GET /api/admin/config/types/components/items` | R4–R5 |
| The one check of a plan before p8/17: `metrics`' write check, refusing the plan `422 METRIC_INVALID` at the item's `content` pointer | `config_plan.rs` `compute_plan` → `metric_problems` (p8/09 R5) | R9–R14 follow its shape |
| `unwritable` with a reason, and a delegated check that is never decided one-sided | p5/15 C7 (b), C8; `config_plan.rs` `for_caller`, `Reason::Delegated` | R13 |
| The read-only session: no write control, and nothing but a `GET` leaves the core | kn-ui-core `read_only.rs` (p8/10 R14) | R17–R18 |
| The saved-view check, admitting `submitForm` and `invoke` (drawn inert) and `navigate` to a listed route | kn-mcp `view.rs` `check_saved` (p8/10 R11) | R20 |
| The core read that resolves a record page and lists the caller's routes | `GET /api/agent-record-pages/{collection}` (`getAgentRecordPage`, p8/10 R8) | R20 |

## 1. Scope

Inventory rows: `mcp.view-app` (previews), `mcp.admin-ui-tools` (authoring views over the config
tools: the plan's checks), `mcp.resources` (the language and the catalog readable),
`mcp.agent-parity` (one new tool). No inventory row is p2/31's plan itself; R9 amends its spec.

1. **The view language, readable** (R1–R8). `describe_config_type ui-views` answers the whole
   `view.v1` schema. A new tool `describe_view_components` (and the resources `kn://components`
   and `kn://components/{key}`) answers the component catalog: an index, then each block's
   props schema with its `x-kn-bindable` marks, slots and events. `kn://docs/views` is rewritten
   around them, with worked examples (a flow button among them). A definition check that names
   a missing member points at that member and names it.
2. **View and field checks at plan** (R9–R16). `plan_config` (core's config plan) runs, for each
   `ui-views` and `fields` item it writes, the same save checks the apply runs, except those that
   read records or take locks. It runs them against the plan's end state, so a view over a
   collection the same plan creates checks. A problem refuses the plan with the code the apply
   would give, at the item's pointer, all problems at once. A check the planning caller cannot
   decide keeps the step `unwritable` with a reason. The digest does not change.
3. **Previews** (R17–R23). The view app draws `kn.record-list` read-only. `show_record` takes an
   optional unsaved `definition` and draws it on a real record, as a draft.

Out of scope:

- **Writes from a View** (p8/08 §5 Q4, p8/10 §4): a preview's buttons draw inert (R21);
- **Workspace links in model-written views** (p8/10 §5 Q4, decided: admin-written pages only). A
  preview is model-written, so it gets no links (R21);
- **The other excluded writing blocks** (`kn.stage-path`, `kn.tree`, `kn.favorite-toggle`): p8/10
  §5 Q3 stands, one amendment per block;
- **Checks at plan for other config types** (`validation-rules` since 2026-12-27; `collections`, `ui-routes`, `ui-slot-assignments`,
  `list-views`, …): §5 Q1;
- The other eleven reported gaps. Some are their own specs (p8/15 the editable related list, p8/16 reactive forms, p8/18 the small view fixes).

New black-box cases: `acceptance/platform-modules/tests/mcp-view-authoring.spec.ts`
(`forSlice('p8/17')`, JSON-RPC and browser cases as p8/08's) and
`acceptance/api/tests/config/plan-checks.spec.ts` (the plan's checks through the config API).
The Phase 8 gate list gains both files.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A plan writes nothing and holds no write lock: it reads under p2/20's snapshot program (read-only, repeatable read). The checks R9 adds read only, in that program. | p2/31 R10 |
| K2 | The apply runs every save check again, on the real writes, whatever the plan said. A plan is still a preview: a check that reads records (R11's apply-only list) can still refuse the apply, atomically. | p2/31 R28 (amended by R9), R36 |
| K3 | `plan.digest` covers only what p2/31 R24 lists. Caller-dependent results (`selfLockout`, `unwritable`) stay outside it. | p2/31 R24 |
| K4 | A delegated caller's check is decided on the meet pinned at admission, never one-sided on the caller's own profile; a check that cannot be is `unwritable` `reason: "delegated"`. | p5/15 C7 (b), C8 |
| K5 | Every read a View makes goes through `view_request`, as the caller, and only for a relayable operation; the View holds no token and opens no connection. | p8/08 R6, R13–R15 |
| K6 | A View never writes: it opens a read-only session for every origin, and nothing but a `GET` leaves the core. | p8/10 R14 |
| K7 | kn-mcp keeps nothing between requests; every tool acts as the caller through the delegated token. | p5/14 C10–C13 |
| K8 | kn-mcp's docs name config types and point to `describe_config_type`; no doc copies a schema. | p5/15 C15 |

## 3. Deliberate changes

### A. The view language, readable

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`ui-views.definition` names its schema.** The field gains `schema` `https://schemas.kelta.io/kn-protocol/schemas/ui/view.v1.schema.json` (`kn-core/metadata/system/collections/ui-views.json`), and `core_model::protocol` embeds `ui/view.v1.schema.json`. The generated `ui-views.v1.schema.json` then holds `definition` as a `$ref` to `view.v1`'s `$id`, which resolves to the whole schema embedded under `$defs/view.v1` (as `components.v1` holds `component.v1`). So `describe_config_type ui-views` and `kn://config-types/ui-views` answer the language: state, sources (`query`, `record`, `aggregate`, `metric`, `module-route`), the binding forms (`$state`, `$source`, `$route`, `$message`, `$formula`), the six action kinds (`invoke` with adapter `flow` and `flowLaunchInput` included), nodes, slots, events and `visible`. The schema is descriptive: a JSON field's `schema` is not checked on write (`core-metadata/src/validate.rs` checks the field *type's* `type_schema`, never `spec.schema`), so the `ui-views` validator hook stays the one check and no stored view changes verdict. `view.v1` holds no `x-kn-ref`, so the config graph does not change. The type's `schemaHash` moves; nothing is in production, so no tree migrates; a sealed export made before it is re-exported (§3 C1). | yes | One source for the language, the contract itself (rule 9). An agent reads it where it already reads every other config type (K8), and a member who shows a view already gets it as `show_view`'s input schema (p8/08 R2) |
| R2 | **The meta-schema admits it.** `checks::config_type_problems` (P14, the generated schema against the config type meta-schema) passes with `view.v1` embedded. If the meta-schema refuses a keyword `view.v1` uses (it has `oneOf`, `if`/`then` and `dependentRequired`), the implementer widens the meta-schema for embedded `$defs` only, in this PR, and says so in §10. The generated `components.v1` already embeds `component.v1`'s combinators, so none is expected. | no | R1 must not fail the registry build |
| R3 | **A missing member is named.** In `core-views`, every diagnostic about a missing required member is reported at the member's own pointer and names it: <ul><li>`check_action` (`definition.rs:1487`) reports one `VIEW_ACTION_INVALID` per missing member at `/actions/<name>/<member>`, message "The action needs `<member>`" (`routeId` for `navigate`, `nodeId` for `openDialog`/`closeDialog`/`submitForm`, `name` and `value` for `setState`, `message` and `severity` for `toast`, `adapter` and `operation` for `invoke`), and then stops checking that action;</li><li>`VIEW_PROP_REQUIRED` (`definition.rs:1046`) keeps its pointer and says "The prop `<name>` is required";</li><li>`value.rs`'s "A required member is missing" keeps its pointer and says "The member `<name>` is required".</li></ul> A unit test walks every definition in `view-corpus.v1.json` that is refused for a missing member and checks that the pointer's last segment is the member and the message names it. The corpus gains a case for each action kind with its required member left out. kn-ui-core's `check.rs` and `@kn/blocks`' `check.ts` (the client mirrors p8/11 keeps in step with the corpus) follow. | yes | "missing a required member" with no member sent the agent guessing. A pointer an agent can follow is the one thing p8/08 R3 promised |
| R4 | **`describe_view_components`.** A new hand-written kn-mcp tool, listed to a caller to whom `show_view` is listed (p8/08 R1) or who reads config types (p5/15 C2). Annotations `readOnlyHint: true`, `openWorldHint: false`. Input `{keys?, catalog?}`: `keys` an array of 1–20 component keys; `catalog` `tenant` or `view-app`. <ul><li>**Which catalog.** `tenant` is the tenant's `components` rows, read as the caller through `GET /api/admin/config/types/components/items` (paged to the end, at most 500 rows); it is offered only to a config reader (`VIEW_SETUP` on the meet), and is the default for one. `view-app` is the view app's catalog, `catalog.json` embedded in kn-mcp; it is the default, and the only choice, for any other caller.</li><li>**Without `keys`, an index:** for each block, sorted by key: `key`, `version`, `displayName` and `description` (the tenant row's; the view app's entries take them from the tenant catalog when the caller reads it, else from kn-shell's seeded catalog `kn-shell/catalog/components.json`, §10), `placements`, `slots` (names, `multiple`), `events` (names), `bindable` (the names of the props whose schema has `x-kn-bindable: true`, at any depth, as JSON pointers into `props`, `*` standing for any array index or map key), `required` (the props' `required`), and `viewApp` (whether the view app draws it). A `bundle: setup` block is listed only in the `tenant` catalog and says `"setup": true`.</li><li>**With `keys`, the descriptors:** for each key, the whole entry: the index's members plus `propsSchema` as stored (with its `x-kn-*` annotations), `stateInit` and `a11y`. An unknown key is one error `COMPONENT_NOT_FOUND` at `/keys/<n>` in the answer's `errors`; the others still answer. When no key is known the call is a `404` tool error `COMPONENT_NOT_FOUND` with those errors.</li></ul> The result is bounded by `max-result-bytes` (K4 of p8/08); an index over it is `RESULT_TOO_LARGE`, whose hint says to pass `keys`. | yes | The props of a block are tenant data (module packages add blocks) for a saved view, and the view app's fixed list for `show_view`: two catalogs, one tool, the caller's own view of each. An index first keeps the common call small; a model asks for the few blocks it uses |
| R5 | **The same as resources.** `kn://components` (the index of the caller's default catalog) and the template `kn://components/{key}` (one descriptor) answer R4's documents as `application/json`, as the caller. An unknown or unreadable key is JSON-RPC `-32002`, as `kn://config-types/{type}` answers (p5/15 C15). | yes | Clients that read resources get the same documents; clients that only call tools (Claude Desktop) have R4 |
| R6 | **`kn://docs/views` rewritten.** `kn-mcp/docs/agents/views.md` becomes the authoring guide. It names its tools and points to `describe_config_type ui-views` and `describe_view_components` for every member and prop (K8: it copies no schema). Its sections: <ol><li>the shape of a definition (`schemaVersion`, `state`, `sources`, `actions`, `nodes`) and node ids;</li><li>sources: one example of each kind, and what a `$source` path starts at (the JSON:API document, p8/11);</li><li>bindings: the five forms, where each may appear (`x-kn-bindable` props, action inputs, `visible`), and a `$formula` example;</li><li>events and actions: a node's `events` map names actions in order; the six kinds with their required members (R3); **a button that runs a flow**: `kn.button` `events: {"click": ["runQuote"]}` with `runQuote` `{"kind": "invoke", "adapter": "flow", "operation": "flow.launch", "input": {"flow": "<name>", "collection": "<c>", "id": {"$route": "id"}}}`, the confirmation dialog the shell shows, and that placing one needs `MANAGE_WORKFLOWS`;</li><li>visibility (`visible` true or a binding; presentation only, never security);</li><li>record pages: `kn.record-detail` and the blocks that need it as an ancestor (p8/11), `ui-slot-assignments` `detail.page`, and `$route.id`;</li><li>the loop: `describe_view_components`, write, `show_record {collection, id, definition}` or `show_view` to see it, `plan_config` (which now checks it, R9), `apply_config`;</li><li>`offeredToAgents` (moved from today's text).</li></ol> Each example definition in the doc passes `core_views::validate` against the seeded catalog (a test extracts and checks them). | yes | The guide is the shortest path to a definition that checks. The flow button is in it because its absence made an agent report a missing feature |
| R7 | **Pointers in the other docs.** `kn://docs/view-app` (p8/08 R18) and `kn://docs/configuration` point to `describe_view_components` and R9's plan checks; `show_view`'s and `plan_config`'s descriptions say "the plan checks views and fields". kn-mcp's instructions name `describe_view_components`. | yes | Agents pick tools by their descriptions |
| R8 | **Telemetry.** `kn_mcp_tool_calls_total{tool}` gains `describe_view_components`; `kn_mcp_catalog_reads_total{part}` gains `components/ok` and `components/error`. No key is a label (p5/14 C19). | no | Operators see how often agents read the catalog |

### B. View and field checks at plan

| # | Rule | Visible? | Why |
|---|---|---|---|
| R9 | **The plan runs the save checks of `ui-views`, `fields` and `validation-rules`** (the last added 2026-12-27, Q1). (amends p2/31 R28.) In `compute_plan`, right after `metric_problems`, the plan runs the checks R11 lists for every `ui-views`, `fields` and `validation-rules` item it writes (created, updated, replaced or reset; an item equal to the stored one is not checked, as p8/09 R5). R28's sentence becomes: "A plan runs the definition-only save checks of `metrics`, `ui-views`, `fields` and `validation-rules` (R9 of p8/17); every other stage 8 validator and every data check runs only at apply." | yes | Three clean plans failed at apply in one day. A check that needs no record can run where the agent can still fix the item |
| R10 | **Against the plan's end state.** The checks read an **end state**: the stored definitions with the plan's desired items laid over them, and the plan's deletes taken out. It covers the inputs the checks read: `collections` and `fields` (names, types, `required`, defaults, references, `applicableWhen`, formulas, rollups), `global-picklists`, `field-types`, `ui-routes` (names), `flows` (names), `metrics` (names and dimensions), the component catalog and the module routes (both stored only: a plan does not write them). It is built once per plan from `Snapshot` and `Desired` (both already in `compute_plan`), never from a write. Each check is one function over its inputs, and its two callers pass them: the apply's hook reads them from its transaction as today, the plan from the end state. For views, that is a `core_views::Catalog` over the end state (`TenantCatalog`'s members: components, routes, collections' fields, flows, operations, module routes, metrics) with the same `Known` the apply would give this caller (R13). For fields, the end state replaces the definition reads of `fields.rs` (`tenant_catalog`, the collection's sibling fields), `formulas/rules.rs` (the collection schema), `picklists.rs` (`store::list` of the picklists and fields) and `rollups.rs`. | no | A view over a collection the same plan creates is the common case for an agent; checking against the stored state alone would refuse it. `metrics`' check (p8/09 R5) reads the same end state, in the plan's and the apply's computation. One function, two callers, so the plan and the apply cannot drift (as p8/09 R5's `plan_problems`) |
| R11 | **What runs, closed.** A list in `core-metadata` (`plan_checks::CLASSIFIED`) names every validator hook bound on `ui-views`, `fields` and `validation-rules` as `plan` or `apply-only` with a reason. <ul><li>**`plan`:** the `ui-views` `ViewDefinition` checks (`offer_problem`, the size limit, `core_views::validate` with the portability renderers, `outlet_problem`) and `ViewName`; the `fields` rules of `FieldRules` (name, type known and active, `typeConfig`, reference target, `inverseName`, name unique in its collection), `formulas::rules` (the formula compiles against the end-state collection), `picklists::Rules` (values and dependencies), `rollups::Rules` (the definition), `auto_number::Rules`, `owner_rules::OwnerRules`, `conditions::problem` (p8/13 R1–R3) and the system-definition guard; the `validation-rules` check of `rules::Rules` (a user collection, the formula compiles to a boolean over the end-state collection and reads no protected field, its literal calendars exist, `errorField` is served).</li><li>**`apply-only`,** each because it reads records or takes a lock: the DDL and its lock timeout, a required field on a collection that has rows, unique and rollup backfills, `conditionViolations` (p8/13 Q2: information, already in the plan), quotas, the limit of rules per collection (it counts stored rows), and the author limits of p2/41 (`VIEW_AUTHOR_NOT_PERMITTED`, decided by core-authz's `author` before the hook; the plan already decides writability, R13).</li></ul> A unit test reads the hooks `wiring::bind` binds on these types and fails on one the list does not name. So a new validator (p8/16's `derive`, for one) decides at once whether a plan runs it. Built (§10): three parts of `plan` hooks read stored rows outside the definition and stay at apply: `user-definitions`' inverse-name contract (other collections' stored relationships), `rollups`' guard on deactivating a rollup's source, and the author limits (R13). | no | "The checks run at plan" must be a fact a test keeps, not a hope; the list is also what the docs quote (R16) |
| R12 | **A problem refuses the plan.** Any problem refuses the plan with `422`, one JSON:API error per problem, every problem of every checked item at once (at most `config.plan.max-problems`, a new platform setting, integer 10–1000, default 200; past it `meta.truncated: true`). Each error carries the **code the apply would give** (`VIEW_INVALID` with `meta.diagnostic` the `core-views` code, `VIEW_CHROME_OUTLET`, `VIEW_TOO_LARGE`, `VIEW_NOT_OFFERABLE`, `VALIDATION_FAILED`, `FORMULA_INVALID`, `unique`, …), its `detail`, `meta.item` `{type, key}`, and `source.pointer`: in the items form `/data/attributes/items/<n>/content/<attribute>…` (for a view, `…/content/definition` plus the diagnostic's pointer), in the files form `/data/attributes/files` with the item named in `detail`, as p8/09 R5. `METRIC_INVALID` (p8/09 R5) joins the same list, so a plan names metric, view and field problems together. | yes | The agent fixes everything in one round. The apply's codes, so the agent learns one vocabulary. Refusing (not a `200` with a problem list) is p8/09's precedent and keeps "a plan that answers is a plan that applies, but for data" (§5 Q2) |
| R13 | **Who decides.** The checks run as the planning caller, on the meet pinned at admission for a delegated caller (K4). `Known` is the apply's: `flows: true`; `operations` and the module routes from the meet's `MODULE_OPERATIONS_READ`; `metrics: true`. A step `for_caller` finds `unwritable` (p5/15 C7) is not checked. The author limits (`author-limits`, `flow-launch-author`) read the writer's placements and held permissions on the write, so they stay apply-only (R11): a delegated plan of a view the meet may not author answers `200` and the apply refuses it on the meet (`403 VIEW_AUTHOR_NOT_PERMITTED`, p5/15 C7 (b)); the plan never reports them as passed. `operations` is true for every planner: the hook learns module operations with `MODULE_OPERATIONS_READ` (`VIEW_SETUP`) on the writer's profile, and a planner holds `VIEW_SETUP` on the meet. A non-delegated caller is checked exactly as the apply would check them. | yes | One decision per caller, the apply's. A check that cannot be decided stays a reason, never a pass |
| R14 | **The digest does not change.** The checks add nothing to `plan.digest` (K3): a refused plan has no digest, and a plan that passes has the digest it had before this slice. An apply of that digest runs every check again (K2). `plan-vectors.json` (p2/31) does not change. | no | K3; the digest binds the tree, not a verdict |
| R15 | **Bounds.** The checks run inside the plan's deadline (`config.apply.deadline-seconds`, which `config_plan::bounds` gives the plan too) and its read-only transaction (K1). The end state is built in memory from the snapshot the plan already read; the extra reads are the component catalog (once per plan, bounded by `ui.views.catalog-max-components` and `ui.views.catalog-max-bytes` as `TenantCatalog::load`) and the flow, operation, module-route and metric names the planned views use (one query each, as the hook). A plan with no `ui-views` or `fields` item reads nothing more. | no | A plan stays cheap |
| R16 | **The docs say it.** `kn://docs/views` and `kn://docs/configuration` say the plan checks views and fields against the plan's end state, list R11's apply-only checks in one sentence, and drop "run on the plan's apply". kn-core `docs/config-types.md` → Plan and apply says the same. | yes | The old text was the bug's description |

### C. Previews

| # | Rule | Visible? | Why |
|---|---|---|---|
| R17 | **`kn.record-list` draws read-only.** In a read-only session (p8/10 R14), `kn.record-list`: <ul><li>draws no New, Edit, Delete, row-action, bulk-select or inline-edit control (it asks the session's object permissions, which report `create`, `edit` and `delete` false, p8/10 R14);</li><li>reads **no list view** and draws no list-view picker, mode switcher or save control, whatever its `views` prop says: it draws the columns, sort and filters its props give (`columns`, `columnLayout`, `defaultSort`, `filters`, `fixedFilters`) in table mode. It reads neither `/api/list-views` (a system collection the relay refuses, p8/08 R14.3) nor `/api/me/list-views`, and writes no own setting (`ui.list.mode-choices`);</li><li>pages, sorts, filters and searches through `listRecords` (claimed, relayable); it draws the plain table whatever `views` says, so it never groups and reads no `_aggregate` (§10); reference display values through the target's `listRecords`, and a target the relay refuses shows the id;</li><li>links a row only to a route the View's synthetic manifest lists (p8/10 R18): a saved view or record page links rows to the workspace, a model-written view does not.</li></ul> Every other read it would make in a read-only session is listed in a test, each admitted by R14 of p8/08 for a caller who may list the collection, or not made. | yes | The list is the block a quote page needs most (its lines). p8/10 §5 Q3 asked for one amendment per block, with its own test; this is that amendment for `kn.record-list` |
| R18 | **Its catalog entry.** `kn.record-list` leaves `excluded.ts`, so `kn-protocol/ui/mcp-view/catalog.json` gains it (checked by diff, p8/08 R21). kn-ui-core's `only_excluded_blocks_write_or_use_ports` (p8/10 R16) runs it in a read-only session with no admitted case, and a new test `read_only_record_list_has_no_write_controls` drives it with a full manifest (routes, every permission, `views: true`, `rowActions: ["edit", "delete"]`) and asserts no write control, no list-view read and no non-`GET` effect. p8/08 R3's refusal of `kn.data-table` `rowActions` stays; a model-written `kn.record-list` with `rowActions` is refused the same way (`VIEW_ACTION_INVALID` at its pointer), and a saved one draws them absent. | yes | p8/08 R9's rule stands: a block the View lists is a block it can draw, and a test keeps it honest |
| R19 | **`show_record` takes a draft.** `show_record`'s input becomes `{collection, id, definition?, title?}`. Without `definition` it is p8/10 R12, unchanged. With it, `definition` is a `view.v1` object (the record page the agent is writing, unsaved), and `title` 1–120 characters. kn-mcp: <ol><li>applies `max-view-bytes` (p8/08 R3) to `definition`;</li><li>calls `getAgentRecordPage` as the caller, exactly as R12 does, so a collection the caller cannot read, or a system collection, is refused the same way (`COLLECTION_NOT_FOUND`), and the answer's `routes` are known;</li><li>checks `definition` (R20) and draws it in place of the resolved page.</li></ol> kn-mcp does not read the record (p8/10 R12): a missing or unreadable id is the record block's own state in the View. | yes | "Show me my draft on this quote" is one call. Reusing `getAgentRecordPage` keeps one collection check and gives the route names R20 checks against, with no new core read |
| R20 | **The draft's check.** p8/10 R11's saved-view check, with two differences: `max-view-bytes` applies (R19), and the definition must bind `$route.id` (else `INVALID_ARGUMENT` at `/definition`, "a record page binds $route.id"). So `navigate` is admitted when its `routeId` is a route of the answer's `routes` (else `VIEW_ACTION_UNRESOLVED` at its pointer, R3); `submitForm` and `invoke` are admitted; an excluded block, a `module-route` source or a source over a collection outside the caller's non-system readable set is refused at its pointer. A failure is the tool error `422 VIEW_INVALID`, one error per diagnostic at its pointer under `/definition`. | yes | A draft record page holds the buttons and links the saved page will; refusing them (p8/08 R3) made previewing a real page impossible. The routes check tells the agent now that a route name is wrong |
| R21 | **A draft draws inert and unlinked.** The result is p8/10 R10's `structuredContent` with `origin` `draft`, `view` `null`, `params` `{collection, id}` (`id` also as the `$route.id` value), `routes` `[]` and `readOnly` `true`, so the View links nothing (p8/10 §5 Q4: links on admin-written pages only). Its `navigate`, `submitForm` and `invoke` actions emit `inert` in the read-only session (p8/10 R14), and the View's inert toast for `origin` `draft` says "This is a draft your agent wrote. Its buttons work once it is saved in Kelta." The caption (p8/10 R19) for `draft` is "A draft drawn by your agent, not saved". The text block says the page is a draft, not saved, and how to save it (`plan_config` with a `ui-views` item and its `ui-slot-assignments` `detail.page`). `structuredContent` moves to `contractVersion` 3 (adds the origin `draft`); the View accepts 1, 2 and 3. | yes | A person must never mistake a model's draft for their workspace's page. Inert buttons with a reason are p8/10 R15's pattern |
| R22 | **Reads stay the relay's.** A draft adds no relayable operation and no core read beyond `getAgentRecordPage`: every read its blocks make is a `view_request` admitted by p8/08 R14 (K5). `getAgentRecordPage` stays not relayable (p8/10 R20). | no | K5, K6 |
| R23 | **Telemetry.** `kn_mcp_saved_views_total{outcome}` (p8/10 R13) gains `draft` (shown) and `draft-invalid`. | no | Operators see whether agents preview |

### D. Contracts, docs, security paths

| # | Rule | Visible? | Why |
|---|---|---|---|
| R24 | **The agent surface.** `describe_view_components` claims `listConfigItems` in `CLAIMS` (`operations.rs:84`) beside `list_config_items` and `get_config_item`; no operation changes tag. `node kn-protocol/scripts/agent-surface.mjs --check` passes. | no | p8/04's guard |
| R25 | **The module.** kn-mcp's new version (manifest and `Cargo.toml` together) lists `describe_view_components` and the two resources in its description; the consent and the delegated grant do not change (the components rows are read with the config reader's existing grant). | yes | Rule 1; the admin sees the reach, which does not grow |
| R26 | **Contracts.** kn-protocol: `schemas/config/types/ui-views.v1.schema.json` (regenerated, R1), `schemas/ui/view-corpus.v1.json` (R3's cases), `schemas/mcp/view-result.v1.schema.json` (`contractVersion` 3, origin `draft`), `schemas/mcp/components.v1.schema.json` (new: R4's index and descriptor documents), `ui/mcp-view/catalog.json` (R18), `openapi/core/config-plans.yaml` (the plan's `422` problems, R12), `modules/kn-mcp/` (R25). | yes | Rule 9 |
| R27 | **Security paths.** No new path: `config_plan.rs`, kn-mcp, `@kn/mcp-view` and `read_only.rs` are listed. The PR touches them, so it waits for Craig's review. | no | Rule 10 |

### Design calls

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `ui-views`' type `schemaHash` changes (R1). Only a sealed export's manifest carries the hash, and the plan refuses a sealed tree whose hash differs from the server's (`TREE_INVALID`, `core-config` `tree.rs`). An export made before R1 is re-exported, or planned as an authored tree (its items without the manifest), which carries no hash and plans as it did. | no | Nothing is in production; no migration needed |
| C2 | The language reaches the agent through `describe_config_type`, not a copied resource (K8), and the catalog through a tool, not only resources: Claude Desktop's model does not read resources on its own. | yes | §5 Q3 |
| C3 | The plan's checks refactor each in-scope validator into "read inputs" and "judge", the judge shared by the hook and the plan. No check is written twice. | no | Drift is the failure this slice fixes |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A dry-run apply in a rolled-back transaction as the plan's check | It would take the apply's locks (the tenant guard, the metadata fence, DDL) and hold a write transaction, which K1 forbids, and it would block the tenant for every plan | p2/31 R10, R30 |
| A JSON Schema check of `definition` on write | `core-views` is the one check; a JSON Schema `oneOf` failure names the wrong branch. R1's schema is for reading | `core-views/src/definition.rs` |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Which types does the plan check?** This slice: `metrics` (p8/09), `ui-views` and `fields`, the
  three the reported failures and p8/09 cover. `collections`, `ui-routes`, `ui-slot-assignments` and
  `list-views` have definition-only checks too. *Recommendation:* these two now; R11's classification
  list is per type, so each further type is a small amendment with its own list entries. An agent
  also writes collections, so `collections` is the likely next.
  *Amended 2026-12-27:* `validation-rules` joined, after a plan passed a rule whose formula the apply
  refused.
- **Q2. Refuse the plan, or answer it with problems?** *Recommendation:* refuse, `422` with every
  problem (R12), as p8/09 R5 does. A plan that answers `200` then applies, except for data checks.
  The alternative (a `problems` member in a `200` plan) shows the steps beside the problems but
  makes "plan answered" mean less.
- **Q3. The catalog as a tool, or as resources only?** *Recommendation:* both (R4, R5). kn-mcp's other
  reference data (`kn://config-types/{type}`) is both a tool and a resource for the same reason.
- **Q4. List views in a read-only `kn.record-list`?** *Recommendation:* none (R17): the shared list
  views are a system collection the relay refuses, and a picker that offers only personal views would
  differ from the app. The alternative relays `listOwnListViews` for the caller's own views.
- **Q5. A draft through `show_record`, or a new tool?** *Recommendation:* `show_record {…, definition}`
  (R19): one tool for "this record's page", with or without a draft. A new tool `preview_record_page`
  would repeat R12's collection check and listing rule.
- **Q6. `show_view` drafts of non-record pages?** A model-written `show_view {definition}` still refuses
  `navigate`, `submitForm` and `invoke` (p8/08 R3). A draft home page with a flow button cannot be
  previewed. *Recommendation:* not in this slice: a draft of a non-record page has no core read that
  checks its routes (R20 uses `getAgentRecordPage`'s). If agents ask, add `draft: true` to
  `show_view` with R20's check and no route admitted.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| K1, R15 | `kn_core::authz_it::plan_checks::plan_checks_hold_no_write_lock` (the plan answers while another transaction holds the stored rows for update); `core_authz::config_plan::tests::a_plan_without_views_or_fields_checks_nothing` | kn-core integration; kn-core unit |
| K2 | `plan-checks.spec.ts › a data check still refuses at apply, atomically` (a required field added to a collection with rows) | black-box |
| K3, R14 | `plan-checks.spec.ts › a checked plan's digest is the unchecked plan's`; `core-config::plan::tests` vectors unchanged | black-box; kn-core unit |
| K4, R13 | `kn_core::authz_it::delegated::{a_delegated_plan_checks_views_on_the_meet, a_delegated_view_check_never_passes_one_sided}` (an author limit stays the apply's) | kn-core integration |
| K5, R22 | `mcp-view-authoring.spec.ts › a draft's reads are view_request calls`; `kn-mcp view::tests::agent_record_page_stays_not_relayable` | black-box; kn-mcp unit |
| K6 | covered by R18's tests | — |
| K7 | `kn-mcp view::tests::describe_view_components_reads_as_the_caller` | kn-mcp unit |
| K8 | `kn-mcp resources::tests::no_doc_copies_a_schema` (no doc holds a JSON Schema object) | kn-mcp unit |
| R1 | `kn_core::tests::published_config_schemas_are_generated` (the regenerated `ui-views.v1`, `definition` a `$ref` to the embedded `view.v1`); `core_metadata::schema::tests::ui_views_definition_embeds_view_v1`; `core_metadata::graph::tests::ui_views_references_unchanged`; `authz_it::plan_checks::a_stored_view_keeps_its_verdict` (the hook is the only check); `mcp-view-authoring.spec.ts › describe_config_type ui-views answers the action kinds` | kn-core unit and integration; black-box |
| R2 | `core_model::registry::tests::built_from_embedded_package_without_db` (P14 passes with `view.v1`) | kn-core unit |
| R3 | `core_views::tests::a_missing_member_is_named_at_its_pointer` (every action kind), `::corpus_missing_members_point_at_the_member`; `view-corpus.v1.json` cases run by kn-core, kn-ui-core `check.rs` and `check.ts`; `mcp-view-authoring.spec.ts › show_view names routeId at /definition/actions/go/routeId` | kn-core, kn-ui-core, kn-sdk-web unit; black-box |
| R4 | `mcp-view-authoring.spec.ts › the index lists bindable props, slots and events`, `› keys answer whole descriptors`, `› an unknown key is COMPONENT_NOT_FOUND and the others answer`, `› a member gets the view-app catalog only`, `› a config reader's tenant catalog lists setup blocks marked setup`, `› an index over max-result-bytes hints keys`; `kn-mcp components::tests::bindable_pointers_at_any_depth`, `::view_app_entries_carry_descriptions`, `::tenant_catalog_marks_setup_and_view_app_blocks`, `::documents_match_the_contract` | black-box; kn-mcp unit |
| R5 | `mcp-view-authoring.spec.ts › kn://components and kn://components/{key} read as the caller`, `› an unknown key is -32002` | black-box |
| R6 | `kn-mcp resources::tests::views_doc_examples_check` (each example validates against the seeded catalog), `::views_doc_names_the_flow_button` | kn-mcp unit |
| R7 | `kn-mcp catalog::tests::descriptions_name_the_plan_checks`, `lib::tests::instructions_name_describe_view_components` | kn-mcp unit |
| R8 | `kn-mcp metrics::tests::component_reads_are_closed_labels` | kn-mcp unit |
| R9 | `plan-checks.spec.ts › an invalid view refuses the plan with VIEW_INVALID at its pointer`, `› an invalid field refuses the plan with its apply code`, `› an invalid validation rule refuses the plan with its apply code`, `› an unchanged invalid item is not checked`; `kn_core::authz_it::plan_checks::a_bad_validation_rule_refuses_the_plan` | black-box; kn-core integration |
| R10 | `plan-checks.spec.ts › a view over a collection the same plan creates passes`, `› a view over a field the same plan deletes is refused`, `› a formula over a field the same plan adds compiles`, `› a validation rule over a field the same plan adds compiles`; `kn_core::authz_it::plan_checks::{a_view_over_a_collection_the_same_plan_creates_passes, a_view_over_a_field_the_same_plan_deletes_is_refused, a_metric_over_what_the_same_plan_creates_plans_and_applies, a_metric_is_refused_by_the_plans_end_state}`; `core_authz::config_plan::tests::end_state_overlays_desired_and_drops_deletes`; `core_metadata::plan_checks::tests::hook_and_plan_share_each_judge` | black-box; kn-core unit |
| R11 | `core_metadata::plan_checks::tests::every_bound_validator_is_classified` (the hooks `wiring::bind` binds on `ui-views`, `fields` and `validation-rules`), `::apply_only_entries_have_reasons` | kn-core unit |
| R12 | `kn_core::authz_it::plan_checks::{invalid_items_refuse_the_plan_with_the_apply_codes, files_form_points_at_files_and_names_the_item}`; `plan-checks.spec.ts › every problem of every item at once`, `› metric, view and field problems in one answer`, `› past config.plan.max-problems meta.truncated`, `› files form points at files and names the item`; `kn_core::tests::plan_problem_settings_definition` | black-box; kn-core unit |
| R13 | see K4; `plan-checks.spec.ts › a non-delegated caller is checked as the apply checks` | kn-core integration; black-box |
| R16 | `kn-mcp resources::tests::views_doc_has_no_apply_only_claim` | kn-mcp unit |
| R17 | `kn-ui-core read_only::tests::record_list_reads_no_list_view`, `::record_list_without_aggregate_has_no_totals`, `::record_list_reference_refused_shows_id`, `::record_list_reads_are_listed` (every read in a read-only session against the relayable list); `mcp-view-authoring.spec.ts › show_view draws a record list read-only`, `› a saved view's list links rows to the workspace`, `› a model-written list links no row` | kn-ui-core unit; black-box (browser) |
| R18 | `packages/mcp-view/src/catalog.test.ts › kn.record-list is kept`; `kn-ui-core models::tests::only_excluded_blocks_write_or_use_ports`, `::read_only_record_list_has_no_write_controls`; `mcp-view-authoring.spec.ts › a model-written record-list with rowActions is VIEW_ACTION_INVALID`; the `MCP view app` job's diff check | kn-sdk-web unit; kn-ui-core unit; black-box; CI |
| R19 | `mcp-view-authoring.spec.ts › show_record with a definition draws the draft on the record`, `› a draft over max-view-bytes is INVALID_ARGUMENT`, `› a system collection is refused as without a draft`, `› show_record reads no record` | black-box |
| R20 | `mcp-view-authoring.spec.ts › a draft without $route.id is INVALID_ARGUMENT`, `› a navigate to an unlisted route is VIEW_ACTION_UNRESOLVED`, `› a flow button is admitted`, `› an excluded block is VIEW_INVALID at its pointer`; `kn-mcp view::tests::draft_check_is_saved_check_plus_size_and_route_id` | black-box; kn-mcp unit |
| R21 | `mcp-view-authoring-ui › a draft's button shows the draft toast`, `› a draft's caption says not saved`, `› a draft links nothing`; `packages/mcp-view/src/app.test.tsx › contract versions 1, 2 and 3 open` | black-box (browser); kn-sdk-web unit |
| R23 | `kn-mcp metrics::tests::saved_view_outcomes_are_closed_labels` (with `draft`, `draft-invalid`) | kn-mcp unit |
| R24 | `node kn-protocol/scripts/agent-surface.mjs --check` (Protocol job); `kn-mcp operations::tests::claims_cover_hand_written_tools` | Guards; kn-mcp unit |
| R25 | `kn-mcp package::tests::description_names_the_component_reads`; `lib::tests::module_settings_parse` | kn-mcp unit |
| R26 | the Protocol job's diffs (generated schema, catalog, corpus) | CI |
| R27 | `scripts/codeowners.py --check` | Guards |
| C1 | `plan-checks.spec.ts › a tree exported before R1 plans as an authored tree` | black-box |

## 7. Contracts touched

- `kn-protocol/schemas/config/types/ui-views.v1.schema.json`: regenerated (R1).
- `kn-protocol/schemas/ui/view-corpus.v1.json`: one case per action kind with a required member
  missing, each naming the member's pointer (R3).
- `kn-protocol/schemas/mcp/components.v1.schema.json` (new): `describe_view_components`' index and
  descriptor documents (R4).
- `kn-protocol/schemas/mcp/view-result.v1.schema.json`: `contractVersion` 3, origin `draft` (R21);
  `show_record`'s input gains `definition` and `title` (R19).
- `kn-protocol/ui/mcp-view/catalog.json`: `kn.record-list` (R18).
- `kn-protocol/openapi/core/config-plans.yaml`: the plan's `422` with its per-problem errors and
  `meta.item` (R12).
- `kn-core/metadata/system/platform/setting-definitions.json`: `config.plan.max-problems` (R12).
- `kn-protocol/modules/kn-mcp/`: the new version's manifest and package (R25).

## 8. Docs to update

- `kn-mcp/docs/agents/views.md` (R6), `view-app.md` and `configuration.md` (R7, R16),
  `kn-mcp/instructions.md` (R7); `kn-mcp/CLAUDE.md` (package map: `view.rs` gains
  `describe_view_components` and the draft; `resources.rs` the component resources).
- `kn-core/docs/config-types.md` → Plan and apply (R9–R16), `kn-core/CLAUDE.md` (the
  `plan_checks` list in core-metadata, `config_plan.rs`'s checks).
- `kn-ui-core/CLAUDE.md` (the read-only `kn.record-list`), `kn-sdk-web/CLAUDE.md` (`@kn/mcp-view`;
  the package has no README).
- `specs/p2/31-plan-apply.md` R28 (amended, R9), `specs/p8/08-mcp-view-app.md` R9 and
  `specs/p8/10-mcp-saved-views.md` §5 Q3 (each points here).
- `inventory/features.yaml`: `mcp.view-app`, `mcp.admin-ui-tools` and `mcp.resources` note this
  slice.
- This status line.

## 10. Implementation notes

The build took §5 as recommended. Where it differs from the text above, the text was fixed in the
same PR; the differences:

- **The view app's names come from kn-shell's seeded catalog** (R4). `@kn/blocks`' `compiled.json`
  holds no `displayName` or `description`; kn-shell's `catalog/components.json` (the seed of the
  `components` rows) does, so kn-mcp reads it through the link `crates/kn-mcp/shell-catalog`
  (`monorepo/symlinks.txt`). A config reader's tenant rows still win.
- **`bindable` pointers use `*`** for any array index or map key (R4): a model needs the prop's
  place, not an index.
- **No known key is a `404` tool error** (R4); a partial answer carries `errors` beside the found
  descriptors.
- **Three parts of `plan` hooks stay at apply** (R11): `user-definitions`' inverse-name contract and
  `rollups`' guard on deactivating a rollup's source read stored rows of other definitions; the
  author limits read the writer's placements (R13). `plan_checks::CLASSIFIED` says each reason.
- **A field without a formula of its own is judged against the stored fields** (R10): the apply
  writes a plan's fields one by one, so a planned sibling's broken formula is the sibling's
  problem, not every field's. A field with a formula compiles against the whole end state.
- **A validation rule is judged at apply only** when its collection has a field of a type the same
  plan writes, or when a formula field of the collection does not compile (that is the field's own
  problem).
- **R13's author limits are not `unwritable`.** `for_caller` never marked them; the plan answers
  `200` and the apply refuses on the meet, as p5/15's `a_delegated_view_check_never_passes_one_sided`
  shows. The rule now says so.
- **R17's list never groups.** In a read-only session `kn.record-list` takes the plain table path
  whatever `views` says, so it reads no `_aggregate`. Two reads it makes are refused by the relay
  and degrade, as `kn.record-detail`'s do since p8/08: `/api/field-types` (every field draws as
  text) and the `users` definition (an `owner.email` column is left out); kn-ui-core lists them in
  `REFUSED_READS`.
- **The kn-mcp description** lost two clauses to stay under the manifest's 1000 characters
  (`kn-module.json`): the consent still names the read-only grants and the approval rule in
  `docs/agents/configuration.md`.
- **R24's check** is `node kn-protocol/scripts/agent-surface.mjs --check`; there is no
  `scripts/agent_parity.py`.
- **C1 was wrong about sealed exports.** The plan compares a sealed tree's manifest hash with the
  server's and refuses a mismatch (`TREE_INVALID`); only an authored tree, which has no manifest,
  plans unchanged. Nothing is in production, so a sealed export made before R1 is re-exported.
- **The black-box run (2026-12-07).** `mcp-view-authoring.spec.ts` and
  `mcp-view-authoring-ui.spec.ts` passed twice in a row on a local all-in-one stack and are the
  Phase 8 gate list's (`acceptance/gate/p8.yaml`, group `mcp-views`; [p8/08](08-mcp-view-app.md)
  §10 → The black-box run). Two cases were corrected: a text node's member is `value`, not `text`,
  and "a draft links nothing" puts a `kn.record-field` of the title in the draft detail's body,
  since a body slot replaces the default fields (p2/34 R4). The api suite's
  `config/plan-checks.spec.ts` has not run against a stack.
