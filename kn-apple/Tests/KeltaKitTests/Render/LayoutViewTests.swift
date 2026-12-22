import Foundation
@testable import KeltaKit
import SwiftUI
import Testing

/// Kn-dev spec p2/44 on the apple renderer: `kn.tabs`, `kn.accordion`, `kn.card`, `kn.stage-path`
/// and `kn.timeline` draw the core's models (R8): the readers hold the models' members as the core
/// wrote them, and on macOS each view is read back as an accessibility snapshot.
@MainActor struct LayoutViewTests {
    static func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    /// A component node as the core sends it.
    static func node(_ id: String, _ key: String, props: JSONValue = [:], model: JSONValue? = nil,
                     slots: [String: [JSONValue]] = [:]) -> JSONValue {
        [
            "id": .string(id), "kind": "component", "key": .string(key), "status": "ready", "testId": .string("view-node-\(id)"),
            "props": props, "model": model ?? .null, "a11y": ["role": "none", "traits": []], "events": [],
            "slots": .object(slots.mapValues { .array($0) }),
        ]
    }

    static func store(_ children: [JSONValue]) throws -> TreeStore {
        let store = TreeStore(session: "s1")
        let root: JSONValue = ["id": "$root", "kind": "root", "status": "ready", "testId": "view", "model": nil,
                               "slots": ["children": .array(children)]]
        try store.apply(["session": "s1", "generation": "1", "ops": [["op": "replace", "id": "$root", "node": root]]])
        return store
    }

    // MARK: kn.tabs

