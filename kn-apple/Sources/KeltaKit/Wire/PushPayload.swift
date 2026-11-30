// What a push carries (kn-dev spec p8/02 R53): `aps` for the system, and `kn` for the app —
// `{workspace, notificationId, route, params}`, no record data. Tapping the notification opens the
// route in that workspace. The payload arrives as the notification's `userInfo`, a property list
// the host reads here, before any core session (`Wire/`, R63).
import Foundation

public struct PushPayload: Equatable, Sendable {
    /// The workspace's web URL (`https://<host>/<slug>`), the same form the user typed.
    public let workspace: WorkspaceURL
    public let notificationId: String
    public let route: RouteRef

    public init(workspace: WorkspaceURL, notificationId: String, route: RouteRef) {
        self.workspace = workspace
        self.notificationId = notificationId
        self.route = route
    }

    /// The `kn` member of a notification's `userInfo`; `nil` for any other push or a malformed one.
    public init?(userInfo: [AnyHashable: Any]) {
        guard let kn = userInfo["kn"], JSONSerialization.isValidJSONObject(kn),
              let data = try? JSONSerialization.data(withJSONObject: kn),
              let value = try? JSONValue.parse(data: data)
        else { return nil }
        self.init(kn: value)
    }

    /// The `kn` member as JSON.
    public init?(kn: JSONValue) {
        guard let text = kn["workspace"]?.string, let workspace = try? WorkspaceURL.parse(text),
              let id = kn["notificationId"]?.string, !id.isEmpty,
              let route = kn["route"]?.string, !route.isEmpty
        else { return nil }
        var params: [String: String] = [:]
        for (key, value) in kn["params"]?.object ?? [:] {
            // A route's params are strings (`RouteRef`); anything else makes the push unusable.
            guard let string = value.string else { return nil }
            params[key] = string
        }
        self.init(workspace: workspace, notificationId: id, route: RouteRef(route: route, params: params))
    }
}
