// The record keys of the apple renderer (kn-dev spec p8/02 R14, R27, R29; p2/34; p1/11 → Record
// detail and form): `kn.record-detail`, its header, sections, fields and related lists, and
// `kn.record-form` with `kn.record-control`. The core reads the record, decides which fields show
// and which are editable, writes every text and runs the save; these views draw its model and send
// its events (`editField`, `fieldChange`, `commitField`, `submit`, `delete`, `action {key}`, …).
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

// MARK: Shared pieces

/// How one value shows (`record-list` `$defs/display`): text, a link to a record's route, an
/// `href`, rich text, an error or empty; kn-dev spec ops/ui-ledger R18's tone badges, check,
/// JSON rows, copy button and age; and p8/14 R23's `icon` (decorative, before the value) and
/// `tone` (the value as a tone badge with its text). The core decided each (R19); only the
/// styling is Swift's.
struct DisplayValue: View {
    let value: JSONValue?
    let session: RenderSession
    var linked = true
    @State private var showRaw = false

    var body: some View {
        let parts = DisplayParts(value)
        if let defined = value?["definedValues"], defined.object != nil {
            DefinedDetailValues(model: defined)
        } else if let tone = parts.tone, Self.badged(value, parts) {
            toned(tone, parts)
        } else if let icon = parts.icon, value?["error"]?.string == nil {
            HStack(alignment: .center, spacing: 6) {
                IconView(name: icon, size: 14)
                content(parts)
            }
        } else {
            content(parts)
        }
    }

    /// A value a rule's tone draws as one badge: plain text, a number, a link, a check or an
    /// age. A picklist's badges take the tone themselves; rich text, rows, an error, an
    /// unavailable reference and an empty value stay as they are.
    static func badged(_ value: JSONValue?, _ parts: DisplayParts) -> Bool {
        parts.badges.isEmpty && parts.rows.isEmpty && value?["richText"]?.object == nil
            && value?["error"]?.string == nil && value?["unavailable"]?.string == nil && value?["empty"]?.bool != true
    }

    /// The value as Ledger's tone badge, its icon in the dot's place, still a link when it is one.
    @ViewBuilder
    private func toned(_ tone: DisplayParts.Tone, _ parts: DisplayParts) -> some View {
        let badge = ToneBadge(badge: .init(text: value?["text"]?.string ?? "", tone: tone, color: nil, icon: parts.icon))
        if linked, let link = value?["link"], link.object != nil {
            Button { session.follow(link) } label: { badge }
                .buttonStyle(.plain)
                .accessibilityAddTraits(.isLink)
                .accessibilityRemoveTraits(.isButton)
        } else if linked, let href = value?["href"]?.string {
            Button { session.openHref(href) } label: { badge }
                .buttonStyle(.plain)
                .accessibilityAddTraits(.isLink)
                .accessibilityRemoveTraits(.isButton)
        } else {
            badge
        }
    }

    @ViewBuilder
    private func content(_ parts: DisplayParts) -> some View {
        let text = value?["text"]?.string ?? ""
        if let document = value?["richText"], document.object != nil {
            RichTextView(document: document)
        } else if let error = value?["error"]?.string {
            Label(error, systemImage: "exclamationmark.circle").foregroundStyle(.red)
        } else if let unavailable = value?["unavailable"]?.string {
            Text(unavailable).italic().foregroundStyle(.secondary)
        } else if value?["empty"]?.bool == true {
            Text(text.isEmpty ? "—" : text).foregroundStyle(.secondary)
        } else if !parts.badges.isEmpty {
            HStack(spacing: 4) {
                ForEach(Array(parts.badges.enumerated()), id: \.offset) { _, badge in ToneBadge(badge: badge) }
            }
        } else if let check = parts.check {
            if check {
                Label(text, systemImage: "checkmark").foregroundStyle(ThemeColor(.success))
            } else {
                Text(verbatim: "—").foregroundStyle(.secondary).accessibilityLabel(text)
            }
        } else if !parts.rows.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                if showRaw {
                    Text(text).font(.caption.monospaced()).textSelection(.enabled)
                } else {
                    Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 2) {
                        ForEach(parts.rows, id: \.key) { row in
                            GridRow {
                                Text(row.key).foregroundStyle(.secondary)
                                Text(row.text).textSelection(.enabled)
                            }
                        }
                    }
                    .font(.caption.monospaced())
                    if parts.more > 0 {
                        Text(session.copy.plural("blocks.value.jsonMore", count: String(parts.more)))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                Button(session.copy.text(showRaw ? "blocks.value.viewRows" : "blocks.value.viewRaw")) { showRaw.toggle() }
                    .buttonStyle(.borderless).font(.caption)
            }
        } else if linked, let link = value?["link"], link.object != nil {
            Button(text) { session.follow(link) }
                .buttonStyle(.borderless)
                .accessibilityAddTraits(.isLink)
                .accessibilityRemoveTraits(.isButton)
        } else if linked, let href = value?["href"]?.string {
            HStack(spacing: 4) {
                Button(text) { session.openHref(href) }
                    .buttonStyle(.borderless)
                    .accessibilityAddTraits(.isLink)
                    .accessibilityRemoveTraits(.isButton)
                if parts.copy {
                    Button {
                        Pasteboard.copy(text)
                    } label: {
                        Image(systemName: "doc.on.doc")
                    }
                    .buttonStyle(.borderless)
                    .foregroundStyle(.secondary)
                    .accessibilityLabel(session.copy.format("blocks.value.copy", ["value": text]))
                }
            }
        } else if value?["code"]?.bool == true {
            Text(text).font(.callout.monospaced()).textSelection(.enabled)
        } else if let age = parts.age {
            HStack(spacing: 8) {
                Text(text).textSelection(.enabled)
                Text(age).font(.caption).foregroundStyle(.secondary)
            }
        } else if parts.numeric {
            // R9: tabular figures.
            Text(text).monospacedDigit().textSelection(.enabled)
        } else {
            Text(text).textSelection(.enabled)
        }
    }
}

