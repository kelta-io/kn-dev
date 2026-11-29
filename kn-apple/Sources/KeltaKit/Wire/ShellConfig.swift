// The shell config (`shell-config.v1`, `GET /ui/shell/config.json`): the deploy-time facts read
// before sign-in (kn-dev spec p8/02 R57). Wire formats the host itself reads before any core
// session live in `Wire/`; the source guard (R63) allows `JSONDecoder` here only.
import Foundation

public struct ShellConfig: Codable, Equatable, Sendable {
    public var issuerBase: String
    public var clientId: String
    public var version: String
    /// The native client's id (kn-dev spec p8/03 R1, R26); absent means `kelta-native`.
    public var nativeClientId: String?

    public init(issuerBase: String, clientId: String, version: String, nativeClientId: String? = nil) {
        self.issuerBase = issuerBase
        self.clientId = clientId
        self.version = version
        self.nativeClientId = nativeClientId
    }
}

public enum WorkspaceProbeError: Error, Equatable, Sendable {
    case unreachable(HttpPortError)
    case status(Int)
    case invalidConfig
    /// The issuer is not HTTPS (http on loopback only in Debug builds).
    case insecureIssuer
}

/// What the workspace screen learns before handing off to native sign-in: the shell config,
/// with its issuer checked.
public enum WorkspaceProbe {
    public static let configPath = "/ui/shell/config.json"
    public static let timeoutMs: UInt32 = 10_000

    public static func readShellConfig(
        _ workspace: WorkspaceURL,
        http: any HttpPort,
        allowLoopbackHTTP: Bool = WorkspaceURL.allowsLoopbackHTTP
    ) async throws(WorkspaceProbeError) -> ShellConfig {
        guard let url = workspace.url(path: configPath) else { throw .invalidConfig }
        let response: HttpResponse
        do {
            response = try await http.send(HttpRequest(method: "GET", url: url, headers: ["Accept": "application/json"], timeoutMs: timeoutMs))
        } catch {
            throw .unreachable(error)
        }
        guard response.status == 200 else { throw .status(response.status) }
        guard let config = try? JSONDecoder().decode(ShellConfig.self, from: response.body),
              let issuer = URL(string: config.issuerBase),
              issuer.query == nil, issuer.fragment == nil
        else { throw .invalidConfig }
        guard (try? WorkspaceURL.isSecure(issuer, allowLoopbackHTTP: allowLoopbackHTTP)) == true else {
            throw .insecureIssuer
        }
        return config
    }
}
