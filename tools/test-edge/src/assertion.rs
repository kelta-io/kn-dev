//! The `Kn-Assertion` signer (spec p1/06 Caller identity contract; spec p1/10 → Forwarding →
//! Assertion). Its output passes `kn_service::assertion::Verifier`: an ES256 compact JWS with
//! the header `{alg: ES256, typ: JWT, kid}`, `kid` the RFC 7638 thumbprint of the public key,
//! and the claims `iss` `kn-edge`, `aud`, `iat`, `exp` = `iat` + 30, `tid`, `htm`, `htu`, plus
//! `sub` and `amr` `oidc` for an authenticated caller (`TestSigner::for_request`'s claims).

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use p256::pkcs8::{EncodePublicKey as _, LineEnding};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

/// The request header (lower case).
pub const HEADER: &str = "kn-assertion";
/// `iss`.
pub const ISSUER: &str = "kn-edge";
/// `exp` − `iat`: a protocol constant (the verifier refuses more than 60 s).
pub const LIFETIME_SECS: i64 = 30;

/// Signs assertions with one P-256 key.
pub struct Signer {
    key: SigningKey,
    kid: String,
}

impl fmt::Debug for Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signer").field("kid", &self.kid).finish_non_exhaustive()
    }
}

impl Signer {
    /// A signer for `key`.
    pub fn new(key: SigningKey) -> Self {
        let kid = thumbprint(key.verifying_key());
        Self { key, kid }
    }

    /// The `kid`: the RFC 7638 thumbprint of the public key.
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The public key as an SPKI `PUBLIC KEY` PEM block, the form `KN_ASSERTION_PUBLIC_KEYS`
    /// lists.
    pub fn public_key_pem(&self) -> String {
        p256::PublicKey::from(self.key.verifying_key())
            .to_public_key_pem(LineEnding::LF)
            .unwrap_or_default()
    }

    /// An assertion for one forwarded request, issued at `now` (Unix seconds). `htu` is the path
    /// and query exactly as the service receives them.
    pub fn sign(&self, aud: &str, tenant: Uuid, subject: Option<Uuid>, htm: &str, htu: &str, now: i64) -> String {
        let mut claims = json!({
            "iss": ISSUER,
            "aud": aud,
            "iat": now,
            "exp": now + LIFETIME_SECS,
            "tid": tenant.to_string(),
            "htm": htm,
            "htu": htu,
        });
        if let (Some(subject), Some(object)) = (subject, claims.as_object_mut()) {
            object.insert("sub".to_owned(), json!(subject.to_string()));
            object.insert("amr".to_owned(), json!("oidc"));
        }
        let header = json!({ "alg": "ES256", "typ": "JWT", "kid": self.kid });
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature: Signature = self.key.sign(signing_input.as_bytes());
        format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }
}

/// The RFC 7638 JWK thumbprint of a P-256 public key: SHA-256 over
/// `{"crv":"P-256","kty":"EC","x":…,"y":…}`, base64url without padding.
pub fn thumbprint(key: &VerifyingKey) -> String {
    let point = key.to_sec1_point(false);
    let (x, y) = match (point.x(), point.y()) {
        (Some(x), Some(y)) => (URL_SAFE_NO_PAD.encode(x), URL_SAFE_NO_PAD.encode(y)),
        // An uncompressed point of a valid public key always has both coordinates.
        _ => (String::new(), String::new()),
    };
    let jwk = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#);
    URL_SAFE_NO_PAD.encode(Sha256::digest(jwk.as_bytes()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::{HeaderMap, HeaderValue, Method};
    use kn_service::assertion::{Amr, AssertionKeys, Verifier};

    use super::*;

    fn signer() -> Signer {
        Signer::new(SigningKey::from_slice(&[9_u8; 32]).unwrap())
    }

    fn headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(HEADER, HeaderValue::from_str(token).unwrap());
        headers
    }

    #[test]
    fn kid_matches_kn_service() {
        let signer = signer();
        let keys = AssertionKeys::from_pems([signer.public_key_pem()]).unwrap();
        assert_eq!(keys.kids(), vec![signer.kid()]);
        let public = p256::PublicKey::from(signer.key.verifying_key());
        assert_eq!(kn_service::assertion::thumbprint(&public), signer.kid());
    }

    #[test]
    fn assertions_pass_the_kn_service_verifier() {
        let signer = signer();
        let verifier = Verifier::new(AssertionKeys::from_pems([signer.public_key_pem()]).unwrap(), "kn-core");
        let tenant = Uuid::now_v7();
        let user = Uuid::now_v7();
        let htu = "/acme/api/accounts?page%5Bsize%5D=10";
        let now = 1_800_000_000;

        let token = signer.sign("kn-core", tenant, Some(user), "POST", htu, now);
        let assertion = verifier
            .verify_at(&headers(&token), &Method::POST, &htu.parse().unwrap(), now)
            .unwrap();
        assert_eq!(assertion.tenant, tenant);
        assert_eq!(assertion.subject, Some(user));
        assert_eq!(assertion.amr, Some(Amr::Oidc));
        assert_eq!(assertion.expires_at - assertion.issued_at, LIFETIME_SECS);

        let anonymous = signer.sign("kn-core", tenant, None, "GET", htu, now);
        let assertion = verifier
            .verify_at(&headers(&anonymous), &Method::GET, &htu.parse().unwrap(), now)
            .unwrap();
        assert_eq!((assertion.subject, assertion.amr), (None, None));

        let identity = signer.sign("kn-identity", tenant, None, "GET", htu, now);
        assert!(
            verifier
                .verify_at(&headers(&identity), &Method::GET, &htu.parse().unwrap(), now)
                .is_err()
        );
    }
}
