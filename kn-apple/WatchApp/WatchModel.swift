// The watch's state (kn-dev spec p8/02 W4; p8/03 R45, R47): the workspaces the paired phone is
// signed in to, the watch's own sign-in to one of them through the device grant, and the
// signed-in workspace's core. The watch's session is its own: the phone's sign-out does not end
// it (§5 Q3), and the watch signs out with its own revocation. This model never holds a token.
import KeltaKit
import Network
import Observation
import SwiftUI

/// What the watch wires sign-in with: its own keychain, the issuer's transport and the link to
/// the phone; in a Debug build under `KN_UI_TEST_AUTH=fixture`, the fixture issuer (R41).
struct WatchEnvironment {
    var store: any SessionStore
    var transport: any IssuerTransport
    var keys: KeyMaker
    var link: any WatchLink
    var appScheme: String
    /// The fixture mode's loader in place of each port's `URLSession` (Debug only).
    var loader: (any HttpLoader)?
    /// The poll's wait; the fixture mode passes a short one.
    var sleep: @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
}

@MainActor
@Observable
final class WatchModel {
    enum Phase: Equatable {
        /// No workspace from the phone yet: sign in on the phone first.
        case waiting
        /// The phone's workspaces; the user picks one to sign in to.
        case choosing
        /// Asking the issuer for a code, or showing it while the phone decides.
        case signingIn(WatchWorkspace, code: String?)
        case signedIn(WorkspaceURL)
    }

    private(set) var phase: Phase = .waiting
    private(set) var workspaces: [WatchWorkspace] = []
    /// A `shell.native.*` message key for the last failure.
    private(set) var problem: String?

    @ObservationIgnored private let device: DeviceState
    @ObservationIgnored private let app: AppIdentity
    @ObservationIgnored private let environment: WatchEnvironment
    @ObservationIgnored private let sessions: AuthSessions
    @ObservationIgnored private var contexts: [WorkspaceURL: SignInContext] = [:]
    @ObservationIgnored private var listening: Task<Void, Never>?
    @ObservationIgnored private var signingIn: Task<Void, Never>?

    init(device: DeviceState, app: AppIdentity, environment: WatchEnvironment) {
        self.device = device
        self.app = app
        self.environment = environment
        sessions = AuthSessions(store: environment.store, transport: environment.transport)
        // p8/03 R33 on the watch (R47): a reinstall wipes the old records first.
        AuthSessions.firstLaunch(store: environment.store, device: device)
    }

    /// The phone's list, then the last workspace when the watch still has its record.
    func start() async {
        if listening == nil {
            let link = environment.link
            listening = Task { [weak self] in
                for await message in link.received {
                    if case let .workspaces(list) = message { self?.listed(list) }
                }
            }
        }
        await sessions.sendPendingRevocations()
        guard let workspace = device.lastWorkspace, (try? environment.store.record(for: workspace.description)) != nil,
              case let .success(context) = await context(for: workspace)
        else { return }
        let session = await session(for: context)
        if await session.restore() == .signedIn { phase = .signedIn(workspace) }
    }

    private func listed(_ list: [WatchWorkspace]) {
        workspaces = list
        if phase == .waiting || phase == .choosing { phase = list.isEmpty ? .waiting : .choosing }
    }

    // MARK: Sign-in (R45)

    func signIn(_ listed: WatchWorkspace) {
        guard let workspace = try? WorkspaceURL.parse(listed.workspace) else { return }
        problem = nil
        phase = .signingIn(listed, code: nil)
        signingIn = Task {
            switch await context(for: workspace) {
            case let .failure(problem):
                fail(problem.key)
            case let .success(context):
                // The phone's listed issuer must be the one the watch found itself (R43).
                guard WatchSignIn.matches(listed, context) else { return fail("shell.native.signIn.issuerMismatch") }
                let flow = DeviceSignIn(context: context, transport: environment.transport, keys: environment.keys, sleep: environment.sleep)
                let run = WatchSignIn(flow: flow, link: environment.link, clientName: app.name)
                do throws(SignInError) {
                    let signedIn = try await run.run { code in
                        await MainActor.run { self.phase = .signingIn(listed, code: code) }
                    }
                    try await session(for: context).adopt(signedIn)
                    device.lastWorkspace = workspace
                    phase = .signedIn(workspace)
                } catch .cancelled {
                    phase = workspaces.isEmpty ? .waiting : .choosing
                } catch {
                    fail(error.messageKey ?? "shell.native.signIn.failed")
                }
            }
        }
    }

    func cancelSignIn() {
        signingIn?.cancel()
        signingIn = nil
        phase = workspaces.isEmpty ? .waiting : .choosing
    }

    private func fail(_ key: String) {
        problem = key
        phase = workspaces.isEmpty ? .waiting : .choosing
    }

    // MARK: Sign-out and switching (R47; `shell.sign-out`, `shell.switch-workspace`)

    func signOut() async {
        guard case let .signedIn(workspace) = phase else { return }
        if let session = await sessions.session(for: workspace.description) {
            await session.signOut()
        }
        device.lastWorkspace = nil
        phase = workspaces.isEmpty ? .waiting : .choosing
    }

    func switchWorkspace() {
        problem = nil
        phase = workspaces.isEmpty ? .waiting : .choosing
    }

    // MARK: The workspace's core (W3, W4)

    /// The signed-in workspace's reads and core, projecting for the `watch` renderer.
    func workspaceSession(_ workspace: WorkspaceURL, toasts: ToastCenter) async -> WorkspaceSession? {
        guard let signedIn = await sessions.session(for: workspace.description) else { return nil }
        let http = WorkspaceHttp(workspace: workspace, auth: signedIn, app: app, loader: environment.loader)
        return WorkspaceSession(
            workspace: workspace,
            http: http,
            auth: signedIn,
            toasts: toasts,
            renderer: "watch",
            openURL: { _ in },
            onSignedOut: { [weak self] in Task { await self?.signOut() } }
        )
    }

    private func context(for workspace: WorkspaceURL) async -> Result<SignInContext, WatchProblemKey> {
        if let known = contexts[workspace] { return .success(known) }
        let http = WorkspaceHttp(workspace: workspace, auth: nil, app: app, loader: environment.loader)
        let config: ShellConfig
        do {
            config = try await WorkspaceProbe.readShellConfig(workspace, http: http)
        } catch .unreachable {
            return .failure(WatchProblemKey(key: "shell.native.signIn.unavailable"))
        } catch {
            return .failure(WatchProblemKey(key: "shell.native.signIn.issuerMismatch"))
        }
        do {
            let context = try await SignInContext.discover(
                workspace: workspace, config: config, appScheme: environment.appScheme, transport: environment.transport
            )
            contexts[workspace] = context
            return .success(context)
        } catch {
            return .failure(WatchProblemKey(key: error.messageKey ?? "shell.native.signIn.failed"))
        }
    }

    private func session(for context: SignInContext) async -> WorkspaceAuth {
        let environment = self.environment
        let workspace = context.workspace
        return await sessions.session(for: workspace.description) {
            WorkspaceAuth(
                context: context,
                store: environment.store,
                transport: environment.transport,
                keys: environment.keys,
                onEnd: { [weak self] _ in
                    Task { @MainActor in self?.ended(workspace) }
                }
            )
        }
    }

    private func ended(_ workspace: WorkspaceURL) {
        if case let .signedIn(current) = phase, current == workspace {
            device.lastWorkspace = nil
            phase = workspaces.isEmpty ? .waiting : .choosing
        }
    }
}

/// A sign-in step's failure, as the message key the watch shows.
struct WatchProblemKey: Error {
    let key: String
}
