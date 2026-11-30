// Both ends of the watch's sign-in (kn-dev spec p8/03 R45–R47). On the watch, `WatchSignIn` runs
// the device grant and asks the paired phone, through the link, to approve the code it shows.
// On the phone, `PhoneWatchBridge` publishes the signed-in workspaces and turns a request from the
// watch into the approval sheet. The link carries `WatchHandOverMessage`s only: no token.
import Foundation
import Observation

/// The watch's sign-in to one workspace the phone listed.
public struct WatchSignIn: Sendable {
    public let flow: DeviceSignIn
    let link: any WatchLink
    /// The name the phone's sheet shows for the device asking (the watch app's name).
    let clientName: String

    public init(flow: DeviceSignIn, link: any WatchLink, clientName: String) {
        self.flow = flow
        self.link = link
        self.clientName = clientName
    }

    /// R43 on the watch: the phone's listed issuer must be the one the watch's own discovery of
    /// the workspace found, or the watch does not ask for a code.
    public static func matches(_ listed: WatchWorkspace, _ context: SignInContext) -> Bool {
        listed.workspace == context.workspace.description && listed.issuer == context.issuer
    }

    /// R45: the code, shown through `showCode`, then sent to the phone, then the poll.
    public func run(showCode: @Sendable (String) async -> Void) async throws(SignInError) -> SignedIn {
        let attempt = try await flow.start()
        let code = attempt.authorization.userCode
        await showCode(code)
        link.send(.approvalRequest(workspace: flow.context.workspace.description, userCode: code, clientName: clientName))
        return try await flow.poll(attempt)
    }
}

/// The phone's side of the hand-over: what it tells the watch, and the request it shows.
@MainActor
@Observable
public final class PhoneWatchBridge {
    /// One watch's request, shown in the approval sheet (R46).
    public struct Request: Identifiable, Equatable, Sendable {
        public let workspace: String
        public let userCode: String
        public let clientName: String
        public var id: String { userCode }

        public init(workspace: String, userCode: String, clientName: String) {
            self.workspace = workspace
            self.userCode = userCode
            self.clientName = clientName
        }
    }

    public private(set) var request: Request?
    @ObservationIgnored private let link: (any WatchLink)?
    @ObservationIgnored private var published: [WatchWorkspace]?
    @ObservationIgnored private var listening: Task<Void, Never>?

    /// - Parameter link: `nil` where there is no paired watch (an iPad, the Mac).
    public init(link: (any WatchLink)?) {
        self.link = link
    }

    /// Starts reading the watch's messages.
    public func start() {
        guard let link, listening == nil else { return }
        listening = Task { [weak self] in
            for await message in link.received {
                self?.heard(message)
            }
        }
    }

    public func stop() {
        listening?.cancel()
        listening = nil
    }

    /// The phone's signed-in workspaces, as the watch lists them: key, issuer and display name
    /// only. A repeat of the same list sends nothing.
    public func publish(_ workspaces: [WatchWorkspace]) {
        let sorted = workspaces.sorted { $0.workspace < $1.workspace }
        guard sorted != published else { return }
        published = sorted
        link?.publish(.workspaces(sorted))
    }

    func heard(_ message: WatchHandOverMessage) {
        guard case let .approvalRequest(workspace, userCode, clientName) = message else { return }
        request = Request(workspace: workspace, userCode: userCode, clientName: clientName)
    }

    /// The sheet closed (decided, or dismissed).
    public func finish() {
        request = nil
    }
}
