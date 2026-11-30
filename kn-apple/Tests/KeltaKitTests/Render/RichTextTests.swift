// Rich text on the apple renderer (kn-dev spec p8/02 R45) against kn-protocol's shared vectors: a
// canonical document survives the editor's runs unchanged, and a link is a link only when its
// `href` passes R25's rule.
import Foundation
import Testing
@testable import KeltaKit

@Suite struct RichTextTests {
    static let vectors: JSONValue = {
        let url = Conformance.root.appendingPathComponent("kn-protocol/schemas/ui/rich-text-vectors.json")
        return (try? JSONValue.parse(data: Data(contentsOf: url))) ?? .null
    }()

    /// Every valid document and every canonical vector's output, by name.
    static func canonicalDocuments() -> [String] {
        let valid = (vectors["valid"]?.array ?? []).compactMap { $0["name"]?.string.map { "valid: \($0)" } }
        let canonical = (vectors["canonical"]?.array ?? []).compactMap { $0["name"]?.string.map { "canonical: \($0)" } }
        return valid + canonical
    }

    static func document(_ name: String) -> JSONValue? {
        if name.hasPrefix("valid: ") {
            return vectors["valid"]?.array?.first { "valid: \($0["name"]?.string ?? "")" == name }?["doc"]
        }
        return vectors["canonical"]?.array?.first { "canonical: \($0["name"]?.string ?? "")" == name }?["output"]
    }

    @Test(arguments: canonicalDocuments())
    func aCanonicalDocumentSurvivesTheEditorsRuns(_ name: String) throws {
        let document = try #require(Self.document(name))
        let edited = RichText.document(RichText.editable(document))
        // A valid document may list its marks unsorted; the editor writes them sorted.
        #expect(edited == Self.sortingMarks(document), "\(name)\n\(edited.text)\n\(document.text)")
    }

    static func sortingMarks(_ value: JSONValue) -> JSONValue {
        switch value {
        case .object(var members):
            for (key, member) in members { members[key] = sortingMarks(member) }
            if let marks = members["marks"]?.array {
                members["marks"] = .array(marks.compactMap(\.string).sorted().map(JSONValue.string))
            }
            return .object(members)
        case .array(let items):
            return .array(items.map(sortingMarks))
        default:
            return value
        }
    }

    @Test func aLinkIsALinkOnlyWhenItsHrefIsAllowed() {
        #expect(RichText.allowed("https://example.com/a?b#c") != nil)
        #expect(RichText.allowed("mailto:someone@example.com") != nil)
        #expect(RichText.allowed("tel:+15551234") != nil)
        #expect(RichText.allowed("javascript:alert(1)") == nil)
        #expect(RichText.allowed("https://user@example.com/") == nil)
        #expect(RichText.allowed("https://exa mple.com/") == nil)
        #expect(RichText.allowed("HTTP://example.com/") == nil)
        #expect(RichText.allowed("https:///path") == nil)
        let runs = RichText.inlines([["type": "link", "href": "javascript:alert(1)", "children": [["type": "text", "text": "x"]]]])
        #expect(runs.runs.allSatisfy { $0.link == nil })
    }
}
