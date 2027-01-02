// The session runtime end to end (kn-dev spec p8/02 R9–R13): a render fixture's view opened through
// the FFI driver, the watch acknowledged, the render read answered by the HTTP port, and the
// main actor's store left holding the core's tree.
import Foundation
import KeltaCore
@testable import KeltaKit
import Synchronization
import Testing

/// An HTTP port that answers from a table by path (a test may change it) and records what it was asked.
final class TableHttp: HttpPort {
    let answers: Mutex<[String: HttpResponse]>
    let asked = Mutex<[HttpRequest]>([])

    init(_ answers: [String: HttpResponse]) {
        self.answers = Mutex(answers)
    }

    func set(_ path: String, _ response: HttpResponse) { answers.withLock { $0[path] = response } }

    func reads(_ path: String) -> Int { asked.withLock { $0.filter { $0.url.path() == path }.count } }

    func send(_ request: HttpRequest) async throws(HttpPortError) -> HttpResponse {
        asked.withLock { $0.append(request) }
        return answers.withLock { $0[request.url.path()] } ?? HttpResponse(status: 404)
    }

    func upload(_ request: HttpRequest, allowedOrigins: Set<String>) async throws(HttpPortError) -> HttpResponse {
        throw .invalidRequest("no uploads here")
    }
}

/// Records every one-way effect; acknowledges a watch with the frame the test gives.
@MainActor final class RecordingEffects: CoreEffects {
    var frames: [JSONValue] = []
    var toasts: [Toast] = []
    var routes: [RouteRef] = []
    var onFrame: ((JSONValue) -> Void)?

    func navigate(_ to: RouteRef, replace: Bool) { routes.append(to) }
    func openExternal(_ url: URL) {}
    func toast(_ toast: Toast) { toasts.append(toast) }
    func focus(node: String, field: String?) {}
    func applyTheme(_ resolved: JSONValue) {}
    func realtimeSend(_ frame: JSONValue) {
        frames.append(frame)
        onFrame?(frame)
    }
    func signedOut() {}
    func confirm(_ prompt: ConfirmPrompt) async -> Bool { false }
}

@MainActor @Suite struct CoreRuntimeTests {
    static func fixture(_ name: String) throws -> JSONValue {
        let data = try Data(contentsOf: Conformance.renderDirectory.appendingPathComponent(name))
        return try JSONValue.parse(data: data)
    }

    /// Waits on the main actor for `done`: up to `seconds`, and for at least 300 looks. The drawing
    /// tests can hold the main actor for a minute, in which the clock runs and nothing awaited can
    /// happen, so the time alone would give up after one look.
    static func until(_ seconds: Double = 60, _ done: () -> Bool) async -> Bool {
        let end = ContinuousClock.now + .seconds(seconds)
        var looks = 0
        while looks < 300 || ContinuousClock.now < end {
            if done() { return true }
            looks += 1
            try? await Task.sleep(for: .milliseconds(10))
        }
        return done()
    }

