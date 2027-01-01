// The chart keys of the apple renderer (kn-dev spec p8/02 R44; p2/43): `kn.chart` with Swift
// Charts over the core's series, x values and y ticks, and `kn.date-range-input` over the core's
// presets and range. The core buckets, scales, formats and resolves every range; these views draw
// it and send `select {key}`, `toggleSeries {id}`, `choose {preset}`, `applyCustom` and `refresh`.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import Charts
import SwiftUI

// MARK: kn.chart

struct ChartNode: View {
    let node: NodeRecord
    let session: RenderSession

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
                    ChartFigure(
                        chart: ChartModel(model, props: node.props, copy: session.copy), title: title, height: height, testId: testId, copy: session.copy,
                        // A press that changes nothing is not offered as a button.
                        chooses: model["drill"]?.bool == true || node.events.contains("select"), send: send
                    )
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

    private func send(_ name: String, _ payload: JSONValue? = nil) {
        session.dispatch(node.id, name, payload)
    }
}

/// The drawn chart: its legend, the plot with its cursor, the words under it and the data table.
struct ChartFigure: View {
    let chart: ChartModel
    let title: String
    let height: CGFloat
    let testId: String
    let copy: RendererCopy
    let chooses: Bool
    let send: @MainActor (_ name: String, _ payload: JSONValue?) -> Void
    /// Nil follows the system's Differentiate Without Color.
    var symbols: Bool?
    @Environment(\.keltaTheme) private var theme
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiates
    @State private var tableShown = false
    @State private var cursor: Int?

    private var palette: [Color] { theme?.chart.colors(for: scheme) ?? [.blue, .orange, .green, .purple, .red, .teal, .pink, .brown] }
    private var marked: Bool { symbols ?? differentiates }

    var body: some View {
        if chart.series.count > 1 { legend }
        plot.modifier(ChartStop(
            chart: chart, title: title, testId: testId, cursor: $cursor, press: chooses ? { choose($0, nil) } : nil
        ))
        // Always its line's height, so the cursor moves nothing.
        Text(cursor.map(chart.said) ?? " ")
            .font(.caption)
            .foregroundStyle(.secondary)
            .accessibilityHidden(cursor == nil)
            .accessibilityIdentifier("\(testId)-readout")
        if let across = chart.across {
            caption(copy.format("blocks.chart.axes", ["across": across.name, "up": across.up]), "axes")
        }
        // Sideways bars have no room for the line's words, so they stand under them.
        if chart.horizontal, let reference = chart.reference { caption(reference.said, "reference") }
        if let instead = chart.instead { caption(instead, "instead") }
        if let truncated = chart.truncated { caption(truncated, "truncated") }
        Button(copy.text(tableShown ? "blocks.chart.hideTable" : "blocks.chart.showTable")) { tableShown.toggle() }
            .buttonStyle(.borderless)
            .accessibilityIdentifier("\(testId)-table-toggle")
        if tableShown { ChartTable(chart: chart, testId: testId) }
    }

    @ViewBuilder
    private var plot: some View {
        if chart.kind == .share {
            ChartRing(chart: chart, side: height, palette: palette, symbols: marked, testId: testId, cursor: $cursor, chooses: chooses) { choose($0, nil) }
        } else if chart.horizontal {
            HorizontalBars(chart: chart, palette: palette, symbols: marked, choose: choose)
        } else {
            UprightChart(chart: chart, height: height, palette: palette, symbols: marked, cursor: $cursor, choose: choose)
        }
    }

