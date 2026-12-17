//! Access tokens (spec p1/10 → Access tokens; pipeline step 10).
//!
//! Every check must pass; every failure answers `401 Invalid or expired JWT token`, so a caller
//! cannot probe which check failed. The reason is logged (`auth.refused`) and counted. The one
//! exception is an unknown `kid` while the last key refresh failed: `503`, so a client retries
//! instead of signing in again. RS256 verifies with `aws-lc-rs` only.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kn_service::assertion::Binding;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::jwks::{Jwks, KeyLookup};

/// The longest access-token lifetime spec 09a allows (check 8a).
pub const MAX_LIFETIME_SECS: i64 = 86_400;
/// Longer tokens are refused before any decoding.
pub const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// The `auth_method` of a kn-identity sign-in, which the assertion carries as `amr` `oidc`.
pub const AUTH_METHOD_INTERNAL: &str = "internal";
/// The `auth_method` of a module's service principal token (kn-dev spec p4/02 C21), which the
/// assertion carries as `amr` `service`.
pub const AUTH_METHOD_SERVICE: &str = "service";
/// The `auth_method` of a delegated token (kn-dev spec p5/01 C9): a module's install acting for
/// the signed-in caller, which the assertion carries as `amr` `delegated`.
pub const AUTH_METHOD_DELEGATED: &str = "delegated";
/// The `auth_method` of a user token issued to a connected app by the code flow (kn-dev spec
/// p5/08 C17), which the assertion carries as `amr` `app`.
pub const AUTH_METHOD_APP: &str = "app";

/// The `auth_method` of a staff impersonation token (kn-dev spec p10/14 R41, R45), which the
/// assertion carries as `amr` `impersonation`.
pub const AUTH_METHOD_IMPERSONATION: &str = "impersonation";

/// How kn-identity issued an access token: its `auth_method` (kn-dev spec p4/02 C23). Any other
/// value is refused (check 10), so an unknown method fails closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthMethod {
    /// A sign-in: `amr` `oidc`.
    Internal,
    /// A module's service principal: `amr` `service`.
    Service,
    /// A delegated token (kn-dev spec p5/01 C14): `sub` the caller, `act.sub` the install's
    /// service principal; `amr` `delegated`.
    Delegated,
    /// A user token a connected app holds (kn-dev spec p5/08 C17): `sub` the user; `amr` `app`.
    App,
    /// A staff impersonation token (kn-dev spec p10/14 R41): `sub` the target user, `act.sub`
    /// the staff user, a `mode`; `amr` `impersonation`.
    Impersonation,
}

impl AuthMethod {
    fn parse(value: &str) -> Option<Self> {
        match value {
            AUTH_METHOD_INTERNAL => Some(Self::Internal),
            AUTH_METHOD_SERVICE => Some(Self::Service),
            AUTH_METHOD_DELEGATED => Some(Self::Delegated),
            AUTH_METHOD_APP => Some(Self::App),
            AUTH_METHOD_IMPERSONATION => Some(Self::Impersonation),
            _ => None,
        }
    }

    /// The `amr` the route check reads and the assertion carries: taken from the token, never
    /// assumed.
    pub fn amr(self) -> &'static str {
        match self {
            Self::Internal => crate::assertion::AMR_OIDC,
            Self::Service => crate::assertion::AMR_SERVICE,
            Self::Delegated => crate::assertion::AMR_DELEGATED,
            Self::App => crate::assertion::AMR_APP,
            Self::Impersonation => crate::assertion::AMR_IMPERSONATION,
        }
    }

    /// Whether a principal of `user_type` may hold a token of this method as its `sub`:
    /// `service` needs `SERVICE`, `internal`, `delegated` and `app` need `INTERNAL` or `PORTAL`.
    /// A mismatch is `401`.
    pub fn admits(self, user_type: &str) -> bool {
        match self {
            Self::Internal | Self::Delegated | Self::App | Self::Impersonation => {
                matches!(user_type, "INTERNAL" | "PORTAL")
            }
            Self::Service => user_type == "SERVICE",
        }
    }
}

/// Why a token was refused. Only [`Refusal::KeysUnavailable`] is not a `401`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Check 1: not a compact JWS of base64url JSON.
    Malformed,
    /// Check 2: `typ` is not `at+jwt`.
    Typ,
    /// Check 3: `alg` is not `RS256`.
    Alg,
    /// Check 3a: `crit` is present.
    Crit,
    /// Check 4: no such `kid` after a refresh.
    UnknownKid,
    /// Check 4: no such `kid` while the last key refresh failed (`503`).
    KeysUnavailable,
    /// Check 5.
    Signature,
    /// Check 6: `iss` is not the tenant's issuer.
    Issuer,
    /// Check 6a: `aud` does not name the tenant API.
    Audience,
    /// Check 7.
    TenantId,
    /// Check 8: `exp` passed.
    Expired,
    /// Check 8: `nbf` in the future.
    NotYetValid,
    /// Check 8: `iat` missing.
    MissingIat,
    /// Check 8: `iat` in the future.
    IatInFuture,
    /// Check 8a: `exp` − `iat` over a day.
    Lifetime,
    /// Check 9: `sub` is not a UUID.
    Subject,
    /// Check 9a (kn-dev spec p9/02 R25): `org_node` or `org_assignment` missing or not a UUID.
    Binding,
    /// Check 10: a refresh token.
    RefreshToken,
    /// `auth_method` missing or unknown.
    AuthMethod,
    /// Check 11: `jti` missing or not a key id.
    Jti,
    /// Check 11: a revocation marker, or issued before a status change (spec 09b X19).
    Revoked,
    /// Check 12 (kn-dev spec p5/01 C14): `act` or `source` malformed, or present on a token that
    /// is not `delegated`.
    Delegation,
    /// Check 12 (kn-dev spec p10/14 R45): an impersonation token's `act` or `mode` malformed.
    Impersonation,
    /// Check 12: the delegated token's source credential has a revocation marker (`j.<jti>` or
    /// `pid.<id>`).
    SourceRevoked,
}

impl Refusal {
    /// The reason logged and counted (`kn_edge_auth_refused_total{reason}`).
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::Malformed => "malformed",
            Refusal::Typ => "typ",
            Refusal::Alg => "alg",
            Refusal::Crit => "crit",
            Refusal::UnknownKid => "unknown-kid",
            Refusal::KeysUnavailable => "keys-unavailable",
            Refusal::Signature => "signature",
            Refusal::Issuer => "iss",
            Refusal::Audience => "aud",
            Refusal::TenantId => "tenant-id",
            Refusal::Expired => "exp",
            Refusal::NotYetValid => "nbf",
            Refusal::MissingIat => "iat-missing",
            Refusal::IatInFuture => "iat-future",
            Refusal::Lifetime => "lifetime",
            Refusal::Subject => "sub",
            Refusal::Binding => "binding",
            Refusal::RefreshToken => "refresh-token",
            Refusal::AuthMethod => "auth-method",
            Refusal::Jti => "jti",
            Refusal::Revoked => "revoked",
            Refusal::Delegation => "delegated-malformed",
            Refusal::Impersonation => "impersonation-malformed",
            Refusal::SourceRevoked => "delegated-source-revoked",
        }
    }

    /// The reason `kn_edge_delegated_refused_total{reason}` counts, for a refusal of check 12.
    pub fn delegated_reason(self) -> Option<&'static str> {
        match self {
            Refusal::Delegation => Some(crate::metrics::DELEGATED_MALFORMED),
            Refusal::SourceRevoked => Some(crate::metrics::DELEGATED_SOURCE_REVOKED),
            _ => None,
        }
    }
}

