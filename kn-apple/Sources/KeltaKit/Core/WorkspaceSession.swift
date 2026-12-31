// One signed-in workspace (kn-dev spec p8/02 R9, R38, R48, R49): the reads the app needs before a
// page (the manifest, the caller's client settings, the message catalog), the UI core over them,
// the realtime socket, and the state the chrome observes. The manifest is read at sign-in, on
// `manifest.changed` and when the app returns to the foreground after more than 5 minutes; it is
// kept in memory only. The core's one-way effects land here, and the chrome draws them.
import Foundation
import Observation

/// The catalog every renderer reads (R13): `@kn/blocks`' and the shell's compiled descriptors,
/// bundled from the checkout by symlink, so one commit is one catalog.
public enum CoreCatalog {
    public static func bundled() throws -> String {
        var entries: [JSONValue] = []
        for name in ["catalog-blocks", "catalog-shell"] {
            guard let url = Bundle.module.url(forResource: name, withExtension: "json") else { continue }
            entries += try JSONValue.parse(data: Data(contentsOf: url)).array ?? []
        }
        return JSONValue.array(entries).text
    }
}

public enum WorkspaceSessionError: Error, Equatable {
    case read(String, Int?)
    case notAManifest
}

/// A confirm the core asked for, until the user answers it.
public struct PendingConfirm: Identifiable {
    public let id = UUID()
    public let prompt: ConfirmPrompt
    let answer: CheckedContinuation<Bool, Never>
}

@MainActor @Observable
public final class WorkspaceSession: CoreEffects {
    public let workspace: WorkspaceURL
    public private(set) var manifest: WorkspaceManifest?
    public private(set) var runtime: CoreRuntime?
    /// The route the core asked for (`navigate`), until the chrome takes it.
    public var navigation: (route: RouteRef, replace: Bool)?
    public var confirming: PendingConfirm?
    /// The sheets drawn over the chrome: the confirm question is asked by the top one (p8/28 R8).
    public var sheets = 0
    public private(set) var theme: JSONValue?
    public private(set) var focusRequest: (node: String, field: String?)?
    /// The workspace's message catalog, which overrides the renderer's own copy (R36).
    public private(set) var messages: [String: JSONValue] = [:]
    /// The caller's density (`shell.density`, the roaming setting `ui.density`, R30).
    public private(set) var density: Density = .normal
    /// A universal link waiting for the core (R50): opened once the workspace is read.
    @ObservationIgnored private var pendingLink: URL?

    @ObservationIgnored private let http: any HttpPort
    @ObservationIgnored private let auth: any AuthPort
    @ObservationIgnored private let clock: any ClockPort
    /// The host locale: the device's until `start` reads the principal's (kn-dev spec p8/14 R29).
    @ObservationIgnored private var locale: AppleLocale?
    /// The locale the core formats in, for tests.
    var hostLocale: AppleLocale? { locale }
    /// The context the running core was made with, for tests.
    @ObservationIgnored private(set) var hostContext: JSONValue?
    @ObservationIgnored private let catalog: () throws -> String
    @ObservationIgnored private let transport: any RealtimeTransport
    @ObservationIgnored private let toasts: ToastCenter
    @ObservationIgnored private let openURL: @MainActor (URL) -> Void
    @ObservationIgnored private let onSignedOut: @MainActor () -> Void
    @ObservationIgnored private var socket: RealtimeSocket?
    @ObservationIgnored private var readAt: Date?
    @ObservationIgnored private var reading: Task<Void, Never>?

    /// The renderer id the core projects for (`apple`, or `watch` on the wrist, spec p8/02 W1):
    /// a key whose descriptor lacks it draws the unsupported placeholder (R13).
    @ObservationIgnored private let renderer: String

    /// The foreground re-read's age (R49).
    public static let staleAfter: TimeInterval = 5 * 60
    static let maxSettingsPages = 20

