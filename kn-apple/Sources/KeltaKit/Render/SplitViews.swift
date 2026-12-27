// `kn.split-view` (kn-dev spec p2/45 R37–R40) and `kn.record-pager` (p8/30): the core decides what
// each size class shows, the primary's percent, where Previous and Next go and the keys' names;
// this file picks the layout by its own width (p8/02 R37), draws the two panes and the two
// buttons, and maps the keys.
//
// The panes are drawn side by side here, not by `NavigationSplitView`: a view's content scrolls
// inside the workspace's own split view, and the system control neither nests nor follows the
// container's width.
#if !os(watchOS)
import SwiftUI
#if canImport(UIKit)
import UIKit
#else
import AppKit
#endif

/// Whether a text input has the keyboard, so a bare key is typing and not a shortcut (p8/30 R11).
@MainActor
enum TextEntry {
    static var isActive: Bool {
        #if canImport(UIKit)
        return UIResponder.first is any UITextInput
        #else
        return NSApp?.keyWindow?.firstResponder is NSText
        #endif
    }
}

#if canImport(UIKit)
private extension UIResponder {
    private static weak var found: UIResponder?

    static var first: UIResponder? {
        found = nil
        UIApplication.shared.sendAction(#selector(report), to: nil, from: nil, for: nil)
        return found
    }

    @objc private func report() { UIResponder.found = self }
}
#endif

/// Where a hardware keyboard is expected: the Mac and the iPad show the keys' hints.
@MainActor
var showsKeyHints: Bool {
    #if canImport(UIKit)
    UIDevice.current.userInterfaceIdiom == .pad
    #else
    true
    #endif
}

/// The pager's event for a typed character, `nil` when it is not one of its keys or its button is
/// off.
func pagerEvent(for key: String, model: JSONValue?) -> String? {
    ["next", "previous"].first { name in
        model?["keys"]?[name]?.string == key.lowercased() && model?[name]?["disabled"]?.bool != true
    }
}

/// The first ready `kn.record-pager` under `ids`.
@MainActor
func pager(under ids: [String], in store: TreeStore) -> NodeRecord? {
    for id in ids {
        guard let node = store.node(id), node.status == "ready" else { continue }
        if node.key == "kn.record-pager" { return node }
        for slot in node.slots.keys.sorted() {
            if let found = pager(under: node.children(slot), in: store) { return found }
        }
    }
    return nil
}

struct SplitViewNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var size = ContainerSizeClass.expanded
    @State private var width: CGFloat = 0
    @State private var dragging: Double?

    private var model: JSONValue { node.model ?? .null }
    private var selected: Bool { model["selected"]?.bool == true }

