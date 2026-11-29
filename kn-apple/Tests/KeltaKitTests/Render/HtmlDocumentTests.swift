// The one WebView (kn-dev spec p8/02 R46): JavaScript is off, the data store is non-persistent,
// and the content rules block every load but `data:` images until the reader loads images.
import Foundation
import Testing
@testable import KeltaKit

@MainActor @Suite struct HtmlDocumentTests {
    @Test func javaScriptIsOffAndTheStoreIsNonPersistent() {
        #expect(DocumentChecks.javaScriptOff)
        #expect(!DocumentChecks.persistent)
        #expect(!DocumentChecks.opensWindows)
    }

    @Test func theRulesBlockEveryLoadButDataImages() throws {
        let blocked = try JSONValue.parse(DocumentRules.json(images: false))
        let rules = try #require(blocked.array)
        #expect(rules.first?["trigger"]?["url-filter"] == ".*")
        #expect(rules.first?["action"]?["type"] == "block")
        #expect(rules.dropFirst().allSatisfy { $0["trigger"]?["url-filter"] == "^data:" && $0["trigger"]?["resource-type"] == ["image"] })
        let images = try #require(try JSONValue.parse(DocumentRules.json(images: true)).array)
        #expect(images.contains { $0["trigger"]?["url-filter"] == "^https://" && $0["trigger"]?["resource-type"] == ["image"] })
    }

    @Test func bothRuleListsCompile() async throws {
        for images in [false, true] {
            #expect(await DocumentChecks.compiles(images: images))
        }
    }
}
