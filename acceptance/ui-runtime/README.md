# Declarative view-runtime acceptance — draft P2/29

Craig approved **Q1/Q2/Q3 on 2026-11-03**. The slice is implemented, and the `p2/29` cases pass on a
local all-in-one stack (spec §8). That is not a gate run, so it is not yet evidence that P2/29 is Built. See [the spec](../../specs/p2/29-view-runtime.md) for the settled choices
and independent SPEC security review, closed on 2026-11-03 at
`7e86ef83890fb82eecc1bc40029ec24fef8d8bb9`; runtime proof remains pending. The [security annex](../../specs/p2/29-security-contract.md)
pins proposed current-read/realtime/writer contracts and G01–G20 runtime obligations; these are
not existing passing tests or a new SDK capability already available. All cases use `forSlice('p2/29')`; selecting the slice against an older
stack fails. No mocks, spinner-as-success, mutation retries or missing-env capability skips.

This suite is intentionally outside Phase1 and the CLOSED implemented-platform cohort. Its
PR does not alter any milestone list, frozen discovery snapshot/hash, gate scope or case IDs.
A pull request's CI typechecks and lists it; a passing list does not execute a browser or prove
runtime success. `nightly.yml`'s `UI runtime` jobs run every case on main's images and fail on a case
that fails or skips (`scripts/ui-runtime.sh`, `.claude/docs/ci.md`).

The two signature cases (`controls-input.spec.ts`) show the browser the stack's http store at an https
address (`httpsStore`) and turn the page's CSP off: the client uploads to https origins of
`edge.connect-origins` only, and `compose/minio.yaml` serves http. The file still goes to the real store.
kn-edge's own tests cover the CSP.

```
npm ci
npm run typecheck
npm run list
KN_PHASE=2 KN_SLICES=p2/29 npm test
```

Environment when actually running: `UI_BASE_URL` Edge origin, `UI_TENANT_SLUG`, ordinary author
`API_TOKEN`; `MEMBER_TOKEN` same tenant with API_ACCESS but no VIEW_SETUP/CUSTOMIZE_APPLICATION;
`TENANT_B_API_BASE_URL` (origin plus tenantB slug), `TENANT_B_TOKEN`; `UI_USERNAME/UI_PASSWORD`
and `UI_MEMBER_USERNAME/UI_MEMBER_PASSWORD` for real shell→OIDC form sign-in. Required selected
fixtures fail if absent; these are not feature-probing skips. `UI_SECURE_ORIGINS=1` supports the
existing loopback HTTP secure-context setup. The browser login is ordinary PKCE; auth-secret
capture is reused from the identity suite, HTTP credential transport from shared helpers.
Traces/screenshots are off; run-secret inventory must be enforced by any future gate integration.

Run on a disposable Next candidate with approved P2/29 protocol/catalog/runtime and default
reviewed view-limit settings (12 sources,500 nodes), healthy14 authorization pipeline and no
concurrent fixture metadata writer. The denied-source collection is created by this test and
receives NO member object grant. Owned views are deleted in cleanup; no global/package data is
changed, no direct DB access is used. Cleanup failures fail the case. No arbitrary route
administration is needed: use the proposed seeded `/app/views/:view` resolver.

State entries carry immutable bounded closed schemas plus validated defaults. Source-backed
visibility requires explicit read-only control sources; hidden subtrees start no consumer-data
reads solely for themselves, while declared bounded controls may run to decide visibility.
Consumer visibility dependencies, control→consumer edges and source/enablement cycles are refused.

The tests encode **recommended** JSON:API render/validation endpoints and definition grammar.
Once technical/security review resolves the contract, update schema/corpus and these fixtures
in the same reviewed change before implementation; do not patch fixtures to hide runtime bugs.
Server/browser races, unknown-major rendering, exception boundaries, adapter invocation,
static package view targets and major upgraders additionally require the precise internal and
integration obligations listed in spec§6. Those missing executable fixtures prevent a Built
claim; the initial cases do not stand in for them.

## P2/44 cases

