// The first screen (R57): the workspace URL, then sign-in (kn-dev spec p8/03 R27), then the
// signed-in workspace's chrome (R38) over its core session. Until the workspace's manifest is read
// (or when it cannot be), the signed-in screen holds the user menu's native actions,
// `shell.switch-workspace` and `shell.sign-out`, and the offline banner.
import KeltaKit
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if case let .signedIn(workspace) = model.phase {
            // The chrome brings its own navigation containers.
            SignedInScreen(workspace: workspace)
                .background(ThemeColor(.bg))
        } else {
            signedOut
        }
    }

    private var signedOut: some View {
        NavigationStack {
            Group {
                switch model.phase {
                case .choosing, .checking:
                    WorkspaceScreen()
                case let .signIn(workspace), let .signingIn(workspace):
                    SignInScreen(workspace: workspace)
                case .signedIn:
                    EmptyView()
                }
            }
            .toolbar {
                ToolbarItem(placement: .automatic) {
                    Menu {
                        ThemeModePicker(model: model)
                    } label: {
                        Label("shell.menu.theme", systemImage: "circle.lefthalf.filled")
                    }
                    .accessibilityIdentifier("theme-mode-menu")
                }
            }
        }
        .background(ThemeColor(.bg))
    }
}

struct WorkspaceScreen: View {
    @Environment(AppModel.self) private var model
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        Form {
            Section {
                TextField("shell.native.workspace.url", text: $text, prompt: Text(verbatim: "https://example.com/workspace"))
                    .textContentType(.URL)
                    .autocorrectionDisabled()
                    #if os(iOS)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    #endif
                    .focused($focused)
                    .onSubmit(submit)
                    .accessibilityIdentifier("workspace-url")
                if let problem = model.problem {
                    Text(message(problem))
                        .foregroundStyle(ThemeColor(.danger))
                        .themeText(.sm)
                        .accessibilityIdentifier("workspace-url-error")
                }
            } header: {
                Text("shell.native.workspace.title")
                    .themeText(.lg, role: .heading)
                    .accessibilityAddTraits(.isHeader)
            } footer: {
                Text("shell.native.workspace.hint").themeText(.sm)
            }
            Button(action: submit) {
                if case .checking = model.phase {
                    ProgressView()
                } else {
                    Text("shell.native.workspace.continue")
                }
            }
            .disabled(isChecking || text.isEmpty)
            .accessibilityIdentifier("workspace-continue")
        }
        .formStyle(.grouped)
        .onAppear {
            if text.isEmpty { text = model.lastWorkspace }
            focused = true
        }
    }

    private var isChecking: Bool {
        if case .checking = model.phase { return true }
        return false
    }

    private func submit() {
        Task { await model.choose(text) }
    }

    private func message(_ problem: AppModel.Problem) -> LocalizedStringKey {
        switch problem {
        case .invalidURL: "shell.native.workspace.invalidUrl"
        case .unreachable: "shell.workspace.unavailable"
        case .notAWorkspace: "shell.native.workspace.notAWorkspace"
        case .insecureIssuer: "shell.native.workspace.insecureIssuer"
        case let .signIn(key): LocalizedStringKey(key)
        }
    }
}

