// The layout controls of kn-dev spec p2/44 on SwiftUI: `kn.tabs` and `kn.tab` (R10–R14),
// `kn.accordion` and `kn.accordion-item` (R15–R18) and `kn.card` (R19, R20). The core decides the
// visible tabs, the selection and the open items (`render-models/kn.tabs.v1`,
// `kn.accordion-item.v1`), and puts only the selected tab's panel and an open item's children in
// the tree; a view draws them and sends `select {key}`, `toggle` or `open` (R8). The look is
// ops/ui-ledger's: underline tabs, the active one semibold over a 2-point `primary` rule (R13).
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// What a `kn.tabs` model holds, read for the view (nothing decided here).
struct TabsModel: Equatable {
    struct Tab: Equatable, Identifiable {
        let key: String
        let label: String
        let badge: String?
        let icon: String?
        /// The `kn.tab` node of this tab.
        let node: String?
        let selected: Bool
        var id: String { key }
    }

    let tabs: [Tab]
    let selected: String?
    let selectLabel: String

    init(_ model: JSONValue?) {
        tabs = (model?["tabs"]?.array ?? []).compactMap { tab in
            guard let key = tab["key"]?.string else { return nil }
            let badge = tab["badge"]?.string.flatMap { $0.isEmpty ? nil : $0 }
            return Tab(key: key, label: tab["label"]?.string ?? key, badge: badge, icon: tab["icon"]?.string,
                       node: tab["node"]?.string, selected: tab["selected"]?.bool == true)
        }
        selected = model?["selected"]?.string
        selectLabel = model?["selectLabel"]?.string ?? ""
    }

    /// At compact, more tabs than this become one menu (R13), as the web's select.
    static let menuPast = 5

    func asMenu(_ size: ContainerSizeClass) -> Bool {
        size == .compact && tabs.count > Self.menuPast
    }

    /// The `kn.tab` nodes the view draws: the selected one; every one without a model (R8).
    static func shownPanels(_ node: NodeRecord) -> [String] {
        let panels = node.children("tabs")
        guard node.model?["tabs"]?.array != nil else { return panels }
        let selected = Set(TabsModel(node.model).tabs.filter(\.selected).compactMap(\.node))
        return panels.filter { selected.contains($0) }
    }

    /// A tab's spoken label: its text, then its badge.
    static func accessibilityLabel(_ tab: Tab) -> String {
        [tab.label, tab.badge].compactMap { $0 }.joined(separator: ", ")
    }
}

/// `kn.tabs`: the tab bar (a menu at compact past five tabs), then the selected panel.
struct TabsNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var size: ContainerSizeClass = .compact

    var body: some View {
        let model = TabsModel(node.model)
        let label = node.props["label"]?.string ?? ""
        VStack(alignment: .leading, spacing: 12) {
            if node.model != nil {
                if model.asMenu(size) {
                    Picker(model.selectLabel, selection: Binding(
                        get: { model.selected ?? "" },
                        set: { session.dispatch(node.id, "select", ["key": .string($0)]) }
                    )) {
                        ForEach(model.tabs) { tab in Text(TabsModel.accessibilityLabel(tab)).tag(tab.key) }
                    }
                    .pickerStyle(.menu)
                    .accessibilityLabel(label.isEmpty ? model.selectLabel : label)
                    .accessibilityIdentifier("\(node.testId)-select")
                } else {
                    TabBar(node: node, model: model, session: session, scrolls: size == .compact)
                }
            }
            ForEach(TabsModel.shownPanels(node), id: \.self) { NodeView(id: $0) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onContainerSizeClassChange { size = $0 }
    }
}

/// The underline tabs (ops/ui-ledger R13). At compact the bar scrolls sideways; wider, it wraps
/// to a column when it does not fit.
private struct TabBar: View {
    let node: NodeRecord
    let model: TabsModel
    let session: RenderSession
    let scrolls: Bool

    var body: some View {
        let row = HStack(spacing: 16) { buttons }
        Group {
            if scrolls {
                ScrollView(.horizontal, showsIndicators: false) { row }
            } else {
                ViewThatFits(in: .horizontal) {
                    row
                    VStack(alignment: .leading, spacing: 4) { buttons }
                }
            }
        }
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(node.props["label"]?.string ?? "")
        .accessibilityIdentifier("\(node.testId)-tablist")
    }

    private var buttons: some View {
        ForEach(model.tabs) { tab in
            Button {
                if !tab.selected { session.dispatch(node.id, "select", ["key": .string(tab.key)]) }
            } label: {
                HStack(spacing: 6) {
                    if let icon = tab.icon { IconView(name: icon, size: 15) }
                    Text(tab.label)
                    if let badge = tab.badge {
                        Text(badge)
                            .font(.caption.weight(.medium)).monospacedDigit()
                            .padding(.horizontal, 6).padding(.vertical, 1)
                            .background(Capsule().fill(ThemeColor(.accent)))
                            .foregroundStyle(ThemeColor(.mutedFg))
                    }
                }
                .font(.subheadline.weight(tab.selected ? .semibold : .medium))
                .foregroundStyle(tab.selected ? AnyShapeStyle(ThemeColor(.fg)) : AnyShapeStyle(ThemeColor(.mutedFg)))
                .padding(.vertical, 8)
                .overlay(alignment: .bottom) {
                    Rectangle().fill(tab.selected ? AnyShapeStyle(ThemeColor(.primary)) : AnyShapeStyle(.clear)).frame(height: 2)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(TabsModel.accessibilityLabel(tab))
            .accessibilityAddTraits(tab.selected ? [.isSelected] : [])
            .accessibilityIdentifier("\(node.testId)-tab-\(tab.key)")
        }
    }
}

/// `kn.tab`: its panel while selected; nothing otherwise. Without a model every panel shows (R8).
struct TabNode: View {
    let node: NodeRecord

    var body: some View {
        if node.model == nil || node.model?["selected"]?.bool == true {
            VStack(alignment: .leading, spacing: 12) { Slot(node: node) }
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// `kn.accordion`: its items in a bordered column, a group named by its label.
struct AccordionNode: View {
    let node: NodeRecord

    var body: some View {
        let items = node.children("items")
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(items.enumerated()), id: \.element) { index, item in
                if index > 0 { Divider() }
                NodeView(id: item)
            }
        }
        .overlay(RoundedRectangle(cornerRadius: 6).stroke(ThemeColor(.border)))
        .modifier(OptionalLabel(label: node.props["label"]?.string.flatMap { $0.isEmpty ? nil : $0 }, value: nil))
    }
}

/// `kn.accordion-item`: a disclosure the core opens and closes; `toggle` asks it to. A closed
/// item's children are not in the tree, so their reads never start (R16).
struct AccordionItemNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        // Without a model (the builder's canvas) the item shows open (R8).
        let open = node.model?["open"]?.bool ?? true
        let title = node.props["title"]?.string ?? ""
        let summary = node.props["summary"]?.string.flatMap { $0.isEmpty ? nil : $0 }
        DisclosureGroup(isExpanded: Binding(
            get: { open },
            set: { next in if next != open, node.model != nil { session.dispatch(node.id, "toggle") } }
        )) {
            VStack(alignment: .leading, spacing: 12) { Slot(node: node) }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 8)
        } label: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { heading(title); summaryText(summary) }
                VStack(alignment: .leading, spacing: 2) { heading(title); summaryText(summary) }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("\(node.testId)-trigger")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private func heading(_ title: String) -> some View {
        Text(title).font(.subheadline.weight(.medium)).foregroundStyle(ThemeColor(.fg)).accessibilityAddTraits(.isHeader)
    }

    @ViewBuilder
    private func summaryText(_ summary: String?) -> some View {
        if let summary { Text(summary).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg)) }
    }
}

