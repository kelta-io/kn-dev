// The fixture workspace (kn-dev spec p8/02 R62) held to kn-protocol and driven through the real
// core: the documents it serves keep the contracts' shapes (the field types are the render
// fixture's answer, collections are paged JSON:API documents), and every smoke route reaches a
// ready tree over `WorkspaceHttp` and the fixture's socket, as the app's fixture mode runs it.
// The XCUITest flows (`UITests/SmokeTests.swift`) then only drive the views.
import Foundation
@testable import KeltaKit
import KeltaKitTesting
import Testing

@MainActor @Suite struct FixtureWorkspaceTests {
    @MainActor final class Rig {
        let issuer: FixtureIssuer
        let workspace: FixtureWorkspace
        let session: WorkspaceSession

        init(sections: Int = 100, topics: Int = 100) throws {
            issuer = FixtureIssuer(slug: "acme")
            workspace = FixtureWorkspace(slug: "acme", sections: sections, topicsPerSection: topics)
            issuer.workspace = workspace
            let url = try WorkspaceURL.parse("https://\(issuer.host)/acme")
            let http = WorkspaceHttp(
                workspace: url, auth: StubAuth(), app: AppIdentity(name: "Kelta", version: "0", os: "test"),
                configure: { $0.protocolClasses = [FixtureIssuerProtocol.self] }
            )
            session = WorkspaceSession(
                workspace: url, http: http, auth: StubAuth(), locale: AppleLocale(tag: "en-US"),
                transport: FixtureRealtime(), toasts: ToastCenter(announce: { _, _ in }, sleep: { _ in }),
                openURL: { _ in }, onSignedOut: {}
            )
        }

        func get(_ path: String) throws -> JSONValue {
            let url = try #require(URL(string: "https://\(issuer.host)/acme\(path)"))
            let answer = try #require(workspace.answer(method: "GET", url: url, headers: [:], body: nil))
            return try JSONValue.parse(data: answer.body)
        }

        func open(_ route: String, _ params: [String: String] = [:]) throws -> OpenView {
            // As the chrome opens a route: its row's target (p2/46 R37).
            let runtime = try #require(session.runtime)
            let target = try #require(session.manifest?.coreTarget(route: route, params: params))
            return try runtime.open(target: target, sizeClass: "regular")
        }
    }

    static func until(_ done: () -> Bool) async -> Bool { await CoreRuntimeTests.until(30, done) }

    // MARK: The contracts' shapes

