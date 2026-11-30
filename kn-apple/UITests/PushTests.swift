// Push on the device (kn-dev spec p8/02 R53, R54), through the fixture issuer. The OS permission
// prompt is the system's own: these tests check the app's explanation that comes before it, and
// answer "Not now" so no system alert appears. A tapped push is simulated with `KN_UI_TEST_PUSH`
// (a notification's `userInfo` as JSON), which a Debug fixture build hands to the same
// `PushInbox.tapped` path the notification delegate uses; tapping a real banner would need
// SpringBoard and a signed build with the push entitlement.
import XCTest

final class PushTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    func testPermissionIsAskedAfterSignInNotAtLaunch() {
        let app = XCUIApplication()
        app.launchEnvironment["KN_UI_TEST_AUTH"] = "fixture"
        app.launchEnvironment["KN_UI_TEST_PUSH_PROMPT"] = "1"
        app.launch()
        // At launch: the workspace screen, no explanation.
        XCTAssertTrue(app.textFields["workspace-url"].waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertFalse(app.staticTexts["push-explanation"].exists)
        Flow.signIn(app)
        // After the first sign-in: the explanation, then the OS prompt only on Allow.
        XCTAssertTrue(app.staticTexts["push-explanation"].waitForExistence(timeout: Flow.screenTimeout))
        Flow.tap(app.buttons["push-not-now"])
        XCTAssertTrue(app.staticTexts["push-explanation"].waitForNonExistence(timeout: Flow.screenTimeout))
        #if os(iOS)
        // Asked once: a relaunch on the kept record shows no explanation. Offline, as OfflineTests:
        // a relaunched fixture issuer knows no earlier refresh token. An unsigned Mac build keeps
        // the record in memory only, so nothing survives a relaunch there.
        app.terminate()
        app.launchEnvironment["KN_UI_TEST_KEEP_SESSION"] = "1"
        app.launchEnvironment["KN_UI_TEST_OFFLINE"] = "1"
        app.launch()
        XCTAssertTrue(app.staticTexts["signed-in-workspace"].waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertFalse(app.staticTexts["push-explanation"].exists)
        #endif
    }

    @MainActor
    /// A launch from a tapped push, signed out: the push's workspace opens for sign-in, and after
    /// it the push's route.
    func testASimulatedPushOpensTheRoute() {
        let app = XCUIApplication()
        app.launchEnvironment["KN_UI_TEST_AUTH"] = "fixture"
        app.launchEnvironment["KN_UI_TEST_PUSH"] = #"{"aps":{"alert":{"title":"Approval waiting"}},"kn":{"workspace":"https://kelta.test/acme","notificationId":"0190a0c0-0000-7000-8000-000000000001","route":"core.app.record","params":{"collection":"deals","id":"42"}}}"#
        app.launch()
        let button = app.buttons["sign-in"]
        XCTAssertTrue(button.waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertEqual(Flow.text(app.staticTexts["workspace-chosen"]), "https://kelta.test/acme")
        Flow.tap(button)
        XCTAssertTrue(app.staticTexts["signed-in-workspace"].waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertEqual(Flow.text(app.staticTexts["signed-in-workspace"]), "https://kelta.test/acme")
        let route = app.staticTexts["debug-push-route"]
        XCTAssertTrue(route.waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertEqual(Flow.text(route), "core.app.record collection=deals id=42")
    }
}
