//! Edge errors (spec p1/10 → Responses → Edge errors; spec p2/40 A24): a JSON:API 1.1 error
//! document `{"jsonapi": {"version": "1.1"}, "errors": [{"status", "code", "title", "detail",
//! "meta": {"requestId", "path"}}]}`, `title` the HTTP reason phrase, rendered by kn-sdk-rust's
//! `kn-jsonapi` (the one renderer of error documents, shared with kn-core and kn-identity).
//!
//! `Content-Type` is `application/vnd.api+json` on an API path (`/api/**`, `/{slug}/api/**`),
//! on an answer whose path is unknown, and wherever `Accept` names it, whatever else `Accept`
//! says; elsewhere (shell pages) it stays `application/json`.
use http::header::{ACCEPT, ALLOW, CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER, SEC_WEBSOCKET_VERSION, WWW_AUTHENTICATE};
use http::{HeaderMap, HeaderValue, StatusCode};
use kn_jsonapi::{ErrorMeta, ErrorObject};
use kn_routes::Method;

use crate::pipeline::Reply;

/// The JSON:API media type.
pub const JSON_API: &str = kn_jsonapi::MEDIA_TYPE;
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
    /// `400 BAD_REQUEST` on a `ws` route: not a valid WebSocket upgrade (kn-dev spec p2/02 E7).
    /// `version` adds `Sec-WebSocket-Version: 13` (the version was missing or not 13).
    UpgradeRequired {
        /// The refusal was the version.
        version: bool,
    },
    /// `401`: a `required` route without `Authorization`.
    MissingAuthorization,
    /// `401`: a scheme other than `Bearer`.
    BadAuthorizationScheme,
    /// `401`: any access-token check.
    InvalidJwt,
    /// `401`: a PAT of another shape, unknown in the URL's tenant, or revoked in core (kn-dev
    /// spec p2/01 → Edge).
    InvalidToken,
    /// `401`: a PAT with a revocation marker.
    TokenRevoked,
    /// `401`: a PAT past its `expiresAt`.
    TokenExpired,
    /// `401`: the principal is missing or not `ACTIVE`.
    UserNotActive,
    /// `403`: the route check denied by default; the route names this permission.
    InsufficientPermissions(String),
    /// `403`: an evaluation error or a request Cedar refused to build, on a usable snapshot.
    AccessDenied,
    /// `403 FORBIDDEN`: the route check decided against the principal with no permission to name
    /// (a `forbid` policy, or a default deny on a route without a permission). It answers as
    /// [`EdgeError::AccessDenied`], which stays for a check that could not decide; this variant
    /// is an `access.denied` audit event (spec p2/11). It holds the policy set's fingerprint.
    PolicyDenied(String),
    /// `403`: a disallowed CORS origin.
    InvalidCors,
    /// `403 ORG_NODE_NOT_ENFORCED` (kn-dev spec p9/02 R28, p9/04 R11): a credential bound to a
    /// non-root org node, on an operation [`crate::tree_guard`]'s table keeps at the root
    /// (`root-only`, or no entry). Not a
    /// route-check decision: never an `access.denied` event, never confirmed against core.
    OrgNodeNotEnforced,
    /// `403 IMPERSONATION_READ_ONLY` (kn-dev spec p10/14 R46): a write on a `read-only`
    /// impersonation token. Not a route-check decision: never an `access.denied` event.
    ImpersonationReadOnly,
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
    /// `421 MISDIRECTED_REQUEST` (kn-dev spec p9/10 R22): a custom host on the public listener
    /// while the TLS listener serves custom hosts, a `Host` other than the connection's SNI, or a
    /// host that left the registry on an open TLS connection.
    MisdirectedRequest,
    /// `431`: the header bytes are over this many bytes.
    HeadersTooLarge(u64),
    /// `502`: the upstream refused or reset before a response, or answered `101` on a route that
    /// denies upgrades.
    UpstreamUnavailable,
    /// `503 SERVICE_UNAVAILABLE` with `Retry-After: 1`: the route check could not decide because
    /// the tenant's policy snapshot or the platform set is not usable now (a refresh pending, a
    /// resynchronization, a disconnected transport, a tenant not loaded yet; kn-dev spec p2/14 →
    /// Convergence window). Never an allow and never an `access.denied` event: it answers as
    /// [`EdgeError::ServiceUnavailable`], and the pipeline waits and decides again on it.
    PolicyUnavailable,
    /// `503`: not ready; a key, principal or settings call failed; no shell address; a stale
    /// revocation view (with `Retry-After`).
    ServiceUnavailable {
        /// `Retry-After`, in seconds.
        retry_after: Option<u32>,
    },
    /// `429 RATE_LIMIT_EXCEEDED` with `Retry-After: 1`: a spent guest budget, or the guest
    /// concurrency cap (kn-dev spec p2/25, spec 18's answer).
    RateLimitExceeded,
    /// `429 RATE_LIMIT_EXCEEDED` from a finite budget (kn-dev spec p2/18, Admission item 8): the
    /// denying key's burst, `Remaining: 0` and a rounded-up wait. A budget of zero has no wait.
    RateLimited(crate::admission::Denial),
    /// `503 RATE_LIMIT_UNAVAILABLE` with `Retry-After: 1`: a guest budget is unknown, or no
    /// ledger could debit it (kn-dev spec p2/25, spec 18's answer).
    RateLimitUnavailable,
    /// `504`: an upstream timeout.
    UpstreamTimeout,
}

