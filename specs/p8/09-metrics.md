# P8.09 — Metrics: named measures an agent and a view ask for by name

> **Status:** ✅ Built ([#928](https://github.com/kelta-io/kn-dev/pull/928), merged 2026-12-02; implementer, 2026-12-01: §10). Was ⚪ Draft (extractor, 2026-12-01; revised three times the same day for the reviewer bot's three reviews on kelta-io/kn-dev#923, answered in §9); §5 answered by Craig (2026-12-01). **Security slice:** the
> results read records through the collection's read scope and field security (the access stage of
> p2/03's aggregates), and the slice adds a toolset to kn-protocol's `schemas/agent/toolsets.json`
> and tags to `x-kn-agent`, which decide what kn-mcp generates (security paths, p8/05). Craig
> reviews this spec, the reviewer bot reads it, and its code PRs never auto-merge (CLAUDE.md
> rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-core/` (metadata, `core-query`, the record
> router), `kn-protocol/` (OpenAPI, schemas, `view.v1`, the toolset list), `kn-ui-core/` (the
> `metric` source), `kn-sdk-web/` (`@kn/blocks` docs and corpus), `kn-mcp/` (one agent doc),
> `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow)
> **Reference:** `kelta-io/kelta` at `0e1bb42b5`, for the jobs only. Dashboards (4,974 requests in 30
> days, 13 tenants; row `analytics.dashboards`) show the job: a tile or a chart is one aggregate of
> one collection under a filter (`kelta-worker/…/service/DashboardDataService.java:232-266`,
> `kelta-ui/app/src/pages/app/DashboardViewPage/widgets/MetricWidget.tsx`). Each widget repeats its
> own definition of the number, so two dashboards can disagree about "open tickets". Reports had
> 0 requests in 30 days (`analytics.reports`). Today's Kelta has no named metric. Every claim about
> kn-dev was checked at `51ab17cb`.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there: p2/03 (`_aggregate`,
read scope, measures), p2/43 (time buckets R1–R8, the `aggregate` source R9–R12, `kn.stat` R23–R26,
date-range presets and resolution R27–R30, formats R33), p2/08 (config type, item, natural key, dependency
graph), p2/31 (plan/apply), p8/04 (tag, tier), p8/05 (operation tool, toolset, gate).

## 0. Why

Users ask their agent questions that cross sources: "how did support load change this quarter, and
does it line up with the release dates in Linear?" For the Kelta half, the agent has
`aggregate_records` (p8/05). To use it, the agent must find the right collection, decide which
filter means "open", pick the date field, choose the measure, and get the bounds right. Agents get
that wrong in quiet ways: they count closed tickets, sum a field that is not money, or bucket on
`updatedAt`. Two conversations then give two numbers for the same question.

A **metric** is a tenant's own definition of a number, saved once as configuration: "Open tickets
is the count of `tickets` where `status` is not `closed`, over `createdAt`, broken down by `team`
or `priority`." Agents list the metrics they may read, with descriptions and synonyms. They ask for
one by name with a range, a grain, a breakdown and a comparison, and get the number with its
previous value and delta, labelled for people. Views ask for the same metric through a new view
source, so a `kn.stat` tile and an agent's answer agree by construction.

This is a narrow semantic layer, not `kn-analytics` (dropped 2026-11-17): no reports, no exports,
no dashboard module, no new query engine. A metric compiles to the `_aggregate` that p2/03 and
p2/43 built, under the same read scope, field security and limits.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| `GET /api/{collection}/_aggregate`: `groupBy` (up to `query.aggregate.max-group-by`), `count` and `sumOf`/`avgOf`/`minOf`/`maxOf`, `timeBucket` with filled buckets and `timeZone`, one read snapshot, read scope and field security | p2/03, p2/43 R1–R8 (`core-query`) | every metric result (R12) |
| Date-range presets as data, with resolution and previous ranges | p2/43 R28–R30, `kn-protocol/ui/date-range-presets.json`, `kn-protocol/ui/conformance/date-range/` | `range`, `compare` (R10, R11) |
| The `aggregate` view source and its key labels | p2/43 R9–R12 | the `metric` source (R18) and the server's labels (R14) |
| `kn.stat`'s `value`, `compare`, `delta`, `goodDirection`, `format` | p2/43 R23–R26, R33 | what a metric declares (R3) and how a tile shows it (R19) |
| Config types: a system collection with `kind: "config"`, generated schema, plan/apply, history, git tree, generated admin editor, config tools | p2/08, p2/19, p2/20, p2/31, p5/15 | the `metrics` type, with no per-type code (R1) |
| A read-only catalog of what the caller may read, separate from the config rows | `GET /api/collection-definitions` (p2/10 K5) | `GET /api/metric-definitions` (R7) |
| Generated operation tools from tags | p8/05 | the agent tools, with no kn-mcp code (R16) |

### Terms

| Term | Meaning |
|---|---|
| metric | an item of the config type `metrics`: a named measure of one user collection (R1–R4) |
| measure | what a metric computes per group: `count`, `sum`, `avg`, `min` or `max` of a field, or a `ratio` of two measures (R2) |
| dimension | a field a metric's results may be grouped and filtered by, declared by the metric (R3) |
| result | the answer of one metric query: a total and optional groups, each with its value and, with `compareTo`, its previous value and delta (R13) |
| drivers | the dimension values that moved a metric most between two ranges (R15) |

## 1. Scope

Inventory rows: `core.query.metrics` (new), `mcp.agent-parity` (the agent surface gains the
`metrics` toolset).

The slice adds the config type `metrics`, the checks a metric's write passes, three read routes and
one view source:

- `GET /api/metric-definitions` and `GET /api/metric-definitions/{name}`: the metrics the caller may
  query;
- `GET /api/metric-definitions/{name}/results`: one metric over a range, with grain, breakdown,
  filter and comparison;
- `GET /api/metric-definitions/{name}/drivers`: what moved it;
- the view source `{kind: "metric"}`.

kn-mcp gets the four reads as generated operation tools in a new toolset `metrics`, from tags alone
(p8/05), plus one agent doc. Admins write metrics as they write any config: the generated setup
editor, the config tools, `kn config apply`, or the git tree.

Black-box cases: `acceptance/api/tests/metrics.spec.ts` (`forSlice('p8/09')`), new cases in
`acceptance/platform-modules/tests/mcp-operations.spec.ts` (the `metrics` toolset) and
`acceptance/ui-runtime/tests/metric-source.spec.ts`. No earlier gate suite moves. The Phase 8 gate
list gains the new files.

Out of scope:

- metrics across collections (joins) and metrics of metrics beyond one `ratio` (§5 Q3);
- reports, scheduled exports, CSV or PDF of a result (rows `analytics.reports`, `drop`);
- anomaly alerts on a metric (a later slice over p6/01 watches, §5 Q4);
- a metric's own permission: who may read a metric is decided by its collection (R8).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A count, sum, average, minimum or maximum of one collection's rows under a filter, with a label; a missing value shows `—`. | `MetricWidget.tsx`; `DashboardDataService.java:232-266`; p2/43 K1 |
| K2 | The same number broken down by a field, or over time by a date field, drawn as a chart. | `ChartWidget.tsx`; p2/43 K2 |
| K3 | The reader sees only rows they could read through the record API. A field they may not see cannot be measured, grouped or filtered by. | p2/03 (aggregates use the list's read scope); p2/24 |
| K4 | One range drives every tile on a page; "this month" and a month bucket agree. | p2/43 K7, R30 |

## 3. Deliberate changes

### The config type

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`metrics`** is a system collection of the core package (`kn-core/metadata/system/collections/metrics.json`; not a kernel collection, `core-model/src/kernel.rs:32-41`) (`kind: "config"`, `tenancy: "tenant"`), natural key `name`, `name` immutable, `displayField` `displayName`. Fields: `name` (pattern `^[a-z][a-z0-9_-]*$`, at most 100), `displayName` (required, at most 255), `description` (TEXT, at most 2,000: what the number means, for people and agents), `synonyms` (string array, at most 10 items of at most 60 characters, other names people use: "backlog", "open cases"), `collection` (a user collection's name), `measure` (JSON, R2), `filter` (JSON, R4, optional), `timeField` (a field name, optional), `dimensions` (JSON, R3), `format` (JSON, R3), `goodDirection` (`up`, `down`, `none`; default `up`), `defaultRange` (a preset key, default `30d`), `active` (boolean, default true). `readPermission` `["VIEW_SETUP"]` and `writePermission` `["CUSTOMIZE_APPLICATION"]`, as `ui-views`. `agent` `{read: true, write: "direct"}` (through the config tools, as every config type). Members never read these rows: they read `metric-definitions` (R7), which shows only what they may see. Its JSON members have schemas in `kn-protocol/schemas/metadata/metric-definition.v1.schema.json`. | yes | A metric is configuration: plan/apply, history, revert, packages, git and the generated editor come with the type (rule 1, ROADMAP rule 10). A row names collections, fields and filter values, so only setup readers see rows whole (§9 B1) |
| R1a | **System names stay the platform's.** A user collection can already never be created with a system collection's name: the create check refuses any name the registry knows (`core-metadata/src/collections.rs:62`). `wiring::reserved_segments()` does not change: it is package check 2's input, and putting the package's own names in it would refuse the package (`core-model/src/registry.rs:682-684`). What is new is the case of a tenant that **already** has a user collection named like a system collection this version adds: <ul><li>A new migrate step, `check-system-name-collisions`, runs **before** `load-core-metadata-package` (`kn-core/src/migrate.rs:65-83`). Its set is the package's system collection names minus the kernel names; it reads every tenant's user collections, and fails naming each tenant and collection, so the package is never installed over a collision and the operator renames the collection first. The existing `check-reserved-collection-names` step keeps its own set (`reserved_segments()`), unchanged.</li><li>The new `serve` runs the same check at startup and stays not ready while any collision exists, logging each one, so a skipped migrate cannot leave `Engine::resolve` (`core-query/src/engine.rs:554`) silently serving the system collection in place of the tenant's.</li></ul> | yes | Generic: every future config type gets the same protection, and a collision stops the rollout instead of hiding data (§9 B3, round 2 B1; §5 Q5 asks about the name) |
| R2 | **Measure.** One of: `{"kind": "count"}`; `{"kind": "sum" \| "avg" \| "min" \| "max", "field"}`; or `{"kind": "ratio", "numerator": <measure>, "denominator": <measure>}`. Each side of a ratio is a count, sum, avg, min or max with its own optional `filter` (R4), over the same collection. A ratio cannot nest. `sum` and `avg` need a numeric field (`INTEGER`, `FLOAT`, `DECIMAL`, or a currency's amount); `min` and `max` also take `DATE` and `DATETIME`. No measure may name a formula field (p2 README design call 4, as `_aggregate`). | yes | Five measures are exactly `_aggregate`'s. A ratio covers conversion rates, averages per item and shares, the common case a single aggregate cannot express |
| R3 | **Dimensions and format.** `dimensions` is 0–`query.metrics.max-dimensions` entries `{field, label?}`, distinct. Each field admits `eq` (p1/08 R14a's matrix) and is not a formula. `label` is text or a `$message` key (default: the field's label). `format` is p2/43 R33's format object, `{kind, unit?, currency?, digits?}`, and the schema `$ref`s that definition rather than copying it. Default `{kind: "percent"}` for a ratio, else `{kind: "number"}`. | yes | Declared dimensions are the governance: "open tickets by team" means the same thing everywhere. The format travels with the number, so an agent and a tile print it alike, through the one formatter (§9 B4: no `style` member, ops/ui-portability R15) |
| R4 | **Filter.** `filter` is the list grammar's typed filter, the same JSON as an `aggregate` source's `filter` (p2/43 R9), with literal values only: no binding, no `$me`, no relative date. It applies to every query of the metric, and a query can only narrow it. | yes | A metric's meaning cannot depend on who asks or when, and a relative date in the definition would fight the query's range |
| R5 | **The write check.** A create, update or applied item of `metrics` is checked against the tenant's metadata as the write finds it: the collection exists and is a user collection; every named field exists on it with the type R2 or R3 needs; `timeField` is a `DATE` or `DATETIME`; the filter parses and type-checks (p1/08); `defaultRange` is a key of `date-range-presets.json`; with no `timeField`, `defaultRange` is ignored. A failure is `422` `METRIC_INVALID`, one error per problem with `source.pointer` into the item. The check runs in the plan (p2/31), so `plan_config` shows it before any apply; there it reads the plan's end state (p8/17 R10), so one plan may create a collection, its fields and a metric over them, and a metric over a field the plan removes, or never adds, is the plan's own `REFERENCE_UNRESOLVED`. A metric of a collection with a field of a type the same plan writes is judged at apply. | yes | A bad metric is refused when it is written, not when someone asks for it |
| R6 | **Graph.** `metric-definition.v1` and the collection metadata annotate every reference with `x-kn-ref`, as `list-view-filters.v1.schema.json:22-30` does: `collection` refers to `collections` by key, and each field name in `measure` (both sides of a ratio), `filter`, `timeField` and `dimensions` refers to `fields` `within: {attribute: collection}`. The dependency graph (p2/08, `core-metadata/src/graph.rs:86-138`) builds its edges from those annotations alone. Deleting or retyping a field that a metric uses is then refused by the plan as `409 IN_USE` with `meta.dependants` naming the metric (p2/31 R19), and a direct record delete is refused the same way. | yes | The same protection a view or a validation rule has, from the walker's data, with no per-type code (§9 N1) |

### Reading metrics

| # | Rule | Visible? | Why |
|---|---|---|---|
| R7 | **`GET /api/metric-definitions`** answers `metric-definitions` resources. It lists the active metrics whose collection the caller may read, and whose named fields (`measure`, `filter`, `timeField`, dimensions) are all visible to the caller (p2/24), decided as the caller, including the delegated meet (p5/01 C11). Each resource's `id` is the metric's `name`, its `links.self` is `/{slug}/api/metric-definitions/{name}`, and its attributes are: `displayName`, `description`, `synonyms`, `collection`, `measure`, `timeField`, `dimensions` with resolved labels, `format`, `goodDirection` and `defaultRange`. `measure` is served with each ratio side's `filter` removed (only `kind` and `field`), and the base `filter` is left out. A filter is the admin's definition of the number: it can hold literal values (an account id, an email domain, a tag) that the caller has no way to list, so no reader route repeats it. `filter[q]` matches `name`, `displayName`, `synonyms` and `description`, case-insensitively. Paged like a list (`page[size]` at most 200), sorted by `displayName`. `GET /api/metric-definitions/{name}` is one; an unknown, inactive or unreadable metric is the same `404 METRIC_NOT_FOUND`. `Cache-Control: no-store`, as every API answer (p1/10 → Security headers: the edge's `api` profile replaces the upstream's value). Nothing is cached in the service: each request reads the rows in its own transaction, so rule 3 has no registry to broadcast. | yes | Agents and authors find metrics by meaning, and only the ones that will answer. The model matches `/api/collection-definitions` (the caller's readable view), not the config rows (§9 B5, N7) |
| R8 | **Who may query.** A caller may query a metric exactly when R7 lists it. Nothing else decides it: there is no per-metric permission. | yes | The data's own security already decides who may see the number (K3). A second gate would only drift from it |

### Results

| # | Rule | Visible? | Why |
|---|---|---|---|
| R9 | **`GET /api/metric-definitions/{name}/results`** answers one `metric-results` resource. Its `id` and `links.self` come from the canonical request, as `_aggregate`'s do. Parameters: `rangePreset` (a preset key) **or** `rangeFrom` and `rangeTo` (both; RFC 3339 instants for a `DATETIME` time field, `YYYY-MM-DD` for a `DATE`, `rangeTo` exclusive); `timeZone` (IANA or `UTC`, default `UTC`); `timeBucket` (as p2/43 R1, including `auto`); `groupBy` (comma-separated dimension fields); `filter[<dimension>][<op>]` (the list grammar, on declared dimensions only); `compareTo` (`previous` or `previous-year`). Every name has a character outside `a-z`, as JSON:API 1.1 requires of an implementation parameter and `kn-protocol/scripts/jsonapi-lint.mjs:82-83` checks. Any other parameter is `400 INVALID_QUERY` with `source.parameter`. `Cache-Control: no-store`: the answer depends on the clock and on the caller. | yes | One route answers every metric question an agent or a tile asks (§9 B2) |
| R10 | **Range.** With a `timeField` and no range parameter, the range is `defaultRange`. A preset resolves by p2/43 R30's `resolveRange` in `timeZone`, with `calendar.week-start`, and the same vectors (`kn-protocol/ui/conformance/date-range/`) are run by a kn-core test. A metric with no `timeField` refuses `rangePreset`, `rangeFrom`, `rangeTo`, `timeBucket` and `compareTo` (`400 INVALID_QUERY` `metric <name> has no time field`), and measures every row under its filter. `timeBucket` buckets `timeField` first, before `groupBy`'s dimensions. | yes | K4: a metric's "this month" is the date range input's "this month" |
| R11 | **Compare.** `compareTo=previous` is p2/43 R28's previous range: the same length, or the same calendar span one unit earlier. `compareTo=previous-year` is the range moved back one calendar year in `timeZone`, with the day of month clamped. With `timeBucket`, the previous range is bucketed with the same unit, and the i-th previous bucket pairs with the i-th current one. With `timeBucket` and `groupBy` together, a group pairs by (i-th bucket, dimension key), and each bucket holds the union of the dimension keys of its pair. When the previous range has fewer buckets ("this month by day" against February), the current buckets past its end have `previous: null`. When it has more, its extra buckets are dropped. Without `timeBucket`, groups pair by key. A key in only one range has `null` on the other side, and the answer holds the union of keys. | yes | The two comparisons people ask for, with every unequal case defined (§9 N3) |
| R12 | **Compilation.** A query is one or more `_aggregate` reads of the metric's collection. Each read uses the metric's filter, the query's dimension filters and `timeField` in `[from, to)`, groups by the time bucket and the `groupBy` dimensions, and asks for the measure. A ratio reads numerator and denominator, and `compareTo` reads the previous range too. **One transaction:** the request runs in one `REPEATABLE READ READ ONLY` `TenantTx`. It makes **one** access-stage decision for the metric's collection (`read_scope`, with p2/24's field security, p2/25's owner scope and guest rules, and for a delegated token p5/01 C11's meet), and that decision carries every `Engine::aggregate` call (`core-query/src/engine.rs:681`). R14's reference labels read other collections, so each referenced collection gets its own access-stage decision, as every include level does (p2/03), in the same transaction. Every number and label in one answer comes from one snapshot. Every `_aggregate` rule holds unchanged: field security, `query.aggregate.max-group-by` (the time bucket counts), filled buckets and ordering. `query.aggregate.max-groups` applies to each read **and** to the answer's union of keys (R11). Over either is `400 AGGREGATE_TOO_LARGE`, checked before any row is read where the bucket count decides it. The route adds no query planner and no SQL of its own. | yes | One engine, so a metric never disagrees with the aggregate it names, and every limit and security rule is already tested (§9 N2, N3) |
| R13 | **The result.** Attributes: `metric` (name), `displayName`, `format`, `goodDirection`, `range {from, to, preset?}`, `previousRange?`, `timeZone`, `timeBucket?` (the unit used, never `auto`), `groupBy`, `total` and `groups`. `total` is over the whole range, and each group is `{key, label, value, previous?, delta?, deltaRatio?}`. `value` and `previous` are decimal strings or `null`. A ratio's value is exact (decimal, scale `query.aggregate.avg-scale`), `null` when its denominator is 0. `delta` is `value − previous`; `deltaRatio` is `delta / abs(previous)`, `null` when `previous` is 0 or either side is `null`, computed as p2/43 R24 does. Groups are ordered as `_aggregate` orders them. | yes | One shape for every metric: a tile binds `total.value` and `total.previous`, a chart binds `groups`, and an agent reads both |
| R14 | **Labels.** Each group's `label` holds one member per key field. <ul><li>A picklist key shows its option label.</li><li>A reference key shows the referenced record's display value, read as the caller in R12's transaction under the target collection's own access-stage decision (R12), one list request per reference field per answer (as p2/43 R12). A denied target collection, a row outside its read scope, or a display field hidden from the caller shows the id.</li><li>A boolean shows the `core.ui-messages` texts `kn.value.true` and `kn.value.false`, and a null key `kn.chart.empty-key`, in the caller's locale by `core_metadata::ui_messages::locale_chain` (`core-metadata/src/ui_messages.rs:378`, read through `core_authz::views::caller_facts`): `users.locale`, then its language, then `en`, as every ui-messages read is. No metric route reads `Accept-Language`, which a module route would not forward anyway.</li><li>A time bucket has no label member. Its key is the bucket's start, an RFC 3339 instant in `timeZone` (a `YYYY-MM-DD` date for a `DATE` field). The server has no locale formatter for dates, and adding one for a label would duplicate the clients': the view runtime formats it with the format vectors' `datetime` kind (kn-ui-core `format`), and an agent reads the date itself.</li><li>Anything else shows the key as text.</li></ul> | yes | An agent answering a person needs "Platform team", not a UUID. p2/43 R12 does this in the view runtime; here the server does it once for every client, with the texts as data (rule 1; §9 N4, round 2 B2, N2, N4) |
| R15 | **`GET /api/metric-definitions/{name}/drivers`** takes R9's parameters except `groupBy` and `timeBucket`, and needs a comparison (`compareTo`, default `previous`). For each dimension, up to `query.metrics.max-driver-dimensions` in declared order, it reads the metric grouped by that dimension over both ranges, in R12's one transaction. It ranks the values by `abs(delta)` and keeps the top `query.metrics.drivers-top`. The answer is one `metric-drivers` resource: `total` as R13, and `dimensions [{field, label, values [{key, label, value, previous, delta, deltaRatio, share}]}]`. `share` is the value's `delta` over the total's `delta`, and `null` when the total's is 0. Only the measures `count` and `sum` have drivers; the others answer `400 INVALID_QUERY` `drivers need a count or sum measure`, because only additive measures split into parts. `Cache-Control: no-store`. | yes | "Why did it change?" is the question people ask after the number. It is a bounded set of aggregates, not a model |
| R16 | **Agent tags.** The four operations are tagged `x-kn-agent {expose: tool, tier: read, gate: none, toolset: metrics}`: `listMetricDefinitions`, `getMetricDefinition`, `getMetricResults` and `listMetricDrivers`. `gate: none` is right because R7 and R8 decide per metric from the caller's collection read, as `aggregateFlowRuns` is gated `none` while its route decides. `schemas/agent/toolsets.json` gains `{name: "metrics", title: "Metrics", description: "The tenant's named metrics: find one, read it over a range with a breakdown and a comparison, and see what moved it."}`. kn-mcp's `module-settings.json` `operation-toolsets` changes in a new kn-mcp version: its `items.enum` gains `metrics`, `maxItems` becomes 9, and the default gains `metrics`. An install on the default gains the four tools when it moves to that version: 54 toolset tools become 58, under `max-operation-tools`' default of 100. An install with a stored value keeps it, and its admin adds `metrics` by hand. The install plan (p4/03) shows the settings schema change. kn-mcp then lists `list_metric_definitions`, `get_metric_definition`, `get_metric_results` and `list_metric_drivers` with no hand-written code (p8/05). | yes | "A new operation tool is a tag, not code" (kn-mcp `CLAUDE.md`). The closed enum is part of the contract, so it changes with it (§9 N6) |
| R17 | **The agent doc** `kn://docs/metrics` (`kn-mcp/docs/agents/metrics.md`) says: prefer a metric over `aggregate_records` when one matches; find it with `list_metric_definitions` `filter[q]`; quote its `displayName` and range in the answer; use `drivers` for "why"; and, where `show_view` exists (p8/08), show a metric as a `kn.stat` or `kn.chart` over a `metric` source. `kn://docs/configuration` names the `metrics` type. | yes | The tools are only as good as the agent's choice of them |

### The view source

| # | Rule | Visible? | Why |
|---|---|---|---|
| R18 | **`view.v1` gains `$defs/metricSource`**: `{kind: "metric", metric, rangePreset?, rangeFrom?, rangeTo?, timeBucket?, groupBy?, filter?, compareTo?, activation?}`, named as R9's parameters. `metric` is a literal name. `rangePreset`, `rangeFrom`, `rangeTo` and `timeBucket` are literals or bindings (`$state` from a `kn.date-range-input`). `groupBy` is 0–5 names, `filter` the typed filter on dimensions, and `compareTo` a literal. `kn-ui-core` reads it as one `http GET …/metric-definitions/{metric}/results` with the view runtime's zone as `timeZone` (p2/43 R10), and its normalized result is the `metric-results` document with one addition: kn-ui-core's normalization adds `label.<timeField>` to each group of a bucketed result, by p2/43 R12's date rule in the runtime's zone and locale, and adds no other label (R14 sends none for buckets). **The checkers.** The `core-views` `Catalog` gains `metric(name) → Option<{dimensions}>`. <ul><li>**At save and publish,** kn-core's view checker resolves strictly against the tenant's active metrics: a name with no `metrics` row, active or not, is `VIEW_SOURCE_UNRESOLVED` at its pointer, as flows are matched whatever their `active` (`core-authz/src/views.rs:245`), and an undeclared `groupBy` or `filter` dimension is `VIEW_SOURCE_INVALID`.</li>The save hook (`views.rs:1376-1401`) checks strictly for every writer: a `ui-views` writer holds `CUSTOMIZE_APPLICATION` (`ui-views.json` `writePermission`), which also writes `metrics` rows (R1), so metric names are no secret from them. <li>**At `POST /api/ui-view-validations`** (`views.rs:785-806`), metrics resolve only for a caller who holds `VIEW_SETUP`; any other caller is answered "exists, any dimensions", as that route does for flows and module operations. `ViewService::render` loads no catalog (`views.rs:612-655`) and does not change. kn-ui-core's `ServedCatalog::metric` answers "exists, any dimensions", so a client never refuses a whole view over a metric. That the caller may read it stays a run-time answer: a `404` is the node's not-found error, as for any source.</li><li>**On the clients,** kn-ui-core's `check::source_inputs` and the controller gain the `metric` kind, with its bindable members `rangePreset`, `rangeFrom`, `rangeTo`, `timeBucket` and `filter/*`, and `@kn/blocks`' `check.ts` gains a `metric` shape check. The corpus cases that need tenant data (unknown name, undeclared dimension) are `serverOnly`.</li></ul> The dependency graph gains an edge from the view to the metric in `core-metadata/src/graph.rs` `view_edges`, beside `flow.launch`'s, so deleting a metric that a published view uses is `409 IN_USE`. Deactivating one is allowed, and the view still saves: at run time the results route answers `404 METRIC_NOT_FOUND` (R7), and the node shows its not-found error, as for an inactive flow. | yes | Views and agents read the same number through the same route (K4), and a metric source is checked as strictly as an `aggregate` source at save, and as permissively as a module route at render (§9 N5, round 2 B3, N3). It also keeps `kn.stat` to one source: `total.value` and `total.previous` come together, where p2/43 R26 needed two |
| R19 | **Blocks.** No block changes. The `@kn/blocks` docs and `view-corpus.v1.json` gain cases: a `kn.stat` bound to `total.value`, `total.previous` and the metric's `format` and `goodDirection`, and a `kn.chart` over `groups` of a bucketed metric, its axis bound to `label.<timeField>`. | no | p2/43's blocks already take paths into any source's result |

### Settings and limits

| # | Rule | Visible? | Why |
|---|---|---|---|
| R20 | New settings (scopes platform, tier and tenant; exposure platform): `query.metrics.max-dimensions` (integer 1–20, default 10), `query.metrics.max-driver-dimensions` (1–10, default 5), `query.metrics.drivers-top` (1–20, default 5). Every other bound is `_aggregate`'s. | no | Rule 1 |
| R21 | **Timeouts.** A results or drivers request runs under the record API's statement timeout as one request (rule 8). A drivers read is at most `2 × max-driver-dimensions` aggregates, all in one snapshot. | no | Bounded work per request |

### Design calls

| # | Call | Why |
|---|---|---|
| C1 | A metric is one collection, one measure (or one ratio). | It covers the dashboard jobs of K1 and K2 and every tile today's tenants have (one aggregate per widget). Cross-collection metrics need joins `_aggregate` does not do (§5 Q3). |
| C2 | Read through `metric-definitions`, write through the `metrics` config rows. | The same split as `collection-definitions` and the collection config. Members get a filtered catalog, admins get plan/apply, and neither route needs custom authorization. |
| C3 | The server adds labels (R14), where `aggregate` sources add them in the view runtime (p2/43 R12). | Agents are a client with no runtime to add them. The view runtime reuses the server's labels for `metric` sources and adds no reads of its own; it formats only the time bucket's label, which needs no read (R18). |
| C4 | Drivers are aggregates, not statistics. | Ranked deltas per dimension answer "what moved" exactly and cheaply, and need no model, sampling or significance claim. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Report definitions, folders, CSV/Excel/PDF exports | 0 requests in 30 days; an agent or a view now does the job | `analytics.reports` (`drop`, 2026-11-17) |
| The dashboard module and its widget registry | dashboards are views of `kn.stat`/`kn.chart` blocks (p2/43); metrics give them shared definitions | `analytics.dashboards` (`drop`); p4/16 |
| Superset embedding and analytics capture | not planned | `analytics.superset`, `analytics.capture` (`drop`) |
| Per-widget ad-hoc definitions of the same number | the bug this slice removes: two dashboards disagreeing | `DashboardDataService.java` (each component carries its own aggregate) |

## 5. Open questions (answered)

Craig answered on 2026-12-01: each question as recommended (Q1–Q5).

- **Q1. Does this reopen analytics?** **Answer (Craig, 2026-12-01): as recommended.** On 2026-11-17 you dropped `kn-analytics`. This slice adds
  none of its module, reports or exports. It adds one config type and four read routes over
  `_aggregate`, in core. *Recommendation:* record it as a new core row (`core.query.metrics`) and
  leave the `analytics.*` rows `drop`.
- **Q2. Dimensions only, or any field?** **Answer (Craig, 2026-12-01): as recommended.** As specified, a query groups and filters only by the
  metric's declared dimensions (R3, R9). *Recommendation:* dimensions only. A governed breakdown is
  the point of a metric, and `aggregate_records` stays for ad-hoc questions. The alternative lets
  any `eq`-able field group a metric, which is more flexible, but then two "by region" answers can
  use two different fields.
- **Q3. Cross-collection metrics?** **Answer (Craig, 2026-12-01): as recommended.** For example, revenue per active account (a sum over `invoices`
  ÷ a count over `accounts`). *Recommendation:* not now. Allowing a ratio's two sides to name
  different collections is a small extension of R2 (two aggregates, no join), but it needs a rule
  for pairing groups across collections. Wait for a tenant that needs it.
- **Q4. Alerts on a metric?** **Answer (Craig, 2026-12-01): as recommended.** "Tell me when open tickets rise 20 % week over week."
  *Recommendation:* a later slice: a p6/01 watch whose target is a metric result. It is not needed
  for the agent and view jobs here.
- **Q5. The type's name.** **Answer (Craig, 2026-12-01): as recommended.** R1a protects tenants, but a tenant that already has a user collection
  named `metrics` blocks this slice's migration until it is renamed. *Recommendation:* keep `metrics`,
  the name every admin and agent will look for. Before the build, the implementer runs R1a's check
  against each stack the platform serves and records the result in §10. If any tenant has the name,
  bring it to Craig: either rename that collection, or name the type `metric-configs`.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `› metrics is a config type with its schema` (the `acceptance/metadata-contract` suite's per-type cases run on it), `› a member's GET /api/metrics is 403`, `› list_records on metrics is refused to a member`; `core-model system_collections::metrics_has_agent_and_kind` | black-box (negative on purpose); kn-core unit |
| R1a | `› creating a user collection named like a system collection is refused`; `kn-core migrate::tests::collision_check_runs_before_the_package_load`, `collections::tests::migrate_fails_on_a_system_name_collision`, `::serve_is_not_ready_on_a_collision`, `::reserved_segments_unchanged` | black-box (negative on purpose); kn-core unit |
| R2 | `› sum of a text field is METRIC_INVALID`, `› a nested ratio is METRIC_INVALID`, `› a formula field is METRIC_INVALID`, `› min of a date is allowed` | `acceptance/api/tests/metrics.spec.ts` |
| R3 | `› a dimension that does not admit eq is METRIC_INVALID`, `› more than max-dimensions is METRIC_INVALID`, `› a ratio's default format is percent`, `› a format with style is METRIC_INVALID`; `metric-definition.v1` vectors run through `format/value` | black-box; kn-sdk-web unit |
| R4 | `› a binding in the filter is METRIC_INVALID`, `› a query filter narrows and cannot widen` | black-box |
| R5 | `› plan_config shows METRIC_INVALID with pointers before apply` (`mcp-config.spec.ts`), `› an unknown preset is METRIC_INVALID`; `kn_core::authz_it::plan_checks::{a_metric_over_what_the_same_plan_creates_plans_and_applies, a_metric_is_refused_by_the_plans_end_state}` | black-box; kn-core integration |
| R6 | `› deleting a field a metric uses is refused with the metric named`, `› deleting a field a ratio side names is refused`; `core-metadata graph::tests::metric_edges_from_x_kn_ref` | black-box; kn-core unit |
| R7 | `› a member lists only metrics on readable collections`, `› a metric over a hidden field is not listed`, `› filter[q] matches synonyms`, `› an inactive metric is METRIC_NOT_FOUND`, `› the base filter and ratio side filters are not returned`, `› a resource's id is its name with links.self`, `› a delegated caller sees the meet's metrics` | black-box (negative on purpose) |
| R8 | `› an unreadable collection's metric results are METRIC_NOT_FOUND` | black-box |
| R9 | `› an undeclared groupBy is INVALID_QUERY`, `› a filter on a non-dimension is INVALID_QUERY`, `› rangePreset and rangeFrom together is INVALID_QUERY`, `› an unknown parameter is INVALID_QUERY`, `› results are Cache-Control no-store`; `jsonapi-lint` on `metrics.yaml` | black-box; Guards |
| R10 | `core-query metrics::tests::presets_match_date_range_vectors`; `› no range uses defaultRange`, `› a metric without timeField refuses range` | kn-core unit; black-box |
| R11 | `core-query metrics::tests::previous_year_clamps_feb_29`, `::fewer_previous_buckets_are_null`, `::extra_previous_buckets_are_dropped`, `::bucket_and_dimension_pair_together`; `› compareTo previous pairs buckets by position`, `› a key in one range only has null on the other side` | kn-core unit; black-box |
| R12 | `› a metric's count equals _aggregate's under the same filter`, `› max-groups applies to the union of keys (AGGREGATE_TOO_LARGE)`, `› a member's result counts only rows they may read`, `› get_metric_results under a delegated token is the meet`; `core-query metrics::tests::one_transaction_one_decision` | black-box; kn-core unit |
| R13 | `› a ratio with a zero denominator is null`, `› deltaRatio is null when previous is 0`, `› values are decimal strings` | black-box |
| R14 | `› a picklist group is labelled with its option`, `› a reference group is labelled with its display value`, `› an unreadable reference is labelled with its id`, `› a reference label respects the target collection's row rules`, `› a hidden display field is labelled with its id`, `› a boolean is labelled from ui-messages in users.locale`, `› a time bucket's key is its start in timeZone` | black-box |
| R15 | `› drivers rank values by abs(delta) and keep drivers-top`, `› drivers of an avg metric are INVALID_QUERY`, `› share is null when the total delta is 0` | black-box |
| R16 | `mcp-operations.spec.ts › the metrics toolset lists four tools`, `› get_metric_results answers as the caller`, `› an install with a stored operation-toolsets value does not gain metrics`; `kn-mcp lib::tests::module_settings_parse` (enum and `maxItems`); `agent-surface.mjs --check` | black-box; kn-mcp unit; Guards |
| R17 | `kn-mcp resources::tests::index_equals_the_files` (extended), `› kn://docs/metrics reads` | kn-mcp unit; black-box |
| R18 | `view-corpus.v1.json` cases `metric-source-*` (unknown name `VIEW_SOURCE_UNRESOLVED`, undeclared dimension `VIEW_SOURCE_INVALID`); `kn-ui-core` fixture `render/sources/metric.json`, `check::tests::metric_bindings_are_inputs`, `admission::tests::served_metric_is_permissive`, `normalize::tests::metric_bucket_gets_a_date_label`; `check.test.ts › a metric source's shape is checked`; `› deleting a metric a published view uses is IN_USE`, `› a member's view validation with a metric is answered permissively`, `› deactivating a metric a published view uses is allowed and the node shows not-found`, `› a view naming an inactive metric still saves`; `acceptance/ui-runtime/tests/metric-source.spec.ts › a stat tile shows a metric with its delta`, `› an unreadable metric is the node's error` | conformance; black-box |
| R19 | corpus cases (R18) | kn-core + kn-sdk-web unit |
| R20 | `core-settings catalog::tests::metrics_settings_have_bounds` | kn-core unit |
| R21 | `core-query metrics::tests::drivers_reads_are_bounded_and_one_snapshot` | kn-core unit |
| K1–K4 | `acceptance/api/tests/aggregate*.spec.ts` and `acceptance/ui-runtime/tests/charts.spec.ts` stay green | black-box |

## 7. Contracts touched

- `kn-core/metadata/system/collections/metrics.json` (new).
- `kn-protocol/schemas/metadata/metric-definition.v1.schema.json` (new: measure, filter, dimensions,
  format).
- `kn-protocol/openapi/core/metrics.yaml` (new: the four routes, tagged per R16);
  `kn-protocol/schemas/core/metric-result.v1.schema.json` and `metric-drivers.v1.schema.json`, beside `record-aggregate.v1`
  (new); `errors.yaml` gains `METRIC_INVALID` and `METRIC_NOT_FOUND`.
- `kn-protocol/schemas/ui/view.v1.schema.json`: `$defs/metricSource`; `view-corpus.v1.json` cases
  (the tenant-data ones `serverOnly`).
- `core-views` `Catalog::metric`; kn-ui-core `admission.rs` (`ServedCatalog::metric`), `check.rs`
  and `controller.rs`; `@kn/blocks` `view-runtime/check.ts`; core-metadata `graph.rs` `view_edges`
  (R18).
- kn-core `migrate.rs`: the `check-system-name-collisions` step and the `serve` readiness check
  (R1a).
- `kn-protocol/schemas/agent/toolsets.json`: `metrics`; `modules/kn-mcp/`: a new version whose
  `operation-toolsets` default includes it.
- `kn-protocol/generated/*`: regenerated (`agent-surface.json`, `agent-tools.json`,
  `jsonapi-operations.json`).
- The settings catalog: R20's three settings.

## 8. Docs to update

- `kn-core/CLAUDE.md`: the `metrics` route module beside `_aggregate`; the system collection.
- `kn-mcp/docs/agents/metrics.md` (new), `configuration.md`, `operations.md` (the toolset).
- `kn-sdk-web` `@kn/blocks` docs: the `metric` source.
- `inventory/features.yaml`: `core.query.metrics` to complete when the black-box cases pass.
- `specs/p8/README.md`: this row's status.


## 9. Review answers

The reviewer bot's review of the first draft (kelta-io/kn-dev#923, comment of 2026-12-01). Each
finding, and where the text now answers it.

| Finding | Answer |
|---|---|
| B1 every member reads the config rows whole | R1: `readPermission` `VIEW_SETUP`, as `ui-views`; members read only `metric-definitions`. The `list-views` precedent is removed. Tests for the member's `403` and the refused record tool. |
| B2 all-lowercase parameters | R9, R10, R11, R15, R18: `rangePreset`, `rangeFrom`, `rangeTo`, `compareTo`; `jsonapi-lint` in R9's test row. |
| B3 `metrics` hides a tenant's collection | R1a: every system collection name is reserved, the migration refuses a colliding tenant, and the existing step reports one. §5 Q5 asks about the name, with a check of every stack first. |
| B4 the format contradicts p2/43 R33 | R3: `format` is R33's `{kind, unit?, currency?, digits?}` by `$ref`, with the defaults restated. |
| B5 ratio side filters leak | R7: `measure` is served without the sides' filters, and the reason is restated. |
| N1 graph edges need `x-kn-ref` | R6: the schema annotates the collection and every field name, and the walker builds the edges. |
| N2 the transaction | R12: one `REPEATABLE READ READ ONLY` `TenantTx`, one access-stage decision (with the meet and guest rules), all reads and labels in it. |
| N3 pairing and bounds | R11 defines unequal bucket counts and keys in one range only; R12 applies `max-groups` to each read and to the union. |
| N4 labels as data | R14: `kn.value.true`, `kn.value.false`, `kn.chart.empty-key`, and the format vectors for buckets. |
| N5 view sources checked less, no edge | R18: the save-time check resolves the metric and its dimensions, and the graph gains view → metric. |
| N6 the toolset enum | R16: the enum, `maxItems` 9, the default, and what stored-value installs see. |
| N7 ids, caching, rationale, tests | R7 (id, `links.self`, no cache, the restated reason), R9 and R15 (`no-store`), and the new tests in §6. |

The second review (kelta-io/kn-dev#923, second-round comment of 2026-12-01):

| Finding | Answer |
|---|---|
| B1 R1a breaks the registry and checks too late | R1a: `reserved_segments()` unchanged; the create check is the existing one; a new collision step runs before the package load, and `serve` stays not ready on a collision. |
| B2 one decision carries the label reads | R12, R14: one decision for the metric's collection, one per referenced collection for labels, all in one transaction; a denied target, row or display field shows the id. |
| B3 the client checkers refuse a metric source | R18: `Catalog::metric`, strict at save and publish, permissive at render for a non-setup caller and in kn-ui-core; the client checkers gain the kind; tenant-data corpus cases are `serverOnly`; §7 lists the files. |
| N1 bucket and dimension pairing | R11: pair by (i-th bucket, dimension key), with the union of keys per bucket. |
| N2 the locale source | R14: `ui_messages::locale_chain`, not `Accept-Language`. |
| N3 deactivation `IN_USE` | R18: the edge is in `view_edges`; deletion is `IN_USE`, deactivation is allowed and shows not-found. |
| N4 no server-side date formatter | R14: a bucket has no server label; its key is the start in `timeZone`, and clients format it. |

The third review (kelta-io/kn-dev#923, third-round comment of 2026-12-01):

| Finding | Answer |
|---|---|
| N1 "kernel" | R1: a system collection of the core package, so R1a's set holds it. |
| N2 no render-time check | R18: the permissive answer is at `POST /api/ui-view-validations` for a caller without `VIEW_SETUP`; the save hook is strict for every writer, who holds `CUSTOMIZE_APPLICATION`; render is unchanged. |
| N3 inactive at save vs deactivation | R18 option (a): save resolves any existing metric, active or not, as flows; an inactive one is the node's not-found at run time. Tests added. |
| N4 the locale citation | R14 cites `core_metadata::ui_messages::locale_chain`. |
| N5 no bucket label | R18: kn-ui-core's normalization adds `label.<timeField>` and nothing else; C3 and R19's chart case follow. |

## 10. Implementation notes

Written by the implementer: R1a's check of every stack (§5 Q5), and any departure from the text above.

**§5 Q5, R1a's collision check (2026-12-01, before the build).** Kelta Next's one served stack is
the homelab staging app (`kelta-next-staging`, spec ops/homelab-staging; its CNPG cluster
`kn-staging-db`). A read-only query of its `collection` table (every tenant's user collections:
2 tenants, 234 rows) found no collection named `metrics`, case-insensitively. The dev, test, split
and gate stacks are built fresh from the migrations on every run and hold only seeded tenants, so
none can hold one. The `kelta-next` namespace's `prod-clone` cluster is a copy of today's Kelta, not
a Kelta Next stack, and was not read here; a tenant moved from it in Phase 7 meets the migrate
step's check (R1a) before the package installs. The type keeps the name `metrics`.

**Departures and choices the text left open (the build, 2026-12-01).**

*The config type (R1–R6, R1a, R20).*
- The write check is `core_authz::metrics`, not core-metadata: it needs `core_query::grammar`, which
  core-metadata cannot depend on. p2/31 plans run no validators, so `config_plan::compute_plan` runs
  the same check on each changed `metrics` item (`422 METRIC_INVALID`, `meta.problems`; items form
  `/data/attributes/items/<i>/content/<member>`, files form `/data/attributes/files` with the item
  named in the detail), and apply and approval run it again.
- R3's default `format` is filled by the normalize hook `metric-format-default` (on create, and on an
  update that sets it to null).
- A direct write (`POST`, `PATCH /api/metrics`) answers R5's `422` too, one error object per
  `METRIC_INVALID`. Until 2026-12-30 it answered `400` with the same code, against R5 and
  `errors.yaml`. A `format` member that does not fit its kind is still `400 formatMismatch` (p8/14
  R16), answered once no `METRIC_INVALID` is left.
- A missing field is one `METRIC_INVALID` at the reference's pointer; the pipeline's duplicate
  reference error is dropped. A `format` with `style` points at `/format/style`.
- `synonyms` is a JSON field (`metric-definition.v1#/properties/synonyms`): system collections have
  no many-valued STRING.
- R4's literals: any string filter value that starts with `$` is refused (a binding, `$me`, a
  relative date). The filter is the object form `{field: {op: value}}`, so its field names carry
  `x-kn-ref` on `propertyNames`, and the schema walker now follows `propertyNames` generically (R6).
- R3's `eq` rule is p1/08 R14a's matrix and the grammar's queryable check: an encrypted field cannot
  be queried, and RICH_TEXT admits only `isnull`, so neither can be a dimension; multi-picklist and
  JSON fields can.
- R1a: system collections have their own `collection` rows (`system_collection` true), so the check
  reads only user rows. Serve's readiness is the startup task `system name collisions`.
- Test names as built: `core-settings seed::tests::metrics_settings_have_bounds` (there is no
  `catalog` module), `core-model package::tests::system_collections::metrics_has_agent_and_kind`.

*The routes (R7–R15).*
- The `_aggregate` route's preparation became `core_api::aggregate_read`, which the route and the
  metric reads share; the metric reads add no SQL.
- A request with no user is `401`: metric routes have no guest read.
- The definitions list is filtered and paged in memory from the rows read in the request; it takes
  only `filter[q]` among filters.
- The drivers' `total` is the sum of the first dimension's groups, so a drivers request stays within
  `2 × max-driver-dimensions` reads (R21); with no dimension it is two ungrouped reads.
- A metric without `timeField` has no `range` in its answer.
- The preset resolver is core-query's own (`metrics::range`, on `aggregate::buckets`), run on the
  same p2/43 vectors as the clients'.
- R11's "null on the other side" holds for every measure: a key new in the current range has
  `previous: null`, so a `sum` value new this period has `delta: null` and ranks last among drivers.
  A count's missing side is 0. Open for Craig: whether a sum's missing side should count as 0 too.
- `min`/`max` of a DATE or DATETIME field serve the field's value (`metric-result.v1` `$defs/measured`)
  and have `null` deltas.
- The caller's locale is read from the caller's own `users` row through `store` with
  `ui_messages::locale_chain`, the same chain as `caller_facts`.

*The view source (R18, R19).*
- kn-ui-core reads the time field from the result: with `timeBucket`, it is `groupBy[0]`. A bucket's
  label is the `date`/`datetime` format by unit (minute and hour: date-time in the zone; day and
  week: the local day's medium date; month and quarter: `monthYear`; year: `year`).
- A `rangePreset` that resolves wins over `rangeFrom`/`rangeTo`, and a member that resolves to null
  or `''` is not sent, so one `kn.date-range-input`'s three state entries can all be bound.
  `timeZone` is always sent.
- An unknown metric is a cross-reference like a flow's: a draft's warning, a publish's error. An
  undeclared dimension is an error in a draft too. The view → metric edge applies to every view, as
  `flow.launch`'s.
- `kn.stat`'s `format` and `goodDirection` are not bindable, so R19's case writes them as literals
  copied from the metric.

*Caching (R7, R9, R15).* kn-core marks the definitions `private, no-cache` and the results and
drivers `private, no-store`. No client sees either: the edge's `api` profile sets `no-store` on
every answer (p1/10 → Security headers), and the stricter value is right for all four routes, which
serve no `ETag` to revalidate with. The spec, `metrics.yaml` and the acceptance cases state what a
client gets (corrected 2026-12-30; they stated kn-core's values).

*Contracts and kn-mcp (§7, R16, R17).*
- The format object is `kn-protocol/schemas/ui/value-format.v1.schema.json`, which metrics `$ref`;
  the blocks' format descriptor is TypeScript, so `scripts/metric-contract.test.mjs` checks every
  catalog `format` prop against it instead of a `$ref`.
- `dimension.label` is text or `{"$message": key}`. `metric-definitions` serves an absent
  `description`, `timeField` or `defaultRange` as `null`. `metric-drivers` also carries `metric`,
  `displayName`, `format`, `goodDirection`, `range`, `previousRange` and `timeZone`.
- kn-mcp's version is **1.8.0**, not the next after 1.6.0: p8/08 (kelta-io/kn-dev#926) took 1.7.0
  first. Its manifest `description` names `metrics`, worded to fit 1,000 characters.

*Acceptance.* There was no Phase 8 gate list, so only the earlier lists' case counts moved. Since
2026-12-31 the kn-mcp cases are `acceptance/gate/p8.yaml`'s (group `mcp-operations`); the cases of
`acceptance/api` and `acceptance/ui-runtime` are in no gate entry yet. R1's
`list_records` refusal, R7's delegated caller and R12's delegated meet are in `mcp-operations.spec.ts`,
since they need kn-mcp.
- kn-mcp's view app (p8/08) answers a `metric` source as kn-ui-core's served catalog does
  ("exists, any dimensions"), so `show_view` admits R17's `kn.stat` and `kn.chart` over a metric; its
  results come through `view_request` as the `getMetricResults` operation tool.
