#if os(macOS)
// `kn.chart` 1.4.0 and `kn.text` on the apple renderer (kn-dev spec p11/04 R26-R33), on the core's own
// render fixtures: which kind is drawn, what stands on what, what a press sends, and that the words
// an assistive client gets hold the shares and the reference line.
import Accessibility
import AppKit
import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

/// Clicks a point of a view, as a pointer does; `at` is from its top left.
@MainActor
enum Clicking {
    /// The tests' app is not the active one: its windows' first click counts.
    private final class FirstMouse<Content: View>: NSHostingView<Content> {
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    }

    static func click<V: View>(_ at: CGPoint, in view: V, size: CGSize) {
        let host = FirstMouse(rootView: view.frame(width: size.width, height: size.height, alignment: .topLeading))
        host.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        window.orderFrontRegardless()
        host.layoutSubtreeIfNeeded()
        host.display()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        defer {
            window.orderOut(nil)
            window.contentView = nil
        }
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            guard let event = NSEvent.mouseEvent(
                with: type, location: CGPoint(x: at.x, y: size.height - at.y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0
            ) else { continue }
            window.sendEvent(event)
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        }
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
    }
}

@MainActor @Suite struct ChartViewTests {
    private static let size = CGSize(width: 800, height: 600)

    private func node(_ id: String) throws -> NodeRecord {
        try #require(try ReportViewTests.store("kn.chart.kinds").node(id))
    }

    private func chart(_ id: String, _ change: [String: JSONValue] = [:]) throws -> ChartModel {
        let node = try node(id)
        let model = try #require(node.model?.object)
        return ChartModel(.object(model.merging(change) { _, new in new }), props: node.props, copy: RendererCopy())
    }

