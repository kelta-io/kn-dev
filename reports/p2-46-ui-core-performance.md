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

## Not measured here

R57's WASM numbers (instantiate in 100 ms, the first tree in 30 ms) and R58's 16 ms WASM bound are
`acceptance/ui-runtime/tests/core-performance.spec.ts` (nightly, Chromium), which is PR 3's.
