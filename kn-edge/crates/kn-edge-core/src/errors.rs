//! Edge errors (spec p1/10 → Responses → Edge errors): spec p1/08's envelope
//! `{"errors": [{"status", "code", "title", "detail", "meta": {"requestId", "path"}}]}`, `title`
//! the HTTP reason phrase, `Content-Type` `application/vnd.api+json` when `Accept` names it,
//! else `application/json`.
//!
//! The shared renderer of spec p1/10 Q11 is not in kn-sdk-rust yet, so the edge renders the
//! envelope here, with the same shape and media-type rule as kn-core.

use bytes::Bytes;
use http::header::{ACCEPT, ALLOW, CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER, WWW_AUTHENTICATE};
use http::{HeaderMap, HeaderValue, StatusCode};
use kn_routes::Method;
use serde_json::json;

use crate::pipeline::Reply;

/// The JSON:API media type.
pub const JSON_API: &str = "application/vnd.api+json";
/// The plain JSON media type.
pub const JSON: &str = "application/json";

/// The one detail of every access-token refusal (spec p1/10 → Access tokens).
pub const INVALID_JWT: &str = "Invalid or expired JWT token";

/// Every answer the edge writes itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EdgeError {
    /// `400 INVALID_PATH`: a target that is not origin-form, or a path that fails path hygiene.
    InvalidPath,
    /// `400 BAD_REQUEST`: a framing rule, or a `Connection` header that nominates an edge header.
    BadRequest,
    /// `401`: a `required` route without `Authorization`.
    MissingAuthorization,
    /// `401`: a scheme other than `Bearer`.
    BadAuthorizationScheme,
    /// `401`: any access-token check.
    InvalidJwt,
    /// `401`: a PAT (Phase 1 refuses every `klt_` token).
    InvalidToken,
    /// `401`: the principal is missing or not `ACTIVE`.
    UserNotActive,
    /// `403`: the route check denied by default; the route names this permission.
    InsufficientPermissions(String),
    /// `403`: a `forbid`, an evaluation error, or a request Cedar refused to build.
    AccessDenied,
    /// `403`: a disallowed CORS origin.
    InvalidCors,
    /// `404 TENANT_NOT_FOUND` for this slug.
    TenantNotFound(String),
    /// `404 NOT_FOUND`: no route for this method and path.
    NotFound {
        /// The request's method token.
        method: String,
        /// `meta.path`.
        path: String,
    },
    /// `405`: `TRACE`, a method outside the route grammar, or a matched pattern that does not
    /// list the method. `allow` is empty when no pattern matched.
    MethodNotAllowed {
        /// The request's method token.
        method: String,
        /// The methods of the matching patterns, for `Allow`.
        allow: Vec<Method>,
    },
    /// `413`: the body is over this many bytes.
    PayloadTooLarge(u64),
    /// `414`: the request target is longer than this many bytes.
    UriTooLong(u64),
    /// `431`: the header bytes are over this many bytes.
    HeadersTooLarge(u64),
    /// `502`: the upstream refused or reset before a response, or answered `101` on a route that
    /// denies upgrades.
    UpstreamUnavailable,
    /// `503`: not ready; a key, principal or settings call failed; no shell address; a stale
    /// revocation view (with `Retry-After`).
    ServiceUnavailable {
        /// `Retry-After`, in seconds.
        retry_after: Option<u32>,
    },
    /// `504`: an upstream timeout.
    UpstreamTimeout,
}

impl EdgeError {
    /// `503` without `Retry-After`.
    pub const UNAVAILABLE: EdgeError = EdgeError::ServiceUnavailable { retry_after: None };

    /// The HTTP status.
    pub fn status(&self) -> StatusCode {
        match self {
            EdgeError::InvalidPath | EdgeError::BadRequest => StatusCode::BAD_REQUEST,
            EdgeError::MissingAuthorization
            | EdgeError::BadAuthorizationScheme
            | EdgeError::InvalidJwt
            | EdgeError::InvalidToken
            | EdgeError::UserNotActive => StatusCode::UNAUTHORIZED,
            EdgeError::InsufficientPermissions(_) | EdgeError::AccessDenied | EdgeError::InvalidCors => {
                StatusCode::FORBIDDEN
            }
            EdgeError::TenantNotFound(_) | EdgeError::NotFound { .. } => StatusCode::NOT_FOUND,
            EdgeError::MethodNotAllowed { .. } => StatusCode::METHOD_NOT_ALLOWED,
            EdgeError::PayloadTooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            EdgeError::UriTooLong(_) => StatusCode::URI_TOO_LONG,
            EdgeError::HeadersTooLarge(_) => StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            EdgeError::UpstreamUnavailable => StatusCode::BAD_GATEWAY,
            EdgeError::ServiceUnavailable { .. } => StatusCode::SERVICE_UNAVAILABLE,
            EdgeError::UpstreamTimeout => StatusCode::GATEWAY_TIMEOUT,
        }
    }

