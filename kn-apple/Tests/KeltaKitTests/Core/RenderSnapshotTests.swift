#if os(macOS)
// The render fixtures through the SwiftUI views (kn-dev spec p8/02 R13, R60): each fixture's last
// tree, mounted, read as an accessibility snapshot. Every drawn node of a claimed key is there by
// its test id, a button is a button with the core's label, and a key the registry lacks is the
// unsupported placeholder with the key in its label. Not pixels.
import Foundation
import KeltaCore
@testable import KeltaKit
import SwiftUI
import Testing

@MainActor @Suite struct RenderSnapshotTests {
    /// The last store of each fixture whose root is ready.
    static func lastReadyStore(_ name: String, until stop: (TreeStore) -> Bool = { _ in false }) throws -> TreeStore? {
        let data = try Data(contentsOf: Conformance.renderDirectory.appendingPathComponent(name))
        let fixture = try JSONValue.parse(data: data)
        let core = try UiCore(
            catalog: (fixture["catalog"] ?? [:]).text,
            manifest: (fixture["manifest"] ?? [:]).text,
            context: (fixture["context"] ?? [:]).text,
            locale: nil
        )
        var stores: [String: TreeStore] = [:]
        var last: TreeStore?
        for step in fixture["steps"]?.array ?? [] {
            let output = try JSONValue.parse(try core.handle(input: (step["input"] ?? .null).text, now: step["now"]?.string))
            for patch in output["patches"]?.array ?? [] {
                guard let session = patch["session"]?.string else { continue }
                let store = stores[session] ?? TreeStore(session: session)
                stores[session] = store
                try store.apply(patch)
                if store.node("$root")?.status == "ready" { last = store }
            }
            if let last, stop(last) { return last }
        }
        return last
    }

    /// Every node drawn on the page: under ready, claimed, non-dialog parents.
    static func drawn(_ store: TreeStore) -> [NodeRecord] {
        var out: [NodeRecord] = []
        func walk(_ id: String) {
            guard let node = store.node(id) else { return }
            out.append(node)
            guard node.status == "ready", node.dialog == nil else { return }
            if node.kind == "component", ComponentRegistry.views[node.key ?? ""] == nil { return }
            // Only what the node's view draws (the shown tab, an open section).
            ComponentViews.shown(node).forEach(walk)
        }
        store.node("$root")?.children().forEach(walk)
        return out
    }

