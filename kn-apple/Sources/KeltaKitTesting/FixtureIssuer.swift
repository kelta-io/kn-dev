// A fixture issuer (kn-dev spec p8/03 R41): a `URLProtocol` that serves discovery, the token
// endpoint (the code with PKCE `S256`, the refresh with R9's retry), revocation and the key set,
// and **verifies** every DPoP proof as kn-identity does (R7), so the real `WorkspaceAuth` is tested
// against it. Each fixture has its own host, so suites may run side by side. The watch's device
// grant (R16–R18) is served too: `device_authorization`, the `device_code` grant with its
// pending, `slow_down`, deny and expiry answers, and the phone's `device-approvals` command.
// Debug builds only (R41): a Release build compiles this target empty, so the app it links
// into carries none of it.
#if DEBUG
import CryptoKit
import Foundation
import KeltaKit

/// RFC 9449 §4.3's checks of one proof, in R7's order, without the replay check (which needs
/// the issuer's memory). The same cases as kn-protocol's `schemas/identity/dpop-proof-vectors.json`.
public enum DPoPProofCheck {
    public struct Checked: Equatable, Sendable {
        public let jkt: String
        public let jti: String
    }

    public static func verify(_ proof: String, method: String, url: String, now: Date, maxAgeSeconds: Int) -> Checked? {
        guard let jws = CompactJWS(proof),
              let header = try? JSONSerialization.jsonObject(with: jws.header) as? [String: Any],
              let claims = try? JSONSerialization.jsonObject(with: jws.payload) as? [String: Any],
              header["typ"] as? String == "dpop+jwt", header["alg"] as? String == "ES256",
              let jwkObject = header["jwk"] as? [String: Any], jwkObject["d"] == nil,
              let kty = jwkObject["kty"] as? String, let crv = jwkObject["crv"] as? String,
              let x = jwkObject["x"] as? String, let y = jwkObject["y"] as? String
        else { return nil }
        let jwk = PublicJWK(kty: kty, crv: crv, x: x, y: y)
        guard let key = jwk.publicKey,
              let signature = try? P256.Signing.ECDSASignature(rawRepresentation: jws.signature),
              key.isValidSignature(signature, for: jws.signingInput),
              claims["htm"] as? String == method, claims["htu"] as? String == url,
              claims["ath"] == nil,
              let iat = (claims["iat"] as? NSNumber)?.intValue,
              // kn-identity's window: up to `maxAgeSeconds` old, at most 5 s ahead.
              iat >= Int(now.timeIntervalSince1970) - maxAgeSeconds, iat <= Int(now.timeIntervalSince1970) + 5,
              let jti = claims["jti"] as? String, (16...64).contains(jti.count)
        else { return nil }
        return Checked(jkt: jwk.thumbprint, jti: jti)
    }
}

public final class FixtureIssuer: @unchecked Sendable {
    /// What the next token endpoint call answers instead of the issuer's own logic.
    public enum Scripted: Sendable {
        /// A status and a JSON body.
        case answer(Int, [String: String])
        /// No answer: the call reaches its deadline.
        case hang
    }

    public let host: String
    public let slug: String
    public let clientId: String
    public let accessTTL: Int
    public let refreshExpiresIn: Int?
    public var issuer: String { "https://\(host)/\(slug)" }
    public var tokenEndpoint: String { "\(issuer)/oauth2/token" }
    public var revocationEndpoint: String { "\(issuer)/oauth2/revoke" }
    public var authorizationEndpoint: String { "\(issuer)/oauth2/authorize" }
    public var deviceAuthorizationEndpoint: String { "\(issuer)/oauth2/device_authorization" }
    /// The device client's name, as kn-identity's `device-approvals` answer names it.
    public static let deviceClientName = "Kelta Watch"

    private struct Code {
        let challenge: String
        let jkt: String
        let redirect: String
        let nonce: String
        let clientId: String
    }

    private struct DeviceCode {
        let userCode: String
        let jkt: String
        let expiresAt: Date
        var state: String = "pending"
        var lastPoll: Date?
        var interval: Int
    }

