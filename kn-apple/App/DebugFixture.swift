// Debug builds only (kn-dev spec p8/03 R41): `KN_UI_TEST_AUTH=fixture` wires `FixtureIssuer` as
// the workspace `https://kelta.test/acme` and its issuer, and skips the browser, so XCUITest signs
// in with no server. Each fixture launch starts clean (no session, no last workspace) unless
// `KN_UI_TEST_KEEP_SESSION=1`; `KN_UI_TEST_OFFLINE=1` starts with no network (R38). The secret scan (R32,
// R39) looks for every token and code the fixture issued in the app's container, its
// `UserDefaults`, its caches and the pasteboard. `scripts/apple_hygiene.py` refuses these names
// outside an `#if DEBUG` block, so a Release build cannot be put in test mode.
#if DEBUG
import Foundation
import KeltaKit
import KeltaKitTesting
import SwiftUI

enum DebugFixture {
    /// The fixture issuer of this launch, when the app runs in fixture mode.
    nonisolated(unsafe) static var issuer: FixtureIssuer?

    static func fromEnvironment(appScheme: String, bundleId: String, app: AppIdentity, device: DeviceState) -> AuthEnvironment? {
        let environment = ProcessInfo.processInfo.environment
        guard environment["KN_UI_TEST_AUTH"] == "fixture" else { return nil }
        let fixture = FixtureIssuer(host: "kelta.test", slug: "acme", accessTTL: 900)
        let offline = environment["KN_UI_TEST_OFFLINE"] == "1"
        fixture.setOffline(offline)
        issuer = fixture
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
            forcedOnline: offline ? false : true
        )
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

/// The scan's button and result, on the signed-in screen of a fixture build only.
struct DebugFixturePanel: View {
    @State private var found: Int?

    var body: some View {
        if DebugFixture.issuer != nil {
            VStack {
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
