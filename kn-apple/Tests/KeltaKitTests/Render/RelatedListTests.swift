import Foundation
import Testing
@testable import KeltaKit

/// Kn-dev spec p8/15 R25: the apple line grid sends only the model's events. The sheet, the swipe
/// and edit mode call `LineGridIntents`; these tests drive it on models shaped as the core's
/// fixtures record them (`kn.related-list.edit.json`, `.nested.json`, `.reorder.json`).
@MainActor
struct RelatedListTests {
    private final class Sent {
        var events: [(String, JSONValue?)] = []
        var last: (String, JSONValue?)? { events.last }
    }

    private func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    private func intents(_ model: JSONValue, _ sent: Sent) -> LineGridIntents {
        LineGridIntents(model: model) { name, payload in sent.events.append((name, payload)) }
    }

    private func grid(_ rows: String) throws -> JSONValue {
        try json(##"""
        {"status":"ready","title":"Quote lines",
         "columns":[{"field":"name","label":"Name","editable":true},{"field":"total","label":"Total"},
                    {"field":"quantity","label":"Quantity","editable":true}],
         "add":{"label":"Add","under":false},"reorder":{"available":true},
         "labels":{"save":"Save","cancel":"Cancel"},
         "rows":\##(rows)}
        """##)
    }

    @Test func aRowOpensItsEditorSheetAndSaves() throws {
        let sent = Sent()
        let closed = try grid(#"""
        [{"key":"l1","link":null,"cells":[{"text":"Widget A"},{"text":"20"},{"text":"2"}],"notApplicable":["name"]},
         {"key":"l2","link":null,"cells":[{"text":"Widget B"},{"text":"10"},{"text":"1"}]}]
        """#)
        let grid = intents(closed, sent)
        #expect(LineGridIntents.isGrid(closed))
        #expect(grid.editingRow == nil)
        // A tap opens the row's first editable cell; a field that does not apply is skipped.
        #expect(grid.open(closed["rows"]?[0] ?? .null))
        #expect(sent.last?.0 == "editCell")
        #expect(sent.last?.1 == (try json(#"{"key":"l1","field":"quantity"}"#)))

        // The core opened the row: the sheet shows its editable cells as the form's controls.
        let open = try self.grid(#"""
        [{"key":"l1","link":null,"cells":[{"text":"Widget A"},{"text":"20"},{"text":"2"}],
          "editing":{"cells":{"name":{"field":"name","label":"Name","renderer":"text","value":"Widget A"},
                              "quantity":{"field":"quantity","label":"Quantity","renderer":"number","value":"2",
                                          "error":"Must be at least 1"}},
                     "field":"quantity","errors":[],"notices":[],"busy":false}}]
        """#)
        let sheet = intents(open, sent)
        let row = try #require(sheet.editingRow)
        #expect(sheet.editableFields(of: row) == ["name", "quantity"])
        #expect(row["editing"]?["cells"]?["quantity"]?["error"]?.string == "Must be at least 1")
        // A control's change and search are the row's.
        sheet.cell(key: "l1", "change", try json(#"{"field":"quantity","value":"3"}"#))
        #expect(sent.last?.0 == "cellChange")
        #expect(sent.last?.1 == (try json(#"{"key":"l1","field":"quantity","value":"3"}"#)))
        sheet.cell(key: "l1", "search", try json(#"{"field":"name","text":"wid"}"#))
        #expect(sent.last?.0 == "cellSearch")
        #expect(sent.last?.1 == (try json(#"{"key":"l1","field":"name","text":"wid"}"#)))
        // Save and Cancel.
        sheet.save("l1")
        #expect(sent.last?.0 == "saveRow")
        #expect(sent.last?.1 == (try json(#"{"key":"l1"}"#)))
        sheet.cancel("l1")
        #expect(sent.last?.0 == "cancelRow")
        // Add sends addRow; the conflict's buttons send the row's keepEditing and reloadRow.
        sheet.add()
        #expect(sent.last?.0 == "addRow")
        #expect(sent.last?.1 == .object([:]))
        sheet.action("addUnder", key: "l1")
        #expect(sent.last?.1 == (try json(#"{"under":"l1"}"#)))
        sheet.reload("l1")
        #expect(sent.last?.0 == "reloadRow")
    }

    @Test func swipeDeleteConfirms() throws {
        let sent = Sent()
        let model = try grid(#"""
        [{"key":"l1","link":null,"cells":[{"text":"A"},{"text":"1"},{"text":"1"}],
          "actions":{"delete":{"label":"Delete"},"moveDown":{"label":"Move down"}}}]
        """#)
        // The swipe and the context menu send the model's `delete {key}`; the core then sets
        // `deleting`, which `DeleteConfirmation` draws, and only its button sends confirmDelete.
        intents(model, sent).delete("l1")
        #expect(sent.last?.0 == "delete")
        #expect(sent.last?.1 == (try json(#"{"key":"l1"}"#)))
        #expect(sent.events.allSatisfy { $0.0 != "confirmDelete" })
        // A row without the model's delete action offers none: the renderer decides nothing.
        let plain = try grid(#"[{"key":"l2","link":null,"cells":[{"text":"B"},{"text":"1"},{"text":"1"}]}]"#)
        #expect(plain["rows"]?[0]?["actions"]?["delete"] == nil)
        // A plain list (no write member) is not a grid.
        let list = try json(#"{"status":"ready","title":"Tasks","columns":[{"field":"title","label":"Title"}],"rows":[{"key":"t1","link":null,"cells":[{"text":"Plan"}]}]}"#)
        #expect(!LineGridIntents.isGrid(list))
    }

    @Test func editModeMovesARow() throws {
        let sent = Sent()
        let model = try grid(#"""
        [{"key":"a","link":null,"cells":[{"text":"A"},{"text":"1"},{"text":"1"}],"depth":0},
         {"key":"a1","link":null,"cells":[{"text":"A1"},{"text":"1"},{"text":"1"}],"depth":1,"parent":"a"},
         {"key":"b","link":null,"cells":[{"text":"B"},{"text":"1"},{"text":"1"}],"depth":0},
         {"key":"c","link":null,"cells":[{"text":"C"},{"text":"1"},{"text":"1"}],"depth":0}]
        """#)
        let grid = intents(model, sent)
        #expect(grid.movable)
        let drawn = grid.visible(collapsed: [])
        // `c` dragged to the top lands before `a`.
        grid.move(in: drawn, from: IndexSet(integer: 3), to: 0)
        #expect(sent.last?.0 == "move")
        #expect(sent.last?.1 == (try json(#"{"key":"c","before":"a"}"#)))
        // `a` dragged past `b` lands before `c`, the next sibling: `a1` is not its sibling.
        grid.move(in: drawn, from: IndexSet(integer: 0), to: 3)
        #expect(sent.last?.1 == (try json(#"{"key":"a","before":"c"}"#)))
        // `a` dragged to the end has no `before`.
        grid.move(in: drawn, from: IndexSet(integer: 0), to: 4)
        #expect(sent.last?.1 == (try json(#"{"key":"a"}"#)))
        // The context menu's Move up / Move down are the model's events.
        grid.action("moveUp", key: "b")
        #expect(sent.last?.0 == "moveUp")
        #expect(sent.last?.1 == (try json(#"{"key":"b"}"#)))
        // A collapsed root hides its children.
        #expect(grid.hasChildren("a"))
        #expect(grid.visible(collapsed: ["a"]).compactMap { $0["key"]?.string } == ["a", "b", "c"])
    }

    /// Kn-dev spec p8/32 R21: a create form's draft grid, on the real core with the definitions
    /// of `kn.record-form.lines.json`. The sheet's Save keeps the row in the draft and writes
    /// nothing: the grid reads definitions only.
    @Test("a draft row is kept, not sent") func aDraftRowIsKeptNotSent() async throws {
        let fixture = try CoreRuntimeTests.fixture("models/kn.record-form.lines.json")
        let steps = try #require(fixture["steps"]?.array)
        func answer(_ id: String) throws -> HttpResponse {
            let input = try #require(steps.first { $0["input"]?["id"]?.string == id }?["input"])
            return HttpResponse(
                status: 200, headers: ["Content-Type": "application/vnd.api+json"],
                body: (input["result"]?["body"] ?? .null).data
            )
        }
        let http = TableHttp([
            "/acme/api/collection-definitions/orders": try answer("e1"),
            "/acme/api/field-types": try answer("e3"),
            "/acme/api/collection-definitions/lines": try answer("e5"),
        ])
        let effects = RecordingEffects()
        let runtime = try CoreRuntime(
            catalog: (fixture["catalog"] ?? [:]).text,
            manifest: (fixture["manifest"] ?? [:]).text,
            context: (fixture["context"] ?? [:]).text,
            locale: nil,
            http: http,
            workspace: try WorkspaceURL.parse("https://kn.example.test/acme"),
            effects: effects
        )
        try runtime.start()
        defer { runtime.stop() }
        let open = try #require(steps.first?["input"])
        let view = try runtime.open(target: open["target"] ?? .null, sizeClass: "regular")
        let node = "related-list-0"
        func model() -> JSONValue { view.store.node(node)?.model ?? .null }
        func grid() -> LineGridIntents {
            LineGridIntents(model: model()) { name, payload in
                try? view.dispatch(node: node, name: name, payload: payload)
            }
        }
        try #require(await CoreRuntimeTests.until { model()["status"]?.string == "ready" })
        #expect(LineGridIntents.isGrid(model()))
        #expect(view.store.node("page")?.slots["lines"] == [node])

        grid().add()
        try #require(await CoreRuntimeTests.until { grid().editingRow != nil })
        grid().cell(key: "n1", "change", ["field": "product", "value": "Bolt"])
        grid().save("n1")
        try #require(await CoreRuntimeTests.until { grid().editingRow == nil && !grid().rows.isEmpty })

        #expect(grid().rows.compactMap { $0["key"]?.string } == ["n1"])
        #expect(grid().rows.first?["cells"]?[0]?["text"]?.string == "Bolt")
        #expect(http.asked.withLock { $0.map(\.method) } == ["GET", "GET", "GET"])
    }

    /// Kn-dev spec p8/32 R10, R14: a refused draft row's own words and its cells', under their
    /// columns' labels.
    @Test func aRefusedDraftRowShowsItsProblems() throws {
        let model = try grid(#"""
        [{"key":"n1","link":null,"cells":[{"text":"A"},{"text":"1"},{"text":"1"}],
          "problems":{"cells":{"quantity":"Must be at least 1","name":"Taken"},"row":["Refused"]}},
         {"key":"n2","link":null,"cells":[{"text":"B"},{"text":"1"},{"text":"1"}],"notChecked":"Not checked"}]
        """#)
        let grid = intents(model, Sent())
        #expect(grid.notes(of: grid.rows[0]) == ["Refused", "Name: Taken", "Quantity: Must be at least 1"])
        #expect(grid.notes(of: grid.rows[1]).isEmpty)
    }
}
