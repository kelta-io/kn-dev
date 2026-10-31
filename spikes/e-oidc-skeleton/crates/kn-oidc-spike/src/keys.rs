//! The OIDC signing key: loaded from today's `JWK_SET` shape (a Nimbus JWK set with the private
//! RSA members), signed with aws-lc-rs.
//!
//! Why aws-lc-rs and not the `rsa` crate: `rsa` 0.9 carries RUSTSEC-2023-0071 (Marvin, a timing
//! side channel on private-key operations) with no fixed release. AWS-LC's RSA uses blinding and
//! constant-time bignum code, it is FIPS-validated, and it is already the rustls default
//! provider, so TLS and JOSE share one crypto library. The key is parsed once at start-up into an
//! `RsaKeyPair`; `jsonwebtoken`'s aws-lc backend re-parses the DER on every `encode`, which is
//! why the signer builds the compact JWS itself (a few lines) instead.

use std::collections::BTreeMap;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{self, RsaKeyPair, RsaPublicKeyComponents};
use serde_json::{Map, Value, json};

use crate::secret::Secret;
use crate::util::{b64url, b64url_decode, sha256};

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("JWK set is not valid JSON: {0}")]
    Json(String),
    #[error("JWK set has no RSA key with private members")]
    NoSigningKey,
    #[error("JWK set has {0} RSA keys with private members; exactly one may sign")]
    AmbiguousSigningKey(usize),
    #[error("JWK member `{0}` is missing or not base64url")]
    Member(&'static str),
    #[error("RSA key rejected by aws-lc: {0}")]
    Rejected(String),
    #[error("RSA modulus is {0} bits; at least 2048 are required")]
    TooSmall(usize),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VerifyError {
    #[error("token is not a compact JWS")]
    Malformed,
    #[error("unsupported or mismatched header")]
    Header,
    #[error("unknown kid")]
    UnknownKid,
    #[error("bad signature")]
    Signature,
}

struct PublicKey {
    n: Vec<u8>,
    e: Vec<u8>,
}

pub struct SigningKeys {
    kid: String,
    pair: RsaKeyPair,
    der: Secret<Vec<u8>>,
    rng: SystemRandom,
    /// Every published key by kid: the signing key plus any public-only keys kept for an
    /// overlap after a rotation.
    verify: BTreeMap<String, PublicKey>,
    jwks: Value,
}

impl SigningKeys {
    /// Parse a JWK set in the shape `JWKSet.parse` reads today (`kelta.auth.jwk-set`).
    pub fn from_jwk_set(json_text: &str) -> Result<Self, KeyError> {
        let set: Value =
            serde_json::from_str(json_text).map_err(|e| KeyError::Json(e.to_string()))?;
        let keys = set
            .get("keys")
            .and_then(Value::as_array)
            .ok_or_else(|| KeyError::Json("no `keys` array".into()))?;

        let rsa: Vec<&Map<String, Value>> = keys
            .iter()
            .filter_map(Value::as_object)
            .filter(|k| k.get("kty").and_then(Value::as_str) == Some("RSA"))
            .collect();
        let private: Vec<&&Map<String, Value>> =
            rsa.iter().filter(|k| k.contains_key("d")).collect();
        let signer = match private.len() {
            0 => return Err(KeyError::NoSigningKey),
            1 => private[0],
            n => return Err(KeyError::AmbiguousSigningKey(n)),
        };

        let member = |k: &Map<String, Value>, name: &'static str| -> Result<Vec<u8>, KeyError> {
            k.get(name)
                .and_then(Value::as_str)
                .and_then(b64url_decode)
                .ok_or(KeyError::Member(name))
        };

        // PKCS#1 RSAPrivateKey; Nimbus-generated keys always carry the CRT members.
        let parts = [
            member(signer, "n")?,
            member(signer, "e")?,
            member(signer, "d")?,
            member(signer, "p")?,
            member(signer, "q")?,
            member(signer, "dp")?,
            member(signer, "dq")?,
            member(signer, "qi")?,
        ];
        let der = pkcs1_der(&parts);
        let pair = RsaKeyPair::from_der(&der).map_err(|e| KeyError::Rejected(e.to_string()))?;
        let bits = pair.public_modulus_len() * 8;
        if bits < 2048 {
            return Err(KeyError::TooSmall(bits));
        }
        let kid = signer
            .get("kid")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| rsa_thumbprint(&parts[0], &parts[1]));

        let mut verify = BTreeMap::new();
        let mut published = Vec::new();
        for k in &rsa {
            let n = member(k, "n")?;
            let e = member(k, "e")?;
            let this_kid = k
                .get("kid")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| rsa_thumbprint(&n, &e));
            // Public members only, plus the metadata members Nimbus keeps in toPublicJWK().
            let mut jwk = Map::new();
            jwk.insert("kty".into(), json!("RSA"));
            jwk.insert("e".into(), json!(b64url(&e)));
            for meta in ["use", "alg", "key_ops"] {
                if let Some(v) = k.get(meta) {
                    jwk.insert(meta.into(), v.clone());
                }
            }
            jwk.insert("kid".into(), json!(this_kid));
            jwk.insert("n".into(), json!(b64url(&n)));
            published.push(Value::Object(jwk));
            verify.insert(this_kid, PublicKey { n, e });
        }

        Ok(Self {
            kid,
            pair,
            der: Secret::new(der),
            rng: SystemRandom::new(),
            verify,
            jwks: json!({ "keys": published }),
        })
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The public JWK set served at `/oauth2/jwks`.
    pub fn jwks(&self) -> &Value {
        &self.jwks
    }

    /// Compact JWS, RS256. The header is `{"kid","alg"}` with no `typ`, the same as
    /// `NimbusJwtEncoder` writes today.
    pub fn sign(&self, claims: &Value) -> String {
        let header = json!({ "kid": self.kid, "alg": "RS256" });
        let signing_input = format!(
            "{}.{}",
            b64url(header.to_string().as_bytes()),
            b64url(claims.to_string().as_bytes())
        );
        let sig = self.sign_raw(signing_input.as_bytes());
        format!("{signing_input}.{}", b64url(&sig))
    }

    /// Verify a token this provider signed (ID token hints, access tokens at `/userinfo`).
    /// Claims are returned unchecked; time and audience checks are the caller's.
    pub fn verify(&self, token: &str) -> Result<Value, VerifyError> {
        let mut it = token.split('.');
        let (Some(h), Some(p), Some(s), None) = (it.next(), it.next(), it.next(), it.next()) else {
            return Err(VerifyError::Malformed);
        };
        let header: Value = b64url_decode(h)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or(VerifyError::Malformed)?;
        if header.get("alg").and_then(Value::as_str) != Some("RS256") {
            return Err(VerifyError::Header);
        }
        let kid = header
            .get("kid")
            .and_then(Value::as_str)
            .ok_or(VerifyError::Header)?;
        let key = self.verify.get(kid).ok_or(VerifyError::UnknownKid)?;
        let sig = b64url_decode(s).ok_or(VerifyError::Malformed)?;
        let input = &token[..h.len() + 1 + p.len()];
        RsaPublicKeyComponents {
            n: &key.n,
            e: &key.e,
        }
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            input.as_bytes(),
            &sig,
        )
        .map_err(|_| VerifyError::Signature)?;
        b64url_decode(p)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or(VerifyError::Malformed)
    }

    /// The signing key as PKCS#1 DER (for the bench's `jsonwebtoken` comparison).
    pub fn pkcs1_der(&self) -> &Secret<Vec<u8>> {
        &self.der
    }

    /// Raw RS256 signature over `input` (PKCS#1 v1.5 is deterministic, so this can be compared
    /// byte for byte with another signer's output).
    pub fn sign_raw(&self, input: &[u8]) -> Vec<u8> {
        let mut sig = vec![0u8; self.pair.public_modulus_len()];
        self.pair
            .sign(&signature::RSA_PKCS1_SHA256, &self.rng, input, &mut sig)
            .expect("RSA signing with a validated key does not fail");
        sig
    }
}

