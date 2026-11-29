// The workspace's DPoP key and its proofs (kn-dev spec p8/03 R7, R30). One key per workspace,
// made at sign-in in the Secure Enclave and deleted with the workspace's record. Its
// `dataRepresentation` is an enclave-wrapped blob, useless on another device. Without a Secure
// Enclave (the Simulator) a Debug build uses a software key; a Release build refuses to sign in.
import CryptoKit
import Foundation

/// How a workspace's key is kept in its record.
public struct StoredKey: Codable, Equatable, Sendable {
    public enum Kind: String, Codable, Sendable {
        /// `SecureEnclave.P256.Signing.PrivateKey.dataRepresentation`.
        case secureEnclave
        /// A software P-256 key's raw representation, Debug builds only.
        case software
    }

    public let kind: Kind
    public let data: Data

    public init(kind: Kind, data: Data) {
        self.kind = kind
        self.data = data
    }
}

public enum DPoPKeyError: Error, Equatable, Sendable {
    /// No Secure Enclave and software keys are not allowed (a Release build).
    case noSecureHardware
    /// The key could not be made, restored or used.
    case unusable
}

/// A signing key that never leaves the device.
public protocol DPoPKey: Sendable {
    var publicKey: P256.Signing.PublicKey { get }
    var stored: StoredKey { get }
    func sign(_ data: Data) throws(DPoPKeyError) -> Data
}

struct EnclaveKey: DPoPKey {
    let key: SecureEnclave.P256.Signing.PrivateKey
    var publicKey: P256.Signing.PublicKey { key.publicKey }
    var stored: StoredKey { StoredKey(kind: .secureEnclave, data: key.dataRepresentation) }

    func sign(_ data: Data) throws(DPoPKeyError) -> Data {
        do {
            return try key.signature(for: data).rawRepresentation
        } catch {
            throw .unusable
        }
    }
}

struct SoftwareKey: DPoPKey {
    let key: P256.Signing.PrivateKey
    var publicKey: P256.Signing.PublicKey { key.publicKey }
    var stored: StoredKey { StoredKey(kind: .software, data: key.rawRepresentation) }

    func sign(_ data: Data) throws(DPoPKeyError) -> Data {
        do {
            return try key.signature(for: data).rawRepresentation
        } catch {
            throw .unusable
        }
    }
}

/// Makes and restores workspace keys under the device's capability (R30).
public struct KeyMaker: Sendable {
    public let secureEnclaveAvailable: Bool
    public let allowSoftwareKeys: Bool

    public init(secureEnclaveAvailable: Bool, allowSoftwareKeys: Bool) {
        self.secureEnclaveAvailable = secureEnclaveAvailable
        self.allowSoftwareKeys = allowSoftwareKeys
    }

    /// This device: the Secure Enclave when present; software keys in Debug builds only.
    public static var system: KeyMaker {
        #if DEBUG
        KeyMaker(secureEnclaveAvailable: SecureEnclave.isAvailable, allowSoftwareKeys: true)
        #else
        KeyMaker(secureEnclaveAvailable: SecureEnclave.isAvailable, allowSoftwareKeys: false)
        #endif
    }

    /// A Release build with this capability: a software key is never allowed.
    public static func release(secureEnclaveAvailable: Bool) -> KeyMaker {
        KeyMaker(secureEnclaveAvailable: secureEnclaveAvailable, allowSoftwareKeys: false)
    }

    public func make() throws(DPoPKeyError) -> any DPoPKey {
        if secureEnclaveAvailable {
            do {
                return EnclaveKey(key: try SecureEnclave.P256.Signing.PrivateKey())
            } catch {
                // A Debug build on a host whose enclave refuses an unsigned app (a CI VM) falls
                // back to a software key; a Release build never does.
                guard allowSoftwareKeys else { throw .unusable }
            }
        }
        guard allowSoftwareKeys else { throw .noSecureHardware }
        return SoftwareKey(key: P256.Signing.PrivateKey())
    }

    public func restore(_ stored: StoredKey) throws(DPoPKeyError) -> any DPoPKey {
        switch stored.kind {
        case .secureEnclave:
            guard secureEnclaveAvailable,
                  let key = try? SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: stored.data)
            else { throw .unusable }
            return EnclaveKey(key: key)
        case .software:
            guard allowSoftwareKeys, let key = try? P256.Signing.PrivateKey(rawRepresentation: stored.data) else {
                throw .unusable
            }
            return SoftwareKey(key: key)
        }
    }
}

/// RFC 9449 proofs by one key: `typ dpop+jwt`, `alg ES256`, the public `jwk`, and `htm`, `htu`,
/// `iat` and a fresh `jti` (no `ath`: access tokens stay bearer, p8/03 C3).
public struct DPoPSigner: Sendable {
    public let key: any DPoPKey
    private let now: @Sendable () -> Date

    public init(key: any DPoPKey, now: @escaping @Sendable () -> Date = { Date() }) {
        self.key = key
        self.now = now
    }

    public var jwk: PublicJWK { PublicJWK(key.publicKey) }
    /// The key's thumbprint, `dpop_jkt` at the authorization endpoint.
    public var jkt: String { jwk.thumbprint }

    private struct Header: Encodable {
        let typ = "dpop+jwt"
        let alg = "ES256"
        let jwk: PublicJWK
    }

    private struct Claims: Encodable {
        let htm: String
        let htu: String
        let iat: Int
        let jti: String
    }

    /// A proof for one request. `htu` is the URL without query or fragment (RFC 9449 §4.2).
    public func proof(method: String, url: URL) throws(DPoPKeyError) -> String {
        guard var components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let jti = SecureRandom.token(16)
        else { throw .unusable }
        components.query = nil
        components.fragment = nil
        guard let htu = components.string else { throw .unusable }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let header: Data
        let claims: Data
        do {
            header = try encoder.encode(Header(jwk: jwk))
            claims = try encoder.encode(Claims(htm: method, htu: htu, iat: Int(now().timeIntervalSince1970), jti: jti))
        } catch {
            throw .unusable
        }
        let input = "\(Base64URL.encode(header)).\(Base64URL.encode(claims))"
        let signature = try key.sign(Data(input.utf8))
        return "\(input).\(Base64URL.encode(signature))"
    }
}
