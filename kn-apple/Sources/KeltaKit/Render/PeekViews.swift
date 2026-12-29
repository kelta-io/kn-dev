// `kn.related-record` and the peek of a reference value (kn-dev spec p8/29 R10–R17) on SwiftUI.
// The core builds the card (`render-models/kn.related-record.v1` `$defs/peek`: status, title, value,
// rows, open link) and puts the same object on a record detail's reference field; this file draws
// it and handles pointer, focus and timing only (R16). Mac and iPad hover opens a popover after
// 400 ms and it closes 150 ms after the pointer and focus leave both the value and the popover
// (WCAG 1.4.13); Escape closes it first, before a drawer under it; iPhone has no hover, so a long
// press shows the card as a context-menu preview and a tap follows the link (R15). The renderer
// sends `peek {field}` when a peek opens and `peekClose {field}` when it closes (R14).
// Not on the watch: it draws no record page (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// R12's delays.
enum PeekTiming {
    static let open: Duration = .milliseconds(400)
    static let close: Duration = .milliseconds(150)
}

/// One peek, as the core's object reads.
struct PeekModel: Equatable {
    enum Status: String { case ready, loading, unavailable, empty }

    let status: Status
    let title: String
    let value: JSONValue?
    let rows: [Row]
    let open: JSONValue?

    struct Row: Equatable, Identifiable {
        let field: String
        let label: String
        let value: JSONValue?
        var id: String { field }
    }

    init?(_ json: JSONValue?) {
        guard let json, json.object != nil, let status = json["status"]?.string.flatMap(Status.init(rawValue:)) else { return nil }
        self.status = status
        title = json["title"]?.string ?? ""
        value = json["value"].flatMap { $0.object == nil ? nil : $0 }
        rows = (json["rows"]?.array ?? []).compactMap { row in
            guard let field = row["field"]?.string else { return nil }
            return Row(field: field, label: row["label"]?.string ?? field, value: row["value"])
        }
        open = json["open"].flatMap { $0.object == nil ? nil : $0 }
    }

    /// The text a link to the target reads as: the display value's text, else the title.
    var text: String { value?["text"]?.string ?? title }

    /// Whether a peek is worth opening: a null reference has nothing to show (the field list
    /// draws its own dash), and one with nothing to open has no popover either.
    var peekable: Bool { status != .empty }
}

/// The timing of one peek trigger: hover, focus and Escape in, open and close out (R12). Only one
/// peek is open at a time: opening one closes the other.
@MainActor @Observable
final class PeekController {
    private(set) var isOpen = false
    var onOpen: (() -> Void)?
    var onClose: (() -> Void)?

    private var overValue = false
    private var overCard = false
    private var focused = false
    /// Escape closed it: it stays closed until the pointer and focus have left.
    private var dismissed = false
    private var task: Task<Void, Never>?
    private let openDelay: Duration
    private let closeDelay: Duration

    private static weak var current: PeekController?

    init(openDelay: Duration = PeekTiming.open, closeDelay: Duration = PeekTiming.close) {
        self.openDelay = openDelay
        self.closeDelay = closeDelay
    }

    func hoverValue(_ over: Bool) { overValue = over; update() }
    func hoverCard(_ over: Bool) { overCard = over; update() }
    func focus(_ focused: Bool) { self.focused = focused; update() }

    /// Escape: closes an open peek and reports whether there was one (so the key is not handled
    /// otherwise, and a drawer under it does not close).
    @discardableResult
    func escape() -> Bool {
        guard isOpen else { return false }
        task?.cancel()
        dismissed = true
        close()
        return true
    }

    /// The view went away or the system dismissed the popover.
    func teardown() {
        task?.cancel()
        overValue = false; overCard = false; focused = false; dismissed = false
        if isOpen { close() }
    }

    private func update() {
        task?.cancel()
        task = nil
        let wants = focused || overValue || overCard
        if dismissed {
            if !wants { dismissed = false }
            return
        }
        if wants {
            if isOpen { return }
            if focused { open() } else { later(openDelay) { [weak self] in self?.open() } }
        } else if isOpen {
            later(closeDelay) { [weak self] in self?.close() }
        }
    }

