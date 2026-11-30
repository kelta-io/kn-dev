// The Notification Service Extension (kn-dev spec p8/02 R2, R53), one target per platform over
// this folder. A push carries only what the user's notification already says (`aps.alert`) and
// the `kn` member the app opens; the extension adds nothing secret and makes no request. It only
// groups the notification by its `aps.thread-id` (the collection) and passes the rest through.
import UserNotifications

final class NotificationService: UNNotificationServiceExtension {
    override func didReceive(
        _ request: UNNotificationRequest,
        withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void
    ) {
        contentHandler(Self.content(of: request.content))
    }

    /// The system's time for the extension ran out: the content as it arrived.
    override func serviceExtensionTimeWillExpire() {}

    static func content(of original: UNNotificationContent) -> UNNotificationContent {
        guard let content = original.mutableCopy() as? UNMutableNotificationContent else { return original }
        if content.threadIdentifier.isEmpty,
           let aps = content.userInfo["aps"] as? [String: Any],
           let thread = aps["thread-id"] as? String
        {
            content.threadIdentifier = thread
        }
        return content
    }
}
