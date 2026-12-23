#if !os(watchOS)
// Moving a record (kn-dev spec p8/31) as the board, the calendar and the timeline share it: the
// events a drop sends, the note, the announced refusal, the Undo bar, the "Move…" dialog and the
// focus that returns when it closes. The core decides what is movable, what is written and every
// message; this file only maps a pointer to `to`.
import SwiftUI

extension EnvironmentValues {
    /// The route column's size class (R37). A record is dragged at medium and expanded only (R21).
    @Entry var columnSizeClass: ContainerSizeClass = .expanded
    /// The record whose "Move…" dialog just closed: it takes accessibility focus again (R9).
    @Entry var movedRecord: String?
}

/// What a gesture or a menu item sends.
@MainActor
enum DragMove {
    /// A card dropped on a board lane, or its "Move to" item (`lane` null is the empty lane).
    static func lane(_ key: String, _ lane: JSONValue, session: RenderSession, node: String) {
        session.dispatch(node, "move", ["key": .string(key), "to": ["lane": lane]])
    }

    /// A chip dropped on a day of the month grid.
    static func day(_ key: String, _ day: String, session: RenderSession, node: String) {
        session.dispatch(node, "move", ["key": .string(key), "to": ["day": .string(day)]])
    }

    static func open(_ key: String, session: RenderSession, node: String) {
        session.dispatch(node, "moveOpen", ["key": .string(key)])
    }

    /// Less sideways travel than this is a drop on a lane only: the time does not change.
    static let slack: CGFloat = 8

    /// A timeline bar dragged by its handle. `at` is the new start as a fraction of the axis and is
    /// left out when the horizontal place did not change; `lane` is left out when the bar stayed in
    /// its lane. Nil (nothing is sent) for a drop outside every lane or one that changes neither.
    static func timeline(row: JSONValue, travel: CGFloat, axis: CGFloat, over: JSONValue?) -> JSONValue? {
        guard let key = row["key"]?.string, let lane = over, axis > 0 else { return nil }
        var to: [String: JSONValue] = [:]
        if lane != (row["lane"] ?? .null) { to["lane"] = lane }
        // A clipped bar's drawn edge is not its start, so only its lane can be dragged.
        if row["clipped"]?.bool != true, abs(travel) >= slack {
            to["at"] = .number(min(1, max(0, (row["left"]?.number ?? 0) / 100 + Double(travel / axis))))
        }
        return to.isEmpty ? nil : ["key": .string(key), "to": .object(to)]
    }
}

/// The handle or card lifts only where the record is movable, at medium and expanded sizes.
struct DraggableRecord: ViewModifier {
    let key: String
    let movable: Bool
    @Environment(\.columnSizeClass) private var size

    func body(content: Content) -> some View {
        if movable, size != .compact {
            content.draggable(key)
        } else {
            content
        }
    }
}

/// A board lane or a calendar day taking a dropped record.
struct RecordDrop: ViewModifier {
    let drop: @MainActor (String) -> Void
    @Environment(\.columnSizeClass) private var size
    @State private var targeted = false

    func body(content: Content) -> some View {
        if size != .compact {
            content
                .contentShape(Rectangle())
                .dropDestination(for: String.self) { keys, _ in
                    guard let key = keys.first else { return false }
                    drop(key)
                    return true
                } isTargeted: { targeted = $0 }
                .overlay { RoundedRectangle(cornerRadius: 8).strokeBorder(.tint, lineWidth: targeted ? 2 : 0).allowsHitTesting(false) }
        } else {
            content
        }
    }
}

/// The item whose dialog closed takes focus again, wherever the move drew it.
struct MoveFocus: ViewModifier {
    let key: String
    @Environment(\.movedRecord) private var moved
    @AccessibilityFocusState private var focused: Bool

    func body(content: Content) -> some View {
        content
            .accessibilityFocused($focused)
            .onAppear { if moved == key { focused = true } }
            .onChange(of: moved) { _, now in if now == key { focused = true } }
    }
}

/// Around a surface that moves records: the lifecycle note and the truncated lanes, the refused
/// move's alert (announced at once), the surface, the Undo bar and the "Move…" dialog.
struct MoveChrome: ViewModifier {
    let model: JSONValue
    /// `moveError` on a record list, `error` on a timeline.
    let errorKey: String
    let session: RenderSession
    let node: String
    @State private var moved: String?

    private var error: String? { model[errorKey]?.string }
    private var moving: JSONValue? { model["moving"]?.object == nil ? nil : model["moving"] }

