import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

/// Spec p8/02 R30, R32, R33 on kn-protocol's theme contract and its built-in scale.
struct ThemeTests {
    /// The schema's own example theme, with kn-protocol's default scale and chart palette.
    static func exampleTheme(mode: ThemeMode = .system) throws -> AppleTheme {
        let schema = try readJSON("kn-protocol/schemas/ui/ui-theme-tokens.v1.schema.json") as! [String: Any]
        let example = (schema["examples"] as! [[String: Any]])[0]
        let defaults = try readJSON("kn-protocol/ui/theme-scale-defaults.json") as! [String: Any]
        var scale = defaults
        scale.removeValue(forKey: "chart")
        let document: [String: Any] = [
            "mode": mode.rawValue, "density": "compact",
            "light": example["light"]!, "dark": example["dark"]!,
            "scale": scale, "chart": defaults["chart"]!,
        ]
        return try JSONDecoder().decode(AppleTheme.self, from: JSONSerialization.data(withJSONObject: document))
    }

    @Test func everyContractTokenIsAColorToken() throws {
        let schema = try readJSON("kn-protocol/schemas/ui/ui-theme-tokens.v1.schema.json") as! [String: Any]
        let colorMap = (schema["$defs"] as! [String: Any])["colorMap"] as! [String: Any]
        let required = Set(colorMap["required"] as! [String])
        let properties = Set((colorMap["properties"] as! [String: Any]).keys)
        // A later token (`info`, kn-dev spec ops/ui-ledger R3) is optional in a stored theme; the
        // core fills its built-in value, so the host's map holds every property.
        #expect(Set(ColorToken.allCases.map(\.rawValue)) == properties)
        #expect(properties.subtracting(required) == ["info"])
    }

    @Test func everyTokenMapsInBothModes() throws {
        let theme = try Self.exampleTheme()
        // Ledger's built-in maps (kn-dev spec ops/ui-ledger R1, R2).
        #expect(theme.light[.bg].hex == "#f4f6f8")
        #expect(theme.dark[.bg].hex == "#0f1217")
        #expect(theme.light[.info].hex == "#0b5a93")
        for token in ColorToken.allCases {
            #expect(theme.tokens(for: .light)[token] == theme.light[token])
            #expect(theme.tokens(for: .dark)[token] == theme.dark[token])
        }
        // Each token differs between the modes in the example, so a scheme switch shows.
        let differing = ColorToken.allCases.filter { theme.light[$0] != theme.dark[$0] }
        #expect(differing.count >= 14)
    }

    @Test func aMapMissingATokenIsRefused() {
        #expect(throws: ThemeError.missingTokens(ColorToken.allCases.filter { $0 != .bg }.map(\.rawValue))) {
            try TokenMap([.bg: RGB(hex: "#ffffff")!])
        }
    }

    @Test(arguments: ["#FFFFFF", "#fff", "ffffff", "#gggggg", "#ffffff00", "red"])
    func onlyLowerCaseHexIsAColor(_ text: String) {
        #expect(RGB(hex: text) == nil)
    }

    @Test func theChartPaletteIsEightPerMode() throws {
        let theme = try Self.exampleTheme()
        #expect(theme.chart.colors(for: .light).count == 8)
        #expect(theme.chart.dark.first?.hex == "#818cf8")
        #expect(throws: ThemeError.chartPalette("eight colours per mode")) {
            try ChartPalette(light: [], dark: [])
        }
    }

    @Test func theScaleStepsMapToTextStyles() {
        let styles: [TextStep: Font.TextStyle] = [.xs: .caption2, .sm: .footnote, .base: .body, .lg: .title3, .xl: .title2, .xxl: .title]
        for step in TextStep.allCases {
            #expect(step.textStyle == styles[step])
        }
        #expect(TextStep.xxl.rawValue == "2xl")
    }

    @Test func theScalesBaseSizeIsBodyAtTheDefaultContentSize() throws {
        let theme = try Self.exampleTheme()
        #expect(theme.scale.size(.base) == 14)
        #expect(TextStep.base.textStyle == .body)
        for step in TextStep.allCases {
            #expect(ThemeTypography.scaledSize(theme.scale.size(step), step: step, dynamicTypeSize: .large) == CGFloat(theme.scale.size(step)))
        }
    }

    #if os(iOS)
    @Test func accessibilitySizesGrowTheText() throws {
        let theme = try Self.exampleTheme()
        let base = theme.scale.size(.base)
        #expect(ThemeTypography.scaledSize(base, step: .base, dynamicTypeSize: .accessibility3) > CGFloat(base))
        #expect(ThemeTypography.scaledSize(base, step: .base, dynamicTypeSize: .xSmall) < CGFloat(base))
    }
    #endif

    @Test func familiesAreSystemDesigns() {
        #expect(FontFamily.system.design == .default)
        #expect(FontFamily.serif.design == .serif)
        #expect(FontFamily.mono.design == .monospaced)
    }

    @Test func spacingAndRadiusArePoints() throws {
        let scale = try Self.exampleTheme().scale
        #expect(scale.spacing(3) == 12)
        #expect(scale.radius.md == 6)
    }

    @Test func modesForceOrFollowTheScheme() {
        #expect(ThemeMode.light.colorScheme == .light)
        #expect(ThemeMode.dark.colorScheme == .dark)
        #expect(ThemeMode.system.colorScheme == nil)
    }

    @Test func aTokenResolvesAgainstTheEnvironmentsScheme() throws {
        let theme = try Self.exampleTheme()
        var light = EnvironmentValues()
        light.keltaTheme = theme
        light.colorScheme = .light
        var dark = light
        dark.colorScheme = .dark
        let style = ThemeColor(.bg)
        #expect(style.resolve(in: light) == theme.light[.bg].color.resolve(in: light))
        #expect(style.resolve(in: dark) == theme.dark[.bg].color.resolve(in: dark))
        #expect(style.resolve(in: light) != style.resolve(in: dark))
    }
}
