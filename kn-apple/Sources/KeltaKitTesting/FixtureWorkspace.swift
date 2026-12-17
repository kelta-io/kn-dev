// A fixture workspace (kn-dev spec p8/02 R62): the reads a signed-in app makes before and on its
// pages, answered in process behind `FixtureIssuerProtocol`, so XCUITest runs the smoke flows with
// no server. It serves `GET /api/ui/manifest` (`ui-manifest.v1`), `/api/me/settings`,
// `/api/ui/messages` (`ui-message-catalog.v1`), one view render per view route
// (`view-render.v1`), and a small JSON:API store: collection definitions, field types, records
// with `page[number]`/`page[size]` pages, `filter[f][op]` (`eq`, `in`, `isnull`, `icontains`),
// `sort`, `fields[type]`, `include`, `_aggregate` counts and a `PATCH` that checks `If-Match`.
// The shapes are kn-protocol's: the field types are `kn.record-form.json`'s answer, and
// `FixtureWorkspaceTests` holds the rest to the render fixtures and drives every route through
// the real core. Nothing here is a tenant's: the collections and the hierarchy are made up.
// Debug builds only (p8/03 R41): a Release build compiles this target empty.
#if DEBUG
import CryptoKit
import Foundation
import KeltaKit

public final class FixtureWorkspace: @unchecked Sendable {
    /// One stored record.
    struct Record {
        var id: String
        var attributes: [String: JSONValue]
        var version: Int = 1
    }

    /// One answer: a status, the headers the core reads, a JSON:API body (none for `204`).
    public struct Answer: Sendable {
        public let status: Int
        public let headers: [String: String]
        public let body: Data
    }

    public let slug: String
    /// The server's default page size when a read names none (kn-core's `page[size]` default).
    public static let defaultPageSize = 25
    /// The hierarchy's root level (`sections`) and the children of each (`topics`).
    public let sections: Int
    public let topicsPerSection: Int

    private let lock = NSLock()
    private var collections: [String: [Record]] = [:]
    private var log: [String] = []
    private var writes: [(path: String, ifMatch: String?, body: JSONValue)] = []
    private var offline = false
    private var assignmentRows: [OrgAssignmentChoice] = []
    private var active: String?

    /// The caller's live assignments (kn-dev spec p9/13 R21), served by
    /// `GET /api/me/org-assignments` in this order; with any, the manifest has a personal menu
    /// with `shell.switch-assignment`. The first is active until a switch (the issuer moves it).
    public var assignments: [OrgAssignmentChoice] {
        get { lock.withLock { assignmentRows } }
        set {
            lock.withLock {
                assignmentRows = newValue
                active = newValue.first?.id
            }
        }
    }

    /// The assignment the caller's grant is bound to (`/api/me`'s `orgAssignment`).
    public var activeAssignment: String? {
        get { lock.withLock { active } }
        set { lock.withLock { active = newValue } }
    }

    /// - Parameters:
    ///   - items: the `items` records the list pages through (more than one page by default).
    ///   - sections, topicsPerSection: the tree's seed; 100 × 100 is the 10,000-node seed of
    ///     p2/42 R27 (R43's budget).
    public init(slug: String = "acme", items: Int = 60, sections: Int = 100, topicsPerSection: Int = 100) {
        self.slug = slug
        self.sections = sections
        self.topicsPerSection = topicsPerSection
        let states = ["open", "closed"]
        collections["items"] = (1 ... max(1, items)).map { index in
            let number = String(format: "%03d", index)
            return Record(id: "item-\(number)", attributes: [
                "name": .string("Item \(number)"),
                "amount": .number(Double(index * 10)),
                "state": .string(states[index % 2]),
                "notes": .string(""),
            ])
        }
        collections["sections"] = (1 ... max(1, sections)).map { index in
            let number = String(format: "%03d", index)
            return Record(id: "section-\(number)", attributes: ["name": .string("Section \(number)")])
        }
        var topics: [Record] = []
        topics.reserveCapacity(sections * topicsPerSection)
        for section in 1 ... max(1, sections) {
            for topic in 1 ... max(1, topicsPerSection) {
                let id = String(format: "topic-%03d-%03d", section, topic)
                topics.append(Record(id: id, attributes: [
                    "title": .string(String(format: "Topic %03d.%03d", section, topic)),
                    "section": .string(String(format: "section-%03d", section)),
                ]))
            }
        }
        collections["topics"] = topics
        // The record pages' tasks (ops/ui-ledger R23, spec p8/02's follow-up): three on the first
        // item, one on the second, each with a stage and a due day.
        let statuses = ["todo", "doing", "done", "todo"]
        collections["tasks"] = (1 ... 4).map { index in
            let number = String(format: "%03d", index)
            return Record(id: "task-\(number)", attributes: [
                "title": .string("Task \(number)"),
                "item": .string(index < 4 ? "item-001" : "item-002"),
                "status": .string(statuses[index - 1]),
                "due": .string(String(format: "2026-11-%02dT09:00:00Z", 20 + index)),
            ])
        }
    }

