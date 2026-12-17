//! The ID token checks (kn-dev spec p5/06 C9), in the spec's order, on the compact JWS of the
//! token response (OIDC Core 3.1.3.7). The first failed check names the refusal (`check`). The
//! identity data comes from the verified token only: userinfo is never called.

use std::time::Duration;

use aws_lc_rs::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::Timestamp;
use kn_config::Secret;
use serde_json::{Map, Value};

use super::jwks::{Key, Kty, Material};

/// The checks, by name (`sign-in.failed` `check`).
pub const CHECKS: [&str; 10] = [
    "alg",
    "signature",
    "iss",
    "aud",
    "azp",
    "exp",
    "iat",
    "nonce",
    "auth_time",
    "sub",
];

/// The algorithms kn-identity verifies, and their key family.
pub fn kty_of(alg: &str) -> Option<Kty> {
    match alg {
        "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" => Some(Kty::Rsa),
        "ES256" => Some(Kty::Ec),
        _ => None,
    }
}

/// What the token must say.
#[derive(Debug)]
pub struct Expect<'a> {
    /// The state's `issuer`.
    pub issuer: &'a str,
    /// The provider's `clientId`.
    pub client_id: &'a str,
    /// The state's nonce.
    pub nonce: &'a Secret<String>,
    /// The provider's `idTokenSigningAlgs`.
    pub algs: &'a [String],
    /// The earliest acceptable `auth_time`, when the start sent `prompt=login` or `max_age`.
    pub fresh_auth_after: Option<Timestamp>,
    /// Now.
    pub now: Timestamp,
    /// `identity.federation.clock-skew-seconds`.
    pub skew: Duration,
    /// `identity.federation.max-id-token-age-seconds`.
    pub max_age: Duration,
}

/// A verified token's identity. `subject` is the IdP's identifier for the person: it is read to
/// find or write a link and never leaves kn-identity (no log, no audit entry, no answer).
pub struct Verified {
    /// `sub`.
    pub subject: Secret<String>,
    /// `email`, when present.
    pub email: Option<String>,
    /// `email_verified` is `true`.
    pub email_verified: bool,
    /// `auth_time`, when present.
    pub auth_time: Option<Timestamp>,
    /// The verified payload: read only for the claims a provider's provisioning names (kn-dev spec
    /// p5/07), never logged or stored.
    pub claims: Map<String, Value>,
}

impl std::fmt::Debug for Verified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verified").finish_non_exhaustive()
    }
}

/// The parts of a compact JWS before the key lookup.
pub struct Parsed {
    /// The protected header's `alg`, already checked.
    pub alg: String,
    /// `kid`.
    pub kid: Option<String>,
    signing_input: Vec<u8>,
    signature: Vec<u8>,
    claims: Map<String, Value>,
}

impl std::fmt::Debug for Parsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parsed").field("alg", &self.alg).finish_non_exhaustive()
    }
}

fn object(part: &str) -> Option<Map<String, Value>> {
    let bytes = URL_SAFE_NO_PAD.decode(part).ok()?;
    match serde_json::from_slice(&bytes).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// The `alg` check: three parts, a header object whose `alg` is one of `algs` and one kn-identity
/// verifies (never `none`, never an `HS*`: the client secret is never a key), no `crit`. A token
/// that does not parse fails here too.
///
/// # Errors
///
/// `"alg"`.
pub fn parse(token: &str, algs: &[String]) -> Result<Parsed, &'static str> {
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("alg");
    };
    let head = object(header).ok_or("alg")?;
    let alg = head.get("alg").and_then(Value::as_str).ok_or("alg")?;
    if head.contains_key("crit") || kty_of(alg).is_none() || !algs.iter().any(|a| a == alg) {
        return Err("alg");
    }
    let kid = match head.get("kid") {
        None => None,
        Some(Value::String(kid)) => Some(kid.clone()),
        Some(_) => return Err("alg"),
    };
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| "signature")?;
    let claims = object(payload).ok_or("signature")?;
    Ok(Parsed {
        alg: alg.to_owned(),
        kid,
        signing_input: format!("{header}.{payload}").into_bytes(),
        signature,
        claims,
    })
}

