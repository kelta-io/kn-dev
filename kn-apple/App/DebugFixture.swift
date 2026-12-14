// Debug builds only (kn-dev spec p8/03 R41): `KN_UI_TEST_AUTH=fixture` wires `FixtureIssuer` as
// the workspace `https://kelta.test/acme` and its issuer, and skips the browser, so XCUITest signs
// in with no server. Each fixture launch starts clean (no session, no last workspace) unless
// `KN_UI_TEST_KEEP_SESSION=1`; `KN_UI_TEST_OFFLINE=1` starts with no network (R38);
// `KN_UI_TEST_PUSH_PROMPT=1` shows the push explanation after sign-in and `KN_UI_TEST_PUSH` hands
// the inbox a tapped push (p8/02 R53, R54). The secret scan (R32,
// R39) looks for every token and code the fixture issued in the app's container, its
// `UserDefaults`, its caches and the pasteboard. `KN_UI_TEST_WORKSPACE=1` also serves the fixture
// workspace from the same origin (p8/02 R62: a manifest, views and seeded records, and a socket
// that acknowledges view watches), so the signed-in screen is the chrome; without it the sign-in
// tests see the signed-in panel. `KN_UI_TEST_ASSIGNMENTS=1` gives that workspace's user three
// live assignments and a personal menu with `shell.switch-assignment` (kn-dev spec p9/13 R20,
// R21); `debug-assignment` shows the bound one. `scripts/apple_hygiene.py` refuses these names
// outside an `#if DEBUG` block, so a Release build cannot be put in test mode.
#if DEBUG
import Foundation
import KeltaKit
import KeltaKitTesting
import SwiftUI

enum DebugFixture {
    /// The fixture issuer of this launch, when the app runs in fixture mode.
    nonisolated(unsafe) static var issuer: FixtureIssuer?
    /// The fixture workspace of this launch, under `KN_UI_TEST_WORKSPACE=1`.
    nonisolated(unsafe) static var workspace: FixtureWorkspace?

    static func fromEnvironment(appScheme: String, bundleId: String, app: AppIdentity, device: DeviceState) -> AuthEnvironment? {
        let environment = ProcessInfo.processInfo.environment
        guard environment["KN_UI_TEST_AUTH"] == "fixture" else { return nil }
        let fixture = FixtureIssuer(host: "kelta.test", slug: "acme", accessTTL: 900)
        let offline = environment["KN_UI_TEST_OFFLINE"] == "1"
        fixture.setOffline(offline)
        issuer = fixture
        if environment["KN_UI_TEST_WORKSPACE"] == "1" {
            let served = FixtureWorkspace(slug: "acme")
            if environment["KN_UI_TEST_ASSIGNMENTS"] == "1" {
                served.assignments = [
                    OrgAssignmentChoice(id: "assignment-north", node: "North", nodeType: "Region", profile: "Admin"),
                    OrgAssignmentChoice(id: "assignment-south", node: "South", nodeType: "Region", profile: "Member"),
                    OrgAssignmentChoice(id: "assignment-east", node: "East", nodeType: "Region", profile: "Member"),
                ]
                fixture.setAssignments(served.assignments.map(\.id))
            }
            fixture.workspace = served
            workspace = served
        }
        #if os(iOS)
        // The Simulator's keychain: records survive a relaunch (the offline start).
        let store: any SessionStore = KeychainSessionStore(bundleId: bundleId)
        #else
        // An unsigned Mac build has no data protection keychain (no team, no access group).
        let store: any SessionStore = InMemoryKeychain()
        #endif
        if environment["KN_UI_TEST_KEEP_SESSION"] != "1" {
            store.deleteEverything()
            device.lastWorkspace = nil
            device.pushAsked = false
        }
        let configure: @Sendable (URLSessionConfiguration) -> Void = { configuration in
            configuration.protocolClasses = [FixtureIssuerProtocol.self]
        }
        return AuthEnvironment(
            store: store,
            transport: URLSessionIssuerTransport(app: app, configure: configure),
            keys: .system,
            appScheme: appScheme,
            background: NoBackgroundTasks(),
            browser: FixtureBrowser(issuer: fixture),
            configureHttp: configure,
            forcedOnline: offline ? false : true,
            realtime: workspace == nil ? URLSessionRealtime() : FixtureRealtime(),
            // p8/02 R54: the push explanation only when a test asks for it.
            asksForPush: environment["KN_UI_TEST_PUSH_PROMPT"] == "1"
        )
    }

