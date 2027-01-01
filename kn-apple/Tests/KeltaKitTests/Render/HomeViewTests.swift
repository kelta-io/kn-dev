#if os(macOS)
// Home's report cards on the apple renderer (kn-dev spec p11/07 R9, R10, R23), on models as
// `render-models/kn.home-reports.v1` writes them: each card's report is a session of its own.
import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

/// Opens the sessions a place asks for, without a core: what was opened, closed, and what is in it.
@MainActor
final class Nest {
    var opened: [JSONValue] = []
    var closed = 0
    var root: JSONValue
    let sent = Sent()

    init(_ root: JSONValue) { self.root = root }

    func open(_ target: JSONValue) -> NestedView? {
        opened.append(target)
        let store = TreeStore(session: "n\(opened.count)")
        guard (try? store.reset(["generation": "1", "view": nil, "root": root])) != nil else { return nil }
        return NestedView(session: sent.session(store), resize: { _ in }, close: { [self] in closed += 1 })
    }

    /// A report on another page, as the core draws it: no head, a line under it.
    static func report(_ text: String) -> JSONValue {
        [
            "id": "$root", "kind": "root", "status": "ready",
            "slots": ["children": [[
                "id": "report-page", "kind": "component", "key": "kn.report-page", "status": "ready", "props": [:], "slots": [:],
                "model": [
                    "title": .string(text), "busy": false, "compact": false, "actions": [], "notices": [],
                    "parameters": ["label": "Filters", "open": false, "items": []],
                    "embed": [
                        "status": "ready", "updated": "Updated 9:00", "lines": ["2 rows are hidden"],
                        "open": [
                            "label": "Open report", "name": "Open report: Sales",
                            "link": ["route": "core.app.report", "params": ["id": "r1"]],
                        ],
                    ],
                ],
            ]]],
        ]
    }

    static let gone: JSONValue = [
        "id": "$root", "kind": "root", "status": "error", "error": ["code": "VIEW_NOT_FOUND", "retryable": false], "slots": [:],
    ]
    static let failed: JSONValue = [
        "id": "$root", "kind": "root", "status": "error", "error": ["code": "VIEW_UNAVAILABLE", "retryable": true], "slots": [:],
    ]

    /// A node with a model, drawn by `view` with this nest.
    static func node(_ key: String, _ model: JSONValue) throws -> NodeRecord {
        let store = TreeStore(session: "s")
        try store.reset([
            "generation": "1", "view": nil,
            "root": [
                "id": "$root", "kind": "root", "status": "ready",
                "slots": ["children": [[
                    "id": "place", "kind": "component", "key": .string(key), "status": "ready", "props": [:], "slots": [:], "model": model,
                ]]],
            ],
        ])
        return try #require(store.node("place"))
    }

    func session(_ outer: Sent, follow: @escaping @MainActor (JSONValue) -> Void = { _ in }) -> RenderSession {
        RenderSession(store: TreeStore(session: "s"), copy: RendererCopy(), follow: follow, nest: { [self] in open($0) }) {
            outer.send($0, $1, $2)
        }
    }
}

@MainActor @Suite(.serialized) struct HomeViewTests {
    private static func card(_ key: String, gone: Bool = false) -> JSONValue {
        [
            "key": .string(key), "gone": .bool(gone), "title": .string(gone ? "No longer available" : "Sales \(key)"),
            "target": gone ? nil : ["reportPage": ["embed": ["id": .string(key), "parameters": [:], "compact": true]]],
            "generation": 0, "menuLabel": "More",
            "menu": gone ? [["key": "remove", "label": "Remove"]] : [["key": "refresh", "label": "Refresh"], ["key": "remove", "label": "Remove"]],
        ]
    }

    private static func model(_ cards: [JSONValue], add: JSONValue = ["label": "Add a report", "disabled": nil]) -> JSONValue {
        [
            "status": "ready", "title": "Your reports", "cards": .array(cards), "add": add, "picker": nil, "problem": nil, "said": "",
            "errorText": nil, "retryLabel": nil,
        ]
    }

    private let size = CGSize(width: 800, height: 900)