    public init(
        workspace: WorkspaceURL,
        http: any HttpPort,
        auth: any AuthPort,
        clock: any ClockPort = SystemClock(),
        locale: AppleLocale? = AppleLocale(),
        catalog: @escaping () throws -> String = CoreCatalog.bundled,
        transport: any RealtimeTransport = URLSessionRealtime(),
        toasts: ToastCenter,
        renderer: String = "apple",
        openURL: @escaping @MainActor (URL) -> Void,
        onSignedOut: @escaping @MainActor () -> Void
    ) {
        self.renderer = renderer
        self.workspace = workspace
        self.http = http
        self.auth = auth
        self.clock = clock
        self.locale = locale
        self.catalog = catalog
        self.transport = transport
        self.toasts = toasts
        self.openURL = openURL
        self.onSignedOut = onSignedOut
    }

    /// Reads the workspace, starts its core and opens the socket.
    public func start() async throws {
        let manifest = try await readManifest()
        let messages = try? await get("/api/ui/messages")
        // R29: the principal's locale wins over the device's; none (or no answer) keeps the device's.
        if let device = locale, device.followsDevice {
            locale = device.principal((try? await get("/api/me"))?["data"]?["attributes"]?["locale"]?.string)
        }
        self.manifest = manifest
        density = manifest.settings["ui.density"]?.string.flatMap(Density.init(rawValue:)) ?? .normal
        readAt = clock.now()
        let context = context(manifest)
        hostContext = context
        let runtime = try CoreRuntime(
            catalog: try catalog(),
            manifest: manifest.document.text,
            context: context.text,
            locale: locale,
            http: http,
            workspace: workspace,
            clock: clock,
            effects: self
        )
        try runtime.start()
        // The bundled copy, the workspace's catalog over it (R36), as kn-shell sends the core.
        self.messages = messages.flatMap(WorkspaceManifest.messages)?.object ?? [:]
        let catalog = RendererCopy.bundled.merging(self.messages) { _, workspace in workspace }
        try? runtime.send(["kind": "messages", "messages": .object(catalog)])
        self.runtime = runtime
        if let link = pendingLink {
            pendingLink = nil
            open(link: link)
        }
        let socket = RealtimeSocket(workspace: workspace, auth: auth, transport: transport) { [weak self] frame in
            self?.heard(frame)
        }
        self.socket = socket
        socket.resume()
    }

    /// Ends the workspace: the socket closes and the core stops.
    public func stop() {
        socket?.suspend()
        socket = nil
        runtime?.stop()
        runtime = nil
        reading?.cancel()
    }

    /// A switch of assignment bound the session elsewhere (kn-dev spec p9/13 R20): the core and
    /// its view sessions close, the socket closes, then the workspace is read again under the new
    /// token (the manifest, the settings, `/api/me`), a new core starts, its socket connects with
    /// the new token, and the home route opens.
    public func restart() async throws {
        stop()
        reading = nil
        manifest = nil
        navigation = nil
        confirming?.answer.resume(returning: false)
        confirming = nil
        try await start()
        if let home = manifest?.home { navigate(RouteRef(route: home), replace: true) }
    }

    /// The user menu's switcher (kn-dev spec p9/13 R21, R23), read each time the menu opens: the
    /// caller's live assignments in served order and the active one (`/api/me`'s
    /// `orgAssignment`), bounded by `ui.org-switcher.menu-items`. `nil` when either read fails.
    public func readAssignments() async -> AssignmentMenu? {
        async let listed = try? get("/api/me/org-assignments?include=orgNode,profile")
        async let me = try? get("/api/me")
        guard let listed = await listed, let me = await me else { return nil }
        let active = me["data"]?["relationships"]?["orgAssignment"]?["data"]?["id"]?.string
        return AssignmentMenu(all: OrgAssignmentChoice.list(listed), active: active, setting: manifest?.settings["ui.org-switcher.menu-items"])
    }

    /// The app came to the foreground: the socket reopens, and a manifest older than 5 minutes is read again.
    public func foreground() {
        socket?.resume()
        if let readAt, clock.now().timeIntervalSince(readAt) > Self.staleAfter { reloadManifest() }
    }

    /// The app went to the background: the socket closes.
    public func background() {
        socket?.suspend()
    }

    /// Reads the manifest again (single flight); a changed version reaches the core and the chrome.
    public func reloadManifest() {
        guard reading == nil else { return }
        reading = Task { [weak self] in
            guard let self else { return }
            defer { self.reading = nil }
            guard let next = try? await self.readManifest() else { return }
            self.readAt = self.clock.now()
            guard next.version != self.manifest?.version else { return }
            self.manifest = next
            try? self.runtime?.send(["kind": "manifest", "document": next.document])
        }
    }