    private struct Family {
        let jkt: String
        var current: String
        var previous: String?
        var revoked = false
    }

    private let lock = NSLock()
    private let signingKey = P256.Signing.PrivateKey()
    private var codes: [String: Code] = [:]
    private var families: [Int: Family] = [:]
    private var tokenFamily: [String: Int] = [:]
    private var seenJti: Set<String> = []
    private var script: [Scripted] = []
    private var counter = 0
    private var delay: TimeInterval = 0
    private var discoveryChange: [String: Any] = [:]
    private var calls: [String] = []
    private var timeouts: [TimeInterval] = []
    private var revokedTokens: [String] = []
    private var issued: [String] = []
    private var refreshRequests = 0
    private var offline = false
    private var servedWorkspace: FixtureWorkspace?
    private var deviceCodes: [String: DeviceCode] = [:]
    private var accessTokens: Set<String> = []
    private var approvals: [String] = []
    private var deviceInterval = 5
    private var deviceTTL = 600
    private var autoApprove = false
    private var documents: [String: Any] = [:]
    private var liveAssignments: Set<String> = []
    private var stepUpAssignments: Set<String> = []
    private var switchTargets: [String] = []

    nonisolated(unsafe) private static var active: [String: FixtureIssuer] = [:]
    private static let registry = NSLock()

    /// The fixture's clock: proofs are checked against it, and tokens dated by it.
    private let now: @Sendable () -> Date

    /// - Parameter host: the fixture's host; by default a fresh one per fixture. The app's fixture
    ///   mode names one, so the workspace URL a UI test types is known.
    public init(
        host: String? = nil,
        slug: String = "acme",
        clientId: String = "kelta-native",
        accessTTL: Int = 900,
        refreshExpiresIn: Int? = nil,
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.now = now
        self.host = host ?? "auth-\(UUID().uuidString.lowercased().prefix(8)).kelta.test"
        self.slug = slug
        self.clientId = clientId
        self.accessTTL = accessTTL
        self.refreshExpiresIn = refreshExpiresIn
        Self.registry.withLock { Self.active[self.host] = self }
    }

    deinit {
        let host = host
        Self.registry.withLock { _ = Self.active.removeValue(forKey: host) }
    }

    // MARK: What a test sets and reads

    /// The shell config of a workspace whose issuer this is.
    public var shellConfig: ShellConfig {
        ShellConfig(issuerBase: "https://\(host)", clientId: "kelta-platform", version: "test", nativeClientId: clientId == "kelta-native" ? nil : clientId)
    }

    /// A transport whose session reaches this fixture (and any other fixture issuer).
    public func transport(
        app: AppIdentity = AppIdentity(name: "Kelta", version: "0", os: "test"),
        deadline: TimeInterval = URLSessionIssuerTransport.deadline
    ) -> URLSessionIssuerTransport {
        URLSessionIssuerTransport(app: app, deadline: deadline) { configuration in
            configuration.protocolClasses = [FixtureIssuerProtocol.self]
        }
    }

    public func scriptToken(_ answers: [Scripted]) { lock.withLock { script = answers } }
    /// Every answer waits this long (concurrent callers overlap).
    public func setDelay(_ seconds: TimeInterval) { lock.withLock { delay = seconds } }
    /// Members the discovery document changes or adds (`NSNull()` removes one).
    public func changeDiscovery(_ members: [String: Any]) { lock.withLock { discoveryChange = members } }
    /// Every call fails as a lost connection.
    public func setOffline(_ value: Bool) { lock.withLock { offline = value } }
    /// The workspace this origin also serves (`/{slug}/api/**`), or none: sign-in alone.
    public var workspace: FixtureWorkspace? {
        get { lock.withLock { servedWorkspace } }
        set { lock.withLock { servedWorkspace = newValue } }
    }
    /// Revokes every family: the next refresh is `invalid_grant`.
    public func revokeAll() { lock.withLock { for key in families.keys { families[key]?.revoked = true } } }

