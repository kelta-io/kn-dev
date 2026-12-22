// A tapped push marks its inbox row read (kn-dev spec p8/27 R17; p8/02 R53's open half): one
// `PATCH /{slug}/api/notifications/{notificationId}` with `readAt`, sent once a session exists.
// A `404` is ignored: a push-only send has no inbox row, so the id is the delivery's. Nothing else
// is reported either: a failed mark leaves the row unread, and the inbox shows it as such.
import Foundation

public enum PushReadMark {
    static let timeoutMs: UInt32 = 15_000

    /// Marks `notificationId` read in `workspace`.
    /// - Returns: whether the server accepted it (`false` for a `404`, any other status and a failure).
    @discardableResult
    public static func send(
        notificationId: String,
        workspace: WorkspaceURL,
        http: any HttpPort,
        now: Date = Date()
    ) async -> Bool {
        let id = notificationId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? notificationId
        guard !notificationId.isEmpty, let url = URL(string: "\(workspace.origin)/\(workspace.slug)/api/notifications/\(id)") else {
            return false
        }
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let stamp = formatter.string(from: now)
        let body: JSONValue = [
            "data": ["type": "notifications", "id": .string(notificationId), "attributes": ["readAt": .string(stamp)]],
        ]
        let request = HttpRequest(
            method: "PATCH",
            url: url,
            headers: ["Content-Type": "application/vnd.api+json"],
            body: body.data,
            timeoutMs: timeoutMs
        )
        guard let response = try? await http.send(request) else { return false }
        return (200 ..< 300).contains(response.status)
    }
}