struct SignInScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.webAuthenticationSession) private var session
    let workspace: WorkspaceURL

    var body: some View {
        VStack(spacing: 16) {
            Text(verbatim: workspace.description)
                .themeText(.base, role: .mono)
                .accessibilityIdentifier("workspace-chosen")
            if case let .signIn(key) = model.problem {
                Text(LocalizedStringKey(key))
                    .foregroundStyle(ThemeColor(.danger))
                    .themeText(.sm)
                    .multilineTextAlignment(.center)
                    .accessibilityIdentifier("sign-in-error")
            }
            if case .signingIn = model.phase {
                ProgressView().accessibilityIdentifier("sign-in-progress")
            } else {
                Button("shell.native.signIn.button") { start(prompt: .standard) }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("sign-in")
                Button("shell.native.signIn.switchUser") { start(prompt: .login) }
                    .accessibilityIdentifier("sign-in-switch-user")
            }
            Button("shell.native.workspace.change") { model.back() }
                .accessibilityIdentifier("workspace-change")
            #if DEBUG
            DebugFixturePanel()
            #endif
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func start(prompt: SignInPrompt) {
        let browser = SystemBrowser(session: session)
        Task { await model.signIn(browser: browser, prompt: prompt) }
    }
}

/// A signed-in workspace, before the chrome (p8/02 PR 1b): the workspace, the offline banner and
/// the user menu's native actions.
struct SignedInScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(ToastCenter.self) private var toasts
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openWindow) private var openWindow
    @Environment(\.supportsMultipleWindows) private var multipleWindows
    @Environment(\.webAuthenticationSession) private var authSession
    let workspace: WorkspaceURL
    @State private var session: WorkspaceSession?
    /// The switcher's list, read each time the user menu opens (kn-dev spec p9/13 R21, R23).
    @State private var assignments: AssignmentMenu?
    @State private var assignmentsReady = false
    @State private var showsAllPlaces = false

    var body: some View {
        Group {
            if let session, let manifest = session.manifest,
               Compatibility.updateRequired(settings: manifest.settings, appVersion: AppIdentity.current().version)
            {
                // R59: an app older than the server's minimum does nothing else.
                UpdateRequiredScreen()
            } else if let session, session.manifest != nil, assignmentsReady {
                WorkspaceChrome(
                    session: session,
                    homeTitle: String(localized: "shell.native.home"),
                    moreTitle: String(localized: "shell.native.more")
                ) { userMenu }
                // Density changes list rows only on touch (R30).
                .environment(\.defaultMinListRowHeight, session.density.rowHeight)
                .environment(\.openRouteWindow, routeWindow)
                #if DEBUG
                .safeAreaInset(edge: .bottom, spacing: 0) { DebugWorkspaceRequests() }
                #endif
            } else {
                NavigationStack { panel.toolbar { ToolbarItem(placement: .automatic) { userMenu } } }
            }
        }
        .overlay(alignment: .top) { offlineBanner }
        .task(id: workspace) { await start() }
        .onChange(of: model.link) { _, _ in
            if let session, let link = model.takeLink(for: workspace) { session.open(link: link) }
        }
        .onChange(of: model.pushRoute) { _, _ in
            if let session, session.runtime != nil, let route = model.takePushRoute(for: workspace) { session.navigate(route, replace: false) }
        }
        .sheet(isPresented: Binding(get: { model.showsPushExplanation }, set: { shown in
            if !shown, model.showsPushExplanation { Task { await model.answerPushExplanation(allow: false) } }
        })) {
            PushExplanation().environment(model)
        }
        .onChange(of: model.bindings[workspace]) { _, _ in
            // A switch in place (kn-dev spec p9/13 R20): the session restarts under the new binding.
            assignments = nil
            assignmentsReady = false
            Task {
                try? await session?.restart()
                await readAssignments()
            }
        }
        .sheet(isPresented: $showsAllPlaces) {
            if let assignments {
                AllPlacesSheet(menu: assignments) { id in choose(id, in: assignments) }
            }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .active: session?.foreground()
            case .background: session?.background()
            default: break
            }
        }
        .onDisappear {
            session?.stop()
            session = nil
        }
    }

    /// Opens a model's link in its own window (R41), where the device has windows.
    private var routeWindow: (@MainActor (JSONValue) -> Void)? {
        guard multipleWindows else { return nil }
        let open = openWindow
        let workspace = workspace
        return { link in
            if let route = RouteWindow(workspace: workspace, link: link) { open(value: route) }
        }
    }

    /// The workspace's core: started once its sign-in is connected (an offline start waits).
    private func start() async {
        session?.stop()
        session = nil
        assignments = nil
        assignmentsReady = false
        let open = openURL
        while !Task.isCancelled {
            if let made = await model.workspaceSession(workspace, toasts: toasts, openURL: { open($0) }) {
                session = made
                if let link = model.takeLink(for: workspace) { made.open(link: link) }
                // A read that fails leaves the panel; the next foreground tries again.
                try? await made.start()
                await readAssignments()
                // A tapped push's route (R53), once the core can open it.
                if made.runtime != nil, let route = model.takePushRoute(for: workspace) { made.navigate(route, replace: false) }
                // The device's push registration for this workspace (R54).
                await model.registerPush(workspace)
                return
            }
            try? await Task.sleep(for: .seconds(1))
        }
    }

    @ViewBuilder
    private var offlineBanner: some View {
        if model.offline {
            Label("shell.native.offline", systemImage: "wifi.slash")
                .themeText(.sm)
                .padding(8)
                .frame(maxWidth: .infinity)
                .background(ThemeColor(.warning).opacity(0.2))
                .accessibilityIdentifier("offline-banner")
        }
    }

    private var panel: some View {
        VStack(spacing: 16) {
            Text(verbatim: workspace.description)
                .themeText(.base, role: .mono)
                .accessibilityIdentifier("signed-in-workspace")
            Text("shell.workspace.signedIn")
                .themeText(.base)
                .accessibilityIdentifier("signed-in")
            #if DEBUG
            DebugFixturePanel()
            #endif
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    }

    /// The user menu: the manifest's personal menu rows when the workspace is read (R17, R38),
    /// else the native actions alone.
    private var userMenu: some View {
        Menu {
            if let session, let rows = session.manifest?.userMenus.flatMap(\.items), !rows.isEmpty {
                ForEach(rows) { row in userRow(row, session) }
            } else {
                ThemeModePicker(model: model)
                switchWorkspace
                signOut
            }
        } label: {
            Label("shell.native.userMenu", systemImage: "person.crop.circle")
        }
        .accessibilityIdentifier("user-menu")
    }

    @ViewBuilder
    private func userRow(_ row: MenuEntry, _ session: WorkspaceSession) -> some View {
        switch row {
        case let .link(key, label, _, route, params):
            Button(label) { session.navigation = (RouteRef(route: route, params: params), false) }
                .accessibilityIdentifier("user-menu-\(key)")
        case let .action(key, _, _, action):
            switch action {
            case "shell.theme-mode": ThemeModePicker(model: model)
            case "shell.density": DensityPicker(session: session)
            case "shell.switch-workspace": switchWorkspace
            case "shell.switch-assignment":
                assignmentRows(key, session)
            case "shell.sign-out": signOut
            case "shell.api-tokens":
                if let url = session.apiTokensURL {
                    Button("shell.menu.apiTokens") { openURL(url) }.accessibilityIdentifier("user-menu-\(key)")
                }
            case "shell.impersonate": EmptyView() // web shell only (spec p10/14 R39)
            case "shell.profile": EmptyView() // web shell only (kn-dev spec p8/27 R20)
            default: EmptyView()
            }
        case .group:
            EmptyView()
        }
    }

    private var switchWorkspace: some View {
        Button("shell.menu.switchWorkspace") { model.switchWorkspace() }
            .accessibilityIdentifier("menu-switch-workspace")
    }

    /// `shell.switch-assignment` (kn-dev spec p9/13 R21): drawn only with more than one live
    /// assignment, as a picker of at most `ui.org-switcher.menu-items` rows in served order with
    /// the active one checked, then "All places…" when there are more. The list is read when the
    /// session starts, after each switch, and again when the menu opens.
    @ViewBuilder
    private func assignmentRows(_ key: String, _ session: WorkspaceSession) -> some View {
        Group {
            if let menu = assignments, menu.shown {
                Picker("shell.menu.whereYouWork", selection: Binding(get: { menu.active ?? "" }, set: { choose($0, in: menu) })) {
                    ForEach(menu.rows) { row in
                        Text(verbatim: AssignmentLabels.menu(row))
                            .tag(row.id)
                            .accessibilityIdentifier("assignment-\(row.id)")
                    }
                }
                .accessibilityIdentifier("user-menu-\(key)")
                if menu.hasMore {
                    Button("shell.assignment.all") { showsAllPlaces = true }
                        .accessibilityIdentifier("assignment-all")
                }
            }
        }
        .onAppear {
            guard assignmentsReady else { return }
            Task {
                let loaded = await session.readAssignments()
                guard self.session === session else { return }
                assignments = loaded
            }
        }
    }

    /// Reads the switcher's list when the workspace's user menu offers `shell.switch-assignment`
    /// (kn-dev spec p9/13 R21): once the session starts and after each switch, so the rows are
    /// ready before the home chrome appears. macOS builds its `NSMenu` when it opens, so a list
    /// still being read at that moment cannot supply rows to that open (`SignInTests.testSwitchInPlace`).
    /// Opening the menu reads it again.
    private func readAssignments() async {
        guard let session else { return }
        let offered = session.manifest?.userMenus.flatMap(\.items).contains { row in
            if case let .action(_, _, _, action) = row { return action == "shell.switch-assignment" }
            return false
        } ?? false
        let loaded: AssignmentMenu?
        if offered {
            loaded = await session.readAssignments()
        } else {
            loaded = nil
        }
        guard self.session === session, !Task.isCancelled else { return }
        assignments = loaded
        assignmentsReady = true
    }

    /// A switch to `id`, one the menu read from `GET /api/me/org-assignments` (p9/13 R23); a
    /// failure shows as a toast and changes nothing.
    private func choose(_ id: String, in menu: AssignmentMenu) {
        guard menu.canSwitch(to: id) else { return }
        showsAllPlaces = false
        let browser = SystemBrowser(session: authSession)
        let toasts = toasts
        Task {
            if let key = await model.switchAssignment(to: id, in: menu, browser: browser) {
                await toasts.show(Toast(message: String(localized: String.LocalizationValue(key)), severity: .error))
            }
        }
    }

    private var signOut: some View {
        Button("auth.signOut", role: .destructive) { Task { await model.signOut() } }
            .accessibilityIdentifier("menu-sign-out")
    }
}

