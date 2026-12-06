// The smoke flows (kn-dev spec p8/02 R62) on the fixture workspace: the app runs with
// `KN_UI_TEST_AUTH=fixture` and `KN_UI_TEST_WORKSPACE=1`, so the fixture issuer signs in and the
// same origin serves the manifest, the views and the seeded records (`FixtureWorkspace`). Each
// flow starts from a fresh launch and a fresh sign-in.
import XCTest

@MainActor
enum Smoke {
    /// Signs in to the fixture workspace and waits for the home route's header.
    static func start() -> XCUIApplication {
        let app = Flow.launch(workspace: true)
        Flow.chooseWorkspace(app)
        let button = app.buttons["sign-in"]
        XCTAssertTrue(button.waitForExistence(timeout: Flow.screenTimeout))
        Flow.tap(button)
        let title = element(app, "home-title")
        XCTAssertTrue(title.waitForExistence(timeout: Flow.screenTimeout), "the home route never showed")
        return app
    }

    /// The first element of any type with this identifier.
    static func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    /// Opens a link of the fixture's `work` menu: in a compact window its tab, then the link; in a
    /// split view the sidebar's link.
    static func openMenuLink(_ app: XCUIApplication, _ key: String) {
        let link = element(app, "nav-link-\(key)")
        #if os(iOS)
        if !link.waitForExistence(timeout: 2) {
            let tab = app.tabBars.buttons["Work"]
            XCTAssertTrue(tab.waitForExistence(timeout: Flow.screenTimeout), "no Work tab")
            tab.tap()
        }
        #endif
        XCTAssertTrue(link.waitForExistence(timeout: Flow.screenTimeout), "no menu link \(key)")
        Flow.tap(link)
    }

    /// Opens the items list and waits for its first row.
    static func openList(_ app: XCUIApplication) -> XCUIElement {
        openMenuLink(app, "items")
        let first = element(app, "row-0")
        XCTAssertTrue(first.waitForExistence(timeout: Flow.screenTimeout), "the list never showed a row")
        return first
    }

    /// Waits until `element`'s label or value contains `text` (a text field's label is its
    /// field's label, its text the value).
    static func waitForText(_ element: XCUIElement, _ text: String, timeout: TimeInterval = Flow.screenTimeout) -> Bool {
        let predicate = NSPredicate { object, _ in
            guard let element = object as? XCUIElement, element.exists else { return false }
            return element.label.contains(text) || ((element.value as? String) ?? "").contains(text)
        }
        return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: predicate, object: element)], timeout: timeout) == .completed
    }

    /// Scrolls the screen until `element` can be tapped.
    static func scrollTo(_ app: XCUIApplication, _ element: XCUIElement) {
        for _ in 0 ..< 12 where !(element.exists && element.isHittable) {
            #if os(iOS)
            app.swipeUp()
            #else
            detail(app).scroll(byDeltaX: 0, deltaY: -400)
            #endif
        }
        XCTAssertTrue(element.isHittable, "\(element) never came into view")
    }

    #if os(macOS)
    /// A point in the detail column: the sidebar is a scroll view too, so a scroll goes where
    /// the pointer is, right of the sidebar.
    static func detail(_ app: XCUIApplication) -> XCUICoordinate {
        app.windows.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.7, dy: 0.6))
    }
    #endif

    /// Scrolls back up until `element` is drawn.
    static func scrollBack(_ app: XCUIApplication, _ element: XCUIElement) {
        for _ in 0 ..< 12 where !element.waitForExistence(timeout: 1) {
            #if os(iOS)
            app.swipeDown()
            #else
            detail(app).scroll(byDeltaX: 0, deltaY: 400)
            #endif
        }
    }

    /// A stage path's current step: in a compact column its step-of line, wider the step itself.
    static func stage(_ app: XCUIElement, _ testId: String, step: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier IN %@", ["\(testId)-step-of", "\(testId)-step-\(step)"]))
            .firstMatch
    }

    /// Opens a list row: a tap on a compact row, a double click on a table row.
    static func openRow(_ row: XCUIElement) {
        #if os(macOS)
        row.doubleClick()
        #else
        row.tap()
        #endif
    }

    /// Replaces a text field's text.
    static func replace(_ field: XCUIElement, with text: String) {
        Flow.tap(field)
        #if os(macOS)
        field.typeKey("a", modifierFlags: .command)
        field.typeKey(.delete, modifierFlags: [])
        #else
        let current = (field.value as? String) ?? ""
        if !current.isEmpty, current != field.placeholderValue {
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        #endif
        field.typeText(text)
    }
}

