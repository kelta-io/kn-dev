import CryptoKit
import Foundation
import Testing
@testable import KeltaKit
import KeltaKitTesting

/// Spec p8/03 R27, R28: the code flow in the system browser session, against `FixtureIssuer`.
struct SignInTests {
    private func query(_ url: URL) -> [String: String] {
        var out: [String: String] = [:]
        for item in URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? [] { out[item.name] = item.value }
        return out
    }

    @Test func theAuthorizeURLHoldsS256StateNonceAndDpopJkt() async throws {
        let stand = Stand()
        let context = try await stand.context()
        let browser = FixtureBrowser(issuer: stand.fixture)
        let signedIn = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: browser)
        let url = try #require(browser.authorizeURLs.first)
        let q = query(url)
        #expect(url.absoluteString.hasPrefix(stand.fixture.authorizationEndpoint + "?"))
        #expect(q["client_id"] == "kelta-native")
        #expect(q["response_type"] == "code")
        #expect(q["scope"] == "openid profile email")
        #expect(q["redirect_uri"] == "test.kn-apple.unsigned:/acme/auth/callback")
        #expect(q["code_challenge_method"] == "S256")
        #expect(q["code_challenge"]?.count == 43)
        #expect(q["state"]?.count == 22)
        #expect(q["nonce"]?.count == 22)
        #expect(q["dpop_jkt"] == PublicJWK(signedIn.key.publicKey).thumbprint)
        #expect(q["prompt"] == nil)
        // No secret in the URL.
        #expect(q["code_verifier"] == nil)
        #expect(signedIn.record.issuer == stand.fixture.issuer)
        #expect(signedIn.record.clientId == "kelta-native")
        #expect(signedIn.record.dpopKey.kind == .software)
        #expect(!signedIn.accessToken.isEmpty)
    }

    @Test func signInAsSomeoneElseSendsPromptLogin() async throws {
        let stand = Stand()
        let context = try await stand.context()
        let browser = FixtureBrowser(issuer: stand.fixture)
        _ = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: browser, prompt: .login)
        #expect(query(try #require(browser.authorizeURLs.first))["prompt"] == "login")
    }

    /// kn-dev spec p9/02 C16: `shell.switch-assignment` re-authorizes so kn-identity's picker
    /// chooses the assignment (R11 (a)); the code flow is otherwise the same.
    @Test func switchAssignmentSendsPromptSelectAccount() async throws {
        let stand = Stand()
        let context = try await stand.context()
        let browser = FixtureBrowser(issuer: stand.fixture)
        let signedIn = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: browser, prompt: .selectAccount)
        let q = query(try #require(browser.authorizeURLs.first))
        #expect(q["prompt"] == "select_account")
        #expect(q["code_challenge_method"] == "S256")
        #expect(q["dpop_jkt"] == PublicJWK(signedIn.key.publicKey).thumbprint)
        #expect(!signedIn.accessToken.isEmpty)
    }

    @Test func aWrongStateOrIssIsRefused() async throws {
        let stand = Stand()
        let context = try await stand.context()
        let fixture = stand.fixture
        for change in [("state", "forged"), ("iss", "https://evil.example/acme")] {
            let browser = FixtureBrowser(issuer: fixture, outcome: .callback { url in
                var callback = URLComponents(url: fixture.authorize(url)!, resolvingAgainstBaseURL: false)!
                callback.queryItems = callback.queryItems!.map { $0.name == change.0 ? URLQueryItem(name: change.0, value: change.1) : $0 }
                return callback.url!
            })
            await #expect(throws: SignInError.failed) {
                try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: browser)
            }
        }
        // Another redirect path (another workspace's callback) is refused too.
        let browser = FixtureBrowser(issuer: fixture, outcome: .callback { url in
            URL(string: fixture.authorize(url)!.absoluteString.replacingOccurrences(of: ":/acme/", with: ":/other/"))!
        })
        await #expect(throws: SignInError.failed) {
            try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: browser)
        }
        // No code was redeemed.
        #expect(!fixture.requests.contains("POST /acme/oauth2/token"))
    }

    @Test func anErrorCallbackShowsTheMessageKeyOnly() async throws {
        let stand = Stand()
        let context = try await stand.context()
        let issuer = stand.fixture.issuer
        for (error, expected) in [("access_denied", SignInError.denied), ("server_error", SignInError.failed)] {
            let browser = FixtureBrowser(issuer: stand.fixture, outcome: .callback { url in
                let state = URLComponents(url: url, resolvingAgainstBaseURL: false)!.queryItems!.first { $0.name == "state" }!.value!
                var callback = URLComponents(string: "test.kn-apple.unsigned:/acme/auth/callback")!
                callback.queryItems = [
                    URLQueryItem(name: "error", value: error),
                    URLQueryItem(name: "error_description", value: "<script>raw text</script>"),
                    URLQueryItem(name: "state", value: state),
                    URLQueryItem(name: "iss", value: issuer),
                ]
                return callback.url!
            })
            do {
                _ = try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: browser)
                Issue.record("signed in")
            } catch {
                #expect(error == expected)
                #expect(error.messageKey?.hasPrefix("shell.native.signIn.") == true)
            }
        }
    }

    @Test func cancelReturnsWithNoMessage() async throws {
        let stand = Stand()
        let context = try await stand.context()
        await #expect(throws: SignInError.cancelled) {
            try await SignIn(context: context, transport: stand.transport, keys: softwareKeys).run(with: FixtureBrowser(issuer: stand.fixture, outcome: .cancel))
        }
        #expect(SignInError.cancelled.messageKey == nil)
    }

    @Test func theIDTokensNonceAndAudAreChecked() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func token(_ claims: [String: Any]) -> String {
            let body = try! JSONSerialization.data(withJSONObject: claims)
            return "\(Base64URL.encode(Data(#"{"alg":"ES256"}"#.utf8))).\(Base64URL.encode(body)).c2ln"
        }
        let good: [String: Any] = ["iss": "https://a.example/acme", "sub": "u", "aud": "kelta-native", "nonce": "n1", "exp": 1_800_000_900, "iat": 1_800_000_000]
        func accepts(_ change: [String: Any]) -> Bool {
            let claims = IDTokenClaims.of(token(good.merging(change) { _, new in new }))
            return claims?.accepts(issuer: "https://a.example/acme", clientId: "kelta-native", nonce: "n1", now: now) ?? false
        }
        #expect(accepts([:]))
        #expect(!accepts(["nonce": "other"]))
        #expect(!accepts(["aud": "kelta-platform"]))
        #expect(!accepts(["iss": "https://evil.example/acme"]))
        #expect(!accepts(["exp": 1_799_999_000]))
        #expect(!accepts(["iat": 1_800_001_000]))
        #expect(accepts(["aud": ["kelta-native", "other"], "azp": "kelta-native"]))
        #expect(!accepts(["aud": ["kelta-native", "other"]]))
        #expect(IDTokenClaims.of("not.a.jwt") == nil)
    }

    @Test func aReleaseBuildRefusesWithoutTheSecureEnclave() async throws {
        let stand = Stand()
        let context = try await stand.context()
        await #expect(throws: SignInError.noSecureHardware) {
            try await SignIn(context: context, transport: stand.transport, keys: .release(secureEnclaveAvailable: false)).run(with: FixtureBrowser(issuer: stand.fixture))
        }
        #expect(throws: DPoPKeyError.noSecureHardware) { try KeyMaker.release(secureEnclaveAvailable: false).make() }
        // And a stored software key is never restored by a Release build.
        let software = try softwareKeys.make()
        #expect(throws: DPoPKeyError.unusable) { try KeyMaker.release(secureEnclaveAvailable: false).restore(software.stored) }
    }
}