`tests/controls-layout.spec.ts` holds the browser cases of [layout and display
controls](../../specs/p2/44-controls-layout-display.md) (built 2026-11-30): `kn.tabs`,
`kn.accordion`, `kn.card`, `kn.alert`, `kn.stage-path`, `kn.timeline` and `kn.progress` on published
views, each describe `forSlice('p2/44')`. They ran on a local all-in-one stack of the slice's images
(2026-11-30; evidence, not a gate pass): the slice's spec, §9, has the result. They read the environment above, the member's
sign-in included, and make their own collections and views, deleted after the describe.

## P2/45 cases

`tests/controls-input.spec.ts` holds the browser cases of [input and composite
controls](../../specs/p2/45-controls-input-composite.md) (built 2026-11-30):
`kn.toggle-input`, `kn.slider-input`, `kn.tag-input`, `kn.signature-input`, `kn.image`, `kn.map`,
`kn.scan-input`, `kn.wizard`, `kn.split-view` and `kn.dashboard` on published views, each describe
`forSlice('p2/45')`. The signature cases are `forSlice('p6/04')`: they need kn-files, so they run on
a Phase 6 stack (`.claude/docs/stacks.md` → Phase 6 overlays). They read the environment above, the member's sign-in included, and
make their own collection and views, deleted after the describe.

## Draft P2/43 cases

`tests/charts.spec.ts` holds the draft browser cases of [charts, KPI tiles and date
ranges](../../specs/p2/43-chart-stat-date-range.md) (draft, 2026-11-27; not built): `kn.chart`,
`kn.stat` and `kn.date-range-input` on a published view over `aggregate` sources, each describe
`forSlice('p2/43')`. They were written with the spec and have not run. They read the environment
above and make their own collection and views, deleted after the describe.

## Draft P8/09 cases

`tests/metric-source.spec.ts` holds the browser cases of the [metric view source](../../specs/p8/09-metrics.md)
(R18, R19): a `kn.stat` over a `{kind: "metric"}` source shows the metric's value and delta from one
results read, and a metric the member cannot read is that node's error. The describe takes
`forSlice('p8/09')`; the cases were written with the spec and have not run. They read the
environment above, `MEMBER_TOKEN` and the member's sign-in included, and make their own two
collections, metrics and views, deleted after the describe (views first: a published view holds
its metric).

## Draft P2/22, P2/23 and P2/28 cases

The `P8.26` cases ([list selection, mass edit and export](../../specs/p8/26-list-selection-mass-edit-export.md)) are in
`tests/list-selection.spec.ts` (fixtures in `support/selection.ts`): the grid and its keys, no selection action on a record
page, the bar for `RUN_BULK_ACTIONS` holders with one confirmation, a job with a failed row and Retry, and Export. Not yet
typechecked or run (this folder had no `node_modules` and no stack); the over-200 export refusal is the core's unit case.

The `P8.28` cases ([`kn.drawer`](../../specs/p8/28-record-drawer.md)) are in `tests/drawer.spec.ts` (a views list's row choice opens the record
in a drawer, a sheet at compact, Back and deep links, a bad panel, a sort that keeps `panel`, Back with unsaved input, an
unreadable record) and `tests/record-actions.spec.ts` (create related stays on the page). Typechecked, not yet run.

The `P8.29` cases ([`kn.related-record` and the peek](../../specs/p8/29-related-record-peek.md)) are in `tests/related-record.spec.ts`
(a hidden field draws nothing and an unreadable or deleted target draws the same unavailable card; a card and a peek send only
GETs and write nothing about the target; the default record page peeks a reference whose target has key fields and not one
without). Typechecked and listed, not yet run (no stack): the deleted-target case assumes the delete leaves the linkage on the
child (spec E3), and the key-field cases assume a reference's link text is the target's `subject`.

The `P8.40` cases ([the field binder](../../specs/p8/40-field-binder.md)) are in `tests/field-binder.spec.ts` (a hidden field and
an unreadable collection are not offered; an empty, an unreadable and a hidden source all drop the header's entry; the builder
puts a related field in the header and publishes; a list view, a validation rule, a document template and a record trigger store
what was picked). Typechecked and listed, not yet run (no stack). The first case moves the browser member to a new profile with
`VIEW_SETUP` and `CUSTOMIZE_APPLICATION` and no data permission, and moves it back in its cleanup: the admin reads all data, so
nothing can be hidden from it.

