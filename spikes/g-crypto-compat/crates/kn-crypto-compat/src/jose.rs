//! Every JWT today's Kelta signs or verifies, and the key encodings behind them.
//!
//! | Token | Alg | Key source |
//! |---|---|---|
//! | OIDC access / ID tokens (kelta-auth) | RS256 | `JWK_SET` env: a Nimbus JWK set JSON with private RSA members |
//! | External-module request assertion | ES256 | `KELTA_MODULE_SIGNING_KEY`: PKCS#8 PEM block(s), kid = RFC 7638 thumbprint |
//! | APNs provider token | ES256 | `.p8` PKCS#8 PEM (file, or plaintext `tenant.settings.push.apns.authKey`) |
//! | FCM OAuth assertion | RS256 | service-account `private_key` PKCS#8 PEM (or plaintext `tenant.settings.push.fcm.privateKey`) |
//! | Web Push VAPID | ES256 | `KELTA_PUSH_VAPID_PRIVATE_KEY`: base64url raw scalar `d` |
//! | LiveKit access token + webhook | HS256 | `KELTA_LIVEKIT_API_SECRET` UTF-8 bytes |

use hmac::{Hmac, Mac};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use p256::ecdsa::signature::{Signer as _, Verifier as _};
use p256::ecdsa::{
    Signature as EcSignature, SigningKey as EcSigningKey, VerifyingKey as EcVerifyingKey,
};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use rsa::pkcs1v15::{
    Signature as RsaSignature, SigningKey as RsaSigningKey, VerifyingKey as RsaVerifyingKey,
};
use rsa::signature::SignatureEncoding;
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::{CryptoError, Result};
use crate::{digest, java};

// ── compact JWS plumbing ────────────────────────────────────────────────────────────────────

pub struct Jws<'a> {
    pub header_b64: &'a str,
    pub payload_b64: &'a str,
    pub signing_input: &'a str,
    pub signature: Vec<u8>,
}

impl<'a> Jws<'a> {
    pub fn parse(token: &'a str) -> Result<Self> {
        let mut it = token.splitn(3, '.');
        let (Some(h), Some(p), Some(s)) = (it.next(), it.next(), it.next()) else {
            return Err(CryptoError::Format("compact JWS needs three segments"));
        };
        if s.contains('.') {
            return Err(CryptoError::Format(
                "compact JWS has more than three segments",
            ));
        }
        Ok(Self {
            header_b64: h,
            payload_b64: p,
            signing_input: &token[..h.len() + 1 + p.len()],
            signature: java::b64url_decode(s)?,
        })
    }

    pub fn header(&self) -> Result<Value> {
        json_segment(self.header_b64)
    }

    pub fn claims(&self) -> Result<Value> {
        json_segment(self.payload_b64)
    }
}

fn json_segment(b64: &str) -> Result<Value> {
    serde_json::from_slice(&java::b64url_decode(b64)?)
        .map_err(|_| CryptoError::Format("segment is not JSON"))
}

fn b64url_text(s: &str) -> String {
    java::b64url_encode(s.as_bytes())
}

fn claim_i64(claims: &Value, name: &str) -> Result<i64> {
    claims
        .get(name)
        .and_then(Value::as_i64)
        .ok_or(CryptoError::Format("missing numeric claim"))
}

/// `exp`/`nbf` checks done by hand so tests can pin the clock (jsonwebtoken reads the system
/// clock). `iat`/`nbf` get the same 60 s leeway Spring's `JwtTimestampValidator` uses.
fn check_times(claims: &Value, now: i64, leeway: i64) -> Result<()> {
    if let Some(exp) = claims.get("exp").and_then(Value::as_i64)
        && now > exp + leeway
    {
        return Err(CryptoError::Auth);
    }
    if let Some(nbf) = claims.get("nbf").and_then(Value::as_i64)
        && now + leeway < nbf
    {
        return Err(CryptoError::Auth);
    }
    Ok(())
}

fn no_clock_validation(alg: Algorithm) -> Validation {
    let mut v = Validation::new(alg);
    v.validate_exp = false;
    v.validate_nbf = false;
    v.required_spec_claims.clear();
    v.validate_aud = false;
    v
}