    /// One row, or columns where the names need more room.
    private var legend: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) { entries }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 96), spacing: 12, alignment: .leading)], alignment: .leading, spacing: 8) { entries }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(testId)-legend")
    }

    private var entries: some View {
        ForEach(chart.series) { one in
            let off = chart.hidden.contains(one.id)
            Button { send("toggleSeries", ["id": .string(one.id)]) } label: {
                Label { Text(one.name).lineLimit(1) } icon: { swatch(one.index) }.opacity(off ? 0.4 : 1)
            }
            .buttonStyle(.borderless)
            .font(.caption)
            .accessibilityValue(off ? "hidden" : "shown")
            .accessibilityIdentifier("\(testId)-legend-item")
        }
    }

    /// As its series is drawn: a line's dash, a point's symbol.
    @ViewBuilder
    private func swatch(_ one: Int) -> some View {
        let color = palette[one % palette.count]
        switch chart.kind {
        case .line:
            Path { path in
                path.move(to: CGPoint(x: 0, y: 4))
                path.addLine(to: CGPoint(x: 20, y: 4))
            }
            .stroke(color, style: ChartCue.line(one))
            .frame(width: 20, height: 8)
        case .scatter: ChartSymbol(series: one, color: color)
        default: if marked { ChartSymbol(series: one, color: color) } else { Circle().fill(color).frame(width: 8, height: 8) }
        }
    }

    private func caption(_ text: String, _ id: String) -> some View {
        Text(text).font(.caption).foregroundStyle(.secondary).accessibilityIdentifier("\(testId)-\(id)")
    }

    /// `drill {x, series}` where a point opens its records, else `select {key}`.
    private func choose(_ x: Int, _ series: String?) {
        guard chart.keys.indices.contains(x) else { return }
        if chart.drill {
            var payload: [String: JSONValue] = ["x": .number(Double(x))]
            if let series { payload["series"] = .string(series) }
            send("drill", .object(payload))
        } else {
            send("select", ["key": chart.keys[x]])
        }
    }
}

/// A series' symbol.
struct ChartSymbol<Style: ShapeStyle>: View {
    let series: Int
    let color: Style
    var size: CGFloat = 9

    var body: some View {
        ChartCue.symbol(series).fill(color).frame(width: size, height: size).accessibilityHidden(true)
    }
}

/// The chart as one element (p2/43 R18): its sentence, the x value under the cursor, and the audio
/// graph. The arrows, Home and End move the cursor; Return, or a press, chooses it.
struct ChartStop: ViewModifier {
    let chart: ChartModel
    let title: String
    let testId: String
    @Binding var cursor: Int?
    /// Nil when a press changes nothing.
    let press: ((Int) -> Void)?

    func body(content: Content) -> some View {
        // A ring's parts are elements of their own beside it (`ChartRing`).
        content
            .focusable()
            .onKeyPress(phases: [.down, .repeat]) { keyed($0.key) }
            .accessibilityElement(children: chart.kind == .share ? .contain : .ignore)
            .modifier(Described(chart: chart, title: title, testId: testId, cursor: $cursor, press: press, on: chart.kind != .share))
    }

    private func keyed(_ key: KeyEquivalent) -> KeyPress.Result {
        if key == .return {
            guard let cursor, let press else { return .ignored }
            press(cursor)
            return .handled
        }
        guard let next = Self.moved(cursor, key, count: chart.xTexts.count, rows: chart.horizontal || chart.kind == .share) else { return .ignored }
        cursor = next
        return .handled
    }

    /// Where a key takes the cursor; `rows` stand under one another, so up and down move too.
    static func moved(_ cursor: Int?, _ key: KeyEquivalent, count: Int, rows: Bool) -> Int? {
        guard count > 0 else { return nil }
        switch key {
        case .rightArrow: return min(count - 1, (cursor ?? -1) + 1)
        case .leftArrow: return max(0, (cursor ?? 0) - 1)
        case .downArrow where rows: return min(count - 1, (cursor ?? -1) + 1)
        case .upArrow where rows: return max(0, (cursor ?? 0) - 1)
        case .home: return 0
        case .end: return count - 1
        default: return nil
        }
    }

    /// The words of the drawing itself.
    struct Described: ViewModifier {
        let chart: ChartModel
        let title: String
        let testId: String
        @Binding var cursor: Int?
        let press: ((Int) -> Void)?
        var on = true

