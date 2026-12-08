// The workspace's manifest as the app reads it (kn-dev spec p8/02 R38, R49; p2/33): the
// `GET /api/ui/manifest` document goes to the core whole, with the caller's client settings as
// its `settings` (as the web installs it), and the chrome reads only the app menus and the home
// route from it. The menus are data: the chrome draws whatever the manifest holds.
import Foundation

/// One menu entry of `ui-menu-items.v1`, as the manifest serves it (sources expanded, labels filled).
public indirect enum MenuEntry: Sendable, Equatable, Identifiable {
    case link(key: String, label: String, icon: String?, route: String, params: [String: String])
    case group(key: String, label: String, icon: String?, children: [MenuEntry])
    case action(key: String, label: String, icon: String?, action: String)

    public var id: String {
        switch self {
        case .link(let key, _, _, _, _), .group(let key, _, _, _), .action(let key, _, _, _): key
        }
    }

    public var label: String {
        switch self {
        case .link(_, let label, _, _, _), .group(_, let label, _, _), .action(_, let label, _, _): label
        }
    }

    public var icon: String? {
        switch self {
        case .link(_, _, let icon, _, _), .group(_, _, let icon, _), .action(_, _, let icon, _): icon
        }
    }

    /// The core's `open` target of a link.
    public var target: JSONValue? {
        guard case .link(_, _, _, let route, let params) = self else { return nil }
        return ["route": .string(route), "params": .object(params.mapValues(JSONValue.string))]
    }

    /// Every link of this entry, a group's children in order.
    public var links: [MenuEntry] {
        switch self {
        case .link: [self]
        case .group(_, _, _, let children): children.flatMap(\.links)
        case .action: []
        }
    }

    init?(_ item: JSONValue) {
        guard let key = item["key"]?.string else { return nil }
        let icon = item["icon"]?.string
        if let route = item["route"]?.string {
            let params = (item["params"]?.object ?? [:]).compactMapValues(\.string)
            self = .link(key: key, label: item["label"]?.string ?? route, icon: icon, route: route, params: params)
        } else if let children = item["children"]?.array {
            self = .group(key: key, label: item["label"]?.string ?? key, icon: icon, children: children.compactMap(MenuEntry.init))
        } else if let action = item["action"]?.string {
            self = .action(key: key, label: item["label"]?.string ?? action, icon: icon, action: action)
        } else {
            return nil
        }
    }
}

/// One `ui-menus` row of the manifest.
public struct AppMenu: Sendable, Equatable, Identifiable {
    public var name: String
    public var displayName: String
    public var icon: String?
    public var region: String?
    public var sortOrder: Int
    public var items: [MenuEntry]

    public var id: String { name }
}

/// One watch view of the manifest (spec p8/02 W3): a `ui-views` row of `formFactor: watch`.
public struct WatchViewEntry: Sendable, Equatable, Identifiable {
    public var name: String
    public var title: String
    public var id: String { name }

    /// The core's route target for the view (`ui-route-target.v1`, kind `view`).
    public var target: JSONValue { ["kind": "view", "ref": .string(name)] }

    public init(name: String, title: String) {
        self.name = name
        self.title = title
    }
}

/// What the app holds of one workspace's reads, in memory only (R49).
public struct WorkspaceManifest: Sendable, Equatable {
    /// The document for the core's `manifest` input (the read, with `settings`).
    public var document: JSONValue
    public var version: String
    public var home: String?
    /// The menus of the `app` region, by `sortOrder`, then name.
    public var appMenus: [AppMenu]
    /// The personal menu's (`user` region, or none) items, for the user menu.
    public var userMenus: [AppMenu]
    public var settings: [String: JSONValue]
    /// Each route's path by its name (`ui-routes` of `included`).
    public var routePaths: [String: String]
    /// Each route's `target` (`ui-route-target.v1`) by its name.
    public var routeTargets: [String: JSONValue]
    /// The caller's watch views (`watchViews`, spec p8/02 W3): the watch's home lists them.
    public var watchViews: [WatchViewEntry]

