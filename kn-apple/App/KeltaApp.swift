// The app (kn-dev spec p8/02 R2, R6): one SwiftUI `App` for iPhone, iPad and Mac. Wiring is
// explicit here: the device state, the feedback centre, sign-in (p8/03) and the app model are
// built in `init`, with no reflection or dynamic lookup; the application delegate's push inbox
// (R53, R54) is attached to the model by the first scene.
import KeltaKit
import SwiftUI

@main
struct KeltaApp: App {
    @State private var model: AppModel
    @State private var toasts: ToastCenter
    @Environment(\.scenePhase) private var scenePhase
    // The APNs token and a tapped notification (R53, R54) arrive at the application delegate,
    // which hands them to the model once the first scene attaches it.
    #if os(iOS)
    @UIApplicationDelegateAdaptor(KeltaAppDelegate.self) private var delegate
    #else
    @NSApplicationDelegateAdaptor(KeltaAppDelegate.self) private var delegate
    #endif

    init() {
        let defaults = UserDefaults.standard
        let state = DeviceState(defaults: defaults)
        let app = AppIdentity.current()
        _model = State(initialValue: AppModel(device: state, app: app, auth: Self.auth(app: app, device: state)))
        _toasts = State(initialValue: ToastCenter())
    }

    /// Sign-in's wiring (p8/03 R30, R31, R41): the keychain and the system browser, or the
    /// fixture issuer in a Debug build launched with `KN_UI_TEST_AUTH=fixture`.
    private static func auth(app: AppIdentity, device: DeviceState) -> AuthEnvironment {
        let bundleId = Bundle.main.bundleIdentifier ?? "test.kn-apple.unsigned"
        let scheme = SignInContext.appScheme(bundleId: bundleId) ?? "test.kn-apple.unsigned"
        #if DEBUG
        if let fixture = DebugFixture.fromEnvironment(appScheme: scheme, bundleId: bundleId, app: app, device: device) {
            return fixture
        }
        #endif
        #if os(iOS)
        let background: any BackgroundTasks = UIKitBackgroundTasks()
        #else
        let background: any BackgroundTasks = NoBackgroundTasks()
        #endif
        var environment = AuthEnvironment(
            store: KeychainSessionStore(bundleId: bundleId),
            transport: URLSessionIssuerTransport(app: app),
            keys: .system,
            appScheme: scheme,
            background: background
        )
        // The paired watch's sign-in hand-over (p8/03 R45, R46): iPhone only.
        #if os(iOS)
        environment.watchLink = SessionWatchLink.make()
        environment.owner = DeviceOwnerAuthentication()
        #endif
        return environment
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .modifier(WatchApprovalModifier())
                .environment(model)
                .environment(toasts)
                .environment(\.keltaTheme, model.theme)
                .preferredColorScheme(model.themeMode.colorScheme)
                .task {
                    delegate.inbox.attach(model)
                    #if DEBUG
                    DebugFixture.injectPush(into: delegate.inbox)
                    #endif
                    await model.start()
                }
                // A workspace's web URL opens its route (R50): a universal link, or a URL handed
                // to the app. Anything not an `https` workspace URL is ignored.
                .onOpenURL { url in Task { await model.openLink(url) } }
                .onContinueUserActivity(NSUserActivityTypeBrowsingWeb) { activity in
                    if let url = activity.webpageURL { Task { await model.openLink(url) } }
                }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { Task { await model.foreground() } }
        }
        .commands {
            // View → the theme mode (R39), the same choice as `shell.theme-mode`.
            CommandGroup(after: .toolbar) {
                ThemeModePicker(model: model)
            }
            SidebarCommands()
            ChromeMenuCommands(
                refresh: String(localized: "shell.native.refresh"),
                go: String(localized: "shell.native.go"),
                home: String(localized: "shell.native.home"),
                back: String(localized: "shell.native.back"),
                forward: String(localized: "shell.native.forward")
            )
        }
        // A record or a view in its own window (R41), restored at relaunch.
        WindowGroup(for: RouteWindow.self) { $route in
            if let route {
                RouteWindowScreen(route: route)
                    .environment(model)
                    .environment(toasts)
                    .environment(\.keltaTheme, model.theme)
                    .preferredColorScheme(model.themeMode.colorScheme)
            }
        }
    }
}