The `P8.30` cases ([`kn.record-pager`](../../specs/p8/30-record-queue-pager.md)) are in `tests/record-pager.spec.ts` (an action
takes a record out of the queue and Next shows the one that moved up; Keep leaves an unsaved edit; compact steps in the detail
pane and Back returns to the row). Typechecked and listed, not yet run (no stack).

The `P8.36` cases ([the Workbench's split list](../../specs/p8/36-workbench.md)) are in `tests/split-list.spec.ts` (filter, group and
page beside the record; `row=` in the address; an unreadable id; the unsaved question; an edit still being saved; a record that leaves the list), with one
case each in `tests/list-views.spec.ts` (groups in option order), `tests/charts.spec.ts` (option labels) and
`tests/nested-create.spec.ts` (the summary's line totals). They passed with the other
`list-views`, `charts`, `record-pager`, `nested-create`, `drawer`, `list-selection` and `record-pages` cases on 2026-12-27 (81 of 81).

The `P8.31` cases ([drag to schedule](../../specs/p8/31-drag-to-schedule.md)) are in `tests/drag-schedule.spec.ts` (a
lifecycle board offers no move; an overlapping drop snaps back with the range key's message; Undo; a calendar drop moves
start and end; a long press drags while a swipe scrolls; compact offers Move… only). Typechecked and listed, not yet run
(no stack); the touch case drives the gesture through Chromium's `Input.dispatchTouchEvent`.

The `P8.25` cases ([record notes, tasks and the composer](../../specs/p8/25-record-notes-and-composer.md)) are in
`tests/activity.spec.ts`, `tests/record-actions.spec.ts` and `tests/my-tasks.spec.ts` (fixtures in
`support/entries.ts`). Its attachments case needs kn-files and its store (a Phase 6 stack). Typechecked, not yet run.

`tests/menus.spec.ts`, `tests/themes.spec.ts` and `tests/list-views.spec.ts` are the draft cases of
[menus](../../specs/p2/22-menus.md), [themes and user settings](../../specs/p2/23-themes-user-settings.md)
and [list views](../../specs/p2/28-list-views.md), decisions recorded on 2026-11-06. P2/22's cases are built
except the ones its spec lists as open; its editor case (C7, C15) passed twice on p2/41's seeded
`core.menus.edit` (2026-11-07). P2/23's 14 cases passed on a local all-in-one stack (2026-11-07); its
editor case (`forSlice('p2/41')`) passed twice on p2/41's seeded `core.themes.edit`.
`themes.spec.ts` runs in one worker, in order: its cases share the tenant's `ui.theme.active` and the
member's own values. They are outside the closed cohort like the rest of this suite. `support/config.ts`
holds their helpers.

`tests/list-views.spec.ts` (spec 28, built) passed 21 of 21 on a local all-in-one stack with one worker
(2026-11-07, spec §9). Its `P8.18 relative values in a shared view` case (kn-dev spec p8/18,
`forSlice('p8/18')`) is new with that slice and was not run on a local stack.
Kn-dev spec p8/34 (the route list on the shared core) added `a menu link to another view of the same
list applies it`, `back and forward restore the list` and `a switched mode holds after leaving and
returning, without a reload`; the calendar case now gives the member the `Asia/Tokyo` profile zone,
which the list draws in (p2/43 Q1). On 2026-12-21, on a local all-in-one stack, all passed but
`a second default is refused and names the first`, which also fails with main's shell.

They read the environment above. `UI_NO_LISTVIEWS_TOKEN` is optional: a member without
`MANAGE_LISTVIEWS`; without it the case makes a user on a profile without it (Standard User holds
it). `createCollection`'s fourth argument also grants `MEMBER_TOKEN`'s profile record access. The fixture collections need the record-access
opt-in of `acceptance/support/owned-record-access.ts`. Browser cases change tenant-wide menus and
settings, so those groups run serially, and no other writer may share the tenant.

```
KN_PHASE=2 KN_SLICES=p2/22,p2/23,p2/28 npm test
```

## Run of 2026-12-23

Neither PR CI nor the nightly runs these Playwright cases, so 11 of them had failed on `main` unreported. They pass on a local
all-in-one stack (`compose/overlays/test.yaml`) of images built from the branch that fixed them, with `KN_PHASE=8`, one worker,
and the accounts of `acceptance/gate/fixtures.sh` (admin, a Standard User member, a portal user, tenant B):

- a product bug: `list-views` (a second default is refused), `routes` (a route by keyboard; provenance) and `builder` (the
  stage's toolbar): specs [28](../../specs/p2/28-list-views.md), [33](../../specs/p2/33-routes-navigation.md),
  [35](../../specs/p2/35-view-builder.md) and [p10/09](../../specs/p10/09-wire-ids.md);
- a stale case: `list-views` (a switched mode), `builder` (undo and the unsaved guard; a record page), `related-lists` (opt in),
  `record-pages` (the same write twice), `runtime` (member denied source) and `drawer` (back with unsaved work).

## Routes, record pages and the builder — draft P2/33, P2/34, P2/35

`tests/routes.spec.ts` is spec [33](../../specs/p2/33-routes-navigation.md), which is built; its 19 cases passed on a local all-in-one stack with one worker (2026-11-07, spec §8). R32/R33's generated form, provenance and revert (2026-12-06) rewrote the keyboard case and added three; those four have not run on a stack yet.
`tests/builder.spec.ts` is spec [35](../../specs/p2/35-view-builder.md): 11 of its cases passed on a local all-in-one stack (2026-11-07); R24 (`forSlice('p2/41')`) passed twice on the seeded setup views (2026-11-07). R19's "Add a route" (slice 33) and R16 (slice 34) failed on that stack and stay open (spec 35). `tests/record-pages.spec.ts` is
spec [34](../../specs/p2/34-record-pages-slots.md): 7 of its cases failed on the p2/41 stack (2026-11-07) and in the p2-b11 gate; their test bugs are fixed and await a stack run (spec 34). Their cases use `forSlice`, stay outside Phase 1 and the closed cohort, and CI only
typechecks and lists them. Setup views they name are seeded by p2/41. Selectors and paths are the specs' proposals: the implementer settles
them in the slice's PR. Owned rows go through `support/routing.ts`, because `name()` in
`support/runtime.ts` is not in the `ui-views.name` grammar.

They read the environment above, plus `PORTAL_TOKEN` (a `PORTAL` user's PAT, p2/33 R19),
`MEMBER_PROFILE` (the id of `MEMBER_TOKEN`'s user's profile) and `OTHER_PROFILE` (any other profile's id); a slot assignment names a profile by its name, which the cases read from `/api/profiles/{id}`.

## Admin as views (P2/41)

`tests/admin-as-views.spec.ts` is [spec p2/41](../../specs/p2/41-admin-as-views.md): its 36 cases
passed twice in a row on a local all-in-one stack with one worker (2026-11-07, spec §9). These
cases are the one exception to this suite's API-only rule: a database update is the job under test,
so `support/admin.ts` runs trusted SQL through `psql` on the gate's `PG*` environment, as
`acceptance/authz/` does, on a disposable stack only. They also read `LIMITED_AUTHOR_TOKEN`
(`CUSTOMIZE_APPLICATION` without `MANAGE_USERS`: a Solution Manager user). Every case ends with a reset
of the admin rows; a reset that recreates every setup row takes about 10 s, so `reset()` allows a minute.
The gate's `env.sh` has no `ui-runtime` mapping yet, and `fixtures.sh` makes no limited author: the
local run used its own (spec §9).

## Inventory rows

| Test | Inventory rows | Tags |
|---|---|---|
| `tests/contracts.spec.ts` | `core.ui-meta.page-render` | @p2-29 |
| `tests/runtime.spec.ts` | `core.ui-meta.page-render`, `core.ui-meta.custom-pages-app`, `shell.ui-core` | @p2-29 |
| `tests/menus.spec.ts` | `core.ui-meta.menus`, `core.ui-meta.saved-views-favorites` | @p2-22 |
| `tests/themes.spec.ts` | `core.ui-meta.saved-views-favorites` | @p2-23 |
| `tests/list-views.spec.ts` | `core.ui-meta.list-views`, `core.ui-meta.saved-views-favorites`, `shell.list-view-modes` | @p2-28, @p8-18 |
| `tests/routes.spec.ts` | `shell.routing` | @p2-33 |
| `tests/record-pages.spec.ts` | `core.ui-meta.page-layouts`, `core.ui-meta.layout-tree-api`, `core.ui-meta.layout-assignments`, `core.ui-meta.layout-rules`, `shell.ui-core` | @p2-34, @p8-24, @p8-38 |
| `tests/builder.spec.ts` | `core.ui-meta.page-builder` | @p2-35, @p8-38 |
| `tests/admin-as-views.spec.ts` | — | @p2-41 |
| `tests/charts.spec.ts` | `shell.chart`, `shell.stat`, `shell.date-range-input`, `shell.ui-core` | @p2-43, @p11-04 |
| `tests/money-form.spec.ts` | `core.metadata.money-type` | @p10-03 |
| `tests/metric-source.spec.ts` | `core.query.metrics`, `shell.stat` | @p8-09 |
| `tests/controls-layout.spec.ts` | `shell.tabs`, `shell.accordion`, `shell.card`, `shell.alert`, `shell.stage-path`, `shell.timeline`, `shell.progress`, `shell.ui-core` | @p2-44 |
| `tests/workspace-home.spec.ts` | `shell.end-user-shell`, `core.reports.embedded` | @p8-27, @p8-35, @p11-07 |
| `tests/related-record.spec.ts` | `shell.record-pages` | @p8-29 |
| `tests/field-binder.spec.ts` | `core.ui-meta.page-builder`, `shell.record-pages`, `core.formula.formula-fields` | @p8-40 |
| `tests/record-pager.spec.ts` | `shell.split-view`, `shell.record-pages` | @p8-30 |
| `tests/split-list.spec.ts` | `shell.list-view-modes`, `core.ui-meta.list-views`, `shell.split-view` | @p8-36 |
| `tests/drag-schedule.spec.ts` | `shell.list-view-modes`, `shell.record-pages` | @p8-31 |
| `tests/new-menu.spec.ts` | `shell.end-user-shell` | @p8-27 |
| `tests/notification-bell.spec.ts` | `notify.in-app-notifications` | @p8-27 |
| `tests/profile.spec.ts` | `core.identity-data.self-profile` | @p8-27 |
| `tests/controls-input.spec.ts` | `shell.toggle-input`, `shell.slider-input`, `shell.tag-input`, `shell.signature-input`, `shell.image`, `shell.map`, `shell.scan-input`, `shell.wizard`, `shell.split-view`, `shell.dashboard`, `shell.ui-core` | @p2-45 |
| `tests/report-page.spec.ts` | `core.reports.sharing`, `ui.blocks.pivot`, `analytics.reports` | @p11-02 |
| `tests/report-share.spec.ts` | `core.reports.sharing` | @p11-02 |
| `tests/reports-library.spec.ts` | `core.reports.sharing`, `analytics.reports` | @p11-02 |
| `tests/report-ask.spec.ts` | `core.reports.ai` | @p11-03 |
| `tests/report-summary.spec.ts` | `core.reports.ai` | @p11-03 |
| `tests/report-builder-data.spec.ts` | `core.reports.builder`, `core.reports.versions`, `analytics.reports` | @p11-04 |
| `tests/report-builder-layout.spec.ts` | `core.reports.builder` | @p11-04 |
| `tests/report-files.spec.ts` | `core.reports.files`, `core.reports.builder` | @p11-05 |
| `tests/report-schedule.spec.ts` | `core.reports.schedules`, `core.reports.alerts`, `core.reports.copies` | @p11-06 |
| `tests/report-places.spec.ts` | `core.reports.embedded`, `core.reports.setup`, `core.reports.sharing` | @p11-07 |
