# Views and record pages

Config types: `ui-views`, `ui-slot-assignments`, `ui-routes`. Read each one's schema with
`describe_config_type` (or `kn://config-types/{type}`) before you write it; this guide says what
they are for, not their every member.

## `ui-views`

A view is a page of the app built from components: a record page, a list page, a home page, a
setup screen. Its natural key is its `name` (dotted, such as `acme.order-page`). Its
`definition` is the page:

- `schemaVersion`, then `state` (named values the page keeps), `sources` (the data it reads, such
  as a record or a list of a collection), `actions` (what its buttons and events do);
- `nodes`: the component tree. Each node has `kind: "component"`, an `id` unique in the view,
  `type` (a component of the catalog, such as `kn.page-header`), `componentVersion`, `props`,
  `slots` (child nodes by slot name) and `events` (action names by event).

To show a definition to the person now, without saving it, call `show_view`
(`kn://docs/view-app`).

**Offering a view to agents.** `offeredToAgents: true` lets agents show the view by name
(`show_view {view}`) to anyone who may open it in the app. Only a view of `area` `app` or `portal`
with `formFactor` `standard` may be offered (`422 VIEW_NOT_OFFERABLE` at
`/data/attributes/offeredToAgents`). A collection's record page (its `detail.page` assignment, or
the default page) needs no flag: `show_record` shows it as the app does.

`published: false` keeps a view a draft that only setup sees. A view's checks (the components
exist at that version, props match their schemas, sources name collections and fields the author
may read) run on the plan's apply as the person, so a plan step can be `unwritable` with
`reason: "delegated"` when a check cannot be decided for an agent.

## Record forms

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

## `ui-slot-assignments`

Which view fills a named slot of the app, such as a collection's record page. Replacing what a
slot shows is writing its assignment, not editing the old view. `describe_config_type` names the
members that pick the slot and the view.

## `ui-routes`

The app's routes: the paths of the app and what each renders. A menu item points at a route by
its key (kn://docs/menus).

## Plan and apply

Write a view and its assignment in one `plan_config`, so the plan shows both, then apply the
digest (kn://docs/configuration). Get a view with `get_config_item`, change its `content`, and
plan that content back.
