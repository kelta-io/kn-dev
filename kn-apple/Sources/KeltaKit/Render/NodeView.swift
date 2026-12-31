// The apple renderer of the core's render tree (kn-dev spec p8/02 R10, R11, R13, R14; p2/46 R26–
// R30): one node of the session's `TreeStore` drawn through the registry. The core decides what a
// node shows (its status, resolved props, model, failure, whether it is a dialog); this file only
// draws it and turns what the user did into an event. Each node observes its own box, so a patch
// redraws the nodes it names. A key this build lacks is the unsupported placeholder (R13).
import SwiftUI

/// One node of the open view, by id.
public struct NodeView: View {
    public let id: String
    @Environment(\.renderSession) private var session

    public init(id: String) {
        self.id = id
    }

    public var body: some View {
        if let session {
            NodeBody(box: session.store.box(id), session: session)
        }
    }
}

struct NodeBody: View {
    let box: NodeBox
    let session: RenderSession

    var body: some View {
        if let node = box.record {
            if let dialog = node.dialog {
                DialogNode(node: node, title: dialog["title"]?.string, presentation: dialog["presentation"]?.string,
                           size: dialog["size"]?.string, session: session)
            } else {
                content(node)
            }
        }
    }

    @ViewBuilder
    func content(_ node: NodeRecord) -> some View {
        if let report = node.report {
            // A block of a report (kn-dev spec p11/02 R36): what stopped it in its place, what is
            // hidden or worth knowing under it.
            VStack(alignment: .leading, spacing: 8) {
                if let stopped = report["stopped"], stopped.object != nil {
                    StoppedNotice(node: node, stopped: stopped, session: session)
                } else {
                    drawn(node)
                }
                ForEach(Array((report["lines"]?.array ?? []).enumerated()), id: \.offset) { _, line in
                    Text(line.string ?? "")
                        .font(.footnote)
                        .foregroundStyle(ThemeColor(.mutedFg))
                        .accessibilityIdentifier("\(node.testId)-line")
                }
            }
        } else {
            drawn(node)
        }
    }

    @ViewBuilder
    private func drawn(_ node: NodeRecord) -> some View {
        if node.status != "ready" {
            NodeStatus(node: node, session: session)
        } else if node.kind == "text" {
            Text(node.text ?? "").accessibilityIdentifier(node.testId)
        } else if let key = node.key, let view = ComponentRegistry.views[key] {
            VStack(alignment: .leading, spacing: 8) {
                if node.isImplicitFrame {
                    // The core's frame, not a node of the view: a container of one element would take
                    // that element's place in the accessibility tree (spec p8/35 R7).
                    view.draw(node, session)
                } else {
                    view.draw(node, session).nodeAccessibility(node, container: view.container)
                }
                FailureNotice(node: node, session: session)
            }
        } else {
            // The core drew it ready for a key this build has no view for.
            NodeStatus(node: node, session: session, unsupported: true)
        }
    }
}

/// A node that is not drawn ready: loading, a node-local error, or a key this renderer lacks.
struct NodeStatus: View {
    let node: NodeRecord
    let session: RenderSession
    var unsupported = false

    var body: some View {
        if unsupported || node.status == "unsupported" {
            Label(session.copy.text("blocks.view.unsupported"), systemImage: "puzzlepiece.extension")
                .foregroundStyle(.secondary)
                .accessibilityElement(children: .ignore)
                // The key, for support (R13).
                .accessibilityLabel("\(session.copy.text("blocks.view.unsupported")), \(node.key ?? node.id)")
                .accessibilityIdentifier("\(node.testId)-unsupported")
        } else if node.status == "pending" {
            ProgressView()
                .accessibilityLabel(session.copy.text("blocks.view.loading"))
                .accessibilityIdentifier("\(node.testId)-loading")
        } else if node.error?["code"]?.string == "VIEW_VISIBILITY_FAILED" {
            // A failed guard never shows its subtree.
            EmptyView()
        } else {
            ErrorNotice(
                testId: "\(node.testId)-error",
                title: session.copy.text("blocks.view.nodeError"),
                retry: node.error?["retryable"]?.bool == true ? { session.dispatch(node.id, "$retry") } : nil,
                copy: session.copy
            )
        }
    }
}

/// Why a report shows no figures for a block, and its one way on (kn-dev spec p11/02 R36).
struct StoppedNotice: View {
    let node: NodeRecord
    let stopped: JSONValue
    let session: RenderSession

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(stopped["text"]?.string ?? "")
            if let action = stopped["action"]?.string {
                Button(action) { session.dispatch(node.id, "$background") }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("\(node.testId)-stopped-action")
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(ThemeColor(.border)))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(node.testId)-stopped")
    }
}

