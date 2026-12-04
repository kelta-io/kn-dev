// Theme tokens on Apple (kn-dev spec p8/02 R30, R32, R33): the core's resolved theme, as
// `ui-theme-tokens.v1` defines it, drawn with SwiftUI. The core resolves which theme applies and
// fills the built-in values (`@kn/ui`'s `resolveTheme` on the web); the host receives a
// complete theme for both modes, so light and dark switch with the system's colour scheme
// without reopening a session. Before any theme arrives the app draws the system's own colours.
import SwiftUI

/// The user's mode choice (`shell.theme-mode`).
public enum ThemeMode: String, Codable, Sendable, CaseIterable {
    case light, dark, system

    /// The scheme to force, or `nil` to follow the OS.
    public var colorScheme: ColorScheme? {
        switch self {
        case .light: .light
        case .dark: .dark
        case .system: nil
        }
    }
}

/// The user's density choice (`shell.density`, p2/23 R7). On touch it changes list row height only (R30).
public enum Density: String, Codable, Sendable, CaseIterable {
    case compact, normal, comfortable

    /// A list row's minimum height.
    public var rowHeight: CGFloat {
        switch self {
        case .compact: 36
        case .normal: 44
        case .comfortable: 56
        }
    }
}

/// Every colour token of `ui-theme-tokens.v1`'s `colorMap`, by its token name.
public enum ColorToken: String, Codable, Sendable, CaseIterable, CodingKeyRepresentable {
    case bg, surface, muted, accent, fg
    case mutedFg = "muted-fg"
    case border
    case inputBorder = "input-border"
    case primary
    case primaryHover = "primary-hover"
    case primaryFg = "primary-fg"
    case danger
    case dangerFg = "danger-fg"
    case success, warning
    /// The in-progress tone (kn-dev spec ops/ui-ledger R3): optional in a stored theme; the core
    /// fills the built-in value, so a host always gets it.
    case info
    case ring
}

/// A lower-case `#rrggbb` colour, the only form the contract allows.
public struct RGB: Codable, Hashable, Sendable {
    public let red: Double
    public let green: Double
    public let blue: Double

    public init?(hex: String) {
        guard hex.count == 7, hex.first == "#", let value = UInt32(hex.dropFirst(), radix: 16),
              hex.dropFirst().allSatisfy({ $0.isHexDigit && !$0.isUppercase })
        else { return nil }
        red = Double((value >> 16) & 0xff) / 255
        green = Double((value >> 8) & 0xff) / 255
        blue = Double(value & 0xff) / 255
    }

    public init(from decoder: any Decoder) throws {
        let text = try decoder.singleValueContainer().decode(String.self)
        guard let rgb = RGB(hex: text) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "not a lower-case #rrggbb colour"))
        }
        self = rgb
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(hex)
    }

    public var hex: String {
        String(format: "#%02x%02x%02x", Int((red * 255).rounded()), Int((green * 255).rounded()), Int((blue * 255).rounded()))
    }

    public var color: Color { Color(.sRGB, red: red, green: green, blue: blue, opacity: 1) }
}

/// One mode's complete map of colour tokens.
public struct TokenMap: Codable, Equatable, Sendable {
    public let colors: [ColorToken: RGB]

    public init(_ colors: [ColorToken: RGB]) throws(ThemeError) {
        let missing = ColorToken.allCases.filter { colors[$0] == nil }
        guard missing.isEmpty else { throw .missingTokens(missing.map(\.rawValue)) }
        self.colors = colors
    }

    public init(from decoder: any Decoder) throws {
        let raw = try decoder.singleValueContainer().decode([ColorToken: RGB].self)
        try self.init(raw)
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(colors)
    }

    public subscript(token: ColorToken) -> RGB {
        // `init` refuses an incomplete map, so every token is present.
        colors[token]!
    }
}

public enum ThemeError: Error, Equatable, Sendable {
    case missingTokens([String])
    case chartPalette(String)
}

/// A step of the type scale (`scale.typography.size`).
public enum TextStep: String, Codable, Sendable, CaseIterable, CodingKeyRepresentable {
    case xs, sm, base, lg, xl
    case xxl = "2xl"

    /// The Dynamic Type text style the step grows with (R33).
    public var textStyle: Font.TextStyle {
        switch self {
        case .xs: .caption2
        case .sm: .footnote
        case .base: .body
        case .lg: .title3
        case .xl: .title2
        case .xxl: .title
        }
    }
}

/// A platform font stack (`fontFamily`): no web font is ever loaded.
public enum FontFamily: String, Codable, Sendable {
    case system, serif, mono

