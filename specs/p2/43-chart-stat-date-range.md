# 2.43 — Charts, KPI tiles and date ranges: `kn.chart`, `kn.stat`, `kn.date-range-input`

> **Status:** ✅ Built (2026-11-28): §5 answers recorded (Craig, 2026-11-28); built in one PR, with the
> implementation notes of §9.
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell, acceptance · **Extractor session:** this
> PR's (started by the UI portability planning session) · **Implementer session:** p2-43-charts
> (one PR: time buckets, the `aggregate` source, the three blocks)
> **Reference:** `kelta-io/kelta` at `0e1bb42b`. Its jobs come from three places:
> - dashboard widgets: `kelta-ui/app/src/pages/app/DashboardViewPage/widgets/ChartWidget.tsx`
>   (Recharts bar and pie, drill-through) and `MetricWidget.tsx` (one aggregate value with a
>   label);
> - the widget data service: `kelta-worker/…/service/DashboardDataService.java` (`metric` and
>   `chart` over `COUNT`, `SUM`, `AVG`, `MIN`, `MAX`, grouped in memory);
> - the monitoring pages that spec p5/18 ported (range presets, KPI tiles, metric charts).
>
> Kelta Next's own first consumer is kn-observability 1.2.0 (spec p4/16 C10, rows G3–G5).
> **Later refusal:** [p8/11](../p8/11-view-check-gaps.md) R3 applies R3's bound rule to a view's `aggregate` source: a `timeBucket` without `gte`/`gt` and `lt`/`lte` on the first `groupBy` field is `VIEW_SOURCE_INVALID`, with R3's own text.