/// Spec p8/03 R7: KeltaKit's proofs and `FixtureIssuer`'s checks agree with kn-protocol's vectors.
struct DPoPVectorTests {
    @Test func theFixtureChecksEveryVectorAsTheIssuerDoes() throws {
        let file = try #require(try readJSON("kn-protocol/schemas/identity/dpop-proof-vectors.json") as? [String: Any])
        let now = Date(timeIntervalSince1970: try #require(file["now"] as? Double))
        let htu = try #require(file["htu"] as? String)
        let maxAge = try #require(file["maxAgeSeconds"] as? Int)
        let cases = try #require(file["cases"] as? [[String: Any]])
        #expect(cases.count > 5)
        for item in cases {
            let name = item["name"] as? String ?? "?"
            let proof = try #require(item["proof"] as? String)
            let checked = DPoPProofCheck.verify(proof, method: "POST", url: htu, now: now, maxAgeSeconds: maxAge)
            #expect(checked?.jkt == item["jkt"] as? String, "\(name)")
        }
    }

    @Test func aProofOfTheSignerVerifies() throws {
        let key = try softwareKeys.make()
        let fixed = Date(timeIntervalSince1970: 1_800_000_000)
        let signer = DPoPSigner(key: key) { fixed }
        let url = URL(string: "https://auth.example.test/acme/oauth2/token?x=1#f")!
        let proof = try signer.proof(method: "POST", url: url)
        let checked = DPoPProofCheck.verify(proof, method: "POST", url: "https://auth.example.test/acme/oauth2/token", now: fixed, maxAgeSeconds: 60)
        #expect(checked?.jkt == signer.jkt)
        // A fresh jti per proof.
        let other = try signer.proof(method: "POST", url: url)
        #expect(DPoPProofCheck.verify(other, method: "POST", url: "https://auth.example.test/acme/oauth2/token", now: fixed, maxAgeSeconds: 60)?.jti != checked?.jti)
        // Another key's thumbprint differs: two workspaces are unlinkable by key (R30).
        #expect(DPoPSigner(key: try softwareKeys.make()).jkt != signer.jkt)
    }

    @Test func theThumbprintIsRFC7638s() {
        // RFC 7638 §3.1's member order over P-256 (the RFC's own example is RSA): the vectors' key.
        let jwk = PublicJWK(kty: "EC", crv: "P-256", x: "yO9-27xKbzw8lohpPlc127dJsLPoHGV4ckCcsCV9QnI", y: "4Vv0S0z9T3B7Ua19ugu0xuCACpAhUObcsvgZdVkAC8U")
        #expect(jwk.thumbprint == "2yv6ZpzKNMSqMD133BZrbjjerd8UsFLiaUOfUDUUwtw")
        #expect(jwk.publicKey != nil)
    }
}
