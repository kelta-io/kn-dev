//! The signing keys (spec p1/09a → Keys): today's `JWK_SET` format, parsed once and signed with
//! `aws-lc-rs` (spike e decisions 12 to 14; the `rsa` crate is banned in `deny.toml`).
//!
//! Exactly one RSA key carries private members and signs; public-only keys are published for a
//! rotation overlap and accepted when verifying. Every problem refuses to start: no set, a
//! non-RSA key, two private keys, a duplicate `kid`, `use` other than `sig`, `alg` other than
//! `RS256`, a modulus under 2,048 bits. A key with no `kid` gets its RFC 7638 thumbprint. The
//! private key's DER is a [`Secret`].

use std::collections::BTreeMap;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{self, RsaKeyPair, RsaPublicKeyComponents};
use kn_config::Secret;
use serde_json::{Map, Value, json};

use crate::util::{b64url, b64url_decode, sha256};

/// The smallest modulus accepted, in bits.
pub const MIN_BITS: usize = 2048;

/// Why `JWK_SET` refuses to start. The text names the problem and the `kid` (public), never a
/// key member.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KeyError {
    /// Not JSON, or no `keys` array.
    #[error("must be a JWK set: {0}")]
    Shape(&'static str),
    /// A key that is not RSA.
    #[error("key {0} is not an RSA key")]
    NotRsa(String),
    /// No key with private members.
    #[error("has no RSA key with private members to sign with")]
    NoSigningKey,
    /// More than one key with private members.
    #[error("has {0} keys with private members; exactly one may sign")]
    TwoPrivateKeys(usize),
    /// Two keys share a `kid`.
    #[error("has two keys with kid {0}")]
    DuplicateKid(String),
    /// `use` other than `sig`.
    #[error("key {0} has a use other than sig")]
    NotForSigning(String),
    /// `alg` other than `RS256`.
    #[error("key {0} has an alg other than RS256")]
    WrongAlgorithm(String),
    /// A member missing or not base64url.
    #[error("key {kid} has no valid {member} member")]
    Member {
        /// The key.
        kid: String,
        /// The member.
        member: &'static str,
    },
    /// aws-lc refused the private key.
    #[error("key {0} is not a valid RSA private key")]
    Rejected(String),
    /// A modulus under [`MIN_BITS`].
    #[error("key {kid} has {bits} bits; at least 2048 are required")]
    TooSmall {
        /// The key.
        kid: String,
        /// Its modulus size.
        bits: usize,
    },
}

/// Why a bearer token or an `id_token_hint` does not verify. Every variant is a `401` at
/// userinfo; none carries the token.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VerifyError {
    /// Not a compact JWS.
    #[error("not a compact JWS")]
    Malformed,
    /// `alg` is not `RS256`, a `crit` header, no `kid`, or the wrong `typ`.
    #[error("unsupported header")]
    Header,
    /// The `kid` names no key of the set.
    #[error("unknown kid")]
    UnknownKid,
    /// The signature does not verify.
    #[error("bad signature")]
    Signature,
}

/// The `typ` a token's header must (or must not) carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typ {
    /// `at+jwt`: an access token (RFC 9068 §2.1).
    AccessToken,
    /// No `typ`: an ID token.
    None,
}

struct PublicKey {
    n: Vec<u8>,
    e: Vec<u8>,
}

/// The parsed key set.
pub struct SigningKeys {
    kid: String,
    pair: RsaKeyPair,
    der: Secret<Vec<u8>>,
    rng: SystemRandom,
    verify: BTreeMap<String, PublicKey>,
    jwks: Value,
}

impl std::fmt::Debug for SigningKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningKeys")
            .field("kid", &self.kid)
            .field("kids", &self.verify.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

fn member(key: &Map<String, Value>, kid: &str, name: &'static str) -> Result<Vec<u8>, KeyError> {
    key.get(name)
        .and_then(Value::as_str)
        .and_then(b64url_decode)
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| KeyError::Member {
            kid: kid.to_owned(),
            member: name,
        })
}

