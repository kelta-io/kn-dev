//! DPoP proofs at the token endpoint (RFC 9449 §4.3; kn-dev spec p8/03 R7): the proof's checks in
//! order, then its `jti` taken once in `KN_IDENTITY_CHALLENGES`. A proof binds a refresh family
//! (and the code that starts it) to a key the device holds; access tokens stay bearer tokens (C3).
//! No server nonce is sent (C4): the one-use `jti` and the age window bound replay.

use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use jiff::Timestamp;
use kn_jose::jwk::PublicKey;
use kn_jose::jws;
use serde::Serialize;
use serde_json::{Map, Value};

use super::token::TokenError;
use crate::store::kv::{Bucket, KvError, KvStore};
use crate::util::{b64url_decode, sha256_hex};
use crate::web::oauth_error;

/// The proof's `typ` (RFC 9449 §4.2).
pub const TYP: &str = "dpop+jwt";
/// The one signing algorithm (discovery's `dpop_signing_alg_values_supported`).
pub const ALG: &str = "ES256";
/// The largest proof read.
pub const MAX_PROOF_BYTES: usize = 4096;
/// How far in the future a proof's `iat` may be.
pub const FUTURE_SKEW: Duration = Duration::from_secs(5);
/// The `jti` length bounds, in characters.
pub const JTI_LENGTH: std::ops::RangeInclusive<usize> = 16..=64;

/// The private members of a JWK (RFC 7518 §6.2.2, §6.3.2, §6.4.1): a proof's key has none.
const PRIVATE_MEMBERS: [&str; 7] = ["d", "p", "q", "dp", "dq", "qi", "k"];

/// Why a proof is refused. Every case answers the same `invalid_dpop_proof`; the case is for the
/// unit tests only, never a log line or a label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    /// No `DPoP` header, or more than one.
    Count,
    /// Not a compact JWS.
    Malformed,
    /// `typ` is not `dpop+jwt`.
    Typ,
    /// `alg` is not `ES256`.
    Alg,
    /// `jwk` is not a public P-256 key.
    Jwk,
    /// The signature does not verify with `jwk`.
    Signature,
    /// `htm` is not `POST`.
    Htm,
    /// `htu` is not the endpoint's URL.
    Htu,
    /// `iat` is missing, too old or too new.
    Iat,
    /// `jti` is missing or of the wrong length.
    Jti,
    /// An `ath` claim, which the token endpoint never takes.
    Ath,
}

/// A proof that passed every check but the replay check.
#[derive(Debug)]
pub struct Checked {
    /// The key's RFC 7638 thumbprint.
    pub jkt: String,
    jti: String,
}

/// Why a proof was refused at the endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A bad proof, or none: `400` `invalid_dpop_proof`.
    Invalid,
    /// The `jti` was seen: `400` `invalid_dpop_proof`.
    Replayed,
    /// The KV store failed: `503`, nothing spent.
    Unavailable,
}

/// The `invalid_dpop_proof` answer (RFC 9449 §5), one description for every case.
pub const INVALID_PROOF: TokenError = TokenError::BadRequest("invalid_dpop_proof", "The DPoP proof is not valid.");

impl Refused {
    /// The token-endpoint failure.
    pub fn token_error(self) -> TokenError {
        match self {
            Self::Invalid | Self::Replayed => INVALID_PROOF,
            Self::Unavailable => TokenError::Unavailable,
        }
    }
}

/// The `invalid_dpop_proof` response, for routes that answer outside [`TokenError`].
pub fn invalid_response() -> Response {
    oauth_error(
        StatusCode::BAD_REQUEST,
        "invalid_dpop_proof",
        "The DPoP proof is not valid.",
    )
}

/// R7's checks on the request's `DPoP` header for `htu` (the endpoint's public URL, the issuer's
/// own spelling) at `now`, in order. The replay check is [`spend`].
pub fn check(headers: &HeaderMap, htu: &str, now: Timestamp, max_age: Duration) -> Result<Checked, Invalid> {
    let mut values = headers.get_all("dpop").iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return Err(Invalid::Count);
    };
    let proof = value.to_str().map_err(|_| Invalid::Malformed)?;
    check_proof(proof, htu, now, max_age)
}

