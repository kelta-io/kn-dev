// The component registry and the renderer manifest (kn-dev spec p8/02 R14, R15, R17).
//
// `ComponentRegistry` is the one table from catalog key to the SwiftUI view that draws it
// (`ComponentViews.table`). A key enters it only with its view and the render fixtures that prove
// it (R16), and its descriptor claims `apple` in the same PR. A key outside the table is the
// unsupported placeholder (R13).
//
// `renderer-apple.json` is written from this table and the menu action table by
// `swift run kn-apple-manifest`, and `ManifestTests` fails when the committed file differs.

/// A `component.v1` placement.
public enum Placement: String, CaseIterable, Sendable, Comparable {
    case recordAction = "record-action"
    case route, slot, view

    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }
}

/// One key the apple renderer draws, and where.
public struct RegistryEntry: Sendable, Equatable {
    public let key: String
    public let placements: Set<Placement>

    public init(key: String, placements: Set<Placement>) {
        self.key = key
        self.placements = placements
    }
}

public enum ComponentRegistry {
    /// Each key's view: the watch's own table on watchOS (spec p8/02 W2, W5).
    public static var views: [String: NodeViewEntry] {
        #if os(watchOS)
        WatchViews.table
        #else
        ComponentViews.table
        #endif
    }

    #if !os(watchOS)
    /// Every key the apple renderer draws, and where (ops/ui-portability R14, spec p8/02 R16):
    /// each in a view; a route's page when the core opens it as a component target (p2/46 R37),
    /// which the chrome shows as any route; a slot's component, which the core places in the tree.
    public static let entries: [RegistryEntry] = ComponentViews.table.keys.sorted().map {
        RegistryEntry(key: $0, placements: Set<Placement>([.view]).union(elsewhere[$0] ?? []))
    }

    /// The placements past `view`, as the descriptors offer them.
    static let elsewhere: [String: Set<Placement>] = [
        "kn.record-detail": [.route],
        "kn.record-form": [.route],
        "kn.record-list": [.route],
        "kn.report-page": [.route],
        "kn.action-button": [.slot],
        "kn.module-route-button": [.slot],
    ]
    #endif
}

/// The `ui-menu-items.v1` actions the app implements (R17): the theme mode, the density (the
/// roaming `ui.density`, list rows only on touch), native sign-in's `shell.sign-out` and
/// `shell.switch-workspace` (kn-dev spec p8/03 R34, R44), `shell.switch-assignment` (kn-dev spec
/// p9/13 R20, R21: a bounded picker of the live assignments and "All places…", switched in place
/// by `WorkspaceAuth.switchAssignment`; a step-up signs in again with `prompt=select_account`), and
/// `shell.api-tokens`, which opens its web page in the browser, `shell.impersonate`, which the app
/// claims but draws no row for (the Start dialog is a staff job of the web shell, kn-dev spec p10/14 R39),
/// and `shell.profile`, likewise web only (kn-dev spec p8/27 R20).
public enum MenuActionTable {
    public static let implemented: [String] = [
        "shell.api-tokens", "shell.density", "shell.impersonate", "shell.profile", "shell.sign-out", "shell.switch-assignment", "shell.switch-workspace",
        "shell.theme-mode",
    ]
}

/// `renderer-manifest.v1` for one renderer, in kn-dev's canonical pretty form.
public struct RendererManifest: Equatable, Sendable {
    public var renderer: String
    public var components: [Placement: [String]]
    public var menuActions: [String]

    public init(renderer: String, entries: [RegistryEntry], menuActions: [String]) {
        self.renderer = renderer
        var components: [Placement: [String]] = [:]
        for placement in Placement.allCases {
            components[placement] = Set(entries.filter { $0.placements.contains(placement) }.map(\.key)).sorted()
        }
        self.components = components
        self.menuActions = Set(menuActions).sorted()
    }

    #if !os(watchOS)
    /// The apple renderer's manifest, from the registry and the menu action table.
    public static var apple: RendererManifest {
        RendererManifest(renderer: "apple", entries: ComponentRegistry.entries, menuActions: MenuActionTable.implemented)
    }
    #endif

    /// The watch renderer's manifest (spec p8/02 W5), from the watch registry.
    public static var watch: RendererManifest {
        RendererManifest(renderer: "watch", entries: WatchRegistry.entries, menuActions: WatchRegistry.menuActions)
    }

    /// Sorted keys, two-space indent, LF, one final newline (spec p2/08), as `JSON.stringify(x, null, 2)`.
    public var canonicalJSON: String {
        func list(_ items: [String], indent: String) -> String {
            if items.isEmpty { return "[]" }
            let inner = items.map { "\(indent)  \(quoted($0))" }.joined(separator: ",\n")
            return "[\n\(inner)\n\(indent)]"
        }
        let placements = Placement.allCases.sorted().map { placement in
            "    \(quoted(placement.rawValue)): \(list(components[placement] ?? [], indent: "    "))"
        }.joined(separator: ",\n")
        return """
        {
          "components": {
        \(placements)
          },
          "menuActions": \(list(menuActions, indent: "  ")),
          "renderer": \(quoted(renderer))
        }

        """
    }

    private func quoted(_ text: String) -> String {
        var out = "\""
        for scalar in text.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\t": out += "\\t"
            case "\r": out += "\\r"
            default:
                if scalar.value < 0x20 {
                    out += String(format: "\\u%04x", scalar.value)
                } else {
                    out.unicodeScalars.append(scalar)
                }
            }
        }
        return out + "\""
    }
}
