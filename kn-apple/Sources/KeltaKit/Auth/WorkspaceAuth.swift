// One workspace's session (kn-dev spec p8/03 R33–R38, R42, R43): the Auth port the HTTP port and
// the core call. The access token lives in this actor only (R32); the refresh token lives in the
// workspace's keychain record, written before a new access token is used (R36). At most one
// refresh runs at a time, and every caller (each window, the realtime socket, push registration)
// awaits that one.
import Foundation

/// Why a workspace's session ended; every window of the workspace shows sign-in.
public enum SessionEnd: Equatable, Sendable {
    /// The user signed out (R34).
    case signedOut
    /// `invalid_grant` or `invalid_client` at a refresh, or a family past `refreshExpiresAt`.
    case expired
    /// A second `401` after a refresh (R37).
    case unauthorized
    /// The issuer or client id moved (R43).
    case issuerMoved
    /// The refreshed token could not be stored; the new grant was revoked (p5/19 C17).
    case storeFailed
}

/// iOS's `beginBackgroundTask`, so a backgrounded app does not lose a refresh's answer (R36).
public protocol BackgroundTasks: Sendable {
    func begin() async -> Int
    func end(_ id: Int) async
}

/// No background time (macOS, tests).
public struct NoBackgroundTasks: BackgroundTasks {
    public init() {}
    public func begin() async -> Int { 0 }
    public func end(_ id: Int) async {}
}

/// What a workspace's stored record says at start (R33, R38, R43).
public enum RestoreOutcome: Equatable, Sendable {
    /// No record: sign-in shows.
    case none
    /// A usable record: the session is live (a token is fetched on first use).
    case signedIn
    /// The record named another issuer or client: wiped, sign-in shows `issuerMoved`.
    case issuerMoved
    /// The refresh token was past `refreshExpiresAt`: wiped without a request.
    case expired
}

