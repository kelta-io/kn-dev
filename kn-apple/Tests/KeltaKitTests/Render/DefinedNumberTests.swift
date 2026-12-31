// Typing numbers into a `DEFINED_VALUES` field's items (kn-dev spec p10/11 R36, p8/02 R8): the text
// a number item shows is the core's, so whole numbers, decimals and half-typed ones stay as typed.
#if os(macOS)
import AppKit
import Foundation
@testable import KeltaKit
import SwiftUI
import Testing

@MainActor @Suite(.serialized) struct DefinedNumberTests {
    struct Host: View {
        let view: OpenView
        let item: String
        var body: some View {
            FieldControl(control: details(view, only: item), copy: RendererCopy()) { name, payload in
                try? view.dispatch(node: "create", name: name, payload: payload)
            }
        }
    }

    /// The form's `details` control, with one of its items.
    static func details(_ view: OpenView, only key: String) -> JSONValue {
        let fields = view.store.node("create")?.model?["fields"]?.array ?? []
        guard case .object(var control)? = fields.first(where: { $0["field"]?.string == "details" }),
              case .object(var defined)? = control["definedValues"] else { return .null }
        let items = (defined["groups"]?.array ?? []).flatMap { $0["items"]?.array ?? [] }
        defined["groups"] = [["label": nil, "items": .array(items.filter { $0["key"]?.string == key })]]
        control["definedValues"] = .object(defined)
        return .object(control)
    }

    static func item(_ view: OpenView, _ key: String) -> JSONValue? {
        details(view, only: key)["definedValues"]?["groups"]?[0]?["items"]?[0]
    }

    /// The create form of `kn.record-form.defined-numbers.json`, its set read.
    private func form() async throws -> (runtime: CoreRuntime, view: OpenView, effects: RecordingEffects) {
        let fixture = try CoreRuntimeTests.fixture("models/kn.record-form.defined-numbers.json")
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
                "/acme/api/collection-definitions/workers": try answer("e4"),
                "/acme/api/field-types": try answer("e6"),
                "/acme/api/workers/_defined-fields/details": try answer("e8"),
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
        let view = try runtime.open(target: ["view": "acme.page"], sizeClass: "regular")
        #expect(await CoreRuntimeTests.until { Self.item(view, "rate") != nil }, "the set never drew")
        return (runtime, view, effects)
    }

    /// Each key goes after what the field drew for the one before.
    @Test(arguments: [
        ("children", "12", 12.0), ("children", "100", 100.0), ("rate", "1.05", 1.05), ("rate", "10.50", 10.5),
        ("rate", "-1.5", -1.5), ("rate", "1.", 1.0), ("rate", "-", nil),
    ] as [(String, String, Double?)])
    func whatIsTypedIsDrawn(item: String, text: String, value: Double?) async throws {
        let (runtime, view, effects) = try await form()
        defer { runtime.stop(); _ = effects }
        let field = try HostedField(Host(view: view, item: item))
        defer { field.close() }
        for end in text.indices {
            try await field.press { $0.insertText(String(text[end]), replacementRange: NSRange(location: NSNotFound, length: 0)) }
            #expect(field.text == String(text[...end]))
        }
        #expect(Self.item(view, item)?["value"]?.number == value)
    }

    /// A field that opens on a number shows it as the web does (`12`, not `12.0`), and the next digit
    /// goes after it.
    @Test(arguments: [("children", 12.0, "12"), ("rate", 0.00001, "0.00001"), ("rate", -2.5, "-2.5")])
    func aHeldNumberIsDrawnAndTypedOn(item: String, held: Double, text: String) async throws {
        let (runtime, view, effects) = try await form()
        defer { runtime.stop(); _ = effects }
        try view.dispatch(node: "create", name: "definedChange", payload: ["field": "details", "key": .string(item), "value": .number(held)])
        #expect(await CoreRuntimeTests.until { Self.item(view, item)?["value"]?.number == held })
        let field = try HostedField(Host(view: view, item: item))
        defer { field.close() }
        #expect(field.text == text)
        try await field.press { $0.insertText("3", replacementRange: NSRange(location: NSNotFound, length: 0)) }
        #expect(field.text == text + "3")
        #expect(Self.item(view, item)?["value"]?.number == Double(text + "3"))
    }

    @Test func takingOutDigitsKeepsThePointAndClearsTheField() async throws {
        let (runtime, view, effects) = try await form()
        defer { runtime.stop(); _ = effects }
        let field = try HostedField(Host(view: view, item: "rate"))
        defer { field.close() }
        try await field.press { $0.insertText("1.5", replacementRange: NSRange(location: NSNotFound, length: 0)) }
        for left in ["1.", "1", ""] {
            try await field.press { $0.deleteBackward(nil) }
            #expect(field.text == left)
        }
        #expect(Self.item(view, "rate")?["value"] == .null)
    }

    /// The first text field of a hosted view. macOS keeps an editor's text while the field has the
    /// keyboard, whatever the control says, so each press gives the keyboard up again: `text` is what
    /// the control draws, never only what was typed.
    @MainActor final class HostedField {
        private let window: NSWindow
        private let host: NSView
        private let field: NSTextField

        init<V: View>(_ view: V) throws {
            let host = NSHostingView(rootView: view)
            host.frame = CGRect(x: 0, y: 0, width: 390, height: 200)
            window = NSWindow(contentRect: host.frame, styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            window.orderFrontRegardless()
            self.host = host
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
            host.layoutSubtreeIfNeeded()
            field = try #require(Self.field(in: host), "no text field")
        }

        var text: String { field.stringValue }

        /// Takes the keyboard, edits at the end of the text, and gives the keyboard up.
        func press(_ edit: (NSTextView) -> Void) async throws {
            #expect(window.makeFirstResponder(field))
            let editor = try #require(field.currentEditor() as? NSTextView, "the field has no editor")
            editor.setSelectedRange(NSRange(location: editor.string.utf16.count, length: 0))
            edit(editor)
            await redraw()
            window.makeFirstResponder(nil)
            await redraw()
        }

        func close() {
            window.orderOut(nil)
            window.contentView = nil
        }

        /// Lets the core's patch in and draws again.
        private func redraw() async {
            for _ in 0..<5 {
                try? await Task.sleep(for: .milliseconds(10))
                host.layoutSubtreeIfNeeded()
            }
        }

        private static func field(in view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.isEditable { return field }
            for child in view.subviews { if let found = field(in: child) { return found } }
            return nil
        }
    }
}
#endif
