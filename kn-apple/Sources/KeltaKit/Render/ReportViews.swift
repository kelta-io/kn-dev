// `kn.report-page` (kn-dev spec p11/02 R34-R40): a saved report's page from the core's model. The
// core owns the run, the parameters, what each caller may do and every text; this draws them and
// sends the events back. Only copying the link is the app's own work. The questions, the share list,
// the parameters of a narrow page and the records behind a figure are sheets, each closed by an
// event, never by this file. Kn-dev spec p11/03 adds the question, a draft's conversation, the
// summary and what changed (ReportAskViews.swift).
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// Sends one event of the report page.
typealias ReportSend = @MainActor (_ name: String, _ payload: JSONValue?) -> Void

struct ReportPageNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        if let model = node.model, model.object != nil {
            let compact = model["compact"]?.bool == true
            let embed = model["embed"] ?? .null
            VStack(alignment: .leading, spacing: 16) {
                // On another page the place has the heading (kn-dev spec p11/07 R1).
                if embed.object == nil { ReportHead(model: model, send: send) }
                ForEach(model["notices"]?.array ?? [], id: \.["key"]) { ReportNotice(notice: $0, send: send) }
                if let draft = model["draft"], draft.object != nil {
                    // Beside each other where the page is wide enough (kn-dev spec p11/03 R41).
                    if compact {
                        ReportDraft(draft: draft, ask: model["ask"] ?? .null, send: send)
                        report(model, compact: true)
                    } else {
                        HStack(alignment: .top, spacing: 24) {
                            ReportDraft(draft: draft, ask: model["ask"] ?? .null, send: send).frame(width: 320)
                            VStack(alignment: .leading, spacing: 16) { report(model, compact: false) }
                        }
                    }
                } else {
                    report(model, compact: compact)
                    if let ask = model["ask"], ask.object != nil { ReportAsk(ask: ask, send: send) }
                }
                if embed.object != nil { ReportFoot(embed: embed, session: session) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .sheet(isPresented: open(model["dialog"], close: { send("close", nil) })) {
                ReportSheet(title: model["dialog"]?["title"]?.string, id: "kn-report-dialog") {
                    ReportQuestion(dialog: model["dialog"] ?? .null, send: send)
                }
            }
            .sheet(isPresented: open(model["share"], close: { send("close", nil) })) {
                ReportSheet(
                    title: model["share"]?["title"]?.string, id: "kn-report-share",
                    done: (model["share"]?["closeLabel"]?.string ?? "", { send("close", nil) })
                ) {
                    ReportShare(share: model["share"] ?? .null, copy: session.copy, copyLink: session.copyLink, send: send)
                }
            }
            .sheet(isPresented: open(model["drill"], close: { send("close", nil) })) {
                ReportSheet(
                    title: model["drill"]?["title"]?.string, id: "kn-report-drill", size: "lg",
                    done: (model["drill"]?["closeLabel"]?.string ?? "", { send("close", nil) })
                ) {
                    ReportDrill(drill: model["drill"] ?? .null, copy: session.copy, send: send) { link in
                        // The records' page opens behind the sheet, so the sheet goes first.
                        send("close", nil)
                        session.follow(link)
                    }
                }
            }
            // Several reports may stand on one page: only a page of its own says that it is built.
            .onChange(of: embed.object == nil ? spoken(model) : "") { _, text in say(text) }
            // Once, when it is complete (kn-dev spec p11/03 R36, R41).
            .onChange(of: model["summary"]?["text"]?.string) { _, text in say(text ?? "") }
            .onChange(of: model["draft"]?["progress"]?.string ?? model["draft"]?["message"]?["text"]?.string) { _, text in say(text ?? "") }
            .onChange(of: (model["notices"]?.array ?? []).compactMap { $0["text"]?.string }) { before, now in
                for text in now where !before.contains(text) { say(text) }
            }
        } else {
            ModelLoading(text: nil, session: session).accessibilityIdentifier("kn-report-loading")
        }
    }

