# p8/02 trees on Apple: performance budget (R43)

Spec [p8/02](../specs/p8/02-renderer-apple.md) R43 holds the apple renderer to p2/42 R27's budget
on the 10,000-node seed. This file is the method and the numbers measured so far.

## Seed

The fixture workspace (`kn-apple/Sources/KeltaKitTesting/FixtureWorkspace.swift`, debug only)
seeds the hierarchy `work`: 100 `sections` of 100 `topics` each, 10,100 rows in all. The tree's
level page is 50 rows (`pageSize: 50`), so the root level opens on 50 sections and a "Show more" row.

## Budget

| # | Budget | How it is checked | Result |
|---|---|---|---|
| 1 | The root level paints within 300 ms of the view's data. | `UITests/TreePerformanceTests.swift › testTheRootLevelOfThe10000NodeSeedPaintsWithin300ms`: `XCTOSSignpostMetric` over the `TreeSignpost.root` interval (subsystem `kn.renderer`, category `tree`), from the tree's loading state to its first rows on screen, 5 iterations, the tree opened afresh each time. | iPhone 17 simulator (iOS 27.2), Apple-silicon Mac, 2026-11-29: average 4 ms, values 8.3, 4.1, 3.2, 3.1, 3.1 ms. iPad Air 11-inch (M4) simulator, same Mac and day: average 4 ms, values 4.1, 4.2, 3.6, 3.6, 4.1 ms. Passes. |
| 2 | Each expand makes at most two requests: the child page and its counts. | `TreePerformanceTests › testExpandMakesAtMostTwoRequests` (the fixture's request count, `debug-requests`, before and after one expand) and `KeltaKitTests › FixtureWorkspaceTests › everySmokeRouteRendersThroughTheCore` (the same count, through the core). | Both pass. |

## Notes

- XCTest keeps no baseline for the metric, so the test does not fail itself on 300 ms. The bound is
  read off this file. Record new numbers here when the tree's views change.
- The interval covers the SwiftUI side only: the core's read of the level and its row window are
  timed by kn-ui-core's own budget ([p2/46 report](p2-46-ui-core-performance.md)).
- A simulator on a fast Mac is not a device. The device-class run is still to come, with R62's live
  stack nightly (spec p8/02 §7, "What PR 2b moved").
