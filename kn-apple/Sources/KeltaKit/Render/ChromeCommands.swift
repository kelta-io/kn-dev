// The menu bar's commands and the route windows (kn-dev spec p8/02 R39, R41). The focused
// window's chrome publishes what its commands do (refresh, home, back, forward, the n-th app
// menu); the app's `Commands` call them, so the same shortcuts work on a Mac and on an iPad with
// a keyboard. Shortcuts are host mechanisms: no view metadata defines one.
import SwiftUI

/// What the focused window's chrome does for the menu bar.
public struct ChromeCommands {
    public var refresh: () -> Void
    public var home: () -> Void
    public var back: (() -> Void)?
    public var forward: (() -> Void)?
    /// The app menus' titles, in order, and opening the n-th (⌘1–⌘9).
    public var menus: [String]
    public var openMenu: (Int) -> Void
}

extension FocusedValues {
    @Entry public var chromeCommands: ChromeCommands?
}

/// A route in its own window (R41): the workspace, the route and its params. It is the scene's
/// value, so the system restores the window at relaunch.
public struct RouteWindow: Codable, Hashable, Sendable {
    public var workspace: String
    public var route: String
    public var params: [String: String]

    public init(workspace: String, route: String, params: [String: String] = [:]) {
        self.workspace = workspace
        self.route = route
        self.params = params
    }

    /// A model's link (`{route, params}`) in this workspace, or nil when it names no route.
    public init?(workspace: WorkspaceURL, link: JSONValue) {
        guard let route = link["route"]?.string else { return nil }
        self.init(workspace: workspace.description, route: route, params: (link["params"]?.object ?? [:]).compactMapValues(\.string))
    }
}

extension EnvironmentValues {
    /// Opens a model's link in a new window, where the device has windows (R41); nil elsewhere.
    @Entry public var openRouteWindow: (@MainActor (JSONValue) -> Void)?
}

// The watch has no menu bar or keyboard (spec p8/02 W4).
#if !os(watchOS)
/// The menu bar items of R39: View → Refresh ⌘R; Go → Home ⇧⌘H, Back ⌘[, Forward ⌘], each app
/// menu ⌘1–⌘9.
public struct ChromeMenuCommands: Commands {
    @FocusedValue(\.chromeCommands) private var chrome
    let refreshTitle: String
    let goTitle: String
    let homeTitle: String
    let backTitle: String
    let forwardTitle: String

    public init(refresh: String, go: String, home: String, back: String, forward: String) {
        refreshTitle = refresh
        goTitle = go
        homeTitle = home
        backTitle = back
        forwardTitle = forward
    }

    public var body: some Commands {
        CommandGroup(before: .toolbar) {
            Button(refreshTitle) { chrome?.refresh() }
                .keyboardShortcut("r", modifiers: .command)
                .disabled(chrome == nil)
        }
        CommandMenu(goTitle) {
            Button(homeTitle) { chrome?.home() }
                .keyboardShortcut("h", modifiers: [.command, .shift])
                .disabled(chrome == nil)
            Button(backTitle) { chrome?.back?() }
                .keyboardShortcut("[", modifiers: .command)
                .disabled(chrome?.back == nil)
            Button(forwardTitle) { chrome?.forward?() }
                .keyboardShortcut("]", modifiers: .command)
                .disabled(chrome?.forward == nil)
            let menus = Array((chrome?.menus ?? []).prefix(9).enumerated())
            if !menus.isEmpty { Divider() }
            ForEach(menus, id: \.offset) { index, title in
                Button(title) { chrome?.openMenu(index) }
                    .keyboardShortcut(KeyEquivalent(Character(String(index + 1))), modifiers: .command)
            }
        }
    }
}
#endif
