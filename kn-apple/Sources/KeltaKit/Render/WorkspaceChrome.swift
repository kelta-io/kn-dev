// The app chrome of a signed-in workspace (kn-dev spec p8/02 R38): a host mechanism, the same for
// every tenant; the menus' content is the manifest's. Compact: a `TabView` of the home route and
// the app menus (four tabs at most, the rest under More), each tab its own `NavigationStack`.
// Medium or expanded: a `NavigationSplitView` with the menus in the sidebar. The home route is the
// first screen. A core `navigate` opens its route in the current column.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// One destination of the chrome: a route, its params and its page query, as the core opens it.
public struct ChromeRoute: Hashable, Sendable, Identifiable {
    public var route: String
    public var params: [String: String]
    public var query: [String: String]
    public var title: String

    public var id: String {
        let pairs = { (values: [String: String]) in values.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }.joined(separator: "&") }
        return query.isEmpty ? "\(route)?\(pairs(params))" : "\(route)?\(pairs(params))#\(pairs(query))"
    }

    public var target: JSONValue {
        var open: [String: JSONValue] = ["route": .string(route), "params": .object(params.mapValues(JSONValue.string))]
        if !query.isEmpty { open["query"] = .object(query.mapValues(JSONValue.string)) }
        return .object(open)
    }

    public init(route: String, params: [String: String] = [:], query: [String: String] = [:], title: String) {
        self.route = route
        self.params = params
        self.query = query
        self.title = title
    }

    init?(_ entry: MenuEntry) {
        guard case .link(_, let label, _, let route, let params) = entry else { return nil }
        self.init(route: route, params: params, title: label)
    }

    /// What the screen opens for this route (`WorkspaceManifest.routeOpens`); the core's `route`
    /// target when the manifest has no row for it.
    public func opens(_ manifest: WorkspaceManifest?) -> [RouteOpen] {
        let opens = manifest?.routeOpens(route: route, params: params, query: query) ?? []
        return opens.isEmpty ? [RouteOpen(target: target)] : opens
    }
}

/// The tabs of a compact window: home, then the app menus, at most four before More (R38).
public enum ChromeTabs {
    public static let limit = 4

    public struct Tab: Identifiable, Equatable {
        public var id: String
        public var title: String
        public var icon: String?
        /// The home route, or nil for a menu tab (its links are listed).
        public var home: ChromeRoute?
        public var menu: AppMenu?
    }

    /// The tabs shown, and the menus under More.
    public static func of(_ manifest: WorkspaceManifest, homeTitle: String) -> (tabs: [Tab], more: [AppMenu]) {
        var tabs: [Tab] = []
        if let home = manifest.home {
            tabs.append(Tab(id: "$home", title: homeTitle, icon: "house", home: ChromeRoute(route: home, title: homeTitle)))
        }
        var menus = manifest.appMenus
        let room = limit - tabs.count
        // With more menus than room, the last tab is More.
        let shown = menus.count > room ? max(0, room - 1) : room
        for menu in menus.prefix(shown) {
            tabs.append(Tab(id: menu.name, title: menu.displayName, icon: menu.icon, home: nil, menu: menu))
        }
        menus.removeFirst(min(shown, menus.count))
        return (tabs, menus)
    }
}

public struct WorkspaceChrome<UserMenu: View>: View {
    @Bindable public var session: WorkspaceSession
    let homeTitle: String
    let moreTitle: String
    let userMenu: UserMenu
    @State private var size: ContainerSizeClass = .compact
    @State private var selection: ChromeRoute?
    @State private var paths: [String: [ChromeRoute]] = [:]
    @State private var tab: String = "$home"
    /// The routes Back left, per column, for Forward (R39).
    @State private var ahead: [String: [ChromeRoute]] = [:]
    @State private var detail: [ChromeRoute] = []
    /// Refresh (⌘R) reopens the screen's session, so its sources are read again.
    @State private var refreshes = 0
    /// Each open page's parameters (kn-dev spec p11/02 R29).
    @State private var parameters = PageParametersBook()

    public init(session: WorkspaceSession, homeTitle: String, moreTitle: String, @ViewBuilder userMenu: () -> UserMenu) {
        self.session = session
        self.homeTitle = homeTitle
        self.moreTitle = moreTitle
        self.userMenu = userMenu()
    }