    @Test func theFieldTypesAreTheRenderFixturesAnswer() throws {
        let rig = try Rig(sections: 1, topics: 1)
        let fixture = try CoreRuntimeTests.fixture("models/kn.record-form.json")
        let answer = try #require(fixture["steps"]?.array?.compactMap { step -> JSONValue? in
            let input = step["input"]
            guard input?["id"]?.string == "e6" else { return nil }
            return input?["result"]?["body"]
        }.first)
        #expect(try rig.get("/api/field-types")["data"] == answer["data"])
    }

    @Test func aCollectionIsAPagedJsonApiDocument() throws {
        let rig = try Rig(sections: 1, topics: 1)
        let first = try rig.get("/api/items?sort=name")
        #expect(first["data"]?.array?.count == FixtureWorkspace.defaultPageSize)
        #expect(first["meta"]?["page"] == ["number": 1, "size": 25, "total": 60, "totalPages": 3])
        #expect(first["links"]?["prev"] == .null)
        #expect(first["links"]?["next"]?.string?.contains("page%5Bnumber%5D=2") == true)
        #expect(first["data"]?[0]?["links"]?["self"]?.string == "/acme/api/items/item-001")
        let last = try rig.get("/api/items?sort=name&page%5Bnumber%5D=3")
        #expect(last["data"]?.array?.count == 10)
        #expect(last["links"]?["next"] == .null)
        let found = try rig.get("/api/items?filter%5Bname%5D%5Bicontains%5D=item%2004")
        #expect(found["data"]?.array?.compactMap { $0["id"]?.string } == (40 ... 49).map { String(format: "item-%03d", $0) })
    }

    @Test func theManifestIsAServedOne() throws {
        let rig = try Rig(sections: 1, topics: 1)
        let document = try rig.get("/api/ui/manifest")
        let manifest = try #require(WorkspaceManifest(document: document, settings: [:]))
        #expect(manifest.home == FixtureWorkspace.Names.home)
        #expect(manifest.version.count == 64)
        #expect(manifest.appMenus.map(\.name) == ["work"])
        #expect(manifest.routePaths[FixtureWorkspace.Names.itemsDetail] == "/items/:id")
        let attributes = try #require(document["data"]?["attributes"]?.object)
        #expect(Set(attributes.keys).isSuperset(of: ["version", "messagesVersion", "safeModeAvailable"]))
    }

    /// p2/46 R37's route target, as kn-shell's router builds it from the row: the chrome opens a
    /// component row as `component` (its `$route` bindings left to the core) and a view row as
    /// `view`; a redirect follows its target, an external row opens nothing.
    @Test func aRouteRowBecomesTheCoresTarget() throws {
        func row(_ name: String, _ target: JSONValue) -> JSONValue {
            ["type": "ui-routes", "id": .string(name), "attributes": ["name": .string(name), "path": "/x", "target": target]]
        }
        let document: JSONValue = [
            "data": ["type": "ui-manifests", "attributes": ["version": "1"]],
            "included": [
                row("tenant.a", ["kind": "component", "ref": "kn.record-detail", "params": ["collection": "items", "id": ["$route": "id"]]]),
                row("tenant.b", ["kind": "view", "ref": "tenant.page", "params": ["mode": "full", "wide": true, "deep": ["x": 1]]]),
                row("tenant.c", ["kind": "redirect", "ref": "tenant.b"]),
                row("tenant.d", ["kind": "external", "url": "https://example.org"]),
                row("tenant.loop", ["kind": "redirect", "ref": "tenant.loop"]),
            ],
        ]
        let manifest = try #require(WorkspaceManifest(document: document, settings: [:]))
        #expect(manifest.coreTarget(route: "tenant.a", params: ["id": "r1"]) == [
            "component": ["key": "kn.record-detail", "props": ["collection": "items", "id": ["$route": "id"]]],
            "params": ["id": "r1"],
        ])
        #expect(manifest.coreTarget(route: "tenant.b", params: ["mode": "own"]) == ["view": "tenant.page", "params": ["mode": "own", "wide": "true"]])
        #expect(manifest.coreTarget(route: "tenant.c", params: [:]) == ["view": "tenant.page", "params": ["mode": "full", "wide": "true"]])
        #expect(manifest.coreTarget(route: "tenant.d", params: [:]) == nil)
        #expect(manifest.coreTarget(route: "tenant.loop", params: [:]) == nil)
        // Kn-dev spec p2/34 R9: a link's query is the target's `query`, which the list reads.
        #expect(manifest.coreTarget(route: "tenant.a", params: ["id": "r1"], query: ["filter": "[]"]) == [
            "component": ["key": "kn.record-detail", "props": ["collection": "items", "id": ["$route": "id"]]],
            "params": ["id": "r1"],
            "query": ["filter": "[]"],
        ])
        #expect(manifest.coreTarget(route: "tenant.b", params: [:], query: ["filter": "[]"]) == [
            "view": "tenant.page", "params": ["mode": "full", "wide": "true"], "query": ["filter": "[]"],
        ])
        #expect(manifest.coreTarget(route: "tenant.none", params: [:]) == nil)
    }

    /// A record route opens what kn-shell's record page opens (spec p2/34, ops/ui-ledger R23): the
    /// collection's assigned `detail.page` view when the row asks for slots, then the default
    /// record page, then the generated detail; each gives way on not-found, the default page on
    /// any failure. Any other route is its target alone.
    @Test func aRecordRouteOpensItsPageThenTheDefaultThenTheGenerated() throws {
        func row(_ name: String, _ target: JSONValue, area: String = "app") -> JSONValue {
            ["type": "ui-routes", "id": .string(name),
             "attributes": ["name": .string(name), "path": "/x/:id", "area": .string(area), "target": target]]
        }
        func slot(_ id: String, _ attributes: JSONValue) -> JSONValue {
            ["type": "ui-slot-assignments", "id": .string(id), "attributes": attributes]
        }
        let detail: JSONValue = ["kind": "component", "ref": "kn.record-detail",
                                 "params": ["collection": "deals", "id": ["$route": "id"], "slots": true]]
        let document: JSONValue = [
            "data": ["type": "ui-manifests", "attributes": ["version": "1"],
                     "relationships": ["slotAssignments": ["data": [
                        ["type": "ui-slot-assignments", "id": "s0"], ["type": "ui-slot-assignments", "id": "s1"],
                        ["type": "ui-slot-assignments", "id": "s2"],
                     ]]]],
            "included": [
                row("tenant.deal", detail),
                row("tenant.deal.plain", ["kind": "component", "ref": "kn.record-detail",
                                          "params": ["collection": "deals", "id": ["$route": "recordId"]]]),
                row("tenant.deal.setup", detail, area: "setup"),
                row("tenant.to-deal", ["kind": "redirect", "ref": "tenant.deal"]),
                row("tenant.view", ["kind": "view", "ref": "tenant.page"]),
                // A setup row and another collection's never apply; the first matching row wins.
                slot("s0", ["name": "a", "slot": "detail.page", "area": "setup", "collection": "deals",
                            "target": ["kind": "view", "ref": "tenant.deal.setup-page"]]),
                slot("s1", ["name": "b", "slot": "detail.page", "area": "app", "collection": "deals",
                            "target": ["kind": "view", "ref": "tenant.deal.page"]]),
                slot("s2", ["name": "c", "slot": "detail.page", "area": "app", "collection": "notes",
                            "target": ["kind": "view", "ref": "tenant.note.page"]]),
            ],
        ]
        let manifest = try #require(WorkspaceManifest(document: document, settings: [:]))
        #expect(manifest.slotAssignments.map(\.name) == ["a", "b", "c"])
        let generated = try #require(manifest.coreTarget(route: "tenant.deal", params: ["id": "d1"]))
        let page = RouteOpen(target: ["recordPage": ["collection": "deals"], "params": ["collection": "deals", "id": "d1"]],
                             fallsBackOnFailure: true)
        #expect(manifest.routeOpens(route: "tenant.deal", params: ["id": "d1"]) == [
            RouteOpen(target: ["view": "tenant.deal.page", "params": ["id": "d1"]]), page, RouteOpen(target: generated),
        ])
        // P2/34 R9: a link's query rides on the view and the generated detail, not the default page.
        #expect(manifest.routeOpens(route: "tenant.deal", params: ["id": "d1"], query: ["tab": "notes"]).map(\.target) == [
            ["view": "tenant.deal.page", "params": ["id": "d1"], "query": ["tab": "notes"]], page.target,
            try #require(manifest.coreTarget(route: "tenant.deal", params: ["id": "d1"], query: ["tab": "notes"])),
        ])
        #expect(manifest.routeOpens(route: "tenant.to-deal", params: ["id": "d1"]).map(\.target).first
            == ["view": "tenant.deal.page", "params": ["id": "d1"]])
        // No `slots: true`: no assigned view; the id from the route parameter the row binds.
        #expect(manifest.routeOpens(route: "tenant.deal.plain", params: ["recordId": "d2"]).map(\.target) == [
            ["recordPage": ["collection": "deals"], "params": ["collection": "deals", "id": "d2"]],
            try #require(manifest.coreTarget(route: "tenant.deal.plain", params: ["recordId": "d2"])),
        ])
        #expect(manifest.routeOpens(route: "tenant.deal.setup", params: ["id": "d1"]).first?.target
            == ["view": "tenant.deal.setup-page", "params": ["id": "d1"]])
        #expect(manifest.routeOpens(route: "tenant.view", params: [:]) == [RouteOpen(target: ["view": "tenant.page", "params": [:]])])
        #expect(manifest.routeOpens(route: "tenant.none", params: [:]).isEmpty)
    }

    /// The screen gives way only on its root's not-found, or a failure where the entry says so.
    @Test func theScreenFallsBackOnTheRootsError() throws {
        func root(_ status: String, _ code: String?) -> NodeRecord {
            var members: [String: JSONValue] = ["kind": "root", "status": .string(status)]
            if let code { members["error"] = ["code": .string(code), "retryable": true] }
            return NodeRecord(id: "$root", members: members, slots: [:])
        }
        let opens = [RouteOpen(target: "a"), RouteOpen(target: "b", fallsBackOnFailure: true), RouteOpen(target: "c")]
        #expect(CoreScreen.fallsBack(root: root("error", "VIEW_NOT_FOUND"), step: 0, opens: opens))
        #expect(!CoreScreen.fallsBack(root: root("error", "VIEW_UNAVAILABLE"), step: 0, opens: opens))
        #expect(CoreScreen.fallsBack(root: root("error", "VIEW_UNAVAILABLE"), step: 1, opens: opens))
        #expect(!CoreScreen.fallsBack(root: root("ready", nil), step: 1, opens: opens))
        #expect(!CoreScreen.fallsBack(root: root("error", "VIEW_NOT_FOUND"), step: 2, opens: opens))
    }

    // MARK: The smoke routes through the core

    @Test func everySmokeRouteRendersThroughTheCore() async throws {
        let rig = try Rig()
        try await rig.session.start()
        defer { rig.session.stop() }
        #expect(rig.session.manifest?.home == FixtureWorkspace.Names.home)

        // Home: a view route, read after the socket's ack.
        let home = try rig.open(FixtureWorkspace.Names.home)
        #expect(await Self.until { home.store.node("home-header")?.status == "ready" }, "home never drew: \(home.store.tree().text.prefix(1500)) \(rig.workspace.requests)")

        // The list: page 1, then page 2, then a search.
        let list = try rig.open(FixtureWorkspace.Names.itemsList)
        func rows() -> [String] {
            (list.store.node("$root").flatMap { root in root.children().first.flatMap { list.store.node($0) } }?
                .model?["rows"]?.array ?? []).compactMap { $0["key"]?.string }
        }
        #expect(await Self.until { rows().count == 25 }, "the first page never drew: \(list.store.tree().text.prefix(2500)) \(rig.workspace.requests)")
        #expect(rows().first == "item-001")
        let node = try #require(list.store.node("$root")?.children().first)
        // The workspace's catalog has no `blocks.list.*`: the core reads the bundled copy (R36).
        #expect(list.store.node(node)?.model?["search"]?["placeholder"]?.string == "Search")
        try list.dispatch(node: node, name: "page", payload: ["number": 2])
        #expect(await Self.until { rows().first == "item-026" }, "page 2 never drew")
        try list.dispatch(node: node, name: "search", payload: ["text": "Item 05"])
        #expect(await Self.until { rows() == (50 ... 59).map { String(format: "item-%03d", $0) } }, "the search never drew: \(rows())")
        #expect(rig.workspace.requests.contains { $0.contains("filter[name][icontains]=Item 05") })

        // A record, then its form: the PATCH carries If-Match and the change is stored.
        let detail = try rig.open(FixtureWorkspace.Names.itemsDetail, ["id": "item-007"])
        #expect(await Self.until {
            detail.store.node("$root")?.children().first.flatMap { detail.store.node($0) }?.model?["status"]?.string == "ready"
        }, "the record never drew")
        let form = try rig.open(FixtureWorkspace.Names.itemsEdit, ["id": "item-007"])
        func formModel() -> JSONValue? { form.store.node("$root")?.children().first.flatMap { form.store.node($0) }?.model }
        #expect(await Self.until { formModel()?["status"]?.string == "ready" }, "the form never drew: \(String(describing: formModel()))")
        let formNode = try #require(form.store.node("$root")?.children().first)
        try form.dispatch(node: formNode, name: "change", payload: ["field": "name", "value": "Item 007 edited"])
        try form.dispatch(node: formNode, name: "submit")
        #expect(await Self.until { rig.workspace.record("items", "item-007")?["name"] == "Item 007 edited" }, "the save never landed")
        let patch = try #require(rig.workspace.patches.last)
        #expect(patch.ifMatch == "W/\"1\"")
        #expect(patch.body["data"]?["attributes"] == ["name": "Item 007 edited"])

        // The tree: the root level of the 10,000-node seed, then one expand.
        let tree = try rig.open(FixtureWorkspace.Names.tree)
        func treeRows() -> [JSONValue] { tree.store.node("tree")?.model?["rows"]?.array ?? [] }
        #expect(await Self.until { treeRows().contains { $0["kind"]?.string == "node" } }, "the tree never drew")
        // The core's window of the list: 50 sections and the more row.
        #expect(tree.store.node("tree")?.model?["count"] == 51)
        let roots = treeRows().filter { $0["kind"]?.string == "node" }
        #expect(roots.first?["key"] == "section/section-001")
        #expect(roots.first?["hasChildren"] == true)
        let before = rig.workspace.requests.count
        let key = try #require(roots.first?["key"]?.string)
        try tree.dispatch(node: "tree", name: "toggle", payload: ["key": .string(key)])
        #expect(await Self.until { treeRows().contains { $0["key"] == "topic/topic-001-001" } }, "the expand never drew: \(treeRows().prefix(3))")
        // p2/42 R27: an expand makes at most two requests.
        #expect(rig.workspace.requests.count - before <= 2, "\(rig.workspace.requests.suffix(from: before))")
    }
    // MARK: The record pages through the core

    /// A record route as the chrome opens it: the first entry of `routeOpens`.
    func openRecord(_ rig: Rig, _ route: String, _ id: String) throws -> OpenView {
        let runtime = try #require(rig.session.runtime)
        let opens = try #require(rig.session.manifest?.routeOpens(route: route, params: ["id": id]))
        return try runtime.open(target: try #require(opens.first).target, sizeClass: "regular")
    }

    /// The tasks' assigned page (spec p2/34): the stage path, `kn.tabs` with the selected panel
    /// only, a tab chosen, the schedule's timeline, and a move that sends the one `PATCH`.
    @Test func anAssignedRecordPageDrawsTabsAndAStagePath() async throws {
        let rig = try Rig(sections: 1, topics: 1)
        try await rig.session.start()
        defer { rig.session.stop() }
        let page = try openRecord(rig, FixtureWorkspace.Names.taskDetail, "task-002")
        func model(_ id: String) -> JSONValue? { page.store.node(id)?.model }
        #expect(await Self.until { model("task-stage")?["status"]?.string == "ready" },
                "the stage path never drew: \(page.store.tree().text.prefix(3000)) \(rig.workspace.requests)")
        let stage = try #require(StagePathModel(model("task-stage")))
        #expect(stage.steps.map(\.key) == ["todo", "doing", "done"])
        #expect(stage.steps.map(\.status) == [.complete, .current, .upcoming])
        let tabs = try #require(page.store.node("task-tabs"))
        #expect(TabsModel(tabs.model).tabs.map(\.key) == ["overview", "schedule"])
        #expect(ComponentViews.shown(tabs) == ["task-tab-overview"])
        #expect(page.store.node("task-schedule") == nil)

        try page.dispatch(node: "task-tabs", name: "select", payload: ["key": "schedule"])
        #expect(await Self.until { TimelineModel(model("task-schedule")).shape == .ready },
                "the schedule never drew: \(String(describing: model("task-schedule")))")
        let timeline = TimelineModel(model("task-schedule"))
        #expect(timeline.days.flatMap(\.entries).map(\.key).prefix(2) == ["task-001", "task-002"])

        // The accordion's item is closed by default: its card is not in the tree until opened.
        #expect(page.store.node("task-about") == nil)
        try page.dispatch(node: "task-more-about", name: "toggle")
        #expect(await Self.until { page.store.node("task-about") != nil }, "the accordion never opened")

        try page.dispatch(node: "task-stage", name: "choose", payload: ["key": "done"])
        #expect(await Self.until { StagePathModel(model("task-stage"))?.moveLabel != nil })
        try page.dispatch(node: "task-stage", name: "move")
        #expect(await Self.until { rig.workspace.record("tasks", "task-002")?["status"] == "done" }, "the move never landed")
        #expect(rig.workspace.patches.last?.ifMatch == "W/\"1\"")
    }

    /// The items' route has no assigned page: the default record page (ops/ui-ledger R23) through
    /// the core's `recordPage` target, with the stage field's path, the related list's tab and the reports' (kn-dev spec p11/07 R8).
    @Test func aRecordWithNoPageOpensTheDefaultRecordPage() async throws {
        let rig = try Rig(sections: 1, topics: 1)
        try await rig.session.start()
        defer { rig.session.stop() }
        let page = try openRecord(rig, FixtureWorkspace.Names.itemsDetail, "item-001")
        #expect(await Self.until { page.store.node("stage")?.model?["status"]?.string == "ready" },
                "the default page never drew: \(page.store.tree().text.prefix(3000)) \(rig.workspace.requests)")
        #expect(page.store.node("$root")?.status == "ready")
        #expect(StagePathModel(page.store.node("stage")?.model)?.steps.map(\.key) == ["open", "closed"])
        let record = try #require(page.store.node("record"))
        #expect(await Self.until {
            (page.store.node("record")?.model?["groups"]?.array ?? []).contains { $0["count"] == 3 }
        }, "the tasks tab never counted: \(String(describing: page.store.node("record")?.model?["groups"]))")
        #expect(record.children("tabs") == ["related-0", "reports"])
        // One read of the definition for the whole page.
        #expect(rig.workspace.requests.filter { $0.hasPrefix("GET /api/collection-definitions/items") }.count == 1)
    }
}
