// Workspace Home's sections on SwiftUI (kn-dev spec p8/27 R3, R5, R30): `kn.recent-items`,
// `kn.favorites` and `kn.inbox`. The core reads the caller's own setting, personal menu and
// `/api/notifications`, words every text, hides what a read does not return and runs every write;
// these views draw `render-models/kn.recent-items.v1`, `kn.favorites.v1` and `kn.inbox.v1` and
// send `open {key}`, `more`, `markAll` and `$retry`. `hidden` draws nothing, with no error.
// Not on the watch: it draws no Home (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

/// A titled section: the heading, then its body.
private struct HomeSection<Content: View>: View {
    let title: String
    let testId: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.headline).accessibilityAddTraits(.isHeader)
            content
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(testId)
    }
}

/// The loading and failed states both home sections share.
private struct HomeStatus: View {
    let model: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        if model["status"]?.string == "error" {
            VStack(alignment: .leading, spacing: 8) {
                Label(model["errorText"]?.string ?? "", systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                Button(model["retryLabel"]?.string ?? session.copy.text("blocks.view.retry")) {
                    session.dispatch(node, "$retry")
                }
                .buttonStyle(.bordered)
            }
        } else {
            ProgressView()
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityLabel(model["title"]?.string ?? session.copy.text("blocks.view.loading"))
        }
    }
}

/// `kn.recent-items` and `kn.favorites`: one link per item (they share the model's shape).
struct LinkListNode: View {
    let node: NodeRecord
    let session: RenderSession
    let testId: String
    let emptyId: String
    let fallbackIcon: String

    var body: some View {
        let model = node.model ?? .null
        if model["status"]?.string != "hidden" {
            HomeSection(title: model["title"]?.string ?? "", testId: testId) {
                switch model["status"]?.string {
                case "ready":
                    let items = model["items"]?.array ?? []
                    if items.isEmpty {
                        Text(model["emptyText"]?.string ?? "").foregroundStyle(.secondary)
                            .accessibilityIdentifier(emptyId)
                    } else {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            Button {
                                session.dispatch(node.id, "open", ["key": item["key"] ?? .null])
                            } label: {
                                HStack(spacing: 8) {
                                    IconView(name: item["icon"]?.string ?? fallbackIcon)
                                    Text(item["label"]?.string ?? "").frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .contextMenu { NewWindowItem(link: item["link"], session: session) }
                            .accessibilityIdentifier("\(testId)-link")
                        }
                    }
                default:
                    HomeStatus(model: model, session: session, node: node.id)
                }
            }
        }
    }
}

/// `kn.inbox`: the rows (an unread one bold, with a dot and its `unreadLabel` for VoiceOver),
/// Show more or View all, and Mark all read.
struct InboxNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        if model["status"]?.string != "hidden" {
            HomeSection(title: model["title"]?.string ?? "", testId: "inbox-block") {
                switch model["status"]?.string {
                case "ready":
                    ready(model)
                default:
                    HomeStatus(model: model, session: session, node: node.id)
                }
            }
        }
    }

    @ViewBuilder
    private func ready(_ model: JSONValue) -> some View {
        let items = model["items"]?.array ?? []
        if items.isEmpty {
            Text(model["emptyText"]?.string ?? "").foregroundStyle(.secondary).accessibilityIdentifier("inbox-empty")
        } else {
            ForEach(Array(items.enumerated()), id: \.offset) { _, row in
                InboxRow(row: row) { session.dispatch(node.id, "open", ["key": row["key"] ?? .null]) }
            }
        }
        HStack {
            if let more = model["more"], more.object != nil {
                action(more, id: "inbox-more", event: "more")
            }
            if let viewAll = model["viewAll"], let link = viewAll["link"], link.object != nil {
                Button(viewAll["label"]?.string ?? "") { session.follow(link) }
                    .accessibilityIdentifier("inbox-view-all")
            }
            Spacer()
            if let markAll = model["markAll"], markAll.object != nil {
                action(markAll, id: "inbox-mark-all", event: "markAll")
            }
        }
    }

    private func action(_ action: JSONValue, id: String, event: String) -> some View {
        let busy = action["busy"]?.bool == true
        return Button {
            session.dispatch(node.id, event)
        } label: {
            HStack {
                if busy { ProgressView().controlSize(.small).accessibilityHidden(true) }
                Text(action["label"]?.string ?? "")
            }
        }
        .buttonStyle(.bordered)
        .disabled(busy)
        .accessibilityIdentifier(id)
    }
}

/// One notification: never marked by colour alone (bold, a dot, and the spoken `unreadLabel`).
private struct InboxRow: View {
    let row: JSONValue
    let open: () -> Void

    var body: some View {
        let unread = row["unread"]?.bool == true
        Button(action: open) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: unread ? "envelope.badge" : "envelope.open").foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row["title"]?.string ?? "").fontWeight(unread ? .semibold : .regular)
                    if let body = row["body"]?.string {
                        Text(body).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                    }
                    Text(row["createdText"]?.string ?? "").font(.caption).foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if unread {
                    Circle().fill(.tint).frame(width: 8, height: 8).accessibilityHidden(true)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(
            [unread ? row["unreadLabel"]?.string : nil, row["title"]?.string, row["body"]?.string, row["createdText"]?.string]
                .compactMap { $0 }.joined(separator: ", ")
        )
        .accessibilityIdentifier("inbox-open")
    }
}
#endif
