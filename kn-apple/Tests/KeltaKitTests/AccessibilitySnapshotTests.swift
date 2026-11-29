#if os(macOS)
import SwiftUI
import Testing
@testable import KeltaKit

/// The in-process snapshot of spec p8/02 R60 on hand-built views (macOS; iOS reads the same
/// snapshot through XCUITest, `KeltaUITests/SnapshotTests.swift`). The render fixtures of W3 use
/// it once the core exists.
@MainActor
struct AccessibilitySnapshotTests {
    @Test func readsIdentifierLabelValueAndTraits() {
        let snapshot = AccessibilitySnapshot.of(
            VStack {
                Text("Orders").accessibilityAddTraits(.isHeader).accessibilityIdentifier("page-title")
                Button("Approve") {}.accessibilityIdentifier("approve")
                Text("3").accessibilityLabel("Open orders").accessibilityValue("3").accessibilityIdentifier("open-count")
            }
        )
        let title = snapshot.find("page-title")
        #expect(title?.label == "Orders")
        #expect(title?.traits.contains(.header) == true)
        let approve = snapshot.find("approve")
        #expect(approve?.label == "Approve")
        #expect(approve?.traits.contains(.button) == true)
        let count = snapshot.find("open-count")
        #expect(count?.label == "Open orders")
        #expect(count?.value == "3")
    }

    @Test func keepsReadingOrder() {
        let snapshot = AccessibilitySnapshot.of(
            VStack {
                Text("First").accessibilityIdentifier("a")
                Text("Second").accessibilityIdentifier("b")
                Text("Third").accessibilityIdentifier("c")
            }
        )
        let ids = snapshot.flattened.compactMap(\.identifier)
        #expect(ids == ["a", "b", "c"])
    }

    @Test func aContainerKeepsItsChildren() {
        let snapshot = AccessibilitySnapshot.of(
            VStack {
                Text("Inside").accessibilityIdentifier("inner")
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("outer")
        )
        let outer = snapshot.find("outer")
        #expect(outer?.children.compactMap(\.identifier) == ["inner"])
    }

    @Test func aCombinedElementIsOneNode() {
        let snapshot = AccessibilitySnapshot.of(
            HStack {
                Text("Revenue")
                Text("1,200")
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("stat")
        )
        let stat = snapshot.find("stat")
        #expect(stat != nil)
        #expect(stat?.children.isEmpty == true)
        #expect(stat?.label?.contains("Revenue") == true)
    }
}
#endif
