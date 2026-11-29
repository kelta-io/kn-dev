import Foundation
@testable import KeltaKit

/// kn-dev's root, for the shared contracts the tests read in place (kn-protocol, the catalog).
let repoRoot = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

func readJSON(_ relative: String) throws -> Any {
    try JSONSerialization.jsonObject(with: Data(contentsOf: repoRoot.appendingPathComponent(relative)))
}

/// A `URLProtocol` that answers from one handler and records each request. Tests that use it
/// run in one serialized suite.
final class StubProtocol: URLProtocol, @unchecked Sendable {
    struct Seen: Sendable {
        var request: URLRequest
        var body: Data?
    }

    nonisolated(unsafe) static var handler: (@Sendable (URLRequest) -> (Int, [String: String], Data)?)?
    nonisolated(unsafe) static var seen: [Seen] = []
    private static let lock = NSLock()

    static func reset(_ handler: @escaping @Sendable (URLRequest) -> (Int, [String: String], Data)?) {
        lock.withLock {
            self.handler = handler
            seen = []
        }
    }

    static var requests: [Seen] { lock.withLock { seen } }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        let body = request.httpBody ?? request.httpBodyStream.map { stream in
            stream.open()
            defer { stream.close() }
            var data = Data()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while stream.hasBytesAvailable {
                let count = stream.read(&buffer, maxLength: buffer.count)
                if count <= 0 { break }
                data.append(buffer, count: count)
            }
            return data
        }
        let handler = Self.lock.withLock { () -> (@Sendable (URLRequest) -> (Int, [String: String], Data)?)? in
            Self.seen.append(Seen(request: request, body: body))
            return Self.handler
        }
        // No answer: the request hangs until its timeout.
        guard let answer = handler?(request) else { return }
        let response = HTTPURLResponse(url: request.url!, statusCode: answer.0, httpVersion: "HTTP/1.1", headerFields: answer.1)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: answer.2)
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}
}

/// The native-auth slice's place: a fixed token, counting `unauthorized()`.
actor FixedAuth: AuthPort {
    let token: String?
    private(set) var unauthorizedCalls = 0

    init(token: String?) { self.token = token }

    func accessToken() async throws(AuthError) -> String {
        guard let token else { throw .signedOut }
        return token
    }

    func unauthorized() async { unauthorizedCalls += 1 }
}

func workspace(_ text: String = "https://kelta.example/acme") -> WorkspaceURL {
    try! WorkspaceURL.parse(text)
}

let testApp = AppIdentity(name: "Kelta", version: "2026.11.1", os: "macOS 26.0")

func stubbedHttp(_ ws: WorkspaceURL = workspace(), auth: (any AuthPort)? = FixedAuth(token: "tok-123")) -> WorkspaceHttp {
    WorkspaceHttp(workspace: ws, auth: auth, app: testApp, languages: { ["en-GB", "fr"] }) { configuration in
        configuration.protocolClasses = [StubProtocol.self]
    }
}
