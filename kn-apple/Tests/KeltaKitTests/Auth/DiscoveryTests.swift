import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// Spec p8/03 R26: discovery is read and checked before the browser opens.
struct DiscoveryTests {
    @Test func acceptsTheWorkspacesIssuer() async throws {
        let stand = Stand()
        let context = try await stand.context()
        #expect(context.issuer == stand.fixture.issuer)
        #expect(context.clientId == "kelta-native")
        #expect(context.redirectURI == "test.kn-apple.unsigned:/acme/auth/callback")
    }

    @Test func refusesAnotherIssuer() async {
        let stand = Stand()
        stand.fixture.changeDiscovery(["issuer": "https://evil.example/acme"])
        await #expect(throws: SignInError.issuerMismatch) { try await stand.context() }
    }

    @Test func refusesHttpEndpointsOffLoopback() async {
        let stand = Stand()
        stand.fixture.changeDiscovery(["token_endpoint": "http://\(stand.fixture.host)/acme/oauth2/token"])
        await #expect(throws: SignInError.issuerMismatch) { try await stand.context() }
        let metadata = try! JSONDecoder().decode(IssuerMetadata.self, from: Data("""
        {"issuer":"http://localhost:8080/acme","authorization_endpoint":"http://localhost:8080/acme/oauth2/authorize",
         "token_endpoint":"http://localhost:8080/acme/oauth2/token","revocation_endpoint":"http://localhost:8080/acme/oauth2/revoke",
         "jwks_uri":"http://localhost:8080/acme/oauth2/jwks","dpop_signing_alg_values_supported":["ES256"]}
        """.utf8))
        // Loopback http is a Debug build's only exception (p8/02 R20).
        #expect(throws: Never.self) { try Discovery.check(metadata, issuer: "http://localhost:8080/acme", allowLoopbackHTTP: true) }
        #expect(throws: DiscoveryError.issuerMismatch) { try Discovery.check(metadata, issuer: "http://localhost:8080/acme", allowLoopbackHTTP: false) }
    }

    @Test func refusesAProviderWithoutES256() async {
        let stand = Stand()
        stand.fixture.changeDiscovery(["dpop_signing_alg_values_supported": ["RS256"]])
        await #expect(throws: SignInError.noDpop) { try await stand.context() }
        stand.fixture.changeDiscovery(["dpop_signing_alg_values_supported": NSNull()])
        await #expect(throws: SignInError.noDpop) { try await stand.context() }
    }

    @Test func theClientIdComesFromShellConfig() {
        #expect(SignInContext.clientId(ShellConfig(issuerBase: "https://a.example", clientId: "kelta-platform", version: "1")) == "kelta-native")
        #expect(SignInContext.clientId(ShellConfig(issuerBase: "https://a.example", clientId: "kelta-platform", version: "1", nativeClientId: "acme-app")) == "acme-app")
        #expect(Discovery.issuer(ShellConfig(issuerBase: "https://a.example/", clientId: "x", version: "1"), workspace()) == "https://a.example/acme")
    }

    @Test func theSchemeIsTheBundleIdLowerCased() {
        #expect(SignInContext.appScheme(bundleId: "io.Kelta.App") == "io.kelta.app")
        #expect(SignInContext.appScheme(bundleId: "noDot") == nil)
        #expect(SignInContext.appScheme(bundleId: "9.starts.with.digit") == nil)
    }

    @Test func unreachableIsUnavailable() async {
        let stand = Stand()
        stand.fixture.setOffline(true)
        await #expect(throws: SignInError.unavailable) { try await stand.context() }
    }
}