    /// The parameters, the summary and the blocks; in a draft's page what stands there while there is
    /// no report.
    @ViewBuilder
    private func report(_ model: JSONValue, compact: Bool) -> some View {
        parameters(model["parameters"] ?? .null, compact: compact)
        if let summary = model["summary"], summary.object != nil { ReportSummary(summary: summary, send: send) }
        if let empty = model["draft"]?["empty"]?.string {
            Text(empty)
                .font(.subheadline)
                .foregroundStyle(ThemeColor(.mutedFg))
                .frame(maxWidth: .infinity)
                .padding(32)
                .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.border), style: StrokeStyle(dash: [4])))
                .accessibilityIdentifier("kn-report-draft-empty")
        } else {
            ReportBody(children: node.children(), compact: compact, session: session)
        }
    }

    /// The inputs in a row; on a narrow page a row of chips that opens them in a sheet (R38).
    @ViewBuilder
    private func parameters(_ model: JSONValue, compact: Bool) -> some View {
        let items = model["items"]?.array ?? []
        let label = model["label"]?.string ?? ""
        if !items.isEmpty {
            if compact {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(items, id: \.["key"]) { item in
                            Button { send("sheet", ["open": true]) } label: {
                                HStack(spacing: 4) {
                                    Text(item["label"]?.string ?? "").foregroundStyle(ThemeColor(.mutedFg))
                                    Text(item["text"]?.string ?? "").fontWeight(.medium).foregroundStyle(ThemeColor(.fg))
                                }
                                .font(.subheadline)
                                .padding(.horizontal, 12)
                                .frame(minHeight: 44)
                                .background(ThemeColor(.surface), in: Capsule())
                                .overlay(Capsule().stroke(ThemeColor(.inputBorder)))
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(item["label"]?.string ?? "")
                            .accessibilityValue(item["text"]?.string ?? "")
                            .accessibilityIdentifier("kn-report-chip")
                        }
                    }
                    .padding(1)
                }
                .accessibilityElement(children: .contain)
                .accessibilityLabel(label)
                .accessibilityIdentifier("kn-report-parameters")
                .sheet(isPresented: Binding(get: { model["open"]?.bool == true }, set: { if !$0 { send("sheet", ["open": false]) } })) {
                    ReportSheet(title: label, id: "kn-report-sheet", done: (model["closeLabel"]?.string ?? "", { send("sheet", ["open": false]) })) {
                        VStack(alignment: .leading, spacing: 16) { inputs(items) }.environment(\.renderSession, session)
                    }
                }
            } else {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 260), spacing: 16, alignment: .topLeading)], alignment: .leading, spacing: 12) {
                    inputs(items)
                }
                .accessibilityElement(children: .contain)
                .accessibilityLabel(label)
                .accessibilityIdentifier("kn-report-parameters")
            }
        }
    }

    private func inputs(_ items: [JSONValue]) -> some View {
        ForEach(items, id: \.["key"]) { item in
            HStack(alignment: .bottom, spacing: 4) {
                NodeView(id: item["node"]?.string ?? "")
                if let clear = item["clearLabel"]?.string {
                    Button { send("clear", ["key": item["key"] ?? .null]) } label: { IconView(name: "x", size: 16) }
                        .buttonStyle(.borderless)
                        .accessibilityLabel(clear)
                        .accessibilityIdentifier("kn-report-clear")
                }
            }
        }
    }

    /// What a reader hears: that the report is being built, then when it was built and from what.
    private func spoken(_ model: JSONValue) -> String {
        model["busy"]?.bool == true ? session.copy.text("blocks.report.busy") : model["built"]?.string ?? ""
    }

    private func say(_ text: String) {
        if !text.isEmpty { AccessibilityNotification.Announcement(text).post() }
    }

    private func open(_ member: JSONValue?, close: @escaping () -> Void) -> Binding<Bool> {
        Binding(get: { member?.object != nil }, set: { if !$0 { close() } })
    }

    private func send(_ name: String, _ payload: JSONValue?) {
        session.dispatch(node.id, name, payload)
    }
}

/// The title, who can open it, when it was built, and what this caller may do.
struct ReportHead: View {
    let model: JSONValue
    let send: ReportSend

