// The phone's approval of a watch's sign-in (kn-dev spec p8/03 R46): the workspace, the device
// asking and the code the watch shows, then Approve or Deny. There is no field to type a code:
// only a code the paired watch sent reaches this sheet, which closes RFC 8628 §5.4's phishing
// path in the app. Approve asks for device owner authentication first (`DeviceApprovals`).
import SwiftUI

public struct WatchApprovalSheet: View {
    /// The sheet's copy, from the app's String Catalog (`shell.native.watch.*`).
    public struct Copy: Sendable {
        public var title: String
        public var prompt: String
        public var approve: String
        public var deny: String

        public init(title: String, prompt: String, approve: String, deny: String) {
            self.title = title
            self.prompt = prompt
            self.approve = approve
            self.deny = deny
        }
    }

    let request: PhoneWatchBridge.Request
    let workspaceName: String
    let copy: Copy
    let decide: @MainActor (DeviceDecision) async -> String?
    @State private var busy = false
    @State private var failure: String?

    /// - Parameter decide: sends the decision; returns a failure's text, or nil once decided.
    public init(
        request: PhoneWatchBridge.Request,
        workspaceName: String,
        copy: Copy,
        decide: @escaping @MainActor (DeviceDecision) async -> String?
    ) {
        self.request = request
        self.workspaceName = workspaceName
        self.copy = copy
        self.decide = decide
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(copy.title).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("watch-approval-title")
            Text(workspaceName).font(.headline).accessibilityIdentifier("watch-approval-workspace")
            if !request.clientName.isEmpty {
                Text(request.clientName).foregroundStyle(.secondary).accessibilityIdentifier("watch-approval-client")
            }
            Text(copy.prompt)
            Text(request.userCode)
                .font(.system(.largeTitle, design: .monospaced).weight(.semibold))
                .accessibilityIdentifier("watch-approval-code")
            if let failure {
                Text(failure).foregroundStyle(.red).accessibilityIdentifier("watch-approval-error")
            }
            HStack {
                Button(copy.deny, role: .cancel) { send(.deny) }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("watch-approval-deny")
                Button(copy.approve) { send(.approve) }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("watch-approval-approve")
            }
            .disabled(busy)
        }
        .padding(24)
        .frame(maxWidth: 480, alignment: .leading)
    }

    private func send(_ decision: DeviceDecision) {
        busy = true
        failure = nil
        Task {
            failure = await decide(decision)
            busy = false
        }
    }
}
