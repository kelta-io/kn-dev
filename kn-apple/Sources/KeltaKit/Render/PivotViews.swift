// `kn.pivot` (kn-dev spec p11/02 R37, R38, R42): a report's grouped figures from the core's model,
// every text and shade already decided. In `grid` mode the head rows and the first two row keys
// stay in view while the figures scroll, and only the rows in view are drawn; in `outline` mode (a
// narrow page) each row is one line that opens its next level. This maps keys to cells and a cell to
// `drill {row, column}`, nothing more. Shade repeats the figure and never stands alone: the text is
// always there.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// A change as the core wrote it (`+12.5%`), in its tone.
struct ChangeText: View {
    let change: JSONValue
    /// On a shaded cell the change takes the text's own colour: a tone on a tint could be too faint.
    var plain = false

    var body: some View {
        Text(change["text"]?.string ?? "").font(.caption).foregroundStyle(plain ? ThemeColor(.fg) : ThemeColor(Self.tone(change)))
    }

    static func tone(_ change: JSONValue) -> ColorToken {
        switch change["tone"]?.string {
        case "positive": .success
        case "negative": .danger
        default: .mutedFg
        }
    }
}

struct PivotNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        VStack(alignment: .leading, spacing: 8) { content(model) }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(model["label"]?.string ?? "")
    }

    @ViewBuilder
    private func content(_ model: JSONValue) -> some View {
        switch model["data"]?.string {
        case "ready":
            if let title = model["title"]?.string {
                Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            }
            if let empty = model["empty"]?.string {
                Text(empty).foregroundStyle(.secondary).accessibilityIdentifier("kn-pivot-empty")
            } else if model["mode"]?.string == "outline" {
                PivotOutline(model: model, copy: session.copy) { session.dispatch(node.id, $0, $1) }
            } else {
                PivotGrid(table: PivotTable(model)) { session.dispatch(node.id, "drill", $0) }
            }
        case "error":
            ErrorNotice(testId: "kn-pivot-error", title: session.copy.text("blocks.view.nodeError"), copy: session.copy)
        default:
            ModelLoading(text: nil, session: session).accessibilityIdentifier("kn-pivot-loading")
        }
    }
}

// MARK: The grid

/// The grid model as the view reads it, once per model: its rows, and how many characters each
/// column of figures needs.
struct PivotTable: Equatable {
    struct Row: Equatable, Identifiable {
        let id: String
        let kind: String
        let label: String
        let heads: [String]
        /// Whether head `i` repeats the row above: said for a reader, dimmed for the eye.
        let repeats: [Bool]
        let cells: [JSONValue?]

        var strong: Bool { kind == "total" || kind == "subtotal" }
        var ground: ColorToken { kind == "total" ? .accent : kind == "subtotal" ? .muted : .surface }

        func drills(_ column: Int) -> Bool {
            cells.indices.contains(column) && cells[column]?["drill"]?.bool == true
        }
    }

    struct Head: Equatable {
        let text: String
        /// The first of the columns of figures it stands over, and how many.
        let column: Int
        let span: Int
        /// The header row it starts in, and how many it is deep.
        let level: Int
        let depth: Int
    }

    let label: String
    let rowHeads: [String]
    let heads: [Head]
    let depth: Int
    let columns: [String]
    let rows: [Row]
    let characters: [Int]

    init(_ model: JSONValue) {
        label = model["label"]?.string ?? ""
        rowHeads = (model["rowHeads"]?.array ?? []).map { $0.string ?? "" }
        let columns = (model["columns"]?.array ?? []).map { $0["label"]?.string ?? "" }
        self.columns = columns
        let levels = model["head"]?.array ?? []
        depth = levels.count
        heads = Self.place(levels, columns: columns.count)

        var rows: [Row] = []
        for item in model["rows"]?.array ?? [] {
            let heads = (item["heads"]?.array ?? []).map { $0.string ?? "" }
            let kind = item["kind"]?.string ?? "group"
            let above = kind == "group" && rows.last?.kind == "group" ? rows.last?.heads : nil
            rows.append(Row(
                id: item["key"]?.string ?? "", kind: kind, label: item["label"]?.string ?? "", heads: heads,
                repeats: heads.indices.map { at in
                    at < heads.count - 1 && above.map { $0.prefix(at + 1) == heads.prefix(at + 1) } ?? false
                },
                cells: (item["cells"]?.array ?? []).map { $0.object == nil ? nil : $0 }
            ))
        }
        self.rows = rows

        var characters = [Int](repeating: 0, count: columns.count)
        for head in heads where head.span == 1 { characters[head.column] = max(characters[head.column], Self.width(head.text)) }
        for row in rows {
            for (at, cell) in row.cells.enumerated() where at < columns.count {
                guard let cell else { continue }
                let change = cell["change"]?["text"]?.string.map { Self.width($0) + 1 } ?? 0
                characters[at] = max(characters[at], Self.width(cell["text"]?.string ?? "") + change)
            }
        }
        self.characters = characters
    }

