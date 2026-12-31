import Foundation
@testable import KeltaKit
import SwiftUI
import Testing

/// Kn-dev spec p8/29 R10–R17 on the apple renderer: the peek model as the core sends it, R12's
/// timing and Escape, and the card read back as an accessibility snapshot.
@MainActor @Suite(.serialized) struct PeekViewTests {
    static let ready = #"""
    {"status":"ready","title":"Manager","value":{"text":"Ada Lovelace","icon":"user"},
     "rows":[{"field":"email","label":"Email","value":{"text":"ada@example.test"}},
             {"field":"phone","label":"Phone","value":{"text":"—","empty":true}}],
     "open":{"route":"core.app.record","params":{"collection":"people","id":"1"}}}
    """#

    static func peek(_ text: String) throws -> PeekModel {
        try #require(PeekModel(try LayoutViewTests.json(text)))
    }

    @Test func thePeekModelIsReadAsTheCoreWroteIt() throws {
        let peek = try Self.peek(Self.ready)
        #expect(peek.status == .ready)
        #expect(peek.text == "Ada Lovelace")
        #expect(peek.rows.map(\.field) == ["email", "phone"])
        #expect(peek.menuOpen != nil)
        let loading = try Self.peek(#"{"status":"loading","title":"Manager"}"#)
        #expect(loading.value == nil && loading.menuOpen == nil && loading.text == "Manager")
        #expect(PeekModel(try LayoutViewTests.json(#"{"status":"bogus"}"#)) == nil)
        #expect(try Self.peek(#"{"status":"empty","title":"Manager"}"#).peekable == false)
    }

    @Test func hoverOpensAfterTheDelayAndClosesAfterBothLeave() async throws {
        let openDelay: Duration = .milliseconds(40), closeDelay: Duration = .milliseconds(20)
        let c = PeekController(openDelay: openDelay, closeDelay: closeDelay)
        defer { c.teardown() }
        var events: [String] = []
        var openedAt: ContinuousClock.Instant?
        var closedAt: ContinuousClock.Instant?
        c.onOpen = { openedAt = .now; events.append("peek") }
        c.onClose = { closedAt = .now; events.append("peekClose") }
        let hoveredAt = ContinuousClock.now
        c.hoverValue(true)
        #expect(!c.isOpen && events.isEmpty)
        // A busy simulator can schedule the controller task late. Wait for its actual
        // callback, and check the minimum delay at the callback itself.
        try #require(await CoreRuntimeTests.until(5) { c.isOpen && openedAt != nil })
        let opened = try #require(openedAt)
        #expect(opened - hoveredAt >= openDelay)
        // Moving onto the card keeps it open; leaving both closes it after the delay.
        c.hoverCard(true); c.hoverValue(false)
        try await Task.sleep(for: .milliseconds(50))
        #expect(c.isOpen && events == ["peek"])
        let leftAt = ContinuousClock.now
        c.hoverCard(false)
        #expect(c.isOpen)
        try #require(await CoreRuntimeTests.until(5) { !c.isOpen && closedAt != nil })
        let closed = try #require(closedAt)
        #expect(closed - leftAt >= closeDelay)
        #expect(events == ["peek", "peekClose"])
    }

    @Test func leavingBeforeTheDelayNeverReadsAndFocusOpensAtOnce() async throws {
        let c = PeekController(openDelay: .milliseconds(40), closeDelay: .milliseconds(20))
        var events: [String] = []
        c.onOpen = { events.append("peek") }
        c.onClose = { events.append("peekClose") }
        c.hoverValue(true); c.hoverValue(false)
        try await Task.sleep(for: .milliseconds(80))
        #expect(events.isEmpty)
        c.focus(true)
        #expect(c.isOpen)
        // Escape closes it without moving focus, and it stays closed while focus stays.
        #expect(c.escape())
        #expect(!c.isOpen && !c.escape())
        c.hoverValue(true)
        try await Task.sleep(for: .milliseconds(80))
        #expect(!c.isOpen)
        #expect(events == ["peek", "peekClose"])
    }

    @Test func onlyOnePeekIsOpen() {
        let a = PeekController(), b = PeekController()
        a.focus(true)
        b.focus(true)
        #expect(!a.isOpen && b.isOpen)
        a.teardown(); b.teardown()
    }

    #if os(macOS)
    @Test func theCardReadsTheTitleValueRowsAndOpen() throws {
        let store = try LayoutViewTests.store([])
        let session = RenderSession(store: store) { _, _, _ in }
        let snapshot = AccessibilitySnapshot.of(
            PeekCard(peek: try Self.peek(Self.ready), session: session, testId: "card").environment(\.renderSession, session),
            size: CGSize(width: 400, height: 400))
        #expect(snapshot.find("card-row-email") != nil, "\(snapshot)")
        #expect(snapshot.find("card-row-phone") != nil)
        #expect(snapshot.find("card-open")?.traits.contains(.button) == true)
    }

    /// R15: a long press's preview is the same card, with no Open button of its own (the menu has it).
    @Test func thePreviewOfALongPressHasNoOpenButton() throws {
        let store = try LayoutViewTests.store([])
        let session = RenderSession(store: store) { _, _, _ in }
        let snapshot = AccessibilitySnapshot.of(
            PeekCard(peek: try Self.peek(Self.ready), session: session, testId: "card", interactive: false)
                .environment(\.renderSession, session), size: CGSize(width: 400, height: 400))
        #expect(snapshot.find("card-row-email") != nil && snapshot.find("card-open") == nil, "\(snapshot)")
    }

    @Test func aLoadingCardIsLabelledAndUnavailableRevealsNothing() throws {
        let store = try LayoutViewTests.store([])
        let session = RenderSession(store: store) { _, _, _ in }
        let loading = AccessibilitySnapshot.of(
            PeekCard(peek: try Self.peek(#"{"status":"loading","title":"Manager"}"#), session: session, testId: "card")
                .environment(\.renderSession, session), size: CGSize(width: 400, height: 400))
        #expect(loading.find("card-loading")?.label == session.copy.text("blocks.relatedRecord.loading"), "\(loading)")
        let gone = AccessibilitySnapshot.of(
            PeekCard(peek: try Self.peek(#"{"status":"unavailable","title":"Manager","value":{"text":"","unavailable":"Unavailable"}}"#),
                     session: session, testId: "card").environment(\.renderSession, session), size: CGSize(width: 400, height: 400))
        #expect(gone.find("card-open") == nil && gone.find("card-row-email") == nil)
    }

    @Test func aHiddenRelatedRecordDrawsNothingAndAReadyChipIsALink() throws {
        let hidden = try LayoutViewTests.store([LayoutViewTests.node("rr", "kn.related-record", props: ["field": "manager"],
            model: try LayoutViewTests.json(#"{"status":"hidden","variant":"card","title":"Manager"}"#))])
        let quiet = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: hidden) { _, _, _ in }))
        #expect(quiet.find("view-node-rr-chip") == nil && quiet.find("view-node-rr") == nil, "\(quiet)")

        let model = #"{"status":"ready","variant":"chip","title":"Manager","peek":\#(Self.ready)}"#
        let store = try LayoutViewTests.store([LayoutViewTests.node("rr", "kn.related-record", props: ["field": "manager"],
            model: try LayoutViewTests.json(model))])
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }))
        #expect(snapshot.find("view-node-rr-chip") != nil, "\(snapshot)")
    }

    /// The shared fixture's last tree, drawn: R16's card from the core's own output.
    @Test func theSharedFixtureDrawsItsCard() throws {
        let store = try #require(try RenderSnapshotTests.lastReadyStore("models/kn.related-record.json"))
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }),
                                                size: CGSize(width: 600, height: 2000))
        let nodes = RenderSnapshotTests.drawn(store).filter { $0.key == "kn.related-record" && $0.model?["status"]?.string == "ready" }
        #expect(!nodes.isEmpty)
        for node in nodes {
            #expect(snapshot.find(node.testId) != nil, "\(node.testId)\n\(snapshot)")
        }
    }
    #endif
}