public actor WorkspaceAuth: AuthPort {
    /// The workspace key (`https://<host>/<slug>`), the record's account.
    public nonisolated let workspace: String
    public nonisolated let context: SignInContext
    private let store: any SessionStore
    private let transport: any IssuerTransport
    private let keys: KeyMaker
    private let now: @Sendable () -> Date
    private let background: any BackgroundTasks
    private let onEnd: @Sendable (SessionEnd) -> Void

    private var record: SessionRecord?
    private var signer: DPoPSigner?
    private var access: (token: String, expiresAt: Date, lifetime: TimeInterval)?
    private var inFlight: Task<Result<String, AuthError>, Never>?
    private var online: Bool

    /// - Parameters:
    ///   - online: whether the device has a network path now (`NWPathMonitor`, R38).
    ///   - onEnd: called once each time the session ends, for the app to show sign-in.
    public init(
        context: SignInContext,
        store: any SessionStore,
        transport: any IssuerTransport,
        keys: KeyMaker = .system,
        background: any BackgroundTasks = NoBackgroundTasks(),
        online: Bool = true,
        now: @escaping @Sendable () -> Date = { Date() },
        onEnd: @escaping @Sendable (SessionEnd) -> Void = { _ in }
    ) {
        self.workspace = context.workspace.description
        self.context = context
        self.store = store
        self.transport = transport
        self.keys = keys
        self.background = background
        self.online = online
        self.now = now
        self.onEnd = onEnd
    }

    // MARK: Start, sign-in and wipe

    /// Reads the workspace's record (R33, R38, R43). No request is sent.
    public func restore() -> RestoreOutcome {
        let stored: SessionRecord?
        do {
            stored = try store.record(for: workspace)
        } catch {
            store.deleteRecord(for: workspace)
            return .none
        }
        guard let stored else { return .none }
        // R43: a record for another issuer or client is wiped before any token is sent.
        guard stored.issuer == context.issuer, stored.clientId == context.clientId else {
            store.deleteRecord(for: workspace)
            return .issuerMoved
        }
        if let expiresAt = stored.refreshExpiresAt, expiresAt <= now() {
            store.deleteRecord(for: workspace)
            return .expired
        }
        guard let key = try? keys.restore(stored.dpopKey) else {
            store.deleteRecord(for: workspace)
            return .none
        }
        record = stored
        signer = DPoPSigner(key: key, now: now)
        return .signedIn
    }

    /// Stores a sign-in's record and takes its first token. A failed write revokes the new grant
    /// and keeps the old session. A session this one replaces (`shell.switch-assignment`, kn-dev
    /// spec p9/02 C16) has its grant revoked once the new record is stored, as sign-out does: a
    /// revocation that did not reach the issuer is kept as the `revoke-pending` item (R34), so no
    /// refresh family is left live.
    public func adopt(_ signedIn: SignedIn) async throws(SignInError) {
        do {
            try store.write(signedIn.record, for: workspace)
        } catch {
            await revoke(signedIn.record.refreshToken)
            throw .storeFailed
        }
        let replaced = record
        // A refresh of the old grant still running: its answer is dropped (`performRefresh`).
        inFlight?.cancel()
        record = signedIn.record
        signer = DPoPSigner(key: signedIn.key, now: now)
        access = (signedIn.accessToken, signedIn.accessExpiresAt, signedIn.accessExpiresAt.timeIntervalSince(signedIn.issuedAt))
        if let replaced, replaced.refreshToken != signedIn.record.refreshToken {
            let sent = await revoke(replaced.refreshToken)
            if !sent {
                try? store.addPendingRevocation(
                    PendingRevocation(issuer: replaced.issuer, clientId: replaced.clientId, refreshToken: replaced.refreshToken),
                    for: workspace
                )
            }
        }
    }

    public var isSignedIn: Bool { record != nil }

    /// Ends the session without a call: the record and its key are deleted (R33).
    private func wipe(_ reason: SessionEnd?) {
        store.deleteRecord(for: workspace)
        record = nil
        signer = nil
        access = nil
        if let reason { onEnd(reason) }
    }

    // MARK: The Auth port (R35)

    public func accessToken() async throws(AuthError) -> String {
        if let access, access.expiresAt.timeIntervalSince(now()) > Self.skew(access.lifetime) {
            return access.token
        }
        return try await refresh()
    }

    public func rejected(token: String) async throws(AuthError) -> String {
        // A newer token than the one refused: use it, no refresh.
        if let access, access.token != token, access.expiresAt > now() {
            return access.token
        }
        access = nil
        return try await refresh()
    }

    public func unauthorized() async {
        // R37: the token is already refused, so no revocation call.
        guard record != nil else { return }
        inFlight?.cancel()
        wipe(.unauthorized)
    }

    /// The refresh margin: 60 s, or a quarter of the token's lifetime when that is shorter.
    static func skew(_ lifetime: TimeInterval) -> TimeInterval {
        min(60, max(0, lifetime) / 4)
    }

    // MARK: The network path (R38)

    /// `NWPathMonitor`'s answer. On the first path after an offline start, one refresh runs.
    public func setOnline(_ value: Bool) {
        let cameOnline = value && !online
        online = value
        if cameOnline, record != nil, access == nil, inFlight == nil {
            Task { _ = try? await self.refresh() }
        }
    }

    // MARK: Refresh (R36)

    private func refresh() async throws(AuthError) -> String {
        if let inFlight {
            return try await inFlight.value.get()
        }
        guard let record else { throw .signedOut }
        if let expiresAt = record.refreshExpiresAt, expiresAt <= now() {
            wipe(.expired)
            throw .signedOut
        }
        guard online else { throw .unavailable }
        let task = Task { await self.performRefresh() }
        inFlight = task
        let result = await task.value
        inFlight = nil
        return try result.get()
    }

    private func performRefresh() async -> Result<String, AuthError> {
        let ticket = await background.begin()
        defer { Task { [background] in await background.end(ticket) } }
        for attempt in 0..<2 {
            guard let record, let signer else { return .failure(.signedOut) }
            let endpoint = context.metadata.tokenEndpoint
            guard let proof = try? signer.proof(method: "POST", url: endpoint) else { return .failure(.unavailable) }
            let request = FormBody.request(endpoint, [
                ("grant_type", "refresh_token"),
                ("refresh_token", record.refreshToken),
                ("client_id", record.clientId),
            ], dpop: proof)
            let sent = now()
            let answer: IssuerAnswer
            do {
                answer = try await transport.send(request)
            } catch {
                // A timeout or a lost connection: the record stays, and the next refresh presents
                // the same token, which the issuer takes as a retry while its successor is unused.
                return .failure(.unavailable)
            }
            // A sign-out or a 401 during the call ended the session: its answer is dropped.
            guard self.record == record else { return .failure(.signedOut) }
            switch TokenAnswer(answer) {
            case let .tokens(tokens):
                guard let refreshToken = tokens.refreshToken else { return .failure(.unavailable) }
                var next = record
                next.refreshToken = refreshToken
                if let seconds = tokens.refreshExpiresIn {
                    next.refreshExpiresAt = sent.addingTimeInterval(TimeInterval(seconds))
                }
                // The new refresh token is stored before the new access token is used.
                do {
                    try store.write(next, for: workspace)
                } catch {
                    await revoke(refreshToken)
                    wipe(.storeFailed)
                    return .failure(.signedOut)
                }
                self.record = next
                let expiresAt = sent.addingTimeInterval(TimeInterval(tokens.expiresIn))
                access = (tokens.accessToken, expiresAt, TimeInterval(tokens.expiresIn))
                return .success(tokens.accessToken)
            case let .refused(error) where error == "invalid_grant" || error == "invalid_client":
                wipe(.expired)
                return .failure(.signedOut)
            case let .refused(error) where error == "invalid_dpop_proof" && attempt == 0:
                // A clock step: one new proof, one retry.
                continue
            case .refused, .unavailable:
                return .failure(.unavailable)
            }
        }
        return .failure(.unavailable)
    }

    // MARK: Sign-out (R34)

    /// Deletes the push registration with the current token, revokes the refresh token, then
    /// wipes whatever both calls answered. A revocation that did not reach the issuer is kept as
    /// one `revoke-pending` item, sent at the next launch or foreground.
    /// - Parameter deletePushDevice: `DELETE /api/push-devices/{id}` when the device registered.
    public func signOut(deletePushDevice: (@Sendable (String) async -> Void)? = nil) async {
        guard let record else { return }
        inFlight?.cancel()
        if let deletePushDevice, let token = access?.token {
            await deletePushDevice(token)
        }
        let sent = await revoke(record.refreshToken)
        if !sent {
            try? store.addPendingRevocation(
                PendingRevocation(issuer: record.issuer, clientId: record.clientId, refreshToken: record.refreshToken),
                for: workspace
            )
        }
        wipe(.signedOut)
    }

    /// RFC 7009 for one refresh token (the whole grant). `true` when the issuer answered `200`
    /// or `400`: either way it holds nothing more to revoke.
    @discardableResult
    private func revoke(_ refreshToken: String) async -> Bool {
        await Self.revoke(refreshToken, clientId: context.clientId, endpoint: context.metadata.revocationEndpoint, transport: transport)
    }

    static func revoke(_ refreshToken: String, clientId: String, endpoint: URL, transport: any IssuerTransport) async -> Bool {
        let request = FormBody.request(endpoint, [
            ("token", refreshToken),
            ("token_type_hint", "refresh_token"),
            ("client_id", clientId),
        ])
        guard let answer = try? await transport.send(request) else { return false }
        return answer.status == 200 || answer.status == 400
    }
}

