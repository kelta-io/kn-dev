// Test doubles for native sign-in (kn-dev spec p8/03 R41), linked by KeltaKitTests and the app's
// Debug build only: `StubAuth` (an Auth port with scripted tokens), `InMemoryKeychain` (the
// `SessionStore` protocol in memory) and `FixtureBrowser` (the browser session, answered by
// `FixtureIssuer` with no page).
// Debug builds only (R41): a Release build compiles this target empty, so the app it links
// into carries none of it.
#if DEBUG
import Foundation
import KeltaKit

/// An `AuthPort` with scripted tokens. `rejected(token:)` moves to the next token when `token` is
/// the current one (a refresh), and counts every call.
public actor StubAuth: AuthPort {
    private var tokens: [String]
    private var index = 0
    private let failure: AuthError?
    public private(set) var accessCalls = 0
    public private(set) var refreshes = 0
    public private(set) var rejections: [String] = []
    public private(set) var unauthorizedCalls = 0

    /// - Parameters:
    ///   - tokens: the current token, then each refresh's.
    ///   - failure: thrown by every call instead (`signedOut`, `unavailable`).
    public init(tokens: [String] = ["tok-123"], failure: AuthError? = nil) {
        self.tokens = tokens
        self.failure = failure
    }

    public var current: String? { index < tokens.count ? tokens[index] : nil }

    public func accessToken() async throws(AuthError) -> String {
        accessCalls += 1
        if let failure { throw failure }
        guard let current else { throw .signedOut }
        return current
    }

    public func rejected(token: String) async throws(AuthError) -> String {
        rejections.append(token)
        if let failure { throw failure }
        if token == current {
            refreshes += 1
            index += 1
        }
        guard let current else { throw .signedOut }
        return current
    }

    public func unauthorized() async {
        unauthorizedCalls += 1
        index = tokens.count
    }
}

/// `SessionStore` in memory, with a switch to make writes fail (p5/19 C17's case).
public final class InMemoryKeychain: SessionStore, @unchecked Sendable {
    private let lock = NSLock()
    private var records: [String: SessionRecord] = [:]
    private var pending: [String: PendingRevocation] = [:]
    private var failWrites = false
    public private(set) var writes = 0

    public init() {}

    public func failNextWrites(_ value: Bool) { lock.withLock { failWrites = value } }

    public var workspaces: [String] { lock.withLock { records.keys.sorted() } }

    public func record(for workspace: String) throws(SessionStoreError) -> SessionRecord? {
        lock.withLock { records[workspace] }
    }

    public func write(_ record: SessionRecord, for workspace: String) throws(SessionStoreError) {
        let failed = lock.withLock { () -> Bool in
            writes += 1
            if failWrites { return true }
            records[workspace] = record
            return false
        }
        if failed { throw .keychain(-25_291) }
    }

    public func deleteRecord(for workspace: String) {
        _ = lock.withLock { records.removeValue(forKey: workspace) }
    }

    public func pendingRevocations() -> [String: PendingRevocation] { lock.withLock { pending } }

    public func addPendingRevocation(_ value: PendingRevocation, for workspace: String) throws(SessionStoreError) {
        lock.withLock { pending[workspace] = value }
    }

    public func deletePendingRevocation(for workspace: String) {
        _ = lock.withLock { pending.removeValue(forKey: workspace) }
    }

    public func deleteEverything() {
        lock.withLock {
            records = [:]
            pending = [:]
        }
    }
}

/// The browser session for tests and `KN_UI_TEST_AUTH=fixture`: no page, the fixture issuer
/// approves (or refuses) and answers the callback at once. It records each authorize URL.
public final class FixtureBrowser: WebAuthenticator, @unchecked Sendable {
    public enum Outcome: Sendable {
        /// The issuer signs the user in.
        case approve
        /// The user closes the sheet.
        case cancel
        /// The issuer answers this callback instead (a forged `state` or `iss`, an `error`).
        case callback(@Sendable (URL) -> URL)
    }

    private let lock = NSLock()
    private let issuer: FixtureIssuer
    private var outcome: Outcome
    private var opened: [URL] = []

    public init(issuer: FixtureIssuer, outcome: Outcome = .approve) {
        self.issuer = issuer
        self.outcome = outcome
    }

    public func setOutcome(_ value: Outcome) { lock.withLock { outcome = value } }
    public var authorizeURLs: [URL] { lock.withLock { opened } }

    public func authenticate(url: URL, callbackScheme: String) async throws(WebAuthenticatorError) -> URL {
        let outcome = lock.withLock { () -> Outcome in
            opened.append(url)
            return self.outcome
        }
        switch outcome {
        case .cancel:
            throw .cancelled
        case let .callback(make):
            return make(url)
        case .approve:
            guard let callback = issuer.authorize(url), callback.scheme == callbackScheme else { throw .failed }
            return callback
        }
    }
}
#endif
