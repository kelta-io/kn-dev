// One route or view as a screen (kn-dev spec p8/02 R9, R12, R37): it opens a core session for its
// target when it appears, tells the core its size class, and closes the session when it goes, so
// its reads are cancelled. The root's status is the page: loading, not found, the view's error
// with Retry, or the view's nodes.
import SwiftUI

extension ContainerSizeClass {
    /// The core's size class (p2/46 R39).
    public var core: String {
        switch self {
        case .compact: "compact"
        case .medium: "regular"
        case .expanded: "wide"
        }
    }
}

public struct CoreScreen: View {
    public let runtime: CoreRuntime
    public let target: JSONValue
    public let copy: RendererCopy
    @State private var view: OpenView?
    @State private var failed = false
    @State private var size: ContainerSizeClass = .compact
    @Environment(\.openRouteWindow) private var openRouteWindow

    public init(runtime: CoreRuntime, target: JSONValue, copy: RendererCopy) {
        self.runtime = runtime
        self.target = target
        self.copy = copy
    }

    public var body: some View {
        Group {
            if let view {
                RootContent(session: RenderSession(
                    store: view.store, copy: copy, follow: runtime.follow, openHref: runtime.openHref, openWindow: openRouteWindow
                ) { node, name, payload in
                    try? view.dispatch(node: node, name: name, payload: payload)
                })
            } else if failed {
                ErrorNotice(testId: "view-error", title: copy.text("blocks.view.error"), retry: { open() }, copy: copy)
            } else {
                ProgressView().accessibilityLabel(copy.text("blocks.view.loading"))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .onContainerSizeClassChange { next in
            size = next
            try? view?.session.resize(sizeClass: next.core)
        }
        .onAppear { open() }
        .onDisappear { close() }
    }

    private func open() {
        guard view == nil else { return }
        do {
            view = try runtime.open(target: target, sizeClass: size.core)
            failed = false
        } catch {
            failed = true
        }
    }

    private func close() {
        if let view { runtime.close(view) }
        view = nil
    }
}

/// The root of one open view: its status, else its control errors and its nodes, scrolled.
public struct RootContent: View {
    public let session: RenderSession

    public init(session: RenderSession) {
        self.session = session
    }

    public var body: some View {
        RootBody(box: session.store.box("$root"), session: session)
            .environment(\.renderSession, session)
    }
}

struct RootBody: View {
    let box: NodeBox
    let session: RenderSession

    var body: some View {
        if let root = box.record, root.status != "pending" {
            if root.status == "error" {
                if root.error?["code"]?.string == "VIEW_NOT_FOUND" {
                    ContentUnavailableView(session.copy.text("blocks.view.notFound"), systemImage: "questionmark.folder")
                        .accessibilityIdentifier("view-not-found")
                } else {
                    ErrorNotice(
                        testId: "view-error",
                        title: session.copy.text("blocks.view.error"),
                        retry: root.error?["retryable"]?.bool == true ? { session.dispatch("$root", "$retry") } : nil,
                        copy: session.copy
                    )
                    .padding()
                }
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        ForEach(root.model?["controlErrors"]?.array?.compactMap(\.string) ?? [], id: \.self) { name in
                            ErrorNotice(
                                testId: "view-control-\(name)-error",
                                title: session.copy.text("blocks.view.controlError"),
                                retry: { session.dispatch("$root", "$retry", ["source": .string(name)]) },
                                copy: session.copy
                            )
                        }
                        ForEach(root.children(), id: \.self) { NodeView(id: $0) }
                    }
                    .padding()
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityIdentifier("view-runtime")
            }
        } else {
            ProgressView()
                .accessibilityLabel(session.copy.text("blocks.view.loading"))
                .accessibilityIdentifier("view-loading")
        }
    }
}