    /// Each header cell over its columns: a cell `depth` rows deep keeps its columns in the rows below.
    private static func place(_ levels: [JSONValue], columns: Int) -> [Head] {
        var filled = [Int](repeating: 0, count: columns)
        var out: [Head] = []
        for (level, cells) in levels.enumerated() {
            var column = 0
            for cell in cells.array ?? [] {
                while column < columns, filled[column] > level { column += 1 }
                guard column < columns else { break }
                let span = min(max(1, Int(cell["span"]?.number ?? 1)), columns - column)
                let depth = max(1, Int(cell["depth"]?.number ?? 1))
                out.append(Head(text: cell["text"]?.string ?? "", column: column, span: span, level: level, depth: depth))
                for at in column ..< column + span { filled[at] = level + depth }
                column += span
            }
        }
        return out
    }

    /// A text's width in characters; a wide script's character counts as two.
    static func width(_ text: String) -> Int {
        text.reduce(0) { $0 + (($1.unicodeScalars.first?.value ?? 0) >= 0x2E80 ? 2 : 1) }
    }

    /// `drill`'s payload for a cell, nil when there is nothing behind it.
    func drill(_ place: PivotPlace) -> JSONValue? {
        guard rows.indices.contains(place.row), rows[place.row].drills(place.column) else { return nil }
        return ["row": .string(rows[place.row].id), "column": .number(Double(place.column))]
    }
}

/// A cell of the figures.
struct PivotPlace: Equatable {
    var row = 0
    var column = 0

    /// Where a key takes the active cell, kept inside the grid; nil for a key that moves nothing.
    func moved(_ key: KeyEquivalent, control: Bool = false, last: PivotPlace, page: Int) -> PivotPlace? {
        var next = self
        switch key {
        case .upArrow: next.row -= 1
        case .downArrow: next.row += 1
        case .leftArrow: next.column -= 1
        case .rightArrow: next.column += 1
        case .home: next = PivotPlace(row: control ? 0 : row, column: 0)
        case .end: next = PivotPlace(row: control ? last.row : row, column: last.column)
        case .pageUp: next.row -= page
        case .pageDown: next.row += page
        default: return nil
        }
        return next.kept(in: last)
    }

    func kept(in last: PivotPlace) -> PivotPlace {
        PivotPlace(row: max(0, min(last.row, row)), column: max(0, min(last.column, column)))
    }
}

/// The grid's sizes in points, scaled with Dynamic Type.
struct PivotSizes: Equatable {
    var row: CGFloat
    var head: CGFloat
    var character: CGFloat
    /// The row keys that stay in view.
    static let held = 2

    func column(_ characters: Int) -> CGFloat { max(72, CGFloat(characters) * character + 24) }

    func heads(_ table: PivotTable) -> CGFloat { CGFloat(table.rowHeads.count) * head }
    func held(_ table: PivotTable) -> CGFloat { CGFloat(min(Self.held, table.rowHeads.count)) * head }

    func height(_ table: PivotTable) -> CGFloat { CGFloat(table.depth + table.rows.count) * row }