    public var body: some View {
        Group {
            if let manifest = session.manifest, let runtime = session.runtime {
                if size == .compact {
                    tabs(manifest, runtime)
                } else {
                    split(manifest, runtime)
                }
            } else {
                ProgressView()
            }
        }
        .onContainerSizeClassChange { size = $0 }
        .focusedSceneValue(\.chromeCommands, commands)
        .onChange(of: held) { _, ids in parameters.keep(ids) }
        .onChange(of: session.navigation?.route) { _, route in
            guard let route else { return }
            let next = ChromeRoute(route: route.route, params: route.params, query: route.query, title: "")
            parameters.visit(next.id, query: next.query)
            if size == .compact {
                paths[tab, default: []].append(next)
                ahead[tab] = []
            } else if session.navigation?.replace == true {
                selection = next
                detail = []
            } else {
                detail.append(next)
                ahead["$detail"] = []
            }
            session.navigation = nil
        }
        .modifier(ConfirmDialog(session: session, active: session.sheets == 0))
        .environment(\.confirmHost, session)
    }

    private var copy: RendererCopy {
        RendererCopy(server: session.messages)
    }

    private func screen(_ route: ChromeRoute, _ runtime: CoreRuntime) -> some View {
        CoreScreen(
            runtime: runtime, opens: route.opens(session.manifest), copy: copy,
            link: session.webURL(route: route.route, params: route.params),
            parameters: parameters.page(route.id, query: route.query)
        )
        .id("\(route.id)#\(refreshes)")
        .navigationTitle(route.title)
    }

    private var home: ChromeRoute? {
        session.manifest?.home.map { ChromeRoute(route: $0, title: homeTitle) }
    }

    /// The page in front: the top of the current column.
    private var front: ChromeRoute? {
        size == .compact ? paths[tab]?.last ?? (tab == "$home" ? home : nil) : detail.last ?? selection ?? home
    }

    /// The pages the chrome still holds, Forward's included.
    private var held: Set<String> {
        let columns = paths.values.flatMap(\.self) + ahead.values.flatMap(\.self) + detail
        return Set((columns + [selection, home].compactMap(\.self)).map(\.id))
    }

    // MARK: Compact

    private func tabs(_ manifest: WorkspaceManifest, _ runtime: CoreRuntime) -> some View {
        let (tabs, more) = ChromeTabs.of(manifest, homeTitle: homeTitle)
        return TabView(selection: $tab) {
            ForEach(tabs) { item in
                SwiftUI.Tab(value: item.id) {
                    stack(item.id, runtime) {
                        if let home = item.home {
                            screen(home, runtime)
                        } else if let menu = item.menu {
                            MenuList(entries: menu.items, title: menu.displayName)
                        }
                    }
                } label: {
                    Label { Text(item.title) } icon: { IconView.image(item.icon ?? "layout-grid") }
                }
                .accessibilityIdentifier("nav-tab-\(item.id)")
            }
            if !more.isEmpty {
                SwiftUI.Tab(moreTitle, systemImage: "ellipsis", value: "$more") {
                    stack("$more", runtime) {
                        List {
                            ForEach(more) { menu in
                                Section(menu.displayName) { MenuRows(entries: menu.items) }
                            }
                        }
                        .navigationTitle(moreTitle)
                    }
                }
                .accessibilityIdentifier("nav-tab-more")
            }
        }
    }

    private func stack<Content: View>(_ id: String, _ runtime: CoreRuntime, @ViewBuilder _ content: () -> Content) -> some View {
        NavigationStack(path: Binding(get: { paths[id] ?? [] }, set: { paths[id] = $0 })) {
            content()
                .navigationDestination(for: ChromeRoute.self) { screen($0, runtime) }
                .toolbar {
                    ToolbarItem(placement: .automatic) { BarButtons(session: session) }
                    ToolbarItem(placement: .automatic) { userMenu }
                }
        }
    }

    // MARK: Medium and expanded

