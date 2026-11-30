#if os(macOS)
import SwiftUI
import Testing
@testable import KeltaKit

/// Spec p8/03 R46: the phone's approval sheet shows the code the watch sent and has no field to
/// type one (RFC 8628 §5.4's phishing path stays closed in the app).
@MainActor
struct WatchApprovalSheetTests {
    @Test func theSheetShowsTheCodeAndHasNoCodeField() {
        let request = PhoneWatchBridge.Request(workspace: "https://kelta.example/acme", userCode: "BCDF-GHJK", clientName: "Kelta")
        let snapshot = AccessibilitySnapshot.of(
            WatchApprovalSheet(
                request: request,
                workspaceName: "acme · kelta.example",
                copy: .init(title: "Sign in on your watch", prompt: "Approve only a code your watch shows.", approve: "Approve", deny: "Deny")
            ) { _ in nil }
        )
        #expect(snapshot.find("watch-approval-code")?.label == "BCDF-GHJK")
        #expect(snapshot.find("watch-approval-approve")?.traits.contains(.button) == true)
        #expect(snapshot.find("watch-approval-deny")?.traits.contains(.button) == true)
        #expect(!snapshot.flattened.contains { $0.traits.contains(.textField) }, "the sheet must not take a typed code")
    }
}
#endif