    /// Where to scroll so that `place` is clear of the head and the held keys; `visible` is what the
    /// scroll view shows of the content.
    func offset(to place: PivotPlace, table: PivotTable, visible: CGRect) -> CGPoint {
        let widths = table.characters.map(column)
        let left = heads(table) + widths.prefix(place.column).reduce(0, +)
        let top = CGFloat(table.depth + place.row) * row
        return CGPoint(
            x: Self.along(left, left + widths[place.column], from: visible.minX, size: visible.width, held: held(table)),
            y: Self.along(top, top + row, from: visible.minY, size: visible.height, held: CGFloat(table.depth) * row)
        )
    }

    private static func along(_ start: CGFloat, _ end: CGFloat, from: CGFloat, size: CGFloat, held: CGFloat) -> CGFloat {
        if start < from + held { return max(0, start - held) }
        if end > from + size { return min(end - size, start - held) }
        return from
    }
}

struct PivotGrid: View {
    let table: PivotTable
    let drill: (JSONValue) -> Void
    @State private var active = PivotPlace()
    @State private var position = ScrollPosition()
    @State private var visible = CGRect.zero
    @FocusState private var focused: Bool
    @ScaledMetric(relativeTo: .subheadline) private var row: CGFloat = 36
    @ScaledMetric(relativeTo: .subheadline) private var head: CGFloat = 150
    @ScaledMetric(relativeTo: .subheadline) private var character: CGFloat = 8.5

    private static let tallest: CGFloat = 640

    var body: some View {
        let sizes = PivotSizes(row: row, head: head, character: character)
        let widths = table.characters.map(sizes.column)
        let last = PivotPlace(row: table.rows.count - 1, column: table.columns.count - 1)
        let at = active.kept(in: last)
        ScrollView([.horizontal, .vertical]) {
            // Lazy: only the rows in view are drawn, however many there are.
            LazyVStack(alignment: .leading, spacing: 0, pinnedViews: .sectionHeaders) {
                Section {
                    ForEach(Array(table.rows.enumerated()), id: \.element.id) { index, item in
                        PivotRowView(
                            row: item, columns: table.columns, widths: widths, sizes: sizes,
                            active: focused && index == at.row ? at.column : nil
                        ) { column in
                            active = PivotPlace(row: index, column: column)
                            focused = true
                            if let payload = table.drill(active) { drill(payload) }
                        }
                    }
                } header: {
                    PivotHead(table: table, widths: widths, sizes: sizes)
                }
            }
            .frame(width: sizes.heads(table) + widths.reduce(0, +), alignment: .leading)
        }
        .scrollPosition($position)
        .onScrollGeometryChange(for: CGRect.self) { $0.visibleRect } action: { _, next in visible = next }
        .frame(maxWidth: sizes.heads(table) + widths.reduce(0, +), alignment: .leading)
        .frame(height: min(sizes.height(table), Self.tallest))
        .background(ThemeColor(.surface))
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.border)))
        .focusable(interactions: .activate)
        .focused($focused)
        .focusEffectDisabled()
        .onKeyPress(phases: [.down, .repeat]) { press in
            guard press.modifiers.isDisjoint(with: [.command, .option]) else { return .ignored }
            if press.key == .return {
                guard let payload = table.drill(at) else { return .ignored }
                drill(payload)
                return .handled
            }
            let page = max(1, Int(visible.height / row) - table.depth - 1)
            guard let next = at.moved(press.key, control: press.modifiers.contains(.control), last: last, page: page) else { return .ignored }
            active = next
            let to = sizes.offset(to: next, table: table, visible: visible)
            if to != visible.origin { position.scrollTo(point: to) }
            return .handled
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(table.label)
        .accessibilityIdentifier("kn-pivot-grid")
    }
}

/// Keeps a part of a scrolled row at the start of what the scroll view shows.
private struct Held: ViewModifier {
    @Environment(\.layoutDirection) private var direction

    func body(content: Content) -> some View {
        let backwards = direction == .rightToLeft
        content.visualEffect { effect, proxy in
            let shown = proxy.bounds(of: .scrollView) ?? .zero
            return effect.offset(x: backwards ? min(0, shown.maxX - proxy.size.width) : max(0, shown.minX))
        }
    }
}

private struct PivotHead: View {
    let table: PivotTable
    let widths: [CGFloat]
    let sizes: PivotSizes

