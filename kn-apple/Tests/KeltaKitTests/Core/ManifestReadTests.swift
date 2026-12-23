// The workspace's reads (kn-dev spec p8/02 R38, R49): the manifest, the client settings and the
// messages at sign-in; the app menus and the home route for the chrome; a re-read on
// `manifest.changed` and on a foreground after more than 5 minutes, never sooner.
import Foundation
@testable import KeltaKit
import KeltaKitTesting
import Synchronization
import Testing

final class ManualClock: ClockPort {
    let date = Mutex(Date(timeIntervalSince1970: 1_790_000_000))
    func now() -> Date { date.withLock { $0 } }
    func deviceTimeZone() -> String { "Europe/Berlin" }
    func advance(_ seconds: TimeInterval) { date.withLock { $0 += seconds } }
}

@MainActor @Suite struct ManifestReadTests {
    static let manifestPath = "/acme/api/ui/manifest"

    static func menu(_ name: String, region: JSONValue, order: Int, items: JSONValue) -> JSONValue {
        [
            "type": "ui-menus", "id": .string("0190a0c0-0000-7000-8000-00000000000\(order)"),
            "attributes": [
                "name": .string(name), "displayName": .string(name.capitalized), "description": nil, "icon": nil,
                "region": region, "sortOrder": .number(Double(order)), "items": items,
            ],
            "links": ["self": "/acme/api/ui-menus/x"],
        ]
    }

    static func manifest(_ version: String) -> HttpResponse {
        let document: JSONValue = [
            "jsonapi": ["version": "1.1"],
            "data": [
                "type": "ui-manifests", "id": "019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001",
                "attributes": ["version": .string(version), "messagesVersion": "1", "home": "core.home", "moduleRoutes": [], "safeModeAvailable": false],
                "links": ["self": "/acme/api/ui/manifest"],
            ],
            "included": [
                menu("sales", region: "app", order: 2, items: [
                    ["key": "deals", "label": "Deals", "route": "core.app.list", "params": ["collection": "deals"]],
                    ["key": "more", "label": "More", "children": [["key": "leads", "label": "Leads", "route": "core.app.list", "params": ["collection": "leads"]]]],
                ]),
                menu("home", region: "app", order: 1, items: [["key": "start", "label": "Start", "route": "core.home"]]),
                menu("me", region: "user", order: 1, items: [["key": "out", "label": "Sign out", "action": "shell.sign-out"]]),
                menu("bar", region: "bar", order: 1, items: [
                    ["key": "bell", "label": "Inbox", "icon": "bell", "route": "core.app.inbox", "count": ["collection": "notifications", "filters": [["field": "readAt", "op": "isnull", "value": true]]]],
                ]),
            ],
        ]
        return HttpResponse(status: 200, headers: ["Content-Type": "application/vnd.api+json"], body: document.data)
    }

    static func make(clock: ManualClock = ManualClock(), locale: AppleLocale = AppleLocale(tag: "en-US")) -> (WorkspaceSession, TableHttp, FakeTransport) {
        let http = TableHttp([
            manifestPath: manifest("1"),
            "/acme/api/me/settings": HttpResponse(status: 200, body: ([
                "data": [["type": "settings", "id": "calendar.week-start", "attributes": ["key": "calendar.week-start", "value": 0]]],
            ] as JSONValue).data),
            "/acme/api/ui/messages": HttpResponse(status: 200, body: ([
                "data": ["type": "ui-message-catalogs", "id": "en", "attributes": ["messages": ["acme.greeting": "Hello"]]],
            ] as JSONValue).data),
        ])
        let transport = FakeTransport()
        let session = WorkspaceSession(
            workspace: try! WorkspaceURL.parse("https://kn.example.test/acme"),
            http: http, auth: StubAuth(), clock: clock, locale: locale,
            transport: transport, toasts: ToastCenter(announce: { _, _ in }, sleep: { _ in }),
            openURL: { _ in }, onSignedOut: {}
        )
        return (session, http, transport)
    }

    @Test func theBundledCatalogIsTheCompiledOne() throws {
        let catalog = try JSONValue.parse(try CoreCatalog.bundled())
        let keys = Set(catalog.array?.compactMap { $0["key"]?.string } ?? [])
        #expect(keys.isSuperset(of: ["kn.page", "kn.stat", "kn.table", "kn.file-input"]))
    }