    /// The device grant's `interval` and `expires_in` for the next codes.
    public func setDeviceTiming(interval: Int, expiresIn: Int) { lock.withLock { deviceInterval = interval; deviceTTL = expiresIn } }
    /// Every new device code is approved at once (the app's fixture mode stands in for the phone).
    public func setAutoApprove(_ value: Bool) { lock.withLock { autoApprove = value } }
    /// A JSON document `GET <path>` answers on the fixture's host (the app's fixture mode serves
    /// a workspace read, such as the watch's manifest, this way).
    public func serve(_ path: String, _ document: Any) { lock.withLock { documents[path] = document } }

    /// The user's live assignments a switch may target (kn-dev spec p9/02 R20); any other
    /// `org_assignment` answers `invalid_target`. `stepUp` ones answer
    /// `insufficient_user_authentication`. Neither spends the refresh token.
    public func setAssignments(_ live: [String], stepUp: [String] = []) {
        lock.withLock {
            liveAssignments = Set(live)
            stepUpAssignments = Set(stepUp)
        }
    }

    /// Each refresh's `org_assignment`, in order.
    public var switches: [String] { lock.withLock { switchTargets } }

    /// The phone's decision, as `device-approvals` makes it; `false` when no pending code matches.
    @discardableResult
    public func decide(userCode: String, approve: Bool) -> Bool {
        lock.withLock { decideLocked(userCode: userCode, approve: approve) }
    }
    /// The user codes the fixture has issued, newest last.
    public var userCodes: [String] { lock.withLock { deviceCodes.values.map(\.userCode) } }
    /// Each `device-approvals` call's `userCode decision`, in order.
    public var deviceApprovals: [String] { lock.withLock { approvals } }

    /// Each call's `METHOD path`, in order.
    public var requests: [String] { lock.withLock { calls } }
    /// Each call's `timeoutInterval`, in order.
    public var requestTimeouts: [TimeInterval] { lock.withLock { timeouts } }
    public var refreshCount: Int { lock.withLock { refreshRequests } }
    public var revoked: [String] { lock.withLock { revokedTokens } }
    /// Every token and code this fixture issued (for secret scans).
    public var issuedSecrets: [String] { lock.withLock { issued } }

    // MARK: The browser part