// ── RSA / EC primitives (byte-exact with JCA) ───────────────────────────────────────────────

/// `SHA256withRSA` (PKCS#1 v1.5): deterministic, so Rust reproduces Java's bytes.
pub fn rs256_sign(key: &RsaPrivateKey, msg: &[u8]) -> Vec<u8> {
    use rsa::signature::Signer;
    RsaSigningKey::<Sha256>::new(key.clone()).sign(msg).to_vec()
}

pub fn rs256_verify(key: &RsaPublicKey, msg: &[u8], sig: &[u8]) -> bool {
    use rsa::signature::Verifier;
    RsaSignature::try_from(sig).is_ok_and(|s| {
        RsaVerifyingKey::<Sha256>::new(key.clone())
            .verify(msg, &s)
            .is_ok()
    })
}

/// JOSE ES256: raw `R || S` (64 bytes), not the DER JCA emits.
pub fn es256_sign(key: &p256::SecretKey, msg: &[u8]) -> Vec<u8> {
    let sig: EcSignature = EcSigningKey::from(key).sign(msg);
    sig.to_bytes().to_vec()
}

pub fn es256_verify(key: &p256::PublicKey, msg: &[u8], raw_sig: &[u8]) -> bool {
    EcSignature::from_slice(raw_sig)
        .is_ok_and(|s| EcVerifyingKey::from(key).verify(msg, &s).is_ok())
}

fn ec_xy_b64url(key: &p256::PublicKey) -> (String, String) {
    let point = key.to_encoded_point(false);
    (
        java::b64url_encode(point.x().expect("uncompressed point has x")),
        java::b64url_encode(point.y().expect("uncompressed point has y")),
    )
}

/// PKCS#8 `PRIVATE KEY` PEM the way `ApnsPushProvider.parseEcPrivateKey` /
/// `FcmPushProvider.parsePrivateKey` / `SamlCertificates.parsePrivateKey` read it: strip the
/// marker lines and whitespace, basic-base64 decode. Only PKCS#8 parses; the FCM parser also
/// strips `RSA PRIVATE KEY` markers but then fails on the PKCS#1 body, and so does this.
pub fn pkcs8_pem_der(pem: &str) -> Result<Vec<u8>> {
    java::pem_body(pem, &["PRIVATE KEY", "RSA PRIVATE KEY"])
}

pub fn ec_key_from_pkcs8_pem(pem: &str) -> Result<p256::SecretKey> {
    p256::SecretKey::from_pkcs8_der(&pkcs8_pem_der(pem)?)
        .map_err(|_| CryptoError::Key("not a PKCS#8 P-256 key"))
}

pub fn rsa_key_from_pkcs8_pem(pem: &str) -> Result<RsaPrivateKey> {
    RsaPrivateKey::from_pkcs8_der(&pkcs8_pem_der(pem)?)
        .map_err(|_| CryptoError::Key("not a PKCS#8 RSA key"))
}

// ── OIDC (kelta-auth AuthorizationServerConfig.jwkSource) ───────────────────────────────────

/// One RSA signing key from the `JWK_SET` env JSON.
pub struct OidcSigningKey {
    pub kid: String,
    pub private: RsaPrivateKey,
}

impl OidcSigningKey {
    pub fn public(&self) -> RsaPublicKey {
        self.private.to_public_key()
    }

    /// The public JWK `/oauth2/jwks` serves (`n`/`e` unpadded base64url, big-endian).
    pub fn public_jwk(&self) -> Value {
        let public = self.public();
        json!({
            "kty": "RSA",
            "kid": self.kid,
            "e": java::b64url_encode(&public.e().to_bytes_be()),
            "n": java::b64url_encode(&public.n().to_bytes_be()),
        })
    }
}

