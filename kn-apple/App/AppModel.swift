// The app's state outside any core session: the workspace being chosen, the theme mode and the
// theme the core will hand over (none yet: the built-in look).
import KeltaKit
import Observation
import SwiftUI

@MainActor
@Observable
final class AppModel {
    enum Phase: Equatable {
        /// Asking for the workspace URL (R57).
        case choosing
        /// Reading the workspace's shell config.
        case checking(WorkspaceURL)
        /// The workspace answered; sign-in is native auth's (spec p8/xx-native-auth, not built).
        case signInUnavailable(WorkspaceURL)
    }

    enum Problem: Equatable {
        case invalidURL
        case unreachable
        case notAWorkspace
        case insecureIssuer
    }

    private(set) var phase: Phase = .choosing
    private(set) var problem: Problem?
    /// The theme from the core; `nil` until a session hands one over.
    private(set) var theme: AppleTheme?
    var themeMode: ThemeMode {
        didSet { device.themeMode = themeMode }
    }

    @ObservationIgnored private let device: DeviceState
    @ObservationIgnored private let app: AppIdentity

    init(device: DeviceState, app: AppIdentity) {
        self.device = device
        self.app = app
        self.themeMode = device.themeMode
    }

    var lastWorkspace: String { device.lastWorkspace?.description ?? "" }

    func choose(_ text: String) async {
        problem = nil
        let workspace: WorkspaceURL
        do {
            workspace = try WorkspaceURL.parse(text.trimmingCharacters(in: .whitespacesAndNewlines))
        } catch {
            problem = .invalidURL
            return
        }
        phase = .checking(workspace)
        let http = WorkspaceHttp(workspace: workspace, auth: nil, app: app)
        do {
            _ = try await WorkspaceProbe.readShellConfig(workspace, http: http)
            device.lastWorkspace = workspace
            phase = .signInUnavailable(workspace)
        } catch .insecureIssuer {
            problem = .insecureIssuer
            phase = .choosing
        } catch .unreachable {
            problem = .unreachable
            phase = .choosing
        } catch {
            problem = .notAWorkspace
            phase = .choosing
        }
    }

    func back() {
        phase = .choosing
        problem = nil
    }
}
