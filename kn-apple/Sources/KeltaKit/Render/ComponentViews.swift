// The SwiftUI views of the keys the apple renderer claims (kn-dev spec p8/02 R14, R16): each
// draws the node's resolved props, model and slots, and sends its events; none decides anything
// (R8). The layout keys follow the theme scale's spacing; text styles grow with Dynamic Type.
import SwiftUI

/// One key's view: how it draws a node, and whether it is an accessibility container.
public struct NodeViewEntry: Sendable {
    let draw: @MainActor @Sendable (NodeRecord, RenderSession) -> AnyView
    let container: Bool
}

enum ComponentViews {
    static func spacing(_ gap: Double?) -> CGFloat {
        // `kn.stack`'s gap steps (1, 2, 3, 4, 6) on a 4-point unit.
        CGFloat((gap ?? 3) * 4)
    }

    // The watch has its own table (`WatchViews`, spec p8/02 W2): most of these views are not on watchOS.
    #if !os(watchOS)
    static let table: [String: NodeViewEntry] = [
        "kn.page": entry { node, _ in
            VStack(alignment: .leading, spacing: 16) { Slot(node: node) }
                .frame(maxWidth: .infinity, alignment: .leading)
        },
        "kn.page-header": entry { node, _ in
            VStack(alignment: .leading, spacing: 4) {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline) {
                        title(node)
                        Spacer()
                        HStack { Slot(node: node, name: "actions") }
                    }
                    VStack(alignment: .leading) {
                        title(node)
                        HStack { Slot(node: node, name: "actions") }
                    }
                }
                Slot(node: node, name: "description").foregroundStyle(.secondary)
            }
        },
        "kn.section": entry { node, _ in
            VStack(alignment: .leading, spacing: 8) {
                if node.props["title"]?.string != nil || !node.children("actions").isEmpty {
                    HStack {
                        if let title = node.props["title"]?.string {
                            Text(title).font(.headline).accessibilityAddTraits(.isHeader)
                        }
                        Spacer()
                        Slot(node: node, name: "actions")
                    }
                }
                Slot(node: node)
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
        },
        "kn.stack": entry { node, _ in
            let gap = spacing(node.props["gap"]?.number)
            if node.props["direction"]?.string == "row" {
                // A row that does not fit wraps to a column, so text never truncates (R33).
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top, spacing: gap) { Slot(node: node) }
                    VStack(alignment: .leading, spacing: gap) { Slot(node: node) }
                }
            } else {
                VStack(alignment: .leading, spacing: gap) { Slot(node: node) }
            }
        },
        "kn.grid": entry { node, session in GridNode(node: node, session: session) },
        // Kn-dev spec p8/14 R12: an icon of the set, decorative without a label, in a tone's colour.
        "kn.icon": entry { node, _ in
            IconView(name: node.props["name"]?.string, label: node.props["label"]?.string,
                     size: IconSizes.points(node.props["size"]?.string))
                .foregroundStyle(DisplayParts.Tone(rawValue: node.props["tone"]?.string ?? "")?.token.map { AnyShapeStyle(ThemeColor($0)) }
                                 ?? AnyShapeStyle(.primary))
        },
        // A tone badge (ops/ui-ledger R5): its icon in place of the dot, never colour alone.
        "kn.badge": entry { node, _ in
            ToneBadge(badge: DisplayParts.Badge(
                text: node.props["label"]?.string ?? "",
                tone: DisplayParts.Tone(rawValue: node.props["tone"]?.string ?? "") ?? .neutral,
                color: nil,
                icon: node.props["icon"]?.string))
        },
        "kn.empty-state": entry { node, _ in
            VStack(spacing: 8) {
                if let icon = node.props["icon"]?.string { IconView(name: icon, size: 34).foregroundStyle(.secondary) }
                Text(node.props["title"]?.string ?? "").font(.headline)
                if let description = node.props["description"]?.string {
                    Text(description).foregroundStyle(.secondary).multilineTextAlignment(.center)
                }
                Slot(node: node, name: "action")
            }
            .frame(maxWidth: .infinity)
            .padding(24)
        },
        "kn.button": NodeViewEntry(draw: { node, session in
            AnyView(NodeButton(node: node, session: session))
        }, container: false),
        "kn.text-input": entry { node, session in TextInputNode(node: node, session: session) },
        "kn.choice-input": entry { node, session in ChoiceInputNode(node: node, session: session) },
        "kn.record-input": entry { node, session in RecordInputNode(node: node, session: session) },
        "kn.tree": entry { node, session in TreeNode(node: node, session: session) },
        "kn.menu-tree": entry { node, session in MenuTreeNode(node: node, session: session) },
        "kn.interval-tree": entry { node, session in IntervalTreeNode(node: node, session: session) },
        "kn.chart": entry { node, session in ChartNode(node: node, session: session) },
        // Kn-dev spec p11/04 R33: the author's own words, as rich text is drawn elsewhere. A document
        // the core refused is not in the model, and nothing is drawn.
        "kn.text": entry { node, _ in
            if let document = node.model?["document"], document.object != nil { RichTextView(document: document) }
        },
        "kn.date-range-input": entry { node, session in DateRangeNode(node: node, session: session) },
        "kn.html-document": entry { node, session in HtmlDocumentNode(node: node, session: session) },
        "kn.action-button": entry { node, session in ActionButtonNode(node: node, session: session) },
        "kn.favorite-toggle": entry { node, session in FavoriteToggleNode(node: node, session: session) },
        "kn.module-route-button": entry { node, session in ModuleRouteButtonNode(node: node, session: session) },
        "kn.upload-button": entry { node, session in UploadButtonNode(node: node, session: session) },
        "kn.record-list": entry { node, session in RecordListNode(node: node, session: session) },
        "kn.data-table": entry { node, session in DataTableNode(node: node, session: session) },
        "kn.stat": entry { node, session in StatNode(node: node, session: session) },
        // Kn-dev spec p2/44's layout and progress controls (LayoutViews, ProgressViews).
        "kn.tabs": entry { node, session in TabsNode(node: node, session: session) },
        "kn.tab": entry { node, _ in TabNode(node: node) },
        "kn.accordion": entry { node, _ in AccordionNode(node: node) },
        "kn.accordion-item": entry { node, session in AccordionItemNode(node: node, session: session) },
        "kn.card": entry { node, session in CardNode(node: node, session: session) },
        "kn.stage-path": entry { node, session in StagePathNode(node: node, session: session) },
        "kn.timeline": entry { node, session in TimelineNode(node: node, session: session) },
        // Kn-dev spec p8/27: Home's sections (HomeViews).
        "kn.inbox": entry { node, session in InboxNode(node: node, session: session) },
        "kn.recent-items": entry { node, session in
            LinkListNode(node: node, session: session, testId: "recent-items-block", emptyId: "recent-empty", fallbackIcon: "file")
        },
        "kn.favorites": entry { node, session in
            LinkListNode(node: node, session: session, testId: "favorites-block", emptyId: "favorites-empty", fallbackIcon: "star")
        },
        // Kn-dev spec p8/28: the record drawer (its dialog frame is NodeView's DialogNode).
        "kn.drawer": entry { node, _ in DrawerNode(node: node) },
        // Kn-dev spec p2/45 R37–R40 and p8/30: the list beside its record, and the queue's steps.
        "kn.split-view": entry { node, session in SplitViewNode(node: node, session: session) },
        "kn.record-pager": entry { node, session in RecordPagerNode(node: node, session: session) },
        // Kn-dev spec p8/29: the related record's card or chip with its peek (PeekViews).
        "kn.related-record": entry { node, session in RelatedRecordNode(node: node, session: session) },
        "kn.record-composer": entry { node, session in RecordComposerNode(node: node, session: session) },
        "kn.record-detail": entry { node, session in RecordDetailNode(node: node, session: session) },
        "kn.record-header": entry { node, session in RecordHeaderNode(node: node, session: session) },
        "kn.record-section": entry { node, session in RecordSectionNode(node: node, session: session) },
        "kn.record-field": entry { node, session in RecordFieldNode(node: node, session: session) },
        "kn.record-control": entry { node, session in RecordControlNode(node: node, session: session) },
        "kn.record-form": entry { node, session in RecordFormNode(node: node, session: session) },
        "kn.related-list": entry { node, session in
            RelatedListView(model: node.model ?? .null, session: session,
                            page: { session.dispatch(node.id, "page", ["number": .number(Double($0))]) },
                            retry: { session.dispatch(node.id, "retry") }, node: node.id)
        },
        // Kn-dev spec p11/02 R34-R40: a saved report's page and its pivot (ReportViews, PivotViews).
        "kn.pivot": entry { node, session in PivotNode(node: node, session: session) },
        // Kn-dev spec p11/03 R40: the library's question (ReportAskViews).
        "kn.report-ask": entry { node, session in ReportAskNode(node: node, session: session) },
        // Kn-dev spec p11/07 R23: reports in other places (ReportPlaceViews).
        "kn.home-reports": entry { node, session in HomeReportsNode(node: node, session: session) },
        "kn.record-reports": entry { node, session in RecordReportsNode(node: node, session: session) },
        "kn.report": entry { node, session in ReportNode(node: node, session: session) },
        "kn.report-page": entry { node, session in ReportPageNode(node: node, session: session) },
        "kn.tag-input": entry { node, session in TagInputNode(node: node, session: session) },
        "kn.property-list": entry { node, session in
            PropertyList(node: node, copy: session.copy)
        },
        // The table family: a table is a column of rows; a row lays its cells side by side, and
        // stacks them when they do not fit.
        "kn.table": entry { node, _ in
            VStack(alignment: .leading, spacing: 0) { Slot(node: node) }
        },
        "kn.table-head": entry { node, _ in
            VStack(alignment: .leading, spacing: 0) { Slot(node: node) }.font(.subheadline.weight(.semibold))
        },
        "kn.table-body": entry { node, _ in
            VStack(alignment: .leading, spacing: 0) { Slot(node: node) }
        },
        "kn.table-row": entry { node, _ in
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 12) { Slot(node: node) }
                VStack(alignment: .leading, spacing: 4) { Slot(node: node) }
            }
            .padding(.vertical, 8)
            .overlay(alignment: .bottom) { Divider() }
        },
        "kn.table-cell": entry { node, _ in
            HStack(spacing: 4) { Slot(node: node) }.frame(maxWidth: .infinity, alignment: .leading)
        },
        "kn.table-header-cell": entry { node, _ in
            HStack(spacing: 4) { Slot(node: node) }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
        },
    ]
    #endif

    /// The children a node's view draws, in slot order: every slot of a layout key; for a
    /// record key only what its model shows (the shown tab, an open section, a ready form).
    static func shown(_ node: NodeRecord) -> [String] {
        let model = node.model
        let all = node.slots.keys.sorted().flatMap { node.children($0) }
        switch node.key {
        case "kn.record-detail":
            guard model?["status"]?.string == "ready" else { return [] }
            var out = node.children("header") + node.children("actions")
            let groups = model?["groups"]?.array ?? []
            let tab = model?["tab"]?.string
            if let tab, node.children("tabs").contains(tab) {
                out.append(tab)
            } else if tab == nil || tab == groups.first?["name"]?.string || groups.isEmpty {
                out += node.children("body")
                out += (model?["relatedGroups"]?.array ?? []).compactMap(\.string)
            }
            out += node.children("footer")
            if model?["rail"]?.bool == true { out += node.children("rail") }
            return out
        #if !os(watchOS)
        case "kn.tabs":
            // Only the selected tab's panel (p2/44 R11).
            return TabsModel.shownPanels(node)
        #endif
        case "kn.report-page":
            // At compact the inputs are in the sheet; a page with no parameters has none.
            // A draft with no report yet has a line in the body's place (kn-dev spec p11/03 R41).
            let body = model?["draft"]?["empty"]?.string == nil ? node.children() : []
            return (model?["compact"]?.bool == true ? [] : node.children("parameters")) + body
        case "kn.tab":
            return model == nil || model?["selected"]?.bool == true ? node.children() : []
        case "kn.record-form":
            return model?["status"]?.string == "ready" ? node.children("sections") + node.children("lines") : []
        case "kn.record-section":
            guard model?["shows"]?.bool == true, model?["collapsed"]?.bool != true else { return [] }
            if !(model?["groupTabs"]?.array ?? []).isEmpty { return model?["groupTab"]?.string.map { [$0] } ?? [] }
            return node.children()
        default:
            return all
        }
    }

    static func entry<V: View>(@ViewBuilder _ draw: @escaping @MainActor @Sendable (NodeRecord, RenderSession) -> V) -> NodeViewEntry {
        NodeViewEntry(draw: { AnyView(draw($0, $1)) }, container: true)
    }

    @MainActor
    static func title(_ node: NodeRecord) -> some View {
        Text(node.props["title"]?.string ?? "")
            .font(.title2.weight(.semibold))
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier(node.props["titleTestId"]?.string ?? "\(node.testId)-title")
    }
}

