# A module's UI is views

A Kelta Next module ships no UI code. Its screens are catalog views: data in its package that
every renderer (the web shell today, native apps later) draws with the platform's own components.
The design is kn-dev spec `specs/p4/16-retire-module-code-ui.md`; where this guide and the spec
disagree, the spec wins.

## What the package ships

Four record files under `package/records/`, each written like a tenant's own rows (kn-dev spec
p2/29 for views, p2/33 for routes, p2/34 for slots, p2/41 for copy):

| File | What it holds |
|---|---|
| `ui-views.json` | The views: a tree of catalog components (`kn.*`), their props, state, sources and actions |
| `ui-routes.json` | The pages that open them: a `view` target naming the view, a path, permissions |
| `ui-slot-assignments.json` | Views or components placed into a record page's slots (a tab, a rail, a section) |
| `ui-messages.json` | The copy every `$message` prop names, in the module's own key space |

A name a module ships starts with its module id (`<moduleId>.…`), and a view names only catalog
keys: a `records/components.json` file is refused at plan time (`PACKAGE_TYPE_NOT_ALLOWED`).

## Reading the module's own data

A view reads the module's server through the **module-route source** (`kind: "module-route"`,
kn-protocol `view.v1`): one `GET` of an `auth: required` route the module declares in
`module-routes.json`, as the signed-in user, on the same origin. `params` fill the path's `*`
segments, `query` becomes query parameters, and `pageSize` becomes `page[size]`; the answer must be
a JSON:API document, and `links.next` pages it. A query name is a name or one bracketed member
(`filter[from]`), never `page` or `page[…]`, which are the runtime's. A query value bound to an
empty input (`null` or `''`) leaves its parameter out, so an unset filter reads everything; a
param never does, and a binding still loading holds the read. The read's `error` (`{status, code}`) stays
readable, so a part can hide on a `403`. A module route button (`kn.module-route-button`) or an
`invoke` with the `module` adapter calls a route or a direct action from a control.

## The components to place

Generic catalog components cover what module screens did before. Each is described in
`@kn/blocks`' descriptors (`packages/blocks/src/descriptors/`) and in the setup area's catalog.

| Component | For |
|---|---|
| `kn.data-table` | A list from any source: columns by path and format, Load more on `links.next`, row actions (a route link, a module route, or `save: true` on a `GET` route to save its file, named by `Content-Disposition`) |
| `kn.property-list` | One record's fields as label and value |
| `kn.interval-tree` | Nested spans on a time axis (a trace) |
| `kn.upload-button` | A file sent to a presigned link the module's route hands out, then a completion call |
| `kn.html-document` | Untrusted HTML (a mail body) in a sandboxed frame with no script and remote images parked |
| `kn.chart`, `kn.stat`, `kn.date-range-input` | Series and KPI tiles from any source, and a range shared by a page's parts |
| `kn.module-route-button` | A button that calls a module route |
| `kn.empty-state` | A message where a part has nothing to show |

A need none of them meets is a proposal for a new generic component, never module code
(spec p4/16 §G).

## A prop that names a field

A prop that holds a field name says so with `x-kn-field`, and every editor then offers the field
picker instead of a text box (spec p8/40):

```json
"title": { "type": "string", "x-kn-field": { "of": "record", "hops": 0 } }
```

`of` says whose fields: `"record"` (the enclosing record block's collection), `{"prop": "collection"}`
(the collection, or the source, that prop names) or `{"target": "field"}` (what that reference points
at). `hops` is how many to-one relationships a path may follow; give it only where the component reads
paths, since the server checks each path at save.

## Packing

`kn-module-pack <source> <out>` (`@kn/mfe-vite`'s `packModule`) writes `kn-package.json` and
`kn-module.json` from `kn-module.src.json` and `package/`. A source with a `ui/` directory or a
manifest `ui` member is refused with core's words: "A module's UI is catalog views: ship ui-views,
ui-routes, ui-slot-assignments and ui-messages in its package, with no UI code." Core refuses the
same manifest at every door (fetch, registration, the distribution seed).
