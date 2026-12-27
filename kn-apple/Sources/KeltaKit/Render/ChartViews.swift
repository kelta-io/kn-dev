// The chart keys of the apple renderer (kn-dev spec p8/02 R44; p2/43): `kn.chart` with Swift
// Charts over the core's series, x values and y ticks, and `kn.date-range-input` over the core's
// presets and range. The core buckets, scales, formats and resolves every range; these views draw
// it and send `select {key}`, `toggleSeries {id}`, `choose {preset}`, `applyCustom` and `refresh`.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import Charts
import SwiftUI

// MARK: kn.chart

/// One drawn point: the x index and label, the series and its value.
struct ChartPoint: Identifiable {
    let x: Int
    let label: String
    let series: String
    let value: Double
    var id: String { "\(series)#\(x)" }
}

struct ChartNode: View {
    let node: NodeRecord
    let session: RenderSession
    @Environment(\.keltaTheme) private var theme
    @Environment(\.colorScheme) private var scheme
    @State private var tableShown = false
    @State private var selected: String?

    var body: some View {
        let model = node.model ?? .null
        let testId = node.props["testId"]?.string ?? "kn-chart"
        let title = node.props["title"]?.string ?? ""
        VStack(alignment: .leading, spacing: 8) {
            if !title.isEmpty { Text(title).font(.headline).accessibilityAddTraits(.isHeader) }
            switch model["data"]?.string {
            case "ready":
                if model["empty"]?.bool == true {
                    Text(session.copy.text("blocks.chart.empty")).foregroundStyle(.secondary).accessibilityIdentifier("\(testId)-empty")
                } else {
                    ready(model, title: title, testId: testId)
                }
            case "error":
                ErrorNotice(testId: "\(testId)-error", title: session.copy.text("blocks.chart.failed"), retry: { send("$retry") }, copy: session.copy)
            default:
                ModelLoading(text: nil, session: session).frame(height: height).accessibilityIdentifier("\(testId)-loading")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var height: CGFloat {
        switch node.props["height"]?.string {
        case "sm": 160
        case "lg": 360
        default: 240
        }
    }

    @ViewBuilder
    private func ready(_ model: JSONValue, title: String, testId: String) -> some View {
        let xValues = model["xValues"]?.array ?? []
        let labels = xValues.map { $0["text"]?.string ?? $0["label"]?.string ?? session.copy.text("blocks.chart.emptyKey") }
        let hidden = Set((model["hidden"]?.array ?? []).compactMap(\.string))
        let series = model["series"]?.array ?? []
        let shown = series.filter { !hidden.contains($0["id"]?.string ?? "") }
        let points = shown.flatMap { line -> [ChartPoint] in
            let name = line["label"]?.string ?? ""
            return (line["values"]?.array ?? []).enumerated().compactMap { index, value in
                guard let number = value.number, index < labels.count else { return nil }
                return ChartPoint(x: index, label: labels[index], series: name, value: number)
            }
        }
        let stacked = node.props["stacked"]?.bool == true
        let palette = theme?.chart.colors(for: scheme) ?? [.blue, .orange, .green, .purple, .red, .teal, .pink, .brown]
        let names = series.map { $0["label"]?.string ?? "" }
        if series.count > 1 {
            HStack(spacing: 12) {
                ForEach(series.indices, id: \.self) { index in
                    let line = series[index]
                    let off = hidden.contains(line["id"]?.string ?? "")
                    Button { send("toggleSeries", ["id": line["id"] ?? .null]) } label: {
                        Label { Text(line["label"]?.string ?? "") } icon: {
                            Circle().fill(palette[index % palette.count]).frame(width: 8, height: 8)
                        }
                        .opacity(off ? 0.4 : 1)
                    }
                    .buttonStyle(.borderless)
                    .font(.caption)
                    .accessibilityValue(off ? "hidden" : "shown")
                    .accessibilityIdentifier("\(testId)-legend-item")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("\(testId)-legend")
        }
        if model["orientation"]?.string == "horizontal" {
            HorizontalBars(model: model, labels: labels, stacked: stacked, palette: palette, testId: testId) { index in
                send("select", ["key": xValues[index]["key"] ?? .null])
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(summary(model, title: title))
            .accessibilityIdentifier("\(testId)-plot")
        } else {
            vertical(model, points: points, labels: labels, names: names, palette: palette, title: title, testId: testId)
        }
        if let truncated = model["truncated"], truncated.object != nil {
            Text(session.copy.format("blocks.chart.truncated", [
                "shown": Self.count(truncated["points"]?["shown"]),
                "total": Self.count(truncated["points"]?["total"]),
                "series": Self.count(truncated["series"]?["shown"]),
                "seriesTotal": Self.count(truncated["series"]?["total"]),
            ]))
            .font(.caption)
            .foregroundStyle(.secondary)
            .accessibilityIdentifier("\(testId)-truncated")
        }
        Button(session.copy.text(tableShown ? "blocks.chart.hideTable" : "blocks.chart.showTable")) { tableShown.toggle() }
            .buttonStyle(.borderless)
            .accessibilityIdentifier("\(testId)-table-toggle")
        if tableShown {
            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 4) {
                GridRow {
                    Text(session.copy.text("blocks.chart.x")).font(.caption.weight(.medium))
                    ForEach(series.indices, id: \.self) { Text(series[$0]["label"]?.string ?? "").font(.caption.weight(.medium)) }
                }
                ForEach(labels.indices, id: \.self) { index in
                    GridRow {
                        Text(labels[index])
                        ForEach(series.indices, id: \.self) { at in
                            let texts = series[at]["texts"]?.array ?? []
                            Text(index < texts.count ? texts[index].string ?? "" : "").monospacedDigit()
                        }
                    }
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("\(testId)-table")
        }
    }

    private func vertical(
        _ model: JSONValue, points: [ChartPoint], labels: [String], names: [String], palette: [Color], title: String, testId: String
    ) -> some View {
        let xValues = model["xValues"]?.array ?? []
        let kind = node.props["kind"]?.string ?? "bar"
        let stacked = node.props["stacked"]?.bool == true
        let ticks = model["yScales"]?.array?.first?["ticks"]?.array ?? []
        return Chart(points) { point in
            switch kind {
            case "line":
                LineMark(x: .value(session.copy.text("blocks.chart.x"), point.label), y: .value(point.series, point.value))
                    .foregroundStyle(by: .value("series", point.series))
            case "area":
                AreaMark(x: .value(session.copy.text("blocks.chart.x"), point.label), y: .value(point.series, point.value), stacking: stacked ? .standard : .unstacked)
                    .foregroundStyle(by: .value("series", point.series))
            default:
                if stacked {
                    BarMark(x: .value(session.copy.text("blocks.chart.x"), point.label), y: .value(point.series, point.value))
                        .foregroundStyle(by: .value("series", point.series))
                } else {
                    BarMark(x: .value(session.copy.text("blocks.chart.x"), point.label), y: .value(point.series, point.value))
                        .foregroundStyle(by: .value("series", point.series))
                        .position(by: .value("series", point.series))
                }
            }
        }
        .chartForegroundStyleScale(domain: names, range: names.indices.map { palette[$0 % palette.count] })
        .chartLegend(.hidden)
        .chartXScale(domain: labels)
        .chartYAxis {
            AxisMarks(values: ticks.compactMap { $0["value"]?.number }) { value in
                AxisGridLine()
                AxisValueLabel {
                    let label = ticks.first { $0["value"]?.number == value.as(Double.self) }?["label"]?.string ?? ""
                    Text(label)
                }
            }
        }
        .chartXSelection(value: $selected)
        .onChange(of: selected) { _, label in
            guard let label, let index = labels.firstIndex(of: label) else { return }
            send("select", ["key": xValues[index]["key"] ?? .null])
        }
        .frame(height: height)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(summary(model, title: title))
        .accessibilityIdentifier("\(testId)-plot")
    }

    private func summary(_ model: JSONValue, title: String) -> String {
        let summary = model["summary"] ?? .null
        let empty = session.copy.text("blocks.chart.emptyKey")
        let x: (JSONValue?) -> String = { point in
            guard let point, point.object != nil, point["empty"]?.bool != true else { return empty }
            return point["label"]?.string ?? empty
        }
        return session.copy.format("blocks.chart.summary", [
            "title": title,
            "kind": session.copy.text("blocks.chart.kind.\(summary["kind"]?.string ?? "bar")"),
            "series": (summary["series"]?.array ?? []).map { $0.string ?? empty }.joined(separator: ", "),
            "count": Self.count(summary["pointCount"]),
            "first": x(summary["first"]),
            "last": x(summary["last"]),
        ])
    }

    static func count(_ value: JSONValue?) -> String {
        value?.number.map { String(Int($0)) } ?? ""
    }

    private func send(_ name: String, _ payload: JSONValue? = nil) {
        session.dispatch(node.id, name, payload)
    }
}

/// `kn.chart`'s horizontal bars (kn-dev spec p8/36 R39): the label at the start, the value at the
/// bar's end, no value axis. Bars are measured in the core's exact domain; a label cut to one line
/// keeps its full text in the tooltip and in the data table.
struct HorizontalBars: View {
    struct Bar: Equatable {
        let series: Int
        /// Fractions of the domain.
        let start: Double
        let size: Double
        let text: String
    }

    let model: JSONValue
    let labels: [String]
    let stacked: Bool
    let palette: [Color]
    let testId: String
    let choose: (Int) -> Void
    @State private var width: CGFloat = 0

    /// One x value's bars: side by side, or end to end when stacked.
    static func bars(_ model: JSONValue, at index: Int, stacked: Bool) -> [Bar] {
        let low = model["domain"]?["min"]?.number ?? 0
        let high = model["domain"]?["max"]?.number ?? 1
        let span = high == low ? 1 : high - low
        let hidden = Set((model["hidden"]?.array ?? []).compactMap(\.string))
        var above = 0.0
        var below = 0.0
        return (model["series"]?.array ?? []).enumerated().compactMap { at, series in
            let values = series["values"]?.array ?? []
            let texts = series["texts"]?.array ?? []
            guard !hidden.contains(series["id"]?.string ?? ""), index < values.count, let value = values[index].number else { return nil }
            let from = !stacked ? 0 : value >= 0 ? above : below
            if value >= 0 { above += value } else { below += value }
            return Bar(
                series: at, start: (min(from, from + value) - low) / span, size: abs(value) / span,
                text: index < texts.count ? texts[index].string ?? "" : ""
            )
        }
    }

    var body: some View {
        // The label takes a third, and the longest bar leaves its value room.
        let labelWidth = max(64, width * 0.3)
        let track = max(1, width - labelWidth - 12 - 80)
        VStack(alignment: .leading, spacing: 6) {
            ForEach(labels.indices, id: \.self) { index in
                let bars = Self.bars(model, at: index, stacked: stacked)
                let lines = stacked ? [bars] : bars.map { [$0] }
                HStack(alignment: .center, spacing: 12) {
                    Text(labels[index]).lineLimit(1).truncationMode(.tail).help(labels[index])
                        .frame(width: labelWidth, alignment: .leading)
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(lines.indices, id: \.self) { at in line(lines[at], track: track) }
                    }
                }
                .font(.caption)
                .contentShape(Rectangle())
                .onTapGesture { choose(index) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private func line(_ bars: [Bar], track: CGFloat) -> some View {
        let end = bars.map { $0.start + $0.size }.max() ?? 0
        return ZStack(alignment: .leading) {
            ForEach(bars, id: \.series) { bar in
                RoundedRectangle(cornerRadius: 2)
                    .fill(palette[bar.series % palette.count])
                    .frame(width: track * bar.size, height: 14)
                    .offset(x: track * bar.start)
            }
            Text(bars.map(\.text).joined(separator: " · ")).monospacedDigit().fixedSize().offset(x: track * end + 6)
        }
        .frame(minHeight: 16, alignment: .leading)
    }
}

// MARK: kn.date-range-input

/// The range picker (p2/43): the first presets inline, the rest under More, Custom with From and
/// To, Refresh, and the core's problem with the range.
struct DateRangeNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var from = ""
    @State private var to = ""
    @State private var custom = false

    var body: some View {
        let model = node.model ?? .null
        let presets = model["presets"]?.array ?? []
        let inline = Int(model["inline"]?.number ?? 3)
        let time = model["granularity"]?.string != "date"
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                ForEach(Array(presets.prefix(inline).enumerated()), id: \.offset) { _, preset in
                    let key = preset["key"]?.string ?? ""
                    Button(text(preset)) { choose(key) }
                        .buttonStyle(.bordered)
                        .tint(preset["selected"]?.bool == true ? .accentColor : .secondary)
                        .accessibilityAddTraits(preset["selected"]?.bool == true ? .isSelected : [])
                        .accessibilityIdentifier("kn-date-range-preset-\(key)")
                }
                if presets.count > inline {
                    Menu(session.copy.text("blocks.dateRange.more")) {
                        ForEach(Array(presets.dropFirst(inline).enumerated()), id: \.offset) { _, preset in
                            let key = preset["key"]?.string ?? ""
                            Button(text(preset)) { choose(key) }.accessibilityIdentifier("kn-date-range-preset-\(key)")
                        }
                    }
                    .fixedSize()
                    .accessibilityIdentifier("kn-date-range-more")
                }
                Button(session.copy.text("blocks.dateRange.custom")) {
                    custom.toggle()
                    from = model["from"]?.string ?? ""
                    to = model["to"]?.string ?? ""
                }
                .buttonStyle(.bordered)
                .tint(model["selected"]?.string == "custom" ? .accentColor : .secondary)
                .accessibilityIdentifier("kn-date-range-custom")
                Button(session.copy.text("blocks.dateRange.refresh")) { session.dispatch(node.id, "refresh") }
                    .buttonStyle(.borderless)
                    .accessibilityIdentifier("kn-date-range-refresh")
            }
            if custom || model["custom"]?.bool == true {
                HStack(alignment: .bottom) {
                    LocalDateControl(text: from.isEmpty ? model["from"]?.string ?? "" : from, time: time, label: session.copy.text("blocks.dateRange.from")) { from = $0 }
                        .accessibilityIdentifier("kn-date-range-from")
                    LocalDateControl(text: to.isEmpty ? model["to"]?.string ?? "" : to, time: time, label: session.copy.text("blocks.dateRange.to")) { to = $0 }
                        .accessibilityIdentifier("kn-date-range-to")
                    Button(session.copy.text("blocks.dateRange.apply")) {
                        session.dispatch(node.id, "applyCustom", [
                            "from": .string(from.isEmpty ? model["from"]?.string ?? "" : from),
                            "to": .string(to.isEmpty ? model["to"]?.string ?? "" : to),
                        ])
                    }
                    .accessibilityIdentifier("kn-date-range-apply")
                }
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("kn-date-range-custom-range")
            }
            if let problem = model["problem"]?.string {
                Text(session.copy.text(problem)).foregroundStyle(.red).accessibilityIdentifier("kn-date-range-problem")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(node.props["label"]?.string ?? session.copy.text("blocks.dateRange.label"))
    }

    private func text(_ preset: JSONValue) -> String {
        preset["text"]?.string ?? session.copy.format("blocks.dateRange.presetKey", ["key": preset["key"]?.string ?? ""])
    }

    private func choose(_ key: String) {
        custom = false
        session.dispatch(node.id, "choose", ["preset": .string(key)])
    }
}
#endif
