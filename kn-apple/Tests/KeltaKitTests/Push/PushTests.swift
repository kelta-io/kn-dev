// Push on the device (kn-dev spec p8/02 R53, R54): the registration body, the re-registration on
// a changed token, the delete at sign-out, what the device keeps, and the `kn` member of a push.
import Foundation
@testable import KeltaKit
import Synchronization
import Testing

/// Answers `POST /acme/api/notify/push-devices` with a row per token and records every request.
final class RegistryHttp: HttpPort {
    let asked = Mutex<[HttpRequest]>([])
    let status: Int

    init(status: Int = 201) {
        self.status = status
    }

    func send(_ request: HttpRequest) async throws(HttpPortError) -> HttpResponse {
        asked.withLock { $0.append(request) }
        if request.method == "DELETE" { return HttpResponse(status: 204) }
        let token = (try? JSONValue.parse(data: request.body ?? Data()))?["data"]?["attributes"]?["token"]?.string ?? ""
        let answer: JSONValue = [
            "data": [
                "type": "push-devices", "id": .string("0190a0c0-0000-7000-8000-\(token.prefix(12))"),
                "attributes": ["platform": "apple", "environment": "sandbox", "appId": "ABCDE12345.test.kelta", "locale": "en-GB"],
            ],
        ]
        return HttpResponse(status: status, headers: ["Content-Type": "application/vnd.api+json"], body: answer.data)
    }

    func upload(_ request: HttpRequest, allowedOrigins: Set<String>) async throws(HttpPortError) -> HttpResponse {
        throw .invalidRequest("no uploads")
    }

    var requests: [HttpRequest] { asked.withLock { $0 } }
}

@MainActor @Suite struct PushRegistrationTests {
    static let build = PushBuild(appId: "ABCDE12345.test.kelta", environment: .sandbox)
    static let tokenA = Data((0 ..< 32).map { UInt8($0) })
    static let tokenB = Data((0 ..< 32).map { UInt8(255 - $0) })

    func device() -> DeviceState {
        let name = "kn.test.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return DeviceState(defaults: defaults)
    }

