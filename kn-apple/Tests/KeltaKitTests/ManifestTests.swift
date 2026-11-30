import Foundation
import Testing
@testable import KeltaKit

/// Spec p8/02 R14, R15, R17: the committed manifest is the registry's, and every action it names
/// is one of `ui-menu-items.v1`'s.
struct ManifestTests {
    @Test func rendererAppleJsonEqualsTheRegistry() throws {
        let committed = try String(contentsOf: repoRoot.appendingPathComponent("kn-apple/catalog/renderer-apple.json"), encoding: .utf8)
        #expect(committed == RendererManifest.apple.canonicalJSON, "run `swift run kn-apple-manifest` in kn-apple/ and commit catalog/renderer-apple.json")
    }

    /// W2: the watch's manifest is the watch registry's, and draws only the wrist keys.
    @Test func rendererWatchJsonEqualsTheWatchRegistry() throws {
        let committed = try String(contentsOf: repoRoot.appendingPathComponent("kn-apple/catalog/renderer-watch.json"), encoding: .utf8)
        #expect(committed == RendererManifest.watch.canonicalJSON, "run `swift run kn-apple-manifest --renderer watch` in kn-apple/ and commit catalog/renderer-watch.json")
        #expect(RendererManifest.watch.renderer == "watch")
        #expect(RendererManifest.watch.components[.view] == ["kn.action-button", "kn.stack", "kn.stat"])
        // Every key the watch draws, the phone draws too: the watch claims no key of its own.
        let apple = Set(ComponentRegistry.entries.map(\.key))
        #expect(WatchRegistry.entries.allSatisfy { apple.contains($0.key) })
        #expect(Set(WatchRegistry.menuActions).isSubset(of: Set(MenuActionTable.implemented)))
    }

    @Test func theManifestIsCanonicalJson() throws {
        let generated = RendererManifest.apple.canonicalJSON
        let object = try JSONSerialization.jsonObject(with: Data(generated.utf8)) as! [String: Any]
        #expect(object["renderer"] as? String == "apple")
        #expect(Set((object["components"] as! [String: Any]).keys) == ["record-action", "route", "slot", "view"])
        let again = try JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        #expect(try JSONSerialization.jsonObject(with: again) as? NSDictionary == object as NSDictionary)
    }

    @Test func everyImplementedMenuActionIsAContractAction() throws {
        let schema = try String(contentsOf: repoRoot.appendingPathComponent("kn-protocol/schemas/ui/ui-menu-items.v1.schema.json"), encoding: .utf8)
        for action in MenuActionTable.implemented {
            #expect(schema.contains("\"\(action)\""), "\(action) is not a ui-menu-items action")
        }
    }

    @Test func listsAreSortedAndUnique() {
        let manifest = RendererManifest(
            renderer: "apple",
            entries: [RegistryEntry(key: "kn.stack", placements: [.view]), RegistryEntry(key: "kn.alert", placements: [.view, .slot])],
            menuActions: ["shell.theme-mode", "shell.density", "shell.theme-mode"]
        )
        #expect(manifest.components[.view] == ["kn.alert", "kn.stack"])
        #expect(manifest.components[.slot] == ["kn.alert"])
        #expect(manifest.components[.route] == [])
        #expect(manifest.menuActions == ["shell.density", "shell.theme-mode"])
    }
}
