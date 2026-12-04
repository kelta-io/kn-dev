import Foundation
import Testing
@testable import KeltaKit

/// Kn-dev spec ops/ui-ledger R13, R22, R23: the apple renderer reads the record header's 1.2.0
/// members and a record tab's count from the same models the web draws.
struct RecordHeaderTests {
    private func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    @Test func aTabShowsItsCountZeroIncluded() throws {
        #expect(RecordTabs.label(of: try json(#"{"name":"related-0","label":"Tasks","count":3}"#), name: "related-0") == "Tasks 3")
        #expect(RecordTabs.label(of: try json(#"{"name":"related-1","label":"Notes","count":0}"#), name: "related-1") == "Notes 0")
        #expect(RecordTabs.label(of: try json(#"{"name":"details","label":"Details"}"#), name: "details") == "Details")
        #expect(RecordTabs.label(of: nil, name: "history") == "history")
    }

    @Test func theHeaderModelCarriesBadgeKeyFieldsAndActions() throws {
        let model = try json(##"""
        {"status":"ready","title":"Alpha","avatar":null,"meta":[],
         "badge":{"field":"stage","label":"Stage","value":{"text":"Open","badges":[{"text":"Open","tone":"info"}]}},
         "highlights":[{"field":"amount","label":"Amount","value":{"text":"10","numeric":true}}],
         "actions":[{"key":"core.approvals.submit","label":"Submit for approval"}]}
        """##)
        #expect(DisplayParts(model["badge"]?["value"] ?? .null).badges.map(\.tone) == [.info])
        #expect(model["highlights"]?.array?.count == 1)
        #expect(model["actions"]?.array?.first?["key"]?.string == "core.approvals.submit")
    }
}