    /// `shell.density`: the choice shows at once and roams as the caller's own `ui.density`
    /// value (p2/23 C6: create it, or on a `409` `CONFLICT` change the stored one named in
    /// `meta.id`; last write wins).
    public func chooseDensity(_ next: Density) {
        density = next
        Task { try? await self.writeOwnSetting("ui.density", .string(next.rawValue)) }
    }

    /// `shell.api-tokens` (R17): the web page of personal tokens, an admin-like job (§4), opened
    /// in the browser; none when the manifest has no such route.
    public var apiTokensURL: URL? {
        guard let path = manifest?.routePaths["core.account.tokens"], !path.contains(":") else { return nil }
        return workspace.url(path: "/\(workspace.slug)\(path)")
    }

    /// The web address of a route, with no query (kn-dev spec p11/02 R40): what Copy link copies.
    /// Nil when the manifest has no such route, or a param of its path has no value.
    public func webURL(route: String, params: [String: String]) -> URL? {
        guard let pattern = manifest?.routePaths[route] else { return nil }
        let unreserved = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~")
        var segments: [String] = []
        for segment in pattern.split(separator: "/", omittingEmptySubsequences: false) {
            guard !segment.contains("*") else { return nil }
            guard segment.hasPrefix(":") else {
                segments.append(String(segment))
                continue
            }
            guard let value = params[String(segment.dropFirst())], !value.isEmpty,
                  let escaped = value.addingPercentEncoding(withAllowedCharacters: unreserved)
            else { return nil }
            segments.append(escaped)
        }
        let path = segments.joined(separator: "/")
        return WorkspaceURL.hasOddPathSyntax(path) ? nil : workspace.url(path: "/\(workspace.slug)\(path)")
    }

