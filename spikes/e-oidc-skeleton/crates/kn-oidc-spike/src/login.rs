//! `/login`: the sign-in form for a saved authorization request.
//!
//! The `auth_request` id is a 256-bit random value bound to one saved request; it is the only
//! thing the form carries besides the credentials, so a forged post cannot pick the client,
//! scope or redirect URI. A successful sign-in always starts a new session id (no fixation).

use std::collections::HashMap;

use axum::Form;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;

use crate::secret::ct_eq;
use crate::util::now_ms;
use crate::{AppState, authorize, html, session_cookie, session_id};

const EXPIRED: &str =
    "This sign-in request has expired or is unknown. Go back to the application and sign in again.";

pub async fn form(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(id) = q.get("auth_request") else {
        return html::error(StatusCode::BAD_REQUEST, EXPIRED);
    };
    match st.0.store.get_pending(id) {
        Some(p) => html::login(id, p.request.login_hint.as_deref(), None),
        None => html::error(StatusCode::BAD_REQUEST, EXPIRED),
    }
}

pub async fn submit(
    State(st): State<AppState>,
    headers: HeaderMap,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    let Some(id) = f.get("auth_request") else {
        return html::error(StatusCode::BAD_REQUEST, EXPIRED);
    };
    let Some(pending) = st.0.store.get_pending(id) else {
        return html::error(StatusCode::BAD_REQUEST, EXPIRED);
    };
    let username = f.get("username").map(String::as_str).unwrap_or("");
    let password = f.get("password").map(String::as_str).unwrap_or("");

    let user = st.0.seed.user_by_name(username);
    // Compare even for an unknown user, so timing does not reveal which usernames exist.
    let expected = user.map_or("", |u| u.password.expose().as_str());
    let password_ok = ct_eq(password.as_bytes(), expected.as_bytes());
    let Some(user) = user.filter(|_| password_ok) else {
        tracing::info!("sign-in failed");
        return html::login(
            id,
            Some(username)
                .filter(|u| !u.is_empty())
                .or(pending.request.login_hint.as_deref()),
            Some("Invalid username or password."),
        );
    };

    // Single use: a second post of the same form finds nothing.
    let Some(pending) = st.0.store.take_pending(id) else {
        return html::error(StatusCode::BAD_REQUEST, EXPIRED);
    };
    if let Some(old) = session_id(&headers) {
        st.0.store.end_session(&old);
    }
    let session =
        st.0.store
            .create_session(&user.sub, now_ms(), st.settings().session_idle_ttl);
    let mut resp = authorize::issue_code(&st, &pending.request, &session);
    resp.headers_mut()
        .append(header::SET_COOKIE, session_cookie(&st, &session.sid));
    resp
}