    /// Reads a `GET /api/ui/manifest` document; `settings` are the caller's effective client
    /// settings (`GET /api/me/settings`, by key).
    public init?(document: JSONValue, settings: [String: JSONValue]) {
        guard let data = document["data"], data["type"]?.string == "ui-manifests",
              var attributes = data["attributes"]?.object,
              let version = attributes["version"]?.string
        else { return nil }
        attributes["settings"] = .object(settings)
        var installed = document.object ?? [:]
        var resource = data.object ?? [:]
        resource["attributes"] = .object(attributes)
        installed["data"] = .object(resource)
        self.document = .object(installed)
        self.version = version
        self.home = attributes["home"]?.string
        self.settings = settings
        let menus = (document["included"]?.array ?? []).compactMap { resource -> AppMenu? in
            guard resource["type"]?.string == "ui-menus", let a = resource["attributes"], let name = a["name"]?.string else {
                return nil
            }
            return AppMenu(
                name: name,
                displayName: a["displayName"]?.string ?? name,
                icon: a["icon"]?.string,
                region: a["region"]?.string,
                sortOrder: Int(a["sortOrder"]?.number ?? 0),
                items: (a["items"]?.array ?? []).compactMap(MenuEntry.init)
            )
        }
        .sorted { ($0.sortOrder, $0.name) < ($1.sortOrder, $1.name) }
        var paths: [String: String] = [:]
        var targets: [String: JSONValue] = [:]
        for resource in document["included"]?.array ?? [] where resource["type"]?.string == "ui-routes" {
            guard let name = resource["attributes"]?["name"]?.string else { continue }
            if let path = resource["attributes"]?["path"]?.string { paths[name] = path }
            if let target = resource["attributes"]?["target"], target.object != nil { targets[name] = target }
        }
        routePaths = paths
        routeTargets = targets
        watchViews = (attributes["watchViews"]?.array ?? []).compactMap { item in
            guard let name = item["name"]?.string else { return nil }
            return WatchViewEntry(name: name, title: item["title"]?.string ?? name)
        }
        appMenus = menus.filter { $0.region == "app" }
        userMenus = menus.filter { $0.region == "user" || $0.region == nil }
    }

    /// The core's `open` target of a route (p2/46 R37), as kn-shell's router builds it from the
    /// row: a `component` row is `{component: {key, props}, params}` with the row's `params` as
    /// the props (their `$route` bindings are the core's), a `view` row `{view, params}` with its
    /// literal string params under the route's own, and a `redirect` row its target route's (a
    /// few hops at most). Nil for an unknown route, an `external` row or any other kind. A link's
    /// `query` (kn-dev spec p2/34 R9) rides along as the target's `query`: a views-mode
    /// `kn.record-list` reads its URL state from it.
    public func coreTarget(route: String, params: [String: String], query: [String: String] = [:]) -> JSONValue? {
        var name = route
        for _ in 0 ..< 4 {
            guard let target = routeTargets[name], let ref = target["ref"]?.string, !ref.isEmpty else { return nil }
            let routeParams = JSONValue.object(params.mapValues(JSONValue.string))
            let pageQuery: [String: JSONValue] = query.isEmpty ? [:] : ["query": .object(query.mapValues(JSONValue.string))]
            switch target["kind"]?.string {
            case "component":
                var open: [String: JSONValue] = ["component": ["key": .string(ref), "props": .object(target["params"]?.object ?? [:])], "params": routeParams]
                open.merge(pageQuery) { own, _ in own }
                return .object(open)
            case "view":
                var literal = (target["params"]?.object ?? [:]).compactMapValues { value -> JSONValue? in
                    if let text = value.string { return .string(text) }
                    if let flag = value.bool { return .string(flag ? "true" : "false") }
                    return nil
                }
                literal.merge(params.mapValues(JSONValue.string)) { _, own in own }
                var open: [String: JSONValue] = ["view": .string(ref), "params": .object(literal)]
                open.merge(pageQuery) { own, _ in own }
                return .object(open)
            case "redirect":
                name = ref
            default:
                return nil
            }
        }
        return nil
    }

    /// The caller's client settings from a `GET /api/me/settings` page: `value` by `key`.
    public static func settings(_ page: JSONValue) -> [String: JSONValue] {
        var settings: [String: JSONValue] = [:]
        for resource in page["data"]?.array ?? [] {
            guard let key = resource["attributes"]?["key"]?.string ?? resource["id"]?.string else { continue }
            settings[key] = resource["attributes"]?["value"] ?? .null
        }
        return settings
    }

    /// The message texts of a `GET /api/ui/messages` document, for the core's `messages` input.
    public static func messages(_ document: JSONValue) -> JSONValue? {
        guard document["data"]?["type"]?.string == "ui-message-catalogs",
              let messages = document["data"]?["attributes"]?["messages"], messages.object != nil
        else { return nil }
        return messages
    }
}
