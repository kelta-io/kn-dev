// A report page's address in the app (kn-dev spec p11/02 R29, R40): the parameters a link carries,
// what the core writes back, Back and Forward over them, and the link that is copied.
import Foundation
import Testing
@testable import KeltaKit

@MainActor @Suite struct PageParametersTests {
    @Test func aLinkCarriesOnlyItsParameters() throws {
        let url = try #require(URL(string: "https://kn.example.test/acme/app/reports/rpt1?p.stage=lost&p.name=A+%26+B&token=x&p.stage=won&p.empty"))
        #expect(PageParameters.of(url) == ["p.stage": "lost", "p.name": "A & B", "p.empty": ""])
        #expect(PageParameters.of(try #require(URL(string: "https://kn.example.test/acme/app/reports/rpt1"))).isEmpty)
    }

    @Test func eachChangeIsAnEntryBackUndoes() {
        let page = PageParameters(query: ["p.stage": "lost", "tab": "x"])
        #expect(page.current == ["p.stage": "lost"])
        #expect(!page.canGoBack && !page.canGoForward)
        page.write(["p.stage": "won"])
        page.write(["p.stage": "won"])
        page.write([:])
        #expect(page.steps == 0)
        page.back()
        #expect(page.current == ["p.stage": "won"])
        page.back()
        #expect(page.current == ["p.stage": "lost"])
        #expect(!page.canGoBack && page.canGoForward)
        page.back()
        #expect(page.steps == 2)
        page.forward()
        #expect(page.current == ["p.stage": "won"])
        page.write(["p.stage": "open"])
        #expect(!page.canGoForward)
        // A link to the open page is a new entry the page is told of; the same values are not.
        let steps = page.steps
        page.visit(["p.stage": "open"])
        #expect(page.steps == steps)
        page.visit(["p.stage": "won", "tab": "x"])
        #expect(page.steps == steps + 1 && page.current == ["p.stage": "won"])
    }