/// [`check`] on one proof.
pub fn check_proof(proof: &str, htu: &str, now: Timestamp, max_age: Duration) -> Result<Checked, Invalid> {
    let decoded = jws::decode(proof, MAX_PROOF_BYTES).map_err(|_| Invalid::Malformed)?;
    if decoded.header.get("typ").and_then(Value::as_str) != Some(TYP) {
        return Err(Invalid::Typ);
    }
    if decoded.header.get("alg").and_then(Value::as_str) != Some(ALG) || decoded.header.contains_key("crit") {
        return Err(Invalid::Alg);
    }
    let key = decoded
        .header
        .get("jwk")
        .and_then(Value::as_object)
        .and_then(public_key)
        .ok_or(Invalid::Jwk)?;
    if !decoded.verifies_with(&key) {
        return Err(Invalid::Signature);
    }
    let claims = &decoded.claims;
    if claims.get("htm").and_then(Value::as_str) != Some("POST") {
        return Err(Invalid::Htm);
    }
    if claims.get("htu").and_then(Value::as_str) != Some(htu) || htu.contains(['?', '#']) {
        return Err(Invalid::Htu);
    }
    let iat = claims.get("iat").and_then(Value::as_i64).ok_or(Invalid::Iat)?;
    let now_s = now.as_second();
    let oldest = now_s.saturating_sub(i64::try_from(max_age.as_secs()).unwrap_or(i64::MAX));
    let newest = now_s.saturating_add(i64::try_from(FUTURE_SKEW.as_secs()).unwrap_or(0));
    if iat < oldest || iat > newest {
        return Err(Invalid::Iat);
    }
    let jti = claims.get("jti").and_then(Value::as_str).ok_or(Invalid::Jti)?;
    if !JTI_LENGTH.contains(&jti.chars().count()) {
        return Err(Invalid::Jti);
    }
    if claims.contains_key("ath") {
        return Err(Invalid::Ath);
    }
    Ok(Checked {
        jkt: key.thumbprint(),
        jti: jti.to_owned(),
    })
}

/// A public P-256 JWK: `kty` `EC`, `crv` `P-256`, 32-byte `x` and `y`, no private member.
fn public_key(jwk: &Map<String, Value>) -> Option<PublicKey> {
    if PRIVATE_MEMBERS.iter().any(|m| jwk.contains_key(*m)) {
        return None;
    }
    let field = |name: &str| jwk.get(name).and_then(Value::as_str);
    if field("kty") != Some("EC") || field("crv") != Some("P-256") {
        return None;
    }
    let x = b64url_decode(field("x")?)?;
    let y = b64url_decode(field("y")?)?;
    if x.len() != 32 || y.len() != 32 {
        return None;
    }
    let mut point = Vec::with_capacity(65);
    point.push(0x04);
    point.extend_from_slice(&x);
    point.extend_from_slice(&y);
    PublicKey::from_point(&point).ok()
}