/// `kn.grid`: as many 280-point columns as fit; one column at accessibility sizes (R33). Plain
/// stats alone read as one row, narrower, with a line between neighbours (kn-dev spec p8/36 R35).
struct GridNode: View {
    let node: NodeRecord
    let session: RenderSession

    private var stats: Bool {
        let children = node.children("children").compactMap { session.store.node($0) }
        return children.count > 1 && children.allSatisfy {
            $0.key == "kn.stat" && $0.props["variant"]?.string == "plain"
        }
    }

    var body: some View {
        let gap: CGFloat = stats ? 24 : 12
        let columns = [GridItem(.adaptive(minimum: stats ? 140 : 280), spacing: gap, alignment: .top)]
        let grid = LazyVGrid(columns: columns, alignment: .leading, spacing: 12) { Slot(node: node) }
        if stats {
            grid.environment(\.statRowGap, gap).clipped()
        } else {
            grid
        }
    }
}

/// `kn.card`: a bordered section named by its title, else a plain group. With a link (its route is
/// in the manifest) the title is the card's one link and sends `open`, which the core navigates.
struct CardNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let title = node.props["title"]?.string.flatMap { $0.isEmpty ? nil : $0 }
        let description = node.props["description"]?.string.flatMap { $0.isEmpty ? nil : $0 }
        let linked = node.model?["link"]?.object != nil
        let actions = node.children("actions")
        VStack(alignment: .leading, spacing: 12) {
            if title != nil || description != nil || !actions.isEmpty {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top) { heading(title, description, linked); Spacer(); actionRow(actions) }
                    VStack(alignment: .leading, spacing: 8) { heading(title, description, linked); actionRow(actions) }
                }
            }
            Slot(node: node)
            if !node.children("footer").isEmpty {
                Divider()
                Slot(node: node, name: "footer")
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(node.props["emphasis"]?.string == "filled" ? ThemeColor(.muted) : ThemeColor(.surface),
                    in: RoundedRectangle(cornerRadius: 6))
        .overlay(RoundedRectangle(cornerRadius: 6).stroke(ThemeColor(.border)))
        .modifier(OptionalLabel(label: title, value: nil))
    }

    @ViewBuilder
    private func heading(_ title: String?, _ description: String?, _ linked: Bool) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            if let title {
                if linked {
                    Button(title) { session.dispatch(node.id, "open") }
                        .buttonStyle(.plain)
                        .font(.headline)
                        .foregroundStyle(ThemeColor(.primary))
                        .accessibilityAddTraits([.isHeader, .isLink])
                        .accessibilityIdentifier("\(node.testId)-title")
                } else {
                    Text(title).font(.headline).accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("\(node.testId)-title")
                }
            }
            if let description {
                Text(description).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
            }
        }
    }

    @ViewBuilder
    private func actionRow(_ actions: [String]) -> some View {
        if !actions.isEmpty {
            HStack(spacing: 8) { ForEach(actions, id: \.self) { NodeView(id: $0) } }
        }
    }
}
#endif
