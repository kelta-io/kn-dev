// The app launches to the workspace screen and refuses an address that is not a workspace URL
// (kn-dev spec p8/02 R57). The smoke flows of R62 join with the core and native sign-in.
import XCTest

final class LaunchTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    func testLaunchesToTheWorkspaceScreen() {
        let app = XCUIApplication()
        app.launch()
        let field = app.textFields["workspace-url"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["workspace-continue"].exists)
    }

    @MainActor
    func testRefusesAnAddressThatIsNotAWorkspace() {
        let app = XCUIApplication()
        app.launch()
        let field = app.textFields["workspace-url"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        #if os(macOS)
        field.click()
        field.typeKey("a", modifierFlags: .command)
        #else
        field.tap()
        #endif
        field.typeText("http://example.com/two/segments\n")
        XCTAssertTrue(app.staticTexts["workspace-url-error"].waitForExistence(timeout: 5))
    }
}