    @Test func eachCardIsASessionOfItsOwn() throws {
        let nest = Nest(Nest.report("Sales"))
        let node = try Nest.node("kn.home-reports", Self.model([Self.card("a"), Self.card("b")]))
        let snapshot = AccessibilitySnapshot.of(HomeReportsNode(node: node, session: nest.session(Sent())), size: size)
        #expect(snapshot.flattened.filter { $0.identifier == "kn-home-report" }.count == 2, "\(snapshot)")
        #expect(Set(nest.opened.compactMap { $0["reportPage"]?["embed"]?["id"]?.string }) == ["a", "b"])
        #expect(snapshot.find("kn-report-updated")?.label == "Updated 9:00")
    }

    @Test func aCardThatIsGoneOnlyLeaves() throws {
        let nest = Nest(Nest.report("Sales"))
        let node = try Nest.node("kn.home-reports", Self.model([Self.card("a", gone: true)]))
        let snapshot = AccessibilitySnapshot.of(HomeReportsNode(node: node, session: nest.session(Sent())), size: size)
        #expect(snapshot.find("kn-home-report-gone") != nil, "\(snapshot)")
        #expect(snapshot.find("kn-home-report-menu") != nil)
        #expect(nest.opened.isEmpty)
        // Unshared after the list was read: the card stays, to be taken away.
        let lost = try Nest.node("kn.home-reports", Self.model([Self.card("a")]))
        let drawn = AccessibilitySnapshot.of(HomeReportsNode(node: lost, session: Nest(Nest.gone).session(Sent())), size: size)
        #expect(drawn.find("kn-home-report-gone") != nil, "\(drawn)")
        #expect(drawn.find("kn-home-report-menu") != nil)
        #expect(!drawn.flattened.contains { $0.label == "Sales a" })
    }

    @Test func addIsPressedOrSaysWhyNot() throws {
        let nest = Nest(Nest.report("Sales")), sent = Sent()
        let node = try Nest.node("kn.home-reports", Self.model([]))
        #expect(Pressing.press("kn-home-reports-add", in: HomeReportsNode(node: node, session: nest.session(sent))))
        #expect(sent.events == [["node": "place", "name": "add", "payload": nil]])
        let full = try Nest.node("kn.home-reports", Self.model([], add: ["label": "Add a report", "disabled": "Six at most"]))
        let snapshot = AccessibilitySnapshot.of(HomeReportsNode(node: full, session: nest.session(Sent())), size: size)
        #expect(snapshot.flattened.contains { $0.label == "Six at most" }, "\(snapshot)")
    }

    @Test func aReportIsChosenFromTheList() throws {
        let sent = Sent()
        let picker: JSONValue = [
            "title": "Add a report", "label": "Search reports", "text": "", "status": "ready", "message": nil,
            "items": [["key": "a", "label": "Sales", "owner": "Ada"]],
        ]
        let view = ReportChoices(picker: picker) { sent.send("place", $0, $1) }
        #expect(AccessibilitySnapshot.of(view).find("kn-home-reports-search-input")?.label == "Search reports")
        #expect(Pressing.press("kn-home-reports-choice", in: view))
        #expect(sent.events == [["node": "place", "name": "choose", "payload": ["key": "a"]]])
    }

    @Test func aReportFarBelowTheScreenWaits() throws {
        let nest = Nest(Nest.report("Sales"))
        let node = try Nest.node("kn.home-reports", Self.model([Self.card("a")]))
        func page(_ above: CGFloat) -> some View {
            ScrollView { VStack { Color.clear.frame(height: above); HomeReportsNode(node: node, session: nest.session(Sent())) } }
        }
        _ = AccessibilitySnapshot.of(page(5000), size: size)
        #expect(nest.opened.isEmpty)
        _ = AccessibilitySnapshot.of(page(100), size: size)
        #expect(nest.opened.count == 1)
    }

    @Test func nothingToShowDrawsNothing() throws {
        let node = try Nest.node("kn.home-reports", ["status": "hidden"])
        let snapshot = AccessibilitySnapshot.of(HomeReportsNode(node: node, session: Nest(Nest.gone).session(Sent())))
        #expect(snapshot.find("kn-home-reports") == nil)
    }
}
#endif