fn verify_signature(parsed: &Parsed, key: &Key) -> bool {
    let message = &parsed.signing_input;
    let signature = &parsed.signature;
    match (&key.material, parsed.alg.as_str()) {
        (Material::Rsa { n, e }, alg) => {
            let params: &signature::RsaParameters = match alg {
                "RS256" => &signature::RSA_PKCS1_2048_8192_SHA256,
                "RS384" => &signature::RSA_PKCS1_2048_8192_SHA384,
                "RS512" => &signature::RSA_PKCS1_2048_8192_SHA512,
                "PS256" => &signature::RSA_PSS_2048_8192_SHA256,
                "PS384" => &signature::RSA_PSS_2048_8192_SHA384,
                "PS512" => &signature::RSA_PSS_2048_8192_SHA512,
                _ => return false,
            };
            RsaPublicKeyComponents { n, e }
                .verify(params, message, signature)
                .is_ok()
        }
        (Material::Ec(point), "ES256") => UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point)
            .verify(message, signature)
            .is_ok(),
        _ => false,
    }
}

fn seconds(value: Option<&Value>) -> Option<Timestamp> {
    let value = value?;
    // An integer NumericDate; a fraction is not one kn-identity reads.
    let secs = value.as_i64()?;
    Timestamp::from_second(secs).ok()
}

fn signed(duration: Duration) -> jiff::SignedDuration {
    jiff::SignedDuration::try_from(duration).unwrap_or(jiff::SignedDuration::MAX)
}

/// The checks after `alg`, with the key the header named (`None`: no key fits, `signature`).
///
/// # Errors
///
/// The first failed check's name.
pub fn check(parsed: Parsed, key: Option<&Key>, expect: &Expect<'_>) -> Result<Verified, &'static str> {
    if !key.is_some_and(|key| verify_signature(&parsed, key)) {
        return Err("signature");
    }
    let claims = parsed.claims;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    if text("iss") != Some(expect.issuer) {
        return Err("iss");
    }
    let aud_ok = match claims.get("aud") {
        Some(Value::String(aud)) => aud == expect.client_id,
        Some(Value::Array(list)) => list.len() == 1 && list[0].as_str() == Some(expect.client_id),
        _ => false,
    };
    if !aud_ok {
        return Err("aud");
    }
    if claims
        .get("azp")
        .is_some_and(|azp| azp.as_str() != Some(expect.client_id))
    {
        return Err("azp");
    }
    let skew = signed(expect.skew);
    match seconds(claims.get("exp")) {
        Some(exp) if exp > expect.now - skew => {}
        _ => return Err("exp"),
    }
    match seconds(claims.get("iat")) {
        Some(iat) if iat <= expect.now + skew && iat >= expect.now - signed(expect.max_age) => {}
        _ => return Err("iat"),
    }
    let nonce_ok = text("nonce").is_some_and(|n| crate::util::ct_eq(n.as_bytes(), expect.nonce.expose().as_bytes()));
    if !nonce_ok {
        return Err("nonce");
    }
    let auth_time = seconds(claims.get("auth_time"));
    if claims.get("auth_time").is_some() && auth_time.is_none() {
        return Err("auth_time");
    }
    if let Some(after) = expect.fresh_auth_after {
        match auth_time {
            Some(at) if at >= after - skew => {}
            _ => return Err("auth_time"),
        }
    }
    let subject = match text("sub") {
        Some(sub) if !sub.is_empty() && sub.len() <= 255 && sub.is_ascii() => sub.to_owned(),
        _ => return Err("sub"),
    };
    Ok(Verified {
        subject: Secret::new(subject),
        email: text("email").map(str::to_owned),
        email_verified: claims.get("email_verified") == Some(&Value::Bool(true)),
        auth_time,
        claims,
    })
}

/// The checks a back-channel logout token passes after its signature (OpenID Connect Back-Channel
/// Logout 1.0 §2.4, §2.6; kn-dev spec p10/14 R20), by name.
pub const LOGOUT_CHECKS: [&str; 7] = ["iss", "aud", "iat", "exp", "events", "nonce", "jti_or_subject"];

/// What a verified logout token names. `jti` is the replay key; `sub` and `sid` pick the sessions.
/// Nothing here is logged or audited.
pub struct Logout {
    /// `jti`, 1 to 255 characters.
    pub jti: Secret<String>,
    /// `sub`, ≤ 255 characters.
    pub subject: Option<Secret<String>>,
    /// `sid`, ≤ 255 characters.
    pub sid: Option<Secret<String>>,
}

impl std::fmt::Debug for Logout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Logout").finish_non_exhaustive()
    }
}

