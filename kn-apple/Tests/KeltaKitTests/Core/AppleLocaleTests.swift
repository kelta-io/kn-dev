// The apple Locale against the shared format vectors (kn-dev spec p8/02 R11, p2/46 R33): kn-protocol
// `ui/conformance/format/specs.json`, the file the web's `Intl` locale passes too.
import Foundation
@testable import KeltaKit
import Testing

@Suite struct AppleLocaleTests {
    static let vectors: JSONValue = {
        let url = Conformance.root.appendingPathComponent("kn-protocol/ui/conformance/format/specs.json")
        return (try? JSONValue.parse(String(decoding: (try? Data(contentsOf: url)) ?? Data(), as: UTF8.self))) ?? .null
    }()

    /// ICU versions differ in which space they put before a unit; the vectors read both as one.
    static func plain(_ text: String) -> String {
        text.replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
    }

    @Test func theVectorsAreThere() {
        #expect((Self.vectors["cases"]?.array?.count ?? 0) >= 36)
        #expect((Self.vectors["plurals"]?.array?.count ?? 0) >= 18)
    }

    @Test func everyFormatCase() {
        for item in Self.vectors["cases"]?.array ?? [] {
            let locale = AppleLocale(tag: item["locale"]?.string)
            let got = locale.format(spec: item["spec"]?.text ?? "{}")
            let wanted = item["expected"]?.string ?? ""
            #expect(Self.plain(got) == Self.plain(wanted), "\(item["locale"]?.string ?? "") \(item["name"]?.string ?? ""): \(got)")
        }
    }

    @Test func everyPlural() {
        for item in Self.vectors["plurals"]?.array ?? [] {
            let got = AppleLocale(tag: item["locale"]?.string).plural(n: item["n"]?.string ?? "")
            #expect(got == item["expected"]?.string, "\(item["locale"]?.string ?? "") \(item["n"]?.string ?? ""): \(got)")
        }
    }

    @Test func aBadSpecDrawsADash() {
        #expect(AppleLocale(tag: "en-US").format(spec: "not json") == "—")
        #expect(AppleLocale(tag: "en-US").format(spec: #"{"kind":"datetime","value":"later"}"#) == "—")
        #expect(AppleLocale(tag: "en-US").plural(n: "x") == "other")
    }
}