    @Test func registersTheDeviceWithTheContractsBody() async throws {
        let http = RegistryHttp()
        let pushes = PushRegistrations(device: device(), build: Self.build)
        #expect(await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en-GB", http: http))
        let request = try #require(http.requests.first)
        #expect(request.method == "POST")
        #expect(request.url.absoluteString == "https://kelta.example/acme/api/notify/push-devices")
        #expect(request.headers["Content-Type"] == "application/vnd.api+json")
        #expect(request.timeoutMs > 0)
        let body = try JSONValue.parse(data: try #require(request.body))
        #expect(body == [
            "data": [
                "type": "push-devices",
                "attributes": [
                    "platform": "apple",
                    "token": .string(pushTokenHex(Self.tokenA)),
                    "environment": "sandbox",
                    "appId": "ABCDE12345.test.kelta",
                    "locale": "en-GB",
                ],
            ],
        ])
        #expect(pushTokenHex(Self.tokenA).count == 64)
        #expect(pushTokenHex(Self.tokenA) == pushTokenHex(Self.tokenA).lowercased())
    }

    @Test func theSameTokenIsNotSentAgainWithinADay() async {
        let http = RegistryHttp()
        var clock = Date(timeIntervalSince1970: 1_790_000_000)
        let pushes = PushRegistrations(device: device(), build: Self.build, now: { clock })
        await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: http)
        await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: http)
        #expect(http.requests.count == 1)
        clock += PushRegistrations.refreshAfter + 1
        await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: http)
        #expect(http.requests.count == 2)
    }

    @Test func aChangedTokenRegistersAgainAndDeletesTheOldRow() async throws {
        let http = RegistryHttp()
        let pushes = PushRegistrations(device: device(), build: Self.build)
        await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: http)
        await pushes.register(token: Self.tokenB, workspace: workspace(), locale: "en", http: http)
        let methods = http.requests.map(\.method)
        #expect(methods == ["POST", "POST", "DELETE"])
        let deleted = try #require(http.requests.last)
        #expect(deleted.url.path() == "/acme/api/notify/push-devices/0190a0c0-0000-7000-8000-\(pushTokenHex(Self.tokenA).prefix(12))")
    }

    @Test func signOutDeletesTheRowAndForgetsIt() async throws {
        let http = RegistryHttp()
        let pushes = PushRegistrations(device: device(), build: Self.build)
        await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: http)
        #expect(pushes.isRegistered(workspace()))
        await pushes.unregister(workspace: workspace(), http: http)
        #expect(!pushes.isRegistered(workspace()))
        let request = try #require(http.requests.last)
        #expect(request.method == "DELETE")
        #expect(request.body == nil)
        // A second sign-out sends nothing.
        await pushes.unregister(workspace: workspace(), http: http)
        #expect(http.requests.count == 2)
    }

    @Test func eachWorkspaceKeepsItsOwnRegistration() async {
        let http = RegistryHttp()
        let pushes = PushRegistrations(device: device(), build: Self.build)
        let other = KeltaKitTests.workspace("https://kelta.example/globex")
        await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: http)
        await pushes.register(token: Self.tokenA, workspace: other, locale: "en", http: http)
        #expect(http.requests.count == 2)
        await pushes.unregister(workspace: other, http: http)
        #expect(pushes.isRegistered(workspace()))
        #expect(!pushes.isRegistered(other))
    }

    @Test func aRefusedRegistrationIsNotRemembered() async {
        let http = RegistryHttp(status: 422)
        let pushes = PushRegistrations(device: device(), build: Self.build)
        #expect(await !pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: http))
        #expect(!pushes.isRegistered(workspace()))
    }

    /// No record data, and not even the token: the device keeps a digest under its closed key.
    @Test func theDeviceKeepsNoTokenAndOnlyItsKeys() async {
        let state = device()
        let pushes = PushRegistrations(device: state, build: Self.build)
        await pushes.register(token: Self.tokenA, workspace: workspace(), locale: "en", http: RegistryHttp())
        #expect(Set(state.storedKeys()).isSubset(of: Set(DeviceKey.allCases.map(\.rawValue))))
        let stored = "\(state.defaults.dictionaryRepresentation())"
        #expect(!stored.contains(pushTokenHex(Self.tokenA)))
    }

    @Test func theEnvironmentComesFromApsEnvironment() {
        #expect(PushEnvironment(apsEnvironment: "production") == .production)
        #expect(PushEnvironment(apsEnvironment: "development") == .sandbox)
        #expect(PushEnvironment(apsEnvironment: "") == nil)
        #expect(PushBuild.isAppId("ABCDE12345.com.example.app"))
        // An unsigned build's app id has no team: it registers nothing.
        #expect(!PushBuild.isAppId(".test.kn-apple.unsigned"))
        #expect(!PushBuild.isAppId("abcde12345.com.example"))
    }
}

struct PushPayloadTests {
    @Test func theKnMemberNamesTheWorkspaceAndTheRoute() throws {
        let userInfo: [AnyHashable: Any] = [
            "aps": ["alert": ["title": "Approval waiting", "body": "Deal 42"], "thread-id": "approvals", "mutable-content": 1],
            "kn": [
                "workspace": "https://kelta.example/acme", "notificationId": "0190a0c0-0000-7000-8000-000000000001",
                "route": "core.app.record", "params": ["collection": "deals", "id": "42"],
            ],
        ]
        let payload = try #require(PushPayload(userInfo: userInfo))
        #expect(payload.workspace == workspace())
        #expect(payload.notificationId == "0190a0c0-0000-7000-8000-000000000001")
        #expect(payload.route == RouteRef(route: "core.app.record", params: ["collection": "deals", "id": "42"]))
    }