/// `shell.density` (R30): compact, normal or comfortable list rows; the choice roams.
struct DensityPicker: View {
    @Bindable var session: WorkspaceSession

    var body: some View {
        Picker("shell.menu.density", selection: Binding(get: { session.density }, set: { session.chooseDensity($0) })) {
            Text("shell.density.compact").tag(Density.compact)
            Text("shell.density.normal").tag(Density.normal)
            Text("shell.density.comfortable").tag(Density.comfortable)
        }
        .accessibilityIdentifier("density")
    }
}

/// `shell.theme-mode`: light, dark or system (R30).
struct ThemeModePicker: View {
    @Bindable var model: AppModel

    var body: some View {
        Picker("shell.menu.theme", selection: $model.themeMode) {
            Text("shell.theme.light").tag(ThemeMode.light)
            Text("shell.theme.dark").tag(ThemeMode.dark)
            Text("shell.theme.system").tag(ThemeMode.system)
        }
        .accessibilityIdentifier("theme-mode")
    }
}

/// One route in its own window (R41): its own workspace session and core over the main window's
/// sign-in, which covers every window of the workspace (§5 Q4).
struct RouteWindowScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(ToastCenter.self) private var toasts
    @Environment(\.openURL) private var openURL
    let route: RouteWindow
    @State private var session: WorkspaceSession?
    @State private var signedOut = false

    private var bindingCount: Int? {
        (try? WorkspaceURL.parse(route.workspace)).flatMap { model.bindings[$0] }
    }

    var body: some View {
        NavigationStack {
            if let session, let runtime = session.runtime {
                CoreScreen(
                    runtime: runtime,
                    opens: ChromeRoute(route: route.route, params: route.params, title: "").opens(session.manifest),
                    copy: RendererCopy(server: session.messages),
                    link: session.webURL(route: route.route, params: route.params)
                )
            } else if signedOut {
                ContentUnavailableView("shell.native.window.signedOut", systemImage: "person.crop.circle.badge.exclamationmark")
            } else {
                ProgressView()
            }
        }
        .environment(\.confirmHost, session)
        .task(id: route) { await start() }
        .onChange(of: bindingCount) { _, _ in
            // A switch in place (kn-dev spec p9/13 R20) restarts this window's session too.
            Task { try? await session?.restart() }
        }
        .onDisappear {
            session?.stop()
            session = nil
        }
    }

    private func start() async {
        guard let workspace = try? WorkspaceURL.parse(route.workspace) else {
            signedOut = true
            return
        }
        let open = openURL
        guard let made = await model.workspaceSession(workspace, toasts: toasts, openURL: { open($0) }) else {
            signedOut = true
            return
        }
        session = made
        try? await made.start()
    }
}