/// `kn.button`: the core's variant, its disabled and busy state, and `click`.
struct NodeButton: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let variant = node.props["variant"]?.string ?? "primary"
        let disabled = node.props["disabled"]?.bool == true || node.busy
        let button = Button {
            if node.events.contains("click") { session.dispatch(node.id, "click") }
        } label: {
            HStack(spacing: 6) {
                // Hidden, or macOS folds it into the button as a value and drops the button trait.
                if node.busy { ProgressView().controlSize(.small).accessibilityHidden(true) }
                Slot(node: node)
            }
        }
        .disabled(disabled)
        .controlSize(node.props["size"]?.string == "sm" ? .small : .regular)
        .accessibilityIdentifier(node.testId)
        Group {
            switch variant {
            case "secondary": button.buttonStyle(.bordered)
            case "ghost": button.buttonStyle(.borderless)
            case "link":
                #if os(macOS)
                button.buttonStyle(.link)
                #else
                button.buttonStyle(.borderless)
                #endif
            case "danger": button.buttonStyle(.borderedProminent).tint(.red)
            default: button.buttonStyle(.borderedProminent)
            }
        }
        .modifier(OptionalLabel(label: node.a11y["label"]?.string, value: nil))
    }
}

/// `kn.property-list`: the model's pairs, as the core sorted and wrote them.
struct PropertyList: View {
    let node: NodeRecord
    let copy: RendererCopy