/// What a token must match for this request.
#[derive(Clone, Copy, Debug)]
pub struct Expected<'a> {
    /// `{issuer base}/{slug}`.
    pub issuer: &'a str,
    /// `{issuer base}/{slug}/api`.
    pub audience: &'a str,
    /// The resource URI of the request's route when it is a resource route (kn-dev spec p8/07
    /// C2, C5): a token whose `aud` is exactly `[<this URI>]` and whose `auth_method` is `app`
    /// passes check 6a here, and only here.
    pub resource: Option<&'a str>,
    /// `{public base}/{slug}/modules/`, the prefix every resource URI of the tenant starts with
    /// (kn-dev spec p8/07 C5): an `aud` value under it names a resource, so a token that holds
    /// one passes 6a only as [`Expected::resource`]'s token. `None` while
    /// `platform.public-base-url` is unset (no resource URI exists).
    pub resource_prefix: Option<&'a str>,
    /// The resolved tenant.
    pub tenant: Uuid,
    /// Now, Unix seconds.
    pub now: i64,
    /// `edge.jwt.clock-skew-seconds`.
    pub skew: i64,
    /// `edge.jwks.min-refresh-interval-seconds`.
    pub min_refresh: Duration,
}

/// A verified access token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessToken {
    /// `sub`: the user.
    pub user: Uuid,
    /// `org_node` and `org_assignment` (kn-dev spec p9/02 R25): the assignment the token is
    /// bound to; a delegated token's is its source's.
    pub binding: Binding,
    /// `jti`.
    pub jti: String,
    /// `iat`, Unix seconds.
    pub issued_at: i64,
    /// `exp`, Unix seconds.
    pub expires_at: i64,
    /// `auth_method`.
    pub auth_method: AuthMethod,
    /// `act` and `source`, exactly on a `delegated` token (kn-dev spec p5/01 C14).
    pub delegation: Option<Delegation>,
    /// `act` and `mode`, exactly on an `impersonation` token (kn-dev spec p10/14 R45).
    pub impersonation: Option<Impersonation>,
    /// `client_id`, when the token names one: [`MODULE_HOST_CLIENT`] on a module's principal
    /// token (kn-dev spec p4/02 C21), a connected app's id on its machine token (spec p5/08 C12).
    pub client_id: Option<String>,
    /// The resource URI a resource token was admitted for (kn-dev spec p8/07 C5): its `aud` is
    /// exactly this [`Expected::resource`] and its method `app`. `None` for every API token.
    pub resource: Option<String>,
}

/// The reserved `client_id` of a module's principal token (kn-dev spec p4/02 C21).
pub const MODULE_HOST_CLIENT: &str = "kn-module-host";

impl AccessToken {
    /// A module's own principal token: `auth_method` `service` issued to [`MODULE_HOST_CLIENT`]
    /// (kn-dev spec p6/02 C6). A connected app's machine token is `service` too, with its own
    /// `client_id`.
    pub fn is_module_principal(&self) -> bool {
        self.auth_method == AuthMethod::Service && self.client_id.as_deref() == Some(MODULE_HOST_CLIENT)
    }
}

/// What a delegated token adds (kn-dev spec p5/01 C9, C14): who acts for `sub`, and the
/// caller's credential it was minted from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegation {
    /// `act.sub`: the install's service principal.
    pub actor: Uuid,
    /// `source`.
    pub source: Source,
}

/// What an impersonation token adds (kn-dev spec p10/14 R41, R45): the staff user acting as
/// `sub`, and whether the token may only read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Impersonation {
    /// `act.sub`: the staff user.
    pub actor: Uuid,
    /// `mode` is `read-only`.
    pub read_only: bool,
}

/// A delegated token's `source`: the caller's credential, named by its revocation key's id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// `{type: "access-token", jti}`: revoked by `j.<jti>`.
    AccessToken {
        /// The source token's `jti`.
        jti: Uuid,
    },
    /// `{type: "pat", id}`: revoked by `pid.<id>`.
    Pat {
        /// The PAT's id.
        id: Uuid,
    },
}

impl Source {
    /// The revocation marker key of the source (`j.<jti>` or `pid.<id>`).
    pub fn marker_key(&self) -> String {
        match self {
            Source::AccessToken { jti } => kn_revocation::jwt_key(&jti.to_string()),
            Source::Pat { id } => kn_revocation::pat_id_key(&id.to_string()),
        }
    }
}

/// A UUID string member, nothing else.
fn uuid_member(value: Option<&Value>) -> Option<Uuid> {
    value.and_then(Value::as_str).and_then(|s| Uuid::try_parse(s).ok())
}

/// Check 12's shapes (kn-dev spec p5/01 C14): `act` is exactly `{sub}`, a UUID other than
/// `sub` (so no nested `act`); `source` is exactly `{type: "access-token", jti}` or
/// `{type: "pat", id}`, each a UUID. Any other token carries neither.
fn delegation(claims: &Map<String, Value>, auth_method: AuthMethod, user: Uuid) -> Result<Option<Delegation>, Refusal> {
    if auth_method != AuthMethod::Delegated {
        if (claims.contains_key("act") && auth_method != AuthMethod::Impersonation) || claims.contains_key("source") {
            return Err(Refusal::Delegation);
        }
        return Ok(None);
    }
    let act = claims
        .get("act")
        .and_then(Value::as_object)
        .filter(|act| act.len() == 1)
        .ok_or(Refusal::Delegation)?;
    let actor = uuid_member(act.get("sub"))
        .filter(|actor| *actor != user)
        .ok_or(Refusal::Delegation)?;
    let source = claims
        .get("source")
        .and_then(Value::as_object)
        .filter(|source| source.len() == 2)
        .ok_or(Refusal::Delegation)?;
    let source = match source.get("type").and_then(Value::as_str) {
        Some("access-token") => Source::AccessToken {
            jti: uuid_member(source.get("jti")).ok_or(Refusal::Delegation)?,
        },
        Some("pat") => Source::Pat {
            id: uuid_member(source.get("id")).ok_or(Refusal::Delegation)?,
        },
        _ => return Err(Refusal::Delegation),
    };
    Ok(Some(Delegation { actor, source }))
}

/// Kn-dev spec p10/14 R45: an impersonation token's `act` is exactly `{sub}`, a UUID other than
/// `sub`; `mode` is `read-only` or `read-write`; no `source`. Any other token carries neither
/// `mode` nor, outside a delegated one, `act`.
fn impersonation(
    claims: &Map<String, Value>,
    auth_method: AuthMethod,
    user: Uuid,
) -> Result<Option<Impersonation>, Refusal> {
    if auth_method != AuthMethod::Impersonation {
        if claims.contains_key("mode") {
            return Err(Refusal::Impersonation);
        }
        return Ok(None);
    }
    let act = claims
        .get("act")
        .and_then(Value::as_object)
        .filter(|act| act.len() == 1)
        .ok_or(Refusal::Impersonation)?;
    let actor = uuid_member(act.get("sub"))
        .filter(|actor| *actor != user)
        .ok_or(Refusal::Impersonation)?;
    let read_only = match claims.get("mode").and_then(Value::as_str) {
        Some("read-only") => true,
        Some("read-write") => false,
        _ => return Err(Refusal::Impersonation),
    };
    if claims.contains_key("source") {
        return Err(Refusal::Impersonation);
    }
    Ok(Some(Impersonation { actor, read_only }))
}

fn decode_json(part: &str) -> Result<Map<String, Value>, Refusal> {
    let bytes = URL_SAFE_NO_PAD.decode(part).map_err(|_| Refusal::Malformed)?;
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(Refusal::Malformed),
    }
}

/// A NumericDate: an integer, or a number whose integer part counts.
fn numeric_date(claims: &Map<String, Value>, name: &str) -> Result<Option<i64>, Refusal> {
    match claims.get(name) {
        None => Ok(None),
        Some(value) => value
            .as_i64()
            .or_else(|| value.as_f64().filter(|f| f.is_finite()).map(|f| f.floor() as i64))
            .map(Some)
            .ok_or(Refusal::Malformed),
    }
}

fn is_typ_at_jwt(typ: &str) -> bool {
    typ.eq_ignore_ascii_case("at+jwt") || typ.eq_ignore_ascii_case("application/at+jwt")
}

