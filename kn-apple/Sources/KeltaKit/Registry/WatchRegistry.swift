// The watch renderer's registry (kn-dev spec p8/02 W2, W5): the wrist-fit keys it draws, each
// from the render tree as the apple renderer does (R8: no Swift copy of the core's logic). A key
// enters `WatchViews.table` only with its descriptor's `watch` claim and its render fixture, in
// one PR; `renderer-watch.json` is written from this table by `kn-apple-manifest --renderer watch`.
// It compiles on every Apple platform, so the macOS tests and the manifest tool read it.
import SwiftUI

public enum WatchRegistry {
    /// Every key the watch draws, and where. `kn.action-button` is also a slot's component.
    public static let entries: [RegistryEntry] = WatchViews.table.keys.sorted().map {
        RegistryEntry(key: $0, placements: Set<Placement>([.view]).union(elsewhere[$0] ?? []))
    }

    static let elsewhere: [String: Set<Placement>] = [
        "kn.action-button": [.slot],
    ]

    /// The `ui-menu-items.v1` actions the watch implements. It draws no ui-menus (its home is the
    /// watch views list, W4), so ops/ui-portability R14c does not hold it to every action; these
    /// are the two its own home offers: sign out of the workspace (p8/03 R47) and switch workspace.
    public static let menuActions: [String] = ["shell.sign-out", "shell.switch-workspace"]
}

/// The watch's views: a stack laid out for the wrist, `kn.stat`'s tile, `kn.action-button`.
enum WatchViews {
    static let table: [String: NodeViewEntry] = [
        // A wrist is narrower than any row: a row still lays out side by side when it fits, and
        // stacks otherwise, so text never truncates (R33).
        "kn.stack": ComponentViews.entry { node, _ in
            let gap = CGFloat((node.props["gap"]?.number ?? 2) * 2)
            if node.props["direction"]?.string == "row" {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top, spacing: gap) { Slot(node: node) }
                    VStack(alignment: .leading, spacing: gap) { Slot(node: node) }
                }
            } else {
                VStack(alignment: .leading, spacing: gap) { Slot(node: node) }
            }
        },
        "kn.stat": ComponentViews.entry { node, session in StatNode(node: node, session: session) },
        "kn.action-button": ComponentViews.entry { node, session in ActionButtonNode(node: node, session: session) },
    ]
}
