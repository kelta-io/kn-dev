// The watch companion (kn-dev spec p8/02 §2.W, W4): a watchOS app over the same KeltaKit ports and
// core, drawing only the watch registry's keys. Wiring is explicit here (R6): the watch's own
// keychain, the issuer's transport and Watch Connectivity to the paired phone, or the fixture
// issuer in a Debug build launched with `KN_UI_TEST_AUTH=fixture` (p8/03 R41).
import KeltaKit
import SwiftUI

@main
struct KeltaWatchApp: App {
    @State private var model: WatchModel
    @State private var toasts = ToastCenter()

    init() {
        let state = DeviceState(defaults: .standard)
        let app = AppIdentity.current()
        _model = State(initialValue: WatchModel(device: state, app: app, environment: Self.environment(app: app, device: state)))
    }

    private static func environment(app: AppIdentity, device: DeviceState) -> WatchEnvironment {
        let bundleId = Bundle.main.bundleIdentifier ?? "test.kn-apple.unsigned.watchkitapp"
        let scheme = SignInContext.appScheme(bundleId: bundleId) ?? "test.kn-apple.unsigned"
        #if DEBUG
        if let fixture = WatchDebugFixture.fromEnvironment(appScheme: scheme, app: app, device: device) {
            return fixture
        }
        #endif
        return WatchEnvironment(
            store: KeychainSessionStore(bundleId: bundleId),
            transport: URLSessionIssuerTransport(app: app),
            keys: .system,
            link: SessionWatchLink.make() ?? NoWatchLink(),
            appScheme: scheme
        )
    }

    var body: some Scene {
        WindowGroup {
            WatchRootView()
                .environment(model)
                .environment(toasts)
                .task { await model.start() }
        }
    }
}

/// No phone link (Watch Connectivity unsupported): the watch waits, and says why.
final class NoWatchLink: WatchLink, @unchecked Sendable {
    let received = AsyncStream<WatchHandOverMessage> { $0.finish() }
    func publish(_ message: WatchHandOverMessage) {}
    func send(_ message: WatchHandOverMessage) {}
}