/// Verifies `token` (checks 1–12). `revoked` answers whether a revocation marker key
/// (`j.<jti>`, or a delegated token's source key `j.<jti>` or `pid.<id>`) has a live marker.
pub async fn verify(
    token: &str,
    jwks: &Jwks,
    expected: &Expected<'_>,
    revoked: impl Fn(&str) -> bool,
) -> Result<AccessToken, Refusal> {
    // 1. Compact JWS with three parts and base64url JSON.
    if token.len() > MAX_TOKEN_BYTES {
        return Err(Refusal::Malformed);
    }
    let mut parts = token.split('.');
    let (Some(header_part), Some(claims_part), Some(signature_part), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refusal::Malformed);
    };
    let header = decode_json(header_part)?;
    let claims = decode_json(claims_part)?;
    let signature = URL_SAFE_NO_PAD.decode(signature_part).map_err(|_| Refusal::Malformed)?;

    // 2. typ. 3. alg. 3a. crit; jku, jwk, x5u and x5c are never read.
    if !header.get("typ").and_then(Value::as_str).is_some_and(is_typ_at_jwt) {
        return Err(Refusal::Typ);
    }
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err(Refusal::Alg);
    }
    if header.contains_key("crit") {
        return Err(Refusal::Crit);
    }

    // 4. kid. 5. Signature.
    let kid = header
        .get("kid")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or(Refusal::UnknownKid)?;
    let key = match jwks.key(kid, expected.min_refresh).await {
        KeyLookup::Found(key) => key,
        KeyLookup::Unknown => return Err(Refusal::UnknownKid),
        KeyLookup::Unavailable => return Err(Refusal::KeysUnavailable),
    };
    let signing_input = &token[..header_part.len() + 1 + claims_part.len()];
    if !key.verify(signing_input.as_bytes(), &signature) {
        return Err(Refusal::Signature);
    }

    // 6. iss. 6a. aud.
    if claims.get("iss").and_then(Value::as_str) != Some(expected.issuer) {
        return Err(Refusal::Issuer);
    }
    // Kn-dev spec p8/07 C5: an `aud` that names a resource URI passes only as exactly that one
    // URI, on its own resource route (`app` is checked with `auth_method` below); an API token's
    // rule is unchanged.
    let audiences: Vec<Option<&str>> = match claims.get("aud") {
        Some(Value::String(aud)) => vec![Some(aud.as_str())],
        Some(Value::Array(list)) => list.iter().map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let names_resource = expected
        .resource_prefix
        .is_some_and(|prefix| audiences.iter().flatten().any(|aud| aud.starts_with(prefix)))
        || expected
            .resource
            .is_some_and(|resource| audiences.contains(&Some(resource)));
    let resource = if names_resource {
        match (expected.resource, audiences.as_slice()) {
            (Some(resource), [Some(aud)]) if *aud == resource => Some(resource),
            _ => return Err(Refusal::Audience),
        }
    } else if audiences.contains(&Some(expected.audience)) {
        None
    } else {
        return Err(Refusal::Audience);
    };

    // 7. tenant_id.
    let tenant = claims
        .get("tenant_id")
        .and_then(Value::as_str)
        .and_then(|t| Uuid::try_parse(t).ok());
    if tenant != Some(expected.tenant) {
        return Err(Refusal::TenantId);
    }

    // 8. exp, nbf, iat with skew. 8a. Lifetime.
    let exp = numeric_date(&claims, "exp")?.ok_or(Refusal::Expired)?;
    if exp.saturating_add(expected.skew) <= expected.now {
        return Err(Refusal::Expired);
    }
    if let Some(nbf) = numeric_date(&claims, "nbf")?
        && nbf > expected.now.saturating_add(expected.skew)
    {
        return Err(Refusal::NotYetValid);
    }
    let iat = numeric_date(&claims, "iat")?.ok_or(Refusal::MissingIat)?;
    if iat > expected.now.saturating_add(expected.skew) {
        return Err(Refusal::IatInFuture);
    }
    if exp.saturating_sub(iat) > MAX_LIFETIME_SECS {
        return Err(Refusal::Lifetime);
    }

    // 9. sub. 10. Not a refresh token.
    let user = claims
        .get("sub")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::try_parse(s).ok())
        .ok_or(Refusal::Subject)?;
    if claims.get("token_type").and_then(Value::as_str) == Some("refresh") {
        return Err(Refusal::RefreshToken);
    }
    // 9a. The binding (kn-dev spec p9/02 R25): a token issued before the org tree names none and
    // is refused, whatever its `auth_method`.
    let (Some(node), Some(assignment)) = (
        uuid_member(claims.get("org_node")),
        uuid_member(claims.get("org_assignment")),
    ) else {
        return Err(Refusal::Binding);
    };
    let binding = Binding { node, assignment };
    let auth_method = claims
        .get("auth_method")
        .and_then(Value::as_str)
        .and_then(AuthMethod::parse)
        .ok_or(Refusal::AuthMethod)?;
    // 6a, continued (kn-dev spec p8/07 C5): a resource token is an `app` token, nothing else.
    if resource.is_some() && auth_method != AuthMethod::App {
        return Err(Refusal::Audience);
    }

    // 11. jti, not revoked. A jti that cannot be a marker key could never be revoked.
    let jti = claims
        .get("jti")
        .and_then(Value::as_str)
        .filter(|j| kn_revocation::is_key_id(j))
        .ok_or(Refusal::Jti)?;
    if revoked(&kn_revocation::jwt_key(jti)) {
        return Err(Refusal::Revoked);
    }

    // 12. A delegated token's `act` and `source`, and the source's own marker (kn-dev spec p5/01
    // C14): a sign-out, a PAT revoke or a grant revoke ends every token minted from it.
    let delegation = delegation(&claims, auth_method, user)?;
    let impersonation = impersonation(&claims, auth_method, user)?;
    if let Some(delegation) = &delegation
        && revoked(&delegation.source.marker_key())
    {
        return Err(Refusal::SourceRevoked);
    }
    Ok(AccessToken {
        user,
        binding,
        jti: jti.to_owned(),
        issued_at: iat,
        expires_at: exp,
        auth_method,
        delegation,
        impersonation,
        client_id: claims.get("client_id").and_then(Value::as_str).map(str::to_owned),
        resource: resource.map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::errors::{EdgeError, render};
    use crate::pipeline::{Decision, Phase};
    use crate::testing::{self, FakeKeys, TestIssuer};

    const ISSUER: &str = "https://auth.example.test/acme";
    const AUDIENCE: &str = "https://auth.example.test/acme/api";
    const NOW: i64 = 1_800_000_000;

    struct Setup {
        issuer: TestIssuer,
        keys: Arc<FakeKeys>,
        jwks: Jwks,
        tenant: Uuid,
    }

    async fn setup() -> Setup {
        let issuer = TestIssuer::new();
        let keys = Arc::new(FakeKeys::new(issuer.jwks()));
        let jwks = Jwks::new(keys.clone());
        jwks.refresh().await.unwrap();
        Setup {
            issuer,
            keys,
            jwks,
            tenant: Uuid::now_v7(),
        }
    }

    fn expected(tenant: Uuid) -> Expected<'static> {
        Expected {
            issuer: ISSUER,
            audience: AUDIENCE,
            resource: None,
            resource_prefix: None,
            tenant,
            now: NOW,
            skew: 30,
            min_refresh: Duration::from_secs(10),
        }
    }

    fn claims(tenant: Uuid) -> Value {
        json!({
            "iss": ISSUER,
            "aud": AUDIENCE,
            "tenant_id": tenant.to_string(),
            "sub": Uuid::now_v7().to_string(),
            "iat": NOW - 10,
            "exp": NOW + 600,
            "jti": Uuid::now_v7().to_string(),
            "auth_method": "internal",
            "client_id": "spa",
            "org_node": tenant.to_string(),
            "org_assignment": Uuid::now_v7().to_string(),
        })
    }

    async fn check(s: &Setup, header: Value, claims: Value) -> Result<AccessToken, Refusal> {
        let token = s.issuer.sign(&header, &claims);
        verify(&token, &s.jwks, &expected(s.tenant), |_| false).await
    }

    async fn with_claims(s: &Setup, change: impl FnOnce(&mut Value)) -> Result<AccessToken, Refusal> {
        let mut c = claims(s.tenant);
        change(&mut c);
        check(s, s.issuer.header(), c).await
    }

    async fn with_header(s: &Setup, change: impl FnOnce(&mut Value)) -> Result<AccessToken, Refusal> {
        let mut h = s.issuer.header();
        change(&mut h);
        check(s, h, claims(s.tenant)).await
    }

    #[tokio::test]
    async fn valid_token_passes() {
        let s = setup().await;
        let c = claims(s.tenant);
        let token = check(&s, s.issuer.header(), c.clone()).await.unwrap();
        assert_eq!(token.user.to_string(), c["sub"]);
        assert_eq!(token.issued_at, NOW - 10);
    }

    /// Check 9a (kn-dev spec p9/02 R25): a token without both `org_node` and `org_assignment`, or
    /// with one that is not a UUID, is refused; the binding is read from them.
    #[tokio::test]
    async fn a_token_without_both_binding_claims_is_refused() {
        let s = setup().await;
        let c = claims(s.tenant);
        let token = check(&s, s.issuer.header(), c.clone()).await.unwrap();
        assert_eq!(token.binding.node.to_string(), c["org_node"]);
        assert_eq!(token.binding.assignment.to_string(), c["org_assignment"]);
        for claim in ["org_node", "org_assignment"] {
            let refused = with_claims(&s, |c| {
                c.as_object_mut().unwrap().remove(claim);
            })
            .await;
            assert_eq!(refused, Err(Refusal::Binding), "{claim}");
            let refused = with_claims(&s, |c| c[claim] = json!("root")).await;
            assert_eq!(refused, Err(Refusal::Binding), "{claim}");
        }
        assert_eq!(Refusal::Binding.reason(), "binding");
    }

    #[tokio::test]
    async fn requires_typ_at_jwt() {
        let s = setup().await;
        for typ in ["JWT", "id+jwt", "at+jwt+x", ""] {
            assert_eq!(
                with_header(&s, |h| h["typ"] = json!(typ)).await,
                Err(Refusal::Typ),
                "{typ}"
            );
        }
    }

    #[tokio::test]
    async fn missing_typ_is_refused() {
        let s = setup().await;
        let refused = with_header(&s, |h| {
            h.as_object_mut().unwrap().remove("typ");
        })
        .await;
        assert_eq!(refused, Err(Refusal::Typ));
    }

    #[tokio::test]
    async fn typ_media_type_form_is_accepted() {
        let s = setup().await;
        for typ in ["application/at+jwt", "AT+JWT", "Application/At+Jwt"] {
            assert!(with_header(&s, |h| h["typ"] = json!(typ)).await.is_ok(), "{typ}");
        }
    }

    #[tokio::test]
    async fn crit_is_refused() {
        let s = setup().await;
        assert_eq!(
            with_header(&s, |h| h["crit"] = json!(["exp"])).await,
            Err(Refusal::Crit)
        );
    }

    #[tokio::test]
    async fn jku_jwk_x5u_x5c_are_ignored() {
        let s = setup().await;
        let attacker = TestIssuer::new();
        // Header fields that would name the attacker's key change nothing: the token is signed
        // with the real key and passes; signed with the attacker's key it fails.
        let header = |issuer: &TestIssuer| {
            let mut h = issuer.header();
            h["kid"] = json!(s.issuer.kid());
            h["jku"] = json!("https://evil.example.test/jwks");
            h["jwk"] = attacker.jwks()["keys"][0].clone();
            h["x5u"] = json!("https://evil.example.test/cert");
            h["x5c"] = json!(["AAAA"]);
            h
        };
        assert!(check(&s, header(&s.issuer), claims(s.tenant)).await.is_ok());
        let forged = attacker.sign(&header(&attacker), &claims(s.tenant));
        assert_eq!(
            verify(&forged, &s.jwks, &expected(s.tenant), |_| false).await,
            Err(Refusal::Signature)
        );
    }

    #[tokio::test]
    async fn refuses_alg_none() {
        let s = setup().await;
        let header = URL_SAFE_NO_PAD.encode(json!({"typ": "at+jwt", "alg": "none", "kid": s.issuer.kid()}).to_string());
        let body = URL_SAFE_NO_PAD.encode(claims(s.tenant).to_string());
        for token in [format!("{header}.{body}."), format!("{header}.{body}")] {
            let refused = verify(&token, &s.jwks, &expected(s.tenant), |_| false).await;
            assert!(matches!(refused, Err(Refusal::Alg | Refusal::Malformed)), "{refused:?}");
        }
        assert_eq!(s.keys.calls(), 1, "no key lookup for alg none");
    }

    #[tokio::test]
    async fn refuses_hs256() {
        let s = setup().await;
        // HS256 "signed" with the public modulus as the secret.
        let header = json!({"typ": "at+jwt", "alg": "HS256", "kid": s.issuer.kid()});
        let token = s.issuer.sign(&header, &claims(s.tenant));
        assert_eq!(
            verify(&token, &s.jwks, &expected(s.tenant), |_| false).await,
            Err(Refusal::Alg)
        );
    }

    #[tokio::test]
    async fn refuses_es256_and_ps256() {
        let s = setup().await;
        for alg in ["ES256", "PS256", "RS512", "rs256"] {
            assert_eq!(
                with_header(&s, |h| h["alg"] = json!(alg)).await,
                Err(Refusal::Alg),
                "{alg}"
            );
        }
    }

    #[tokio::test]
    async fn unknown_kid_refreshes_once_then_401() {
        let s = setup().await;
        assert_eq!(s.keys.calls(), 1);
        let refused = with_header(&s, |h| h["kid"] = json!("rotated-away")).await;
        assert_eq!(refused, Err(Refusal::UnknownKid));
        assert_eq!(s.keys.calls(), 2);
        // Inside the min-refresh interval no new fetch starts.
        let refused = with_header(&s, |h| h["kid"] = json!("another")).await;
        assert_eq!(refused, Err(Refusal::UnknownKid));
        assert_eq!(s.keys.calls(), 2);
        // A key added at kn-identity becomes usable through the unknown-kid refresh.
        let next = TestIssuer::new();
        let s2 = setup().await;
        let mut both = s2.issuer.jwks();
        both["keys"]
            .as_array_mut()
            .unwrap()
            .push(next.jwks()["keys"][0].clone());
        s2.keys.set(both);
        let token = next.sign(&next.header(), &claims(s2.tenant));
        let fresh = Expected {
            min_refresh: Duration::ZERO,
            ..expected(s2.tenant)
        };
        assert!(verify(&token, &s2.jwks, &fresh, |_| false).await.is_ok());
    }

    #[tokio::test]
    async fn unknown_kid_after_failed_refresh_is_503() {
        let s = setup().await;
        s.keys.fail(true);
        let refused = with_header(&s, |h| h["kid"] = json!("rotated-away")).await;
        assert_eq!(refused, Err(Refusal::KeysUnavailable));
        // Inside the min-refresh interval: no new attempt, still 503.
        let refused = with_header(&s, |h| h["kid"] = json!("another")).await;
        assert_eq!(refused, Err(Refusal::KeysUnavailable));
        assert_eq!(s.keys.calls(), 2);
        // The pipeline answers 503 for it, 401 for the others.
        assert_eq!(
            EdgeError::from_refusal(Refusal::KeysUnavailable),
            EdgeError::UNAVAILABLE
        );
        assert_eq!(EdgeError::from_refusal(Refusal::UnknownKid), EdgeError::InvalidJwt);
    }

    #[tokio::test]
    async fn failed_fetch_keeps_keys() {
        let s = setup().await;
        s.keys.fail(true);
        assert!(s.jwks.refresh().await.is_err());
        s.keys.fail(false);
        s.keys.set(json!({"keys": []}));
        assert!(s.jwks.refresh().await.is_err());
        assert!(check(&s, s.issuer.header(), claims(s.tenant)).await.is_ok());
    }

    #[tokio::test]
    async fn concurrent_unknown_kids_one_fetch() {
        let s = Arc::new(setup().await);
        s.keys.delay(Duration::from_millis(100));
        let mut joins = Vec::new();
        for i in 0..20 {
            let s = s.clone();
            joins.push(tokio::spawn(async move {
                with_header(&s, |h| h["kid"] = json!(format!("unknown-{i}"))).await
            }));
        }
        for join in joins {
            assert_eq!(join.await.unwrap(), Err(Refusal::UnknownKid));
        }
        assert_eq!(s.keys.calls(), 2);
    }

    #[tokio::test]
    async fn iss_must_be_the_tenant_issuer() {
        let s = setup().await;
        for iss in [
            "https://auth.example.test/other",
            "https://auth.example.test/acme/",
            "https://auth.example.test",
        ] {
            assert_eq!(
                with_claims(&s, |c| c["iss"] = json!(iss)).await,
                Err(Refusal::Issuer),
                "{iss}"
            );
        }
    }

    #[tokio::test]
    async fn aud_must_name_the_tenant_api() {
        let s = setup().await;
        assert!(with_claims(&s, |c| c["aud"] = json!(["spa", AUDIENCE])).await.is_ok());
        for aud in [
            json!("spa"),
            json!(["spa"]),
            json!(null),
            json!("https://auth.example.test/other/api"),
        ] {
            assert_eq!(
                with_claims(&s, |c| c["aud"] = aud.clone()).await,
                Err(Refusal::Audience),
                "{aud}"
            );
        }
        assert_eq!(
            with_claims(&s, |c| {
                c.as_object_mut().unwrap().remove("aud");
            })
            .await,
            Err(Refusal::Audience)
        );
    }

    #[tokio::test]
    async fn tenant_id_must_match() {
        let s = setup().await;
        assert_eq!(
            with_claims(&s, |c| c["tenant_id"] = json!(Uuid::now_v7().to_string())).await,
            Err(Refusal::TenantId)
        );
        assert_eq!(
            with_claims(&s, |c| {
                c.as_object_mut().unwrap().remove("tenant_id");
            })
            .await,
            Err(Refusal::TenantId)
        );
    }

    #[tokio::test]
    async fn exp_and_nbf_with_skew() {
        let s = setup().await;
        // Expired 20 s ago, 30 s of skew: accepted. 40 s ago: refused.
        assert!(with_claims(&s, |c| c["exp"] = json!(NOW - 20)).await.is_ok());
        assert_eq!(
            with_claims(&s, |c| c["exp"] = json!(NOW - 40)).await,
            Err(Refusal::Expired)
        );
        assert_eq!(
            with_claims(&s, |c| {
                c.as_object_mut().unwrap().remove("exp");
            })
            .await,
            Err(Refusal::Expired)
        );
        assert!(with_claims(&s, |c| c["nbf"] = json!(NOW + 20)).await.is_ok());
        assert_eq!(
            with_claims(&s, |c| c["nbf"] = json!(NOW + 40)).await,
            Err(Refusal::NotYetValid)
        );
    }

    #[tokio::test]
    async fn iat_in_the_future_is_refused() {
        let s = setup().await;
        assert!(with_claims(&s, |c| c["iat"] = json!(NOW + 20)).await.is_ok());
        assert_eq!(
            with_claims(&s, |c| c["iat"] = json!(NOW + 40)).await,
            Err(Refusal::IatInFuture)
        );
    }

    #[tokio::test]
    async fn lifetime_over_one_day_is_refused() {
        let s = setup().await;
        assert!(
            with_claims(&s, |c| {
                c["iat"] = json!(NOW - 100);
                c["exp"] = json!(NOW - 100 + MAX_LIFETIME_SECS);
            })
            .await
            .is_ok()
        );
        assert_eq!(
            with_claims(&s, |c| {
                c["iat"] = json!(NOW - 100);
                c["exp"] = json!(NOW - 100 + MAX_LIFETIME_SECS + 1);
            })
            .await,
            Err(Refusal::Lifetime)
        );
    }

    #[tokio::test]
    async fn missing_iat_is_refused() {
        let s = setup().await;
        assert_eq!(
            with_claims(&s, |c| {
                c.as_object_mut().unwrap().remove("iat");
            })
            .await,
            Err(Refusal::MissingIat)
        );
    }

    #[tokio::test]
    async fn refresh_token_is_refused() {
        let s = setup().await;
        assert_eq!(
            with_claims(&s, |c| c["token_type"] = json!("refresh")).await,
            Err(Refusal::RefreshToken)
        );
        assert!(with_claims(&s, |c| c["token_type"] = json!("access")).await.is_ok());
    }

    #[tokio::test]
    async fn sub_must_be_a_uuid() {
        let s = setup().await;
        for sub in [json!("admin"), json!(42), json!(null)] {
            assert_eq!(
                with_claims(&s, |c| c["sub"] = sub.clone()).await,
                Err(Refusal::Subject),
                "{sub}"
            );
        }
    }

    /// kn-dev spec p4/02 C23: a service principal's token verifies, carries `amr` `service`, and
    /// only a `SERVICE` principal may hold it.
    #[tokio::test]
    async fn auth_method_service_needs_a_service_principal() {
        let s = setup().await;
        let token = with_claims(&s, |c| {
            c["auth_method"] = json!("service");
            c["client_id"] = json!("kn-module-host");
            c["user_type"] = json!("SERVICE");
            c["scope"] = json!([]);
        })
        .await
        .unwrap();
        assert_eq!(token.auth_method, AuthMethod::Service);
        assert_eq!(token.auth_method.amr(), crate::assertion::AMR_SERVICE);
        assert!(AuthMethod::Service.admits("SERVICE"));
        for user_type in ["INTERNAL", "PORTAL", "GUEST", "service", ""] {
            assert!(!AuthMethod::Service.admits(user_type), "{user_type}");
        }
    }

    /// The other direction: a sign-in token never authenticates a `SERVICE` principal.
    #[tokio::test]
    async fn auth_method_internal_refuses_a_service_principal() {
        let s = setup().await;
        let token = check(&s, s.issuer.header(), claims(s.tenant)).await.unwrap();
        assert_eq!(token.auth_method, AuthMethod::Internal);
        assert_eq!(token.auth_method.amr(), crate::assertion::AMR_OIDC);
        assert!(AuthMethod::Internal.admits("INTERNAL"));
        assert!(AuthMethod::Internal.admits("PORTAL"));
        assert!(!AuthMethod::Internal.admits("SERVICE"));
        // `Service` in another case is not a method: unknown fails closed.
        assert_eq!(
            with_claims(&s, |c| c["auth_method"] = json!("Service")).await,
            Err(Refusal::AuthMethod)
        );
    }

    /// kn-dev spec p5/08 C17: a connected app's user token verifies with `amr` `app`, and only
    /// an `INTERNAL` or `PORTAL` principal may hold it.
    #[tokio::test]
    async fn auth_method_app_needs_internal_or_portal() {
        let s = setup().await;
        let token = with_claims(&s, |c| {
            c["auth_method"] = json!("app");
            c["client_id"] = json!("kca_01jz0000000000000000000000");
        })
        .await
        .unwrap();
        assert_eq!(token.auth_method, AuthMethod::App);
        assert_eq!(token.auth_method.amr(), crate::assertion::AMR_APP);
        assert!(AuthMethod::App.admits("INTERNAL"));
        assert!(AuthMethod::App.admits("PORTAL"));
        for user_type in ["SERVICE", "GUEST", "internal", ""] {
            assert!(!AuthMethod::App.admits(user_type), "{user_type}");
        }
        assert_eq!(
            with_claims(&s, |c| c["auth_method"] = json!("App")).await,
            Err(Refusal::AuthMethod)
        );
    }

    #[tokio::test]
    async fn missing_auth_method_is_refused() {
        let s = setup().await;
        assert_eq!(
            with_claims(&s, |c| {
                c.as_object_mut().unwrap().remove("auth_method");
            })
            .await,
            Err(Refusal::AuthMethod)
        );
        assert_eq!(
            with_claims(&s, |c| c["auth_method"] = json!("password")).await,
            Err(Refusal::AuthMethod)
        );
    }

    #[tokio::test]
    async fn jti_marker_is_checked_last() {
        let s = setup().await;
        let c = claims(s.tenant);
        let jti = c["jti"].as_str().unwrap().to_owned();
        let token = s.issuer.sign(&s.issuer.header(), &c);
        let key = kn_revocation::jwt_key(&jti);
        let refused = verify(&token, &s.jwks, &expected(s.tenant), |k| k == key).await;
        assert_eq!(refused, Err(Refusal::Revoked));
        assert_eq!(with_claims(&s, |c| c["jti"] = json!("a.b")).await, Err(Refusal::Jti));
    }

    /// Every refusal but a key outage renders the same 401 body and header.
    #[tokio::test]
    async fn one_detail_for_every_failure() {
        let all = [
            Refusal::Malformed,
            Refusal::Typ,
            Refusal::Alg,
            Refusal::Crit,
            Refusal::UnknownKid,
            Refusal::Signature,
            Refusal::Issuer,
            Refusal::Audience,
            Refusal::TenantId,
            Refusal::Expired,
            Refusal::NotYetValid,
            Refusal::MissingIat,
            Refusal::IatInFuture,
            Refusal::Lifetime,
            Refusal::Subject,
            Refusal::RefreshToken,
            Refusal::AuthMethod,
            Refusal::Jti,
            Refusal::Revoked,
            Refusal::Delegation,
            Refusal::SourceRevoked,
        ];
        let first = render(&EdgeError::from_refusal(all[0]), "rid", "/api", false);
        for refusal in all {
            let reply = render(&EdgeError::from_refusal(refusal), "rid", "/api", false);
            assert_eq!(reply.status, first.status, "{refusal:?}");
            assert_eq!(reply.body, first.body, "{refusal:?}");
            assert_eq!(reply.headers, first.headers, "{refusal:?}");
        }
        // And through the pipeline: an expired and a forged token answer the same.
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let mut bodies = Vec::new();
        for token in [
            builder.token_with(|c| c["exp"] = json!(0)),
            TestIssuer::new().sign(&builder.issuer.header(), &builder.claims()),
            "not.a.jwt".to_owned(),
        ] {
            let head = testing::head(
                "GET",
                "/acme/api/users",
                &[("authorization", &format!("Bearer {token}"))],
            );
            let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
                panic!("forwarded");
            };
            assert_eq!(reply.status, 401);
            let body: Value = serde_json::from_slice(&reply.body).unwrap();
            bodies.push(body["errors"][0]["detail"].clone());
        }
        assert!(bodies.iter().all(|b| b == "Invalid or expired JWT token"), "{bodies:?}");
    }

    #[tokio::test]
    async fn token_issued_before_status_change_is_401() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let now = jiff::Timestamp::now().as_second();
        // The principal's status changed 100 s ago; a token issued 200 s ago is refused, one
        // issued in the same second is left to its markers.
        builder.core.set_principal_status_changed(builder.user, now - 100);
        let old = builder.token_with(|c| c["iat"] = json!(now - 200));
        let same = builder.token_with(|c| c["iat"] = json!(now - 100));
        let decide = |token: String| {
            let edge = edge.clone();
            async move {
                let head = testing::head(
                    "GET",
                    "/acme/api/users",
                    &[("authorization", &format!("Bearer {token}"))],
                );
                edge.decide(&head, Phase::Ready).await
            }
        };
        assert!(matches!(decide(old).await, Decision::Reply(ref r) if r.status == 401));
        assert!(matches!(decide(same).await, Decision::Forward(_)));
        // The tenant's statusChangedAt counts the same way.
        let builder = testing::EdgeBuilder::new();
        builder.core.set_tenant_status_changed(builder.tenant, now - 100);
        let edge = builder.build_loaded().await;
        let old = builder.token_with(|c| c["iat"] = json!(now - 200));
        let head = testing::head("GET", "/acme/api/users", &[("authorization", &format!("Bearer {old}"))]);
        assert!(matches!(edge.decide(&head, Phase::Ready).await, Decision::Reply(ref r) if r.status == 401));
    }

    // Delegated tokens (kn-dev spec p5/01 C14).

    /// The answer of `edge` to `token` on `GET /acme/api/users`.
    async fn decide_bearer(edge: &crate::Edge, token: &str) -> Decision {
        let head = testing::head(
            "GET",
            "/acme/api/users",
            &[("authorization", &format!("Bearer {token}"))],
        );
        edge.decide(&head, Phase::Ready).await
    }

    fn status(decision: &Decision) -> u16 {
        match decision {
            Decision::Reply(reply) => reply.status.as_u16(),
            Decision::Forward(_) => 200,
            other => panic!("{other:?}"),
        }
    }

    /// A delegated token verifies with its `act` and `source`; `amr` `delegated` reaches the
    /// assertion with `act`.
    #[tokio::test]
    async fn delegated_token_verifies_with_act_and_source() {
        let s = setup().await;
        let actor = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let token = with_claims(&s, |c| {
            c["auth_method"] = json!("delegated");
            c["act"] = json!({"sub": actor.to_string()});
            c["source"] = json!({"type": "access-token", "jti": jti.to_string()});
        })
        .await
        .unwrap();
        assert_eq!(token.auth_method, AuthMethod::Delegated);
        assert_eq!(token.auth_method.amr(), crate::assertion::AMR_DELEGATED);
        assert_eq!(
            token.delegation,
            Some(Delegation {
                actor,
                source: Source::AccessToken { jti }
            })
        );
        assert!(AuthMethod::Delegated.admits("INTERNAL") && AuthMethod::Delegated.admits("PORTAL"));
        assert!(!AuthMethod::Delegated.admits("SERVICE"));
    }

    #[tokio::test]
    async fn delegated_malformed_act_or_source_is_refused() {
        let s = setup().await;
        let sub = Uuid::now_v7();
        let actor = Uuid::now_v7().to_string();
        let id = Uuid::now_v7().to_string();
        let good_act = json!({"sub": actor});
        let good_source = json!({"type": "pat", "id": id});
        let acts = [
            json!(null),
            json!(actor),
            json!({}),
            json!({"sub": "not-a-uuid"}),
            json!({"sub": sub.to_string()}),
            json!({"sub": actor, "act": {"sub": Uuid::now_v7().to_string()}}),
            json!({"sub": actor, "client_id": "x"}),
        ];
        for act in acts {
            let refused = with_claims(&s, |c| {
                c["sub"] = json!(sub.to_string());
                c["auth_method"] = json!("delegated");
                c["act"] = act.clone();
                c["source"] = good_source.clone();
            })
            .await;
            assert_eq!(refused, Err(Refusal::Delegation), "{act}");
        }
        let sources = [
            json!(null),
            json!({}),
            json!({"type": "pat"}),
            json!({"type": "pat", "id": "p-1"}),
            json!({"type": "pat", "jti": id}),
            json!({"type": "access-token", "id": id}),
            json!({"type": "access-token", "jti": "a.b"}),
            json!({"type": "session", "id": id}),
            json!({"type": "pat", "id": id, "exp": 1}),
        ];
        for source in sources {
            let refused = with_claims(&s, |c| {
                c["auth_method"] = json!("delegated");
                c["act"] = good_act.clone();
                c["source"] = source.clone();
            })
            .await;
            assert_eq!(refused, Err(Refusal::Delegation), "{source}");
        }
        // Missing either member.
        for missing in ["act", "source"] {
            let refused = with_claims(&s, |c| {
                c["auth_method"] = json!("delegated");
                c["act"] = good_act.clone();
                c["source"] = good_source.clone();
                c.as_object_mut().unwrap().remove(missing);
            })
            .await;
            assert_eq!(refused, Err(Refusal::Delegation), "{missing}");
        }
        // Another method carries neither.
        for method in ["internal", "service"] {
            for member in ["act", "source"] {
                let refused = with_claims(&s, |c| {
                    c["auth_method"] = json!(method);
                    c[member] = if member == "act" {
                        good_act.clone()
                    } else {
                        good_source.clone()
                    };
                })
                .await;
                assert_eq!(refused, Err(Refusal::Delegation), "{method} {member}");
            }
        }
        // Through the pipeline: the one 401, counted as `delegated-malformed`.
        let builder = testing::EdgeBuilder::new();
        let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        let token = builder.delegated_token_with(actor, |c| c["act"] = json!({"sub": "x"}));
        let Decision::Reply(reply) = decide_bearer(&edge, &token).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, 401);
        assert_eq!(reply.headers["www-authenticate"], "Bearer error=\"invalid_token\"");
        assert_eq!(Refusal::Delegation.delegated_reason(), Some("malformed"));
    }

    #[tokio::test]
    async fn delegated_with_a_revoked_source_is_refused() {
        let s = setup().await;
        let source_jti = Uuid::now_v7();
        let pat_id = Uuid::now_v7();
        let delegated = |source: Value| {
            let mut c = claims(s.tenant);
            c["auth_method"] = json!("delegated");
            c["act"] = json!({"sub": Uuid::now_v7().to_string()});
            c["source"] = source;
            s.issuer.sign(&s.issuer.header(), &c)
        };
        let from_token = delegated(json!({"type": "access-token", "jti": source_jti.to_string()}));
        let from_pat = delegated(json!({"type": "pat", "id": pat_id.to_string()}));
        let j = kn_revocation::jwt_key(&source_jti.to_string());
        let pid = kn_revocation::pat_id_key(&pat_id.to_string());
        let e = expected(s.tenant);
        assert!(verify(&from_token, &s.jwks, &e, |_| false).await.is_ok());
        assert_eq!(
            verify(&from_token, &s.jwks, &e, |k| k == j).await,
            Err(Refusal::SourceRevoked)
        );
        assert!(verify(&from_pat, &s.jwks, &e, |_| false).await.is_ok());
        assert_eq!(
            verify(&from_pat, &s.jwks, &e, |k| k == pid).await,
            Err(Refusal::SourceRevoked)
        );
        // The other kind's key never matches: a `pid.` marker of the jti, a `j.` of the PAT id.
        let crossed = [
            kn_revocation::pat_id_key(&source_jti.to_string()),
            kn_revocation::jwt_key(&pat_id.to_string()),
        ];
        assert!(verify(&from_token, &s.jwks, &e, |k| k == crossed[0]).await.is_ok());
        assert!(verify(&from_pat, &s.jwks, &e, |k| k == crossed[1]).await.is_ok());
        assert_eq!(Refusal::SourceRevoked.delegated_reason(), Some("source-revoked"));

        // Through the pipeline and the edge's revocation view: 401 once the marker lands.
        let builder = testing::EdgeBuilder::new();
        let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        let source_jti = Uuid::now_v7();
        let pat_id = Uuid::now_v7();
        let token = builder.delegated_token_with(actor, |c| {
            c["source"] = json!({"type": "access-token", "jti": source_jti.to_string()});
        });
        let pat_token = builder.delegated_token_with(actor, |c| {
            c["source"] = json!({"type": "pat", "id": pat_id.to_string()});
        });
        assert_eq!(status(&decide_bearer(&edge, &token).await), 200);
        assert_eq!(status(&decide_bearer(&edge, &pat_token).await), 200);
        testing::revoke(&edge, &kn_revocation::jwt_key(&source_jti.to_string()));
        testing::revoke(&edge, &kn_revocation::pat_id_key(&pat_id.to_string()));
        for token in [token, pat_token] {
            let Decision::Reply(reply) = decide_bearer(&edge, &token).await else {
                panic!("forwarded");
            };
            assert_eq!(reply.status, 401);
            assert_eq!(reply.headers["www-authenticate"], "Bearer error=\"invalid_token\"");
        }
    }

    #[tokio::test]
    async fn delegated_needs_an_active_subject_and_an_active_service_actor() {
        let builder = testing::EdgeBuilder::new();
        let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        let token = builder.delegated_token_with(actor, |_| {});
        assert_eq!(status(&decide_bearer(&edge, &token).await), 200);

        // The actor must be a SERVICE principal: a signed-in user named as `act` is refused.
        let user = builder.core.add_principal(builder.tenant, "ACTIVE", &["API_ACCESS"]);
        let as_user = builder.delegated_token_with(user, |_| {});
        assert_eq!(status(&decide_bearer(&edge, &as_user).await), 401);
        // An unknown actor.
        let unknown = builder.delegated_token_with(Uuid::now_v7(), |_| {});
        assert_eq!(status(&decide_bearer(&edge, &unknown).await), 401);

        // The actor's change takes effect on its own invalidation, and only then.
        builder.core.set_principal_status(actor, "INACTIVE");
        assert_eq!(status(&decide_bearer(&edge, &token).await), 200, "still cached");
        edge.principals().drop_user(builder.user);
        assert_eq!(
            status(&decide_bearer(&edge, &token).await),
            200,
            "the caller's invalidation"
        );
        edge.principals().drop_user(actor);
        let Decision::Reply(reply) = decide_bearer(&edge, &token).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, 401);
        assert_eq!(reply.headers["www-authenticate"], "Bearer error=\"invalid_token\"");
        builder.core.set_principal_status(actor, "ACTIVE");
        edge.principals().drop_user(actor);
        assert_eq!(status(&decide_bearer(&edge, &token).await), 200);

        // A retired actor (its install was uninstalled).
        builder
            .core
            .set_principal_retired(actor, jiff::Timestamp::now().as_second());
        edge.principals().drop_user(actor);
        assert_eq!(status(&decide_bearer(&edge, &token).await), 401);

        // The subject: active, and a signed-in user's type.
        let builder = testing::EdgeBuilder::new();
        let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
        let edge = builder.build_loaded().await;
        let token = builder.delegated_token_with(actor, |_| {});
        builder.core.set_principal_status(builder.user, "LOCKED");
        edge.principals().drop_user(builder.user);
        assert_eq!(status(&decide_bearer(&edge, &token).await), 401);
        builder.core.set_principal_status(builder.user, "ACTIVE");
        builder.core.set_principal_type(builder.user, "SERVICE");
        edge.principals().drop_user(builder.user);
        assert_eq!(status(&decide_bearer(&edge, &token).await), 401);
        builder.core.set_principal_type(builder.user, "PORTAL");
        edge.principals().drop_user(builder.user);
        assert_eq!(status(&decide_bearer(&edge, &token).await), 200);
    }

    #[tokio::test]
    async fn delegated_iat_before_either_status_change_is_refused() {
        let now = jiff::Timestamp::now().as_second();
        for side in ["subject", "actor"] {
            let builder = testing::EdgeBuilder::new();
            let (actor, _) = builder.core.add_service_principal(builder.tenant, &["API_ACCESS"], &[]);
            let changed = if side == "subject" { builder.user } else { actor };
            builder.core.set_principal_status_changed(changed, now - 100);
            let edge = builder.build_loaded().await;
            let old = builder.delegated_token_with(actor, |c| c["iat"] = json!(now - 200));
            let same = builder.delegated_token_with(actor, |c| c["iat"] = json!(now - 100));
            assert_eq!(status(&decide_bearer(&edge, &old).await), 401, "{side}");
            assert_eq!(status(&decide_bearer(&edge, &same).await), 200, "{side}");
        }
    }

    // Resource tokens (kn-dev spec p8/07 C5).

    const RESOURCE: &str = "https://app.example.test/acme/modules/kn-mcp";
    const PREFIX: &str = "https://app.example.test/acme/modules/";

    /// [`expected`] on the resource route of [`RESOURCE`] (`on_route`), or on any other route of
    /// the same tenant.
    fn on(tenant: Uuid, on_route: bool) -> Expected<'static> {
        Expected {
            resource: on_route.then_some(RESOURCE),
            resource_prefix: Some(PREFIX),
            ..expected(tenant)
        }
    }

    async fn resource_check(
        s: &Setup,
        on_route: bool,
        change: impl FnOnce(&mut Value),
    ) -> Result<AccessToken, Refusal> {
        let mut c = claims(s.tenant);
        c["auth_method"] = json!("app");
        c["aud"] = json!([RESOURCE]);
        change(&mut c);
        let token = s.issuer.sign(&s.issuer.header(), &c);
        verify(&token, &s.jwks, &on(s.tenant, on_route), |_| false).await
    }

    /// The decoded claims of a forwarded request's `Kn-Assertion`.
    fn assertion_of(decision: Decision) -> Value {
        let Decision::Forward(plan) = decision else {
            panic!("not forwarded: {decision:?}");
        };
        let payload = plan.assertion().unwrap().split('.').nth(1).unwrap();
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
    }

    /// Kn-dev spec p8/07 C5: a resource token passes 6a on its resource route, and the
    /// assertion carries `amr` `app`, `cjti` and `rsrc`; on the API, another module route (an
    /// acting one included) and the realtime socket it is `401 invalid_token`.
    #[tokio::test]
    async fn resource_audience_passes_only_on_its_route() {
        let s = setup().await;
        let token = resource_check(&s, true, |_| {}).await.unwrap();
        assert_eq!(token.resource.as_deref(), Some(RESOURCE));
        assert_eq!(token.auth_method, AuthMethod::App);
        assert_eq!(resource_check(&s, false, |_| {}).await, Err(Refusal::Audience));
        // Without a usable public base nothing is a resource, and the token names no API.
        let token = {
            let mut c = claims(s.tenant);
            c["auth_method"] = json!("app");
            c["aud"] = json!([RESOURCE]);
            s.issuer.sign(&s.issuer.header(), &c)
        };
        assert_eq!(
            verify(&token, &s.jwks, &expected(s.tenant), |_| false).await,
            Err(Refusal::Audience)
        );

        let builder = testing::EdgeBuilder::new();
        let edge = testing::resource_edge(&builder).await;
        let resource = testing::resource_token_with(&builder, testing::MCP_RESOURCE, |_| {});
        let bearer = format!("Bearer {resource}");
        let head = |method: &str, path: &str| testing::head(method, path, &[("authorization", bearer.as_str())]);
        let claims = assertion_of(edge.decide(&head("POST", "/acme/modules/kn-mcp"), Phase::Ready).await);
        assert_eq!(claims["amr"], "app");
        assert_eq!(claims["rsrc"], testing::MCP_RESOURCE);
        assert_eq!(claims["sub"], builder.user.to_string());
        assert!(claims["cjti"].is_string() && claims["cexp"].is_i64(), "{claims}");
        for (method, path) in [
            ("GET", "/acme/api/users"),
            ("GET", "/acme/modules/acc-x/plans"),
            ("POST", "/acme/modules/acc-x/act"),
            ("GET", "/acme/modules/acc-x/stream"),
        ] {
            let Decision::Reply(reply) = edge.decide(&head(method, path), Phase::Ready).await else {
                panic!("{path} forwarded");
            };
            assert_eq!(reply.status, 401, "{path}");
            assert!(
                reply.headers[http::header::WWW_AUTHENTICATE]
                    .to_str()
                    .unwrap()
                    .contains("invalid_token"),
                "{path}"
            );
        }
        let socket = testing::head(
            "GET",
            "/acme/ws/realtime",
            &[
                ("upgrade", "websocket"),
                ("connection", "Upgrade"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                ("authorization", bearer.as_str()),
            ],
        );
        assert_eq!(status(&edge.decide(&socket, Phase::Ready).await), 401);
    }

    /// Kn-dev spec p8/07 C5: the shape fails closed. On its route a token naming the resource
    /// passes only with `auth_method` `app` and `aud` exactly the one URI; anywhere, an `aud`
    /// that names a resource of the tenant beside another value is refused, the API audience
    /// included.
    #[tokio::test]
    async fn resource_audience_needs_app_and_exact_aud() {
        let s = setup().await;
        // A single string is the one value.
        assert!(resource_check(&s, true, |c| c["aud"] = json!(RESOURCE)).await.is_ok());
        for method in ["internal", "service", "delegated"] {
            assert_eq!(
                resource_check(&s, true, |c| c["auth_method"] = json!(method)).await,
                Err(Refusal::Audience),
                "{method}"
            );
        }
        for aud in [
            json!([RESOURCE, AUDIENCE]),
            json!([AUDIENCE, RESOURCE]),
            json!([RESOURCE, "https://other.example.test"]),
            json!([RESOURCE, RESOURCE]),
            json!([format!("{RESOURCE}/")]),
            json!(["https://app.example.test/acme/modules/acc-x/act"]),
            json!([]),
        ] {
            assert_eq!(
                resource_check(&s, true, |c| c["aud"] = aud.clone()).await,
                Err(Refusal::Audience),
                "{aud}"
            );
        }
        // Off the route: the API audience beside a resource URI of the tenant is refused, an
        // `internal` token included; the API audience alone is unchanged.
        for method in ["app", "internal"] {
            assert_eq!(
                resource_check(&s, false, |c| {
                    c["auth_method"] = json!(method);
                    c["aud"] = json!([AUDIENCE, RESOURCE]);
                })
                .await,
                Err(Refusal::Audience),
                "{method}"
            );
            let api = resource_check(&s, false, |c| {
                c["auth_method"] = json!(method);
                c["aud"] = json!([AUDIENCE]);
            })
            .await
            .unwrap();
            assert_eq!(api.resource, None);
        }
    }

    /// Kn-dev spec p8/07 C5, p5/08 C17: a connected app's API token is `403` on a resource route,
    /// and still reaches a `required` module route that does not act for its caller.
    #[tokio::test]
    async fn app_token_with_api_audience_is_403_on_resource_routes_only() {
        let builder = testing::EdgeBuilder::new();
        let edge = testing::resource_edge(&builder).await;
        let app = builder.token_with(|c| c["auth_method"] = json!("app"));
        let bearer = format!("Bearer {app}");
        let head = |method: &str, path: &str| testing::head(method, path, &[("authorization", bearer.as_str())]);
        assert_eq!(
            status(&edge.decide(&head("POST", "/acme/modules/kn-mcp"), Phase::Ready).await),
            403
        );
        let claims = assertion_of(
            edge.decide(&head("GET", "/acme/modules/acc-x/plans"), Phase::Ready)
                .await,
        );
        assert_eq!(claims["amr"], "app");
        assert!(claims.get("rsrc").is_none() && claims.get("cjti").is_none(), "{claims}");
        // An acting route without the flag refuses it as before.
        assert_eq!(
            status(
                &edge
                    .decide(&head("POST", "/acme/modules/acc-x/act"), Phase::Ready)
                    .await
            ),
            403
        );
    }

    /// Kn-dev spec p9/10 C7: a custom host is never an issuer. On a custom host's request, a
    /// token whose `iss` names that host (with or without the slug) is `401`; the tenant's one
    /// issuer `{issuer base}/{slug}` passes.
    #[tokio::test]
    async fn a_custom_host_issuer_is_refused() {
        let builder = testing::EdgeBuilder::new();
        let (edge, _) = testing::custom_host_edge(&builder).await;
        let host = ("host", testing::CUSTOM_HOST);
        for issuer in [
            format!("https://{}", testing::CUSTOM_HOST),
            format!("https://{}/acme", testing::CUSTOM_HOST),
        ] {
            let token = builder.token_with(|claims| {
                claims["iss"] = json!(issuer);
                claims["aud"] = json!(format!("{issuer}/api"));
            });
            let bearer = format!("Bearer {token}");
            let decision = edge
                .decide(
                    &testing::head("GET", "/api/users", &[host, ("authorization", &bearer)]),
                    Phase::Ready,
                )
                .await;
            assert_eq!(status(&decision), 401, "{issuer}");
        }
        let decision = edge
            .decide(
                &testing::authorized(&builder, "GET", "/api/users", &[host]),
                Phase::Ready,
            )
            .await;
        assert_eq!(status(&decision), 200);
    }
}
