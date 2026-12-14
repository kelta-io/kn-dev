// The HTTP port (kn-dev spec p8/02 R20, C2): the core never opens a socket. Every request it
// makes reaches the network here, over one ephemeral `URLSession` per workspace, to the
// workspace's own origin only, with the timeout the core passes (rule 8).
import Foundation

/// One request as the core hands it to the host.
public struct HttpRequest: Sendable, Equatable {
    public var method: String
    public var url: URL
    public var headers: [String: String]
    public var body: Data?
    /// The core's timeout for this request (rule 8). Never zero: a request always has one.
    public var timeoutMs: UInt32

    public init(method: String, url: URL, headers: [String: String] = [:], body: Data? = nil, timeoutMs: UInt32) {
        self.method = method
        self.url = url
        self.headers = headers
        self.body = body
        self.timeoutMs = timeoutMs
    }
}

/// The answer the host hands back to the core, any status included: the core decides what a
/// status means, never the host.
public struct HttpResponse: Sendable, Equatable {
    public var status: Int
    public var headers: [String: String]
    public var body: Data

    public init(status: Int, headers: [String: String] = [:], body: Data = Data()) {
        self.status = status
        self.headers = headers
        self.body = body
    }
}

/// Why the port sent nothing, or why the transfer did not finish.
public enum HttpPortError: Error, Equatable, Sendable {
    /// The URL's origin is not the workspace's (ops/ui-portability R24).
    case refusedOrigin(String)
    /// A presigned upload to an origin outside `edge.connect-origins`.
    case refusedUploadOrigin(String)
    /// A request with no timeout, or one the port cannot express.
    case invalidRequest(String)
    /// The core's timeout passed.
    case timedOut
    /// The network failed before an answer.
    case network(String)
    /// The read was cancelled (its session closed, R12).
    case cancelled
}

/// What the core calls for every request (a uniffi foreign trait once the core exists, R20).
public protocol HttpPort: Sendable {
    func send(_ request: HttpRequest) async throws(HttpPortError) -> HttpResponse
    /// One `PUT` of a file to a presigned link (p2/45 R4): only the listed headers, no
    /// `Authorization`, no cookie, and an origin from `edge.connect-origins`.
    func upload(_ request: HttpRequest, allowedOrigins: Set<String>) async throws(HttpPortError) -> HttpResponse
}

/// A workspace origin (`scheme://host[:port]`), compared as the web compares origins.
public struct Origin: Hashable, Sendable, CustomStringConvertible {
    public let scheme: String
    public let host: String
    public let port: Int?

    public init?(_ url: URL) {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let scheme = components.scheme?.lowercased(), let host = components.host?.lowercased(), !host.isEmpty
        else { return nil }
        self.scheme = scheme
        self.host = host
        let defaultPort = scheme == "https" ? 443 : scheme == "http" ? 80 : nil
        self.port = components.port == defaultPort ? nil : components.port
    }

    public init?(_ text: String) {
        guard let url = URL(string: text) else { return nil }
        self.init(url)
    }

    public var description: String {
        let hostPart = host.contains(":") ? "[\(host)]" : host
        return port.map { "\(scheme)://\(hostPart):\($0)" } ?? "\(scheme)://\(hostPart)"
    }
}

/// What loads one request: the port's own `URLSession`, or, in a Debug build's fixture mode on
/// the watch, the fixture issuer in process (watchOS proxies `URLSession` through the system and
/// ignores a configuration's `protocolClasses`).
public protocol HttpLoader: Sendable {
    func load(_ request: URLRequest) async throws -> (Data, URLResponse)
}

struct SessionLoader: HttpLoader {
    let session: URLSession
    func load(_ request: URLRequest) async throws -> (Data, URLResponse) { try await session.data(for: request) }
}

/// The apple implementation of the HTTP port for one workspace.
public final class WorkspaceHttp: HttpPort {
    private let origin: Origin
    private let auth: (any AuthPort)?
    private let session: URLSession
    private let loader: any HttpLoader
    private let userAgent: String
    private let languages: @Sendable () -> [String]