    private static let icons = ["refresh": "refresh-cw", "share": "share-2", "copy": "copy", "save": "save", "saveChanges": "save", "saveAsNew": "copy-plus"]

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .top, spacing: 12) {
                words.fixedSize(horizontal: true, vertical: false)
                Spacer(minLength: 12)
                actions
            }
            VStack(alignment: .leading, spacing: 8) {
                words
                actions
            }
        }
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(model["title"]?.string ?? "")
                .font(.title2.weight(.semibold))
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("kn-report-title")
            Group {
                if let description = model["description"]?.string { Text(description) }
                // None while a page has nothing to say on it.
                if let audience = model["audience"]?.string, !audience.isEmpty { Text(audience).accessibilityIdentifier("kn-report-audience") }
                if let built = model["built"]?.string { Text(built).accessibilityIdentifier("kn-report-built") }
            }
            .font(.subheadline)
            .foregroundStyle(ThemeColor(.mutedFg))
        }
    }

    private var actions: some View {
        let all = model["actions"]?.array ?? []
        let menu = all.filter { $0["place"]?.string == "menu" }
        return HStack(spacing: 8) {
            ForEach(all.filter { $0["place"]?.string != "menu" }, id: \.["key"]) { action in
                let key = action["key"]?.string ?? ""
                Button { press(key) } label: {
                    HStack(spacing: 6) {
                        if key == "refresh", model["busy"]?.bool == true {
                            ProgressView().controlSize(.small).accessibilityHidden(true)
                        } else {
                            IconView(name: Self.icons[key] ?? "circle", size: 15)
                        }
                        Text(action["label"]?.string ?? "")
                    }
                }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("kn-report-action-\(key)")
            }
            if !menu.isEmpty {
                Menu {
                    ForEach(menu, id: \.["key"]) { action in
                        let key = action["key"]?.string ?? ""
                        Button(action["label"]?.string ?? "", role: key == "delete" ? .destructive : nil) { press(key) }
                            .accessibilityIdentifier("kn-report-menu-\(key)")
                    }
                } label: {
                    IconView(name: "ellipsis", label: model["menuLabel"]?.string ?? "")
                }
                .menuIndicator(.hidden)
                .fixedSize()
                .accessibilityLabel(model["menuLabel"]?.string ?? "")
                .accessibilityIdentifier("kn-report-more")
            }
        }
    }

    private func press(_ key: String) { send("action", ["key": .string(key)]) }
}

struct ReportNotice: View {
    let notice: JSONValue
    let send: ReportSend

    var body: some View {
        let tone = notice["tone"]?.string.flatMap(ColorToken.init(rawValue:)) ?? .info
        let key = notice["key"] ?? .null
        HStack(spacing: 8) {
            Text(notice["text"]?.string ?? "").font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
            if let action = notice["action"]?.string {
                Button(action) { send("notice", ["key": key]) }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .accessibilityIdentifier("kn-report-notice-action")
            }
            if let dismiss = notice["dismissLabel"]?.string {
                Button { send("dismiss", ["key": key]) } label: { IconView(name: "x", size: 16) }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(dismiss)
                    .accessibilityIdentifier("kn-report-notice-dismiss")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(ThemeColor(tone).opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(tone)))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-report-notice")
    }
}

/// The report's blocks: stats side by side, two across on a narrow page (R38); every other block has
/// the whole width.
struct ReportBody: View {
    let children: [String]
    let compact: Bool
    let session: RenderSession

    /// Neighbouring stats together, every other block alone.
    static func groups(_ children: [String], stat: (String) -> Bool) -> [[String]] {
        children.reduce(into: []) { out, id in
            if stat(id), let last = out.last?.last, stat(last) { out[out.count - 1].append(id) } else { out.append([id]) }
        }
    }

    var body: some View {
        let stat = { (id: String) in session.store.box(id).record?.key == "kn.stat" }
        let narrow = GridItem(.flexible(minimum: 0), spacing: 12, alignment: .topLeading)
        ForEach(Self.groups(children, stat: stat), id: \.self) { group in
            if let first = group.first, stat(first) {
                LazyVGrid(
                    columns: compact ? [narrow, narrow] : [GridItem(.adaptive(minimum: 224), spacing: 16, alignment: .topLeading)],
                    alignment: .leading, spacing: 12
                ) {
                    ForEach(group, id: \.self) { NodeView(id: $0) }
                }
            } else {
                ForEach(group, id: \.self) { NodeView(id: $0) }
            }
        }
    }
}

/// One of the page's sheets: its title, its content scrolled, and its close button when it has one.
struct ReportSheet<Content: View>: View {
    let title: String?
    let id: String
    var size: String? = "md"
    var done: (label: String, press: () -> Void)?
    @ViewBuilder let content: Content

