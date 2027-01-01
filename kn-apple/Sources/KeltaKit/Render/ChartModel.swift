// `kn.chart`'s ready model, read once for its views (kn-dev spec p2/43, p11/04 R26-R31): the kind
// that is drawn, each mark's two ends in the units of the value axis, the ticks that fit, and every
// word and number as the core formatted it. No pixels: Swift Charts has those. The same reading is
// the description an assistive client gets (`descriptor`), so a picture and its words cannot differ.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import Accessibility
import Charts
import SwiftUI

struct ChartModel {
    enum Kind: String { case bar, line, area, share, scatter }
    enum Stack { case none, sum, percent }

    struct Series: Identifiable {
        let index: Int
        let id: String
        let name: String
        let values: [Double?]
        let texts: [String]
        /// With a percent stack: each value's part of its column.
        let shares: [String?]
    }

    /// One drawn value, from `from` to `to` on the value axis.
    struct Mark: Identifiable, Equatable {
        /// The index in `series`.
        let series: Int
        /// The index in the model's `xValues`.
        let x: Int
        let from: Double
        let to: Double
        /// Which unbroken stretch of its series it is in: a missing value ends one.
        let run: Int
        /// Whether that stretch is this value alone.
        var alone = false
        var id: String { "\(series)#\(x)" }
    }

    struct Part: Identifiable {
        let id: Int
        /// Nil for a part made of several: it stands for no one record set, so it is not pressed.
        let x: Int?
        let name: String
        let text: String
        let percent: String
        let share: Double
    }

    struct Scale {
        struct Tick { let value: Double, label: String }
        let min: Double
        let max: Double
        let ticks: [Tick]
        var range: ClosedRange<Double> { min ... max }
    }

    struct Reference {
        let value: Double
        let name: String
        let text: String
        var said: String { "\(name): \(text)" }
    }

    /// A scatter's values across, and the names of its two values.
    struct Across {
        let name: String
        let up: String
        let values: [Double?]
        let texts: [String]
    }

    let kind: Kind
    let stack: Stack
    let horizontal: Bool
    let drill: Bool
    let series: [Series]
    let hidden: Set<String>
    let keys: [JSONValue]
    let xTexts: [String]
    let marks: [Mark]
    let parts: [Part]
    let total: String
    let across: Across?
    let reference: Reference?
    /// The chart in one sentence, with its reference line (p2/43 R18, p11/04 R29).
    let summary: String
    /// Why bars are drawn and not the kind asked for.
    let instead: String?
    let truncated: String?
    /// The name of the x values.
    let xName: String
    private let model: JSONValue
    private let empty: String

    var shown: [Series] { series.filter { !hidden.contains($0.id) } }

