//! The internal listener (spec p1/09a → Internal calls; spec 10 X8) on `KN_IDENTITY_INTERNAL_PORT`,
//! which only platform services reach, each route behind `KN_INTERNAL_TOKEN` compared in constant
//! time:
//!
//! - `GET /internal/jwks` (the edge): the public key set with `Cache-Control: no-store`.
//! - `POST /internal/oauth2/token` (core; kn-dev spec p4/02 C19): the service-token grant,
//!   [`crate::service_token`].
//! - `POST /modules/kn-identity/jobs/authorization.retention` (core's job engine; kn-dev spec
//!   p5/08 C24): kn-identity's native job, signed with core's `module-call` ring instead of the
//!   internal token ([`crate::retention`]).
//!
//! The internal listener serves only `/internal/**` and `/modules/kn-identity/**`, and the public
//! listener serves none of it, so the edge's refusal to route `/internal/**` is not the only
//! guard. In the all-in-one binary the routes join the process's one listener, where core's
//! `/internal/**` routes are too.

use std::net::SocketAddr;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kn_service::{BackgroundTask, BoxError, RouteEntry, Routes, is_internal_caller};
use tokio::net::TcpListener;

use crate::web::AppState;

/// The edge's key set route.
pub const JWKS_PATH: &str = "/internal/jwks";

/// The service-token grant's route (kn-dev spec p4/02 C19).
pub use crate::service_token::TOKEN_PATH;

/// The internal listener's background task name.
pub const LISTENER: &str = "internal listener";

/// `GET /internal/jwks`.
pub async fn jwks(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !is_internal_caller(&headers, &state.internal_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut response = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        state.keys.jwks().to_string(),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn table(routes: Routes<AppState>) -> Routes<AppState> {
    routes
        .get(JWKS_PATH, jwks)
        .post(TOKEN_PATH, crate::service_token::token)
        .post(crate::retention::JOB_PATH, crate::retention::job)
}

/// The internal routes over `state` (the all-in-one binary merges them into its listener).
pub fn routes(state: AppState) -> Routes {
    table(Routes::new()).with_state(state)
}

/// The internal route table.
pub fn route_table() -> Vec<RouteEntry> {
    table(Routes::new()).table().to_vec()
}

/// The internal listener's router: [`route_table`] and nothing else (every other path is `404`).
pub fn router(state: AppState) -> Router {
    Router::new()
        .route(JWKS_PATH, axum::routing::get(jwks))
        .route(TOKEN_PATH, axum::routing::post(crate::service_token::token))
        .route(crate::retention::JOB_PATH, axum::routing::post(crate::retention::job))
        .with_state(state)
}

/// The internal listener on `port`, a critical task: a listener that cannot bind or stops ends
/// the process.
pub fn listener(state: AppState, port: u16) -> BackgroundTask {
    BackgroundTask::critical(LISTENER, move |cancel| {
        let state = state.clone();
        async move {
            let address = SocketAddr::from(([0, 0, 0, 0], port));
            let listener = TcpListener::bind(address).await?;
            tracing::info!(%address, "internal listener started");
            axum::serve(listener, router(state))
                .with_graceful_shutdown(cancel.cancelled_owned())
                .await
                .map_err(BoxError::from)
        }
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt as _;

    use super::*;
    use crate::testing::{INTERNAL_TOKEN, harness, lazy_db};

    async fn get(router: Router, path: &str, token: Option<&str>) -> (StatusCode, HeaderMap, String) {
        let mut request = Request::get(path);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let response = router.oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        (parts.status, parts.headers, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn jwks_needs_the_internal_token() {
        let h = harness(lazy_db()).await;
        let (status, _, body) = get(router(h.state.clone()), JWKS_PATH, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(body.is_empty());
        let (status, _, _) = get(
            router(h.state.clone()),
            JWKS_PATH,
            Some("wrong-token-0123456789abcdefghij"),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, headers, _) = get(router(h.state), JWKS_PATH, Some(INTERNAL_TOKEN)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn jwks_is_the_public_set_only() {
        let h = harness(lazy_db()).await;
        let (_, _, body) = get(router(h.state.clone()), JWKS_PATH, Some(INTERNAL_TOKEN)).await;
        let set: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(&set, h.state.keys.jwks());
        for key in set["keys"].as_array().unwrap() {
            for private in ["d", "p", "q", "dp", "dq", "qi"] {
                assert!(key.get(private).is_none(), "{private} served");
            }
        }
    }

    /// Rule 7: the internal route table is exactly these routes, and the router serves them.
    #[test]
    fn route_table_is_the_key_set_and_the_service_token_grant() {
        let routes: Vec<(&str, &str)> = route_table().iter().map(|e| (e.method, e.path)).collect();
        assert_eq!(
            routes,
            [
                ("GET", JWKS_PATH),
                ("POST", TOKEN_PATH),
                ("POST", crate::retention::JOB_PATH)
            ]
        );
    }

    /// Spec p1/09a → Internal calls: the internal listener serves only `/internal/**` and, since
    /// kn-dev spec p5/08 C24, the module protocol's `/modules/kn-identity/**`.
    #[tokio::test]
    async fn internal_listener_serves_only_internal_routes() {
        assert!(
            route_table()
                .iter()
                .all(|e| e.path.starts_with("/internal/") || e.path.starts_with(crate::retention::BASE_PATH))
        );
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        for path in [
            "/acme/oauth2/jwks",
            "/acme/.well-known/openid-configuration",
            "/actuator/health",
        ] {
            let mut request = Request::get(path).header(header::AUTHORIZATION, format!("Bearer {INTERNAL_TOKEN}"));
            request = request.header("kn-assertion", h.assertion(tenant, None, "GET", path));
            let response = router(h.state.clone())
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}