/// The switcher's labels, in the web's message keys (kn-dev spec p9/13 R21).
enum AssignmentLabels {
    /// A menu row: `shell.menu.assignment`, node and profile.
    static func menu(_ row: OrgAssignmentChoice) -> String {
        String(format: String(localized: "shell.menu.assignment"), row.node, row.profile)
    }
}

/// "All places…" (kn-dev spec p9/13 R21, as the web's R18): every live assignment in served
/// order, "node — type — profile", searchable case- and accent-insensitively.
struct AllPlacesSheet: View {
    let menu: AssignmentMenu
    let choose: (String) -> Void
    @State private var text = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List(menu.search(text)) { row in
                Button {
                    choose(row.id)
                } label: {
                    HStack {
                        Text(verbatim: row.label)
                        Spacer()
                        if row.id == menu.active { Image(systemName: "checkmark").accessibilityHidden(true) }
                    }
                }
                .accessibilityAddTraits(row.id == menu.active ? .isSelected : [])
                .accessibilityIdentifier("all-places-\(row.id)")
            }
            .searchable(text: $text, prompt: Text("shell.native.assignment.search"))
            .navigationTitle(Text("shell.assignment.all"))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("shell.native.cancel") { dismiss() }
                }
            }
        }
        .accessibilityIdentifier("all-places")
    }
}