/// A picklist value's badge (R14, C5): the tone's text on its 12% tint and a dot; a free `color`
/// colours only the dot.
struct ToneBadge: View {
    let badge: DisplayParts.Badge

    var body: some View {
        let tone = badge.tone.token
        HStack(spacing: 6) {
            if let icon = badge.icon {
                // Kn-dev spec p8/14 R11: the value's icon in place of the dot; decorative, the text says it.
                IconView(name: icon, size: 12)
            } else {
                Circle()
                    .fill(badge.color.map { AnyShapeStyle($0.color) } ?? AnyShapeStyle(tone.map { ThemeColor($0) } ?? ThemeColor(.mutedFg)))
                    .frame(width: 6, height: 6)
                    .accessibilityHidden(true)
            }
            Text(badge.text).font(.caption.weight(.medium))
        }
        .padding(.horizontal, 8)
        .frame(minHeight: 22)
        .foregroundStyle(tone.map { ThemeColor($0) } ?? ThemeColor(.mutedFg))
        .background(Capsule().fill(tone.map { ThemeColor($0) } ?? ThemeColor(.accent)).opacity(tone == nil ? 1 : 0.12))
    }
}

/// The system pasteboard: a copy button's one write.
enum Pasteboard {
    static func copy(_ text: String) {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #else
        UIPasteboard.general.string = text
        #endif
    }
}

/// A failed read (`record-list` `$defs/error`): its detail, its request id, Retry.
struct ModelErrorNotice: View {
    let error: JSONValue?
    let session: RenderSession
    var retry: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ErrorNotice(
                testId: "error-message",
                title: error?["detail"]?.string ?? session.copy.text("blocks.view.error"),
                retry: retry,
                copy: session.copy
            )
            if let requestId = error?["requestId"]?.string {
                Text(verbatim: requestId).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
            }
        }
    }
}

/// A model's loading state: a progress view named by the core's text.
struct ModelLoading: View {
    let text: String?
    let session: RenderSession

    var body: some View {
        ProgressView()
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityLabel(text ?? session.copy.text("blocks.view.loading"))
    }
}

/// A grid of `span`-wide cells: `columns` per row when wide, one column when compact (R37).
struct SpanGrid<Item: Identifiable, Cell: View>: View {
    let columns: Int
    let items: [Item]
    let span: (Item) -> Int
    @ViewBuilder let cell: (Item) -> Cell
    @State private var width: CGFloat = 0

