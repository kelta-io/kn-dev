# Reports

A report is one or more tables worked out from the tenant's records: counted, measured, split by
fields of the record or of a record it refers to, compared with the period before, ranked, totalled
and put side by side. `preview_report` runs a definition and answers its tables. It saves nothing.
`check_report` says what is wrong with a definition without reading a record.

## Pick the smallest tool

1. A named number ("open tickets", "revenue this quarter"): look for a metric first
   (kn://docs/metrics). It is the tenant's own definition of that number.
2. One count or sum over one collection: `aggregate_records` (kn://docs/operations).
3. More than that (fields of a related record, a comparison beside the value, shares, a running
   total, a top ten with the rest, two collections side by side): a report.

A report can use a metric as a value (`{"key": "bookings", "metric": "bookings"}`), so the number
stays the tenant's own.

## Write one

Read the collection first (`describe_collection`): use its field names, never labels. The smallest
report counts everything:

```json
{"schemaVersion": 1, "datasets": [
  {"key": "deals", "collection": "deals", "values": [{"key": "n", "fn": "count"}]}]}
```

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

**Fields of a related record** are paths through references: `account.region`, `account.owner.name`.
**Money** is measured by its amount, `amount.amount`, and never adds two currencies: filter by
`amount.currency` or split by it.

A `records` dataset (`"kind": "records"`) lists rows: `fields` (each `{key, field}`), `filter`, `sort`,
`limit`. A `blend` dataset puts others side by side after each is totalled: `of` (their keys), `on` (the
row keys that match) and `values` (`{key, from: {dataset, value}}` or a `calc`).

`parameters` name what a reader may choose (`{key, type, label, required?, default?}`); a condition uses
one with `"value": {"param": "<key>"}`. Pass their values in `parameters` beside the `definition`.

## Examples

Won value per region and month this year, beside last year, with the change:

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

The ten accounts with the most deals, their win rate, and one row for all the others:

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

## Fix one

A definition with an error is `422 REPORT_INVALID`; each error has a `source.pointer` into the
definition, a `detail` and a `meta.hint`. Correct what the pointer names and run it again. A warning
does not stop a run: read it, because `REPORT_FIELD_UNAVAILABLE` means that a name is wrong or that the
person may not read it (the two look the same on purpose), and that value is missing from the answer.

## Read the answer

Each dataset has `rowKeys`, `columnKeys`, `values`, `rows`, `columns` and
`cells[row][column][value]`: `{value, previous?}`, or `null` for no value. Decimals are text and money
is `{amount, currency}`. A row's `kind` is `group`, `subtotal`, `other` or `total`. Read totals from
their row; never add cells yourself (an average or a distinct count does not add up).

`status` is `ok`, or why there is no table: `noAccess` and `refused` (the person may not read what
decides it), `tooLarge` (narrow the range, use a larger bucket or add a limit), `timedOut`.

## Say whose data it is

A report counts only the records the person can open, so two people can get different numbers from one
definition. When you answer with one, say:

- the collection, the range and the filter you used, since you chose them;
- that it covers what this person can see;
- what was left out, when the answer says so: `hidden` counts the rows, columns and values the person
  may not read; the group with `"state": "noAccess"` holds records whose related record they cannot
  open; `RELATED_RECORDS_NOT_ALL_READABLE` in `notes` means that a filter on a related record could not
  match those. Never guess at what is behind them.
