// kn-dev spec p9/13 R20: what `AppModel.switchAssignment` does on tokens. `AppModel` is the app
// target's (no unit-test target links it), so this drives the KeltaKit calls it makes in order:
// `WorkspaceAuth.switchAssignment`, then each screen's `WorkspaceSession.restart()`.
import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// The fixture's socket, recording each connection's bearer.
final class BearerRecordingRealtime: RealtimeTransport, @unchecked Sendable {
    private let inner = FixtureRealtime()
    private let lock = NSLock()
    private var seen: [String] = []
    var bearers: [String] { lock.withLock { seen } }

    func connect(_ request: URLRequest) async throws -> any RealtimeConnection {
        lock.withLock { seen.append(request.value(forHTTPHeaderField: "Authorization") ?? "") }
        return try await inner.connect(request)
    }
}

@MainActor @Suite struct AppModelTests {
    @Test("a switch restarts the workspace session")
    func aSwitchRestartsTheWorkspaceSession() async throws {
        let issuer = FixtureIssuer(slug: "acme")
        let served = FixtureWorkspace(slug: "acme", items: 3, sections: 1, topicsPerSection: 1)
        served.assignments = UserMenuTests.rows(2)
        issuer.setAssignments(["a-1", "a-2"])
        issuer.workspace = served
        let url = try WorkspaceURL.parse("https://\(issuer.host)/acme")
        let transport = issuer.transport()
        let context = try await SignInContext.discover(workspace: url, config: issuer.shellConfig, appScheme: appScheme, transport: transport, allowLoopbackHTTP: false)
        let ends = Ends()
        let auth = WorkspaceAuth(context: context, store: InMemoryKeychain(), transport: transport, keys: softwareKeys, onEnd: { ends.record($0) })
        try await auth.adopt(try await SignIn(context: context, transport: transport, keys: softwareKeys).run(with: FixtureBrowser(issuer: issuer)))
        let http = WorkspaceHttp(
            workspace: url, auth: auth, app: AppIdentity(name: "Kelta", version: "0", os: "test"),
            configure: { $0.protocolClasses = [FixtureIssuerProtocol.self] }
        )
        let realtime = BearerRecordingRealtime()
        let session = WorkspaceSession(
            workspace: url, http: http, auth: auth, locale: AppleLocale(),
            transport: realtime, toasts: ToastCenter(announce: { _, _ in }, sleep: { _ in }),
            openURL: { _ in }, onSignedOut: {}
        )
        try await session.start()
        let firstRuntime = try #require(session.runtime)
        let home = try #require(session.manifest?.home)
        let view = try firstRuntime.open(target: try #require(session.manifest?.coreTarget(route: home, params: [:])), sizeClass: "regular")
        _ = view
        #expect(await CoreRuntimeTests.until(30) { realtime.bearers.count == 1 })
        #expect(await session.readAssignments()?.active == "a-1")
        let oldToken = try await auth.accessToken()
        let reads = served.requests

        #expect(await auth.switchAssignment(to: "a-2") == .switched)
        try await session.restart()

        let newToken = try await auth.accessToken()
        #expect(newToken != oldToken)
        // The manifest and /api/me read again.
        let since = served.requests.dropFirst(reads.count)
        #expect(since.contains("GET /api/ui/manifest"))
        #expect(since.contains("GET /api/me"))
        // The core's sessions closed: a new core, the old one stopped.
        let secondRuntime = try #require(session.runtime)
        #expect(secondRuntime !== firstRuntime)
        #expect(throws: (any Error).self) { try firstRuntime.open(target: JSONValue.object(["view": .string(home)]), sizeClass: "regular") }
        // The home route opened.
        #expect(session.navigation?.route.route == home)
        #expect(session.navigation?.replace == true)
        // The socket reconnected with the new token.
        #expect(await CoreRuntimeTests.until(30) { realtime.bearers.count == 2 })
        #expect(realtime.bearers.last == "Bearer \(newToken)")
        #expect(await session.readAssignments()?.active == "a-2")
        // No browser, no new grant, nothing revoked, the session goes on.
        #expect(issuer.revoked.isEmpty)
        #expect(ends.all.isEmpty)
        session.stop()
    }
}
