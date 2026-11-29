// The JOSE pieces native sign-in needs (kn-dev spec p8/03 R7, R27): base64url, random bytes from
// `SecRandomCopyBytes`, PKCE, a P-256 public key as a JWK with its RFC 7638 thumbprint, and the
// claims of a JWT read without its signature. No secret value here is ever logged or described.
import CryptoKit
import Foundation
import Security

/// Base64url without padding (RFC 7515 §2).
public enum Base64URL {
    public static func encode(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    public static func decode(_ text: some StringProtocol) -> Data? {
        guard !text.contains(where: { !($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") || !$0.isASCII }) else {
            return nil
        }
        var base64 = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        let rest = base64.count % 4
        if rest == 1 { return nil }
        if rest > 0 { base64 += String(repeating: "=", count: 4 - rest) }
        return Data(base64Encoded: base64)
    }
}

/// Bytes from the system's CSPRNG (R27).
public enum SecureRandom {
    public static func bytes(_ count: Int) -> Data? {
        var bytes = [UInt8](repeating: 0, count: count)
        guard SecRandomCopyBytes(kSecRandomDefault, count, &bytes) == errSecSuccess else { return nil }
        return Data(bytes)
    }

    /// `count` random bytes as base64url.
    public static func token(_ count: Int) -> String? {
        bytes(count).map(Base64URL.encode)
    }
}

/// A PKCE pair (RFC 7636): a verifier of 32 random bytes and its `S256` challenge.
public struct PKCE: Sendable {
    public let verifier: String
    public var challenge: String { Self.challenge(of: verifier) }

    public init?() {
        guard let verifier = SecureRandom.token(32) else { return nil }
        self.verifier = verifier
    }

    public static func challenge(of verifier: String) -> String {
        Base64URL.encode(Data(SHA256.hash(data: Data(verifier.utf8))))
    }
}

/// A P-256 public key as a JWK (RFC 7517), the members RFC 9449 puts in a proof's header.
public struct PublicJWK: Codable, Equatable, Sendable {
    public let kty: String
    public let crv: String
    public let x: String
    public let y: String

    public init(_ key: P256.Signing.PublicKey) {
        // x963: 0x04 || X (32 bytes) || Y (32 bytes).
        let raw = key.x963Representation
        kty = "EC"
        crv = "P-256"
        x = Base64URL.encode(raw.subdata(in: 1..<33))
        y = Base64URL.encode(raw.subdata(in: 33..<65))
    }

    public init(kty: String, crv: String, x: String, y: String) {
        self.kty = kty
        self.crv = crv
        self.x = x
        self.y = y
    }

    /// The key, when the members describe a P-256 point.
    public var publicKey: P256.Signing.PublicKey? {
        guard kty == "EC", crv == "P-256", let x = Base64URL.decode(x), let y = Base64URL.decode(y),
              x.count == 32, y.count == 32
        else { return nil }
        return try? P256.Signing.PublicKey(x963Representation: Data([0x04]) + x + y)
    }

    /// The RFC 7638 thumbprint: SHA-256 of the required members in lexical order, no spaces.
    public var thumbprint: String {
        let canonical = #"{"crv":"\#(crv)","kty":"\#(kty)","x":"\#(x)","y":"\#(y)"}"#
        return Base64URL.encode(Data(SHA256.hash(data: Data(canonical.utf8))))
    }
}

/// A compact JWS split into its three parts; the payload's claims read as JSON.
public struct CompactJWS: Sendable {
    public let header: Data
    public let payload: Data
    public let signature: Data
    /// `header.payload`, the bytes the signature covers.
    public let signingInput: Data

    public init?(_ text: String) {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3, let header = Base64URL.decode(parts[0]), let payload = Base64URL.decode(parts[1]),
              let signature = Base64URL.decode(parts[2])
        else { return nil }
        self.header = header
        self.payload = payload
        self.signature = signature
        signingInput = Data("\(parts[0]).\(parts[1])".utf8)
    }
}

/// An ID token's claims the app checks (OIDC Core §3.1.3.7). `aud` is a string or an array.
public struct IDTokenClaims: Decodable, Sendable {
    public let iss: String
    public let sub: String
    public let aud: [String]
    public let azp: String?
    public let nonce: String?
    public let exp: Int
    public let iat: Int

    enum CodingKeys: String, CodingKey {
        case iss, sub, aud, azp, nonce, exp, iat
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        iss = try container.decode(String.self, forKey: .iss)
        sub = try container.decode(String.self, forKey: .sub)
        if let one = try? container.decode(String.self, forKey: .aud) {
            aud = [one]
        } else {
            aud = try container.decode([String].self, forKey: .aud)
        }
        azp = try container.decodeIfPresent(String.self, forKey: .azp)
        nonce = try container.decodeIfPresent(String.self, forKey: .nonce)
        exp = try container.decode(Int.self, forKey: .exp)
        iat = try container.decode(Int.self, forKey: .iat)
    }

    /// The claims of an ID token received over TLS from the token endpoint (no signature check,
    /// OIDC Core §3.1.3.7 item 6), or `nil` when it is not a JWT with them.
    public static func of(_ idToken: String) -> IDTokenClaims? {
        guard let jws = CompactJWS(idToken) else { return nil }
        return try? JSONDecoder().decode(IDTokenClaims.self, from: jws.payload)
    }

    /// R27: `iss`, `aud` (and `azp` with several audiences), `nonce`, `exp` and `iat`.
    public func accepts(issuer: String, clientId: String, nonce expected: String, now: Date, skew: TimeInterval = 120) -> Bool {
        let seconds = now.timeIntervalSince1970
        guard iss == issuer, aud.contains(clientId), nonce == expected else { return false }
        if aud.count > 1, azp != clientId { return false }
        return TimeInterval(exp) > seconds - skew && TimeInterval(iat) <= seconds + skew
    }
}
