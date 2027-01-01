// Reports in other places (kn-dev spec p11/07 R1, R3, R6-R10, R23): `kn.report` on a page,
// `kn.record-reports` on a record and `kn.home-reports` on Home. Each report is a core session of its
// own, opened with the `target` its model names and closed when the block goes; the core says which
// report, with which values, and how many run at once. What the reader cannot open draws nothing.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// One report in its place: its heading, then the report's own session.
struct EmbeddedReport<Menu: View>: View {
    let title: String
    let target: JSONValue
    let testId: String
    let session: RenderSession
    /// What stands where a report was that the reader can no longer open; nothing when nil (R3, R9).
    var goneText: String?
    @ViewBuilder let menu: (_ gone: Bool) -> Menu
    @State private var view: NestedView?
    @State private var failed = false
    @State private var near = false
    /// Kept past the session: a block that is gone closes it, and must not open it again.
    @State private var gone = false
    @Environment(\.columnSizeClass) private var size

    var body: some View {
        let root = view?.session.store.box("$root").record
        let isGone = gone || Self.isGone(root)
        Group {
            if !isGone {
                report(root)
            } else if let goneText {
                GoneReport(title: goneText) { menu(true) }
            }
        }
        .onChange(of: isGone) { _, now in gone = now }
        .onChange(of: target) { _, _ in
            gone = false
            close()
            open()
        }
    }

    private func report(_ root: NodeRecord?) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text(title).font(.headline).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                menu(false)
            }
            if let view, let root, root.status != "pending", root.status != "error" {
                ForEach(root.children(), id: \.self) { NodeView(id: $0) }
                    .environment(\.renderSession, view.session)
            } else if failed || root?.status == "error" {
                ErrorNotice(testId: "\(testId)-error", title: session.copy.text("blocks.report.embed.failed"), retry: retry, copy: session.copy)
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityLabel(session.copy.text("blocks.view.loading"))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
        .accessibilityIdentifier(testId)
        // Only once it comes near the screen (R4).
        .onGeometryChange(for: Bool.self, of: Self.isNear) { now in
            near = now
            if now { open() }
        }
        // A lazy grid keeps the card's state: back on the screen, it may be as near as it last was.
        .onAppear { if near { open() } }
        .onDisappear(perform: close)
        .onChange(of: size) { _, now in view?.resize(now.core) }
    }

    /// Within a screen's height of what is shown; outside a scroll view everything is.
    nonisolated static func isNear(_ proxy: GeometryProxy) -> Bool {
        guard let shown = proxy.bounds(of: .scrollView) else { return true }
        return shown.minY - shown.height < proxy.size.height && shown.maxY + shown.height > 0
    }

    /// The reader can no longer open it: the heading goes too (R3).
    static func isGone(_ root: NodeRecord?) -> Bool {
        root?.status == "error" && root?.error?["code"]?.string == "VIEW_NOT_FOUND"
    }

    private func open() {
        guard view == nil, !gone else { return }
        view = session.nest?(target)
        failed = view == nil
    }

    private func close() {
        view?.close()
        view = nil
    }

    private func retry() {
        if let view { view.session.dispatch("$root", "$retry") } else { open() }
    }
}

extension EmbeddedReport where Menu == EmptyView {
    init(title: String, target: JSONValue, testId: String, session: RenderSession) {
        self.init(title: title, target: target, testId: testId, session: session) { _ in EmptyView() }
    }
}

/// A place whose report is gone: that it is, and the way to take it away.
struct GoneReport<Menu: View>: View {
    let title: String
    @ViewBuilder let menu: Menu

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title).foregroundStyle(ThemeColor(.mutedFg))
            Spacer(minLength: 8)
            menu
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-home-report-gone")
    }
}

