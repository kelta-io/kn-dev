// One signed-in workspace's UI core (kn-dev spec p8/02 R9–R13, p2/46 R15): the core, its FFI
// driver's effect loop on its own task, and one `TreeStore` per open view on the main actor.
// Every patch and one-way effect reaches the main actor in the order the core made them, so a
// `focus` follows the insert it names. A renderer's event returns with its patch applied, as the
// web's driver does (p2/46 R16), so no redraw shows a text field the value before the last
// keystroke. The runtime decides nothing: it carries the core's output to the stores and the ports.
import Foundation
import KeltaCore
import Observation

/// Where the core's one-way effects land (core-effect.v1). The app implements it; a test records.
@MainActor
public protocol CoreEffects: AnyObject, Sendable {
    func navigate(_ to: RouteRef, replace: Bool)
    func openExternal(_ url: URL)
    func toast(_ toast: Toast)
    func focus(node: String, field: String?)
    /// The workspace's resolved look (R30, R50), as the core resolved it.
    func applyTheme(_ resolved: JSONValue)
    /// A frame for the realtime socket (R48).
    func realtimeSend(_ frame: JSONValue)
    func signedOut()
    /// Answers the core's `confirm` (R29).
    func confirm(_ prompt: ConfirmPrompt) async -> Bool
}

public enum CoreRuntimeError: Error, Equatable {
    case notStarted
}

/// One open view: its session and the store its views observe.
@MainActor
public struct OpenView {
    public let session: ViewSession
    public let store: TreeStore
    /// Hands over what the core has answered so far.
    let deliver: @MainActor () -> Void

    public var id: String { store.session }

    /// A renderer event (`{generation, node, name, payload?}`) at the store's generation. The core
    /// handles it before `session.dispatch` returns, and its patch is in the store before this does:
    /// a patch left for the delivery loop would come after a redraw, which would put the older text
    /// back into a field and lose what was typed.
    public func dispatch(node: String, name: String, payload: JSONValue? = nil) throws {
        var event: [String: JSONValue] = ["generation": .string(store.generation), "node": .string(node), "name": .string(name)]
        if let payload { event["payload"] = payload }
        try session.dispatch(event: JSONValue.object(event).text)
        deliver()
    }
}

@MainActor @Observable
public final class CoreRuntime {
    public let core: UiCore
    @ObservationIgnored private let host: CoreHost
    @ObservationIgnored private let deliveries = DeliveryQueue()
    @ObservationIgnored private var delivering = false
    @ObservationIgnored private weak var effects: (any CoreEffects)?
    @ObservationIgnored private var tasks: [Task<Void, Never>] = []
    @ObservationIgnored private var stores: [String: TreeStore] = [:]
    /// Who keeps each open page's parameters (`PageParameters`), by session.
    @ObservationIgnored private var parameters: [String: ([String: String]) -> Void] = [:]
    @ObservationIgnored private var started = false

    /// - Parameters:
    ///   - catalog: `@kn/blocks`' compiled catalog, the one every renderer reads (R13).
    ///   - manifest: the workspace's `ui-manifest.v1` as read (R49).
    ///   - context: the host context (`slug`, `renderer`, `capabilities`, `locale`, `timeZone`, …).
    ///   - locale: the device's locale; `nil` in tests that need the core's fixture locale.
    public init(
        catalog: String,
        manifest: String,
        context: String,
        locale: AppleLocale?,
        http: any HttpPort,
        workspace: WorkspaceURL,
        clock: any ClockPort = SystemClock(),
        effects: any CoreEffects
    ) throws {
        core = try UiCore(catalog: catalog, manifest: manifest, context: context, locale: locale)
        self.effects = effects
        host = CoreHost(
            http: http, workspace: workspace, clock: clock,
            confirm: { [weak effects] prompt in await effects?.confirm(prompt) ?? false },
            deliveries: deliveries
        )
    }

    /// Attaches the host and starts the effect loop and the delivery loop.
    public func start() throws {
        guard !started else { return }
        try core.attach(host: host, sink: host)
        started = true
        let core = core
        tasks.append(Task.detached { try? await core.run() })
        let arrivals = deliveries.arrivals
        tasks.append(Task { [weak self] in
            for await _ in arrivals {
                self?.deliverWaiting()
            }
        })
    }

    /// Ends the loop: pending effects are dropped, and every store let go.
    public func stop() {
        try? core.stop()
        for task in tasks { task.cancel() }
        tasks.removeAll()
        stores.removeAll()
        parameters.removeAll()
        started = false
    }