    private func split(_ manifest: WorkspaceManifest, _ runtime: CoreRuntime) -> some View {
        let home = manifest.home.map { ChromeRoute(route: $0, title: homeTitle) }
        return NavigationSplitView {
            List(selection: $selection) {
                if let home {
                    NavigationLink(value: home) { Label(homeTitle, systemImage: "house") }
                        .accessibilityIdentifier("nav-home")
                }
                ForEach(manifest.appMenus) { menu in
                    Section(menu.displayName) { MenuRows(entries: menu.items) }
                }
            }
            .navigationTitle(session.workspace.slug)
        } detail: {
            NavigationStack(path: $detail) {
                Group {
                    if let route = selection ?? home {
                        screen(route, runtime)
                    } else {
                        ContentUnavailableView(session.workspace.slug, systemImage: "square.grid.2x2")
                    }
                }
                .navigationDestination(for: ChromeRoute.self) { screen($0, runtime) }
            }
            .toolbar {
                    ToolbarItem(placement: .automatic) { BarButtons(session: session) }
                    ToolbarItem(placement: .automatic) { userMenu }
                }
        }
    }

    // MARK: Commands (R39)

    private var commands: ChromeCommands {
        let compact = size == .compact
        let column = compact ? tab : "$detail"
        let path = compact ? paths[tab] ?? [] : detail
        let menus = session.manifest?.appMenus ?? []
        // A report's own choices come first: Back undoes the last one, then leaves the page.
        let page = front.map { parameters.page($0.id, query: $0.query) }
        return ChromeCommands(
            refresh: { refreshes += 1 },
            home: {
                if compact {
                    tab = "$home"
                    paths["$home"] = []
                } else {
                    selection = nil
                    detail = []
                }
            },
            back: page?.canGoBack == true ? { page?.back() } : path.isEmpty ? nil : {
                if compact {
                    if let last = paths[tab]?.popLast() { ahead[column, default: []].append(last) }
                } else if let last = detail.popLast() {
                    ahead[column, default: []].append(last)
                }
            },
            forward: page?.canGoForward == true ? { page?.forward() } : (ahead[column] ?? []).isEmpty ? nil : {
                guard let next = ahead[column]?.popLast() else { return }
                if compact { paths[tab, default: []].append(next) } else { detail.append(next) }
            },
            menus: menus.map(\.displayName),
            openMenu: { index in
                guard index < menus.count else { return }
                let menu = menus[index]
                if compact {
                    let (tabs, _) = ChromeTabs.of(session.manifest!, homeTitle: homeTitle)
                    tab = tabs.contains { $0.id == menu.name } ? menu.name : "$more"
                } else if let first = Self.firstLink(menu.items) {
                    selection = first
                    detail = []
                }
            }
        )
    }

    static func firstLink(_ entries: [MenuEntry]) -> ChromeRoute? {
        for entry in entries {
            if let route = ChromeRoute(entry) { return route }
            if case .group(_, _, _, let children) = entry, let route = firstLink(children) { return route }
        }
        return nil
    }
}

/// A menu's links, as a list screen (a compact tab).
struct MenuList: View {
    let entries: [MenuEntry]
    let title: String

    var body: some View {
        List { MenuRows(entries: entries) }.navigationTitle(title)
    }
}

/// A menu's entries as navigation rows: a link opens its route, a group is a section.
/// The `bar` region's links as toolbar buttons, with no badge (kn-dev spec p8/27 R15): a press opens
/// the link's route through the session's navigation, as the user menu's links do.
struct BarButtons: View {
    let session: WorkspaceSession

    var body: some View {
        ForEach(session.manifest?.barLinks ?? []) { entry in
            if case let .link(key, label, icon, route, params) = entry {
                Button {
                    session.navigation = (RouteRef(route: route, params: params), false)
                } label: {
                    Label { Text(label) } icon: { IconView(name: icon ?? "circle") }
                        .labelStyle(.iconOnly)
                }
                .accessibilityLabel(Text(label))
                .accessibilityIdentifier("bar-item-\(key)")
            }
        }
    }
}

struct MenuRows: View {
    let entries: [MenuEntry]

    var body: some View {
        ForEach(entries) { entry in
            switch entry {
            case .link:
                if let route = ChromeRoute(entry) {
                    NavigationLink(value: route) {
                        Label { Text(entry.label) } icon: { IconView(name: entry.icon ?? "circle") }
                    }
                    .accessibilityIdentifier("nav-link-\(entry.id)")
                }
            case .group(_, let label, _, let children):
                DisclosureGroup(label) { MenuRows(entries: children) }
                    .accessibilityIdentifier("nav-group-\(entry.id)")
            case .action:
                // Menu actions (`shell.*`) are the user menu's (R17).
                EmptyView()
            }
        }
    }
}
#endif
