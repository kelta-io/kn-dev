// Where a workspace's session lives on the device (kn-dev spec p8/03 R31, R33, R34): one keychain
// record per workspace, service `<bundle id>.session`, account the workspace key, and at most one
// `revoke-pending` item per workspace when a sign-out could not reach the issuer. The access
// token is never stored (R32).
import Foundation
import Security

/// A workspace's record (R31): `{v: 1, issuer, clientId, refreshToken, dpopKey, refreshExpiresAt}`.
public struct SessionRecord: Codable, Equatable, Sendable {
    public var v = 1
    public var issuer: String
    public var clientId: String
    public var refreshToken: String
    public var dpopKey: StoredKey
    /// When the family's refresh token expires, when the issuer said (`refresh_expires_in`).
    public var refreshExpiresAt: Date?

    public init(issuer: String, clientId: String, refreshToken: String, dpopKey: StoredKey, refreshExpiresAt: Date?) {
        self.issuer = issuer
        self.clientId = clientId
        self.refreshToken = refreshToken
        self.dpopKey = dpopKey
        self.refreshExpiresAt = refreshExpiresAt
    }
}

/// A sign-out whose revocation did not reach the issuer (R34). It is only ever revoked, never
/// used to refresh. `clientId` is the public client's id that RFC 7009 needs with the token.
public struct PendingRevocation: Codable, Equatable, Sendable {
    public var v = 1
    public var issuer: String
    public var clientId: String
    public var refreshToken: String

    public init(issuer: String, clientId: String, refreshToken: String) {
        self.issuer = issuer
        self.clientId = clientId
        self.refreshToken = refreshToken
    }
}

public enum SessionStoreError: Error, Equatable, Sendable {
    /// The keychain refused the operation (its `OSStatus`).
    case keychain(Int32)
    /// A stored item is not a record this app writes.
    case unreadable
}

/// The device's session storage; `InMemoryKeychain` (KeltaKitTesting) implements it for tests.
public protocol SessionStore: Sendable {
    func record(for workspace: String) throws(SessionStoreError) -> SessionRecord?
    func write(_ record: SessionRecord, for workspace: String) throws(SessionStoreError)
    func deleteRecord(for workspace: String)
    func pendingRevocations() -> [String: PendingRevocation]
    func addPendingRevocation(_ pending: PendingRevocation, for workspace: String) throws(SessionStoreError)
    func deletePendingRevocation(for workspace: String)
    /// Every item of the app's services: the first launch after an install (R33).
    func deleteEverything()
}

/// The keychain (R31): a generic password per item, `AfterFirstUnlockThisDeviceOnly`, never
/// synchronized, the data protection keychain on macOS, the app's default access group only.
public final class KeychainSessionStore: SessionStore {
    public let service: String
    public let pendingService: String

    /// - Parameter bundleId: the app's bundle id; the services are `<bundle id>.session` and
    ///   `<bundle id>.revoke-pending`.
    public init(bundleId: String) {
        service = "\(bundleId).session"
        pendingService = "\(bundleId).revoke-pending"
    }

    /// The attributes of every item this store writes, without its data (R31).
    public static func attributes(service: String, account: String?) -> [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrSynchronizable as String: false,
        ]
        if let account { query[kSecAttrAccount as String] = account }
        #if os(macOS)
        query[kSecUseDataProtectionKeychain as String] = true
        #endif
        return query
    }

    /// Set on every write: readable after the first unlock, on this device only (R31).
    public static var protection: [String: Any] {
        [kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
    }

    public func record(for workspace: String) throws(SessionStoreError) -> SessionRecord? {
        guard let data = try read(service: service, account: workspace) else { return nil }
        guard let record = try? JSONDecoder().decode(SessionRecord.self, from: data), record.v == 1 else {
            throw .unreadable
        }
        return record
    }

    public func write(_ record: SessionRecord, for workspace: String) throws(SessionStoreError) {
        guard let data = try? JSONEncoder().encode(record) else { throw .unreadable }
        try store(data, service: service, account: workspace)
    }

    public func deleteRecord(for workspace: String) {
        SecItemDelete(Self.attributes(service: service, account: workspace) as CFDictionary)
    }

    public func pendingRevocations() -> [String: PendingRevocation] {
        var query = Self.attributes(service: pendingService, account: nil)
        query[kSecMatchLimit as String] = kSecMatchLimitAll
        query[kSecReturnAttributes as String] = true
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let items = result as? [[String: Any]]
        else { return [:] }
        var pending: [String: PendingRevocation] = [:]
        for item in items {
            guard let account = item[kSecAttrAccount as String] as? String, let data = item[kSecValueData as String] as? Data,
                  let value = try? JSONDecoder().decode(PendingRevocation.self, from: data)
            else { continue }
            pending[account] = value
        }
        return pending
    }

    public func addPendingRevocation(_ pending: PendingRevocation, for workspace: String) throws(SessionStoreError) {
        guard let data = try? JSONEncoder().encode(pending) else { throw .unreadable }
        try store(data, service: pendingService, account: workspace)
    }

    public func deletePendingRevocation(for workspace: String) {
        SecItemDelete(Self.attributes(service: pendingService, account: workspace) as CFDictionary)
    }

    public func deleteEverything() {
        SecItemDelete(Self.attributes(service: service, account: nil) as CFDictionary)
        SecItemDelete(Self.attributes(service: pendingService, account: nil) as CFDictionary)
    }

    private func read(service: String, account: String) throws(SessionStoreError) -> Data? {
        var query = Self.attributes(service: service, account: account)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = result as? Data else { throw .keychain(status) }
        return data
    }

    private func store(_ data: Data, service: String, account: String) throws(SessionStoreError) {
        let query = Self.attributes(service: service, account: account)
        var update = Self.protection
        update[kSecValueData as String] = data
        var status = SecItemUpdate(query as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var add = query
            add.merge(update) { _, new in new }
            status = SecItemAdd(add as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw .keychain(status) }
    }
}
