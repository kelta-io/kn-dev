// The line grid of `kn.related-list` on the apple renderer (kn-dev spec p8/15 R25): rows nest by
// indentation with a disclosure per root with children; a tap on an editable row (or Add) opens a
// row editor sheet with the native controls `kn.record-control` draws; delete is a swipe action
// and a context-menu item through the model's confirmation; move is the list's edit mode and the
// context menu's Move up / Move down; the totals are the list's footer. The core decides every
// permission, check, position and write: these views draw its model and send its events.
// A create form's draft grid (kn-dev spec p8/32 R21) is the same list and sheet: the sheet's
// Save keeps the row in the draft, and the form's Save is the only write.
#if !os(watchOS)
import SwiftUI

/// What a gesture on the grid sends (R22's events), apart from the views so tests drive it.
@MainActor
struct LineGridIntents {
    let model: JSONValue
    let send: NodeSend

    /// R22: a grid has one of the write members; a plain list has none.
    static func isGrid(_ model: JSONValue) -> Bool {
        if model["add"]?.object != nil || model["reorder"]?.object != nil || model["totals"]?.object != nil
            || model["draft"]?.bool == true
        {
            return true
        }
        if (model["columns"]?.array ?? []).contains(where: { $0["editable"]?.bool == true }) { return true }
        return (model["rows"]?.array ?? []).contains { $0["actions"]?.object != nil || $0["depth"] != nil }
    }

    var rows: [JSONValue] { model["rows"]?.array ?? [] }
    var columns: [JSONValue] { model["columns"]?.array ?? [] }

    /// The row the editor sheet shows: the one with an open draft.
    var editingRow: JSONValue? { rows.first { $0["editing"]?.object != nil } }
    var conflictRow: JSONValue? { rows.first { $0["conflict"]?.object != nil } }
    var movable: Bool { model["reorder"]?["available"]?.bool == true }

    /// A row's refusals as the core words them: its own error, truncated children, and a draft
    /// row's `problems` (kn-dev spec p8/32 R10, R14), a cell's under its column's label, in
    /// column order.
    func notes(of row: JSONValue) -> [String] {
        var out = (row["error"]?.string).map { [$0] } ?? []
        out += (row["problems"]?["row"]?.array ?? []).compactMap(\.string)
        out += columns.compactMap { column in
            guard let field = column["field"]?.string, let text = row["problems"]?["cells"]?[field]?.string else {
                return nil
            }
            return column["label"]?.string.map { "\($0): \(text)" } ?? text
        }
        if let truncated = row["childrenTruncated"]?["text"]?.string { out.append(truncated) }
        return out
    }

    /// The editable fields of a row, in column order, without those that do not apply to it.
    func editableFields(of row: JSONValue) -> [String] {
        let notApplicable = Set((row["notApplicable"]?.array ?? []).compactMap(\.string))
        return columns.compactMap { column in
            guard column["editable"]?.bool == true, let field = column["field"]?.string,
                  !notApplicable.contains(field) else { return nil }
            return field
        }
    }

    /// A tap on a row: its first editable cell opens (`editCell`); false when nothing edits.
    @discardableResult
    func open(_ row: JSONValue) -> Bool {
        guard let key = row["key"]?.string, let field = editableFields(of: row).first else { return false }
        send("editCell", ["key": .string(key), "field": .string(field)])
        return true
    }

    func save(_ key: String) { send("saveRow", ["key": .string(key)]) }
    func cancel(_ key: String) { send("cancelRow", ["key": .string(key)]) }
    func keepEditing(_ key: String) { send("keepEditing", ["key": .string(key)]) }
    func reload(_ key: String) { send("reloadRow", ["key": .string(key)]) }
    func delete(_ key: String) { send("delete", ["key": .string(key)]) }

    func add(under parent: String? = nil) {
        send("addRow", parent.map { JSONValue.object(["under": .string($0)]) } ?? .object([:]))
    }

    /// A row action of the model's (`addUnder`, `moveUp`, `moveDown`, `delete`).
    func action(_ name: String, key: String) {
        if name == "addUnder" { add(under: key) } else { send(name, ["key": .string(key)]) }
    }

    /// A control's event inside the sheet, as the row's: `change` → `cellChange`, `search` →
    /// `cellSearch`, with the row's key.
    func cell(key: String, _ name: String, _ payload: JSONValue?) {
        guard case .object(var members) = payload ?? .null else { return }
        members["key"] = .string(key)
        switch name {
        case "change": send("cellChange", .object(members))
        case "search": send("cellSearch", .object(members))
        default: break
        }
    }

    /// The rows drawn: a collapsed row's descendants are left out.
    func visible(collapsed: Set<String>) -> [JSONValue] {
        var hidden = Set<String>()
        return rows.filter { row in
            let key = row["key"]?.string ?? ""
            if let parent = row["parent"]?.string, hidden.contains(parent) || collapsed.contains(parent) {
                hidden.insert(key)
                return false
            }
            return true
        }
    }

    func hasChildren(_ key: String) -> Bool { rows.contains { $0["parent"]?.string == key } }

