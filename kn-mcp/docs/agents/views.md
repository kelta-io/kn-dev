# Writing views and record pages

Config types: `ui-views`, `ui-slot-assignments`, `ui-routes`. This guide says how a view is built
and how to check one before you save it. It copies no schema: `describe_config_type ui-views` (or
`kn://config-types/ui-views`) answers every member of a definition, and
`describe_view_components` (or `kn://components`, `kn://components/{key}`) answers every block's
props, slots and events. Read both before you write. `describe_tool` with
`{"tool": "show_view", "argument": "/definition"}` answers the same language as `show_view` and
`show_record` check it.

A view is a page of the app built from blocks: a record page, a list page, a home page. Its
natural key is its `name` (dotted, such as `acme.order-page`) and its page is its `definition`.

## 1. The shape of a definition

```json
{
  "schemaVersion": 1,
  "state": {},
  "sources": {},
  "actions": {},
  "nodes": [
    {"kind": "component", "id": "header", "type": "kn.page-header", "componentVersion": "1.1.0",
     "props": {"title": "Orders"}, "slots": {}, "events": {}}
  ]
}
```

- `state`: named values the page keeps, each with a JSON Schema and an initial value.
- `sources`: the data the page reads, by name.
- `actions`: what events do, by name.
- `nodes`: the block tree. Each node has `kind: "component"`, an `id` unique in the view, `type` (a
  block key), `componentVersion` (the block's version, from `describe_view_components`), `props`,
  `slots` (child nodes by slot name) and `events` (action names by event). A text node is
  `{"kind": "text", "id": …, "value": …}` (text or a binding).

## 2. Sources

Five kinds: `query` (a page of a collection's records), `record` (one record), `aggregate` (counts
and sums by group), `metric` (a metric's results) and `module-route` (a module's own route; an
agent's `show_view` cannot read one). A `$source` path starts at the source's whole answer, the
JSON:API document: `["data", 0, "attributes", "amount"]` for a query's first row,
`["data", "attributes", "amount"]` for a record, `["meta", "page", "total"]` for a count. Each
attribute a path reads must be in the source's `select`.

A record's reference is a relationship, not an attribute. A `record` or `query` source's path reads
the linked record's id with `["data", "relationships", "<field>", "data", "id"]` (a query's with the
index after `data`), and the `select` names the field. Nothing else of a relationship can be bound:
for the linked record's own fields, add a `record` source whose `id` is that binding.

A source's `filter` writes `in`, `containsAny` and `containsAll` with an array
(`{"stage": {"in": ["open", "won"]}}`, 1 to 500 strings, numbers or booleans; an `in` item holds
no comma); any other operator takes one value or a binding.

```json
{
  "schemaVersion": 1,
  "state": {},
  "sources": {
    "open": {"kind": "query", "collection": "orders", "select": ["name", "amount"],
             "filter": {"status": {"eq": "open"}}, "sort": ["-amount"], "pageSize": 20}
  },
  "actions": {},
  "nodes": [
    {"kind": "component", "id": "biggest", "type": "kn.page-header", "componentVersion": "1.1.0",
     "props": {"title": {"$source": "open", "path": ["data", 0, "attributes", "name"]}},
     "slots": {}, "events": {}}
  ]
}
```

## 3. Bindings

A prop marked bindable (`describe_view_components` lists its pointer in `bindable`), an action's
input, and `visible` take a binding in place of a literal. The five forms:

- `{"$state": "<name>"}`: a state entry.
- `{"$source": "<name>", "path": [...]}`: part of a source's answer (section 2).
- `{"$route": "<param>"}`: a route parameter, such as a record page's `id`.
- `{"$message": "<key>"}`: copy by key, for text props.
- `{"$formula": "<expression>", "inputs": {...}}`: a formula over named inputs, each a plain
  binding. Below, the header shows only for an order over 1000.

```json
{
  "schemaVersion": 1,
  "state": {},
  "sources": {
    "order": {"kind": "record", "collection": "orders", "id": {"$route": "id"}, "select": ["name", "amount"],
              "activation": "control"}
  },
  "actions": {},
  "nodes": [
    {"kind": "component", "id": "title", "type": "kn.page-header", "componentVersion": "1.1.0",
     "props": {"title": {"$source": "order", "path": ["data", "attributes", "name"]}},
     "visible": {"$formula": "amount > 1000",
       "inputs": {"amount": {"$source": "order", "path": ["data", "attributes", "amount"]}}},
     "slots": {}, "events": {}}
  ]
}
```

Inside a map-typed prop (such as `kn.record-form`'s `fieldControls`) a binding stands only where
the block's schema marks the member bindable.

A tree's levels (`ui-hierarchies`) and `kn.record-list`'s `fixedFilters` take the same relative
values as a list view's filters (kn://docs/list-views): `{"$user": "id"}`, `{"$today": "P0D"}`,
`{"$now": "-PT1H"}`, bound for each reader when the page loads. They are not bindings, and a
plain string such as `"$today"` is a literal.

## 4. Events and actions

A node's `events` maps an event (from the block's `events`) to action names, run in order. The
six kinds: `navigate` (`routeId`, `params`), `setState` (`name`, `value`), `openDialog`,
`closeDialog` and `submitForm` (`nodeId`), `toast` (`message`, `severity`), and `invoke`
(`adapter`, `operation`, `input`).

**A button that runs a flow.** A `kn.button` whose `click` runs an `invoke` with adapter `flow`
and operation `flow.launch`; `input` names the flow and, for a record page, the record. The shell
asks the person to confirm before the flow runs. Placing one needs `MANAGE_WORKFLOWS`.

```json
{
  "schemaVersion": 1,
  "state": {},
  "sources": {},
  "actions": {
    "runQuote": {"kind": "invoke", "adapter": "flow", "operation": "flow.launch",
                 "input": {"flow": "quote", "collection": "orders", "id": {"$route": "id"}}}
  },
  "nodes": [
    {"kind": "component", "id": "quote", "type": "kn.button", "componentVersion": "1.1.0",
     "props": {"variant": "primary"},
     "slots": {"children": [{"kind": "text", "id": "quoteLabel", "value": "Send quote"}]},
     "events": {"click": ["runQuote"]}}
  ]
}
```

### A drawer (`kn.drawer`)

A drawer is a panel over the page holding any blocks. Give it an `openState` and a list's `selectState` the same string entry: choosing a row opens the record, closing writes `null`.

```json
{
  "state": {"picked": {"schema": {"type": ["string", "null"], "maxLength": 64}, "default": null}},
  "nodes": [
    {"kind": "component", "id": "orders", "type": "kn.record-list", "componentVersion": "1.0.0",
     "props": {"collection": "orders", "views": true, "selectState": "picked"}, "slots": {}, "events": {}},
    {"kind": "component", "id": "side", "type": "kn.drawer", "componentVersion": "1.0.0",
     "props": {"title": "Order", "openState": "picked"},
     "slots": {"children": [
       {"kind": "component", "id": "detail", "type": "kn.record-detail", "componentVersion": "1.0.0",
        "props": {"collection": "orders", "id": {"$state": "picked"}}, "slots": {}, "events": {}}]},
     "events": {}}
  ]
}
```

Without `openState` an `openDialog` / `closeDialog` action naming the drawer opens and closes it; with it, those actions are refused (`VIEW_DRAWER_STATE_AND_ACTION`). A drawer inside a drawer is refused (`VIEW_DRAWER_NESTED`). In this View app a drawer opens and closes by state and actions only, with no address.

### A related record (`kn.related-record`)

Inside a `kn.record-detail`, `kn.related-record` shows the record a to-one reference field points at: a card with the target's display value and its chosen fields, or with `"variant": "chip"` a link that opens the same card on hover or focus.

```json
{"kind": "component", "id": "owner", "type": "kn.related-record", "componentVersion": "1.0.0",
 "props": {"field": "account", "fields": ["industry", "owner"], "variant": "card"}, "slots": {}, "events": {}}
```

`fields` (at most six names of the target) defaults to the target's `keyFields`; with neither, only the display value and the link show. The target is read as the caller: a target the caller cannot read, or that is gone, shows as unavailable, with no values. A field the caller may not read is left out. A card and a peek only read; in this View app they send only `GET`. Without a `kn.record-detail` ancestor the view is refused (`VIEW_COMPONENT_PLACEMENT`); an unknown `field` is `VIEW_FIELD_UNKNOWN` and one that is not a to-one reference is `VIEW_PROP_INVALID`.

### A record pager (`kn.record-pager`)

In a view with a `kn.split-view`, `kn.record-pager` steps the selection to the previous or next record of the list, in the list's own filter and sort, across its pages. Put it in the `detail` slot and give it the same state entry as the split view's `selectionState` and the list's `selectState`.

```json
{"kind": "component", "id": "pager", "type": "kn.record-pager", "componentVersion": "1.0.0",
 "props": {"selectionState": "chosen"}, "slots": {}, "events": {}}
```

Exactly one `kn.record-list` must write that entry, else the view is refused (`VIEW_PAGER_LIST`). `j` and `k` are next and previous while focus is in the split view. A board, calendar or hierarchy list has no single order, so both buttons are off there. In this View app the pager only reads.

## 5. Visibility

`visible` on a node is `true` or a binding; the subtree shows only when it is strictly `true`.
A source that `visible` reads must say `"activation": "control"` (it is read as the page opens,
before the node can show), as in section 3's example. It is presentation only, never security:
the person can still read what the sources read.

`visibleWhen` on a component node inside a `kn.record-detail` or `kn.record-form` is a BOOLEAN
formula over that record's fields, and nothing else: no state, route, source or user. The node
draws only when it is strictly `true` (and `visible` is too); it fails closed, so a record not
yet read, a field the person may not read and an evaluation error all hide it. It follows the
record as it changes, and in a form what the person types. The block must name its `collection`,
the formula may not read a protected field, and a form may not hide a required field (give the
field an `applicableWhen` instead). A collection's `relatedLists` entry takes the same member for
its tab on the default record page. The example in section 6 shows a section that appears only
while an order is open.

## 6. Record pages

A record page is a view whose blocks sit in `kn.record-detail`, which reads the record named by
its `collection` and `id` props (`{"$route": "id"}`). `kn.record-field`, `kn.record-header` and
`kn.related-list` need a `kn.record-detail` ancestor. A collection's record page is the view its
`ui-slot-assignments` row for slot `detail.page` names; without one the app shows the default
page.

```json
{
  "schemaVersion": 1,
  "state": {},
  "sources": {},
  "actions": {},
  "nodes": [
    {"kind": "component", "id": "detail", "type": "kn.record-detail", "componentVersion": "1.5.0",
     "props": {"collection": "orders", "id": {"$route": "id"}, "routes": {"list": "orders.list"}},
     "slots": {"body": [
       {"kind": "component", "id": "name", "type": "kn.record-field", "componentVersion": "1.1.0",
        "props": {"field": "name"}, "slots": {}, "events": {}},
       {"kind": "component", "id": "amount", "type": "kn.record-field", "componentVersion": "1.1.0",
        "props": {"field": "amount"}, "slots": {}, "events": {}},
       {"kind": "component", "id": "open", "type": "kn.record-section", "componentVersion": "1.0.0",
        "visibleWhen": "status == 'open'", "props": {"title": "Open order"},
        "slots": {"children": []}, "events": {}}
     ]},
     "events": {}}
  ]
}
```

### Record forms

`kn.record-form` creates or edits one record of `collection`. A derived field (kn://docs/collections)
fills in as the person types, and the form leaves it to the server. `fieldControls.<field>.value`
presets a field on a create and may be bound (`$route`, `$state`, `$source`, `$formula`). The
`saved` event runs its actions after a save in place of opening the saved record, and
`savedState` names a string state entry that holds the saved record's id when they run. A quote
page's "New line" form that returns to the quote:

```json
{"id": "newLine", "kind": "component", "type": "kn.record-form", "componentVersion": "1.4.0",
 "props": {"collection": "quote-lines", "routes": {"list": "core.app.records"},
           "fieldControls": {"quote": {"value": {"$route": "id"}}}},
 "slots": {}, "events": {"saved": ["backToQuote"]}}
```

with the action `"backToQuote": {"kind": "navigate", "routeId": "core.app.record", "params":
{"collection": "quotes", "id": {"$route": "id"}}}`. To open the new line instead, set
`"savedState": "newLine"` (declared in `state` as a string) and navigate with
`{"id": {"$state": "newLine"}}`.

A form can start from, and narrow a picker by, what a parent record links to. With the source
`"quote": {"kind": "record", "collection": "quotes", "id": {"$route": "id"}, "select": ["account",
"price_book"]}`, the form's `fieldControls`:

```json
{"account": {"value": {"$source": "quote", "path": ["data", "relationships", "account", "data", "id"]}},
 "price_book_entry": {"filter": {
   "price_book": {"$source": "quote", "path": ["data", "relationships", "price_book", "data", "id"]}}}}
```

When the parent leaves the reference empty, the field starts at its default and that filter entry is
left out.

## 7. The loop

1. `describe_view_components` for the index, then with `keys` for the blocks you use. An index
   marked `shortened` leaves out slots, events and props: `keys` has them.
2. Write the definition.
3. See it: `show_record {collection, id, definition}` draws a draft record page over a real record
   (its buttons do nothing until it is saved); `show_view {definition}` draws a read-only page.
   Both check it first and answer every problem at its pointer.
4. `plan_config` with the `ui-views` item (and its `ui-slot-assignments` `detail.page` row for a
   record page). The plan checks views and fields against the plan's end state, so a view over a
   collection the same plan creates passes, and a problem refuses the plan at its item's pointer
   with the code the apply would give. What reads records still runs only at apply: unique
   values, a required field on a collection that has rows, the table changes, quotas and the
   author limits (blocks of the setup area, a flow button without `MANAGE_WORKFLOWS`).
5. `apply_config` with the plan's digest.

To change a saved view, read it with `get_config_item`, change its `content`, and plan that
content back.

## 8. Offering a view to agents

`offeredToAgents: true` lets agents show the view by name (`show_view {view}`) to anyone who may
open it in the app. Only a view of `area` `app` or `portal` with `formFactor` `standard` may be
offered (`422 VIEW_NOT_OFFERABLE` at `/data/attributes/offeredToAgents`). A collection's record
page needs no flag: `show_record` shows it as the app does. `published: false` keeps a view a
draft that only setup sees.

## `ui-slot-assignments` and `ui-routes`

A slot assignment names which view fills a slot of the app, such as a collection's record page:
replacing a page is writing its assignment, not editing the old view. A route is a path of the
app and what it renders; a menu item points at a route by its key (kn://docs/menus).