"Spec pN/NN" names another slice, and its terms are used as defined there: p2/03 (`_aggregate`),
p2/29 (the view runtime: sources, state, bindings, node errors), p2/35 (the builder), p4/16 (G1
`module-route` source, G2 `kn.data-table`), p5/18 (kn-observability's metric routes) and
ops/ui-portability (`surface`, `renderers`, ports, guards).

## 1. Scope

**Inventory rows**
- New: `shell.chart` (the `kn.chart` block), `shell.stat` (the `kn.stat` block),
  `shell.date-range-input` (the `kn.date-range-input` block).
- Changed: `core.query.aggregate` (time buckets, R1–R8).

**What this slice makes work.** An author places a chart, KPI tiles and a date range on any view
from data alone, and the same view renders on every host. It has four parts:

1. **Time buckets on `_aggregate`.** `timeBucket` and `timeZone` group a date or date-time field by
   calendar unit in the viewer's zone, and the answer holds every bucket of the range, so a time
   series has no holes.
2. **An `aggregate` view source.** It reads `_aggregate` as the signed-in caller, as `query` reads
   the list. The view runtime adds display labels for the group keys.
3. **Three runtime blocks.**
   - `kn.chart` draws bar, line and area charts from paths into any source's result.
   - `kn.stat` shows one value, with an optional delta against a comparison value.
   - `kn.date-range-input` picks a range from presets and writes it to view state, which sources
     bind with `$state`.
4. **Pure models.** Series extraction, delta, presets and value formats are DOM-free logic modules
   with shared conformance vectors, so the native renderers reuse them (ops/ui-portability R16,
   plan W3).

kn-observability 1.2.0 (p4/16 C10) builds its metric pages from these parts: `metric-range`,
`metric-summary` and `metric-chart` become `kn.date-range-input`, `kn.stat` and `kn.chart` over
`module-route` sources. No gate suite moves: this slice adds cases to `acceptance/api` and
`acceptance/ui-runtime`.

## 2. Behavior to keep

Jobs today's Kelta and spec p5/18 do for users, and the rule that keeps each.

| # | Rule | Reference |
|---|---|---|
| K1 | A KPI shows one aggregate (`count`, `sum`, `avg`, `min`, `max`) of a collection's rows under a filter, with a label. A missing value shows `—`. | `MetricWidget.tsx`; `DashboardDataService.java:232-266` |
| K2 | A chart groups a collection's rows by one field and plots one aggregate per group as bars. | `ChartWidget.tsx`; `DashboardDataService.java:273-330` |
| K3 | A reference group shows the referenced record's display value, not its id. A null group shows as "(empty)". | `DashboardDataService.java:323-330`; `ChartWidget.tsx` (`'(empty)'`) |
| K4 | Choosing a bar drills through: it narrows a list to that group. The null group does not drill. | `ChartWidget.tsx` `onSegmentClick` |
| K5 | A chart with no data shows an empty state, not an empty axis. | `ChartWidget.tsx` (`chart-empty`) |
| K6 | Time series over a range: one point per step, with a `null` point drawn as a gap, never as `0`. | p5/18 R2, C7, C15 |
| K7 | The range is chosen from presets (1 h, 6 h, 24 h, 7 d, 30 d, default 24 h) or set by hand. One range drives every tile and chart on the page. Refresh is by a button, not a timer. | p5/18 R4, C15 |
| K8 | A chart's values are also readable as a table. | p5/18 C15 ("the step's values in an accessible table") |
| K9 | Values are text: nothing in a tile or a chart renders HTML from data. | p5/18 C15; p4/16 R7 |

New rules (this slice).

### A. Time buckets on `_aggregate` (kn-core, `core.query.aggregate`)

| # | Rule |
|---|---|
| R1 | `GET /api/{collection}/_aggregate` admits `timeBucket`, one of `minute`, `hour`, `day`, `week`, `month`, `quarter`, `year` or `auto`. It buckets the **first** `groupBy` field, which must be a `DATE` or `DATETIME` field. Any other first field answers `400` `INVALID_QUERY` `timeBucket needs a date or date-time field first in groupBy`, with `source.parameter` `timeBucket`. `minute` and `hour` on a `DATE` field answer `400` with the p2/03 detail form `timeBucket '<unit>' does not apply to field '<f>' of type DATE`. |
| R2 | `timeZone` is an IANA zone name or `UTC`; it defaults to `UTC`. A bucket is the interval from the local start of its unit in that zone to the local start of the next one. A week starts on the tenant's `calendar.week-start` (R8); quarters start in January, April, July and October. A local start that does not exist (a DST gap) is the first instant after it. A `DATE` has no zone (p2/28), so there `timeZone` has no effect and the answer echoes `null`. An unknown zone answers `400` `INVALID_QUERY`, `source.parameter` `timeZone`. `timeZone` without `timeBucket` answers `400` (not admitted). |
| R3 | `timeBucket` needs both bounds on the bucketed field: `filter[<f>][gte]` or `[gt]`, and `filter[<f>][lt]` or `[lte]`. A missing bound answers `400` `INVALID_QUERY` `timeBucket needs filter[<f>][gte] and filter[<f>][lt]`, `source.parameter` `timeBucket`. The bounds make every answer finite and let R5 fill it. |
| R4 | A bucket's key is its start: an RFC 3339 UTC instant for a `DATETIME` (the instant of the local start), `YYYY-MM-DD` for a `DATE`. Measures are those of p2/03, computed per bucket. |
| R5 | **The answer is filled.** It holds every bucket that overlaps the bounds. Each one appears once per combination of the other `groupBy` keys that occurs in the answer, and a combination with no rows in a bucket has `count` 0 and its measures `null`. With `timeBucket`, groups are ordered by bucket ascending, then by the other keys ascending (collation `C`, nulls last), not by count. |
| R6 | `auto` picks the smallest unit in the ladder `minute`, `hour`, `day`, `week`, `month`, `quarter`, `year` that gives at most `query.aggregate.auto-max-buckets` buckets over the bounds (`minute` and `hour` only for a `DATETIME`). The answer's attributes gain `timeBucket` (the unit used, never `auto`) and `timeZone` (as R2). Without `timeBucket` both are absent. |
| R7 | The bucket count, and the filled group count (R5), are checked against `query.aggregate.max-groups` before any row is read. More answers `400` `AGGREGATE_TOO_LARGE` with `source.parameter` `timeBucket`. Everything else holds as in p2/03: the read scope, field security (`403` for a hidden field), one read snapshot, `links.self` and `id` from the canonical request (which now holds `timeBucket` and `timeZone`). |
| R8 | New settings: `query.aggregate.auto-max-buckets` (integer 10–1000, default 100, scopes platform, tier and tenant, exposure platform) and `calendar.week-start` (integer 1–7, ISO weekday, default 1 = Monday, scopes platform, tier and tenant, exposure client). kn-core reads the week start for week buckets. The date range input reads the same setting for "this week", so the two always agree. |

### B. The `aggregate` view source (`view.v1`, the view runtime)

| # | Rule |
|---|---|
| R9 | `view.v1` gains `$defs/aggregateSource`: `{kind: "aggregate", collection, groupBy?, timeBucket?, sumOf?, avgOf?, minOf?, maxOf?, filter?, activation?}`. <ul><li>`groupBy` is 1–5 field names, capped at run time by `query.aggregate.max-group-by`.</li><li>`timeBucket` is a literal unit or a binding.</li><li>The measures are field-name arrays.</li><li>`filter` is the list grammar's typed filter, with bindings (p2/29).</li></ul> It reads `GET /{slug}/api/<collection>/_aggregate` as the signed-in caller, with the same activation, pending and error states as `query`. |
| R10 | With `timeBucket`, the runtime sends `timeZone` = the view runtime's zone (the same `tz` formulas see, `ViewRuntime.tsx` `clock`). No author ever types a zone, and a formula and a bucket agree on what "today" is. |
| R11 | The checker (kn-core `core-views` and `check.ts`, mirrored by `view-corpus.v1.json`) checks an aggregate source as it checks a query source: the collection and each named field resolve (`VIEW_SOURCE_UNRESOLVED`), and the caller-independent type rules of R1 and p2/03 hold (`VIEW_SOURCE_INVALID`, with a pointer at the member). Rules that depend on the caller (read scope, field security) stay run-time answers, shown as the node's error (p2/29 R8). |
| R12 | **Key labels.** The normalized result is the `record-aggregates` document, and the runtime adds a `label` object to each group: one member per `groupBy` field, holding the key's display text. <ul><li>A picklist key shows its option label.</li><li>A reference key shows the referenced record's display value, read in one list request per reference field per answer (`filter[id][in]`, `fields[<target>]=<display field>`, read scope applied). A key the caller cannot read shows its id.</li><li>A boolean key shows the copy `kn.value.true` or `kn.value.false`.</li><li>A null key shows `kn.chart.empty-key` ("(empty)").</li><li>A date or time key shows the bucket's start, formatted in the runtime's zone and locale for its unit.</li><li>Any other key shows its value as text.</li></ul> Paths reach a label as `["label", "<field>"]`. Built in `kn-ui-core` by [p8/36](../p8/36-workbench.md) R37; a chart that names no `xLabel` or `seriesLabel` uses these labels (R38). |

### C. `kn.chart`

| # | Rule |
|---|---|
| R13 | A chart is data, not code. Its props are paths into one source's normalized result (paths as in `$source`, starting at `data`): <ul><li>`title`: text or `$message`, the figure's caption and accessible name.</li><li>`source`: a source name.</li><li>`rows`: the path to an array; each item is a row.</li><li>`x`: the path, within a row or point, to its x value; optional `xLabel`, the path to its display text.</li><li>`xType`: `time` or `category`, default `category`.</li><li>`measures`: 1–8 entries `{value: path, label: text or $message, format?}`.</li><li>`seriesBy`: optional, the path to a key that splits rows into one series per value (with exactly one measure); optional `seriesLabel`, the path to its display text.</li><li>`points`: optional. When set, each row is itself one series, its points are at this path, and `x` and the measure paths are read relative to a point.</li></ul> No formula and no expression is evaluated per point. The view checker refuses a `source` that names no source (`VIEW_SOURCE_UNRESOLVED`) and a `seriesBy` with more than one measure (`VIEW_PROP_INVALID`). |
| R14 | `kind` is `bar`, `line` or `area`. `stacked` (bar and area only, default false) stacks the series. `nulls` is `gap` (default) or `zero`: with `gap`, a `null` value or one that is not a number is a break in a line or area and no bar. Numbers may arrive as JSON numbers or as decimal strings (p2/03 measures); both are read exactly. The y axis starts at 0 unless a value is negative. |
| R15 | **Series model.** A pure function, `chartSeries(result, props) → {series[], xValues[], truncated}` in `@kn/blocks/src/chart/model.ts` (no DOM, no React), builds the series. Series keep their first-appearance order. x values keep source order for `category` and are sorted ascending for `time`. At most `maxSeries` series (default 8, at most 12) and `maxPoints` x values (default 500, at most 1000) are drawn. More sets `truncated`, and the chart shows the caption `kn.chart.truncated` (`kn-chart-truncated`, "Showing N of M …"). The function runs the shared vectors in `kn-protocol/ui/conformance/chart/`. |
| R16 | A time axis shows instants in the runtime's zone and locale. Tick labels are picked from the x values, so a bucket boundary is always a tick. They are formatted for the bucket size (R6's `timeBucket`, when the source answers one) or the smallest gap between points. |
| R17 | States: <ul><li>pending shows the chart's skeleton at its final size (no layout shift);</li><li>an error is the node's error (p2/29 R8): a sibling still renders, and retry repeats the read;</li><li>no rows, or every value null, shows `kn-chart-empty` with the copy `kn.chart.empty`.</li></ul> |
| R18 | **Accessibility.** <ul><li>The chart is a `figure`. Its title is the `figcaption`.</li><li>The drawing has `role="img"` and an accessible name built from data by the model: kind, series names, point count and x range (`kn.chart.summary`).</li><li>The same series are always in a data table (`kn-chart-table`): x values as row headers, series as column headers, values formatted as on the chart. It is visually hidden until the "Show table" toggle (`kn-chart-table-toggle`, `aria-expanded`) shows it.</li><li>The chart is one tab stop. Left and Right (and Home and End) move a focus cursor along x. A live region (`aria-live="polite"`) reads that x value's series values, which pointer hover also shows.</li><li>Colour is never the only cue: line series also differ by dash pattern by index, legend entries carry the same pattern, and the table names every series.</li><li>Series colours are theme tokens (R33) whose contrast against the surface is at least 3:1 (WCAG 1.4.11).</li></ul> |
| R19 | A legend shows with two or more series. Choosing an entry hides or shows that series, as local view state only. At least one series stays shown. |
| R20 | **Drill-through.** A chart with `selectState` (an `x-kn-state` string prop) writes the chosen x value's raw key, not its label, into that state entry when a bar or point is chosen by pointer, or by Enter on the focus cursor. A list on the same view narrows by binding it in `fixedFilters`. Choosing the null group, or choosing the selected value again, writes `null`. The chart also fires `select`, for actions that need no payload (`navigate` to a fixed route, `toast`). |
| R21 | Every text the chart draws (tick labels, legend, tooltip, table cells) is a text node from the formatted value. No data reaches an attribute that can load a URL, and no HTML is rendered (K9). |
| R22 | *(Since p11/04 R31 the pure function is `kn-ui-core/crates/kn-chart`, called through the WASM's `chartGeometry`; `layout.ts` is gone, and its numbers are kept as `ui/conformance/chart/geometry.json`.)* The web renderer draws inline SVG from `chart/layout.ts`, a pure function from the series model and a size to marks, ticks and paths. It uses no chart library (C8). A line or area series is one `path` element, so the DOM stays bounded at any point count. The chart is responsive to its container's width through the host's size port; its height is the `height` prop (`sm`, `md`, `lg` in theme scale steps, default `md`). Test ids: the figure `kn-chart`, each series path `kn-chart-series`, each bar or point target `kn-chart-mark` with `data-x` (the raw key, as text). |

### D. `kn.stat`

| # | Rule |
|---|---|
| R23 | Props: <ul><li>`label` (text or `$message`, required);</li><li>`value` (a binding, required);</li><li>`format` (R30);</li><li>`compare` (a binding to the comparison value, optional);</li><li>`compareLabel` (text or `$message`, default `kn.stat.vs-previous`);</li><li>`delta`: `percent` (default) or `absolute`;</li><li>`goodDirection`: `up` (default), `down` or `none`.</li></ul> `value` and `compare` accept a JSON number, a decimal string or `null`. A `value` binding that finds nothing (its source answered no row) is `null` and shows `—` (K1, p2/46 R24); a source that failed or is still loading keeps its own state. Any other type shows `—` and the copy `kn.stat.not-a-number`. |
| R24 | **Delta** is a pure function, `statDelta(value, compare, mode)` in `@kn/blocks/src/stat/delta.ts`, computed exactly in decimal (`@kn/blocks` `decimal.ts`): `absolute = value − compare` and `ratio = absolute / |compare|`. With `percent`, the tile shows `ratio` as a percent with one fractional digit, rounded half-even. When `compare` is 0 the ratio is undefined and the tile shows `absolute`. When either value is null there is no delta row. `trend` is `up`, `down` or `flat` (equal values). `tone` is `positive` when the trend matches `goodDirection`, `negative` when it opposes it, and `neutral` for `flat` or `none`. Shared vectors: `kn-protocol/ui/conformance/stat/delta.json`. |
| R25 | A delta is never shown by colour alone. It carries an arrow glyph for `trend` and the text "+12.5 % vs previous period". `tone` maps to the theme's `success` and `danger` tokens. The tile's accessible name reads label, value and delta in that order. Test ids: `kn-stat-value`, and `kn-stat-delta` with `data-trend` and `data-tone`. |
| R26 | A tile's value and its comparison usually come from two sources over two ranges: the date range's current and previous ranges (R28). Each side shows its own pending state. An error in the comparison source hides only the delta row; an error in the value source is the node's error. |

### E. `kn.date-range-input`

| # | Rule |
|---|---|
| R27 | Props: <ul><li>`fromState`, `toState` (required, `x-kn-state` string entries);</li><li>`previousFromState`, `previousToState` and `presetState` (optional);</li><li>`presets` (the list of preset keys offered, R29);</li><li>`defaultPreset` (a key of `presets`);</li><li>`custom` (boolean, default true: allow a hand-set range);</li><li>`granularity`: `datetime` (default; states hold RFC 3339 UTC instants with second precision) or `date` (states hold `YYYY-MM-DD` in the runtime's zone).</li></ul> `to` is always exclusive, so sources bind `lt`. |
| R28 | **Previous range.** For a rolling preset or a custom range, the previous range has the same length and ends where the current one starts. For a calendar preset, it is the same span one unit earlier, by calendar arithmetic in the zone, with the day of month clamped. So "this month to date" on 31 March compares with 1–28 February, not with the 31 days before. |
| R29 | **Presets are data.** A preset is either `{key, label, rolling: <ISO 8601 duration>}` (ending now) or `{key, label, calendar: <unit>, offset: <integer ≤ 0>, toDate?: boolean}` (a whole calendar unit of R1's ladder, `offset` units back; with `toDate`, it ends now). Its `label` is a `$message` key. The seeded catalog is `kn-protocol/ui/date-range-presets.json`: `1h`, `6h`, `24h`, `7d`, `30d`, `90d`, `today`, `yesterday`, `this-week`, `last-week`, `this-month`, `last-month`, `this-quarter`, `last-quarter`, `this-year`, `last-year`. Messages are in `core.ui-messages`. A view names the presets it offers by key, and `defaultPreset` defaults to `24h`. An unknown key answers `VIEW_PROP_INVALID` at its pointer. |
| R30 | **Resolution** is a pure function, `resolveRange(preset or custom, now, timeZone, weekStart) → {from, to, previousFrom, previousTo}` in `@kn/blocks/src/date-range/model.ts`, with vectors in `kn-protocol/ui/conformance/date-range/` (DST days, leap years, month-end clamping, week starts 1 and 7). `now` and the zone come from the view runtime's clock; the week start comes from `calendar.week-start` (R8). The vectors are also run by a kn-core unit test against R2's bucket boundaries, so "this week" and a week bucket share one definition. |
| R31 | **Initial state.** `component.v1` gains `stateInit`, a closed enum of pure initializers; this slice adds one, `date-range`. At admission, before any source starts, the view runtime runs the node's initializer over its literal props and the clock, then writes the named state entries, validated against their schemas. So a source bound to the range never reads with the entries' static defaults, and never reads twice on load. A second date range node naming the same entries is `VIEW_STATE_ASSIGNMENT` at save. |
| R32 | Choosing a preset or applying a custom range writes all named entries in one state commit, so dependent sources refetch once. **Refresh** (`kn-date-range-refresh`) resolves the current preset again with the new `now`, and refetches the dependent sources even when no value changed (a custom range). There is no timer (K7). The control is a labelled group: presets are a single-select segmented control (`aria-pressed`), or a menu past `inlinePresets` (default 5), and the custom range is two date or date-time fields with an Apply button. A custom range whose `from` is not before `to` is refused inline (`kn.date-range.order`), and nothing is written. Test ids: `kn-date-range-preset-<key>`, `kn-date-range-refresh`, `kn-date-range-custom`. |

### F. Shared

| # | Rule |
|---|---|
| R33 | **Formats.** `format` is `{kind, unit?, currency?, digits?}`, applied by one pure formatter, `@kn/blocks/src/format/value.ts`, through the host's locale: <ul><li>`kind`: `number`, `integer`, `percent` (the value is a fraction), `duration` (`unit` `ms`, `s`, `min` or `h`), `bytes`, `currency` (`currency` an ISO 4217 literal or binding), `datetime` or `text`;</li><li>`digits`: 0–6.</li></ul> The vectors are in `kn-protocol/ui/conformance/format/`. kn.data-table (p4/16 G2) uses the same formatter and format object. Spec p8/14 R14 adds the members `minDigits`, `notation`, `grouping`, `signDisplay`, `currencyDisplay`, `accounting`, `scale`, `unitDisplay`, `dateForm` and `age`, and the kinds `unit` and `date`; a member must fit its kind (p8/14 R16), and a currency format with no code takes the setting `formats.currency.default` (p8/14 R30). |
| R34 | `ui-theme-tokens.v1` gains an optional `chart`: 8 colours per mode, all present when given. A theme without it uses the built-in palette in `kn-protocol/ui/theme-scale-defaults.json`'s new `chart` member. kn-core refuses a palette colour under 3:1 contrast against that mode's `surface` (`400` at its pointer), as it does other tokens. |
| R35 | **Portability.** The three descriptors are `surface: runtime`, `renderers: ["web"]` (ops/ui-portability R1, R2, R14: no native renderer can be claimed until one ships). No prop is `className`, `style` or `html` (R15 there). `chart/`, `stat/`, `date-range/` and `format/` are logic modules under the source guard (R16 there). The only web-only parts are the `.tsx` renderers. |
| R36 | **Performance budget** (recorded in `reports/`; since p11/04 R32 the layout bench is `chart/geometry.bench.ts` and includes the call into the WASM). <ul><li>A line chart of 8 series × 500 points lays out in under 16 ms on the CI runner (`layout.bench.ts`), and renders at most 8 series paths plus the axes.</li><li>A bar chart of 500 x values × 8 series draws at most 4,000 bars.</li><li>A view with one date range, 4 tiles (current and previous sources) and 2 charts makes at most 6 requests on load and on each range change, and none twice.</li><li>A time-bucketed `_aggregate` over 1,000,000 rows and 100 buckets answers within the p2/03 aggregate budget on the dev stack.</li></ul> |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Time buckets in SQL** (R1–R7), not by grouping raw date values. Today's chart groups in memory by the formatted value, so a date-time group is one row per distinct instant. | yes (new parameters) | A time series per day or month is the main chart job. In-memory grouping is p2/03 C15's bug again. |
| C2 | **Filled answers** (R5): empty buckets come from the server as `count` 0. | yes | Every client (web, native, a module) gets the same series without filling gaps in its own code, and DST and the week start are decided once, in one place. |
| C3 | **Bounds are required** with `timeBucket` (R3). | yes | An unbounded bucketed query is unbounded work and cannot be filled. A chart always has a range. |
| C4 | **`auto` buckets on the server** (R6), from the bounds and a setting. | yes | One ladder for every host. A seeded default meets rule 1. |
| C5 | **Charts are views of catalog blocks over sources**, not `dashboards` and `dashboard-components` rows with their own data API (`/api/dashboards/{id}/data`). A dashboard is a `ui-views` row of `kn.date-range-input`, `kn.stat` and `kn.chart` nodes. | yes | `analytics.dashboards` is dropped (Craig, 2026-11-17). Its user job, charts and KPIs over records, is met by views, which are already config (plan/apply, export, broadcast) and already portable. |
| C6 | **A chart reads any source.** The same block draws an `aggregate` answer, a `module-route` answer (kn-observability's `metric-series` resources with `points`) or a `query` list, by paths (R13). | yes | p4/16: a module's UI is catalog parts only. A chart tied to `_aggregate` would push kn-observability back to code. |
| C7 | **Drill-through writes state** (R20) instead of navigating with an event payload. | yes | p2/29 actions cannot read an event payload. State is the existing way one block narrows another, and it works the same on native. |
| C8 | **No chart library on the web.** Inline SVG from a pure layout function (R22). ROADMAP → Library picks gains the row "Charts (web): none, inline SVG from `@kn/blocks/src/chart/layout.ts`; native: Swift Charts (apple), Vico for Compose (android)". | no | p5/18 C15's reasoning holds for a generic block: a chart library is a large dependency that renders backend data on the app origin, and three kinds plus a table do not need one. Recharts (today) pulls in D3 modules and its own DOM handling, and ECharts adds hundreds of kilobytes. Native platforms have first-party charting, so a web library would be shared with no other host. |
| C9 | **Date range state is plain strings** in named entries (R27), not an object in one entry. | yes (view authors) | `$state` bindings take no path (view.v1 `stateBinding`), so separate entries bind straight into `filter[…]` and module-route `query` values, with the existing `x-kn-state: string` contract. |
| C10 | **`stateInit`** in `component.v1` (R31): a closed enum of pure initializers. | yes (descriptor contract) | A range relative to now cannot be a static state default. Without it, every source would read twice on load, the first time with a wrong range. A closed enum keeps it data, and every host implements the same functions from shared vectors. |
| C11 | **Pie charts are not ported** (§4). | yes | A pie is hard to read, and its table fallback is a bar chart's. Bar covers the job. |
| C12 | **The zone is the view runtime's `tz`** (R10, R16, R30), not the server's, and not one an author picks. | yes | A chart, a formula and a date range on one page must agree on "today". §5 Q1: `tz` is the profile `timezone`, then `users.timezone.default`, then the device. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `dashboards`, `dashboard-components`, `/api/dashboards/{id}/data`, `/tree`, `/validate` and the dashboard viewer and builder pages | Dropped with `analytics.dashboards` (Craig, 2026-11-17). Views carry the job (C5). | `inventory/features.yaml` `analytics.dashboards` |
| The `pie` chart style | C11 | `ChartWidget.tsx` `chartStyle` |
| `aggregateOver: groupSizes` (a histogram of group sizes) | 1 tenant's dashboards, and a two-level aggregate. A rollup or formula field (p2/16, p2/27) plus a grouped chart covers it. | `DashboardDataService.java:290-298` |
| `RecordsWidget` (a list in a dashboard) | `kn.record-list` and `kn.data-table` already exist as view blocks. | `RecordsWidget.tsx` |
| Fiscal years, custom quarter starts, sparklines in a tile, scatter, heat maps and a dual y axis | Not done today. Each would be a later, separate catalog entry or prop. | — |

## 5. Open questions (answered)

Craig answered all three on 2026-11-28, each with the extractor's recommendation.

1. **Which zone is "the viewer's"?** Today the view runtime's `tz` is the device's zone
   (`ViewRuntime.tsx:158`), while list views use the user's profile `timezone` (p2/28). This slice
   uses `tz` everywhere (C12). **Answer (Craig, 2026-11-28):** `tz` becomes the profile `timezone`,
   falling back to `users.timezone.default` and then the device, in this slice, at the clock port,
   with a vector, so a dashboard reads the same on a phone abroad and at a desk.
2. **Keep the chosen range across reloads?** p5/18 kept the range in the URL; view state is
   page-local (p2/29). **Answer (Craig, 2026-11-28):** not in this slice. A reload returns to
   `defaultPreset`. A generic "view state in the URL" (deep links for any state entry) belongs to
   the view runtime and serves every block, so it is a later slice of its own.
3. **Week start per tenant or per user?** **Answer (Craig, 2026-11-28):** a tenant setting,
   `calendar.week-start` (R8), now. A user override can come with Q1's profile settings later
   without changing any contract, since the client already sends what it resolves.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `acceptance/api/tests/aggregate-time-buckets.spec.ts › timeBucket groups a date-time field by day` and `› timeBucket needs a date field first` | Kelta Next suite (black-box) |
| R2 | `› buckets follow the time zone, DST included` and `› an unknown zone is refused` | Kelta Next suite |
| R2 (DATE) | `› a DATE field ignores the zone` | Kelta Next suite |
| R3 | `› timeBucket needs both bounds` | Kelta Next suite |
| R4, R5 | `› empty buckets are filled, ordered by bucket` and `› other groupBy keys are filled per bucket` | Kelta Next suite |
| R6 | `› auto picks the unit from the bounds and echoes it` | Kelta Next suite |
| R7 | `› too many buckets is AGGREGATE_TOO_LARGE`, `› the canonical request holds the bucket and the zone`, `› a member reads as on the list` | Kelta Next suite |
| R8 | `› week buckets start on calendar.week-start` | Kelta Next suite |
| R2, R30 (one definition) | `core_query::aggregate::buckets::tests::matches_date_range_vectors` (runs `kn-protocol/ui/conformance/date-range/*.json`) | kn-core unit |
| R5 (SQL) | `core_query::aggregate::buckets::tests::fill_cross_product`, `::dst_gap_start` and `::bucket_sql_bins_by_thresholds` | kn-core unit |
| R1, R3, R6 (parameters) | `core_query::aggregate::buckets::tests::bucket_parameter_errors` and `::auto_climbs_the_ladder` | kn-core unit |
| R9, R11 | `kn-protocol/schemas/ui/view-corpus.v1.json` cases `aggregate-source-*`, run by kn-core `core_views::corpus` and `view-runtime/corpus.test.ts` | kn-core + kn-sdk-web unit |
| R10, R12 | `view-runtime/aggregate.test.ts › sends the runtime zone, only with timeBucket (R10)` and `› labels picklist, reference, boolean, null and bucket keys (R12)` | kn-sdk-web unit |
| R12 (read scope) | `view-runtime/aggregate.test.ts › a reference key the caller cannot read shows its id (R12)` | kn-sdk-web unit |
| R13, R14, R15 | `blocks/src/chart/model.test.ts` against `kn-protocol/ui/conformance/chart/*.json` (long rows, `seriesBy`, `points`, decimal strings, nulls, truncation) | kn-sdk-web unit |
| R13, R17, R21 | `acceptance/ui-runtime/tests/charts.spec.ts › a bucketed line chart draws one path per series and an empty state with no rows` | Kelta Next suite |
| R16, R22 | `blocks/src/chart/layout.test.ts › ticks on bucket boundaries in the zone; one path per series` | kn-sdk-web unit |
| R18 | `acceptance/ui-runtime/tests/charts.spec.ts › the chart has a data table, a name and keyboard reading` | Kelta Next suite |
| R19 | `blocks/src/chart/Chart.test.tsx › legend toggles a series and keeps one` | kn-sdk-web unit |
| R20, C7 | `acceptance/ui-runtime/tests/charts.spec.ts › choosing a bar narrows a list on the same view` | Kelta Next suite |
| R23, R24 | `blocks/src/stat/delta.test.ts` against `kn-protocol/ui/conformance/stat/delta.json` | kn-sdk-web unit |
| R25, R26 | `acceptance/ui-runtime/tests/charts.spec.ts › a stat tile shows value and delta against the previous range` | Kelta Next suite |
| R27, R28, R29, R30 | `blocks/src/date-range/model.test.ts` against `kn-protocol/ui/conformance/date-range/*.json` | kn-sdk-web unit |
| R29 | `view-corpus.v1.json` case `date-range-unknown-preset` | kn-core + kn-sdk-web unit |
| R31, C10 | `view-runtime/controller.test.ts › stateInit writes the range before any source starts; one read on load`; corpus case `date-range-shared-state` | kn-sdk-web unit |
| R31, R32 | `acceptance/ui-runtime/tests/charts.spec.ts › a preset reloads every bound source once; refresh refetches` | Kelta Next suite |
| R32 | `blocks/src/date-range/DateRangeInput.test.tsx › custom range order refused; presets menu past inlinePresets` | kn-sdk-web unit |
| R33 | `blocks/src/format/value.test.ts` against `kn-protocol/ui/conformance/format/*.json` | kn-sdk-web unit |
| R34 | `core_metadata::theme::tests::chart_palette_contrast` (complete or absent; under 3:1 refused at its pointer); `@kn/ui` `chart.test.ts`; kn-shell `theme/apply.test.ts › the chart palette` | kn-core + kn-sdk-web + kn-shell unit |
| §5 Q1 | kn-shell `ViewPage.tsx`'s `viewTimeZone` (profile zone, then `users.timezone.default`, then the device), `acceptance/api/tests/me.spec.ts` (`timeZone` on the principal) | kn-shell unit + Kelta Next suite |
| R35 | `scripts/ui_portability.py` (the descriptor lint and renderer coverage of ops/ui-portability R14, R15) and the Biome guard (R16 there) | CI (protocol job) |
| R36 | `blocks/src/chart/layout.bench.ts` and `layout.test.ts › 8 series × 500 points lay out quickly as exactly 8 paths`, `› a bar chart of 500 x values × 8 series draws at most 4,000 bars`; `charts.spec.ts › a preset reloads every bound source once; refresh refetches` (the request count) | kn-sdk-web bench + Kelta Next suite |
| K1–K9 | covered by R1–R33 above (K1: R23 over an `aggregate` source; K2: R13; K3: R12; K4: R20; K5: R17; K6: R5, R14; K7: R29, R32; K8: R18; K9: R21) | — |
| C1–C4 | R1–R7 | — |
| C5, C6 | p4/16's `› the range input reloads tiles, chart and endpoint table` (browser): kn-observability 1.2.0 over `module-route` sources | p4/16's suite |
| C8 | `kn-sdk-web` dependency check: `@kn/blocks` `package.json` has no chart library | kn-sdk-web unit (`descriptors.test.ts`) |
| C9, C11, C12 | covered by R27, R13 (no `pie` kind: `kind` enum) and R10 | — |

The black-box cases are written with this spec: `acceptance/api/tests/aggregate-time-buckets.spec.ts`
and `acceptance/ui-runtime/tests/charts.spec.ts`, each `forSlice('p2/43')`.

## 7. Contracts touched

**New**
- `kn-protocol/ui/date-range-presets.json` (R29).
- `kn-protocol/ui/conformance/{chart,stat,date-range,format}/` (vectors).

**Changed**
- `kn-protocol/openapi/core/records.yaml` `aggregateRecords`: the `timeBucket` and `timeZone`
  parameters, and the new `400` details.
- `kn-protocol/schemas/core/record-aggregate.v1.schema.json`: the `timeBucket` and `timeZone`
  attributes, and the order rule of R5.
- `kn-protocol/schemas/ui/view.v1.schema.json`: `$defs/aggregateSource` in `source`; corpus cases.
- `kn-protocol/schemas/ui/component.v1.schema.json`: `stateInit` (enum `date-range`).
- `kn-protocol/schemas/ui/ui-theme-tokens.v1.schema.json`: optional `chart`;
  `kn-protocol/ui/theme-scale-defaults.json`: the built-in palette.
- The settings catalog (`kn-core/metadata/system/platform/setting-definitions.json`):
  `query.aggregate.auto-max-buckets`, `calendar.week-start`.
- The catalog: `kn.chart`, `kn.stat`, `kn.date-range-input` 1.0.0, each `surface: runtime`,
  `renderers: ["web"]`, `placements: ["view"]`, in `kn-sdk-web/packages/blocks/src/descriptors/`,
  `view-runtime/compiled.json`, `kn-shell/catalog/components.json`,
  `kn-shell/catalog/renderer-web.json` and kn-core's vendored catalog.
- `core.ui-messages`: `kn.chart.*`, `kn.stat.*`, `kn.date-range.*` and the preset labels.

**Renderers (notes only; nothing is claimed until a manifest ships, ops/ui-portability R14)**
- **apple:** Swift Charts (`BarMark`, `LineMark`, `AreaMark`; `.accessibilityChartDescriptor` for
  the table and audio graph); `kn.stat` as a native view; `kn.date-range-input` as a `Menu` of
  presets plus two `DatePicker`s. All three take the series, delta and range from `kn-ui-core`'s
  models.
- **android:** Jetpack Compose with Vico (`patrykandpatrick/vico`) for the chart and Material 3
  date range pickers. A Compose `Canvas` over `chart/layout`'s marks is the fallback if Vico does
  not meet R18.
- **desktop:** the web renderer in the embedded shell (plan W7).

## 8. Docs to update

**Specs and inventory**
- p4/16 rows G3–G5 point here (done in this spec's PR).
- p2/03 → Aggregate contract gains a "Time buckets" section that points here.
- `inventory/features.yaml`: rows `shell.chart`, `shell.stat`, `shell.date-range-input`, and
  `core.query.aggregate`'s notes.
- `ROADMAP.md` → Library picks: C8's row (done in this spec's PR).
- This spec's status line.

**Directory docs**
- `kn-sdk-web/CLAUDE.md`: the `chart/`, `stat/`, `date-range/` and `format/` models.
- `kn-core/CLAUDE.md` and `kn-core/docs/query.md`: time buckets.

**Phase index**: `specs/p2/README.md` slice table, row 43.

## 9. Implementation notes (the implementer, 2026-11-28)

Design calls made while building, each recorded here so the next reader need not reopen the code.

- **R2 rolling presets.** A rolling preset is an exact duration ending now: `24h` and `7d` are
  24 × n hours, never calendar days, so a DST day still spans 24 hours. A bucketed chart over
  `24h` that does not start on the hour has 25 hour buckets (R5 fills the partial ones), which the
  black-box chart case accepts.
- **R2 default zone.** `timeZone` absent is `UTC`; the view runtime always sends its own (R10), so
  only direct API callers see the default.
- **R8 scopes.** Both settings allow the platform, tier and tenant scopes, like the other
  `query.aggregate.*` limits, so a tier can set a default for its tenants.
- **R31 `stateInit`.** A component row stores it in the new column `component.state_init`
  (kn-core migration `0116_component_state_init.sql`, the `components` field `stateInit`), so the
  server's checker reads it from the catalog, not from code. kn-core `core-views` and the client's
  `check.ts` run the same key-specific component rules (two date range nodes on one entry,
  `defaultPreset` outside `presets`, `seriesBy` with more than one measure); the corpus holds a
  case for each.
- **R26 deferred props.** The view runtime's registry entry may list `deferred` props: those reach
  the block raw, and the block resolves them through the source port. `kn.stat`'s `compare` is the
  one deferred prop, so a pending or failed comparison changes only the delta row.
- **Copy.** A block's own words are `@kn/blocks`' `blocks.chart.*`, `blocks.stat.*` and
  `blocks.dateRange.*` messages (the package's prefix rule). Data copy, which views and the server
  name, is `core.ui-messages` (area `app`): the preset labels `kn.date-range.preset.<key>`,
  `kn.chart.empty-key`, `kn.value.true` and `kn.value.false`, read like a `$message`.
- **R33 `kind`.** The format object's member is `kind`, not `style`: ops/ui-portability R15 refuses a
  runtime prop named `style` at any depth (`scripts/ui_portability.py`).
- **R34.** The contrast minimum is the schema's `x-kn-chart-contrast` annotation (`{bg, min}`), read
  by kn-core's theme check and by `@kn/ui`'s test, never a constant in code. The built-in palette
  sits in `theme-scale-defaults.json`'s `chart`, which the scale readers skip.
