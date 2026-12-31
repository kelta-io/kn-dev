// Typing into a control whose value the core holds (kn-dev spec p8/02 R10, R11): the core's patch
// for a keystroke is in the store before the next redraw, so no redraw puts an older text back.
// Every test types without letting the main actor's other tasks run, so a patch that waited for
// one would be late for every keystroke.
import Foundation
@testable import KeltaKit
import KeltaKitTesting
import SwiftUI
import Testing
#if os(macOS)
import AppKit
#endif

@MainActor @Suite struct TypingTests {
    /// The fixture workspace's edit form of an item, open and drawn.
    struct ItemForm {
        let rig: FixtureWorkspaceTests.Rig
        let view: OpenView
        let node: String

        @MainActor var model: JSONValue? { view.store.node(node)?.model }
        @MainActor func value(_ field: String) -> String? {
            model?["fields"]?.array?.first { $0["field"]?.string == field }?["value"]?.string
        }
    }

    private func itemForm() async throws -> ItemForm {
        let rig = try FixtureWorkspaceTests.Rig(sections: 1, topics: 1)
        try await rig.session.start()
        let view = try rig.open(FixtureWorkspace.Names.itemsEdit, ["id": "item-001"])
        let drawn = await FixtureWorkspaceTests.until {
            view.store.node("$root")?.children().first.flatMap { view.store.node($0) }?.model?["status"]?.string == "ready"
        }
        #expect(drawn, "the form never drew")
        return ItemForm(rig: rig, view: view, node: try #require(view.store.node("$root")?.children().first))
    }

    /// Each keystroke edits the text the store shows at that moment, as a redraw between two
    /// keystrokes leaves the field.
    @Test func aRedrawBetweenKeystrokesLosesNoCharacter() async throws {
        let form = try await itemForm()
        defer { form.rig.session.stop() }
        #expect(form.value("name") == "Item 001")
        for character in " saved" {
            let shown = form.value("name") ?? ""
            try form.view.dispatch(node: form.node, name: "change", payload: ["field": "name", "value": .string(shown + String(character))])
        }
        #expect(form.value("name") == "Item 001 saved")
    }

    /// A value the core changes itself reaches the store: a picked price's amount (an HTTP answer,
    /// through the delivery loop), then the total the core works out from a typed quantity.
    @Test func aValueTheCoreChangesItselfIsShown() async throws {
        let fixture = try CoreRuntimeTests.fixture("models/kn.record-form.derived.json")
        let steps = try #require(fixture["steps"]?.array)
        func answer(_ id: String) throws -> HttpResponse {
            let result = try #require(steps.first { $0["input"]?["id"]?.string == id }?["input"]?["result"])
            return HttpResponse(status: 200, headers: ["Content-Type": "application/vnd.api+json"], body: (result["body"] ?? .null).data)
        }
        let effects = RecordingEffects()
        let runtime = try CoreRuntime(
            catalog: (fixture["catalog"] ?? [:]).text, manifest: (fixture["manifest"] ?? [:]).text,
            context: (fixture["context"] ?? [:]).text, locale: nil,
            http: TableHttp([
                "/acme/api/ui-views/acme.page/render": try answer("e2"),
                "/acme/api/collection-definitions/lines": try answer("e4"),
                "/acme/api/field-types": try answer("e6"),
                "/acme/api/collection-definitions/prices": try answer("e8"),
                "/acme/api/prices/p2": try answer("e12"),
            ]),
            workspace: try WorkspaceURL.parse("https://kn.example.test/acme"), effects: effects
        )
        effects.onFrame = { frame in
            guard frame["type"]?.string == "view.subscribe", let id = frame["subscriptionId"] else { return }
            try? runtime.send(["kind": "realtime", "frame": [
                "type": "view.subscribed", "subscriptionId": id, "sequence": "1",
                "watchGeneration": "0190a0c0-0000-7000-8000-0000000000aa",
            ]])
        }
        try runtime.start()
        defer { runtime.stop() }
        let view = try runtime.open(target: ["view": "acme.page"], sizeClass: "regular")
        func value(_ at: Int) -> String? { view.store.node("create")?.model?["fields"]?[at]?["value"]?.string }
        #expect(await CoreRuntimeTests.until { view.store.node("create")?.model?["fields"]?.array != nil }, "the form never drew")

        try view.dispatch(node: "create", name: "change", payload: ["field": "price", "value": "p2"])
        #expect(await CoreRuntimeTests.until { value(2) == "12.5" }, "the price's amount never came")
        try view.dispatch(node: "create", name: "change", payload: ["field": "quantity", "value": "3"])
        #expect(value(3) == "3")
        #expect(value(4) == "37.5", "the total the core worked out is not shown with the edit")
    }

    #if os(macOS)
    /// The whole path: keys into the hosted field's editor, a redraw after each, the core's store
    /// behind it.
    @Test func keysIntoAHostedFieldAllArrive() async throws {
        struct Host: View {
            let form: ItemForm
            var body: some View {
                let control = form.model?["fields"]?.array?.first { $0["field"]?.string == "name" } ?? .null
                FieldControl(control: control, copy: RendererCopy()) { name, payload in
                    try? form.view.dispatch(node: form.node, name: name, payload: payload)
                }
            }
        }
        let form = try await itemForm()
        defer { form.rig.session.stop() }
        let shown = try Keys.type(" saved, and more typed quickly", into: Host(form: form))
        #expect(shown == "Item 001 saved, and more typed quickly")
        #expect(form.value("name") == "Item 001 saved, and more typed quickly")
    }

    @MainActor @Observable final class Held {
        var control: JSONValue
        init(_ control: JSONValue) { self.control = control }
    }

    /// The money control's own `typed` text keeps up too, and still takes out a digit the currency
    /// does not have.
    @Test func moneyKeepsEveryDigitTheCurrencyHas() throws {
        struct Host: View {
            let held: Held
            var body: some View {
                FieldControl(control: held.control, copy: RendererCopy()) { _, payload in
                    guard case .object(var control) = held.control else { return }
                    control["value"] = payload?["value"]
                    held.control = .object(control)
                }
            }
        }
        let held = Held([
            "field": "price", "label": "Price", "renderer": "money", "value": ["amount": "", "currency": "EUR"],
            "money": ["fixed": true, "editable": false, "code": "EUR", "amount": ["step": "0.01", "digits": 2], "currencies": []],
        ])
        let shown = try Keys.type("1234567.891", into: Host(held: held))
        #expect(shown == "1234567.89")
        #expect(held.control["value"]?["amount"]?.string == "1234567.89")
    }

    /// Types into the first text field of a hosted view.
    @MainActor enum Keys {
        static func type<V: View>(_ text: String, into view: V) throws -> String {
            let host = NSHostingView(rootView: view)
            host.frame = CGRect(x: 0, y: 0, width: 390, height: 200)
            let window = NSWindow(contentRect: host.frame, styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            window.orderFrontRegardless()
            defer { window.orderOut(nil); window.contentView = nil }
            redraw(host)
            let field = try #require(field(in: host), "no text field")
            #expect(window.makeFirstResponder(field))
            let editor = try #require(field.currentEditor() as? NSTextView, "the field has no editor")
            editor.setSelectedRange(NSRange(location: editor.string.utf16.count, length: 0))
            for character in text {
                editor.insertText(String(character), replacementRange: NSRange(location: NSNotFound, length: 0))
                redraw(host)
            }
            return editor.string
        }

        private static func redraw(_ host: NSView) {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
            host.layoutSubtreeIfNeeded()
        }

        private static func field(in view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.isEditable { return field }
            for child in view.subviews { if let found = field(in: child) { return found } }
            return nil
        }
    }
    #endif
}
