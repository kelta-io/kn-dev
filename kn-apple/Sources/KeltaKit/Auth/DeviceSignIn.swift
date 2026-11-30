// The watch's own sign-in (kn-dev spec p8/03 R45, R47; RFC 8628): the watch makes its own DPoP
// key, asks the issuer for a device code bound to that key (`dpop_jkt`), shows the user code, and
// polls the token endpoint until the phone approves. The phone never hands over a token: the
// watch's grant is its own family, listed and ended on its own (§5 Q3). Nothing here is logged
// or stored but the record the caller writes (R39).
import Foundation

/// The issuer's device authorization answer (RFC 8628 §3.2). The device code stays in memory.
public struct DeviceAuthorization: Sendable, Equatable {
    public let deviceCode: String
    /// `XXXX-XXXX`, the code the watch shows and the phone's sheet repeats (R46).
    public let userCode: String
    public let expiresIn: Int
    public let interval: Int

    public init(deviceCode: String, userCode: String, expiresIn: Int, interval: Int) {
        self.deviceCode = deviceCode
        self.userCode = userCode
        self.expiresIn = expiresIn
        self.interval = interval
    }

    struct Wire: Decodable {
        let deviceCode: String
        let userCode: String
        let expiresIn: Int
        let interval: Int?

        enum CodingKeys: String, CodingKey {
            case deviceCode = "device_code"
            case userCode = "user_code"
            case expiresIn = "expires_in"
            case interval
        }
    }
}

/// One device sign-in in progress: its key and its codes, in memory only.
public struct DeviceAttempt: Sendable {
    public let authorization: DeviceAuthorization
    let key: any DPoPKey
    let started: Date
}

public struct DeviceSignIn: Sendable {
    /// The watch asks for what the phone app asks for (R27); the issuer holds it to the client's.
    public static let scope = "openid profile email"
    /// RFC 8628 §3.5: `slow_down` adds 5 s to the interval for that code.
    static let slowDownStep = 5

    public let context: SignInContext
    let transport: any IssuerTransport
    let keys: KeyMaker
    let now: @Sendable () -> Date
    let sleep: @Sendable (Duration) async throws -> Void

    /// - Parameter sleep: waits between polls; a test passes one that only advances its clock.
    public init(
        context: SignInContext,
        transport: any IssuerTransport,
        keys: KeyMaker = .system,
        now: @escaping @Sendable () -> Date = { Date() },
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.context = context
        self.transport = transport
        self.keys = keys
        self.now = now
        self.sleep = sleep
    }

    /// R45: the watch's own key, then `device_authorization` with its thumbprint (R16).
    public func start() async throws(SignInError) -> DeviceAttempt {
        guard let endpoint = context.metadata.deviceAuthorizationEndpoint else { throw .issuerMismatch }
        let key: any DPoPKey
        do {
            key = try keys.make()
        } catch .noSecureHardware {
            throw .noSecureHardware
        } catch {
            throw .failed
        }
        let signer = DPoPSigner(key: key, now: now)
        let request = FormBody.request(endpoint, [
            ("client_id", context.clientId),
            ("scope", Self.scope),
            ("dpop_jkt", signer.jkt),
        ])
        let answer: IssuerAnswer
        do {
            answer = try await transport.send(request)
        } catch {
            throw .unavailable
        }
        if answer.status >= 500 { throw .unavailable }
        guard answer.status == 200, let wire = try? JSONDecoder().decode(DeviceAuthorization.Wire.self, from: answer.body),
              wire.expiresIn > 0
        else { throw .failed }
        let authorization = DeviceAuthorization(
            deviceCode: wire.deviceCode, userCode: wire.userCode, expiresIn: wire.expiresIn, interval: max(1, wire.interval ?? 5)
        )
        return DeviceAttempt(authorization: authorization, key: key, started: now())
    }

    /// R18 from the client's side: polls every `interval` until a decision, and stops at
    /// `expires_in` (R40). Each poll carries a proof by the attempt's key.
    public func poll(_ attempt: DeviceAttempt) async throws(SignInError) -> SignedIn {
        let endpoint = context.metadata.tokenEndpoint
        let signer = DPoPSigner(key: attempt.key, now: now)
        let deadline = attempt.started.addingTimeInterval(TimeInterval(attempt.authorization.expiresIn))
        var interval = attempt.authorization.interval
        var retriedProof = false
        while true {
            do {
                try await sleep(.seconds(interval))
            } catch {
                throw .cancelled
            }
            guard now() < deadline else { throw .expired }
            guard let proof = try? signer.proof(method: "POST", url: endpoint) else { throw .failed }
            let request = FormBody.request(endpoint, [
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", attempt.authorization.deviceCode),
                ("client_id", context.clientId),
            ], dpop: proof)
            let sent = now()
            let answer: IssuerAnswer
            do {
                answer = try await transport.send(request)
            } catch {
                // A lost answer is a missed poll: the code is still pending or still approved.
                continue
            }
            switch TokenAnswer(answer) {
            case .unavailable:
                continue
            case .refused(error: "authorization_pending"):
                continue
            case .refused(error: "slow_down"):
                interval += Self.slowDownStep
            case .refused(error: "access_denied"):
                throw .denied
            case .refused(error: "expired_token"):
                throw .expired
            case .refused(error: "invalid_dpop_proof") where !retriedProof:
                // A clock step: one new proof (R36's rule).
                retriedProof = true
            case .refused:
                throw .failed
            case let .tokens(tokens):
                guard let refreshToken = tokens.refreshToken else { throw .failed }
                let record = SessionRecord(
                    issuer: context.issuer,
                    clientId: context.clientId,
                    refreshToken: refreshToken,
                    dpopKey: attempt.key.stored,
                    refreshExpiresAt: tokens.refreshExpiresIn.map { sent.addingTimeInterval(TimeInterval($0)) }
                )
                return SignedIn(
                    record: record,
                    key: attempt.key,
                    accessToken: tokens.accessToken,
                    accessExpiresAt: sent.addingTimeInterval(TimeInterval(tokens.expiresIn)),
                    issuedAt: sent
                )
            }
        }
    }
}
