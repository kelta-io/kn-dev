//! `/.well-known/openid-configuration` and `/oauth2/jwks`.
//!
//! Paths are today's Spring Authorization Server paths. Metadata lists only what this skeleton
//! implements; today's document also lists introspection, revocation, end-session,
//! `client_credentials` and the JWT client-auth methods (RESULT.md §4).

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::AppState;
use crate::claims::{SCOPES, all_claim_names};

pub fn metadata(st: &AppState) -> serde_json::Value {
    let iss = st.issuer();
    let mut claims = all_claim_names();
    claims.extend_from_slice(crate::claims::KELTA_CLAIMS);
    json!({
        "issuer": iss,
        "authorization_endpoint": format!("{iss}/oauth2/authorize"),
        "token_endpoint": format!("{iss}/oauth2/token"),
        "jwks_uri": format!("{iss}/oauth2/jwks"),
        "userinfo_endpoint": format!("{iss}/userinfo"),
        "scopes_supported": SCOPES,
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "subject_types_supported": ["public"],
        "acr_values_supported": [st.settings().password_acr],
        "id_token_signing_alg_values_supported": ["RS256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
        "code_challenge_methods_supported": ["S256"],
        "claims_supported": claims,
        "claim_types_supported": ["normal"],
        "claims_parameter_supported": true,
        "request_parameter_supported": false,
        // Defaults to true when absent (OIDC Discovery 3), so it must be stated.
        "request_uri_parameter_supported": false,
        "authorization_response_iss_parameter_supported": true,
    })
}

pub async fn configuration(State(st): State<AppState>) -> Response {
    (
        [(header::CACHE_CONTROL, "public, max-age=300")],
        axum::Json(metadata(&st)),
    )
        .into_response()
}

pub async fn jwks(State(st): State<AppState>) -> Response {
    (
        [(header::CACHE_CONTROL, "public, max-age=300")],
        axum::Json(st.0.keys.jwks().clone()),
    )
        .into_response()
}