    /// Edit mode's `onMove` over the drawn rows: the moved row goes before the first of its
    /// siblings at or after the destination (`move {key, before}`), or last (`before` absent).
    func move(in drawn: [JSONValue], from source: IndexSet, to destination: Int) {
        guard let from = source.first, drawn.indices.contains(from), let key = drawn[from]["key"]?.string else { return }
        let parent = drawn[from]["parent"]?.string
        let before = drawn.indices
            .filter { $0 >= destination && $0 != from }
            .first { drawn[$0]["parent"]?.string == parent && drawn[$0]["draft"]?.bool != true }
            .flatMap { drawn[$0]["key"]?.string }
        if before == key { return }
        var payload: [String: JSONValue] = ["key": .string(key)]
        if let before { payload["before"] = .string(before) }
        send("move", .object(payload))
    }
}

/// R25: the grid drawn from `kn.record-detail.v1` `$defs/relatedList`.
struct LineGridView: View {
    let model: JSONValue
    let session: RenderSession
    let node: String

    @State private var collapsed = Set<String>()
    #if os(iOS)
    @State private var editMode = EditMode.inactive
    #endif

    private var intents: LineGridIntents {
        let session = session, node = node
        return LineGridIntents(model: model) { name, payload in session.dispatch(node, name, payload) }
    }

    var body: some View {
        let intents = intents
        let drawn = intents.visible(collapsed: collapsed)
        let labels = intents.columns.compactMap { $0["label"]?.string }
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(model["title"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                #if os(iOS)
                if intents.movable {
                    EditButton().buttonStyle(.borderless)
                }
                #endif
                if let add = model["add"], add.object != nil {
                    Button { intents.add() } label: {
                        Label(add["label"]?.string ?? session.copy.text("blocks.related.add"), systemImage: "plus")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityIdentifier("related-add")
                }
            }
            if let problem = model["problem"]?.string {
                Label(problem, systemImage: "exclamationmark.circle").font(.caption).foregroundStyle(.red)
                    .accessibilityIdentifier("related-problem")
            }
            if let limit = model["addUnavailable"]?.string {
                Text(limit).font(.caption).foregroundStyle(.secondary)
                    .accessibilityIdentifier("related-add-unavailable")
            }
            List {
                if drawn.isEmpty {
                    Text(model["emptyText"]?.string ?? "").foregroundStyle(.secondary)
                }
                ForEach(Array(drawn.enumerated()), id: \.offset) { index, row in
                    LineGridRow(row: row, index: index, labels: labels, intents: intents, session: session,
                                collapsed: $collapsed)
                }
                .onMove(perform: intents.movable ? { intents.move(in: drawn, from: $0, to: $1) } : nil)
                if let totals = model["totals"], totals.object != nil {
                    Section { EmptyView() } footer: {
                        LineGridTotals(totals: totals, labels: labels, session: session)
                    }
                }
            }
            .listStyle(.plain)
            .frame(minHeight: CGFloat(max(drawn.count, 1)) * 52 + CGFloat(drawn.reduce(0) { total, row in
                total + intents.notes(of: row).count + (row["notChecked"]?.string == nil ? 0 : 1)
            }) * 18 + (model["totals"]?.object != nil ? 64 : 0))
            #if os(iOS)
            .environment(\.editMode, $editMode)
            #endif
            if model["reorder"]?["available"]?.bool == false, let reason = model["reorder"]?["reason"]?.string {
                Text(reason).font(.caption).foregroundStyle(.secondary)
            }
            if let more = model["more"], let link = more["link"] {
                Button(more["label"]?.string ?? "") { session.follow(link) }
                    .buttonStyle(.borderless)
                    .accessibilityIdentifier("related-more")
            }
        }
        .sheet(isPresented: Binding(
            get: { intents.editingRow != nil },
            set: { shown in
                if !shown, let key = intents.editingRow?["key"]?.string { intents.cancel(key) }
            }
        )) {
            if let row = intents.editingRow {
                LineGridEditor(row: row, model: model, intents: intents, session: session)
            }
        }
        .alert(
            intents.conflictRow?["conflict"]?["title"]?.string ?? "",
            isPresented: Binding(get: { intents.conflictRow != nil }, set: { _ in })
        ) {
            let key = intents.conflictRow?["key"]?.string ?? ""
            let conflict = intents.conflictRow?["conflict"]
            Button(conflict?["keepEditing"]?.string ?? "") { intents.keepEditing(key) }
                .accessibilityIdentifier("conflict-keep-editing")
            Button(conflict?["reload"]?.string ?? "") { intents.reload(key) }
                .accessibilityIdentifier("conflict-reload")
        } message: {
            Text(intents.conflictRow?["conflict"]?["description"]?.string ?? "")
        }
        .modifier(DeleteConfirmation(deleting: model["deleting"], session: session, node: node))
    }
}

/// One drawn row: its cells, its depth, its disclosure, its swipe and context-menu actions.
struct LineGridRow: View {
    let row: JSONValue
    let index: Int
    let labels: [String]
    let intents: LineGridIntents
    let session: RenderSession
    @Binding var collapsed: Set<String>