    var body: some View {
        let keys = Array(table.rowHeads.enumerated())
        HStack(spacing: 0) {
            HStack(spacing: 0) { ForEach(keys.prefix(PivotSizes.held), id: \.offset) { key($0.element) } }
                .background(ThemeColor(.muted))
                .modifier(Held())
                .zIndex(1)
            ForEach(keys.dropFirst(PivotSizes.held), id: \.offset) { key($0.element) }
            ZStack(alignment: .topLeading) {
                ForEach(Array(table.heads.enumerated()), id: \.offset) { _, head in
                    Text(head.text)
                        .lineLimit(1)
                        .padding(.horizontal, 12)
                        .padding(.bottom, 8)
                        .frame(
                            width: widths[head.column ..< head.column + head.span].reduce(0, +),
                            height: CGFloat(head.depth) * sizes.row, alignment: .bottomTrailing
                        )
                        .offset(x: widths.prefix(head.column).reduce(0, +), y: CGFloat(head.level) * sizes.row)
                        .accessibilityAddTraits(.isHeader)
                }
            }
            .frame(width: widths.reduce(0, +), height: CGFloat(table.depth) * sizes.row, alignment: .topLeading)
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(ThemeColor(.mutedFg))
        .background(ThemeColor(.muted))
        .overlay(alignment: .bottom) { Divider() }
    }

    private func key(_ text: String) -> some View {
        Text(text)
            .lineLimit(1)
            .padding(.horizontal, 12)
            .padding(.bottom, 8)
            .frame(width: sizes.head, height: CGFloat(table.depth) * sizes.row, alignment: .bottomLeading)
            .accessibilityAddTraits(.isHeader)
    }
}

private struct PivotRowView: View {
    let row: PivotTable.Row
    let columns: [String]
    let widths: [CGFloat]
    let sizes: PivotSizes
    /// The active cell, when it is in this row and the grid has the keyboard.
    let active: Int?
    let press: (Int) -> Void

    var body: some View {
        let heads = Array(row.heads.enumerated())
        HStack(spacing: 0) {
            HStack(spacing: 0) { ForEach(heads.prefix(PivotSizes.held), id: \.offset) { head($0.element, at: $0.offset) } }
                .background(ThemeColor(row.ground))
                .modifier(Held())
                .zIndex(1)
            ForEach(heads.dropFirst(PivotSizes.held), id: \.offset) { head($0.element, at: $0.offset) }
            ForEach(Array(row.cells.prefix(widths.count).enumerated()), id: \.offset) { at, cell in
                PivotCell(row: row, name: "\(row.label), \(columns[at])", cell: cell, active: active == at) { press(at) }
                    .frame(width: widths[at], height: sizes.row)
            }
        }
        .font(.subheadline.weight(row.strong ? .semibold : .regular))
        .background(ThemeColor(row.ground))
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
    }

    private func head(_ text: String, at index: Int) -> some View {
        Text(text)
            .lineLimit(1)
            .foregroundStyle(row.repeats[index] ? ThemeColor(.mutedFg) : ThemeColor(.fg))
            .padding(.horizontal, 12)
            .frame(width: sizes.head, height: sizes.row, alignment: .leading)
            .help(text)
            .accessibilityHidden(text.isEmpty)
    }
}

struct PivotCell: View {
    let row: PivotTable.Row
    let name: String
    let cell: JSONValue?
    let active: Bool
    let press: () -> Void

    var body: some View {
        let drills = cell?["drill"]?.bool == true
        let shade = PivotShade(cell?["shade"])
        let text = HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(cell?["text"]?.string ?? "").foregroundStyle(ThemeColor(.fg))
            if let change = cell?["change"], change.object != nil { ChangeText(change: change, plain: shade != nil) }
        }
        .monospacedDigit()
        .lineLimit(1)
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .trailing)
        .background { if let shade { Rectangle().fill(ThemeColor(shade.token).opacity(shade.strength)) } }
        .background(ThemeColor(shade == nil ? row.ground : .surface))
        .overlay { if active { Rectangle().inset(by: 1).stroke(ThemeColor(.ring), lineWidth: 2) } }
        .contentShape(Rectangle())
        .onTapGesture(perform: press)
        .help(cell?["previous"]?.string ?? "")
        if cell == nil {
            text.accessibilityHidden(true)
        } else {
            text
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(name)
                .accessibilityValue(Self.said(cell))
                .accessibilityHint(cell?["previous"]?.string ?? "")
                .accessibilityAddTraits(drills ? .isButton : [])
                .accessibilityAction { press() }
                .accessibilityIdentifier("kn-pivot-cell")
        }
    }

    /// The figure and its change, as they are read.
    static func said(_ cell: JSONValue?) -> String {
        [cell?["text"]?.string, cell?["change"]?["text"]?.string].compactMap(\.self).joined(separator: " ")
    }
}

