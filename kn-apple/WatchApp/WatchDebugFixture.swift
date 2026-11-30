// Debug builds only (kn-dev spec p8/03 R41): `KN_UI_TEST_AUTH=fixture` wires `FixtureIssuer` as the
// workspace `https://kelta.test/acme` and its issuer, a phone that lists that workspace, and a
// phone that approves every code (the issuer's auto-approval stands in for the phone's sheet).
// The manifest lists one watch view. `scripts/apple_hygiene.py` refuses these names outside an
// `#if DEBUG` block, so a Release build cannot be put in test mode.
#if DEBUG
import Foundation
import KeltaKit
import KeltaKitTesting

enum WatchDebugFixture {
    nonisolated(unsafe) static var issuer: FixtureIssuer?

    static func fromEnvironment(appScheme: String, app: AppIdentity, device: DeviceState) -> WatchEnvironment? {
        guard ProcessInfo.processInfo.environment["KN_UI_TEST_AUTH"] == "fixture" else { return nil }
        let fixture = FixtureIssuer(host: "kelta.test", slug: "acme", accessTTL: 900)
        fixture.setDeviceTiming(interval: 1, expiresIn: 120)
        fixture.setAutoApprove(true)
        fixture.serve("/acme/api/ui/manifest", [
            "data": ["type": "ui-manifests", "id": "acme", "attributes": [
                "version": "fixture",
                "watchViews": [["name": "ops.watch-summary", "title": "Summary"]],
            ]],
        ])
        fixture.serve("/acme/api/me/settings", ["data": []])
        issuer = fixture
        let store = InMemoryKeychain()
        device.lastWorkspace = nil
        let (phone, watch) = RecordingWatchLink.pair()
        // watchOS ignores a session's `protocolClasses`: every read loads through the fixture.
        let loader = FixtureLoader()
        phone.publish(.workspaces([WatchWorkspace(workspace: "https://kelta.test/acme", issuer: fixture.issuer, displayName: "acme")]))
        return WatchEnvironment(
            store: store,
            transport: URLSessionIssuerTransport(app: app, loader: loader),
            keys: .system,
            link: watch,
            appScheme: appScheme,
            loader: loader,
            // The interval the poll asks for, so a `slow_down` (+5 s) is honoured, plus a margin
            // over the fixture's one-second interval.
            sleep: { try await Task.sleep(for: $0 + .milliseconds(100)) }
        )
    }
}
#endif
