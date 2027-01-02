#if os(macOS)
// A saved report on the apple renderer (kn-dev spec p11/02 R34-R42), on the core's own render
// fixtures (`kn.pivot*`, `kn.report-page*`, `kn.tag-input*`): what is drawn, what a press sends, and
// which cell each key goes to. A sheet has no place in the snapshot, so its content is mounted alone.
import AppKit
import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

/// Presses the control with an identifier, as an assistive client does.
@MainActor
enum Pressing {
    /// False when there is no such control.
    static func press<V: View>(_ id: String, at index: Int = 0, in view: V, size: CGSize = CGSize(width: 1024, height: 2000)) -> Bool {
        // The first read wakes the accessibility tree.
        _ = AccessibilitySnapshot.of(Text(""), size: CGSize(width: 10, height: 10))
        let host = NSHostingView(rootView: view)
        host.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        window.orderFrontRegardless()
        host.layoutSubtreeIfNeeded()
        host.display()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        defer {
            window.orderOut(nil)
            window.contentView = nil
        }
        let found = (host.accessibilityChildren() ?? []).flatMap { all($0, id) }
        guard found.indices.contains(index) else { return false }
        let press = NSSelectorFromString("accessibilityPerformPress")
        guard found[index].responds(to: press) else { return false }
        _ = found[index].perform(press)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        return true
    }

    private static func all(_ any: Any, _ id: String) -> [NSObject] {
        guard let object = any as? NSObject else { return [] }
        func get(_ key: String) -> Any? { object.responds(to: Selector((key))) ? object.value(forKey: key) : nil }
        let below = ((get("accessibilityChildren") as? [Any]) ?? []).flatMap { all($0, id) }
        return (get("accessibilityIdentifier") as? String == id ? [object] : []) + below
    }
}

/// What the views sent, in order.
@MainActor
final class Sent {
    var events: [JSONValue] = []

    func send(_ node: String, _ name: String, _ payload: JSONValue?) {
        events.append(["node": .string(node), "name": .string(name), "payload": payload ?? .null])
    }

    func session(_ store: TreeStore, copyLink: (@MainActor () -> Void)? = nil) -> RenderSession {
        RenderSession(store: store, copy: RendererCopy(), copyLink: copyLink) { [self] in send($0, $1, $2) }
    }
}

@MainActor @Suite struct ReportViewTests {
    static func store(_ name: String, until stop: @escaping (TreeStore) -> Bool = { _ in false }) throws -> TreeStore {
        try #require(try RenderSnapshotTests.lastReadyStore("models/\(name).json", until: stop))
    }

    static func page(_ store: TreeStore) -> JSONValue { store.node("report-page")?.model ?? .null }

    static func labels(_ snapshot: AccessibilityNode, _ id: String) -> [String] {
        snapshot.flattened.filter { $0.identifier == id }.compactMap(\.label)
    }

    private func event(_ node: String, _ name: String, _ payload: JSONValue) -> JSONValue {
        .object(["node": .string(node), "name": .string(name), "payload": payload])
    }

    // MARK: The pivot (R37, R38)

