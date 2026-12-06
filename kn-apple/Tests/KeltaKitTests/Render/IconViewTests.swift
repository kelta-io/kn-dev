import Foundation
import Testing
@testable import KeltaKit

/// Kn-dev spec p8/14 R6, R8: the catalog draws every name and alias of the icon set, a flag is its
/// emoji, and an unknown name draws the default.
struct IconViewTests {
    private struct IconSet: Decodable {
        struct Icon: Decodable { let name: String }
        let icons: [Icon]
        let aliases: [String: String]
    }

    @Test func everySetNameResolves() throws {
        let data = try Data(contentsOf: repoRoot.appending(path: "kn-protocol/ui/icons/icon-set.json"))
        let set = try JSONDecoder().decode(IconSet.self, from: data)
        let names = set.icons.map(\.name) + set.aliases.keys.sorted()
        #expect(names.count > 2000)
        let missing = names.filter { !IconView.has($0) }
        #expect(missing.isEmpty, "not in LucideIcons.xcassets: \(missing.prefix(10))")
        #expect(IconView.asset("home") == "home")
    }

    @Test func flagDrawsEmoji() {
        #expect(IconView.flag("flag:de") == "🇩🇪")
        #expect(IconView.flag("flag:gb") == "🇬🇧")
        #expect(IconView.flag("flag:DE") == nil)
        #expect(IconView.flag("flag:deu") == nil)
        #expect(IconView.flag("house") == nil)
    }

    @Test func unknownDrawsTheDefault() {
        #expect(IconView.asset("not-an-icon") == IconView.defaultName)
        #expect(IconView.asset(nil) == IconView.defaultName)
        #expect(IconView.has(IconView.defaultName))
    }
}