impl EdgeError {
    /// `503` without `Retry-After`.
    pub const UNAVAILABLE: EdgeError = EdgeError::ServiceUnavailable { retry_after: None };

    /// The HTTP status.
    pub fn status(&self) -> StatusCode {
        match self {
            EdgeError::InvalidPath | EdgeError::BadRequest | EdgeError::UpgradeRequired { .. } => {
                StatusCode::BAD_REQUEST
            }
            EdgeError::MissingAuthorization
            | EdgeError::BadAuthorizationScheme
            | EdgeError::InvalidJwt
            | EdgeError::InvalidToken
            | EdgeError::TokenRevoked
            | EdgeError::TokenExpired
            | EdgeError::UserNotActive => StatusCode::UNAUTHORIZED,
            EdgeError::InsufficientPermissions(_)
            | EdgeError::AccessDenied
            | EdgeError::PolicyDenied(_)
            | EdgeError::InvalidCors
            | EdgeError::OrgNodeNotEnforced
            | EdgeError::ImpersonationReadOnly => StatusCode::FORBIDDEN,
            EdgeError::TenantNotFound(_) | EdgeError::NotFound { .. } => StatusCode::NOT_FOUND,
            EdgeError::MethodNotAllowed { .. } => StatusCode::METHOD_NOT_ALLOWED,
            EdgeError::PayloadTooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            EdgeError::UriTooLong(_) => StatusCode::URI_TOO_LONG,
            EdgeError::MisdirectedRequest => StatusCode::MISDIRECTED_REQUEST,
            EdgeError::HeadersTooLarge(_) => StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            EdgeError::UpstreamUnavailable => StatusCode::BAD_GATEWAY,
            EdgeError::RateLimitExceeded | EdgeError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            EdgeError::PolicyUnavailable | EdgeError::ServiceUnavailable { .. } | EdgeError::RateLimitUnavailable => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            EdgeError::UpstreamTimeout => StatusCode::GATEWAY_TIMEOUT,
        }
    }

