// Native sign-in through the fixture issuer (kn-dev spec p8/03 R27, R32, R34, R38, R39, R41, R44):
// the app runs with `KN_UI_TEST_AUTH=fixture`, which wires `FixtureIssuer` as the workspace
// `https://kelta.test/acme` and skips the browser.
import XCTest

@MainActor
enum Flow {
    /// How long a test waits for a screen. A cold simulator on a CI runner takes most of 10 s to
    /// show the first one; the wait ends as soon as the element exists.
    static let screenTimeout: TimeInterval = 30

    /// The fixture mode also starts from a clean device state (no last workspace, no session)
    /// unless `keepSession`, so every test sees the first screen whatever ran before it.
    /// `workspace` also serves the fixture workspace (p8/02 R62): signed in, the chrome shows.
    static func launch(keepSession: Bool = false, offline: Bool = false, workspace: Bool = false, assignments: Bool = false) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchEnvironment["KN_UI_TEST_AUTH"] = "fixture"
        if workspace || assignments { app.launchEnvironment["KN_UI_TEST_WORKSPACE"] = "1" }
        if assignments { app.launchEnvironment["KN_UI_TEST_ASSIGNMENTS"] = "1" }
        if keepSession { app.launchEnvironment["KN_UI_TEST_KEEP_SESSION"] = "1" }
        if offline { app.launchEnvironment["KN_UI_TEST_OFFLINE"] = "1" }
        app.launch()
        return app
    }

    static func tap(_ element: XCUIElement) {
        #if os(macOS)
        element.click()
        #else
        element.tap()
        #endif
    }

    static func chooseWorkspace(_ app: XCUIApplication, _ url: String = "https://kelta.test/acme") {
        let field = app.textFields["workspace-url"]
        XCTAssertTrue(field.waitForExistence(timeout: Flow.screenTimeout))
        tap(field)
        // The field opens with the last workspace filled in: clear it first.
        #if os(macOS)
        field.typeKey("a", modifierFlags: .command)
        field.typeKey(.delete, modifierFlags: [])
        #else
        let current = (field.value as? String) ?? ""
        if !current.isEmpty, current != field.placeholderValue {
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        #endif
        field.typeText(url + "\n")
    }

    static func signIn(_ app: XCUIApplication) {
        chooseWorkspace(app)
        let button = app.buttons["sign-in"]
        XCTAssertTrue(button.waitForExistence(timeout: Flow.screenTimeout))
        tap(button)
        let signedIn = app.staticTexts["signed-in-workspace"].waitForExistence(timeout: Flow.screenTimeout)
        let error = app.staticTexts["sign-in-error"]
        XCTAssertTrue(signedIn, error.exists ? "sign-in failed: \(text(error))" : "not signed in")
    }

    /// A user menu item: an identified button on iOS, a menu item on macOS.
    static func menu(_ app: XCUIApplication, _ identifier: String, title: String) {
        // A SwiftUI `Menu` is a button on iOS and a menu button on macOS.
        #if os(macOS)
        let menu = app.menuButtons["user-menu"]
        #else
        let menu = app.buttons["user-menu"]
        #endif
        XCTAssertTrue(menu.waitForExistence(timeout: 5), "no user menu")
        tap(menu)
        let candidates = [app.buttons[identifier], app.menuItems[identifier], app.buttons[title], app.menuItems[title]]
        for candidate in candidates where candidate.waitForExistence(timeout: 2) {
            tap(candidate)
            return
        }
        XCTFail("no menu item \(identifier)")
    }

    /// A static text's string: its label on iOS, its value on macOS.
    static func text(_ element: XCUIElement) -> String {
        if !element.label.isEmpty { return element.label }
        return (element.value as? String) ?? ""
    }

    static func scan(_ app: XCUIApplication) -> String {
        let button = app.buttons["debug-secret-scan"]
        XCTAssertTrue(button.waitForExistence(timeout: 5))
        tap(button)
        let result = app.staticTexts["debug-secret-scan-result"]
        XCTAssertTrue(result.waitForExistence(timeout: Flow.screenTimeout))
        return text(result)
    }
}