    // MARK: What a test reads and sets

    /// Each call's `METHOD path?query`, in order (the path below `/{slug}`).
    public var requests: [String] { lock.withLock { log } }
    /// Each `PATCH`: its path, its `If-Match` and its body.
    public var patches: [(path: String, ifMatch: String?, body: JSONValue)] { lock.withLock { writes } }
    /// Every call fails as a lost connection.
    public func setOffline(_ value: Bool) { lock.withLock { offline = value } }
    public var isOffline: Bool { lock.withLock { offline } }
    /// A stored record's attributes, for tests.
    public func record(_ collection: String, _ id: String) -> JSONValue? {
        lock.withLock {
            collections[collection]?.first { $0.id == id }.map { .object($0.attributes) }
        }
    }

    // MARK: The routes, the menus and the views

    /// The route names the menus link to, and the views behind the view routes.
    public enum Names {
        public static let home = "tenant.home"
        public static let itemsList = "tenant.items.list"
        public static let itemsDetail = "tenant.items.detail"
        public static let itemsEdit = "tenant.items.edit"
        public static let taskDetail = "tenant.tasks.detail"
        /// The tasks' assigned record page (`detail.page`, spec p2/34).
        public static let taskPage = "tenant.tasks.page"
        public static let tree = "tenant.work.tree"
        public static let homeView = "tenant.home"
        public static let treeView = "tenant.work-tree"
        public static let hierarchy = "work"
    }

    private static let itemRoutes: JSONValue = [
        "list": .string(Names.itemsList), "detail": .string(Names.itemsDetail), "edit": .string(Names.itemsEdit),
    ]

    /// The `ui-routes` rows (attributes as the manifest includes them).
    static let routes: [(id: String, attributes: JSONValue)] = [
        ("0190a0c0-0000-7000-8000-00000000a001", [
            "name": .string(Names.home), "path": "/", "area": "app", "chrome": "app",
            "target": ["kind": "view", "ref": .string(Names.homeView)],
        ]),
        ("0190a0c0-0000-7000-8000-00000000a002", [
            "name": .string(Names.itemsList), "path": "/items", "area": "app", "chrome": "app",
            "target": ["kind": "component", "ref": "kn.record-list", "params": [
                "collection": "items",
                "columns": ["name", "amount", "state"],
                "defaultSort": "name",
                "routes": itemRoutes,
            ]],
        ]),
        ("0190a0c0-0000-7000-8000-00000000a003", [
            "name": .string(Names.itemsDetail), "path": "/items/:id", "area": "app", "chrome": "app",
            "target": ["kind": "component", "ref": "kn.record-detail", "params": [
                "collection": "items", "id": ["$route": "id"], "routes": itemRoutes,
            ]],
        ]),
        ("0190a0c0-0000-7000-8000-00000000a004", [
            "name": .string(Names.itemsEdit), "path": "/items/:id/edit", "area": "app", "chrome": "app",
            "target": ["kind": "component", "ref": "kn.record-form", "params": [
                "collection": "items", "id": ["$route": "id"], "routes": itemRoutes,
            ]],
        ]),
        ("0190a0c0-0000-7000-8000-00000000a006", [
            "name": .string(Names.taskDetail), "path": "/tasks/:id", "area": "app", "chrome": "app",
            "target": ["kind": "component", "ref": "kn.record-detail", "params": [
                "collection": "tasks", "id": ["$route": "id"], "slots": true,
                "routes": ["detail": .string(Names.taskDetail)],
            ]],
        ]),
        ("0190a0c0-0000-7000-8000-00000000a005", [
            "name": .string(Names.tree), "path": "/work", "area": "app", "chrome": "app",
            "target": ["kind": "view", "ref": .string(Names.treeView)],
        ]),
    ]

    /// The `ui-slot-assignments` rows: the tasks' record page is a view of its own.
    static let slotAssignments: [(id: String, attributes: JSONValue)] = [
        ("0190a0c0-0000-7000-8000-00000000e001", [
            "name": "tenant.tasks.page", "slot": "detail.page", "area": "app", "collection": "tasks",
            "target": ["kind": "view", "ref": .string(Names.taskPage)], "title": nil, "sortOrder": 0,
        ]),
    ]

    /// The one app menu: the list and the tree.
    static let menuId = "0190a0c0-0000-7000-8000-00000000b001"
    static let menuItems: JSONValue = [
        ["key": "items", "label": "Items", "icon": "list", "route": .string(Names.itemsList), "params": [:]],
        ["key": "work", "label": "Work", "icon": "tree", "route": .string(Names.tree), "params": [:]],
    ]

