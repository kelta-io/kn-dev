// The XCUITest snapshot reads the app's first screen (spec p8/02 R34, R60): every control is
// found by its test id, with the trait its element type gives, in reading order.
import KeltaKit
import XCTest

final class SnapshotTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    func testTheWorkspaceScreenSnapshot() throws {
        let app = XCUIApplication()
        app.launch()
        XCTAssertTrue(app.textFields["workspace-url"].waitForExistence(timeout: 10))
        let snapshot = try AccessibilityNode.of(app)
        let field = try XCTUnwrap(snapshot.find("workspace-url"), "\(snapshot)")
        XCTAssertTrue(field.traits.contains(.textField), "\(field)")
        let next = try XCTUnwrap(snapshot.find("workspace-continue"), "\(snapshot)")
        XCTAssertTrue(next.traits.contains(.button), "\(next)")
        let order = snapshot.flattened.compactMap(\.identifier)
        let fieldIndex = try XCTUnwrap(order.firstIndex(of: "workspace-url"))
        let nextIndex = try XCTUnwrap(order.firstIndex(of: "workspace-continue"))
        XCTAssertLessThan(fieldIndex, nextIndex, "reading order: \(order)")
    }
}
