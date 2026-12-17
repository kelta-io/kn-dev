//! OIDC Discovery of one provider (kn-dev spec p5/06 C4), without I/O: the document's URL, the
//! answer's first check and the document's checks, in the spec's order. The fetch itself is
//! [`super::job`]'s, through `kn-egress`.

use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use url::Url;

/// The discovered fields' longest URL (C4 check 3; the columns' `CHECK`).
pub const MAX_URL: usize = 500;

/// The ID token signing algorithms kn-identity verifies (C9), in the order they are kept.
pub const ALGS: &[&str] = &["RS256", "PS256", "ES256"];

/// The token endpoint authentication methods, in the order one is chosen.
pub const AUTH_METHODS: &[&str] = &["client_secret_basic", "client_secret_post"];

/// A failed discovery: the code written to `discoveryError` and whether the queue retries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    /// One of `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, `UNEXPECTED_ANSWER`,
    /// `ISSUER_MISMATCH`, `UNSUPPORTED`.
    pub code: &'static str,
    /// `UNREACHABLE`, `TIMEOUT` and a `5xx` answer.
    pub retry: bool,
}

impl Failure {
    /// A failure that is written at once.
    pub const fn of(code: &'static str) -> Self {
        Self { code, retry: false }
    }

    /// A fetch failure of `kn-egress` (spec p3/05 C16's vocabulary).
    pub fn fetch(code: &'static str) -> Self {
        Self {
            code,
            retry: matches!(code, "UNREACHABLE" | "TIMEOUT"),
        }
    }
}

/// What a successful discovery writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovered {
    /// `authorization_endpoint`.
    pub authorization_endpoint: String,
    /// `token_endpoint`.
    pub token_endpoint: String,
    /// `jwks_uri`.
    pub jwks_uri: String,
    /// The chosen method: `client_secret_basic` first.
    pub token_endpoint_auth_method: &'static str,
    /// `id_token_signing_alg_values_supported` met with [`ALGS`], in that order.
    pub id_token_signing_algs: Vec<&'static str>,
    /// `authorization_response_iss_parameter_supported` (RFC 9207).
    pub iss_parameter_supported: bool,
    /// `backchannel_logout_supported` (OpenID Connect Back-Channel Logout 1.0 §2.1; kn-dev spec
    /// p10/14 R18).
    pub backchannel_logout_supported: bool,
    /// `backchannel_logout_session_supported`.
    pub backchannel_logout_session_supported: bool,
}

impl Discovered {
    /// The provider's attributes, as the platform writer `OIDC_DISCOVERY` writes them, without
    /// `discoveredAt` (the writer's clock).
    pub fn attributes(&self) -> Map<String, Value> {
        Map::from_iter([
            ("discoveryStatus".to_owned(), json!("discovered")),
            ("discoveryError".to_owned(), Value::Null),
            ("authorizationEndpoint".to_owned(), json!(self.authorization_endpoint)),
            ("tokenEndpoint".to_owned(), json!(self.token_endpoint)),
            ("jwksUri".to_owned(), json!(self.jwks_uri)),
            (
                "tokenEndpointAuthMethod".to_owned(),
                json!(self.token_endpoint_auth_method),
            ),
            ("idTokenSigningAlgs".to_owned(), json!(self.id_token_signing_algs)),
            ("issParameterSupported".to_owned(), json!(self.iss_parameter_supported)),
            (
                "backchannelLogoutSupported".to_owned(),
                json!(self.backchannel_logout_supported),
            ),
            (
                "backchannelLogoutSessionSupported".to_owned(),
                json!(self.backchannel_logout_session_supported),
            ),
        ])
    }
}

/// `<issuer without one trailing "/">/.well-known/openid-configuration` (OIDC Discovery 4), or
/// `None` when that is not a URL.
pub fn document_url(issuer: &str) -> Option<Url> {
    let base = issuer.strip_suffix('/').unwrap_or(issuer);
    Url::parse(&format!("{base}/.well-known/openid-configuration")).ok()
}