    /// - Parameters:
    ///   - workspace: the workspace whose origin is the only one this port reaches.
    ///   - auth: the token source; `nil` before sign-in (shell config, R57).
    ///   - app: the app's name and version for `User-Agent` (no device id).
    ///   - configure: a test's hook on the session configuration (a `URLProtocol` stub).
    ///   - loader: a test's loader in place of the session (the watch's fixture mode).
    public init(
        workspace: WorkspaceURL,
        auth: (any AuthPort)?,
        app: AppIdentity,
        languages: @escaping @Sendable () -> [String] = { Locale.preferredLanguages },
        configure: (URLSessionConfiguration) -> Void = { _ in },
        loader: (any HttpLoader)? = nil
    ) {
        self.origin = workspace.origin
        self.auth = auth
        self.userAgent = app.userAgent
        self.languages = languages
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.httpCookieAcceptPolicy = .never
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configure(configuration)
        let session = URLSession(configuration: configuration)
        self.session = session
        self.loader = loader ?? SessionLoader(session: session)
    }

    deinit {
        session.invalidateAndCancel()
    }

    public func send(_ request: HttpRequest) async throws(HttpPortError) -> HttpResponse {
        guard let target = Origin(request.url), target == origin else {
            throw .refusedOrigin(request.url.absoluteString)
        }
        var urlRequest = try prepare(request)
        // JSON:API unless the core asked for another type (a static file such as the shell config).
        if urlRequest.value(forHTTPHeaderField: "Accept") == nil {
            urlRequest.setValue("application/vnd.api+json", forHTTPHeaderField: "Accept")
        }
        urlRequest.setValue(acceptLanguage(), forHTTPHeaderField: "Accept-Language")
        guard let auth else { return try await perform(urlRequest) }
        let prepared = urlRequest
        // kn-dev spec p9/13 R20: a switch of assignment cancels every request in flight first.
        guard let registry = auth.requests else { return try await authorized(prepared, auth) }
        let task = Task { () -> Result<HttpResponse, HttpPortError> in
            do throws(HttpPortError) {
                return .success(try await self.authorized(prepared, auth))
            } catch {
                return .failure(error)
            }
        }
        let id = registry.add { task.cancel() }
        defer { registry.remove(id) }
        let result = await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
        return try result.get()
    }

    /// One request with the session's bearer: a `401` asks the Auth port once and resends once.
    private func authorized(_ prepared: URLRequest, _ auth: any AuthPort) async throws(HttpPortError) -> HttpResponse {
        var urlRequest = prepared
        let token: String
        do {
            token = try await auth.accessToken()
        } catch {
            throw .network("no access token")
        }
        if Task.isCancelled { throw .cancelled }
        urlRequest.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        let first = try await perform(urlRequest)
        guard first.status == 401 else { return first }
        // A cancelled request is never retried (p9/13 R20).
        if Task.isCancelled { throw .cancelled }
        // p8/03 R37: a 401 asks the Auth port once (a refresh, or a newer token) and resends once.
        let next: String
        do {
            next = try await auth.rejected(token: token)
        } catch .switched {
            // Refused under a binding the session switched away from: never replayed at the new
            // node (p9/13 R20).
            throw .cancelled
        } catch {
            // The session ended or the issuer is unreachable: the core gets the 401.
            return first
        }
        if Task.isCancelled { throw .cancelled }
        urlRequest.setValue("Bearer \(next)", forHTTPHeaderField: "Authorization")
        let second = try await perform(urlRequest)
        if second.status == 401 {
            // A second 401 ends the session; the core gets the 401 for its error state.
            await auth.unauthorized()
        }
        return second
    }

    public func upload(_ request: HttpRequest, allowedOrigins: Set<String>) async throws(HttpPortError) -> HttpResponse {
        guard request.method == "PUT" else { throw .invalidRequest("an upload is one PUT") }
        guard let target = Origin(request.url), target.scheme == "https",
              allowedOrigins.compactMap(Origin.init(_:)).contains(target)
        else {
            throw .refusedUploadOrigin(request.url.absoluteString)
        }
        // Only the link's listed headers: no Authorization, Accept-Language or cookie.
        return try await perform(try prepare(request))
    }

