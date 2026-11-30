// `RendererCopy` (kn-dev spec p8/02 R36): server messages first, then `Renderer.strings`; a
// plural message picks its form by the host locale's category.
import Testing
@testable import KeltaKit

@Suite struct RendererCopyTests {
    @Test func aPluralPicksTheLocalesForm() {
        let copy = RendererCopy()
        let english = AppleLocale(tag: "en")
        #expect(copy.plural("blocks.htmlDocument.remoteImages", count: "1", locale: english) == "1 remote image is blocked.")
        #expect(copy.plural("blocks.htmlDocument.remoteImages", count: "3", locale: english) == "3 remote images are blocked.")
    }

    @Test func theServersFormsComeFirst() {
        let copy = RendererCopy(server: ["blocks.list.groupCount": .object(["one": .string("{count} row"), "other": .string("{count} rows")])])
        let english = AppleLocale(tag: "en")
        #expect(copy.plural("blocks.list.groupCount", count: "1", locale: english) == "1 row")
        #expect(copy.plural("blocks.list.groupCount", count: "2", locale: english) == "2 rows")
    }

    @Test func theBundledCatalogJoinsAPluralsForms() {
        let catalog = RendererCopy.catalog(["a.one": "{count} row", "a.other": "{count} rows", "b.one": "Step one", "c": "C"])
        #expect(catalog["a"] == .object(["one": .string("{count} row"), "other": .string("{count} rows")]))
        // No `other`: an ordinary key that ends like a category.
        #expect(catalog["b.one"] == .string("Step one"))
        #expect(catalog["c"] == .string("C"))
    }

    @Test func theCoreGetsTheBundledCopy() {
        #expect(RendererCopy.bundled["blocks.list.searchPlaceholder"] == .string("Search"))
        #expect(RendererCopy.bundled["blocks.htmlDocument.remoteImages"]?["other"]?.string == "{count} remote images are blocked.")
    }

    @Test func formatPutsInItsArguments() {
        #expect(RendererCopy().format("blocks.tree.more", [:]) == "Show more")
        #expect(RendererCopy(server: ["x": .string("{a} and {b}")]).format("x", ["a": "1", "b": "2"]) == "1 and 2")
    }
}
