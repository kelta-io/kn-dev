// `kn.stat` (p2/43), drawn by the apple and the watch renderers (kn-dev spec p8/02 R44, W2): the
// core's value and delta, nothing decided here (R8).
import SwiftUI

/// A KPI tile (p2/43): the label, the core's value and its delta against the comparison.
struct StatNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        let label = node.props["label"]?.string ?? ""
        let value = model["value"] ?? .null
        let delta = model["delta"]
        let against = node.props["compareLabel"]?.string ?? session.copy.text("blocks.stat.vsPrevious")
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
            Text(label).font(.subheadline).foregroundStyle(.secondary)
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
        }
        .padding(12)
        .frame(minWidth: 160, alignment: .leading)
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .combine)
        .accessibilityLabel([label, value["text"]?.string, deltaText].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", "))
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