    /// The view definitions (`view.v1`) of the view routes.
    static func definition(_ view: String) -> JSONValue? {
        switch view {
        case Names.homeView:
            return [
                "schemaVersion": 1, "state": [:], "sources": [:], "actions": [:],
                "nodes": [[
                    "kind": "component", "id": "home", "type": "kn.page", "componentVersion": "1.1.0",
                    "props": [:], "events": [:],
                    "slots": ["children": [
                        [
                            "kind": "component", "id": "home-header", "type": "kn.page-header", "componentVersion": "1.1.0",
                            "props": ["title": "Welcome", "titleTestId": "home-title"], "slots": [:], "events": [:],
                        ],
                        ["kind": "text", "id": "home-text", "value": "Pick a menu to start."],
                    ]],
                ]],
            ]
        case Names.taskPage:
            return taskPage
        case Names.treeView:
            return [
                "schemaVersion": 1, "sources": [:], "actions": [:],
                "state": [
                    "chosen": ["default": nil, "schema": ["maxLength": 64, "type": ["string", "null"]]],
                    "level": ["default": nil, "schema": ["maxLength": 64, "type": ["string", "null"]]],
                    "collection": ["default": nil, "schema": ["maxLength": 64, "type": ["string", "null"]]],
                ],
                "nodes": [[
                    "kind": "component", "id": "tree", "type": "kn.tree", "componentVersion": "1.1.0",
                    "props": [
                        "hierarchy": .string(Names.hierarchy), "pageSize": 50, "persistKey": "",
                        "state": "chosen", "levelState": "level", "collectionState": "collection",
                    ],
                    "slots": [:], "events": [:],
                ]],
            ]
        default:
            return nil
        }
    }

    private static func node(_ id: String, _ type: String, _ version: String, _ props: JSONValue = [:],
                             _ slots: JSONValue = [:]) -> JSONValue {
        ["kind": "component", "id": .string(id), "type": .string(type), "componentVersion": .string(version),
         "props": props, "slots": slots, "events": [:]]
    }

    /// The tasks' record page (kn-dev spec p2/44): the stage path in the header; the body's
    /// `kn.tabs`, Overview (the fields) and Schedule (a `kn.timeline` of every task by due day);
    /// the rail's `kn.accordion`, its one item a `kn.card`.
    static let taskPage: JSONValue = [
        "schemaVersion": 1, "state": [:], "actions": [:],
        "sources": ["schedule": [
            "kind": "query", "collection": "tasks", "pageSize": 20, "select": ["title", "due", "status"],
        ]],
        "nodes": [node("task", "kn.record-detail", "1.5.0", ["collection": "tasks", "id": ["$route": "id"]], [
            "header": [node("task-stage", "kn.stage-path", "1.1.0", ["field": "status"])],
            "body": [node("task-tabs", "kn.tabs", "2.0.0", ["label": "Task"], ["tabs": [
                node("task-tab-overview", "kn.tab", "1.1.0", ["key": "overview", "label": "Overview"], ["children": [
                    node("task-fields", "kn.record-section", "1.2.0", [:], ["children": [
                        node("task-field-title", "kn.record-field", "1.1.0", ["field": "title"]),
                        node("task-field-due", "kn.record-field", "1.1.0", ["field": "due"]),
                    ]]),
                ]]),
                node("task-tab-schedule", "kn.tab", "1.1.0", ["key": "schedule", "label": "Schedule"], ["children": [
                    node("task-schedule", "kn.timeline", "1.0.0", [
                        "source": "schedule", "rows": ["data"], "time": ["attributes", "due"],
                        "title": ["attributes", "title"], "detail": ["attributes", "status"], "order": "asc",
                    ]),
                ]]),
            ]])],
            "rail": [node("task-more", "kn.accordion", "1.0.0", ["label": "More"], ["items": [
                node("task-more-about", "kn.accordion-item", "1.0.0", ["key": "about", "title": "About"], ["children": [
                    node("task-about", "kn.card", "2.0.0", ["title": "About tasks"], ["children": [
                        ["kind": "text", "id": "task-about-text", "value": "A task moves through its stages."],
                    ]]),
                ]]),
            ]])],
        ])],
    ]

    // MARK: The collections' metadata

    /// The field types: `kn-protocol/ui/conformance/render/models/kn.record-form.json`'s answer.
    static let fieldTypes: JSONValue = [
        "jsonapi": ["version": "1.1"],
        "data": [
            fieldType("money", "money", "money", companions: nil),
            fieldType("decimal", "number", "decimal"),
            fieldType("datetime", "datetime", "datetime"),
            fieldType("number", "number", "float"),
            fieldType("picklist", "picklist", "text"),
            fieldType("reference", "reference", "uuid"),
            fieldType("string", "text", "text"),
        ],
    ]