/// An error with an optional Retry.
struct ErrorNotice: View {
    let testId: String
    let title: String
    var retry: (() -> Void)?
    var cancel: (() -> Void)?
    let copy: RendererCopy

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(title, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            HStack {
                if let retry {
                    Button(copy.text("blocks.view.retry"), action: retry).accessibilityIdentifier("\(testId)-retry")
                }
                if let cancel {
                    Button(copy.text("blocks.view.cancel"), action: cancel).accessibilityIdentifier("\(testId)-cancel")
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(testId)
    }
}

/// The last failed action of a node (p2/46 R45): its own copy, else its code's; Retry and Cancel.
struct FailureNotice: View {
    let node: NodeRecord
    let session: RenderSession

    static let messages = [
        "VIEW_STATE_INVALID": "blocks.view.stateInvalid",
        "VIEW_ACTION_FAILED": "blocks.view.actionFailed",
        "VIEW_ACTION_UNRESOLVED": "blocks.view.actionUnresolved",
        "VIEW_ADAPTER_UNAVAILABLE": "blocks.view.adapterUnavailable",
    ]

    var body: some View {
        if let failure = node.failure {
            let code = failure["code"]?.string ?? ""
            let own = failure["message"]?["text"]?.string
            ErrorNotice(
                testId: "\(node.testId)-error",
                title: own ?? session.copy.text(Self.messages[code] ?? "blocks.view.actionFailed"),
                retry: failure["retryable"]?.bool == true ? { session.dispatch(node.id, "$retry") } : nil,
                cancel: { session.dispatch(node.id, "$dismiss") },
                copy: session.copy
            )
        }
    }
}

/// A node the core shows as a dialog: a sheet; closing it is `$close`. `presentation: "drawer"`
/// (kn-dev spec p8/28 R9, R21) is the record drawer: a sheet on an iPhone, a form-width (`sm`,
/// `md`) or page-width (`lg`) sheet on an iPad and a Mac, with a close button in its title bar. A
/// build that lacks the member draws the plain dialog below, which is correct if plainer. A swipe
/// down, the close button and the back gesture all send `$close`; when the core keeps the node (R8's
/// question answered Keep) the sheet is drawn again.
struct DialogNode: View {
    let node: NodeRecord
    let title: String?
    var presentation: String?
    var size: String?
    let session: RenderSession
    @State private var shown = true
    @Environment(\.confirmHost) private var host

    private var drawer: Bool { presentation == "drawer" }

    var body: some View {
        Color.clear.frame(width: 0, height: 0)
            .sheet(isPresented: $shown, onDismiss: dismissed) {
                NavigationStack {
                    ScrollView {
                        NodeBody(box: session.store.box(node.id), session: session).contentOnly
                            .padding()
                    }
                    .modifier(PinsFormActions(session: session))
                    .navigationTitle(title ?? session.copy.text("blocks.view.dialog"))
                    #if !os(watchOS)
                    .toolbar {
                        if drawer {
                            ToolbarItem(placement: .cancellationAction) {
                                Button(session.copy.text("ui.dialog.close"), systemImage: "xmark") {
                                    session.dispatch(node.id, "$close")
                                }
                                .labelStyle(.iconOnly)
                                .accessibilityIdentifier("drawer-close")
                            }
                        }
                    }
                    #endif
                }
                .environment(\.renderSession, session)
                .environment(\.dialogNode, node.id)
                .modifier(Sized(size: drawer ? (size ?? "md") : nil))
                .modifier(SheetConfirm(host: host))
                .accessibilityIdentifier(drawer ? "drawer" : "dialog")
            }
            .onChange(of: host?.confirming == nil) { _, none in
                if none { present() }
            }
    }

    /// The sheet went away by the user (a swipe) or because the node is gone: `$close` either way,
    /// which the core ignores for a node that is not open.
    private func dismissed() {
        session.dispatch(node.id, "$close")
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(400))
            present()
        }
    }

    /// The core kept the node (Keep, R8): the sheet is back, once no question is open.
    private func present() {
        if !shown, host?.confirming == nil, session.store.box(node.id).record?.dialog != nil { shown = true }
    }
}

/// A drawer's sheet width on an iPad and a Mac (a phone's sheet is full width).
struct Sized: ViewModifier {
    let size: String?

    func body(content: Content) -> some View {
        #if os(watchOS)
        content
        #else
        switch size {
        case "lg": content.presentationSizing(.page)
        case .some: content.presentationSizing(.form)
        case nil: content
        }
        #endif
    }
}

/// The host's confirm question, asked above a sheet: the chrome's own cannot be presented while a
/// sheet is up.
struct SheetConfirm: ViewModifier {
    let host: WorkspaceSession?

    func body(content: Content) -> some View {
        if let host {
            content
                .onAppear { host.sheets += 1 }
                .onDisappear { host.sheets -= 1 }
                .modifier(ConfirmDialog(session: host, active: true))
        } else {
            content
        }
    }
}

