import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

/// Kn-dev spec p8/14 R23, R25: the apple renderer draws a display object's `icon` (decorative,
/// before the value) and `tone` (the value as Ledger's tone badge with its text), as the web does,
/// wherever `DisplayValue` draws a value (record detail, header, list cells, cards).
@MainActor
struct RecordViewsTests {
    private func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    @Test func drawsIconAndTone() throws {
        let ruled = try json(#"{"text":"-1,250.00","numeric":true,"icon":"triangle-alert","tone":"danger"}"#)
        let parts = DisplayParts(ruled)
        #expect(parts.icon == "triangle-alert")
        #expect(parts.tone == .danger)
        #expect(DisplayValue.badged(ruled, parts))

        // A picklist's badges take the rule's tone; a tone the set lacks is none.
        let picked = DisplayParts(try json(#"{"text":"Open","badges":[{"text":"Open","tone":"info"}],"tone":"warning"}"#))
        #expect(picked.badges.map(\.tone) == [.warning])
        #expect(DisplayParts(try json(#"{"text":"x","tone":"loud","icon":""}"#)).tone == nil)
        #expect(DisplayParts(try json(#"{"text":"x","icon":""}"#)).icon == nil)

        // An empty value, rows or an error keep their own drawing.
        let empty = try json(#"{"text":"—","empty":true,"tone":"warning"}"#)
        #expect(!DisplayValue.badged(empty, DisplayParts(empty)))
        let failed = try json(#"{"text":"","error":"Division by zero","tone":"warning"}"#)
        #expect(!DisplayValue.badged(failed, DisplayParts(failed)))

        #if os(macOS)
        let session = RenderSession(store: TreeStore(session: "s")) { _, _, _ in }
        // The text carries the value: the icon is never an element of its own.
        for value in [ruled, try json(#"{"text":"Germany","icon":"flag:de"}"#), try json(#"{"text":"Acme","icon":"building-2","link":{"route":"r"}}"#)] {
            let snapshot = AccessibilitySnapshot.of(
                DisplayValue(value: value, session: session).accessibilityElement(children: .contain).accessibilityIdentifier("value")
            )
            let labels = snapshot.flattened.compactMap(\.label).filter { !$0.isEmpty }
            #expect(labels.contains(value["text"]?.string ?? "?"), "\(snapshot)")
            #expect(!snapshot.flattened.contains { $0.traits.contains(.image) }, "\(snapshot)")
        }
        #endif
    }
}
