// The watch hand-over (kn-dev spec p8/03 R45, R46): what the phone and the watch say to each
// other over Watch Connectivity, and the phone's approval of the watch's code. No token, code
// verifier, device code or key ever crosses the link: the phone sends the list of its signed-in
// workspaces, and the watch sends back the user code it shows. Every message is one of the two
// closed types below, so a token has no field to travel in.
import Foundation
#if canImport(WatchConnectivity)
import WatchConnectivity
#endif
#if canImport(LocalAuthentication)
import LocalAuthentication
#endif

/// A workspace the phone is signed in to, as the watch's sign-in list shows it (R45).
public struct WatchWorkspace: Codable, Equatable, Sendable, Identifiable {
    /// The workspace key (`https://<host>/<slug>`).
    public let workspace: String
    public let issuer: String
    public let displayName: String

    public var id: String { workspace }

    public init(workspace: String, issuer: String, displayName: String) {
        self.workspace = workspace
        self.issuer = issuer
        self.displayName = displayName
    }
}

/// One message of the hand-over. The phone's application context is `.workspaces`; the watch's
/// `sendMessage` (or `transferUserInfo`) is `.approvalRequest`.
public enum WatchHandOverMessage: Equatable, Sendable {
    case workspaces([WatchWorkspace])
    /// The watch asks the phone to approve its code for one workspace (R46).
    case approvalRequest(workspace: String, userCode: String, clientName: String)

    /// The one dictionary key a message travels under.
    public static let key = "kn.watch.v1"

    private struct Wire: Codable {
        var v = 1
        var kind: String
        var workspaces: [WatchWorkspace]?
        var workspace: String?
        var userCode: String?
        var clientName: String?
    }

    /// The Watch Connectivity dictionary: one `Data` value of a closed JSON shape.
    public var dictionary: [String: Any] {
        let wire: Wire = switch self {
        case let .workspaces(list): Wire(kind: "workspaces", workspaces: list)
        case let .approvalRequest(workspace, userCode, clientName):
            Wire(kind: "approvalRequest", workspace: workspace, userCode: userCode, clientName: clientName)
        }
        return [Self.key: (try? JSONEncoder().encode(wire)) ?? Data()]
    }

    /// Reads a received dictionary; anything else is ignored.
    public init?(_ dictionary: [String: Any]) {
        guard let data = dictionary[Self.key] as? Data, let wire = try? JSONDecoder().decode(Wire.self, from: data), wire.v == 1 else {
            return nil
        }
        switch wire.kind {
        case "workspaces":
            self = .workspaces(wire.workspaces ?? [])
        case "approvalRequest":
            guard let workspace = wire.workspace, let code = wire.userCode, Self.isUserCode(code) else { return nil }
            self = .approvalRequest(workspace: workspace, userCode: code, clientName: wire.clientName ?? "")
        default:
            return nil
        }
    }

    /// RFC 8628 §6.1's code as kn-identity draws it (R16): `XXXX-XXXX` of `BCDFGHJKLMNPQRSTVWXZ`.
    public static func isUserCode(_ code: String) -> Bool {
        code.wholeMatch(of: /[BCDFGHJKLMNPQRSTVWXZ]{4}-[BCDFGHJKLMNPQRSTVWXZ]{4}/) != nil
    }
}

/// What carries the hand-over: Watch Connectivity in the apps, a recording fake in tests.
public protocol WatchLink: AnyObject, Sendable {
    /// The phone's latest application context (`updateApplicationContext`): the newest wins.
    func publish(_ message: WatchHandOverMessage)
    /// The watch's request: `sendMessage` while the phone is reachable, else `transferUserInfo`.
    func send(_ message: WatchHandOverMessage)
    /// Each message received, and the latest context at start.
    var received: AsyncStream<WatchHandOverMessage> { get }
}

#if canImport(WatchConnectivity)
/// `WCSession` as a `WatchLink`. Activated at start; messages are decoded on arrival.
public final class SessionWatchLink: NSObject, WatchLink, WCSessionDelegate, @unchecked Sendable {
    private let session: WCSession
    private let continuation: AsyncStream<WatchHandOverMessage>.Continuation
    public let received: AsyncStream<WatchHandOverMessage>

    /// `nil` where Watch Connectivity is not supported (an iPad, a phone with no watch app).
    public static func make() -> SessionWatchLink? {
        WCSession.isSupported() ? SessionWatchLink(session: .default) : nil
    }

    init(session: WCSession) {
        self.session = session
        (received, continuation) = AsyncStream.makeStream(of: WatchHandOverMessage.self, bufferingPolicy: .bufferingNewest(16))
        super.init()
        session.delegate = self
        session.activate()
    }

    public func publish(_ message: WatchHandOverMessage) {
        guard session.activationState == .activated else { return }
        try? session.updateApplicationContext(message.dictionary)
    }

    public func send(_ message: WatchHandOverMessage) {
        let dictionary = message.dictionary
        if session.activationState == .activated, session.isReachable {
            session.sendMessage(dictionary, replyHandler: nil) { [session] _ in
                session.transferUserInfo(dictionary)
            }
        } else {
            session.transferUserInfo(dictionary)
        }
    }