    /// What the issuer's pages do when the user signs in: the request's checks, a code, and the
    /// callback `redirect_uri?code&state&iss`. `nil` when the request is refused.
    public func authorize(_ url: URL) -> URL? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              "\(components.scheme ?? "")://\(components.host ?? "")\(components.path)" == authorizationEndpoint
        else { return nil }
        var query: [String: String] = [:]
        for item in components.queryItems ?? [] { query[item.name] = item.value }
        guard query["client_id"] == clientId, query["response_type"] == "code",
              query["code_challenge_method"] == "S256", let challenge = query["code_challenge"],
              let redirect = query["redirect_uri"], redirect.hasSuffix(":/\(slug)/auth/callback"),
              let jkt = query["dpop_jkt"], let state = query["state"], let nonce = query["nonce"]
        else { return nil }
        let code = lock.withLock { () -> String in
            counter += 1
            let code = "code-\(counter)-\(UUID().uuidString)"
            codes[code] = Code(challenge: challenge, jkt: jkt, redirect: redirect, nonce: nonce, clientId: clientId)
            issued.append(code)
            return code
        }
        var callback = URLComponents(string: redirect)
        callback?.queryItems = [
            URLQueryItem(name: "code", value: code),
            URLQueryItem(name: "state", value: state),
            URLQueryItem(name: "iss", value: issuer),
        ]
        return callback?.url
    }

    // MARK: The endpoints

    struct Reply {
        let status: Int
        let body: Data
        let delay: TimeInterval
        let hang: Bool
        var headers: [String: String] = ["Content-Type": "application/json"]
    }

    func handle(_ request: URLRequest, body: Data?) -> Reply {
        let url = request.url!
        let method = request.httpMethod ?? "GET"
        let (pause, isOffline) = lock.withLock { () -> (TimeInterval, Bool) in
            calls.append("\(method) \(url.path)")
            timeouts.append(request.timeoutInterval)
            return (delay, offline)
        }
        if isOffline { return Reply(status: 0, body: Data(), delay: 0, hang: false) }
        let path = url.path
        let form = Self.form(body)
        func reply(_ status: Int, _ object: Any) -> Reply {
            Reply(status: status, body: (try? JSONSerialization.data(withJSONObject: object)) ?? Data(), delay: pause, hang: false)
        }
        switch (method, path) {
        case ("GET", "/ui/shell/config.json"):
            // The fixture is also the workspace's origin in the app's fixture mode.
            let config = shellConfig
            var object: [String: Any] = ["issuerBase": config.issuerBase, "clientId": config.clientId, "version": config.version]
            if let id = config.nativeClientId { object["nativeClientId"] = id }
            return reply(200, object)
        case ("GET", "/\(slug)/.well-known/openid-configuration"):
            return reply(200, discovery())
        case ("GET", "/\(slug)/oauth2/jwks"):
            return reply(200, ["keys": [jwk(signingKey.publicKey, kid: "fixture")]])
        case ("POST", "/\(slug)/oauth2/revoke"):
            guard form["client_id"] == clientId, let token = form["token"] else { return reply(400, ["error": "invalid_request"]) }
            lock.withLock {
                revokedTokens.append(token)
                if let family = tokenFamily[token] { families[family]?.revoked = true }
            }
            return reply(200, [:])
        case ("POST", "/\(slug)/oauth2/device_authorization"):
            return deviceAuthorization(form, reply: reply)
        case ("POST", "/\(slug)/device-approvals"):
            return deviceApproval(request, body: body, reply: reply)
        case ("POST", "/\(slug)/oauth2/token"):
            let next = lock.withLock { () -> Scripted? in
                if form["grant_type"] == "refresh_token" { refreshRequests += 1 }
                return script.isEmpty ? nil : script.removeFirst()
            }
            switch next {
            case .hang: return Reply(status: 0, body: Data(), delay: 0, hang: true)
            case let .answer(status, object): return reply(status, object)
            case nil: break
            }
            let (status, object) = token(form, proof: request.value(forHTTPHeaderField: "DPoP"))
            return reply(status, object)
        default:
            // The app's fixture mode serves its workspace from the same origin (p8/02 R62).
            if let workspace, let answer = workspace.answer(
                method: method, url: url, headers: request.allHTTPHeaderFields ?? [:], body: body
            ) {
                return Reply(status: answer.status, body: answer.body, delay: pause, hang: false, headers: answer.headers)
            }
            if method == "GET", let document = lock.withLock({ documents[path] }) { return reply(200, document) }
            return reply(404, ["error": "not_found"])
        }
    }

    private func discovery() -> [String: Any] {
        var document: [String: Any] = [
            "issuer": issuer,
            "authorization_endpoint": authorizationEndpoint,
            "device_authorization_endpoint": deviceAuthorizationEndpoint,
            "token_endpoint": tokenEndpoint,
            "revocation_endpoint": revocationEndpoint,
            "jwks_uri": "\(issuer)/oauth2/jwks",
            "dpop_signing_alg_values_supported": ["ES256"],
            "authorization_response_iss_parameter_supported": true,
            "code_challenge_methods_supported": ["S256"],
        ]
        for (name, value) in lock.withLock({ discoveryChange }) {
            document[name] = value is NSNull ? nil : value
        }
        return document
    }

    private func token(_ form: [String: String], proof: String?) -> (Int, [String: Any]) {
        guard form["client_id"] == clientId else { return (401, ["error": "invalid_client"]) }
        guard let proof, let checked = DPoPProofCheck.verify(proof, method: "POST", url: tokenEndpoint, now: now(), maxAgeSeconds: 60) else {
            return (400, ["error": "invalid_dpop_proof"])
        }
        return lock.withLock { () -> (Int, [String: Any]) in
            guard seenJti.insert(checked.jti).inserted else { return (400, ["error": "invalid_dpop_proof"]) }
            switch form["grant_type"] {
            case "authorization_code":
                guard let code = form["code"], let saved = codes.removeValue(forKey: code),
                      form["redirect_uri"] == saved.redirect,
                      let verifier = form["code_verifier"], PKCE.challenge(of: verifier) == saved.challenge,
                      checked.jkt == saved.jkt
                else { return (400, ["error": "invalid_grant"]) }
                counter += 1
                let family = counter
                let refresh = mint("rt")
                families[family] = Family(jkt: saved.jkt, current: refresh)
                tokenFamily[refresh] = family
                return (200, answer(refresh: refresh, nonce: saved.nonce))
            case "refresh_token":
                guard let presented = form["refresh_token"], let id = tokenFamily[presented], var family = families[id], !family.revoked else {
                    return (400, ["error": "invalid_grant"])
                }
                guard checked.jkt == family.jkt else {
                    // R8: another key's proof revokes the family.
                    families[id]?.revoked = true
                    return (400, ["error": "invalid_grant"])
                }
                // kn-dev spec p9/02 R19–R21: a switch is this refresh with `org_assignment`; a
                // refused one spends nothing.
                if let target = form["org_assignment"] {
                    switchTargets.append(target)
                    guard liveAssignments.contains(target) else {
                        return (400, ["error": "invalid_target", "error_description": "not a live assignment of the user"])
                    }
                    if stepUpAssignments.contains(target) {
                        return (400, ["error": "insufficient_user_authentication"])
                    }
                }
                let refresh = mint("rt")
                if presented == family.current {
                    family.previous = presented
                } else if presented == family.previous {
                    // R9: the spent token again while its successor is unused: the successor is
                    // superseded and a new one issued.
                    tokenFamily[family.current] = nil
                } else {
                    families[id]?.revoked = true
                    return (400, ["error": "invalid_grant"])
                }
                family.current = refresh
                families[id] = family
                tokenFamily[refresh] = id
                if let target = form["org_assignment"] { servedWorkspace?.activeAssignment = target }
                return (200, answer(refresh: refresh, nonce: nil))
            case "urn:ietf:params:oauth:grant-type:device_code":
                return deviceToken(form, checked: checked)
            default:
                return (400, ["error": "unsupported_grant_type"])
            }
        }
    }

    // MARK: The device grant (R16–R18)

    private static let userCodeLetters = Array("BCDFGHJKLMNPQRSTVWXZ")

    private func deviceAuthorization(_ form: [String: String], reply: (Int, Any) -> Reply) -> Reply {
        guard form["client_id"] == clientId else { return reply(401, ["error": "invalid_client"]) }
        guard let jkt = form["dpop_jkt"], !jkt.isEmpty, form["scope"] != nil else { return reply(400, ["error": "invalid_request"]) }
        let (device, user, interval, ttl) = lock.withLock { () -> (String, String, Int, Int) in
            let device = mint("dc")
            let letters = (0..<8).map { _ in String(Self.userCodeLetters.randomElement()!) }.joined()
            let user = "\(letters.prefix(4))-\(letters.suffix(4))"
            deviceCodes[device] = DeviceCode(
                userCode: user, jkt: jkt, expiresAt: now().addingTimeInterval(TimeInterval(deviceTTL)), interval: deviceInterval
            )
            if autoApprove { _ = decideLocked(userCode: user, approve: true) }
            return (device, user, deviceInterval, deviceTTL)
        }
        return reply(200, [
            "device_code": device, "user_code": user,
            "verification_uri": "https://\(host)/\(slug)/account/devices/approve",
            "expires_in": ttl, "interval": interval,
        ])
    }

    /// Called under the lock.
    private func decideLocked(userCode: String, approve: Bool) -> Bool {
        guard let (device, code) = deviceCodes.first(where: { $0.value.userCode == userCode && $0.value.state == "pending" }),
              code.expiresAt > now()
        else { return false }
        deviceCodes[device]?.state = approve ? "approved" : "denied"
        return true
    }

    /// Called under the lock.
    private func deviceToken(_ form: [String: String], checked: DPoPProofCheck.Checked) -> (Int, [String: Any]) {
        guard let device = form["device_code"], var code = deviceCodes[device] else { return (400, ["error": "invalid_grant"]) }
        guard checked.jkt == code.jkt else { return (400, ["error": "invalid_grant"]) }
        let at = now()
        if code.expiresAt <= at { return (400, ["error": "expired_token"]) }
        if let last = code.lastPoll, at.timeIntervalSince(last) < TimeInterval(code.interval) {
            code.interval += 5
            code.lastPoll = at
            deviceCodes[device] = code
            return (400, ["error": "slow_down"])
        }
        code.lastPoll = at
        deviceCodes[device] = code
        switch code.state {
        case "pending": return (400, ["error": "authorization_pending"])
        case "denied": return (400, ["error": "access_denied"])
        case "approved":
            deviceCodes[device]?.state = "redeemed"
            counter += 1
            let family = counter
            let refresh = mint("rt")
            families[family] = Family(jkt: code.jkt, current: refresh)
            tokenFamily[refresh] = family
            return (200, answer(refresh: refresh, nonce: nil))
        default:
            return (400, ["error": "invalid_grant"])
        }
    }

    private func deviceApproval(_ request: URLRequest, body: Data?, reply: (Int, Any) -> Reply) -> Reply {
        let bearer = request.value(forHTTPHeaderField: "Authorization") ?? ""
        let token = bearer.hasPrefix("Bearer ") ? String(bearer.dropFirst(7)) : ""
        guard lock.withLock({ accessTokens.contains(token) }) else {
            return reply(401, ["errors": [["status": "401", "code": "UNAUTHORIZED"]]])
        }
        guard request.value(forHTTPHeaderField: "Content-Type") == "application/vnd.api+json",
              let body, let object = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any],
              let data = object["data"] as? [String: Any], data["type"] as? String == "device-approvals",
              let attributes = data["attributes"] as? [String: Any],
              let userCode = attributes["userCode"] as? String,
              let decision = attributes["decision"] as? String, decision == "approve" || decision == "deny"
        else { return reply(400, ["errors": [["status": "400", "code": "INVALID_PAYLOAD"]]]) }
        let normalized = userCode.uppercased().filter { $0 != "-" && $0 != " " }
        let decided = lock.withLock { () -> Bool in
            approvals.append("\(userCode) \(decision)")
            guard let code = deviceCodes.values.first(where: { $0.userCode.filter { $0 != "-" } == normalized })?.userCode else { return false }
            return decideLocked(userCode: code, approve: decision == "approve")
        }
        guard decided else { return reply(404, ["errors": [["status": "404", "code": "DEVICE_CODE_NOT_FOUND"]]]) }
        return reply(201, ["data": [
            "type": "device-approvals", "id": UUID().uuidString.lowercased(),
            "attributes": ["clientName": Self.deviceClientName, "decision": decision, "decidedAt": "2026-11-29T00:00:00Z"],
        ]])
    }

    /// Called under the lock.
    private func mint(_ prefix: String) -> String {
        counter += 1
        let value = "\(prefix)-\(counter)-\(UUID().uuidString)"
        issued.append(value)
        return value
    }

    /// Called under the lock.
    private func answer(refresh: String, nonce: String?) -> [String: Any] {
        let access = mint("at")
        accessTokens.insert(access)
        var body: [String: Any] = ["access_token": access, "token_type": "Bearer", "expires_in": accessTTL, "refresh_token": refresh]
        if let refreshExpiresIn { body["refresh_expires_in"] = refreshExpiresIn }
        if let nonce { body["id_token"] = idToken(nonce: nonce) }
        return body
    }

    private func idToken(nonce: String) -> String {
        let now = Int(self.now().timeIntervalSince1970)
        let header: [String: Any] = ["alg": "ES256", "typ": "JWT", "kid": "fixture"]
        let claims: [String: Any] = ["iss": issuer, "sub": "user-1", "aud": clientId, "nonce": nonce, "iat": now, "exp": now + 1800]
        let input = "\(Base64URL.encode(try! JSONSerialization.data(withJSONObject: header))).\(Base64URL.encode(try! JSONSerialization.data(withJSONObject: claims)))"
        let signature = (try? signingKey.signature(for: Data(input.utf8)).rawRepresentation) ?? Data()
        let token = "\(input).\(Base64URL.encode(signature))"
        issued.append(token)
        return token
    }

    private func jwk(_ key: P256.Signing.PublicKey, kid: String) -> [String: Any] {
        let jwk = PublicJWK(key)
        return ["kty": jwk.kty, "crv": jwk.crv, "x": jwk.x, "y": jwk.y, "kid": kid, "alg": "ES256", "use": "sig"]
    }

    static func form(_ body: Data?) -> [String: String] {
        guard let body, let text = String(data: body, encoding: .utf8) else { return [:] }
        var fields: [String: String] = [:]
        for pair in text.split(separator: "&") {
            let parts = pair.split(separator: "=", maxSplits: 1).map { String($0).removingPercentEncoding ?? "" }
            if parts.count == 2 { fields[parts[0]] = parts[1] }
        }
        return fields
    }

    static func fixture(for host: String) -> FixtureIssuer? {
        registry.withLock { active[host] }
    }
}