    private func later(_ delay: Duration, _ run: @escaping @MainActor () -> Void) {
        task = Task { @MainActor in
            try? await Task.sleep(for: delay)
            if !Task.isCancelled { run() }
        }
    }

    private func open() {
        guard !isOpen else { return }
        if let other = Self.current, other !== self { other.escapeSilently() }
        Self.current = self
        isOpen = true
        onOpen?()
    }

    private func close() {
        guard isOpen else { return }
        isOpen = false
        if Self.current === self { Self.current = nil }
        onClose?()
    }

    /// Another peek opened: this one closes and stays closed until the pointer comes again.
    private func escapeSilently() {
        task?.cancel()
        close()
    }
}

/// The card of one peek: the title, the display value with its icon, the chosen fields and Open
/// (R5); or its loading, unavailable or empty state.
struct PeekCard: View {
    let peek: PeekModel
    let session: RenderSession
    let testId: String
    /// A preview is not interactive: Open is a menu item of the context menu instead.
    var interactive = true

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch peek.status {
            case .loading:
                Text(peek.title).font(.caption).foregroundStyle(.secondary)
                skeleton
            case .empty:
                Text(peek.title).font(.caption).foregroundStyle(.secondary)
                Text(session.copy.text("blocks.relatedRecord.none")).foregroundStyle(.secondary)
                    .accessibilityIdentifier("\(testId)-none")
            case .unavailable:
                Text(peek.title).font(.caption).foregroundStyle(.secondary)
                DisplayValue(value: peek.value, session: session, linked: false)
                    .accessibilityIdentifier("\(testId)-unavailable")
            case .ready:
                Text(peek.title).font(.caption).foregroundStyle(.secondary)
                DisplayValue(value: peek.value, session: session, linked: false).font(.headline)
                // A card may show one field twice, each with its own label (kn-dev spec p8/40 R16).
                ForEach(Array(peek.rows.enumerated()), id: \.offset) { _, row in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(row.label).font(.caption).foregroundStyle(.secondary)
                        if let value = row.value, value.object != nil {
                            DisplayValue(value: value, session: session, linked: false)
                        } else {
                            Text(verbatim: "—").foregroundStyle(.secondary)
                        }
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("\(testId)-row-\(row.field)")
                }
                if interactive, let open = peek.open {
                    Button(session.copy.text("blocks.relatedRecord.open")) { session.follow(open) }
                        .buttonStyle(.bordered).controlSize(.small)
                        .accessibilityIdentifier("\(testId)-open")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(peek.status == .ready ? peek.text : peek.title)
    }

    /// Placeholder lines, named for assistive technology (the loading text), not drawn as content.
    private var skeleton: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(0..<3, id: \.self) { index in
                RoundedRectangle(cornerRadius: 3).fill(.quaternary)
                    .frame(width: index == 0 ? 160 : 110, height: 10)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(session.copy.text("blocks.relatedRecord.loading"))
        .accessibilityIdentifier("\(testId)-loading")
    }
}

/// What the preview of a long press (iPhone) shows, as the peek's text for assertions.
extension PeekModel {
    /// The context menu's items on iPhone: Open when the card has a link.
    var menuOpen: JSONValue? { status == .ready ? open : nil }
}

/// Makes a value open a peek: the popover on hover or focus (Mac, iPad), the context-menu preview
/// on a long press (iPhone, R15). A tap is the value's own link.
struct PeekTrigger: ViewModifier {
    let peek: PeekModel
    let node: String
    let field: String
    let session: RenderSession
    let testId: String
    @State private var controller = PeekController()
    @FocusState private var focused: Bool

    static var longPress: Bool {
        #if os(iOS)
        UIDevice.current.userInterfaceIdiom == .phone
        #else
        false
        #endif
    }