    @Test func signInReadsTheManifestAndTheChromeReadsItsMenus() async throws {
        let (session, http, _) = Self.make()
        try await session.start()
        defer { session.stop() }
        let manifest = try #require(session.manifest)
        #expect(manifest.home == "core.home")
        #expect(manifest.appMenus.map(\.name) == ["home", "sales"])
        #expect(manifest.userMenus.map(\.name) == ["me"])
        #expect(manifest.appMenus[1].items.flatMap(\.links).map(\.id) == ["deals", "leads"])
        #expect(manifest.appMenus[1].items[0].target == ["route": "core.app.list", "params": ["collection": "deals"]])
        #expect(manifest.settings["calendar.week-start"] == 0)
        #expect(manifest.document["data"]?["attributes"]?["settings"] == ["calendar.week-start": 0])
        #expect(http.reads(Self.manifestPath) == 1)
        #expect(session.runtime != nil)
    }

    /// Kn-dev spec p8/32 R17: each core instance gets its own 32 hex digits, so its idempotency
    /// keys differ from another instance's.
    @Test("WorkspaceSession passes a seed") func passesASeed() async throws {
        func seed(_ session: WorkspaceSession) throws -> String {
            let seed = try #require(session.hostContext?["seed"]?.string)
            #expect(seed.count == 32 && seed.allSatisfy(\.isHexDigit))
            return seed
        }
        let (session, _, _) = Self.make()
        try await session.start()
        defer { session.stop() }
        let first = try seed(session)
        // A new core (a switch of assignment restarts it) is a new seed, and so is another session.
        try await session.restart()
        #expect(try seed(session) != first)
        let (other, _, _) = Self.make()
        try await other.start()
        defer { other.stop() }
        #expect(try seed(other) != first)
    }

    /// Kn-dev spec p8/27 R14, R15: the `bar` region's links are toolbar buttons, at most five, with
    /// no badge; they are not the app's or the user's menus.
    @Test func theBarRegionIsItsOwnMenu() async throws {
        let (session, _, _) = Self.make()
        try await session.start()
        defer { session.stop() }
        let manifest = try #require(session.manifest)
        #expect(manifest.barMenus.map(\.name) == ["bar"])
        #expect(manifest.barLinks.map(\.id) == ["bell"])
        #expect(manifest.appMenus.map(\.name) == ["home", "sales"])
        #expect(manifest.userMenus.map(\.name) == ["me"])
    }

    /// Kn-dev spec p8/14 R29: the principal's `locale` wins over the device's; null keeps the
    /// device's, and a locale the app was given (a test's) is never replaced.
    @Test func thePrincipalsLocaleWinsOverTheDevice() async throws {
        func me(_ locale: JSONValue) -> HttpResponse {
            HttpResponse(status: 200, body: ([
                "data": ["type": "principals", "id": "0190a0c0-0000-7000-8000-0000000000aa", "attributes": ["timeZone": nil, "locale": locale]],
            ] as JSONValue).data)
        }
        let (german, http, _) = Self.make(locale: AppleLocale())
        http.set("/acme/api/me", me("de-DE"))
        try await german.start()
        defer { german.stop() }
        #expect(http.reads("/acme/api/me") == 1)
        #expect(german.hostLocale?.locale.identifier(.bcp47) == "de-DE")
        #expect(german.hostLocale?.format(spec: #"{"kind":"number","value":"1234.5","digits":1}"#) == "1.234,5")

        let (device, deviceHttp, _) = Self.make(locale: AppleLocale())
        deviceHttp.set("/acme/api/me", me(nil))
        try await device.start()
        defer { device.stop() }
        #expect(device.hostLocale?.followsDevice == true)

        let (pinned, pinnedHttp, _) = Self.make()
        pinnedHttp.set("/acme/api/me", me("de-DE"))
        try await pinned.start()
        defer { pinned.stop() }
        #expect(pinned.hostLocale?.locale.identifier(.bcp47) == "en-US")
        #expect(pinnedHttp.reads("/acme/api/me") == 0)

        #expect(AppleLocale().principal("pt_BR").locale.identifier(.bcp47) == "pt-BR")
        #expect(AppleLocale().principal("de-DE; drop").followsDevice)
        #expect(AppleLocale().principal("").followsDevice)
    }

    @Test func manifestChangedReReads() async throws {
        let (session, http, transport) = Self.make()
        try await session.start()
        defer { session.stop() }
        #expect(await RealtimeTests.until { transport.socket(0) != nil })
        http.set(Self.manifestPath, Self.manifest("2"))
        transport.socket(0)?.push(["type": "manifest.changed"])
        #expect(await RealtimeTests.until { session.manifest?.version == "2" })
    }

