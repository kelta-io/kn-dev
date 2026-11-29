// Universal links (kn-dev spec p8/02 R50): a workspace's web path maps to `{route, params}`
// through the core's route table, the same matching as kn-shell's router, on the shared vectors
// `kn-protocol/ui/conformance/routes/match.json` (kn-shell's `src/router/match.test.ts` runs
// them too).
import Foundation
import KeltaCore
import Testing
@testable import KeltaKit

@Suite struct DeepLinkTests {
    static let vectors: JSONValue = {
        let url = Conformance.root.appendingPathComponent("kn-protocol/ui/conformance/routes/match.json")
        return (try? JSONValue.parse(data: Data(contentsOf: url))) ?? .null
    }()

    static func cases() -> [String] {
        (vectors["cases"]?.array ?? []).compactMap { $0["path"]?.string }
    }

    static func core() throws -> UiCore {
        let manifest: JSONValue = ["routes": vectors["routes"] ?? []]
        let context: JSONValue = ["slug": vectors["slug"] ?? "", "renderer": "apple"]
        return try UiCore(catalog: "{\"records\":[]}", manifest: manifest.text, context: context.text, locale: nil)
    }

    @Test(arguments: cases())
    func aWebPathOpensItsRouteThroughTheManifestTable(_ path: String) throws {
        let vector = try #require(Self.vectors["cases"]?.array?.first { $0["path"]?.string == path })
        let matched = try JSONValue.parse(try Self.core().matchRoute(path: path))
        #expect(matched == vector["expect"], "\(path): \(vector["note"]?.string ?? "")")
    }

    @Test func anUnknownPathMatchesNoRoute() throws {
        let matched = try JSONValue.parse(try Self.core().matchRoute(path: "/\(Self.vectors["slug"]?.string ?? "")/no/such/page/here/at/all"))
        #expect(matched["route"] == nil)
    }
}
