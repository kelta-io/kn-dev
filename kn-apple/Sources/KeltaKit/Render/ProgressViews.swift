// `kn.stage-path` (kn-dev spec p2/44 R25–R31, p3/12 D4) and `kn.timeline` (R32–R36) on SwiftUI.
// The core reads the stages, decides each step's status, whether the caller may move the record and
// sends the one `PATCH` of `move` (`render-models/kn.stage-path.v1`); it sorts, groups by day in
// the user's zone and words a timeline's entries (`timelineEntries`, `kn.timeline.v1`). These
// views draw the models and send `choose {key}`, `move`, `select {key}`, `more` and `$retry` (R8).
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// What a ready `kn.stage-path` model holds, read for the view.
struct StagePathModel: Equatable {
    enum Status: String, Equatable { case complete, current, upcoming, terminal }

    struct Step: Equatable, Identifiable {
        let key: String
        let label: String
        let status: Status
        var id: String { key }
    }

    let steps: [Step]
    let editable: Bool
    let busy: Bool
    let selected: String?
    let moveLabel: String?
    let label: String
    let stepOf: String
    let statusTexts: [Status: String]
    let guidance: String?
    let errors: [String]
    let announcement: String?

    /// The model when it is ready; nil while loading or on its error.
    init?(_ model: JSONValue?) {
        guard model?["status"]?.string == "ready", let model else { return nil }
        steps = (model["steps"]?.array ?? []).compactMap { step in
            guard let key = step["key"]?.string, let status = step["status"]?.string.flatMap(Status.init(rawValue:))
            else { return nil }
            return Step(key: key, label: step["label"]?.string ?? key, status: status)
        }
        editable = model["editable"]?.bool == true
        busy = model["busy"]?.bool == true
        selected = model["selected"]?.string
        moveLabel = model["moveLabel"]?.string
        label = model["label"]?.string ?? ""
        stepOf = model["stepOf"]?.string ?? ""
        var texts: [Status: String] = [:]
        for status in [Status.complete, .current, .upcoming, .terminal] {
            texts[status] = model["statusTexts"]?[status.rawValue]?.string
        }
        statusTexts = texts
        guidance = model["guidance"]?.string
        errors = model["errors"]?.array?.compactMap(\.string) ?? []
        announcement = model["announcement"]?.string
    }

    /// A step's spoken label: its name, then the core's word for its status.
    func accessibilityLabel(_ step: Step) -> String {
        [step.label, statusTexts[step.status]].compactMap { $0 }.joined(separator: ", ")
    }

    /// Whether a terminal step starts a new group after the path (the web's gap).
    func startsTerminalGroup(_ index: Int) -> Bool {
        index > 0 && steps[index].status == .terminal && steps[index - 1].status != .terminal
    }
}

/// `kn.stage-path`: the steps in a row (a count and a chooser when compact), the guidance, the move
/// button and its errors; a move with `confirm` asks first.
struct StagePathNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var size: ContainerSizeClass = .compact
    @State private var listOpen = false
    @State private var confirming = false

    var body: some View {
        Group {
            switch node.model?["status"]?.string {
            case "ready":
                if let model = StagePathModel(node.model) { ready(model) }
            case "error":
                ErrorNotice(testId: "\(node.testId)-error", title: node.model?["errorText"]?.string ?? session.copy.text("blocks.error.title"),
                            retry: { session.dispatch(node.id, "$retry") }, copy: session.copy)
            default:
                ProgressView().frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityLabel(session.copy.text("blocks.view.loading"))
                    .accessibilityIdentifier("\(node.testId)-loading")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onContainerSizeClassChange { size = $0 }
        .onChange(of: node.model?["announcement"]?.string) { _, text in
            if let text, !text.isEmpty { AccessibilityNotification.Announcement(text).post() }
        }
    }

    @ViewBuilder
    private func ready(_ model: StagePathModel) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Group {
                if size == .compact {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text(model.stepOf).font(.subheadline).accessibilityIdentifier("\(node.testId)-step-of")
                            Spacer()
                            if model.editable {
                                Button(session.copy.text("blocks.stagePath.choose")) { listOpen.toggle() }
                                    .buttonStyle(.bordered).controlSize(.small)
                                    .accessibilityIdentifier("\(node.testId)-choose")
                            }
                        }
                        if listOpen { steps(model, vertical: true) }
                    }
                } else {
                    ScrollView(.horizontal, showsIndicators: false) { steps(model, vertical: false) }
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel(model.label)
            if let guidance = model.guidance {
                Text(guidance).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                    .accessibilityIdentifier("\(node.testId)-guidance")
            }
            if let moveLabel = model.moveLabel {
                Button(moveLabel) {
                    if node.props["confirm"]?.bool == true { confirming = true } else { session.dispatch(node.id, "move") }
                }
                .buttonStyle(.borderedProminent).controlSize(.small)
                .disabled(model.busy)
                .accessibilityIdentifier("\(node.testId)-move")
                .confirmationDialog(moveLabel, isPresented: $confirming, titleVisibility: .visible) {
                    Button(moveLabel) { session.dispatch(node.id, "move") }
                    Button(session.copy.text("blocks.view.cancel"), role: .cancel) {}
                } message: {
                    Text(model.stepOf)
                }
            }
            ForEach(model.errors, id: \.self) { error in
                Text(error).font(.subheadline).foregroundStyle(ThemeColor(.danger))
                    .accessibilityIdentifier("\(node.testId)-move-error")
            }
        }
    }

    @ViewBuilder
    private func steps(_ model: StagePathModel, vertical: Bool) -> some View {
        let layout = vertical ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout(spacing: 4))
        layout {
            ForEach(Array(model.steps.enumerated()), id: \.element.key) { index, step in
                StepChip(step: step, chosen: model.selected == step.key, label: model.accessibilityLabel(step),
                         editable: model.editable, testId: "\(node.testId)-step-\(step.key)") {
                    session.dispatch(node.id, "choose", ["key": .string(step.key)])
                }
                .padding(.leading, model.startsTerminalGroup(index) ? 12 : 0)
            }
        }
    }
}

