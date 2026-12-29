# P8.11 — View check gaps: three definitions the validator passes and the runtime cannot draw

> **Status:** ✅ Built ([#949](https://github.com/kelta-io/kn-dev/pull/949), merged 2026-12-03; implementer, 2026-12-03; spec by the extractor, 2026-12-03). Not a security slice by itself: it adds refusals to
> kn-core's `core-views` validator, which is not a security path. It lands in kn-mcp unchanged,
> because kn-mcp's `show_view` runs the same validator (p8/08 R3). It ships with or before
> [p8/10](10-mcp-saved-views.md), whose PR carries it.
> **Repos (directories of the kn-dev monorepo):** `kn-core/` (`crates/core-views`),
> `kn-protocol/` (`schemas/ui/view-corpus.v1.json`), `kn-ui-core/` and `kn-sdk-web/` (the client
> mirrors of the validator, `check.rs` and `check.ts`), `kn-mcp/` (tests only) · **Extractor
> session:** the session that adds this file · **Implementer session:** a different session
> **Reference:** none. The cases come from Claude Desktop against staging, 2026-12-03: three
> `show_view` definitions passed kn-mcp's check, then failed or drew nothing. Every claim about
> kn-dev was checked at `ceb8246e` (`main`).

## 0. Why

A view definition that passes the validator should draw. When it does not, a person sees "No
values" or "This chart could not be loaded". The model that wrote it never sees that, so it cannot
fix it (p8/08 R3's Why). An admin saving the same definition in the builder gets the same silent
failure. Each of the three cases below was a definition that `core_views::validate` passed with
`published: true`:

1. **A `$source` path that misses the result's shape.** A `kn.property-list` `value` bound to
   `{"$source": "person", "path": ["attributes"]}` on a `record` source drew "No values". A source
   binding's path starts at the source's whole result, the JSON:API document (kn-ui-core
   `controller.rs` `resolve_source`, `source_status`), so the path needed `["data", "attributes"]`.
   `binding.rs` `source` checks only that each segment is safe and that the source is declared.
2. **Record blocks outside `kn.record-detail`.** A `kn.record-section` holding a `kn.record-field`
   at the top level of a view passed, and drew nothing. Those blocks read the record of their nearest
   `kn.record-detail` (kn-ui-core `record_page.rs` `detail_of`). `record.rs` checks fields only
   *under* a record block, so outside one nothing checks them at all.
3. **An `aggregate` source with `timeBucket` and no bounded range.** `{"kind": "aggregate",
   "collection": "invoices", "groupBy": ["issued"], "timeBucket": "month", "sumOf": ["totalDue"]}`
   passed. Then the read answered `400 INVALID_QUERY` "timeBucket needs filter[issued][gte] and
   filter[issued][lt]" (p2/43 R3, `core-query` `aggregate.rs:270`). p2/43's API has the rule, but
   its view validator (`definition.rs`, the `timeBucket` check at 425–490) checks only the type of
   the first `groupBy` field. So it is not that kn-mcp's path skips a check: no path makes it.

**Where each rule belongs.** All three go in kn-core's `core-views`, not only in kn-mcp:

- the same definition fails the same way as a saved view;
- kn-mcp already runs `core-views` with `published: true` (p8/08 R3), so it gets the rules with no
  kn-mcp code;
- `view-corpus.v1.json` keeps the server and the client mirrors in step.

kn-mcp adds only tests.

## 1. Scope

Inventory rows: none moves. These are refusals in `ui.views` (p2/29) and `mcp.view-app` (p8/08)
that the rows already promise.

Out of scope:

- A `$state` or `$route` binding that resolves to `null` at run time, so a bounded filter loses a
  bound. The validator cannot know a run-time value; that is the source's error state, as today.
- Path checks past the resource's members. Field names are checked under `attributes` only, and
  `meta` and `included` are left free (R1).
- `kn.data-table` column paths. They are relative to a row, not a source binding, and they were
  fine.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A draft (`published: false`) reports a reference the catalog cannot resolve as a warning; a published view reports it as an error. | `core-views definition.rs:67-76` |
| K2 | A stored published view keeps rendering. The validator runs on save, publish and `ui-view-validations`, never on render. | p2/29 annex §2; `views.rs` `render` |
| K3 | Every corpus case is checked by kn-core's validator. The client mirrors hold the rule, or the case is `serverOnly`. | `view-corpus.v1.json` description |

## 3. Deliberate changes

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **Source paths follow the result's shape.** For a `$source` binding whose source has a fixed shape, `binding.rs` checks the path against that shape. The fixed-shape kinds are `record`, `query`, `aggregate` and `metric`; a `module-route` source's answer is the module's, and stays unchecked. The rules: <ul><li>segment 0 is one of `data`, `included`, `links`, `meta` (JSON:API 1.1 top-level members) or `error` (the read's error, `resolve_source`);</li><li>after `data`: for `record`, `aggregate` and `metric` (one resource), segment 1 is a resource member: `type`, `id`, `attributes`, `relationships`, `links` or `meta`. For `query` (an array), segment 1 is an integer index, and segment 2 is a resource member;</li><li>for `record` and `query`, the segment after `attributes` is a field of the source's collection when the catalog knows the collection. An unknown field is `VIEW_SOURCE_UNRESOLVED` (a reference, so K1 applies).</li></ul> Any other segment is the error `VIEW_SOURCE_PATH_INVALID` at `…/path/<index>`, with a detail naming the members expected there, for example "A record source's result starts with data, meta or error: use [\"data\", \"attributes\", …]". A path that stops early (`["data"]`) is valid. The check needs each declared source's `kind` and `collection`, so `walk.sources` keeps them beside the activation. | yes | The commonest silent failure: the shape is fixed by the source kind, and the path can be checked without data. The detail names the fix, so a model or an admin corrects it on the first retry |
| R2 | **Record blocks need their record.** `kn.record-field`, `kn.record-header` and `kn.related-list` are valid only with a `kn.record-detail` ancestor, through nodes or slots. Elsewhere each is the existing error `VIEW_COMPONENT_PLACEMENT` at the node, "This block shows the record of an enclosing kn.record-detail". `kn.record-control` keeps its rule: outside a `kn.record-form` it is an input (p2/45 R5, `record_page.rs:135`). `kn.record-section` is a container and is not refused itself: a section outside a record page that holds only other blocks still draws them, and the record blocks inside it are refused by this rule. The check runs in `record.rs`'s tree walk, which already knows the enclosing record block. | yes | The blocks have exactly one source of data, so a missing ancestor is always a block that cannot draw. Refusing the section itself would break a section used as a plain container. With p8/10, `kn.record-detail` is drawn in the view app, so a model that wants a record's fields has the block that gives them |
| R3 | **`timeBucket` needs a bounded range.** With a literal or bound `timeBucket`, the source's `filter` must hold, on the first `groupBy` field, a lower bound (`gte` or `gt`) and an upper bound (`lt` or `lte`), each a literal or a binding. Otherwise it is the error `VIEW_SOURCE_INVALID` at `/sources/<name>/filter` (at `/sources/<name>` when there is no `filter`), with the detail "timeBucket needs filter[<field>][gte] and filter[<field>][lt]". That is p2/43 R3's own text, so the view and the API say the same thing. A first `groupBy` member that is a binding, or no `groupBy`, is already its own error. | yes | p2/43 R3 is the API's rule; the view validator knows `groupBy[0]` and `timeBucket`, so it can apply it before a read. The usual fix is a `kn.date-range-input` bound to both ends, as `kn://docs/view-app`'s third example does |
| R4 | **The corpus.** `view-corpus.v1.json` gains, for each rule, a valid case and an invalid case with its pointer: R1 (a record path without `data`, a query path without an index, an unknown attribute, a `module-route` path that stays free, `["data"]` alone); R2 (a top-level `kn.record-field`, a `kn.related-list` inside a top-level section, a field under `kn.record-detail`'s `tabs` slot that stays valid, a section of `kn.stat` tiles that stays valid); R3 (no filter, a lower bound only, both bounds bound to `$state`). kn-ui-core's `check.rs` and `@kn/sdk`'s `check.ts` hold R1 and R3; R2 is `serverOnly` if a mirror cannot walk ancestors. | no | K3: one corpus keeps three checkers in step |
| R5 | **kn-mcp's docs.** `kn://docs/view-app` names the three refusals: a source path starts at `data`; record blocks sit inside `kn.record-detail` (p8/10); a `timeBucket` needs both bounds. Its examples already pass. `the_docs_examples_check` stays green. | yes | The model reads the rule before it writes the definition |

## 4. Not ported

None.

## 5. Open questions

- **Q1. Existing published views that break R1–R3.** They draw nothing or fail today. K2 keeps them
  rendering as they do now, and the next save reports the error. *Recommendation:* no migration. The
  implementer runs the validator over staging's published views once and lists any that fail in
  §10, so their admins can fix them.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `core_views::tests::source_path_follows_the_result_shape` (each kind, each segment position, `module-route` free, the stop-early path), `::source_path_unknown_attribute_is_unresolved` (warning as draft, error published); the R1 corpus cases; `mcp-view.spec.ts › a record path without data is VIEW_INVALID at its segment` | kn-core unit; corpus; black-box |
| R2 | `core_views::tests::record_blocks_need_a_record_detail` (field, header and related list at top level, inside a top-level section, under the detail's slots), `::a_plain_section_stays_valid`; the R2 corpus cases; `mcp-view.spec.ts › a top-level kn.record-field is VIEW_INVALID` | kn-core unit; corpus; black-box |
| R3 | `core_views::tests::time_bucket_needs_both_bounds` (none, lower only, upper only, both literal, both bound); the R3 corpus cases; `mcp-view.spec.ts › an unbounded timeBucket is VIEW_SOURCE_INVALID at its filter`; `acceptance/api/tests/views/validation.spec.ts › an unbounded timeBucket is refused at publish` | kn-core unit; corpus; black-box |
| R4 | `core_views::tests::corpus` (every case), kn-ui-core `check::tests::corpus`, `@kn/sdk` `check.test.ts › corpus` | kn-core, kn-ui-core, kn-sdk-web unit |
| R5 | `kn-mcp view::tests::the_docs_examples_check`, `resources::tests::index_equals_the_files` | kn-mcp unit |
| K1, K2 | the existing `core_views::tests::draft_reports_warnings`; `views.spec.ts › a stored view renders` | kn-core unit; black-box |

## 7. Contracts touched

- `kn-protocol/schemas/ui/view-corpus.v1.json`: the R4 cases.
- `kn-protocol/schemas/ui/view-validation.v1.schema.json`: the diagnostic `code` enum gains
  `VIEW_SOURCE_PATH_INVALID` (R2 reuses `VIEW_COMPONENT_PLACEMENT`); `packages/protocol`'s
  generated types follow.
- `kn-protocol/schemas/ui/view.v1.schema.json`: the `aggregateSource` description names R3's
  bound rule beside its other checker rules.

## 8. Docs to update

- `kn-core/CLAUDE.md`: `core-views`' rules list.
- `kn-mcp/docs/agents/view-app.md` (R5).
- `specs/p2/29-view-runtime.md` and `p2/43-chart-stat-date-range.md`: a line each pointing here
  for the new refusals.
- `specs/p8/README.md`: this row's status.

## 9. Review answers

None yet.

## 10. Implementation notes

Written by the implementer, 2026-12-03.

**Q1, staging.** Q1 has no recorded answer, so it follows its recommendation: no migration. The
three rules were run once over the published `ui-views` of the staging tenant the `kn-mcp`
connector reaches: 195 tenant-provenance views, all published. **None fails.** No view binds a
`record` or `query` source's attribute path, so R1's field check had nothing to judge there. The
packaged views (core's seed and the distribution modules' packages) pass too:
`core_views::tests::seeded_views_are_valid` and a scan of every view definition in the repository.

**Where the code is.** `core-views`: R1 is `binding::result_shape`, run for a declared source once
every segment is safe (`SourceFacts` keeps the source's `kind`); R2 is `record::placement`, a walk
of its own over every node, so a record block inside a top-level `kn.record-form` is refused too;
R3 is `definition::bounded_range`, run when `timeBucket` is a valid unit or a binding and `groupBy`
is well formed. `record_collections` now also names a `record` or `query` source's literal
`collection`, so core-authz's view catalog loads its fields for R1's attribute check (it already
loaded an `aggregate` source's).

**Departures and findings.**

- **kn-ui-core runs core-views itself.** `check.rs` is not a mirror: kn-ui-core's `admission`
  calls `core_views::validate` (p2/46 R3), so R1 and R3 reach it with no code there, and
  `admission::tests::view_corpus` runs the new cases. A consequence for K2: the server's render
  route still never validates, but the client's admission now refuses, as a whole, a stored view
  whose R1 error is outside props (a `visible` or a source input) or that breaks R3. Those parts
  drew nothing before (an unbounded bucket always answered `400`). An R1 error in props and R2
  (`VIEW_COMPONENT_PLACEMENT`, node-local) are left to the node, as before. Q1 found no stored view
  on staging that this reaches. The committed WASM (`@kn/ui-core`'s `wasm/`) and the view app's
  build (`@kn/mcp-view`'s `built/`) are rebuilt for it.
- **`@kn/sdk` `check.ts`** holds R1's shape and R3, and R2 too (it walks ancestors in
  `catalogProblems`), so only R1's unknown-attribute case is `serverOnly`. The test is
  `corpus.test.ts › view-corpus.v1`, not `check.test.ts › corpus`.
- **The corpus** gains 13 cases and the five record-page blocks in its catalog; its `tickets`
  fields (`status`, `amount`, `openedAt`, `dueOn`, `team`) are now the validator fixture's fields
  as well as their types. The case `aggregate-source-time-bucket` gains a bounded range, since it
  had none. kn-protocol's render fixture `models/kn.chart.axes.json` had an unbounded `daily`
  source; it gains one and its effects were re-recorded (`KN_WRITE_CORE_FIXTURES=1`): only the two
  filter parameters of its `_aggregate` request changed.
- **R5.** `kn://docs/view-app`'s first example (a chart by month) had no range, so it did not
  pass: it gains literal bounds. The doc names the three refusals.
- **R1's paths.** `links` and `relationships` stay refused as path segments (p2/29's rule; amended
  by [p8/20](20-reference-id-bindings.md): a path may read a record's reference id), so
  R1's `links` member is never reached. An `aggregate` or `metric` source's attributes are its
  answer's and are never checked against the collection.
- **Test names.** `core_views::tests::corpus` is the existing
  `view_validate_budgets_and_pointer_corpus`. `acceptance/api/tests/views/validation.spec.ts` does
  not exist; the API cases are `acceptance/api/tests/view-check-gaps.spec.ts` (`› an unbounded
  timeBucket is refused at publish` and two validation cases), `forSlice('p8/11')`. The kn-mcp
  unit test is `view::tests::the_view_check_refuses_what_would_draw_nothing`. The kn-mcp black-box cases
  (`mcp-view.spec.ts`) passed on a local all-in-one stack on 2026-12-07 and are in the Phase 8 gate
  list ([p8/08](08-mcp-view-app.md) §10 → The black-box run); the api suite's
  `view-check-gaps.spec.ts` has not run against a stack.
