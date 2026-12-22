// The selection of `kn.record-list` on the apple renderer (kn-dev spec p8/26 R1, R6, R7, R29): a
// checkbox column on a wide table, an Edit mode with leading circles on a compact list, the bulk
// bar, the one confirmation, the job's progress and result panel and the Export menu. The core owns
// the selection, the limits, the job and its results and writes every text; these views draw
// `render-models/kn.record-list.v1` (`selection`, row `selected` and `title`, `bar`, `bulkConfirm`,
// `bulkJob`, `export`) and send `select`, `selectPage`, `selectAllMatching`, `clearSelection`,
// `barAction`, `confirmBulk`, `cancelBulk`, `cancelJob`, `moreFailures`, `downloadResults`,
// `retryFailed`, `runForReal`, `dismissJob` and `export`. No range keys: the Shift+Space and
// Ctrl+A of the web are key mapping, and `selectPage` is the header checkbox.
#if !os(watchOS)
import SwiftUI

/// A row's or the header's checkbox: a square on a table, a circle in compact Edit mode. Its name is
/// the core's `rowLabel` and the row's `title`.
struct SelectionBox: View {
    let checked: Bool
    var mixed = false
    var circle = false
    let label: String
    let identifier: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .foregroundStyle(checked || mixed ? Color.accentColor : Color.secondary)
                .frame(minWidth: 28, minHeight: 28)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityValue(mixed ? "mixed" : checked ? "checked" : "unchecked")
        .accessibilityAddTraits(checked ? [.isSelected] : [])
        .accessibilityIdentifier(identifier)
    }

    var symbol: String {
        if mixed { return circle ? "minus.circle.fill" : "minus.square.fill" }
        if circle { return checked ? "checkmark.circle.fill" : "circle" }
        return checked ? "checkmark.square.fill" : "square"
    }
}

/// The selection's header checkbox state from the core (`checked`, `mixed`, `unchecked`).
struct SelectAllBox: View {
    let selection: JSONValue
    let session: RenderSession
    let node: String
    var circle = false

    var body: some View {
        let state = selection["headerState"]?.string
        SelectionBox(
            checked: state == "checked",
            mixed: state == "mixed",
            circle: circle,
            label: selection["headerLabel"]?.string ?? "",
            identifier: "select-page"
        ) { session.dispatch(node, "selectPage") }
    }
}

/// A row's checkbox.
struct RowSelectionBox: View {
    let row: ListRow
    let selection: JSONValue
    let session: RenderSession
    let node: String
    var circle = false

    var body: some View {
        let title = row.value["title"]?.string ?? ""
        SelectionBox(
            checked: row.value["selected"]?.bool == true,
            circle: circle,
            label: "\(selection["rowLabel"]?.string ?? "") \(title)".trimmingCharacters(in: .whitespaces),
            identifier: "select-row-\(row.at)"
        ) { session.dispatch(node, "select", ["key": .string(row.id)]) }
    }
}

/// The bar, the job's panel, the polite announcement and the Export menu of a list.
struct ListBulk: View {
    let model: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        if model["export"]?.object != nil || model["selection"]?.object != nil {
            VStack(alignment: .leading, spacing: 8) {
                if let menu = model["export"], menu.object != nil {
                    ExportMenu(menu: menu, session: session, node: node)
                }
                if model["bulkJob"]?.object != nil {
                    BulkJobPanel(job: model["bulkJob"] ?? .null, session: session, node: node)
                } else if model["bar"]?.object != nil {
                    BulkBarView(bar: model["bar"] ?? .null, session: session, node: node)
                }
            }
            .modifier(BulkConfirmation(confirm: model["bulkConfirm"], session: session, node: node))
        }
    }
}

struct BulkBarView: View {
    let bar: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        let actions = bar["actions"]?.array ?? []
        let menu = bar["menu"]?.array ?? []
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                // The count is the polite announcement: VoiceOver reads it as it changes.
                Text(bar["countText"]?.string ?? "").font(.subheadline.bold()).accessibilityIdentifier("selection-announce")
                Button(bar["clearLabel"]?.string ?? "") { session.dispatch(node, "clearSelection") }
                    .accessibilityIdentifier("bulk-clear")
                if let all = bar["selectAll"]?["label"]?.string {
                    Button(all) { session.dispatch(node, "selectAllMatching") }.accessibilityIdentifier("bulk-select-all")
                }
                Spacer()
                ForEach(actions.indices, id: \.self) { index in
                    let key = actions[index]["key"]?.string ?? ""
                    Button(actions[index]["label"]?.string ?? "") { session.dispatch(node, "barAction", ["key": .string(key)]) }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("bulk-action-\(key)")
                }
                if !menu.isEmpty {
                    Menu {
                        ForEach(menu.indices, id: \.self) { index in
                            let key = menu[index]["key"]?.string ?? ""
                            Button(menu[index]["label"]?.string ?? "") { session.dispatch(node, "barAction", ["key": .string(key)]) }
                                .accessibilityIdentifier("bulk-action-\(key)")
                        }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                    .accessibilityLabel(bar["menuLabel"]?.string ?? "")
                    .accessibilityIdentifier("bulk-menu")
                }
            }
            if let notice = bar["notice"]?.string {
                Text(notice).font(.callout).foregroundStyle(.red).accessibilityIdentifier("bulk-notice")
            }
        }
        .padding(10)
        .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(bar["label"]?.string ?? "")
        .accessibilityIdentifier("bulk-bar")
    }
}

