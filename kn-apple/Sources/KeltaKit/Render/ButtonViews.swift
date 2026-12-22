// The action keys of the apple renderer (kn-dev spec p8/02 R14; p2/34 R20; p2/22 → Favorites;
// p4/09; p6/04): `kn.action-button` (a route opened by name), `kn.favorite-toggle`,
// `kn.module-route-button` (a module's route called, confirmed first when the definition asks)
// and `kn.upload-button` (the host's file picker, then the core's presigned upload). The core
// decides what shows and what each press does; these views send `toggle`, `click`, `confirm`,
// `cancel` and `pick`.
import SwiftUI

struct ActionButtonNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let props = node.props
        Button {
            var link: [String: JSONValue] = ["route": props["route"] ?? .null]
            if let params = props["params"], params.object != nil { link["params"] = params }
            session.follow(.object(link))
        } label: {
            if let icon = props["icon"]?.string, let symbol = SymbolName.of(icon) {
                Label(props["label"]?.string ?? "", systemImage: symbol)
            } else {
                Text(props["label"]?.string ?? "")
            }
        }
        .buttonStyle(.bordered)
        .accessibilityIdentifier(props["testId"]?.string ?? "action-button")
    }
}

/// The few icon names a definition uses, as SF Symbols; any other draws no icon.
enum SymbolName {
    static func of(_ icon: String) -> String? {
        [
            "plus": "plus", "pencil": "pencil", "trash": "trash", "star": "star", "globe": "globe",
            "download": "arrow.down.circle", "upload": "arrow.up.circle", "external-link": "arrow.up.right.square",
            "check": "checkmark", "x": "xmark", "refresh-cw": "arrow.clockwise", "settings": "gearshape",
            "mail": "envelope", "file": "doc", "link": "link", "play": "play", "send": "paperplane",
        ][icon]
    }
}

struct FavoriteToggleNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        if model["shown"]?.bool == true {
            let active = model["active"]?.bool == true
            VStack(alignment: .leading, spacing: 2) {
                Button { session.dispatch(node.id, "toggle") } label: {
                    Image(systemName: active ? "star.fill" : "star")
                }
                .buttonStyle(.borderless)
                .disabled(model["status"]?.string != "ready" || model["pending"]?.bool == true)
                .accessibilityLabel(session.copy.text(active ? "blocks.favorite.remove" : "blocks.favorite.add"))
                .accessibilityAddTraits(active ? .isSelected : [])
                .accessibilityIdentifier("favorite-toggle")
                if model["failed"]?.bool == true {
                    Text(session.copy.text("blocks.favorite.failed")).font(.caption).foregroundStyle(.red)
                }
            }
        }
    }
}

struct ModuleRouteButtonNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        if model["shown"]?.bool == true {
            let label = node.props["label"]?.string ?? ""
            let confirm = model["confirm"]
            VStack(alignment: .leading, spacing: 4) {
                Button {
                    session.dispatch(node.id, "click")
                } label: {
                    HStack {
                        if model["busy"]?.bool == true { ProgressView().controlSize(.small).accessibilityHidden(true) }
                        Text(label)
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(model["busy"]?.bool == true)
                .accessibilityIdentifier("module-route-button")
                if let error = model["error"]?.string {
                    Text(error).font(.callout).foregroundStyle(.red).accessibilityIdentifier("module-route-button-error")
                }
            }
            .alert(
                confirm?["title"]?.string ?? label,
                isPresented: Binding(get: { confirm?.object != nil }, set: { if !$0 { session.dispatch(node.id, "cancel") } })
            ) {
                Button(confirm?["confirmLabel"]?.string ?? label) { session.dispatch(node.id, "confirm") }
                Button(session.copy.text("blocks.views.cancel"), role: .cancel) { session.dispatch(node.id, "cancel") }
            } message: {
                Text(confirm?["description"]?.string ?? "")
            }
        }
    }
}

struct UploadButtonNode: View {
    let node: NodeRecord
    let session: RenderSession

    var body: some View {
        let model = node.model ?? .null
        if model["shown"]?.bool == true {
            let id = "\(node.props["testId"]?.string ?? node.testId)-upload"
            let busy = model["busy"]?.bool == true
            VStack(alignment: .leading, spacing: 4) {
                Button {
                    session.dispatch(node.id, "pick")
                } label: {
                    HStack {
                        if busy { ProgressView().controlSize(.small).accessibilityHidden(true) }
                        Text(busy ? session.copy.text("blocks.upload.uploading") : node.props["label"]?.string ?? "")
                    }
                }
                .buttonStyle(.bordered)
                .disabled(busy)
                .accessibilityIdentifier(id)
                if let failure = model["failure"], failure.object != nil {
                    Text(failure["text"]?.string ?? session.copy.text(failure["key"]?.string ?? "blocks.upload.failed"))
                        .font(.callout).foregroundStyle(.red)
                        .accessibilityIdentifier("\(id)-error")
                }
                if let done = model["done"], done.object != nil {
                    Text(done["text"]?.string ?? session.copy.format("blocks.upload.done", ["name": done["name"]?.string ?? ""]))
                        .font(.callout).foregroundStyle(.secondary)
                        .accessibilityIdentifier("\(id)-done")
                }
            }
        }
    }
}