    init(_ model: JSONValue, props: [String: JSONValue] = [:], copy: RendererCopy) {
        self.model = model
        let empty = copy.text("blocks.chart.emptyKey")
        self.empty = empty
        let kind = Kind(rawValue: model["kind"]?.string ?? "") ?? .bar
        self.kind = kind
        let stack: Stack = kind != .bar && kind != .area ? .none
            : model["stacked"]?.string == "percent" ? .percent
            : model["stacked"]?.bool == true ? .sum : .none
        self.stack = stack
        horizontal = model["orientation"]?.string == "horizontal"
        drill = model["drill"]?.bool == true
        let hidden = Set((model["hidden"]?.array ?? []).compactMap(\.string))
        self.hidden = hidden
        let xValues = model["xValues"]?.array ?? []
        keys = xValues.map { $0["key"] ?? .null }
        let xTexts = xValues.map { $0["text"]?.string ?? $0["label"]?.string ?? empty }
        self.xTexts = xTexts
        let series = (model["series"]?.array ?? []).enumerated().map { index, one in
            Series(
                index: index, id: one["id"]?.string ?? "", name: one["label"]?.string ?? empty,
                values: xValues.indices.map { one["values"]?[$0]?.number },
                texts: (one["texts"]?.array ?? []).map { $0.string ?? "" },
                shares: (one["shares"]?.array ?? []).map(\.string)
            )
        }
        self.series = series
        marks = kind == .share ? [] : Self.marks(series.filter { !hidden.contains($0.id) }, stack: stack, count: xValues.count)
        parts = (model["share"]?["parts"]?.array ?? []).enumerated().map { index, part in
            Part(
                id: index, x: part["xIndex"]?.number.map { Int($0) },
                name: part["label"]?.string ?? (part["other"]?.bool == true ? copy.text("blocks.chart.other") : empty),
                text: part["text"]?.string ?? "", percent: part["percent"]?.string ?? "", share: part["share"]?.number ?? 0
            )
        }
        total = model["share"]?["total"]?.string ?? ""
        xName = copy.text("blocks.chart.x")
        across = model["across"]?.object.map { across in
            Across(
                name: across["label"]?.string ?? copy.text("blocks.chart.x"),
                up: props["measures"]?[1]?["label"]?.string ?? series.first?.name ?? empty,
                values: (across["values"]?.array ?? []).map(\.number),
                texts: (across["texts"]?.array ?? []).map { $0.string ?? "" }
            )
        }
        let reference = model["reference"]?.object.flatMap { one in
            one["value"]?.number.map { value in
                Reference(
                    value: value,
                    name: one["label"]?.string ?? copy.text("blocks.chart.reference.\(one["kind"]?.string ?? "value")"),
                    text: one["text"]?.string ?? ""
                )
            }
        }
        self.reference = reference
        instead = model["instead"]?.string.map { copy.text("blocks.chart.instead.\($0)") }
        truncated = model["truncated"]?.object.map { cut in
            copy.format("blocks.chart.truncated", [
                "shown": Self.count(cut["points"]?["shown"]),
                "total": Self.count(cut["points"]?["total"]),
                "series": Self.count(cut["series"]?["shown"]),
                "seriesTotal": Self.count(cut["series"]?["total"]),
            ])
        }
        let said = model["summary"] ?? .null
        let sentence = copy.format("blocks.chart.summary", [
            "title": props["title"]?.string ?? "",
            "kind": copy.text("blocks.chart.kind.\(said["kind"]?.string ?? kind.rawValue)"),
            "series": (said["series"]?.array ?? []).map { $0.string ?? empty }.joined(separator: ", "),
            "count": Self.count(said["pointCount"]),
            "first": xTexts.first ?? empty,
            "last": xTexts.last ?? empty,
        ])
        summary = reference.map { "\(sentence). \($0.said)" } ?? sentence
    }

    static func count(_ value: JSONValue?) -> String {
        value?.number.map { String(Int($0)) } ?? ""
    }

    /// Each shown value's two ends: from 0, or on the values before it in its column, those below
    /// zero downwards. In a percent stack a value is its part of the column's sum without signs.
    private static func marks(_ shown: [Series], stack: Stack, count: Int) -> [Mark] {
        let whole = (0 ..< count).map { x in
            let sum = stack == .percent ? shown.reduce(0) { $0 + abs($1.values[x] ?? 0) } : 1
            return sum == 0 ? 1 : sum
        }
        var above = Array(repeating: 0.0, count: count)
        var below = above
        return shown.flatMap { one -> [Mark] in
            var out: [Mark] = []
            var run = 0
            for x in 0 ..< count {
                guard let value = one.values[x] else {
                    run += 1
                    continue
                }
                let part = value / whole[x]
                let from = stack == .none ? 0 : value >= 0 ? above[x] : below[x]
                if value >= 0 { above[x] += part } else { below[x] += part }
                out.append(Mark(series: one.index, x: x, from: from, to: from + part, run: run))
            }
            let sizes = Dictionary(grouping: out, by: \.run).mapValues(\.count)
            return out.map { mark in
                var mark = mark
                mark.alone = sizes[mark.run] == 1
                return mark
            }
        }
    }

    // MARK: Axes

    /// The core's ticks for the room there is: one per 40 points up, one per 72 across.
    static func scale(_ scales: JSONValue?, room: CGFloat, spacing: CGFloat) -> Scale {
        let count = Double(min(8, max(2, Int(room / spacing))))
        let all = scales?.array ?? []
        let scale = all.first { $0["count"]?.number == count } ?? all.last ?? .null
        let low = scale["min"]?.number ?? 0
        let high = scale["max"]?.number ?? low
        return Scale(min: low, max: high > low ? high : low + 1, ticks: (scale["ticks"]?.array ?? []).compactMap { tick in
            tick["value"]?.number.map { Scale.Tick(value: $0, label: tick["label"]?.string ?? "") }
        })
    }

