// The type scale with Dynamic Type (kn-dev spec p8/02 R33): each step grows with its text style.
// A theme's point size is the style's size at the default content size (`.large`).
import SwiftUI
#if canImport(UIKit) && !os(watchOS)
import UIKit
#endif

/// Which family of the theme a text uses.
public enum TextRole: Sendable {
    case body, heading, mono
}

public enum ThemeTypography {
    /// The point size of a `base`-point step at `dynamicTypeSize`. At `.large` it is `base`
    /// exactly; on iOS it scales as the step's text style does (`UIFontMetrics`). macOS has no
    /// Dynamic Type, so it stays `base` there; on watchOS the text style passed to
    /// `Font.custom(_:size:relativeTo:)` scales it.
    public static func scaledSize(_ base: Double, step: TextStep, dynamicTypeSize: DynamicTypeSize) -> CGFloat {
        #if canImport(UIKit) && !os(watchOS)
        let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(dynamicTypeSize))
        return UIFontMetrics(forTextStyle: uiStyle(step.textStyle)).scaledValue(for: CGFloat(base), compatibleWith: traits)
        #else
        return CGFloat(base)
        #endif
    }

    /// A theme weight (100–900) as a SwiftUI weight.
    public static func weight(_ value: Int) -> Font.Weight {
        switch value {
        case ..<150: .ultraLight
        case ..<250: .thin
        case ..<350: .light
        case ..<450: .regular
        case ..<550: .medium
        case ..<650: .semibold
        case ..<750: .bold
        case ..<850: .heavy
        default: .black
        }
    }

    #if canImport(UIKit) && !os(watchOS)
    static func uiStyle(_ style: Font.TextStyle) -> UIFont.TextStyle {
        switch style {
        case .largeTitle: .largeTitle
        case .title: .title1
        case .title2: .title2
        case .title3: .title3
        case .headline: .headline
        case .subheadline: .subheadline
        case .callout: .callout
        case .footnote: .footnote
        case .caption: .caption1
        case .caption2: .caption2
        default: .body
        }
    }
    #endif
}

/// Draws text at a theme step: the theme's size and family, grown with Dynamic Type, and never
/// truncated (R33: rows grow instead).
public struct ThemeText: ViewModifier {
    let step: TextStep
    let role: TextRole
    let weight: Int?
    @Environment(\.keltaTheme) private var theme
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    public func body(content: Content) -> some View {
        content
            .font(font)
            .lineLimit(nil)
            .fixedSize(horizontal: false, vertical: true)
    }

    var font: Font {
        guard let scale = theme?.scale else { return .system(step.textStyle) }
        let family: FontFamily = switch role {
        case .body: scale.typography.family.body
        case .heading: scale.typography.family.heading
        case .mono: scale.typography.family.mono
        }
        let size = ThemeTypography.scaledSize(scale.size(step), step: step, dynamicTypeSize: dynamicTypeSize)
        let chosen = weight ?? (role == .heading ? scale.typography.weight.semibold : scale.typography.weight.regular)
        return .system(size: size, weight: ThemeTypography.weight(chosen), design: family.design)
    }
}

extension View {
    /// Text at a theme step (R33).
    public func themeText(_ step: TextStep, role: TextRole = .body, weight: Int? = nil) -> some View {
        modifier(ThemeText(step: step, role: role, weight: weight))
    }
}