    @Test func aPageOpensOnTheValuesItWasLeftWith() {
        let page = PageParameters(query: ["p.stage": "lost"])
        page.write(["p.owner": "u1"])
        #expect(page.placed(in: ["reportPage": ["id": "rpt1"], "query": ["p.stage": "lost", "tab": "x"]] as JSONValue)
            == ["reportPage": ["id": "rpt1"], "query": ["p.owner": "u1", "tab": "x"]])
        // Any other target keeps its shape.
        #expect(page.placed(in: ["view": "acme.page"] as JSONValue) == ["view": "acme.page"])
    }

    @Test func thePagesLeftAreForgotten() {
        let book = PageParametersBook()
        let page = book.page("a", query: [:])
        page.write(["p.stage": "won"])
        #expect(book.page("a", query: [:]) === page)
        book.keep(["a"])
        #expect(book.page("a", query: [:]) === page)
        book.keep(["b"])
        #expect(book.page("a", query: [:]).current.isEmpty)
    }

    private static func manifest() throws -> WorkspaceManifest {
        let document: JSONValue = [
            "data": ["type": "ui-manifests", "attributes": ["version": "1"]],
            "included": [
                ["type": "ui-routes", "id": "r1", "attributes": [
                    "name": "core.app.report", "path": "/app/reports/:id", "area": "app",
                    "target": ["kind": "component", "ref": "kn.report-page", "params": ["id": ["$route": "id"]]],
                ]],
                ["type": "ui-routes", "id": "r2", "attributes": [
                    "name": "core.app.report-draft", "path": "/app/report-drafts/:id", "area": "app",
                    "target": ["kind": "component", "ref": "kn.report-page", "params": ["draft": ["$route": "id"]]],
                ]],
            ],
        ]
        return try #require(WorkspaceManifest(document: document, settings: [:]))
    }

    @Test func aReportsTargetAlwaysHasAnAddress() throws {
        let manifest = try Self.manifest()
        #expect(manifest.coreTarget(route: "core.app.report", params: ["id": "rpt1"])?["query"] == [:])
        #expect(manifest.coreTarget(route: "core.app.report", params: ["id": "rpt1"], query: ["p.stage": "won"])?["query"] == ["p.stage": "won"])
        // A draft's page is the same component, given its draft (kn-dev spec p11/03 R41).
        let draft = manifest.coreTarget(route: "core.app.report-draft", params: ["id": "d1"])
        #expect(draft?["component"] == ["key": "kn.report-page", "props": ["draft": ["$route": "id"]]])
        #expect(draft?["params"] == ["id": "d1"] && draft?["query"] == [:])
    }

    /// A link opens its report on its parameters, and Copy link gives the same page without them.
    @Test func aReportsLinkOpensItAndIsCopiedWithoutItsParameters() async throws {
        let (session, http, _) = ManifestReadTests.make()
        var document = try JSONValue.parse(data: ManifestReadTests.manifest("1").body).object ?? [:]
        var data = document["data"]?.object ?? [:]
        data["relationships"] = ["routes": ["data": [["type": "ui-routes", "id": "r1"]]]]
        document["data"] = .object(data)
        document["included"] = [
            ["type": "ui-routes", "id": "r1", "attributes": [
                "name": "core.app.report", "path": "/app/reports/:id", "area": "app",
                "target": ["kind": "component", "ref": "kn.report-page", "params": ["id": ["$route": "id"]]],
            ]],
        ]
        http.set(ManifestReadTests.manifestPath, HttpResponse(status: 200, headers: ["Content-Type": "application/vnd.api+json"], body: JSONValue.object(document).data))
        try await session.start()
        defer { session.stop() }
        session.open(link: try #require(URL(string: "https://kn.example.test/acme/app/reports/rpt1?p.stage=won&token=x")))
        #expect(session.navigation?.route == RouteRef(route: "core.app.report", params: ["id": "rpt1"], query: ["p.stage": "won"]))
        #expect(session.webURL(route: "core.app.report", params: ["id": "rpt1"])?.absoluteString == "https://kn.example.test/acme/app/reports/rpt1")
        #expect(session.webURL(route: "core.app.report", params: ["id": "a/b c"])?.absoluteString == "https://kn.example.test/acme/app/reports/a%2Fb%20c")
        // No address: a param without a value, a value that is a dot segment, an unknown route.
        #expect(session.webURL(route: "core.app.report", params: [:]) == nil)
        #expect(session.webURL(route: "core.app.report", params: ["id": ".."]) == nil)
        #expect(session.webURL(route: "core.app.none", params: [:]) == nil)
    }

    /// The core reads the address, writes a change back into it, and takes the address again when Back
    /// undoes the change.
    @Test func theCoreReadsAndWritesTheAddress() async throws {
        let fixture = try CoreRuntimeTests.fixture("models/kn.report-page.json")
        let steps = try #require(fixture["steps"]?.array)
        func body(_ step: Int) throws -> HttpResponse {
            HttpResponse(status: 200, headers: ["Content-Type": "application/vnd.api+json"], body: try #require(steps[step]["input"]?["result"]?["body"]).data)
        }
        let http = TableHttp(["/acme/api/reports/rpt1": try body(1), "/acme/api/report-runs": try body(2)])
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
        try runtime.start()
        defer { runtime.stop() }
        let page = PageParameters(query: ["p.stage": "open"])
        let view = try runtime.open(
            target: page.placed(in: ["reportPage": ["id": "rpt1"], "query": [:]]), sizeClass: "regular",
            onParameters: { page.write($0) }
        )
        func value() -> String? { view.store.node("report-param-1")?.model?["value"]?.string }
        #expect(await CoreRuntimeTests.until { value() == "open" }, "the page did not read its address")
        #expect(page.current == ["p.stage": "open"])
        try view.dispatch(node: "report-param-1", name: "change", payload: ["value": "won"])
        #expect(await CoreRuntimeTests.until { page.current == ["p.stage": "won"] }, "the change did not reach the address")
        page.back()
        try runtime.routeQuery(view, page.placed(in: [:]))
        #expect(await CoreRuntimeTests.until { value() == "open" }, "Back did not reach the page")
        #expect(page.current == ["p.stage": "open"] && page.canGoForward)
        // The run was asked for with the address's value each time.
        let asked = http.asked.withLock { $0 }.filter { $0.method == "POST" }.compactMap(\.body).compactMap { try? JSONValue.parse(data: $0) }
        #expect(asked.first?["data"]?["attributes"]?["parameters"]?["stage"] == "open")
        // The address is the page's, never a navigation, and a closed page takes nothing more.
        #expect(effects.routes.isEmpty)
        runtime.close(view)
        runtime.perform(["kind": "routeQuery", "history": "parameters", "session": .string(view.id), "query": ["p.stage": "won"]])
        #expect(page.current == ["p.stage": "open"])
    }
}