    func up(height: CGFloat) -> Scale { Self.scale(model["yScales"], room: height, spacing: 40) }
    func acrossScale(width: CGFloat) -> Scale { Self.scale(model["xScales"], room: width, spacing: 72) }

    /// The x values that get a tick: the core's first step that fits, else every n-th.
    func xTicks(width: CGFloat) -> [Int] {
        let most = max(2, Int(width / 72))
        for step in model["xAxis"]?["steps"]?.array ?? [] {
            let step = step.array ?? []
            if step.count <= most { return step.compactMap { $0.number.map { Int($0) } } }
        }
        return Array(stride(from: 0, to: xTexts.count, by: max(1, (xTexts.count + most - 1) / most)))
    }

    func xTick(_ x: Int) -> String { model["xAxis"]?["labels"]?[x]?.string ?? empty }

    /// Where a value stands in a sideways chart's exact domain, 0 to 1.
    func fraction(_ value: Double) -> Double {
        let low = model["domain"]?["min"]?.number ?? 0
        let high = model["domain"]?["max"]?.number ?? 1
        return (value - low) / (high == low ? 1 : high - low)
    }

    // MARK: Words

    /// A value with its part beside it, where the chart shows parts.
    func text(_ one: Int, at x: Int) -> String {
        guard series.indices.contains(one) else { return "" }
        let own = series[one]
        let text = own.texts.indices.contains(x) ? own.texts[x] : ""
        let share = own.shares.indices.contains(x) ? own.shares[x] : nil
        guard let part = share ?? parts.first(where: { $0.x == x })?.percent else { return text }
        return "\(text) (\(part))"
    }

    /// An x value and what stands on it, for the cursor.
    func said(at x: Int) -> String {
        guard xTexts.indices.contains(x) else { return "" }
        guard let across else {
            return "\(xTexts[x]): \(shown.map { "\($0.name) \(text($0.index, at: x))" }.joined(separator: ", "))"
        }
        var words = ["\(across.name) \(across.texts.indices.contains(x) ? across.texts[x] : "")"]
        if let one = shown.first(where: { $0.values[x] != nil }) {
            words.append("\(across.up) \(text(one.index, at: x))")
            if series.count > 1 { words.append(one.name) }
        }
        return "\(xTexts[x]): \(words.joined(separator: ", "))"
    }

    // MARK: Pressing

    /// The part of a ring a turn (0 to 1, clockwise from the top) falls in.
    func part(at turn: Double) -> Part? {
        var end = 0.0
        return parts.first { part in
            end += part.share
            return turn < end
        }
    }

    /// The series pressed in an x value's band: the stacked bar at that value, or the bar whose
    /// strip of the band it is, however short that bar is. Nil stands for the whole x value.
    func series(pressed x: Int, band: Double, value: Double) -> String? {
        guard kind == .bar else { return nil }
        if stack != .none {
            return marks.first { $0.x == x && min($0.from, $0.to) <= value && value <= max($0.from, $0.to) }.map { series[$0.series].id }
        }
        let drawn = Set(marks.map(\.series)).sorted()
        let inner = (band - (1 - Self.bandFill) / 2) / Self.bandFill
        guard inner >= 0, inner < 1, !drawn.isEmpty else { return nil }
        let one = drawn[Int(inner * Double(drawn.count))]
        return marks.contains { $0.x == x && $0.series == one } ? series[one].id : nil
    }

    /// How much of an x value's band its bars fill.
    static let bandFill = 0.8

    // MARK: The description