impl SigningKeys {
    /// Parses a JWK set in the shape today's `JWK_SET` holds (Nimbus `JWKSet.parse`).
    pub fn from_jwk_set(text: &str) -> Result<Self, KeyError> {
        let set: Value = serde_json::from_str(text).map_err(|_| KeyError::Shape("not JSON"))?;
        let keys = set
            .get("keys")
            .and_then(Value::as_array)
            .ok_or(KeyError::Shape("no keys array"))?;
        if keys.is_empty() {
            return Err(KeyError::Shape("the keys array is empty"));
        }
        let mut objects = Vec::with_capacity(keys.len());
        for (i, key) in keys.iter().enumerate() {
            let object = key.as_object().ok_or(KeyError::Shape("a key is not an object"))?;
            let label = object
                .get("kid")
                .and_then(Value::as_str)
                .map_or_else(|| format!("#{i}"), str::to_owned);
            if object.get("kty").and_then(Value::as_str) != Some("RSA") {
                return Err(KeyError::NotRsa(label));
            }
            if object.get("use").is_some_and(|u| u.as_str() != Some("sig")) {
                return Err(KeyError::NotForSigning(label));
            }
            if object.get("alg").is_some_and(|a| a.as_str() != Some("RS256")) {
                return Err(KeyError::WrongAlgorithm(label));
            }
            objects.push((label, object));
        }

        let private: Vec<_> = objects.iter().filter(|(_, k)| k.contains_key("d")).collect();
        let (signer_label, signer) = match private.as_slice() {
            [] => return Err(KeyError::NoSigningKey),
            [one] => (one.0.clone(), one.1),
            more => return Err(KeyError::TwoPrivateKeys(more.len())),
        };

        // PKCS#1 RSAPrivateKey; Nimbus-generated keys always carry the CRT members.
        let mut parts: Vec<Vec<u8>> = Vec::with_capacity(8);
        for name in ["n", "e", "d", "p", "q", "dp", "dq", "qi"] {
            parts.push(member(signer, &signer_label, name)?);
        }
        let der = Secret::new(pkcs1_der(&parts));
        let pair = RsaKeyPair::from_der(der.expose()).map_err(|_| KeyError::Rejected(signer_label.clone()))?;
        let bits = pair.public_modulus_len() * 8;
        if bits < MIN_BITS {
            return Err(KeyError::TooSmall {
                kid: signer_label,
                bits,
            });
        }

        let mut verify = BTreeMap::new();
        let mut published = Vec::new();
        let mut signing_kid = None;
        for (label, key) in &objects {
            let n = member(key, label, "n")?;
            let e = member(key, label, "e")?;
            let bits = significant_bits(&n);
            if bits < MIN_BITS {
                return Err(KeyError::TooSmall {
                    kid: label.clone(),
                    bits,
                });
            }
            let kid = key
                .get("kid")
                .and_then(Value::as_str)
                .map_or_else(|| rsa_thumbprint(&n, &e), str::to_owned);
            if std::ptr::eq(*key, signer) {
                signing_kid = Some(kid.clone());
            }
            // Public members only, plus the metadata Nimbus keeps in toPublicJWK().
            let mut jwk = Map::new();
            jwk.insert("kty".into(), json!("RSA"));
            jwk.insert("e".into(), json!(b64url(&e)));
            for meta in ["use", "alg", "key_ops"] {
                if let Some(v) = key.get(meta) {
                    jwk.insert(meta.into(), v.clone());
                }
            }
            jwk.insert("kid".into(), json!(kid));
            jwk.insert("n".into(), json!(b64url(&n)));
            if verify.insert(kid.clone(), PublicKey { n, e }).is_some() {
                return Err(KeyError::DuplicateKid(kid));
            }
            published.push(Value::Object(jwk));
        }
        let kid = signing_kid.ok_or(KeyError::NoSigningKey)?;
        Ok(Self {
            kid,
            pair,
            der,
            rng: SystemRandom::new(),
            verify,
            jwks: json!({ "keys": published }),
        })
    }

