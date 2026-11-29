// The SwiftUI views of the keys the apple renderer claims (kn-dev spec p8/02 R14, R16): each
// draws the node's resolved props, model and slots, and sends its events; none decides anything
// (R8). The layout keys follow the theme scale's spacing; text styles grow with Dynamic Type.
import SwiftUI

/// One key's view: how it draws a node, and whether it is an accessibility container.
public struct NodeViewEntry: Sendable {
    let draw: @MainActor @Sendable (NodeRecord, RenderSession) -> AnyView
    let container: Bool
}

enum ComponentViews {
    static func spacing(_ gap: Double?) -> CGFloat {
        // `kn.stack`'s gap steps (1, 2, 3, 4, 6) on a 4-point unit.
        CGFloat((gap ?? 3) * 4)
    }

    static let table: [String: NodeViewEntry] = [
        "kn.page": entry { node, _ in
            VStack(alignment: .leading, spacing: 16) { Slot(node: node) }
                .frame(maxWidth: .infinity, alignment: .leading)
        },
        "kn.page-header": entry { node, _ in
            VStack(alignment: .leading, spacing: 4) {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline) {
                        title(node)
                        Spacer()
                        HStack { Slot(node: node, name: "actions") }
                    }
                    VStack(alignment: .leading) {
                        title(node)
                        HStack { Slot(node: node, name: "actions") }
                    }
                }
                Slot(node: node, name: "description").foregroundStyle(.secondary)
            }
        },
        "kn.section": entry { node, _ in
            VStack(alignment: .leading, spacing: 8) {
                if node.props["title"]?.string != nil || !node.children("actions").isEmpty {
                    HStack {
                        if let title = node.props["title"]?.string {
                            Text(title).font(.headline).accessibilityAddTraits(.isHeader)
                        }
                        Spacer()
                        Slot(node: node, name: "actions")
                    }
                }
                Slot(node: node)
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
        },
        "kn.stack": entry { node, _ in
            let gap = spacing(node.props["gap"]?.number)
            if node.props["direction"]?.string == "row" {
                // A row that does not fit wraps to a column, so text never truncates (R33).
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top, spacing: gap) { Slot(node: node) }
                    VStack(alignment: .leading, spacing: gap) { Slot(node: node) }
                }
            } else {
                VStack(alignment: .leading, spacing: gap) { Slot(node: node) }
            }
        },
        "kn.grid": entry { node, _ in
            // As many 280-point columns as fit; one column at accessibility sizes (R33).
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 280), spacing: 12, alignment: .top)], alignment: .leading, spacing: 12) {
                Slot(node: node)
            }
        },
        "kn.empty-state": entry { node, _ in
            VStack(spacing: 8) {
                if let icon = node.props["icon"]?.string { IconView(name: icon).font(.largeTitle).foregroundStyle(.secondary) }
                Text(node.props["title"]?.string ?? "").font(.headline)
                if let description = node.props["description"]?.string {
                    Text(description).foregroundStyle(.secondary).multilineTextAlignment(.center)
                }
                Slot(node: node, name: "action")
            }
            .frame(maxWidth: .infinity)
            .padding(24)
        },
        "kn.button": NodeViewEntry(draw: { node, session in
            AnyView(NodeButton(node: node, session: session))
        }, container: false),
        "kn.property-list": entry { node, session in
            PropertyList(node: node, copy: session.copy)
        },
        // The table family: a table is a column of rows; a row lays its cells side by side, and
        // stacks them when they do not fit.
        "kn.table": entry { node, _ in
            VStack(alignment: .leading, spacing: 0) { Slot(node: node) }
        },
        "kn.table-head": entry { node, _ in
            VStack(alignment: .leading, spacing: 0) { Slot(node: node) }.font(.subheadline.weight(.semibold))
        },
        "kn.table-body": entry { node, _ in
            VStack(alignment: .leading, spacing: 0) { Slot(node: node) }
        },
        "kn.table-row": entry { node, _ in
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 12) { Slot(node: node) }
                VStack(alignment: .leading, spacing: 4) { Slot(node: node) }
            }
            .padding(.vertical, 8)
            .overlay(alignment: .bottom) { Divider() }
        },
        "kn.table-cell": entry { node, _ in
            HStack(spacing: 4) { Slot(node: node) }.frame(maxWidth: .infinity, alignment: .leading)
        },
        "kn.table-header-cell": entry { node, _ in
            HStack(spacing: 4) { Slot(node: node) }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
        },
    ]

    static func entry<V: View>(@ViewBuilder _ draw: @escaping @MainActor @Sendable (NodeRecord, RenderSession) -> V) -> NodeViewEntry {
        NodeViewEntry(draw: { AnyView(draw($0, $1)) }, container: true)
    }

    @MainActor
    static func title(_ node: NodeRecord) -> some View {
        Text(node.props["title"]?.string ?? "")
            .font(.title2.weight(.semibold))
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier(node.props["titleTestId"]?.string ?? "\(node.testId)-title")
    }
}