    @Test func aViewOpensThroughTheDriver() async throws {
        let fixture = try Self.fixture("models/kn.property-list.json")
        let steps = try #require(fixture["steps"]?.array)
        let ack = try #require(steps[1]["input"])
        let read = try #require(steps[2]["input"]?["result"])
        let http = TableHttp([
            "/acme/api/ui-views/acme.page/render": HttpResponse(
                status: 200, headers: ["Content-Type": "application/vnd.api+json"], body: (read["body"] ?? .null).data
            ),
        ])
        let effects = RecordingEffects()
        let runtime = try CoreRuntime(
            catalog: (fixture["catalog"] ?? [:]).text,
            manifest: (fixture["manifest"] ?? [:]).text,
            context: (fixture["context"] ?? [:]).text,
            locale: nil,
            http: http,
            workspace: try WorkspaceURL.parse("https://kn.example.test/acme"),
            effects: effects
        )
        // The view's own `view.subscribe` is acked, by the id the core asked with: another block
        // (the workspace bell's count, kn-dev spec p8/27) may subscribe too, and not first.
        effects.onFrame = { frame in
            guard frame["type"]?.string == "view.subscribe", frame["view"]?.string == "acme.page",
                  let id = frame["subscriptionId"],
                  case .object(var wire) = ack, case .object(var inner)? = wire["frame"]
            else { return }
            inner["subscriptionId"] = id
            wire["frame"] = .object(inner)
            try? runtime.send(.object(wire))
        }
        try runtime.start()
        defer { runtime.stop() }

        let view = try runtime.open(target: ["view": "acme.page"], sizeClass: "regular")
        let drawn = await Self.until { view.store.node("object") != nil }
        #expect(drawn, "the render read never reached the store")
        let wanted = try JSONValue.parse(try #require(try runtime.core.tree(session: view.id)))
        #expect(view.store.tree() == wanted)

        let asked = http.asked.withLock { $0 }
        #expect(asked.map(\.url.absoluteString) == ["https://kn.example.test/acme/api/ui-views/acme.page/render"])
        #expect(asked.first?.method == "GET")
        let subscribes = effects.frames.filter { $0["type"]?.string == "view.subscribe" }
        #expect(subscribes.first?["view"]?.string == "acme.page")
    }

    /// Kn-dev spec p2/34 R9: a model link's `query` (a related list's "show all" filter) reaches
    /// the chrome's navigation with the route and params.
    @Test func aFollowedLinkKeepsItsQuery() throws {
        let fixture = try Self.fixture("models/kn.property-list.json")
        let effects = RecordingEffects()
        let runtime = try CoreRuntime(
            catalog: (fixture["catalog"] ?? [:]).text,
            manifest: (fixture["manifest"] ?? [:]).text,
            context: (fixture["context"] ?? [:]).text,
            locale: nil,
            http: TableHttp([:]),
            workspace: try WorkspaceURL.parse("https://kn.example.test/acme"),
            effects: effects
        )
        let filter = #"[{"field":"account","op":"eq","value":"a1"}]"#
        runtime.follow(["route": "core.app.records", "params": ["collection": "contacts"], "query": ["filter": .string(filter)]])
        runtime.follow(["route": "core.app.record", "params": ["collection": "contacts", "id": "c1"]])
        #expect(effects.routes == [
            RouteRef(route: "core.app.records", params: ["collection": "contacts"], query: ["filter": filter]),
            RouteRef(route: "core.app.record", params: ["collection": "contacts", "id": "c1"]),
        ])
    }

    /// Kn-dev spec p8/34 R2: a list's address write opens nothing on a host with no address bar.
    @Test func aRouteQueryOpensNothing() throws {
        let fixture = try Self.fixture("models/kn.property-list.json")
        let effects = RecordingEffects()
        let runtime = try CoreRuntime(
            catalog: (fixture["catalog"] ?? [:]).text,
            manifest: (fixture["manifest"] ?? [:]).text,
            context: (fixture["context"] ?? [:]).text,
            locale: nil,
            http: TableHttp([:]),
            workspace: try WorkspaceURL.parse("https://kn.example.test/acme"),
            effects: effects
        )
        runtime.perform(["kind": "routeQuery", "session": "s1", "query": ["sort": "name"]])
        #expect(effects.routes.isEmpty)
    }

    @Test func theHostRepeatsThePathRule() {
        #expect(CoreHost.pathAllowed("/api/records/x"))
        #expect(CoreHost.pathAllowed("/modules/billing/invoices"))
        #expect(!CoreHost.pathAllowed("/ui/shell/config.json"))
        #expect(!CoreHost.pathAllowed("//evil.example/api/x"))
        #expect(!CoreHost.pathAllowed("/api/../admin"))
        #expect(!CoreHost.pathAllowed("/api/%2e%2e/admin"))
        #expect(!CoreHost.pathAllowed("/api/a%2Fb"))
        #expect(!CoreHost.pathAllowed("/api/x?y=1"))
        #expect(!CoreHost.pathAllowed("/api/x y"))
    }

    @Test func externalLinksAreClosed() {
        #expect(CoreHost.externalAllowed("https://example.org/a") != nil)
        #expect(CoreHost.externalAllowed("mailto:someone@example.org") != nil)
        #expect(CoreHost.externalAllowed("tel:+15550100") != nil)
        #expect(CoreHost.externalAllowed("javascript:alert(1)") == nil)
        #expect(CoreHost.externalAllowed("https://user:pw@example.org/") == nil)
        #expect(CoreHost.externalAllowed("file:///etc/passwd") == nil)
        #expect(CoreHost.externalAllowed("mailto:") == nil)
    }

    @Test func anAnswerCarriesOnlyTheCoresHeaders() throws {
        let text = CoreHost.answer(HttpResponse(
            status: 201,
            headers: ["etag": "\"v2\"", "Content-Type": "application/vnd.api+json", "Set-Cookie": "a=b"],
            body: Data(#"{"data":null}"#.utf8)
        ))
        let answer = try JSONValue.parse(text)
        #expect(answer == ["status": 201, "headers": ["ETag": "\"v2\"", "Content-Type": "application/vnd.api+json"], "body": ["data": nil]])
        let empty = try JSONValue.parse(CoreHost.answer(HttpResponse(status: 204)))
        #expect(empty == ["status": 204, "headers": [:]])
    }
}
