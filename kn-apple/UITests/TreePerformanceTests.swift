// R43's budget on the 10,000-node seed (kn-dev spec p8/02 R43, p2/42 R27): the fixture
// workspace seeds 100 sections of 100 topics. The root level's paint is the signpost interval
// `TreeSignpost.root` (from the tree's loading state to its first rows on screen), measured with
// `XCTOSSignpostMetric` and recorded in `reports/p8-02-tree-performance.md`; XCTest keeps no
// budget of its own for a metric, so the 300 ms bound is read off that report (nightly on a
// device-class simulator). An expand is counted through the fixture's request log
// (`debug-requests`).
import XCTest

final class TreePerformanceTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    func testTheRootLevelOfThe10000NodeSeedPaintsWithin300ms() {
        let app = Smoke.start()
        let metric = XCTOSSignpostMetric(subsystem: "kn.renderer", category: "tree", name: "root")
        let options = XCTMeasureOptions()
        options.iterationCount = 5
        options.invocationOptions = [.manuallyStart, .manuallyStop]
        measure(metrics: [metric], options: options) {
            startMeasuring()
            Smoke.openMenuLink(app, "work")
            XCTAssertTrue(Smoke.element(app, "tree-node-section/section-001").waitForExistence(timeout: Flow.screenTimeout))
            stopMeasuring()
            // Back out of the tree, so the next iteration opens it afresh: a split view's sidebar
            // opens home; a compact window's tab pops its stack to the menu.
            let home = Smoke.element(app, "nav-home")
            if home.exists, home.isHittable {
                Flow.tap(home)
                XCTAssertTrue(Smoke.element(app, "home-title").waitForExistence(timeout: Flow.screenTimeout))
            } else {
                Flow.tap(app.navigationBars.buttons.element(boundBy: 0))
                XCTAssertTrue(Smoke.element(app, "nav-link-work").waitForExistence(timeout: Flow.screenTimeout))
            }
        }
    }

    /// p2/42 R27: expanding a node reads its children and their counts, two requests at most.
    @MainActor
    func testExpandMakesAtMostTwoRequests() {
        let app = Smoke.start()
        Smoke.openMenuLink(app, "work")
        XCTAssertTrue(Smoke.element(app, "tree-node-section/section-001").waitForExistence(timeout: Flow.screenTimeout))
        let count = Smoke.element(app, "debug-requests")
        XCTAssertTrue(count.waitForExistence(timeout: Flow.screenTimeout))
        // Settled: the count stays put for a second.
        var before = Int(Flow.text(count)) ?? -1
        for _ in 0 ..< 20 {
            Thread.sleep(forTimeInterval: 0.5)
            let now = Int(Flow.text(count)) ?? -1
            if now == before { break }
            before = now
        }
        Flow.tap(Smoke.element(app, "tree-toggle-section/section-001"))
        XCTAssertTrue(Smoke.element(app, "tree-node-topic/topic-001-001").waitForExistence(timeout: Flow.screenTimeout))
        Thread.sleep(forTimeInterval: 1)
        let after = Int(Flow.text(count)) ?? -1
        XCTAssertGreaterThan(after, before)
        XCTAssertLessThanOrEqual(after - before, 2, "an expand made \(after - before) requests")
    }
}