    /// The signing key's `kid`.
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The public set, served at `I/oauth2/jwks` and `GET /internal/jwks`.
    pub fn jwks(&self) -> &Value {
        &self.jwks
    }

    /// The private key as PKCS#1 DER.
    pub fn private_der(&self) -> &Secret<Vec<u8>> {
        &self.der
    }

    /// A compact JWS, RS256, of `claims`. The header is `{"kid","alg"}` plus `"typ":"at+jwt"`
    /// for an access token (Q12 as amended).
    pub fn sign(&self, typ: Typ, claims: &Value) -> String {
        let header = match typ {
            Typ::AccessToken => json!({ "kid": self.kid, "alg": "RS256", "typ": "at+jwt" }),
            Typ::None => json!({ "kid": self.kid, "alg": "RS256" }),
        };
        let signing_input = format!(
            "{}.{}",
            b64url(header.to_string().as_bytes()),
            b64url(claims.to_string().as_bytes())
        );
        let signature = self.sign_raw(signing_input.as_bytes());
        format!("{signing_input}.{}", b64url(&signature))
    }

    /// Raw RS256 signature (PKCS#1 v1.5 is deterministic: the Nimbus comparison test reads it).
    #[allow(
        clippy::expect_used,
        reason = "signing with a key aws-lc parsed and sized cannot fail"
    )]
    pub fn sign_raw(&self, input: &[u8]) -> Vec<u8> {
        let mut signature = vec![0_u8; self.pair.public_modulus_len()];
        self.pair
            .sign(&signature::RSA_PKCS1_SHA256, &self.rng, input, &mut signature)
            .expect("RS256 with a parsed key");
        signature
    }

    /// Verifies a token of this provider and answers its claims, unchecked (time, issuer and
    /// audience are the caller's). `typ` is what the header must say: bearer verification
    /// (finding 1) passes [`Typ::AccessToken`]; an `id_token_hint` passes [`Typ::None`]. Always
    /// refused: an `alg` other than `RS256`, a `crit` header, a missing or unknown `kid`.
    pub fn verify(&self, typ: Typ, token: &str) -> Result<Value, VerifyError> {
        let mut parts = token.split('.');
        let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(VerifyError::Malformed);
        };
        let header: Map<String, Value> = b64url_decode(h)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or(VerifyError::Malformed)?;
        if header.get("alg").and_then(Value::as_str) != Some("RS256") || header.contains_key("crit") {
            return Err(VerifyError::Header);
        }
        let header_typ = header.get("typ").map(|t| t.as_str());
        match (typ, header_typ) {
            (Typ::AccessToken, Some(Some(t))) if t.eq_ignore_ascii_case("at+jwt") => {}
            (Typ::None, None) => {}
            _ => return Err(VerifyError::Header),
        }
        let kid = header.get("kid").and_then(Value::as_str).ok_or(VerifyError::Header)?;
        let key = self.verify.get(kid).ok_or(VerifyError::UnknownKid)?;
        let signature = b64url_decode(s).ok_or(VerifyError::Malformed)?;
        let input = &token[..h.len() + 1 + p.len()];
        RsaPublicKeyComponents { n: &key.n, e: &key.e }
            .verify(&signature::RSA_PKCS1_2048_8192_SHA256, input.as_bytes(), &signature)
            .map_err(|_| VerifyError::Signature)?;
        b64url_decode(p)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or(VerifyError::Malformed)
    }
}

/// The number of significant bits of a big-endian unsigned integer.
fn significant_bits(bytes: &[u8]) -> usize {
    let Some(first) = bytes.iter().position(|&b| b != 0) else {
        return 0;
    };
    (bytes.len() - first - 1) * 8 + (8 - bytes[first].leading_zeros() as usize)
}