    @Test func aPushWithoutKnOrWithABadWorkspaceOpensNothing() {
        #expect(PushPayload(userInfo: ["aps": ["alert": "x"]]) == nil)
        #expect(PushPayload(userInfo: ["kn": ["workspace": "http://kelta.example/acme", "notificationId": "1", "route": "core.home"]]) == nil)
        #expect(PushPayload(userInfo: ["kn": ["workspace": "https://kelta.example/acme/x", "notificationId": "1", "route": "core.home"]]) == nil)
        #expect(PushPayload(userInfo: ["kn": ["workspace": "https://kelta.example/acme", "notificationId": "1", "route": ""]]) == nil)
        #expect(PushPayload(userInfo: ["kn": ["workspace": "https://kelta.example/acme", "notificationId": "1", "route": "r", "params": ["id": 4]]]) == nil)
    }

    @Test func paramsAreOptional() throws {
        let payload = try #require(PushPayload(userInfo: ["kn": ["workspace": "https://kelta.example/acme", "notificationId": "1", "route": "core.home"]]))
        #expect(payload.route.params.isEmpty)
    }
}

@MainActor @Suite struct PushReadMarkTests {
    @Test func aTapMarksTheRowReadOnce() async throws {
        let http = RegistryHttp(status: 200)
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(await PushReadMark.send(notificationId: "0190a0c0-0000-7000-8000-000000000001", workspace: workspace(), http: http, now: now))
        let request = try #require(http.requests.first)
        #expect(http.requests.count == 1)
        #expect(request.method == "PATCH")
        #expect(request.url.absoluteString == "https://kelta.example/acme/api/notifications/0190a0c0-0000-7000-8000-000000000001")
        let body = try JSONValue.parse(data: try #require(request.body))
        #expect(body["data"]?["type"]?.string == "notifications")
        #expect(body["data"]?["attributes"]?["readAt"]?.string == "2027-01-15T08:00:00.000Z")
    }

    @Test func aNotFoundIsSilent() async {
        // A push-only send has no inbox row: the id is the delivery's.
        let http = RegistryHttp(status: 404)
        #expect(await PushReadMark.send(notificationId: "delivery-1", workspace: workspace(), http: http) == false)
        #expect(http.requests.count == 1)
    }

    @Test func anEmptyIdSendsNothing() async {
        let http = RegistryHttp(status: 200)
        #expect(await PushReadMark.send(notificationId: "", workspace: workspace(), http: http) == false)
        #expect(http.requests.isEmpty)
    }
}

struct CompatibilityTests {
    @Test func versionsCompareAsNumbers() throws {
        #expect(try #require(PlatformVersion("2026.11.2")) < #require(PlatformVersion("2026.11.10")))
        #expect(try #require(PlatformVersion("2026.9.9")) < #require(PlatformVersion("2026.10.0")))
        #expect(try #require(PlatformVersion("2027.1.0")) > #require(PlatformVersion("2026.12.99")))
        #expect(PlatformVersion("2026.11") == nil)
        #expect(PlatformVersion("2026.11.x") == nil)
        #expect(PlatformVersion("2026..1") == nil)
    }

    /// R59: only a minimum above the app's version stops it.
    @Test func aMinVersionAboveTheAppShowsUpdateRequiredOnly() {
        let key = Compatibility.minVersionKey
        #expect(Compatibility.updateRequired(settings: [key: "2026.12.0"], appVersion: "2026.11.4"))
        #expect(!Compatibility.updateRequired(settings: [key: "2026.11.4"], appVersion: "2026.11.4"))
        #expect(!Compatibility.updateRequired(settings: [key: "2026.10.0"], appVersion: "2026.11.4"))
        #expect(!Compatibility.updateRequired(settings: [key: nil], appVersion: "2026.11.4"))
        #expect(!Compatibility.updateRequired(settings: [:], appVersion: "2026.11.4"))
        #expect(!Compatibility.updateRequired(settings: [key: "soon"], appVersion: "2026.11.4"))
        #expect(Compatibility.updateRequired(settings: [key: "2026.1.0"], appVersion: "dev"))
    }
}