/// One step: `primary` when current, a light `primary` when complete, `muted` ahead or terminal;
/// the chosen one outlined (ops/ui-ledger's tones). A button when the record can move.
private struct StepChip: View {
    let step: StagePathModel.Step
    let chosen: Bool
    let label: String
    let editable: Bool
    let testId: String
    let choose: () -> Void

    var body: some View {
        let chip = Text(step.label)
            .font(.subheadline)
            .lineLimit(1)
            .padding(.horizontal, 12).padding(.vertical, 6)
            .foregroundStyle(foreground)
            .background(RoundedRectangle(cornerRadius: 4).fill(background))
            .overlay(RoundedRectangle(cornerRadius: 4).stroke(chosen ? AnyShapeStyle(ThemeColor(.primary)) : AnyShapeStyle(.clear), lineWidth: 2))
        Group {
            if editable {
                Button(action: choose) { chip }.buttonStyle(.plain)
                    .accessibilityAddTraits(chosen ? [.isSelected] : [])
            } else {
                chip.accessibilityElement(children: .ignore)
            }
        }
        .accessibilityLabel(label)
        .accessibilityIdentifier(testId)
    }

    private var foreground: AnyShapeStyle {
        switch step.status {
        case .current: AnyShapeStyle(ThemeColor(.primaryFg))
        case .complete: AnyShapeStyle(ThemeColor(.fg))
        case .upcoming, .terminal: AnyShapeStyle(ThemeColor(.mutedFg))
        }
    }

    private var background: AnyShapeStyle {
        switch step.status {
        case .current: AnyShapeStyle(ThemeColor(.primary))
        case .complete: AnyShapeStyle(ThemeColor(.primary).opacity(0.15))
        case .upcoming, .terminal: AnyShapeStyle(ThemeColor(.muted))
        }
    }
}

/// What a `kn.timeline` model holds, read for the view.
struct TimelineModel: Equatable {
    struct Entry: Equatable, Identifiable {
        let key: String
        let title: String?
        let detail: String?
        let actor: String?
        let icon: String?
        let tone: DisplayParts.Tone?
        let timeText: String
        let relative: String?
        let toneLabel: String
        var id: String { key }

        /// The entry spoken as one element: the title, the detail, who, when and the tone's word.
        var accessibilityLabel: String {
            [title, detail, actor, relative ?? timeText, toneLabel].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
        }
    }

    struct Day: Equatable, Identifiable {
        let day: String
        let label: String
        let entries: [Entry]
        var id: String { day }
    }

    enum Shape: Equatable {
        /// `activity`: the record in context's activity (p2/30), which this app does not draw yet.
        case activity
        case pending
        case error
        case ready
    }

    let shape: Shape
    let label: String
    let days: [Day]
    let empty: Bool
    let emptyText: String
    let moreLabel: String
    /// Rows past the shown ones: Show more appears while there are any.
    let remaining: Int
    let selectable: Bool
    let selected: String?