        func body(content: Content) -> some View {
            if on {
                let described = content
                    .accessibilityLabel(chart.summary)
                    .accessibilityValue(cursor.map(chart.said) ?? "")
                    .accessibilityAdjustableAction { direction in
                        cursor = ChartStop.moved(cursor, direction == .increment ? .rightArrow : .leftArrow, count: chart.xTexts.count, rows: false)
                    }
                    .accessibilityChartDescriptor(ChartDescription(chart: chart, title: title))
                    .accessibilityIdentifier("\(testId)-plot")
                if let press {
                    described.accessibilityAction { if let cursor { press(cursor) } }
                } else {
                    described
                }
            } else {
                content
            }
        }
    }
}

/// Bars, lines, areas and points, by Swift Charts on the core's ticks. An x value is known by its
/// index, never its text: two may read the same.
struct UprightChart: View {
    let chart: ChartModel
    let height: CGFloat
    let palette: [Color]
    let symbols: Bool
    @Binding var cursor: Int?
    let choose: (Int, String?) -> Void
    @State private var selected: String?
    @State private var width: CGFloat = 640

    /// What the axes leave of the height and the width, about.
    private static let margin = CGSize(width: 60, height: 32)

    var body: some View {
        let scale = chart.up(height: height - Self.margin.height)
        let room = width - Self.margin.width
        let ids = chart.series.map(\.id)
        let plot = Chart {
            ForEach(chart.marks) { mark in drawn(mark) }
            if let reference = chart.reference { line(reference) }
            if let cursor, chart.kind != .scatter {
                RuleMark(x: .value("x", String(cursor)))
                    .foregroundStyle(ThemeColor(.fg))
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 2]))
            }
        }
        .chartForegroundStyleScale(domain: ids, range: ids.indices.map { palette[$0 % palette.count] })
        .chartSymbolScale(domain: ids, range: ids.indices.map(ChartCue.symbol))
        .chartLineStyleScale(domain: ids, range: ids.indices.map { chart.kind == .line ? ChartCue.line($0) : StrokeStyle(lineWidth: 2) })
        .chartLegend(.hidden)
        .chartYScale(domain: scale.range)
        .chartYAxis {
            AxisMarks(values: scale.ticks.map(\.value)) { value in
                AxisGridLine()
                AxisValueLabel { Text(Self.label(scale, value)) }
            }
        }
        Group {
            if chart.across != nil {
                let wide = chart.acrossScale(width: room)
                plot
                    .chartXScale(domain: wide.range, range: .plotDimension(padding: 12))
                    .chartXAxis {
                        AxisMarks(values: wide.ticks.map(\.value)) { value in
                            AxisGridLine()
                            AxisValueLabel(anchor: .top, horizontalSpacing: 0) { Text(Self.label(wide, value)) }
                        }
                    }
                    .chartOverlay { proxy in pressed(proxy) }
            } else {
                let ticks = chart.xTicks(width: room)
                let based = plot
                    .chartXScale(domain: chart.xTexts.indices.map(String.init))
                    .chartXAxis {
                        AxisMarks(values: ticks.map(String.init)) { value in
                            AxisValueLabel {
                                // A long name is cut, not drawn over the next one.
                                Text(value.as(String.self).flatMap(Int.init).map(chart.xTick) ?? "")
                                    .lineLimit(1)
                                    .frame(maxWidth: max(24, room / CGFloat(max(1, ticks.count)) - 4))
                            }
                        }
                    }
                if chart.drill {
                    based.chartOverlay { proxy in pressed(proxy) }
                } else {
                    based
                        .chartXSelection(value: $selected)
                        .onChange(of: selected) { _, now in
                            guard let x = now.flatMap(Int.init) else { return }
                            cursor = x
                            choose(x, nil)
                        }
                }
            }
        }
        .frame(height: height)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private static func label(_ scale: ChartModel.Scale, _ value: AxisValue) -> String {
        scale.ticks.first { $0.value == value.as(Double.self) }?.label ?? ""
    }

    @ChartContentBuilder
    private func drawn(_ mark: ChartModel.Mark) -> some ChartContent {
        let id = chart.series[mark.series].id
        let x = PlottableValue.value("x", String(mark.x))
        let to = PlottableValue.value("y", mark.to)
        switch chart.kind {
        case .line:
            LineMark(x: x, y: to, series: .value("run", "\(id)#\(mark.run)"))
                .foregroundStyle(by: .value("series", id))
                .lineStyle(by: .value("series", id))
            // A value between two gaps still shows.
            if mark.alone { PointMark(x: x, y: to).foregroundStyle(by: .value("series", id)).symbolSize(16) }
        case .area:
            AreaMark(x: x, yStart: .value("from", mark.from), yEnd: to, series: .value("run", "\(id)#\(mark.run)"))
                .foregroundStyle(by: .value("series", id))
                .opacity(0.25)
            LineMark(x: x, y: to, series: .value("edge", "\(id)#\(mark.run)"))
                .foregroundStyle(by: .value("series", id))
                .lineStyle(by: .value("series", id))
            if symbols || mark.alone {
                PointMark(x: x, y: to).foregroundStyle(by: .value("series", id)).symbol(by: .value("series", id)).symbolSize(symbols ? 40 : 16)
            }
        case .scatter:
            if let across = chart.across, across.values.indices.contains(mark.x), let value = across.values[mark.x] {
                PointMark(x: .value("x", value), y: to)
                    .foregroundStyle(by: .value("series", id))
                    .symbol(by: .value("series", id))
                    .symbolSize(cursor == mark.x ? 140 : 60)
                    .opacity(cursor == mark.x ? 1 : 0.75)
            }
        case .bar, .share:
            let bar = BarMark(
                x: x, yStart: .value("from", mark.from), yEnd: to,
                width: .ratio(chart.stack == .none ? 1 : ChartModel.bandFill)
            )
            .foregroundStyle(by: .value("series", id))
            .annotation(position: .overlay) {
                if symbols, chart.series.count > 1 { ChartSymbol(series: mark.series, color: ThemeColor(.bg), size: 8) }
            }
            if chart.stack == .none {
                bar.position(by: .value("series", id), span: .ratio(ChartModel.bandFill))
            } else {
                bar
            }
        }
    }

    private func line(_ reference: ChartModel.Reference) -> some ChartContent {
        RuleMark(y: .value("reference", reference.value))
            .foregroundStyle(ThemeColor(.fg))
            .lineStyle(StrokeStyle(lineWidth: 1, dash: [6, 4]))
            .annotation(position: .top, alignment: .trailing, spacing: 2, overflowResolution: .init(x: .fit(to: .chart), y: .fit(to: .chart))) {
                Text(reference.said).font(.caption2).padding(.horizontal, 3).background(ThemeColor(.bg).opacity(0.8), in: RoundedRectangle(cornerRadius: 3))
            }
    }

    /// A tap chooses what is under it; a pointer reads it.
    private func pressed(_ proxy: ChartProxy) -> some View {
        GeometryReader { geometry in
            let origin = proxy.plotFrame.map { geometry[$0].origin } ?? .zero
            Rectangle().fill(.clear).contentShape(Rectangle())
                .onContinuousHover { phase in
                    if case let .active(at) = phase { cursor = hit(CGPoint(x: at.x - origin.x, y: at.y - origin.y), proxy)?.x } else { cursor = nil }
                }
                .gesture(SpatialTapGesture().onEnded { tap in
                    guard let hit = hit(CGPoint(x: tap.location.x - origin.x, y: tap.location.y - origin.y), proxy) else { return }
                    cursor = hit.x
                    choose(hit.x, hit.series)
                })
        }
    }

    private func hit(_ at: CGPoint, _ proxy: ChartProxy) -> (x: Int, series: String?)? {
        guard let across = chart.across else {
            guard let key = proxy.value(atX: at.x, as: String.self), let x = Int(key) else { return nil }
            guard let band = proxy.positionRange(forX: key), band.upperBound > band.lowerBound, let value = proxy.value(atY: at.y, as: Double.self) else { return (x, nil) }
            return (x, chart.series(pressed: x, band: (at.x - band.lowerBound) / (band.upperBound - band.lowerBound), value: value))
        }
        // The nearest point a finger's width away.
        let near = chart.marks.compactMap { mark -> (mark: ChartModel.Mark, away: CGFloat)? in
            guard across.values.indices.contains(mark.x), let value = across.values[mark.x], let point = proxy.position(for: (x: value, y: mark.to)) else { return nil }
            return (mark, hypot(point.x - at.x, point.y - at.y))
        }.min { $0.away < $1.away }
        guard let near, near.away <= 22 else { return nil }
        return (near.mark.x, chart.series[near.mark.series].id)
    }
}