/// RFC 7638 thumbprint, used as the kid when a JWK has none.
fn rsa_thumbprint(n: &[u8], e: &[u8]) -> String {
    let canonical = format!(r#"{{"e":"{}","kty":"RSA","n":"{}"}}"#, b64url(e), b64url(n));
    b64url(&sha256(canonical.as_bytes()))
}

// ── DER (PKCS#1 RSAPrivateKey) ─────────────────────────────────────────────────────────────

fn der_len(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let first = bytes
            .iter()
            .position(|&b| b != 0)
            .unwrap_or(bytes.len() - 1);
        out.push(0x80 | (bytes.len() - first) as u8);
        out.extend_from_slice(&bytes[first..]);
    }
}

fn der_uint(value: &[u8], out: &mut Vec<u8>) {
    let first = value
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(value.len().saturating_sub(1));
    let v = if value.is_empty() {
        &[0u8][..]
    } else {
        &value[first..]
    };
    let pad = v[0] & 0x80 != 0;
    out.push(0x02);
    der_len(v.len() + usize::from(pad), out);
    if pad {
        out.push(0);
    }
    out.extend_from_slice(v);
}

/// `RSAPrivateKey ::= SEQUENCE { version 0, n, e, d, p, q, dp, dq, qi }` (RFC 8017 A.1.2).
fn pkcs1_der(parts: &[Vec<u8>; 8]) -> Vec<u8> {
    let mut body = Vec::new();
    der_uint(&[0], &mut body);
    for p in parts {
        der_uint(p, &mut body);
    }
    let mut out = vec![0x30];
    der_len(body.len(), &mut out);
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_integer_encoding() {
        let mut out = Vec::new();
        der_uint(&[0x00, 0x80], &mut out);
        assert_eq!(out, [0x02, 0x02, 0x00, 0x80]);
        out.clear();
        der_uint(&[0x7f], &mut out);
        assert_eq!(out, [0x02, 0x01, 0x7f]);
        out.clear();
        der_uint(&[0], &mut out);
        assert_eq!(out, [0x02, 0x01, 0x00]);
        out.clear();
        der_len(300, &mut out);
        assert_eq!(out, [0x82, 0x01, 0x2c]);
    }

    #[test]
    fn refuses_public_only_set() {
        let set = r#"{"keys":[{"kty":"RSA","e":"AQAB","n":"AQAB","kid":"x"}]}"#;
        assert!(matches!(
            SigningKeys::from_jwk_set(set),
            Err(KeyError::NoSigningKey)
        ));
    }
}
