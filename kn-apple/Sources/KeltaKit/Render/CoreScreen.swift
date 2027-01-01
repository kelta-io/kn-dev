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
    /// What the route opens, in order (`WorkspaceManifest.routeOpens`): a root that is not found,
    /// or fails where its entry says so, gives way to the next entry, as kn-shell's record page
    /// falls back from an assigned view to the default page to the generated detail.
    public let opens: [RouteOpen]
    public let copy: RendererCopy
    /// The page's web address, for Copy link (kn-dev spec p11/02 R40).
    let link: URL?
    /// The page's parameters, kept by the chrome; a screen of its own keeps its own.
    private let kept: PageParameters?
    @State private var own = PageParameters()
    @State private var view: OpenView?
    @State private var step = 0
    @State private var failed = false
    @State private var size: ContainerSizeClass = .compact
    @Environment(\.openRouteWindow) private var openRouteWindow

    public init(runtime: CoreRuntime, target: JSONValue, copy: RendererCopy) {
        self.init(runtime: runtime, opens: [RouteOpen(target: target)], copy: copy)
    }

    public init(runtime: CoreRuntime, opens: [RouteOpen], copy: RendererCopy, link: URL? = nil, parameters: PageParameters? = nil) {
        self.runtime = runtime
        self.opens = opens
        self.copy = copy
        self.link = link
        kept = parameters
    }

    private var parameters: PageParameters { kept ?? own }

    public var body: some View {
        let fallsBack = view.map { Self.fallsBack(root: $0.store.box("$root").record, step: step, opens: opens) } ?? false
        Group {
            if let view, !fallsBack {
                RootContent(session: rendered(view))
                    .environment(\.columnSizeClass, size)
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
        .onChange(of: fallsBack) { _, now in
            if now { next() }
        }
        .onChange(of: parameters.steps) { _, _ in
            readParameters()
        }
        .onAppear { open() }
        .onDisappear { close() }
    }

    /// Whether the root's error gives way to the next entry.
    static func fallsBack(root: NodeRecord?, step: Int, opens: [RouteOpen]) -> Bool {
        guard step + 1 < opens.count, let root, root.status == "error" else { return false }
        return root.error?["code"]?.string == "VIEW_NOT_FOUND" || opens[step].fallsBackOnFailure
    }

    private func rendered(_ view: OpenView) -> RenderSession {
        RenderSession(
            store: view.store, copy: copy, follow: runtime.follow, openHref: runtime.openHref, openWindow: openRouteWindow,
            copyLink: copyLink, nest: nest
        ) { node, name, payload in
            try? view.dispatch(node: node, name: name, payload: payload)
        }
    }

    /// A report on this page (kn-dev spec p11/07 R1): its session ends with the block that draws it.
    private func nest(_ target: JSONValue) -> NestedView? {
        guard let view = try? runtime.open(target: target, sizeClass: size.core) else { return nil }
        return NestedView(
            session: rendered(view),
            resize: { try? view.session.resize(sizeClass: $0) },
            close: { runtime.close(view) }
        )
    }

    /// Back, Forward or a link (kn-dev spec p11/02 R29): the running page takes the entry's values.
    private func readParameters() {
        guard let view, opens.indices.contains(step), let query = opens[step].target["query"]?.object else { return }
        try? runtime.routeQuery(view, parameters.placed(in: query))
    }

    private var copyLink: (@MainActor () -> Void)? {
        #if os(watchOS)
        return nil
        #else
        guard let link else { return nil }
        return { Pasteboard.copy(link.absoluteString) }
        #endif
    }

    private func open() {
        guard view == nil, opens.indices.contains(step) else { return }
        do {
            let parameters = parameters
            view = try runtime.open(
                target: parameters.placed(in: opens[step].target), sizeClass: size.core, page: true,
                onParameters: { parameters.write($0) }
            )
            failed = false
        } catch {
            failed = true
        }
    }

    private func next() {
        close()
        step += 1
        open()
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
                // Outside the identifier, which would name the bar's buttons too.
                .modifier(PinsFormActions(session: session))
            }
        } else {
            ProgressView()
                .accessibilityLabel(session.copy.text("blocks.view.loading"))
                .accessibilityIdentifier("view-loading")
        }
    }
}
