# p2/43 charts: performance budget (R36)

Spec [p2/43](../specs/p2/43-chart-stat-date-range.md) → R36. This file is the method, the budget,
and what the build already shows. **The stack measurements are not taken yet:** they come from the
first gate run of `acceptance/ui-runtime/tests/charts.spec.ts` (the request count) and a
time-bucketed `_aggregate` over the dev stack's seed. Copy them here from that run, with its link.

## Budget

| # | Budget | How it is checked | Result |
|---|---|---|---|
| 1 | A line chart of 8 series × 500 points lays out in under 16 ms on the CI runner, as exactly 8 series paths plus the axes. | kn-sdk-web `chart/layout.bench.ts` (`pnpm exec vitest bench --run packages/blocks/src/chart` from `kn-sdk-web/`: line, stacked area and bar, mean under 16 ms) and `layout.test.ts › 8 series × 500 points lay out quickly as exactly 8 paths` | passes locally (2026-11-28); CI runner pending |
| 2 | A bar chart of 500 x values × 8 series draws at most 4,000 bars. | `layout.test.ts › a bar chart of 500 x values × 8 series draws at most 4,000 bars` | passes (exactly 4,000) |
| 3 | A view with one date range, 4 tiles (current and previous sources) and 2 charts makes at most 6 requests on load and on each range change, and none twice. | `charts.spec.ts › a preset reloads every bound source once; refresh refetches` counts the `_aggregate` reads. kn-sdk-web `view-runtime/controller.test.ts › stateInit writes the range before any source starts; one read on load` (no read with the static defaults). | unit: passes. Stack: pending the gate run |
| 4 | A time-bucketed `_aggregate` over 1,000,000 rows and 100 buckets answers within the p2/03 aggregate budget on the dev stack. | One `GROUP BY width_bucket(…)` over bound thresholds (kn-core `docs/query.md` → Time buckets): the bucketing adds no join, no series table and no calendar arithmetic in SQL. | pending a dev-stack measurement |

## What the build shows today

- **No chart library.** `@kn/blocks`' `package.json` names none (`descriptors.test.ts › package.json
  has none`); the chart is inline SVG, its geometry from the `kn-chart` crate in the core's
  WASM (kn-dev spec p11/04 R31; `chart/layout.ts` before).
- **Bounded DOM.** A line or area series is one `path` element at any point count; bars are capped
  by `maxPoints` (default 500, at most 1,000) × `maxSeries` (default 8, at most 12).
