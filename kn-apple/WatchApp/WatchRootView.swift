// The watch's screens (kn-dev spec p8/02 W4; p8/03 R45): sign in on the phone first, pick one of
// the phone's workspaces, the code to approve on the phone, then the home: the workspace's watch
// views, each a core session drawn by the watch registry. Nothing here decides data (R8).
import KeltaKit
import SwiftUI

struct WatchRootView: View {
    @Environment(WatchModel.self) private var model

    var body: some View {
        NavigationStack {
            switch model.phase {
            case .waiting:
                WatchWaiting(problem: model.problem)
            case .choosing:
                WatchWorkspaces()
            case let .signingIn(workspace, code):
                WatchCode(workspace: workspace, code: code)
            case let .signedIn(workspace):
                WatchHome(workspace: workspace)
            }
        }
    }
}

/// No workspace from the phone: the user signs in on the phone, never by typing a URL here (W4).
struct WatchWaiting: View {
    let problem: String?

    var body: some View {
        ScrollView {
            VStack(spacing: 8) {
                Image(systemName: "iphone").font(.title2).accessibilityHidden(true)
                Text("shell.native.watch.openPhone").multilineTextAlignment(.center)
                    .accessibilityIdentifier("watch-open-phone")
                if let problem { WatchProblem(key: problem) }
            }
        }
    }
}

struct WatchProblem: View {
    let key: String

    var body: some View {
        Text(LocalizedStringKey(key)).font(.footnote).foregroundStyle(.red).accessibilityIdentifier("watch-problem")
    }
}

/// The phone's signed-in workspaces; one tap starts the device grant for it.
struct WatchWorkspaces: View {
    @Environment(WatchModel.self) private var model

    var body: some View {
        List {
            if let problem = model.problem { WatchProblem(key: problem) }
            ForEach(model.workspaces) { workspace in
                Button { model.signIn(workspace) } label: {
                    VStack(alignment: .leading) {
                        Text(workspace.displayName)
                        Text("shell.native.signIn.button").font(.footnote).foregroundStyle(.secondary)
                    }
                }
                .accessibilityIdentifier("watch-workspace-\(workspace.displayName)")
            }
        }
        .navigationTitle(Text("shell.native.watch.workspaces"))
    }
}

/// The user code (R45): the same code the phone's sheet shows; approve it there.
struct WatchCode: View {
    @Environment(WatchModel.self) private var model
    let workspace: WatchWorkspace
    let code: String?

    var body: some View {
        ScrollView {
            VStack(spacing: 8) {
                Text(workspace.displayName).font(.headline)
                if let code {
                    Text(code).font(.system(.title3, design: .monospaced).weight(.semibold))
                        .accessibilityIdentifier("watch-user-code")
                    Text("shell.native.watch.approveOnPhone").font(.footnote).multilineTextAlignment(.center)
                } else {
                    ProgressView()
                }
                Button("shell.native.watch.cancel", role: .cancel) { model.cancelSignIn() }
                    .accessibilityIdentifier("watch-cancel")
            }
        }
    }
}

/// The signed-in home (W4): the caller's watch views from the manifest, each opened as a core
/// session; then switch workspace and sign out.
struct WatchHome: View {
    @Environment(WatchModel.self) private var model
    @Environment(ToastCenter.self) private var toasts
    let workspace: WorkspaceURL
    @State private var session: WorkspaceSession?
    @State private var failed = false

    var body: some View {
        List {
            if let session, let manifest = session.manifest, let runtime = session.runtime {
                if manifest.watchViews.isEmpty {
                    Text("shell.native.watch.noViews").foregroundStyle(.secondary)
                        .accessibilityIdentifier("watch-no-views")
                }
                ForEach(manifest.watchViews) { view in
                    NavigationLink {
                        CoreScreen(runtime: runtime, target: view.target, copy: RendererCopy(server: session.messages))
                            .navigationTitle(view.title)
                    } label: {
                        Text(view.title)
                    }
                    .accessibilityIdentifier("watch-view-\(view.name)")
                }
            } else if failed {
                Text("shell.native.signIn.unavailable").foregroundStyle(.secondary)
                    .accessibilityIdentifier("watch-home-error")
            } else {
                ProgressView()
            }
            Section {
                Button("shell.native.watch.switchWorkspace") { model.switchWorkspace() }
                    .accessibilityIdentifier("watch-switch-workspace")
                Button("shell.native.watch.signOut", role: .destructive) { Task { await model.signOut() } }
                    .accessibilityIdentifier("watch-sign-out")
            }
        }
        .accessibilityIdentifier("watch-home")
        .navigationTitle(workspace.slug)
        .task(id: workspace) { await start() }
        .onDisappear {
            session?.stop()
            session = nil
        }
    }

    private func start() async {
        session?.stop()
        failed = false
        guard let made = await model.workspaceSession(workspace, toasts: toasts) else { return }
        session = made
        do {
            try await made.start()
        } catch {
            failed = true
        }
    }
}
