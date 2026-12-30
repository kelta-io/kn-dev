# Showing views

`show_view` shows the person a Kelta view in their client: a `view.v1` definition (the same
language as a `ui-views` row's `definition`) drawn with Kelta's blocks. `definition` is listed in a
short form: `describe_tool` with `{"tool": "show_view", "argument": "/definition"}` answers its
schema, and `describe_view_components` each block's props. The
view loads its own data in the client, as the person, so its rows never pass through you. In a
client that cannot draw views, the person sees the tool's text instead.

## Showing a saved view or a record

Your admins build the pages your person already uses. Show those first; write a definition only
when none answers the question.

- **One record:** `show_record` with `{collection, id}` draws that record's page as their Kelta
  app draws it (its fields, tabs, related lists and history). When the person names a record by
  text, find its id first with `search` or `list_records`. It reads no record itself: a record
  that does not exist or that they cannot read shows the page's own not-found or denied state.
- **An offered view:** `show_view` with `{view, params}` shows a saved view an admin offered to
  agents. `show_view`'s description lists the offered names, each with its label and purpose;
  when it says more exist, ask the person for the name. `params` are the `$route` values the view
  binds: pass each one and nothing else (`INVALID_ARGUMENT` names them). A name that is not
  offered to the person is `VIEW_NOT_FOUND`; a saved view that uses something the view app cannot
  draw is `VIEW_NOT_SHOWABLE`, with one error per problem: tell the person an admin can change it.

These pages are the same every time, and their links (a record field, a related-list row, "Open
in Kelta") open the workspace in the person's browser. Their buttons that would change data draw,
but only say to open Kelta: a view never writes.

## When to show a view

Show a view instead of answering in text when the answer is:

- a series over time (a chart);
- a breakdown by a field (a chart, or a table of groups);
- a list longer than about ten rows (a table);
- a KPI, with a delta against an earlier period (stat tiles).

Answer short facts in text.

## What a written view can do

Views only read. A definition is refused (`VIEW_INVALID`, one error per problem at its pointer
under `/definition`) when it has:

- an action of kind `navigate`, `submitForm` or `invoke`, or a `kn.data-table` or `kn.record-list` with `rowActions`
  (`VIEW_ACTION_INVALID`);
- a `module-route` source;
- a source or field you cannot read (`VIEW_SOURCE_UNRESOLVED`): only your own non-system
  collections, as `list_collections` names them;
- a block the view app does not draw (`VIEW_COMPONENT_UNKNOWN`).

A definition is also refused when it would draw nothing (kn-dev spec p8/11):

- a `$source` path that misses the result's shape (`VIEW_SOURCE_PATH_INVALID` at the segment).
  A path starts at the source's whole result, a JSON:API document: `["data", "attributes",
  "<field>"]` for a `record`, `aggregate` or `metric` source, `["data", 0, "attributes",
  "<field>"]` for a `query` source (`meta` and `error` work too). A field the collection does not
  have is `VIEW_SOURCE_UNRESOLVED`. A `kn.data-table` column's `path` starts at its row instead;
- `kn.record-field`, `kn.record-header` or `kn.related-list` outside a `kn.record-detail`
  (`VIEW_COMPONENT_PLACEMENT`): they show the record of the `kn.record-detail` around them;
- an `aggregate` source with `timeBucket` and no bounded range (`VIEW_SOURCE_INVALID` at its
  `filter`): give the first `groupBy` field a lower bound (`gte` or `gt`) and an upper bound (`lt`
  or `lte`) in `filter`, literal or bound to a `kn.date-range-input`'s states.

The view app draws `show_view`'s listed blocks (its description names them). It does not draw
blocks that upload, scan, locate, show remote images or maps, write or navigate:
`kn.upload-button`, `kn.signature-input`, `kn.scan-input`, `kn.map`, `kn.image`,
`kn.module-route-button`, `kn.record-form`, `kn.action-button`, `kn.favorite-toggle`,
`kn.menu-tree`, `kn.record-detail`, `kn.stage-path`, `kn.record-list`, `kn.tree` and
`kn.html-document`.

A definition is at most the install's `max-view-bytes` (64 KiB by default). The view refreshes
only when the person asks it to; ask again for fresh numbers.

## Examples

Replace `orders` and its fields with a collection and fields of `describe_collection`.

A chart of a sum by month over one year, an `aggregate` source with `timeBucket` and its range:

```json
{
  "schemaVersion": 1,
  "state": {},
  "sources": {
    "byMonth": {"kind": "aggregate", "collection": "orders", "groupBy": ["closedAt"], "timeBucket": "month", "sumOf": ["amount"], "filter": {"closedAt": {"gte": "2026-01-01T00:00:00Z", "lt": "2027-01-01T00:00:00Z"}}}
  },
  "actions": {},
  "nodes": [
    {"kind": "component", "id": "chart", "type": "kn.chart", "componentVersion": "1.1.0", "props": {
      "title": "Revenue by month", "source": "byMonth", "kind": "line", "xType": "time",
      "rows": ["data", "attributes", "groups"], "x": ["key", "closedAt"],
      "measures": [{"value": ["sum", "amount"], "label": "Revenue"}]
    }, "slots": {}, "events": {}}
  ]
}
```

A table of records, a `query` source:

```json
{
  "schemaVersion": 1,
  "state": {},
  "sources": {
    "open": {"kind": "query", "collection": "orders", "select": ["name", "amount", "status"], "filter": {"status": {"eq": "open"}}, "sort": ["-amount"], "pageSize": 50}
  },
  "actions": {},
  "nodes": [
    {"kind": "component", "id": "table", "type": "kn.data-table", "componentVersion": "1.2.0", "props": {
      "source": "open",
      "columns": [
        {"label": "Name", "path": ["attributes", "name"]},
        {"label": "Amount", "path": ["attributes", "amount"], "format": "number"}
      ]
    }, "slots": {}, "events": {}}
  ]
}
```

Stat tiles over a date range the person picks, with `kn.date-range-input`:

```json
{
  "schemaVersion": 1,
  "state": {
    "from": {"schema": {"type": ["string", "null"], "maxLength": 40}, "default": null},
    "to": {"schema": {"type": ["string", "null"], "maxLength": 40}, "default": null}
  },
  "sources": {
    "total": {"kind": "aggregate", "collection": "orders", "sumOf": ["amount"], "filter": {"closedAt": {"gte": {"$state": "from"}, "lt": {"$state": "to"}}}}
  },
  "actions": {},
  "nodes": [
    {"kind": "component", "id": "range", "type": "kn.date-range-input", "componentVersion": "1.1.0", "props": {"fromState": "from", "toState": "to", "presets": ["7d", "30d"], "defaultPreset": "30d"}, "slots": {}, "events": {}},
    {"kind": "component", "id": "revenue", "type": "kn.stat", "componentVersion": "1.2.0", "props": {
      "label": "Revenue", "value": {"$source": "total", "path": ["data", "attributes", "groups", 0, "sum", "amount"]}
    }, "slots": {}, "events": {}}
  ]
}
```

## Keeping a view as a page

A shown view is not saved. A page of the app is setup, so it is saved on the server "Kelta MCP:
workspace setup" (the address that ends in `/admin`). There, to keep one, call `plan_config` with a
`ui-views` item whose `definition` is the one you showed (see `kn://docs/views`), show the
person the plan, then `apply_config`. The plan checks views and fields: a problem refuses it at
its pointer, before anything is written. `describe_view_components` answers each block's props,
slots and events; to preview a record page you write, pass it to `show_record` as `definition`.
