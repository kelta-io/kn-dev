import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// An HTTP loader a test holds: each request's `Authorization`, then a `401` or a wait until
/// cancelled.
final class HoldingLoader: HttpLoader, @unchecked Sendable {
    enum Mode { case unauthorized, hang }
    private let lock = NSLock()
    private var seen: [String] = []
    let mode: Mode

    init(_ mode: Mode) { self.mode = mode }

    var bearers: [String] { lock.withLock { seen } }

    func load(_ request: URLRequest) async throws -> (Data, URLResponse) {
        lock.withLock { seen.append(request.value(forHTTPHeaderField: "Authorization") ?? "") }
        if mode == .hang { try await Task.sleep(for: .seconds(60)) }
        let response = HTTPURLResponse(url: request.url!, statusCode: 401, httpVersion: "HTTP/1.1", headerFields: [:])!
        return (Data(), response)
    }
}

/// kn-dev spec p9/13 R20: the in-place switch of assignment, against `FixtureIssuer`'s refresh
/// with `org_assignment` (p9/02 R19–R21).
extension WorkspaceAuthTests {
    func http(_ stand: Stand, _ auth: WorkspaceAuth, _ loader: HoldingLoader) -> WorkspaceHttp {
        WorkspaceHttp(workspace: stand.workspace, auth: auth, app: AppIdentity(name: "Kelta", version: "0", os: "test"), loader: loader)
    }