    init(_ model: JSONValue?) {
        if model?["mode"]?.string == "activity" {
            shape = .activity
        } else {
            switch model?["data"]?.string {
            case "ready": shape = .ready
            case "error": shape = .error
            default: shape = .pending
            }
        }
        label = model?["label"]?.string ?? ""
        days = (model?["groups"]?.array ?? []).compactMap { group in
            guard let day = group["day"]?.string else { return nil }
            let entries: [Entry] = (group["entries"]?.array ?? []).compactMap { entry in
                guard let key = entry["key"]?.string else { return nil }
                return Entry(key: key, title: entry["title"]?.string, detail: entry["detail"]?.string, actor: entry["actor"]?.string,
                             icon: entry["icon"]?.string, tone: entry["tone"]?.string.flatMap(DisplayParts.Tone.init(rawValue:)),
                             timeText: entry["timeText"]?.string ?? "", relative: entry["relative"]?.string,
                             toneLabel: entry["toneLabel"]?.string ?? "")
            }
            return Day(day: day, label: group["label"]?.string ?? day, entries: entries)
        }
        empty = model?["empty"]?.bool == true
        emptyText = model?["emptyText"]?.string ?? ""
        moreLabel = model?["moreLabel"]?.string ?? ""
        remaining = Int(model?["more"]?["remaining"]?.number ?? 0)
        selectable = model?["selectable"]?.bool == true
        selected = model?["selected"]?.string
    }
}

/// `kn.timeline`: the days, each with its entries on a rail (none when compact), then Show more.
struct TimelineNode: View {
    let node: NodeRecord
    let session: RenderSession
    @State private var size: ContainerSizeClass = .compact

    var body: some View {
        let model = TimelineModel(node.model)
        Group {
            switch model.shape {
            case .pending:
                ProgressView().frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityLabel(session.copy.text("blocks.view.loading"))
                    .accessibilityIdentifier("\(node.testId)-loading")
            case .error:
                ErrorNotice(testId: "\(node.testId)-error", title: session.copy.text("blocks.error.title"),
                            retry: { session.dispatch(node.id, "$retry") }, copy: session.copy)
            case .activity:
                // The record's activity model is still the web's (spec p8/02's follow-up list).
                Text(session.copy.text("blocks.native.activityUnavailable"))
                    .font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                    .accessibilityIdentifier("\(node.testId)-activity")
            case .ready:
                ready(model)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onContainerSizeClassChange { size = $0 }
    }

    @ViewBuilder
    private func ready(_ model: TimelineModel) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if model.empty {
                Text(model.emptyText).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg))
                    .accessibilityIdentifier("\(node.testId)-empty")
            } else {
                ForEach(model.days) { day in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(day.label).font(.caption.weight(.semibold)).foregroundStyle(ThemeColor(.mutedFg))
                            .accessibilityAddTraits(.isHeader)
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(day.entries) { entry in row(entry, model: model) }
                        }
                        .padding(.leading, size == .compact ? 0 : 12)
                        .overlay(alignment: .leading) {
                            if size != .compact { Rectangle().fill(ThemeColor(.border)).frame(width: 1) }
                        }
                    }
                }
            }
            if model.remaining > 0 {
                Button(model.moreLabel) { session.dispatch(node.id, "more") }
                    .buttonStyle(.bordered).controlSize(.small)
                    .accessibilityIdentifier("\(node.testId)-more")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(model.label)
    }

    @ViewBuilder
    private func row(_ entry: TimelineModel.Entry, model: TimelineModel) -> some View {
        let content = HStack(alignment: .top, spacing: 8) {
            Group {
                if let icon = entry.icon {
                    IconView(name: icon, size: 15)
                } else {
                    Circle().frame(width: 8, height: 8).padding(.top, 5)
                }
            }
            .foregroundStyle(entry.tone?.token.map { AnyShapeStyle(ThemeColor($0)) } ?? AnyShapeStyle(ThemeColor(.mutedFg)))
            .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                if let title = entry.title { Text(title).font(.subheadline.weight(.medium)) }
                if let detail = entry.detail { Text(detail).font(.subheadline).foregroundStyle(ThemeColor(.mutedFg)) }
                HStack(spacing: 4) {
                    if let actor = entry.actor { Text(actor) }
                    Text(entry.relative ?? entry.timeText)
                }
                .font(.caption).foregroundStyle(ThemeColor(.mutedFg))
            }
            Spacer(minLength: 0)
        }
        .contentShape(Rectangle())
        let selected = model.selected == entry.key
        Group {
            if model.selectable {
                Button { session.dispatch(node.id, "select", ["key": .string(entry.key)]) } label: { content }
                    .buttonStyle(.plain)
                    .padding(4)
                    .background(RoundedRectangle(cornerRadius: 4).fill(selected ? AnyShapeStyle(ThemeColor(.accent)) : AnyShapeStyle(.clear)))
                    .accessibilityAddTraits(selected ? [.isSelected] : [])
            } else {
                content.accessibilityElement(children: .ignore)
            }
        }
        .accessibilityLabel(entry.accessibilityLabel)
        .accessibilityIdentifier("\(node.testId)-entry-\(entry.key)")
    }
}
#endif
