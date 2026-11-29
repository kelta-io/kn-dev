// The first screen (R57): the workspace URL. The chrome of a signed-in workspace (R38) needs the
// manifest's menus, which the core reads; it joins with kn-ui-core.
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
                case let .signInUnavailable(workspace):
                    SignInUnavailableScreen(workspace: workspace)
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
        }
    }
}

struct SignInUnavailableScreen: View {
    @Environment(AppModel.self) private var model
    let workspace: WorkspaceURL

    var body: some View {
        VStack(spacing: 16) {
            Text(verbatim: workspace.description)
                .themeText(.base, role: .mono)
                .accessibilityIdentifier("workspace-chosen")
            Text("shell.native.signIn.unavailable")
                .themeText(.base)
                .multilineTextAlignment(.center)
                .accessibilityIdentifier("sign-in-unavailable")
            Button("shell.native.workspace.change") { model.back() }
                .accessibilityIdentifier("workspace-change")
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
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
