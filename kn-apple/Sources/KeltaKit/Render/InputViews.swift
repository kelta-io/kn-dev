// The input keys of the apple renderer (kn-dev spec p8/02 R10, R14; p2/46 R25, R46): each control
// shows the value the core's model holds and sends `change` with what the user typed or chose. A
// control keeps no value of its own, so the core's answer (a patch) is what it shows next. The
// field control is shared by `kn.record-form`, `kn.record-control` and `kn.record-field`'s inline
// edit: one switch on the core's `renderer`, as `@kn/blocks`' `CoreFieldControl`.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// Sends one event of the node that owns a control.
typealias NodeSend = @MainActor (_ name: String, _ payload: JSONValue?) -> Void

// MARK: Standalone inputs (a view state entry)

/// `kn.text-input`: one line, or a text area when `multiline`.
struct TextInputNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let label = node.props["label"]?.string ?? ""
        let value = node.model?["value"]?.string ?? ""
        let limit = node.model?["maxLength"]?.number.map(Int.init)
        let text = Binding<String>(
            get: { value },
            set: { next in
                let capped = limit.map { String(next.prefix($0)) } ?? next
                session.dispatch(node.id, "change", ["value": .string(capped)])
            }
        )
        LabeledField(label: label, required: node.props["required"]?.bool == true, testId: "\(node.testId)-field") {
            if node.props["multiline"]?.bool == true {
                TextEditor(text: text)
                    .frame(minHeight: CGFloat(node.props["rows"]?.number ?? 4) * 20)
                    .accessibilityLabel(label)
                    .accessibilityIdentifier("\(node.testId)-control")
            } else {
                TextField(node.props["placeholder"]?.string ?? "", text: text)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityLabel(label)
                    .accessibilityIdentifier("\(node.testId)-control")
            }
        }
    }
}

/// `kn.choice-input`: one of the props' options, or none.
struct ChoiceInputNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let label = node.props["label"]?.string ?? ""
        let options = (node.props["options"]?.array ?? []).compactMap(ChoiceOption.init)
        let selection = Binding<String>(
            get: { node.model?["value"]?.string ?? "" },
            set: { session.dispatch(node.id, "change", ["value": $0.isEmpty ? .null : .string($0)]) }
        )
        LabeledField(label: label, required: node.props["required"]?.bool == true, testId: "\(node.testId)-field") {
            Picker(label, selection: selection) {
                Text(session.copy.text("blocks.choiceInput.none")).tag("")
                ForEach(options) { Text($0.label).tag($0.value) }
            }
            .labelsHidden()
            .accessibilityLabel(label)
            .accessibilityIdentifier("\(node.testId)-control")
        }
    }
}

/// `kn.record-input`: a record of a collection, found by typing (`search {text}`).
struct RecordInputNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model
        LabeledField(label: node.props["label"]?.string ?? "", required: node.props["required"]?.bool == true, testId: "\(node.testId)-field") {
            ReferencePicker(
                label: node.props["label"]?.string ?? "",
                value: model?["value"]?.string,
                selectedLabel: model?["selectedLabel"]?.string,
                placeholder: model?["placeholder"]?.string ?? session.copy.text("blocks.recordInput.search"),
                status: model?["status"]?.string ?? "idle",
                options: (model?["options"]?.array ?? []).compactMap(ChoiceOption.init),
                disabled: false,
                testId: "\(node.testId)-field-control",
                copy: session.copy,
                search: { session.dispatch(node.id, "search", ["text": .string($0)]) },
                choose: { session.dispatch(node.id, "change", ["value": $0.map(JSONValue.string) ?? .null]) }
            )
        }
    }
}

// MARK: The field control (a record field)

/// One `kn.record-form` control (`$defs/control`): `change {field, value}`, `search {field, text}`.
struct FieldControl: View {
    let control: JSONValue
    let copy: RendererCopy
    let send: NodeSend

    var field: String { control["field"]?.string ?? "" }
    var renderer: String { control["renderer"]?.string ?? "text" }
    var disabled: Bool { control["disabled"]?.bool == true }
    var testId: String { "field-\(field)" }

    var body: some View {
        LabeledField(
            label: control["label"]?.string ?? field,
            required: control["required"]?.bool == true && renderer != "checkbox",
            help: control["help"]?.string,
            error: control["error"]?.string,
            testId: "record-field-\(field)"
        ) {
            input.disabled(disabled)
        }
    }

    private func change(_ value: JSONValue) {
        send("change", ["field": .string(field), "value": value])
    }

