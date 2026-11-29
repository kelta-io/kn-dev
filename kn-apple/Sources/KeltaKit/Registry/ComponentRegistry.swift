// The component registry and the renderer manifest (kn-dev spec p8/02 R14, R15, R17).
//
// `ComponentRegistry` is the one table from catalog key to the SwiftUI view that draws it. A key
// enters it only with its view and the render fixtures that prove it (R16), so the table is empty
// until the core's render tree exists (W3, spec p8/02 §9): with no render tree, no Swift view can
// draw a node, and R8 forbids a Swift copy of the core's logic. A key outside the table is the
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
    /// Every key the apple renderer draws. Empty until the core exists: no key is claimed for
    /// `apple` before a view really renders it (ops/ui-portability R14, spec p8/02 R16).
    public static let entries: [RegistryEntry] = []
}

/// The `ui-menu-items.v1` actions the app implements (R17): the theme mode, and native sign-in's
/// `shell.sign-out` and `shell.switch-workspace` (kn-dev spec p8/03 R34, R44). The rest need the
/// manifest's route table (`shell.api-tokens` opens its web page, `shell.density` changes list
/// rows), so they join with the core.
public enum MenuActionTable {
    public static let implemented: [String] = ["shell.sign-out", "shell.switch-workspace", "shell.theme-mode"]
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

    /// The apple renderer's manifest, from the registry and the menu action table.
    public static var apple: RendererManifest {
        RendererManifest(renderer: "apple", entries: ComponentRegistry.entries, menuActions: MenuActionTable.implemented)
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
