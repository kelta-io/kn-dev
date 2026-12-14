import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// Spec p8/03 R35–R38, R40, R42, R43: the real `WorkspaceAuth` against `FixtureIssuer`, which
/// verifies every proof and rotates the family as kn-identity does (R9).
struct WorkspaceAuthTests {
    @Test func aTokenNearExpiryRefreshes() async throws {
        let clock = TestClock()
        let stand = Stand(accessTTL: 900, clock: clock)
        let auth = try await stand.signedIn { clock.now }
        let first = try await auth.accessToken()
        #expect(try await auth.accessToken() == first)
        #expect(stand.fixture.refreshCount == 0)
        clock.advance(900 - 59)
        let second = try await auth.accessToken()
        #expect(second != first)
        #expect(stand.fixture.refreshCount == 1)
    }

    @Test func theSkewIsAQuarterOfAShortLifetime() {
        #expect(WorkspaceAuth.skew(900) == 60)
        #expect(WorkspaceAuth.skew(120) == 30)
    }

    @Test func tenConcurrentCallersShareOneRefresh() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        clock.advance(10_000)
        stand.fixture.setDelay(0.3)
        let tokens = try await withThrowingTaskGroup(of: String.self) { group in
            for _ in 0..<10 { group.addTask { try await auth.accessToken() } }
            var all: [String] = []
            for try await token in group { all.append(token) }
            return all
        }
        #expect(Set(tokens).count == 1)
        #expect(stand.fixture.refreshCount == 1)
    }

    @Test func theRefreshTokenIsStoredBeforeTheAccessTokenIsUsed() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        let before = try #require(try stand.store.record(for: stand.workspace.description))
        clock.advance(10_000)
        _ = try await auth.accessToken()
        let after = try #require(try stand.store.record(for: stand.workspace.description))
        #expect(after.refreshToken != before.refreshToken)
        #expect(after.dpopKey == before.dpopKey)
        #expect(stand.store.writes == 2)
    }

    @Test func aFailedWriteRevokesAndWipes() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        clock.advance(10_000)
        stand.store.failNextWrites(true)
        await #expect(throws: AuthError.signedOut) { try await auth.accessToken() }
        #expect(stand.fixture.revoked.count == 1)
        #expect(stand.store.workspaces.isEmpty)
        #expect(stand.ends.all == [.storeFailed])
    }

    @Test func aFailedFirstWriteRevokesTheNewGrant() async throws {
        let stand = Stand()
        let context = try await stand.context()
        let auth = stand.auth(context)
        let signedIn = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: FixtureBrowser(issuer: stand.fixture))
        stand.store.failNextWrites(true)
        await #expect(throws: SignInError.storeFailed) { try await auth.adopt(signedIn) }
        #expect(stand.fixture.revoked == [signedIn.record.refreshToken])
    }

    /// kn-dev spec p9/02 C16: `shell.switch-assignment` signs in again with `select_account`;
    /// the new session replaces the old, whose grant is revoked as sign-out revokes it.
    @Test func aReplacingSignInRevokesTheOldGrant() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        let old = try #require(try stand.store.record(for: stand.workspace.description)).refreshToken
        let context = try await stand.context()
        let switched = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys)
            .run(with: FixtureBrowser(issuer: stand.fixture), prompt: .selectAccount)
        try await auth.adopt(switched)
        #expect(stand.fixture.revoked == [old])
        #expect(try stand.store.record(for: stand.workspace.description)?.refreshToken == switched.record.refreshToken)
        #expect(stand.store.pendingRevocations().isEmpty)
        #expect(try await auth.accessToken() == switched.accessToken)
        #expect(stand.ends.all.isEmpty)
    }

    @Test func aReplacedGrantThatCannotBeRevokedIsKeptPending() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        let old = try #require(try stand.store.record(for: stand.workspace.description)).refreshToken
        let context = try await stand.context()
        let switched = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys)
            .run(with: FixtureBrowser(issuer: stand.fixture), prompt: .selectAccount)
        stand.fixture.setOffline(true)
        try await auth.adopt(switched)
        #expect(stand.fixture.revoked.isEmpty)
        #expect(stand.store.pendingRevocations()[stand.workspace.description]?.refreshToken == old)
        #expect(try stand.store.record(for: stand.workspace.description)?.refreshToken == switched.record.refreshToken)
        stand.fixture.setOffline(false)
        await AuthSessions(store: stand.store, transport: stand.transport).sendPendingRevocations(allowLoopbackHTTP: false)
        #expect(stand.fixture.revoked == [old])
        #expect(stand.store.pendingRevocations().isEmpty)
    }

    /// A switch whose new record cannot be stored keeps the old session and revokes only the new
    /// grant.
    @Test func aFailedReplacingWriteKeepsTheOldGrant() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        let old = try #require(try stand.store.record(for: stand.workspace.description)).refreshToken
        let context = try await stand.context()
        let switched = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys)
            .run(with: FixtureBrowser(issuer: stand.fixture), prompt: .selectAccount)
        stand.store.failNextWrites(true)
        await #expect(throws: SignInError.storeFailed) { try await auth.adopt(switched) }
        stand.store.failNextWrites(false)
        #expect(stand.fixture.revoked == [switched.record.refreshToken])
        #expect(try stand.store.record(for: stand.workspace.description)?.refreshToken == old)
        #expect(await auth.isSignedIn)
    }

    @Test func aTimeoutKeepsTheRecordAndTheRetryPresentsTheSameToken() async throws {
        let clock = TestClock()
        let stand = Stand(deadline: 0.3, clock: clock)
        let auth = try await stand.signedIn { clock.now }
        let stored = try #require(try stand.store.record(for: stand.workspace.description)).refreshToken
        clock.advance(10_000)
        stand.fixture.scriptToken([.hang])
        await #expect(throws: AuthError.unavailable) { try await auth.accessToken() }
        #expect(try stand.store.record(for: stand.workspace.description)?.refreshToken == stored)
        // The lost answer's successor was never used, so the issuer takes the same token again (R9).
        let token = try await auth.accessToken()
        #expect(!token.isEmpty)
        #expect(stand.fixture.refreshCount == 2)
        #expect(stand.ends.all.isEmpty)
    }

    @Test func aLostAnswerIsRetriedAsR9Says() async throws {
        // The issuer rotated but the answer never arrived: presenting the spent token again
        // supersedes the unused successor instead of revoking the family.
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        let spent = try #require(try stand.store.record(for: stand.workspace.description)).refreshToken
        clock.advance(10_000)
        _ = try await auth.accessToken()
        let rotated = try #require(try stand.store.record(for: stand.workspace.description))
        // Put the spent token back, as if the rotation's answer had been lost.
        var lost = rotated
        lost.refreshToken = spent
        try stand.store.write(lost, for: stand.workspace.description)
        let again = stand.auth(try await stand.context()) { clock.now }
        #expect(await again.restore() == .signedIn)
        _ = try await again.accessToken()
        #expect(stand.ends.all.isEmpty)
    }

    @Test func invalidGrantSignsOutEveryWindow() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let sessions = AuthSessions(store: stand.store, transport: stand.transport)
        let shared = try await stand.signedIn { clock.now }
        let windowA = await sessions.session(for: stand.workspace.description) { shared }
        let windowB = await sessions.session(for: stand.workspace.description) { Issue.record("a second session"); return shared }
        #expect(windowA === windowB)
        clock.advance(10_000)
        stand.fixture.revokeAll()
        await #expect(throws: AuthError.signedOut) { try await windowA.accessToken() }
        await #expect(throws: AuthError.signedOut) { try await windowB.accessToken() }
        #expect(stand.ends.all == [.expired])
        #expect(stand.store.workspaces.isEmpty)
        #expect(stand.fixture.refreshCount == 1)
    }

    @Test func invalidDpopProofIsRetriedOnceThenUnavailable() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        clock.advance(10_000)
        stand.fixture.scriptToken([.answer(400, ["error": "invalid_dpop_proof"])])
        #expect(!(try await auth.accessToken()).isEmpty)
        stand.fixture.scriptToken([.answer(400, ["error": "invalid_dpop_proof"]), .answer(400, ["error": "invalid_dpop_proof"])])
        clock.advance(10_000)
        await #expect(throws: AuthError.unavailable) { try await auth.accessToken() }
        #expect(!stand.store.workspaces.isEmpty)
    }

    @Test func a503IsUnavailableAndKeepsTheRecord() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        clock.advance(10_000)
        stand.fixture.scriptToken([.answer(503, ["error": "temporarily_unavailable"])])
        await #expect(throws: AuthError.unavailable) { try await auth.accessToken() }
        #expect(!stand.store.workspaces.isEmpty)
    }

    @Test func rejectedRefreshesOnceForTheCurrentTokenAndHandsANewerOne() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        let first = try await auth.accessToken()
        let second = try await auth.rejected(token: first)
        #expect(second != first)
        #expect(stand.fixture.refreshCount == 1)
        // A 401 for the old token after the refresh: the newer token, no refresh.
        #expect(try await auth.rejected(token: first) == second)
        #expect(stand.fixture.refreshCount == 1)
    }

    @Test func unauthorizedWipesWithoutARevocation() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        await auth.unauthorized()
        #expect(stand.store.workspaces.isEmpty)
        #expect(stand.fixture.revoked.isEmpty)
        #expect(stand.ends.all == [.unauthorized])
        await #expect(throws: AuthError.signedOut) { try await auth.accessToken() }
    }

    @Test func anOfflineStartRefreshesNothingUntilAPath() async throws {
        let stand = Stand()
        _ = try await stand.signedIn()
        let requests = stand.fixture.requests.count
        let auth = stand.auth(try await stand.context(), online: false)
        #expect(await auth.restore() == .signedIn)
        await #expect(throws: AuthError.unavailable) { try await auth.accessToken() }
        // Only the discovery of the context above: nothing reached the token endpoint.
        #expect(!stand.fixture.requests.dropFirst(requests).contains("POST /acme/oauth2/token"))
        #expect(stand.fixture.refreshCount == 0)
        await auth.setOnline(true)
        // One refresh on the first path.
        for _ in 0..<50 where stand.fixture.refreshCount == 0 { try await Task.sleep(for: .milliseconds(20)) }
        #expect(stand.fixture.refreshCount == 1)
        _ = try await auth.accessToken()
        #expect(stand.fixture.refreshCount == 1)
        // A network error never deletes the record.
        #expect(!stand.store.workspaces.isEmpty)
    }

    @Test func anExpiredFamilyWipesWithoutARequest() async throws {
        let clock = TestClock()
        let stand = Stand(refreshExpiresIn: 3_600, clock: clock)
        _ = try await stand.signedIn { clock.now }
        let requests = stand.fixture.requests.count
        clock.advance(3_601)
        let auth = stand.auth(try await stand.context()) { clock.now }
        #expect(await auth.restore() == .expired)
        #expect(stand.store.workspaces.isEmpty)
        // Only the discovery call above: no token request.
        #expect(stand.fixture.requests.dropFirst(requests) == ["GET /acme/.well-known/openid-configuration"])
    }

    @Test func everyIssuerCallHasATenSecondDeadline() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        _ = try await auth.rejected(token: try await auth.accessToken())
        await auth.signOut()
        #expect(URLSessionIssuerTransport.deadline == 10)
        #expect(!stand.fixture.requestTimeouts.isEmpty)
        #expect(stand.fixture.requestTimeouts.allSatisfy { $0 == 10 })
        // And the deadline is enforced, not only set.
        let short = Stand(deadline: 0.2)
        short.fixture.scriptToken([.hang])
        let started = ContinuousClock.now
        let answer = try? await short.transport.send(FormBody.request(URL(string: short.fixture.tokenEndpoint)!, []))
        #expect(answer == nil)
        #expect(ContinuousClock.now - started < .seconds(3))
    }

    @Test func twoWorkspacesKeepSeparateRecordsAndKeys() async throws {
        let store = InMemoryKeychain()
        let acme = Stand(slug: "acme", store: store)
        let beta = Stand(slug: "beta", store: store)
        let a = try await acme.signedIn()
        let b = try await beta.signedIn()
        let recordA = try #require(try store.record(for: acme.workspace.description))
        let recordB = try #require(try store.record(for: beta.workspace.description))
        #expect(recordA.dpopKey != recordB.dpopKey)
        #expect(recordA.issuer != recordB.issuer)
        // Signing out of one leaves the other.
        await a.signOut()
        #expect(store.workspaces == [beta.workspace.description])
        #expect(!(try await b.rejected(token: try await b.accessToken())).isEmpty)
        #expect(beta.ends.all.isEmpty)
    }

    @Test func aMovedIssuerWipesBeforeSendingAToken() async throws {
        let stand = Stand()
        _ = try await stand.signedIn()
        let moved = FixtureIssuer(slug: "acme")
        let context = try await SignInContext.discover(
            workspace: stand.workspace, config: moved.shellConfig, appScheme: appScheme,
            transport: moved.transport(), allowLoopbackHTTP: false
        )
        let auth = WorkspaceAuth(context: context, store: stand.store, transport: moved.transport(), keys: softwareKeys)
        #expect(await auth.restore() == .issuerMoved)
        #expect(stand.store.workspaces.isEmpty)
        await #expect(throws: AuthError.signedOut) { try await auth.accessToken() }
        #expect(!moved.requests.contains("POST /acme/oauth2/token"))
        // Another client id moves it too.
        _ = try await stand.signedIn()
        let renamed = try await stand.context()
        let other = SignInContext(workspace: renamed.workspace, issuer: renamed.issuer, clientId: "acme-app", appScheme: appScheme, metadata: renamed.metadata)
        #expect(await WorkspaceAuth(context: other, store: stand.store, transport: stand.transport, keys: softwareKeys).restore() == .issuerMoved)
    }
}
