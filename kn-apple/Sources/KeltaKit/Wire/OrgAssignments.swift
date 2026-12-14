// The user menu's switcher (kn-dev spec p9/13 R21, R23): the caller's live assignments as
// `GET /api/me/org-assignments?include=orgNode,profile` serves them, in served order (p9/13 A5),
// and the bounded menu over them. No list is built from another source or kept across sign-ins:
// the menu reads it each time it opens, and a switch sends only an id read here.
import Foundation

/// One live assignment of the caller, with the names its label shows.
public struct OrgAssignmentChoice: Sendable, Equatable, Identifiable {
    public let id: String
    /// The node's name.
    public let node: String
    /// The node's type (`nodeType`, the type's name as `org-nodes` serves it); empty when none.
    public let nodeType: String
    /// The profile's name.
    public let profile: String

    public init(id: String, node: String, nodeType: String, profile: String) {
        self.id = id
        self.node = node
        self.nodeType = nodeType
        self.profile = profile
    }

    /// The full list's label (p9/13 R18): "node — type — profile", the type left out when none.
    public var label: String {
        [node, nodeType, profile].filter { !$0.isEmpty }.joined(separator: " — ")
    }

    /// Reads the served document: each row whose included node and profile carry a name, in
    /// served order.
    public static func list(_ document: JSONValue) -> [OrgAssignmentChoice] {
        let included = document["included"]?.array ?? []
        func resource(_ relationship: JSONValue?) -> JSONValue? {
            guard let type = relationship?["data"]?["type"]?.string, let id = relationship?["data"]?["id"]?.string else { return nil }
            return included.first { $0["type"]?.string == type && $0["id"]?.string == id }
        }
        return (document["data"]?.array ?? []).compactMap { row in
            guard let id = row["id"]?.string, !id.isEmpty,
                  let node = resource(row["relationships"]?["orgNode"]),
                  let nodeName = node["attributes"]?["name"]?.string,
                  let profile = resource(row["relationships"]?["profile"])?["attributes"]?["name"]?.string
            else { return nil }
            return OrgAssignmentChoice(id: id, node: nodeName, nodeType: node["attributes"]?["nodeType"]?.string ?? "", profile: profile)
        }
    }
}

/// The switcher as the user menu draws it (p9/13 R21, as the web's R18): shown only with more
/// than one live assignment; at most `limit` rows in served order, the active one always among
/// them (in place of the last); "All places…" when there are more.
public struct AssignmentMenu: Sendable, Equatable {
    /// `ui.org-switcher.menu-items`' default and bounds.
    public static let defaultLimit = 7
    public static let limits = 1...20

    public let all: [OrgAssignmentChoice]
    /// The assignment the session is bound to (`/api/me`'s `orgAssignment`).
    public let active: String?
    public let limit: Int

    /// - Parameter setting: the client setting `ui.org-switcher.menu-items`, if the manifest has it.
    public init(all: [OrgAssignmentChoice], active: String?, setting: JSONValue?) {
        self.all = all
        self.active = active
        if let value = setting?.number, value.rounded() == value {
            limit = min(max(Int(value), Self.limits.lowerBound), Self.limits.upperBound)
        } else {
            limit = Self.defaultLimit
        }
    }

    /// Whether the menu draws `shell.switch-assignment` at all.
    public var shown: Bool { all.count > 1 }

    /// The rows of the menu: the first `limit` in served order, the active one in place of the
    /// last when it is further down.
    public var rows: [OrgAssignmentChoice] {
        guard shown else { return [] }
        var rows = Array(all.prefix(limit))
        if let active, !rows.contains(where: { $0.id == active }), let current = all.first(where: { $0.id == active }) {
            rows[rows.count - 1] = current
        }
        return rows
    }

    /// Whether the menu ends with "All places…" (`shell.assignment.all`).
    public var hasMore: Bool { shown && all.count > limit }

    /// The full list's rows whose label holds `text`, case- and accent-insensitively, in served
    /// order; every row for an empty text.
    public func search(_ text: String) -> [OrgAssignmentChoice] {
        let needle = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return all }
        return all.filter { $0.label.range(of: needle, options: [.caseInsensitive, .diacriticInsensitive], locale: .current) != nil }
    }

    /// Whether `id` may be sent as a switch's target: one the server listed (p9/13 R23), not
    /// the active one.
    public func canSwitch(to id: String) -> Bool {
        id != active && all.contains { $0.id == id }
    }
}
