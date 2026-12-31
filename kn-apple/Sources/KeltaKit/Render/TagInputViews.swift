// `kn.tag-input` on Apple (kn-dev spec p2/45 R9-R11), which a report uses for a parameter that takes
// several values (p11/02 R35): the chosen values as chips, each with its remove button, and one
// button that opens a searchable checklist, at every size. The core decides what is offered, what
// may still be added and what is announced; this sends `search`, `toggle`, `add` and `remove`.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

struct TagInputNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var choosing = false

    var body: some View {
        let model = node.model ?? .null
        let label = model["label"]?.string ?? node.props["label"]?.string ?? ""
        let disabled = model["disabled"]?.bool == true
        if model["status"]?.string == "ready" {
            LabeledField(
                label: label, required: model["required"]?.bool == true, help: model["help"]?.string,
                error: model["error"]?.string, testId: "\(node.testId)-field"
            ) {
                VStack(alignment: .leading, spacing: 6) {
                    TagChips(chips: model["chips"]?.array ?? [], disabled: disabled) { send("remove", "value", $0) }
                    Button {
                        if model["source"]?.string == "collection" { send("search", "text", model["query"] ?? "") }
                        choosing = true
                    } label: {
                        Label(model["placeholder"]?.string ?? "", systemImage: "plus")
                    }
                    .buttonStyle(.bordered)
                    .disabled(disabled)
                    .accessibilityLabel("\(label), \(model["placeholder"]?.string ?? "")")
                    .accessibilityIdentifier("\(node.testId)-field-control")
                }
            }
            .onChange(of: model["announce"]?.string) { _, text in
                if let text { AccessibilityNotification.Announcement(text).post() }
            }
            .sheet(isPresented: $choosing) {
                NavigationStack {
                    TagChecklist(model: model, copy: session.copy, send: send)
                        .navigationTitle(model["sheetTitle"]?.string ?? label)
                        .toolbar {
                            ToolbarItem(placement: .confirmationAction) {
                                Button(model["doneLabel"]?.string ?? "") { choosing = false }
                                    .accessibilityIdentifier("kn-tag-input-done")
                            }
                        }
                }
                .accessibilityIdentifier("kn-tag-input-sheet")
            }
        } else {
            ModelLoading(text: nil, session: session)
        }
    }

    private func send(_ name: String, _ member: String, _ value: JSONValue) {
        session.dispatch(node.id, name, [member: value])
    }
}

/// The chosen values, one line each, so a long name wraps and is never cut.
struct TagChips: View {
    let chips: [JSONValue]
    let disabled: Bool
    let remove: (JSONValue) -> Void

    var body: some View {
        ForEach(chips.indices, id: \.self) { index in
            let chip = chips[index]
            HStack(spacing: 6) {
                Text(chip["label"]?.string ?? "")
                    .font(chip["known"]?.bool == false ? .subheadline.monospaced() : .subheadline)
                if !disabled {
                    Button { remove(chip["value"] ?? .null) } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.borderless)
                        .accessibilityLabel(chip["removeLabel"]?.string ?? "")
                        .accessibilityIdentifier("kn-tag-input-remove")
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 14))
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("kn-tag-input-chip")
        }
    }
}

/// What the core offers now, each with whether it is chosen; free text is added as typed.
struct TagChecklist: View {
    let model: JSONValue
    let copy: RendererCopy
    let send: (_ name: String, _ member: String, _ value: JSONValue) -> Void

    private var query: String { model["query"]?.string ?? "" }
    private var free: Bool { model["source"]?.string == "free" }

    var body: some View {
        let options = model["options"]?.array ?? []
        Form {
            Section {
                HStack {
                    TextField(model["placeholder"]?.string ?? "", text: Binding(get: { query }, set: { send("search", "text", .string($0)) }))
                        .onSubmit(add)
                        .accessibilityLabel(model["label"]?.string ?? "")
                        .accessibilityIdentifier("kn-tag-input-search")
                    if free {
                        Button(copy.text("blocks.picklist.add"), action: add)
                            .disabled(query.trimmingCharacters(in: .whitespaces).isEmpty || model["full"]?.bool == true)
                            .accessibilityIdentifier("kn-tag-input-add")
                    }
                }
            } footer: {
                if let text = model["maxText"]?.string { Text(text) }
            }
            Section {
                if free { TagChips(chips: model["chips"]?.array ?? [], disabled: false) { send("remove", "value", $0) } }
                switch model["search"]?.string {
                case "loading":
                    ProgressView().accessibilityLabel(copy.text("ui.combobox.loading"))
                case "error":
                    Text(copy.text("blocks.view.nodeError")).foregroundStyle(.secondary)
                default:
                    if options.isEmpty, !free { Text(copy.text("ui.combobox.noResults")).foregroundStyle(.secondary) }
                }
                ForEach(options, id: \.["value"]) { option in
                    let value = option["value"] ?? .null
                    Toggle(option["label"]?.string ?? "", isOn: Binding(
                        get: { option["selected"]?.bool == true },
                        set: { _ in send("toggle", "value", value) }
                    ))
                    .disabled(option["disabled"]?.bool == true)
                    .accessibilityIdentifier("kn-tag-input-option")
                }
            }
        }
        .formStyle(.grouped)
    }

    private func add() {
        if free, !query.trimmingCharacters(in: .whitespaces).isEmpty { send("add", "value", .string(query)) }
    }
}
#endif
