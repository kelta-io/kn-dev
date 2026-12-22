// The app's state outside any core session (kn-dev spec p8/02 R57, p8/03 R26–R44): the workspace
// being chosen, its sign-in, the signed-in workspace, the theme mode and the theme the core will
// hand over (none yet: the built-in look). Each workspace's session is its `WorkspaceAuth`, shared
// by every window (R42); this model never holds a token.
import KeltaKit
import Network
import Observation
import SwiftUI

/// What the app wires sign-in with: the keychain, the issuer's transport and the system browser,
/// or, in a Debug build under `KN_UI_TEST_AUTH=fixture`, the fixture issuer (R41).
struct AuthEnvironment {
    var store: any SessionStore
    var transport: any IssuerTransport
    var keys: KeyMaker
    var appScheme: String
    var background: any BackgroundTasks
    /// The fixture's browser; `nil` uses the system browser session.
    var browser: (any WebAuthenticator)?
    /// A test hook on the workspace's `URLSession` (the fixture's `URLProtocol`).
    var configureHttp: @Sendable (URLSessionConfiguration) -> Void = { _ in }
    /// A fixed network state instead of `NWPathMonitor` (the fixture's offline start).
    var forcedOnline: Bool?
    /// The realtime socket's transport; the fixture's acknowledges view watches (p8/02 R62).
    var realtime: any RealtimeTransport = URLSessionRealtime()
    /// Whether the push explanation follows the first sign-in (R54); the fixture mode turns it
    /// off unless a test asks for it, so other flows see the signed-in screen.
    var asksForPush = true
    /// The paired watch's link (p8/03 R45); `nil` without Watch Connectivity.
    var watchLink: (any WatchLink)?
    /// Device owner authentication before a watch's approval (R46).
    var owner: any OwnerAuthentication = AlwaysRefusingOwner()
}

@MainActor
@Observable
final class AppModel: PushSink {
    enum Phase: Equatable {
        /// Asking for the workspace URL (R57).
        case choosing
        /// Reading the workspace's shell config and its issuer's discovery.
        case checking(WorkspaceURL)
        /// The workspace answered; the user signs in (R27).
        case signIn(WorkspaceURL)
        /// The browser session is open.
        case signingIn(WorkspaceURL)
        /// A session: the workspace's chrome over its core (p8/02 R38).
        case signedIn(WorkspaceURL)
    }

    enum Problem: Error, Equatable {
        case invalidURL
        case unreachable
        case notAWorkspace
        case insecureIssuer
        /// A `shell.native.signIn.*` key (R26–R30, R43).
        case signIn(String)
    }

    private(set) var phase: Phase = .choosing
    private(set) var problem: Problem?
    /// No network path, or the issuer is unreachable (p8/02 R47's offline banner).
    private(set) var offline = false
    /// The theme from the core; `nil` until a session hands one over.
    private(set) var theme: AppleTheme?
    var themeMode: ThemeMode {
        didSet { device.themeMode = themeMode }
    }

    @ObservationIgnored private let device: DeviceState
    @ObservationIgnored private let app: AppIdentity
    @ObservationIgnored private let auth: AuthEnvironment
    @ObservationIgnored private let sessions: AuthSessions
    @ObservationIgnored private var contexts: [WorkspaceURL: SignInContext] = [:]
    @ObservationIgnored private var monitor: NWPathMonitor?
    @ObservationIgnored private var hasPath = true
    /// The paired watch's side of its sign-in (p8/03 R45, R46): `AppModel+Watch.swift`.
    let watch: PhoneWatchBridge
    /// The workspaces signed in on this phone, as the watch lists them.
    @ObservationIgnored var signedInContexts: [WorkspaceURL: SignInContext] = [:]

    // MARK: Push (p8/02 R53, R54)

    /// The explanation after the first sign-in, until the user answers it.
    var showsPushExplanation = false
    /// The route a tapped push names, until its workspace's screen opens it.
    private(set) var pushRoute: PendingRoute?
    /// The last route a push opened, for the Debug fixture panel.
    private(set) var lastPushRoute: RouteRef?
    @ObservationIgnored private let pushes: PushRegistrations?
    @ObservationIgnored private var pushToken: Data?