    public var design: Font.Design {
        switch self {
        case .system: .default
        case .serif: .serif
        case .mono: .monospaced
        }
    }
}

/// The type, spacing and radius scale, in logical points (ops/ui-portability R35).
public struct ThemeScale: Codable, Equatable, Sendable {
    public struct Typography: Codable, Equatable, Sendable {
        public struct Families: Codable, Equatable, Sendable {
            public var body: FontFamily
            public var heading: FontFamily
            public var mono: FontFamily
        }

        public struct Weights: Codable, Equatable, Sendable {
            public var regular: Int
            public var medium: Int
            public var semibold: Int
            public var bold: Int
        }

        public var family: Families
        public var size: [TextStep: Double]
        public var weight: Weights
        public var lineHeight: Double
    }

    public struct Spacing: Codable, Equatable, Sendable {
        public var unit: Double
    }

    public struct Radius: Codable, Equatable, Sendable {
        public var none: Double
        public var sm: Double
        public var md: Double
        public var lg: Double
    }

    public var typography: Typography
    public var spacing: Spacing
    public var radius: Radius

    /// The point size of `step` at the default content size.
    public func size(_ step: TextStep) -> Double { typography.size[step] ?? 16 }

    /// `multiple` spacing units, in points.
    public func spacing(_ multiple: Double) -> CGFloat { CGFloat(spacing.unit * multiple) }
}

/// The chart palette: eight colours per mode (p2/43 R34), the series colours in order.
public struct ChartPalette: Codable, Equatable, Sendable {
    public let light: [RGB]
    public let dark: [RGB]

    public init(light: [RGB], dark: [RGB]) throws(ThemeError) {
        guard light.count == 8, dark.count == 8 else { throw .chartPalette("eight colours per mode") }
        self.light = light
        self.dark = dark
    }

    public init(from decoder: any Decoder) throws {
        enum Keys: String, CodingKey { case light, dark }
        let container = try decoder.container(keyedBy: Keys.self)
        try self.init(light: container.decode([RGB].self, forKey: .light), dark: container.decode([RGB].self, forKey: .dark))
    }

    public func colors(for scheme: ColorScheme) -> [Color] { (scheme == .dark ? dark : light).map(\.color) }
}

/// The resolved theme the core hands the apple host: both modes complete (R32).
public struct AppleTheme: Codable, Equatable, Sendable {
    public var mode: ThemeMode
    public var density: Density
    public var light: TokenMap
    public var dark: TokenMap
    public var scale: ThemeScale
    public var chart: ChartPalette

    public init(mode: ThemeMode, density: Density, light: TokenMap, dark: TokenMap, scale: ThemeScale, chart: ChartPalette) {
        self.mode = mode
        self.density = density
        self.light = light
        self.dark = dark
        self.scale = scale
        self.chart = chart
    }

    public func tokens(for scheme: ColorScheme) -> TokenMap { scheme == .dark ? dark : light }

    public func color(_ token: ColorToken, for scheme: ColorScheme) -> Color { tokens(for: scheme)[token].color }
}

extension EnvironmentValues {
    /// The theme in effect; `nil` draws the system's own look.
    @Entry public var keltaTheme: AppleTheme? = nil
}

/// A colour token as a `ShapeStyle`: resolved against the environment's colour scheme each
/// time it draws, so a mode switch needs no new theme.
public struct ThemeColor: ShapeStyle {
    public let token: ColorToken

    public init(_ token: ColorToken) { self.token = token }

    public func resolve(in environment: EnvironmentValues) -> Color.Resolved {
        guard let theme = environment.keltaTheme else { return Self.system(token).resolve(in: environment) }
        return theme.color(token, for: environment.colorScheme).resolve(in: environment)
    }

    /// The built-in look before any theme: the system's semantic colours, no brand.
    static func system(_ token: ColorToken) -> Color {
        switch token {
        case .bg: platform(background: true)
        case .surface, .muted, .accent: platform(background: false)
        case .fg, .primaryHover: .primary
        case .mutedFg, .border, .inputBorder: .secondary
        case .primary, .ring: .accentColor
        case .primaryFg, .dangerFg: .white
        case .danger: .red
        case .success: .green
        case .warning: .orange
        case .info: .blue
        }
    }

    private static func platform(background: Bool) -> Color {
        #if os(macOS)
        Color(nsColor: background ? .windowBackgroundColor : .controlBackgroundColor)
        #elseif os(watchOS)
        // The watch's own surfaces: a black screen and its grouped-cell grey.
        background ? Color.black : Color(white: 0.11)
        #else
        Color(uiColor: background ? .systemBackground : .secondarySystemBackground)
        #endif
    }
}
