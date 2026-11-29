// Size classes are container width (kn-dev spec p8/02 R37, p2/44 §2.A): compact under 600
// points, medium 600–839, expanded from 840. The host measures each column and passes the class
// to the core, which resolves every control's layout. Nothing here reads `horizontalSizeClass`,
// so an iPad in Split View and a narrow Mac window draw what a phone draws.
import SwiftUI

public enum ContainerSizeClass: String, Codable, Sendable, CaseIterable, Comparable {
    case compact, medium, expanded

    /// The class of a column `width` points wide.
    public init(width: CGFloat) {
        if width < 600 {
            self = .compact
        } else if width < 840 {
            self = .medium
        } else {
            self = .expanded
        }
    }

    public static func < (lhs: Self, rhs: Self) -> Bool {
        allCases.firstIndex(of: lhs)! < allCases.firstIndex(of: rhs)!
    }
}

extension View {
    /// Reports this view's size class whenever its width crosses a boundary.
    public func onContainerSizeClassChange(_ action: @escaping (ContainerSizeClass) -> Void) -> some View {
        onGeometryChange(for: ContainerSizeClass.self) { proxy in
            ContainerSizeClass(width: proxy.size.width)
        } action: { sizeClass in
            action(sizeClass)
        }
    }
}
