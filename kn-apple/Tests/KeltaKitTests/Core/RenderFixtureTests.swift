// The Swift runner of the shared render fixtures (kn-dev spec p8/02 R60, p2/46 R55): every
// `kn-protocol/ui/conformance/render/**` file replayed through the uniffi binding, each step's
// patches and effects compared with the file. The same files run in Rust and on the WASM, so a
// pass here proves the binding carries every value unchanged (decimals as text, instants, nulls).
import Foundation
import KeltaCore
@testable import KeltaKit
import Testing

enum Conformance {
    /// kn-dev's root, from this file's place in the checkout.
    static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    static let renderDirectory = root.appendingPathComponent("kn-protocol/ui/conformance/render")

    /// Every render fixture, by its path under `render/`, in a stable order.
    static func renderFixtures() -> [String] {
        let walker = FileManager.default.enumerator(atPath: renderDirectory.path)
        var names: [String] = []
        while let name = walker?.nextObject() as? String {
            if name.hasSuffix(".json") { names.append(name) }
        }
        return names.sorted()
    }

    static func json(_ text: String) throws -> Any {
        try JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed])
    }

    static func text(_ value: Any) throws -> String {
        String(decoding: try JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed]), as: UTF8.self)
    }

    /// JSON equality: objects by key, arrays in order, numbers by value.
    static func same(_ a: Any, _ b: Any) -> Bool {
        switch (a, b) {
        case let (a as [String: Any], b as [String: Any]):
            return a.count == b.count && a.allSatisfy { key, value in b[key].map { same(value, $0) } ?? false }
        case let (a as [Any], b as [Any]):
            return a.count == b.count && zip(a, b).allSatisfy { same($0, $1) }
        case let (a as NSNumber, b as NSNumber):
            return a == b
        case let (a as String, b as String):
            return a == b
        case (is NSNull, is NSNull):
            return true
        default:
            return false
        }
    }
}

@Suite struct RenderFixtureTests {
    @Test func theCorpusIsThere() {
        #expect(Conformance.renderFixtures().count > 100)
    }

    @Test(arguments: Conformance.renderFixtures())
    func everyStepMatchesThroughTheBinding(_ name: String) throws {
        let data = try Data(contentsOf: Conformance.renderDirectory.appendingPathComponent(name))
        let fixture = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        let core = try UiCore(
            catalog: try Conformance.text(fixture["catalog"] ?? [:]),
            manifest: try Conformance.text(fixture["manifest"] ?? [:]),
            context: try Conformance.text(fixture["context"] ?? [:]),
            locale: nil
        )
        let steps = try #require(fixture["steps"] as? [[String: Any]])
        for (index, step) in steps.enumerated() {
            let input = try Conformance.text(try #require(step["input"]))
            let output = try Conformance.json(try core.handle(input: input, now: step["now"] as? String))
            let expect = try #require(step["expect"] as? [String: Any])
            let wanted: [String: Any] = ["patches": expect["patches"] ?? [], "effects": expect["effects"] ?? []]
            let got = try Conformance.text(output)
            #expect(Conformance.same(output, wanted), "\(name) step \(index) (\(step["note"] as? String ?? "")): \(got)")
        }
    }
}

/// The Swift tree store, fed each fixture's patches, holds the tree the core holds (p2/46 R31).
@MainActor @Suite struct TreeStoreTests {
    @Test(arguments: Conformance.renderFixtures())
    func thePatchesBuildTheCoresTree(_ name: String) throws {
        let data = try Data(contentsOf: Conformance.renderDirectory.appendingPathComponent(name))
        let fixture = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        let core = try UiCore(
            catalog: try Conformance.text(fixture["catalog"] ?? [:]),
            manifest: try Conformance.text(fixture["manifest"] ?? [:]),
            context: try Conformance.text(fixture["context"] ?? [:]),
            locale: nil
        )
        var stores: [String: TreeStore] = [:]
        var compared = 0
        for (index, step) in try #require(fixture["steps"] as? [[String: Any]]).enumerated() {
            let input = try Conformance.text(try #require(step["input"]))
            let output = try JSONValue.parse(try core.handle(input: input, now: step["now"] as? String))
            for patch in output["patches"]?.array ?? [] {
                let session = try #require(patch["session"]?.string)
                let store = stores[session] ?? TreeStore(session: session)
                stores[session] = store
                try store.apply(patch)
            }
            for (session, store) in stores {
                guard let text = try core.tree(session: session) else { continue }
                let wanted = try JSONValue.parse(text)
                compared += 1
                #expect(store.tree() == wanted, "\(name) step \(index): session \(session)\n\(store.tree().text)\n\(wanted.text)")
            }
        }
        #expect(stores.isEmpty || compared > 0, "\(name): no tree to compare")
    }

    @Test func anOlderGenerationIsDropped() throws {
        let store = TreeStore(session: "s1")
        let root: JSONValue = ["id": "$root", "kind": "root", "status": "ready", "slots": ["children": []], "model": nil, "testId": "view"]
        #expect(try store.apply(["session": "s1", "generation": "2", "ops": [["op": "replace", "id": "$root", "node": root]]]))
        #expect(try store.apply(["session": "s1", "generation": "1", "ops": [["op": "replace", "id": "$root", "path": "/status", "value": "error"]]]) == false)
        #expect(store.node("$root")?.status == "ready")
        #expect(try store.apply(["session": "s2", "generation": "3", "ops": []]) == false)
    }
}