final class SmokeTests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    /// The home route: the manifest's `home`, a view read after the socket's ack.
    @MainActor
    func testOpenTheHomeRoute() {
        let app = Smoke.start()
        XCTAssertTrue(Smoke.waitForText(Smoke.element(app, "home-title"), "Welcome"))
    }

    /// The menu's record list, then past its first page: page 2 starts at the 26th record.
    @MainActor
    func testOpenAMenusRecordListAndScrollPastAPage() {
        let app = Smoke.start()
        let first = Smoke.openList(app)
        XCTAssertTrue(Smoke.waitForText(first, "Item 001"))
        let next = Smoke.element(app, "pagination-next")
        Smoke.scrollTo(app, next)
        Flow.tap(next)
        // The rows are lazy: back at the top, the first row is drawn again.
        let row = Smoke.element(app, "row-0")
        Smoke.scrollBack(app, row)
        XCTAssertTrue(Smoke.waitForText(row, "Item 026"), "page 2 never showed")
    }

    /// The list's search: the display field by `icontains`, read again from page 1.
    @MainActor
    func testSearch() {
        let app = Smoke.start()
        _ = Smoke.openList(app)
        let search = Smoke.element(app, "search-input")
        XCTAssertTrue(search.waitForExistence(timeout: Flow.screenTimeout), "no search field")
        Smoke.replace(search, with: "Item 05\n")
        XCTAssertTrue(Smoke.waitForText(Smoke.element(app, "row-0"), "Item 050"), "the search never answered")
        XCTAssertTrue(Smoke.element(app, "row-9").waitForExistence(timeout: Flow.screenTimeout))
        XCTAssertFalse(Smoke.element(app, "row-10").exists, "the search kept rows that do not match")
    }

    /// A record, its form, and a save: the fixture takes the `PATCH` only with the record's
    /// `If-Match`, and the form then shows the saved record.
    @MainActor
    func testOpenARecordEditAndSaveIt() {
        let app = Smoke.start()
        let first = Smoke.openList(app)
        XCTAssertTrue(Smoke.waitForText(first, "Item 001"))
        Smoke.openRow(first)
        let title = Smoke.element(app, "record-title")
        XCTAssertTrue(Smoke.waitForText(title, "Item 001"), "the record never showed")
        let edit = Smoke.element(app, "edit-button")
        XCTAssertTrue(edit.waitForExistence(timeout: Flow.screenTimeout), "no edit button")
        Flow.tap(edit)
        let name = app.textFields["field-name"]
        XCTAssertTrue(name.waitForExistence(timeout: Flow.screenTimeout), "the form never showed")
        XCTAssertTrue(Smoke.waitForText(name, "Item 001"))
        Smoke.replace(name, with: "Item 001 saved")
        let save = Smoke.element(app, "save-button")
        Smoke.scrollTo(app, save)
        Flow.tap(save)
        // Saved: the form opens the record's detail route, read again.
        XCTAssertTrue(Smoke.waitForText(Smoke.element(app, "record-title"), "Item 001 saved"), "the save never showed")
    }

    /// A record route opens the collection's record page (kn-dev spec p2/34): an item has no
    /// assigned page, so the default one, with the stage field's path and a tab per related list;
    /// a task's route has `detail.page` assigned, a page of `kn.tabs` over a stage path. Its
    /// Schedule tab draws the tasks as a `kn.timeline`, mounted only once selected.
    @MainActor
    func testOpenARecordPageWithTabsAndAStagePath() {
        let app = Smoke.start()
        let first = Smoke.openList(app)
        XCTAssertTrue(Smoke.waitForText(first, "Item 001"))
        Smoke.openRow(first)
        XCTAssertTrue(Smoke.waitForText(Smoke.element(app, "record-title"), "Item 001"), "the record never showed")
        // The default page's stage path: the item's state, Closed current.
        let stage = Smoke.stage(app, "view-node-stage", step: "closed")
        XCTAssertTrue(stage.waitForExistence(timeout: Flow.screenTimeout), "the default page has no stage path")
        XCTAssertTrue(Smoke.waitForText(stage, "Closed"))

        // The related list's tab, then its first task.
        let tabs = Smoke.element(app, "record-tabs")
        XCTAssertTrue(tabs.waitForExistence(timeout: Flow.screenTimeout), "the default page has no tabs")
        let tasksTab = tabs.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'Tasks'")).firstMatch
        XCTAssertTrue(tasksTab.waitForExistence(timeout: Flow.screenTimeout), "no Tasks tab")
        Flow.tap(tasksTab)
        let task = Smoke.element(app, "row-task-001")
        XCTAssertTrue(task.waitForExistence(timeout: Flow.screenTimeout), "the related list never showed its tasks")
        Smoke.scrollTo(app, task)
        Flow.tap(task)

        // The task's assigned page: the stage path in the header, the Overview tab selected.
        let current = Smoke.stage(app, "view-node-task-stage", step: "todo")
        XCTAssertTrue(current.waitForExistence(timeout: Flow.screenTimeout), "the task's page never showed")
        XCTAssertTrue(Smoke.waitForText(current, "To do"))
        let overview = Smoke.element(app, "view-node-task-tabs-tab-overview")
        XCTAssertTrue(overview.waitForExistence(timeout: Flow.screenTimeout), "the task's page has no tabs")
        XCTAssertTrue(overview.isSelected, "the first tab is not selected")
        XCTAssertFalse(Smoke.element(app, "view-node-task-schedule").exists, "an unselected tab's panel is drawn")

        let schedule = Smoke.element(app, "view-node-task-tabs-tab-schedule")
        Flow.tap(schedule)
        let entry = Smoke.element(app, "view-node-task-schedule-entry-task-001")
        XCTAssertTrue(entry.waitForExistence(timeout: Flow.screenTimeout), "the Schedule tab never drew its timeline")
        XCTAssertTrue(Smoke.waitForText(entry, "Task 001"))
        XCTAssertTrue(schedule.isSelected, "the Schedule tab is not selected")
    }

    /// The tree: the hierarchy's root level, and one section expanded.
    @MainActor
    func testOpenATree() {
        let app = Smoke.start()
        Smoke.openMenuLink(app, "work")
        let section = Smoke.element(app, "tree-node-section/section-001")
        XCTAssertTrue(section.waitForExistence(timeout: Flow.screenTimeout), "the tree never showed")
        let toggle = Smoke.element(app, "tree-toggle-section/section-001")
        XCTAssertTrue(toggle.waitForExistence(timeout: Flow.screenTimeout))
        Flow.tap(toggle)
        XCTAssertTrue(Smoke.element(app, "tree-node-topic/topic-001-001").waitForExistence(timeout: Flow.screenTimeout), "the section never expanded")
    }
}