/// The fixture issuers in process, without `URLSession`: watchOS ignores a session's
/// `protocolClasses`, so the watch's fixture mode loads through this (`HttpLoader`).
public struct FixtureLoader: HttpLoader {
    public init() {}

    public func load(_ request: URLRequest) async throws -> (Data, URLResponse) {
        guard let url = request.url, let host = url.host, let fixture = FixtureIssuer.fixture(for: host) else {
            throw URLError(.cannotFindHost)
        }
        let reply = fixture.handle(request, body: request.httpBody)
        if reply.hang {
            try await Task.sleep(for: .seconds(3600))
            throw URLError(.timedOut)
        }
        if reply.status == 0 { throw URLError(.notConnectedToInternet) }
        if reply.delay > 0 { try await Task.sleep(for: .seconds(reply.delay)) }
        let response = HTTPURLResponse(url: url, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: [
            "Content-Type": "application/json", "Cache-Control": "no-store",
        ])!
        return (reply.body, response)
    }
}

/// The `URLProtocol` that routes each request to the fixture issuer of its host.
public final class FixtureIssuerProtocol: URLProtocol, @unchecked Sendable {
    override public class func canInit(with request: URLRequest) -> Bool {
        request.url?.host.flatMap(FixtureIssuer.fixture(for:)) != nil
    }

    override public class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override public func startLoading() {
        guard let url = request.url, let host = url.host, let fixture = FixtureIssuer.fixture(for: host) else {
            client?.urlProtocol(self, didFailWithError: URLError(.cannotFindHost))
            return
        }
        let body = request.httpBody ?? request.httpBodyStream.map(Self.read)
        let reply = fixture.handle(request, body: body)
        if reply.hang { return }
        if reply.status == 0 {
            client?.urlProtocol(self, didFailWithError: URLError(.notConnectedToInternet))
            return
        }
        let send: @Sendable () -> Void = { [self] in
            let response = HTTPURLResponse(
                url: url, statusCode: reply.status, httpVersion: "HTTP/1.1",
                headerFields: reply.headers.merging(["Cache-Control": "no-store"]) { _, fixed in fixed }
            )!
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: reply.body)
            client?.urlProtocolDidFinishLoading(self)
        }
        if reply.delay > 0 {
            DispatchQueue.global().asyncAfter(deadline: .now() + reply.delay, execute: send)
        } else {
            send()
        }
    }

    override public func stopLoading() {}

    private static func read(_ stream: InputStream) -> Data {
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
}
#endif