    var body: some View {
        let key = row["key"]?.string ?? ""
        let depth = Int(row["depth"]?.number ?? 0)
        let actions = row["actions"]
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .top, spacing: 6) {
                if intents.hasChildren(key) {
                    let open = !collapsed.contains(key)
                    Button {
                        if open { collapsed.insert(key) } else { collapsed.remove(key) }
                    } label: {
                        Image(systemName: open ? "chevron.down" : "chevron.right")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(row["cells"]?[0]?["text"]?.string ?? key)
                }
                Button {
                    if !intents.open(row), let link = row["link"], link.object != nil { session.follow(link) }
                } label: {
                    RowCells(row: row, columns: labels, session: session).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            notes
        }
        .padding(.leading, CGFloat(depth) * 20)
        .accessibilityIdentifier("related-row-\(index)")
        .swipeActions(edge: .trailing) {
            if let delete = actions?["delete"], delete.object != nil {
                Button(role: .destructive) { intents.delete(key) } label: {
                    Label(delete["label"]?.string ?? session.copy.text("blocks.related.delete"), systemImage: "trash")
                }
            }
        }
        .contextMenu {
            if let link = row["link"], link.object != nil, row["draft"]?.bool != true {
                Button(session.copy.text("blocks.reference.open")) { session.follow(link) }
            }
            ForEach(["addUnder", "moveUp", "moveDown", "delete"], id: \.self) { name in
                if let action = actions?[name], action.object != nil {
                    Button(role: name == "delete" ? .destructive : nil) { intents.action(name, key: key) } label: {
                        Text(action["label"]?.string ?? "")
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var notes: some View {
        let messages = intents.notes(of: row)
        if !messages.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(Array(messages.enumerated()), id: \.offset) {
                    Text($0.element).font(.caption).foregroundStyle(.red)
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("related-row-error-\(index)")
        }
        if let skipped = row["notChecked"]?.string {
            Text(skipped).font(.caption).foregroundStyle(.secondary)
                .accessibilityIdentifier("related-row-unchecked-\(index)")
        }
    }
}

/// The row editor sheet: the row's editable cells as the form's controls, its errors, Cancel and
/// Save. Every size class shows it as a sheet over the record page.
struct LineGridEditor: View {
    let row: JSONValue
    let model: JSONValue
    let intents: LineGridIntents
    let session: RenderSession

    var body: some View {
        let key = row["key"]?.string ?? ""
        let editing = row["editing"] ?? .null
        let busy = editing["busy"]?.bool == true
        NavigationStack {
            Form {
                let messages = (editing["errors"]?.array ?? []).compactMap(\.string)
                    + (editing["notices"]?.array ?? []).compactMap(\.string)
                if !messages.isEmpty {
                    Section {
                        ForEach(messages, id: \.self) { Label($0, systemImage: "exclamationmark.circle").foregroundStyle(.red) }
                    }
                    .accessibilityIdentifier("related-row-error")
                }
                Section {
                    ForEach(intents.editableFields(of: row), id: \.self) { field in
                        if let control = editing["cells"]?[field], control.object != nil {
                            FieldControl(control: control, copy: session.copy) { name, payload in
                                intents.cell(key: key, name, payload)
                            }
                            .accessibilityIdentifier("related-cell-\(field)")
                        }
                    }
                }
            }
            .navigationTitle(model["title"]?.string ?? "")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(model["labels"]?["cancel"]?.string ?? session.copy.text("blocks.related.cancel")) {
                        intents.cancel(key)
                    }
                    .accessibilityIdentifier("related-cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(model["labels"]?["save"]?.string ?? session.copy.text("blocks.related.save")) {
                        intents.save(key)
                    }
                    .disabled(busy)
                    .accessibilityIdentifier("related-save")
                }
            }
        }
        .interactiveDismissDisabled(busy)
    }
}

/// The list's footer: the count in the first cell, then each measure under its column.
struct LineGridTotals: View {
    let totals: JSONValue
    let labels: [String]
    let session: RenderSession

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(session.copy.text("blocks.related.totals")).font(.caption.weight(.semibold))
            if totals["status"]?.string == "error" {
                Text(totals["error"]?["title"]?.string ?? session.copy.text("blocks.related.totalsFailed"))
                    .font(.caption).foregroundStyle(.red)
            } else {
                if let count = totals["count"], count.object != nil {
                    DisplayValue(value: count, session: session, linked: false)
                }
                let cells = totals["cells"]?.array ?? []
                ForEach(cells.indices, id: \.self) { index in
                    let cell = cells[index]
                    if cell.object != nil {
                        HStack(alignment: .firstTextBaseline) {
                            if index < labels.count {
                                Text(labels[index]).font(.caption).foregroundStyle(.secondary).frame(minWidth: 80, alignment: .leading)
                            }
                            DisplayValue(value: cell, session: session, linked: false)
                        }
                    }
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("related-totals")
    }
}
#endif
