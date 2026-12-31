#if os(macOS)
// Asking for a report, its draft, the summary and what changed on the apple renderer (kn-dev spec
// p11/03 R36, R40, R41, R43), on the core's own render fixtures.
import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

@MainActor @Suite struct ReportAskViewTests {
    private typealias Reports = ReportViewTests

    private func event(_ name: String, _ payload: JSONValue = .null) -> JSONValue {
        ["node": "report-page", "name": .string(name), "payload": payload]
    }

    private func page(_ name: String, _ sent: Sent, until stop: @escaping (JSONValue) -> Bool = { _ in false }) throws -> (JSONValue, some View) {
        let store = try Reports.store("kn.report-page.\(name)") { stop(Reports.page($0)) }
        return (Reports.page(store), RootContent(session: sent.session(store)))
    }

    /// The page's own: the pointer resting over the test window can select a bar of its chart.
    private func asked(_ sent: Sent) -> [JSONValue] { sent.events.filter { $0["node"] == "report-page" } }

    private let wide = CGSize(width: 1100, height: 2600)

    @Test func theLibrarysQuestionIsAskedOrSaysWhatIsMissing() throws {
        let store = try Reports.store("kn.report-ask")
        let node = try #require(store.node("ask"))
        let sent = Sent()
        let view = ReportAskNode(node: node, session: sent.session(store))
        let snapshot = AccessibilitySnapshot.of(view)
        #expect(snapshot.find("kn-report-ask-input")?.label == node.model?["ask"]?["label"]?.string, "\(snapshot)")
        #expect(Pressing.press("kn-report-ask-submit", in: view))
        #expect(sent.events == [["node": "ask", "name": "ask", "payload": nil]])
    }

    @Test func aDraftSaysWhatItDoesAndStops() throws {
        let sent = Sent()
        let (model, view) = try page("draft", sent) { $0["draft"]?["progress"]?.string != nil }
        let snapshot = AccessibilitySnapshot.of(view, size: wide)
        #expect(snapshot.find("kn-report-draft-progress")?.label == model["draft"]?["progress"]?.string, "\(snapshot)")
        #expect(snapshot.find("kn-report-draft-empty") != nil)
        #expect(snapshot.find("kn-report-audience")?.label == model["audience"]?.string)
        #expect(Pressing.press("kn-report-draft-stop", in: view, size: wide))
        #expect(asked(sent) == [event("stop")])
    }

    @Test func aDraftIsReadChangedAndSaved() throws {
        let sent = Sent()
        let (model, view) = try page("draft", sent) { $0["draft"]?["suggestions"]?.object != nil && $0["draft"]?["empty"]?.string == nil }
        let snapshot = AccessibilitySnapshot.of(view, size: wide)
        let rows = (model["draft"]?["reading"]?["datasets"]?.array ?? []).flatMap { $0["rows"]?.array ?? [] }
        #expect(!rows.isEmpty)
        #expect(snapshot.flattened.filter { $0.identifier == "kn-report-change" }.count == rows.count, "\(snapshot)")
        #expect(Pressing.press("kn-report-change", in: view, size: wide))
        #expect(Pressing.press("kn-report-suggestion", in: view, size: wide))
        #expect(Pressing.press("kn-report-action-save", in: view, size: wide))
        #expect(asked(sent) == [
            event("change", ["dataset": 0, "row": 0]), event("suggest", ["index": 0]), event("action", ["key": "save"]),
        ])
    }

    @Test func whatIsAskedBackHasItsAnswers() throws {
        let sent = Sent()
        let (model, view) = try page("draft-questions", sent)
        let snapshot = AccessibilitySnapshot.of(view, size: wide)
        let answers = (model["draft"]?["questions"]?.array ?? []).flatMap { $0["answers"]?.array ?? [] }
        let drawn = snapshot.flattened.filter { $0.identifier == "kn-report-answer" }
        #expect(drawn.map(\.label) == answers.map { $0["text"]?.string }, "\(snapshot)")
        #expect(drawn.map { $0.traits.contains(.selected) } == answers.map { $0["chosen"]?.bool == true })
        #expect(Pressing.press("kn-report-answer", in: view, size: wide))
        #expect(asked(sent) == [event("answer", ["question": 0, "answer": 0])])
    }

    @Test func aSummaryAlwaysHasItsLabel() throws {
        let sent = Sent()
        let (model, view) = try page("summary", sent) { $0["summary"]?["text"]?.string != nil }
        let snapshot = AccessibilitySnapshot.of(view, size: wide)
        #expect(snapshot.find("kn-report-summary-text")?.label == model["summary"]?["text"]?.string, "\(snapshot)")
        let label = try #require(snapshot.find("kn-report-summary-label")?.label)
        #expect(label.hasPrefix(model["summary"]?["label"]?.string ?? "-"))
        #expect(label.hasSuffix(model["summary"]?["partial"]?.string ?? "-"))
        #expect(asked(sent).isEmpty)
    }

    @Test func aChangedParametersFiguresAreSummarizedWhenAsked() throws {
        let sent = Sent()
        let (_, view) = try page("summary", sent) { $0["summary"]?["offer"]?.string != nil }
        #expect(Pressing.press("kn-report-summarize", in: view, size: wide))
        #expect(asked(sent) == [event("summarize")])
    }

    @Test func whatChangedIsAskedForThenATable() throws {
        func drill(_ sent: Sent, _ status: String) throws -> (JSONValue, ReportDrill) {
            let (model, _) = try page("summary", sent) { $0["drill"]?["changed"]?["status"]?.string == status }
            let drill = try #require(model["drill"])
            #expect(drill["changed"]?["status"]?.string == status)
            return (drill, ReportDrill(drill: drill, copy: RendererCopy(), send: { sent.send("report-page", $0, $1) }) { _ in })
        }
        let sent = Sent()
        #expect(Pressing.press("kn-report-changed-ask", in: try drill(sent, "idle").1))
        #expect(asked(sent) == [event("explain")])
        let (ready, view) = try drill(sent, "ready")
        let snapshot = AccessibilitySnapshot.of(view, size: CGSize(width: 800, height: 1400))
        let rows = ready["changed"]?["rows"]?.array ?? []
        #expect(!rows.isEmpty)
        #expect(Reports.labels(snapshot, "kn-report-changed-row") == rows.compactMap { $0["label"]?.string }, "\(snapshot)")
        #expect(snapshot.find("kn-report-changed-by") != nil)
    }
}
#endif
