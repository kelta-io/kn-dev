import Foundation
import KeltaCore
import Testing

@Suite struct BindingTests {
    @Test func theCoreAnswersThroughTheBinding() throws {
        let core = try UiCore(catalog: "{\"records\":[]}", manifest: "{}", context: "{}", locale: nil)
        let theme = try core.theme()
        #expect(theme.contains("\"scale\""))
    }
}