    static let tabsModel = #"""
    {"tabs":[{"key":"overview","label":"Overview","badge":null,"icon":null,"node":"t1","selected":true},
             {"key":"schedule","label":"Schedule","badge":"3","icon":"calendar","node":"t2","selected":false}],
     "selected":"overview","selectLabel":"Section"}
    """#

    @Test func theTabsModelIsReadAsTheCoreWroteIt() throws {
        let model = TabsModel(try Self.json(Self.tabsModel))
        #expect(model.tabs.map(\.key) == ["overview", "schedule"])
        #expect(model.selected == "overview")
        #expect(model.tabs[1].badge == "3")
        #expect(TabsModel.accessibilityLabel(model.tabs[1]) == "Schedule, 3")
        #expect(model.selectLabel == "Section")
    }

    @Test func pastFiveTabsACompactBarIsAMenu() throws {
        let six = (1 ... 6).map { #"{"key":"k\#($0)","label":"T\#($0)","node":"n\#($0)","selected":false}"# }.joined(separator: ",")
        let model = TabsModel(try Self.json(#"{"tabs":[\#(six)],"selected":null,"selectLabel":"Section"}"#))
        #expect(model.asMenu(.compact))
        #expect(!model.asMenu(.medium))
        #expect(!TabsModel(try Self.json(Self.tabsModel)).asMenu(.compact))
    }

    @Test func onlyTheSelectedPanelIsDrawn() throws {
        let store = try Self.store([Self.node("tabs", "kn.tabs", model: try Self.json(Self.tabsModel), slots: ["tabs": [
            Self.node("t1", "kn.tab", props: ["key": "overview"], model: ["selected": true]),
            Self.node("t2", "kn.tab", props: ["key": "schedule"], model: ["selected": false]),
        ]])])
        let tabs = try #require(store.node("tabs"))
        #expect(TabsModel.shownPanels(tabs) == ["t1"])
        #expect(ComponentViews.shown(tabs) == ["t1"])
        // Without a model (the builder's canvas, R8) every panel shows.
        let bare = try Self.store([Self.node("tabs", "kn.tabs", slots: ["tabs": [Self.node("t1", "kn.tab"), Self.node("t2", "kn.tab")]])])
        #expect(TabsModel.shownPanels(try #require(bare.node("tabs"))) == ["t1", "t2"])
    }

    // MARK: kn.stage-path

    static let stageModel = #"""
    {"status":"ready","steps":[{"key":"todo","label":"To do","status":"complete"},{"key":"doing","label":"Doing","status":"current"},
     {"key":"done","label":"Done","status":"upcoming"},{"key":"lost","label":"Lost","status":"terminal"}],
     "currentIndex":1,"editable":true,"busy":false,"selected":"done","moveLabel":"Move to Done","label":"Stage",
     "stepOf":"Doing · Step 2 of 3","statusTexts":{"complete":"completed","current":"current","upcoming":"not started","terminal":"closed"},
     "guidance":null,"errors":null,"announcement":null}
    """#

    @Test func theStagePathModelIsReadAsTheCoreWroteIt() throws {
        let model = try #require(StagePathModel(try Self.json(Self.stageModel)))
        #expect(model.steps.map(\.status) == [.complete, .current, .upcoming, .terminal])
        #expect(model.selected == "done")
        #expect(model.moveLabel == "Move to Done")
        #expect(model.accessibilityLabel(model.steps[1]) == "Doing, current")
        #expect(model.startsTerminalGroup(3))
        #expect(!model.startsTerminalGroup(2))
        #expect(model.errors.isEmpty)
        #expect(StagePathModel(try Self.json(#"{"status":"loading"}"#)) == nil)
    }

    // MARK: kn.timeline

    static let timelineModel = #"""
    {"mode":"source","data":"ready","label":"Timeline","empty":false,"emptyText":"No activity yet.","moreLabel":"Show more",
     "selectable":true,"selected":"b","more":{"remaining":2,"invalid":0},
     "groups":[{"day":"2026-11-21","label":"Yesterday","entries":[
       {"key":"a","time":"2026-11-21T09:00:00Z","allDay":false,"title":"Planned","detail":"todo","actor":"Ada","icon":null,
        "tone":"info","timeText":"09:00","relative":"1 day ago","toneLabel":"Info"},
       {"key":"b","time":"2026-11-21T10:00:00Z","allDay":false,"title":"Started","detail":null,"actor":null,"icon":"play",
        "tone":"neutral","timeText":"10:00","relative":null,"toneLabel":"Neutral"}]}]}
    """#

    @Test func theTimelineModelIsReadAsTheCoreWroteIt() throws {
        let model = TimelineModel(try Self.json(Self.timelineModel))
        #expect(model.shape == .ready)
        #expect(model.days.map(\.label) == ["Yesterday"])
        #expect(model.days[0].entries.map(\.key) == ["a", "b"])
        #expect(model.days[0].entries[0].tone == .info)
        #expect(model.days[0].entries[0].accessibilityLabel == "Planned, todo, Ada, 1 day ago, Info")
        #expect(model.days[0].entries[1].accessibilityLabel == "Started, 10:00, Neutral")
        #expect(model.remaining == 2)
        #expect(model.selectable && model.selected == "b")
        #expect(TimelineModel(try Self.json(#"{"mode":"activity","label":"Timeline"}"#)).shape == .activity)
        #expect(TimelineModel(try Self.json(#"{"mode":"source","data":"pending"}"#)).shape == .pending)
        #expect(TimelineModel(try Self.json(#"{"mode":"source","data":"error"}"#)).shape == .error)
    }

    // MARK: The views, read back

    #if os(macOS)
    @Test func theViewsDrawTheirModelsAndSendTheirEvents() throws {
        let store = try Self.store([
            Self.node("tabs", "kn.tabs", props: ["label": "Task"], model: try Self.json(Self.tabsModel), slots: ["tabs": [
                Self.node("t1", "kn.tab", props: ["key": "overview"], model: ["selected": true], slots: ["children": [
                    ["id": "t1-text", "kind": "text", "status": "ready", "testId": "view-node-t1-text", "text": "Overview panel"],
                ]]),
                Self.node("t2", "kn.tab", props: ["key": "schedule"], model: ["selected": false]),
            ]]),
            Self.node("stage", "kn.stage-path", props: ["field": "status"], model: try Self.json(Self.stageModel)),
            Self.node("timeline", "kn.timeline", model: try Self.json(Self.timelineModel)),
            Self.node("acc", "kn.accordion", props: ["label": "More"], model: ["open": ["a1"], "regions": true], slots: ["items": [
                Self.node("a1", "kn.accordion-item", props: ["key": "about", "title": "About"],
                          model: ["open": true, "headingLevel": 3, "region": true], slots: ["children": [
                              Self.node("card", "kn.card", props: ["title": "About tasks"], model: ["headingLevel": 3, "link": nil]),
                          ]]),
            ]]),
        ])
        var sent: [String] = []
        let session = RenderSession(store: store) { node, name, payload in
            sent.append([node, name, payload?["key"]?.string].compactMap { $0 }.joined(separator: " "))
        }
        // Wide: the tab bar and the stage path's steps in a row.
        let snapshot = AccessibilitySnapshot.of(RootContent(session: session), size: CGSize(width: 1024, height: 3000))
        let overview = try #require(snapshot.find("view-node-tabs-tab-overview"), "\(snapshot)")
        #expect(overview.traits.contains(.selected))
        #expect(snapshot.find("view-node-tabs-tab-schedule")?.label == "Schedule, 3")
        #expect(snapshot.find("view-node-t1-text")?.label == "Overview panel")
        #expect(snapshot.find("view-node-t2") == nil)
        #expect(snapshot.find("view-node-stage-step-doing")?.label == "Doing, current")
        #expect(snapshot.find("view-node-stage-step-done")?.traits.contains(.selected) == true)
        #expect(snapshot.find("view-node-stage-move")?.label == "Move to Done")
        #expect(snapshot.find("view-node-timeline-entry-a")?.label == "Planned, todo, Ada, 1 day ago, Info")
        #expect(snapshot.find("view-node-timeline-more")?.label == "Show more")
        #expect(snapshot.find("view-node-card-title")?.label == "About tasks")
        #expect(snapshot.find("view-node-card-title")?.traits.contains(.header) == true)
        #expect(snapshot.find("view-node-a1-trigger") != nil)

        // What each sends is the core's event, nothing decided here.
        session.dispatch("tabs", "select", ["key": "schedule"])
        #expect(sent == ["tabs select schedule"])
    }

    static let activityModel = #"""
    {"mode":"activity","label":"Timeline","data":"ready","empty":false,"emptyText":"No activity yet.","listFailed":null,
     "failures":[],"more":true,"moreLabel":"Show more","entries":[
       {"key":"record-entries:t1","source":"record-entries","kind":"task","time":"2026-11-21T09:00:00Z","timeText":"09:00",
        "actor":"Ada","title":"Call back","detail":null,"version":null,"download":null,
        "note":{"id":"t1","body":null,"editedText":null,"busy":false,"confirm":null,"editing":null,
          "task":{"done":false,"dueDate":"2026-11-20","dueText":"Overdue: Nov 20","overdue":true,"assignee":"Ada"},
          "actions":{"edit":"Edit","remove":null,"toggleDone":"Mark done"}}}]}
    """#

    @Test func theActivityTimelineDrawsTheCoresEntries() throws {
        let store = try Self.store([Self.node("activity", "kn.timeline", props: ["activity": true],
                                              model: try Self.json(Self.activityModel))])
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }))
        #expect(snapshot.find("activity-toggle-done-record-entries:t1")?.label == "Mark done", "\(snapshot)")
        #expect(snapshot.find("activity-edit-record-entries:t1") != nil)
        #expect(snapshot.find("activity-remove-record-entries:t1") == nil)
        #expect(snapshot.find("view-node-activity-more")?.label == "Show more")
    }

    @Test func theComposerDrawsOneLineUntilOpened() throws {
        let model = #"""
        {"shown":true,"label":"Add to this record","expanded":false,"placeholder":"Add a note","type":"note",
         "types":[{"value":"note","label":"Note"}],"fields":[],"busy":false,"canSubmit":false,"submitLabel":"Add",
         "cancelLabel":"Cancel","failure":null,"attach":{"label":"Attach a file","busy":false,"failure":null,"done":null}}
        """#
        let store = try Self.store([Self.node("composer", "kn.record-composer", model: try Self.json(model))])
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }))
        #expect(snapshot.find("composer-placeholder")?.label == "Add a note", "\(snapshot)")
        #expect(snapshot.find("composer-attach")?.label == "Attach a file")
        #expect(snapshot.find("composer-submit") == nil)
    }
    // Kn-dev spec p8/27: Home's sections.
    @Test func theInboxDrawsUnreadRowsAndNothingWhenHidden() throws {
        let model = #"""
        {"status":"ready","title":"Notifications","items":[
          {"key":"n1","title":"Task assigned","body":null,"unread":true,"unreadLabel":"Unread",
           "createdAt":"2027-01-15T08:00:00Z","createdText":"2 min ago","opens":true}],
         "viewAll":{"label":"View all","link":{"route":"core.app.records","params":{"collection":"notifications"}}},
         "more":null,"markAll":{"label":"Mark all read","busy":false,"failed":false}}
        """#
        let store = try Self.store([Self.node("inbox", "kn.inbox", model: try Self.json(model))])
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }))
        #expect(snapshot.find("inbox-open")?.label?.hasPrefix("Unread") == true, "\(snapshot)")
        #expect(snapshot.find("inbox-mark-all")?.label == "Mark all read")
        #expect(snapshot.find("inbox-view-all")?.label == "View all")

        let hidden = try Self.store([Self.node("inbox", "kn.inbox", model: try Self.json(#"{"status":"hidden","title":"Notifications"}"#))])
        let quiet = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: hidden) { _, _, _ in }))
        #expect(quiet.find("inbox-block") == nil, "\(quiet)")
    }

    @Test func recentItemsDrawOneLinkPerItemAndHideOnAForbiddenRead() throws {
        let model = #"""
        {"status":"ready","title":"Recently opened","items":[
          {"key":"a","label":"Order 1001","icon":"file","link":{"route":"core.app.record","params":{"id":"1"}}}]}
        """#
        let store = try Self.store([Self.node("recent", "kn.recent-items", model: try Self.json(model))])
        let snapshot = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: store) { _, _, _ in }))
        #expect(snapshot.find("recent-items-block-link")?.label == "Order 1001", "\(snapshot)")

        let hidden = try Self.store([Self.node("favorites", "kn.favorites", model: try Self.json(#"{"status":"hidden","title":"Favorites"}"#))])
        let quiet = AccessibilitySnapshot.of(RootContent(session: RenderSession(store: hidden) { _, _, _ in }))
        #expect(quiet.find("favorites-block") == nil, "\(quiet)")
    }

    // Kn-dev spec p8/28: the record drawer.
    @Test func aDrawerNodeKeepsItsPresentationAndSizeAndHasAView() throws {
        let drawer: JSONValue = [
            "id": "drawer", "kind": "component", "key": "kn.drawer", "status": "ready", "testId": "view-node-drawer",
            "props": ["title": "Edit", "size": "lg"], "model": nil, "a11y": ["role": "none", "traits": []], "events": [],
            "dialog": ["title": "Edit", "presentation": "drawer", "size": "lg"], "slots": ["children": []],
        ]
        let store = try Self.store([drawer])
        let record = try #require(store.node("drawer"))
        #expect(record.dialog?["presentation"]?.string == "drawer")
        #expect(record.dialog?["size"]?.string == "lg")
        #expect(ComponentViews.table["kn.drawer"] != nil)
        // A dialog from a core that predates the member has none: the plain sheet is drawn.
        let plain = try Self.store([Self.node("d", "kn.stack")])
        #expect(plain.node("d")?.dialog?["presentation"]?.string == nil)
    }

    @Test func aFormsCancelThatClosesIsReadFromTheModel() throws {
        let model = try Self.json(#"{"cancel":{"label":"Discard","close":true,"link":null}}"#)
        #expect(model["cancel"]?["close"]?.bool == true)
        #expect(model["cancel"]?["link"]?.object == nil)
    }
    #endif
}
