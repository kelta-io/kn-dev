// Choosing a workspace (kn-dev spec p8/02 R57): a workspace URL is `https://<host>/<slug>`, by
// `@kn/sdk`'s `parseBaseUrl` rule: an absolute secure URL, no userinfo, query or fragment, and
// exactly one slug segment (3 to 63 characters, spec p1/06 R2). It runs before any session, so it
// is the host's, as `parseBaseUrl` is the web client's and the CLI's.
import Foundation

public enum WorkspaceURLError: Error, Equatable, Sendable {
    case invalid
}

public struct WorkspaceURL: Hashable, Sendable, Codable, CustomStringConvertible {
    public let origin: Origin
    public let slug: String

    /// Whether `http` on a loopback host is accepted: Debug builds only (R20: ATS has no exception
    /// in a release build).
    #if DEBUG
    public static let allowsLoopbackHTTP = true
    #else
    public static let allowsLoopbackHTTP = false
    #endif

    public static func parse(_ value: String, allowLoopbackHTTP: Bool = allowsLoopbackHTTP) throws(WorkspaceURLError) -> WorkspaceURL {
        let lower = value.lowercased()
        guard lower.hasPrefix("https://") || lower.hasPrefix("http://"),
              !value.contains(where: { $0.isWhitespace || $0 == "\\" || $0 == "?" || $0 == "#" })
        else { throw .invalid }
        guard let schemeEnd = value.range(of: "://") else { throw .invalid }
        let afterScheme = value[schemeEnd.upperBound...]
        let rawPath = afterScheme.firstIndex(of: "/").map { String(afterScheme[$0...]) } ?? ""
        guard !hasOddPathSyntax(rawPath),
              let components = URLComponents(string: value),
              components.percentEncodedPath == rawPath,
              let url = components.url,
              try isSecure(url, allowLoopbackHTTP: allowLoopbackHTTP),
              let origin = Origin(url)
        else { throw .invalid }
        let slug = String(rawPath.dropFirst())
        guard slug.wholeMatch(of: /[a-z][a-z0-9-]{1,61}[a-z0-9]/) != nil else { throw .invalid }
        return WorkspaceURL(origin: origin, slug: slug)
    }

    /// `https`, or `http` on a loopback host where allowed; never userinfo.
    static func isSecure(_ url: URL, allowLoopbackHTTP: Bool) throws(WorkspaceURLError) -> Bool {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              components.user == nil, components.password == nil,
              let host = components.host, !host.isEmpty
        else { throw .invalid }
        switch components.scheme?.lowercased() {
        case "https": return true
        case "http": return allowLoopbackHTTP && isLoopback(host.lowercased())
        default: throw .invalid
        }
    }

    static func isLoopback(_ host: String) -> Bool {
        host == "localhost" || host.hasSuffix(".localhost") || host == "127.0.0.1" || host == "::1" || host == "[::1]"
    }

    /// A dot segment (also percent-encoded), a backslash, an empty segment or a control character.
    static func hasOddPathSyntax(_ path: String) -> Bool {
        if path.contains("\\") || path.contains("//") { return true }
        if path.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7f }) { return true }
        return path.split(separator: "/", omittingEmptySubsequences: false).contains { segment in
            segment.lowercased().wholeMatch(of: /(?:\.|%2e){1,2}/) != nil
        }
    }

    private init(origin: Origin, slug: String) {
        self.origin = origin
        self.slug = slug
    }

    public init(from decoder: any Decoder) throws {
        let text = try decoder.singleValueContainer().decode(String.self)
        do {
            self = try WorkspaceURL.parse(text)
        } catch {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "not a workspace URL"))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(description)
    }

    /// `https://<host>/<slug>`.
    public var description: String { "\(origin)/\(slug)" }

    /// The URL of `path` on the workspace's origin (`/ui/shell/config.json`, `/{slug}/api/...`).
    public func url(path: String) -> URL? { URL(string: "\(origin)\(path)") }
}