    private var text: Binding<String> {
        Binding(get: { control["value"]?.string ?? "" }, set: { change(.string($0)) })
    }

    @ViewBuilder
    private var input: some View {
        let label = control["label"]?.string ?? field
        if control["definedLoading"]?.bool == true {
            ProgressView()
        } else if let definition = control["definedValues"] {
            DefinedRecordControl(definition: definition, field: field, copy: copy, send: send)
        } else if control["writeOnly"]?.bool == true {
            // A write-only text (p2/21 R12): masked, never filled from the keychain.
            SecureField(control["placeholder"]?.string ?? "", text: text)
                .textContentType(.newPassword)
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel(label)
                .accessibilityIdentifier(testId)
        } else {
            switch renderer {
            case "picklist":
                SinglePicklist(control: control, copy: copy, change: change).accessibilityIdentifier(testId)
            case "multi_picklist":
                MultiPicklist(control: control, copy: copy, change: change).accessibilityIdentifier(testId)
            case "money":
                MoneyControl(control: control, copy: copy, change: change, testId: testId)
            case "geolocation":
                PartsControl(control: control, copy: copy, change: change, testId: testId)
            case "checkbox":
                Toggle(label, isOn: Binding(get: { control["value"]?.bool == true }, set: { change(.bool($0)) }))
                    .accessibilityIdentifier(testId)
            case "textarea", "json":
                TextEditor(text: text)
                    .font(renderer == "json" ? .body.monospaced() : .body)
                    .autocorrectionDisabled(renderer == "json")
                    .frame(minHeight: renderer == "json" ? 120 : 80)
                    .accessibilityLabel(label)
                    .accessibilityIdentifier(testId)
            case "rich_text":
                RichTextEditor(document: control["value"]?.string ?? "", label: label, copy: copy, change: { change(.string($0)) })
                    .accessibilityIdentifier(testId)
            case "reference":
                let reference = control["reference"]
                ReferencePicker(
                    label: label,
                    value: control["value"]?.string,
                    selectedLabel: reference?["selectedLabel"]?.string,
                    placeholder: reference?["placeholder"]?.string ?? copy.text("blocks.recordInput.search"),
                    status: reference?["status"]?.string ?? "idle",
                    options: (reference?["options"]?.array ?? []).compactMap(ChoiceOption.init),
                    disabled: disabled,
                    testId: testId,
                    copy: copy,
                    search: { send("search", ["field": .string(field), "text": .string($0)]) },
                    choose: { change($0.map(JSONValue.string) ?? .null) }
                )
            case "date", "datetime":
                LocalDateControl(text: control["value"]?.string ?? "", time: renderer == "datetime", label: label, change: { change(.string($0)) })
                    .accessibilityIdentifier(testId)
            default:
                TextField("", text: text)
                    .textFieldStyle(.roundedBorder)
                    .modifier(KeyboardFor(renderer: control["decimal"]?.bool == true ? "number" : renderer))
                    .accessibilityLabel(label)
                    .accessibilityIdentifier(testId)
            }
        }
    }
}

/// An option of a picklist or a choice: the value written and the label shown.
/// The shared core supplies the same group and item model as the web record form.
private struct DefinedRecordControl: View {
    let definition: JSONValue
    let field: String
    let copy: RendererCopy
    let send: NodeSend

    var body: some View {
        if definition["status"]?.string == "ready" {
            VStack(alignment: .leading, spacing: 12) {
                ForEach(Array((definition["groups"]?.array ?? []).enumerated()), id: \.offset) { _, group in
                    if let label = group["label"]?.string { Text(label).font(.headline) }
                    ForEach(Array((group["items"]?.array ?? []).enumerated()), id: \.offset) { _, item in
                        itemControl(item)
                    }
                }
            }
            .disabled(definition["disabled"]?.bool == true)
        } else {
            Text(definition["text"]?.string ?? definition["errorText"]?.string ?? "")
                .font(.callout).foregroundStyle(.secondary)
        }
    }