/// The one confirmation of a selection action: the core's title, message, first titles, `more`,
/// Check first (`confirmBulk {dryRun: true}`), Run (`confirmBulk`) and Cancel (`cancelBulk`).
struct BulkConfirmation: ViewModifier {
    let confirm: JSONValue?
    let session: RenderSession
    let node: String

    func body(content: Content) -> some View {
        let open = confirm?.object != nil
        content.alert(
            confirm?["title"]?.string ?? "",
            isPresented: Binding(get: { open }, set: { if !$0, open { session.dispatch(node, "cancelBulk") } })
        ) {
            Button(confirm?["confirmLabel"]?.string ?? "") { session.dispatch(node, "confirmBulk", .object([:])) }
                .disabled(confirm?["busy"]?.bool == true)
                .accessibilityIdentifier("bulk-confirm-run")
            if let check = confirm?["check"]?["label"]?.string {
                Button(check) { session.dispatch(node, "confirmBulk", ["dryRun": .bool(true)]) }
                    .disabled(confirm?["busy"]?.bool == true)
                    .accessibilityIdentifier("bulk-check")
            }
            Button(confirm?["cancelLabel"]?.string ?? "", role: .cancel) { session.dispatch(node, "cancelBulk") }
                .accessibilityIdentifier("bulk-cancel")
        } message: {
            let titles = (confirm?["titles"]?.array ?? []).compactMap(\.string)
            Text(
                ([confirm?["message"]?.string] + titles.map { Optional("• " + $0) } + [confirm?["more"]?.string, confirm?["error"]?["detail"]?.string])
                    .compactMap { $0 }.joined(separator: "\n")
            )
        }
    }
}

/// The job's progress and result panel, in place of the bar.
struct BulkJobPanel: View {
    let job: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(job["outcome"]?.string ?? "").font(.subheadline.bold())
                if let text = job["text"]?.string { Text(text).foregroundStyle(.secondary) }
                Spacer()
                if let cancel = job["cancel"], cancel.object != nil {
                    Button(cancel["label"]?.string ?? "") { session.dispatch(node, "cancelJob") }
                        .disabled(cancel["busy"]?.bool == true)
                        .accessibilityIdentifier("bulk-job-cancel")
                }
                if let run = job["runForReal"]?["label"]?.string {
                    Button(run) { session.dispatch(node, "runForReal") }.accessibilityIdentifier("bulk-job-run-for-real")
                }
                if let retry = job["retry"]?["label"]?.string {
                    Button(retry) { session.dispatch(node, "retryFailed") }.accessibilityIdentifier("bulk-job-retry")
                }
                if let download = job["download"]?["label"]?.string {
                    Button(download) { session.dispatch(node, "downloadResults") }.accessibilityIdentifier("bulk-job-download")
                }
                if job["final"]?.bool == true {
                    Button(job["dismissLabel"]?.string ?? "") { session.dispatch(node, "dismissJob") }
                        .accessibilityIdentifier("bulk-job-dismiss")
                }
            }
            ProgressView(value: job["percent"]?.number ?? 0, total: 100)
                .accessibilityLabel(job["label"]?.string ?? "")
            if let narrowed = job["narrowed"]?.string {
                Text(narrowed).font(.caption).foregroundStyle(.secondary)
            }
            if let failures = job["failures"], failures.object != nil {
                VStack(alignment: .leading, spacing: 2) {
                    Text(failures["title"]?.string ?? "").font(.subheadline.bold()).accessibilityAddTraits(.isHeader)
                    if failures["status"]?.string == "loading" { Text(failures["loadingText"]?.string ?? "").foregroundStyle(.secondary) }
                    if failures["status"]?.string == "error" { Text(failures["errorText"]?.string ?? "").foregroundStyle(.red) }
                    ForEach(failures["rows"]?.array ?? [], id: \.self) { row in
                        HStack {
                            Text(row["title"]?.string ?? "").bold()
                            Text(row["message"]?.string ?? "").foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("bulk-failure-\(row["key"]?.string ?? "")")
                    }
                    if let more = failures["more"]?["label"]?.string {
                        Button(more) { session.dispatch(node, "moreFailures") }.accessibilityIdentifier("bulk-more-failures")
                    }
                }
                .accessibilityIdentifier("bulk-job-failures")
            }
        }
        .padding(10)
        .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(job["label"]?.string ?? "")
        .accessibilityIdentifier("bulk-job")
    }
}

/// The toolbar's Export menu: the view or the selected rows, as CSV or JSON (`export {scope, format}`).
struct ExportMenu: View {
    let menu: JSONValue
    let session: RenderSession
    let node: String

    var body: some View {
        let inert = menu["disabled"]?.object != nil
        Menu {
            ForEach(menu["items"]?.array ?? [], id: \.self) { item in
                let scope = item["key"]?.string ?? ""
                ForEach(menu["formats"]?.array ?? [], id: \.self) { format in
                    let value = format["value"]?.string ?? ""
                    Button("\(item["label"]?.string ?? "") · \(format["label"]?.string ?? "")") {
                        session.dispatch(node, "export", ["scope": .string(scope), "format": .string(value)])
                    }
                    .disabled(item["disabled"]?.object != nil)
                    .accessibilityIdentifier("export-\(scope)-\(value)")
                }
            }
        } label: {
            Label(menu["label"]?.string ?? "", systemImage: "square.and.arrow.down")
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .opacity(inert ? 0.5 : 1)
        .accessibilityIdentifier("export-menu")
        if let notice = menu["notice"]?.string {
            Text(notice).font(.caption).foregroundStyle(.secondary).accessibilityIdentifier("export-notice")
        }
    }
}
#endif