/// The line under a report on another page: when it was built, what was left out, and the way to it.
struct ReportFoot: View {
    let embed: JSONValue
    let session: RenderSession

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach((embed["lines"]?.array ?? []).compactMap(\.string), id: \.self) { Text($0) }
            HStack {
                if let updated = embed["updated"]?.string { Text(updated).accessibilityIdentifier("kn-report-updated") }
                Spacer(minLength: 8)
                if let open = embed["open"], let link = open["link"], link.object != nil {
                    Button(open["label"]?.string ?? "") { session.follow(link) }
                        .buttonStyle(.borderless)
                        .contextMenu { NewWindowItem(link: link, session: session) }
                        .accessibilityLabel(open["name"]?.string ?? open["label"]?.string ?? "")
                        .accessibilityIdentifier("kn-report-open")
                }
            }
        }
        .font(.footnote)
        .foregroundStyle(ThemeColor(.mutedFg))
    }
}

/// A block whose read failed: why, and Try again.
private struct PlaceFailure: View {
    let model: JSONValue
    let retry: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(model["errorText"]?.string ?? "", systemImage: "exclamationmark.triangle").foregroundStyle(ThemeColor(.danger))
            if let label = model["retryLabel"]?.string {
                Button(label, action: retry).buttonStyle(.bordered).accessibilityIdentifier("kn-report-place-retry")
            }
        }
    }
}

/// `kn.report`: one report of the workspace, or some of its blocks.
struct ReportNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        switch model["status"]?.string {
        case "ready":
            EmbeddedReport(title: model["title"]?.string ?? "", target: model["target"] ?? .null, testId: "kn-report-embedded", session: session)
        case "error":
            PlaceFailure(model: model) { session.dispatch(node.id, "$retry") }
        case "hidden":
            EmptyView()
        default:
            ModelLoading(text: nil, session: session)
        }
    }
}

/// `kn.record-reports`: the report about this record the reader ran last, the others, and the question.
struct RecordReportsNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        if model["status"]?.string == "ready" {
            let more = model["more"]?.array ?? []
            VStack(alignment: .leading, spacing: 20) {
                if let target = model["target"], target.object != nil {
                    EmbeddedReport(title: model["title"]?.string ?? "", target: target, testId: "kn-record-report", session: session)
                }
                if !more.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(model["moreTitle"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                        ForEach(more, id: \.["key"]) { MoreReport(row: $0, session: session) }
                    }
                }
                if let ask = model["ask"], ask.object != nil {
                    ReportAsk(ask: ask) { name, payload in session.dispatch(node.id, name, payload) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .onAppear { session.dispatch(node.id, "open") }
        }
    }
}

/// Another report about the record: a link to its own page, and whose it is.
private struct MoreReport: View {
    let row: JSONValue
    let session: RenderSession

    var body: some View {
        let link = row["link"] ?? .null
        let label = row["label"]?.string ?? ""
        Button { session.follow(link) } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(label)
                if let owner = row["owner"]?.string { Text(owner).font(.footnote).foregroundStyle(ThemeColor(.mutedFg)) }
            }
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(link.object == nil)
        .contextMenu { NewWindowItem(link: link, session: session) }
        .accessibilityIdentifier("kn-record-reports-more")
    }
}