    var body: some View {
        NavigationStack {
            ScrollView {
                content.padding().frame(maxWidth: .infinity, alignment: .leading)
            }
            .navigationTitle(title ?? "")
            .toolbar {
                if let done {
                    ToolbarItem(placement: .confirmationAction) {
                        Button(done.label, action: done.press)
                            .keyboardShortcut(.cancelAction)
                            .accessibilityIdentifier("\(id)-close")
                    }
                }
            }
        }
        .modifier(Sized(size: size))
        .accessibilityIdentifier(id)
    }
}

/// One question about the report: rename, move, publish, take back or delete (R40).
struct ReportQuestion: View {
    let dialog: JSONValue
    let send: ReportSend

    var body: some View {
        let status = dialog["status"]?.string
        let input = dialog["input"] ?? .null
        let choices = dialog["choices"] ?? .null
        VStack(alignment: .leading, spacing: 12) {
            ReportTexts(texts: dialog["text"])
            if input.object != nil {
                let limit = Int(input["maxLength"]?.number ?? 255)
                LabeledField(label: input["label"]?.string ?? "", testId: "kn-report-dialog-field") {
                    TextField("", text: Binding(
                        get: { input["value"]?.string ?? "" },
                        set: { send("input", ["value": .string(String($0.prefix(limit)))]) }
                    ))
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { if status == "ready" { send("submit", nil) } }
                    .accessibilityLabel(input["label"]?.string ?? "")
                    .accessibilityIdentifier("kn-report-dialog-input")
                }
            }
            if choices.object != nil {
                LabeledField(label: choices["label"]?.string ?? "", testId: "kn-report-dialog-choices") {
                    Picker(choices["label"]?.string ?? "", selection: Binding(
                        get: { choices["value"]?.string ?? "" },
                        set: { send("choose", ["value": .string($0)]) }
                    )) {
                        ForEach((choices["options"]?.array ?? []).compactMap(ChoiceOption.init)) { Text($0.label).tag($0.value) }
                    }
                    .labelsHidden()
                    .accessibilityLabel(choices["label"]?.string ?? "")
                    .accessibilityIdentifier("kn-report-dialog-choice")
                }
            }
            if status == "loading" { ProgressView() }
            ReportWarnings(warnings: dialog["warnings"])
            ReportFailure(text: dialog["error"])
            ReportAnswers(
                cancel: dialog["cancel"]?.string ?? "", submit: status == "error" ? nil : dialog["submit"], status: status,
                testId: "kn-report-dialog", closes: true, onCancel: { send("close", nil) }, onSubmit: { send("submit", nil) }
            )
        }
    }
}

/// Cancel, and the answer: on once the core is ready for it.
private struct ReportAnswers: View {
    let cancel: String
    let submit: JSONValue?
    let status: String?
    let testId: String
    /// Cancel closes the sheet, so Escape is it.
    var closes = false
    let onCancel: () -> Void
    let onSubmit: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Spacer()
            Button(cancel, action: onCancel)
                .buttonStyle(.bordered)
                .keyboardShortcut(closes ? KeyboardShortcut.cancelAction : nil)
                .accessibilityIdentifier("\(testId)-cancel")
            if let submit {
                Button(action: onSubmit) {
                    HStack(spacing: 6) {
                        if status == "saving" { ProgressView().controlSize(.small).accessibilityHidden(true) }
                        Text(submit["label"]?.string ?? "")
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(submit["danger"]?.bool == true ? .red : nil)
                .disabled(status != "ready")
                .accessibilityIdentifier("\(testId)-submit")
            }
        }
    }
}

private struct ReportTexts: View {
    let texts: JSONValue?

    var body: some View {
        ForEach(Array((texts?.array ?? []).enumerated()), id: \.offset) { _, text in Text(text.string ?? "") }
    }
}

private struct ReportWarnings: View {
    let warnings: JSONValue?

    var body: some View {
        ForEach(Array((warnings?.array ?? []).enumerated()), id: \.offset) { _, text in
            Label(text.string ?? "", systemImage: "exclamationmark.triangle")
                .font(.subheadline)
                .accessibilityIdentifier("kn-report-warning")
        }
    }
}

struct ReportFailure: View {
    let text: JSONValue?

