import Foundation
import Security
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// Spec p8/03 R30, R31, R33: the keychain record and its wipes.
struct SessionStoreTests {
    @Test func theRecordHasAfterFirstUnlockThisDeviceOnlyNotSynchronizableAndTheDataProtectionKeychain() {
        let store = KeychainSessionStore(bundleId: "io.example.kelta")
        #expect(store.service == "io.example.kelta.session")
        #expect(store.pendingService == "io.example.kelta.revoke-pending")
        let attributes = KeychainSessionStore.attributes(service: store.service, account: "https://kelta.example/acme")
        #expect(attributes[kSecClass as String] as? String == kSecClassGenericPassword as String)
        #expect(attributes[kSecAttrAccount as String] as? String == "https://kelta.example/acme")
        #expect(attributes[kSecAttrSynchronizable as String] as? Bool == false)
        // No shared access group (R31).
        #expect(attributes[kSecAttrAccessGroup as String] == nil)
        #if os(macOS)
        #expect(attributes[kSecUseDataProtectionKeychain as String] as? Bool == true)
        #endif
        #expect(KeychainSessionStore.protection[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
    }

    @Test func theRecordIsVersionOneJSON() throws {
        let record = SessionRecord(issuer: "https://a.example/acme", clientId: "kelta-native", refreshToken: "rt", dpopKey: StoredKey(kind: .software, data: Data([1, 2])), refreshExpiresAt: nil)
        let object = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(record)) as? [String: Any])
        #expect(Set(object.keys) == ["v", "issuer", "clientId", "refreshToken", "dpopKey"])
        #expect(object["v"] as? Int == 1)
    }

    @Test func theKeyDiffersPerWorkspace() async throws {
        let store = InMemoryKeychain()
        _ = try await Stand(slug: "acme", store: store).signedIn()
        _ = try await Stand(slug: "beta", store: store).signedIn()
        let keys = try store.workspaces.map { try #require(try store.record(for: $0)).dpopKey }
        #expect(Set(keys.map(\.data)).count == 2)
    }

    @Test func theFirstLaunchAfterInstallDeletesOldItems() throws {
        let suite = "kn-test-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let device = DeviceState(defaults: defaults)
        let store = InMemoryKeychain()
        let left = SessionRecord(issuer: "https://a.example/acme", clientId: "kelta-native", refreshToken: "old", dpopKey: StoredKey(kind: .software, data: Data()), refreshExpiresAt: nil)
        try store.write(left, for: "https://kelta.example/acme")
        try store.addPendingRevocation(PendingRevocation(issuer: "https://a.example/acme", clientId: "kelta-native", refreshToken: "old"), for: "https://kelta.example/acme")
        AuthSessions.firstLaunch(store: store, device: device)
        #expect(store.workspaces.isEmpty)
        #expect(store.pendingRevocations().isEmpty)
        #expect(device.installed)
        // Later launches keep the records.
        try store.write(left, for: "https://kelta.example/acme")
        AuthSessions.firstLaunch(store: store, device: device)
        #expect(store.workspaces == ["https://kelta.example/acme"])
    }

    @Test func invalidGrantWipes() async throws {
        let clock = TestClock()
        let stand = Stand(clock: clock)
        let auth = try await stand.signedIn { clock.now }
        clock.advance(10_000)
        stand.fixture.revokeAll()
        _ = try? await auth.accessToken()
        #expect(stand.store.workspaces.isEmpty)
    }

    @Test func workspaceRemovalWipes() async throws {
        let stand = Stand()
        let sessions = AuthSessions(store: stand.store, transport: stand.transport)
        let auth = try await stand.signedIn()
        _ = await sessions.session(for: stand.workspace.description) { auth }
        await sessions.remove(stand.workspace.description)
        #expect(stand.store.workspaces.isEmpty)
        #expect(stand.fixture.revoked.count == 1)
        #expect(await sessions.session(for: stand.workspace.description) == nil)
    }

    @Test func anUnreadableRecordIsDeleted() async throws {
        let stand = Stand()
        _ = try await stand.signedIn()
        var record = try #require(try stand.store.record(for: stand.workspace.description))
        record.dpopKey = StoredKey(kind: .software, data: Data([0]))
        try stand.store.write(record, for: stand.workspace.description)
        #expect(await stand.auth(try await stand.context()).restore() == .none)
        #expect(stand.store.workspaces.isEmpty)
    }
}

/// Spec p8/03 R34: sign-out's calls, in order, then the wipe whatever they answered.
struct SignOutTests {
    final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var seen: [String] = []
        var all: [String] { lock.withLock { seen } }
        func add(_ value: String) { lock.withLock { seen.append(value) } }
    }

    @Test func deletesThePushDeviceRevokesThenWipes() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        let token = try await auth.accessToken()
        let refresh = try #require(try stand.store.record(for: stand.workspace.description)).refreshToken
        let calls = Calls()
        let fixture = stand.fixture
        await auth.signOut { bearer in
            calls.add("push \(bearer == token)")
            calls.add("revoked before push: \(fixture.revoked.count)")
        }
        #expect(calls.all == ["push true", "revoked before push: 0"])
        #expect(stand.fixture.revoked == [refresh])
        #expect(stand.store.workspaces.isEmpty)
        #expect(stand.store.pendingRevocations().isEmpty)
        #expect(stand.ends.all == [.signedOut])
        await #expect(throws: AuthError.signedOut) { try await auth.accessToken() }
    }

    @Test func offlineKeepsRevokePendingAndSendsItAtTheNextForeground() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        let refresh = try #require(try stand.store.record(for: stand.workspace.description)).refreshToken
        stand.fixture.setOffline(true)
        await auth.signOut()
        #expect(stand.store.workspaces.isEmpty)
        #expect(stand.store.pendingRevocations()[stand.workspace.description]?.refreshToken == refresh)
        let sessions = AuthSessions(store: stand.store, transport: stand.transport)
        // Still offline: kept.
        await sessions.sendPendingRevocations(allowLoopbackHTTP: false)
        #expect(stand.store.pendingRevocations().count == 1)
        stand.fixture.setOffline(false)
        await sessions.sendPendingRevocations(allowLoopbackHTTP: false)
        #expect(stand.store.pendingRevocations().isEmpty)
        #expect(stand.fixture.revoked == [refresh])
    }

    @Test func revokePendingIsNeverUsedToRefresh() async throws {
        let stand = Stand()
        let auth = try await stand.signedIn()
        stand.fixture.setOffline(true)
        await auth.signOut()
        stand.fixture.setOffline(false)
        let fresh = stand.auth(try await stand.context())
        #expect(await fresh.restore() == .none)
        await #expect(throws: AuthError.signedOut) { try await fresh.accessToken() }
        #expect(stand.fixture.refreshCount == 0)
    }
}