    var body: some View {
        let count = width < 600 ? 1 : max(1, columns)
        Grid(alignment: .topLeading, horizontalSpacing: 16, verticalSpacing: 12) {
            ForEach(rows(count), id: \.first?.id) { row in
                GridRow {
                    ForEach(row) { item in
                        cell(item).gridCellColumns(min(count, max(1, span(item))))
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private func rows(_ count: Int) -> [[Item]] {
        var out: [[Item]] = []
        var row: [Item] = []
        var used = 0
        for item in items {
            let wide = min(count, max(1, span(item)))
            if used + wide > count, !row.isEmpty {
                out.append(row)
                row = []
                used = 0
            }
            row.append(item)
            used += wide
        }
        if !row.isEmpty { out.append(row) }
        return out
    }
}

/// A conflict after a stale save: keep editing, or reload the record.
struct ConflictNotice: View {
    let conflict: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(conflict["title"]?.string ?? "", systemImage: "exclamationmark.triangle").font(.headline)
            Text(conflict["description"]?.string ?? "")
            HStack {
                Button(conflict["keepEditing"]?.string ?? "") { session.dispatch(node, "keepEditing") }
                    .accessibilityIdentifier("conflict-keep-editing")
                Button(conflict["reload"]?.string ?? "") { session.dispatch(node, "reloadRecord") }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("conflict-reload")
            }
            .disabled(conflict["busy"]?.bool == true)
        }
        .padding(12)
        .background(.yellow.opacity(0.15), in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("conflict-notice")
    }
}

/// The delete confirmation (`deleting`): confirm, then the cascade stage with its count (R29).
struct DeleteConfirmation: ViewModifier {
    let deleting: JSONValue?
    let session: RenderSession
    let node: String

    func body(content: Content) -> some View {
        content.alert(
            deleting?["title"]?.string ?? "",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { session.dispatch(node, "cancelDelete") } })
        ) {
            Button(deleting?["confirmLabel"]?.string ?? "", role: .destructive) { session.dispatch(node, "confirmDelete") }
                .accessibilityIdentifier("confirm-delete")
                .disabled(deleting?["busy"]?.bool == true)
            Button(session.copy.text("blocks.view.cancel"), role: .cancel) { session.dispatch(node, "cancelDelete") }
        } message: {
            Text(deleting?["error"]?["title"]?.string ?? deleting?["description"]?.string ?? "")
        }
    }
}

/// One field of a record: its label and value, with the inline edit when the core allows it.
struct DetailField: Identifiable {
    let model: JSONValue
    var id: String { model["field"]?.string ?? "" }
}

/// A field's value, or its inline editor (`editing`): the events go to `node` with the field.
struct InlineField: View {
    let field: JSONValue
    let node: String
    let session: RenderSession

    var body: some View {
        let name = field["field"]?.string ?? ""
        let send: NodeSend = { event, payload in
            var members = payload?.object ?? [:]
            members["field"] = .string(name)
            session.dispatch(node, event, .object(members))
        }
        // Kn-dev spec p8/29 R11: a reference value's peek, when the core sent one.
        let shown = DisplayValue(value: field["value"], session: session)
            .peekable(field["peek"], node: node, field: name, session: session, testId: "inline-field-\(name)-peek")
        Group {
            if field["editable"]?.bool != true {
                shown
            } else if let editing = field["editing"], editing.object != nil {
                InlineEditor(field: field, editing: editing, session: session, send: send)
            } else {
                HStack(alignment: .firstTextBaseline) {
                    shown
                    Spacer(minLength: 4)
                    Button { send("editField", nil) } label: { Image(systemName: "pencil") }
                        .buttonStyle(.borderless)
                        .accessibilityLabel(field["editLabel"]?.string ?? field["label"]?.string ?? name)
                        .accessibilityIdentifier("inline-field-\(name)-edit")
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("inline-field-\(name)")
    }
}

/// The labels and formatted values come from the pinned definition set in the shared core.
private struct DefinedDetailValues: View {
    let model: JSONValue

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array((model["groups"]?.array ?? []).enumerated()), id: \.offset) { _, group in
                if let label = group["label"]?.string { Text(label).font(.headline) }
                ForEach(Array((group["items"]?.array ?? []).enumerated()), id: \.offset) { _, item in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item["label"]?.string ?? "").font(.caption).foregroundStyle(.secondary)
                        Text(item["displayText"]?.string ?? "")
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }
}

/// The open inline edit: the field control, Save and Cancel; Return commits a single line.
struct InlineEditor: View {
    let field: JSONValue
    let editing: JSONValue
    let session: RenderSession
    let send: NodeSend

    var body: some View {
        var control: [String: JSONValue] = [
            "field": field["field"] ?? "", "label": field["label"] ?? "", "renderer": editing["renderer"] ?? "text",
            "value": editing["value"] ?? .null, "error": editing["error"] ?? .null, "required": false, "help": .null,
            "disabled": editing["busy"] ?? false,
        ]
        for key in ["options", "free", "reference", "money"] { if let value = editing[key] { control[key] = value } }
        return VStack(alignment: .leading, spacing: 6) {
            FieldControl(control: .object(control), copy: session.copy) { name, payload in
                // The control's edit is the detail's `fieldChange`; a reference's typing is `search`.
                if name == "change" {
                    send("fieldChange", ["value": payload?["value"] ?? .null])
                } else if name == "search" {
                    send("search", ["text": payload?["text"] ?? ""])
                }
            }
            .onSubmit { if editing["multiline"]?.bool != true { send("commitField", nil) } }
            HStack {
                Button(session.copy.text("blocks.form.save")) { send("commitField", nil) }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.return, modifiers: .command)
                Button(session.copy.text("blocks.form.cancel")) { send("cancelField", nil) }
                    .keyboardShortcut(.escape, modifiers: [])
                if editing["busy"]?.bool == true { ProgressView().controlSize(.small).accessibilityHidden(true) }
            }
            .disabled(editing["busy"]?.bool == true)
        }
    }
}

// MARK: kn.record-detail

struct RecordDetailNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model
        VStack(alignment: .leading, spacing: 16) {
            switch model?["status"]?.string {
            case "ready":
                ready(model ?? .null)
            case "error":
                ModelErrorNotice(error: model?["error"], session: session) { session.dispatch(node.id, "$retry") }
            default:
                ModelLoading(text: model?["loadingText"]?.string, session: session)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(DeleteConfirmation(deleting: model?["deleting"].flatMap { $0.object == nil ? nil : $0 }, session: session, node: node.id))
    }

    @ViewBuilder
    private func ready(_ model: JSONValue) -> some View {
        header(model)
        if let approval = model["approval"], approval.object != nil { ApprovalStrip(approval: approval) }
        if let conflict = model["conflict"], conflict.object != nil {
            ConflictNotice(conflict: conflict, session: session, node: node.id)
        }
        let groups = model["groups"]?.array ?? []
        if groups.count > 1 {
            Picker(model["tabsLabel"]?.string ?? "", selection: Binding(
                get: { model["tab"]?.string ?? "" },
                set: { session.dispatch(node.id, "tab", ["name": .string($0)]) }
            )) {
                ForEach(groups.compactMap { $0["name"]?.string }, id: \.self) { name in
                    Text(RecordTabs.label(of: groups.first { $0["name"]?.string == name }, name: name)).tag(name)
                }
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("record-tabs")
        }
        let tab = model["tab"]?.string
        let tabs = node.children("tabs")
        if let tab, tabs.contains(tab) {
            NodeView(id: tab)
        } else if tab == nil || tab == groups.first?["name"]?.string || groups.isEmpty {
            details(model)
        }
        // Kn-dev spec p8/25 R25: the composer and the timeline, in the main column below the sections and tabs.
        Slot(node: node, name: "footer")
        if model["rail"]?.bool == true {
            // No container of its own: one with a single field would take the field node's id.
            VStack(alignment: .leading, spacing: 12) {
                if let label = model["railLabel"]?.string {
                    Text(label).font(.subheadline).foregroundStyle(.secondary)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("record-rail")
                }
                Slot(node: node, name: "rail")
            }
        }
    }

    @ViewBuilder
    private func header(_ model: JSONValue) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline) { titleBlock(model); Spacer(); headerActions(model) }
            VStack(alignment: .leading, spacing: 8) { titleBlock(model); headerActions(model) }
        }
    }

    private func titleBlock(_ model: JSONValue) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if node.children("header").isEmpty {
                Text(model["title"]?.string ?? "").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("record-title")
            } else {
                Slot(node: node, name: "header")
            }
        }
    }

    @ViewBuilder
    private func headerActions(_ model: JSONValue) -> some View {
        HStack {
            Slot(node: node, name: "actions")
            if let edit = model["edit"], let link = edit["link"], link.object != nil {
                Button(edit["label"]?.string ?? "") { session.follow(link) }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("edit-button")
            }
            RecordActionItems.primary(model["primaryActions"]?.array ?? [], nodeId: node.id, session: session)
            let menu = model["menu"]?.array ?? []
            if !menu.isEmpty {
                let actions = Set((model["actions"]?.array ?? []).compactMap { $0["key"]?.string })
                Menu {
                    ForEach(menu.compactMap { $0["key"]?.string }, id: \.self) { key in
                        let item = menu.first { $0["key"]?.string == key }
                        if let item, RecordActionItems.isData(item) {
                            // Kn-dev spec p8/23 R21: a data-defined item is drawn from the core's item alone.
                            RecordActionItems.menuButton(item, nodeId: node.id, session: session)
                        } else {
                            Button(item?["label"]?.string ?? key, role: item?["tone"]?.string == "danger" ? .destructive : nil) {
                                if actions.contains(key) {
                                    session.dispatch(node.id, "action", ["key": .string(key)])
                                } else {
                                    session.dispatch(node.id, key)
                                }
                            }
                            .accessibilityIdentifier(key == "delete" ? "delete-button" : "record-action-\(key)")
                        }
                    }
                } label: {
                    Label(model["menuLabel"]?.string ?? "", systemImage: "ellipsis.circle").labelStyle(.iconOnly)
                }
                .accessibilityLabel(model["menuLabel"]?.string ?? "")
                .accessibilityIdentifier("record-menu")
            }
        }
    }

    @ViewBuilder
    private func details(_ model: JSONValue) -> some View {
        if !node.children("body").isEmpty {
            Slot(node: node, name: "body")
        } else {
            let fields = (model["fields"]?.array ?? []).map(DetailField.init)
            SpanGrid(columns: 2, items: fields, span: { _ in 1 }) { field in
                VStack(alignment: .leading, spacing: 2) {
                    Text(field.model["label"]?.string ?? "").font(.caption).foregroundStyle(.secondary)
                    InlineField(field: field.model, node: node.id, session: session)
                }
                .accessibilityIdentifier("record-field-\(field.id)")
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("field-values")
            ForEach(Array((model["relatedLists"]?.array ?? []).enumerated()), id: \.offset) { index, list in
                RelatedListView(model: list, session: session, page: { number in
                    session.dispatch(node.id, "relatedPage", ["list": .number(Double(list["list"]?.number ?? Double(index))), "number": .number(Double(number))])
                }, retry: {
                    session.dispatch(node.id, "retryRelated", ["list": .number(Double(list["list"]?.number ?? Double(index)))])
                })
            }
        }
        ForEach(model["relatedGroups"]?.array?.compactMap(\.string) ?? [], id: \.self) { NodeView(id: $0) }
    }
}

