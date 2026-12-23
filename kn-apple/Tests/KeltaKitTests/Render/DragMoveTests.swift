#if os(macOS)
// Drag to schedule on the apple renderer (kn-dev spec p8/31 R1, R9, R21): a drop dispatches
// `move` with only what the surface can change, and the dialog's controls send `moveChange` and
// `moveSearch`. A pointer cannot be driven here, so the tests call what the drop and the drag's end
// call. The core's cases are the `*.move.json` render fixtures. Not pixels.
import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

@MainActor
struct DragMoveTests {
    private final class Sent {
        var events: [String] = []
    }

    private func session(_ sent: Sent) -> RenderSession {
        RenderSession(store: TreeStore(session: "s")) { node, name, payload in
            sent.events.append("\(node) \(name) \(payload?.text ?? "")")
        }
    }

    private func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    @Test func aDropDispatchesMove() throws {
        let sent = Sent()
        let session = session(sent)
        DragMove.lane("r2", "closed", session: session, node: "list")
        DragMove.lane("r2", .null, session: session, node: "list")
        DragMove.day("r2", "2026-03-30", session: session, node: "list")
        #expect(sent.events.count == 3)
        #expect(sent.events[0].hasPrefix("list move "))
        let payloads = try sent.events.map { try json(String($0.dropFirst("list move ".count))) }
        #expect(payloads[0] == ["key": "r2", "to": ["lane": "closed"]])
        #expect(payloads[1] == ["key": "r2", "to": ["lane": .null]])
        #expect(payloads[2] == ["key": "r2", "to": ["day": "2026-03-30"]])
    }

    @Test func aDraggedBarSendsOnlyWhatChanged() {
        let row: JSONValue = ["key": "v1", "lane": "ann", "left": 25]
        // Sideways in its own lane: the new start, never the lane.
        #expect(DragMove.timeline(row: row, travel: 100, axis: 400, over: "ann") == ["key": "v1", "to": ["at": .number(0.5)]])
        // Down to another lane without moving sideways: the lane, never the time.
        #expect(DragMove.timeline(row: row, travel: 3, axis: 400, over: "ben") == ["key": "v1", "to": ["lane": "ben"]])
        // Both, to Unassigned, clamped to the axis.
        #expect(DragMove.timeline(row: row, travel: -300, axis: 400, over: .null) == ["key": "v1", "to": ["lane": .null, "at": 0]])
        // Nothing changed, or dropped outside every lane: nothing is sent.
        #expect(DragMove.timeline(row: row, travel: 3, axis: 400, over: "ann") == nil)
        #expect(DragMove.timeline(row: row, travel: 100, axis: 400, over: nil) == nil)
    }

    @Test func theDialogsControlsSendItsOwnEvents() {
        #expect(MoveDialog.event("change") == "moveChange")
        #expect(MoveDialog.event("search") == "moveSearch")
    }

    @Test func aMovableBarHasItsHandleAndAnotherDoesNot() throws {
        let model = try json(#"""
        {"data":"ready","empty":false,"selectable":true,"moveLabel":"Move…","ticks":[],
         "lanes":[{"key":"ann","label":"Ann","tracks":1},{"key":null,"label":"Unassigned","tracks":1}],
         "rows":[{"key":"v1","label":"Boiler","lane":"ann","track":0,"left":10,"width":20,"movable":true,"selected":false},
                 {"key":"v2","label":"Meter","lane":null,"track":0,"left":50,"width":20,"movable":false,"selected":false}],
         "undo":{"text":"Moved Boiler.","label":"Undo","dismissLabel":"Dismiss"},"error":"Already booked"}
        """#)
        let session = session(Sent())
        let snapshot = AccessibilitySnapshot.of(
            TimelineLanes(model: model, title: "Week", testId: "t", session: session, node: "board")
                .modifier(MoveChrome(model: model, errorKey: "error", session: session, node: "board")),
            size: CGSize(width: 900, height: 400)
        )
        #expect(snapshot.find("t-move-v1")?.label == "Move… Boiler", "\(snapshot)")
        #expect(snapshot.find("t-move-v2") == nil, "\(snapshot)")
        #expect(snapshot.find("move-undo") != nil, "\(snapshot)")
        #expect(snapshot.find("move-error") != nil, "\(snapshot)")
    }
}
#endif
