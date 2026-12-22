// The record's activity (`kn.timeline` with `activity`) and `kn.record-composer` on SwiftUI (kn-dev
// spec p8/25 R20–R25). The core reads and merges the sources, words every entry, holds the drafts
// and runs every write and upload; these views draw `render-models/kn.timeline.v1` and
// `kn.record-composer.v1` and send their events (R8).
// Not on the watch: it draws no record page (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// The controls of a note's or task's edit, or of the composer's form.
private struct EntryFields: View {
    let fields: [JSONValue]
    let node: String
    let session: RenderSession

    var body: some View {
        ForEach(Array(fields.enumerated()), id: \.offset) { _, control in
            FieldControl(control: control, copy: session.copy) { name, payload in session.dispatch(node, name, payload) }
        }
    }
}

/// The activity mode's model, drawn: failures, the entries newest first, Show more.
struct ActivityView: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        switch model["data"]?.string {
        case "pending":
            ProgressView().frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityLabel(session.copy.text("blocks.view.loading"))
                .accessibilityIdentifier("\(node.testId)-loading")
        case "ready":
            ready(model)
        default:
            // `data: none`: no record in context, or a system collection.
            EmptyView()
        }
    }

    @ViewBuilder
    private func ready(_ model: JSONValue) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(session.copy.text("blocks.activity.title")).font(.headline).accessibilityAddTraits(.isHeader)
            if let failed = model["listFailed"], failed.object != nil {
                ErrorNotice(testId: "activity-failure", title: failed["text"]?.string ?? "",
                            retry: { session.dispatch(node.id, "retry") }, copy: session.copy)
            }
            ForEach(Array((model["failures"]?.array ?? []).enumerated()), id: \.offset) { _, failure in
                ErrorNotice(testId: "activity-failure-\(failure["source"]?.string ?? "")", title: failure["text"]?.string ?? "",
                            retry: { session.dispatch(node.id, "retry", ["source": failure["source"] ?? .null]) }, copy: session.copy)
            }
            if model["empty"]?.bool == true {
                Text(model["emptyText"]?.string ?? "").font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                    .accessibilityIdentifier("\(node.testId)-empty")
            }
            ForEach(model["entries"]?.array ?? [], id: \.entryKey) { entry in
                ActivityRow(entry: entry, node: node.id, session: session)
            }
            if model["more"]?.bool == true {
                Button(model["moreLabel"]?.string ?? "") { session.dispatch(node.id, "more") }
                    .buttonStyle(.bordered).controlSize(.small)
                    .accessibilityIdentifier("\(node.testId)-more")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(model["label"]?.string ?? "")
    }
}

private extension JSONValue {
    var entryKey: String { self["key"]?.string ?? "" }
}

/// One entry: a version, a stamp, another source's row, a note or a task.
private struct ActivityRow: View {
    let entry: JSONValue
    let node: String
    let session: RenderSession

    private var key: String { entry["key"]?.string ?? "" }
    private var note: JSONValue? { entry["note"].flatMap { $0.object == nil ? nil : $0 } }
    private var task: JSONValue? { note?["task"].flatMap { $0.object == nil ? nil : $0 } }
    private var editing: JSONValue? { note?["editing"].flatMap { $0.object == nil ? nil : $0 } }

    private func send(_ name: String) {
        session.dispatch(node, name, ["key": .string(key)])
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let editing {
                edit(editing)
            } else {
                if let title = entry["title"]?.string {
                    Text(title).font(.subheadline.weight(.medium)).strikethrough(task?["done"]?.bool == true)
                }
                if let body = note?["body"], body.object != nil {
                    RichTextView(document: body, testId: "activity-body-\(key)")
                }
            }
            if let detail = entry["detail"]?.string {
                Text(detail).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
            }
            if let task {
                HStack(spacing: 8) {
                    if let assignee = task["assignee"]?.string { Text(assignee) }
                    if let due = task["dueText"]?.string {
                        Text(due).foregroundStyle(task["overdue"]?.bool == true ? AnyShapeStyle(.red) : AnyShapeStyle(ThemeColor(.mutedFg)))
                    }
                }
                .font(.caption).foregroundStyle(ThemeColor(.mutedFg))
            }
            controls
            Text([entry["actor"]?.string, entry["timeText"]?.string, note?["editedText"]?.string].compactMap { $0 }.joined(separator: " · "))
                .font(.caption).foregroundStyle(ThemeColor(.mutedFg))
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("activity-entry-\(key)")
        .modifier(RemoveConfirmation(confirm: note?["confirm"],
                                     cancel: { session.dispatch(node, "cancelRemove") }, confirmed: { send("confirmRemove") }))
    }

    @ViewBuilder
    private var controls: some View {
        let actions = note?["actions"]
        let busy = note?["busy"]?.bool == true
        HStack {
            // `JSONValue` takes a `nil` literal as `.null`, so an absent value is asked by its object.
            if editing?.object == nil {
                if let label = actions?["toggleDone"]?.string {
                    Button(label) { send("toggleDone") }.accessibilityIdentifier("activity-toggle-done-\(key)")
                }
                if let label = actions?["edit"]?.string {
                    Button(label) { send("edit") }.accessibilityIdentifier("activity-edit-\(key)")
                }
                if let label = actions?["remove"]?.string {
                    Button(label, role: .destructive) { send("remove") }.accessibilityIdentifier("activity-remove-\(key)")
                }
            }
            if let label = entry["download"]?["label"]?.string {
                Button(label) { send("download") }.accessibilityIdentifier("activity-download-\(key)")
            }
        }
        .buttonStyle(.bordered).controlSize(.small)
        .disabled(busy)
    }