/// The approval strip under a record's header (kn-dev spec p8/36 R31, R32): what waits, who asked,
/// when and why. This host has no approval actions, so it draws no buttons.
struct ApprovalStrip: View {
    let approval: JSONValue

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Label(approval["label"]?.string ?? "", systemImage: approval["locked"]?.bool == true ? "lock" : "hourglass")
                    .font(.subheadline.weight(.medium))
                if let step = approval["step"]?.string {
                    ToneBadge(badge: .init(text: step, tone: .warning, color: nil, icon: nil))
                }
            }
            if let locked = approval["lockedLabel"]?.string { Text(locked).font(.footnote).foregroundStyle(.secondary) }
            if let asked = approval["asked"]?.string {
                Text(asked).font(.subheadline).foregroundStyle(.secondary).accessibilityIdentifier("record-approval-asked")
            }
            if let comment = approval["comment"]?.string {
                Text(comment).font(.subheadline).accessibilityIdentifier("record-approval-comment")
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(RoundedRectangle(cornerRadius: 6).stroke(ThemeColor(.border)))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("record-approval")
    }
}

// MARK: kn.related-list

struct RelatedListView: View {
    let model: JSONValue
    let session: RenderSession
    let page: (Int) -> Void
    let retry: () -> Void
    /// A `kn.related-list` node's id: its line grid's events go to it (kn-dev spec p8/15 R25).
    /// A definition's default lists have none and stay plain lists.
    var node: String? = nil