    /// The `code` (kn-protocol `errors.yaml`).
    pub fn code(&self) -> &'static str {
        match self {
            EdgeError::InvalidPath => "INVALID_PATH",
            EdgeError::BadRequest => "BAD_REQUEST",
            EdgeError::MissingAuthorization
            | EdgeError::BadAuthorizationScheme
            | EdgeError::InvalidJwt
            | EdgeError::InvalidToken
            | EdgeError::UserNotActive => "UNAUTHORIZED",
            EdgeError::InsufficientPermissions(_) | EdgeError::AccessDenied | EdgeError::InvalidCors => "FORBIDDEN",
            EdgeError::TenantNotFound(_) => "TENANT_NOT_FOUND",
            EdgeError::NotFound { .. } => "NOT_FOUND",
            EdgeError::MethodNotAllowed { .. } => "METHOD_NOT_ALLOWED",
            EdgeError::PayloadTooLarge(_) => "PAYLOAD_TOO_LARGE",
            EdgeError::UriTooLong(_) => "URI_TOO_LONG",
            EdgeError::HeadersTooLarge(_) => "REQUEST_HEADERS_TOO_LARGE",
            EdgeError::UpstreamUnavailable => "UPSTREAM_UNAVAILABLE",
            EdgeError::ServiceUnavailable { .. } => "SERVICE_UNAVAILABLE",
            EdgeError::UpstreamTimeout => "UPSTREAM_TIMEOUT",
        }
    }

    /// The `detail`; never names an upstream, a host or an internal address.
    pub fn detail(&self) -> String {
        match self {
            EdgeError::InvalidPath => "The request path is not in canonical form".into(),
            EdgeError::BadRequest => "The request is malformed".into(),
            EdgeError::MissingAuthorization => "Missing Authorization header".into(),
            EdgeError::BadAuthorizationScheme => {
                "Invalid Authorization header format. Expected 'Bearer <token>'".into()
            }
            EdgeError::InvalidJwt => INVALID_JWT.into(),
            EdgeError::InvalidToken => "Invalid or expired token".into(),
            EdgeError::UserNotActive => "User is not active".into(),
            EdgeError::InsufficientPermissions(permission) => {
                format!("Insufficient permissions: {permission} required")
            }
            EdgeError::AccessDenied => "Access denied".into(),
            EdgeError::InvalidCors => "Invalid CORS request".into(),
            EdgeError::TenantNotFound(slug) => format!("Tenant not found: {slug}"),
            EdgeError::NotFound { method, path } => format!("No route for {method} {path}"),
            EdgeError::MethodNotAllowed { method, .. } => format!("Method {method} is not allowed"),
            EdgeError::PayloadTooLarge(limit) => format!("The request body is larger than {limit} bytes"),
            EdgeError::UriTooLong(limit) => format!("The request target is longer than {limit} bytes"),
            EdgeError::HeadersTooLarge(limit) => format!("The request headers are larger than {limit} bytes"),
            EdgeError::UpstreamUnavailable | EdgeError::ServiceUnavailable { .. } => {
                "The service is unavailable".into()
            }
            EdgeError::UpstreamTimeout => "The service did not answer in time".into(),
        }
    }

    /// `true` for a `401` that refused a token the client sent (`error="invalid_token"`).
    fn token_was_sent(&self) -> bool {
        matches!(
            self,
            EdgeError::InvalidJwt | EdgeError::InvalidToken | EdgeError::UserNotActive
        )
    }

    /// The connection closes after this answer: a framing refusal, or a body over the limit
    /// (spec p1/10 → Limits).
    pub fn closes_connection(&self) -> bool {
        matches!(self, EdgeError::BadRequest | EdgeError::PayloadTooLarge(_))
    }

    /// The answer to an access-token refusal: `503` for a key outage, else the one `401`.
    pub fn from_refusal(refusal: crate::jwt::Refusal) -> Self {
        match refusal {
            crate::jwt::Refusal::KeysUnavailable => EdgeError::UNAVAILABLE,
            _ => EdgeError::InvalidJwt,
        }
    }
}

/// `true` when `Accept` names `application/vnd.api+json` (spec p1/08 R35).
pub fn wants_json_api(headers: &HeaderMap) -> bool {
    headers.get_all(ACCEPT).iter().any(|value| {
        value.to_str().is_ok_and(|v| {
            v.split(',').any(|item| {
                item.split(';')
                    .next()
                    .is_some_and(|media| media.trim().eq_ignore_ascii_case(JSON_API))
            })
        })
    })
}