    func body(content: Content) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let note = model["note"]?.string {
                Text(note).font(.callout).foregroundStyle(.secondary).accessibilityIdentifier("move-note")
            }
            if let truncated = model["lanesTruncated"]?.string {
                Text(truncated).font(.callout).foregroundStyle(.secondary).accessibilityIdentifier("lanes-truncated")
            }
            if let error {
                HStack(alignment: .firstTextBaseline) {
                    Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                        .accessibilityIdentifier("move-error")
                    Button { session.dispatch(node, "dismissMoveError") } label: {
                        Image(systemName: "xmark").frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(session.copy.text("blocks.move.dismiss"))
                    .accessibilityIdentifier("move-error-dismiss")
                }
            }
            content.environment(\.movedRecord, moved)
            if let undo = model["undo"], undo.object != nil { bar(undo) }
        }
        .onChange(of: error, initial: true) { _, now in announce(now, .high) }
        .onChange(of: model["undo"]?["text"]?.string) { _, now in announce(now, .default) }
        .onChange(of: moving?["key"]?.string) { was, now in moved = now == nil ? was : nil }
        .sheet(isPresented: Binding(
            get: { moving != nil },
            set: { if !$0, moving != nil { session.dispatch(node, "moveCancel") } }
        )) {
            if let moving { MoveDialog(moving: moving, session: session, node: node) }
        }
    }

    private func bar(_ undo: JSONValue) -> some View {
        HStack(spacing: 12) {
            Text(undo["text"]?.string ?? "")
            Spacer(minLength: 0)
            Button { session.dispatch(node, "undoMove") } label: {
                Text(undo["label"]?.string ?? "").frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityIdentifier("move-undo")
            Button { session.dispatch(node, "dismissUndo") } label: {
                Image(systemName: "xmark").frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityLabel(undo["dismissLabel"]?.string ?? "")
            .accessibilityIdentifier("move-undo-dismiss")
        }
        .buttonStyle(.borderless)
        .padding(.horizontal, 12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("move-undo-bar")
    }

    private func announce(_ text: String?, _ priority: AttributeScopes.AccessibilityAttributes.AnnouncementPriorityAttribute.AnnouncementPriority) {
        guard let text else { return }
        var message = AttributedString(text)
        message.accessibilitySpeechAnnouncementPriority = priority
        AccessibilityNotification.Announcement(message).post()
    }
}

/// The "Move…" dialog: the record form's controls for the fields a move writes (R9).
struct MoveDialog: View {
    let moving: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        let controls = moving["controls"]?.array ?? []
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(controls.indices, id: \.self) { index in
                        FieldControl(control: controls[index], copy: session.copy) { name, payload in
                            session.dispatch(node, Self.event(name), payload)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding()
            }
            .navigationTitle(moving["title"]?.string ?? "")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(moving["cancelLabel"]?.string ?? "") { session.dispatch(node, "moveCancel") }
                        .accessibilityIdentifier("move-cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(moving["confirmLabel"]?.string ?? "") { session.dispatch(node, "moveConfirm") }
                        .accessibilityIdentifier("move-confirm")
                }
            }
        }
        .environment(\.renderSession, session)
        .frame(minWidth: 320, minHeight: 320)
        .accessibilityIdentifier("move-dialog")
    }

    /// A control's event as the dialog's: `change` is `moveChange`, `search` is `moveSearch`.
    static func event(_ control: String) -> String {
        control == "search" ? "moveSearch" : "moveChange"
    }
}

/// The timeline with `move` (R16–R21): a lane per row of the core's, its bars at the core's left,
/// width and track. A movable bar has a handle: a press opens "Move…", a drag (not at compact)
/// moves it. The rest of the bar is the row, which a press selects.
struct TimelineLanes: View {
    let model: JSONValue
    let title: String
    let testId: String
    let session: RenderSession
    let node: String
    @Environment(\.columnSizeClass) private var size
    @State private var width: CGFloat = 0
    @State private var frames: [Int: CGRect] = [:]
    @GestureState private var drag: Drag?

    private struct Drag: Equatable {
        var key: String
        var travel: CGSize
        var y: CGFloat
    }

    static let track: CGFloat = 48
    private nonisolated static let space = "timeline-lanes"

    var body: some View {
        let lanes = model["lanes"]?.array ?? []
        let rows = model["rows"]?.array ?? []
        let ticks = model["ticks"]?.array ?? []
        let side = width * 0.25
        let axis = max(0, width - side)
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 0) {
                Color.clear.frame(width: side, height: 1)
                HStack(spacing: 0) {
                    ForEach(ticks.indices, id: \.self) { index in
                        Text(ticks[index]["text"]?.string ?? "").font(.caption2).foregroundStyle(.secondary).fixedSize()
                        if index < ticks.count - 1 { Spacer(minLength: 0) }
                    }
                }
                .frame(width: axis)
            }
            .accessibilityHidden(true)
            ForEach(lanes.indices, id: \.self) { index in
                lane(lanes[index], at: index, rows: rows, side: side, axis: axis)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .coordinateSpace(.named(Self.space))
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }

