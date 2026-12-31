// One session's render tree on the main actor (kn-dev spec p8/02 R11, p2/46 R31–R34): kept flat by
// node id, each patch applied in order, an older generation's patch dropped. It is the web's
// `TreeStore` (`@kn/ui-core` `store.ts`) in Swift: a node's record holds its slots as child ids, so
// a value op replaces one record and a structural op its parent's. Each node has its own
// observable box, so a SwiftUI view that reads one node redraws only when that node changes.
import Foundation
import Observation

/// One node as the store keeps it: every member of the tree's node except `slots`, which become
/// child ids. Values are the core's, read as they came (R8).
public struct NodeRecord: Sendable, Equatable {
    public var id: String
    /// The node's members other than `slots` (`kind`, `key`, `status`, `props`, `model`, `a11y`, …).
    public var members: [String: JSONValue]
    public var slots: [String: [String]]

    public var kind: String { members["kind"]?.string ?? "component" }
    public var key: String? { members["key"]?.string }
    /// `ready`, `pending`, `error` or `unsupported`.
    public var status: String { members["status"]?.string ?? "ready" }
    public var props: [String: JSONValue] { members["props"]?.object ?? [:] }
    public var model: JSONValue? { members["model"] }
    public var a11y: [String: JSONValue] { members["a11y"]?.object ?? [:] }
    public var testId: String { members["testId"]?.string ?? id }
    public var text: String? { members["text"]?.string }
    public var busy: Bool { members["busy"]?.bool ?? false }
    public var events: [String] { members["events"]?.array?.compactMap(\.string) ?? [] }
    public var error: [String: JSONValue]? { members["error"]?.object }
    public var failure: [String: JSONValue]? { members["failure"]?.object }
    public var dialog: [String: JSONValue]? { members["dialog"]?.object }

    /// What a report says about the block (kn-dev spec p11/02 R36): `lines` under it, and `stopped` in
    /// place of it.
    public var report: [String: JSONValue]? { members["report"]?.object }

    /// A page frame the core drew round nodes that have none (spec p8/35 R7).
    public var isImplicitFrame: Bool { id.hasPrefix("$page.") }

    public func children(_ slot: String = "children") -> [String] { slots[slot] ?? [] }
}

/// The observable holder of one node's record; nil once the node is gone.
@MainActor @Observable
public final class NodeBox {
    public internal(set) var record: NodeRecord?

    init(record: NodeRecord? = nil) {
        self.record = record
    }
}

public enum TreeError: Error, Equatable {
    case badPatch(String)
}

@MainActor @Observable
public final class TreeStore {
    public let session: String
    public private(set) var generation = "0"
    public private(set) var viewName: String?
    public private(set) var contentHash: String?

    @ObservationIgnored private var boxes: [String: NodeBox] = [:]
    @ObservationIgnored private var places: [String: (parent: String, slot: String)] = [:]

    public init(session: String) {
        self.session = session
    }

    /// The observable box of node `id`, made on first ask, so a view can wait for a node.
    public func box(_ id: String) -> NodeBox {
        if let box = boxes[id] { return box }
        let box = NodeBox()
        boxes[id] = box
        return box
    }

    public func node(_ id: String) -> NodeRecord? { boxes[id]?.record }

    /// Mounts a whole `render-tree.v1` (`UiCore.tree`, for a host that mounts late).
    public func reset(_ tree: JSONValue) throws {
        generation = tree["generation"]?.string ?? generation
        readView(tree["view"])
        dropAll()
        guard let root = tree["root"] else { throw TreeError.badPatch("a tree without a root") }
        try index(root, place: nil)
    }

    /// Applies one `render-patch.v1` of this session; false when it is another session's or older.
    @discardableResult
    public func apply(_ patch: JSONValue) throws -> Bool {
        guard patch["session"]?.string == session, let next = patch["generation"]?.string else { return false }
        if Self.older(next, than: generation) { return false }
        for op in patch["ops"]?.array ?? [] {
            try apply(op: op)
        }
        generation = next
        if let view = patch["view"] { readView(view) }
        return true
    }

    /// The tree as `render-tree.v1` nests it, for tests and for a late host.
    public func tree() -> JSONValue {
        func build(_ id: String) -> JSONValue {
            guard let record = boxes[id]?.record else { return .null }
            var node = record.members
            if record.kind != "text" {
                node["slots"] = .object(record.slots.mapValues { .array($0.map(build)) })
            }
            return .object(node)
        }
        return [
            "contractVersion": 1,
            "session": .string(session),
            "generation": .string(generation),
            "view": ["name": viewName.map(JSONValue.string) ?? .null, "contentHash": contentHash.map(JSONValue.string) ?? .null],
            "root": build("$root"),
        ]
    }

    /// Whether decimal generation `a` is older than `b` (both up to 19 digits).
    static func older(_ a: String, than b: String) -> Bool {
        a.count == b.count ? a < b : a.count < b.count
    }

    private func readView(_ view: JSONValue?) {
        guard let view else { return }
        viewName = view["name"]?.string
        contentHash = view["contentHash"]?.string
    }

