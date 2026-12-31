// The list keys of the apple renderer (kn-dev spec p8/02 R40, R42; p1/11 → Record list; p2/28):
// `kn.record-list` in its table, kanban, gallery and calendar modes with its views, filters and
// columns, and `kn.data-table` (`kn.stat` is `StatView.swift`). The core reads the pages, keeps the list's state, sorts,
// groups and writes every text; these views draw `render-models/kn.record-list.v1` and the others
// and send their events (`search`, `filter`, `sort`, `page`, `open`, `selectView`, `move`, …).
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

// MARK: kn.record-list

struct RecordListNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        VStack(alignment: .leading, spacing: 12) {
            switch model["status"]?.string {
            case "noUser":
                Text(model["title"]?.string ?? "").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                Text(model["emptyText"]?.string ?? "").foregroundStyle(.secondary)
            case "error":
                ModelErrorNotice(error: model["error"], session: session) { send("$retry") }
            case "misconfigured":
                ErrorNotice(testId: "list-misconfigured", title: model["errorText"]?.string ?? "", copy: session.copy)
            case "hidden":
                // A list with `limit` the caller cannot read draws nothing (kn-dev spec p8/27 R3).
                EmptyView()
            case "ready":
                ListHeader(model: model, session: session, node: node.id)
                ListBulk(model: model, session: session, node: node.id)
                if model["views"]?.object == nil {
                    PlainList(model: model, session: session, node: node.id)
                } else {
                    ViewsList(model: model, session: session, node: node.id)
                }
                if let viewAll = model["viewAll"], let link = viewAll["link"], link.object != nil {
                    Button(viewAll["label"]?.string ?? "") { session.follow(link) }
                        .accessibilityIdentifier("list-view-all")
                }
            default:
                ModelLoading(text: model["loadingText"]?.string, session: session)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(ListDeleteConfirmation(deleting: model["deleting"], session: session, node: node.id))
    }

    private func send(_ name: String, _ payload: JSONValue? = nil) {
        session.dispatch(node.id, name, payload)
    }
}

/// The list's title, New and the favorite's route.
struct ListHeader: View {
    let model: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(model["title"]?.string ?? "").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Spacer()
            if let create = model["create"], let link = create["link"] {
                Button { session.follow(link) } label: {
                    Label(create["label"]?.string ?? "", systemImage: "plus")
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut("n", modifiers: [.command, .shift])
                .accessibilityIdentifier("new-button")
            }
        }
    }
}

/// Search (sent on submit) and the route's filters: text, a picker or a toggle.
struct ListFilters: View {
    let model: JSONValue
    let session: RenderSession
    let node: String
    @State private var text = ""

    var body: some View {
        let filters = model["filters"]?.array ?? []
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .bottom, spacing: 12) { content(filters) }
            VStack(alignment: .leading, spacing: 8) { content(filters) }
        }
        .onAppear { text = model["search"]?["text"]?.string ?? "" }
    }

    @ViewBuilder
    private func content(_ filters: [JSONValue]) -> some View {
        if let search = model["search"], search.object != nil {
            TextField(search["placeholder"]?.string ?? "", text: $text)
                .textFieldStyle(.roundedBorder)
                .frame(minWidth: 160, maxWidth: 280)
                .accessibilityLabel(search["label"]?.string ?? "")
                .accessibilityIdentifier("search-input")
                .onSubmit { session.dispatch(node, "search", ["text": .string(text)]) }
        }
        ForEach(filters.indices, id: \.self) { index in
            ListFilter(filter: filters[index], session: session, node: node)
        }
    }
}

struct ListFilter: View {
    let filter: JSONValue
    let session: RenderSession
    let node: String
    @State private var text = ""

    var body: some View {
        let field = filter["field"]?.string ?? ""
        let label = filter["label"]?.string ?? ""
        VStack(alignment: .leading, spacing: 2) {
            switch filter["control"]?.string {
            case "text":
                Text(label).font(.caption).foregroundStyle(.secondary)
                TextField(label, text: $text)
                    .textFieldStyle(.roundedBorder)
                    .frame(minWidth: 120, maxWidth: 220)
                    .onChange(of: text) { _, now in
                        if now != filter["text"]?.string {
                            session.dispatch(node, "filterText", ["field": .string(field), "text": .string(now)])
                        }
                    }
                    .onAppear { text = filter["text"]?.string ?? "" }
                    .accessibilityIdentifier("filter-\(field)")
                if let error = filter["error"]?.string {
                    Text(error).font(.caption).foregroundStyle(.red).accessibilityIdentifier("filter-\(field)-error")
                }
            case "select":
                let options = filter["options"]?.array ?? []
                Picker(label, selection: Binding(
                    get: { filter["value"]?.string ?? "" },
                    set: { session.dispatch(node, "filter", ["field": .string(field), "value": .string($0)]) }
                )) {
                    ForEach(options.indices, id: \.self) { index in
                        Text(options[index]["label"]?.string ?? "").tag(options[index]["value"]?.string ?? "")
                    }
                }
                .accessibilityIdentifier("filter-\(field)")
            case "toggle":
                Toggle(label, isOn: Binding(
                    get: { filter["value"]?.bool == true },
                    set: { session.dispatch(node, "filter", ["field": .string(field), "value": .bool($0)]) }
                ))
                .accessibilityIdentifier("filter-\(field)")
            default:
                EmptyView()
            }
        }
    }
}

/// What to do about an empty list, where the block says so (kn-dev spec p11/02 R33).
struct EmptyHint: View {
    let model: JSONValue

    var body: some View {
        if let hint = model["emptyHint"]?.string {
            Text(hint).font(.subheadline).foregroundStyle(.secondary).accessibilityIdentifier("list-empty-hint")
        }
    }
}

/// The list without views: search, the filters, the table and its pages.
struct PlainList: View {
    let model: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        if model["search"]?.object != nil || !(model["filters"]?.array ?? []).isEmpty {
            ListFilters(model: model, session: session, node: node)
        }
        let list = model["list"] ?? .null
        switch list["status"]?.string {
        case "error":
            ModelErrorNotice(error: list["error"], session: session) { session.dispatch(node, "retryList") }
        case "ready":
            let rows = model["rows"]?.array ?? []
            if rows.isEmpty {
                Text(model["emptyText"]?.string ?? "").foregroundStyle(.secondary).accessibilityIdentifier("list-empty")
                EmptyHint(model: model)
            } else {
                ListTable(
                    title: model["title"]?.string ?? "",
                    columns: model["columns"]?.array ?? [],
                    rows: rows,
                    groups: [],
                    fetching: list["fetching"]?.bool == true,
                    numbered: false,
                    selection: model["selection"],
                    session: session,
                    node: node
                )
            }
            ListPager(pagination: model["pagination"], session: session, node: node)
        default:
            ModelLoading(text: model["loadingText"]?.string, session: session)
        }
    }
}

