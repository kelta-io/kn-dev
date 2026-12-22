#if os(macOS)
// The list's selection on the apple renderer (kn-dev spec p8/26 R29): the checkbox column, the
// header's state, the bar and the job panel drawn from the core's `kn.record-list` model, as the
// web's `RecordListNode` test reads it. The core's own cases are
// `kn-protocol/ui/conformance/render/models/kn.record-list.selection.json`, which
// `RenderSnapshotTests` also mounts. Not pixels.
import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

@MainActor
struct ListSelectionTests {
    private func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    private let model = """
    {"status":"ready","title":"Items",
     "columns":[{"field":"name","label":"Name","sortable":false,"sort":null}],
     "rows":[{"key":"a","link":null,"cells":[{"text":"Alpha"}],"selected":true,"title":"Alpha"},
             {"key":"b","link":null,"cells":[{"text":"Beta"}],"selected":false,"title":"Beta"}],
     "selection":{"mode":"ids","count":1,"total":2,"allOnPage":false,"headerState":"mixed",
       "headerLabel":"Select all rows on this page","rowLabel":"Select row","announce":"1 selected","limit":10000},
     "bar":{"label":"Selected records","countText":"1 selected","count":1,"clearLabel":"Clear selection",
       "selectAll":{"label":"Select all 2 matching records"},"notice":null,
       "actions":[{"key":"publish","label":"Publish"}],"menu":[],"menuLabel":"More actions"}}
    """

    @Test func theBarAndTheRowBoxesAreDrawnFromTheModel() throws {
        let value = try json(model)
        let session = RenderSession(store: TreeStore(session: "s")) { _, _, _ in }
        let snapshot = AccessibilitySnapshot.of(
            VStack {
                ListBulk(model: value, session: session, node: "list")
                ListTable(
                    title: "Items", columns: value["columns"]?.array ?? [], rows: value["rows"]?.array ?? [],
                    groups: [], fetching: false, numbered: false, selection: value["selection"],
                    session: session, node: "list"
                )
            },
            size: CGSize(width: 1024, height: 600)
        )
        #expect(snapshot.find("bulk-bar") != nil, "\(snapshot)")
        #expect(snapshot.find("bulk-action-publish") != nil, "\(snapshot)")
        #expect(snapshot.find("bulk-select-all") != nil, "\(snapshot)")
        #expect(snapshot.find("select-page") != nil, "\(snapshot)")
        #expect(snapshot.find("select-row-0")?.label == "Select row Alpha", "\(snapshot)")
        #expect(snapshot.find("select-row-1")?.label == "Select row Beta", "\(snapshot)")
    }

    @Test func noSelectionDrawsNoBoxes() throws {
        let value = try json(#"{"status":"ready","title":"Items","columns":[],"rows":[]}"#)
        let session = RenderSession(store: TreeStore(session: "s")) { _, _, _ in }
        let snapshot = AccessibilitySnapshot.of(
            ListBulk(model: value, session: session, node: "list"), size: CGSize(width: 400, height: 200)
        )
        #expect(snapshot.find("bulk-bar") == nil)
        #expect(snapshot.find("select-page") == nil)
    }
}
#endif