    var body: some View {
        if let text = text?.string {
            Label(text, systemImage: "exclamationmark.circle")
                .font(.subheadline)
                .foregroundStyle(ThemeColor(.danger))
                .accessibilityIdentifier("kn-report-failure")
        }
    }
}

/// Who may open the report (R40): each change saves at once, and one that removes people asks first.
struct ReportShare: View {
    let share: JSONValue
    let copy: RendererCopy
    let copyLink: (() -> Void)?
    let send: ReportSend
    @State private var copied = false

    var body: some View {
        let confirm = share["confirm"] ?? .null
        let search = share["search"] ?? .null
        let people = share["people"]?.array ?? []
        VStack(alignment: .leading, spacing: 16) {
            if share["status"]?.string == "loading" { ProgressView().accessibilityIdentifier("kn-report-share-loading") }
            ReportFailure(text: share["error"])
            modes(on: share["status"]?.string == "ready" && confirm.object == nil)
            if confirm.object != nil { asked(confirm) }
            if search.object != nil { finder(search) }
            if search.object != nil || !people.isEmpty {
                if let empty = share["peopleEmpty"]?.string {
                    Text(empty).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                }
                ForEach(people, id: \.["id"]) { person($0) }
            }
            Text(share["note"]?.string ?? "")
                .font(.subheadline)
                .foregroundStyle(ThemeColor(.mutedFg))
                .accessibilityIdentifier("kn-report-share-note")
            if let copyLink {
                Button {
                    copyLink()
                    copied = true
                    AccessibilityNotification.Announcement(copy.text("blocks.report.copied")).post()
                } label: {
                    Label(
                        copied ? copy.text("blocks.report.copied") : share["copyLabel"]?.string ?? "",
                        systemImage: copied ? "checkmark" : "link"
                    )
                }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("kn-report-share-copy")
            }
        }
    }

    private func modes(on: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(share["modes"]?.array ?? [], id: \.["key"]) { mode in
                let chosen = mode["key"] == share["mode"]
                Button { if !chosen { send("mode", ["key": mode["key"] ?? .null]) } } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Image(systemName: chosen ? "largecircle.fill.circle" : "circle").foregroundStyle(ThemeColor(.primary))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(mode["label"]?.string ?? "").fontWeight(.medium)
                            Text(mode["hint"]?.string ?? "").font(.caption).foregroundStyle(ThemeColor(.mutedFg))
                        }
                    }
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(mode["label"]?.string ?? "")
                .accessibilityHint(mode["hint"]?.string ?? "")
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .disabled(!on)
                .accessibilityIdentifier("kn-report-share-mode-\(mode["key"]?.string ?? "")")
            }
        }
    }

    private func asked(_ confirm: JSONValue) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ReportTexts(texts: confirm["text"])
            if confirm["status"]?.string == "loading" { ProgressView() }
            ReportWarnings(warnings: confirm["warnings"])
            ReportAnswers(
                cancel: confirm["cancel"]?.string ?? "", submit: confirm["submit"], status: confirm["status"]?.string,
                testId: "kn-report-share-confirm", onCancel: { send("cancel", nil) }, onSubmit: { send("submit", nil) }
            )
        }
        .padding(12)
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.warning)))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-report-share-confirm")
    }

    @ViewBuilder
    private func finder(_ search: JSONValue) -> some View {
        let label = search["label"]?.string ?? ""
        LabeledField(label: label, testId: "kn-report-share-search-field") {
            TextField("", text: Binding(get: { search["text"]?.string ?? "" }, set: { send("search", ["text": .string($0)]) }))
                .textFieldStyle(.roundedBorder)
                .autocorrectionDisabled()
                .accessibilityLabel(label)
                .accessibilityIdentifier("kn-report-share-search")
        }
        if search["status"]?.string == "loading" { ProgressView() }
        if let message = search["message"]?.string {
            Text(message).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
        }
        ForEach(search["results"]?.array ?? [], id: \.["id"]) { result in
            Button { send("add", ["id": result["id"] ?? .null]) } label: {
                named(result).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(result["added"]?.bool == true)
            .accessibilityIdentifier("kn-report-share-result")
        }
    }

    private func named(_ item: JSONValue) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(item["name"]?.string ?? "").fontWeight(.medium)
            Text(item["detail"]?.string ?? "").font(.caption).foregroundStyle(ThemeColor(.mutedFg))
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
    }

    private func person(_ person: JSONValue) -> some View {
        let id = person["id"] ?? .null
        let name = person["name"]?.string ?? ""
        let remove = share["removeLabel"]?.string ?? ""
        return VStack(spacing: 4) {
            HStack(spacing: 8) {
                named(person)
                Picker(name, selection: Binding(
                    get: { person["access"]?.string ?? "" },
                    set: { send("access", ["id": id, "access": .string($0)]) }
                )) {
                    ForEach((share["accessOptions"]?.array ?? []).compactMap(ChoiceOption.init)) { Text($0.label).tag($0.value) }
                }
                .labelsHidden()
                .fixedSize()
                .accessibilityLabel(name)
                .accessibilityIdentifier("kn-report-share-access")
                Button(remove) { send("remove", ["id": id]) }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("\(remove) \(name)")
                    .accessibilityIdentifier("kn-report-share-remove")
            }
            .disabled(person["busy"]?.bool == true)
            Divider()
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-report-share-person")
    }
}

