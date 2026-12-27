#if os(macOS)
import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

/// Kn-dev spec p8/36 parts C–E on Apple, drawn from the core's own fixtures (R47): the split
/// list's rows, the approval strip, a stat's caption, horizontal bars and the form's side column.
@MainActor
struct WorkbenchViewsTests {
    private func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    /// The fixture replayed until `shown`, then drawn.
    private func drawn(_ fixture: String, until shown: (TreeStore) -> Bool = { _ in false }) throws -> (TreeStore, AccessibilityNode) {
        let store = try #require(try RenderSnapshotTests.lastReadyStore("models/\(fixture).json", until: shown))
        return (store, AccessibilitySnapshot.of(
            RootContent(session: RenderSession(store: store) { _, _, _ in }), size: CGSize(width: 1200, height: 2400)
        ))
    }

    @Test func theSplitListDrawsItsRowsBesideTheRecord() throws {
        let (_, snapshot) = try drawn("kn.record-list.split") { store in
            RenderSnapshotTests.drawn(store).contains { $0.key == "kn.record-detail" && $0.model?["status"]?.string == "ready" }
        }
        #expect(snapshot.find("split-list") != nil, "\(snapshot)")
        #expect(snapshot.find("split-row-0") != nil, "\(snapshot)")
        #expect(snapshot.find("kn-split-view-detail") != nil, "\(snapshot)")
    }

    /// R31, R32: what waits, who asked and why; Apple has no approval actions, so no buttons.
    @Test func theApprovalStripHasNoButtons() throws {
        let strip = try json(#"{"label":"Waiting for approval","step":"Review","asked":"Asked by A. Person","comment":"Needed","locked":false,"actions":[{"key":"core.approvals.approve","tone":"primary"}]}"#)
        let snapshot = AccessibilitySnapshot.of(ApprovalStrip(approval: strip), size: CGSize(width: 600, height: 300))
        #expect(snapshot.find("record-approval-asked")?.label == "Asked by A. Person", "\(snapshot)")
        #expect(snapshot.find("record-approval-comment")?.label == "Needed", "\(snapshot)")
        #expect(!snapshot.flattened.contains { $0.traits.contains(.button) }, "\(snapshot)")
        let (_, page) = try drawn("kn.record-detail.approval-strip") { store in
            RenderSnapshotTests.drawn(store).contains { $0.model?["approval"]?.object != nil }
        }
        #expect(page.find("record-approval") != nil, "\(page)")
    }

    /// R34: the name is the label, the value, the delta and the caption.
    @Test func aStatNamesItsCaption() throws {
        let (store, snapshot) = try drawn("kn.stat.caption")
        let captions = RenderSnapshotTests.drawn(store).filter { $0.key == "kn.stat" }.compactMap { $0.props["caption"]?.string }
        let caption = try #require(captions.first)
        #expect(snapshot.flattened.contains { $0.label?.hasSuffix(caption) == true }, "\(snapshot)")
    }

    /// R39: fractions of the core's exact domain; stacked bars lie end to end, negatives below zero.
    @Test func horizontalBarsFollowTheDomain() throws {
        let model = try json(#"{"domain":{"min":-10,"max":30},"hidden":[],"series":[{"id":"a","values":[10,-10],"texts":["10","-10"]},{"id":"b","values":[20,null],"texts":["20",""]}]}"#)
        let apart = HorizontalBars.bars(model, at: 0, stacked: false)
        #expect(apart.map(\.start) == [0.25, 0.25])
        #expect(apart.map(\.size) == [0.25, 0.5])
        let stacked = HorizontalBars.bars(model, at: 0, stacked: true)
        #expect(stacked.map(\.start) == [0.25, 0.5])
        #expect(HorizontalBars.bars(model, at: 1, stacked: true) == [.init(series: 0, start: 0, size: 0.25, text: "-10")])
        let (_, snapshot) = try drawn("kn.chart.horizontal")
        #expect(snapshot.find("kn-chart-plot") != nil, "\(snapshot)")
    }

    /// R42, R43, R45: the summary beside the fields, and one Save, pinned under the form.
    @Test func theFormHasItsSummaryAndOneSave() throws {
        let (_, snapshot) = try drawn("kn.record-form.summary")
        #expect(snapshot.find("form-summary-card") != nil, "\(snapshot)")
        #expect(snapshot.flattened.filter { $0.identifier == "save-button" }.count == 1, "\(snapshot)")
    }
}
#endif