    var body: some View {
        switch model["status"]?.string {
        case "hidden":
            EmptyView()
        case "error":
            VStack(alignment: .leading, spacing: 6) {
                if let title = model["title"]?.string { Text(title).font(.headline).accessibilityAddTraits(.isHeader) }
                ModelErrorNotice(error: model["error"], session: session, retry: retry)
            }
        case "ready" where node != nil && LineGridIntents.isGrid(model):
            LineGridView(model: model, session: session, node: node ?? "")
                .padding(12)
                .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
                .accessibilityElement(children: .contain)
                // A form's draft grid has no `list` number: its node id names it.
                .accessibilityIdentifier(model["list"]?.number.map { "related-list-\(Int($0))" } ?? node ?? "")
        case "ready":
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(model["title"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                    Spacer()
                    if let more = model["more"], let link = more["link"] {
                        Button(more["label"]?.string ?? "") { session.follow(link) }.buttonStyle(.borderless)
                    }
                }
                let columns = (model["columns"]?.array ?? []).compactMap { $0["label"]?.string }
                let rows = model["rows"]?.array ?? []
                if rows.isEmpty {
                    Text(model["emptyText"]?.string ?? "").foregroundStyle(.secondary)
                } else {
                    ForEach(rows.indices, id: \.self) { index in
                        RowCells(row: rows[index], columns: columns, session: session)
                    }
                }
                if let pagination = model["pagination"], pagination.object != nil {
                    Pager(pagination: pagination, session: session, go: page)
                }
            }
            .padding(12)
            .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("related-list-\(model["list"]?.number.map { String(Int($0)) } ?? "")")
        default:
            ModelLoading(text: model["title"]?.string, session: session)
        }
    }
}

/// One row of cells under its column labels; the row opens its link.
struct RowCells: View {
    let row: JSONValue
    let columns: [String]
    let session: RenderSession

    var body: some View {
        let cells = row["cells"]?.array ?? []
        let content = VStack(alignment: .leading, spacing: 2) {
            ForEach(cells.indices, id: \.self) { index in
                HStack(alignment: .firstTextBaseline) {
                    if index < columns.count {
                        Text(columns[index]).font(.caption).foregroundStyle(.secondary).frame(minWidth: 80, alignment: .leading)
                    }
                    DisplayValue(value: cells[index], session: session, linked: false)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 6)
        Group {
            if let link = row["link"], link.object != nil {
                Button { session.follow(link) } label: { content.contentShape(Rectangle()) }.buttonStyle(.plain)
            } else {
                content
            }
        }
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("row-\(row["key"]?.string ?? "")")
    }
}

/// Page n of m, with previous and next (`pagination`).
struct Pager: View {
    let pagination: JSONValue
    let session: RenderSession
    let go: (Int) -> Void

    var body: some View {
        let page = Int(pagination["page"]?.number ?? 1)
        let pages = pagination["pages"]?.number.map(Int.init)
        HStack {
            Button { go(page - 1) } label: { Image(systemName: "chevron.left") }
                .disabled(page <= 1)
                .accessibilityLabel(session.copy.text("blocks.pagination.previous"))
                .accessibilityIdentifier("pagination-previous")
            Text(verbatim: pages.map { "\(page) / \($0)" } ?? "\(page)").monospacedDigit()
            Button { go(page + 1) } label: { Image(systemName: "chevron.right") }
                .disabled(pages.map { page >= $0 } ?? false)
                .accessibilityLabel(session.copy.text("blocks.pagination.next"))
                .accessibilityIdentifier("pagination-next")
        }
        .buttonStyle(.borderless)
    }
}

/// A record tab's text: its label, then its count when it has one (kn-dev spec ops/ui-ledger R13, R23), zero included.
enum RecordTabs {
    static func label(of group: JSONValue?, name: String) -> String {
        let label = group?["label"]?.string ?? name
        guard let count = group?["count"]?.number, count >= 0, count == count.rounded() else { return label }
        return "\(label) \(Int(count))"
    }
}

// MARK: kn.record-header, kn.record-section, kn.record-field, kn.record-control

struct RecordHeaderNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model
        if model?["status"]?.string == "ready" {
            HStack(alignment: .top, spacing: 12) {
                if let avatar = model?["avatar"]?.string, !avatar.isEmpty {
                    Text(verbatim: String(avatar.prefix(2)).uppercased())
                        .font(.headline)
                        .frame(width: 40, height: 40)
                        .background(.tint.opacity(0.2), in: Circle())
                        .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: 6) {
                    // Kn-dev spec ops/ui-ledger R22: the status badge beside the title, outside the heading.
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        // The record's title, as the detail's own title when it has no header slot.
                        Text(model?["title"]?.string ?? "").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                            .accessibilityIdentifier("record-title")
                        if let badge = model?["badge"], badge.object != nil {
                            DisplayValue(value: badge["value"], session: session)
                                .font(.footnote)
                                .accessibilityIdentifier("record-header-status")
                        }
                    }
                    RecordHeaderHighlights(entries: model?["highlights"]?.array ?? [], session: session)
                    ForEach(Array((model?["meta"]?.array ?? []).enumerated()), id: \.offset) { _, meta in
                        HStack(spacing: 4) {
                            Text(meta["label"]?.string ?? "").foregroundStyle(.secondary)
                            DisplayValue(value: meta["value"], session: session)
                        }
                        .font(.footnote)
                        .accessibilityElement(children: .combine)
                    }
                    RecordHeaderActions(nodeId: node.id, actions: model?["actions"]?.array ?? [], session: session)
                }
            }
        } else if model?["status"]?.string == "loading" {
            ModelLoading(text: nil, session: session)
        }
    }
}

