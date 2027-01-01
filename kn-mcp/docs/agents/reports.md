# Reports

A report is one or more tables worked out from the tenant's records: counted, measured, split by
fields of the record or of a record it refers to, compared with the period before, ranked, totalled
and put side by side. `preview_report` checks a definition, runs it as the person and answers its
tables; it saves nothing. This page is the definition's format (`describe_report_format` answers it),
and at its end how to save, show, run and share one.

## The order

1. `describe_report_format`: this page, once.
2. `describe_report_format` with `collection`, for each collection you use: what a report over it may
   use.
3. `preview_report`. When it answers problems, correct them and call it again.
4. `create_record` on `reports`, when the person wants to keep it.
5. `show_report`, to draw it in the chat.

## Pick the smallest tool

- The person may have it already: `list_records` on `reports` finds the reports they can open.

1. A named number ("open tickets", "revenue this quarter"): prefer a metric (kn://docs/metrics). It
   is the tenant's own definition of that number.
2. One count or sum over one collection: `aggregate_records` (kn://docs/operations).
3. More than that (fields of a related record, a comparison beside the value, shares, a running
   total, a top ten with the rest, two collections side by side): a report.

A report can use a metric as a value (`{"key": "bookings", "metric": "bookings"}`), so the number
stays the tenant's own. When two readings of the question are equally likely (won or booked, created
or closed), ask which one is meant before you run it.

## Write one

Read the collection's card first (`describe_report_format` with `collection`). `fields` has each path
with its `use`: `key` (split by it), `value` (measure it), `filter`, `column` (list it); `dateFields`
and `metrics` follow. `leftOut` names what did not fit: `describe_collection` has the rest. Use paths,
never labels. A definition is
`{"schemaVersion": 1, "parameters"?: […], "datasets": [1 to 8]}`. Every `key` starts with a lowercase
letter and holds letters, digits and `_`.

A `groups` dataset (the default `kind`) has:

- `collection`: the records counted. Start from the "many" side: to count deals per account, start
  from `deals` and reach the account, never the other way round.
- `rows` (0 to 4) and `columns` (0 to 2): what to split by, each `{key, field, bucket?}`. `bucket` is
  a calendar unit (`day`, `week`, `month`, `quarter`, `year`, `auto`) for a date, or
  `{"edges": [0, 1000, 5000]}` for a number.
- `values` (1 to 20), each one of:
  - `{key, fn, field?, filter?}`: `count` (no field), `countDistinct`, `sum`, `avg`, `min`, `max`,
    `median`, `percentile` (with `p`). `filter` narrows that value alone.
  - `{key, metric}`: a metric over the same collection.
  - `{key, calc}`: worked out from the other values after they are totalled:
    `{"expression": "won / decided"}`, or `{"fn": …, "value": …}` with `shareOf` (`of`: `row`,
    `column`, `total`), `runningTotal`, `rank`, `movingAverage` (`window`), `change` and
    `changeRatio` (both need `compare`).
- `filter`: `{"all": […]}` or `{"any": […]}` of `{field, op, value}`. `op` is a list operator
  (kn://docs/api) or `within`, a date range: `{"preset": "this-quarter"}` or `{"from", "to"}` with
  `to` exclusive.
- `compare`: `previous` or `previous-year`. It needs one `within` condition in the filter's `all`.
- `sort` (`[{by, dir}]`, `by` the key of a row or a value) and `limit` (`{rows, other}`; `other` adds a
  row for the rest).
- `totals`: any of `rows`, `columns`, `subtotals`.

**Fields of a related record** are paths through references: `account.region`, `account.ownedBy.name`.
**Money** is measured by its amount, `amount.amount`, and never adds two currencies: filter by
`amount.currency` or split by it.

A `records` dataset (`"kind": "records"`) lists rows: `fields` (each `{key, field}`), `filter`, `sort`,
`limit`. A `blend` dataset puts others side by side after each is totalled: `of` (their keys), `on` (the
row keys that match) and `values` (`{key, from: {dataset, value}}` or a `calc`).

`parameters` name what a reader may choose (`{key, type, label, required?, default?}`); a condition uses
one with `"value": {"param": "<key>"}`. Pass their values in `parameters` beside the `definition`.

**Keep an answer short.** Use `limit` on a dataset that can have many rows, and pass `datasets` (their
keys) beside the `definition` to run only the ones you need.

## Examples

**1.** How many deals there are:

```json
{"schemaVersion": 1, "datasets": [
  {"key": "deals", "collection": "deals", "values": [{"key": "n", "fn": "count"}]}]}
```

**2.** Won value per region and month this year, beside last year, with the change:

```json
{"schemaVersion": 1, "datasets": [{
  "key": "won", "collection": "deals",
  "filter": {"all": [
    {"field": "stage", "op": "eq", "value": "won"},
    {"field": "amount.currency", "op": "eq", "value": "EUR"},
    {"field": "closedOn", "op": "within", "value": {"preset": "this-year"}}]},
  "rows": [{"key": "region", "field": "account.region"}],
  "columns": [{"key": "month", "field": "closedOn", "bucket": "month"}],
  "values": [
    {"key": "value", "fn": "sum", "field": "amount.amount"},
    {"key": "growth", "calc": {"fn": "changeRatio", "value": "value"}}],
  "compare": "previous-year", "totals": ["rows", "columns"]}]}
```

**3.** The ten accounts with the most deals, their win rate, and one row for all the others:

```json
{"schemaVersion": 1, "datasets": [{
  "key": "top", "collection": "deals",
  "rows": [{"key": "account", "field": "account"}],
  "values": [
    {"key": "deals", "fn": "count"},
    {"key": "won", "fn": "count", "filter": {"all": [{"field": "stage", "op": "eq", "value": "won"}]}},
    {"key": "rate", "calc": {"expression": "won / deals"}, "format": {"kind": "percent"}}],
  "sort": [{"by": "deals", "dir": "desc"}], "limit": {"rows": 10, "other": true}}]}
```

**4.** How scores are spread, in bands, with each band's share and the middle score:

```json
{"schemaVersion": 1, "datasets": [{
  "key": "scores", "collection": "deals",
  "rows": [{"key": "band", "field": "score", "bucket": {"edges": [0, 25, 50, 75]}}],
  "values": [
    {"key": "deals", "fn": "count"},
    {"key": "middle", "fn": "median", "field": "score"},
    {"key": "share", "calc": {"fn": "shareOf", "value": "deals", "of": "column"}, "format": {"kind": "percent"}}],
  "totals": ["rows"]}]}
```

**5.** The largest deals closed in a period the reader chooses:

```json
{"schemaVersion": 1,
 "parameters": [{"key": "period", "type": "dateRange", "label": "Period", "default": {"preset": "this-quarter"}}],
 "datasets": [{
  "key": "largest", "kind": "records", "collection": "deals",
  "filter": {"all": [{"field": "closedOn", "op": "within", "value": {"param": "period"}}]},
  "fields": [
    {"key": "name", "field": "name"}, {"key": "account", "field": "account"},
    {"key": "region", "field": "account.region"}, {"key": "amount", "field": "amount"}],
  "sort": [{"by": "amount", "dir": "desc"}], "limit": {"rows": 20}}]}
```

**6.** Budget and won value side by side per region, from two collections:

```json
{"schemaVersion": 1, "datasets": [
  {"key": "plan", "collection": "budgets",
   "filter": {"all": [{"field": "planned.currency", "op": "eq", "value": "EUR"}]},
   "rows": [{"key": "region", "field": "region"}],
   "values": [{"key": "planned", "fn": "sum", "field": "planned.amount"}]},
  {"key": "real", "collection": "deals",
   "filter": {"all": [
     {"field": "stage", "op": "eq", "value": "won"},
     {"field": "amount.currency", "op": "eq", "value": "EUR"}]},
   "rows": [{"key": "where", "field": "account.region"}],
   "values": [{"key": "booked", "fn": "sum", "field": "amount.amount"}]},
  {"key": "both", "kind": "blend", "of": ["plan", "real"], "on": [["region", "where"]],
   "values": [
     {"key": "planned", "from": {"dataset": "plan", "value": "planned"}},
     {"key": "booked", "from": {"dataset": "real", "value": "booked"}},
     {"key": "gap", "calc": {"expression": "booked - planned"}}]}]}
```

## Fix one

A definition with an error is `422 REPORT_INVALID`, one error per problem: `source.pointer` into the
definition, a `detail`, the code in `meta.problem` and, where there is one, what to do in `meta.hint`.
Correct what the pointer names and run it again. The codes:

- The document: `REPORT_MEMBER_UNKNOWN`, `REPORT_MEMBER_REQUIRED`, `REPORT_MEMBER_INVALID`,
  `REPORT_DEFINITION_TOO_LARGE`, `REPORT_LIMIT_EXCEEDED`, `REPORT_KEY_DUPLICATE`, `REPORT_KEY_UNKNOWN`.
- What it reads: `REPORT_COLLECTION_NOT_SUPPORTED` (start from one of the tenant's own collections),
  `REPORT_PATH_INVALID`, `REPORT_PATH_TOO_LONG`, `REPORT_PATH_TO_MANY` (start from the other
  collection), `REPORT_FIELD_COMPUTED`, `REPORT_FIELD_PROTECTED`, `REPORT_FIELD_NOT_GROUPABLE`,
  `REPORT_FIELD_NOT_LISTABLE`, `REPORT_BUCKET_INVALID`.
- Values: `REPORT_FUNCTION_TYPE`, `REPORT_CURRENCY_OPEN` (split by the currency, or filter to one),
  `REPORT_METRIC_COLLECTION`, `REPORT_CALC_INVALID`, `REPORT_CALC_CYCLE`, `REPORT_CALC_COMPARE`.
- Conditions: `REPORT_OPERATOR_INVALID`, `REPORT_OPERATOR_PATH`, `REPORT_VALUE_INVALID`,
  `REPORT_PARAMETER_TYPE`, `REPORT_COMPARE_RANGE` (one `within`, directly in `all`).
- Shape: `REPORT_LIMIT_ROWS`, `REPORT_TOTALS_INVALID`, `REPORT_BLEND_MEMBER`, `REPORT_BLEND_KEYS`.
- The `layout`: `REPORT_BLOCK_NOT_ALLOWED`, `REPORT_BLOCK_PLACEMENT`, `REPORT_BLOCK_BINDING`,
  `REPORT_BLOCK_DATA`, `REPORT_BLOCK_INVALID`. Leaving `layout` out fixes them all.

A warning or a notice does not stop a run; read it in the answer's `problems`:

- `REPORT_FIELD_UNAVAILABLE`, `REPORT_COLLECTION_UNAVAILABLE`, `REPORT_METRIC_UNAVAILABLE`: the name is
  wrong, or the person may not read it (the two look the same on purpose). It is missing from the answer.
- `METRIC_TIME_FIELD_DIFFERS`, `METRIC_DIMENSION_NOT_DECLARED`: the metric is used in a way its owner
  did not declare, so say so with the number.
- `REPORT_LIMIT_BY_CALC`: the limit follows a calculation, so every group is read first.
- `REPORT_PAGE_BREAK_UNUSED`: a page of the PDF was to start at a block the `layout` no longer has.

## Read the answer

Each dataset has `rowKeys`, `columnKeys`, `values`, `rows`, `columns` and
`cells[row][column][value]`: `{value, previous?}`, or `null` for no value. Decimals are text and money
is `{amount, currency}`. A row's `kind` is `group`, `subtotal`, `other` or `total`. Read totals from
their row; never add cells yourself (an average or a distinct count does not add up).

`status` is `ok`, or why there is no table: `noAccess` and `refused` (the person may not read what
decides it), `tooLarge` (narrow the range, use a larger bucket or add a limit), `timedOut`.

## Say whose data it is

A report counts only the records the person can open, so two people can get different numbers from one
definition. When you answer with one, say whose data it is and what was hidden:

- the collection, the range and the filter you used, since you chose them;
- that it covers what this person can see;
- what was left out, when the answer says so: `hidden` counts the rows, columns and values the person
  may not read; the group with `"state": "noAccess"` holds records whose related record they cannot
  open; `RELATED_RECORDS_NOT_ALL_READABLE` in `notes` means that a filter on a related record could not
  match those. Never guess at what is behind them.

## Run a saved report

`run_report` runs one the person can open and answers its tables. `parameters` takes the report's own
choices by key; the report's `page` (`get_record` on `reports`) says which there are, with their
labels and defaults. `datasets` runs only the ones you need.

## Show it

`show_report` draws a report in the person's client, which runs it as them: pass `report`, a saved
one's id, or `definition`, and `parameters` with their choices. It answers no figures: to say one, call
`run_report` or `preview_report`. A draft is shown as not saved; a saved report's answer has its
address. Prefer it to a long table in text.

## Say what moved a number

`explain_report_change` says what one figure's change is made of: for each field in `by`, the groups
that changed most. The dataset needs a `compare`, or pass one. Name the `report` or the `definition`,
the `dataset` and the `value`, with `row` and `column` copied from the answer you have; leave `by` out
to get the fields that fit best. It shows where a change is, never why it happened.

## See the records behind a number

`drill_report` lists them: name the `report`, or give the `definition` you ran, with the same
`parameters`. Copy `row` (its `kind` and `keys`) and `column` from the answer you have, and name the
`value`. It never lists more than the figure counted.

## Save one

Run it with `preview_report` first, then `create_record` on `reports` with `displayName`, `description`
(what it answers, in one sentence) and `definition`. It is the person's own and private. Leave `layout`
out unless they ask for a certain arrangement: the page then shows a chart or a table for each dataset.
`update_record` changes one: send the whole `definition`. When it answers
`REPORT_USES_HIDDEN_FIELDS`, the report holds something the person may not see, so only its title and
text can be changed: offer to save a copy of what they can see. You cannot delete a report, nor change
one that belongs to the workspace: the person does that in Kelta.

## Share one

`list_report_grantees` finds the person, profile or org node by name, and `draft_share_report` drafts the
share; the person approves it in Kelta. Until then it is a draft: never say that a report is shared,
published or scheduled when you only drafted that. You cannot publish one. Sharing gives away the
report, never data: everyone sees it built from the records they can open, so say that their numbers can
differ.

## Send one on a schedule

`draft_create_report_schedule` drafts a schedule for a saved report: `report`, `cron` (5 fields) and
`timeZone`, which you ask for when you do not know it. Without `recipients` it goes to the person alone.
Others, by the ids `list_report_grantees` gives, each get their own figures; someone who cannot open the
report has to be given it first. `condition` sends it only when a figure crosses a line: `{"dataset":
"sales", "value": "revenue", "is": "below", "amount": "10000"}`. Leave `data: copy` alone unless the
person asks in so many words to send their own figures to others, and then say who would see them.
Nothing is sent before the person approves it. You cannot send a test, send one now, or change, pause or
delete a schedule: the person does that in Kelta, under Reports, Scheduled.