    @ViewBuilder
    private func edit(_ editing: JSONValue) -> some View {
        EntryFields(fields: editing["fields"]?.array ?? [], node: node, session: session)
        if let failure = editing["failure"]?.string {
            Text(failure).font(.callout).foregroundStyle(.red)
        }
        HStack {
            Button(editing["saveLabel"]?.string ?? "") { session.dispatch(node, "save") }
                .buttonStyle(.borderedProminent)
                .disabled(editing["canSave"]?.bool != true)
                .accessibilityIdentifier("activity-save-\(key)")
            Button(editing["cancelLabel"]?.string ?? "") { session.dispatch(node, "cancel") }.buttonStyle(.bordered)
        }
        .controlSize(.small)
    }
}

/// Asked after `remove`. Only the buttons answer: a dismissal that follows Delete must not cancel it first.
private struct RemoveConfirmation: ViewModifier {
    let confirm: JSONValue?
    let cancel: () -> Void
    let confirmed: () -> Void

    func body(content: Content) -> some View {
        content.alert(confirm?["title"]?.string ?? "", isPresented: Binding(get: { confirm?.object != nil }, set: { _ in })) {
            Button(confirm?["confirm"]?.string ?? "", role: .destructive, action: confirmed)
            Button(confirm?["cancel"]?.string ?? "", role: .cancel, action: cancel)
        }
    }
}

/// `kn.record-composer`: one line until opened, then the type, its fields and the buttons; attach.
struct RecordComposerNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        if model["shown"]?.bool == true {
            VStack(alignment: .leading, spacing: 8) {
                if model["type"]?.string != nil {
                    if model["expanded"]?.bool == true {
                        form(model)
                    } else {
                        Button {
                            session.dispatch(node.id, "expand")
                        } label: {
                            Text(model["placeholder"]?.string ?? "").frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("composer-placeholder")
                    }
                }
                if let attach = model["attach"], attach.object != nil {
                    attachment(attach)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(model["label"]?.string ?? "")
            .accessibilityIdentifier("record-composer")
        }
    }

    @ViewBuilder
    private func form(_ model: JSONValue) -> some View {
        let types = model["types"]?.array ?? []
        if types.count > 1 {
            Picker(model["label"]?.string ?? "", selection: Binding(
                get: { model["type"]?.string ?? "" },
                set: { session.dispatch(node.id, "setType", ["type": .string($0)]) }
            )) {
                ForEach(types.compactMap { $0["value"]?.string }, id: \.self) { value in
                    Text(types.first { $0["value"]?.string == value }?["label"]?.string ?? value).tag(value)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .accessibilityIdentifier("composer-type")
        }
        EntryFields(fields: model["fields"]?.array ?? [], node: node.id, session: session)
            // A field of one type keeps none of the other's editor state.
            .id(model["type"]?.string ?? "")
        if let failure = model["failure"]?.string {
            Text(failure).font(.callout).foregroundStyle(.red).accessibilityIdentifier("composer-failure")
        }
        HStack {
            Button {
                session.dispatch(node.id, "submit")
            } label: {
                HStack {
                    if model["busy"]?.bool == true { ProgressView().controlSize(.small).accessibilityHidden(true) }
                    Text(model["submitLabel"]?.string ?? "")
                }
            }
            .buttonStyle(.borderedProminent)
            .disabled(model["canSubmit"]?.bool != true)
            .accessibilityIdentifier("composer-submit")
            Button(model["cancelLabel"]?.string ?? "") { session.dispatch(node.id, "cancel") }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("composer-cancel")
        }
    }

    @ViewBuilder
    private func attachment(_ attach: JSONValue) -> some View {
        let busy = attach["busy"]?.bool == true
        Button {
            session.dispatch(node.id, "attach")
        } label: {
            HStack {
                if busy { ProgressView().controlSize(.small).accessibilityHidden(true) }
                Text(busy ? session.copy.text("blocks.upload.uploading") : attach["label"]?.string ?? "")
            }
        }
        .buttonStyle(.bordered)
        .disabled(busy)
        .accessibilityIdentifier("composer-attach")
        if let failure = attach["failure"], failure.object != nil {
            Text(failure["text"]?.string ?? session.copy.text(failure["key"]?.string ?? "blocks.upload.failed"))
                .font(.callout).foregroundStyle(.red)
                .accessibilityIdentifier("composer-attach-error")
        }
        if let done = attach["done"], done.object != nil {
            Text(done["text"]?.string ?? session.copy.format("blocks.upload.done", ["name": done["name"]?.string ?? ""]))
                .font(.callout).foregroundStyle(.secondary)
                .accessibilityIdentifier("composer-attach-done")
        }
    }
}
#endif
