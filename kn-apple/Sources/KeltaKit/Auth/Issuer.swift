// The issuer as the app talks to it (kn-dev spec p8/03 R26, R36, R40): discovery, the token and
// revocation endpoints, form-encoded, each call with a 10 s deadline, over one ephemeral
// `URLSession` with no cookie or cache. This is the OAuth wire, so `JSONDecoder` is allowed here
// (R39's exception to p8/02 R63).
import Foundation

/// One issuer answer, any status.
public struct IssuerAnswer: Sendable, Equatable {
    public let status: Int
    public let body: Data

    public init(status: Int, body: Data) {
        self.status = status
        self.body = body
    }
}

public enum IssuerTransportError: Error, Equatable, Sendable {
    /// The 10 s deadline passed (rule 8).
    case timedOut
    /// No answer: no network, a lost connection.
    case network
}

/// What sends the issuer calls; a test passes one over `FixtureIssuer`.
public protocol IssuerTransport: Sendable {
    func send(_ request: URLRequest) async throws(IssuerTransportError) -> IssuerAnswer
}

/// The issuer's transport: an ephemeral session, the request's deadline enforced.
public final class URLSessionIssuerTransport: IssuerTransport {
    /// R40: every issuer call has a 10 s deadline.
    public static let deadline: TimeInterval = 10
    private let session: URLSession
    private let loader: any HttpLoader
    private let userAgent: String
    private let limit: TimeInterval

    /// - Parameters:
    ///   - deadline: at most `deadline` (10 s); a test passes a shorter one.
    ///   - loader: a test's loader in place of the session (the watch's fixture mode).
    public init(
        app: AppIdentity,
        deadline: TimeInterval = URLSessionIssuerTransport.deadline,
        configure: (URLSessionConfiguration) -> Void = { _ in },
        loader: (any HttpLoader)? = nil
    ) {
        limit = min(deadline, Self.deadline)
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.httpCookieAcceptPolicy = .never
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.timeoutIntervalForRequest = Self.deadline
        configure(configuration)
        let session = URLSession(configuration: configuration)
        self.session = session
        self.loader = loader ?? SessionLoader(session: session)
        userAgent = app.userAgent
    }

    deinit {
        session.invalidateAndCancel()
    }

    public func send(_ request: URLRequest) async throws(IssuerTransportError) -> IssuerAnswer {
        var request = request
        request.httpShouldHandleCookies = false
        request.timeoutInterval = min(request.timeoutInterval, limit)
        request.setValue(userAgent, forHTTPHeaderField: "User-Agent")
        let deadline = request.timeoutInterval
        let loader = self.loader
        let sent = request
        let result: Result<IssuerAnswer, IssuerTransportError> = await withTaskGroup(of: Result<IssuerAnswer, IssuerTransportError>?.self) { group in
            group.addTask {
                do {
                    let (data, response) = try await loader.load(sent)
                    guard let http = response as? HTTPURLResponse else { return .failure(.network) }
                    return .success(IssuerAnswer(status: http.statusCode, body: data))
                } catch let error as URLError where error.code == .timedOut {
                    return .failure(.timedOut)
                } catch {
                    return .failure(.network)
                }
            }
            group.addTask {
                try? await Task.sleep(for: .seconds(deadline))
                return Task.isCancelled ? nil : .failure(.timedOut)
            }
            var outcome: Result<IssuerAnswer, IssuerTransportError> = .failure(.network)
            for await next in group {
                if let next {
                    outcome = next
                    break
                }
            }
            group.cancelAll()
            return outcome
        }
        return try result.get()
    }
}

/// `application/x-www-form-urlencoded` (the OAuth endpoints' body).
enum FormBody {
    private static let unreserved = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

    static func encode(_ fields: [(String, String)]) -> Data {
        Data(fields.map { name, value in
            "\(escape(name))=\(escape(value))"
        }.joined(separator: "&").utf8)
    }

    static func escape(_ text: String) -> String {
        text.addingPercentEncoding(withAllowedCharacters: unreserved) ?? ""
    }

    static func request(_ url: URL, _ fields: [(String, String)], dpop: String? = nil) -> URLRequest {
        var request = URLRequest(url: url, timeoutInterval: URLSessionIssuerTransport.deadline)
        request.httpMethod = "POST"
        request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let dpop { request.setValue(dpop, forHTTPHeaderField: "DPoP") }
        request.httpBody = encode(fields)
        return request
    }
}

/// The members of the issuer's discovery document the app uses.
public struct IssuerMetadata: Decodable, Equatable, Sendable {
    public let issuer: String
    public let authorizationEndpoint: URL
    public let tokenEndpoint: URL
    public let revocationEndpoint: URL
    public let jwksURI: URL
    public let dpopSigningAlgValuesSupported: [String]
    public let deviceAuthorizationEndpoint: URL?