    init(device: DeviceState, app: AppIdentity, auth: AuthEnvironment) {
        self.device = device
        self.app = app
        self.auth = auth
        self.themeMode = device.themeMode
        sessions = AuthSessions(store: auth.store, transport: auth.transport)
        pushes = PushBuild.of().map { PushRegistrations(device: device, build: $0) }
        watch = PhoneWatchBridge(link: auth.watchLink)
        // R33: before any keychain item is read.
        AuthSessions.firstLaunch(store: auth.store, device: device)
    }

    var lastWorkspace: String { device.lastWorkspace?.description ?? "" }

    /// The issuer transport and the owner check, for the watch's approval (`AppModel+Watch.swift`).
    var authTransport: any IssuerTransport { auth.transport }
    var authOwner: any OwnerAuthentication { auth.owner }

    // MARK: Start (R38)

    /// The first screen: the last workspace when it has a record, even with no network.
    func start() async {
        watchNetwork()
        watch.start()
        await sessions.sendPendingRevocations()
        // The token may change between launches: ask for it again once the user allowed it.
        if device.pushAsked { await PushInbox.registerIfAllowed() }
        guard let workspace = device.lastWorkspace else { return }
        let stored = (try? auth.store.record(for: workspace.description)) ?? nil
        guard stored != nil else { return }
        phase = .signedIn(workspace)
        await connect(workspace)
    }

    /// Back in the foreground: the pending revocations go out (R34).
    func foreground() async {
        await sessions.sendPendingRevocations()
    }

