# P8.35 — View composition gaps

> **Status:** 🟡 Built, in review
> **Repos:** kn-dev (kn-protocol, kn-core, kn-ui-core, kn-sdk-web, kn-shell, kn-apple, acceptance)
> **Reference:** none; these are gaps in Kelta Next's own slices (p2/29, p2/33, p8/27, p8/33, p9/08).

## 1. Scope

Inventory rows: `core.ui-meta.page-render`, `shell.end-user-shell`, `core.ui-meta.page-builder`.

Four gaps met while composing a workspace's pages from configuration alone. A view could not read
a collection whose name has a hyphen. The caller's home route was honoured only right after
sign-in. The shipped home drew its section titles twice and touched the screen's edge. And any view
whose author forgot `kn.page` touched it too. All are fixed generically; nothing is a tenant's.

## 2. Behavior

| # | Rule | Built on |
|---|---|---|
| R1 | A view source's `collection` (`query`, `record` and `aggregate`) is a **collection name**, not a field name: `^[a-z][a-z0-9_-]*$`, 1 to 100 characters, and neither `links` nor `relationships`. This is the union of what a package (`core-model` `is_collection_name`: hyphens) and a tenant (`core-metadata` `name_error`: hyphens and `_`, at most 63) may name a collection, so every collection that can exist can be read. Prototype words (`constructor`, `prototype`) are allowed: a collection may have one and the name is never a property key. Anything else is `VIEW_SOURCE_INVALID` at `/sources/<name>/collection`. Whether the collection exists and the caller may read it stays the reference check's and the server's answer. Field names keep their own grammar. Every check agrees: the schema, the config type schema a config plan enforces, `check.ts` and core-views. Before, the schema and `check.ts` refused a hyphen (so a plan answered `422 TREE_INVALID` and the builder an error), while core-views, and so `POST /api/ui-views`, took any non-empty string. | p2/29, p8/11 |
| R2 | **The workspace root.** `/{slug}/` opens the caller's home (R3) in place of its history entry. A `/` row that redirects is followed only when the caller has no home; a `/` row that draws a page is that page. A caller whose table has no `/` row (a portal user's) gets the home there too, and not-found when there is none. | p2/33 R2, p9/08 R12 |
| R3 | **One home route for every link.** The brand, the not-found page's link and the bundle-unavailable page's link open the route the manifest's `home` ends at after its redirects. A `home` that is absent from the table, loops, or ends at a path with parameters is passed over. The fallback is `core.app.home`, then no link: today's behaviour. `/{slug}/auth/home` is unchanged. | p5/10 C15, p9/08 R12 |
| R4 | **The seeded home** (`core.home`) is one `kn.page` that holds the page header and the four parts. Each title is drawn once, by the block it belongs to: `kn.inbox`, `kn.recent-items`, `kn.favorites` and the limited `kn.record-list` (its `title`, "Waiting on me") title themselves, so none sits in a titled `kn.section`. | p8/27 R2 |
| R5 | **The shipped templates** follow the same two rules. `core.templates.work-queue` is a `kn.page` with a `kn.page-header` ("Work queue", the optional New button in its `actions`) over the split view; its drawer stays beside the page. `core.templates.record-summary` already does: `kn.record-detail` draws its own page frame. Views already filled from the template do not change. | p8/33 R17, R18 |
| R6 | **The other seeded app and portal pages** follow R4's two rules. `core.portal.home`, `core.approvals.inbox` and `core.inbox` are one `kn.page` that holds the page header and the blocks. `core.bulk-jobs.list` and `core.bulk-jobs.new` are one block each, a `kn.record-list` and a `kn.record-form`, with no page header: both blocks draw their own page frame and the page's heading (as every other seeded list and form page does), so a header above them said the same thing twice. The list keeps its title message; the form's heading is its own, "New" and the collection's name. | p5/10 C15, p3/12 C12, p6/09 C17, p8/27 R16 |
| R7 | **A page has its margins by default.** A view opened as a page puts each run of consecutive top-level nodes that do not frame themselves inside one implicit `kn.page`, so no page touches the screen's edge. See below. | p2/46 R25, R37; p2/09 |

