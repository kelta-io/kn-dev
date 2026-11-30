// The phone's half of the watch's sign-in (kn-dev spec p8/03 R45, R46). The phone tells the
// paired watch which workspaces it is signed in to (key, issuer, display name: never a token), and
// approves the code a watch sends in a sheet with no field to type one. The watch's grant is its
// own (§5 Q3): signing out here does not sign the watch out.
import KeltaKit
import SwiftUI

extension AppModel {
    /// A workspace signed in on this phone: the watch's list gains it.
    func watchSignedIn(_ context: SignInContext) {
        signedInContexts[context.workspace] = context
        publishWatchList()
    }

    /// A workspace's session ended here: the watch's list loses it (its own session stays).
    func watchSignedOut(_ workspace: WorkspaceURL) {
        signedInContexts[workspace] = nil
        publishWatchList()
    }

    private func publishWatchList() {
        watch.publish(signedInContexts.values.map { context in
            WatchWorkspace(workspace: context.workspace.description, issuer: context.issuer, displayName: Self.displayName(context.workspace))
        })
    }

    /// The workspace as the watch and the sheet name it: `slug · host`.
    static func displayName(_ workspace: WorkspaceURL) -> String {
        "\(workspace.slug) · \(URL(string: workspace.description)?.host() ?? "")"
    }

    /// The sheet's decision (R46): device owner authentication for Approve, then
    /// `POST I/device-approvals` with this phone's token. Returns a failure's message key.
    func decideWatch(_ request: PhoneWatchBridge.Request, _ decision: DeviceDecision) async -> String? {
        guard let workspace = try? WorkspaceURL.parse(request.workspace),
              let context = signedInContexts[workspace]
        else {
            // Not signed in to that workspace here: sign in first, then the watch asks again.
            Task { await openLink(URL(string: request.workspace)!) }
            return "shell.native.watch.phoneSignedOut"
        }
        let approvals = DeviceApprovals(
            issuer: context.issuer,
            auth: await session(for: context),
            transport: authTransport,
            owner: authOwner
        )
        do {
            try await approvals.decide(
                userCode: request.userCode,
                decision: decision,
                reason: String(localized: "shell.native.watch.approvalReason")
            )
            watch.finish()
            return nil
        } catch {
            return error.messageKey
        }
    }
}

/// The sheet over every phone screen while a watch's request waits.
struct WatchApprovalModifier: ViewModifier {
    @Environment(AppModel.self) private var model

    func body(content: Content) -> some View {
        content.sheet(item: Binding(get: { model.watch.request }, set: { if $0 == nil { model.watch.finish() } })) { request in
            WatchApprovalSheet(
                request: request,
                workspaceName: (try? WorkspaceURL.parse(request.workspace)).map(AppModel.displayName) ?? request.workspace,
                copy: WatchApprovalSheet.Copy(
                    title: String(localized: "shell.native.watch.approvalTitle"),
                    prompt: String(localized: "shell.native.watch.approvalPrompt"),
                    approve: String(localized: "shell.native.watch.approve"),
                    deny: String(localized: "shell.native.watch.deny")
                )
            ) { decision in
                await model.decideWatch(request, decision).map { String(localized: String.LocalizationValue($0)) }
            }
        }
    }
}

/// Where no device owner check exists, an approval is never sent.
struct AlwaysRefusingOwner: OwnerAuthentication {
    func authenticate(reason: String) async -> Bool { false }
}
