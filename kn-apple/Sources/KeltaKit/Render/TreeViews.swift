// The tree keys of the apple renderer (kn-dev spec p8/02 R43; p2/42; p2/22 → menus; p5/09 →
// traces): `kn.tree` as the core's visible-row window in a flat lazy stack, `kn.menu-tree` (a menu
// editor) and `kn.interval-tree` (a span waterfall). The core loads levels, keeps the expansion,
// the window and the moves; these views draw its rows and send `toggle`, `activate`, `scroll`,
// `move`, `search`, `preset` and the editor's `setLabel`, `moveUp`, `indent`, `save`, ….
// `TreeSignpost` marks R43's budget: from the tree's loading state to its first rows on screen.
import os
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// The signposts `TreePerformanceTests` measures (R43, p2/42 R27): the interval `root` runs
/// from the tree's loading state to its first rows on screen, so it holds the root level's reads
/// and its paint. It carries no data, only the interval.
public enum TreeSignpost {
    public static let subsystem = "kn.renderer"
    public static let category = "tree"
    public static let root: StaticString = "root"
    static let signposter = OSSignposter(subsystem: subsystem, category: category)
}

// MARK: kn.tree

struct TreeNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var searchText = ""
    @State private var moving: String?
    @State private var painting: OSSignpostIntervalState?

    var body: some View {
        let model = node.model ?? .null
        let testId = node.props["testId"]?.string ?? "tree"
        VStack(alignment: .leading, spacing: 8) {
            switch model["data"]?.string {
            case "ready":
                ready(model, testId: testId)
            case "error":
                ErrorNotice(testId: "\(testId)-error", title: session.copy.text("blocks.tree.loadError"), retry: { send("$retry") }, copy: session.copy)
            case "missing":
                Text(session.copy.format("blocks.tree.missing", ["name": node.props["hierarchy"]?.string ?? ""]))
                    .accessibilityIdentifier("\(testId)-missing")
            default:
                ModelLoading(text: session.copy.text("blocks.tree.loading"), session: session).accessibilityIdentifier("\(testId)-loading")
                    .onAppear {
                        if painting == nil { painting = TreeSignpost.signposter.beginInterval(TreeSignpost.root) }
                    }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func ready(_ model: JSONValue, testId: String) -> some View {
        let rows = model["rows"]?.array ?? []
        let rowHeight = CGFloat(model["rowHeight"]?.number ?? 32)
        let count = Int(model["count"]?.number ?? Double(rows.count))
        HStack {
            if model["searchable"]?.bool == true {
                TextField(session.copy.text("blocks.tree.search"), text: $searchText)
                    .textFieldStyle(.roundedBorder)
                    .frame(maxWidth: 280)
                    .onSubmit { send("search", ["term": .string(searchText)]) }
                    .onAppear { searchText = model["search"]?.string ?? "" }
                    .accessibilityIdentifier("\(testId)-search")
            }
            let presets = model["presets"]?.array ?? []
            if !presets.isEmpty {
                Picker(session.copy.text("blocks.tree.preset"), selection: Binding(
                    get: { presets.first { $0["chosen"]?.bool == true }?["key"]?.string ?? "" },
                    set: { send("preset", ["key": $0.isEmpty ? .null : .string($0)]) }
                )) {
                    Text(session.copy.text("blocks.tree.all")).tag("")
                    ForEach(presets.indices, id: \.self) { Text(presets[$0]["label"]?.string ?? "").tag(presets[$0]["key"]?.string ?? "") }
                }
                .fixedSize()
                .accessibilityIdentifier("\(testId)-preset")
            }
            Spacer()
            if model["reparent"]?.bool == true, let focused = rows.first(where: { $0["focused"]?.bool == true && $0["movable"]?.bool == true }) {
                Button(session.copy.text("blocks.tree.move")) { moving = focused["key"]?.string }
                    .accessibilityIdentifier("\(testId)-move")
            }
        }
        let path = model["path"]?.array ?? []
        if !path.isEmpty {
            HStack(spacing: 4) {
                ForEach(path.indices, id: \.self) { index in
                    if index > 0 { Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.secondary).accessibilityHidden(true) }
                    Button(path[index]["label"]?.string ?? "") { send("activate", ["key": path[index]["key"] ?? .null]) }
                        .buttonStyle(.borderless)
                        .accessibilityIdentifier("\(testId)-crumb-\(index)")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(session.copy.text("blocks.tree.path"))
            .accessibilityIdentifier("\(testId)-breadcrumbs")
        }
        if model["partial"]?.bool == true {
            Text(session.copy.text("blocks.tree.truncated")).font(.callout).foregroundStyle(.secondary)
                .accessibilityIdentifier("\(testId)-truncated")
        }
        if let error = model["moveError"]?.string {
            Text(error).foregroundStyle(.red).accessibilityIdentifier("\(testId)-move-error")
        }
        if rows.isEmpty {
            Text(session.copy.text(model["search"]?.string == nil ? "blocks.tree.empty" : "blocks.tree.noMatches"))
                .foregroundStyle(.secondary)
                .accessibilityIdentifier("\(testId)-\(model["search"]?.string == nil ? "empty" : "no-matches")")
        } else {
            // The core's window of a `count`-row list: rows sit at their index, and the scroll
            // offset goes back to the core, which moves the window (p2/42 R18).
            ScrollView {
                ZStack(alignment: .topLeading) {
                    Color.clear.frame(height: CGFloat(count) * rowHeight)
                    ForEach(rows.indices, id: \.self) { at in
                        let row = rows[at]
                        TreeRow(row: row, testId: testId, height: rowHeight, session: session, node: node.id)
                            .offset(y: CGFloat(row["index"]?.number ?? Double(at)) * rowHeight)
                    }
                }
            }
            .frame(height: min(CGFloat(count) * rowHeight, CGFloat(node.props["height"]?.number ?? 480)))
            .onScrollGeometryChange(for: Int.self) { Int($0.contentOffset.y) } action: { _, top in
                send("scroll", ["top": .number(Double(top))])
            }
            .onAppear {
                if let painting { TreeSignpost.signposter.endInterval(TreeSignpost.root, painting) }
                painting = nil
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(model["label"]?.string ?? "")
            .accessibilityIdentifier("\(testId)-rows")
            .sheet(item: Binding(get: { moving.map(MoveKey.init) }, set: { moving = $0?.id })) { key in
                TreeMoveSheet(key: key.id, rows: rows, session: session, node: node.id, testId: testId) { moving = nil }
            }
        }
    }

    private func send(_ name: String, _ payload: JSONValue? = nil) {
        session.dispatch(node.id, name, payload)
    }
}

struct MoveKey: Identifiable {
    let id: String
}

/// One visible row: its indent, a disclosure button, its label and badge; a loading or "Show more"
/// row in the same place.
struct TreeRow: View {
    let row: JSONValue
    let testId: String
    let height: CGFloat
    let session: RenderSession
    let node: String

    var body: some View {
        let key = row["key"]?.string ?? ""
        let depth = CGFloat(row["depth"]?.number ?? 0)
        HStack(spacing: 6) {
            switch row["kind"]?.string {
            case "loading":
                ProgressView().controlSize(.small)
                Text(session.copy.text("blocks.tree.loading")).foregroundStyle(.secondary)
            case "more":
                Button(session.copy.text("blocks.tree.more")) { session.dispatch(node, "activate", ["key": .string(key)]) }
                    .buttonStyle(.borderless)
            default:
                if row["hasChildren"]?.bool == true {
                    Button { session.dispatch(node, "toggle", ["key": .string(key)]) } label: {
                        Image(systemName: row["expanded"]?.bool == true ? "chevron.down" : "chevron.right")
                            .frame(width: 16)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(row["label"]?.string ?? key)
                    .accessibilityValue(row["expanded"]?.bool == true ? "expanded" : "collapsed")
                    .accessibilityIdentifier("\(testId)-toggle-\(key)")
                } else {
                    Color.clear.frame(width: 16, height: 1)
                }
                Button { session.dispatch(node, "activate", ["key": .string(key)]) } label: {
                    HStack {
                        Text(row["label"]?.string ?? "").lineLimit(1)
                        if let badge = row["badge"]?.string {
                            Text(badge).font(.caption).padding(.horizontal, 6).background(.quaternary, in: Capsule())
                        }
                        Spacer(minLength: 0)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(row["selected"]?.bool == true ? .isSelected : [])
            }
        }
        .padding(.leading, depth * 16)
        .frame(height: height)
        .background(row["selected"]?.bool == true ? Color.accentColor.opacity(0.12) : .clear)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(row["kind"]?.string == "node" ? "\(testId)-node-\(key)" : "\(testId)-\(row["kind"]?.string ?? "row")")
    }
}

/// Move to: the visible rows of a level this row may move under (`move {key, target}`).
struct TreeMoveSheet: View {
    let key: String
    let rows: [JSONValue]
    let session: RenderSession
    let node: String
    let testId: String
    let done: () -> Void

    var body: some View {
        let moving = rows.first { $0["key"]?.string == key }
        let levels = Set((moving?["moveLevels"]?.array ?? []).compactMap(\.string))
        let targets = rows.filter { row in
            row["kind"]?.string == "node" && row["key"]?.string != key && levels.contains(row["level"]?.string ?? "")
        }
        NavigationStack {
            List(targets.indices, id: \.self) { index in
                let target = targets[index]
                Button(target["label"]?.string ?? "") {
                    session.dispatch(node, "move", ["key": .string(key), "target": target["key"] ?? .null])
                    done()
                }
                .padding(.leading, CGFloat(target["depth"]?.number ?? 0) * 12)
            }
            .navigationTitle(session.copy.text("blocks.tree.moveTitle"))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(session.copy.text("blocks.tree.cancel"), action: done).accessibilityIdentifier("\(testId)-cancel")
                }
            }
        }
        .frame(minWidth: 320, minHeight: 360)
        .accessibilityIdentifier("\(testId)-move-dialog")
    }
}

// MARK: kn.menu-tree

/// The menu editor (p2/22): each row's kind, label, route and parameters, source or action, its
/// moves, its errors; Add, Add group and Save.
struct MenuTreeNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        let testId = node.props["testId"]?.string ?? "menu-tree"
        VStack(alignment: .leading, spacing: 8) {
            switch model["data"]?.string {
            case "ready":
                ForEach((model["summary"]?.array ?? []).compactMap(\.string), id: \.self) { message in
                    Text(message).foregroundStyle(.red).accessibilityIdentifier("\(testId)-error")
                }
                let rows = model["rows"]?.array ?? []
                ForEach(rows.indices, id: \.self) { index in
                    MenuTreeRow(row: rows[index], model: model, testId: testId, session: session, node: node.id)
                }
                HStack {
                    Button(session.copy.text("blocks.menu.addLink")) { send("add", ["kind": "link"]) }
                        .accessibilityIdentifier("\(testId)-add")
                    Button(session.copy.text("blocks.menu.addGroup")) { send("add", ["kind": "group"]) }
                        .accessibilityIdentifier("\(testId)-add-group")
                    Spacer()
                    Button(session.copy.text("blocks.menu.save")) { send("save") }
                        .buttonStyle(.borderedProminent)
                        .disabled(model["dirty"]?.bool != true || model["saving"]?.bool == true)
                        .accessibilityIdentifier("\(testId)-save")
                }
            case "error":
                ModelErrorNotice(error: model["error"], session: session, retry: model["error"]?["retryable"]?.bool == true ? { send("$retry") } : nil)
            default:
                ModelLoading(text: nil, session: session).accessibilityIdentifier("\(testId)-loading")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func send(_ name: String, _ payload: JSONValue? = nil) {
        session.dispatch(node.id, name, payload)
    }
}

struct MenuTreeRow: View {
    let row: JSONValue
    let model: JSONValue
    let testId: String
    let session: RenderSession
    let node: String
    @State private var label = ""
    @State private var route = ""

    var body: some View {
        let key = row["key"] ?? .null
        let id = "\(testId)-item-\(row["key"]?.string ?? "")"
        let kind = row["kind"]?.string ?? "link"
        VStack(alignment: .leading, spacing: 4) {
            ViewThatFits(in: .horizontal) {
                HStack { fields(kind: kind, key: key, id: id); moves(key: key, id: id) }
                VStack(alignment: .leading) { fields(kind: kind, key: key, id: id); HStack { moves(key: key, id: id) } }
            }
            ForEach((row["errors"]?.array ?? []).compactMap(\.string), id: \.self) { message in
                Text(message).font(.caption).foregroundStyle(.red).accessibilityIdentifier("\(id)-error")
            }
        }
        .padding(.leading, CGFloat(max(0, (row["level"]?.number ?? 1) - 1)) * 24)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(id)
        .onAppear {
            label = row["label"]?.string ?? ""
            route = row["route"]?.string ?? ""
        }
    }

    @ViewBuilder
    private func fields(kind: String, key: JSONValue, id: String) -> some View {
        let kinds = (model["kinds"]?.array ?? []).compactMap(\.string)
        Picker(session.copy.text("blocks.menu.kind"), selection: Binding(get: { kind }, set: { send("setKind", ["key": key, "kind": .string($0)]) })) {
            ForEach(kinds, id: \.self) { Text(session.copy.text("blocks.menu.kind.\($0)")).tag($0) }
        }
        .labelsHidden()
        .fixedSize()
        .accessibilityIdentifier("\(id)-kind")
        if kind != "source" {
            TextField(session.copy.text("blocks.menu.label"), text: $label)
                .textFieldStyle(.roundedBorder)
                .frame(minWidth: 120, maxWidth: 200)
                .onChange(of: label) { _, now in if now != (row["label"]?.string ?? "") { send("setLabel", ["key": key, "label": .string(now)]) } }
                .accessibilityIdentifier("\(id)-label")
        }
        if kind == "link" {
            let routes = model["routes"]?.array ?? []
            Picker(session.copy.text("blocks.menu.route"), selection: Binding(
                get: { row["route"]?.string ?? "" },
                set: { send("setRoute", ["key": key, "route": .string($0)]) }
            )) {
                Text(verbatim: "—").tag("")
                ForEach(routes.indices, id: \.self) { Text(routes[$0]["title"]?.string ?? "").tag(routes[$0]["name"]?.string ?? "") }
            }
            .labelsHidden()
            .fixedSize()
            .accessibilityIdentifier("\(id)-route")
            let params = row["params"]?.array ?? []
            let collections = model["collections"]?.array ?? []
            ForEach(params.indices, id: \.self) { index in
                let name = params[index]["name"]?.string ?? ""
                Picker(name, selection: Binding(
                    get: { params[index]["value"]?.string ?? "" },
                    set: { send("setParam", ["key": key, "name": .string(name), "value": .string($0)]) }
                )) {
                    Text(verbatim: "—").tag("")
                    ForEach(collections.indices, id: \.self) { Text(collections[$0]["title"]?.string ?? "").tag(collections[$0]["name"]?.string ?? "") }
                }
                .fixedSize()
                .accessibilityIdentifier("\(id)-param-\(name)")
            }
        }
        if kind == "source" {
            let sources = (model["sources"]?.array ?? []).compactMap(\.string)
            Picker(session.copy.text("blocks.menu.source"), selection: Binding(get: { row["source"]?.string ?? "" }, set: { send("setSource", ["key": key, "source": .string($0)]) })) {
                Text(verbatim: "—").tag("")
                ForEach(sources, id: \.self) { Text(session.copy.text("blocks.menu.source.\($0)")).tag($0) }
            }
            .labelsHidden()
            .fixedSize()
            .accessibilityIdentifier("\(id)-source")
        }
        if kind == "action" {
            let actions = (model["actions"]?.array ?? []).compactMap(\.string)
            Picker(session.copy.text("blocks.menu.action"), selection: Binding(get: { row["action"]?.string ?? "" }, set: { send("setAction", ["key": key, "action": .string($0)]) })) {
                Text(verbatim: "—").tag("")
                ForEach(actions, id: \.self) { Text(session.copy.text("blocks.menu.action.\($0)")).tag($0) }
            }
            .labelsHidden()
            .fixedSize()
            .accessibilityIdentifier("\(id)-action")
        }
    }

    @ViewBuilder
    private func moves(key: JSONValue, id: String) -> some View {
        Group {
            button("up", "arrow.up", "blocks.menu.up", row["canMoveUp"]?.bool == true, "moveUp", key: key, id: id)
            button("down", "arrow.down", "blocks.menu.down", row["canMoveDown"]?.bool == true, "moveDown", key: key, id: id)
            if row["canIndent"]?.bool == true { button("indent", "chevron.right", "blocks.menu.indent", true, "indent", key: key, id: id) }
            if row["canOutdent"]?.bool == true { button("outdent", "chevron.left", "blocks.menu.outdent", true, "outdent", key: key, id: id) }
            button("remove", "trash", "blocks.menu.remove", true, "remove", key: key, id: id)
        }
        .buttonStyle(.borderless)
    }

    private func button(_ name: String, _ icon: String, _ label: String, _ enabled: Bool, _ event: String, key: JSONValue, id: String) -> some View {
        Button { send(event, ["key": key]) } label: { Image(systemName: icon) }
            .disabled(!enabled)
            .help(session.copy.text(label))
            .accessibilityLabel(session.copy.text(label))
            .accessibilityIdentifier("\(id)-\(name)")
    }

    private func send(_ name: String, _ payload: JSONValue) {
        session.dispatch(node, name, payload)
    }
}

// MARK: kn.interval-tree

/// A span waterfall (p5/09): each span's label at its depth and its bar at the core's left and
/// width percentages under the time axis; a selectable span sends `selectRow {key}`. With the
/// node's `move` (p8/31) the model has lanes, and `TimelineLanes` draws them.
struct IntervalTreeNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        let testId = node.props["testId"]?.string ?? "interval-tree"
        Group {
            switch model["data"]?.string {
            case "ready":
                if model["empty"]?.bool == true, model["lanes"] == nil {
                    Text(session.copy.text("blocks.intervalTree.empty")).foregroundStyle(.secondary)
                        .accessibilityIdentifier("\(testId)-empty")
                } else if model["lanes"] == nil {
                    ready(model, testId: testId)
                } else {
                    TimelineLanes(model: model, title: node.props["title"]?.string ?? "", testId: testId, session: session, node: node.id)
                }
            case "error":
                ErrorNotice(testId: "\(testId)-error", title: session.copy.text("blocks.intervalTree.failed"), retry: { session.dispatch(node.id, "$retry") }, copy: session.copy)
            default:
                ModelLoading(text: nil, session: session).accessibilityIdentifier("\(testId)-loading")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(MoveChrome(model: model, errorKey: "error", session: session, node: node.id))
    }

    private func ready(_ model: JSONValue, testId: String) -> some View {
        let rows = model["rows"]?.array ?? []
        let ticks = model["ticks"]?.array ?? []
        let selectable = model["selectable"]?.bool == true
        return VStack(alignment: .leading, spacing: 2) {
            GeometryReader { proxy in
                HStack(spacing: 0) {
                    Color.clear.frame(width: proxy.size.width * 0.4)
                    HStack(spacing: 0) {
                        ForEach(ticks.indices, id: \.self) { index in
                            Text(ticks[index]["text"]?.string ?? "").font(.caption2).foregroundStyle(.secondary).fixedSize()
                            if index < ticks.count - 1 { Spacer(minLength: 0) }
                        }
                    }
                    .frame(width: proxy.size.width * 0.6)
                }
            }
            .frame(height: 16)
            .accessibilityHidden(true)
            ForEach(rows.indices, id: \.self) { index in
                let row = rows[index]
                let group = row["group"]?.string
                let hours = [row["startText"]?.string, row["endText"]?.string].compactMap { $0 }.joined(separator: " – ")
                let detail = row["detail"]?.string
                let flag = row["flag"]?.string
                if let group, index == 0 || group != rows[index - 1]["group"]?.string {
                    Text(group).font(.headline).padding(.top, 8).accessibilityAddTraits(.isHeader)
                }
                Button { session.dispatch(node.id, "selectRow", ["key": row["key"] ?? .null]) } label: {
                    GeometryReader { proxy in
                        let bar = proxy.size.width * 0.6
                        HStack(spacing: 0) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(detail ?? row["label"]?.string ?? "").lineLimit(1)
                                if detail != nil { Text(row["label"]?.string ?? "").font(.caption).lineLimit(1) }
                                if !hours.isEmpty { Text(hours).font(.caption).lineLimit(1) }
                                if let flag { Text(flag).font(.caption).foregroundStyle(.orange).lineLimit(1) }
                            }
                            .padding(.leading, CGFloat(row["depth"]?.number ?? 0) * 12)
                            .frame(width: proxy.size.width * 0.4, alignment: .leading)
                            ZStack(alignment: .leading) {
                                Color.clear
                                RoundedRectangle(cornerRadius: 2).fill(flag == nil ? Color.accentColor : .orange)
                                    .frame(width: max(1, bar * CGFloat(row["width"]?.number ?? 0) / 100), height: 12)
                                    .offset(x: bar * CGFloat(row["left"]?.number ?? 0) / 100)
                            }
                            .frame(width: bar)
                        }
                    }
                    .frame(height: hours.isEmpty ? 22 : (flag == nil ? 62 : 80))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!selectable)
                .background(row["selected"]?.bool == true ? Color.accentColor.opacity(0.12) : .clear)
                .accessibilityLabel([group, detail, row["label"]?.string, hours.isEmpty ? row["durationText"]?.string : hours, flag]
                    .compactMap { $0 }.joined(separator: ", "))
                .accessibilityAddTraits(row["selected"]?.bool == true ? .isSelected : [])
                .accessibilityIdentifier("\(testId)-row")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(node.props["title"]?.string ?? "")
    }
}
#endif