    /// The `code` (kn-protocol `errors.yaml`).
    pub fn code(&self) -> &'static str {
        match self {
            EdgeError::InvalidPath => "INVALID_PATH",
            EdgeError::BadRequest | EdgeError::UpgradeRequired { .. } => "BAD_REQUEST",
            EdgeError::MissingAuthorization
            | EdgeError::BadAuthorizationScheme
            | EdgeError::InvalidJwt
            | EdgeError::InvalidToken
            | EdgeError::TokenRevoked
            | EdgeError::TokenExpired
            | EdgeError::UserNotActive => "UNAUTHORIZED",
            EdgeError::InsufficientPermissions(_)
            | EdgeError::AccessDenied
            | EdgeError::PolicyDenied(_)
            | EdgeError::InvalidCors => "FORBIDDEN",
            EdgeError::OrgNodeNotEnforced => "ORG_NODE_NOT_ENFORCED",
            EdgeError::ImpersonationReadOnly => "IMPERSONATION_READ_ONLY",
            EdgeError::TenantNotFound(_) => "TENANT_NOT_FOUND",
            EdgeError::NotFound { .. } => "NOT_FOUND",
            EdgeError::MethodNotAllowed { .. } => "METHOD_NOT_ALLOWED",
            EdgeError::PayloadTooLarge(_) => "PAYLOAD_TOO_LARGE",
            EdgeError::UriTooLong(_) => "URI_TOO_LONG",
            EdgeError::MisdirectedRequest => "MISDIRECTED_REQUEST",
            EdgeError::HeadersTooLarge(_) => "REQUEST_HEADERS_TOO_LARGE",
            EdgeError::UpstreamUnavailable => "UPSTREAM_UNAVAILABLE",
            EdgeError::PolicyUnavailable | EdgeError::ServiceUnavailable { .. } => "SERVICE_UNAVAILABLE",
            EdgeError::RateLimitExceeded | EdgeError::RateLimited(_) => "RATE_LIMIT_EXCEEDED",
            EdgeError::RateLimitUnavailable => "RATE_LIMIT_UNAVAILABLE",
            EdgeError::UpstreamTimeout => "UPSTREAM_TIMEOUT",
        }
    }

    /// The `detail`; never names an upstream, a host or an internal address.
    pub fn detail(&self) -> String {
        match self {
            EdgeError::InvalidPath => "The request path is not in canonical form".into(),
            EdgeError::BadRequest => "The request is malformed".into(),
            EdgeError::UpgradeRequired { .. } => "WebSocket upgrade required".into(),
            EdgeError::MissingAuthorization => "Missing Authorization header".into(),
            EdgeError::BadAuthorizationScheme => {
                "Invalid Authorization header format. Expected 'Bearer <token>'".into()
            }
            EdgeError::InvalidJwt => INVALID_JWT.into(),
            EdgeError::InvalidToken => "Invalid or expired token".into(),
            EdgeError::TokenRevoked => "Token has been revoked".into(),
            EdgeError::TokenExpired => "Token has expired".into(),
            EdgeError::UserNotActive => "User is not active".into(),
            EdgeError::InsufficientPermissions(permission) => {
                format!("Insufficient permissions: {permission} required")
            }
            EdgeError::AccessDenied | EdgeError::PolicyDenied(_) => "Access denied".into(),
            EdgeError::InvalidCors => "Invalid CORS request".into(),
            EdgeError::OrgNodeNotEnforced => {
                "This route is not available at the org node your sign-in is bound to".into()
            }
            EdgeError::ImpersonationReadOnly => "This support session can only read".into(),
            EdgeError::TenantNotFound(slug) => format!("Tenant not found: {slug}"),
            EdgeError::NotFound { method, path } => format!("No route for {method} {path}"),
            EdgeError::MethodNotAllowed { method, .. } => format!("Method {method} is not allowed"),
            EdgeError::PayloadTooLarge(limit) => format!("The request body is larger than {limit} bytes"),
            EdgeError::UriTooLong(limit) => format!("The request target is longer than {limit} bytes"),
            EdgeError::MisdirectedRequest => "This connection does not serve the requested host".into(),
            EdgeError::HeadersTooLarge(limit) => format!("The request headers are larger than {limit} bytes"),
            EdgeError::UpstreamUnavailable
            | EdgeError::PolicyUnavailable
            | EdgeError::ServiceUnavailable { .. }
            | EdgeError::RateLimitUnavailable => "The service is unavailable".into(),
            EdgeError::RateLimitExceeded | EdgeError::RateLimited(_) => "Too many requests".into(),
            EdgeError::UpstreamTimeout => "The service did not answer in time".into(),
        }
    }

    /// `true` for a `401` that refused a token the client sent (`error="invalid_token"`).
    fn token_was_sent(&self) -> bool {
        matches!(
            self,
            EdgeError::InvalidJwt
                | EdgeError::InvalidToken
                | EdgeError::TokenRevoked
                | EdgeError::TokenExpired
                | EdgeError::UserNotActive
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

/// `true` when the request target's path is an API path: its first segment is `api` (the
/// tenantless `/api/**`), or its second is (`/{slug}/api/**`), or its second is `modules` (a
/// tenant's module routes, `/{slug}/modules/**`, kn-dev spec p4/06 C10). An absolute-form target is read
/// by its path. The query is ignored.
pub fn is_api_target(target: &[u8]) -> bool {
    let target = target.split(|b| *b == b'?').next().unwrap_or_default();
    let path = match target.windows(3).position(|w| w == b"://") {
        Some(at) if target.first() != Some(&b'/') => {
            let rest = &target[at + 3..];
            match rest.iter().position(|b| *b == b'/') {
                Some(slash) => &rest[slash..],
                None => return false,
            }
        }
        _ => target,
    };
    let mut segments = path.split(|b| *b == b'/').skip(1);
    let first = segments.next();
    let second = segments.next();
    first == Some(b"api".as_slice()) || second == Some(b"api".as_slice()) || second == Some(b"modules".as_slice())
}

/// `true` when the edge answers `application/vnd.api+json` (spec p2/40 A24): an API path or an
/// unknown target (`None`, a head Pingora could not parse) always; any other path only when
/// `Accept` names JSON:API.
pub fn answers_json_api(target: Option<&[u8]>, headers: Option<&HeaderMap>) -> bool {
    target.is_none_or(is_api_target) || headers.is_some_and(wants_json_api)
}

/// The error document of `error`, before the response headers of step 14. `path` is
/// `meta.path`; `json_api` is [`answers_json_api`]'s answer (`false` answers `application/json`
/// with the same document).
pub fn render(error: &EdgeError, request_id: &str, path: &str, json_api: bool) -> Reply {
    let status = error.status();
    let mut object = ErrorObject::new(status, error.code(), error.detail());
    // Kn-dev spec p10/15 R17: a per-app denial names its budget, so the app tells it from the
    // tenant's and the member's.
    if let EdgeError::RateLimited(denial) = error
        && denial.key == kn_rate::wire::LimitingKey::App
    {
        object = object.with_meta("budget", serde_json::json!("app"));
    }
    let meta = ErrorMeta {
        request_id: Some(request_id),
        path: Some(path),
    };
    let (status, mut headers, body) = kn_jsonapi::errors(status, &[object], &meta).into_parts();
    if !json_api {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON));
    }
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
    if let EdgeError::UpgradeRequired { version: true } = error {
        headers.insert(SEC_WEBSOCKET_VERSION, HeaderValue::from_static("13"));
    }
    if let EdgeError::ServiceUnavailable {
        retry_after: Some(seconds),
    } = error
    {
        headers.insert(RETRY_AFTER, HeaderValue::from(*seconds));
    }
    if matches!(
        error,
        EdgeError::PolicyUnavailable | EdgeError::RateLimitExceeded | EdgeError::RateLimitUnavailable
    ) {
        headers.insert(RETRY_AFTER, HeaderValue::from(1));
    }
    if let EdgeError::RateLimited(denial) = error {
        crate::admission::denial_headers(denial, jiff::Timestamp::now().as_second(), &mut headers);
    }
    Reply {
        status,
        headers,
        body,
        close: error.closes_connection(),
        stamp: Box::default(),
    }
}