    private func itemControl(_ item: JSONValue) -> some View {
        let kind = item["control"]?.string ?? "text"
        let key = item["key"]?.string ?? ""
        let renderers = ["select": "picklist", "multiselect": "multi_picklist", "toggle": "checkbox"]
        let value = item["value"] ?? .null
        let numeric = kind == "integer" || kind == "number"
        let display = numeric ? value.number.map { JSONValue.string(String($0)) } ?? .null : value
        return AnyView(FieldControl(control: .object([
            "field": .string("\(field)-\(key)"),
            "renderer": .string(renderers[kind] ?? kind),
            "label": item["label"] ?? .string(key),
            "value": display,
            "options": item["options"] ?? .array([]),
            "required": item["required"] ?? .bool(false),
            "help": item["help"] ?? .null,
            "error": item["error"] ?? .null,
        ]), copy: copy) { _, payload in
            let entered = payload?["value"] ?? .null
            let number = entered.string.flatMap(Double.init)
            let changed = numeric ? number.flatMap { $0.isFinite ? .number($0) : nil } ?? .null : entered
            send("definedChange", ["field": .string(field), "key": .string(key), "value": changed])
        })
    }
}

struct ChoiceOption: Identifiable, Equatable {
    var value: String
    var label: String
    var disabled: Bool
    var id: String { value }

    init?(_ item: JSONValue) {
        guard let value = item["value"]?.string else { return nil }
        self.value = value
        label = item["label"]?.string ?? value
        disabled = item["disabled"]?.bool == true
    }
}

/// A label above its control, with its help and error (R34: the error is read with the control).
struct LabeledField<Content: View>: View {
    let label: String
    var required = false
    var help: String?
    var error: String?
    let testId: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 2) {
                Text(label).font(.subheadline.weight(.medium))
                if required { Text(verbatim: "*").foregroundStyle(.red).accessibilityHidden(true) }
            }
            .accessibilityHidden(true)
            content
                .accessibilityHint(help ?? "")
            if let help, !help.isEmpty {
                Text(help).font(.footnote).foregroundStyle(.secondary).accessibilityHidden(true)
            }
            if let error, !error.isEmpty {
                Label(error, systemImage: "exclamationmark.circle")
                    .font(.footnote)
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("\(testId)-error")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(testId)
    }
}

/// The keyboard a renderer types with (iPhone and iPad; the Mac has its own).
struct KeyboardFor: ViewModifier {
    let renderer: String

    func body(content: Content) -> some View {
        #if os(iOS)
        switch renderer {
        case "integer": content.keyboardType(.numberPad)
        case "number", "percent": content.keyboardType(.decimalPad)
        case "phone": content.keyboardType(.phonePad).textContentType(.telephoneNumber)
        case "email": content.keyboardType(.emailAddress).textContentType(.emailAddress).textInputAutocapitalization(.never)
        case "url": content.keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never)
        default: content
        }
        #else
        content
        #endif
    }
}

/// A picklist of one value: a menu with an empty choice; a free picklist also takes typed text.
struct SinglePicklist: View {
    let control: JSONValue
    let copy: RendererCopy
    let change: (JSONValue) -> Void

    var body: some View {
        let options = (control["options"]?.array ?? []).compactMap(ChoiceOption.init)
        let label = control["label"]?.string ?? ""
        let value = control["value"]?.string ?? ""
        if control["free"]?.bool == true {
            HStack {
                TextField("", text: Binding(get: { value }, set: { change(.string($0)) }))
                    .textFieldStyle(.roundedBorder)
                    .accessibilityLabel(label)
                Menu {
                    ForEach(options.filter { !$0.disabled }) { option in
                        Button(option.label) { change(.string(option.value)) }
                    }
                } label: {
                    Image(systemName: "chevron.down.circle").accessibilityLabel(copy.text("blocks.picklist.empty"))
                }
            }
        } else {
            Picker(label, selection: Binding(get: { value }, set: { change($0.isEmpty ? .null : .string($0)) })) {
                Text(copy.text("blocks.picklist.empty")).tag("")
                ForEach(options) { option in
                    Text(option.label).tag(option.value).selectionDisabled(option.disabled)
                }
            }
            .labelsHidden()
            .accessibilityLabel(label)
        }
    }
}

/// A picklist of many values: one toggle per option, and a free value's Add.
struct MultiPicklist: View {
    let control: JSONValue
    let copy: RendererCopy
    let change: (JSONValue) -> Void
    @State private var draft = ""