/// Check 1's answer: a `200` whose body is a JSON object. Another status, or a body that is not
/// one, is `UNEXPECTED_ANSWER`, retried for a `5xx`. (A body over the cap is `kn-egress`'s
/// `UNEXPECTED_ANSWER`.)
pub fn answer(status: StatusCode, body: &[u8]) -> Result<Map<String, Value>, Failure> {
    if status != StatusCode::OK {
        return Err(Failure {
            code: "UNEXPECTED_ANSWER",
            retry: status.is_server_error(),
        });
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(document)) => Ok(document),
        _ => Err(Failure::of("UNEXPECTED_ANSWER")),
    }
}

/// An absolute `https` URL with a host, no userinfo and no fragment, of at most [`MAX_URL`]
/// characters: the value as the document wrote it.
fn endpoint(document: &Map<String, Value>, name: &str) -> Option<String> {
    let text = document.get(name)?.as_str()?;
    if text.chars().count() > MAX_URL || text.contains('#') || text.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some_and(|h| !h.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none())
    .then(|| text.to_owned())
}

/// The strings of the array `name`: `None` when it is absent, `Some(Err)` when it is not an array.
fn list<'d>(document: &'d Map<String, Value>, name: &str) -> Option<Result<Vec<&'d str>, ()>> {
    let value = document.get(name)?;
    Some(
        value
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .ok_or(()),
    )
}

/// Checks 2 to 4 of `document` for the provider whose `issuer` is as written.
pub fn judge(issuer: &str, document: &Map<String, Value>) -> Result<Discovered, Failure> {
    // 2. The issuer, byte for byte (OIDC Discovery 4.3).
    if document.get("issuer").and_then(Value::as_str) != Some(issuer) {
        return Err(Failure::of("ISSUER_MISMATCH"));
    }
    let unsupported = || Failure::of("UNSUPPORTED");
    // 3. The endpoints.
    let authorization_endpoint = endpoint(document, "authorization_endpoint").ok_or_else(unsupported)?;
    let token_endpoint = endpoint(document, "token_endpoint").ok_or_else(unsupported)?;
    let jwks_uri = endpoint(document, "jwks_uri").ok_or_else(unsupported)?;
    // 4. What kn-identity needs: the code flow, S256, a signing algorithm it verifies, a client
    // authentication it sends.
    match list(document, "response_types_supported") {
        Some(Ok(types)) if types.contains(&"code") => {}
        _ => return Err(unsupported()),
    }
    match list(document, "code_challenge_methods_supported") {
        None => {}
        Some(Ok(methods)) if methods.contains(&"S256") => {}
        Some(_) => return Err(unsupported()),
    }
    let id_token_signing_algs: Vec<&'static str> = match list(document, "id_token_signing_alg_values_supported") {
        Some(Ok(algs)) => ALGS.iter().copied().filter(|alg| algs.contains(alg)).collect(),
        _ => Vec::new(),
    };
    if id_token_signing_algs.is_empty() {
        return Err(unsupported());
    }
    let token_endpoint_auth_method = match list(document, "token_endpoint_auth_methods_supported") {
        // OIDC Discovery 3: absent means client_secret_basic.
        None => AUTH_METHODS[0],
        Some(Ok(methods)) => AUTH_METHODS
            .iter()
            .copied()
            .find(|method| methods.contains(method))
            .ok_or_else(unsupported)?,
        Some(Err(())) => return Err(unsupported()),
    };
    let iss_parameter_supported = document
        .get("authorization_response_iss_parameter_supported")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(Discovered {
        authorization_endpoint,
        token_endpoint,
        jwks_uri,
        token_endpoint_auth_method,
        id_token_signing_algs,
        iss_parameter_supported,
        backchannel_logout_supported: document
            .get("backchannel_logout_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        backchannel_logout_session_supported: document
            .get("backchannel_logout_session_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests;