/// `JWKSet.parse(JWK_SET)`: every RSA key with private members (`d`, `p`, `q`). CRT members
/// (`dp`, `dq`, `qi`) are recomputed by `rsa`, so they need not be read.
pub fn parse_oidc_jwk_set(json_text: &str) -> Result<Vec<OidcSigningKey>> {
    let set: Value =
        serde_json::from_str(json_text).map_err(|_| CryptoError::Format("JWK set is not JSON"))?;
    let keys = set
        .get("keys")
        .and_then(Value::as_array)
        .ok_or(CryptoError::Format("JWK set has no keys"))?;
    let mut out = Vec::new();
    for jwk in keys {
        if jwk.get("kty").and_then(Value::as_str) != Some("RSA") {
            continue;
        }
        let member = |name: &str| -> Result<BigUint> {
            let b64 = jwk
                .get(name)
                .and_then(Value::as_str)
                .ok_or(CryptoError::Format("JWK member missing"))?;
            Ok(BigUint::from_bytes_be(&java::b64url_decode(b64)?))
        };
        let Ok(d) = member("d") else { continue };
        let primes = vec![member("p")?, member("q")?];
        let private = RsaPrivateKey::from_components(member("n")?, member("e")?, d, primes)
            .map_err(|_| CryptoError::Key("inconsistent RSA JWK"))?;
        let kid = jwk
            .get("kid")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        out.push(OidcSigningKey { kid, private });
    }
    Ok(out)
}

/// Verifies a kelta-auth access token as the gateway does: kid lookup, RS256, issuer, audience,
/// expiry (60 s leeway). Returns the claims.
pub fn verify_oidc_token(
    token: &str,
    keys: &[OidcSigningKey],
    issuer: &str,
    audience: &str,
    now: i64,
) -> Result<Value> {
    let header =
        jsonwebtoken::decode_header(token).map_err(|_| CryptoError::Format("bad JWT header"))?;
    let key = keys
        .iter()
        .find(|k| header.kid.as_deref() == Some(k.kid.as_str()))
        .ok_or(CryptoError::Key("unknown kid"))?;
    let public = key.public();
    let decoding =
        DecodingKey::from_rsa_raw_components(&public.n().to_bytes_be(), &public.e().to_bytes_be());
    let mut validation = no_clock_validation(Algorithm::RS256);
    validation.set_issuer(&[issuer]);
    validation.set_audience(&[audience]);
    validation.validate_aud = true;
    let data = jsonwebtoken::decode::<Value>(token, &decoding, &validation)
        .map_err(|_| CryptoError::Auth)?;
    check_times(&data.claims, now, 60)?;
    Ok(data.claims)
}

// ── External-module request assertions (ModuleAssertionSigner) ──────────────────────────────

pub struct ModuleSigningKey {
    pub kid: String,
    pub secret: p256::SecretKey,
}

impl ModuleSigningKey {
    pub fn public_jwk(&self) -> Value {
        let (x, y) = ec_xy_b64url(&self.secret.public_key());
        json!({"kty": "EC", "use": "sig", "crv": "P-256", "kid": self.kid, "x": x, "y": y, "alg": "ES256"})
    }
}

/// RFC 7638 thumbprint of a P-256 public key: SHA-256 over `{"crv","kty","x","y"}` in that
/// (lexicographic) order, no whitespace, base64url. This is the module-signing `kid`.
pub fn ec_thumbprint(x_b64url: &str, y_b64url: &str) -> String {
    let canonical = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x_b64url}","y":"{y_b64url}"}}"#);
    java::b64url_encode(&Sha256::digest(canonical.as_bytes()))
}

/// `parseKeys(KELTA_MODULE_SIGNING_KEY)`: literal `\n` becomes a newline; every
/// `-----BEGIN X-----body-----END X-----` block is scanned; a SEC1 `EC PRIVATE KEY` block is an
/// error, other labels are skipped, `PRIVATE KEY` bodies are MIME-base64 PKCS#8. The first key
/// signs; all of them are published in the JWKS.
pub fn parse_module_signing_keys(env_value: &str) -> Result<Vec<ModuleSigningKey>> {
    if env_value.trim().is_empty() {
        return Ok(Vec::new());
    }
    let text = env_value.replace("\\n", "\n");
    let mut keys = Vec::new();
    for (label, body) in pem_blocks(&text) {
        if label == "EC PRIVATE KEY" {
            return Err(CryptoError::Unsupported(
                "SEC1 EC PRIVATE KEY; convert with openssl pkcs8 -topk8 -nocrypt",
            ));
        }
        if label != "PRIVATE KEY" {
            continue;
        }
        let der = java::b64_mime_decode(body.trim())?;
        let secret = p256::SecretKey::from_pkcs8_der(&der)
            .map_err(|_| CryptoError::Key("not a P-256 PKCS#8 key"))?;
        let (x, y) = ec_xy_b64url(&secret.public_key());
        keys.push(ModuleSigningKey {
            kid: ec_thumbprint(&x, &y),
            secret,
        });
    }
    if keys.is_empty() {
        return Err(CryptoError::Format(
            "signing key env holds no PKCS#8 PRIVATE KEY block",
        ));
    }
    Ok(keys)
}