    @Test func foregroundAfter5MinutesReReads() async throws {
        let clock = ManualClock()
        let (session, http, _) = Self.make(clock: clock)
        try await session.start()
        defer { session.stop() }
        clock.advance(4 * 60)
        session.foreground()
        await session.settled()
        #expect(http.reads(Self.manifestPath) == 1)
        clock.advance(2 * 60)
        session.foreground()
        await session.settled()
        #expect(http.reads(Self.manifestPath) == 2)
    }

    /// W3: the manifest's `watchViews` become the watch home's entries, each a view target.
    @Test func watchViewsAreReadAsViewTargets() throws {
        let document: JSONValue = [
            "data": ["type": "ui-manifests", "attributes": [
                "version": "1",
                "watchViews": [["name": "ops.watch-summary", "title": "Summary"], ["name": "ops.untitled"], ["title": "no name"]],
            ]],
        ]
        let manifest = try #require(WorkspaceManifest(document: document, settings: [:]))
        #expect(manifest.watchViews.map(\.name) == ["ops.watch-summary", "ops.untitled"])
        #expect(manifest.watchViews.map(\.title) == ["Summary", "ops.untitled"])
        #expect(manifest.watchViews.first?.target == ["kind": "view", "ref": "ops.watch-summary"])
        let none: JSONValue = ["data": ["type": "ui-manifests", "attributes": ["version": "1"]]]
        #expect(try #require(WorkspaceManifest(document: none, settings: [:])).watchViews.isEmpty)
    }

    @Test func aCompactWindowShowsHomeAndAtMostFourTabs() throws {
        func manifest(menus: Int) throws -> WorkspaceManifest {
            let included: [JSONValue] = (1 ... max(1, menus)).prefix(menus).map {
                Self.menu("m\($0)", region: "app", order: $0, items: [])
            }
            let document: JSONValue = [
                "data": ["type": "ui-manifests", "attributes": ["version": "1", "home": "core.home"]],
                "included": .array(included),
            ]
            return try #require(WorkspaceManifest(document: document, settings: [:]))
        }
        let few = ChromeTabs.of(try manifest(menus: 3), homeTitle: "Home")
        #expect(few.tabs.map(\.id) == ["$home", "m1", "m2", "m3"])
        #expect(few.more.isEmpty)
        let many = ChromeTabs.of(try manifest(menus: 6), homeTitle: "Home")
        #expect(many.tabs.map(\.id) == ["$home", "m1", "m2"])
        #expect(many.more.map(\.name) == ["m3", "m4", "m5", "m6"])
    }

    @Test func densityRoamsAsTheCallersOwnSetting() async throws {
        let (session, http, _) = Self.make()
        try await session.start()
        defer { session.stop() }
        http.set("/acme/api/me/setting-values", HttpResponse(status: 409, body: ([
            "errors": [["status": "409", "code": "CONFLICT", "meta": ["id": "v-1"]]],
        ] as JSONValue).data))
        http.set("/acme/api/me/setting-values/v-1", HttpResponse(status: 200))
        try await session.writeOwnSetting("ui.density", "compact")
        let writes = http.asked.withLock { $0.filter { $0.method != "GET" } }
        #expect(writes.map(\.method) == ["POST", "PATCH"])
        #expect(writes.last?.url.path() == "/acme/api/me/setting-values/v-1")
        let patch = try JSONValue.parse(data: try #require(writes.last?.body))
        #expect(patch == ["data": ["type": "setting-values", "id": "v-1", "attributes": ["value": "compact"]]])
    }

    @Test func apiTokensOpensItsWebPage() async throws {
        let (session, http, _) = Self.make()
        #expect(session.apiTokensURL == nil)
        var document = try JSONValue.parse(data: try #require(http.answers.withLock { $0[Self.manifestPath]?.body }))
        if case .object(var root) = document, case .array(var included)? = root["included"] {
            included.append(["type": "ui-routes", "id": "r1", "attributes": ["name": "core.account.tokens", "path": "/account/tokens"]])
            root["included"] = .array(included)
            document = .object(root)
        }
        http.set(Self.manifestPath, HttpResponse(status: 200, body: document.data))
        try await session.start()
        defer { session.stop() }
        #expect(session.apiTokensURL?.absoluteString == "https://kn.example.test/acme/account/tokens")
    }
}