    /// `KN_UI_TEST_PUSH`: a notification's `userInfo` as JSON, handed to the inbox as if the user
    /// had tapped it (p8/02 R53), through the same `PushPayload(userInfo:)` read the delegate uses.
    @MainActor
    static func injectPush(into inbox: PushInbox) {
        guard issuer != nil, let text = ProcessInfo.processInfo.environment["KN_UI_TEST_PUSH"],
              let object = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
              let payload = PushPayload(userInfo: object)
        else { return }
        inbox.tapped(payload)
    }

    /// Every place outside the keychain where a token could leak; the count of fixture secrets
    /// found there.
    static func scan() -> Int {
        guard let issuer else { return -1 }
        let secrets = issuer.issuedSecrets.filter { $0.count >= 8 }
        guard !secrets.isEmpty else { return -1 }
        var haystacks: [String] = []
        let home = URL(fileURLWithPath: NSHomeDirectory())
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)
        for root in [home] + caches {
            guard let files = FileManager.default.enumerator(at: root, includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey]) else { continue }
            for case let file as URL in files {
                guard let values = try? file.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
                      values.isRegularFile == true, (values.fileSize ?? 0) < 8_000_000,
                      let data = try? Data(contentsOf: file)
                else { continue }
                haystacks.append(String(decoding: data, as: UTF8.self))
            }
        }
        haystacks.append(UserDefaults.standard.dictionaryRepresentation().map { "\($0.key)=\($0.value)" }.joined(separator: "\n"))
        #if os(iOS)
        haystacks.append(UIPasteboard.general.string ?? "")
        #else
        haystacks.append(NSPasteboard.general.string(forType: .string) ?? "")
        #endif
        return secrets.filter { secret in haystacks.contains { $0.contains(secret) } }.count
    }
}

/// The fixture workspace's request count (`debug-requests`), under the chrome of a fixture
/// workspace build only: `TreePerformanceTests` reads it around an expand (R43).
struct DebugWorkspaceRequests: View {
    var body: some View {
        if let workspace = DebugFixture.workspace {
            TimelineView(.periodic(from: .now, by: 0.2)) { _ in
                HStack {
                    Text(verbatim: String(workspace.requests.count))
                        .accessibilityIdentifier("debug-requests")
                    if let active = workspace.activeAssignment {
                        Text(verbatim: active).accessibilityIdentifier("debug-assignment")
                    }
                }
                .font(.caption2.monospacedDigit())
                .foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 8)
        }
    }
}

/// The scan's button and result, on the signed-in screen of a fixture build only.
struct DebugFixturePanel: View {
    @Environment(AppModel.self) private var model
    @State private var found: Int?

    var body: some View {
        if DebugFixture.issuer != nil {
            VStack {
                if let route = model.lastPushRoute {
                    // The route the last tapped push opened (p8/02 R53).
                    Text(verbatim: ([route.route] + route.params.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }).joined(separator: " "))
                        .accessibilityIdentifier("debug-push-route")
                }
                Button { found = DebugFixture.scan() } label: { Text(verbatim: "Scan for secrets") }
                    .accessibilityIdentifier("debug-secret-scan")
                if let found {
                    Text(verbatim: found == 0 ? "clean" : "found \(found)")
                        .accessibilityIdentifier("debug-secret-scan-result")
                }
            }
        }
    }
}
#endif
