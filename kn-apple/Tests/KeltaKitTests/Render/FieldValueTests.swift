import Foundation
import Testing
@testable import KeltaKit

/// Kn-dev spec ops/ui-ledger R18, R19: the core decides what each type shows; the apple renderer
/// reads the same display members the web draws.
struct FieldValueTests {
    private func parts(_ json: String) throws -> DisplayParts {
        DisplayParts(try JSONValue.parse(data: Data(json.utf8)))
    }

    @Test func picklistBadgesCarryToneAndAColourDot() throws {
        let shown = try parts(##"{"text":"Won, Odd","badges":[{"text":"Won","tone":"success","color":"#1C6B45"},{"text":"Odd","tone":"sparkly"}]}"##)
        #expect(shown.badges.map(\.text) == ["Won", "Odd"])
        #expect(shown.badges.map(\.tone) == [.success, .neutral])
        #expect(shown.badges[0].tone.token == .success)
        #expect(shown.badges[0].color?.hex == "#1c6b45")
        #expect(shown.badges[1].color == nil)
        #expect(DisplayParts.Tone.neutral.token == nil)
        #expect(DisplayParts.Tone.info.token == .info)
    }

    @Test func jsonValueIsKeyValueRows() throws {
        let shown = try parts(#"{"text":"{…}","code":true,"rows":[{"key":"plan","text":"pro"},{"key":"seats","text":"12"}],"more":3}"#)
        #expect(shown.rows == [.init(key: "plan", text: "pro"), .init(key: "seats", text: "12")])
        #expect(shown.more == 3)
    }

    @Test func booleanCopyAndAge() throws {
        #expect(try parts(#"{"text":"Yes","check":true}"#).check == true)
        #expect(try parts(#"{"text":"No","check":false}"#).check == false)
        #expect(try parts(#"{"text":"sam@example.com","href":"mailto:sam@example.com","copy":true}"#).copy)
        #expect(try parts(#"{"text":"4 Dec 2026","age":"today"}"#).age == "today")
        #expect(try parts(#"{"text":"1,250","numeric":true}"#).numeric)
        let plain = try parts(#"{"text":"plain"}"#)
        #expect(plain.badges.isEmpty && plain.rows.isEmpty && plain.check == nil && !plain.copy && plain.age == nil)
    }
}