/// The header's key fields (R22): label above value, as many columns as fit, an empty one already dropped by the core.
struct RecordHeaderHighlights: View {
    let entries: [JSONValue]
    let session: RenderSession

    var body: some View {
        if !entries.isEmpty {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 120), alignment: .topLeading)], alignment: .leading, spacing: 8) {
                ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(entry["label"]?.string ?? "").font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        DisplayValue(value: entry["value"], session: session).font(.subheadline)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            .accessibilityIdentifier("record-header-highlights")
        }
    }
}

/// The header's record actions (R22; kn-dev spec p8/23 R21): the first is prominent. A code-registered action sends
/// `action {key}`, which the core runs as the detail's record action (the host's `recordAction`); a data-defined one
/// (an item with `busy`) is drawn from the core's item (label, icon, tone, busy, disabled reason, link) with no
/// per-action code.
struct RecordHeaderActions: View {
    let nodeId: String
    let actions: [JSONValue]
    let session: RenderSession

    var body: some View {
        if !actions.isEmpty {
            HStack(spacing: 8) {
                ForEach(Array(actions.enumerated()), id: \.offset) { index, action in
                    RecordActionItems.button(action, prominent: index == 0, nodeId: nodeId, session: session)
                }
            }
        }
    }
}

/// The core's data-defined record action items (kn-dev spec p8/23 R16, R18, R19, R21), one drawing for the header and
/// the More menu on iPhone, iPad and Mac: `{key, label, tone, busy, icon?, disabled?: {reason}, link?}`. A press with a
/// `link` follows it; any other sends `action {key}`, which the core runs. A busy or disabled item does neither.
@MainActor
enum RecordActionItems {
    /// Only a data-defined item carries `busy`; a code-registered one has a key and a label.
    static func isData(_ item: JSONValue) -> Bool { item["busy"]?.bool != nil }

    static func press(_ item: JSONValue, nodeId: String, session: RenderSession) {
        if let link = item["link"], link.object != nil {
            session.follow(link)
        } else {
            session.dispatch(nodeId, "action", ["key": .string(item["key"]?.string ?? "")])
        }
    }

    static func blocked(_ item: JSONValue) -> Bool {
        item["busy"]?.bool == true || item["disabled"]?.object != nil
    }

    @ViewBuilder
    static func button(_ item: JSONValue, prominent: Bool, nodeId: String, session: RenderSession) -> some View {
        let key = item["key"]?.string ?? ""
        let label = item["label"]?.string ?? key
        let danger = item["tone"]?.string == "danger"
        let isProminent = prominent || item["tone"]?.string == "primary"
        let base = Button(role: danger ? .destructive : nil) {
            if isData(item) { press(item, nodeId: nodeId, session: session) }
            else { session.dispatch(nodeId, "action", ["key": .string(key)]) }
        } label: {
            if let icon = item["icon"]?.string {
                Label { Text(label) } icon: { IconView(name: icon) }
            } else {
                Text(label)
            }
        }
        .disabled(isData(item) && blocked(item))
        .accessibilityIdentifier("record-header-action")
        .accessibilityHint(item["disabled"]?["reason"]?.string ?? "")
        if isProminent {
            base.buttonStyle(.borderedProminent)
        } else {
            base.buttonStyle(.bordered)
        }
    }

