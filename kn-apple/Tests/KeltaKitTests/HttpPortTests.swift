import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// Spec p8/02 R20 and R57: the HTTP port and the workspace probe, on a `URLProtocol` stub.
@Suite(.serialized)
struct HttpPortTests {
    let ok: @Sendable (URLRequest) -> (Int, [String: String], Data)? = { _ in (200, ["Content-Type": "application/vnd.api+json"], Data("{}".utf8)) }

    @Test func refusesAnotherOrigin() async {
        StubProtocol.reset(ok)
        let http = stubbedHttp()
        for other in ["https://evil.example/acme/api/me", "http://kelta.example/acme/api/me", "https://kelta.example:8443/acme/api/me"] {
            await #expect(throws: HttpPortError.refusedOrigin(other)) {
                try await http.send(HttpRequest(method: "GET", url: URL(string: other)!, timeoutMs: 1_000))
            }
        }
        #expect(StubProtocol.requests.isEmpty)
    }

    @Test func sendsBearerAcceptAndNoCookie() async throws {
        StubProtocol.reset(ok)
        let http = stubbedHttp()
        let response = try await http.send(HttpRequest(
            method: "GET",
            url: URL(string: "https://kelta.example/acme/api/me")!,
            headers: ["Cookie": "session=1", "Authorization": "Bearer forged", "X-Request": "a"],
            timeoutMs: 5_000
        ))
        #expect(response.status == 200)
        let sent = try #require(StubProtocol.requests.first).request
        #expect(sent.value(forHTTPHeaderField: "Authorization") == "Bearer tok-123")
        #expect(sent.value(forHTTPHeaderField: "Accept") == "application/vnd.api+json")
        #expect(sent.value(forHTTPHeaderField: "Accept-Language") == "en-GB, fr;q=0.9")
        #expect(sent.value(forHTTPHeaderField: "User-Agent") == "Kelta/2026.11.1 (macOS 26.0)")
        #expect(sent.value(forHTTPHeaderField: "Cookie") == nil)
        #expect(sent.value(forHTTPHeaderField: "X-Request") == "a")
        #expect(sent.timeoutInterval == 5)
    }

    @Test func sendsNoAuthorizationBeforeSignIn() async throws {
        StubProtocol.reset(ok)
        _ = try await stubbedHttp(auth: nil).send(HttpRequest(method: "GET", url: URL(string: "https://kelta.example/ui/shell/config.json")!, timeoutMs: 1_000))
        #expect(try #require(StubProtocol.requests.first).request.value(forHTTPHeaderField: "Authorization") == nil)
    }

    @Test func passesAnyStatusToTheCore() async throws {
        StubProtocol.reset { _ in (401, ["WWW-Authenticate": "Bearer"], Data()) }
        let response = try await stubbedHttp().send(HttpRequest(method: "GET", url: URL(string: "https://kelta.example/acme/api/me")!, timeoutMs: 1_000))
        #expect(response.status == 401)
        #expect(response.headers["www-authenticate"] == "Bearer")
    }

    @Test func sendsTheCoresTimeoutAndFailsAtIt() async {
        StubProtocol.reset { _ in nil }
        let http = stubbedHttp()
        let started = ContinuousClock.now
        await #expect(throws: HttpPortError.timedOut) {
            try await http.send(HttpRequest(method: "GET", url: URL(string: "https://kelta.example/acme/api/slow")!, timeoutMs: 200))
        }
        let elapsed = ContinuousClock.now - started
        #expect(elapsed < .seconds(3))
    }

    @Test func refusesARequestWithoutATimeout() async {
        StubProtocol.reset(ok)
        await #expect(throws: HttpPortError.invalidRequest("a request needs a timeout")) {
            try await stubbedHttp().send(HttpRequest(method: "GET", url: URL(string: "https://kelta.example/acme/api/me")!, timeoutMs: 0))
        }
    }

    @Test func presignedUploadCarriesOnlyItsHeadersAndNoAuthorization() async throws {
        StubProtocol.reset { _ in (200, [:], Data()) }
        let http = stubbedHttp()
        let link = URL(string: "https://files.example/bucket/key?X-Amz-Signature=abc")!
        _ = try await http.upload(
            HttpRequest(method: "PUT", url: link, headers: ["Content-Type": "image/png", "x-amz-checksum-sha256": "q=="], body: Data([1, 2, 3]), timeoutMs: 30_000),
            allowedOrigins: ["https://files.example"]
        )
        let sent = try #require(StubProtocol.requests.first)
        #expect(sent.request.httpMethod == "PUT")
        #expect(sent.request.value(forHTTPHeaderField: "Authorization") == nil)
        #expect(sent.request.value(forHTTPHeaderField: "Accept-Language") == nil)
        #expect(sent.request.value(forHTTPHeaderField: "Content-Type") == "image/png")
        #expect(sent.request.value(forHTTPHeaderField: "x-amz-checksum-sha256") == "q==")
        #expect(sent.body == Data([1, 2, 3]))
    }

    @Test func presignedUploadOutsideTheConnectOriginsIsRefused() async {
        StubProtocol.reset(ok)
        let http = stubbedHttp()
        await #expect(throws: HttpPortError.refusedUploadOrigin("https://other.example/key")) {
            try await http.upload(HttpRequest(method: "PUT", url: URL(string: "https://other.example/key")!, timeoutMs: 1_000), allowedOrigins: ["https://files.example"])
        }
        await #expect(throws: HttpPortError.refusedUploadOrigin("http://files.example/key")) {
            try await http.upload(HttpRequest(method: "PUT", url: URL(string: "http://files.example/key")!, timeoutMs: 1_000), allowedOrigins: ["http://files.example"])
        }
        #expect(StubProtocol.requests.isEmpty)
    }

    // R57: the workspace screen reads the shell config before handing off to sign-in.

    @Test func readsShellConfig() async throws {
        StubProtocol.reset { request in
            guard request.url?.path == "/ui/shell/config.json" else { return (404, [:], Data()) }
            return (200, ["Content-Type": "application/json"], Data(#"{"issuerBase":"https://kelta.example/auth","clientId":"kelta-platform","version":"1.0.0"}"#.utf8))
        }
        let config = try await WorkspaceProbe.readShellConfig(workspace(), http: stubbedHttp(auth: nil))
        #expect(config.issuerBase == "https://kelta.example/auth")
        #expect(try #require(StubProtocol.requests.first).request.value(forHTTPHeaderField: "Accept") == "application/json")
    }

    @Test func refusesANonHttpsIssuer() async {
        StubProtocol.reset { _ in (200, [:], Data(#"{"issuerBase":"http://kelta.example/auth","clientId":"kelta-platform","version":"1.0.0"}"#.utf8)) }
        await #expect(throws: WorkspaceProbeError.insecureIssuer) {
            try await WorkspaceProbe.readShellConfig(workspace(), http: stubbedHttp(auth: nil))
        }
    }

    @Test func aLoopbackHttpIssuerOnlyWhereAllowed() async throws {
        StubProtocol.reset { _ in (200, [:], Data(#"{"issuerBase":"http://localhost:8081","clientId":"kelta-platform","version":"1.0.0"}"#.utf8)) }
        await #expect(throws: WorkspaceProbeError.insecureIssuer) {
            try await WorkspaceProbe.readShellConfig(workspace(), http: stubbedHttp(auth: nil), allowLoopbackHTTP: false)
        }
        let config = try await WorkspaceProbe.readShellConfig(workspace(), http: stubbedHttp(auth: nil), allowLoopbackHTTP: true)
        #expect(config.issuerBase == "http://localhost:8081")
    }

    @Test func aMissingConfigIsAStatus() async {
        StubProtocol.reset { _ in (404, [:], Data()) }
        await #expect(throws: WorkspaceProbeError.status(404)) {
            try await WorkspaceProbe.readShellConfig(workspace(), http: stubbedHttp(auth: nil))
        }
    }

    /// Spec p8/03 R37: a 401 asks the Auth port once and resends once.
    @Test func a401RefreshesOnceAndResendsOnce() async throws {
        StubProtocol.reset { request in
            request.value(forHTTPHeaderField: "Authorization") == "Bearer tok-1" ? (401, [:], Data()) : (200, [:], Data("{}".utf8))
        }
        let auth = StubAuth(tokens: ["tok-1", "tok-2"])
        let response = try await stubbedHttp(auth: auth).send(HttpRequest(method: "POST", url: URL(string: "https://kelta.example/acme/api/things")!, body: Data("x".utf8), timeoutMs: 1_000))
        #expect(response.status == 200)
        #expect(StubProtocol.requests.map { $0.request.value(forHTTPHeaderField: "Authorization") } == ["Bearer tok-1", "Bearer tok-2"])
        #expect(StubProtocol.requests.last?.body == Data("x".utf8))
        #expect(await auth.refreshes == 1)
        #expect(await auth.unauthorizedCalls == 0)
    }

    @Test func aSecond401CallsUnauthorizedAndTheCoreGetsThe401() async throws {
        StubProtocol.reset { _ in (401, [:], Data()) }
        let auth = StubAuth(tokens: ["tok-1", "tok-2"])
        let response = try await stubbedHttp(auth: auth).send(HttpRequest(method: "GET", url: URL(string: "https://kelta.example/acme/api/me")!, timeoutMs: 1_000))
        #expect(response.status == 401)
        #expect(StubProtocol.requests.count == 2)
        #expect(await auth.unauthorizedCalls == 1)
    }

    @Test func a401WithAnOldTokenUsesTheNewerTokenWithoutARefresh() async throws {
        // The port asks `rejected(token:)` with the token it sent; the real WorkspaceAuth answers a
        // newer token without a refresh (WorkspaceAuthTests), the stub moves only on the current one.
        StubProtocol.reset { request in
            request.value(forHTTPHeaderField: "Authorization") == "Bearer tok-1" ? (401, [:], Data()) : (200, [:], Data())
        }
        let auth = StubAuth(tokens: ["tok-1", "tok-2"])
        _ = try await auth.rejected(token: "tok-1")
        #expect(await auth.refreshes == 1)
        _ = try await auth.rejected(token: "tok-1")
        #expect(await auth.refreshes == 1)
        #expect(await auth.current == "tok-2")
    }

    @Test func noRetryWhenTheSessionCannotRefresh() async throws {
        StubProtocol.reset { _ in (401, [:], Data()) }
        let auth = StubAuth(tokens: ["tok-1"], failure: nil)
        let response = try await stubbedHttp(auth: auth).send(HttpRequest(method: "GET", url: URL(string: "https://kelta.example/acme/api/me")!, timeoutMs: 1_000))
        #expect(response.status == 401)
        #expect(StubProtocol.requests.count == 1)
    }
}
