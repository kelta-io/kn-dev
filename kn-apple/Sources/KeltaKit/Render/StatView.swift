// `kn.stat` (p2/43), drawn by the apple and the watch renderers (kn-dev spec p8/02 R44, W2): the
// core's value and delta, nothing decided here (R8).
import SwiftUI

/// A KPI tile (p2/43): the label, the core's value, its delta against the comparison and a caption.
/// `plain` (kn-dev spec p8/36 R34) has no frame; with a link the label opens it (R36; never on the watch).
struct StatNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        let label = node.props["label"]?.string ?? ""
        let value = model["value"] ?? .null
        let delta = model["delta"]
        let against = node.props["compareLabel"]?.string ?? session.copy.text("blocks.stat.vsPrevious")
        let caption = node.props["caption"]?.string.flatMap { $0.isEmpty ? nil : $0 }
        let plain = node.props["variant"]?.string == "plain"
        let deltaText: String? = delta.flatMap { change in
            guard change.object != nil else { return nil }
            let amount: String
            if change["shown"]?.string == "percent", let percent = change["percentText"]?.string {
                amount = session.copy.format("blocks.stat.percent", ["value": (change["trend"]?.string == "up" ? "+" : "") + percent])
            } else {
                amount = change["absoluteText"]?.string ?? ""
            }
            return session.copy.format("blocks.stat.delta", ["delta": amount, "against": against])
        }
        VStack(alignment: .leading, spacing: 4) {
            heading(label, linked: model["link"]?.object != nil)
            Text(value["text"]?.string ?? "").font(.title.weight(.semibold)).monospacedDigit()
                .accessibilityIdentifier("kn-stat-value")
            if value["readable"]?.bool == false {
                Text(session.copy.text("blocks.stat.notANumber")).font(.caption).foregroundStyle(.secondary)
                    .accessibilityIdentifier("kn-stat-not-a-number")
            }
            if model["compare"]?.string == "pending" {
                ProgressView().controlSize(.small).accessibilityIdentifier("kn-stat-delta-loading")
            }
            if let deltaText, let change = delta {
                HStack(spacing: 4) {
                    Image(systemName: Self.arrow(change["trend"]?.string)).accessibilityHidden(true)
                    Text(deltaText)
                }
                .font(.callout)
                .foregroundStyle(Self.color(change["tone"]?.string))
                .accessibilityIdentifier("kn-stat-delta")
            }
            if let caption {
                Text(caption).font(.caption).foregroundStyle(.secondary).accessibilityIdentifier("kn-stat-caption")
            }
        }
        .padding(plain ? 0 : 12)
        .frame(minWidth: plain ? nil : 160, alignment: .leading)
        .background(plain ? AnyShapeStyle(.clear) : AnyShapeStyle(.background.secondary), in: RoundedRectangle(cornerRadius: 8))
        .modifier(StatSeparator())
        .accessibilityElement(children: .combine)
        .accessibilityLabel([label, value["text"]?.string, deltaText, caption].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", "))
    }

    @ViewBuilder
    private func heading(_ label: String, linked: Bool) -> some View {
        #if os(watchOS)
        Text(label).font(.subheadline).foregroundStyle(.secondary)
        #else
        if linked {
            Button(label) { session.dispatch(node.id, "open") }
                .buttonStyle(.plain)
                .font(.subheadline)
                .foregroundStyle(ThemeColor(.primary))
                .accessibilityAddTraits(.isLink)
                .accessibilityRemoveTraits(.isButton)
                .accessibilityIdentifier("kn-stat-label")
        } else {
            Text(label).font(.subheadline).foregroundStyle(.secondary)
        }
        #endif
    }

    static func arrow(_ trend: String?) -> String {
        switch trend {
        case "up": "arrow.up.right"
        case "down": "arrow.down.right"
        default: "arrow.right"
        }
    }

    static func color(_ tone: String?) -> Color {
        switch tone {
        case "positive", "success": .green
        case "negative", "danger": .red
        default: .secondary
        }
    }
}

extension EnvironmentValues {
    /// The gap of a grid whose children are all plain stats (kn-dev spec p8/36 R35), else nil.
    @Entry var statRowGap: CGFloat?
}

/// The line before a plain stat of a row, half a gap to its left: the grid clips the one before a
/// line's first stat, so a line never starts or ends with one.
struct StatSeparator: ViewModifier {
    @Environment(\.statRowGap) private var gap

    func body(content: Content) -> some View {
        if let gap {
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .overlay(alignment: .leading) {
                    Rectangle().fill(ThemeColor(.border)).frame(width: 1).offset(x: -gap / 2).accessibilityHidden(true)
                }
        } else {
            content
        }
    }
}