    private func deliver(_ dictionary: [String: Any]) {
        if let message = WatchHandOverMessage(dictionary) { continuation.yield(message) }
    }

    public func session(_ session: WCSession, activationDidCompleteWith activationState: WCSessionActivationState, error: (any Error)?) {
        if activationState == .activated { deliver(session.receivedApplicationContext) }
    }

    public func session(_ session: WCSession, didReceiveApplicationContext applicationContext: [String: Any]) {
        deliver(applicationContext)
    }

    public func session(_ session: WCSession, didReceiveMessage message: [String: Any]) {
        deliver(message)
    }

    public func session(_ session: WCSession, didReceiveUserInfo userInfo: [String: Any] = [:]) {
        deliver(userInfo)
    }

    #if os(iOS)
    public func sessionDidBecomeInactive(_ session: WCSession) {}
    public func sessionDidDeactivate(_ session: WCSession) { session.activate() }
    #endif
}
#endif

// MARK: The phone's approval (R46)

/// Device owner authentication before an approval: `LAContext` in the app, a fake in tests.
public protocol OwnerAuthentication: Sendable {
    /// `true` when the owner passed (`.deviceOwnerAuthentication`: biometrics or the passcode).
    func authenticate(reason: String) async -> Bool
}

#if canImport(LocalAuthentication)
public struct DeviceOwnerAuthentication: OwnerAuthentication {
    public init() {}

    public func authenticate(reason: String) async -> Bool {
        let context = LAContext()
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else { return false }
        return (try? await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)) ?? false
    }
}
#endif

public enum DeviceDecision: String, Sendable {
    case approve, deny
}

public enum DeviceApprovalError: Error, Equatable, Sendable {
    /// The owner did not pass device owner authentication: nothing was sent.
    case ownerNotAuthenticated
    /// `DEVICE_CODE_NOT_FOUND`: unknown, expired or already decided.
    case notFound
    /// `RATE_LIMIT_EXCEEDED` (R17's failure window).
    case rateLimited
    /// No network, a timeout or a `5xx`.
    case unavailable
    /// The phone's session ended (a second `401`).
    case signedOut
    case failed

    public var messageKey: String {
        switch self {
        case .ownerNotAuthenticated: "shell.native.watch.ownerRequired"
        case .notFound: "shell.native.watch.codeExpired"
        case .rateLimited: "shell.native.watch.rateLimited"
        case .unavailable: "shell.native.signIn.unavailable"
        case .signedOut, .failed: "shell.native.signIn.failed"
        }
    }
}

/// `POST I/device-approvals` (R17) with the phone's own access token.
public struct DeviceApprovals: Sendable {
    let issuer: String
    let auth: any AuthPort
    let transport: any IssuerTransport
    let owner: any OwnerAuthentication

    public init(issuer: String, auth: any AuthPort, transport: any IssuerTransport, owner: any OwnerAuthentication) {
        self.issuer = issuer
        self.auth = auth
        self.transport = transport
        self.owner = owner
    }

    /// Approve asks for device owner authentication first; Deny does not. Returns the client's
    /// name from the decision (`clientName`).
    @discardableResult
    public func decide(userCode: String, decision: DeviceDecision, reason: String) async throws(DeviceApprovalError) -> String {
        if decision == .approve {
            guard await owner.authenticate(reason: reason) else { throw .ownerNotAuthenticated }
        }
        guard let url = URL(string: "\(issuer)/device-approvals") else { throw .failed }
        let document: [String: Any] = ["data": ["type": "device-approvals", "attributes": ["userCode": userCode, "decision": decision.rawValue]]]
        guard let body = try? JSONSerialization.data(withJSONObject: document) else { throw .failed }
        let token: String
        do {
            token = try await auth.accessToken()
        } catch .unavailable {
            throw .unavailable
        } catch {
            throw .signedOut
        }
        var answer = try await post(url, body, token: token)
        if answer.status == 401 {
            // R37: the newer token, or one refresh, then one resend; a second 401 ends the session.
            let next: String
            do {
                next = try await auth.rejected(token: token)
            } catch {
                throw .signedOut
            }
            answer = try await post(url, body, token: next)
            if answer.status == 401 {
                await auth.unauthorized()
                throw .signedOut
            }
        }
        switch answer.status {
        case 201:
            let object = (try? JSONSerialization.jsonObject(with: answer.body)) as? [String: Any]
            let attributes = (object?["data"] as? [String: Any])?["attributes"] as? [String: Any]
            return attributes?["clientName"] as? String ?? ""
        case 404: throw .notFound
        case 429: throw .rateLimited
        case 500...: throw .unavailable
        default: throw .failed
        }
    }

    private func post(_ url: URL, _ body: Data, token: String) async throws(DeviceApprovalError) -> IssuerAnswer {
        var request = URLRequest(url: url, timeoutInterval: URLSessionIssuerTransport.deadline)
        request.httpMethod = "POST"
        request.setValue("application/vnd.api+json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/vnd.api+json", forHTTPHeaderField: "Accept")
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.httpBody = body
        do {
            return try await transport.send(request)
        } catch {
            throw .unavailable
        }
    }
}
