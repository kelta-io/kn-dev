// Push registration (kn-dev spec p8/02 R52, R54): the device's APNs token is registered with
// kn-notify's device registry (`/{slug}/api/notify/push-devices`, JSON:API) once per signed-in
// workspace, again when the token changes or a day has passed, and deleted at sign-out. The app id
// and the APNs environment are build facts (Info.plist `KNAppIdentifier`, `KNPushEnvironment`,
// both filled from `KN_*` build settings), never the user's choice. Only the device row's id, a
// digest of the token and the time it was sent are kept, under one device-only key: no record data.
import CryptoKit
import Foundation

/// The APNs environment of this build, from its `aps-environment` entitlement's value.
public enum PushEnvironment: String, Sendable, Equatable {
    case production
    case sandbox

    /// `aps-environment` is `production` or `development`; the registry names the latter `sandbox`.
    public init?(apsEnvironment: String) {
        switch apsEnvironment {
        case "production": self = .production
        case "development", "sandbox": self = .sandbox
        default: return nil
        }
    }
}

/// What the build says about push: its app id (`<TEAMID>.<bundle id>`) and environment.
public struct PushBuild: Sendable, Equatable {
    public let appId: String
    public let environment: PushEnvironment

    public init(appId: String, environment: PushEnvironment) {
        self.appId = appId
        self.environment = environment
    }

    /// The build's facts, or `nil` for a build that cannot receive pushes (no team: an unsigned
    /// CI or simulator build, whose app id has no team prefix).
    public static func of(_ bundle: Bundle = .main) -> PushBuild? {
        guard let appId = bundle.object(forInfoDictionaryKey: "KNAppIdentifier") as? String,
              let environment = (bundle.object(forInfoDictionaryKey: "KNPushEnvironment") as? String).flatMap(PushEnvironment.init(apsEnvironment:)),
              isAppId(appId)
        else { return nil }
        return PushBuild(appId: appId, environment: environment)
    }

    /// `native.apple.app-ids`' pattern: ten upper-case letters or digits, a dot, a bundle id.
    public static func isAppId(_ text: String) -> Bool {
        text.wholeMatch(of: /[A-Z0-9]{10}\.[A-Za-z0-9.-]+/) != nil
    }
}

/// The lower-case hex of an APNs device token, as the registry takes it.
public func pushTokenHex(_ token: Data) -> String {
    token.map { String(format: "%02x", $0) }.joined()
}

/// One workspace's registration as the device remembers it.
struct PushRecord: Equatable {
    var id: String
    /// SHA-256 of the token's hex: a changed token registers again; the token itself is not kept.
    var tokenDigest: String
    var sentAt: Date
}

/// Registers and deletes this device's push token, per workspace.
@MainActor
public final class PushRegistrations {
    /// A registration older than this is sent again, so a row the server pruned comes back.
    public static let refreshAfter: TimeInterval = 24 * 60 * 60
    static let timeoutMs: UInt32 = 15_000

    private let device: DeviceState
    private let build: PushBuild
    private let now: () -> Date

    public init(device: DeviceState, build: PushBuild, now: @escaping () -> Date = Date.init) {
        self.device = device
        self.build = build
        self.now = now
    }

    /// Registers `token` for `workspace` unless the same token was sent within a day.
    /// - Returns: whether the registry holds the device now.
    @discardableResult
    public func register(token: Data, workspace: WorkspaceURL, locale: String, http: any HttpPort) async -> Bool {
        let hex = pushTokenHex(token)
        let digest = Self.digest(hex)
        let key = workspace.description
        if let known = device.pushRecords[key], known.tokenDigest == digest, now().timeIntervalSince(known.sentAt) < Self.refreshAfter {
            return true
        }
        let body: JSONValue = [
            "data": [
                "type": "push-devices",
                "attributes": [
                    "platform": "apple",
                    "token": .string(hex),
                    "environment": .string(build.environment.rawValue),
                    "appId": .string(build.appId),
                    "locale": .string(locale),
                ],
            ],
        ]
        guard let response = try? await send("POST", "/api/notify/push-devices", body: body, workspace: workspace, http: http),
              response.status == 200 || response.status == 201,
              let id = (try? JSONValue.parse(data: response.body))?["data"]?["id"]?.string, !id.isEmpty
        else { return false }
        // The server keeps one row per token; an older row of this workspace with another token is
        // removed, so a changed token never leaves the old one registered to this user.
        if let known = device.pushRecords[key], known.id != id {
            _ = try? await send("DELETE", "/api/notify/push-devices/\(Self.escape(known.id))", body: nil, workspace: workspace, http: http)
        }
        device.pushRecords[key] = PushRecord(id: id, tokenDigest: digest, sentAt: now())
        return true
    }

    /// Deletes this device's row of `workspace` (sign-out, workspace removal). The device forgets
    /// it whatever the answer: a row left behind is pruned at the next send to it.
    public func unregister(workspace: WorkspaceURL, http: any HttpPort) async {
        let key = workspace.description
        guard let known = device.pushRecords[key] else { return }
        device.pushRecords[key] = nil
        _ = try? await send("DELETE", "/api/notify/push-devices/\(Self.escape(known.id))", body: nil, workspace: workspace, http: http)
    }

    /// Whether `workspace` has a registration on this device.
    public func isRegistered(_ workspace: WorkspaceURL) -> Bool {
        device.pushRecords[workspace.description] != nil
    }

    private func send(_ method: String, _ path: String, body: JSONValue?, workspace: WorkspaceURL, http: any HttpPort) async throws -> HttpResponse {
        guard let url = URL(string: "\(workspace.origin)/\(workspace.slug)\(path)") else { throw HttpPortError.invalidRequest(path) }
        var headers: [String: String] = [:]
        if body != nil { headers["Content-Type"] = "application/vnd.api+json" }
        return try await http.send(HttpRequest(method: method, url: url, headers: headers, body: body?.data, timeoutMs: Self.timeoutMs))
    }

    static func digest(_ hex: String) -> String {
        SHA256.hash(data: Data(hex.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    static func escape(_ id: String) -> String {
        id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed.subtracting(["/"])) ?? id
    }
}

extension DeviceState {
    /// The push registrations of this device, by workspace (R54).
    var pushRecords: [String: PushRecord] {
        get {
            guard let stored = defaults.dictionary(forKey: DeviceKey.pushDevices.rawValue) else { return [:] }
            var out: [String: PushRecord] = [:]
            for (key, value) in stored {
                guard let entry = value as? [String: Any], let id = entry["id"] as? String,
                      let digest = entry["token"] as? String, let sent = entry["sentAt"] as? Date
                else { continue }
                out[key] = PushRecord(id: id, tokenDigest: digest, sentAt: sent)
            }
            return out
        }
        set {
            guard !newValue.isEmpty else {
                defaults.removeObject(forKey: DeviceKey.pushDevices.rawValue)
                return
            }
            let stored = newValue.mapValues { ["id": $0.id, "token": $0.tokenDigest, "sentAt": $0.sentAt] as [String: Any] }
            defaults.set(stored, forKey: DeviceKey.pushDevices.rawValue)
        }
    }
}