    var body: some View {
        Group {
            if size == .compact {
                if model["compact"]?["pane"]?.string == "detail" {
                    VStack(alignment: .leading, spacing: 8) {
                        Button(session.copy.text("blocks.splitView.back"), systemImage: "chevron.left") {
                            session.dispatch(node.id, "back")
                        }
                        .accessibilityIdentifier("kn-split-view-back")
                        detail
                    }
                } else {
                    primary.environment(\.returnedRecord, model["lastChosen"]?.string)
                }
            } else {
                panes
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onContainerSizeClassChange { size = $0 }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .focusable()
        .focusEffectDisabled()
        .onKeyPress(phases: .down) { press in keyed(press) }
    }

    private var panes: some View {
        let collapsed = model["collapsed"]?.bool == true
        let resizable = size == .expanded && model["expanded"]?["resizable"]?.bool == true
        let percent = dragging ?? (size == .medium
            ? (model["medium"]?["ratio"]?.number ?? 0.4) * 100
            : model["percent"]?.number ?? 35)
        return HStack(alignment: .top, spacing: 12) {
            if !collapsed {
                primary.frame(width: width > 0 ? width * percent / 100 : nil, alignment: .topLeading)
            }
            if resizable || collapsed { divider(percent: percent, collapsed: collapsed) }
            detail.frame(maxWidth: .infinity, alignment: .topLeading)
        }
    }

    private var primary: some View {
        pane("primary") { Slot(node: node, name: "primary") }
    }

    private var detail: some View {
        pane("detail") {
            if selected {
                Slot(node: node, name: "detail")
            } else {
                Text(node.props["emptyTitle"]?.string ?? session.copy.text("blocks.splitView.empty"))
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(24)
                    .accessibilityIdentifier("kn-split-view-empty")
            }
        }
    }

    /// A pane named by its label (p2/45 R40). The name is its own element: a container around one
    /// child would take that child's identifier.
    private func pane(_ name: String, @ViewBuilder content: () -> some View) -> some View {
        let label = node.props["\(name)Label"]?.string ?? session.copy.text("blocks.splitView.\(name)")
        return VStack(alignment: .leading, spacing: 8) {
            Color.clear.frame(height: 0)
                .accessibilityElement()
                .accessibilityLabel(label)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("kn-split-view-\(name)")
            content()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func divider(percent: Double, collapsed: Bool) -> some View {
        Capsule()
            .fill(.quaternary)
            .frame(width: 4)
            .frame(minHeight: 120, maxHeight: .infinity)
            .padding(.horizontal, 4)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(coordinateSpace: .global)
                    .onChanged { drag in
                        guard width > 0 else { return }
                        let start = model["percent"]?.number ?? 35
                        let next = start + Double(drag.translation.width / width) * 100
                        dragging = min(model["max"]?.number ?? 60, max(model["min"]?.number ?? 20, next.rounded()))
                    }
                    .onEnded { _ in
                        if let dragging { session.dispatch(node.id, "resize", ["percent": .number(dragging)]) }
                        dragging = nil
                    }
            )
            .accessibilityElement()
            .accessibilityLabel(session.copy.text("blocks.splitView.divider"))
            .accessibilityValue("\(Int(collapsed ? model["min"]?.number ?? 20 : percent))")
            .accessibilityAdjustableAction { direction in
                let key = direction == .increment ? "ArrowRight" : "ArrowLeft"
                session.dispatch(node.id, "divider", ["key": .string(key)])
            }
            .accessibilityAction { session.dispatch(node.id, "divider", ["key": .string("Enter")]) }
            .accessibilityIdentifier("kn-split-view-divider")
    }

    /// The pager's keys work with focus anywhere inside the split view that holds it (p8/30 R11).
    private func keyed(_ press: KeyPress) -> KeyPress.Result {
        guard press.modifiers.isDisjoint(with: [.command, .control, .option]), !TextEntry.isActive,
              let pager = pager(under: node.children("primary") + node.children("detail"), in: session.store),
              let name = pagerEvent(for: press.characters, model: pager.model)
        else { return .ignored }
        session.dispatch(pager.id, name)
        return .handled
    }
}

struct RecordPagerNode: View {
    let node: NodeRecord
    let session: RenderSession

    private var model: JSONValue { node.model ?? .null }

    var body: some View {
        HStack(spacing: 8) {
            button("previous", icon: "chevron.up")
            Text(model["position"]?.string ?? model["reason"]?.string ?? "")
                .font(.callout.monospacedDigit())
                .foregroundStyle(.secondary)
                .accessibilityIdentifier("kn-record-pager-position")
            button("next", icon: "chevron.down")
            if let link = model["fullPage"]?["link"], link.object != nil {
                // Kn-dev spec p8/36 R25: a split list's record on its own page.
                Button(model["fullPage"]?["label"]?.string ?? "") { session.dispatch(node.id, "open") }
                    .buttonStyle(.borderless)
                    .accessibilityAddTraits(.isLink)
                    .accessibilityRemoveTraits(.isButton)
                    .accessibilityIdentifier("kn-record-pager-full-page")
            }
            if model["busy"]?.bool == true { ProgressView().controlSize(.small).accessibilityHidden(true) }
        }
        // R13: what a step reached is announced; focus stays where it is.
        .onChange(of: model["announce"]?.string) { _, text in
            if let text { AccessibilityNotification.Announcement(text).post() }
        }
        .onKeyPress(phases: .down) { press in
            guard press.modifiers.isDisjoint(with: [.command, .control, .option]), !TextEntry.isActive,
                  let name = pagerEvent(for: press.characters, model: node.model)
            else { return .ignored }
            session.dispatch(node.id, name)
            return .handled
        }
    }

    private func button(_ name: String, icon: String) -> some View {
        let item = model[name]
        let key = model["keys"]?[name]?.string ?? ""
        return Button {
            session.dispatch(node.id, name)
        } label: {
            HStack(spacing: 4) {
                Image(systemName: icon)
                if showsKeyHints, !key.isEmpty {
                    Text(key.uppercased()).font(.caption2).foregroundStyle(.secondary).accessibilityHidden(true)
                }
            }
        }
        .buttonStyle(.bordered)
        .disabled(item?["disabled"]?.bool == true)
        .accessibilityLabel(item?["label"]?.string ?? "")
        .accessibilityIdentifier("kn-record-pager-\(name)")
    }
}

extension EnvironmentValues {
    /// The row a compact split view came back from, which takes accessibility focus (p8/30 R17).
    @Entry var returnedRecord: String?
}

/// A list row or card of the chosen record (p8/30 R18): the selected trait and a tint, and
/// accessibility focus when the split view came back from it.
struct ChosenRecord: ViewModifier {
    let key: String?
    let selected: Bool
    @Environment(\.returnedRecord) private var returned
    @AccessibilityFocusState private var focused: Bool

    func body(content: Content) -> some View {
        content
            .background(selected ? AnyShapeStyle(.tint.opacity(0.15)) : AnyShapeStyle(.clear))
            .accessibilityAddTraits(selected ? .isSelected : [])
            .accessibilityFocused($focused)
            .onAppear { if let key, key == returned { focused = true } }
    }
}
#endif