    func writeOwnSetting(_ key: String, _ value: JSONValue) async throws {
        let path = "/api/me/setting-values"
        let create: JSONValue = ["data": ["type": "setting-values", "attributes": ["key": .string(key), "value": value]]]
        let created = try await send("POST", path, create)
        guard created.status == 409 else { return }
        let document = try? JSONValue.parse(data: created.body)
        guard let error = document?["errors"]?[0], error["code"]?.string == "CONFLICT",
              let id = error["meta"]?["id"]?.string, !id.isEmpty,
              let escaped = id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed.subtracting(["/"]))
        else { return }
        let update: JSONValue = ["data": ["type": "setting-values", "id": .string(id), "attributes": ["value": value]]]
        _ = try await send("PATCH", "\(path)/\(escaped)", update)
    }

    private func send(_ method: String, _ path: String, _ body: JSONValue) async throws -> HttpResponse {
        guard let url = URL(string: "\(workspace.origin)/\(workspace.slug)\(path)") else {
            throw WorkspaceSessionError.read(path, nil)
        }
        do {
            return try await http.send(HttpRequest(
                method: method, url: url, headers: ["Content-Type": "application/vnd.api+json"], body: body.data, timeoutMs: 30_000
            ))
        } catch {
            throw WorkspaceSessionError.read(path, nil)
        }
    }

    /// Waits for a running re-read, for tests.
    func settled() async {
        await reading?.value
    }

    private func heard(_ frame: JSONValue) {
        if frame["type"]?.string == "manifest.changed" { reloadManifest() }
        try? runtime?.send(["kind": "realtime", "frame": frame])
    }

    /// The core's host context (p2/46 R11): the caller's locale (the principal's, else the
    /// device's, kn-dev spec p8/14 R29) and zone, the renderer, the slug.
    private func context(_ manifest: WorkspaceManifest) -> JSONValue {
        let weekStart = manifest.settings["calendar.week-start"]?.number ?? 1
        return [
            "now": .string(clock.now().formatted(Date.ISO8601FormatStyle(includingFractionalSeconds: true))),
            "timeZone": .string(clock.deviceTimeZone()),
            "locale": .string((locale?.locale ?? .autoupdatingCurrent).identifier(.bcp47)),
            "weekStart": .number(weekStart),
            "renderer": .string(renderer),
            "capabilities": [],
            "slug": .string(workspace.slug),
            "safeMode": false,
            "seed": .string(Self.seed()),
        ]
    }

    /// 32 random hex digits, new for each core instance (kn-dev spec p8/32 R17): the core builds
    /// its UUIDs, so its idempotency keys, from them, and no two instances send the same key.
    private static func seed() -> String {
        var random = SystemRandomNumberGenerator()
        return (0 ..< 2).map { _ in
            let hex = String(random.next() as UInt64, radix: 16)
            return String(repeating: "0", count: 16 - hex.count) + hex
        }.joined()
    }

    private func readManifest() async throws -> WorkspaceManifest {
        let document = try await get("/api/ui/manifest")
        var settings: [String: JSONValue] = [:]
        var page: JSONValue? = try? await get("/api/me/settings")
        var pages = 0
        while let current = page, pages < Self.maxSettingsPages {
            settings.merge(WorkspaceManifest.settings(current)) { _, last in last }
            pages += 1
            page = nil
            // The next page, only on this workspace's own API.
            if let next = current["links"]?["next"]?.string, let url = URL(string: next),
               Origin(url) == workspace.origin
            {
                let prefix = "/\(workspace.slug)"
                let path = url.path(percentEncoded: true)
                if path.hasPrefix(prefix + "/api/") {
                    let query = url.query(percentEncoded: true).map { "?\($0)" } ?? ""
                    page = try? await get(String(path.dropFirst(prefix.count)) + query)
                }
            }
        }
        guard let manifest = WorkspaceManifest(document: document, settings: settings) else {
            throw WorkspaceSessionError.notAManifest
        }
        return manifest
    }

    /// A JSON:API read of `path` (with its query) on the workspace (`/{slug}` + `path`).
    private func get(_ path: String) async throws -> JSONValue {
        guard let url = URL(string: "\(workspace.origin)/\(workspace.slug)\(path)") else {
            throw WorkspaceSessionError.read(path, nil)
        }
        let response: HttpResponse
        do {
            response = try await http.send(HttpRequest(method: "GET", url: url, timeoutMs: 30_000))
        } catch {
            throw WorkspaceSessionError.read(path, nil)
        }
        guard (200 ..< 300).contains(response.status) else { throw WorkspaceSessionError.read(path, response.status) }
        return try JSONValue.parse(data: response.body)
    }

    /// Opens a web URL of this workspace (R50): its route through the core's route table, or the
    /// home route with `shell.notFound.page` when no route matches. Before the core runs, the
    /// link waits for it.
    public func open(link url: URL) {
        guard let runtime else {
            pendingLink = url
            return
        }
        if var route = runtime.match(path: url.path(percentEncoded: true)) {
            // A report's link carries its parameters (kn-dev spec p11/02 R29).
            route.query = PageParameters.of(url)
            navigate(route, replace: false)
        } else {
            if let home = manifest?.home { navigate(RouteRef(route: home), replace: true) }
            toast(Toast(message: RendererCopy(server: messages).text("shell.notFound.page"), severity: .warning))
        }
    }

    // MARK: CoreEffects

    public func navigate(_ to: RouteRef, replace: Bool) {
        navigation = (to, replace)
    }

    public func openExternal(_ url: URL) {
        openURL(url)
    }

    public func toast(_ toast: Toast) {
        let toasts = toasts
        Task { await toasts.show(toast) }
    }

    public func focus(node: String, field: String?) {
        focusRequest = (node, field)
    }

    public func applyTheme(_ resolved: JSONValue) {
        theme = resolved
    }

    public func realtimeSend(_ frame: JSONValue) {
        socket?.send(frame)
    }

    public func signedOut() {
        onSignedOut()
    }

    public func confirm(_ prompt: ConfirmPrompt) async -> Bool {
        // A second confirm answers the first `false`: one dialog at a time.
        confirming?.answer.resume(returning: false)
        return await withCheckedContinuation { continuation in
            confirming = PendingConfirm(prompt: prompt, answer: continuation)
        }
    }

    /// The user's answer to the shown confirm.
    public func answerConfirm(_ confirmed: Bool) {
        confirming?.answer.resume(returning: confirmed)
        confirming = nil
    }
}