    @Test("switch refreshes in place under the refresh lock")
    func switchRefreshesInPlaceUnderTheRefreshLock() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        stand.fixture.setAssignments(["a-1", "a-2"])
        let before = try #require(try stand.store.record(for: stand.workspace.description))
        let old = try await auth.accessToken()
        let generation = await auth.generation
        // A refresh is in flight when the switch is asked for: the switch waits for it.
        clock.advance(10_000)
        stand.fixture.setDelay(0.3)
        let started = Date()
        let refreshing = Task { try await auth.accessToken() }
        try await Task.sleep(for: .milliseconds(50))
        #expect(await auth.switchAssignment(to: "a-2") == .switched)
        #expect(Date().timeIntervalSince(started) >= 0.55, "the switch ran beside the refresh")
        let refreshed = try await refreshing.value
        #expect(stand.fixture.refreshCount == 2)
        #expect(stand.fixture.switches == ["a-2"])
        // The rotated record is stored as a refresh's is: same key, new refresh token.
        let after = try #require(try stand.store.record(for: stand.workspace.description))
        #expect(after.refreshToken != before.refreshToken)
        #expect(after.dpopKey == before.dpopKey)
        // A new binding and its token; no new grant, nothing revoked, the session goes on.
        #expect(await auth.generation == generation + 1)
        let current = try await auth.accessToken()
        #expect(current != old && current != refreshed)
        #expect(stand.fixture.revoked.isEmpty)
        #expect(stand.ends.all.isEmpty)
    }

    @Test("step-up signs in with select_account")
    func stepUpSignsInWithSelectAccount() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        stand.fixture.setAssignments(["a-1", "a-2"], stepUp: ["a-2"])
        let before = try #require(try stand.store.record(for: stand.workspace.description))
        #expect(await auth.switchAssignment(to: "a-2") == .stepUp)
        // A refused switch spends nothing.
        #expect(try stand.store.record(for: stand.workspace.description) == before)
        // Today's form: a sign-in with prompt=select_account, which replaces the old session.
        let context = try await stand.context()
        let browser = FixtureBrowser(issuer: stand.fixture)
        let signedIn = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys)
            .run(with: browser, prompt: .selectAccount)
        let sent = try #require(browser.authorizeURLs.first)
        #expect(URLComponents(url: sent, resolvingAgainstBaseURL: false)?.queryItems?.contains(URLQueryItem(name: "prompt", value: "select_account")) == true)
        try await auth.adopt(signedIn)
        #expect(stand.fixture.revoked == [before.refreshToken])
        #expect(stand.ends.all.isEmpty)
    }

    @Test("step-up without a live refresh sends nothing")
    func noLiveRefreshIsAStepUp() async throws {
        let clock = TestClock()
        let stand = Stand(refreshExpiresIn: 3_600, clock: clock)
        let auth = try await stand.signedIn { clock.now }
        stand.fixture.setAssignments(["a-1", "a-2"])
        clock.advance(3_601)
        #expect(await auth.switchAssignment(to: "a-2") == .stepUp)
        #expect(stand.fixture.switches.isEmpty)
    }

    @Test("invalid target changes nothing")
    func invalidTargetChangesNothing() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        stand.fixture.setAssignments(["a-1"])
        let before = try #require(try stand.store.record(for: stand.workspace.description))
        let token = try await auth.accessToken()
        let generation = await auth.generation
        #expect(await auth.switchAssignment(to: "someone-elses") == .invalidTarget)
        #expect(stand.fixture.switches == ["someone-elses"])
        #expect(try stand.store.record(for: stand.workspace.description) == before)
        #expect(await auth.generation == generation)
        #expect(try await auth.accessToken() == token)
        #expect(stand.ends.all.isEmpty)
        // Another failure changes nothing either.
        stand.fixture.setAssignments(["a-1", "a-2"])
        stand.fixture.scriptToken([.answer(503, ["error": "temporarily_unavailable"])])
        #expect(await auth.switchAssignment(to: "a-2") == .failed)
        #expect(try stand.store.record(for: stand.workspace.description) == before)
        #expect(try await auth.accessToken() == token)
    }

    @Test("invalid grant ends the session")
    func invalidGrantEndsTheSession() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        stand.fixture.setAssignments(["a-1", "a-2"])
        stand.fixture.revokeAll()
        #expect(await auth.switchAssignment(to: "a-2") == .ended)
        #expect(stand.ends.all == [.expired])
        #expect(stand.store.workspaces.isEmpty)
        await #expect(throws: AuthError.signedOut) { try await auth.accessToken() }
        // A 401 ends it the same way.
        let other = Stand()
        let second = try await other.signedIn()
        other.fixture.setAssignments(["a-1", "a-2"])
        other.fixture.scriptToken([.answer(401, [:])])
        #expect(await second.switchAssignment(to: "a-2") == .ended)
        #expect(other.ends.all == [.expired])
    }

    @Test("a request refused under the old binding is not replayed")
    func aRequestRefusedUnderTheOldBindingIsNotReplayed() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        stand.fixture.setAssignments(["a-1", "a-2"])
        let old = try await auth.accessToken()
        let loader = HoldingLoader(.unauthorized)
        let port = http(stand, auth, loader)
        // The switch is on the wire; a request starts with the old binding's token and is refused.
        stand.fixture.setDelay(0.3)
        let switching = Task { await auth.switchAssignment(to: "a-2") }
        try await Task.sleep(for: .milliseconds(50))
        let url = try #require(URL(string: "https://kelta.example/acme/api/things"))
        await #expect(throws: HttpPortError.cancelled) {
            try await port.send(HttpRequest(method: "POST", url: url, body: Data("{}".utf8), timeoutMs: 5_000))
        }
        #expect(await switching.value == .switched)
        // Sent once, with the old token: never replayed with the new binding's.
        #expect(loader.bearers == ["Bearer \(old)"])
        // And after the switch, the old token is never swapped for a new one.
        await #expect(throws: AuthError.switched) { try await auth.rejected(token: old) }
    }

    @Test("switch cancels in-flight requests")
    func switchCancelsInFlightRequests() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        stand.fixture.setAssignments(["a-1", "a-2"])
        let loader = HoldingLoader(.hang)
        let port = http(stand, auth, loader)
        let url = try #require(URL(string: "https://kelta.example/acme/api/things"))
        let pending = Task { try await port.send(HttpRequest(method: "GET", url: url, timeoutMs: 30_000)) }
        let requests = try #require(auth.requests)
        for _ in 0..<100 where loader.bearers.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
        #expect(requests.count == 1)
        #expect(await auth.switchAssignment(to: "a-2") == .switched)
        await #expect(throws: HttpPortError.cancelled) { try await pending.value }
        // Cancelled, not retried.
        #expect(loader.bearers.count == 1)
        #expect(requests.count == 0)
    }
}