    var body: some View {
        let options = (control["options"]?.array ?? []).compactMap(ChoiceOption.init)
        let selected = (control["value"]?.array ?? []).compactMap(\.string)
        VStack(alignment: .leading, spacing: 6) {
            ForEach(options) { option in
                Toggle(option.label, isOn: Binding(
                    get: { selected.contains(option.value) },
                    set: { on in
                        let next = on ? selected + [option.value] : selected.filter { $0 != option.value }
                        change(.array(next.map(JSONValue.string)))
                    }
                ))
                .disabled(option.disabled && !selected.contains(option.value))
            }
            if control["free"]?.bool == true {
                HStack {
                    TextField(copy.text("blocks.picklist.freeValue"), text: $draft)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit(add)
                    Button(copy.text("blocks.picklist.add"), action: add)
                        .disabled(draft.isEmpty || selected.contains(draft))
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(control["label"]?.string ?? "")
    }

    private func add() {
        let selected = (control["value"]?.array ?? []).compactMap(\.string)
        guard !draft.isEmpty, !selected.contains(draft) else { return }
        change(.array((selected + [draft]).map(JSONValue.string)))
        draft = ""
    }
}

/// A money value (kn-dev spec p10/03 R33): the amount, its digits the currency's, and the currency
/// (a variable field's picker, a fixed field's code), written as the one `{amount, currency}`. The
/// core's `money` says the currencies and the digits.
struct MoneyControl: View {
    let control: JSONValue
    let copy: RendererCopy
    let change: (JSONValue) -> Void
    let testId: String
    /// What the amount shows while it is typed: a refused digit is taken out again.
    @State private var typed = ""

    private var money: JSONValue? { control["money"] }
    private var amount: String { control["value"]?["amount"]?.string ?? "" }
    private var code: String { money?["code"]?.string ?? control["value"]?["currency"]?.string ?? "" }

    var body: some View {
        let label = control["label"]?.string ?? ""
        let amountName = copy.text("blocks.currency.amount")
        let codeName = copy.text("blocks.currency.code")
        HStack(alignment: .bottom, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(amountName).font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("", text: $typed)
                    .textFieldStyle(.roundedBorder)
                    .modifier(KeyboardFor(renderer: "number"))
                    .accessibilityLabel("\(label), \(amountName)")
                    .accessibilityIdentifier(testId)
            }
            .frame(maxWidth: .infinity)
            VStack(alignment: .leading, spacing: 2) {
                Text(codeName).font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                if money?["fixed"]?.bool == true {
                    Text(code)
                        .accessibilityLabel("\(label), \(codeName)")
                        .accessibilityValue(code)
                        .accessibilityIdentifier("\(testId)-currency")
                } else {
                    Picker(codeName, selection: Binding(get: { code }, set: { change(Self.value(typed, $0)) })) {
                        Text(verbatim: "").tag("")
                        ForEach(Self.codes(money, picked: code), id: \.self) { Text(verbatim: $0).tag($0) }
                    }
                    .labelsHidden()
                    .accessibilityLabel("\(label), \(codeName)")
                    .accessibilityIdentifier("\(testId)-currency")
                }
            }
        }
        .onAppear { typed = amount }
        .onChange(of: amount) { _, next in if typed != next { typed = next } }
        .onChange(of: typed) { _, next in
            guard next != amount else { return }
            if Self.fits(next, digits: money?["amount"]?["digits"]?.number.map(Int.init)) {
                change(Self.value(next, code))
            } else {
                typed = amount
            }
        }
    }

    /// The value sent: the amount as typed and its currency, always together.
    static func value(_ amount: String, _ code: String) -> JSONValue {
        ["amount": .string(amount), "currency": .string(code)]
    }

    /// The codes the picker offers; a stored one that is no longer offered stays shown.
    static func codes(_ money: JSONValue?, picked: String) -> [String] {
        let offered = (money?["currencies"]?.array ?? []).compactMap { $0["code"]?.string }
        return picked.isEmpty || offered.contains(picked) ? offered : offered + [picked]
    }

    /// Whether `text` keeps to the currency's digits, as `@kn/blocks`' `MoneyInputs`; any text does
    /// while no currency is known.
    static func fits(_ text: String, digits: Int?) -> Bool {
        guard let digits, let point = text.firstIndex(of: ".") else { return true }
        return digits > 0 && text.distance(from: text.index(after: point), to: text.endIndex) <= digits
    }
}

/// A geolocation (latitude, longitude): the core's value holds every part as text.
struct PartsControl: View {
    let control: JSONValue
    let copy: RendererCopy
    let change: (JSONValue) -> Void
    let testId: String

    var body: some View {
        let parts = control["value"]?.object ?? ["latitude": "", "longitude": ""]
        HStack(alignment: .bottom, spacing: 8) {
            ForEach(["latitude", "longitude"], id: \.self) { key in
                let name = copy.text("blocks.geolocation.\(key)")
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                    TextField("", text: Binding(
                        get: { parts[key]?.string ?? "" },
                        set: { typed in
                            var next = parts
                            next[key] = .string(typed)
                            change(.object(next))
                        }
                    ))
                    .textFieldStyle(.roundedBorder)
                    .modifier(KeyboardFor(renderer: "number"))
                    .accessibilityLabel("\(control["label"]?.string ?? ""), \(name)")
                    .accessibilityIdentifier("\(testId)-\(key)")
                }
                .frame(maxWidth: .infinity)
            }
        }
    }
}

/// A reference: typing sends `search`; the core's options are listed; choosing sends `change`.
struct ReferencePicker: View {
    let label: String
    let value: String?
    let selectedLabel: String?
    let placeholder: String
    let status: String
    let options: [ChoiceOption]
    let disabled: Bool
    let testId: String
    let copy: RendererCopy
    let search: (String) -> Void
    let choose: (String?) -> Void
    @State private var picking = false
    @State private var query = ""