    private func apply(op: JSONValue) throws {
        let id = op["id"]?.string
        switch op["op"]?.string {
        case "insert":
            guard let parent = op["parent"]?.string, let slot = op["slot"]?.string, let node = op["node"],
                  let at = op["index"]?.number, let child = node["id"]?.string
            else { throw TreeError.badPatch("insert") }
            try index(node, place: (parent, slot))
            try spliceSlot(parent, slot) { $0.insert(child, at: min(Int(at), $0.count)) }
        case "move":
            guard let id, let parent = op["parent"]?.string, let slot = op["slot"]?.string, let at = op["index"]?.number
            else { throw TreeError.badPatch("move") }
            try detach(id)
            places[id] = (parent, slot)
            try spliceSlot(parent, slot) { $0.insert(id, at: min(Int(at), $0.count)) }
        case "remove":
            guard let id else { throw TreeError.badPatch("remove") }
            if let path = op["path"]?.string {
                try value(id, path: path, op: "remove", value: nil)
            } else {
                try detach(id)
                drop(id)
            }
        case "replace":
            guard let id else { throw TreeError.badPatch("replace") }
            if let path = op["path"]?.string {
                try value(id, path: path, op: "replace", value: op["value"])
            } else {
                guard let node = op["node"], let newId = node["id"]?.string else { throw TreeError.badPatch("replace") }
                if id == "$root" {
                    dropAll()
                    try index(node, place: nil)
                    return
                }
                let place = places[id]
                drop(id)
                try index(node, place: place)
                if let place, newId != id {
                    try spliceSlot(place.parent, place.slot) { ids in
                        if let at = ids.firstIndex(of: id) { ids[at] = newId }
                    }
                }
            }
        case "add":
            guard let id, let path = op["path"]?.string else { throw TreeError.badPatch("add") }
            try value(id, path: path, op: "add", value: op["value"])
        default:
            throw TreeError.badPatch("unknown op \(op["op"]?.string ?? "?")")
        }
    }

    private func value(_ id: String, path: String, op: String, value: JSONValue?) throws {
        guard var record = boxes[id]?.record else { throw TreeError.badPatch("no node \(id)") }
        let segments = path.split(separator: "/", omittingEmptySubsequences: false).dropFirst()
            .map { $0.replacingOccurrences(of: "~1", with: "/").replacingOccurrences(of: "~0", with: "~") }
        guard !segments.isEmpty else { throw TreeError.badPatch("empty pointer") }
        let patched = try Self.patch(.object(record.members), segments[...], op: op, value: value)
        record.members = patched.object ?? [:]
        boxes[id]?.record = record
    }

    /// RFC 6902 `add`, `remove` or `replace` at `path` inside `target`.
    private static func patch(_ target: JSONValue, _ path: ArraySlice<String>, op: String, value: JSONValue?) throws -> JSONValue {
        guard let name = path.first else { return target }
        let last = path.count == 1
        switch target {
        case .array(var list):
            let at = name == "-" ? list.count : Int(name) ?? -1
            if last {
                switch op {
                case "add": guard at >= 0, at <= list.count else { throw TreeError.badPatch(name) }
                    list.insert(value ?? .null, at: at)
                case "remove": guard list.indices.contains(at) else { throw TreeError.badPatch(name) }
                    list.remove(at: at)
                default: guard list.indices.contains(at) else { throw TreeError.badPatch(name) }
                    list[at] = value ?? .null
                }
            } else {
                guard list.indices.contains(at) else { throw TreeError.badPatch(name) }
                list[at] = try patch(list[at], path.dropFirst(), op: op, value: value)
            }
            return .array(list)
        case .object(var map):
            if last {
                if op == "remove" { map[name] = nil } else { map[name] = value ?? .null }
            } else {
                map[name] = try patch(map[name] ?? .null, path.dropFirst(), op: op, value: value)
            }
            return .object(map)
        default:
            throw TreeError.badPatch("\(name) does not reach a container")
        }
    }

    private func spliceSlot(_ parent: String, _ slot: String, _ edit: (inout [String]) -> Void) throws {
        guard var record = boxes[parent]?.record else { throw TreeError.badPatch("no node \(parent)") }
        var ids = record.slots[slot] ?? []
        edit(&ids)
        record.slots[slot] = ids
        boxes[parent]?.record = record
    }

    private func detach(_ id: String) throws {
        guard let place = places[id] else { return }
        try spliceSlot(place.parent, place.slot) { ids in ids.removeAll { $0 == id } }
        places[id] = nil
    }

    private func index(_ node: JSONValue, place: (parent: String, slot: String)?) throws {
        guard var members = node.object, let id = members["id"]?.string else { throw TreeError.badPatch("a node without an id") }
        let slotMembers = members.removeValue(forKey: "slots")?.object ?? [:]
        var slots: [String: [String]] = [:]
        if members["kind"]?.string != "text" {
            for (slot, children) in slotMembers {
                let list = children.array ?? []
                slots[slot] = list.compactMap { $0["id"]?.string }
                for child in list { try index(child, place: (id, slot)) }
            }
        }
        box(id).record = NodeRecord(id: id, members: members, slots: slots)
        places[id] = place
    }

    private func drop(_ id: String) {
        guard let record = boxes[id]?.record else { return }
        for children in record.slots.values { for child in children { drop(child) } }
        boxes[id]?.record = nil
        places[id] = nil
    }

    private func dropAll() {
        for box in boxes.values { box.record = nil }
        places.removeAll()
    }
}