    private static func fieldType(_ key: String, _ renderer: String, _ storage: String, companions: JSONValue? = []) -> JSONValue {
        var attributes: [String: JSONValue] = ["key": .string(key), "renderer": .string(renderer), "storageType": .string(storage)]
        if let companions { attributes["companions"] = companions }
        return ["type": "field-types", "id": .string(key), "attributes": .object(attributes)]
    }

    static func definitionOf(_ collection: String) -> JSONValue? {
        switch collection {
        case "items":
            return [
                "name": "items", "displayName": "Items", "displayField": "name", "readOnly": false,
                "fields": [
                    ["name": "name", "type": "string", "required": true, "maxLength": 80,
                     "operators": [["name": "eq"], ["name": "icontains"]]],
                    ["name": "amount", "type": "number"],
                    // The stage field (ops/ui-ledger R23): the default page draws its stage path.
                    ["name": "state", "type": "PICKLIST", "picklist": ["stage": true, "values": [
                        ["label": "Open", "value": "open"], ["label": "Closed", "value": "closed"],
                    ]]],
                    ["name": "notes", "type": "string"],
                ],
                "relatedLists": [["collection": "tasks", "field": "item", "displayName": "Tasks"]],
            ]
        case "tasks":
            return [
                "name": "tasks", "displayName": "Tasks", "displayField": "title", "readOnly": false,
                "fields": [
                    ["name": "title", "type": "string"],
                    ["name": "item", "type": "reference", "reference": ["target": "items"]],
                    ["name": "status", "type": "PICKLIST", "picklist": ["stage": true, "values": [
                        ["label": "To do", "value": "todo"], ["label": "Doing", "value": "doing"], ["label": "Done", "value": "done"],
                    ]]],
                    ["name": "due", "type": "datetime"],
                ],
            ]
        case "sections":
            return [
                "name": "sections", "displayName": "Sections", "displayField": "name", "readOnly": false,
                "fields": [["name": "name", "type": "string"]],
            ]
        case "topics":
            return [
                "name": "topics", "displayName": "Topics", "displayField": "title", "readOnly": false,
                "fields": [
                    ["name": "title", "type": "string"],
                    ["name": "section", "type": "reference", "reference": ["target": "sections"]],
                ],
            ]
        default:
            return nil
        }
    }

    /// `GET /api/me`: the principal, bound to the active assignment (its permissions left out:
    /// the app reads only `locale` and `orgAssignment`).
    private func me() -> JSONValue {
        let active = activeAssignment
        return ["jsonapi": ["version": "1.1"], "data": [
            "type": "principals", "id": "0190a0c0-0000-7000-8000-000000000001",
            "attributes": ["email": "user@kelta.test", "displayName": "Fixture user", "locale": nil],
            "relationships": [
                "orgAssignment": ["data": active.map { ["type": "org-assignments", "id": .string($0)] } ?? .null],
            ],
            "links": ["self": .string(href("/api/me"))],
        ]]
    }

    /// `GET /api/me/org-assignments?include=orgNode,profile`, in served order.
    private func orgAssignments() -> JSONValue {
        let rows = assignments
        var included: [JSONValue] = []
        let data: [JSONValue] = rows.enumerated().map { index, row in
            let node = "node-\(index)", profile = "profile-\(index)"
            included.append(["type": "org-nodes", "id": .string(node), "attributes": ["name": .string(row.node), "nodeType": .string(row.nodeType)]])
            included.append(["type": "profiles", "id": .string(profile), "attributes": ["name": .string(row.profile)]])
            return [
                "type": "org-assignments", "id": .string(row.id), "attributes": [:],
                "relationships": [
                    "orgNode": ["data": ["type": "org-nodes", "id": .string(node)]],
                    "profile": ["data": ["type": "profiles", "id": .string(profile)]],
                ],
            ]
        }
        return ["jsonapi": ["version": "1.1"], "data": .array(data), "included": .array(included),
                "links": ["self": .string(href("/api/me/org-assignments"))]]
    }

    /// The personal menu, with assignments only (kn-dev spec p9/13 R21).
    static let userMenuId = "0190a0c0-0000-7000-8000-00000000b002"
    static let userMenuItems: JSONValue = [
        ["key": "theme", "label": "Theme", "action": "shell.theme-mode"],
        ["key": "where", "label": "Where you work", "action": "shell.switch-assignment"],
        ["key": "switch", "label": "Switch workspace", "action": "shell.switch-workspace"],
        ["key": "sign-out", "label": "Sign out", "action": "shell.sign-out"],
    ]

