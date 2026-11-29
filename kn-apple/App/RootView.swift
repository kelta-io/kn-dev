// The first screen (R57): the workspace URL, then sign-in (kn-dev spec p8/03 R27). The chrome of a
// signed-in workspace (R38) needs the manifest's menus, which the core reads; it joins with
// kn-ui-core. Until then the signed-in screen holds the user menu's two native actions,
// `shell.switch-workspace` and `shell.sign-out`, and the offline banner.
import KeltaKit
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationStack {
            Group {
                switch model.phase {
                case .choosing, .checking:
                    WorkspaceScreen()
                case let .signIn(workspace), let .signingIn(workspace):
                    SignInScreen(workspace: workspace)
                case let .signedIn(workspace):
                    SignedInScreen(workspace: workspace)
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
                Button("shell.native.signIn.button") { start(switchUser: false) }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("sign-in")
                Button("shell.native.signIn.switchUser") { start(switchUser: true) }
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

    private func start(switchUser: Bool) {
        let browser = SystemBrowser(session: session)
        Task { await model.signIn(browser: browser, switchUser: switchUser) }
    }
}

/// A signed-in workspace, before the chrome (p8/02 PR 1b): the workspace, the offline banner and
/// the user menu's native actions.
struct SignedInScreen: View {
    @Environment(AppModel.self) private var model
    let workspace: WorkspaceURL

    var body: some View {
        VStack(spacing: 16) {
            if model.offline {
                Label("shell.native.offline", systemImage: "wifi.slash")
                    .themeText(.sm)
                    .padding(8)
                    .frame(maxWidth: .infinity)
                    .background(ThemeColor(.warning).opacity(0.2))
                    .accessibilityIdentifier("offline-banner")
            }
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
        .toolbar {
            ToolbarItem(placement: .automatic) {
                Menu {
                    Button("shell.menu.switchWorkspace") { model.switchWorkspace() }
                        .accessibilityIdentifier("menu-switch-workspace")
                    Button("auth.signOut", role: .destructive) { Task { await model.signOut() } }
                        .accessibilityIdentifier("menu-sign-out")
                } label: {
                    Label("shell.native.userMenu", systemImage: "person.crop.circle")
                }
                .accessibilityIdentifier("user-menu")
            }
        }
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