/// RFC 7638 thumbprint: the `kid` of a key that has none.
fn rsa_thumbprint(n: &[u8], e: &[u8]) -> String {
    let canonical = format!(r#"{{"e":"{}","kty":"RSA","n":"{}"}}"#, b64url(e), b64url(n));
    b64url(&sha256(canonical.as_bytes()))
}

fn der_len(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(u8::try_from(len).unwrap_or(0));
    } else {
        let bytes = len.to_be_bytes();
        let first = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len() - 1);
        out.push(0x80 | u8::try_from(bytes.len() - first).unwrap_or(0));
        out.extend_from_slice(&bytes[first..]);
    }
}

fn der_uint(value: &[u8], out: &mut Vec<u8>) {
    let first = value
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(value.len().saturating_sub(1));
    let v = if value.is_empty() { &[0_u8][..] } else { &value[first..] };
    let pad = v[0] & 0x80 != 0;
    out.push(0x02);
    der_len(v.len() + usize::from(pad), out);
    if pad {
        out.push(0);
    }
    out.extend_from_slice(v);
}

/// `RSAPrivateKey ::= SEQUENCE { version 0, n, e, d, p, q, dp, dq, qi }` (RFC 8017 A.1.2).
fn pkcs1_der(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    der_uint(&[0], &mut body);
    for part in parts {
        der_uint(part, &mut body);
    }
    let mut out = vec![0x30];
    der_len(body.len(), &mut out);
    out.extend_from_slice(&body);
    out
}