/// `kn.button`: the core's variant, its disabled and busy state, and `click`.
struct NodeButton: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let variant = node.props["variant"]?.string ?? "primary"
        let disabled = node.props["disabled"]?.bool == true || node.busy
        let button = Button {
            if node.events.contains("click") { session.dispatch(node.id, "click") }
        } label: {
            HStack(spacing: 6) {
                if node.busy { ProgressView().controlSize(.small) }
                Slot(node: node)
            }
        }
        .disabled(disabled)
        .controlSize(node.props["size"]?.string == "sm" ? .small : .regular)
        .accessibilityIdentifier(node.testId)
        Group {
            switch variant {
            case "secondary": button.buttonStyle(.bordered)
            case "ghost": button.buttonStyle(.borderless)
            case "link":
                #if os(macOS)
                button.buttonStyle(.link)
                #else
                button.buttonStyle(.borderless)
                #endif
            case "danger": button.buttonStyle(.borderedProminent).tint(.red)
            default: button.buttonStyle(.borderedProminent)
            }
        }
        .modifier(OptionalLabel(label: node.a11y["label"]?.string, value: nil))
    }
}

/// `kn.property-list`: the model's pairs, as the core sorted and wrote them.
struct PropertyList: View {
    let node: NodeRecord
    let copy: RendererCopy

    var body: some View {
        let pairs = node.model?["pairs"]?.array ?? []
        VStack(alignment: .leading, spacing: 6) {
            if let title = node.props["title"]?.string {
                Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            }
            if pairs.isEmpty {
                Text(copy.text("blocks.propertyList.empty")).foregroundStyle(.secondary)
                    .accessibilityIdentifier("\(node.testId)-empty")
            }
            ForEach(Array(pairs.enumerated()), id: \.offset) { index, pair in
                let name = pair["name"]?.string ?? ""
                let value = pair["value"]?.string ?? ""
                // One element per pair: the value, labelled by its name.
                let valueText = Text(value).textSelection(.enabled)
                    .accessibilityLabel(name)
                    .accessibilityValue(value)
                    .accessibilityIdentifier("\(node.testId)-pair-\(index)")
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(name).foregroundStyle(.secondary).accessibilityHidden(true)
                        Spacer()
                        valueText
                    }
                    VStack(alignment: .leading) {
                        Text(name).foregroundStyle(.secondary).accessibilityHidden(true)
                        valueText
                    }
                }
            }
        }
    }
}

/// A catalog icon name drawn as an SF Symbol where one matches, else nothing.
struct IconView: View {
    let name: String

    static let symbols = [
        "inbox": "tray", "search": "magnifyingglass", "file": "doc", "folder": "folder", "users": "person.2",
        "user": "person", "calendar": "calendar", "chart": "chart.bar", "alert": "exclamationmark.triangle",
        "check": "checkmark.circle", "settings": "gearshape", "home": "house", "star": "star", "mail": "envelope",
    ]

    var body: some View {
        if let symbol = Self.symbols[name] { Image(systemName: symbol).accessibilityHidden(true) }
    }
}