    /// The `ui-hierarchies` row the tree reads (`ui-hierarchy-levels.v1` levels).
    static let hierarchy: JSONValue = [
        "type": "ui-hierarchies", "id": "0190a0c0-0000-7000-8000-00000000c001",
        "attributes": [
            "name": .string(Names.hierarchy), "displayName": "Work",
            "levels": [
                ["key": "section", "collection": "sections", "label": "name"],
                ["key": "topic", "collection": "topics", "label": "title", "parent": ["field": "section", "level": "section"]],
            ],
        ],
    ]

    // MARK: Answering

    /// The workspace's answer to a request on its origin, or nil when the path is not the
    /// workspace's API (the issuer answers it).
    public func answer(method: String, url: URL, headers: [String: String], body: Data?) -> Answer? {
        let prefix = "/\(slug)/api/"
        let full = url.path(percentEncoded: false)
        guard full.hasPrefix(prefix) else { return nil }
        let path = String(full.dropFirst(slug.count + 1))
        let query = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        let isOffline = lock.withLock { () -> Bool in
            let text = url.query(percentEncoded: false).map { "?\($0)" } ?? ""
            log.append("\(method) \(path)\(text)")
            return offline
        }
        if isOffline { return Answer(status: 0, headers: [:], body: Data()) }
        let segments = path.split(separator: "/").map(String.init)
        // The route: fixed segments by name, the variable ones by position.
        let at = { (index: Int) in segments.count > index ? segments[index] : "" }
        switch (method, segments.count, at(1), at(2), at(3)) {
        case ("GET", 3, "ui", "manifest", _):
            return ok(manifest())
        case ("GET", 2, "me", _, _):
            return ok(me())
        case ("GET", 3, "me", "org-assignments", _):
            return ok(orgAssignments())
        case ("GET", 3, "me", "settings", _):
            return ok(["jsonapi": ["version": "1.1"], "data": [], "links": ["self": .string(href("/api/me/settings"))]])
        case ("POST", 3, "me", "setting-values", _):
            // `shell.density`'s write: accepted, nothing kept.
            let attributes = (try? JSONValue.parse(data: body ?? Data()))?["data"]?["attributes"] ?? [:]
            return ok(["jsonapi": ["version": "1.1"], "data": [
                "type": "setting-values", "id": "0190a0c0-0000-7000-8000-00000000d001", "attributes": attributes,
                "links": ["self": .string(href("/api/me/setting-values/0190a0c0-0000-7000-8000-00000000d001"))],
            ]], status: 201)
        case ("GET", 3, "ui", "messages", _):
            return ok(["jsonapi": ["version": "1.1"], "data": [
                "type": "ui-message-catalogs", "id": "en", "attributes": ["messages": Self.messages],
                "links": ["self": .string(href("/api/ui/messages"))],
            ]])
        case ("GET", 4, "ui-views", _, "render"):
            guard let definition = Self.definition(at(2)) else { return error(404, "VIEW_NOT_FOUND") }
            return ok(render(at(2), definition))
        case ("GET", 2, "field-types", _, _):
            var document = Self.fieldTypes
            if case .object(var map) = document {
                map["links"] = ["self": .string(href("/api/field-types"))]
                document = .object(map)
            }
            return ok(document)
        case ("GET", 3, "collection-definitions", _, _):
            let name = at(2)
            guard let attributes = Self.definitionOf(name) else { return error(404, "NOT_FOUND") }
            return ok(["jsonapi": ["version": "1.1"], "data": [
                "type": "collection-definitions", "id": .string(name), "attributes": attributes,
                "links": ["self": .string(href("/api/collection-definitions/\(name)"))],
            ]])
        case ("GET", 2, "ui-hierarchies", _, _):
            let wanted = value(query, "filter[name][eq]")
            let rows = wanted == nil || wanted == Names.hierarchy ? [Self.hierarchy] : []
            return ok(["jsonapi": ["version": "1.1"], "data": .array(rows), "links": ["self": .string(href("/api/ui-hierarchies"))]])
        case ("GET", 3, _, "_aggregate", _):
            return aggregate(at(1), query)
        case ("GET", 2, _, _, _):
            return list(at(1), query)
        case ("GET", 3, _, _, _):
            return one(at(1), at(2))
        case ("PATCH", 3, _, _, _):
            let ifMatch = headers.first { $0.key.caseInsensitiveCompare("If-Match") == .orderedSame }?.value
            return patch(at(1), at(2), ifMatch: ifMatch, body: body)
        default:
            return error(404, "NOT_FOUND")
        }
    }

    /// The copy the fixture's views read (`tenant.` keys only; the rest is the renderer's).
    static let messages: JSONValue = [:]