    private func prepare(_ request: HttpRequest) throws(HttpPortError) -> URLRequest {
        guard request.timeoutMs > 0 else { throw .invalidRequest("a request needs a timeout") }
        var urlRequest = URLRequest(url: request.url)
        urlRequest.httpMethod = request.method
        urlRequest.httpShouldHandleCookies = false
        urlRequest.timeoutInterval = TimeInterval(request.timeoutMs) / 1000
        for (name, value) in request.headers where !Self.hostOwned.contains(name.lowercased()) {
            urlRequest.setValue(value, forHTTPHeaderField: name)
        }
        urlRequest.setValue(userAgent, forHTTPHeaderField: "User-Agent")
        urlRequest.httpBody = request.body
        return urlRequest
    }

    /// Headers the host sets itself, never taken from the core's request.
    private static let hostOwned: Set<String> = ["authorization", "cookie", "user-agent", "accept-language"]

    private func acceptLanguage() -> String {
        let tags = languages().prefix(5)
        if tags.isEmpty { return "en" }
        return tags.enumerated().map { index, tag in
            index == 0 ? tag : "\(tag);q=\(String(format: "%.1f", max(0.1, 1.0 - Double(index) * 0.1)))"
        }.joined(separator: ", ")
    }

    private func perform(_ urlRequest: URLRequest) async throws(HttpPortError) -> HttpResponse {
        // The deadline is enforced here too, not only by URLSession's idle timeout.
        let deadline = urlRequest.timeoutInterval
        let loader = self.loader
        let result: Result<(Data, URLResponse), HttpPortError> = await withTaskGroup(of: Result<(Data, URLResponse), HttpPortError>?.self) { group in
            group.addTask {
                do {
                    return .success(try await loader.load(urlRequest))
                } catch let error as URLError {
                    switch error.code {
                    case .timedOut: return .failure(.timedOut)
                    case .cancelled: return .failure(.cancelled)
                    default: return .failure(.network(error.code.rawValue.description))
                    }
                } catch is CancellationError {
                    return .failure(.cancelled)
                } catch {
                    return .failure(.network(String(describing: type(of: error))))
                }
            }
            group.addTask {
                try? await Task.sleep(for: .seconds(deadline))
                return Task.isCancelled ? nil : .failure(.timedOut)
            }
            var outcome: Result<(Data, URLResponse), HttpPortError> = .failure(.cancelled)
            for await next in group {
                if let next {
                    outcome = next
                    break
                }
            }
            group.cancelAll()
            return outcome
        }
        let (data, response) = try result.get()
        guard let http = response as? HTTPURLResponse else { throw .network("not http") }
        var headers: [String: String] = [:]
        for (name, value) in http.allHeaderFields {
            if let name = name as? String, let value = value as? String { headers[name.lowercased()] = value }
        }
        return HttpResponse(status: http.statusCode, headers: headers, body: data)
    }
}

/// The app's own identity for `User-Agent`: name, version and OS, never a device id (R20).
public struct AppIdentity: Sendable, Equatable {
    public var name: String
    public var version: String
    public var os: String

    public init(name: String, version: String, os: String) {
        self.name = name
        self.version = version
        self.os = os
    }

    /// The running app's, from its bundle and the process.
    public static func current(bundle: Bundle = .main) -> AppIdentity {
        let name = (bundle.object(forInfoDictionaryKey: "CFBundleName") as? String) ?? "Kelta"
        let version = (bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "0"
        let system = ProcessInfo.processInfo.operatingSystemVersion
        #if os(macOS)
        let platform = "macOS"
        #elseif os(watchOS)
        let platform = "watchOS"
        #else
        let platform = "iOS"
        #endif
        return AppIdentity(name: name, version: version, os: "\(platform) \(system.majorVersion).\(system.minorVersion)")
    }

    public var userAgent: String {
        let safe = name.filter { $0.isLetter || $0.isNumber || $0 == "-" }
        return "\(safe.isEmpty ? "Kelta" : safe)/\(version) (\(os))"
    }
}