    enum CodingKeys: String, CodingKey {
        case issuer
        case authorizationEndpoint = "authorization_endpoint"
        case tokenEndpoint = "token_endpoint"
        case revocationEndpoint = "revocation_endpoint"
        case jwksURI = "jwks_uri"
        case dpopSigningAlgValuesSupported = "dpop_signing_alg_values_supported"
        case deviceAuthorizationEndpoint = "device_authorization_endpoint"
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        issuer = try container.decode(String.self, forKey: .issuer)
        authorizationEndpoint = try container.decode(URL.self, forKey: .authorizationEndpoint)
        tokenEndpoint = try container.decode(URL.self, forKey: .tokenEndpoint)
        revocationEndpoint = try container.decode(URL.self, forKey: .revocationEndpoint)
        jwksURI = try container.decode(URL.self, forKey: .jwksURI)
        dpopSigningAlgValuesSupported = try container.decodeIfPresent([String].self, forKey: .dpopSigningAlgValuesSupported) ?? []
        deviceAuthorizationEndpoint = try container.decodeIfPresent(URL.self, forKey: .deviceAuthorizationEndpoint)
    }

    public var endpoints: [URL] {
        [authorizationEndpoint, tokenEndpoint, revocationEndpoint, jwksURI] + (deviceAuthorizationEndpoint.map { [$0] } ?? [])
    }
}

/// Why discovery refused the issuer (R26). Each maps to one message key.
public enum DiscoveryError: Error, Equatable, Sendable {
    /// Not reachable in 10 s, or no answer.
    case unavailable
    /// Not a discovery document.
    case invalid
    /// `issuer` differs from `{issuerBase}/{slug}`, or an endpoint is not `https`.
    case issuerMismatch
    /// `dpop_signing_alg_values_supported` lacks `ES256`.
    case noDpop
}

public enum Discovery {
    /// The issuer of a workspace: `{issuerBase}/{slug}`.
    public static func issuer(_ config: ShellConfig, _ workspace: WorkspaceURL) -> String {
        let base = config.issuerBase.hasSuffix("/") ? String(config.issuerBase.dropLast()) : config.issuerBase
        return "\(base)/\(workspace.slug)"
    }

    /// Reads and checks `<issuer>/.well-known/openid-configuration`.
    public static func read(
        issuer: String,
        transport: any IssuerTransport,
        allowLoopbackHTTP: Bool = WorkspaceURL.allowsLoopbackHTTP
    ) async throws(DiscoveryError) -> IssuerMetadata {
        guard let url = URL(string: "\(issuer)/.well-known/openid-configuration") else { throw .invalid }
        var request = URLRequest(url: url, timeoutInterval: URLSessionIssuerTransport.deadline)
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let answer: IssuerAnswer
        do {
            answer = try await transport.send(request)
        } catch {
            throw .unavailable
        }
        if answer.status >= 500 { throw .unavailable }
        guard answer.status == 200, let metadata = try? JSONDecoder().decode(IssuerMetadata.self, from: answer.body) else {
            throw .invalid
        }
        try check(metadata, issuer: issuer, allowLoopbackHTTP: allowLoopbackHTTP)
        return metadata
    }

    static func check(_ metadata: IssuerMetadata, issuer: String, allowLoopbackHTTP: Bool) throws(DiscoveryError) {
        guard metadata.issuer == issuer else { throw .issuerMismatch }
        for endpoint in metadata.endpoints {
            guard (try? WorkspaceURL.isSecure(endpoint, allowLoopbackHTTP: allowLoopbackHTTP)) == true else {
                throw .issuerMismatch
            }
        }
        guard metadata.dpopSigningAlgValuesSupported.contains("ES256") else { throw .noDpop }
    }
}

/// A token endpoint answer: the tokens of a `200`, or the RFC 6749 §5.2 error of a `400`/`401`.
public enum TokenAnswer: Sendable, Equatable {
    case tokens(Tokens)
    case refused(error: String)
    /// A `5xx` or an answer that is neither.
    case unavailable

    public struct Tokens: Decodable, Sendable, Equatable {
        public let accessToken: String
        public let expiresIn: Int
        public let refreshToken: String?
        public let refreshExpiresIn: Int?
        public let idToken: String?

        enum CodingKeys: String, CodingKey {
            case accessToken = "access_token"
            case expiresIn = "expires_in"
            case refreshToken = "refresh_token"
            case refreshExpiresIn = "refresh_expires_in"
            case idToken = "id_token"
        }
    }

    private struct Refusal: Decodable {
        let error: String
    }

    public init(_ answer: IssuerAnswer) {
        if answer.status == 200, let tokens = try? JSONDecoder().decode(Tokens.self, from: answer.body), tokens.expiresIn > 0 {
            self = .tokens(tokens)
        } else if (400..<500).contains(answer.status), let refusal = try? JSONDecoder().decode(Refusal.self, from: answer.body) {
            self = .refused(error: refusal.error)
        } else {
            self = .unavailable
        }
    }
}