/// `-----BEGIN ([A-Z ]+)-----([^-]+)-----END \1-----`, scanned like `Matcher.find` (the regex
/// crate has no back-references, and the pattern is deterministic, so a scan is exact).
fn pem_blocks(text: &str) -> Vec<(&str, &str)> {
    const BEGIN: &str = "-----BEGIN ";
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(off) = text[pos..].find(BEGIN) {
        let start = pos + off;
        let after = start + BEGIN.len();
        let label_len = text[after..]
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || *b == b' ')
            .count();
        let label = &text[after..after + label_len];
        let body_start = after + label_len + 5;
        let matched = (label_len > 0 && text[after + label_len..].starts_with("-----"))
            .then(|| {
                let body_len = text[body_start..]
                    .bytes()
                    .take_while(|b| *b != b'-')
                    .count();
                let end_marker = format!("-----END {label}-----");
                (body_len > 0 && text[body_start + body_len..].starts_with(&end_marker))
                    .then_some((body_len, end_marker.len()))
            })
            .flatten();
        match matched {
            Some((body_len, end_len)) => {
                out.push((label, &text[body_start..body_start + body_len]));
                pos = body_start + body_len + end_len;
            }
            None => pos = start + 1,
        }
    }
    out
}

pub fn module_jwks(keys: &[ModuleSigningKey]) -> Value {
    json!({"keys": keys.iter().map(ModuleSigningKey::public_jwk).collect::<Vec<_>>()})
}

pub fn without_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(u, _)| u)
}

/// Signs a module request the way `ModuleAssertionSigner.sign` does (header `kid` + `typ: JWT`,
/// 60 s lifetime). `claims` must already hold the request-specific members.
pub fn sign_module_assertion(key: &ModuleSigningKey, claims: &Value) -> Result<String> {
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some(key.kid.clone());
    header.typ = Some("JWT".into());
    let der = key
        .secret
        .to_pkcs8_der()
        .map_err(|_| CryptoError::Key("pkcs8 encode"))?;
    jsonwebtoken::encode(&header, claims, &EncodingKey::from_ec_der(der.as_bytes()))
        .map_err(|_| CryptoError::Key("ES256 sign"))
}

/// What a module does with an assertion: resolve `kid` in the platform JWKS, verify ES256, and
/// bind it to this request (`aud`, `htm`, `htu`, `body_sha256`, 60 s window).
pub fn verify_module_assertion(
    token: &str,
    jwks_json: &str,
    module_id: &str,
    method: &str,
    url: &str,
    body: &[u8],
    now: i64,
) -> Result<Value> {
    let header =
        jsonwebtoken::decode_header(token).map_err(|_| CryptoError::Format("bad JWT header"))?;
    let set: jsonwebtoken::jwk::JwkSet =
        serde_json::from_str(jwks_json).map_err(|_| CryptoError::Format("JWKS is not JSON"))?;
    let jwk = set
        .find(header.kid.as_deref().unwrap_or_default())
        .ok_or(CryptoError::Key("unknown kid"))?;
    let decoding = DecodingKey::from_jwk(jwk).map_err(|_| CryptoError::Key("JWK"))?;
    let mut validation = no_clock_validation(Algorithm::ES256);
    validation.set_audience(&[module_id]);
    validation.validate_aud = true;
    let claims = jsonwebtoken::decode::<Value>(token, &decoding, &validation)
        .map_err(|_| CryptoError::Auth)?
        .claims;
    check_times(&claims, now, 0)?;
    let iat = claim_i64(&claims, "iat")?;
    let exp = claim_i64(&claims, "exp")?;
    let bound = exp - iat == 60
        && iat <= now
        && claims.get("htm").and_then(Value::as_str) == Some(method.to_uppercase().as_str())
        && claims.get("htu").and_then(Value::as_str) == Some(without_fragment(url))
        && claims.get("body_sha256").and_then(Value::as_str)
            == Some(digest::body_sha256_b64url(body).as_str());
    if bound {
        Ok(claims)
    } else {
        Err(CryptoError::Auth)
    }
}

