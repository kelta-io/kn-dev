// The OS side of push (kn-dev spec p8/02 R53, R54): the application delegate receives the APNs
// token and the user's tap on a notification, and hands both to `AppModel`, which `KeltaApp`
// attaches explicitly (R6). Permission is asked only from the explanation screen after the first
// sign-in (`PushExplanation`), never here and never at launch.
import KeltaKit
import SwiftUI
import UserNotifications

@MainActor
protocol PushSink: AnyObject {
    func pushToken(_ token: Data) async
    func openPush(_ payload: PushPayload) async
}

/// What the app delegate collects until `AppModel` is attached: a token and a tapped push can
/// arrive before the first scene appears (a launch from a notification).
@MainActor
final class PushInbox: NSObject, UNUserNotificationCenterDelegate {
    weak var sink: (any PushSink)?
    private var token: Data?
    private var opened: PushPayload?

    func attach(_ sink: any PushSink) {
        self.sink = sink
        if let token { Task { await sink.pushToken(token) } }
        if let opened {
            self.opened = nil
            Task { await sink.openPush(opened) }
        }
    }

    func received(token: Data) {
        self.token = token
        if let sink { Task { await sink.pushToken(token) } }
    }

    func tapped(_ payload: PushPayload) {
        if let sink {
            Task { await sink.openPush(payload) }
        } else {
            opened = payload
        }
    }

    /// The user tapped a notification: its `kn` member names the workspace and the route.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard let payload = PushPayload(userInfo: response.notification.request.content.userInfo) else { return }
        await tapped(payload)
    }

    /// A push while the app is in front still shows as a banner.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        [.banner, .list, .sound]
    }

    /// Asks the OS for permission, then registers for remote notifications when given.
    static func requestPermission() async -> Bool {
        let granted = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])) ?? false
        if granted { registerForRemote() }
        return granted
    }

    /// Registers again at launch when the user already allowed notifications: the token may change.
    static func registerIfAllowed() async {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        if settings.authorizationStatus == .authorized || settings.authorizationStatus == .provisional {
            registerForRemote()
        }
    }

    private static func registerForRemote() {
        #if os(iOS)
        UIApplication.shared.registerForRemoteNotifications()
        #else
        NSApplication.shared.registerForRemoteNotifications()
        #endif
    }
}

#if os(iOS)
@MainActor
final class KeltaAppDelegate: NSObject, UIApplicationDelegate {
    let inbox = PushInbox()

    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = inbox
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        inbox.received(token: deviceToken)
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {}
}
#else
@MainActor
final class KeltaAppDelegate: NSObject, NSApplicationDelegate {
    let inbox = PushInbox()

    func applicationDidFinishLaunching(_ notification: Notification) {
        UNUserNotificationCenter.current().delegate = inbox
    }

    func application(_ application: NSApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        inbox.received(token: deviceToken)
    }

    func application(_ application: NSApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {}
}
#endif

/// The explanation shown once, after the first sign-in (R54): why the app would notify, then the
/// OS prompt only if the user chooses to.
struct PushExplanation: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(spacing: 20) {
            Image(systemName: "bell.badge")
                .font(.largeTitle)
                .accessibilityHidden(true)
            Text("shell.native.push.title")
                .themeText(.lg, role: .heading)
                .multilineTextAlignment(.center)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("push-explanation")
            Text("shell.native.push.body")
                .themeText(.base)
                .multilineTextAlignment(.center)
            Button("shell.native.push.allow") { Task { await model.answerPushExplanation(allow: true) } }
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("push-allow")
            Button("shell.native.push.notNow") { Task { await model.answerPushExplanation(allow: false) } }
                .accessibilityIdentifier("push-not-now")
        }
        .padding(32)
        .frame(minWidth: 320)
    }
}

/// "Update required" (R59): the App Store link and nothing else.
struct UpdateRequiredScreen: View {
    @Environment(\.openURL) private var openURL

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "arrow.down.app")
                .font(.largeTitle)
                .accessibilityHidden(true)
            Text("shell.native.update-required.title")
                .themeText(.lg, role: .heading)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("update-required")
            Text("shell.native.update-required.body")
                .themeText(.base)
                .multilineTextAlignment(.center)
            if let url = AppStoreLink.url {
                Button("shell.native.update-required.open") { openURL(url) }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("update-required-open")
            }
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The app's App Store page: the operator's App Store app id from the build (`KN_APP_STORE_ID`,
/// Info.plist `KNAppStoreId`), else the App Store's search for the app's name.
enum AppStoreLink {
    static var url: URL? {
        if let id = Bundle.main.object(forInfoDictionaryKey: "KNAppStoreId") as? String, id.allSatisfy(\.isNumber), !id.isEmpty {
            return URL(string: "https://apps.apple.com/app/id\(id)")
        }
        #if os(macOS)
        return URL(string: "macappstore://apps.apple.com/")
        #else
        return URL(string: "itms-apps://apps.apple.com/")
        #endif
    }
}
