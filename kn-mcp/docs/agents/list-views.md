# List views

Config types: `list-views`. Read its schema with `describe_config_type` (or
`kn://config-types/list-views`) before you write one.

A list view is a saved way to list a collection's records: which columns, which filters, which
sort, and how the records are shown. It belongs to one user collection (`collectionId`, the
collection's name) and its natural key is `<collection>:<name>`.

- `columns`: field names of the collection, in order.
- `filters`: `[{field, operator, value}]`, the record API's operators (kn://docs/api).
- `sort`: `[{field, direction}]`; `groupBy`: one field.
- the display mode and its fields (a board's lane field is a picklist, a calendar's date field is
  a date or a date-time, a gallery's image field is a URL).
- `pageSize`, and whether it is the collection's default (one default per collection).

Every field a list view names must exist on its collection, and a field a shared list view uses
cannot be deleted while the view names it (`409 IN_USE`): plan the view's change with the field's
removal. A list view of a collection the person cannot read is not listed.

Write list views with `plan_config` and apply the digest (kn://docs/configuration).