/// Test keys: RSA keys generated once per test binary, as today's JWK set members.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use std::sync::OnceLock;

    use aws_lc_rs::encoding::AsDer as _;
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use serde_json::{Map, Value, json};

    use crate::util::b64url;

    /// The members `n, e, d, p, q, dp, dq, qi` of a fresh key of `size`.
    #[allow(clippy::expect_used, reason = "test key generation")]
    pub fn generate(size: KeySize) -> Vec<Vec<u8>> {
        let pair = KeyPair::generate(size).expect("generate an RSA key");
        let pkcs8 = pair.as_der().expect("PKCS#8 DER");
        pkcs8_rsa_members(pkcs8.as_ref()).expect("parse the generated PKCS#8")
    }

    /// The private JWK of `members`, with `kid`.
    pub fn private_jwk(members: &[Vec<u8>], kid: Option<&str>) -> Value {
        let mut jwk = Map::new();
        jwk.insert("kty".into(), json!("RSA"));
        for (name, value) in ["n", "e", "d", "p", "q", "dp", "dq", "qi"].iter().zip(members) {
            jwk.insert((*name).into(), json!(b64url(value)));
        }
        if let Some(kid) = kid {
            jwk.insert("kid".into(), json!(kid));
        }
        Value::Object(jwk)
    }

    /// The public JWK of `members`, with `kid`.
    pub fn public_jwk(members: &[Vec<u8>], kid: &str) -> Value {
        json!({ "kty": "RSA", "kid": kid, "n": b64url(&members[0]), "e": b64url(&members[1]) })
    }

    /// The members of one 2048-bit test key, made once.
    pub fn key_a() -> &'static [Vec<u8>] {
        static KEY: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
        KEY.get_or_init(|| generate(KeySize::Rsa2048))
    }

    /// The members of a second 2048-bit test key, made once.
    pub fn key_b() -> &'static [Vec<u8>] {
        static KEY: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
        KEY.get_or_init(|| generate(KeySize::Rsa2048))
    }

    /// A `JWK_SET` with [`key_a`] as the signing key (`kid` `test-a`).
    pub fn jwk_set() -> String {
        json!({ "keys": [private_jwk(key_a(), Some("test-a"))] }).to_string()
    }

    fn read_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, rest) = input.split_first()?;
        let (&first, rest) = rest.split_first()?;
        let (len, rest) = if first < 0x80 {
            (usize::from(first), rest)
        } else {
            let count = usize::from(first & 0x7f);
            if count > rest.len() || count > 4 {
                return None;
            }
            let len = rest[..count]
                .iter()
                .fold(0_usize, |acc, b| (acc << 8) | usize::from(*b));
            (len, &rest[count..])
        };
        if len > rest.len() {
            return None;
        }
        Some((tag, &rest[..len], &rest[len..]))
    }

    /// The RSA members of a PKCS#8 `PrivateKeyInfo` holding an RSA key.
    fn pkcs8_rsa_members(der: &[u8]) -> Option<Vec<Vec<u8>>> {
        let (_, info, _) = read_tlv(der)?;
        let (_, _version, rest) = read_tlv(info)?;
        let (_, _algorithm, rest) = read_tlv(rest)?;
        let (tag, octets, _) = read_tlv(rest)?;
        if tag != 0x04 {
            return None;
        }
        let (_, mut body, _) = read_tlv(octets)?;
        let mut members = Vec::new();
        let (_, _version, rest) = read_tlv(body)?;
        body = rest;
        for _ in 0..8 {
            let (tag, value, rest) = read_tlv(body)?;
            if tag != 0x02 {
                return None;
            }
            let trimmed = match value.split_first() {
                Some((0, tail)) if !tail.is_empty() => tail,
                _ => value,
            };
            members.push(trimmed.to_vec());
            body = rest;
        }
        Some(members)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use aws_lc_rs::rsa::KeySize;
    use serde_json::json;

    use super::testing::*;
    use super::*;

    fn set(keys: Vec<Value>) -> String {
        json!({ "keys": keys }).to_string()
    }

    #[test]
    fn der_integer_encoding() {
        let mut out = Vec::new();
        der_uint(&[0x00, 0x80], &mut out);
        assert_eq!(out, [0x02, 0x02, 0x00, 0x80]);
        out.clear();
        der_uint(&[0x7f], &mut out);
        assert_eq!(out, [0x02, 0x01, 0x7f]);
        out.clear();
        der_len(300, &mut out);
        assert_eq!(out, [0x82, 0x01, 0x2c]);
    }

    #[test]
    fn signs_and_verifies_with_the_typ_it_was_given() {
        let keys = SigningKeys::from_jwk_set(&jwk_set()).unwrap();
        assert_eq!(keys.kid(), "test-a");
        let claims = json!({ "sub": "x" });
        let access = keys.sign(Typ::AccessToken, &claims);
        let id = keys.sign(Typ::None, &claims);
        assert_eq!(keys.verify(Typ::AccessToken, &access).unwrap(), claims);
        assert_eq!(keys.verify(Typ::None, &id).unwrap(), claims);
        // Finding 1: an ID token is not a bearer token, and an access token is not an ID token.
        assert_eq!(keys.verify(Typ::AccessToken, &id), Err(VerifyError::Header));
        assert_eq!(keys.verify(Typ::None, &access), Err(VerifyError::Header));
    }

    #[test]
    fn jwks_has_public_members_only() {
        let keys = SigningKeys::from_jwk_set(&jwk_set()).unwrap();
        let jwk = &keys.jwks()["keys"][0];
        let mut names: Vec<&str> = jwk.as_object().unwrap().keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["e", "kid", "kty", "n"]);
    }

    #[test]
    fn a_public_only_key_verifies_for_the_rotation_overlap() {
        let old = SigningKeys::from_jwk_set(&set(vec![private_jwk(key_b(), Some("old"))])).unwrap();
        let token = old.sign(Typ::AccessToken, &json!({ "a": 1 }));
        let rotated = SigningKeys::from_jwk_set(&set(vec![
            private_jwk(key_a(), Some("new")),
            public_jwk(key_b(), "old"),
        ]))
        .unwrap();
        assert_eq!(rotated.kid(), "new");
        assert!(rotated.verify(Typ::AccessToken, &token).is_ok());
        assert_eq!(rotated.jwks()["keys"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn missing_kid_gets_the_thumbprint() {
        let keys = SigningKeys::from_jwk_set(&set(vec![private_jwk(key_a(), None)])).unwrap();
        assert_eq!(keys.kid(), rsa_thumbprint(&key_a()[0], &key_a()[1]));
    }

    /// C4 and finding 25: every refusal of the key set.
    #[test]
    fn refusals() {
        let a = || private_jwk(key_a(), Some("a"));
        assert_eq!(
            SigningKeys::from_jwk_set("{}").unwrap_err(),
            KeyError::Shape("no keys array")
        );
        assert_eq!(
            SigningKeys::from_jwk_set(&set(vec![public_jwk(key_a(), "a")])).unwrap_err(),
            KeyError::NoSigningKey
        );
        assert_eq!(
            SigningKeys::from_jwk_set(&set(vec![a(), private_jwk(key_b(), Some("b"))])).unwrap_err(),
            KeyError::TwoPrivateKeys(2)
        );
        assert_eq!(
            SigningKeys::from_jwk_set(&set(vec![a(), public_jwk(key_b(), "a")])).unwrap_err(),
            KeyError::DuplicateKid("a".into())
        );
        assert_eq!(
            SigningKeys::from_jwk_set(&set(vec![json!({ "kty": "EC", "kid": "ec" })])).unwrap_err(),
            KeyError::NotRsa("ec".into())
        );
        let mut enc = a();
        enc["use"] = json!("enc");
        assert_eq!(
            SigningKeys::from_jwk_set(&set(vec![enc])).unwrap_err(),
            KeyError::NotForSigning("a".into())
        );
        let mut ps = a();
        ps["alg"] = json!("PS256");
        assert_eq!(
            SigningKeys::from_jwk_set(&set(vec![ps])).unwrap_err(),
            KeyError::WrongAlgorithm("a".into())
        );
        let mut sig = a();
        sig["use"] = json!("sig");
        sig["alg"] = json!("RS256");
        assert!(SigningKeys::from_jwk_set(&set(vec![sig])).is_ok());
    }

    #[test]
    fn a_key_under_2048_bits_refuses_to_start() {
        // aws-lc does not generate keys under 2048 bits: a 2048-bit public key with its top
        // bytes cleared stands for a small published key.
        let mut small = public_jwk(key_b(), "small");
        let mut n = key_b()[0].clone();
        n.drain(..16);
        small["n"] = json!(b64url(&n));
        let err = SigningKeys::from_jwk_set(&set(vec![private_jwk(key_a(), Some("a")), small])).unwrap_err();
        assert!(matches!(err, KeyError::TooSmall { .. }), "{err:?}");
        let _ = generate(KeySize::Rsa2048);
    }

    #[test]
    fn verify_refuses_forged_headers() {
        let keys = SigningKeys::from_jwk_set(&jwk_set()).unwrap();
        let payload = b64url(br#"{"sub":"x"}"#);
        for header in [
            r#"{"alg":"none","typ":"at+jwt","kid":"test-a"}"#,
            r#"{"alg":"HS256","typ":"at+jwt","kid":"test-a"}"#,
            r#"{"alg":"RS256","typ":"at+jwt","kid":"test-a","crit":["exp"]}"#,
            r#"{"alg":"RS256","typ":"at+jwt"}"#,
        ] {
            let token = format!("{}.{payload}.", b64url(header.as_bytes()));
            assert_eq!(
                keys.verify(Typ::AccessToken, &token),
                Err(VerifyError::Header),
                "{header}"
            );
        }
        let unknown = format!(
            "{}.{payload}.AA",
            b64url(br#"{"alg":"RS256","typ":"at+jwt","kid":"other"}"#)
        );
        assert_eq!(keys.verify(Typ::AccessToken, &unknown), Err(VerifyError::UnknownKid));
        let token = keys.sign(Typ::AccessToken, &json!({ "sub": "x" }));
        let tampered = format!("{}x", &token[..token.len() - 1]);
        assert!(keys.verify(Typ::AccessToken, &tampered).is_err());
    }
}
