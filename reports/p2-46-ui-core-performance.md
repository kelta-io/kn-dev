# p2/46 UI core: performance (R57, R58)

Spec [p2/46](../specs/p2/46-ui-core.md) → R57, R58 and the Test map. This file is the method, the
budget, and the timings so far. **The CI runner's timings are not recorded yet:** they come from the
first `nightly / UI core benches` run (`.github/workflows/nightly.yml`, job `ui-core-bench`), which
writes them to its step summary. Copy that table here, with the run's link.

## Method

`kn-ui-core/crates/kn-ui-core/benches/core.rs` (`cargo bench -p kn-ui-core --bench core`, release,
`harness = false`). Each case takes a render fixture of `kn-protocol/ui/conformance/render/`,
scales it to the spec's size, replays it to the measured step and times that step's
`UiCore::handle`. Answers are given at once, so network is excluded. A case reports the best of
15 replays, and fails unless its last patch draws what was asked: no patch, a refused view or an
errored source fails it, so a scaled fixture that went wrong cannot pass by measuring nothing.
A case over its limit fails the run. `KN_BENCH_REPORT=<file>` appends the timings as Markdown rows.

| Case | What is timed | Limit |
|---|---|---|
| `open` | `open`, the watch's ack and the render answer of a 200-node view, to the first tree (R57) | 10 ms |
| `form_change` | a `change` on a 60-field form (R58) | 8 ms |
| `list_load_more` | on a 1,000-row table, the `loadMore` event to its patch, and the 50-row page's answer to its patch; the larger of the two (R58) | 8 ms |
| `refilter` | the answer of a 1,000-row source read, to its patch (R58: what a state write that re-filters costs once its read answers) | 8 ms |
| `tree_expand` | ArrowRight on a tree showing 2,000 rows (ten root pages of 200), with its children's page and their counts answered (R58) | 8 ms |
| `wide_record_answer` | every `http` answer while a record page loads, once the record is in: `kn.record-detail` with 109 `kn.record-field`s in 11 sections and 15 `kn.related-list`s, fields with labels, help text and 30-value picklists (`wide_server`); the slowest single answer (R58) | 8 ms |

The tree is served by a fake server in the bench (`tree_server`): the tree's page size is capped at
200, so ten `#more` pages give the 2,000 visible rows, and a scaled fixture answer could not.

## Timings

A developer machine (Apple M-series, release), 2026-11-29. The CI runner's are pending.

| Case | ms | Limit (ms) |
|---|---|---|
| open: 200 nodes to the first tree (R57) | 2.6 | 10 |
| form_change: a change on a 60-field form (R58) | 0.23 | 8 |
| list_load_more: 50 rows onto 1,000 (R58) | 5.6 (the event; the answer 5.0) | 8 |
| refilter: a 1,000-row source answer (R58) | 3.4 | 8 |
| tree_expand: an expand among 2,000 rows (R58) | 3.7 | 8 |

## What the benches changed

The first run put `list_load_more` at 22.7 ms and `refilter` at 8.6 ms. Three changes in the core
brought them to the numbers above:

- The settle loop projects only the holds and the blocks (`project::project_holds`); the models,
  which are pure reads of the controller, are drawn once, for the patch.
- A source's value reaches the models borrowed (`Controller::source_ref`), not cloned.
- Cell texts are memoized per core (`models::data_table::CellMemo`, by format, zone and raw value),
  so a re-projected table formats only the rows it has not drawn.

**Still open:** `kn.data-table` draws every row, so each patch of a 1,000-row table costs a full
table (about 5 ms here); the event and its page answer together take 10.6 ms. `kn.tree` draws a
window of its rows and does not have this cost. A row window for the data table's model is the
change that would bring the chain under 8 ms.

## The record page's answers (2026-12-02)

A tenant's record page on staging (an assigned view: `kn.record-detail` with 109
`kn.record-field`s, 11 sections and 19 related lists) took 5.5 s to load. Timing the page's
`UiCore.handle` showed each `http` answer costing 101–120 ms of WASM, about 40 of them one after
another, while patching the store and React took 2 ms in all: every related list's rows waited
behind the answers before it. Three copies made the cost grow with the schema's size times the
field count:

- each `kn.record-field` model cloned the detail's props, the collection's schema (three times)
  and the record, and copied the record's document to label its references. The projection now
  borrows them (`record_detail::schema_ref`, `record_ref`; `references_of` reads the record's own
  document) and finds its one field without listing every readable field (`fields::readable_field`);
- `diff_node` copied every old child subtree at each level of the tree; it now borrows them;
- `Controller::top_nodes` copied the whole definition for every projection; it returns a slice.

`wide_record_answer`, developer machine (release): 114.9 ms before, 3.5 ms after. The same page
in the WASM on Node (V8, `opt-level = "z"`): the slowest answer 238.6 ms before, 9.9 ms after;
all the answers after the record 6.6 s before, 0.22 s after. The diff fix also took
`list_load_more` from 5.8 to 3.9 ms here.

## The CI reference (2026-12-24)

First run on the GitHub `ubuntu-latest` runner, R57's reference: `list_load_more` 8.2 ms,
`tree_expand` 8.3 ms and `wide_record_answer` 8.4 ms, each just over 8 ms; the other five passed
(`open` 3.6, `form_change` 1.7, `refilter` 6.3, `map_points` 14.9, `list_50_rows_with_rules` 2.7).
These went:

- an event copied the node it names, its whole model included (a table's every row); it borrows it;
- `kn.record-detail` and `kn.record-header` copied the collection's schema and the record, and each
  `kn.record-field` copied its field's definition twice;
- a tree's visible rows looked each node up three times and its child list twice; now once each;
- every table cell built a memo key, plain text included; only a formatted cell does now.

Developer machine (release), before and after: `list_load_more` 3.7 and 2.6, `tree_expand` 3.9 and 2.4,
`wide_record_answer` 4.3 and 2.8, `refilter` 3.5 and 3.0 ms.

The hosted runners differ: a second run, with `open` unchanged in code, took 5.1 ms for it where the
first took 3.6. Read one run's figures against its own `open`.

## Not measured here

R57's WASM numbers (instantiate in 100 ms, the first tree in 30 ms) and R58's 16 ms WASM bound are
`acceptance/ui-runtime/tests/core-performance.spec.ts` (nightly, Chromium), which is PR 3's.
