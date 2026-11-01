//! `/userinfo` (OIDC Core 5.3): GET or POST, bearer token in the header (RFC 6750 2.1) or, for
//! POST, in the form body (RFC 6750 2.2).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use crate::util::{Params, now};
use crate::{AppState, claims, is_form, oauth_error};

pub async fn get(State(st): State<AppState>, headers: HeaderMap) -> Response {
    match bearer(&headers) {
        Some(t) => serve(&st, &t),
        None => challenge(None),
    }
}

pub async fn post(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let from_header = bearer(&headers);
    let from_body = if is_form(&headers) {
        std::str::from_utf8(&body)
            .ok()
            .and_then(|b| Params::parse(b).get("access_token").map(str::to_owned))
    } else {
        None
    };
    match (from_header, from_body) {
        (Some(_), Some(_)) => oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "access token sent in more than one way",
        ),
        (Some(t), None) | (None, Some(t)) => serve(&st, &t),
        (None, None) => challenge(None),
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim().to_owned())
}

/// 401 with `WWW-Authenticate: Bearer`; no error code when no token was sent (RFC 6750 3.1).
fn challenge(error: Option<(&str, &str)>) -> Response {
    let value = match error {
        Some((code, desc)) => format!("Bearer error=\"{code}\", error_description=\"{desc}\""),
        None => "Bearer".to_owned(),
    };
    let mut resp = match error {
        Some((code, desc)) => oauth_error(StatusCode::UNAUTHORIZED, code, desc),
        None => StatusCode::UNAUTHORIZED.into_response(),
    };
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_str(&value).expect("ASCII header"),
    );
    resp
}

fn serve(st: &AppState, token: &str) -> Response {
    let invalid = || challenge(Some(("invalid_token", "the access token is invalid")));
    let Ok(c) = st.0.keys.verify(token) else {
        return invalid();
    };
    let iss_ok = c.get("iss").and_then(Value::as_str) == Some(st.issuer());
    let live = c
        .get("exp")
        .and_then(Value::as_i64)
        .is_some_and(|e| e > now());
    let Some(record) = c
        .get("jti")
        .and_then(Value::as_str)
        .filter(|_| iss_ok && live)
        .and_then(|jti| st.0.store.access(jti))
    else {
        return invalid();
    };
    if !record.grant.scope.iter().any(|s| s == "openid") {
        let mut resp = oauth_error(
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            "the openid scope is required",
        );
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer error=\"insufficient_scope\""),
        );
        return resp;
    }
    let Some(user) = st.0.seed.user_by_sub(&record.grant.sub) else {
        return invalid();
    };
    let body = claims::userinfo(user, &record.grant.scope, &record.grant.claims);
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(body),
    )
        .into_response()
}