    private func watchNetwork() {
        if let forced = auth.forcedOnline {
            hasPath = forced
            offline = !forced
            return
        }
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            let available = path.status == .satisfied
            Task { @MainActor in await self?.pathChanged(available) }
        }
        monitor.start(queue: DispatchQueue(label: "kn.network-path"))
        self.monitor = monitor
    }

    private func pathChanged(_ available: Bool) async {
        hasPath = available
        offline = !available
        if case let .signedIn(workspace) = phase {
            if let auth = await sessions.session(for: workspace.description) {
                await auth.setOnline(available)
            } else if available {
                // An offline start: the shell config and discovery are read on the first path.
                await connect(workspace)
            }
        }
    }

    // MARK: Choosing a workspace (R57, R44)

    func choose(_ text: String) async {
        problem = nil
        let workspace: WorkspaceURL
        do {
            workspace = try WorkspaceURL.parse(text.trimmingCharacters(in: .whitespacesAndNewlines))
        } catch {
            problem = .invalidURL
            return
        }
        phase = .checking(workspace)
        await open(workspace)
    }

    /// The shell config, discovery, then the workspace's stored session: one already signed in
    /// opens directly (R44).
    private func open(_ workspace: WorkspaceURL) async {
        switch await context(for: workspace) {
        case let .failure(problem):
            self.problem = problem
            phase = .choosing
        case let .success(context):
            device.lastWorkspace = workspace
            let session = await session(for: context)
            switch await session.restore() {
            case .signedIn:
                phase = .signedIn(workspace)
                watchSignedIn(context)
            case .issuerMoved:
                problem = .signIn("shell.native.signIn.issuerMoved")
                phase = .signIn(workspace)
            case .none, .expired:
                phase = .signIn(workspace)
            }
        }
    }

    /// An offline start's late connection: discovery and the record's pin (R43).
    private func connect(_ workspace: WorkspaceURL) async {
        switch await context(for: workspace) {
        case .failure(.unreachable):
            offline = true
        case let .failure(problem):
            self.problem = problem
            phase = .choosing
        case let .success(context):
            offline = !hasPath
            let session = await session(for: context)
            switch await session.restore() {
            case .signedIn:
                await session.setOnline(hasPath)
                watchSignedIn(context)
            case .issuerMoved:
                problem = .signIn("shell.native.signIn.issuerMoved")
                phase = .signIn(workspace)
            case .none, .expired:
                phase = .signIn(workspace)
            }
        }
    }

    private func context(for workspace: WorkspaceURL) async -> Result<SignInContext, Problem> {
        if let known = contexts[workspace] { return .success(known) }
        let http = WorkspaceHttp(workspace: workspace, auth: nil, app: app, configure: auth.configureHttp)
        let config: ShellConfig
        do {
            config = try await WorkspaceProbe.readShellConfig(workspace, http: http)
        } catch .insecureIssuer {
            return .failure(.insecureIssuer)
        } catch .unreachable {
            return .failure(.unreachable)
        } catch {
            return .failure(.notAWorkspace)
        }
        do {
            let context = try await SignInContext.discover(workspace: workspace, config: config, appScheme: auth.appScheme, transport: auth.transport)
            contexts[workspace] = context
            return .success(context)
        } catch .unavailable {
            return .failure(.unreachable)
        } catch {
            return .failure(.signIn(error.messageKey ?? "shell.native.signIn.failed"))
        }
    }

    func session(for context: SignInContext) async -> WorkspaceAuth {
        let environment = auth
        let online = hasPath
        let workspace = context.workspace
        return await sessions.session(for: workspace.description) {
            WorkspaceAuth(
                context: context,
                store: environment.store,
                transport: environment.transport,
                keys: environment.keys,
                background: environment.background,
                online: online,
                onEnd: { [weak self] end in
                    Task { @MainActor in self?.ended(workspace, end) }
                }
            )
        }
    }

    /// A session ended (R33, R37, R43): every window of the workspace shows sign-in.
    private func ended(_ workspace: WorkspaceURL, _ end: SessionEnd) {
        watchSignedOut(workspace)
        switch phase {
        case let .signedIn(current) where current == workspace:
            phase = .signIn(workspace)
            problem = end == .issuerMoved ? .signIn("shell.native.signIn.issuerMoved") : nil
        default:
            break
        }
    }

    // MARK: Sign-in, sign-out, switching (R27, R34, R44)

    /// - Parameter prompt: `.login` for "Sign in as someone else" (R28).
    func signIn(browser system: any WebAuthenticator, prompt: SignInPrompt = .standard) async {
        guard case let .signIn(workspace) = phase, let context = contexts[workspace] else { return }
        problem = nil
        phase = .signingIn(workspace)
        let browser = auth.browser ?? system
        do {
            let signedIn = try await SignIn(context: context, transport: auth.transport, keys: auth.keys).run(with: browser, prompt: prompt)
            try await session(for: context).adopt(signedIn)
            phase = .signedIn(workspace)
            if auth.asksForPush, !device.pushAsked { showsPushExplanation = true }
            watchSignedIn(context)
        } catch {
            if let key = error.messageKey { problem = .signIn(key) }
            phase = .signIn(workspace)
        }
    }

    /// How many times each workspace's binding moved in place (kn-dev spec p9/13 R20): every
    /// screen of the workspace restarts its session when its count changes.
    private(set) var bindings: [WorkspaceURL: Int] = [:]

    /// `shell.switch-assignment` (kn-dev spec p9/13 R20): the session's grant is bound to `id` in
    /// place, through `WorkspaceAuth`'s refresh single flight with the grant's DPoP proof, after
    /// every in-flight request of the workspace is cancelled. On tokens the workspace's screens
    /// restart their sessions (manifest, `/api/me`, the core, the socket, the home route), with no
    /// browser and no new grant. On a step-up (`insufficient_user_authentication`, or no live
    /// refresh) the workspace signs in again with `prompt=select_account` and the new session
    /// replaces the old (`switchBySignIn`). `invalid_target` and other failures change nothing
    /// and answer the menu's message; `invalid_grant` or a `401` end the session as a failed
    /// refresh does. The watch's grant is its own and does not move (p9/02 §5 Q2).
    /// - Parameters:
    ///   - id: an id of `menu`, which the menu read from `GET /api/me/org-assignments` (R23).
    /// - Returns: the message key of a failure, for a toast; `nil` on success, cancel or an end.
    func switchAssignment(to id: String, in menu: AssignmentMenu, browser system: any WebAuthenticator) async -> String? {
        guard case let .signedIn(workspace) = phase, menu.canSwitch(to: id) else { return nil }
        guard let session = await sessions.session(for: workspace.description) else { return "shell.assignment.failed" }
        switch await session.switchAssignment(to: id) {
        case .switched:
            bindings[workspace, default: 0] += 1
            return nil
        case .stepUp:
            return await switchBySignIn(browser: system)
        case .invalidTarget:
            return "shell.assignment.invalid"
        case .failed:
            return "shell.assignment.failed"
        case .ended:
            // `onEnd` already showed sign-in.
            return nil
        }
    }

    /// The step-up form of a switch (kn-dev spec p9/02 §6): the workspace signs in again with
    /// `prompt=select_account`, so kn-identity's picker chooses the assignment, and the new session
    /// replaces the old one, whose grant `WorkspaceAuth.adopt` revokes (or keeps `revoke-pending`,
    /// as sign-out does). The screen leaves and comes back, so the manifest and `/api/me` are read
    /// again under the new token. A cancel or a failure keeps the old session and revokes nothing.
    /// - Returns: the message key of a failure, for a toast; `nil` on success or cancel.
    private func switchBySignIn(browser system: any WebAuthenticator) async -> String? {
        guard case let .signedIn(workspace) = phase else { return nil }
        let context: SignInContext
        switch await self.context(for: workspace) {
        case let .success(known):
            context = known
        case let .failure(.signIn(key)):
            return key
        case .failure:
            return "shell.workspace.unavailable"
        }
        problem = nil
        phase = .signingIn(workspace)
        let browser = auth.browser ?? system
        let session = await session(for: context)
        var failure: String?
        do {
            let signedIn = try await SignIn(context: context, transport: auth.transport, keys: auth.keys).run(with: browser, prompt: .selectAccount)
            try await session.adopt(signedIn)
            watchSignedIn(context)
        } catch {
            failure = error.messageKey
        }
        // The old session may have ended while the browser was open (R33, R37).
        phase = await session.isSignedIn ? .signedIn(workspace) : .signIn(workspace)
        return failure
    }

    /// `shell.sign-out` (p8/02 R17, p8/03 R34).
    func signOut() async {
        guard case let .signedIn(workspace) = phase else { return }
        if let session = await sessions.session(for: workspace.description) {
            // The device's push row goes first, while the session can still call the API (R54).
            if let pushes {
                await pushes.unregister(workspace: workspace, http: WorkspaceHttp(workspace: workspace, auth: session, app: app, configure: auth.configureHttp))
            }
            await session.signOut()
        } else {
            // An offline start that never connected: the record is wiped and the revocation waits.
            if let record = try? auth.store.record(for: workspace.description) {
                try? auth.store.addPendingRevocation(
                    PendingRevocation(issuer: record.issuer, clientId: record.clientId, refreshToken: record.refreshToken),
                    for: workspace.description
                )
            }
            auth.store.deleteRecord(for: workspace.description)
        }
        watchSignedOut(workspace)
        problem = nil
        phase = .signIn(workspace)
    }

    // MARK: The workspace's core (p8/02 R9, R38, R48, R49)

    /// The signed-in workspace's session: its reads, its core and its socket, over the workspace's
    /// own HTTP port with its sign-in as the token source. Nil before the sign-in is connected.
    func workspaceSession(
        _ workspace: WorkspaceURL,
        toasts: ToastCenter,
        openURL: @escaping @MainActor (URL) -> Void
    ) async -> WorkspaceSession? {
        guard let signedIn = await sessions.session(for: workspace.description) else { return nil }
        let http = WorkspaceHttp(workspace: workspace, auth: signedIn, app: app, configure: auth.configureHttp)
        return WorkspaceSession(
            workspace: workspace,
            http: http,
            auth: signedIn,
            transport: auth.realtime,
            toasts: toasts,
            openURL: openURL,
            onSignedOut: { [weak self] in Task { await self?.signOut() } }
        )
    }

    // MARK: Universal links (R50)

    /// A web link of a workspace, until that workspace's screen opens it.
    struct PendingLink: Equatable {
        let workspace: WorkspaceURL
        let url: URL
    }

    private(set) var link: PendingLink?

    /// A workspace's web URL (`https://<host>/<slug>/<route path>`): the signed-in workspace opens
    /// its route; another workspace opens first, through sign-in when it has no session (R53).
    func openLink(_ url: URL) async {
        guard let workspace = Self.workspace(of: url) else { return }
        link = PendingLink(workspace: workspace, url: url)
        if case let .signedIn(current) = phase, current == workspace { return }
        phase = .checking(workspace)
        await open(workspace)
    }

    /// The waiting link of `workspace`, taken once.
    func takeLink(for workspace: WorkspaceURL) -> URL? {
        guard let link, link.workspace == workspace else { return nil }
        self.link = nil
        return link.url
    }

    /// The workspace part of a web URL: its origin and its first path segment.
    static func workspace(of url: URL) -> WorkspaceURL? {
        guard let scheme = url.scheme, let host = url.host(percentEncoded: true),
              let slug = url.path(percentEncoded: true).split(separator: "/").first
        else { return nil }
        let port = url.port.map { ":\($0)" } ?? ""
        return try? WorkspaceURL.parse("\(scheme)://\(host)\(port)/\(slug)")
    }

    // MARK: Push (R53, R54)

    /// A route a push names, waiting for its workspace's screen.
    struct PendingRoute: Equatable {
        let workspace: WorkspaceURL
        let route: RouteRef
    }

    /// The user's answer to the explanation: the OS prompt only after "Turn on".
    func answerPushExplanation(allow: Bool) async {
        device.pushAsked = true
        showsPushExplanation = false
        if allow { _ = await PushInbox.requestPermission() }
    }

    /// A new APNs token: the signed-in workspace registers it.
    func pushToken(_ token: Data) async {
        pushToken = token
        if case let .signedIn(workspace) = phase { await registerPush(workspace) }
    }

    /// Registers this device for `workspace` when a token is known and the build can receive
    /// pushes; again only when the token changed or a day passed (`PushRegistrations`).
    func registerPush(_ workspace: WorkspaceURL) async {
        guard let pushes, let pushToken, let signedIn = await sessions.session(for: workspace.description) else { return }
        let http = WorkspaceHttp(workspace: workspace, auth: signedIn, app: app, configure: auth.configureHttp)
        let locale = Locale.autoupdatingCurrent.identifier(.bcp47)
        await pushes.register(token: pushToken, workspace: workspace, locale: locale, http: http)
    }

    /// A tapped push (R53): its route opens in its workspace, through sign-in when that workspace
    /// has no session, or through the workspace screen when the app has never seen it (R57).
    func openPush(_ payload: PushPayload) async {
        pushRoute = PendingRoute(workspace: payload.workspace, route: payload.route)
        lastPushRoute = payload.route
        if case let .signedIn(current) = phase, current == payload.workspace {
            await markPushRead(payload)
            return
        }
        phase = .checking(payload.workspace)
        await open(payload.workspace)
        if case let .signedIn(current) = phase, current == payload.workspace { await markPushRead(payload) }
    }

    /// The tapped push's inbox row is read (kn-dev spec p8/27 R17), once a session exists.
    private func markPushRead(_ payload: PushPayload) async {
        guard let signedIn = await sessions.session(for: payload.workspace.description) else { return }
        let http = WorkspaceHttp(workspace: payload.workspace, auth: signedIn, app: app, configure: auth.configureHttp)
        await PushReadMark.send(notificationId: payload.notificationId, workspace: payload.workspace, http: http)
    }

    /// The waiting push route of `workspace`, taken once.
    func takePushRoute(for workspace: WorkspaceURL) -> RouteRef? {
        guard let pushRoute, pushRoute.workspace == workspace else { return nil }
        self.pushRoute = nil
        return pushRoute.route
    }

    /// `shell.switch-workspace` (p8/03 R44): no token moves; the session stays signed in.
    func switchWorkspace() {
        problem = nil
        phase = .choosing
    }

    func back() {
        phase = .choosing
        problem = nil
    }
}