/// `kn.home-reports`: the reader's own cards, their menus, and the list a new one comes from.
struct HomeReportsNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        switch model["status"]?.string {
        case "hidden":
            EmptyView()
        case "error":
            PlaceFailure(model: model) { send("$retry") }
        case "ready":
            ready(model)
        default:
            ModelLoading(text: nil, session: session)
        }
    }

    private func ready(_ model: JSONValue) -> some View {
        let cards = model["cards"]?.array ?? []
        let add = model["add"] ?? .null
        let off = add["disabled"]?.string
        let picker = model["picker"] ?? .null
        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text(model["title"]?.string ?? "").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if add.object != nil {
                    Button(add["label"]?.string ?? "") { send("add") }
                        .buttonStyle(.bordered)
                        .disabled(off != nil)
                        .accessibilityHint(off ?? "")
                        .accessibilityIdentifier("kn-home-reports-add")
                }
            }
            if let off { Text(off).font(.footnote).foregroundStyle(ThemeColor(.mutedFg)) }
            if let problem = model["problem"]?.string {
                Text(problem).font(.subheadline).foregroundStyle(ThemeColor(.danger)).accessibilityIdentifier("kn-home-reports-problem")
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 300), spacing: 16, alignment: .topLeading)], alignment: .leading, spacing: 16) {
                ForEach(cards, id: \.["key"]) { card($0) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("kn-home-reports")
        .onChange(of: model["said"]?.string) { _, said in
            if let said, !said.isEmpty { AccessibilityNotification.Announcement(said).post() }
        }
        .sheet(isPresented: Binding(get: { picker.object != nil }, set: { if !$0 { send("close") } })) {
            ReportSheet(
                title: picker["title"]?.string, id: "kn-home-reports-picker",
                done: (session.copy.text("blocks.report.close"), { send("close") })
            ) { ReportChoices(picker: picker, send: send) }
        }
    }

    @ViewBuilder
    private func card(_ card: JSONValue) -> some View {
        let title = card["title"]?.string ?? ""
        Group {
            if let target = card["target"], target.object != nil {
                // Unshared since the list was read: the session says so before the next read of the list.
                EmbeddedReport(
                    title: title, target: target, testId: "kn-home-report", session: session,
                    goneText: session.copy.text("blocks.homeReports.gone")
                ) { menu(card, gone: $0) }
                    // Refresh is a new session (R10).
                    .id(card["generation"]?.number ?? 0)
            } else {
                GoneReport(title: title) { menu(card, gone: true) }
            }
        }
        .padding(16)
        .background(ThemeColor(.surface), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.border)))
    }

    private func menu(_ card: JSONValue, gone: Bool) -> some View {
        Menu {
            ForEach((card["menu"]?.array ?? []).filter { !gone || $0["key"] == "remove" }, id: \.["key"]) { item in
                let key = item["key"]?.string ?? ""
                Button(item["label"]?.string ?? "", role: key == "remove" ? .destructive : nil) {
                    if let link = item["link"], link.object != nil {
                        session.follow(link)
                    } else {
                        send("menu", ["key": card["key"] ?? .null, "action": .string(key)])
                    }
                }
                .accessibilityIdentifier("kn-home-report-\(key)")
            }
        } label: {
            IconView(name: "ellipsis", label: card["menuLabel"]?.string ?? "")
        }
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel(card["menuLabel"]?.string ?? "")
        .accessibilityIdentifier("kn-home-report-menu")
    }

    private func send(_ name: String, _ payload: JSONValue? = nil) {
        session.dispatch(node.id, name, payload)
    }
}

/// The reports a card can be made of, found by their titles.
struct ReportChoices: View {
    let picker: JSONValue
    let send: ReportSend

    var body: some View {
        let label = picker["label"]?.string ?? ""
        VStack(alignment: .leading, spacing: 12) {
            LabeledField(label: label, testId: "kn-home-reports-search") {
                TextField("", text: Binding(
                    get: { picker["text"]?.string ?? "" },
                    // A field writes its own text back when it takes the focus: that is no edit.
                    set: { if $0 != picker["text"]?.string ?? "" { send("search", ["text": .string($0)]) } }
                ))
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel(label)
                .accessibilityIdentifier("kn-home-reports-search-input")
            }
            if picker["status"]?.string == "loading" { ProgressView() }
            if let message = picker["message"]?.string {
                Text(message).foregroundStyle(ThemeColor(.mutedFg)).accessibilityIdentifier("kn-home-reports-message")
            }
            ForEach(picker["items"]?.array ?? [], id: \.["key"]) { item in
                Button { send("choose", ["key": item["key"] ?? .null]) } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item["label"]?.string ?? "")
                        if let owner = item["owner"]?.string {
                            Text(owner).font(.footnote).foregroundStyle(ThemeColor(.mutedFg))
                        }
                    }
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("kn-home-reports-choice")
            }
        }
    }
}
#endif