/// The records behind one figure (R39).
struct ReportDrill: View {
    let drill: JSONValue
    let copy: RendererCopy
    var send: ReportSend = { _, _ in }
    let follow: (JSONValue) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let figure = drill["figure"], figure.object != nil {
                VStack(alignment: .leading, spacing: 2) {
                    Text(figure["label"]?.string ?? "").font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(figure["text"]?.string ?? "")
                            .font(.title2.weight(.semibold))
                            .accessibilityIdentifier("kn-report-drill-figure")
                        if let change = drill["change"], change.object != nil { ChangeText(change: change) }
                    }
                    if let previous = drill["previous"]?.string {
                        Text(previous).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                    }
                }
                .monospacedDigit()
            }
            if let moved = drill["moved"]?.string { Text(moved).accessibilityIdentifier("kn-report-drill-moved") }
            if drill["status"]?.string == "loading" {
                ProgressView().accessibilityLabel(copy.text("blocks.view.loading")).accessibilityIdentifier("kn-report-drill-loading")
            }
            ReportFailure(text: drill["error"])
            if let changed = drill["changed"], changed.object != nil { ReportChanged(changed: changed, send: send) }
            if let records = drill["records"], records.object != nil {
                if let empty = records["empty"]?.string {
                    Text(empty).foregroundStyle(ThemeColor(.mutedFg))
                } else {
                    table(records)
                }
            }
            if let more = drill["more"]?.string { Text(more).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg)) }
            if let list = drill["list"], let link = list["link"], link.object != nil {
                opens(list["label"]?.string ?? "", link).accessibilityIdentifier("kn-report-drill-list")
            }
        }
    }

    private func table(_ records: JSONValue) -> some View {
        let columns = records["columns"]?.array ?? []
        return ScrollView(.horizontal) {
            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 8) {
                GridRow {
                    ForEach(columns.indices, id: \.self) { at in
                        Text(columns[at]["label"]?.string ?? "")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(ThemeColor(.mutedFg))
                            .gridColumnAlignment(columns[at]["numeric"]?.bool == true ? .trailing : .leading)
                            .accessibilityAddTraits(.isHeader)
                    }
                }
                ForEach(records["rows"]?.array ?? [], id: \.["key"]) { row in
                    let cells = row["cells"]?.array ?? []
                    Divider().gridCellUnsizedAxes(.horizontal)
                    GridRow {
                        ForEach(cells.indices, id: \.self) { at in
                            let text = cells[at].string ?? ""
                            if at == 0, let link = row["link"], link.object != nil {
                                opens(text, link).accessibilityIdentifier("kn-report-drill-row")
                            } else {
                                Text(text).monospacedDigit()
                            }
                        }
                    }
                }
            }
        }
    }

    private func opens(_ text: String, _ link: JSONValue) -> some View {
        Button(text) { follow(link) }
            .buttonStyle(.borderless)
            .accessibilityAddTraits(.isLink)
            .accessibilityRemoveTraits(.isButton)
    }
}
#endif