/// `kn.drawer` (kn-dev spec p8/28 R1): its children, then its footer buttons. The title is the
/// sheet's; the core wraps the node as the dialog.
struct DrawerNode: View {
    let node: NodeRecord

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Slot(node: node)
            if !node.children("footer").isEmpty {
                HStack { Slot(node: node, name: "footer") }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The ready forms under a scroll view (kn-dev spec p8/36 R45).
struct PinnedForms: PreferenceKey {
    static let defaultValue: [String] = []
    static func reduce(value: inout [String], nextValue: () -> [String]) { value += nextValue() }
}

/// Keeps the one form's Save and Cancel at the bottom of the scroll view it is in: an inset, so a
/// focused field scrolls clear of the bar. Two forms on one page keep theirs in place.
struct PinsFormActions: ViewModifier {
    let session: RenderSession
    @State private var form: String?

    func body(content: Content) -> some View {
        #if os(watchOS)
        content
        #else
        content
            .environment(\.pinnedForm, form)
            .onPreferenceChange(PinnedForms.self) { ids in form = ids.count == 1 ? ids[0] : nil }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let form, let node = session.store.box(form).record {
                    FormActions(node: node, session: session)
                        .padding(.horizontal)
                        .padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(.bar)
                        .overlay(alignment: .top) { Divider() }
                }
            }
        #endif
    }
}

extension EnvironmentValues {
    /// The form whose actions its scroll view draws (kn-dev spec p8/36 R45).
    @Entry var pinnedForm: String?
    /// The dialog node a view is drawn in, so a form's Cancel can close it (kn-dev spec p8/28 R20).
    @Entry var dialogNode: String?
    /// The workspace session whose `confirm` question a sheet asks itself (kn-dev spec p8/28 R8). Declared
    /// here, not in the chrome, which is not built for the watch.
    @Entry public var confirmHost: WorkspaceSession?
    /// The route column's size class (R37): a record is dragged at medium and expanded only (kn-dev spec
    /// p8/31 R21). Declared here because `CoreScreen` sets it on every platform.
    @Entry var columnSizeClass: ContainerSizeClass = .expanded
}

extension NodeBody {
    /// The node without its dialog frame (the sheet's content).
    var contentOnly: some View {
        Group { if let node = box.record { content(node) } }
    }
}

/// A slot's children, in the core's order.
struct Slot: View {
    let node: NodeRecord
    var name = "children"

    var body: some View {
        ForEach(node.children(name), id: \.self) { NodeView(id: $0) }
    }
}

extension View {
    /// The core's accessibility for a node (R28 there): its role's trait, label and value, and
    /// the node's test id as the identifier (R60).
    func nodeAccessibility(_ node: NodeRecord, container: Bool) -> some View {
        let a11y = node.a11y
        var traits: AccessibilityTraits = []
        switch a11y["role"]?.string {
        case "heading": traits.formUnion(.isHeader)
        case "link": traits.formUnion(.isLink)
        default: break
        }
        return self
            .modifier(Container(on: container))
            .accessibilityAddTraits(traits)
            .modifier(OptionalLabel(label: a11y["label"]?.string, value: a11y["value"]?.string))
            .accessibilityIdentifier(node.testId)
    }
}

struct OptionalLabel: ViewModifier {
    let label: String?
    let value: String?

    func body(content: Content) -> some View {
        switch (label, value) {
        case let (label?, value?): content.accessibilityLabel(label).accessibilityValue(value)
        case let (label?, nil): content.accessibilityLabel(label)
        case let (nil, value?): content.accessibilityValue(value)
        case (nil, nil): content
        }
    }
}

struct Container: ViewModifier {
    let on: Bool

    func body(content: Content) -> some View {
        if on { content.accessibilityElement(children: .contain) } else { content }
    }
}

/// The core's `confirm` effect as a confirmation dialog. Here, not in the chrome, which is not built
/// for the watch: a sheet asks its own question (kn-dev spec p8/28 R8).
struct ConfirmDialog: ViewModifier {
    @Bindable var session: WorkspaceSession
    let active: Bool

    func body(content: Content) -> some View {
        content.confirmationDialog(
            session.confirming?.prompt.title ?? "",
            isPresented: Binding(get: { active && session.confirming != nil }, set: { if !$0 { session.answerConfirm(false) } }),
            titleVisibility: .visible,
            presenting: session.confirming
        ) { pending in
            Button(pending.prompt.confirm, role: .destructive) { session.answerConfirm(true) }
                .accessibilityIdentifier("\(pending.prompt.testId)-confirm")
            Button(pending.prompt.cancel, role: .cancel) { session.answerConfirm(false) }
                .accessibilityIdentifier("\(pending.prompt.testId)-cancel")
        } message: { pending in
            Text(verbatim: pending.prompt.name)
        }
    }
}
