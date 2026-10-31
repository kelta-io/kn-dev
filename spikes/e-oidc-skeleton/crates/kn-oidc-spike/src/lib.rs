//! Spike (e): a minimal OpenID Connect provider skeleton for `kn-identity`.
//!
//! Scope: discovery, JWKS, authorization code flow (+ PKCE), a sign-in form, token endpoint
//! (`client_secret_basic`, `client_secret_post`, public + PKCE, refresh rotation), userinfo.
//! Storage is in memory; see `store.rs` for what each map becomes.

pub mod authorize;
pub mod claims;
pub mod config;
pub mod discovery;
pub mod html;
pub mod keys;
pub mod login;
pub mod secret;
pub mod store;
pub mod token;
pub mod userinfo;
pub mod util;

use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;

use crate::config::{Seed, Settings};
use crate::keys::SigningKeys;
use crate::store::MemoryStore;

/// The session cookie keeps today's name (`kelta.auth.session.cookie-name`).
pub const SESSION_COOKIE: &str = "kelta_auth_session";

pub struct Inner {
    pub issuer: String,
    pub seed: Seed,
    pub keys: SigningKeys,
    pub store: MemoryStore,
    pub secure_cookies: bool,
}

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

impl AppState {
    pub fn new(issuer: String, seed: Seed, keys: SigningKeys) -> Self {
        let secure_cookies = issuer.starts_with("https://");
        Self(Arc::new(Inner {
            issuer,
            seed,
            keys,
            store: MemoryStore::default(),
            secure_cookies,
        }))
    }

    pub fn settings(&self) -> &Settings {
        &self.0.seed.settings
    }

    pub fn issuer(&self) -> &str {
        &self.0.issuer
    }
}

/// Every route, in one place (CLAUDE.md rule 7). `tests/routes.rs` snapshots this table.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/.well-known/openid-configuration"),
    ("GET", "/oauth2/jwks"),
    ("GET", "/oauth2/authorize"),
    ("POST", "/oauth2/authorize"),
    ("GET", "/login"),
    ("POST", "/login"),
    ("POST", "/oauth2/token"),
    ("GET", "/userinfo"),
    ("POST", "/userinfo"),
];

pub fn router(state: AppState) -> Router {
    Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(discovery::configuration),
        )
        .route("/oauth2/jwks", get(discovery::jwks))
        .route(
            "/oauth2/authorize",
            get(authorize::get).post(authorize::post),
        )
        .route("/login", get(login::form).post(login::submit))
        .route("/oauth2/token", post(token::token))
        .route("/userinfo", get(userinfo::get).post(userinfo::post))
        .layer(middleware::from_fn(log_request))
        .with_state(state)
}

/// One line per request: method, path (never the query: it carries codes) and status.
async fn log_request(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let resp = next.run(req).await;
    tracing::info!(%method, %path, status = resp.status().as_u16(), "request");
    resp
}

// ── shared response helpers ──────────────────────────────────────────────────────────────

/// RFC 6749 5.2 error body, `no-store`.
pub fn oauth_error(status: StatusCode, code: &str, description: &str) -> Response {
    tracing::info!(error = code, description, "oauth error");
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::PRAGMA, "no-cache"),
        ],
        axum::Json(json!({ "error": code, "error_description": description })),
    )
        .into_response()
}

pub fn is_form(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| {
            v.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        })
}

pub fn session_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == SESSION_COOKIE)
        .map(|(_, v)| v.to_owned())
}

pub fn session_cookie(state: &AppState, sid: &str) -> HeaderValue {
    // SameSite=None + Secure like today's default, so a cross-site form POST to
    // /oauth2/authorize still carries the session.
    let attrs = if state.0.secure_cookies {
        "; Secure; SameSite=None"
    } else {
        "; SameSite=Lax"
    };
    HeaderValue::from_str(&format!("{SESSION_COOKIE}={sid}; Path=/; HttpOnly{attrs}"))
        .expect("session ids are base64url")
}
