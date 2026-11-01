//! Bearer verification of kn-identity's access tokens (spec p1/09a → Bearer verification and its
//! slice 10 handoff; spec p1/10 → Credentials → Access tokens). Every check must pass:
//!
//! 1. a compact JWS of three base64url parts, header and claims JSON objects;
//! 2. header `typ` `at+jwt` (or `application/at+jwt`), compared ignoring case, so an ID token
//!    (no `typ`) is refused;
//! 3. header `alg` `RS256`, so `none`, `HS*`, `ES*` and `PS*` are refused before any key lookup;
//!    no `crit`; `jku`, `jwk`, `x5u` and `x5c` are never read;
//! 4. a `kid` in kn-identity's key set ([`crate::jwks`]);
//! 5. a valid RS256 signature (`aws-lc-rs`);
//! 6. `iss` = `{issuer base}/{slug}` of the request's tenant;
//! 7. `aud` (a string or an array) contains `{issuer base}/{slug}/api`;
//! 8. `tenant_id` = the request's tenant;
//! 9. `exp` not passed, `nbf` (when present) and `iat` (required) not in the future, each with
//!    [`CLOCK_SKEW_SECS`]; `exp` − `iat` at most [`MAX_LIFETIME_SECS`];
//! 10. `sub` a UUID; `token_type` not `refresh`; `auth_method` `internal`, which becomes the
//!     assertion's `amr` `oidc`.
//!
//! Not checked: revocation (`jti`), PATs (slice 10's edge does both).

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::jwks::RsaKey;

/// The longest accepted `exp` − `iat`: spec p1/09a's access-token bound.
pub const MAX_LIFETIME_SECS: i64 = 86_400;

/// Clock skew allowed on `exp`, `nbf` and `iat` (slice 10's `edge.jwt.clock-skew-seconds`
/// default).
pub const CLOCK_SKEW_SECS: i64 = 30;

/// Why a token was refused: for logs only. Every refusal answers the same `401`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal(pub &'static str);

/// A token whose header passed checks 1–3; its claims are not trusted yet.
#[derive(Debug)]
pub struct Parsed<'a> {
    /// The header's `kid`.
    pub kid: String,
    signing_input: &'a str,
    signature: Vec<u8>,
    claims: Map<String, Value>,
}

/// What the request's URL says the token must be for.
#[derive(Clone, Copy, Debug)]
pub struct Expected<'a> {
    /// `{issuer base}/{slug}`.
    pub issuer: &'a str,
    /// `{issuer base}/{slug}/api`.
    pub audience: &'a str,
    /// The resolved tenant.
    pub tenant: Uuid,
    /// Now, in Unix seconds.
    pub now: i64,
}

fn decode_json(part: &str) -> Option<Map<String, Value>> {
    let bytes = URL_SAFE_NO_PAD.decode(part).ok()?;
    match serde_json::from_slice(&bytes).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Checks 1–3 and reads the `kid`.
pub fn parse(token: &str) -> Result<Parsed<'_>, Refusal> {
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refusal("not a compact JWS"));
    };
    let head = decode_json(header).ok_or(Refusal("header is not a JSON object"))?;
    let claims = decode_json(payload).ok_or(Refusal("claims are not a JSON object"))?;
    let typ_ok = head
        .get("typ")
        .and_then(Value::as_str)
        .is_some_and(|typ| typ.eq_ignore_ascii_case("at+jwt") || typ.eq_ignore_ascii_case("application/at+jwt"));
    if !typ_ok {
        return Err(Refusal("typ is not at+jwt"));
    }
    if head.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err(Refusal("alg is not RS256"));
    }
    if head.contains_key("crit") {
        return Err(Refusal("crit is not supported"));
    }
    let kid = head
        .get("kid")
        .and_then(Value::as_str)
        .filter(|kid| !kid.is_empty())
        .ok_or(Refusal("no kid"))?;
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| Refusal("signature is not base64url"))?;
    Ok(Parsed {
        kid: kid.to_owned(),
        signing_input: &token[..header.len() + 1 + payload.len()],
        signature,
        claims,
    })
}

/// Checks 5–10 with `key`; the user id.
pub fn check(parsed: &Parsed<'_>, key: &RsaKey, expected: &Expected<'_>) -> Result<Uuid, Refusal> {
    RsaPublicKeyComponents {
        n: key.n.as_slice(),
        e: key.e.as_slice(),
    }
    .verify(
        &RSA_PKCS1_2048_8192_SHA256,
        parsed.signing_input.as_bytes(),
        &parsed.signature,
    )
    .map_err(|_| Refusal("bad signature"))?;

    let claims = &parsed.claims;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    let number = |name: &str| claims.get(name).and_then(Value::as_i64);

    if text("iss") != Some(expected.issuer) {
        return Err(Refusal("iss is not the tenant issuer"));
    }
    let audience_ok = match claims.get("aud") {
        Some(Value::String(aud)) => aud == expected.audience,
        Some(Value::Array(auds)) => auds.iter().any(|aud| aud.as_str() == Some(expected.audience)),
        _ => false,
    };
    if !audience_ok {
        return Err(Refusal("aud does not contain the tenant API"));
    }
    if text("tenant_id").and_then(|t| Uuid::try_parse(t).ok()) != Some(expected.tenant) {
        return Err(Refusal("tenant_id is not the URL's tenant"));
    }
    let (Some(iat), Some(exp)) = (number("iat"), number("exp")) else {
        return Err(Refusal("iat and exp are required"));
    };
    let now = expected.now;
    if now > exp.saturating_add(CLOCK_SKEW_SECS) {
        return Err(Refusal("expired"));
    }
    if iat > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(Refusal("iat is in the future"));
    }
    match claims.get("nbf") {
        None => {}
        Some(nbf) => match nbf.as_i64() {
            Some(nbf) if nbf <= now.saturating_add(CLOCK_SKEW_SECS) => {}
            _ => return Err(Refusal("not yet valid")),
        },
    }
    if exp < iat || exp.saturating_sub(iat) > MAX_LIFETIME_SECS {
        return Err(Refusal("lifetime over 86400 s"));
    }
    let subject = text("sub")
        .and_then(|sub| Uuid::try_parse(sub).ok())
        .ok_or(Refusal("sub is not a UUID"))?;
    if text("token_type") == Some("refresh") {
        return Err(Refusal("a refresh token"));
    }
    if text("auth_method") != Some("internal") {
        return Err(Refusal("auth_method is not internal"));
    }
    Ok(subject)
}
