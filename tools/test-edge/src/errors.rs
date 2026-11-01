//! The test edge's own answers, in spec p1/08's error envelope with slice 10's codes and details
//! (spec p1/10 → Responses → Edge errors). No answer names an upstream or an internal address.

use axum::body::Body;
use axum::response::Response;
use http::{HeaderValue, Method, StatusCode, header};
use serde_json::json;

/// `WWW-Authenticate` when no usable token was sent (RFC 6750 §3).
pub const BEARER_CHALLENGE: &str = "Bearer";
/// `WWW-Authenticate` when a token was sent and refused.
pub const INVALID_TOKEN_CHALLENGE: &str = "Bearer error=\"invalid_token\"";

/// An error answer: `{"errors": [{"status", "code", "title", "detail"}]}`.
pub fn error(status: StatusCode, code: &str, detail: &str) -> Response {
    let body = json!({
        "errors": [{
            "status": status.as_str(),
            "code": code,
            "title": status.canonical_reason().unwrap_or_default(),
            "detail": detail,
        }]
    });
    let mut response = Response::new(Body::from(body.to_string()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

/// `404` `NOT_FOUND`: no route, `/internal/**` included.
pub fn not_found(method: &Method, path: &str) -> Response {
    error(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        &format!("No route for {method} {path}"),
    )
}

/// `404` `TENANT_NOT_FOUND`: an unknown or not routable slug.
pub fn tenant_not_found(slug: &str) -> Response {
    error(
        StatusCode::NOT_FOUND,
        "TENANT_NOT_FOUND",
        &format!("Tenant not found: {slug}"),
    )
}

/// `405` `METHOD_NOT_ALLOWED` (`TRACE`, `CONNECT`).
pub fn method_not_allowed(method: &Method) -> Response {
    error(
        StatusCode::METHOD_NOT_ALLOWED,
        "METHOD_NOT_ALLOWED",
        &format!("Method {method} is not allowed"),
    )
}

fn unauthorized(detail: &str, challenge: &'static str) -> Response {
    let mut response = error(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", detail);
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(challenge));
    response
}

/// `401`: a route that needs a caller got no `Authorization`.
pub fn missing_authorization() -> Response {
    unauthorized("Missing Authorization header", BEARER_CHALLENGE)
}

/// `401`: `Authorization` with a scheme other than `Bearer`.
pub fn wrong_scheme() -> Response {
    unauthorized(
        "Invalid Authorization header format. Expected 'Bearer <token>'",
        BEARER_CHALLENGE,
    )
}

/// `401`: a bearer token failed a check. One detail for every check, so a caller cannot probe
/// which one failed.
pub fn invalid_token() -> Response {
    unauthorized("Invalid or expired JWT token", INVALID_TOKEN_CHALLENGE)
}

/// `413` `PAYLOAD_TOO_LARGE`.
pub fn payload_too_large(limit: usize) -> Response {
    error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
        &format!("The request body is larger than {limit} bytes"),
    )
}

/// `503` `SERVICE_UNAVAILABLE`: the tenant list or the key set could not be read.
pub fn unavailable() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "The service is unavailable",
    )
}

/// `502` `UPSTREAM_UNAVAILABLE`: the upstream refused, reset or answered `101`.
pub fn upstream_unavailable() -> Response {
    error(
        StatusCode::BAD_GATEWAY,
        "UPSTREAM_UNAVAILABLE",
        "The service is unavailable",
    )
}

/// `504` `UPSTREAM_TIMEOUT`.
pub fn upstream_timeout() -> Response {
    error(
        StatusCode::GATEWAY_TIMEOUT,
        "UPSTREAM_TIMEOUT",
        "The service did not answer in time",
    )
}