    /// Opens a view (`target` is a `ui-route-target.v1`); its first patch is on its way. `page`: the
    /// view is the screen, not a part of one, so the core frames its content (spec p8/35 R7).
    /// `onParameters` takes a report page's chosen values each time the core writes them (kn-dev spec
    /// p11/02 R29); the target must carry a `query`, which may be empty.
    public func open(
        target: JSONValue, sizeClass: String, area: String? = nil, page: Bool = false,
        onParameters: (([String: String]) -> Void)? = nil
    ) throws -> OpenView {
        guard started else { throw CoreRuntimeError.notStarted }
        var input: [String: JSONValue] = ["target": target, "sizeClass": .string(sizeClass)]
        if let area { input["area"] = .string(area) }
        if page { input["page"] = .bool(true) }
        let session = try core.open(open: JSONValue.object(input).text)
        parameters[session.id()] = onParameters
        return OpenView(session: session, store: store(session.id()), deliver: { [weak self] in self?.deliverWaiting() })
    }

    /// The page's query changed other than by the core (Back, Forward): `view` reads it again.
    public func routeQuery(_ view: OpenView, _ query: [String: JSONValue]) throws {
        try send(["kind": "routeQuery", "session": .string(view.id), "query": .object(query)])
    }

    /// Closes a view: its reads are cancelled, its watch ends, and its store is let go.
    public func close(_ view: OpenView) {
        try? view.session.close()
        stores[view.id] = nil
        parameters[view.id] = nil
    }

    /// A `manifest`, `context`, `messages` or `realtime` input.
    public func send(_ input: JSONValue) throws {
        guard started else { throw CoreRuntimeError.notStarted }
        try core.send(input: input.text)
    }

    /// The store of `session`, made on first ask: a patch may arrive before `open` returns.
    public func store(_ session: String) -> TreeStore {
        if let store = stores[session] { return store }
        let store = TreeStore(session: session)
        stores[session] = store
        return store
    }

    /// Hands over every waiting delivery, in order. A delivery that itself sends an event leaves the
    /// answer to this same loop, so nothing overtakes what came before it.
    private func deliverWaiting() {
        guard started, !delivering else { return }
        delivering = true
        defer { delivering = false }
        while case let waiting = deliveries.take(), !waiting.isEmpty {
            for delivery in waiting { deliver(delivery) }
        }
    }

    private func deliver(_ delivery: CoreDelivery) {
        switch delivery {
        case .patch(let patch):
            guard let session = patch["session"]?.string else { return }
            // A patch the store cannot apply is the core's bug; the next whole replace mends it.
            _ = try? store(session).apply(patch)
        case .effect(let effect):
            perform(effect)
        }
    }

    /// A link the user followed in a node (a model's `{route, params}`, R27): the same as the
    /// core's `navigate`.
    /// A web path of this workspace (`/{slug}/…`) as a route (R50): the manifest's route table
    /// through the core, the same matching as kn-shell's router. `nil` when no route matches.
    public func match(path: String) -> RouteRef? {
        guard let text = try? core.matchRoute(path: path), let value = try? JSONValue.parse(text),
              let route = value["route"]?.string
        else { return nil }
        let params = (value["params"]?.object ?? [:]).compactMapValues(\.string)
        return RouteRef(route: route, params: params)
    }

    public func follow(_ link: JSONValue) {
        perform(["kind": "navigate", "route": link["route"] ?? .null, "params": link["params"] ?? [:], "query": link["query"] ?? [:]])
    }

    /// An `href` the user followed (a phone, an email, a web URL), after R28's checks.
    public func openHref(_ href: String) {
        perform(["kind": "openExternal", "url": .string(href)])
    }

    func perform(_ effect: JSONValue) {
        guard let effects else { return }
        switch effect["kind"]?.string {
        case "navigate":
            guard let route = effect["route"]?.string else { return }
            let params = (effect["params"]?.object ?? [:]).compactMapValues(\.string)
            let query = (effect["query"]?.object ?? [:]).compactMapValues(\.string)
            effects.navigate(RouteRef(route: route, params: params, query: query), replace: effect["replace"]?.bool ?? false)
        case "openExternal":
            if let url = CoreHost.externalAllowed(effect["url"]?.string ?? "") { effects.openExternal(url) }
        case "toast":
            let severity = ToastSeverity(rawValue: effect["severity"]?.string ?? "") ?? .info
            effects.toast(Toast(message: effect["text"]?.string ?? "", severity: severity))
        case "focus":
            guard let node = effect["node"]?.string else { return }
            effects.focus(node: node, field: effect["field"]?.string)
        case "theme.apply":
            effects.applyTheme(effect["resolved"] ?? .null)
        case "realtime.send":
            effects.realtimeSend(effect["frame"] ?? .null)
        case "signedOut":
            effects.signedOut()
        case "routeQuery" where effect["history"]?.string == "parameters":
            guard let session = effect["session"]?.string else { return }
            parameters[session]?((effect["query"]?.object ?? [:]).compactMapValues(\.string))
        default:
            // `inert` and `recordAction` reach no host view before the records slice (PR 2), and a
            // list's or a drawer's `routeQuery` (kn-dev spec p8/34 R2) has no address bar here: it
            // keeps its state.
            break
        }
    }
}