    var body: some View {
        HStack {
            Button {
                picking = true
            } label: {
                HStack {
                    Text(value == nil ? placeholder : (selectedLabel ?? value ?? ""))
                        .foregroundStyle(value == nil ? .secondary : .primary)
                    Spacer()
                    Image(systemName: "magnifyingglass").accessibilityHidden(true)
                }
            }
            .buttonStyle(.bordered)
            .disabled(disabled)
            .accessibilityLabel(label)
            .accessibilityValue(selectedLabel ?? value ?? "")
            .accessibilityIdentifier(testId)
            if value != nil, !disabled {
                Button { choose(nil) } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(copy.text("blocks.view.cancel"))
            }
        }
        .sheet(isPresented: $picking) {
            NavigationStack {
                List {
                    switch status {
                    case "loading":
                        ProgressView().accessibilityLabel(copy.text("ui.combobox.loading"))
                    case "error":
                        Text(copy.text("blocks.view.nodeError")).foregroundStyle(.secondary)
                    default:
                        if options.isEmpty, status == "ready" {
                            Text(copy.text("ui.combobox.noResults")).foregroundStyle(.secondary)
                        }
                        ForEach(options) { option in
                            Button(option.label) {
                                choose(option.value)
                                picking = false
                            }
                            .accessibilityAddTraits(option.value == value ? .isSelected : [])
                            .accessibilityIdentifier("\(testId)-option-\(option.value)")
                        }
                    }
                }
                .searchable(text: $query, prompt: placeholder)
                .onChange(of: query) { _, text in search(text) }
                .onAppear { search(query) }
                .navigationTitle(label)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(copy.text("blocks.view.cancel")) { picking = false }
                    }
                }
            }
        }
    }
}

/// A date (`YYYY-MM-DD`) or a local date and time (`YYYY-MM-DDTHH:mm`): the control's text is a
/// wall time with no zone, as a browser's date input holds it, so the picker reads and writes it in
/// UTC and nothing is converted. An empty value shows a Set button; a set one can be cleared.
struct LocalDateControl: View {
    let text: String
    let time: Bool
    let label: String
    let change: (String) -> Void

    static var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar
    }

    static func parse(_ text: String) -> Date? {
        let parts = text.split(whereSeparator: { "-T:".contains($0) }).compactMap { Int($0) }
        guard parts.count >= 3 else { return nil }
        let components = DateComponents(
            year: parts[0], month: parts[1], day: parts[2],
            hour: parts.count > 3 ? parts[3] : 0, minute: parts.count > 4 ? parts[4] : 0
        )
        return calendar.date(from: components)
    }

    static func write(_ date: Date, time: Bool) -> String {
        let c = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: date)
        let day = String(format: "%04d-%02d-%02d", c.year ?? 0, c.month ?? 1, c.day ?? 1)
        return time ? day + String(format: "T%02d:%02d", c.hour ?? 0, c.minute ?? 0) : day
    }

    var body: some View {
        if let date = Self.parse(text) {
            HStack {
                DatePicker(label, selection: Binding(get: { date }, set: { change(Self.write($0, time: time)) }),
                           displayedComponents: time ? [.date, .hourAndMinute] : [.date])
                    .labelsHidden()
                    .environment(\.timeZone, TimeZone(identifier: "UTC")!)
                    .environment(\.calendar, Self.calendar)
                    .accessibilityLabel(label)
                Button { change("") } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(label)
            }
        } else {
            Button {
                let now = Date()
                // Today on the device, as its wall time.
                let local = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: now)
                change(Self.write(Self.calendar.date(from: local) ?? now, time: time))
            } label: {
                Label(label, systemImage: "calendar")
            }
            .buttonStyle(.bordered)
        }
    }
}
#endif
