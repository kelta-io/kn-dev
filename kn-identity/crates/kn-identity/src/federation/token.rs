//! The token request (kn-dev spec p5/06 → Callback step 8): one `POST tokenEndpoint` through
//! `kn-egress`, the client authenticated by the provider's `tokenEndpointAuthMethod`. Only
//! `id_token` and `token_type` are read from the answer: the provider's access and refresh tokens
//! are discarded unread.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderValue, Method};
use kn_config::Secret;
use serde_json::Value;
use url::Url;

use super::Outbound;
use crate::core_client::sign_in::OidcProvider;

/// `client_secret_basic`.
pub const BASIC: &str = "client_secret_basic";
/// `client_secret_post`.
pub const POST: &str = "client_secret_post";

/// What the request sends.
pub struct Exchange<'a> {
    /// The callback's `code`.
    pub code: &'a str,
    /// `I/federation/callback/<provider>`.
    pub redirect_uri: &'a str,
    /// The state's PKCE verifier.
    pub verifier: &'a Secret<String>,
    /// The capability's client secret, dropped when the request is sent.
    pub secret: Secret<String>,
}

fn form(pairs: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

/// RFC 6749 §2.3.1: id and secret form-encoded, then Basic.
fn basic(client_id: &str, secret: &str) -> Option<HeaderValue> {
    let enc = |v: &str| form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
    let mut value = HeaderValue::try_from(format!(
        "Basic {}",
        STANDARD.encode(format!("{}:{}", enc(client_id), enc(secret)))
    ))
    .ok()?;
    value.set_sensitive(true);
    Some(value)
}

/// The ID token of a `200` JSON object with a string `id_token` and `token_type` `Bearer`
/// (case-insensitive). `None` for every other answer, a refused destination or a timeout
/// (`idp-token-refused`).
pub async fn exchange(out: &Outbound<'_>, provider: &OidcProvider, exchange: Exchange<'_>) -> Option<Secret<String>> {
    let url = Url::parse(&provider.token_endpoint).ok()?;
    let mut pairs = vec![
        ("grant_type", "authorization_code"),
        ("code", exchange.code),
        ("redirect_uri", exchange.redirect_uri),
        ("code_verifier", exchange.verifier.expose().as_str()),
    ];
    let mut request = kn_egress::Request::new(Method::POST, url)
        .header(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        )
        .header(ACCEPT, HeaderValue::from_static("application/json"));
    match provider.token_endpoint_auth_method.as_str() {
        POST => {
            pairs.push(("client_id", provider.client_id.as_str()));
            pairs.push(("client_secret", exchange.secret.expose().as_str()));
        }
        _ => request = request.header(AUTHORIZATION, basic(&provider.client_id, exchange.secret.expose())?),
    }
    let request = request.body(form(&pairs));
    drop(exchange.secret);
    let response = out.send(request).await?;
    if response.status.as_u16() != 200 {
        return None;
    }
    let Ok(Value::Object(mut body)) = serde_json::from_slice::<Value>(&response.body) else {
        return None;
    };
    let bearer = body
        .get("token_type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("bearer"));
    match body.remove("id_token") {
        Some(Value::String(id_token)) if bearer => Some(Secret::new(id_token)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// RFC 6749 §2.3.1: each part form-encoded before Basic.
    #[test]
    fn basic_form_encodes_id_and_secret() {
        let value = basic("a b", "p:w%").unwrap();
        let encoded = value.to_str().unwrap().strip_prefix("Basic ").unwrap();
        let decoded = String::from_utf8(STANDARD.decode(encoded).unwrap()).unwrap();
        assert_eq!(decoded, "a+b:p%3Aw%25");
        assert!(value.is_sensitive());
    }
}