    private func figure(_ chart: ChartModel, _ sent: Sent, symbols: Bool? = nil) -> some View {
        VStack(alignment: .leading) {
            ChartFigure(
                chart: chart, title: "A chart", height: 240, testId: "kn-chart", copy: RendererCopy(), chooses: true,
                send: { sent.send("chart", $0, $1) }, symbols: symbols
            )
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func snapshot(_ chart: ChartModel) -> AccessibilityNode {
        AccessibilitySnapshot.of(figure(chart, Sent()), size: Self.size)
    }

    private func points(_ series: AXDataSeriesDescriptor) -> [Double] { series.dataPoints.compactMap { $0.yValue?.__number } }

    // MARK: What is drawn

    @Test func theModelSaysWhichKindIsDrawn() throws {
        #expect(try chart("share").kind == .share)
        #expect(try chart("scatter").kind == .scatter)
        #expect(try chart("target").kind == .line)
        // Asked for a share of two series: bars, with the reason under them (R27).
        let instead = try chart("instead")
        #expect(try node("instead").props["kind"]?.string == "share")
        #expect(instead.kind == .bar)
        #expect(snapshot(instead).find("kn-chart-instead")?.label == "Drawn as bars: a share shows one series.")
    }

    @Test func aPercentStackFillsEachColumn() throws {
        let percent = try chart("percent")
        #expect(percent.stack == .percent)
        for x in percent.xTexts.indices {
            let top = percent.marks.filter { $0.x == x }.map(\.to).max() ?? 0
            #expect(abs(top - 1) < 1e-9)
        }
        #expect(percent.marks.first == ChartModel.Mark(series: 0, x: 0, from: 0, to: 0.6, run: 0))
        // The value, then its part, in the words the core gave.
        #expect(percent.text(0, at: 0).hasSuffix("(\(percent.series[0].shares[0] ?? "?"))"))
        #expect(percent.up(height: 208).range == 0 ... 1)
    }

    /// As the web's geometry: below zero a stack grows downwards, and a percent counts no sign.
    @Test func valuesBelowZeroStackDownwards() {
        func chart(_ stacked: JSONValue) -> ChartModel {
            ChartModel([
                "data": "ready", "kind": "bar", "stacked": stacked, "hidden": ["c"], "xValues": [["text": "One"]],
                "series": [["id": "a", "values": [30]], ["id": "b", "values": [-10]], ["id": "c", "values": [100]], ["id": "d", "values": [10]]],
            ], copy: RendererCopy())
        }
        #expect(chart(true).marks.map { [$0.from, $0.to] } == [[0, 30], [0, -10], [30, 40]])
        #expect(chart("percent").marks.map { [$0.from, $0.to] } == [[0, 0.6], [0, -0.2], [0.6, 0.8]])
        #expect(chart(false).marks.map { [$0.from, $0.to] } == [[0, 30], [0, -10], [0, 10]])
    }

    @Test func aMissingValueBreaksALine() {
        let line = ChartModel([
            "data": "ready", "kind": "line", "stacked": false, "xValues": [["text": "1"], ["text": "2"], ["text": "3"], ["text": "4"], ["text": "5"]],
            "series": [["id": "a", "values": [1, 2, nil, 4, nil]]],
        ], copy: RendererCopy())
        #expect(line.marks.map(\.run) == [0, 0, 1])
        #expect(line.marks.map(\.alone) == [false, false, true])
    }

    @Test func theTicksAreTheCoresForTheRoom() throws {
        let scatter = try chart("scatter")
        #expect(scatter.up(height: 208).ticks.map(\.value) == [0, 20, 40, 60, 80, 100])
        #expect(scatter.acrossScale(width: 300).range == 0 ... 3)
        let many = ChartModel(["kind": "line", "xValues": .array((0 ..< 10).map { ["text": .string("\($0)")] }), "xAxis": ["steps": [[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], [0, 5]]]], copy: RendererCopy())
        #expect(many.xTicks(width: 720).count == 10)
        #expect(many.xTicks(width: 300) == [0, 5])
        let none = ChartModel(["kind": "line", "xValues": .array((0 ..< 10).map { ["text": .string("\($0)")] })], copy: RendererCopy())
        #expect(none.xTicks(width: 300) == [0, 3, 6, 9])
    }

    // MARK: Words

    @Test func aShareNamesEveryPartAndItsTotal() throws {
        let share = try chart("share")
        let drawn = snapshot(share)
        #expect(ReportViewTests.labels(drawn, "kn-chart-part") == share.parts.map { "\($0.name), \($0.percent), \($0.text)" }, "\(drawn)")
        #expect(share.parts.map(\.name) == ["Open", "Closed", "On hold"])
        #expect(drawn.find("kn-chart-plot")?.label == share.summary, "\(drawn)")
        // The rest is one part, named by the renderer, and stands for no record set.
        let two: JSONValue = [
            ["xIndex": 0, "label": nil, "text": "6", "percent": "60%", "share": .number(0.6), "other": false],
            ["xIndex": nil, "label": nil, "text": "4", "percent": "40%", "share": .number(0.4), "other": true],
        ]
        let rest = try chart("share", ["share": ["total": "10", "parts": two]])
        #expect(rest.parts.map(\.name) == ["(empty)", "Other"])
        let parts = snapshot(rest).flattened.filter { $0.identifier == "kn-chart-part" }
        #expect(parts.map { $0.traits.contains(.button) } == [true, false])
    }

    @Test func theReferenceLineIsSaid() throws {
        let target = try chart("target")
        let line = try #require(target.reference)
        #expect(line.name == "Target")
        #expect(target.summary.hasSuffix(". Target: \(line.text)"))
        #expect(snapshot(target).find("kn-chart-plot")?.label == target.summary)
        // Sideways bars say it under them, and an average without a name has the renderer's word.
        let average = try chart("average")
        #expect(snapshot(average).find("kn-chart-reference")?.label == "Average: \(average.reference?.text ?? "")")
        let table = AccessibilitySnapshot.of(ChartTable(chart: average, testId: "kn-chart"), size: Self.size)
        #expect(table.flattened.contains { $0.label == "Average" }, "\(table)")
    }

    @Test func aScatterNamesItsTwoValues() throws {
        let scatter = try chart("scatter")
        #expect(snapshot(scatter).find("kn-chart-axes")?.label == "Across: Count. Up: Amount.")
        #expect(scatter.said(at: 1) == "Open: Count \(scatter.across?.texts[1] ?? ""), Amount \(scatter.series[1].texts[1]), b")
    }

    /// The audio graph's data (R29, R30): the shares and the reference line are in it.
    @Test func theDescriptionHoldsSharesAndTheReferenceLine() throws {
        let share = try chart("share").descriptor(title: "Share")
        #expect(share.series.count == 1)
        #expect(points(share.series[0]) == [0.5, 0.3, 0.2])
        #expect(share.series[0].dataPoints.first?.label?.hasPrefix("Open, ") == true)
        let target = try chart("target").descriptor(title: "Target")
        #expect(target.series.map(\.isContinuous) == [true, true])
        #expect(target.series.last?.name?.hasPrefix("Target: ") == true)
        #expect(points(try #require(target.series.last)) == [4, 4, 4])
        let scatter = try chart("scatter").descriptor(title: "Scatter")
        #expect(scatter.series.map(\.name) == ["a", "b"])
        #expect(scatter.series[0].dataPoints.compactMap { $0.xValue.__number } == [3, 3, 1])
        #expect(points(try chart("percent").descriptor(title: "Percent").series[1]).map { ($0 * 10).rounded() } == [4, 5])
    }

    @Test func seriesDifferByMoreThanColour() {
        #expect(Set((0 ..< 8).map { ChartCue.line($0).dash }).count == 8)
        let box = CGRect(x: 0, y: 0, width: 10, height: 10)
        #expect(Set((0 ..< 8).map { ChartCue.symbol($0).path(in: box).description }).count == 8)
    }

    // MARK: Pressing

    @Test func aPressedBarOpensItsRecords() throws {
        let sent = Sent()
        // Without axis words the plot is as wide as the view: the middle band's first bar.
        let bars = try chart("instead", ["drill": true, "yScales": [["count": 5, "min": 0, "max": 3, "ticks": []]]])
        Clicking.click(CGPoint(x: 340, y: 200), in: figure(bars, sent), size: Self.size)
        #expect(sent.events == [["node": "chart", "name": "drill", "payload": ["x": 1, "series": "s0"]]])
    }

    @Test func aPressedPointOpensItsRecords() throws {
        let sent = Sent()
        let scatter = try chart("scatter", [
            "drill": true, "xScales": [["count": 8, "min": 0, "max": 3, "ticks": []]], "yScales": [["count": 5, "min": 0, "max": 100, "ticks": []]],
        ])
        // Two thirds across and two fifths up; then a place with no point near.
        for at in [CGPoint(x: 529, y: 168), CGPoint(x: 400, y: 80)] { Clicking.click(at, in: figure(scatter, sent), size: Self.size) }
        #expect(sent.events == [["node": "chart", "name": "drill", "payload": ["x": 1, "series": "s1"]]])
    }

    @Test func aPressedPartOpensItsRecords() throws {
        let sent = Sent()
        let share = try chart("share", ["drill": true])
        #expect(Pressing.press("kn-chart-part", at: 1, in: figure(share, sent), size: Self.size))
        // Half the ring is the first part: its right side.
        Clicking.click(CGPoint(x: 220, y: 120), in: figure(share, sent), size: Self.size)
        #expect(sent.events.map { $0["payload"] } == [["x": 1], ["x": 0]])
    }

    /// Without `drill`, a press sends the key, as before.
    @Test func elsewhereAPressSelects() throws {
        let sent = Sent()
        #expect(Pressing.press("kn-chart-part", in: figure(try chart("share"), sent), size: Self.size))
        Clicking.click(CGPoint(x: 400, y: 8), in: figure(try chart("average"), sent), size: Self.size)
        #expect(sent.events.map { $0["name"] } == ["select", "select"])
        #expect(sent.events.map { $0["payload"] } == [["key": "open"], ["key": "open"]])
    }

    @Test func aPressFallsOnABarsStripOfItsBand() throws {
        let apart = try chart("instead")
        #expect(apart.series(pressed: 0, band: 0.3, value: 99) == "s0")
        #expect(apart.series(pressed: 0, band: 0.7, value: 0) == "s1")
        #expect(apart.series(pressed: 0, band: 0.05, value: 1) == nil)
        // No bar there: the whole x value.
        #expect(apart.series(pressed: 1, band: 0.7, value: 0) == nil)
        let stacked = try chart("percent")
        #expect(stacked.series(pressed: 0, band: 0.5, value: 0.3) == "s0")
        #expect(stacked.series(pressed: 0, band: 0.5, value: 0.9) == "s1")
        #expect(try chart("target").series(pressed: 0, band: 0.5, value: 1) == nil)
    }

    @Test func theRingsTurnStartsAtItsTop() throws {
        #expect(ChartRing.turn(CGPoint(x: 100, y: 5), side: 200) == 0)
        #expect(ChartRing.turn(CGPoint(x: 195, y: 100), side: 200) == 0.25)
        #expect(ChartRing.turn(CGPoint(x: 5, y: 100), side: 200) == 0.75)
        #expect(ChartRing.turn(CGPoint(x: 100, y: 100), side: 200) == nil)
        let share = try chart("share")
        #expect(share.part(at: 0.25)?.name == "Open")
        #expect(share.part(at: 0.75)?.name == "Closed")
        #expect(share.part(at: 0.9)?.name == "On hold")
    }

    @Test func theKeysMoveTheCursor() {
        #expect(ChartStop.moved(nil, .rightArrow, count: 3, rows: false) == 0)
        #expect(ChartStop.moved(2, .rightArrow, count: 3, rows: false) == 2)
        #expect(ChartStop.moved(1, .leftArrow, count: 3, rows: false) == 0)
        #expect(ChartStop.moved(1, .downArrow, count: 3, rows: false) == nil)
        #expect(ChartStop.moved(1, .downArrow, count: 3, rows: true) == 2)
        #expect(ChartStop.moved(1, .end, count: 3, rows: false) == 2)
        #expect(ChartStop.moved(nil, .home, count: 0, rows: false) == nil)
    }

    // MARK: kn.text (R33)

    @Test func theAuthorsWordsAreDrawnWithTheirLinks() throws {
        let store = try ReportViewTests.store("kn.text")
        let drawn = AccessibilitySnapshot.of(RootContent(session: Sent().session(store)), size: Self.size)
        #expect(drawn.find("view-node-words") != nil, "\(drawn)")
        #expect(drawn.flattened.contains { $0.label == "What this shows" && $0.traits.contains(.header) }, "\(drawn)")
        #expect(drawn.flattened.contains { $0.label?.contains("this year") == true }, "\(drawn)")
        #expect(drawn.flattened.contains { $0.label == "Won" }, "\(drawn)")
        #expect(drawn.flattened.contains { $0.label == "Terms" && $0.traits.contains(.link) }, "\(drawn)")
        // A document the core refused is not in the model, and nothing is drawn.
        let none = AccessibilitySnapshot.of(ComponentViews.table["kn.text"]?.draw(NodeRecord(id: "t", members: ["model": [:]], slots: [:]), Sent().session(store)), size: Self.size)
        #expect(none.children.isEmpty, "\(none)")
    }
}
#endif