/// `kn.chart`'s share (kn-dev spec p11/04 R27): a ring with the total in its hole, and each part's
/// name, percent and value beside it, or under it where there is no room.
struct ChartRing: View {
    let chart: ChartModel
    let side: CGFloat
    let palette: [Color]
    let symbols: Bool
    let testId: String
    @Binding var cursor: Int?
    let chooses: Bool
    let choose: (Int) -> Void

    /// The hole, of the ring's radius.
    private static let hole = 0.62

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 24) {
                ring
                list.frame(minWidth: 220, maxWidth: 420)
            }
            VStack(alignment: .leading, spacing: 12) {
                ring.frame(maxWidth: .infinity)
                list
            }
        }
    }

    private var ring: some View {
        Chart(chart.parts) { part in
            SectorMark(angle: .value("share", part.share), innerRadius: .ratio(Self.hole), angularInset: 1)
                .foregroundStyle(palette[part.id % palette.count])
                .opacity(cursor == nil || cursor == part.x ? 1 : 0.5)
                .annotation(position: .overlay) {
                    if symbols { ChartSymbol(series: part.id, color: ThemeColor(.bg)) }
                }
        }
        .chartLegend(.hidden)
        .overlay {
            Text(chart.total)
                .font(.headline)
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.5)
                .frame(maxWidth: side * 0.55)
        }
        .frame(width: side, height: side)
        .contentShape(Circle())
        .gesture(SpatialTapGesture().onEnded { tap in
            guard let x = Self.turn(tap.location, side: side).flatMap(chart.part)?.x else { return }
            cursor = x
            choose(x)
        })
        .accessibilityElement(children: .ignore)
        .modifier(ChartStop.Described(chart: chart, title: title, testId: testId, cursor: $cursor, press: chooses ? choose : nil))
    }

    private var title: String { chart.series.first?.name ?? "" }

    /// How far round the ring a point is, clockwise from the top; nil in its hole and outside it.
    static func turn(_ at: CGPoint, side: CGFloat) -> Double? {
        let (x, y) = (at.x - side / 2, at.y - side / 2)
        let radius = hypot(x, y)
        guard radius <= side / 2, radius >= side / 2 * hole else { return nil }
        let turn = atan2(x, -y) / (2 * .pi)
        return turn < 0 ? turn + 1 : turn
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(chart.parts) { part in
                if chooses, let x = part.x {
                    Button {
                        cursor = x
                        choose(x)
                    } label: { row(part) }
                    .buttonStyle(.plain)
                    .modifier(Named(part: part, testId: testId))
                } else {
                    row(part).accessibilityElement(children: .ignore).modifier(Named(part: part, testId: testId))
                }
            }
        }
    }

    private struct Named: ViewModifier {
        let part: ChartModel.Part
        let testId: String

        func body(content: Content) -> some View {
            content
                .accessibilityLabel([part.name, part.percent, part.text].joined(separator: ", "))
                .accessibilityIdentifier("\(testId)-part")
        }
    }

    private func row(_ part: ChartModel.Part) -> some View {
        let color = palette[part.id % palette.count]
        return HStack(spacing: 8) {
            if symbols { ChartSymbol(series: part.id, color: color, size: 11) } else { RoundedRectangle(cornerRadius: 2).fill(color).frame(width: 11, height: 11) }
            Text(part.name).lineLimit(1).truncationMode(.tail).help(part.name)
            Spacer(minLength: 8)
            Text(part.percent).frame(minWidth: 44, alignment: .trailing)
            Text(part.text).foregroundStyle(.secondary).frame(minWidth: 56, alignment: .trailing)
        }
        .font(.callout)
        .monospacedDigit()
        .fontWeight(cursor != nil && cursor == part.x ? .semibold : .regular)
        .contentShape(Rectangle())
    }
}