    var body: some View {
        let pairs = node.model?["pairs"]?.array ?? []
        VStack(alignment: .leading, spacing: 6) {
            if let title = node.props["title"]?.string {
                Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            }
            if pairs.isEmpty {
                Text(copy.text("blocks.propertyList.empty")).foregroundStyle(.secondary)
                    .accessibilityIdentifier("\(node.testId)-empty")
            }
            ForEach(Array(pairs.enumerated()), id: \.offset) { index, pair in
                let name = pair["name"]?.string ?? ""
                let value = pair["value"]?.string ?? ""
                // One element per pair: the value, labelled by its name.
                let valueText = Text(value).selectableText()
                    .accessibilityLabel(name)
                    .accessibilityValue(value)
                    .accessibilityIdentifier("\(node.testId)-pair-\(index)")
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(name).foregroundStyle(.secondary).accessibilityHidden(true)
                        Spacer()
                        valueText
                    }
                    VStack(alignment: .leading) {
                        Text(name).foregroundStyle(.secondary).accessibilityHidden(true)
                        valueText
                    }
                }
            }
        }
    }
}

extension Text {
    /// Selectable where the platform selects text (not watchOS).
    func selectableText() -> some View {
        #if os(watchOS)
        self
        #else
        textSelection(.enabled)
        #endif
    }
}