/// The back-channel logout event member (OpenID Connect Back-Channel Logout 1.0 §2.4).
pub const LOGOUT_EVENT: &str = "http://schemas.openid.net/event/backchannel-logout";

/// The checks of a logout token after `alg`: the signature, then `iss`, `aud`, `iat` (within
/// `skew` of now, and not older than `max_age`), `exp` when present, `events`, no `nonce`, `jti`,
/// and `sub` or `sid`. The first failure is returned; the caller answers one `400` whatever it was.
///
/// # Errors
///
/// The first failed check's name.
pub fn check_logout(
    parsed: Parsed,
    key: Option<&Key>,
    issuer: &str,
    client_id: &str,
    now: Timestamp,
    skew: Duration,
    max_age: Duration,
) -> Result<Logout, &'static str> {
    if !key.is_some_and(|key| verify_signature(&parsed, key)) {
        return Err("signature");
    }
    let claims = parsed.claims;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    if text("iss") != Some(issuer) {
        return Err("iss");
    }
    let aud_ok = match claims.get("aud") {
        Some(Value::String(aud)) => aud == client_id,
        Some(Value::Array(list)) => list.iter().any(|a| a.as_str() == Some(client_id)),
        _ => false,
    };
    if !aud_ok {
        return Err("aud");
    }
    let skew = signed(skew);
    match seconds(claims.get("iat")) {
        Some(iat) if iat <= now + skew && iat >= now - signed(max_age) => {}
        _ => return Err("iat"),
    }
    if let Some(exp) = claims.get("exp") {
        match seconds(Some(exp)) {
            Some(exp) if exp > now - skew => {}
            _ => return Err("exp"),
        }
    }
    let event = claims
        .get("events")
        .and_then(Value::as_object)
        .and_then(|events| events.get(LOGOUT_EVENT));
    if !event.is_some_and(Value::is_object) {
        return Err("events");
    }
    if claims.contains_key("nonce") {
        return Err("nonce");
    }
    let bounded = |value: Option<&Value>, min: usize| -> Result<Option<String>, &'static str> {
        match value {
            None => Ok(None),
            Some(Value::String(v)) if (min..=255).contains(&v.chars().count()) => Ok(Some(v.clone())),
            Some(_) => Err("jti_or_subject"),
        }
    };
    let jti = bounded(claims.get("jti"), 1)?.ok_or("jti_or_subject")?;
    let subject = bounded(claims.get("sub"), 0)?.filter(|v| !v.is_empty());
    let sid = bounded(claims.get("sid"), 0)?.filter(|v| !v.is_empty());
    if subject.is_none() && sid.is_none() {
        return Err("jti_or_subject");
    }
    Ok(Logout {
        jti: Secret::new(jti),
        subject: subject.map(Secret::new),
        sid: sid.map(Secret::new),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn b64(value: &Value) -> String {
        URL_SAFE_NO_PAD.encode(value.to_string())
    }

    /// `none`, `HS256`, an unlisted alg and `crit` fail `alg` before any key is looked up.
    #[test]
    fn alg_refuses_none_hmac_and_crit() {
        let algs = vec!["RS256".to_owned(), "HS256".to_owned()];
        let claims = b64(&serde_json::json!({"sub": "x"}));
        for header in [
            serde_json::json!({"alg": "none"}),
            serde_json::json!({"alg": "HS256"}),
            serde_json::json!({"alg": "ES256"}),
            serde_json::json!({"alg": "RS256", "crit": ["exp"]}),
        ] {
            let token = format!("{}.{claims}.c2ln", b64(&header));
            assert_eq!(parse(&token, &algs).err(), Some("alg"), "{header}");
        }
        assert_eq!(parse("a.b", &algs).err(), Some("alg"));
        let ok = format!(
            "{}.{claims}.c2ln",
            b64(&serde_json::json!({"alg": "RS256", "kid": "k"}))
        );
        assert_eq!(parse(&ok, &algs).unwrap().kid.as_deref(), Some("k"));
    }
}
