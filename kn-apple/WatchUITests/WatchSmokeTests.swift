// The watch's smoke flow (kn-dev spec p8/02 W4, §6 `WatchSmokeTests`; p8/03 R45): in the fixture
// mode the phone lists one workspace and approves the watch's code, so the flow is the watch's
// own: pick the workspace, see the code, reach the home with its watch view, sign out.
import XCTest

final class WatchSmokeTests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchEnvironment["KN_UI_TEST_AUTH"] = "fixture"
        app.launch()
    }

    /// "Sign in through the phone": the workspace the phone listed, the device grant, the home.
    func testSignInThroughThePhoneShowsTheHome() {
        XCTAssertTrue(app.buttons["watch-workspace-acme"].waitForExistence(timeout: 30), "the phone's workspace is listed")
        pickTheWorkspace()
        let view = app.buttons["watch-view-ops.watch-summary"]
        XCTAssertTrue(view.waitForExistence(timeout: 30), "the approved code signs the watch in to its home")
        XCTAssertEqual(view.label, "Summary", "the manifest's watch view, by its title")
    }

    /// The watch signs out on its own (p8/03 R47): back to the phone's list.
    func testSignOutReturnsToTheList() {
        pickTheWorkspace()
        let signOut = app.buttons["watch-sign-out"]
        XCTAssertTrue(signOut.waitForExistence(timeout: 30))
        signOut.tap()
        XCTAssertTrue(app.buttons["watch-workspace-acme"].waitForExistence(timeout: 30))
    }

    /// Taps the listed workspace once it can be hit. A small watch can drop the first tap
    /// after a cold launch, so the tap is repeated only while the list is still on screen.
    private func pickTheWorkspace() {
        let workspace = app.buttons["watch-workspace-acme"].firstMatch
        XCTAssertTrue(workspace.waitForExistence(timeout: 30), "the phone's workspace is listed")
        let hittable = expectation(for: NSPredicate(format: "isHittable == true"), evaluatedWith: workspace)
        wait(for: [hittable], timeout: 10)
        for _ in 0..<3 {
            workspace.tap()
            if workspace.waitForNonExistence(timeout: 5) { return }
        }
    }
}