/// Names a resource route's metadata in a `401`'s challenge (kn-dev spec p8/07 C4):
/// `WWW-Authenticate: Bearer resource_metadata="<url>"`, plus `error="invalid_token"` when a token
/// was sent (the edge's rule of [`render`]). Any other status, and a URL that cannot be a quoted
/// header value, leave the reply as it is.
pub fn name_resource_metadata(reply: &mut Reply, error: &EdgeError, metadata_url: &str) {
    if reply.status != StatusCode::UNAUTHORIZED || metadata_url.contains(['"', '\\']) {
        return;
    }
    let value = if error.token_was_sent() {
        format!("Bearer error=\"invalid_token\", resource_metadata=\"{metadata_url}\"")
    } else {
        format!("Bearer resource_metadata=\"{metadata_url}\"")
    };
    if let Ok(value) = HeaderValue::from_str(&value) {
        reply.headers.insert(WWW_AUTHENTICATE, value);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    /// Kn-dev spec p10/15 R17: an app's own denial names its budget; the tenant's does not.
    #[test]
    fn an_app_denial_names_its_budget() {
        use crate::admission::Denial;
        use kn_rate::wire::LimitingKey;
        let denial = |key| {
            let error = EdgeError::RateLimited(Denial {
                key,
                burst: 10,
                retry_after_ms: Some(1500),
            });
            let reply = render(&error, "req-1", "/api/x", true);
            serde_json::from_slice::<serde_json::Value>(&reply.body).unwrap()
        };
        let app = denial(LimitingKey::App);
        assert_eq!(app["errors"][0]["code"], "RATE_LIMIT_EXCEEDED");
        assert_eq!(app["errors"][0]["meta"]["budget"], "app");
        assert!(denial(LimitingKey::Tenant)["errors"][0]["meta"].get("budget").is_none());
    }

    use super::*;

    fn body(reply: &Reply) -> serde_json::Value {
        serde_json::from_slice(&reply.body).unwrap()
    }

    #[test]
    fn envelope_has_status_code_title_detail_and_meta() {
        let reply = render(&EdgeError::MissingAuthorization, "rid", "/api/users", true);
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            body(&reply),
            json!({"jsonapi": {"version": "1.1"}, "errors": [{
                "status": "401",
                "code": "UNAUTHORIZED",
                "title": "Unauthorized",
                "detail": "Missing Authorization header",
                "meta": {"requestId": "rid", "path": "/api/users"},
            }]})
        );
        assert_eq!(reply.headers[CONTENT_TYPE], JSON_API);
        assert_eq!(reply.headers[CONTENT_LENGTH], reply.body.len().to_string().as_str());
        assert_eq!(reply.headers[WWW_AUTHENTICATE], "Bearer");
        assert!(!reply.close);
    }

    /// Kn-dev spec p8/07 C4: a `401` on a resource route names its metadata, with
    /// `error="invalid_token"` when a token was sent; on a route that is not a resource the
    /// challenge is unchanged, and no other status gains one. Through the pipeline: a request
    /// without a token, one with a bad or expired token, and a `401` elsewhere.
    #[tokio::test]
    async fn resource_route_challenge_names_metadata() {
        use crate::pipeline::{Decision, Phase};
        use crate::testing;

        let url = "https://app.example.test/.well-known/oauth-protected-resource/acme/modules/kn-mcp";
        let mut missing = render(&EdgeError::MissingAuthorization, "rid", "/", true);
        name_resource_metadata(&mut missing, &EdgeError::MissingAuthorization, url);
        assert_eq!(
            missing.headers[WWW_AUTHENTICATE],
            format!("Bearer resource_metadata=\"{url}\"").as_str()
        );
        let mut bad = render(&EdgeError::InvalidJwt, "rid", "/", true);
        name_resource_metadata(&mut bad, &EdgeError::InvalidJwt, url);
        assert_eq!(
            bad.headers[WWW_AUTHENTICATE],
            format!("Bearer error=\"invalid_token\", resource_metadata=\"{url}\"").as_str()
        );
        let mut forbidden = render(&EdgeError::AccessDenied, "rid", "/", true);
        name_resource_metadata(&mut forbidden, &EdgeError::AccessDenied, url);
        assert!(forbidden.headers.get(WWW_AUTHENTICATE).is_none());

        let builder = testing::EdgeBuilder::new();
        let edge = testing::resource_edge(&builder).await;
        let answer = |decision: Decision| match decision {
            Decision::Reply(reply) => reply,
            other => panic!("not a reply: {other:?}"),
        };
        let anonymous = answer(
            edge.decide(&testing::head("POST", "/acme/modules/kn-mcp", &[]), Phase::Ready)
                .await,
        );
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            anonymous.headers[WWW_AUTHENTICATE],
            format!("Bearer resource_metadata=\"{url}\"").as_str()
        );
        let expired = builder.token_with(|claims| {
            claims["iat"] = json!(jiff::Timestamp::now().as_second() - 1200);
            claims["exp"] = json!(jiff::Timestamp::now().as_second() - 600);
        });
        for token in [expired.as_str(), "not-a-token"] {
            let refused = answer(
                edge.decide(
                    &testing::head(
                        "POST",
                        "/acme/modules/kn-mcp",
                        &[("authorization", &format!("Bearer {token}"))],
                    ),
                    Phase::Ready,
                )
                .await,
            );
            assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
            assert_eq!(
                refused.headers[WWW_AUTHENTICATE],
                format!("Bearer error=\"invalid_token\", resource_metadata=\"{url}\"").as_str()
            );
        }
        // Another route's `401` is unchanged: a module route without the flag, and the API.
        for path in ["/acme/modules/acc-x/plans", "/acme/api/users"] {
            let other = answer(edge.decide(&testing::head("GET", path, &[]), Phase::Ready).await);
            assert_eq!(other.status, StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(other.headers[WWW_AUTHENTICATE], "Bearer", "{path}");
        }
    }

    /// Off API paths (shell pages) the media type follows `Accept`; the document is the same.
    #[test]
    fn off_api_paths_json_api_only_when_accept_names_it() {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("text/html, Application/Vnd.Api+Json; q=0.9"),
        );
        assert!(wants_json_api(&headers));
        assert!(answers_json_api(Some(b"/acme/records"), Some(&headers)));
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        assert!(!wants_json_api(&headers));
        assert!(!answers_json_api(Some(b"/acme/records"), Some(&headers)));
        assert!(!answers_json_api(Some(b"/"), None));
        let reply = render(&EdgeError::UpstreamUnavailable, "rid", "/acme/records", false);
        assert_eq!(reply.headers[CONTENT_TYPE], JSON);
        assert_eq!(body(&reply)["jsonapi"]["version"], "1.1");
    }

    #[test]
    fn api_targets() {
        for target in [
            "/api",
            "/api/users",
            "/acme/api",
            "/acme/api/users/1?include=x",
            "http://other.example.test/acme/api/users?q=1",
        ] {
            assert!(is_api_target(target.as_bytes()), "{target}");
        }
        for target in [
            "/",
            "",
            "/acme",
            "/acme/records/api",
            "/acme/apis",
            "/apis/x",
            "/ui/shell/app.js",
            "/acme?x=/api",
            "http://other.example.test",
            "*",
        ] {
            assert!(!is_api_target(target.as_bytes()), "{target}");
        }
        // An unknown target (a head Pingora could not parse) answers JSON:API.
        assert!(answers_json_api(None, None));
    }

    /// Spec p2/40 A24: every refusal on an API path, and the tenantless `/api/**` handler's
    /// `404`, is a JSON:API 1.1 document with its media type, whatever `Accept` says.
    #[test]
    fn always_json_api() {
        let refusals = [
            EdgeError::InvalidPath,
            EdgeError::BadRequest,
            EdgeError::MissingAuthorization,
            EdgeError::BadAuthorizationScheme,
            EdgeError::InvalidJwt,
            EdgeError::InvalidToken,
            EdgeError::TokenRevoked,
            EdgeError::TokenExpired,
            EdgeError::UserNotActive,
            EdgeError::InsufficientPermissions("users:read".into()),
            EdgeError::AccessDenied,
            EdgeError::PolicyDenied("platform:1".into()),
            EdgeError::InvalidCors,
            EdgeError::OrgNodeNotEnforced,
            EdgeError::ImpersonationReadOnly,
            EdgeError::TenantNotFound("acme".into()),
            EdgeError::NotFound {
                method: "GET".into(),
                path: "/api/users".into(),
            },
            EdgeError::MethodNotAllowed {
                method: "PATCH".into(),
                allow: vec![Method::Get],
            },
            EdgeError::PayloadTooLarge(10),
            EdgeError::UriTooLong(4096),
            EdgeError::MisdirectedRequest,
            EdgeError::HeadersTooLarge(16384),
            EdgeError::UpstreamUnavailable,
            EdgeError::UNAVAILABLE,
            EdgeError::ServiceUnavailable { retry_after: Some(1) },
            EdgeError::PolicyUnavailable,
            EdgeError::RateLimitExceeded,
            EdgeError::RateLimitUnavailable,
            EdgeError::UpstreamTimeout,
        ];
        let accepts = [None, Some("application/json"), Some("*/*"), Some(JSON_API)];
        for path in ["/acme/api/users", "/api/users"] {
            for accept in accepts {
                let mut headers = HeaderMap::new();
                if let Some(accept) = accept {
                    headers.insert(ACCEPT, HeaderValue::from_static(accept));
                }
                let json_api = answers_json_api(Some(path.as_bytes()), Some(&headers));
                assert!(json_api, "{path} {accept:?}");
                for error in &refusals {
                    let reply = render(error, "rid", path, json_api);
                    assert_eq!(reply.headers[CONTENT_TYPE], JSON_API, "{error:?} {accept:?}");
                    let b = body(&reply);
                    assert_eq!(b["jsonapi"], json!({"version": "1.1"}), "{error:?}");
                    let object = &b["errors"][0];
                    assert_eq!(object["status"], reply.status.as_str());
                    assert_eq!(object["code"], error.code());
                    assert_eq!(object["detail"], error.detail());
                    assert_eq!(object["meta"], json!({"requestId": "rid", "path": path}));
                    assert_eq!(b.as_object().unwrap().len(), 2, "only jsonapi and errors");
                }
            }
        }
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
                EdgeError::MisdirectedRequest,
                421,
                "MISDIRECTED_REQUEST",
                "Misdirected Request",
            ),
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

    /// Spec p2/14 → Convergence window: a route check that could not decide answers what any
    /// retryable outage answers, never the `403` of a decision.
    #[test]
    fn an_undecided_route_check_is_503_with_retry_after() {
        let reply = render(&EdgeError::PolicyUnavailable, "rid", "/acme/api/users", true);
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(reply.headers[RETRY_AFTER], "1");
        let b = body(&reply);
        assert_eq!(b["errors"][0]["code"], "SERVICE_UNAVAILABLE");
        assert_eq!(b["errors"][0]["detail"], "The service is unavailable");
        assert!(!reply.close);
    }
}