// ── APNs provider token (ApnsPushProvider.createSignedJwt) ──────────────────────────────────

/// Hand-built JSON exactly as the reference concatenates it (no escaping of `team`/`kid`).
pub fn apns_signing_input(team_id: &str, key_id: &str, iat: i64) -> String {
    format!(
        "{}.{}",
        b64url_text(&format!(r#"{{"alg":"ES256","kid":"{key_id}"}}"#)),
        b64url_text(&format!(r#"{{"iss":"{team_id}","iat":{iat}}}"#))
    )
}

pub fn apns_token(team_id: &str, key_id: &str, iat: i64, key: &p256::SecretKey) -> String {
    let input = apns_signing_input(team_id, key_id, iat);
    let sig = java::b64url_encode(&es256_sign(key, input.as_bytes()));
    format!("{input}.{sig}")
}

// ── FCM OAuth assertion (FcmPushProvider.createSignedJwt) ───────────────────────────────────

pub const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

pub fn fcm_signing_input(client_email: &str, iat: i64) -> String {
    format!(
        "{}.{}",
        b64url_text(r#"{"alg":"RS256","typ":"JWT"}"#),
        b64url_text(&format!(
            r#"{{"iss":"{client_email}","scope":"{FCM_SCOPE}","aud":"{GOOGLE_TOKEN_URL}","iat":{iat},"exp":{}}}"#,
            iat + 3600
        ))
    )
}

/// Byte-identical to the Java token for the same key and `iat` (PKCS#1 v1.5 is deterministic).
pub fn fcm_token(client_email: &str, iat: i64, key: &RsaPrivateKey) -> String {
    let input = fcm_signing_input(client_email, iat);
    let sig = java::b64url_encode(&rs256_sign(key, input.as_bytes()));
    format!("{input}.{sig}")
}

// ── Web Push VAPID (WebPushProvider) ────────────────────────────────────────────────────────

/// `new BigInteger(1, urlDecode(d.replace("=", "")))`: a scalar with its leading zero bytes
/// dropped (some generators emit 31 bytes) is still valid; `SecretKey::from_slice` needs 32.
pub fn vapid_key_from_d(d_b64url: &str) -> Result<p256::SecretKey> {
    let raw = java::b64url_decode(&d_b64url.replace('=', ""))?;
    let trimmed: &[u8] = &raw[raw.iter().take_while(|b| **b == 0).count()..];
    if trimmed.len() > 32 {
        return Err(CryptoError::Key("VAPID scalar longer than 32 bytes"));
    }
    let mut d = [0u8; 32];
    d[32 - trimmed.len()..].copy_from_slice(trimmed);
    p256::SecretKey::from_slice(&d).map_err(|_| CryptoError::Key("VAPID scalar out of range"))
}

/// `KELTA_PUSH_VAPID_PUBLIC_KEY` form: base64url of the uncompressed point `0x04 || X || Y`.
pub fn vapid_public_point_b64url(key: &p256::SecretKey) -> String {
    java::b64url_encode(key.public_key().to_encoded_point(false).as_bytes())
}

pub fn public_key_from_point(point: &[u8]) -> Result<p256::PublicKey> {
    p256::PublicKey::from_sec1_bytes(point).map_err(|_| CryptoError::Key("not a P-256 point"))
}

/// RFC 8292 audience: the push service origin (`scheme://host[:port]`), never the endpoint.
pub fn vapid_audience(endpoint: &str) -> Result<String> {
    let (scheme, rest) = endpoint
        .split_once("://")
        .ok_or(CryptoError::Format("endpoint is not absolute"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    Ok(format!("{scheme}://{host_port}"))
}

pub fn vapid_token(
    key: &p256::SecretKey,
    audience: &str,
    subject: &str,
    exp: i64,
) -> Result<String> {
    let der = key
        .to_pkcs8_der()
        .map_err(|_| CryptoError::Key("pkcs8 encode"))?;
    jsonwebtoken::encode(
        &Header {
            typ: None,
            ..Header::new(Algorithm::ES256)
        },
        &json!({"exp": exp, "aud": audience, "sub": subject}),
        &EncodingKey::from_ec_der(der.as_bytes()),
    )
    .map_err(|_| CryptoError::Key("ES256 sign"))
}

// ── LiveKit (LiveKitTokenService) ───────────────────────────────────────────────────────────

fn hs256(secret: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts any key length");
    m.update(msg);
    m.finalize().into_bytes().to_vec()
}

/// Verifies a LiveKit-style HS256 JWS against the API secret's UTF-8 bytes. Nimbus'
/// `MACVerifier` also accepts HS384/HS512 headers; LiveKit only sends HS256.
pub fn livekit_verify(token: &str, api_secret: &str) -> Result<Value> {
    let jws = Jws::parse(java::trim(token))?;
    if jws.header()?.get("alg").and_then(Value::as_str) != Some("HS256") {
        return Err(CryptoError::Unsupported("LiveKit JWT alg other than HS256"));
    }
    let expected = hs256(api_secret.as_bytes(), jws.signing_input.as_bytes());
    if !java::ct_eq(&expected, &jws.signature) {
        return Err(CryptoError::Auth);
    }
    jws.claims()
}

/// `verifyWebhook`: optional `Bearer `, HS256, `sha256` claim = base64(SHA-256(body)), not
/// expired (`exp < now` rejects). Returns the issuer (the API key).
pub fn livekit_verify_webhook(
    authorization: &str,
    raw_body: &str,
    api_secret: &str,
    now: i64,
) -> Option<String> {
    if authorization.trim().is_empty() {
        return None;
    }
    let token = authorization
        .strip_prefix("Bearer ")
        .unwrap_or(authorization);
    let claims = livekit_verify(token, api_secret).ok()?;
    let expected = claims.get("sha256").and_then(Value::as_str)?;
    if !java::ct_eq(
        expected.as_bytes(),
        digest::body_sha256_b64(raw_body.as_bytes()).as_bytes(),
    ) {
        return None;
    }
    if claims
        .get("exp")
        .and_then(Value::as_i64)
        .is_some_and(|exp| exp < now)
    {
        return None;
    }
    claims.get("iss").and_then(Value::as_str).map(str::to_owned)
}

/// `mint`: a room-join grant, `nbf = now - 10`.
#[allow(clippy::too_many_arguments)]
pub fn livekit_mint(
    api_key: &str,
    api_secret: &str,
    identity: &str,
    display_name: Option<&str>,
    room: &str,
    jti: &str,
    now: i64,
    exp: i64,
) -> Result<String> {
    jsonwebtoken::encode(
        &Header {
            typ: None,
            ..Header::new(Algorithm::HS256)
        },
        &json!({
            "iss": api_key,
            "sub": identity,
            "jti": jti,
            "nbf": now - 10,
            "exp": exp,
            "name": display_name.unwrap_or(identity),
            "video": {"roomJoin": true, "room": room, "canPublish": true, "canSubscribe": true},
        }),
        &EncodingKey::from_secret(api_secret.as_bytes()),
    )
    .map_err(|_| CryptoError::Key("HS256 sign"))
}

// ── PKCE (kelta-auth / CLI) ─────────────────────────────────────────────────────────────────

pub fn pkce_s256(code_verifier: &str) -> String {
    java::b64url_encode(&Sha256::digest(code_verifier.as_bytes()))
}

/// Verifies an ES256 compact JWS against a public key (for VAPID / APNs tokens).
pub fn verify_es256_jws(token: &str, key: &p256::PublicKey) -> Result<Value> {
    let jws = Jws::parse(token)?;
    if !es256_verify(key, jws.signing_input.as_bytes(), &jws.signature) {
        return Err(CryptoError::Auth);
    }
    jws.claims()
}
