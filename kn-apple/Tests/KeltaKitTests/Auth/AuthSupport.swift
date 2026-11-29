import Foundation
@testable import KeltaKit
import KeltaKitTesting

/// Software keys: a test never depends on the host's Secure Enclave.
let softwareKeys = KeyMaker(secureEnclaveAvailable: false, allowSoftwareKeys: true)
let appScheme = "test.kn-apple.unsigned"

/// Records each `onEnd` reason.
final class Ends: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [SessionEnd] = []
    var all: [SessionEnd] { lock.withLock { seen } }
    func record(_ end: SessionEnd) { lock.withLock { seen.append(end) } }
}

/// One fixture issuer and a workspace on it.
struct Stand {
    let fixture: FixtureIssuer
    let store: InMemoryKeychain
    let workspace: WorkspaceURL
    let transport: URLSessionIssuerTransport
    let ends = Ends()

    init(
        slug: String = "acme",
        accessTTL: Int = 900,
        refreshExpiresIn: Int? = nil,
        store: InMemoryKeychain = InMemoryKeychain(),
        deadline: TimeInterval = 10,
        clock: TestClock? = nil
    ) {
        fixture = FixtureIssuer(slug: slug, accessTTL: accessTTL, refreshExpiresIn: refreshExpiresIn) { clock?.now ?? Date() }
        self.store = store
        workspace = try! WorkspaceURL.parse("https://kelta.example/\(slug)")
        transport = fixture.transport(deadline: deadline)
    }

    func context() async throws -> SignInContext {
        try await SignInContext.discover(workspace: workspace, config: fixture.shellConfig, appScheme: appScheme, transport: transport, allowLoopbackHTTP: false)
    }

    func auth(_ context: SignInContext, online: Bool = true, now: @escaping @Sendable () -> Date = { Date() }) -> WorkspaceAuth {
        let ends = self.ends
        return WorkspaceAuth(context: context, store: store, transport: transport, keys: softwareKeys, online: online, now: now) { ends.record($0) }
    }

    /// A signed-in session through the fixture browser.
    func signedIn(now: @escaping @Sendable () -> Date = { Date() }) async throws -> WorkspaceAuth {
        let context = try await context()
        let auth = auth(context, now: now)
        // The same clock as the session: the token's expiry is stamped from it, so a slow run
        // cannot move the deadline the test advances to.
        let signedIn = try await SignIn(context: context, transport: transport, keys: softwareKeys, now: now)
            .run(with: FixtureBrowser(issuer: fixture))
        try await auth.adopt(signedIn)
        return auth
    }
}

/// A clock a test moves.
final class TestClock: @unchecked Sendable {
    private let lock = NSLock()
    private var value = Date()
    var now: Date { lock.withLock { value } }
    func advance(_ seconds: TimeInterval) { lock.withLock { value = value.addingTimeInterval(seconds) } }
}
