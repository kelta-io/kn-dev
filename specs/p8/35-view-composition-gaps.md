# P8.35 — View composition gaps

> **Status:** 🟡 Built, in review
> **Repos:** kn-dev (kn-protocol, kn-core, kn-ui-core, kn-sdk-web, kn-shell, acceptance)
> **Reference:** none; these are gaps in Kelta Next's own slices (p2/29, p2/33, p8/27, p8/33, p9/08).

## 1. Scope

Inventory rows: `core.ui-meta.page-render`, `shell.end-user-shell`, `core.ui-meta.page-builder`.

Three gaps met while composing a workspace's pages from configuration alone. A view could not read
a collection whose name has a hyphen. The caller's home route was honoured only right after
sign-in. The shipped home drew its section titles twice and touched the screen's edge. All three
are fixed generically; nothing is a tenant's.

## 2. Behavior

| # | Rule | Built on |
|---|---|---|
| R1 | A view source's `collection` (`query`, `record` and `aggregate`) is a **collection name**, not a field name: `^[a-z][a-z0-9_-]*$`, 1 to 100 characters, and neither `links` nor `relationships`. This is the union of what a package (`core-model` `is_collection_name`: hyphens) and a tenant (`core-metadata` `name_error`: hyphens and `_`, at most 63) may name a collection, so every collection that can exist can be read. Prototype words (`constructor`, `prototype`) are allowed: a collection may have one and the name is never a property key. Anything else is `VIEW_SOURCE_INVALID` at `/sources/<name>/collection`. Whether the collection exists and the caller may read it stays the reference check's and the server's answer. Field names keep their own grammar. Every check agrees: the schema, the config type schema a config plan enforces, `check.ts` and core-views. Before, the schema and `check.ts` refused a hyphen (so a plan answered `422 TREE_INVALID` and the builder an error), while core-views, and so `POST /api/ui-views`, took any non-empty string. | p2/29, p8/11 |
| R2 | **The workspace root.** `/{slug}/` opens the caller's home (R3) in place of its history entry. A `/` row that redirects is followed only when the caller has no home; a `/` row that draws a page is that page. A caller whose table has no `/` row (a portal user's) gets the home there too, and not-found when there is none. | p2/33 R2, p9/08 R12 |
| R3 | **One home route for every link.** The brand, the not-found page's link and the bundle-unavailable page's link open the route the manifest's `home` ends at after its redirects. A `home` that is absent from the table, loops, or ends at a path with parameters is passed over. The fallback is `core.app.home`, then no link: today's behaviour. `/{slug}/auth/home` is unchanged. | p5/10 C15, p9/08 R12 |
| R4 | **The seeded home** (`core.home`) is one `kn.page` that holds the page header and the four parts. Each title is drawn once, by the block it belongs to: `kn.inbox`, `kn.recent-items`, `kn.favorites` and the limited `kn.record-list` (its `title`, "Waiting on me") title themselves, so none sits in a titled `kn.section`. | p8/27 R2 |
| R5 | **The shipped templates** follow the same two rules. `core.templates.work-queue` is a `kn.page` with a `kn.page-header` ("Work queue", the optional New button in its `actions`) over the split view; its drawer stays beside the page. `core.templates.record-summary` already does: `kn.record-detail` draws its own page frame. Views already filled from the template do not change. | p8/33 R17, R18 |
| R6 | **The other seeded app and portal pages** follow R4's two rules. `core.portal.home`, `core.approvals.inbox` and `core.inbox` are one `kn.page` that holds the page header and the blocks. `core.bulk-jobs.list` and `core.bulk-jobs.new` are one block each, a `kn.record-list` and a `kn.record-form`, with no page header: both blocks draw their own page frame and the page's heading (as every other seeded list and form page does), so a header above them said the same thing twice. The list keeps its title message; the form's heading is its own, "New" and the collection's name. | p5/10 C15, p3/12 C12, p6/09 C17, p8/27 R16 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Retargeting the seeded row `core.root` no longer chooses the home of a caller whose manifest has one. A tenant sets `ui.home.route`, or retargets `core.app` or `core.app.home`. | yes | Two answers to "where is home" is the gap. The setting is scoped (tenant, node, profile) and checked for the caller; the row is neither. Nothing is in production. |
| C2 | A publish whose source names a collection that cannot exist (`Visits.all`) is refused with `VIEW_SOURCE_INVALID`. It was stored, and failed at the read. The schema also refuses an upper-case name, which the field grammar allowed. | yes | The refusal comes at authoring, and is the same on every path. |
| C3 | The messages `core.home.notifications`, `core.home.recent` and `core.home.favorites` are gone. | no | Only the dropped sections used them. |
| C4 | The message `core.bulkJobs.new.title` is gone, and the new bulk job page's heading is "New Bulk jobs", the form's. | yes | The form titles itself (R6), and it has no title prop. |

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
| R5 | `view_template::tests::shipped_templates_fill_and_admit`, `…::conformance` (`template/shipped.json`) | kn-ui-core unit |

The black-box cases of R1–R4 ran on local all-in-one stacks on 2026-12-23 (evidence, not a gate
run): all pass on this slice's images. On `main`'s images the plan, refusal, home and link cases
fail, which are the gaps; the publish case already passed there.

R6 and the corrected cases of p8/27 (home, empty sections) and p8/33 (both templates, the record
page) ran on a local all-in-one stack of R6's image on 2026-12-23 and pass, as do p3/12's inbox
cases and p6/09's seeded views case. `core.portal.home` was checked by the unit test only.

## 7. Contracts touched

`schemas/ui/view.v1.schema.json` (`$defs/collectionName`), its copy inside
`schemas/config/types/ui-views.v1.schema.json`, `schemas/ui/view-corpus.v1.json`,
`ui/conformance/template/shipped.json`, and the generated types.

**Security paths:** the committed MCP view app and its catalog are rebuilt, because they inline the
UI core. The PR waits for review.

## 8. Docs to update

`kn-shell/CLAUDE.md` (the home), `kn-core/docs/ui-routes.md`, p1/11, p2/33 R2, p8/27 R2, p8/33 R17,
p9/08 R12, the three inventory rows, `acceptance/api/README.md`, `acceptance/ui-runtime/README.md`.
