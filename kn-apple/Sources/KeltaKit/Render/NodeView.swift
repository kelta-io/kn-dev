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
                DialogNode(node: node, title: dialog["title"]?.string, session: session)
            } else {
                content(node)
            }
        }
    }

    @ViewBuilder
    func content(_ node: NodeRecord) -> some View {
        if node.status != "ready" {
            NodeStatus(node: node, session: session)
        } else if node.kind == "text" {
            Text(node.text ?? "").accessibilityIdentifier(node.testId)
        } else if let key = node.key, let view = ComponentRegistry.views[key] {
            VStack(alignment: .leading, spacing: 8) {
                view.draw(node, session).nodeAccessibility(node, container: view.container)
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

/// A node the core shows as a dialog: a sheet; closing it is `$close`.
struct DialogNode: View {
    let node: NodeRecord
    let title: String?
    let session: RenderSession
    @State private var shown = true

    var body: some View {
        Color.clear.frame(width: 0, height: 0)
            .sheet(isPresented: $shown, onDismiss: { session.dispatch(node.id, "$close") }) {
                NavigationStack {
                    ScrollView {
                        NodeBody(box: session.store.box(node.id), session: session).contentOnly
                            .padding()
                    }
                    .navigationTitle(title ?? session.copy.text("blocks.view.dialog"))
                }
                .environment(\.renderSession, session)
            }
    }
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