/// The app's sessions: one `WorkspaceAuth` per workspace key, shared by every window of that
/// workspace (R42); the first-launch wipe (R33) and the pending revocations (R34).
public actor AuthSessions {
    private let store: any SessionStore
    private let transport: any IssuerTransport
    private var sessions: [String: WorkspaceAuth] = [:]

    public init(store: any SessionStore, transport: any IssuerTransport) {
        self.store = store
        self.transport = transport
    }

    /// At the first launch after an install, every item of the app's services is deleted before
    /// any is read: iOS keeps keychain items after an app is deleted (R33).
    public nonisolated static func firstLaunch(store: any SessionStore, device: DeviceState) {
        guard !device.installed else { return }
        store.deleteEverything()
        device.installed = true
    }

    public func session(for workspace: String) -> WorkspaceAuth? { sessions[workspace] }

    /// The workspace's session, made once from `make` and kept for every window.
    public func session(for workspace: String, make: @Sendable () -> WorkspaceAuth) -> WorkspaceAuth {
        if let existing = sessions[workspace] { return existing }
        let made = make()
        sessions[workspace] = made
        return made
    }

    /// Removing a workspace (R44): its sign-out calls and wipe, then the session goes.
    public func remove(_ workspace: String) async {
        if let auth = sessions.removeValue(forKey: workspace) {
            await auth.signOut()
        }
        store.deleteRecord(for: workspace)
    }

    /// Sends every `revoke-pending` item (R34): discovery for its issuer, then RFC 7009. An item
    /// is deleted after a `200` or `400` and kept otherwise.
    public func sendPendingRevocations(allowLoopbackHTTP: Bool = WorkspaceURL.allowsLoopbackHTTP) async {
        for (workspace, pending) in store.pendingRevocations() {
            guard let metadata = try? await Discovery.read(issuer: pending.issuer, transport: transport, allowLoopbackHTTP: allowLoopbackHTTP)
            else { continue }
            if await WorkspaceAuth.revoke(pending.refreshToken, clientId: pending.clientId, endpoint: metadata.revocationEndpoint, transport: transport) {
                store.deletePendingRevocation(for: workspace)
            }
        }
    }
}