    private func manifest() -> JSONValue {
        var included: [JSONValue] = Self.routes.map { route in
            ["type": "ui-routes", "id": .string(route.id), "attributes": route.attributes,
             "links": ["self": .string(href("/api/ui-routes/\(route.id)"))]]
        }
        included += Self.slotAssignments.map { row in
            ["type": "ui-slot-assignments", "id": .string(row.id), "attributes": row.attributes,
             "links": ["self": .string(href("/api/ui-slot-assignments/\(row.id)"))]]
        }
        included.append([
            "type": "ui-menus", "id": .string(Self.menuId),
            "attributes": [
                "name": "work", "displayName": "Work", "description": nil, "icon": "briefcase",
                "region": "app", "sortOrder": 1, "items": Self.menuItems,
            ],
            "links": ["self": .string(href("/api/ui-menus/\(Self.menuId)"))],
        ])
        let personal = !assignments.isEmpty
        if personal {
            included.append([
                "type": "ui-menus", "id": .string(Self.userMenuId),
                "attributes": [
                    "name": "me", "displayName": "Me", "description": nil, "icon": "user",
                    "region": "user", "sortOrder": 1, "items": Self.userMenuItems,
                ],
                "links": ["self": .string(href("/api/ui-menus/\(Self.userMenuId)"))],
            ])
        }
        let attributes: JSONValue = [
            "home": .string(Names.home),
            "messagesVersion": .string(Self.sha256(Self.messages.text)),
            "safeModeAvailable": false,
            "moduleRoutes": [],
        ]
        let relationships: JSONValue = [
            "routes": ["data": .array(Self.routes.map { ["type": "ui-routes", "id": .string($0.id)] })],
            "setupCategories": ["data": []],
            "menus": ["data": .array([["type": "ui-menus", "id": .string(Self.menuId)]] + (personal ? [["type": "ui-menus", "id": .string(Self.userMenuId)]] : []))],
            "favorites": ["data": nil],
            "slotAssignments": ["data": .array(Self.slotAssignments.map { ["type": "ui-slot-assignments", "id": .string($0.id)] })],
            "theme": ["data": nil],
        ]
        // The stamp: the document without `version` and `links` (p2/33 R25).
        let stamp = Self.sha256(JSONValue.array([attributes, relationships, .array(included)]).text)
        var stamped = attributes.object ?? [:]
        stamped["version"] = .string(stamp)
        return [
            "jsonapi": ["version": "1.1"],
            "data": [
                "type": "ui-manifests", "id": "0190a0c0-0000-7000-8000-000000000001",
                "attributes": .object(stamped), "relationships": relationships,
                "links": ["self": .string(href("/api/ui/manifest"))],
            ],
            "included": .array(included),
            "links": ["self": .string(href("/api/ui/manifest"))],
        ]
    }

    private func render(_ view: String, _ definition: JSONValue) -> JSONValue {
        [
            "jsonapi": ["version": "1.1"],
            "data": [
                "type": "view-renders", "id": .string(view),
                "attributes": [
                    "contractVersion": 1, "viewVersion": 1, "area": "app",
                    "contentHash": .string(Self.sha256(definition.text)), "definition": definition,
                ],
                "meta": [
                    "viewStamp": [
                        "authzRevision": "1", "catalogGeneration": "1", "limitGeneration": "1", "globalGeneration": "1",
                        "subjectId": "0190a0c0-0000-7000-8000-000000000001", "tenantId": "0190a0c0-0000-7000-8000-000000000002",
                    ],
                    "effectiveLimits": [
                        "maxBytes": 262_144, "maxNodes": 500, "maxDepth": 32, "maxSources": 12, "maxActions": 64,
                        "maxSourceConcurrency": 4, "maxSourcePageSize": 200, "maxBindingSegments": 16,
                        "sourceTimeoutMs": 5000, "maxActionsPerEvent": 8,
                    ],
                ],
            ],
        ]
    }

    // MARK: The store

    private func list(_ collection: String, _ query: [URLQueryItem]) -> Answer {
        guard let records = lock.withLock({ collections[collection] }) else { return error(404, "NOT_FOUND") }
        guard let matching = filtered(records, query) else { return error(400, "INVALID_FILTER") }
        let sorted = Self.sort(matching, value(query, "sort"))
        let size = max(1, min(200, value(query, "page[size]").flatMap(Int.init) ?? Self.defaultPageSize))
        let number = max(1, value(query, "page[number]").flatMap(Int.init) ?? 1)
        let total = sorted.count
        let pages = (total + size - 1) / size
        let start = min(total, (number - 1) * size)
        let page = sorted[start ..< min(total, start + size)]
        let fields = value(query, "fields[\(collection)]").map { Set($0.split(separator: ",").map(String.init)) }
        let path = "/api/\(collection)"
        func link(_ page: Int?) -> JSONValue {
            guard let page else { return nil }
            var items = query.filter { $0.name != "page[number]" }
            items.append(URLQueryItem(name: "page[number]", value: String(page)))
            var components = URLComponents()
            components.queryItems = items
            return .string(href(path) + "?" + (components.percentEncodedQuery ?? ""))
        }
        var components = URLComponents()
        components.queryItems = query
        let selfLink = href(path) + (query.isEmpty ? "" : "?" + (components.percentEncodedQuery ?? ""))
        return ok([
            "jsonapi": ["version": "1.1"],
            "data": .array(page.map { resource(collection, $0, fields: fields) }),
            "links": [
                "self": .string(selfLink),
                "first": link(1), "last": link(max(1, pages)),
                "prev": link(number > 1 ? number - 1 : nil), "next": link(number < pages ? number + 1 : nil),
            ],
            "meta": ["page": ["number": .number(Double(number)), "size": .number(Double(size)),
                              "total": .number(Double(total)), "totalPages": .number(Double(pages))]],
        ])
    }