/// The replay marker's key: `p.<sha256(jti)>`.
pub fn replay_key(jti: &str) -> String {
    format!("p.{}", sha256_hex(jti.as_bytes()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Seen {
    expires_at: i64,
}

/// Takes the proof's `jti` once: an expected-absent write with a TTL of twice `max_age`. A
/// replay is [`Refused::Replayed`]; a KV failure is [`Refused::Unavailable`] and spends nothing.
pub async fn spend(kv: &KvStore, checked: &Checked, now: Timestamp, max_age: Duration) -> Result<(), Refused> {
    let ttl = max_age.saturating_mul(2);
    let expires_at = now
        .as_second()
        .saturating_add(i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX));
    match kv
        .create(
            Bucket::Challenges,
            &replay_key(&checked.jti),
            &Seen { expires_at },
            ttl,
            128,
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(KvError::Exists | KvError::Conflict) => Err(Refused::Replayed),
        Err(_) => Err(Refused::Unavailable),
    }
}

/// [`check`] then [`spend`], counted in `identity_dpop_proofs_total`: the key's thumbprint.
pub async fn verify(
    kv: &KvStore,
    headers: &HeaderMap,
    htu: &str,
    now: Timestamp,
    max_age: Duration,
) -> Result<String, Refused> {
    let checked = match check(headers, htu, now, max_age) {
        Ok(checked) => checked,
        Err(_) => {
            crate::metrics::dpop_proof("invalid");
            return Err(Refused::Invalid);
        }
    };
    match spend(kv, &checked, now, max_age).await {
        Ok(()) => {
            crate::metrics::dpop_proof("ok");
            Ok(checked.jkt)
        }
        Err(Refused::Replayed) => {
            crate::metrics::dpop_proof("replayed");
            Err(Refused::Replayed)
        }
        Err(refused) => Err(refused),
    }
}

/// Whether `value` is a `dpop_jkt` (RFC 9449 §10): a base64url SHA-256 thumbprint, 43 characters.
pub fn is_jkt(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(any(test, feature = "testing"))]
pub mod testing {
    //! A test device key that signs proofs.

    use jiff::Timestamp;
    use kn_jose::jws::SigningKey;
    use serde_json::{Value, json};

    use crate::util::b64url;

    /// A P-256 key and the proofs it signs.
    pub struct DeviceKey {
        key: SigningKey,
    }

    impl Default for DeviceKey {
        fn default() -> Self {
            Self::new()
        }
    }

    impl DeviceKey {
        /// A new key.
        pub fn new() -> Self {
            #[allow(clippy::expect_used)]
            let (key, _) = SigningKey::generate().expect("a P-256 key");
            Self { key }
        }

        /// The key's thumbprint, the `dpop_jkt`.
        pub fn jkt(&self) -> String {
            self.key.public_key().thumbprint()
        }

        /// The public JWK as a proof header carries it.
        pub fn jwk(&self) -> Value {
            let public = self.key.public_key();
            json!({"kty": "EC", "crv": "P-256", "x": public.x(), "y": public.y()})
        }

        /// A proof with `header` and `claims` as given.
        pub fn sign_raw(&self, header: &Value, claims: &Value) -> String {
            let header = b64url(header.to_string().as_bytes());
            let claims = b64url(claims.to_string().as_bytes());
            let input = format!("{header}.{claims}");
            #[allow(clippy::expect_used)]
            let signature = self.key.sign_bytes(input.as_bytes()).expect("a signature");
            format!("{input}.{}", b64url(&signature))
        }

        /// A valid proof for `POST htu` at `now`.
        pub fn proof(&self, htu: &str, now: Timestamp) -> String {
            self.sign_raw(
                &json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": self.jwk()}),
                &json!({"htm": "POST", "htu": htu, "iat": now.as_second(), "jti": crate::util::random_token()}),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::testing::DeviceKey;
    use super::*;

    const HTU: &str = "https://auth.test/acme/oauth2/token";
    const AGE: Duration = Duration::from_secs(60);

    fn now() -> Timestamp {
        Timestamp::from_second(1_800_000_000).unwrap()
    }

    fn header(key: &DeviceKey) -> Value {
        json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": key.jwk()})
    }

    fn claims() -> Value {
        json!({"htm": "POST", "htu": HTU, "iat": now().as_second(), "jti": "0123456789abcdef0123"})
    }

    fn with(mut value: Value, member: &str, to: Value) -> Value {
        if to.is_null() {
            value.as_object_mut().unwrap().remove(member);
        } else {
            value[member] = to;
        }
        value
    }

    fn run(key: &DeviceKey, header: &Value, claims: &Value) -> Result<Checked, Invalid> {
        check_proof(&key.sign_raw(header, claims), HTU, now(), AGE)
    }

    #[test]
    fn a_valid_proof_names_its_key() {
        let key = DeviceKey::new();
        let checked = run(&key, &header(&key), &claims()).unwrap();
        assert_eq!(checked.jkt, key.jkt());
        assert!(is_jkt(&checked.jkt));
    }

    #[test]
    fn wrong_typ() {
        let key = DeviceKey::new();
        for typ in [json!("jwt"), json!("DPoP+JWT"), json!(null)] {
            let h = with(header(&key), "typ", typ.clone());
            assert_eq!(run(&key, &h, &claims()).unwrap_err(), Invalid::Typ, "{typ}");
        }
    }

    #[test]
    fn alg_none_and_hs256_refused() {
        let key = DeviceKey::new();
        for alg in ["none", "HS256", "RS256", "ES384"] {
            let h = with(header(&key), "alg", json!(alg));
            assert_eq!(run(&key, &h, &claims()).unwrap_err(), Invalid::Alg, "{alg}");
        }
        let unsigned = format!(
            "{}.{}.",
            crate::util::b64url(
                json!({"typ": "dpop+jwt", "alg": "none", "jwk": key.jwk()})
                    .to_string()
                    .as_bytes()
            ),
            crate::util::b64url(claims().to_string().as_bytes())
        );
        assert!(check_proof(&unsigned, HTU, now(), AGE).is_err());
    }

    #[test]
    fn private_jwk_refused() {
        let key = DeviceKey::new();
        let mut jwk = key.jwk();
        jwk["d"] = json!("AAAA");
        let h = with(header(&key), "jwk", jwk);
        assert_eq!(run(&key, &h, &claims()).unwrap_err(), Invalid::Jwk);
        let h = with(header(&key), "jwk", json!({"kty": "oct", "k": "AAAA"}));
        assert_eq!(run(&key, &h, &claims()).unwrap_err(), Invalid::Jwk);
        let h = with(header(&key), "jwk", json!(null));
        assert_eq!(run(&key, &h, &claims()).unwrap_err(), Invalid::Jwk);
        let other = DeviceKey::new();
        let h = with(header(&key), "jwk", other.jwk());
        assert_eq!(
            run(&key, &h, &claims()).unwrap_err(),
            Invalid::Signature,
            "another key's jwk"
        );
    }

    #[test]
    fn htu_with_query_refused() {
        let key = DeviceKey::new();
        for htu in [
            format!("{HTU}?x=1"),
            format!("{HTU}#f"),
            "https://auth.test/other/oauth2/token".to_owned(),
            "https://AUTH.test/acme/oauth2/token".to_owned(),
        ] {
            let c = with(claims(), "htu", json!(htu));
            assert_eq!(run(&key, &header(&key), &c).unwrap_err(), Invalid::Htu, "{htu}");
        }
    }

    #[test]
    fn htm_get_refused() {
        let key = DeviceKey::new();
        for htm in [json!("GET"), json!("post"), json!(null)] {
            let c = with(claims(), "htm", htm.clone());
            assert_eq!(run(&key, &header(&key), &c).unwrap_err(), Invalid::Htm, "{htm}");
        }
    }

    #[test]
    fn iat_too_old_and_too_new() {
        let key = DeviceKey::new();
        let at = now().as_second();
        for (iat, ok) in [(at - 60, true), (at - 61, false), (at + 5, true), (at + 6, false)] {
            let c = with(claims(), "iat", json!(iat));
            assert_eq!(run(&key, &header(&key), &c).is_ok(), ok, "{iat}");
        }
        let c = with(claims(), "iat", json!(null));
        assert_eq!(run(&key, &header(&key), &c).unwrap_err(), Invalid::Iat);
        let c = with(claims(), "iat", json!("now"));
        assert_eq!(run(&key, &header(&key), &c).unwrap_err(), Invalid::Iat);
    }

    #[test]
    fn jti_length() {
        let key = DeviceKey::new();
        for (jti, ok) in [
            ("a".repeat(15), false),
            ("a".repeat(16), true),
            ("a".repeat(64), true),
            ("a".repeat(65), false),
        ] {
            let c = with(claims(), "jti", json!(jti));
            assert_eq!(run(&key, &header(&key), &c).is_ok(), ok, "{}", jti.len());
        }
        let c = with(claims(), "jti", json!(null));
        assert_eq!(run(&key, &header(&key), &c).unwrap_err(), Invalid::Jti);
    }

    #[test]
    fn ath_and_header_count_refused() {
        let key = DeviceKey::new();
        let c = with(claims(), "ath", json!("x"));
        assert_eq!(run(&key, &header(&key), &c).unwrap_err(), Invalid::Ath);
        let mut headers = HeaderMap::new();
        assert_eq!(check(&headers, HTU, now(), AGE).unwrap_err(), Invalid::Count);
        let proof = key.proof(HTU, now());
        headers.append("dpop", proof.parse().unwrap());
        assert!(check(&headers, HTU, now(), AGE).is_ok());
        headers.append("dpop", proof.parse().unwrap());
        assert_eq!(check(&headers, HTU, now(), AGE).unwrap_err(), Invalid::Count);
    }

    /// kn-protocol's shared vectors (`dpop-proof-vectors.json`): each case passes or fails as the
    /// file says, at the file's clock.
    #[test]
    fn shared_vectors() {
        let file: Value = serde_json::from_str(include_str!("../../tests/fixtures/dpop-proof-vectors.json")).unwrap();
        let now = Timestamp::from_second(file["now"].as_i64().unwrap()).unwrap();
        let htu = file["htu"].as_str().unwrap();
        let age = Duration::from_secs(file["maxAgeSeconds"].as_u64().unwrap());
        for case in file["cases"].as_array().unwrap() {
            let result = check_proof(case["proof"].as_str().unwrap(), htu, now, age);
            let name = case["name"].as_str().unwrap();
            match case["jkt"].as_str() {
                Some(jkt) => assert_eq!(result.map(|c| c.jkt).ok().as_deref(), Some(jkt), "{name}"),
                None => assert!(result.is_err(), "{name}"),
            }
        }
    }
}
