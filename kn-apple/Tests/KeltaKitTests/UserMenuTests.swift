import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// kn-dev spec p9/13 R21, R23: the user menu's switcher over `GET /api/me/org-assignments`.
struct UserMenuTests {
    static func rows(_ count: Int) -> [OrgAssignmentChoice] {
        (1...count).map { OrgAssignmentChoice(id: "a-\($0)", node: "Node \($0)", nodeType: "Site", profile: "Member") }
    }

    /// The served document, as `FixtureWorkspace` serves it.
    static func served(_ rows: [OrgAssignmentChoice]) throws -> JSONValue {
        let workspace = FixtureWorkspace(slug: "acme", items: 1, sections: 1, topicsPerSection: 1)
        workspace.assignments = rows
        let url = try #require(URL(string: "https://kelta.test/acme/api/me/org-assignments?include=orgNode,profile"))
        let answer = try #require(workspace.answer(method: "GET", url: url, headers: [:], body: nil))
        return try JSONValue.parse(data: answer.body)
    }

    @Test("switch shows only with several assignments")
    func switchShowsOnlyWithSeveralAssignments() throws {
        let one = OrgAssignmentChoice.list(try Self.served(Self.rows(1)))
        #expect(one.count == 1)
        let alone = AssignmentMenu(all: one, active: "a-1", setting: nil)
        #expect(!alone.shown)
        #expect(alone.rows.isEmpty)
        #expect(!alone.hasMore)
        let none = AssignmentMenu(all: [], active: nil, setting: nil)
        #expect(!none.shown)
        let two = AssignmentMenu(all: OrgAssignmentChoice.list(try Self.served(Self.rows(2))), active: "a-1", setting: nil)
        #expect(two.shown)
        #expect(two.rows.map(\.id) == ["a-1", "a-2"])
        #expect(!two.hasMore)
        // A row whose node or profile is not served is left out, never guessed (R23).
        let partial: JSONValue = ["data": [
            ["type": "org-assignments", "id": "a-1", "relationships": ["orgNode": ["data": ["type": "org-nodes", "id": "n"]], "profile": ["data": ["type": "profiles", "id": "p"]]]],
        ], "included": [["type": "org-nodes", "id": "n", "attributes": ["name": "North"]]]]
        #expect(OrgAssignmentChoice.list(partial).isEmpty)
    }

    @Test("the menu is bounded and all places searches")
    func theMenuIsBoundedAndAllPlacesSearches() throws {
        var all = OrgAssignmentChoice.list(try Self.served(Self.rows(12)))
        #expect(all.map(\.id) == (1...12).map { "a-\($0)" })
        // The default bound, served order, the active one in place of the last.
        let menu = AssignmentMenu(all: all, active: "a-10", setting: nil)
        #expect(menu.limit == 7)
        #expect(menu.rows.map(\.id) == ["a-1", "a-2", "a-3", "a-4", "a-5", "a-6", "a-10"])
        #expect(menu.hasMore)
        // An active one already shown stays where it is.
        #expect(AssignmentMenu(all: all, active: "a-2", setting: nil).rows.map(\.id) == (1...7).map { "a-\($0)" })
        // `ui.org-switcher.menu-items`, bounded 1–20.
        #expect(AssignmentMenu(all: all, active: "a-1", setting: 3).rows.count == 3)
        #expect(AssignmentMenu(all: all, active: "a-1", setting: 0).limit == 1)
        #expect(AssignmentMenu(all: all, active: "a-1", setting: 50).limit == 20)
        #expect(!AssignmentMenu(all: all, active: "a-1", setting: 20).hasMore)
        // "All places…": every row, "node — type — profile", case- and accent-insensitive.
        all[4] = OrgAssignmentChoice(id: "a-5", node: "Zürich", nodeType: "Office", profile: "Admin")
        let full = AssignmentMenu(all: all, active: "a-1", setting: nil)
        #expect(full.all[4].label == "Zürich — Office — Admin")
        #expect(full.search("").count == 12)
        #expect(full.search("zurich").map(\.id) == ["a-5"])
        #expect(full.search("OFFICE ").map(\.id) == ["a-5"])
        #expect(full.search("node 1").map(\.id) == ["a-1", "a-10", "a-11", "a-12"])
        // Only a listed id that is not the active one is ever sent (R23).
        #expect(full.canSwitch(to: "a-5"))
        #expect(!full.canSwitch(to: "a-1"))
        #expect(!full.canSwitch(to: "not-listed"))
    }
}