    @Test func theGridNamesEveryFigureByItsRowAndColumn() throws {
        let store = try Self.store("kn.pivot")
        let model = try #require(store.node("cross")?.model)
        let table = PivotTable(model)
        let sent = Sent()
        let snapshot = AccessibilitySnapshot.of(PivotNode(node: try #require(store.node("cross")), session: sent.session(store)), size: CGSize(width: 1024, height: 900))
        #expect(snapshot.find("kn-pivot-grid") != nil, "\(snapshot)")
        let wanted = table.rows.flatMap { row in
            row.cells.enumerated().compactMap { at, cell in cell == nil ? nil : "\(row.label), \(table.columns[at])" }
        }
        #expect(!wanted.isEmpty)
        #expect(Self.labels(snapshot, "kn-pivot-cell") == wanted, "\(snapshot)")
        let first = try #require(snapshot.find("kn-pivot-cell"))
        #expect(first.value == PivotCell.said(table.rows[0].cells[0]))
        #expect(first.traits.contains(.button) == table.rows[0].drills(0))
    }

    @Test func aPressedFigureDrills() throws {
        let store = try Self.store("kn.pivot")
        let sent = Sent()
        let node = try #require(store.node("cross"))
        #expect(Pressing.press("kn-pivot-cell", in: PivotNode(node: node, session: sent.session(store))))
        #expect(sent.events == [event("cross", "drill", ["row": "r0", "column": 0])])
    }

    @Test func theHeadsCoverTheirColumns() {
        let table = PivotTable([
            "rowHeads": ["Region", "Owner", "Stage"],
            "head": [
                [["text": "2026", "span": 2, "depth": 1], ["text": "Total", "span": 1, "depth": 2]],
                [["text": "Q1", "span": 1, "depth": 1], ["text": "Q2", "span": 1, "depth": 1]],
            ],
            "columns": [["label": "2026, Q1"], ["label": "2026, Q2"], ["label": "Total"]],
            "rows": [
                ["key": "a", "kind": "group", "label": "North, Ann", "heads": ["North", "Ann", "New"], "cells": [["text": "1", "drill": true], nil, ["text": "1"]]],
                ["key": "b", "kind": "group", "label": "North, Bea", "heads": ["North", "Bea", "New"], "cells": [["text": "12,345,678"], nil, nil]],
                ["key": "c", "kind": "total", "label": "Total", "heads": ["Total", "", ""], "cells": [["text": "3"], nil, nil]],
            ],
        ])
        #expect(table.heads == [
            PivotTable.Head(text: "2026", column: 0, span: 2, level: 0, depth: 1),
            PivotTable.Head(text: "Total", column: 2, span: 1, level: 0, depth: 2),
            PivotTable.Head(text: "Q1", column: 0, span: 1, level: 1, depth: 1),
            PivotTable.Head(text: "Q2", column: 1, span: 1, level: 1, depth: 1),
        ])
        // A repeated outer key is dimmed; under another owner the stage is not a repeat.
        #expect(table.rows.map(\.repeats) == [[false, false, false], [true, false, false], [false, false, false]])
        #expect(table.characters == [10, 2, 5])
        #expect(table.drill(PivotPlace(row: 0, column: 0)) == ["row": "a", "column": 0])
        #expect(table.drill(PivotPlace(row: 0, column: 1)) == nil)
        #expect(table.drill(PivotPlace(row: 0, column: 2)) == nil)
    }

    @Test func theKeysMoveTheActiveCell() {
        let last = PivotPlace(row: 40, column: 5)
        let at = PivotPlace(row: 10, column: 2)
        func moved(_ key: KeyEquivalent, control: Bool = false, from: PivotPlace? = nil) -> PivotPlace? {
            (from ?? at).moved(key, control: control, last: last, page: 8)
        }
        #expect(moved(.upArrow) == PivotPlace(row: 9, column: 2))
        #expect(moved(.downArrow) == PivotPlace(row: 11, column: 2))
        #expect(moved(.leftArrow) == PivotPlace(row: 10, column: 1))
        #expect(moved(.rightArrow) == PivotPlace(row: 10, column: 3))
        #expect(moved(.home) == PivotPlace(row: 10, column: 0))
        #expect(moved(.end) == PivotPlace(row: 10, column: 5))
        #expect(moved(.home, control: true) == PivotPlace())
        #expect(moved(.end, control: true) == last)
        #expect(moved(.pageUp) == PivotPlace(row: 2, column: 2))
        #expect(moved(.pageDown) == PivotPlace(row: 18, column: 2))
        #expect(moved(.upArrow, from: PivotPlace()) == PivotPlace())
        #expect(moved(.pageDown, from: last) == last)
        #expect(moved(.tab) == nil)
    }