    @Test(arguments: Conformance.renderFixtures())
    func theSnapshotHoldsEveryDrawnNode(_ name: String) throws {
        guard let store = try Self.lastReadyStore(name) else { return }
        let snapshot = AccessibilitySnapshot.of(
            RootContent(session: RenderSession(store: store) { _, _, _ in }),
            size: CGSize(width: 1024, height: 4000)
        )
        for node in Self.drawn(store) where node.kind == "component" && node.dialog == nil {
            if node.report?["stopped"]?.object != nil {
                // A block a report stopped gives way to the reason (kn-dev spec p11/02 R36).
                #expect(snapshot.find("\(node.testId)-stopped") != nil, "\(name): \(node.testId) shows no reason")
                continue
            }
            switch node.status {
            case "ready":
                if let key = node.key, ComponentRegistry.views[key] != nil {
                    let found = snapshot.find(node.testId)
                    if node.key == "kn.button" {
                        #expect(found?.traits.contains(.button) == true, "\(name): \(node.testId) is not a button\n\(snapshot)")
                        if let label = node.a11y["label"]?.string { #expect(found?.label == label, "\(name): \(node.testId)") }
                    } else if found == nil {
                        // A container with nothing to read (an empty slot) has no element of its
                        // own, and a node the core hides (`shown: false`, or a section with
                        // `shows: false`: none of its fields is drawn, spec p8/13 R18) draws nothing.
                        // The core's own page frame is layout only (spec p8/35 R7).
                        let empty = node.isImplicitFrame
                            || (node.slots.values.allSatisfy(\.isEmpty) && node.props["title"] == nil && node.model == nil)
                            || node.model?["shown"]?.bool == false
                            // A related record the caller may not read, or with no record, draws nothing.
                            || (node.key == "kn.related-record" && ["hidden", "noRecord"].contains(node.model?["status"]?.string))
                            // A report the reader may not open leaves no trace (kn-dev spec p11/07 R3).
                            || (["kn.report", "kn.record-reports", "kn.home-reports"].contains(node.key) && node.model?["status"]?.string == "hidden")
                            || (node.key == "kn.record-section" && node.model?["shows"]?.bool == false)
                            // A closed disclosure is one element on macOS, its trigger.
                            || (node.key == "kn.accordion-item" && node.model?["open"]?.bool == false
                                && snapshot.find("\(node.testId)-trigger") != nil)
                        #expect(empty, "\(name): \(node.key ?? "") \(node.testId) is not in the snapshot\n\(snapshot)")
                    }
                } else {
                    let placeholder = snapshot.find("\(node.testId)-unsupported")
                    #expect(placeholder?.label?.contains(node.key ?? node.id) == true, "\(name): \(node.key ?? "") has no placeholder")
                }
            case "unsupported":
                #expect(snapshot.find("\(node.testId)-unsupported") != nil, "\(name): \(node.testId) has no placeholder")
            case "pending":
                #expect(snapshot.find("\(node.testId)-loading") != nil, "\(name): \(node.testId) shows no loading")
            default:
                if node.error?["code"]?.string != "VIEW_VISIBILITY_FAILED" {
                    #expect(snapshot.find("\(node.testId)-error") != nil, "\(name): \(node.testId) shows no error")
                }
            }
        }
    }

    @Test func aPropertyListReadsItsPairs() throws {
        let store = try #require(try Self.lastReadyStore("models/kn.property-list.json"))
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }))
        let object = try #require(store.node("object"))
        let pairs = object.model?["pairs"]?.array ?? []
        #expect(!pairs.isEmpty)
        let first = snapshot.find("\(object.testId)-pair-0")
        #expect(first?.label == pairs.first?["name"]?.string, "\(snapshot)")
        #expect(first?.value == pairs.first?["value"]?.string)
        let empty = try #require(store.node("empty"))
        #expect(snapshot.find("\(empty.testId)-empty")?.label == "No values")
    }

    @Test func anUnknownKeyDrawsTheUnsupportedPlaceholderWithItsKey() throws {
        let store = TreeStore(session: "s1")
        let root: JSONValue = [
            "id": "$root", "kind": "root", "status": "ready", "testId": "view", "model": nil,
            "slots": ["children": [
                ["id": "a", "kind": "component", "key": "kn.no-such-key", "status": "ready", "testId": "view-node-a",
                 "props": [:], "model": nil, "a11y": ["role": "none", "traits": []], "events": [], "slots": [:]],
                ["id": "b", "kind": "text", "status": "ready", "testId": "view-node-b", "text": "Sibling"],
            ]],
        ]
        try store.apply(["session": "s1", "generation": "1", "ops": [["op": "replace", "id": "$root", "node": root]]])
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }))
        #expect(snapshot.find("view-node-a-unsupported")?.label?.contains("kn.no-such-key") == true)
        #expect(snapshot.find("view-node-b")?.label == "Sibling")
    }

    /// How many ready nodes of each key, mounted alone, are in their own snapshot by test id,
    /// across every render fixture's last tree.
    static var cached: [String: Int]?

    static func drawnByKey() -> [String: Int] {
        if let cached { return cached }
        var counts: [String: Int] = [:]
        let wanted = ComponentRegistry.entries.map(\.key).filter { $0 != "kn.drawer" }
        for name in Conformance.renderFixtures() {
            // Every claimed key found: the rest of the fixtures would only repeat it.
            if wanted.allSatisfy({ counts[$0] != nil }) { break }
            guard let store = try? lastReadyStore(name) else { continue }
            let session = RenderSession(store: store) { _, _, _ in }
            var ids: [String] = []
            func walk(_ id: String) {
                guard let node = store.node(id) else { return }
                if node.kind == "component", node.status == "ready", node.dialog == nil { ids.append(id) }
                for slot in node.slots.keys.sorted() { node.children(slot).forEach(walk) }
            }
            walk("$root")
            for id in ids {
                guard let node = store.node(id), let key = node.key, ComponentRegistry.views[key] != nil else { continue }
                // One drawn node proves a key: the snapshot of every later one costs main-actor time that
                // the driver tests' 60 s waits share, and the suite's total grows with each fixture.
                if counts[key] != nil { continue }
                let snapshot = AccessibilitySnapshot.of(NodeView(id: id).environment(\.renderSession, session))
                if snapshot.find(node.testId) != nil { counts[key, default: 0] += 1 }
            }
        }
        cached = counts
        return counts
    }

    /// Each claimed key has its own fixture (`render/keys/<key>.json`), and some fixture draws a
    /// ready node of it, mounted alone, in the snapshot.
    @Test(arguments: ComponentRegistry.entries.map(\.key))
    func everyClaimedKeyIsDrawnByItsFixture(_ key: String) throws {
        let own = Conformance.renderDirectory.appendingPathComponent("keys/\(key).json")
        #expect(FileManager.default.fileExists(atPath: own.path), "\(key) has no render fixture keys/\(key).json")
        // A `kn.drawer` is always a dialog target (kn-dev spec p8/28 R2) and a sheet has no place in
        // the snapshot: its own fixture is replayed, and `LayoutViewTests` checks its presentation.
        if key == "kn.drawer" { return }
        #expect((Self.drawnByKey()[key] ?? 0) > 0, "no fixture draws \(key) ready in the snapshot")
    }
}
#endif