    func body(content: Content) -> some View {
        if Self.longPress {
            content.contextMenu {
                if let open = peek.menuOpen {
                    Button(session.copy.text("blocks.relatedRecord.open")) { session.follow(open) }
                }
            } preview: {
                PeekCard(peek: peek, session: session, testId: testId, interactive: false)
                    .padding(16).frame(minWidth: 240, alignment: .leading)
                    .onAppear { send("peek") }
                    .onDisappear { send("peekClose") }
            }
        } else {
            content
                .focused($focused)
                .onChange(of: focused) { _, now in controller.focus(now) }
                .onHover { controller.hoverValue($0) }
                .onKeyPress(.escape) { controller.escape() ? .handled : .ignored }
                .popover(isPresented: Binding(get: { controller.isOpen }, set: { if !$0 { controller.teardown() } }),
                         arrowEdge: .bottom) {
                    PeekCard(peek: peek, session: session, testId: testId)
                        .padding(16).frame(minWidth: 240, idealWidth: 280, alignment: .leading)
                        .onHover { controller.hoverCard($0) }
                        .onKeyPress(.escape) { controller.escape() ? .handled : .ignored }
                        .presentationCompactAdaptation(.popover)
                        .accessibilityIdentifier("\(testId)-popover")
                }
                .onAppear {
                    controller.onOpen = { send("peek") }
                    controller.onClose = { send("peekClose") }
                }
                .onDisappear { controller.teardown() }
        }
    }

    private func send(_ event: String) {
        session.dispatch(node, event, ["field": .string(field)])
    }
}

extension View {
    /// A reference value's peek, when the core sent one (kn-dev spec p8/29 R11, R16).
    @ViewBuilder
    func peekable(_ json: JSONValue?, node: String, field: String, session: RenderSession, testId: String) -> some View {
        if let peek = PeekModel(json), peek.peekable {
            modifier(PeekTrigger(peek: peek, node: node, field: field, session: session, testId: testId))
        } else {
            self
        }
    }
}

// MARK: kn.related-record

/// `kn.related-record`: the card inline, or a chip that peeks.
struct RelatedRecordNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        switch model["status"]?.string {
        case "ready":
            ready(model)
        case "loading":
            if model["variant"]?.string == "chip" {
                ProgressView().controlSize(.small)
                    .accessibilityLabel(session.copy.text("blocks.relatedRecord.loading"))
                    .accessibilityIdentifier("\(node.testId)-loading")
            } else {
                card(PeekModel(["status": "loading", "title": model["title"] ?? ""]))
            }
        case "unknown":
            ErrorNotice(testId: "\(node.testId)-unknown", title: model["errorText"]?.string ?? "", copy: session.copy)
        default:
            // `noRecord` and `hidden` draw nothing (R7).
            EmptyView()
        }
    }

    @ViewBuilder
    private func ready(_ model: JSONValue) -> some View {
        let json = model["peek"]
        if let peek = PeekModel(json) {
            if model["variant"]?.string == "chip" {
                chip(peek, json: json)
            } else {
                card(peek)
            }
        }
    }

    private func card(_ peek: PeekModel?) -> some View {
        Group {
            if let peek {
                PeekCard(peek: peek, session: session, testId: node.testId)
                    .padding(12)
                    .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
            }
        }
    }

    @ViewBuilder
    private func chip(_ peek: PeekModel, json: JSONValue?) -> some View {
        let field = node.props["field"]?.string ?? ""
        switch peek.status {
        case .empty:
            Text(session.copy.text("blocks.relatedRecord.none")).foregroundStyle(.secondary)
                .accessibilityIdentifier("\(node.testId)-none")
        case .unavailable:
            DisplayValue(value: peek.value, session: session, linked: false)
                .accessibilityIdentifier("\(node.testId)-unavailable")
        case .ready, .loading:
            let label = HStack(spacing: 6) {
                if let icon = DisplayParts(peek.value).icon { IconView(name: icon, size: 14) }
                Text(peek.text)
            }
            Group {
                if let open = peek.open {
                    Button { session.follow(open) } label: { label }
                        .buttonStyle(.borderless)
                        .accessibilityAddTraits(.isLink)
                        .accessibilityRemoveTraits(.isButton)
                } else {
                    label
                }
            }
            .accessibilityIdentifier("\(node.testId)-chip")
            .peekable(json, node: node.id, field: field, session: session, testId: node.testId)
        }
    }
}
#endif