    private func one(_ collection: String, _ id: String) -> Answer {
        guard let record = lock.withLock({ collections[collection]?.first { $0.id == id } }) else {
            return error(404, "NOT_FOUND")
        }
        return ok(["jsonapi": ["version": "1.1"], "data": resource(collection, record, fields: nil)], etag: Self.etag(record))
    }

    private enum Outcome {
        case success(Record)
        case failure(Answer)
    }

    private func patch(_ collection: String, _ id: String, ifMatch: String?, body: Data?) -> Answer {
        let document = (try? JSONValue.parse(data: body ?? Data())) ?? .null
        let outcome = lock.withLock { () -> Outcome in
            writes.append((path: "/api/\(collection)/\(id)", ifMatch: ifMatch, body: document))
            guard var records = collections[collection], let index = records.firstIndex(where: { $0.id == id }) else {
                return .failure(error(404, "NOT_FOUND"))
            }
            guard let ifMatch else { return .failure(error(428, "PRECONDITION_REQUIRED")) }
            guard ifMatch == Self.etag(records[index]) else { return .failure(error(409, "STALE_WRITE")) }
            guard document["data"]?["type"]?.string == collection, document["data"]?["id"]?.string == id,
                  let attributes = document["data"]?["attributes"]?.object
            else { return .failure(error(400, "INVALID_DOCUMENT")) }
            for (name, value) in attributes { records[index].attributes[name] = value }
            records[index].version += 1
            collections[collection] = records
            return .success(records[index])
        }
        switch outcome {
        case .success(let record):
            return ok(["jsonapi": ["version": "1.1"], "data": resource(collection, record, fields: nil)], etag: Self.etag(record))
        case .failure(let answer):
            return answer
        }
    }

    private func aggregate(_ collection: String, _ query: [URLQueryItem]) -> Answer {
        guard let records = lock.withLock({ collections[collection] }) else { return error(404, "NOT_FOUND") }
        guard let matching = filtered(records, query) else { return error(400, "INVALID_FILTER") }
        let total: JSONValue = .number(Double(matching.count))
        // Without `groupBy` one group of every row, as `record-aggregate.v1` says (`{}` key).
        guard let field = value(query, "groupBy") else {
            let groups: [JSONValue] = matching.isEmpty ? [] : [["count": total, "key": [:]]]
            return ok(["jsonapi": ["version": "1.1"], "data": [
                "type": "record-aggregates", "id": "00000000000000000000000000000000",
                "attributes": ["groupBy": [], "total": total, "groups": .array(groups)],
            ]])
        }
        var counts: [String: Int] = [:]
        var order: [String] = []
        for record in matching {
            let key = Self.plain(record.attributes[field] ?? .null) ?? ""
            if counts[key] == nil { order.append(key) }
            counts[key, default: 0] += 1
        }
        let groups: [JSONValue] = order.map { ["count": .number(Double(counts[$0] ?? 0)), "key": [field: .string($0)]] }
        return ok(["jsonapi": ["version": "1.1"], "data": [
            "type": "record-aggregates", "id": "00000000000000000000000000000000",
            "attributes": ["groupBy": [.string(field)], "total": total, "groups": .array(groups)],
        ]])
    }

    /// The records every `filter[field][op]` admits; nil for an operator this store lacks.
    private func filtered(_ records: [Record], _ query: [URLQueryItem]) -> [Record]? {
        var tests: [(Record) -> Bool] = []
        for item in query where item.name.hasPrefix("filter[") {
            let parts = item.name.dropFirst("filter[".count).dropLast().components(separatedBy: "][")
            guard parts.count == 2, let operand = item.value else { return nil }
            let field = parts[0]
            let read: (Record) -> String? = { field == "id" ? $0.id : Self.plain($0.attributes[field] ?? .null) }
            switch parts[1] {
            case "eq":
                tests.append { read($0) == operand }
            case "in":
                let values = Set(operand.split(separator: ",").map(String.init))
                tests.append { read($0).map(values.contains) ?? false }
            case "isnull":
                let wanted = operand == "true"
                tests.append { (read($0) == nil) == wanted }
            case "icontains":
                tests.append { read($0)?.localizedCaseInsensitiveContains(operand) ?? false }
            default:
                return nil
            }
        }
        return records.filter { record in tests.allSatisfy { $0(record) } }
    }