    private func lane(_ lane: JSONValue, at index: Int, rows: [JSONValue], side: CGFloat, axis: CGFloat) -> some View {
        let key = lane["key"] ?? .null
        let own = rows.filter { ($0["lane"] ?? .null) == key }
        let targeted = drag.map { frames[index]?.contains(y: $0.y) == true } ?? false
        let dragged = drag.map { drag in own.contains { $0["key"]?.string == drag.key } } ?? false
        return HStack(alignment: .top, spacing: 0) {
            Text(lane["label"]?.string ?? "").font(.headline).padding(.top, 12)
                .frame(width: side, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
            ZStack(alignment: .topLeading) {
                Color.clear
                ForEach(own.indices, id: \.self) { item(own[$0], axis: axis) }
            }
            .frame(width: axis, height: CGFloat(lane["tracks"]?.number ?? 1) * Self.track, alignment: .topLeading)
        }
        .background(targeted ? Color.accentColor.opacity(0.12) : .clear)
        .overlay(alignment: .bottom) { Divider() }
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(Self.space)) } action: { frames[index] = $0 }
        .zIndex(dragged ? 1 : 0)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(testId)-lane-\(key.string ?? "none")")
    }

    /// The lane under a height of the timeline, as its key.
    private func laneKey(at y: CGFloat) -> JSONValue? {
        let lanes = model["lanes"]?.array ?? []
        return lanes.indices.first { frames[$0]?.contains(y: y) == true }.map { lanes[$0]["key"] ?? .null }
    }

    private func item(_ row: JSONValue, axis: CGFloat) -> some View {
        let key = row["key"]?.string ?? ""
        let movable = row["movable"]?.bool == true
        let busy = row["busy"]?.bool == true
        let marker = row["marker"]?.bool == true
        let flag = row["flag"]?.string
        let label = row["detail"]?.string ?? row["label"]?.string ?? ""
        let times = [row["startText"]?.string, row["endText"]?.string].compactMap { $0 }.joined(separator: " – ")
        let bar = axis * CGFloat(row["width"]?.number ?? 0) / 100
        let x = min(axis * CGFloat(row["left"]?.number ?? 0) / 100, max(0, axis - 44))
        let handle: CGFloat = movable ? 44 : 0
        let tint = flag == nil ? Color.accentColor : .orange
        let move = model["moveLabel"]?.string ?? ""
        let travel = drag?.key == key ? drag?.travel ?? .zero : .zero
        return HStack(spacing: 0) {
            if movable {
                grip(row, key: key, label: "\(move) \(label)", axis: axis)
                    .disabled(busy)
            }
            Button { session.dispatch(node, "selectRow", ["key": .string(key)]) } label: {
                VStack(alignment: .leading, spacing: 0) {
                    Text(label).font(.caption.weight(.medium))
                    Text([times, flag].compactMap { $0 }.joined(separator: " · ")).font(.caption2)
                }
                .lineLimit(1)
                .padding(.horizontal, 4)
                .frame(width: max(44, bar - handle), height: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(model["selectable"]?.bool != true)
            .accessibilityLabel([row["detail"]?.string, row["label"]?.string, times.isEmpty ? row["durationText"]?.string : times, flag]
                .compactMap { $0 }.joined(separator: ", "))
            .accessibilityAddTraits(row["selected"]?.bool == true ? .isSelected : [])
            .accessibilityIdentifier("\(testId)-row")
        }
        .background(alignment: .leading) {
            RoundedRectangle(cornerRadius: marker ? 1 : 6)
                .fill(tint.opacity(marker ? 1 : row["selected"]?.bool == true ? 0.4 : 0.2))
                .frame(width: marker ? 4 : max(2, bar))
        }
        .overlay { if busy { ProgressView().controlSize(.small).accessibilityHidden(true) } }
        .opacity(busy ? 0.6 : 1)
        .contextMenu { if movable, !busy { Button(move) { DragMove.open(key, session: session, node: node) } } }
        .offset(x: x + travel.width, y: CGFloat(row["track"]?.number ?? 0) * Self.track + 2 + travel.height)
        .zIndex(drag?.key == key ? 1 : 0)
    }

    @ViewBuilder
    private func grip(_ row: JSONValue, key: String, label: String, axis: CGFloat) -> some View {
        let button = Button { DragMove.open(key, session: session, node: node) } label: {
            Image(systemName: size == .compact ? "ellipsis.circle" : "line.3.horizontal")
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .modifier(MoveFocus(key: key))
        .accessibilityLabel(label)
        .accessibilityIdentifier("\(testId)-move-\(key)")
        if size == .compact {
            button
        } else {
            button.highPriorityGesture(
                DragGesture(minimumDistance: DragMove.slack, coordinateSpace: .named(Self.space))
                    .updating($drag) { value, state, _ in
                        state = Drag(key: key, travel: value.translation, y: value.location.y)
                    }
                    .onEnded { value in
                        if let payload = DragMove.timeline(
                            row: row, travel: value.translation.width, axis: axis, over: laneKey(at: value.location.y)
                        ) {
                            session.dispatch(node, "move", payload)
                        }
                    }
            )
        }
    }
}

private extension CGRect {
    func contains(y: CGFloat) -> Bool { y >= minY && y < maxY }
}
#endif