final class SignInTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    func testSignInThroughTheFixtureIssuer() {
        let app = Flow.launch()
        Flow.signIn(app)
        XCTAssertEqual(Flow.text(app.staticTexts["signed-in-workspace"]), "https://kelta.test/acme")
        // shell.sign-out: back to sign-in for the workspace.
        Flow.menu(app, "menu-sign-out", title: "Sign out")
        XCTAssertTrue(app.buttons["sign-in"].waitForExistence(timeout: Flow.screenTimeout))
    }

    @MainActor
    func testSwitchingKeepsTheSessionAndReopensIt() {
        let app = Flow.launch()
        Flow.signIn(app)
        // shell.switch-workspace: no token moves; choosing the same workspace opens it (R44).
        Flow.menu(app, "menu-switch-workspace", title: "Switch workspace")
        Flow.chooseWorkspace(app)
        XCTAssertTrue(app.staticTexts["signed-in-workspace"].waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertFalse(app.buttons["sign-in"].exists)
    }

    /// kn-dev spec p9/13 R20, R21: the user menu's picker switches the session in place: no
    /// browser, the workspace's session restarts at the home route under the new binding.
    @MainActor
    func testSwitchInPlace() {
        let app = Flow.launch(assignments: true)
        Flow.chooseWorkspace(app)
        let button = app.buttons["sign-in"]
        XCTAssertTrue(button.waitForExistence(timeout: Flow.screenTimeout))
        Flow.tap(button)
        let home = app.descendants(matching: .any).matching(identifier: "home-title").firstMatch
        XCTAssertTrue(home.waitForExistence(timeout: Flow.screenTimeout), "the home route never showed")
        let bound = app.staticTexts["debug-assignment"]
        XCTAssertTrue(bound.waitForExistence(timeout: 5))
        XCTAssertEqual(Flow.text(bound), "assignment-north")
        // The menu reads the list when it opens; on macOS the first open may come before it.
        Flow.menu(app, "assignment-assignment-south", title: "South · Member")
        let switched = NSPredicate(format: "label == %@ OR value == %@", "assignment-south", "assignment-south")
        expectation(for: switched, evaluatedWith: bound)
        waitForExpectations(timeout: Flow.screenTimeout)
        XCTAssertTrue(home.waitForExistence(timeout: Flow.screenTimeout), "the home route did not reopen")
        XCTAssertFalse(app.buttons["sign-in"].exists)
    }
}

final class SecretScanTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    /// R32, R39: after sign-in, switching and sign-out, no token or code the fixture issued is in
    /// the app's container, its `UserDefaults`, its caches or the pasteboard.
    @MainActor
    func testNothingInTheContainerUserDefaultsOrCachesHoldsTheFixturesTokens() {
        let app = Flow.launch()
        Flow.signIn(app)
        XCTAssertEqual(Flow.scan(app), "clean")
        Flow.menu(app, "menu-switch-workspace", title: "Switch workspace")
        Flow.chooseWorkspace(app)
        XCTAssertTrue(app.staticTexts["signed-in-workspace"].waitForExistence(timeout: Flow.screenTimeout))
        Flow.menu(app, "menu-sign-out", title: "Sign out")
        XCTAssertTrue(app.buttons["sign-in"].waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertEqual(Flow.scan(app), "clean")
    }
}

final class OfflineTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    /// R38, p8/02 R47: with a record and no network the app starts on the last workspace with the
    /// offline banner, and the record stays.
    @MainActor
    func testTheAppStartsOfflineOnTheLastWorkspace() throws {
        #if os(macOS)
        // An unsigned Mac build keeps the fixture's session in memory (no data protection
        // keychain without a team), so nothing survives a relaunch.
        throw XCTSkip("the record survives a relaunch only in the Simulator's keychain")
        #else
        let first = Flow.launch()
        Flow.signIn(first)
        first.terminate()
        let app = Flow.launch(keepSession: true, offline: true)
        XCTAssertTrue(app.staticTexts["signed-in-workspace"].waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertTrue(app.staticTexts["offline-banner"].exists || app.otherElements["offline-banner"].exists)
        XCTAssertFalse(app.buttons["sign-in"].exists)
        #endif
    }
}