### R7. The default page frame

- **Where.** In the shared core, when it builds the render tree, so the web and the Apple app draw
  the same tree. The stored definition does not change, and there is no data step: a view saved
  without a `kn.page` gets the frame when it is next drawn.
- **Which sessions.** The host says so: `open` takes `page: true` (`core-input.v1`). kn-shell sets it
  for a route's view, for the view of a `list.page`, `detail.page` or `form.page` assignment that
  stands in for the page, for the default record page and the standard list and form pages; the
  Apple app for every screen; the builder's preview for its draft, so the author sees the page the
  user gets. Every other opening is a part of something else and leaves it out: a slot item's view,
  the record pane of a tree page (already inside that page's margins) and the MCP view app. A
  session of area `setup` ignores it: the setup chrome is its frame.
- **Which components frame themselves.** Data, not a list in code: `component.v1` has `framesPage`.
  `kn.page`, `kn.record-detail`, `kn.record-form` and `kn.record-list` set it. It is a column of the
  `components` collection (`frames_page`) and a member of every compiled catalog. A change to it
  alone does not move the component's `version`: a placed node's contract is the same.
- **Runs.** Runs are read from the definition, not from what shows at the moment, so a frame and its
  id (`$page.<the run's first node id>`) stay while nodes in it show and hide, and nothing remounts.
  A run in which nothing shows has no frame. The frame's `testId` is `view-frame-<the same id>`, never
  `view-node-…`: the builder's stage, and any host, takes those for nodes the author can select.
- **Dialogs.** A `kn.drawer` and any target of an `openDialog` action are drawn beside the frames and
  end no run.
- **A self-framing block that is not ready** (loading its guard, refused props, an unsupported
  version) draws only a placeholder or a notice, with no margins of its own. It gets a frame until
  it is ready.
- **No `kn.page` in the caller's catalog,** or none for the renderer: no frame. The nodes are drawn as
  before.
- **Titles are not the core's business.** A title drawn twice stays an authoring matter (R4–R6).

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Retargeting the seeded row `core.root` no longer chooses the home of a caller whose manifest has one. A tenant sets `ui.home.route`, or retargets `core.app` or `core.app.home`. | yes | Two answers to "where is home" is the gap. The setting is scoped (tenant, node, profile) and checked for the caller; the row is neither. Nothing is in production. |
| C2 | A publish whose source names a collection that cannot exist (`Visits.all`) is refused with `VIEW_SOURCE_INVALID`. It was stored, and failed at the read. The schema also refuses an upper-case name, which the field grammar allowed. | yes | The refusal comes at authoring, and is the same on every path. |
| C3 | The messages `core.home.notifications`, `core.home.recent` and `core.home.favorites` are gone. | no | Only the dropped sections used them. |
| C4 | The message `core.bulkJobs.new.title` is gone, and the new bulk job page's heading is "New Bulk jobs", the form's. | yes | The form titles itself (R6), and it has no title prop. |

| C5 | A view without a `kn.page` that opens as a page is inset. It touched the screen's edge. | yes | R7. No page wants its content against the edge, and an author should not have to know the block that prevents it. |
| C6 | `framesPage` is a plain boolean, with no "unless `limit`" for `kn.record-list`. | no | A limited list draws the same page frame as a full one, on the web; a condition would describe a difference that does not exist. |
| C7 | The host says that a view is the page. The core does not infer it from the address (`target.query`) it already gets. | no | The builder's preview is a page with no address, and a `detail.page` view that replaces a route's view has none either. Two facts, two members. |

On the Apple app every screen already pads its root and `kn.page` adds only spacing, so R7 changes no
margin there; the tree is the same as the web's. The implicit frame is layout only: it is no
accessibility element, because SwiftUI lets a container of one element take that element's place.

## 4. Not in this slice

Nothing left over. R6's views were a follow-up of the first PR.

## 5. Open questions

None.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, C2 | the corpus cases `source-collection-*` of `view-corpus.v1.json`, run by core-views, kn-ui-core, `@kn/blocks` and kn-protocol's schema check | unit |
| R1 | `view-source-names.spec.ts › a view with a query, a record and an aggregate source on a hyphenated collection publishes`; `› a config plan takes the same view`; `› a name no collection can have is refused at its pointer` | `acceptance/api/tests/` |
| R2, R3, C1 | `src/router/build.test.tsx › the home links` (six cases) | kn-shell unit |
| R2, R3 | `workspace-home.spec.ts › the root, the brand and not-found open the home route` | `acceptance/ui-runtime/tests/` |
| R4, R5, R6 | `core_views::tests::the_home_and_the_templates_title_once_inside_a_page` | kn-core unit |
| R4 | `workspace-home.spec.ts › the home titles each part once` | `acceptance/ui-runtime/tests/` |
| R6 | `workspace-home.spec.ts › the seeded app pages title once and keep the margin` | `acceptance/ui-runtime/tests/` |
| R7 | the fixtures `render/open/page-frame-{bare,own,mix,part,setup}.json`, replayed by the Rust, WASM and Swift runners | `kn-protocol/ui/conformance/` |
| R7 | `page_frame.rs › every_seeded_page_is_inset_once`: every seeded app and portal page, as seeded and with its `kn.page` taken away | kn-ui-core |
| R7 | `src/pages/ViewPage.test.tsx › the default page frame`: which hosts open a page | kn-shell unit |
| R7 | `workspace-home.spec.ts › a view without a page frame gets the page's margins` | `acceptance/ui-runtime/tests/` |
| R5 | `view_template::tests::shipped_templates_fill_and_admit`, `…::conformance` (`template/shipped.json`) | kn-ui-core unit |

The black-box cases of R1–R4 ran on local all-in-one stacks on 2026-12-23 (evidence, not a gate
run): all pass on this slice's images. On `main`'s images the plan, refusal, home and link cases
fail, which are the gaps; the publish case already passed there.

R6 and the corrected cases of p8/27 (home, empty sections) and p8/33 (both templates, the record
page) ran on a local all-in-one stack of R6's image on 2026-12-23 and pass, as do p3/12's inbox
cases and p6/09's seeded views case. `core.portal.home` was checked by the unit test only.

R7's case ran on 2026-12-23 on a local stack with this slice's shell and an API image from before
R6 and the migration, and passes at 1280 and 390 px. The runtime, routes, record page, drawer,
builder, list and related list suites ran there too: the cases that failed for a reason other than
a missing fixture token fail the same way on the shell without R7, except the builder's stage case,
which found the frame's test id and passes since that was changed.

## 7. Contracts touched

`schemas/ui/view.v1.schema.json` (`$defs/collectionName`), its copy inside
`schemas/config/types/ui-views.v1.schema.json`, `schemas/ui/view-corpus.v1.json`,
`ui/conformance/template/shipped.json`, `schemas/ui/component.v1.schema.json` (`framesPage`),
`schemas/ui/core-input.v1.schema.json` (`open.page`), `schemas/ui/render-tree.v1.schema.json` (the
`$page.` node ids), `schemas/ui/render-fixture.v1.schema.json`, and the generated types and
`components` schemas. kn-core's migration `0433` adds `component.frames_page`.

**Security paths:** the committed MCP view app and its catalog are rebuilt, because they inline the
UI core, and R7 touches the Apple app. The PR waits for review.

## 8. Docs to update

`kn-shell/CLAUDE.md` (the home), `kn-core/docs/ui-routes.md`, p1/11, p2/33 R2, p8/27 R2, p8/33 R17,
p9/08 R12, `kn-ui-core/CLAUDE.md` (open options, R7), `kn-core/docs/system-collections.md`, the three inventory rows, `acceptance/api/README.md`, `acceptance/ui-runtime/README.md`.