/// The page buttons and the page size (`page {number}`, `pageSize {size}`).
struct ListPager: View {
    let pagination: JSONValue?
    let session: RenderSession
    let node: String

    var body: some View {
        if let pagination, pagination.object != nil {
            HStack {
                Pager(pagination: pagination, session: session) { session.dispatch(node, "page", ["number": .number(Double($0))]) }
                Spacer()
                let sizes = (pagination["sizes"]?.array ?? []).compactMap(\.number)
                if !sizes.isEmpty {
                    Picker("", selection: Binding(
                        get: { pagination["size"]?.number ?? sizes[0] },
                        set: { session.dispatch(node, "pageSize", ["size": .number($0)]) }
                    )) {
                        ForEach(sizes, id: \.self) { Text(verbatim: "\(Int($0))").tag($0) }
                    }
                    .labelsHidden()
                    .fixedSize()
                    .accessibilityIdentifier("page-size")
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("pagination")
        }
    }
}

/// One row of a list table, identified by its record key.
struct ListRow: Identifiable {
    let value: JSONValue
    let at: Int
    var id: String { value["key"]?.string ?? "#\(at)" }
}

/// A column's sort as the table's sort order; the table never sorts, the core does.
struct FieldOrder: SortComparator, Hashable {
    let field: String
    var order: SortOrder = .forward

    func compare(_: ListRow, _: ListRow) -> ComparisonResult { .orderedSame }
}

/// The table mode (R40): a `Table` with sortable columns at expanded width, else a list of each
/// row's first cell over the next two.
struct ListTable: View {
    let title: String
    let columns: [JSONValue]
    let rows: [JSONValue]
    let groups: [JSONValue]
    let fetching: Bool
    let numbered: Bool
    /// The list's `selection` (kn-dev spec p8/26): a checkbox column when wide, an Edit mode when compact.
    var selection: JSONValue?
    let session: RenderSession
    let node: String
    @State private var width: CGFloat = 0
    @State private var editing = false

    private var selecting: JSONValue? { selection?.object == nil ? nil : selection }

    var body: some View {
        let items = rows.enumerated().map { ListRow(value: $1, at: $0) }
        let isWide = width >= 840 && groups.isEmpty
        VStack(alignment: .leading, spacing: 4) {
            selectionHeader(isWide: isWide)
            Group {
                if isWide {
                    wide(items)
                } else if groups.isEmpty {
                    narrow(items)
                } else {
                    grouped(items)
                }
            }
        }
        .opacity(fetching ? 0.6 : 1)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
        .accessibilityIdentifier("data-table")
    }

    /// Wide: the header checkbox above the columns. Compact: an Edit button that turns the leading
    /// circles on (R29); leaving it clears the selection so no choice stays hidden.
    @ViewBuilder
    private func selectionHeader(isWide: Bool) -> some View {
        if let selecting {
            HStack(spacing: 8) {
                if isWide {
                    SelectAllBox(selection: selecting, session: session, node: node)
                    Text(selecting["headerLabel"]?.string ?? "").font(.caption).foregroundStyle(.secondary)
                } else {
                    Button(session.copy.text(editing ? "blocks.selection.done" : "blocks.selection.edit")) {
                        editing.toggle()
                        if !editing, (selecting["count"]?.number ?? 0) > 0 { session.dispatch(node, "clearSelection") }
                    }
                    .accessibilityIdentifier("select-edit")
                    if editing { SelectAllBox(selection: selecting, session: session, node: node, circle: true) }
                }
                Spacer()
            }
        }
    }

    private var sortOrder: Binding<[FieldOrder]> {
        Binding(
            get: {
                columns.compactMap { column in
                    guard let field = column["field"]?.string, let sort = column["sort"]?.string else { return nil }
                    return FieldOrder(field: field, order: sort == "desc" ? .reverse : .forward)
                }
            },
            set: { next in
                guard let first = next.first else { return }
                let sortable = columns.first { $0["field"]?.string == first.field }?["sortable"]?.bool == true
                guard sortable else { return }
                var payload: [String: JSONValue] = ["field": .string(first.field)]
                if numbered { payload["add"] = .bool(false) }
                session.dispatch(node, "sort", .object(payload))
            }
        )
    }

    private func wide(_ items: [ListRow]) -> some View {
        let fields = columns.indices.map { ColumnRef(at: $0, field: columns[$0]["field"]?.string ?? "", label: columns[$0]["label"]?.string ?? "") }
        return Table(items, sortOrder: sortOrder) {
            TableColumn("") { (row: ListRow) in
                if let selecting { RowSelectionBox(row: row, selection: selecting, session: session, node: node) }
            }
            .width(min: selecting == nil ? 0 : 32, ideal: selecting == nil ? 0 : 36, max: selecting == nil ? 0 : 44)
            TableColumnForEach(fields) { column in
                TableColumn(column.label, sortUsing: FieldOrder(field: column.field)) { (row: ListRow) in
                    let cells = row.value["cells"]?.array ?? []
                    DisplayValue(value: column.at < cells.count ? cells[column.at] : nil, session: session)
                        .fontWeight(column.at == 0 && row.value["selected"]?.bool == true ? .semibold : nil)
                        .accessibilityAddTraits(column.at == 0 && row.value["selected"]?.bool == true ? .isSelected : [])
                        .accessibilityIdentifier(column.at == 0 ? "row-\(row.at)" : "")
                }
            }
            TableColumn(session.copy.text("blocks.list.actions")) { (row: ListRow) in
                RowActions(row: row, session: session, node: node)
            }
            .width(min: 60, ideal: 80, max: 120)
        }
        .frame(height: CGFloat(items.count) * 30 + 34)
        .contextMenu(forSelectionType: ListRow.ID.self) { _ in } primaryAction: { keys in
            if let key = keys.first { session.dispatch(node, "open", ["key": .string(key)]) }
        }
    }

    private func narrow(_ items: [ListRow]) -> some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(items) { row in CompactRow(row: row, selection: editing ? selecting : nil, session: session, node: node) }
        }
    }

