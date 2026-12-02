# P8.09 — Metrics: named measures an agent and a view ask for by name

> **Status:** ⚪ Draft (extractor, 2026-12-01); §5 waits for Craig. **Security slice:** the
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
date-range presets and resolution R27–R30), p2/08 (config type, item, natural key, dependency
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
| `kn.stat`'s `value`, `compare`, `delta`, `goodDirection`, `format` | p2/43 R23–R26, R30 | what a metric declares (R3) and how a tile shows it (R19) |
| Config types: a system collection with `kind: "config"`, generated schema, plan/apply, history, git tree, generated admin editor, config tools | p2/08, p2/19, p2/20, p2/31, p5/15 | the `metrics` type, with no per-type code (R1) |
| A read-only catalog of what the caller may read, separate from the config rows | `GET /api/collection-definitions` (p2/10 K5) | `GET /api/metric-definitions` (R7) |
| Generated operation tools from tags | p8/05 | the agent tools, with no kn-mcp code (R16) |

### Terms

| Term | Meaning |
|---|---|
| metric | an item of the config type `metrics`: a named measure of one user collection (R1–R4) |
| measure | what a metric computes per group: `count`, `sum`, `avg`, `min` or `max` of a field, or a `ratio` of two measures (R2) |
| dimension | a field a metric's results may be grouped and filtered by, declared by the metric (R3) |
| result | the answer of one metric query: a total and optional groups, each with its value and, with `compare`, its previous value and delta (R13) |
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
| R1 | **`metrics`** is a kernel system collection (`kind: "config"`, `tenancy: "tenant"`), natural key `name`, `name` immutable, `displayField` `displayName`. Fields: `name` (pattern `^[a-z][a-z0-9_-]*$`, at most 100), `displayName` (required, at most 255), `description` (TEXT, at most 2,000: what the number means, for people and agents), `synonyms` (string array, at most 10 items of at most 60 characters, other names people use: "backlog", "open cases"), `collection` (a user collection's name), `measure` (JSON, R2), `filter` (JSON, R4, optional), `timeField` (a field name, optional), `dimensions` (JSON, R3), `format` (JSON, R3), `goodDirection` (`up`, `down`, `none`; default `up`), `defaultRange` (a preset key, default `30d`), `active` (boolean, default true). `readPermission` none (every member, as `list-views`). `writePermission` `CUSTOMIZE_APPLICATION`. `agent` `{read: true, write: "direct"}` (through the config tools, as every config type). Its JSON members have schemas in `kn-protocol/schemas/metadata/metric-definition.v1.schema.json`. | yes | A metric is configuration: plan/apply, history, revert, packages, git and the generated editor come with the type (rule 1, ROADMAP rule 10) |
| R2 | **Measure.** One of: `{"kind": "count"}`; `{"kind": "sum" \| "avg" \| "min" \| "max", "field"}`; or `{"kind": "ratio", "numerator": <measure>, "denominator": <measure>}`. Each side of a ratio is a count, sum, avg, min or max with its own optional `filter` (R4), over the same collection. A ratio cannot nest. `sum` and `avg` need a numeric field (`INTEGER`, `FLOAT`, `DECIMAL`, or a currency's amount); `min` and `max` also take `DATE` and `DATETIME`. No measure may name a formula field (p2 README design call 4, as `_aggregate`). | yes | Five measures are exactly `_aggregate`'s. A ratio covers conversion rates, averages per item and shares, the common case a single aggregate cannot express |
| R3 | **Dimensions and format.** `dimensions` is 0–`query.metrics.max-dimensions` entries `{field, label?}`, distinct. Each field admits `eq` (p1/08 R14a's matrix) and is not a formula. `label` is text or a `$message` key (default: the field's label). `format` is `kn.stat`'s value format (p2/43 R30): `{style: "number" \| "integer" \| "percent" \| "currency" \| "duration", currency?, fractionDigits?}`. Default `percent` for a ratio, else `number`. | yes | Declared dimensions are the governance: "open tickets by team" means the same thing everywhere. The format travels with the number, so an agent and a tile print it alike |
| R4 | **Filter.** `filter` is the list grammar's typed filter, the same JSON as an `aggregate` source's `filter` (p2/43 R9), with literal values only: no binding, no `$me`, no relative date. It applies to every query of the metric, and a query can only narrow it. | yes | A metric's meaning cannot depend on who asks or when, and a relative date in the definition would fight the query's range |
| R5 | **The write check.** A create, update or applied item of `metrics` is checked against the tenant's metadata as it is now: the collection exists and is a user collection; every named field exists on it with the type R2 or R3 needs; `timeField` is a `DATE` or `DATETIME`; the filter parses and type-checks (p1/08); `defaultRange` is a key of `date-range-presets.json`; with no `timeField`, `defaultRange` is ignored. A failure is `422` `METRIC_INVALID`, one error per problem with `source.pointer` into the item. The check runs in the plan (p2/31), so `plan_config` shows it before any apply. | yes | A bad metric is refused when it is written, not when someone asks for it |
| R6 | **Graph.** The dependency graph (p2/08) gains edges from a metric to its collection and to every field it names. Deleting or retyping a field that a metric uses is refused by the plan as `409 IN_USE` with `meta.dependants` naming the metric (p2/31 R19), and a direct record delete is refused the same way. | yes | The same protection a view or a validation rule has |

### Reading metrics

| # | Rule | Visible? | Why |
|---|---|---|---|
| R7 | **`GET /api/metric-definitions`** answers `metric-definitions` resources: the active metrics whose collection the caller may read and whose named fields (measure, filter, `timeField`, dimensions) are all visible to the caller (p2/24). Each has `name`, `displayName`, `description`, `synonyms`, `collection`, `measure`, `timeField`, `dimensions` with resolved labels, `format`, `goodDirection` and `defaultRange`. The base `filter` is left out: it can name values of fields the caller may group by but not see in a list. `filter[q]` matches `name`, `displayName`, `synonyms` and `description`, case-insensitively. Paged like a list (`page[size]` at most 200), sorted by `displayName`. `GET /api/metric-definitions/{name}` is one; an unknown, inactive or unreadable metric is the same `404 METRIC_NOT_FOUND`. `Cache-Control: private, no-cache`. | yes | Agents and authors find metrics by meaning, and only the ones that will answer. The model matches `/api/collection-definitions` (the caller's readable view), not the config rows |
| R8 | **Who may query.** A caller may query a metric exactly when R7 lists it. Nothing else decides it: there is no per-metric permission. | yes | The data's own security already decides who may see the number (K3). A second gate would only drift from it |

### Results

| # | Rule | Visible? | Why |
|---|---|---|---|
| R9 | **`GET /api/metric-definitions/{name}/results`** answers one `metric-results` resource. Its `id` and `links.self` come from the canonical request, as `_aggregate`'s do. Parameters: `range` (a preset key) **or** `from` and `to` (both; RFC 3339 instants for a `DATETIME` time field, `YYYY-MM-DD` for a `DATE`, `to` exclusive); `timeZone` (IANA or `UTC`, default `UTC`); `timeBucket` (as p2/43 R1, including `auto`); `groupBy` (comma-separated dimension fields); `filter[<dimension>][<op>]` (the list grammar, on declared dimensions only); `compare` (`previous` or `previous-year`). Any other parameter is `400 INVALID_QUERY` with `source.parameter`. | yes | One route answers every metric question an agent or a tile asks |
| R10 | **Range.** With a `timeField` and no range parameter, the range is `defaultRange`. A preset resolves by p2/43 R30's `resolveRange` in `timeZone`, with `calendar.week-start`, the same vectors (`kn-protocol/ui/conformance/date-range/`) run by a kn-core test. A metric with no `timeField` refuses `range`, `from`, `to`, `timeBucket` and `compare` (`400 INVALID_QUERY` `metric <name> has no time field`) and measures every row under its filter. `timeBucket` buckets `timeField` first, before `groupBy`'s dimensions. | yes | K4: a metric's "this month" is the date range input's "this month" |
| R11 | **Compare.** `previous` is p2/43 R28's previous range: the same length, or the same calendar span one unit earlier. `previous-year` is the range moved back one calendar year in `timeZone`, with the day of month clamped. With `timeBucket`, previous buckets pair with current ones by position. | yes | The two comparisons people ask for. Pairing by position makes "this week by day vs last week by day" line up |
| R12 | **Compilation.** A query is one or more `_aggregate` reads of the metric's collection, in **one read snapshot**. Each read uses the metric's filter, the query's dimension filters and `timeField` in `[from, to)`, groups by the time bucket and the `groupBy` dimensions, and asks for the measure (a ratio reads numerator and denominator; `compare` reads the previous range too). Every `_aggregate` rule holds unchanged: read scope, field security, `query.aggregate.max-group-by` (counting the time bucket), `max-groups` (`400 AGGREGATE_TOO_LARGE`), filled buckets, ordering. The route adds no query planner and no SQL of its own. | yes | One engine, so a metric never disagrees with the aggregate it names, and every limit and security rule is already tested |
| R13 | **The result.** Attributes: `metric` (name), `displayName`, `format`, `goodDirection`, `range {from, to, preset?}`, `previousRange?`, `timeZone`, `timeBucket?` (the unit used, never `auto`), `groupBy`, `total` and `groups`. `total` is over the whole range, and each group is `{key, label, value, previous?, delta?, deltaRatio?}`. `value` and `previous` are decimal strings or `null`. A ratio's value is exact (decimal, scale `query.aggregate.avg-scale`), `null` when its denominator is 0. `delta` is `value − previous`; `deltaRatio` is `delta / abs(previous)`, `null` when `previous` is 0 or either side is `null`, computed as p2/43 R24 does. Groups are ordered as `_aggregate` orders them. | yes | One shape for every metric: a tile binds `total.value` and `total.previous`, a chart binds `groups`, and an agent reads both |
| R14 | **Labels.** Each group's `label` holds one member per key field: a picklist key's option label, a reference key's display value (read as the caller, one list request per reference field per answer, as p2/43 R12), a boolean's localized "Yes"/"No" in `Accept-Language` (default `en`), a time bucket's start formatted for its unit, else the key as text. A reference the caller cannot read is labelled with its id. | yes | An agent answering a person needs "Platform team", not a UUID. p2/43 R12 does this in the view runtime; here the server does it once for every client |
| R15 | **`GET /api/metric-definitions/{name}/drivers`** takes R9's parameters except `groupBy` and `timeBucket`, and needs `compare` (default `previous`). For each dimension, up to `query.metrics.max-driver-dimensions` in declared order, it reads the metric grouped by that dimension over both ranges. It ranks the values by `abs(delta)` and keeps the top `query.metrics.drivers-top`. The answer is one `metric-drivers` resource: `total` as R13, and `dimensions [{field, label, values [{key, label, value, previous, delta, deltaRatio, share}]}]`, where `share` is the value's `delta` over the total's `delta` (`null` when the total's is 0). Only the measures `count` and `sum` have drivers; the others answer `400 INVALID_QUERY` `drivers need a count or sum measure`, because only additive measures split into parts. | yes | "Why did it change?" is the question people ask after the number. It is a bounded set of aggregates, not a model |
| R16 | **Agent tags.** The four operations are tagged `x-kn-agent {expose: tool, tier: read, gate: none, toolset: metrics}`: `listMetricDefinitions`, `getMetricDefinition`, `getMetricResults`, `listMetricDrivers`. `schemas/agent/toolsets.json` gains `{name: "metrics", title: "Metrics", description: "The tenant's named metrics: find one, read it over a range with a breakdown and a comparison, and see what moved it."}`, and kn-mcp's `operation-toolsets` default gains it. kn-mcp therefore lists `list_metric_definitions`, `get_metric_definition`, `get_metric_results` and `list_metric_drivers` with no hand-written code (p8/05). | yes | "A new operation tool is a tag, not code" (kn-mcp `CLAUDE.md`) |
| R17 | **The agent doc** `kn://docs/metrics` (`kn-mcp/docs/agents/metrics.md`) says: prefer a metric over `aggregate_records` when one matches; find it with `list_metric_definitions` `filter[q]`; quote its `displayName` and range in the answer; use `drivers` for "why"; and, where `show_view` exists (p8/08), show a metric as a `kn.stat` or `kn.chart` over a `metric` source. `kn://docs/configuration` names the `metrics` type. | yes | The tools are only as good as the agent's choice of them |

### The view source

| # | Rule | Visible? | Why |
|---|---|---|---|
| R18 | **`view.v1` gains `$defs/metricSource`**: `{kind: "metric", metric, range?, from?, to?, timeBucket?, groupBy?, filter?, compare?, activation?}`. `metric` is a literal name. `range`, `from`, `to` and `timeBucket` are literals or bindings (`$state` from a `kn.date-range-input`). `groupBy` is 0–5 names, `filter` the typed filter on dimensions, `compare` a literal. `kn-ui-core` reads it as one `http GET …/metric-definitions/{metric}/results` with the view runtime's zone as `timeZone` (p2/43 R10). Its normalized result is the `metric-results` document. The checker (`core-views`) checks the shape and the name's pattern. That the metric exists and the caller may read it are run-time answers: `404` is the node's not-found error, as for any source. | yes | Views and agents read the same number through the same route (K4). It also keeps `kn.stat` to one source: `total.value` and `total.previous` come together, where p2/43 R26 needed two |
| R19 | **Blocks.** No block changes. The `@kn/blocks` docs and `view-corpus.v1.json` gain cases: a `kn.stat` bound to `total.value`, `total.previous` and the metric's `format` and `goodDirection`, and a `kn.chart` over `groups`. | no | p2/43's blocks already take paths into any source's result |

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
| C3 | The server adds labels (R14), where `aggregate` sources add them in the view runtime (p2/43 R12). | Agents are a client with no runtime to add them. The view runtime reuses the server's labels for `metric` sources and adds no reads of its own. |
| C4 | Drivers are aggregates, not statistics. | Ranked deltas per dimension answer "what moved" exactly and cheaply, and need no model, sampling or significance claim. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Report definitions, folders, CSV/Excel/PDF exports | 0 requests in 30 days; an agent or a view now does the job | `analytics.reports` (`drop`, 2026-11-17) |
| The dashboard module and its widget registry | dashboards are views of `kn.stat`/`kn.chart` blocks (p2/43); metrics give them shared definitions | `analytics.dashboards` (`drop`); p4/16 |
| Superset embedding and analytics capture | not planned | `analytics.superset`, `analytics.capture` (`drop`) |
| Per-widget ad-hoc definitions of the same number | the bug this slice removes: two dashboards disagreeing | `DashboardDataService.java` (each component carries its own aggregate) |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Does this reopen analytics?** On 2026-11-17 you dropped `kn-analytics`. This slice adds
  none of its module, reports or exports. It adds one config type and four read routes over
  `_aggregate`, in core. *Recommendation:* record it as a new core row (`core.query.metrics`) and
  leave the `analytics.*` rows `drop`.
- **Q2. Dimensions only, or any field?** As specified, a query groups and filters only by the
  metric's declared dimensions (R3, R9). *Recommendation:* dimensions only. A governed breakdown is
  the point of a metric, and `aggregate_records` stays for ad-hoc questions. The alternative lets
  any `eq`-able field group a metric, which is more flexible, but then two "by region" answers can
  use two different fields.
- **Q3. Cross-collection metrics?** For example, revenue per active account (a sum over `invoices`
  ÷ a count over `accounts`). *Recommendation:* not now. Allowing a ratio's two sides to name
  different collections is a small extension of R2 (two aggregates, no join), but it needs a rule
  for pairing groups across collections. Wait for a tenant that needs it.
- **Q4. Alerts on a metric?** "Tell me when open tickets rise 20 % week over week."
  *Recommendation:* a later slice: a p6/01 watch whose target is a metric result. It is not needed
  for the agent and view jobs here.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `› metrics is a config type with its schema` (the `acceptance/metadata-contract` suite's per-type cases run on it); `core-model system_collections::metrics_has_agent_and_kind` | black-box; kn-core unit |
| R2 | `› sum of a text field is METRIC_INVALID`, `› a nested ratio is METRIC_INVALID`, `› a formula field is METRIC_INVALID`, `› min of a date is allowed` | `acceptance/api/tests/metrics.spec.ts` |
| R3 | `› a dimension that does not admit eq is METRIC_INVALID`, `› more than max-dimensions is METRIC_INVALID`, `› a ratio's default format is percent` | black-box |
| R4 | `› a binding in the filter is METRIC_INVALID`, `› a query filter narrows and cannot widen` | black-box |
| R5 | `› plan_config shows METRIC_INVALID with pointers before apply` (`mcp-config.spec.ts`), `› an unknown preset is METRIC_INVALID` | black-box |
| R6 | `› deleting a field a metric uses is refused with the metric named` | black-box |
| R7 | `› a member lists only metrics on readable collections`, `› a metric over a hidden field is not listed`, `› filter[q] matches synonyms`, `› an inactive metric is METRIC_NOT_FOUND`, `› the base filter is not returned` | black-box (negative on purpose) |
| R8 | `› an unreadable collection's metric results are METRIC_NOT_FOUND` | black-box |
| R9 | `› an undeclared groupBy is INVALID_QUERY`, `› a filter on a non-dimension is INVALID_QUERY`, `› range and from together is INVALID_QUERY`, `› an unknown parameter is INVALID_QUERY` | black-box |
| R10 | `core-query metrics::tests::presets_match_date_range_vectors`; `› no range uses defaultRange`, `› a metric without timeField refuses range` | kn-core unit; black-box |
| R11 | `core-query metrics::tests::previous_year_clamps_feb_29`; `› compare previous pairs buckets by position` | kn-core unit; black-box |
| R12 | `› a metric's count equals _aggregate's under the same filter`, `› max-groups applies (AGGREGATE_TOO_LARGE)`, `› a member's result counts only rows they may read` | black-box |
| R13 | `› a ratio with a zero denominator is null`, `› deltaRatio is null when previous is 0`, `› values are decimal strings` | black-box |
| R14 | `› a picklist group is labelled with its option`, `› a reference group is labelled with its display value`, `› an unreadable reference is labelled with its id` | black-box |
| R15 | `› drivers rank values by abs(delta) and keep drivers-top`, `› drivers of an avg metric are INVALID_QUERY`, `› share is null when the total delta is 0` | black-box |
| R16 | `mcp-operations.spec.ts › the metrics toolset lists four tools`, `› get_metric_results answers as the caller`; `agent-surface.mjs --check` | black-box; Guards |
| R17 | `kn-mcp resources::tests::index_equals_the_files` (extended), `› kn://docs/metrics reads` | kn-mcp unit; black-box |
| R18 | `view-corpus.v1.json` cases `metric-source-*`; `kn-ui-core` fixture `render/sources/metric.json`; `acceptance/ui-runtime/tests/metric-source.spec.ts › a stat tile shows a metric with its delta`, `› a missing metric is the node's error` | conformance; black-box |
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
- `kn-protocol/schemas/ui/view.v1.schema.json`: `$defs/metricSource`; `view-corpus.v1.json` cases.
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
