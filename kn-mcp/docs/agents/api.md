# The record API

Every tool of this server is one request of the tenant's record API, made as you: what you may
read and change is exactly what you may in the app. A collection you cannot read is in no tool's
`collection` list, and a field you cannot read is absent everywhere.

## Listing records (`list_records`)

`list_records` answers one page of a collection as a JSON:API document: `data` (the records),
`meta.page` (`number`, `size`, `total`, `totalPages`) and `links` (`first`, `last`, `prev`,
`next`). Ask for the next page with `page.number`.

### Filters

`filter` is an object keyed by field name. Every condition must hold (they are ANDed).

- `{"status": "OPEN"}` is equality, the same as `{"status": {"eq": "OPEN"}}`.
- `{"amount": {"gte": 100}}` uses an operator.
- `{"status": {"in": ["OPEN", "HELD"]}}` matches any of the values (at most 200).

| Operator | Means | Field types |
|---|---|---|
| `eq`, `neq` | equal, not equal (`neq` never matches an empty value) | all but vectors and bytes |
| `in` | any of the values | as `eq` |
| `isnull` | `true`: empty; `false`: has a value | all |
| `gt`, `gte`, `lt`, `lte` | greater, at least, less, at most | numbers, dates, date-times, text |
| `contains`, `starts`, `ends` | text containing, starting or ending with the value | text |
| `icontains`, `istarts`, `iends`, `ieq` | the same, ignoring case | text |

A filter on a field that does not exist, a field you cannot read or an operator the field's type
does not take is refused with status `400`; read the errors and correct the call.

### Sort, fields, include

- `sort`: field names, first one first; `-title` sorts descending. Without it, records come
  oldest first.
- `fields`: the fields to return; ask only for what you need, so results stay small.
- `include`: relationship paths whose records are added under `included`, such as `createdBy`
  or `account.owner`. At most 10 paths, each at most 3 segments deep.

### Pages and limits

`page.size` defaults to 20 and is at most 200; a larger size is lowered and `meta.page.clamped`
says so. A result larger than the server's limit is the error `RESULT_TOO_LARGE`: ask for
`fields`, a smaller `page.size` or fewer `include` paths.

## Errors

A refused call is a tool result with `isError: true` and `structuredContent`
`{"status": <HTTP status>, "errors": [...]}`. Each error has a `code`, a `detail`, and a
`source.pointer` (a body member) or `source.parameter` (a query parameter) naming what to fix.

| Status | Usually means |
|---|---|
| `400` | an argument or a filter is wrong: fix it and call again |
| `403` | you may not do this; do not retry |
| `404` | the record does not exist or you cannot see it |
| `409` | a conflict, such as a unique value already used |
| `422` | the record breaks a validation rule; the error names the field |
| `502`, `504` | the platform did not answer (`PLATFORM_UNAVAILABLE`, `PLATFORM_TIMEOUT`); retry later |