    /// The chart as an assistive client reads and plays it, with its shares and its reference line
    /// (p11/04 R29, R30).
    func descriptor(title: String) -> AXChartDescriptor {
        let scale = kind == .share ? Scale(min: 0, max: 1, ticks: []) : up(height: 320)
        var said: [Double: String] = [:]
        for tick in scale.ticks { said[tick.value] = tick.label }
        for part in parts { said[part.share] = part.percent }
        for mark in marks { said[mark.to - mark.from] = text(mark.series, at: mark.x) }
        if let reference { said[reference.value] = reference.text }
        let words = said
        let ends = [scale.min, scale.max, reference?.value ?? scale.min] + marks.map { $0.to - $0.from }
        let y = AXNumericDataAxisDescriptor(
            title: across?.up ?? (series.count == 1 ? series[0].name : title),
            range: (ends.min() ?? 0) ... (ends.max() ?? 1), gridlinePositions: scale.ticks.map(\.value)
        ) { words[$0] ?? "" }
        let x: any AXDataAxisDescriptor
        var drawn: [AXDataSeriesDescriptor]
        if let across {
            let wide = acrossScale(width: 640)
            var named: [Double: String] = [:]
            for tick in wide.ticks { named[tick.value] = tick.label }
            for (value, text) in zip(across.values, across.texts) { if let value { named[value] = text } }
            let words = named
            x = AXNumericDataAxisDescriptor(title: across.name, range: wide.range, gridlinePositions: wide.ticks.map(\.value)) { words[$0] ?? "" }
            drawn = lines { mark in across.values.indices.contains(mark.x) ? across.values[mark.x].map { AXDataPoint(x: $0, y: mark.to, label: xTexts[mark.x]) } : nil }
            if let reference { drawn.append(line(reference, [AXDataPoint(x: wide.min, y: reference.value), AXDataPoint(x: wide.max, y: reference.value)])) }
        } else {
            let names = kind == .share ? parts.map(\.name) : xTexts
            x = AXCategoricalDataAxisDescriptor(title: xName, categoryOrder: names)
            drawn = kind == .share
                ? [AXDataSeriesDescriptor(name: series.first?.name ?? title, isContinuous: false, dataPoints: parts.map {
                    AXDataPoint(x: $0.name, y: $0.share, label: "\($0.name), \($0.percent), \($0.text)")
                })]
                : lines { AXDataPoint(x: xTexts[$0.x], y: $0.to - $0.from, label: "\(xTexts[$0.x]), \(text($0.series, at: $0.x))") }
            if let reference { drawn.append(line(reference, xTexts.map { AXDataPoint(x: $0, y: reference.value, label: reference.text) })) }
        }
        return AXChartDescriptor(title: title, summary: summary, xAxis: x, yAxis: y, additionalAxes: [], series: drawn)
    }

    private func lines(_ point: (Mark) -> AXDataPoint?) -> [AXDataSeriesDescriptor] {
        let marks = Dictionary(grouping: marks, by: \.series)
        return shown.map {
            AXDataSeriesDescriptor(name: $0.name, isContinuous: kind == .line || kind == .area, dataPoints: (marks[$0.index] ?? []).compactMap(point))
        }
    }

    private func line(_ reference: Reference, _ points: [AXDataPoint]) -> AXDataSeriesDescriptor {
        AXDataSeriesDescriptor(name: reference.said, isContinuous: true, dataPoints: points)
    }
}

/// What tells one series from another besides its colour (p2/43 R18, p11/04 R30): a line's dash and
/// a point's symbol, in the web's order. Bars, areas and a ring's parts carry the symbol when the
/// system's Differentiate Without Color is on.
enum ChartCue {
    private static let dashes: [[CGFloat]] = [[], [6, 3], [2, 3], [8, 3, 2, 3], [1, 2], [10, 4], [4, 4], [6, 2, 2, 2, 2, 2]]
    private static let symbols: [BasicChartSymbolShape] = [.circle, .square, .diamond, .triangle, .pentagon, .plus, .cross, .asterisk]

    static func line(_ series: Int) -> StrokeStyle { StrokeStyle(lineWidth: 2, dash: dashes[series % dashes.count]) }
    static func symbol(_ series: Int) -> BasicChartSymbolShape { symbols[series % symbols.count] }
}

struct ChartDescription: AXChartDescriptorRepresentable {
    let chart: ChartModel
    let title: String

    func makeChartDescriptor() -> AXChartDescriptor { chart.descriptor(title: title) }
}
#endif