/// `kn.chart`'s horizontal bars (kn-dev spec p8/36 R39): the label at the start, the value at the
/// bar's end, no value axis. Bars are measured in the core's exact domain; a label cut to one line
/// keeps its full text in the tooltip and in the data table.
struct HorizontalBars: View {
    let chart: ChartModel
    let palette: [Color]
    let symbols: Bool
    let choose: (Int, String?) -> Void
    @State private var width: CGFloat = 0

    var body: some View {
        // The label takes a third, and the longest bar leaves its value room.
        let labelWidth = max(64, width * 0.3)
        let track = max(1, width - labelWidth - 12 - 80)
        let marks = Dictionary(grouping: chart.marks, by: \.x)
        VStack(alignment: .leading, spacing: 6) {
            ForEach(chart.xTexts.indices, id: \.self) { x in
                let bars = marks[x] ?? []
                let lines = chart.stack == .none ? bars.map { [$0] } : [bars]
                HStack(alignment: .center, spacing: 12) {
                    Text(chart.xTexts[x]).lineLimit(1).truncationMode(.tail).help(chart.xTexts[x])
                        .frame(width: labelWidth, alignment: .leading)
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(lines.indices, id: \.self) { at in line(lines[at], x: x, track: track) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .font(.caption)
                .contentShape(Rectangle())
                .onTapGesture { choose(x, nil) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private func line(_ bars: [ChartModel.Mark], x: Int, track: CGFloat) -> some View {
        let end = bars.map { chart.fraction(max($0.from, $0.to)) }.max() ?? 0
        let words = bars.map { chart.text($0.series, at: x) }.joined(separator: " · ")
        return ZStack(alignment: .leading) {
            ForEach(bars) { bar($0, x: x, track: track) }
            if let reference = chart.reference { rule.offset(x: track * chart.fraction(reference.value)) }
            Text(words).monospacedDigit().fixedSize()
                .background(ThemeColor(.bg).opacity(0.8))
                .offset(x: track * end + 6)
        }
        .frame(minHeight: 16, alignment: .leading)
    }

    /// The reference line in one line of bars, reaching the next one's.
    private var rule: some View {
        GeometryReader { geometry in
            Path { path in
                path.move(to: .zero)
                path.addLine(to: CGPoint(x: 0, y: geometry.size.height))
            }
            .stroke(ThemeColor(.fg), style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
        }
        .frame(width: 1, height: 22)
        .frame(height: 16)
        .allowsHitTesting(false)
    }

    private func bar(_ mark: ChartModel.Mark, x: Int, track: CGFloat) -> some View {
        let start = chart.fraction(min(mark.from, mark.to))
        let end = chart.fraction(max(mark.from, mark.to))
        return RoundedRectangle(cornerRadius: 2)
            .fill(palette[mark.series % palette.count])
            .frame(width: track * (end - start), height: 14)
            .overlay {
                if symbols, chart.series.count > 1 { ChartSymbol(series: mark.series, color: ThemeColor(.bg), size: 8) }
            }
            .contentShape(Rectangle())
            .onTapGesture { choose(x, chart.series[mark.series].id) }
            .offset(x: track * start)
    }
}

/// The chart's data table: every value, a scatter's two, and the reference line's.
struct ChartTable: View {
    let chart: ChartModel
    let testId: String

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 4) {
            GridRow {
                Text(chart.xName)
                if let across = chart.across { Text(across.name) }
                ForEach(chart.series) { Text($0.name) }
            }
            .font(.caption.weight(.medium))
            ForEach(chart.xTexts.indices, id: \.self) { x in
                GridRow {
                    Text(chart.xTexts[x])
                    if let across = chart.across { Text(across.texts.indices.contains(x) ? across.texts[x] : "").monospacedDigit() }
                    ForEach(chart.series) { Text(chart.text($0.index, at: x)).monospacedDigit() }
                }
            }
            if let reference = chart.reference {
                GridRow {
                    Text(reference.name)
                    Text(reference.text).monospacedDigit().gridCellColumns(chart.series.count + (chart.across == nil ? 0 : 1))
                }
                .foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(testId)-table")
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
