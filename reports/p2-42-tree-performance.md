# p2/42 trees: performance budget (R27)

Spec [p2/42](../specs/p2/42-tree.md) → Test map → Performance budget. This file is the method, the
budget, and what the build already shows. **The stack measurements are not taken yet:** they come
from the first gate run of `acceptance/ui/tests/tree/scale.spec.ts`. That case writes its timings
to its Playwright annotations (`root-paint-ms`, `dom-rows`). Copy them here from that run, with its
link.

## Budget

| # | Budget | How it is checked | Result |
|---|---|---|---|
| 1 | The root level paints within 300 ms of the view's data on the dev stack. | `scale.spec.ts`: the time from the root read's response to the first row on screen (`root-paint-ms`). | pending the gate run |
| 2 | Each expand makes at most two requests: the child page and its counts. | kn-sdk-web `Tree.test.tsx` (one read per child level, one `_aggregate` per child read) and `render.spec.ts` (the expand's list reads). `scale.spec.ts`: each "Show more" is exactly one list request. | kn-sdk-web unit: passes. Stack: pending the gate run |
| 3 | Search makes at most one request per level, plus one `ancestorsOf` per hit level batch. | `search.spec.ts`: one `icontains` read per search field of the hit's level, then the path reads. | pending the gate run |

## Seed

The spec's seed is three levels, 10,000 nodes, and a recursive level 12 deep. `scale.spec.ts`
seeds 10,000 root nodes of one recursive level with one bulk job (spec p6/09), the case that stresses
the row window. It skips until p6/09 lands. The 12-deep path is the API suite's depth case
(`acceptance/api/tests/hierarchy.spec.ts › past max-depth the walk is truncated`).

## What the build shows today

- **Bounded DOM (R18).** kn-sdk-web `Tree.test.tsx › pages a level and draws only the rows in view (R17, R18)`: of 120
  loaded rows, at most 30 are in the DOM (rows of 32 px, overscan 10).
- **Bundle.** `kn.tree` and `kn.tree-select` load lazily, from the view registry and
  `FieldControl`. With them, kn-shell's end-user graph is 976,210 of the 1,001,287-byte B5 budget
  (`pnpm run build`, 2026-11-27). Loaded eagerly it was 1,026,055, over the budget.