    @Test func theActiveCellIsScrolledClearOfWhatStays() {
        let rows: [JSONValue] = (0 ..< 300).map { ["key": .string("r\($0)"), "kind": "group", "label": "r", "heads": ["a", "b", "c"], "cells": [["text": "1"], ["text": "1"], ["text": "1"]]] }
        let table = PivotTable([
            "rowHeads": ["A", "B", "C"], "head": [[["text": "x", "span": 1, "depth": 1], ["text": "y", "span": 1, "depth": 1], ["text": "z", "span": 1, "depth": 1]]],
            "columns": [["label": "x"], ["label": "y"], ["label": "z"]], "rows": .array(rows),
        ])
        let sizes = PivotSizes(row: 36, head: 150, character: 8.5)
        let seen = CGRect(x: 200, y: 720, width: 500, height: 360)
        // In view already: nothing moves.
        #expect(sizes.offset(to: PivotPlace(row: 21, column: 1), table: table, visible: seen) == seen.origin)
        // Under the head row, and under the two held keys.
        #expect(sizes.offset(to: PivotPlace(row: 19, column: 0), table: table, visible: seen) == CGPoint(x: 150, y: 684))
        // Past the end.
        #expect(sizes.offset(to: PivotPlace(row: 40, column: 1), table: table, visible: seen).y == CGFloat(1152))
    }

    @Test func aLongPivotDrawsOnlyTheRowsInView() throws {
        let rows: [JSONValue] = (0 ..< 1000).map { ["key": .string("r\($0)"), "kind": "group", "label": .string("Row \($0)"), "heads": [.string("Row \($0)")], "cells": [["text": "1", "drill": true]]] }
        let table = PivotTable(["label": "Long", "rowHeads": ["Row"], "head": [[["text": "Count", "span": 1, "depth": 1]]], "columns": [["label": "Count"]], "rows": .array(rows)])
        let snapshot = AccessibilitySnapshot.of(PivotGrid(table: table) { _ in }, size: CGSize(width: 600, height: 700))
        let drawn = Self.labels(snapshot, "kn-pivot-cell")
        #expect(drawn.first == "Row 0, Count")
        #expect(!drawn.isEmpty && drawn.count < 200, "\(drawn.count) rows drawn")
    }

    @Test func aShadeIsAStepOfOneColour() throws {
        #expect(PivotShade(["hue": "size", "step": 5])?.token == .primary)
        #expect(PivotShade(["hue": "up", "step": 1])?.token == .success)
        #expect(PivotShade(["hue": "down", "step": 3])?.token == .danger)
        #expect(PivotShade(["hue": "size", "step": 1])!.strength < PivotShade(["hue": "size", "step": 5])!.strength)
        #expect(PivotShade(.null) == nil)
        // Shade never stands alone: every shaded cell of the fixture has its text.
        let store = try Self.store("kn.pivot.shading")
        let cells = PivotTable(store.node("cross")?.model ?? .null).rows.flatMap(\.cells).compactMap(\.self)
        let shaded = cells.filter { PivotShade($0["shade"]) != nil }
        #expect(!shaded.isEmpty)
        #expect(shaded.allSatisfy { $0["text"]?.string?.isEmpty == false })
    }