    @ViewBuilder
    private func grouped(_ items: [ListRow]) -> some View {
        let byKey = Dictionary(items.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(groups.indices, id: \.self) { index in
                let group = groups[index]
                let keys = (group["rows"]?.array ?? []).compactMap(\.string)
                VStack(alignment: .leading, spacing: 2) {
                    HStack {
                        Text(group["label"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                        if let count = group["count"]?.number { Text(verbatim: "\(Int(count))").foregroundStyle(.secondary) }
                    }
                    let sums = group["sums"]?.array ?? []
                    if !sums.isEmpty {
                        Text(sums.map { "\($0["label"]?.string ?? ""): \($0["value"]?.string ?? "")" }.joined(separator: " · "))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                .padding(.top, 8)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("group-\(group["key"]?.string ?? "")")
                ForEach(keys, id: \.self) { key in
                    if let row = byKey[key] { CompactRow(row: row, selection: editing ? selecting : nil, session: session, node: node) }
                }
            }
        }
    }
}

struct ColumnRef: Identifiable {
    let at: Int
    let field: String
    let label: String
    var id: Int { at }
}

/// A row at compact width: its first cell, the next two under it, and its actions.
struct CompactRow: View {
    let row: ListRow
    /// Set in Edit mode: a leading circle and a tap that chooses the row instead of opening it.
    var selection: JSONValue?
    let session: RenderSession
    let node: String

    var body: some View {
        let cells = row.value["cells"]?.array ?? []
        HStack(alignment: .center) {
            if let selection { RowSelectionBox(row: row, selection: selection, session: session, node: node, circle: true) }
            Button {
                session.dispatch(node, selection == nil ? "open" : "select", ["key": .string(row.id)])
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    DisplayValue(value: cells.first, session: session, linked: false).font(.body)
                    ForEach(Array(cells.dropFirst().prefix(2).enumerated()), id: \.offset) { _, cell in
                        DisplayValue(value: cell, session: session, linked: false).font(.subheadline).foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("row-\(row.at)")
            RowActions(row: row, session: session, node: node)
        }
        .padding(.vertical, 8)
        .overlay(alignment: .bottom) { Divider() }
        .modifier(ChosenRecord(key: row.id, selected: row.value["selected"]?.bool == true))
        .contextMenu {
            RowActionItems(row: row, session: session, node: node)
            NewWindowItem(link: row.value["link"], session: session)
        }
    }
}

/// "Open in New Window" for a model's link (R41), where the device has windows.
struct NewWindowItem: View {
    let link: JSONValue?
    let session: RenderSession

    var body: some View {
        if let link, link.object != nil, let open = session.openWindow {
            Button { open(link) } label: { Label(session.copy.text("blocks.native.openWindow"), systemImage: "macwindow.badge.plus") }
        }
    }
}

/// Edit (the row's edit link) and Delete (`delete {key}`, confirmed by the core's dialog).
struct RowActions: View {
    let row: ListRow
    let session: RenderSession
    let node: String

    var body: some View {
        if row.value["edit"]?.object != nil || row.value["delete"]?.object != nil {
            Menu {
                RowActionItems(row: row, session: session, node: node)
            } label: {
                Image(systemName: "ellipsis.circle")
            }
            .menuStyle(.borderlessButton)
            .fixedSize()
            .accessibilityLabel(session.copy.text("blocks.list.actions"))
            .accessibilityIdentifier("row-actions-\(row.at)")
        }
    }
}

struct RowActionItems: View {
    let row: ListRow
    let session: RenderSession
    let node: String

    var body: some View {
        if let edit = row.value["edit"], let link = edit["link"] {
            Button { session.follow(link) } label: { Label(edit["label"]?.string ?? "", systemImage: "pencil") }
                .accessibilityIdentifier("edit-button-\(row.at)")
        }
        if let delete = row.value["delete"], delete.object != nil {
            Button(role: .destructive) { session.dispatch(node, "delete", ["key": .string(row.id)]) } label: {
                Label(delete["label"]?.string ?? "", systemImage: "trash")
            }
            .accessibilityIdentifier("delete-button-\(row.at)")
        }
    }
}

/// The row delete's confirmation (`confirm`, then `cascade`): the core's texts, `confirmDelete`,
/// `cancelDelete`.
struct ListDeleteConfirmation: ViewModifier {
    let deleting: JSONValue?
    let session: RenderSession
    let node: String

    func body(content: Content) -> some View {
        let open = deleting?.object != nil
        content.alert(
            deleting?["title"]?.string ?? "",
            isPresented: Binding(get: { open }, set: { if !$0, open { session.dispatch(node, "cancelDelete") } })
        ) {
            Button(deleting?["confirmLabel"]?.string ?? session.copy.text("blocks.delete.confirm"), role: .destructive) {
                session.dispatch(node, "confirmDelete")
            }
            .disabled(deleting?["busy"]?.bool == true)
            .accessibilityIdentifier("confirm-dialog-confirm")
            Button(session.copy.text("blocks.views.cancel"), role: .cancel) { session.dispatch(node, "cancelDelete") }
        } message: {
            Text([deleting?["description"]?.string, deleting?["error"]?["title"]?.string].compactMap { $0 }.joined(separator: "\n"))
        }
    }
}

// MARK: The list with views

struct ViewsList: View {
    let model: JSONValue
    let session: RenderSession
    let node: String
    @State private var choosingColumns = false

    var body: some View {
        let views = model["views"] ?? .null
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .bottom, spacing: 8) { toolbar(views) }
            VStack(alignment: .leading, spacing: 8) { toolbar(views) }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(views["toolbarLabel"]?.string ?? "")
        ListFilters(model: model, session: session, node: node)
        if let builder = model["filterBuilder"], builder.object != nil {
            FilterBuilderView(builder: builder, session: session, node: node)
        }
        FilterChips(chips: model["chips"]?.array ?? [], session: session, node: node)
        if let error = views["error"]?.string {
            Text(error).font(.callout).foregroundStyle(.secondary).accessibilityIdentifier("views-error")
        }
        if let notice = model["notice"]?.string {
            Text(notice).font(.callout).foregroundStyle(.secondary).accessibilityIdentifier("view-unavailable")
        }
        ViewsBody(model: model, session: session, node: node)
            .sheet(isPresented: Binding(get: { model["dialog"]?.object != nil }, set: { if !$0 { session.dispatch(node, "dialogCancel") } })) {
                ViewDialog(dialog: model["dialog"] ?? .null, session: session, node: node)
            }
            .sheet(isPresented: $choosingColumns) {
                ColumnChooser(chooser: model["columnChooser"] ?? .null, session: session, node: node) { choosingColumns = false }
            }
            .modifier(ViewDeleteConfirmation(confirm: model["viewDelete"], session: session, node: node))
    }

    @ViewBuilder
    private func toolbar(_ views: JSONValue) -> some View {
        let shared = views["shared"]?.array ?? []
        let personal = views["personal"]?.array ?? []
        Picker(session.copy.text("blocks.views.label"), selection: Binding(
            get: { views["current"]?.string ?? "" },
            set: { session.dispatch(node, "selectView", ["view": $0.isEmpty ? .null : .string($0)]) }
        )) {
            Text(session.copy.text("blocks.views.none")).tag("")
            if !shared.isEmpty {
                Section(session.copy.text("blocks.views.shared")) {
                    ForEach(shared.indices, id: \.self) { Text(shared[$0]["label"]?.string ?? "").tag(shared[$0]["id"]?.string ?? "") }
                }
            }
            if !personal.isEmpty {
                Section(session.copy.text("blocks.views.mine")) {
                    ForEach(personal.indices, id: \.self) { Text(personal[$0]["label"]?.string ?? "").tag(personal[$0]["id"]?.string ?? "") }
                }
            }
        }
        .fixedSize()
        .accessibilityIdentifier("view-selector")
        let actions = views["actions"]?.array ?? []
        if !actions.isEmpty {
            Menu {
                ForEach(actions.indices, id: \.self) { index in
                    let action = actions[index]
                    let value = action["value"]?.string ?? ""
                    Button(role: action["tone"]?.string == "danger" ? .destructive : nil) { session.dispatch(node, value) } label: {
                        Text(action["label"]?.string ?? "")
                    }
                    .accessibilityIdentifier(Self.actionIds[value] ?? value)
                }
            } label: {
                Image(systemName: "ellipsis.circle")
            }
            .fixedSize()
            .accessibilityLabel(session.copy.text("blocks.views.actions"))
            .accessibilityIdentifier("view-actions")
        }
        if let save = views["save"]?.string {
            Button { session.dispatch(node, "viewSave") } label: { Label(save, systemImage: "star") }
                .accessibilityIdentifier("save-view-button")
        }
        if let publish = views["publish"]?.string {
            Button { session.dispatch(node, "viewPublish") } label: { Label(publish, systemImage: "globe") }
                .accessibilityIdentifier("publish-view-button")
        }
        Spacer(minLength: 0)
        if let group = model["group"], group.object != nil {
            OptionPicker(choice: group, testId: "group-by") { session.dispatch(node, "group", ["field": .string($0)]) }
        } else if let field = model["modeField"], field.object != nil {
            OptionPicker(choice: field, testId: "mode-field") { session.dispatch(node, "modeField", ["field": .string($0)]) }
        }
        if let mode = model["mode"], mode.object != nil {
            OptionPicker(choice: mode, testId: "list-mode") { session.dispatch(node, "mode", ["mode": .string($0)]) }
        }
        if model["columnChooser"]?.object != nil {
            Button { choosingColumns = true } label: { Label(session.copy.text("blocks.columns.label"), systemImage: "tablecells") }
                .accessibilityIdentifier("column-chooser")
        }
    }

    static let actionIds = ["viewUpdate": "view-update", "viewRename": "view-rename", "viewDefault": "view-default", "viewDelete": "view-delete"]
}

/// A `{label, value, options}` choice as a menu picker.
struct OptionPicker: View {
    let choice: JSONValue
    let testId: String
    let pick: (String) -> Void

    var body: some View {
        let options = choice["options"]?.array ?? []
        Picker(choice["label"]?.string ?? "", selection: Binding(get: { choice["value"]?.string ?? "" }, set: pick)) {
            ForEach(options.indices, id: \.self) { Text(options[$0]["label"]?.string ?? "").tag(options[$0]["value"]?.string ?? "") }
        }
        .fixedSize()
        .accessibilityIdentifier(testId)
    }
}

/// The mode's body: busy, a notice, an error, or the table, split rows, board, gallery or calendar.
struct ViewsBody: View {
    let model: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        mode.modifier(MoveChrome(model: model, errorKey: "moveError", session: session, node: node))
    }

    @ViewBuilder
    private var mode: some View {
        let shown = model["body"] ?? .null
        switch shown["kind"]?.string {
        case "unavailable":
            Label(shown["text"]?.string ?? "", systemImage: "exclamationmark.triangle").accessibilityIdentifier("view-unavailable")
        case "modeEmpty":
            Label(shown["text"]?.string ?? "", systemImage: "info.circle").accessibilityIdentifier("mode-empty")
        case "empty":
            Text(shown["text"]?.string ?? "").foregroundStyle(.secondary).accessibilityIdentifier("list-empty")
            EmptyHint(model: model)
        case "error":
            ModelErrorNotice(error: shown["error"], session: session) { session.dispatch(node, "retryList") }
        case "table":
            if let notice = shown["groupNotice"]?.string {
                Text(notice).font(.callout).foregroundStyle(.secondary).accessibilityIdentifier("group-totals-unavailable")
            }
            ListTable(
                title: model["title"]?.string ?? "",
                columns: shown["columns"]?.array ?? [],
                rows: shown["rows"]?.array ?? [],
                groups: shown["groups"]?.array ?? [],
                fetching: shown["fetching"]?.bool == true,
                numbered: true,
                selection: model["selection"],
                session: session,
                node: node
            )
            ListPager(pagination: shown["pagination"], session: session, node: node)
        case "split":
            SplitRows(data: shown, session: session, node: node)
            ListPager(pagination: shown["pagination"], session: session, node: node)
        case "kanban":
            KanbanBoard(data: shown, moveLabel: model["moveLabel"]?.string, session: session, node: node)
            ListPager(pagination: shown["pagination"], session: session, node: node)
        case "gallery":
            GalleryGrid(data: shown, session: session)
            ListPager(pagination: shown["pagination"], session: session, node: node)
        case "calendar":
            CalendarMonth(
                data: shown, title: model["title"]?.string ?? "", moveLabel: model["moveLabel"]?.string, session: session, node: node
            )
        default:
            ModelLoading(text: shown["text"]?.string ?? model["loadingText"]?.string, session: session)
        }
    }
}

/// A split list's rows (kn-dev spec p8/36 R23, R24): the display value with the stage badge at its
/// end, then up to three values; under collapsible group headers with their true counts. A row
/// sends `open {key}`, and the record shows in the pane beside the list.
struct SplitRows: View {
    let data: JSONValue
    let session: RenderSession
    let node: String
    @State private var collapsed: Set<String> = []

    var body: some View {
        let rows = (data["cards"]?.array ?? []).enumerated().map { ListRow(value: $1, at: $0) }
        let groups = data["groups"]?.array
        VStack(alignment: .leading, spacing: 4) {
            if let notice = data["groupNotice"]?.string {
                Text(notice).font(.callout).foregroundStyle(.secondary).accessibilityIdentifier("group-totals-unavailable")
            }
            LazyVStack(alignment: .leading, spacing: 0) {
                if let groups {
                    let byKey = Dictionary(rows.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
                    ForEach(groups.indices, id: \.self) { index in
                        let key = groups[index]["key"]?.string ?? ""
                        header(groups[index], key: key)
                        if !collapsed.contains(key) {
                            ForEach((groups[index]["rows"]?.array ?? []).compactMap(\.string), id: \.self) { id in
                                if let row = byKey[id] { line(row) }
                            }
                        }
                    }
                } else {
                    ForEach(rows) { line($0) }
                }
            }
        }
        .opacity(data["fetching"]?.bool == true ? 0.6 : 1)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(data["label"]?.string ?? "")
        .accessibilityIdentifier("split-list")
    }

    private func header(_ group: JSONValue, key: String) -> some View {
        Button {
            if collapsed.remove(key) == nil { collapsed.insert(key) }
        } label: {
            HStack {
                Image(systemName: collapsed.contains(key) ? "chevron.right" : "chevron.down").font(.caption).accessibilityHidden(true)
                Text(group["label"]?.string ?? "").font(.headline)
                if let count = group["count"]?.number {
                    Text(session.copy.format("blocks.list.groupCount", ["count": String(Int(count))]))
                        .font(.caption).foregroundStyle(.secondary)
                }
                ForEach(Array((group["sums"]?.array ?? []).enumerated()), id: \.offset) { _, sum in
                    Text(verbatim: "\(sum["label"]?.string ?? ""): \(sum["value"]?.string ?? "")")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(.isHeader)
        .accessibilityIdentifier("group-\(key)")
    }

    private func line(_ row: ListRow) -> some View {
        let selected = row.value["selected"]?.bool == true
        let fields = row.value["fields"]?.array ?? []
        return Button { session.dispatch(node, "open", ["key": .string(row.id)]) } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(row.value["title"]?.string ?? "").font(.body.weight(.medium)).lineLimit(1)
                    Spacer(minLength: 8)
                    if let badge = row.value["badge"], badge.object != nil {
                        DisplayValue(value: badge, session: session, linked: false)
                    }
                }
                if !fields.isEmpty {
                    HStack(spacing: 12) {
                        ForEach(fields.indices, id: \.self) { index in
                            DisplayValue(value: fields[index]["value"], session: session, linked: false)
                                .lineLimit(1)
                                .accessibilityLabel("\(fields[index]["label"]?.string ?? "") \(fields[index]["value"]?["text"]?.string ?? "")")
                        }
                    }
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .padding(.horizontal, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("split-row-\(row.at)")
        .padding(.vertical, 4)
        .overlay(alignment: .bottom) { Divider() }
        .modifier(ChosenRecord(key: row.id, selected: selected))
    }
}

/// The applied filters as chips (kn-dev spec p8/34 R5), each with its remove button.
struct FilterChips: View {
    let chips: [JSONValue]
    let session: RenderSession
    let node: String

    var body: some View {
        if !chips.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(chips.indices, id: \.self) { index in
                        chip(chips[index], index: index)
                    }
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("list-filter-chips")
        }
    }

    private func chip(_ chip: JSONValue, index: Int) -> some View {
        HStack(spacing: 4) {
            Text(chip["label"]?.string ?? "").font(.caption)
            Button { session.dispatch(node, "filterRemoveApplied", ["key": chip["key"] ?? .null]) } label: {
                Image(systemName: "xmark.circle.fill")
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(chip["removeLabel"]?.string ?? "")
            .accessibilityIdentifier("filter-chip-remove-\(index)")
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(.quaternary, in: Capsule())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("filter-chip-\(index)")
    }
}

/// A card's title and its fields; the card opens its link.
struct ListCard: View {
    let card: JSONValue
    let session: RenderSession

    var body: some View {
        let fields = card["fields"]?.array ?? []
        let content = VStack(alignment: .leading, spacing: 4) {
            Text(card["title"]?.string ?? "").font(.headline)
            ForEach(fields.indices, id: \.self) { index in
                HStack(alignment: .firstTextBaseline) {
                    Text(fields[index]["label"]?.string ?? "").font(.caption).foregroundStyle(.secondary)
                    DisplayValue(value: fields[index]["value"], session: session, linked: false).font(.callout)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10)
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
        if let link = card["link"], link.object != nil {
            Button { session.follow(link) } label: { content.contentShape(Rectangle()) }
                .buttonStyle(.plain)
                .contextMenu { NewWindowItem(link: link, session: session) }
        } else {
            content
        }
    }
}

/// The board: a lane per value and its cards. A movable card is dragged to a lane (`move {key, to:
/// {lane}}`), or moved by its menu: "Move…", which opens the core's dialog, and a lane to move to.
struct KanbanBoard: View {
    let data: JSONValue
    let moveLabel: String?
    let session: RenderSession
    let node: String

    var body: some View {
        let lanes = data["lanes"]?.array ?? []
        let canMove = data["canMove"]?.bool == true
        ScrollView(.horizontal) {
            LazyHStack(alignment: .top, spacing: 12) {
                ForEach(lanes.indices, id: \.self) { index in
                    let lane = lanes[index]
                    let cards = lane["cards"]?.array ?? []
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text(lane["label"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                            if let count = lane["count"]?.number { Text(verbatim: "\(Int(count))").foregroundStyle(.secondary) }
                        }
                        ForEach(cards.indices, id: \.self) { at in
                            let card = cards[at]
                            let key = card["key"]?.string ?? ""
                            let busy = card["busy"]?.bool == true
                            let movable = canMove && card["movable"]?.bool == true && !busy
                            ListCard(card: card, session: session)
                                .modifier(DraggableRecord(key: key, movable: movable))
                                .contextMenu {
                                    if movable { moveItems(key: key, from: lane, lanes: lanes) }
                                }
                                .opacity(busy ? 0.6 : 1)
                                .overlay(alignment: .topTrailing) {
                                    if movable {
                                        Menu { moveItems(key: key, from: lane, lanes: lanes) } label: {
                                            Image(systemName: "arrow.left.arrow.right").frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                                        }
                                        .menuStyle(.borderlessButton)
                                        .fixedSize()
                                        .modifier(MoveFocus(key: key))
                                        .accessibilityLabel(session.copy.text("blocks.kanban.move"))
                                        .accessibilityIdentifier("kanban-move-\(key)")
                                    } else if busy {
                                        ProgressView().controlSize(.small).padding(8).accessibilityHidden(true)
                                    }
                                }
                                .accessibilityElement(children: .contain)
                                .accessibilityIdentifier("kanban-card-\(key)")
                        }
                    }
                    .frame(width: 260, alignment: .topLeading)
                    .frame(minHeight: 120, alignment: .top)
                    .modifier(RecordDrop { DragMove.lane($0, lane["key"] ?? .null, session: session, node: node) })
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("kanban-lane-\(lane["key"]?.string ?? "none")")
                }
            }
        }
        .accessibilityIdentifier("kanban-board")
    }

    @ViewBuilder
    private func moveItems(key: String, from lane: JSONValue, lanes: [JSONValue]) -> some View {
        if let moveLabel {
            Button(moveLabel) { DragMove.open(key, session: session, node: node) }
        }
        ForEach(lanes.indices, id: \.self) { index in
            let target = lanes[index]
            if target["key"] != lane["key"] {
                Button(target["label"]?.string ?? "") {
                    DragMove.lane(key, target["key"] ?? .null, session: session, node: node)
                }
            }
        }
    }
}

/// The gallery: a grid of cards.
struct GalleryGrid: View {
    let data: JSONValue
    let session: RenderSession

    var body: some View {
        let cards = data["cards"]?.array ?? []
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 200), spacing: 12)], alignment: .leading, spacing: 12) {
            ForEach(cards.indices, id: \.self) { index in
                ListCard(card: cards[index], session: session)
                    .modifier(ChosenRecord(key: cards[index]["key"]?.string, selected: cards[index]["selected"]?.bool == true))
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("gallery-card-\(cards[index]["key"]?.string ?? "")")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(session.copy.text("blocks.gallery.label"))
        .accessibilityIdentifier("gallery-grid")
    }
}

/// The month: previous, today, next, the weekday names, and each week's days with their entries.
struct CalendarMonth: View {
    let data: JSONValue
    let title: String
    var moveLabel: String?
    let session: RenderSession
    let node: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Button { session.dispatch(node, "calendarStep", ["by": -1]) } label: { Image(systemName: "chevron.left") }
                    .accessibilityLabel(session.copy.text("blocks.calendar.previous"))
                    .accessibilityIdentifier("calendar-prev")
                Button(session.copy.text("blocks.calendar.today")) { session.dispatch(node, "calendarToday") }
                    .accessibilityIdentifier("calendar-today")
                Button { session.dispatch(node, "calendarStep", ["by": 1]) } label: { Image(systemName: "chevron.right") }
                    .accessibilityLabel(session.copy.text("blocks.calendar.next"))
                    .accessibilityIdentifier("calendar-next")
                if let month = data["label"]?.string { Text(month).font(.headline) }
            }
            if let truncated = data["truncated"]?.string {
                Text(truncated).font(.callout).foregroundStyle(.secondary).accessibilityIdentifier("calendar-truncated")
            }
            let weekdays = (data["weekdays"]?.array ?? []).compactMap(\.string)
            let weeks = data["weeks"]?.array ?? []
            Grid(horizontalSpacing: 2, verticalSpacing: 2) {
                GridRow {
                    ForEach(weekdays, id: \.self) { Text($0).font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity) }
                }
                ForEach(weeks.indices, id: \.self) { index in
                    let days = weeks[index].array ?? []
                    GridRow {
                        ForEach(days.indices, id: \.self) { at in CalendarDay(day: days[at], moveLabel: moveLabel, session: session, node: node) }
                    }
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(title)
            .accessibilityIdentifier("calendar-grid")
        }
    }
}

struct CalendarDay: View {
    let day: JSONValue
    var moveLabel: String?
    let session: RenderSession
    let node: String

    var body: some View {
        let entries = day["entries"]?.array ?? []
        let date = day["day"]?.string ?? ""
        VStack(alignment: .leading, spacing: 2) {
            Button {
                session.dispatch(node, "calendarDay", ["day": .string(date)])
            } label: {
                Text(verbatim: day["number"]?.number.map { "\(Int($0))" } ?? "")
                    .font(.caption.weight(day["today"]?.bool == true ? .bold : .regular))
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(day["label"]?.string ?? date)
            ForEach(entries.indices, id: \.self) { index in
                chip(entries[index])
            }
            if let more = day["more"]?.string { Text(more).font(.caption2).foregroundStyle(.secondary) }
        }
        .frame(maxWidth: .infinity, minHeight: 56, alignment: .topLeading)
        .padding(4)
        .opacity(day["inMonth"]?.bool == false ? 0.5 : 1)
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 4))
        .modifier(RecordDrop { DragMove.day($0, date, session: session, node: node) })
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("calendar-day-\(date)")
    }

    /// A record's chip: a press opens it; a movable one is dragged to a day, or moved by "Move…".
    @ViewBuilder
    private func chip(_ entry: JSONValue) -> some View {
        let key = entry["key"]?.string ?? ""
        let busy = entry["busy"]?.bool == true
        let movable = entry["movable"]?.bool == true && !busy
        let button = Button(entry["title"]?.string ?? "") { if let link = entry["link"] { session.follow(link) } }
            .buttonStyle(.borderless)
            .font(.caption2)
            .lineLimit(1)
            .opacity(busy ? 0.6 : 1)
            .modifier(DraggableRecord(key: key, movable: movable))
            .modifier(MoveFocus(key: key))
        if movable, let moveLabel {
            button
                .contextMenu { Button(moveLabel) { DragMove.open(key, session: session, node: node) } }
                .accessibilityAction(named: moveLabel) { DragMove.open(key, session: session, node: node) }
        } else {
            button
        }
    }
}

/// The filter builder's rows: field, operator and value, with Add and Remove.
struct FilterBuilderView: View {
    let builder: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        let fields = builder["fields"]?.array ?? []
        let rows = builder["rows"]?.array ?? []
        VStack(alignment: .leading, spacing: 6) {
            Text(builder["label"]?.string ?? "").font(.subheadline.weight(.medium))
            ForEach(rows.indices, id: \.self) { index in
                FilterRow(row: rows[index], fields: fields, index: index, session: session, node: node)
            }
            Button { session.dispatch(node, "filterAdd") } label: { Label(session.copy.text("blocks.filterBuilder.add"), systemImage: "plus") }
                .disabled(fields.isEmpty)
                .accessibilityIdentifier("filter-add")
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("filter-builder")
    }
}

struct FilterRow: View {
    let row: JSONValue
    let fields: [JSONValue]
    let index: Int
    let session: RenderSession
    let node: String
    @State private var text = ""

    var body: some View {
        let key = row["key"] ?? .null
        let field = fields.first { $0["value"] == row["field"] }
        let operators = field?["operators"]?.array ?? []
        let options = field?["options"]?.array ?? []
        HStack {
            Picker(session.copy.text("blocks.filterBuilder.field"), selection: Binding(
                get: { row["field"]?.string ?? "" },
                set: { session.dispatch(node, "filterField", ["key": key, "value": .string($0)]) }
            )) {
                Text(session.copy.text("blocks.filterBuilder.chooseField")).tag("")
                ForEach(fields.indices, id: \.self) { Text(fields[$0]["label"]?.string ?? "").tag(fields[$0]["value"]?.string ?? "") }
            }
            .labelsHidden()
            .fixedSize()
            if !operators.isEmpty {
                Picker(session.copy.text("blocks.filterBuilder.operator"), selection: Binding(
                    get: { row["op"]?.string ?? "" },
                    set: { session.dispatch(node, "filterOp", ["key": key, "value": .string($0)]) }
                )) {
                    ForEach(operators.indices, id: \.self) { Text(operators[$0]["label"]?.string ?? "").tag(operators[$0]["value"]?.string ?? "") }
                }
                .labelsHidden()
                .fixedSize()
            }
            if !options.isEmpty || field?["boolean"]?.bool == true {
                let choices = options.isEmpty
                    ? [("true", session.copy.text("blocks.filterBuilder.true")), ("false", session.copy.text("blocks.filterBuilder.false"))]
                    : options.map { ($0["value"]?.string ?? "", $0["label"]?.string ?? "") }
                Picker(session.copy.text("blocks.filterBuilder.value"), selection: Binding(
                    get: { row["text"]?.string ?? "" },
                    set: { session.dispatch(node, "filterValue", ["key": key, "value": .string($0)]) }
                )) {
                    Text(verbatim: "—").tag("")
                    ForEach(choices, id: \.0) { Text($0.1).tag($0.0) }
                }
                .labelsHidden()
                .fixedSize()
            } else if field != nil {
                TextField(session.copy.text("blocks.filterBuilder.value"), text: $text)
                    .textFieldStyle(.roundedBorder)
                    .frame(maxWidth: 200)
                    .onAppear { text = row["text"]?.string ?? "" }
                    .onChange(of: text) { _, now in
                        if now != row["text"]?.string { session.dispatch(node, "filterValue", ["key": key, "value": .string(now)]) }
                    }
            }
            Button(role: .destructive) { session.dispatch(node, "filterRemove", ["key": key]) } label: { Image(systemName: "minus.circle") }
                .buttonStyle(.borderless)
                .accessibilityLabel(session.copy.text("blocks.filterBuilder.remove"))
                .accessibilityIdentifier("filter-remove-\(index)")
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("filter-row-\(index)")
    }
}

/// Save as, Publish and Rename of a view: its name, its default, Cancel and Submit.
struct ViewDialog: View {
    let dialog: JSONValue
    let session: RenderSession
    let node: String
    @State private var name = ""

    var body: some View {
        NavigationStack {
            Form {
                TextField(dialog["nameLabel"]?.string ?? "", text: $name)
                    .onAppear { name = dialog["name"]?.string ?? "" }
                    .onChange(of: name) { _, now in
                        if now != dialog["name"]?.string { session.dispatch(node, "dialogName", ["value": .string(String(now.prefix(100)))]) }
                    }
                    .onSubmit { if dialog["canSubmit"]?.bool == true { session.dispatch(node, "dialogSubmit") } }
                if let fallback = dialog["default"], fallback.object != nil {
                    Toggle(fallback["label"]?.string ?? "", isOn: Binding(
                        get: { fallback["value"]?.bool == true },
                        set: { session.dispatch(node, "dialogDefault", ["value": .bool($0)]) }
                    ))
                }
                if let error = dialog["error"], error.object != nil {
                    Label(error["title"]?.string ?? "", systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                }
            }
            .navigationTitle(dialog["title"]?.string ?? "")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(dialog["cancel"]?.string ?? "") { session.dispatch(node, "dialogCancel") }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(dialog["submit"]?.string ?? "") { session.dispatch(node, "dialogSubmit") }
                        .disabled(dialog["canSubmit"]?.bool != true || dialog["busy"]?.bool == true)
                        .accessibilityIdentifier("view-dialog-submit")
                }
            }
        }
        .frame(minWidth: 320, minHeight: 200)
    }
}

struct ViewDeleteConfirmation: ViewModifier {
    let confirm: JSONValue?
    let session: RenderSession
    let node: String

    func body(content: Content) -> some View {
        let open = confirm?.object != nil
        content.alert(
            confirm?["title"]?.string ?? "",
            isPresented: Binding(get: { open }, set: { if !$0, open { session.dispatch(node, "cancelViewDelete") } })
        ) {
            Button(confirm?["confirmLabel"]?.string ?? "", role: .destructive) { session.dispatch(node, "confirmViewDelete") }
                .disabled(confirm?["busy"]?.bool == true)
            Button(session.copy.text("blocks.views.cancel"), role: .cancel) { session.dispatch(node, "cancelViewDelete") }
        } message: {
            Text([confirm?["description"]?.string, confirm?["error"]?["title"]?.string].compactMap { $0 }.joined(separator: "\n"))
        }
    }
}

/// The shown columns in order, each with up, down and hide; the hidden ones to show again
/// (`columns {fields}`).
struct ColumnChooser: View {
    let chooser: JSONValue
    let session: RenderSession
    let node: String
    let done: () -> Void

    var body: some View {
        let shown = (chooser["shown"]?.array ?? []).compactMap { option in option["value"]?.string.map { ($0, option["label"]?.string ?? $0) } }
        let hidden = (chooser["hidden"]?.array ?? []).compactMap { option in option["value"]?.string.map { ($0, option["label"]?.string ?? $0) } }
        let fields = shown.map(\.0)
        NavigationStack {
            List {
                Section {
                    ForEach(Array(shown.enumerated()), id: \.element.0) { at, column in
                        HStack {
                            Toggle(column.1, isOn: Binding(get: { true }, set: { _ in send(fields.filter { $0 != column.0 }) }))
                                .disabled(fields.count == 1)
                                .accessibilityIdentifier("column-toggle-\(column.0)")
                            Button { send(swap(fields, at, at - 1)) } label: { Image(systemName: "arrow.up") }
                                .disabled(at == 0)
                                .accessibilityLabel(session.copy.text("blocks.columns.up"))
                                .accessibilityIdentifier("column-up-\(column.0)")
                            Button { send(swap(fields, at, at + 1)) } label: { Image(systemName: "arrow.down") }
                                .disabled(at == fields.count - 1)
                                .accessibilityLabel(session.copy.text("blocks.columns.down"))
                                .accessibilityIdentifier("column-down-\(column.0)")
                        }
                        .buttonStyle(.borderless)
                    }
                }
                if !hidden.isEmpty {
                    Section {
                        ForEach(hidden, id: \.0) { column in
                            Toggle(column.1, isOn: Binding(get: { false }, set: { _ in send(fields + [column.0]) }))
                                .accessibilityIdentifier("column-toggle-\(column.0)")
                        }
                    }
                }
            }
            .navigationTitle(session.copy.text("blocks.columns.title"))
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button(session.copy.text("blocks.views.cancel"), action: done) }
            }
        }
        .frame(minWidth: 320, minHeight: 360)
    }

    private func swap(_ fields: [String], _ a: Int, _ b: Int) -> [String] {
        var out = fields
        out.swapAt(a, b)
        return out
    }

    private func send(_ fields: [String]) {
        session.dispatch(node, "columns", ["fields": .array(fields.map(JSONValue.string))])
    }
}

// MARK: kn.data-table

/// A module's table (p2/31): the definition's columns, the core's rows with tones, row actions
/// (`rowAction {key, action}`, confirmed by the core), selection and Load more.
struct DataTableNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var width: CGFloat = 0

    var body: some View {
        let model = node.model ?? .null
        let testId = node.testId
        Group {
            switch model["data"]?.string {
            case "ready":
                ready(model, testId: testId)
            case "error":
                ErrorNotice(testId: "\(testId)-error", title: session.copy.text("blocks.dataTable.failed"), retry: { send("$retry") }, copy: session.copy)
            default:
                ModelLoading(text: nil, session: session).accessibilityIdentifier("\(testId)-loading")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    @ViewBuilder
    private func ready(_ model: JSONValue, testId: String) -> some View {
        let columns = (node.props["columns"]?.array ?? []).map { $0["label"]?.string ?? "" }
        let rows = model["rows"]?.array ?? []
        let actions = model["actions"]?.array ?? []
        let selectable = model["selectable"]?.bool == true
        VStack(alignment: .leading, spacing: 8) {
            if rows.isEmpty {
                Text(session.copy.text(node.props["empty"]?.string ?? "blocks.dataTable.empty"))
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("\(testId)-empty")
            } else if width >= 840 {
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 8) {
                    GridRow {
                        ForEach(columns.indices, id: \.self) { Text(columns[$0]).font(.caption.weight(.medium)).foregroundStyle(.secondary) }
                        if !actions.isEmpty { Text(verbatim: "").accessibilityHidden(true) }
                    }
                    ForEach(rows.indices, id: \.self) { index in
                        let row = rows[index]
                        let cells = row["cells"]?.array ?? []
                        GridRow {
                            ForEach(cells.indices, id: \.self) { at in cell(cells[at], row: row, first: at == 0, selectable: selectable, testId: testId) }
                            if !actions.isEmpty { rowActions(row, testId: testId) }
                        }
                        .accessibilityElement(children: .contain)
                        .accessibilityIdentifier("\(testId)-row")
                    }
                }
            } else {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(rows.indices, id: \.self) { index in
                        let row = rows[index]
                        let cells = row["cells"]?.array ?? []
                        HStack(alignment: .top) {
                            VStack(alignment: .leading, spacing: 2) {
                                ForEach(cells.indices, id: \.self) { at in
                                    HStack(alignment: .firstTextBaseline) {
                                        if at > 0, at < columns.count { Text(columns[at]).font(.caption).foregroundStyle(.secondary) }
                                        cell(cells[at], row: row, first: at == 0, selectable: selectable, testId: testId)
                                    }
                                }
                            }
                            Spacer()
                            if !actions.isEmpty { rowActions(row, testId: testId) }
                        }
                        .padding(.vertical, 6)
                        .overlay(alignment: .bottom) { Divider() }
                        .accessibilityElement(children: .contain)
                        .accessibilityIdentifier("\(testId)-row")
                    }
                }
            }
            let paging = model["paging"] ?? .null
            if paging["more"]?.bool == true || paging["loading"]?.bool == true || paging["failed"]?.bool == true {
                HStack {
                    Button(session.copy.text("blocks.dataTable.loadMore")) { send("loadMore") }
                        .disabled(paging["loading"]?.bool == true)
                        .accessibilityIdentifier("\(testId)-more")
                    if paging["failed"]?.bool == true {
                        Text(session.copy.text("blocks.dataTable.moreFailed")).foregroundStyle(.red)
                    }
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(node.props["label"]?.string ?? "")
        .alert(
            model["confirm"]?["title"]?.string ?? "",
            isPresented: Binding(get: { model["confirm"]?.object != nil }, set: { if !$0 { send("cancelAction") } })
        ) {
            Button(model["confirm"]?["confirmLabel"]?.string ?? "") { send("confirmAction") }
            Button(session.copy.text("blocks.views.cancel"), role: .cancel) { send("cancelAction") }
        } message: {
            Text(model["confirm"]?["description"]?.string ?? "")
        }
    }

    @ViewBuilder
    private func cell(_ cell: JSONValue, row: JSONValue, first: Bool, selectable: Bool, testId: String) -> some View {
        let text = cell["text"]?.string ?? ""
        if first, selectable, let key = row["key"]?.string {
            Button(text.isEmpty ? key : text) { send("selectRow", ["key": .string(key)]) }
                .buttonStyle(.borderless)
                .accessibilityAddTraits(row["selected"]?.bool == true ? .isSelected : [])
                .accessibilityIdentifier("\(testId)-select")
        } else if let tone = cell["tone"]?.string, !text.isEmpty {
            Text(text)
                .font(.caption.weight(.medium))
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(Self.tone(tone).opacity(0.15), in: Capsule())
                .foregroundStyle(Self.tone(tone))
        } else {
            Text(text)
        }
    }

    @ViewBuilder
    private func rowActions(_ row: JSONValue, testId: String) -> some View {
        if let key = row["key"]?.string {
            let actions = row["actions"]?.array ?? []
            HStack {
                ForEach(actions.indices, id: \.self) { index in
                    let action = actions[index]
                    VStack(alignment: .trailing, spacing: 2) {
                        Button(action["label"]?.string ?? "") { send("rowAction", ["key": .string(key), "action": action["action"] ?? .null]) }
                            .disabled(action["busy"]?.bool == true)
                            .accessibilityIdentifier("\(testId)-action")
                        if let error = action["error"]?.string {
                            Text(error).font(.caption).foregroundStyle(.red).accessibilityIdentifier("\(testId)-action-error")
                        }
                    }
                }
            }
            .buttonStyle(.borderless)
        }
    }

    static func tone(_ tone: String) -> Color {
        switch tone {
        case "danger": .red
        case "success": .green
        case "warning": .orange
        default: .accentColor
        }
    }

    private func send(_ name: String, _ payload: JSONValue? = nil) {
        session.dispatch(node.id, name, payload)
    }
}
#endif