    private static func sort(_ records: [Record], _ sort: String?) -> [Record] {
        guard let sort, !sort.isEmpty else { return records.sorted { $0.id < $1.id } }
        let descending = sort.hasPrefix("-")
        let field = descending ? String(sort.dropFirst()) : sort
        return records.sorted { left, right in
            let a = left.attributes[field] ?? .null
            let b = right.attributes[field] ?? .null
            if a == b { return left.id < right.id }
            let less: Bool
            switch (a, b) {
            case let (.number(x), .number(y)): less = x < y
            case let (.string(x), .string(y)): less = x < y
            default: less = (plain(a) ?? "") < (plain(b) ?? "")
            }
            return descending ? !less : less
        }
    }

    private func resource(_ collection: String, _ record: Record, fields: Set<String>?) -> JSONValue {
        let attributes = fields.map { wanted in record.attributes.filter { wanted.contains($0.key) } } ?? record.attributes
        return [
            "type": .string(collection), "id": .string(record.id), "attributes": .object(attributes),
            "links": ["self": .string(href("/api/\(collection)/\(record.id)"))],
        ]
    }

    // MARK: Helpers

    private func value(_ query: [URLQueryItem], _ name: String) -> String? {
        query.first { $0.name == name }?.value
    }

    private func href(_ path: String) -> String { "/\(slug)\(path)" }

    private func ok(_ document: JSONValue, status: Int = 200, etag: String? = nil) -> Answer {
        var headers = ["Content-Type": "application/vnd.api+json"]
        if let etag { headers["ETag"] = etag }
        return Answer(status: status, headers: headers, body: document.data)
    }

    private func error(_ status: Int, _ code: String) -> Answer {
        let document: JSONValue = ["jsonapi": ["version": "1.1"], "errors": [["status": .string(String(status)), "code": .string(code)]]]
        return Answer(status: status, headers: ["Content-Type": "application/vnd.api+json"], body: document.data)
    }

    private static func etag(_ record: Record) -> String { "W/\"\(record.version)\"" }

    /// A value as a filter operand reads it: a string as is, a number without a needless
    /// fraction, a boolean as `true`/`false`; nil for null.
    static func plain(_ value: JSONValue) -> String? {
        switch value {
        case .null: nil
        case .string(let text): text
        case .bool(let flag): flag ? "true" : "false"
        case .number(let number): number == number.rounded() && abs(number) < 1e15 ? String(Int64(number)) : String(number)
        default: value.text
        }
    }

    static func sha256(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

/// The realtime socket's fixture (R48): every `view.subscribe` is acknowledged with
/// `view.subscribed` (AsyncAPI `kn.realtime.v1`), so a view route reads its render; every other
/// frame is accepted and answered with nothing.
public final class FixtureRealtime: RealtimeTransport {
    public init() {}

    public func connect(_ request: URLRequest) async throws -> any RealtimeConnection {
        FixtureRealtimeConnection()
    }
}

final class FixtureRealtimeConnection: RealtimeConnection, @unchecked Sendable {
    private let lock = NSLock()
    private var queue: [String] = []
    private var waiter: CheckedContinuation<String, any Error>?
    private var closed = false
    private var sequence = 0

    func send(_ text: String) async throws {
        guard let frame = try? JSONValue.parse(text), frame["type"]?.string == "view.subscribe",
              let id = frame["subscriptionId"]?.string
        else { return }
        let reply = lock.withLock { () -> String in
            sequence += 1
            let ack: JSONValue = [
                "type": "view.subscribed", "subscriptionId": .string(id), "sequence": .string(String(sequence)),
                "watchGeneration": "0190a0c0-0000-7000-8000-0000000000aa",
            ]
            return ack.text
        }
        deliver(reply)
    }

    func receive() async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            let ready = lock.withLock { () -> Result<String, any Error>? in
                if closed { return .failure(RealtimeClosed(code: 1000)) }
                if !queue.isEmpty { return .success(queue.removeFirst()) }
                waiter = continuation
                return nil
            }
            if let ready { continuation.resume(with: ready) }
        }
    }

    func close() {
        let waiting = lock.withLock { () -> CheckedContinuation<String, any Error>? in
            closed = true
            defer { waiter = nil }
            return waiter
        }
        waiting?.resume(throwing: RealtimeClosed(code: 1000))
    }

    private func deliver(_ text: String) {
        let waiting = lock.withLock { () -> CheckedContinuation<String, any Error>? in
            if let waiter {
                self.waiter = nil
                return waiter
            }
            queue.append(text)
            return nil
        }
        waiting?.resume(returning: text)
    }
}
#endif