    @Test func aNarrowPivotOpensOneLevelAtATime() throws {
        let store = try Self.store("kn.report-page.compact")
        let node = try #require(store.node("cross"))
        #expect(node.model?["mode"]?.string == "outline")
        let sent = Sent()
        let view = PivotNode(node: node, session: sent.session(store))
        let snapshot = AccessibilitySnapshot.of(view)
        let rows = node.model?["outline"]?.array ?? []
        let expandable = rows.filter { $0["expandable"]?.bool == true }
        #expect(Self.labels(snapshot, "kn-pivot-toggle") == expandable.compactMap { $0["label"]?.string }, "\(snapshot)")
        #expect(snapshot.find("kn-pivot-toggle")?.value == "expanded")
        #expect(Pressing.press("kn-pivot-toggle", in: view, size: CGSize(width: 390, height: 844)))
        #expect(Pressing.press("kn-pivot-cell", in: view, size: CGSize(width: 390, height: 844)))
        let figures = rows.flatMap { row in (row["figures"]?.array ?? []).map { (row, $0) } }
        #expect(Self.labels(snapshot, "kn-pivot-cell").count == figures.count, "\(snapshot)")
        let (first, value) = try #require(figures.first { $0.1["drill"]?.bool == true })
        #expect(PivotOutline.named(first, value).contains(", "), "several values each say their name")
        #expect(sent.events == [
            event("cross", "toggle", ["row": expandable[0]["key"] ?? .null]),
            event("cross", "drill", ["row": first["key"] ?? .null, "column": value["column"] ?? 0]),
        ])
    }

    @Test func anEmptyAndAFailedPivotSaySo() throws {
        let store = TreeStore(session: "s1")
        func snapshot(_ model: JSONValue) throws -> AccessibilityNode {
            let node: JSONValue = ["id": "p", "kind": "component", "key": "kn.pivot", "status": "ready", "testId": "view-node-p", "props": [:], "model": model,
                                   "a11y": ["role": "none", "traits": []], "events": [], "slots": [:]]
            let root: JSONValue = ["id": "$root", "kind": "root", "status": "ready", "testId": "view", "model": nil, "slots": ["children": [node]]]
            try store.apply(["session": "s1", "generation": "1", "ops": [["op": "replace", "id": "$root", "node": root]]])
            return AccessibilitySnapshot.of(RootContent(session: Sent().session(store)))
        }
        #expect(try snapshot(["data": "ready", "label": "Sales", "empty": "No records match."]).find("kn-pivot-empty")?.label == "No records match.")
        let failed = try snapshot(["data": "error", "label": "Sales"])
        #expect(failed.flattened.contains { $0.label == RendererCopy().text("blocks.view.nodeError") }, "\(failed)")
        #expect(try snapshot(["data": "pending", "label": "Sales"]).find("kn-pivot-loading") != nil)
    }

    // MARK: A block's own words (R36)

    @Test func aStoppedBlockGivesWayToItsReasonAndItsWayOn() throws {
        let store = try Self.store("kn.report-page.messages") { $0.node("cross")?.report?["stopped"]?.object != nil }
        let node = try #require(store.node("cross"))
        let sent = Sent()
        let view = NodeView(id: "cross").environment(\.renderSession, sent.session(store))
        let snapshot = AccessibilitySnapshot.of(view)
        #expect(snapshot.find("\(node.testId)-stopped") != nil, "\(snapshot)")
        #expect(snapshot.find("kn-pivot-grid") == nil)
        #expect(snapshot.find("\(node.testId)-stopped-action")?.label == node.report?["stopped"]?["action"]?.string)
        #expect(Pressing.press("\(node.testId)-stopped-action", in: view))
        #expect(sent.events == [event("cross", "$background", nil)])
    }

    @Test func aBlocksLinesAreUnderIt() throws {
        let store = TreeStore(session: "s1")
        let child: JSONValue = ["id": "t", "kind": "component", "key": "kn.pivot", "status": "ready", "testId": "view-node-t", "props": [:],
                                "model": ["data": "ready", "label": "Sales", "empty": "None"], "report": ["lines": ["2 blocks left out.", "Partial."], "stopped": nil],
                                "a11y": ["role": "none", "traits": []], "events": [], "slots": [:]]
        let root: JSONValue = ["id": "$root", "kind": "root", "status": "ready", "testId": "view", "model": nil, "slots": ["children": [child]]]
        try store.apply(["session": "s1", "generation": "1", "ops": [["op": "replace", "id": "$root", "node": root]]])
        let snapshot = AccessibilitySnapshot.of(RootContent(session: Sent().session(store)))
        #expect(Self.labels(snapshot, "view-node-t-line") == ["2 blocks left out.", "Partial."])
        #expect(snapshot.find("kn-pivot-empty") != nil)
    }

    // MARK: The page (R34-R36, R38)

    @Test func thePageDrawsItsHeadItsInputsAndItsBlocks() throws {
        let store = try Self.store("kn.report-page")
        let model = Self.page(store)
        let sent = Sent()
        let view = RootContent(session: sent.session(store))
        let snapshot = AccessibilitySnapshot.of(view, size: CGSize(width: 1024, height: 2000))
        #expect(snapshot.find("kn-report-title")?.label == model["title"]?.string, "\(snapshot)")
        #expect(snapshot.find("kn-report-title")?.traits.contains(.header) == true)
        #expect(snapshot.find("kn-report-audience")?.label == model["audience"]?.string)
        #expect(snapshot.find("kn-report-built")?.label == model["built"]?.string)
        #expect(snapshot.find("kn-report-parameters") != nil)
        #expect(snapshot.find("kn-report-more") != nil, "\(snapshot)")
        for id in store.node("report-page")?.children() ?? [] {
            #expect(snapshot.find(store.node(id)?.testId ?? "") != nil, "\(id)")
        }
        #expect(Pressing.press("kn-report-action-share", in: view))
        #expect(Pressing.press("kn-report-clear", in: view))
        // The page's own events: the pointer resting over the test window can select a bar of its chart.
        #expect(sent.events.filter { $0["node"] == "report-page" } == [
            event("report-page", "action", ["key": "share"]),
            event("report-page", "clear", ["key": "stage"]),
        ])
    }

    @Test func aNarrowPageHasChipsThatOpenTheInputs() throws {
        let store = try Self.store("kn.report-page.compact")
        let items = Self.page(store)["parameters"]?["items"]?.array ?? []
        let sent = Sent()
        let view = RootContent(session: sent.session(store))
        let snapshot = AccessibilitySnapshot.of(view, size: CGSize(width: 390, height: 2000))
        #expect(Self.labels(snapshot, "kn-report-chip") == items.compactMap { $0["label"]?.string }, "\(snapshot)")
        #expect(snapshot.flattened.filter { $0.identifier == "kn-report-chip" }.map(\.value) == items.map { $0["text"]?.string })
        // The inputs themselves wait in the sheet.
        for item in items {
            #expect(snapshot.find(store.node(item["node"]?.string ?? "")?.testId ?? "-") == nil)
        }
        #expect(Pressing.press("kn-report-chip", in: view, size: CGSize(width: 390, height: 2000)))
        // The page's own events, as above: the pointer can select a bar of its chart.
        #expect(sent.events.filter { $0["node"] == "report-page" } == [event("report-page", "sheet", ["open": true])])
    }

    @Test func neighbouringStatsShareARow() {
        let stats: Set = ["a", "b", "d"]
        #expect(ReportBody.groups(["a", "b", "c", "d", "e"]) { stats.contains($0) } == [["a", "b"], ["c"], ["d"], ["e"]])
        #expect(ReportBody.groups([]) { _ in true }.isEmpty)
    }

    @Test func aNoticeOffersItsAction() throws {
        let store = try Self.store("kn.report-page.messages") { Self.page($0)["notices"]?.array?.contains { $0["action"]?.string != nil } == true }
        let notice = try #require(Self.page(store)["notices"]?.array?.first { $0["action"]?.string != nil })
        let sent = Sent()
        let view = ReportNotice(notice: notice) { sent.send("report-page", $0, $1) }
        #expect(AccessibilitySnapshot.of(view).find("kn-report-notice") != nil)
        #expect(Pressing.press("kn-report-notice-action", in: view))
        #expect(sent.events == [event("report-page", "notice", ["key": notice["key"] ?? .null])])
    }

    // MARK: The sheets (R39, R40)

    @Test func aQuestionAsksAndAnswers() throws {
        let store = try Self.store("kn.report-page") { Self.page($0)["dialog"]?["input"]?.object != nil }
        let dialog = try #require(Self.page(store)["dialog"])
        let sent = Sent()
        let view = ReportQuestion(dialog: dialog) { sent.send("report-page", $0, $1) }
        let snapshot = AccessibilitySnapshot.of(view)
        #expect(snapshot.find("kn-report-dialog-input")?.value == dialog["input"]?["value"]?.string, "\(snapshot)")
        #expect(Pressing.press("kn-report-dialog-submit", in: view))
        #expect(Pressing.press("kn-report-dialog-cancel", in: view))
        #expect(sent.events.map { $0["name"]?.string } == ["submit", "close"])
        // The one before publishing warns, and cannot be answered while the server checks it.
        let publish = try #require(Self.page(try Self.store("kn.report-page"))["dialog"])
        let last = AccessibilitySnapshot.of(ReportQuestion(dialog: publish) { _, _ in })
        #expect(Self.labels(last, "kn-report-warning").count == publish["warnings"]?.array?.count, "\(last)")
        #expect(publish["warnings"]?.array?.isEmpty == false)
        var waiting = publish.object ?? [:]
        waiting["status"] = "loading"
        #expect(AccessibilitySnapshot.of(ReportQuestion(dialog: .object(waiting)) { _, _ in }).find("kn-report-dialog-submit")?.traits.contains(.notEnabled) == true)
        waiting["status"] = "error"
        #expect(AccessibilitySnapshot.of(ReportQuestion(dialog: .object(waiting)) { _, _ in }).find("kn-report-dialog-submit") == nil)
    }

    private func share(_ sent: Sent, copyLink: (() -> Void)? = nil, until stop: @escaping (JSONValue) -> Bool) throws -> (JSONValue, ReportShare) {
        let store = try Self.store("kn.report-page.share") { stop(Self.page($0)["share"] ?? .null) }
        let share = try #require(Self.page(store)["share"])
        #expect(stop(share))
        return (share, ReportShare(share: share, copy: RendererCopy(), copyLink: copyLink) { sent.send("report-page", $0, $1) })
    }

    @Test func aReportIsSharedWithAPersonFound() throws {
        let sent = Sent()
        let (found, view) = try share(sent) { $0["search"]?["results"]?.array?.isEmpty == false }
        let snapshot = AccessibilitySnapshot.of(view, size: CGSize(width: 600, height: 1400))
        let results = found["search"]?["results"]?.array ?? []
        #expect(snapshot.flattened.filter { $0.identifier == "kn-report-share-result" }.count == results.count, "\(snapshot)")
        #expect(snapshot.find("kn-report-share-mode-people")?.traits.contains(.selected) == true)
        #expect(Pressing.press("kn-report-share-result", in: view))
        #expect(Pressing.press("kn-report-share-remove", in: view))
        #expect(Pressing.press("kn-report-share-mode-everyone", in: view))
        // The chosen mode again sends nothing.
        #expect(Pressing.press("kn-report-share-mode-people", in: view))
        #expect(sent.events == [
            event("report-page", "add", ["id": results[0]["id"] ?? .null]),
            event("report-page", "remove", ["id": found["people"]?.array?[0]["id"] ?? .null]),
            event("report-page", "mode", ["key": "everyone"]),
        ])
    }

    @Test func aChangeThatRemovesPeopleAsksFirst() throws {
        let sent = Sent()
        let (_, waiting) = try share(sent) { $0["confirm"]?["status"]?.string == "loading" }
        #expect(AccessibilitySnapshot.of(waiting, size: CGSize(width: 600, height: 1400)).find("kn-report-share-confirm-submit")?.traits.contains(.notEnabled) == true)
        let (_, ready) = try share(sent) { $0["confirm"]?["status"]?.string == "ready" }
        // No other choice until this one is answered.
        #expect(AccessibilitySnapshot.of(ready, size: CGSize(width: 600, height: 1400)).find("kn-report-share-mode-private")?.traits.contains(.notEnabled) == true)
        #expect(Pressing.press("kn-report-share-confirm-submit", in: ready))
        #expect(Pressing.press("kn-report-share-confirm-cancel", in: ready))
        #expect(sent.events.map { $0["name"]?.string } == ["submit", "cancel"])
    }

    @Test func copyLinkIsTheAppsOwn() throws {
        let sent = Sent()
        var copied = 0
        let (_, view) = try share(sent, copyLink: { copied += 1 }) { $0["status"]?.string == "ready" }
        #expect(Pressing.press("kn-report-share-copy", in: view))
        #expect(copied == 1)
        #expect(sent.events.isEmpty)
        let (_, none) = try share(sent) { $0["status"]?.string == "ready" }
        #expect(AccessibilitySnapshot.of(none, size: CGSize(width: 600, height: 1400)).find("kn-report-share-copy") == nil)
    }

    @Test func aFiguresRecordsAreListedWithTheirLinks() throws {
        let store = try Self.store("kn.pivot") { Self.page($0)["drill"]?["records"]?.object != nil }
        let drill = try #require(Self.page(store)["drill"])
        var followed: [JSONValue] = []
        let view = ReportDrill(drill: drill, copy: RendererCopy()) { followed.append($0) }
        let snapshot = AccessibilitySnapshot.of(view, size: CGSize(width: 800, height: 900))
        #expect(snapshot.find("kn-report-drill-figure")?.label == drill["figure"]?["text"]?.string, "\(snapshot)")
        let rows = drill["records"]?["rows"]?.array ?? []
        let linked = rows.filter { $0["link"]?.object != nil }
        #expect(!linked.isEmpty)
        #expect(Self.labels(snapshot, "kn-report-drill-row") == linked.compactMap { $0["cells"]?.array?.first?.string })
        #expect(Pressing.press("kn-report-drill-row", in: view))
        #expect(followed == [linked[0]["link"] ?? .null])
    }

    // MARK: Several values (R35)

    @Test func severalValuesAreChipsWithAChecklist() throws {
        let store = try Self.store("kn.tag-input") { ($0.node("labels")?.model?["chips"]?.array?.count ?? 0) > 1 }
        let node = try #require(store.node("labels"))
        let chips = node.model?["chips"]?.array ?? []
        let sent = Sent()
        let session = sent.session(store)
        let view = TagInputNode(node: node, session: session)
        let snapshot = AccessibilitySnapshot.of(view)
        #expect(snapshot.flattened.filter { $0.identifier == "kn-tag-input-chip" }.count == chips.count, "\(snapshot)")
        #expect(Self.labels(snapshot, "kn-tag-input-remove") == chips.compactMap { $0["removeLabel"]?.string })
        #expect(snapshot.find("\(node.testId)-field-control") != nil)
        #expect(Pressing.press("kn-tag-input-remove", in: view))
        let list = TagChecklist(model: node.model ?? .null, copy: session.copy) { session.dispatch(node.id, $0, [$1: $2]) }
        let options = node.model?["options"]?.array ?? []
        #expect(!options.isEmpty)
        #expect(AccessibilitySnapshot.of(list, size: CGSize(width: 390, height: 1200)).flattened.filter { $0.identifier == "kn-tag-input-option" }.count == options.count)
        #expect(Pressing.press("kn-tag-input-option", in: list, size: CGSize(width: 390, height: 1200)))
        #expect(sent.events == [
            event("labels", "remove", ["value": chips[0]["value"] ?? .null]),
            event("labels", "toggle", ["value": options[0]["value"] ?? .null]),
        ])
    }

    // MARK: An empty list's hint (R33)

    @Test func anEmptyListSaysWhatToDo() {
        #expect(AccessibilitySnapshot.of(EmptyHint(model: ["emptyHint": "Ask an assistant for one."])).find("list-empty-hint")?.label == "Ask an assistant for one.")
        #expect(AccessibilitySnapshot.of(EmptyHint(model: [:])).find("list-empty-hint") == nil)
    }

    /// A chart's point can stand for a whole row (kn-dev spec p11/04 R22): records and no one figure.
    @Test func aWholeRowsRecordsHaveNoFigure() {
        let drill: JSONValue = [
            "title": "North", "status": "ready", "error": nil, "figure": nil, "moved": nil, "previous": nil, "change": nil, "more": nil, "list": nil,
            "records": ["columns": [["label": "Name", "numeric": false]], "rows": [["key": "1", "cells": ["Acme"], "link": nil]], "empty": nil],
            "closeLabel": "Close", "changed": nil,
        ]
        let snapshot = AccessibilitySnapshot.of(ReportDrill(drill: drill, copy: RendererCopy()) { _ in }, size: CGSize(width: 600, height: 400))
        #expect(snapshot.find("kn-report-drill-figure") == nil, "\(snapshot)")
        #expect(snapshot.flattened.contains { $0.label == "Acme" }, "\(snapshot)")
    }

    // Reports in other places (kn-dev spec p11/07 R1, R3, R6-R8, R23).

    private static let target: JSONValue = ["reportPage": ["embed": ["id": "r1", "parameters": [:]]]]

    @Test func aReportOnAPageHasItsHeadingAndTheWayToIt() throws {
        let nest = Nest(Nest.report("Not the heading")), sent = Sent()
        var followed: [JSONValue] = []
        let node = try Nest.node("kn.report", ["status": "ready", "title": "Sales this month", "target": Self.target, "errorText": nil, "retryLabel": nil])
        let view = ReportNode(node: node, session: nest.session(sent))
        let snapshot = AccessibilitySnapshot.of(view)
        #expect(nest.opened == [Self.target])
        #expect(snapshot.flattened.contains { $0.label == "Sales this month" && $0.traits.contains(.header) }, "\(snapshot)")
        #expect(snapshot.find("kn-report-title") == nil && snapshot.find("kn-report-more") == nil)
        #expect(snapshot.flattened.contains { $0.label == "2 rows are hidden" })
        #expect(snapshot.find("kn-report-open")?.label == "Open report: Sales")
        let report = try #require(nest.open(Self.target)?.session.store.node("report-page"))
        let foot = ReportFoot(embed: report.model?["embed"] ?? .null, session: nest.session(sent) { followed.append($0) })
        #expect(Pressing.press("kn-report-open", in: foot))
        #expect(followed == [["route": "core.app.report", "params": ["id": "r1"]]])
        #expect(sent.events.isEmpty)
    }

    @Test func aReportTheReaderCannotOpenLeavesNothing() throws {
        let node = try Nest.node("kn.report", ["status": "ready", "title": "Sales", "target": Self.target, "errorText": nil, "retryLabel": nil])
        let snapshot = AccessibilitySnapshot.of(ReportNode(node: node, session: Nest(Nest.gone).session(Sent())))
        #expect(!snapshot.flattened.contains { $0.label == "Sales" }, "\(snapshot)")
        let hidden = try Nest.node("kn.report", ["status": "hidden"])
        #expect(AccessibilitySnapshot.of(ReportNode(node: hidden, session: Nest(Nest.gone).session(Sent()))).find("kn-report-embedded") == nil)
    }

    @Test func aReportThatDidNotOpenIsTriedAgain() throws {
        let nest = Nest(Nest.failed)
        let node = try Nest.node("kn.report", ["status": "ready", "title": "Sales", "target": Self.target, "errorText": nil, "retryLabel": nil])
        let view = ReportNode(node: node, session: nest.session(Sent()))
        #expect(AccessibilitySnapshot.of(view).find("kn-report-embedded-error") != nil)
        let sent = Sent()
        let failed = try Nest.node("kn.report", ["status": "error", "title": "", "target": nil, "errorText": "Could not load", "retryLabel": "Try again"])
        #expect(Pressing.press("kn-report-place-retry", in: ReportNode(node: failed, session: nest.session(sent))))
        #expect(sent.events == [["node": "place", "name": "$retry", "payload": nil]])
    }

    @Test func aRecordsReportsOpenOnceWithTheOthersAndTheQuestion() throws {
        let nest = Nest(Nest.report("Sales")), sent = Sent()
        var followed: [JSONValue] = []
        let link: JSONValue = ["route": "core.app.report", "params": ["id": "r2"], "query": ["p.account": "a1"]]
        let node = try Nest.node("kn.record-reports", [
            "status": "ready", "title": "Sales", "target": Self.target, "moreTitle": "More reports",
            "more": [["key": "r2", "label": "Open orders", "owner": "Ada", "link": link]],
            "ask": ["label": "Ask for a report", "value": "", "status": "waiting", "submit": "Ask", "maxLength": 2000, "note": [], "error": nil],
        ])
        let view = RecordReportsNode(node: node, session: nest.session(sent) { followed.append($0) })
        let snapshot = AccessibilitySnapshot.of(view)
        #expect(nest.opened == [Self.target])
        #expect(sent.events == [["node": "place", "name": "open", "payload": nil]])
        #expect(snapshot.find("kn-record-report") != nil, "\(snapshot)")
        #expect(snapshot.find("kn-report-ask-input")?.label == "Ask for a report")
        #expect(Pressing.press("kn-record-reports-more", in: view))
        #expect(followed == [link])
    }
}
#endif