    @ViewBuilder
    static func menuButton(_ item: JSONValue, nodeId: String, session: RenderSession) -> some View {
        let key = item["key"]?.string ?? ""
        let reason = item["disabled"]?["reason"]?.string
        Button(role: item["tone"]?.string == "danger" ? .destructive : nil) {
            press(item, nodeId: nodeId, session: session)
        } label: {
            Text(reason.map { "\(item["label"]?.string ?? key) (\($0))" } ?? item["label"]?.string ?? key)
        }
        .disabled(blocked(item))
        .accessibilityIdentifier("record-action-\(key)")
    }

    /// The detail's own header buttons, for a page whose header slot holds no `kn.record-header` (R16).
    @ViewBuilder
    static func primary(_ items: [JSONValue], nodeId: String, session: RenderSession) -> some View {
        if !items.isEmpty {
            HStack(spacing: 8) {
                ForEach(Array(items.enumerated()), id: \.offset) { index, item in
                    button(item, prominent: index == 0, nodeId: nodeId, session: session)
                }
            }
        }
    }
}

struct RecordSectionNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model
        if model?["shows"]?.bool == true {
            let collapsed = model?["collapsed"]?.bool == true
            VStack(alignment: .leading, spacing: 8) {
                if let title = model?["title"]?.string {
                    if let toggle = model?["toggleLabel"]?.string {
                        Button { session.dispatch(node.id, "toggle") } label: {
                            HStack {
                                Text(title).font(.headline)
                                Spacer()
                                Image(systemName: collapsed ? "chevron.right" : "chevron.down").accessibilityHidden(true)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityHint(toggle)
                        .accessibilityValue(collapsed ? "collapsed" : "expanded")
                        .accessibilityIdentifier("\(node.testId)-toggle")
                    } else {
                        Text(title).font(.headline).accessibilityAddTraits(.isHeader)
                    }
                }
                if !collapsed {
                    let tabs = model?["groupTabs"]?.array ?? []
                    if !tabs.isEmpty {
                        Picker("", selection: Binding(
                            get: { model?["groupTab"]?.string ?? "" },
                            set: { session.dispatch(node.id, "groupTab", ["name": .string($0)]) }
                        )) {
                            ForEach(tabs.compactMap { $0["name"]?.string }, id: \.self) { name in
                                Text(tabs.first { $0["name"]?.string == name }?["label"]?.string ?? name).tag(name)
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        if let shown = model?["groupTab"]?.string { NodeView(id: shown) }
                    } else {
                        let columns = Int(model?["columns"]?.number ?? 2)
                        SpanGrid(columns: columns, items: node.children().map(ChildId.init), span: { child in
                            Int(session.store.node(child.id)?.props["span"]?.number ?? 1)
                        }) { child in
                            NodeView(id: child.id)
                        }
                    }
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
        }
    }
}

struct ChildId: Identifiable {
    let id: String
}

struct RecordFieldNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        switch model["status"]?.string {
        case "ready":
            VStack(alignment: .leading, spacing: 2) {
                Text(model["label"]?.string ?? "").font(.caption).foregroundStyle(.secondary)
                InlineField(field: model, node: node.id, session: session)
                if let help = model["help"]?.string { Text(help).font(.footnote).foregroundStyle(.secondary) }
            }
        case "unknown":
            ErrorNotice(testId: "record-field-unknown", title: model["errorText"]?.string ?? "", copy: session.copy)
        case "loading":
            ModelLoading(text: nil, session: session)
        default:
            EmptyView()
        }
    }
}

struct RecordControlNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        let field = model["field"]?.string ?? ""
        switch model["status"]?.string {
        case "ready":
            FieldControl(control: model, copy: session.copy) { name, payload in session.dispatch(node.id, name, payload) }
                .accessibilityIdentifier("record-control-\(field)")
        case "readOnly":
            VStack(alignment: .leading, spacing: 2) {
                Text(model["label"]?.string ?? "").font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                DisplayValue(value: model["value"], session: session)
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("record-control-\(field)")
        case "unknown":
            ErrorNotice(testId: "record-control-unknown", title: model["errorText"]?.string ?? "", copy: session.copy)
        case "loading":
            ModelLoading(text: nil, session: session)
        default:
            EmptyView()
        }
    }
}

// MARK: kn.record-form

struct RecordFormNode: View {
    let node: NodeRecord
    let session: RenderSession
    @Environment(\.pinnedForm) private var pinned
    @State private var size = ContainerSizeClass.expanded

    var body: some View {
        let model = node.model ?? .null
        VStack(alignment: .leading, spacing: 16) {
            switch model["status"]?.string {
            case "ready":
                ready(model)
            case "error":
                ModelErrorNotice(error: model["error"], session: session) { session.dispatch(node.id, "retry") }
            default:
                ModelLoading(text: model["loadingText"]?.string ?? session.copy.text("blocks.form.loading"), session: session)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onContainerSizeClassChange { size = $0 }
        // Kn-dev spec p8/36 R45: the scroll view that holds the form pins its Save and Cancel.
        .preference(key: PinnedForms.self, value: model["status"]?.string == "ready" ? [node.id] : [])
    }

    @ViewBuilder
    private func ready(_ model: JSONValue) -> some View {
        Text(model["title"]?.string ?? "").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
        if let summary = model["summary"], summary.object != nil {
            VStack(alignment: .leading, spacing: 4) {
                Text(summary["title"]?.string ?? "").font(.headline)
                ForEach(Array((summary["items"]?.array ?? []).enumerated()), id: \.offset) { _, item in
                    Label(item["text"]?.string ?? "", systemImage: "exclamationmark.circle").foregroundStyle(.red)
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("form-summary")
        }
        if let failure = model["failure"], failure.object != nil {
            VStack(alignment: .leading, spacing: 2) {
                Label(failure["title"]?.string ?? "", systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                if let detail = failure["detail"]?.string { Text(detail) }
                if let id = failure["requestId"]?.string { Text(verbatim: id).font(.caption.monospaced()).foregroundStyle(.secondary) }
            }
            .accessibilityIdentifier("form-failure")
        }
        if let conflict = model["conflict"], conflict.object != nil {
            ConflictNotice(conflict: conflict, session: session, node: node.id)
        }
        // R42: beside the fields when the form's own width is expanded, else under them.
        if model["summaryCard"]?.object != nil || model["rail"]?.bool == true {
            if size == .expanded {
                HStack(alignment: .top, spacing: 16) {
                    fields(model)
                    side(model).frame(width: 320)
                }
            } else {
                fields(model)
                side(model)
            }
        } else {
            fields(model)
        }
        // R5: required lines the caller may not create.
        let blocked = model["blocked"]?.string
        if let blocked {
            Label(blocked, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                .accessibilityIdentifier("form-blocked")
        }
        if pinned != node.id { FormActions(node: node, session: session) }
    }

    private func fields(_ model: JSONValue) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if node.children("sections").isEmpty {
                ForEach(Array((model["fields"]?.array ?? []).enumerated()), id: \.offset) { _, control in
                    FieldControl(control: control, copy: session.copy) { name, payload in session.dispatch(node.id, name, payload) }
                }
            } else {
                Slot(node: node, name: "sections")
            }
            // Draft grids under the fields (kn-dev spec p8/32 R1a).
            Slot(node: node, name: "lines")
        }
        .disabled(model["saving"]?.bool == true)
    }

    private func side(_ model: JSONValue) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if let card = model["summaryCard"], card.object != nil { SummaryCard(card: card, session: session) }
            Slot(node: node, name: "rail")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(model["railLabel"]?.string ?? "")
        .accessibilityIdentifier("form-rail")
    }
}

/// The side column's summary (kn-dev spec p8/36 R43): the core's live values, then the grids' totals.
struct SummaryCard: View {
    let card: JSONValue
    let session: RenderSession

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            // The name carries the identifier: a container around one child would take that child's.
            Text(card["title"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("form-summary-card")
            ForEach(Array((card["fields"]?.array ?? []).enumerated()), id: \.offset) { _, field in
                line(field).accessibilityIdentifier("form-summary-\(field["field"]?.string ?? "")")
            }
            ForEach(Array((card["totals"]?.array ?? []).enumerated()), id: \.offset) { _, grid in
                Divider()
                HStack {
                    Text(grid["title"]?.string ?? "").font(.subheadline.weight(.medium))
                    Spacer()
                    if let count = grid["count"]?.string { Text(count).font(.subheadline).foregroundStyle(.secondary) }
                }
                ForEach(Array((grid["items"]?.array ?? []).enumerated()), id: \.offset) { _, item in line(item) }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
    }

    private func line(_ item: JSONValue) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(item["label"]?.string ?? "").foregroundStyle(.secondary)
            Spacer(minLength: 12)
            DisplayValue(value: item["value"], session: session).monospacedDigit().multilineTextAlignment(.trailing)
        }
        .font(.subheadline)
        .accessibilityElement(children: .combine)
    }
}

/// A form's Save and Cancel: under the form, or pinned to the bottom of the scroll view it is in.
struct FormActions: View {
    let node: NodeRecord
    let session: RenderSession
    @Environment(\.dialogNode) private var dialog

    var body: some View {
        let model = node.model ?? .null
        let blocked = model["blocked"]?.string
        HStack {
            if let save = model["saveLabel"]?.string {
                Button { session.dispatch(node.id, "submit") } label: {
                    HStack {
                        if model["saving"]?.bool == true { ProgressView().controlSize(.small).accessibilityHidden(true) }
                        Text(save)
                    }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut("s", modifiers: .command)
                .disabled(model["saving"]?.bool == true || blocked != nil)
                .accessibilityIdentifier("save-button")
            }
            if let cancel = model["cancel"], let link = cancel["link"], link.object != nil {
                Button(cancel["label"]?.string ?? session.copy.text("blocks.form.cancel")) { session.follow(link) }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("cancel-button")
            } else if let cancel = model["cancel"], cancel["close"]?.bool == true, let dialog {
                // In a drawer the form's Cancel closes the sheet it lives in (kn-dev spec p8/28 R20).
                Button(cancel["label"]?.string ?? session.copy.text("blocks.form.cancel")) { session.dispatch(dialog, "$close") }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("cancel-button")
            }
        }
    }
}
#endif
