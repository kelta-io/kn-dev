# kn-ui-core — agent guide

Shared rules: the root [`CLAUDE.md`](../CLAUDE.md) of kn-dev. Read it first. This directory is the
shared UI core of spec [p2/46](../specs/p2/46-ui-core.md): one Rust crate that turns a view's
metadata and its data into a platform-neutral render tree, for every renderer (the web through
WASM, Apple through uniffi). Paths below are relative to `kn-ui-core/`; run cargo from the kn-dev
root.

**Security paths** (rule 10, `.github/security-paths.yaml`): `crates/kn-ui-core-ffi/`,
`crates/kn-ui-core-wasm/`, `crates/kn-ui-core/src/egress/` (R60) and
`crates/kn-ui-core/src/read_only.rs` (kn-dev spec p8/10 R23: the guard the MCP view app's no-write
rests on), and `core-views`' `pattern.rs` (kn-dev
spec p8/37 R17b: the bounds on the patterns a view's author writes, which kn-mcp's process compiles). The rest of the core decides
what a page shows from data the server already authorized; it is not one.

## Crates

| Crate | Owns |
|---|---|
| `crates/kn-ui-core` | The core, sans-I/O (R2). `UiCore::new(catalog, manifest, context)` (a served manifest is flattened), `handle(input, now) -> Output {patches, effects}`, `tree(session)`. `core` (sessions: open, the watch and its ack, the render read, admission, close, `401` sign-out; the settle loop), `controller` (the port of today's `ViewController`: bindings, state, sources, holds, actions, adapters), `project` (the render tree), `diff` (render-patch.v1's diff), `io` (effect ids, the pending table, the job queue), `egress` (**security path**: the only builder of `http` effects, `navigate`, `openExternal`; R44's URL policy: workspace-relative `/api/` or `/modules/` paths, the closed header set, `http`/`https`/`mailto`/`tel` external URLs, module redirect hosts, upload origins, manifest routes), `admission` (R3: `core_views::validate` over the served catalog, published; a node-local code draws one node as an error, every other error refuses the view; so kn-dev spec p8/11's rules apply here with no code: a bad `$source` path outside props and an unbounded `timeBucket` refuse the view), `normalize` (kn-dev spec p8/09 R18 and p2/43 R12: a `metric` source's answer is the `metric-results` document, an `aggregate` source's the `record-aggregates` document, and each group of a bucketed one gains `label.<timeField>` by the bucket's unit in the request's zone and the runtime's locale, a `DATE` bucket as its calendar date; an aggregate's picklist, boolean and null keys get theirs there too, and `controller/labels.rs` reads a reference key's display value, one list read per reference field per answer (p2/43 R12, kn-dev spec p8/36 R37; `query.rs`'s label paths are what `kn.chart` falls back to with no `xLabel`, R38); the controller sends one `GET …/metric-definitions/{metric}/results`, and a served catalog's `metric` answers "exists, any dimensions"), `check` (what the runtime reads of a definition: refs, source order, the node walk, per-node contract checks, the effective limits), `daterange` (the `date-range` presets and zone arithmetic on jiff), `values` (the JSON Schema subset state writes check; `Patterns`, the compiled patterns of one session, dropped with it: one compiles to at most 1 MiB (`core_views`' `MAX_PATTERN_BYTES`), a session holds at most 8 MiB, and a pattern over either matches nothing, kn-dev spec p8/37 R17b), `json` (JS-compatible value helpers), `models/` (each key's model, `render-models/<key>.v1`; `data_table::CellMemo` memoizes cell texts; spec p2/44's `layout.rs` (tabs, accordion, card, alert, progress; the dismissals of `ui.layout.dismissed`), `stage_path.rs` (stages from a picklist or a lookup, the move `PATCH`) and `timeline.rs` (day groups in the user's zone), each tested on kn-protocol `ui/conformance/<control>/`; `signature` the stroke model of kn-dev spec p2/45 R18 on kn-protocol `ui/conformance/signature/strokes.json`, and its sign chain: the `ink.render` effect, answered like a pick, then kn-files), `format` (R33's specs and the `Locale` trait; `FixtureLocale` for fixtures), `fields` (R46's client rules), `theme` (R50's look), `routes` (R36's route match), `rich_text` (R49's canonical documents and HTML import), `record_view` (kn-dev spec ops/ui-ledger R23: the default record page of a collection definition as a `view.v1` definition at the served catalog's versions, the port of `@kn/blocks`' old `record-view.ts`: the header with the stage field's badge and the definition's `keyFields` (the readable ones, six at most, in order; none means title and badge only; kn-dev spec p8/23 R9–R10), the stage path for a picklist marked `stage`, a tab per served `relatedLists` entry with its columns, sort and limit (none: no tab bar), no rail count cards, the activity (p8/25 R25: with a `composer`, composer and open timeline in the `footer` slot; else collapsed in the side column) and the record info; body `fields` (the builder's start) or `generated` (the detail's own field list); `UiCore::default_record_view`) |
| `crates/kn-chart` | A chart's geometry (`geometry`: a `kn.chart` model and a size in, plot, ticks, marks and paths out; sideways bars as fractions) and which chart fits a data set (`suggest`), kn-dev spec p11/04 R23, R31, R32. Pure, `serde_json` only, nothing of the core: the web calls it through the WASM's `chartGeometry`, core-reporting for the automatic layout, paper from p11/05. It rounds as JavaScript does; `tests::geometry_conformance` holds it to `ui/conformance/chart/geometry.json`, written by the TypeScript it replaced: never record that file again from the crate. Apple draws the same model with Swift Charts |
| `crates/kn-ui-core-wasm` | **Security path.** The web boundary (R4, R11): `UiCore` with `new(catalogJson, manifestJson, contextJson, locale?)`, `handle(inputJson, now?) -> outputJson`, `tree(session)`, `theme()`, `matchRoute(path)`, `importHtml(html)`, `chartGeometry(modelJson, sizeJson)` (kn-chart; no FFI twin), `defaultRecordView(definitionJson, body)` (the page builder's start; no FFI twin: Apple opens the `recordPage` target). Synchronous; the only host import is the optional `locale {format, plural}` |
| `crates/kn-ui-core-ffi` | **Security path.** The native boundary (R5): uniffi `=0.32.2` in proc-macro mode (no UDL), the object `UiCore` with the web's calls (`theme`, `match_route`, `import_html` too), the foreign trait `HostLocale` and `CoreError`. `driver.rs` is R15's loop: the foreign traits `Host` (`answer`, `send`, `now`) and `PatchSink`, `attach` then the async `run` (effects in flight at once, `cancel` drops the foreign future), and a `ViewSession` per open view. Inputs come from two threads (the host's and `run`'s), so an input adds its output to the `Outbox` while it holds the core and hands it over after: patches and effects leave in the core's order, an input returns with its own patch on the sink, and a sink may call the core (that input's patch follows) but must not wait for another thread that does. Built with `panic = "unwind"` (the workspace's release profile does not abort), so a panic is an error at the boundary |

## The effect loop

Hosts: the web's `@kn/ui-core` driver, the FFI `Driver`, and kn-mcp's `view_open` (kn-dev spec p8/37 R17),
which links this crate natively, sends a read-only session's `GET`s only and drops the session.

The core never does I/O. An input (`kn-protocol/schemas/ui/core-input.v1`) goes in; patches
(`render-patch.v1`, at most one per session) and effects (`core-effect.v1`) come out. The host
carries out each effect and sends its answer back as `{kind: "answer", id, result}`. Ids are
counters (`e<n>`, `s<n>`, UUIDs `00000000-0000-4000-8000-<n>`); time comes in with each input.
Every `http` effect is followed by its guard `timer`; a guard that fires first cancels the
request and fails it as a timeout. What the web ran as microtasks is the `io::Job` queue, drained
in the settle loop until quiet.

The record blocks of a session share their catalogs (`collection:<name>`, `field-types`). A call
site that needs two or more unread definitions calls `Controller::collection_schemas` first: one
`GET /api/collection-definitions?filter[name][in]=…` that each block's `collection_schema` then
waits on (spec p2/46 R14). Keep a page to one read per resource.

## Sessions, targets and the manifest

- **Targets** (R37, `core-input.v1` `open`): `{view, params, query?}` and `{route, params, query?}`
  read `GET /api/ui-views/{name}/render`; an app view waits for its watch's ack first.
  `{component: {key, props}, params}` is one top-level node `page` with literal props (a route
  row the manifest already authorized). `{definition, name?, area?, params?, messages?}` is a
  `view.v1` draft (the builder's preview), admitted against the served catalog with
  `check::DEFAULT_LIMITS`; its `messages` lie over the catalog for that session only. Local
  targets have no render read, no watch and no `view.unsubscribe`; `view.name` and `contentHash`
  stay null. `{recordPage: {collection}, params: {collection, id}, area?}` is a collection's default
  record page (kn-dev spec ops/ui-ledger R23, `record_view.rs`): one `GET
  /api/collection-definitions/{collection}` (`HttpCont::RecordPage`, its guard timer), then the
  page built of it with the `generated` body, opened as a local definition named
  `default.record.<collection>` (the web's old name, so collapse keys stay); the read is primed into
  the controller's shared `collection:<name>` catalog (`Controller::prime_collection`), so the page
  reads it once. A `404` is the root's `VIEW_NOT_FOUND`; any other failure, a timeout or a page the
  core cannot build is a retryable `VIEW_UNAVAILABLE` (`$retry` on `$root` reads it again). It is a
  `GET`, so read-only and preview sessions open it too. Fixtures: `render/open/record-page.json`,
  `record-page-not-found.json`, `record-page-unavailable.json`; tests `record_view::tests` (the
  port of `record-view.test.ts`).
- **View templates** (kn-dev spec p8/33, `view_template.rs`). `UiCore::fill_view_template(template,
  kind, collection definition)` (WASM `fillViewTemplate`, no FFI twin) replaces `{"$fill": …}`,
  `{"$nodes": …}`, `when`, `unless` and `optional` and answers `{definition, omitted}` or
  `{unavailable, omitted}`, with no case for any template name. The field, stage and related-tab
  builders are `record_view.rs`'s. A new selector goes there, in `view-template.v1` and in the
  builder's omission words. Tests: `view_template::tests`, `ui/conformance/template/`
  (`KN_WRITE_TEMPLATE_FIXTURES=1` records them; the tests read kn-core's seeded rows).

- **The list route page** (kn-dev spec p8/34). The web's `kn.record-list` route page is a
  `component` session with the address's `query`: a views list writes a user's state change as `routeQuery {session, query}`
  (`controller.write_route_query`, `egress`), takes an address change as the `routeQuery` input
  (`record_list_views::route_changed`), and keeps a mode choice and URL query on the session.
- **A portal render** (kn-dev spec p5/10 C16): a render of area `portal`, a `PORTAL` caller's
  view, is admitted against the served catalog as `core_views::Area::Portal` (`admission::refusals`)
  and drawn like an app view (watch, ack, then the read); its controller's `area` is `portal`, so
  record links prefer `portal` routes. Test: `core::manifest_tests::a_portal_render_is_admitted_and_drawn`.
- **Open options**: `area` (`app` or `setup`; a target's own `area` wins), `preview` (a
  `navigate`, `submitForm` or `invoke` becomes an `inert` effect), `page` (below), `readOnly` and
  `sizeClass`.
- **The default page frame** (kn-dev spec p8/35 R7, `project::framed_list`). A session opened with
  `page: true`, but not of area `setup`, draws each run of top-level nodes whose descriptor has no
  `framesPage` inside one implicit `kn.page` (`$page.<first node id>`). Runs come from the
  definition, dialog targets stand beside them, and a self-framing node that is not ready gets a
  frame of its own. A host that reads `$root`'s children looks through `$page.` nodes. Fixtures:
  `render/open/page-frame-*.json`; test: `tests/page_frame.rs`.
- **The read-only session** (`readOnly: true`, kn-dev spec p8/10 R14; `read_only.rs`, a security
  path): set by the host alone (the MCP view app opens every session so). `Env.read_only` makes
  `fields::object_permission` report no `create`, `edit` or `delete` and `fields::is_editable`
  false, so no block draws a write control; `kn.record-detail`'s `menu` and `actions` are empty, its
  `favorite` null and its record's own `detail` link is `open` (the header's "Open in Kelta"); a
  record action, `submitForm` and `invoke` are `inert`, `navigate` runs. `kn.record-list` (kn-dev
  spec p8/17 R17) draws its props' table (`columns`, `columnLayout`, `defaultSort`, `filters`,
  `fixedFilters`) whatever `views` says (`read_only::list_views`): no `/api/list-views` or
  `/api/me/list-views` read, no picker, mode switcher, save or `ui.list.mode-choices` write, so no
  group totals; no New, Edit, Delete or favourite; rows link only to manifest routes. A related row links to the route whose target names its collection's record page; in a manifest that lists the detail's own `routes.detail` without a target (the view app's, kn-dev spec p8/10 R18) it falls back to that route (`record_page::untargeted_detail`, `models::tests::related_rows_link_through_the_details_route_without_targets`). Its reads are
  the relay's (kn-dev spec p8/08 R14): definitions one `GET …/{name}` each, never the batched list
  (`read_only::batch_definitions`), and a reference target whose read is refused (`403`) shows the
  ids it was asked for (`refsAsked`, `read_only::reference_refused`). The guard is in
  `Io::http` and `Io::upload` (`Io::refuses`, `Io::refuse`): any method but `GET` of a read-only
  session is never emitted and gets no guard timer; the settle loop answers it locally as `403
  VIEW_REQUEST_REFUSED` with `meta.reason` `read-only` (`read_only::refusal`), an own-preference
  write included. Tests: `read_only::tests` (the list's: `record_list_reads_no_list_view`,
  `record_list_without_aggregate_has_no_totals`, `record_list_reference_refused_shows_id`,
  `record_list_reads_are_listed`, which names each read the relay refuses and what the list does
  without it), `models::tests::only_excluded_blocks_write_or_use_ports` (every kept block of the
  view app's catalog, read-only; a report's two computations are the one admitted case, kn-dev spec p11/03 R8), `read_only_record_detail_has_no_write_controls`
  and `read_only_record_list_has_no_write_controls`.
- **The manifest.** `UiCore::new` and the `manifest` input take a `GET /api/ui/manifest`
  document and flatten it (`core::runtime_manifest`: routes, settings, principal, theme,
  messages); an already flat one stays as it is, keeping the installed `messages` unless it has
  its own. The input `messages {messages}` replaces the installed catalog, every open session
  re-resolves its `$message` copy, and a later manifest keeps it. `settings` holds the caller's
  effective `client` settings, which the web host adds (the served manifest has none).
- **Safe mode** (context `safeMode: true`, spec p2/41): a view reads
  `/api/ui/safe/views/{name}` with no watch, and a `timer` of `ui.manifest.recheck-seconds`
  (default 60, at most 300) reads it again with the tree in place. A `503`, a timeout or a network
  failure keeps the tree and backs off (500 ms, doubling, unjittered) within a 10 s bound that
  only a `200` clears.
- **Watches** (spec p2/46 R40, p2/41 R28). An app view waits for its ack, then reads. A drawn view
  keeps its tree on `view.invalidated` `refresh` or `resync`, `view.unavailable`, `disconnected` and
  `credentialsLost` while a fresh watch and render decide (`readmit`): an app view for at most 10 s
  from the first of them (`bound`, `bound_over`). `view.unavailable` watches again after a backoff
  (500 ms, doubling to 10 s, reset by an ack). `access` and `view.denied` unmount. A setup view reads
  beside its watch and re-reads every recheck tick with the tree in place.
- **Drafts** (R40a, `controller/drafts.rs`). `halt` takes what the user typed and `mount` gives it
  back to the block of the same node, type and record; a denial or a `404` drops it. A new model
  that holds typed state joins `draft_of` and takes it back where its reads settle. A write-only
  field is never kept.
- **Root errors.** A root
  `VIEW_UNAVAILABLE` (not a local target's, but a record page's) is `retryable`: `$retry` on `$root`
  opens the view again.
- **Conditional record blocks** (kn-dev spec p8/24, `models/record_when.rs`). A component
  node's `visibleWhen` is a BOOLEAN formula over the record of its nearest `kn.record-detail`
  or `kn.record-form`, the live values on a form. `Controller::visibility` ANDs it with
  `visible`, so one decision covers drawing, source starts, tabs and wizards. It fails closed:
  no record, a field the caller may not read, a non-`true` result are hidden; an error is a
  hidden error node `VIEW_VISIBILITY_FAILED`. `record_when::holds` is shared with p8/23's action
  `visibleWhen`. A default page's `relatedLists[].visibleWhen` is copied to the tab section (or
  asked by `list_holds` when the detail has no body). On a form a hidden control keeps its value,
  is still sent (a cleared one as `null`) and takes no client check.
- **Host-run effects.** `recordAction {session, node, key, record}` is `kn.record-detail`'s
  `action {key}` of a record action its model lists: the host runs its own dialog with the
  record as read; it has no answer (a write reaches the page through realtime). In a preview it
  is `inert` instead.
- **Moving records** (kn-dev spec p8/31, `models/record_move.rs`). The board, the calendar
  (`record_list_views`) and a `kn.interval-tree` with `move` (`interval_tree::move_model`) share
  one write: `move {key, to}` over keys and lanes the core drew, one `PATCH` of the changed fields
  with `If-Match`, one move per block (node locals `moveRun`, `moves`, `undo`, `moveError`,
  `moveDialog`). A moved record is drawn over the read (`overlaid`) while its write runs and while
  the read still has an `updatedAt` from before the move. Movable needs edit permission, a
  writable collection, every written field editable and not lifecycle-bound, and a served
  `updatedAt`. The timeline with `move` is a block (it reads definitions and writes); its fields
  join its source's `select` and `include` (`controller::add_move_fields`), and it reads the source
  again with the rows kept (`Controller::refresh_source`). Without `move` it is unchanged. Tests
  `models::record_list_views::tests`, `models::interval_tree::tests` (harness
  `record_move::harness`), fixtures `render/models/kn.{record-list,interval-tree}.move.json`.
- **Data-defined record actions** (kn-dev spec p8/23 R11–R21, `models/record_actions.rs`). The
  manifest's `recordActions` rows (`ui-record-actions`: kinds route, update, flow, module,
  create-related, and `log-activity` of p8/25 R27; `{"$record": field}` tokens; `visibleWhen` fail-closed in the collection's
  `formulaTimeZone` at `Env.now`) become `kn.record-header`'s `actions` items and
  `kn.record-detail`'s `menu` (code actions, data actions, Delete last) and `primaryActions`
  (header slot with no header block; at most three, the first `primary`). Items are
  `{key, label, tone, busy, icon?, disabled?{reason}, link?}`. `route` is a
  `link` item the renderer follows (no `navigate` query exists); `create-related` is one too only when
  the child has an assigned create page (its form reads the route query `values`, a JSON object, via
  `record_form::url_values`), else a press that opens the composed drawer below (p8/28); the others send `action {key}`
  and the core runs them (step `ra`, node local `actionBusy`; a busy or disabled press is ignored;
  `confirm` rides `PendingKind::Confirm` with `run` 0; success toasts `blocks.action.done`, reads the
  record again; `STALE_WRITE` opens the detail's conflict dialog). Flow actions wait on one
  `GET /api/launchable-flows` per session (the `launchable-flows` shared catalog,
  `Controller::launchable_flows`). A locked record draws write kinds disabled with
  `blocks.detail.approvalLocked`; a read-only or preview session draws them disabled
  (`blocks.action.readOnly`) and a press is `inert`. Tests `record_actions::tests`, fixtures
  `render/models/kn.record-header.actions{,-locked,-read-only}.json`.
- **Drawers and the unsaved-work guard** (kn-dev spec p8/28, `controller/drawer.rs`). A `kn.drawer` node
  and the composed create panel are dialog targets by being drawers: projected only while open (closed:
  nothing mounts or reads), as `dialog {title, presentation: "drawer", size}` (`size` default `md`). Open is
  the `openState` entry being a non-empty string (a user close writes `null`), else the `openDialog` set; one
  at a time: `Controller::sync_drawers` runs in every reconcile and a newcomer closes the open one (its entry
  written `null`). **R8**: `Controller::unsaved(drawer)` is true when a mounted block inside has a non-empty
  form `dirty` set, a record-detail inline `editing` whose `value` differs from its `original`, or a line-grid
  `draft` with a non-empty `dirty`; `$close` (`user_close`) and a replacement then ask with the `confirm`
  effect (test id `unsaved`, `blocks.unsaved.{title,discard,keep}`, `name` the drawer's title; the
  `PendingKind::Confirm` carries `{"$unsaved": true}` and the question waits in `Drawers::pending`); **R8a**: when that
  input is only an inline edit whose save is in flight (`only_saving`), `ask_named` holds the move in `Drawers::held` and
  `inline_save_answered` carries it out, asks, or drops it (a refusal shown at the field or as the conflict dialog);
  **R8b**: a field opened during a save waits in the detail's `next` entry until the record is read again, and one that
  would drop unsaved text asks (`ask_next_edit`); Keep
  leaves it (a newcomer is put back), save, an authored write and `closeDialog` never ask. **Address**
  (R10–R14a): a session has one only when its `open` target carried a `query` object (`Session.addressed`;
  a drawer in a slot-assigned view, which the host opens without one, has none); the core then writes
  `routeQuery {query: {panel, panelValue?}, history}` (`Io::route_query_history`, egress): `push` on open,
  `pop` on close (`{}`), `replace` for one drawer replacing another. The `routeQuery` input calls
  `address_changed`: it validates `panel`/`panelValue` as at open (`address_target`: a `kn.drawer` of the view,
  `panelValue` present exactly when it has an `openState` and fitting the entry's schema; `action:<name>` with a
  value; else ignored) and opens or closes with no effect back; Back over unsaved work restores the address
  with `push` and asks. A list compares only its own parameters, so a `panel` change re-reads nothing. **The
  composed create panel** (R15–R19, `record_actions::panel_spec`): a `create-related` item with no assigned
  `form.page`/`form.section` (manifest `slotAssignments`, area app, the child's or no collection) is a press;
  it registers two nodes (`$drawer` titled with the action's label, `$drawer-form` a `kn.record-form`) in the
  controller's node table and the projection appends `$drawer` after the view's nodes. The form's props are
  the `new` route row's target `params` (`{"$route": "collection"}` bound to the child), with
  `fieldControls.<field>.value` set to the action's `values` and `field` = the record; it reads nothing from
  the page's query (`record_form::url_values`, `return_to` take the node). Save closes the panel, toasts
  `blocks.form.saved` and reads the detail, related lists and sources again (`panel_saved`); address
  `panel=action:<name>&panelValue=<record id>` reopens it once a `kn.record-detail` has read that record and
  the action shows (`panel_for_address`, `Drawers::wanted`). **R20**: a `kn.record-form` inside a drawer with
  no wired `saved` closes the drawer after saving (`savedState` first) and its `cancel` is `{label, close:
  true}`. **R4a**: a views-mode list with `selectState` has no row or gallery-card link and marks `selected`
  (`record_list::with_selection`; kanban and calendar keep links). Tests: `controller::tests::{closed_drawer_reads_nothing,
  state_opens_and_close_writes_null, second_drawer_closes_first, dirty_drawer_asks_before_close, ...}`,
  `record_actions::tests::{create_related_opens_panel, assigned_form_stays_a_link, ...}`,
  `record_form::tests::saved_in_a_drawer_closes_it`, fixtures `render/dialogs/drawer-*.json`,
  `render/models/kn.record-form.saved-in-drawer.json`, `kn.record-list.views-select.json`.
- **The record pager** (kn-dev spec p8/30, `models/record_pager.rs`). `kn.record-pager`
  (`selectionState`) finds the one `kn.record-list` whose `selectState` it shares and reads that
  list node's page: position `(number − 1) × size + row` of `meta.page.total`. `next`/`previous`
  write the neighbour's id, or turn the list's page with the list's own `page` event and select once
  the rows arrive (`turn` node local; a failed read puts the page back, `page_mark`/`page_restore`).
  `at {id, position}` remembers the place for a record that left (Next takes the row now there).
  `kanban`, `calendar` and hierarchy lists disable both buttons with `reason`. `sync` runs in
  `Controller::sync_queue`, which also re-reads a paged list after a write (`record_written`, R16).
  The unsaved guard covers selection changes too (`controller/drawer.rs`: `choose`, `back`,
  `ask_step`), and `kn.split-view`'s model says `unsaved` and `lastChosen`. Tests
  `models::record_pager::tests` (fixtures `render/keys/kn.record-pager.json` and
  `render/models/kn.record-pager.json`, the latter's inputs written with `KN_WRITE_PAGER_FIXTURES=1`, recorded with `KN_WRITE_CORE_FIXTURES=1`).
- **The split list** (kn-dev spec p8/36 R21–R30; `controller/split.rs`): a `kn.record-list` in mode `split`
  composes `$split` (a `kn.split-view`), `$split-pager`, `$split-header`, `$split-stage` and `$split-record`
  beside itself, as `$drawer` is composed; nothing is stored, and the ids are outside the view id grammar
  (render-tree.v1 admits them). The record is the generated page without its side column. `row=<id>` is one of
  the list's route parameters (replace). The mode is not offered in a split view, drawer or dialog, or with a
  `selectState` (R27), and it drops the selection (R28). Line fields: `models/record_list_views.rs`. Fixtures
  `kn.record-list.split.json`, `kn.record-list.split-route.json` and `kn.record-list.split-save{,-refused}.json` and `kn.record-list.split-edits.json`, written with `KN_WRITE_SPLIT_FIXTURES=1`.
- **The approval strip** (R31, R32; `models/approval_strip.rs`): while `meta.approval.pending` is set, the
  detail's model carries `approval` (label, step, who asked and when, the comment, `actions`), read from
  `GET /api/approval-requests/{id}`; a refused read leaves the comment and time out. With an assignment the
  actions are Reject and Approve, else the caller's Recall or Cancel; those leave the menu.
- **Chart kinds** (kn-dev spec p11/04 R26–R30; `models/{chart,chart_axes,chart_kinds}.rs`): the model says
  what is drawn (`kind`, `stacked`), never what was asked: `share` (six parts at most, the rest "Other") falls
  back to bars with `reason` unless every value is `additive` (a report's column says so; over another source
  only the sign is checked), `stacked: percent` carries each mark's share, `scatter` has `xScales` and at most
  500 points, and `reference` is a number or the average of what is drawn. `drill {x, series}` opens the records
  of a report's row. Tests `models::chart_kinds::tests`, fixture `kn.chart.kinds.json`.
- **Text** (kn-dev spec p11/04 R33): `kn.text` is a `rich-text.v1` document with no data in it; its links go
  through `egress`. Fixture `kn.text.json`.
- **Chart order and bars** (R39, R40; `models/chart.rs`): `orientation: horizontal` gives bar layout with no
  value axis; `xOrder: options` orders before `maxPoints` cuts.
- **The form summary** (R42–R46; `models/form_summary.rs`): `summaryFields` become `summary {title, fields,
  totals}` from the form's live record; a hidden or not-applicable field is left out, and a server-only value
  reads "Set when saved" on a create. `rail` is a slot of the form; its blocks take `visibleWhen`. A
  collection's `keyFields` never fill it. Fixture `kn.record-form.summary.json` (`KN_WRITE_LINES_FIXTURES=1`).
- **List selection, the bulk bar and Export** (kn-dev spec p8/26, `models/list_selection.rs`).
  `kn.record-list` with `selectable: true` draws a leading selection column in table mode (rows
  gain `selected` and `title`; model members `selection`, `bar`, `bulkConfirm`, `bulkJob`,
  `export`, all absent when not drawn) only when there is something to do with it: a selection
  action the caller may press (`record_actions::selection_actions`: manifest `recordActions` rows
  with `scope: selection`, kind `update`/`flow`, caller holds `RUN_BULK_ACTIONS`; a record page
  never lists them) or Export (`EXPORT_RECORDS` and read). The selection is the node local `sel`
  (`ids` up to `list.selection.max`, else `filter`: `meta.page.total` rows held as the list's
  query string); it survives paging, sorting and column changes and is cleared when the list's
  filters, search, view or group change (`list_selection::on_read`, called from both list reads
  with a signature, so an address change clears it too). A press opens one `bulkConfirm`, a
  confirm sends one `POST /api/bulk-jobs` `{action, source: {ids}|{query}, dryRun?}` (Check first
  over 25 rows of an `update`), and the job is followed by the `bulk-jobs` realtime event plus a
  3 s poll; the failed rows are read (`results?filter[outcome]=FAILED`), stay selected, and Retry
  failed reopens the confirmation. Download results and Export are `files.save` of
  `/api/bulk-jobs/{id}/results` and `/api/{collection}/_export` with `query` and `accept`
  (`egress::Io::save`, `save_path_allowed`; never emitted in a read-only session): no byte enters
  the core. A read-only or preview session draws no column or bar; a press and Export are
  `inert` (`invoke`). Tests: `models::record_list::tests::{page_select_survives_paging,
  filter_selection_uses_total_and_search, over_cap_is_refused, cleared_by_filter_change}`,
  `models::list_selection::tests` (the harness), `read_only::tests::selection_and_export_are_inert`,
  `egress::tests::saved_workspace_files_are_the_export_and_the_results`, fixture
  `render/models/kn.record-list.selection.json` (written by the harness test with
  `KN_WRITE_SELECTION_FIXTURE=1`, recorded with `KN_WRITE_CORE_FIXTURES=1`).
- **A report as a file** (`models::report_files`, kn-dev spec p11/05 R26, R27): where the host names the capability
  `save-files`, a report page's model has `download {label, items}`; elsewhere its menu has Email it to me. The page asks
  with `POST /api/report-files`, looks for the file (1 to 5 s apart), and emits `files.save` of its content path
  (`egress`, three types). After ten seconds it is mailed unless the reader waits. `?file=<id>` offers a mailed one.
  Tests: `models::report_files_tests`, fixture `render/models/kn.report-page.download.json`.
- **A report on a schedule** (`models::report_sent`, kn-dev spec p11/06 R24, R27): where the host names the capability
  `report-schedules` and `report-options` says the reader may, a saved report's page has the link Schedule
  (`core.app.report-schedule`, with the chosen values). A page that is sent to its reader says by whom, with Stop getting
  this in its menu (`PATCH /api/report-subscriptions/{id}`). Tests: `models::report_page_tests`.
- **On paper** (kn-dev spec p11/05 R3): `paper: true` in the host's context mounts every tab's panel and every accordion
  item's children, and writes out a report's chosen values. kn-core alone sets it: `core-report-files` runs the core
  natively, gives it a finished result and reads its tree once.
- **Reports in other places** (kn-dev spec p11/07 R1–R13). `{reportPage: {embed}}` is a report inside another page: it reads the
  report and sends one run, and no options, summary, files, subscription or address (`report.rs` `embedded`). Its run takes a kept
  result of `maxAgeSeconds` (a block asks for 900, Refresh for none). Two embedded runs go at a time over every session of the core
  (`core.rs` `embeds_sent`); `REPORT_BUSY` waits 2 to 16 seconds, a minute in all. `models/report_block.rs` is `kn.report` (one read
  for every name on the page), `models/record_reports.rs` the Reports tab (asked only once the record is drawn, kept five minutes),
  `models/home_reports.rs` Home's cards over the own setting `ui.home.reports`, and "Add to Home", which a report offers where `report-options` says `home`. These blocks give a `target`; the
  renderer opens it as a session of its own. `report_from_list.rs` writes a definition of a list (it adds up decimals and amounts of one currency, no whole numbers) and what it leaves out, for the
  effect `report.build`.
- **Adapters** (`invoke`). `module` is one `POST /api/module-action-calls` (spec p6/06 C15);
  `outcome: output` has the page's sources read again (`Controller::reread`). `flow.launch`
  (spec p3/12 C13, kn-dev spec p8/19 R16, R17) reads `GET /api/launchable-flows` with
  `filter[name][eq]=<flow>` and `fields[launchable-flows]=displayName` (the flows the caller may
  launch, a member's included), confirms with that `displayName` (`flow-launch`), then
  `POST /api/flow-runs` with the read's id. An empty page or a refused read fails the action
  `VIEW_ACTION_FAILED` (retryable) before any dialog; the launch's `201` rereads the page's
  sources, as `module` output does. Tests: `controller::tests`, fixtures
  `render/actions/invoke-flow.json` and `retry-at-index.json`.
- **The record timeline and composer** (kn-dev spec p8/25). `models/activity.rs` is `kn.timeline`
  with `activity: true` (the one feed of every renderer): sources from `/api/activity-sources`
  (kinds `versions`, `entries`, `notes`), paged by `links.next`, merged above the low-water mark,
  per-source `retry`, silent `401/403/404/424`; a `notes` entry's `edit`, `remove` and
  `toggleDone` are gated here and decided by the server. A source's system gate is
  `ui/activity-gates.json`, written from `agent-surface.json`
  (`KN_WRITE_ACTIVITY_GATES=1 cargo nextest run -p kn-ui-core activity_gates`; the test fails
  when stale). `models/record_composer.rs` is `kn.record-composer`; its attach is
  `upload_button::picked_with` with the record as parent. `models/entry_form.rs` holds the fields,
  checks and gates both share. A user's write calls `activity::refresh_record` (R26): the composer,
  an entry action, and the record detail's own save. `record_view.rs` puts both blocks in
  `kn.record-detail`'s `footer` slot when the definition's `composer` is not empty. Tests:
  `models::activity::tests`, `models::record_composer::tests` (both on `models/entry_harness.rs`).
- **The related record's card and the peek** (kn-dev spec p8/29, `models/related_record.rs`).
  `kn.related-record` (`field`, `fields` up to 6, `title`, `variant` card|chip; needs a
  `kn.record-detail` ancestor, admission's `VIEW_COMPONENT_PLACEMENT` comes from `core_views`) and a record
  detail's reference values share one `peek` object (`render-models/kn.related-record.v1` `$defs/peek`:
  `status` ready|loading|unavailable|empty, `title`, `value`, `rows`, `open`): `kn.record-detail` field
  list and `kn.record-field` carry it as `field.peek` only when the value links, the target's definition is
  read and `record_view::highlight_fields_of` names a usable key field (R11; header highlights get none).
  Rows are the block's `fields` or the target's `keyFields`, filtered by `record_view::usable_fields` and the
  caller's field visibility (R4–R6), each formatted by `display::field_display` as on a record page. The
  target's record is the detail's included resource, else its `refs` row, else one `GET /api/<target>/<id>`
  kept on the detail node (`peeks`, shared by every card and peek, step `peek:<target>/<id>`; R8): a card
  asks when it mounts, a chip only without a label, a field's peek on `peek {field}` (R14); `peekClose`
  cancels a read nobody else waits for; the detail's re-read drops what was read and asks again for open
  peeks and mounted cards (`invalidate`, `settle`). A collection with no read permission, a gone or failed
  target is `unavailable` with no read where none is allowed (R7). A card or peek never writes: the recents
  (`record_links::visited`) fire only for the page's own record read (R9). The detail reads the definitions of
  its record's referenced collections once, batched (`related_record::read_targets`, R11). Tests
  `models::related_record::tests` (`fields_prop`, `key_fields_default`, `title_only`,
  `uses_included_then_refs`, `one_get_shared`, `no_read_without_permission`, `peek_reads_once`,
  `close_cancels`, …), fixtures `render/models/kn.{related-record,record-detail.peek,record-field.peek}.json`
  (inputs written by `KN_WRITE_RELATED_RECORD_FIXTURES=1 cargo nextest run -p kn-ui-core write_fixtures`,
  `expect` recorded with `KN_WRITE_CORE_FIXTURES=1`) and `render/keys/kn.related-record.json`.
- **The home page's blocks** (kn-dev spec p8/27). `models/inbox.rs` is `kn.inbox` (`render-models/kn.inbox.v1`):
  `/api/notifications` newest first without archived rows (`filter[archivedAt][isnull]`), props `limit` (1–20,
  adds "View all" to `core.app.inbox`) and `unreadOnly`, "Show more" by `links.next` without a limit, a held
  `notifications` collection so a frame reads the first page again. `open {key}` `PATCH`es an unread row's
  `readAt` (the host's `now`) and navigates after the answer to the row's `route` and `params` when the
  manifest lists the route; `markAll` is one `POST /api/notify/inbox-reads` with `before` the newest shown
  `createdAt` and is hidden with nothing unread or after a `404`. Opening the page marks nothing read.
  `models/record_links.rs` is `kn.recent-items` and `kn.favorites` (one model each, web and Apple): recents
  are the own setting `ui.recent` read fresh when drawn, favorites the first `/api/me/ui-menus` row; titles
  are one `filter[id][in]` read per collection (`chip_title`), an entry that read does not return is hidden
  and stays stored. The same file writes recents (R7): when a `kn.record-detail` has read the record of the
  page's route params `collection` and `id` (so never a drawer, peek or card, nor a read-only session) it
  moves the entry to the front of `ui.recent` through `own_setting::answered_if` (no `PATCH` when already
  first, cut to the client setting `ui.recent.max`, default 10; a failure is dropped). A `403` or `404` of
  a block's source, and of a `kn.record-list` with `limit` (`record_list::limit_of`), is `status: hidden`:
  draw nothing, no error; `project::only_hidden_children` drops a `kn.section` whose children are all
  hidden. A `kn.record-list` with `limit` has no search, filters, create, favorite, pager, selection, sort or
  row actions, reads `page[size]=limit` and carries `viewAll` (`routes.list`). Tests:
  `inbox::tests`, `record_links::tests` (on `models/home_harness.rs`), `record_list::tests::limit_tests`,
  fixtures `render/models/kn.{inbox,inbox.quiet,recent-items,favorites,record-list.limit}.json`.
- **Device effects** (kn-dev spec p2/45 R2): a block asks a device port through
  `Controller::block_device` (`io::PendingKind::Device`), offered only when `Env::capable`
  finds the port in the context's `capabilities`; the answer is `{value}`, back to the block's
  `device_answered`. `kn.map`'s `locate` is `location.locate {accuracy, timeoutMs}`.
- **Media models** (p2/45): `models/image.rs` (`kn.image`: an `https` URL through
  `egress::image_url`, or a kn-files attachment read and its download link, marked `expired` at
  `expiresAt` and asked again on the next `show`) and `models/map.rs` (`kn.map`: Web Mercator,
  `fit_bounds`, `tiles_for`, grid clusters above 50 points, the view as node state fed by the
  `viewport`, `pan` and `zoom` events; vectors `ui/conformance/map/`, `KN_WRITE_MAP_VECTORS=1`
  records their `expected`).
- **A refused field's focus** (kn-dev spec p2/34 R5a). Every `focus` effect on a form's field goes
  through `record_form::focus`, the wizard's and the summary link's (`focusField {field}`) too: it
  first opens the collapsed sections around the control (`record_page::open_sections`, the node
  local `collapsed` only, never `ui.layout.collapsed`). Tests `record_form::tests::a_refused_*`.
- **Conditional fields** (kn-dev spec p8/13 R17–R21, `models/record_form.rs`). A field's
  `applicableWhen` is compiled with `core_formula` against the form's schema. Only a condition
  typed `BOOLEAN` counts. `not_applying` evaluates the conditions on the live values in the
  collection's `formulaTimeZone`. A false or blank result means the field does not apply. A
  condition that does not compile, is not boolean, or fails to evaluate applies. The fields that
  do not apply are then set to null and the conditions run again until nothing changes, so a
  chain of conditions holds. Each `start`, `reset_values`, `change`, check and submit refreshes
  two node locals:
  - `notApplicable`: the fields that do not apply now;
  - `clears`: on an edit, the editable fields that do not apply and hold a stored value. A
    write-only field counts when it applied on the stored record.

  A field that does not apply leaves the flat form and the problems list. Its control is
  `{"status":"notApplicable"}`, and a section with none of its fields showing does not show. A
  value input maps that status to `hidden`, because its schemas have no `notApplicable`. A field
  that does not apply is never checked. On a create it is left out of the body. On an edit each
  field in `clears` is sent as `null`, and the model's `notices` shows
  `blocks.form.notApplicable` as soon as the field stops applying. The detail page
  (`record_form::blank_not_applying`, used by `record_page` and `record_detail`'s generated body)
  hides a blank field that does not apply and shows one with a stored value. Fixture:
  `render/models/kn.record-form.conditional.json`. `@kn/blocks`' standalone `RecordForm` mirrors
  this through `clientRules.notApplying`.
- **The file field** (kn-dev spec p6/09 C18, `record_form::FILE_INPUT_KEY`): kn-shell's
  `kn.file-input` is one of the form's `FIELD_CONTROLS`. Its model is `kn.record-control`'s
  (`record_form::control`) and its `change` goes to the form (`control_event`), so the host draws
  only the picker and the form holds, checks and sends the JSON text it writes. Test:
  `record_form::tests::a_file_input_is_its_forms_control`.
- **Defined values** (kn-dev spec p10/11 R36, `models/defined_values.rs`): `kn.defined-values` is a
  block (`blocks::has_reads`, `block_model`, `block_event`) over a resolved definition set: its
  `definition` prop is the `GET /api/<collection>/_defined-fields/<field>` document (a view source; null
  is `status: noSet`), its `state` prop names an object state entry that gets the whole `values` on each
  `change {key, value}`, never the pin. The module is also the client's copy of the server's rules
  (`Condition::holds`, `Item::visible`/`is_required`, `check`, `applying`): a key whose `visibleWhen` is
  false is not drawn and is dropped from the written object; with `showErrors` each visible item shows its
  advisory error. An editable number item carries `text` and takes typed text: `replace` stores the number it
  means and keeps the text in a node-local `Typed` map only while it is not that number's own text (`1.`, `-`);
  the form keeps one per field (`definedTyped`). Test `defined_values::tests::a_number_is_typed_as_text`, fixture
  `render/models/kn.record-form.defined-numbers.json`. Keep it in step with `core_metadata::defined`. Only the state mode exists; the form
  field mode (a `field` prop in `kn.record-form`) is not built. Messages `kn.defined-values.*`.
- **Relative values** (kn-dev spec p8/18 R13–R16, `relative.rs`): the one binder of
  `{"$user": "id"}`, `{"$user": "orgNode"}` (kn-dev spec p9/13 R5), `{"$today": …}` and
  `{"$now": …}`. `bind` takes the token, the field's kind (`relative::kind_named`: the field `id`
  is `FieldKind::id_of(collection)`, any other `kind_of` of a served definition field), `Env.now`,
  `Env.time_zone` and the principal (`Who::of(manifest)`: its `id` and its `orgNode`, the binding
  node the host copies from `GET /api/me`); `orgNode` binds only on `id` of `org-nodes` or a
  `LOOKUP` to `org-nodes`. `bind_filters` binds a filter list and answers `Nothing` (no user, or
  no `orgNode` for that token: the read returns nothing) or `Invalid` (the field or operator does not take it). Callers: a tree level's
  filter (`models/tree_block`: a `$today` level waits on its collection's definition through the
  shared catalog, then `ready`), a record list's fixed filters (`record_list::bound_fixed`, once
  the definition is read) and a list view's conditions (`record_list_views::effective`, at the
  node local `boundAt`: a page-1 read sets it, later pages and totals reuse it, R16). The grammar
  and where a token may stand are `core_views::relative`, so a token in a prop is a literal the
  prop schema judges (`json::is_token`). The core filter builder's relative mode is
  `filterRelative {key, value}` (Q1). Tests: `relative::tests` (kn-protocol
  `ui/conformance/relative-value/binding.json`), `tests/relative_values.rs`.
- **Form pickers from metadata** (kn-dev spec p8/22, `record_form`): a text field with an `enum` is
  a `picklist` control (`enum_options`, in `control_of`, so a grid cell too); a string whose
  `schema.properties.<field>.x-kn-ref` is by key is a `reference` control over its target, storing
  the target's one-field `x-kn-natural-key` (`key_ref`, form controls only; the form waits for the
  target's definition); a reference value no record or option labels is read once
  (`read_labels`, step `label:<field>`, node local `labels`). Fixtures
  `render/models/kn.record-form.pickers{,-edit}.json`.
- **The org console's blocks** (kn-dev spec p9/13):
  - `models/org_node_usage.rs` is `kn.org-node-usage` (render model `kn.org-node-usage.v1`, web
    renderer only). Node mode reads `GET /api/org-nodes/{node}` (`fields[org-nodes]=name,nodeType,status`)
    and `GET /api/org-node-usage?filter[orgNode][eq]={node}`; children mode reads both with
    `filter[parent][eq]={node}` on the block's page (`sort=name,id`), joined by id. `meters` picks and
    orders the cells (`quota:*` is every served quota meter); a usage `403` is `unavailable`, any other
    failure the retryable error. `health` is the one implementation of R11 (first match wins:
    offboarding, `SUSPENDED`, full, near at the client setting `ui.org-console.usage-warn-ratio`
    (0.5–0.99, else 0.8), ok) and the model carries `health` and `healthMeter`: renderers compute
    nothing. Events `page {number}` and `open {id}`. Tests `org_node_usage::tests::health_table`,
    fixtures `render/models/kn.org-node-usage.{node,children,refused,meters,health}.json`.
  - `kn.record-form`'s `fieldControls.<field>.choicesFrom` (R14, `record_form::choices_of`): a
    `LOOKUP` field's choices from one `/api/<name>` list (`egress::choices_path` checks it again),
    read once per form with `page[size]=200` (step `choices:<field>`), labelled by `choicesLabel`
    (default `name`) and filtered locally as the user types; past 200 the control's `placeholder` is
    `blocks.recordForm.choicesTruncated`, so the render model is unchanged. Such a field is never
    included nor label-read from its target: a stored value keeps its served `meta.label`. Tests
    `record_form::tests::choices_*`, `stored_value_outside_choices_keeps_label`,
    `egress::tests::choices_from_stays_in_the_workspace`.
  - Served labels (R13): a relationship's served `meta.label` stays when no included resource names
    it, so a list shows a profile's name with no `include` (test
    `controller::tests::served_meta_label_names_a_relationship_without_include`, fixture
    `render/models/kn.record-list.served-label.json`).
  - A refusal whose every error points at a field (`403`, `409` or `422`) shows at those fields
    (`record_write::save_error`), so `PROFILE_NOT_ASSIGNABLE` sits on the profile control; one with no
    pointer, such as an ancestor's `QUOTA_EXCEEDED`, stays the form's failure with its `detail`
    (fixture `render/models/kn.record-form.assignment-refused.json`).
  - Tree search across two levels of one collection (R8, `tree_block::merged_into_top`): when a
    later level reads the first level's collection, a hit or path entry whose id is a loaded first
    level row is that row, and the path above it is dropped; a hit whose path reaches no such row is
    not shown. Fixtures `render/models/kn.tree.{org-top,search-merges-top,search-no-top}.json`.
- **Derived values and the saved event** (kn-dev spec p8/16 R19–R26, `models/record_form.rs`).
  `derivations` compiles each served `derive` with `core_formula`, a lookup typed as its target's
  field. The form reads each lookup target's definition before it is ready. A derivation is
  skipped, so the server decides, when its expression is not served, does not compile, names an
  unknown lookup target or reads a computed field (the definition serves no formula expression).
  A create's start derives every derived field the user did not supply. A `change` derives, in
  dependency order (`affected`), each derived field the changed field is a source of. A lookup is
  one `GET /api/{target}/{id}?fields[{target}]=…` per reference value (step `lookup:<ref>`), so a
  later value cancels the read still out. Until it answers, its derivations and the ones that read
  them wait (`deriveWaiting`); a failed read leaves the values. Three node locals: `derived` (the
  fields whose value is the derivation's own; an edit by the user removes one, a later derivation
  puts it back), `lookups` and `deriveWaiting`. A derived field whose `derive.editable` is not
  true (`is_fixed`) is drawn read-only (`readOnly`, `disabled`, never `required`) and its
  `kn.record-control` is `readOnly` with the live value. Submit leaves out every field in
  `derived` and every fixed one. A `fieldControls.<field>.value` may be bound and counts as the
  user's; a change of its binding does not restart the form (`blocks::restarts_on`). On a 2xx of
  its own save the form writes the id to `savedState`. With `saved` wired it toasts
  `blocks.form.saved` and raises `saved` (`Controller::raise`) in place of the `routes.detail`
  navigation. A run that submitted the form (`submitForm`) ends first: the event waits in
  `after_runs`, then `raised`. A renderer's `saved` is dropped in `core.rs` (`blocks::core_raised`).
  In a preview the form's own Save is `inert` (`submitForm`). A create whose URL has `returnTo` (`{collection, id}`, which a `create-related` link carries, kn-dev spec p8/23 R12) goes to that record's `routes.detail` with the saved toast; a wired `saved` wins. Fixtures:
  `render/models/kn.record-form.derived.json` and `kn.record-form.saved.json`. `@kn/blocks`'
  standalone `RecordForm` shows a fixed derived field read-only (`fields.isDerivedFixed`) and never
  sends it; it has no live preview.
- **The line grid** (kn-dev spec p8/15, `models/line_grid.rs`; the related list's own reads stay
  in `record_page.rs`). A `kn.related-list` node with `edit`, `create`, `delete`, `orderField`,
  `parentField` or `totals` is a grid: one open draft row at a time (node local `draft`, its cells
  the form's controls through `record_form`'s control builder and checks, `not_applying` included),
  saved as one `PATCH` with `If-Match` or one `POST` with the parent reference and a position
  after the last root (or the parent's last child); `409 STALE_WRITE` sets the row's `conflict`
  (`keepEditing`, `reloadRow`). Positions keep the order field's type (an integer's midpoint, a
  float's, a decimal's at the siblings' scale) and renumber in steps of 1024 when no midpoint is
  left, one `PATCH` per row in order, re-reading the list on a failure. Levels are read in
  batches (`filter[<parentField>][in]`, at most `maxDepth` below the roots, a row seen twice is
  drawn once); a re-read keeps the last complete levels drawn (`shownLevels`) until the new ones
  answer, so the grid never flickers. Totals are one `_aggregate` (`totalsOf: roots` adds the
  roots filter); a failed totals read keeps the rows. A schema's arrival (`resume`) re-sends the
  grid's pending reference searches (`resume_searches`) instead of re-reading the list. Tests:
  `record_page::tests::{descendants_stop_at_max_depth, cell_editability, cell_control_is_the_forms,
  row_checks_run_before_write, add_follows_permissions, positions,
  renumbering_keeps_order_at_every_step, reorder_unavailable_past_one_page}` and the fixtures
  `render/models/kn.related-list.{edit,nested,totals,reorder}.json`.
- **The draft grid** (kn-dev spec p8/32, `models/draft_grid.rs`). A `kn.related-list` whose nearest
  record ancestor is a `kn.record-form` that creates: rows are drafts, only definitions (and reference
  searches) are read, nothing is written until the form saves. The drafts are the **form's** node locals
  (`lines`, `lineOpen`, `lineProblems`, `dirtyLines`, per row `line:<key>:…` for p8/16 derivations), so a
  wizard step that stops showing keeps them. With a non-blank line `record_form::submit` sends one atomic
  `POST /api/operations` (parent `lid` `p`, lines depth first) with an `Idempotency-Key` held until a `200`
  or a `4xx` but `429`; errors map back by operation pointer. A component target for `kn.record-form`
  without `id` reads the definition first and fills the form's `lines` slot from the `onCreate` related
  lists (`record_view::create_page_node`, `core.rs`). `context.seed` makes the core's UUIDs unique per
  instance (`io::Io::uuid`). Tests `record_form::tests` (harness `models/lines_harness.rs`), fixtures
  `render/models/kn.record-form.lines*.json` (inputs: `KN_WRITE_LINES_FIXTURES=1 … write_fixtures`).
- **A related list's "show all"** (kn-dev spec p2/34 R9, `record_page::children_link`): the list
  route with `{collection}` and a link `query` `{filter}` of `<field> eq <record id>`
  (`query::reference_query`, the URL state a views-mode list reads); the line grid's truncated
  children link carries the same. A `tabs` slot section is a tab, and a group's section a group
  tab, only when one of its children shows (R5, `record_page::section_shows`).
- **Includes and reference columns** (kn-dev spec p8/15 R29–R31, `controller.rs`). A `query`
  source's `include` is sent without the fields the caller may not see (`field_visibility`
  HIDDEN); a refused include (`413`, or `400`/`403` naming the `include` parameter) is read again
  once without it. Each row's `relationships.<field>.meta.label` is set from the included
  resource's `meta.displayLabel`, else its display value. `kn.data-table`'s `format: "reference"`
  cell (`data_table::reference_cell`) shows that label, `blocks.reference.unavailable` for an id
  with no label, or nothing; never the id. Fixture `render/models/kn.data-table.include.json`.
- **Icons** (kn-dev spec p8/14 R5, R10, R11): a prop whose schema says `x-kn-icon` is checked by
  `core_views::icons::is_valid` in admission, the same list kn-core reads (core-views' `build.rs`
  embeds kn-protocol `ui/icons/icon-names.json` one name per line). The models carry names only,
  never glyphs: a picklist badge's `icon` (`display::badge`, the option's), a reference display's
  `icon` (`display::collection_icon` of the target's loaded definition; a projected label has
  none), and `icon` on `kn.record-header`, `kn.record-detail` and each related list (the
  collection's). Absent when there is none. Tests: `display::tests::{picklist_icon_replaces_dot,
  reference_carries_target_icon}`, `models::tests::header_carries_collection_icon`.
- **Value display** (kn-dev spec p8/14 R14–R26, `display.rs`). `field_display` takes the field's
  served `display` (kn-protocol `field-display.v1`) and the collection definition. No display, an
  empty one or null is the built-in output (`built_in`, R19). Otherwise:
  - `format` replaces the built-in format. `format.rs` sends the host spec's new members only when
    set: `minDigits`, `grouping: false`, `signDisplay`, compact `notation` (no `digits` then),
    `currencyDisplay`, `accounting`, the kind `unit` (`unitDisplay`), the kind `date`, `dateForm`
    as `style`. A percent's `scale: points` is divided by 100 here; hosts never see `scale`.
  - A currency's code (of a number field with a companion code) is the record's companion, else
    the format's, else the client setting `formats.currency.default` (`Env::setting`), else none
    (a fixed number). The same setting is the default of `kn.stat`'s `format` and each `kn.chart`
    measure's (`with_currency_default`, R30, `display::tests::stat_and_chart_take_currency_default`).
  - **Money** (kn-dev spec p10/03 R33–R35; renderer `money`, replaces `currency`). The value is the
    one object `{amount, currency}` (the amount a string with the exponent's digits, no
    `<field>_currency_code`). Display: `built_in` shows it as kind `currency` in the value's own
    currency with the digits of the amount's own fraction (`1200` JPY, `1.234` KWD); in a
    `format`, the value's code replaces the format's `currency` (ignored; the server answers
    `formatMismatch`) and `digits` never go below the amount's, but `notation: compact`, which rounds, takes no floor (`display::formatted`;
    `display::tests::money_digits_from_the_value`). The control value is the parts `{amount,
    currency}` (texts, `fields::AMOUNT`/`CURRENCY`); the control model carries `money`:
    `{fixed, editable, currencies: [{code, symbol, name, exponent}], amount: {step, digits}|null,
    code?}`. A fixed field (`field.money.currency.mode: fixed`) lists its code, not editable; a
    variable one lists the active served `currencies` rows (`Env.currencies`: `code, exponent,
    name, symbol, active`), narrowed by `money.currency.allowed`. The core reads the rows itself
    (`Controller::need_currencies`, `GET /api/currencies`, a shared catalog as `field-types`): asked
    by each block that opens a money field for editing (the form, the inline edit, the draft and
    line grids), once per session, again after a failed read, never in a read-only session. No
    fixture or host feeds them (`models::money_tests`). An inline edit's `editing` carries the same
    `money`.
    `change` refuses digits beyond the exponent as typed (the amount stays); a submit builds the
    wire object, exact to the exponent (`fields::money_from_control`, extra zeros dropped, other
    digits `blocks.check.moneyScale`). `record_list_views` does not treat money as numeric (no
    sums across currencies).
  - The icon is the first true rule's, else a picklist option's own, else `valueIcon: flag`'s
    `flag:<code>` (`flag_of`: an ISO code the icon set lists, any case), else the fixed `icon`.
  - The tone is the first true rule's; a picklist's badges take it. `align: end` sets `numeric`,
    `start` removes it.
  - Rules: `first_rule` compiles each `when` with `core_formula` against
    `record_form::formula_schema` once per session (`CellMemo::rule`, keyed by collection, field
    and expression) and evaluates it in `Env.time_zone` at `Env.now`. A rule that does not
    compile, is not BOOLEAN or fails is false.
  - Narrower places lie over the field's display member by member (`with_display`, R24):
    `kn.record-list`'s list view `columnDisplay`, `kn.record-field`'s `display` prop.
  - `kn.data-table`'s column `format` may be a value format object (`data_table::formatted_cell`,
    memoized by the format's JSON); a value its kind cannot read shows as text.
  - A form control (`record_form::control_of`) of a money, percent or `unit` amount carries
    `affix {start?, end?}` (`display::affix`, R26): a zero formatted by the host's locale in that
    kind, split at its digits, so the symbol sits where the locale puts it. A money field takes its
    fixed code, else the typed one.

  Tests: `display::tests::{no_display_keeps_built_in_output, currency_code_precedence,
  flag_from_string_value, unknown_code_no_icon, flag_from_picklist_value, option_icon_wins,
  rule_compiles_once_per_session, narrower_member_replaces}`,
  `models::data_table::tests::value_format_column`,
  `models::record_form::tests::currency_control_has_affix` (money), fixtures
  `render/models/kn.record-detail.display-rules.json` and `kn.data-table.value-format.json`, the
  bench `list_50_rows_with_rules`.

- **Related and calculated values** (kn-dev spec p8/40, `models/record_values.rs`). A `kn.record-header`,
  `kn.related-record` and `kn.record-list` prop holds a field name, a dotted path through to-one
  references, or `{formula, label, format}`. The record page asks for the paths its blocks name in the
  one record read's `include` (block paths before labels, up to the server's include limits) and reads
  formulas with core-formula over the record and its included rows. An entry whose source is empty,
  hidden or not readable is not drawn. A calculated value's `field` in the render model is
  `formula:<n>`. Tests: `models/record_values/tests.rs`; its fixtures `kn.record-header.paths.json` and
  `kn.related-record.paths.json` are written with `KN_WRITE_RECORD_VALUES_FIXTURES=1`, then recorded
  with `KN_WRITE_CORE_FIXTURES=1`.

- **Reports** (kn-dev spec p11/02; `report.rs`, `models/{report_page,report_share,report_drill,pivot}.rs`).
  Open `{reportPage: {id}}` (the page's session, with `query`) or a component target
  `kn.report-page` with `props.id`. The core reads the report, makes a view of its layout (one source
  of kind `report` per dataset, one input per parameter) and asks `POST /api/report-runs` once for the
  whole page; a change runs 300 ms after the last one, a later change cancels the run before it, and
  its old answer is dropped (R34). `report::block_form` turns a dataset into the shape blocks bind
  (R41): `rows` or `total`. Only values that differ from the report's own start are sent and put in
  the address (`routeQuery`, history `parameters`); a value a parameter refuses is left out and named
  in a notice (R29). A dataset that stopped (R36) puts `report.stopped` on each node that reads it,
  and `report.lines` on the nodes with a period or an "as of"; its button sends `$background`. A 429
  is asked again after 2, 4 and 8 seconds. Every status, action, dialog, the Share dialog and the
  drill drawer are fields of the one `kn.report-page` model. Tests: `report_tests.rs`,
  `models/{report_page,pivot}_tests.rs` (on `models/report_harness.rs`); fixtures
  `render/models/kn.{pivot,report-page}*.json`, their inputs written with
  `KN_WRITE_REPORT_FIXTURES=1 cargo test -p kn-ui-core report`, then recorded with
  `KN_WRITE_CORE_FIXTURES=1`.
- **Asking for reports, summaries, what changed** (kn-dev spec p11/03 R36, R40–R43;
  `models/{report_ask,report_draft,report_summary,report_changed}.rs`). `GET /api/report-options`
  decides what is drawn; a read that fails draws none of it. The `reportPage` target has two more
  forms: `{draft: id}` (`/app/report-drafts/:id`; polls the draft, then opens its `page` in place and
  runs it with `POST /api/report-previews`; every question makes a draft with its own address, so Back
  works) and `{given: {page, result, definition}}` (kn-mcp's `show_report`, no read at open). The
  figures never wait for the words: a run asks for a summary only for the choices the report opens
  with or after `summarize`. `kn.report-ask` is the library's question; it writes the list's empty hint
  to the state entry `hintState` names. The model's words stay text: a figure in a summary is a datum
  the core formats. `read_only.rs` lets exactly two `POST`s leave a read-only session, `COMPUTATIONS`
  (`/api/report-previews`, `/api/report-runs`); `computations_agree` compares the list with kn-mcp's,
  the view app's and core-authz's. Tests: `models/report_ai_tests.rs`, `read_only/tests.rs`.
- **Building a report** (kn-dev spec p11/04 R1, R20): the input `reportDefinition {session, page, definition}`
  gives an open `{reportPage: {given}}` session its next page. The reader's values and the state of blocks
  still there stay; the figures stay, and nothing runs, while the data part is the same. The page's Edit and
  the library's New report are drawn only when the host names the capability `report-builder`; `editWithheld`
  turns Edit off with its reason. Tests `models::report_ai_tests::{definition_input_keeps_the_session,
  no_run_for_a_move}`.
- **A list of a platform type** (kn-dev spec p11/02 R33): `kn.record-list`'s `servedColumns` draw
  attributes the server adds to a row (a name, a choice's words, a time) and are never sorted or
  asked for; a `reference` filter offers the records of a collection and filters by id; `emptyState`
  replaces the empty text (`emptyText`, `emptyHint`). Core list only, and not with `views`. Tests:
  `models/record_list/tests/served_tests.rs`.

## Fixtures and tests

- `tests/render_fixtures.rs`: every `kn-protocol/ui/conformance/render/**` file replayed, each
  step's patches and effects compared, and the tree the patches build compared with
  `UiCore::tree`. The same files run on the WASM (`scripts/ui-core-wasm-proof.mjs`, and
  `@kn/ui-core`'s `conformance.test.ts`) and, later, Swift.
- `admission::tests::view_corpus`: kn-protocol's `view-corpus.v1.json` through admission.
- `egress::tests`: R44's policy, negative on purpose.
- `daterange` tests run `ui/conformance/date-range/`; `routes` runs `ui/conformance/routes/match.json`
  (kn-shell runs the same file through React Router); `rich_text` runs `rich-text-vectors.json`.
- A file with `runners: ["core"]` is core-only: the TS controller has no such model. Record its
  `expect` with `KN_WRITE_CORE_FIXTURES=1` (and `KN_FIXTURE=<path part>` to pick files), then read
  the diff: the recorder writes what the core does, right or wrong.
- `tests/fuzz_handle.rs` (R62): every fixture replayed with seeded mutations of one input; the
  core must not panic. 40 rounds per push; nightly runs the `#[ignore]`d 2,000
  (`KN_FUZZ_ROUNDS`). A failure names the fixture and the seed.
- `benches/core.rs` (R57, R58; p2/45 R45's `map_points`, 2,000 points in 16 ms; kn-dev spec p8/14 R31's `list_50_rows_with_rules`): eight cases at
  the spec's sizes, thresholds enforced, nightly
  (`UI core benches`); timings in `reports/p2-46-ui-core-performance.md`.
  `cargo bench -p kn-ui-core --bench core -- <text>` runs the cases whose name contains the text.
  Every projection of a table draws all its rows, so keep the per-row work (cells, row actions)
  cheap. Every `handle` projects and diffs the whole tree, so a model drawn once per node (a
  `kn.record-field`, a section) borrows what it reads: never clone a schema, a record or a
  definition per node (`record_detail::schema_ref`, `record_ref`; `wide_record_answer` holds it).
- `scripts/ui_core_deps.py` (kn-dev root, R2): `cargo tree -e normal` of `kn-ui-core` and
  `kn-ui-core-wasm` names no `tokio`, `mio`, `socket2`, `hyper`, `reqwest`, `ring`, `openssl*`,
  `rustls`, `getrandom` or `uuid`.

## Commands

```bash
cargo nextest run -p kn-ui-core -p kn-ui-core-ffi -p kn-ui-core-wasm
cargo clippy -p kn-ui-core -p kn-ui-core-ffi -p kn-ui-core-wasm --all-targets
python3 scripts/ui_core_deps.py
cargo bench -p kn-ui-core --bench core                     # release; fails over a threshold
```

## The TS types

`@kn/ui-core`'s types are `@kn/protocol`'s, generated from the schemas
(`kn-protocol/scripts/generate-protocol-types.mjs`): `RenderTree`, `RenderPatch`, `CoreInput`,
`CoreEffect` and one `RenderModel<Key>` per `render-models/` file. A schema change regenerates
them in the same PR; never hand-write a type the schemas define.

## The WASM rebuild

`@kn/ui-core` commits the build (`kn-sdk-web/packages/ui-core/wasm/`), and the committed build is
CI's: Cargo hashes rustc's verbose version, host triple included, into every crate's symbols, so
only a Linux x86_64 build has CI's bytes. After any change to the core or what it depends on, and
before the first push, write both committed builds (this WASM and the MCP view app that inlines
it) as CI builds them, and commit them:

```bash
kn-ui-core/scripts/write-built.sh      # Docker, Node, pnpm; wasm-bindgen 0.2.130 on PATH
```

It runs `build-wasm.sh` in a pinned `linux/amd64` Rust image (`build-wasm-linux.sh`: the toolchain
`rust-toolchain.toml` pins, and wasm-bindgen's release binary, the one CI installs, checked by
SHA-256; a `cargo install`ed wasm-bindgen writes a different `producers` section), runs the
proof, copies the files in when they differ, and rebuilds `@kn/mcp-view`. Bump the image's tag and
digest with `rust-toolchain.toml`, and the wasm-bindgen pin with CI's: the script refuses to run
otherwise. A native build is for trying a change, and its bytes are not CI's:

```bash
kn-ui-core/scripts/build-wasm.sh target/ui-core-wasm      # wasm-bindgen 0.2.130 on PATH
node kn-ui-core/scripts/ui-core-wasm-proof.mjs target/ui-core-wasm "$(git rev-parse HEAD)"
```

Without `write-built.sh`, the first push fails CI's `UI core WASM` job on the stale files; its
`MCP view app` job then builds the view app from that run's WASM, so one run holds both artifacts
to commit:

```bash
gh run download <run> -n ui-core-wasm-<sha> -D kn-sdk-web/packages/ui-core/wasm/
gh run download <run> -n mcp-view-<sha> -D kn-sdk-web/packages/mcp-view/built/
cp kn-sdk-web/packages/mcp-view/built/catalog.json kn-protocol/ui/mcp-view/catalog.json
```

`build-wasm.sh` uses the profile `ui-wasm` (opt-level `z`, fat LTO, one codegen unit) and remaps
the cargo registry path, so no home directory reaches the module. The proof replays the render
fixtures and checks R56's budget (4.5 MiB raw, 1.2 MiB brotli, 40 KiB glue). CI's `UI core WASM`
job fails unless the committed files equal its build.
