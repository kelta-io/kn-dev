# Metrics

A metric is the tenant's own definition of a number, saved once by an admin: "Open tickets is the
count of `tickets` whose `status` is not `closed`, over `createdAt`, broken down by `team` or
`priority`." Two answers that use the same metric give the same number, so prefer a metric to
building the number yourself.

## Prefer a metric to `aggregate_records`

When a person asks for a number ("how many open tickets", "revenue this quarter", "win rate by
region"), look for a metric first. Only when none matches, build the number with
`aggregate_records` (kn://docs/operations), and say that you chose the collection, the filter and
the measure yourself.

## Find one

`list_metric_definitions` lists the metrics you may query, sorted by `displayName`. Pass
`filter: {q: "<words>"}`: it matches each metric's `name`, `displayName`, `synonyms` and
`description`, ignoring case, so search with the person's own words ("backlog", "open cases").
Read the `description` to check that the metric means what the person asked. A metric is listed
only when you may read its collection and every field it uses; one you may not read is not listed,
and asking for it answers `404 METRIC_NOT_FOUND`, the same answer as an unknown name.

Each metric names its `collection`, its `measure` (`count`; `sum`, `avg`, `min` or `max` of a
field; or a `ratio` of two of them), its `timeField` (the date it is measured over, or `null`),
the `dimensions` you may break it down and filter by, its `format`, its `goodDirection` and its
`defaultRange`. Its filters are the admin's and are never shown.

## Read it

`get_metric_results` answers one metric (`name`):

- **Range:** `rangePreset` (`today`, `7d`, `30d`, `this-month`, `last-quarter`, …) or
  `rangeFrom` and `rangeTo` together (`rangeTo` is exclusive; RFC 3339 instants, or
  `YYYY-MM-DD` for a date field). Neither is the metric's `defaultRange`. `timeZone` is the
  person's IANA zone when you know it, else `UTC`.
- **Over time:** `timeBucket` (`day`, `week`, `month`, …, or `auto`) gives one group per bucket.
- **Breakdown:** `groupBy` names declared dimensions, comma-separated. `filter` narrows by
  declared dimensions only (`{team: {eq: "<id>"}}`); it never widens the metric's own filter.
- **Comparison:** `compareTo` `previous` (the previous range of the same length, or the previous
  calendar unit) or `previous-year`.

A metric with no `timeField` takes no range, bucket or comparison: it measures every row under its
filter now.

The answer has `total` and `groups`. Values are decimal strings or `null` (no value, or a ratio
whose denominator is 0). With `compareTo`, each has `previous`, `delta` and `deltaRatio` (the
change over the previous value's size, `null` when the previous value is 0). Each group's `label`
is the people's text of its key (a team's name, not its id); a time bucket's key is its start.
Print values with the metric's `format`: `percent` is a fraction (`0.25` is 25 %).

## Say what you measured

When you answer with a metric, quote its `displayName` and the answer's `range` (and the
`previousRange` you compared with), so the person knows exactly which number this is: "Open
tickets, 1 to 30 November (UTC): 42, up 7 from October."

## Why did it change?

`list_metric_drivers` takes the same range, `timeZone`, `filter` and `compareTo` (default
`previous`) and answers, for each dimension, the values that moved the metric most, ranked by the
size of their `delta`, each with its `share` of the total change. Use it when the person asks
"why". Only a `count` or `sum` metric has drivers; others answer `400 INVALID_QUERY`.

## Show it

Where this server can show a view (`show_view`), show a metric as a `kn.stat` tile (bound to
`total.value` and `total.previous`, with the metric's `format` and `goodDirection`) or a
`kn.chart` over its `groups`, both over a source `{kind: "metric", metric: "<name>", …}` with the
same parameters as `get_metric_results`. The tile and your answer then show the same number.

Admins write metrics as the config type `metrics` (kn://docs/configuration).
