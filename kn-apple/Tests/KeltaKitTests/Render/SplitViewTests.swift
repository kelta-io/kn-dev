// `kn.split-view` and `kn.record-pager` (kn-dev spec p8/30 R11, R17, R18) on the pager's render
// fixture: compact shows one pane with Back, wide both, and the keys are the model's.
#if os(macOS)
import Foundation
import Testing
@testable import KeltaKit

@MainActor
struct SplitViewTests {
    private static func snapshot(width: CGFloat) throws -> AccessibilityNode {
        let store = try #require(try RenderSnapshotTests.lastReadyStore("models/kn.record-pager.json"))
        return AccessibilitySnapshot.of(
            RootContent(session: RenderSession(store: store) { _, _, _ in }),
            size: CGSize(width: width, height: 1200)
        )
    }

    @Test func compactCollapsesToTheDetailWithBack() throws {
        let compact = try Self.snapshot(width: 390)
        #expect(compact.find("kn-split-view-back") != nil, "\(compact)")
        #expect(compact.find("kn-record-pager-next") != nil, "\(compact)")
        #expect(compact.find("kn-split-view-primary") == nil, "\(compact)")
    }

    @Test func wideShowsBothPanes() throws {
        let wide = try Self.snapshot(width: 1024)
        #expect(wide.find("kn-split-view-primary") != nil, "\(wide)")
        #expect(wide.find("kn-split-view-detail") != nil, "\(wide)")
        #expect(wide.find("kn-split-view-back") == nil, "\(wide)")
        #expect(wide.find("kn-record-pager-position")?.label == "2 of 5", "\(wide)")
    }

    @Test func aTypedKeyIsThePagersOnlyWhileItsButtonIsOn() {
        let model: JSONValue = [
            "keys": ["next": "j", "previous": "k"],
            "next": ["disabled": false], "previous": ["disabled": true],
        ]
        #expect(pagerEvent(for: "j", model: model) == "next")
        #expect(pagerEvent(for: "J", model: model) == "next")
        #expect(pagerEvent(for: "k", model: model) == nil)
        #expect(pagerEvent(for: "x", model: model) == nil)
    }
}
#endif
