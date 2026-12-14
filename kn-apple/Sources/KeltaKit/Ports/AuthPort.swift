// The Auth port (kn-dev spec p8/02 R21, p8/03 R35). Native sign-in (spec p8/03) implements it in
// `Auth/WorkspaceAuth.swift`: refresh before expiry, one refresh at a time, the refresh token in
// the keychain and the access token in memory only. p2/46 carries this contract over uniffi as a
// foreign trait unchanged.
import Foundation

/// Why no access token is available.
public enum AuthError: Error, Equatable, Sendable {
    /// No session for this workspace: the user must sign in.
    case signedOut
    /// No network, a timeout or a `503`: the screen keeps its last answer (p8/02 R47).
    case unavailable
    /// The token was refused under a binding the session has since switched away from (kn-dev
    /// spec p9/13 R20): the request fails and is never replayed at the new node.
    case switched
}

/// What the core and the HTTP port ask of sign-in.
public protocol AuthPort: Sendable {
    /// A current access token, refreshed first when it is about to expire.
    func accessToken() async throws(AuthError) -> String
    /// An answered `401` for `token` (p8/03 R37): one forced refresh when `token` is still the
    /// current one, else the newer token.
    func rejected(token: String) async throws(AuthError) -> String
    /// A second `401` after a refresh: the session ends and sign-in shows. Nothing retries.
    func unauthorized() async
    /// The workspace's in-flight requests, which a switch of assignment cancels before it is sent
    /// (kn-dev spec p9/13 R20); `nil` when the source never switches.
    var requests: InFlightRequests? { get }
}

extension AuthPort {
    public var requests: InFlightRequests? { nil }
}

/// The requests a workspace's HTTP ports have in flight (kn-dev spec p9/13 R20: no request
/// crosses a switch). Every `WorkspaceHttp` over one session registers here; `cancelAll` cancels
/// each, and none is retried.
public final class InFlightRequests: @unchecked Sendable {
    private let lock = NSLock()
    private var cancels: [UUID: @Sendable () -> Void] = [:]

    public init() {}

    /// Registers one request's cancel; returns its key for `remove`.
    func add(_ cancel: @escaping @Sendable () -> Void) -> UUID {
        let id = UUID()
        lock.withLock { cancels[id] = cancel }
        return id
    }

    func remove(_ id: UUID) {
        _ = lock.withLock { cancels.removeValue(forKey: id) }
    }

    /// The requests in flight now.
    public var count: Int { lock.withLock { cancels.count } }

    /// Cancels every request in flight.
    public func cancelAll() {
        let all = lock.withLock { () -> [@Sendable () -> Void] in
            let all = Array(cancels.values)
            cancels = [:]
            return all
        }
        for cancel in all { cancel() }
    }
}