/// The envelope of `error`, before the response headers of step 14. `path` is `meta.path`.
pub fn render(error: &EdgeError, request_id: &str, path: &str, json_api: bool) -> Reply {
    let status = error.status();
    let body = json!({
        "errors": [{
            "status": status.as_str(),
            "code": error.code(),
            "title": status.canonical_reason().unwrap_or("Error"),
            "detail": error.detail(),
            "meta": { "requestId": request_id, "path": path },
        }]
    });
    let body = Bytes::from(serde_json::to_vec(&body).unwrap_or_default());
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static(if json_api { JSON_API } else { JSON }),
    );
    headers.insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
    if status == StatusCode::UNAUTHORIZED {
        let value = if error.token_was_sent() {
            "Bearer error=\"invalid_token\""
        } else {
            "Bearer"
        };
        headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static(value));
    }
    if let EdgeError::MethodNotAllowed { allow, .. } = error
        && !allow.is_empty()
    {
        let list: Vec<&str> = allow.iter().map(|m| m.as_str()).collect();
        if let Ok(value) = HeaderValue::from_str(&list.join(", ")) {
            headers.insert(ALLOW, value);
        }
    }
    if let EdgeError::ServiceUnavailable {
        retry_after: Some(seconds),
    } = error
    {
        headers.insert(RETRY_AFTER, HeaderValue::from(*seconds));
    }
    Reply {
        status,
        headers,
        body,
        close: error.closes_connection(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn body(reply: &Reply) -> serde_json::Value {
        serde_json::from_slice(&reply.body).unwrap()
    }

    #[test]
    fn envelope_has_status_code_title_detail_and_meta() {
        let reply = render(&EdgeError::MissingAuthorization, "rid", "/api/users", false);
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            body(&reply),
            json!({"errors": [{
                "status": "401",
                "code": "UNAUTHORIZED",
                "title": "Unauthorized",
                "detail": "Missing Authorization header",
                "meta": {"requestId": "rid", "path": "/api/users"},
            }]})
        );
        assert_eq!(reply.headers[CONTENT_TYPE], JSON);
        assert_eq!(reply.headers[WWW_AUTHENTICATE], "Bearer");
        assert!(!reply.close);
    }

    #[test]
    fn json_api_when_accept_names_it() {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("text/html, Application/Vnd.Api+Json; q=0.9"),
        );
        assert!(wants_json_api(&headers));
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        assert!(!wants_json_api(&headers));
        let reply = render(&EdgeError::InvalidPath, "rid", "/x", true);
        assert_eq!(reply.headers[CONTENT_TYPE], JSON_API);
    }

    #[test]
    fn invalid_token_gets_the_error_parameter() {
        let reply = render(&EdgeError::InvalidJwt, "rid", "/api", false);
        assert_eq!(reply.headers[WWW_AUTHENTICATE], "Bearer error=\"invalid_token\"");
        let reply = render(&EdgeError::AccessDenied, "rid", "/api", false);
        assert!(reply.headers.get(WWW_AUTHENTICATE).is_none());
    }

    #[test]
    fn every_row_of_the_table_has_its_code_and_title() {
        let rows = [
            (EdgeError::BadRequest, 400, "BAD_REQUEST", "Bad Request"),
            (
                EdgeError::HeadersTooLarge(16384),
                431,
                "REQUEST_HEADERS_TOO_LARGE",
                "Request Header Fields Too Large",
            ),
            (
                EdgeError::PayloadTooLarge(10),
                413,
                "PAYLOAD_TOO_LARGE",
                "Payload Too Large",
            ),
            (EdgeError::UriTooLong(4096), 414, "URI_TOO_LONG", "URI Too Long"),
            (
                EdgeError::UpstreamUnavailable,
                502,
                "UPSTREAM_UNAVAILABLE",
                "Bad Gateway",
            ),
            (EdgeError::UpstreamTimeout, 504, "UPSTREAM_TIMEOUT", "Gateway Timeout"),
            (
                EdgeError::TenantNotFound("acme".into()),
                404,
                "TENANT_NOT_FOUND",
                "Not Found",
            ),
        ];
        for (error, status, code, title) in rows {
            let reply = render(&error, "rid", "/", false);
            let b = body(&reply);
            assert_eq!(reply.status.as_u16(), status);
            assert_eq!(b["errors"][0]["code"], code);
            assert_eq!(b["errors"][0]["title"], title);
            assert!(!b["errors"][0]["detail"].as_str().unwrap().is_empty());
        }
        assert!(render(&EdgeError::BadRequest, "rid", "/", false).close);
        assert!(render(&EdgeError::PayloadTooLarge(10), "rid", "/", false).close);
        assert!(!render(&EdgeError::UpstreamTimeout, "rid", "/", false).close);
    }

    #[test]
    fn method_not_allowed_lists_allow_and_unavailable_may_retry() {
        let reply = render(
            &EdgeError::MethodNotAllowed {
                method: "POST".into(),
                allow: vec![Method::Get, Method::Head],
            },
            "rid",
            "/x",
            false,
        );
        assert_eq!(reply.headers[ALLOW], "GET, HEAD");
        assert_eq!(body(&reply)["errors"][0]["detail"], "Method POST is not allowed");
        let reply = render(
            &EdgeError::ServiceUnavailable { retry_after: Some(1) },
            "rid",
            "/x",
            false,
        );
        assert_eq!(reply.headers[RETRY_AFTER], "1");
    }
}