/// A cell's shade: five steps of one colour over the surface.
struct PivotShade: Equatable {
    let token: ColorToken
    let strength: Double

    init?(_ shade: JSONValue?) {
        guard let step = shade?["step"]?.number, let hue = shade?["hue"]?.string else { return nil }
        switch hue {
        case "up": token = .success
        case "down": token = .danger
        default: token = .primary
        }
        strength = min(5, max(1, step)) * 0.06
    }
}

// MARK: The outline

/// A narrow page (R38): the outer rows with every value; a row opens the next level, the last its columns.
struct PivotOutline: View {
    let model: JSONValue
    let copy: RendererCopy
    let send: (String, JSONValue) -> Void

    var body: some View {
        let rows = model["outline"]?.array ?? []
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(Array(rows.enumerated()), id: \.element["key"]) { index, row in
                line(row)
                if index < rows.count - 1 { Divider() }
            }
        }
        .background(ThemeColor(.surface))
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.border)))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(model["label"]?.string ?? "")
        .accessibilityIdentifier("kn-pivot-outline")
    }

    private func line(_ row: JSONValue) -> some View {
        let key = row["key"] ?? .null
        let label = row["label"]?.string ?? ""
        let open = row["open"]?.bool == true
        let total = row["kind"]?.string == "total"
        return HStack(spacing: 12) {
            if row["expandable"]?.bool == true {
                Button { send("toggle", ["row": key]) } label: {
                    HStack(spacing: 4) {
                        IconView(name: open ? "chevron-down" : "chevron-right", size: 16)
                        name(label)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(label)
                .accessibilityValue(open ? "expanded" : "collapsed")
                .accessibilityIdentifier("kn-pivot-toggle")
            } else {
                name(label)
            }
            // Values that do not fit beside each other stand under each other.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) { figures(row) }
                VStack(alignment: .trailing, spacing: 0) { figures(row) }
            }
        }
        .font(.subheadline.weight(total ? .semibold : .regular))
        .padding(.leading, 12 + CGFloat(row["level"]?.number ?? 0) * 16)
        .padding(.trailing, 12)
        .frame(minHeight: 44)
        .background(ThemeColor(total ? .accent : .surface))
    }

    private func name(_ label: String) -> some View {
        Text(label)
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
    }

    private func figures(_ row: JSONValue) -> some View {
        ForEach(Array((row["figures"]?.array ?? []).enumerated()), id: \.offset) { _, value in
            if value["drill"]?.bool == true {
                Button { send("drill", ["row": row["key"] ?? .null, "column": value["column"] ?? 0]) } label: {
                    figure(value).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(copy.format("blocks.report.figure", ["name": Self.named(row, value), "value": PivotCell.said(value)]))
                .accessibilityIdentifier("kn-pivot-cell")
            } else {
                figure(value)
            }
        }
    }

    /// The row's name, and the value's when the table has several.
    static func named(_ row: JSONValue, _ value: JSONValue) -> String {
        [row["label"]?.string, value["label"]?.string].compactMap(\.self).joined(separator: ", ")
    }

    private func figure(_ value: JSONValue) -> some View {
        VStack(alignment: .trailing, spacing: 0) {
            if let label = value["label"]?.string {
                Text(label).font(.caption).fontWeight(.regular).foregroundStyle(ThemeColor(.mutedFg))
            }
            Text(value["text"]?.string ?? "").fontWeight(.medium).foregroundStyle(ThemeColor(.fg))
            if let change = value["change"], change.object != nil { ChangeText(change: change) }
        }
        .monospacedDigit()
        .lineLimit(1)
        .frame(minHeight: 44)
    }
}
#endif
