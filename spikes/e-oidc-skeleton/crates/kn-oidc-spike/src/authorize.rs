//! `/oauth2/authorize` (GET and POST; OIDC Core 3.1.2.1).
//!
//! Order of checks:
//! 1. `client_id` and `redirect_uri`. Until both are trusted, errors are an HTML page and are
//!    never redirected (OIDC Core 3.1.2.6, RFC 6749 4.1.2.1).
//! 2. Everything else. Errors redirect to the client with `error`, `state` and `iss`.
//! 3. Session and `prompt` / `max_age` / `id_token_hint`: either a code now, `login_required`
//!    for `prompt=none`, or the sign-in form.

use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use crate::claims::{ClaimsRequest, SCOPES};
use crate::config::GrantType;
use crate::store::{CodeRecord, Grant, Session};
use crate::util::{Params, is_valid_pkce_value, now, now_ms, random_token};
use crate::{AppState, html, is_form, session_id};

#[derive(Debug, Clone, Copy, Default)]
pub struct Prompt {
    pub none: bool,
    pub login: bool,
    pub consent: bool,
    pub select_account: bool,
}

/// A validated authorization request, kept while the user signs in.
#[derive(Debug, Clone)]
pub struct AuthorizationRequest {
    pub client_id: String,
    pub redirect_uri: String,
    /// Granted scope: requested ∩ known ∩ allowed for the client, in request order.
    pub scope: Vec<String>,
    pub state: Option<String>,
    pub nonce: Option<String>,
    pub prompt: Prompt,
    pub max_age: Option<i64>,
    pub login_hint: Option<String>,
    pub id_token_hint_sub: Option<String>,
    pub claims: ClaimsRequest,
    pub code_challenge: Option<String>,
    /// `acr_values` was sent, or `claims.id_token` asks for `acr`.
    pub acr_requested: bool,
}

pub async fn get(
    State(st): State<AppState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    handle(
        &st,
        &headers,
        &Params::parse(query.as_deref().unwrap_or("")),
    )
}

pub async fn post(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !is_form(&headers) {
        return html::error(
            StatusCode::BAD_REQUEST,
            "The authorization request must be a form post.",
        );
    }
    let Ok(text) = std::str::from_utf8(&body) else {
        return html::error(StatusCode::BAD_REQUEST, "The request body is not UTF-8.");
    };
    handle(&st, &headers, &Params::parse(text))
}

fn handle(st: &AppState, headers: &HeaderMap, p: &Params) -> Response {
    // ── 1. client and redirect URI ──
    if p.is_duplicate("client_id") || p.is_duplicate("redirect_uri") {
        return html::error(
            StatusCode::BAD_REQUEST,
            "client_id or redirect_uri is repeated.",
        );
    }
    let Some(client_id) = p.get("client_id") else {
        return html::error(StatusCode::BAD_REQUEST, "The request has no client_id.");
    };
    let Some(client) = st.0.seed.client(client_id) else {
        return html::error(StatusCode::BAD_REQUEST, "The client is not known.");
    };
    let Some(redirect_uri) = p.get("redirect_uri") else {
        return html::error(StatusCode::BAD_REQUEST, "The request has no redirect_uri.");
    };
    if !client.redirect_uris.iter().any(|u| u == redirect_uri) {
        return html::error(
            StatusCode::BAD_REQUEST,
            "The redirect_uri is not registered for this client.",
        );
    }

    // ── 2. the rest; errors go back to the client ──
    let state = p.get("state");
    let fail = |code: &str, desc: &str| redirect_error(st, redirect_uri, code, desc, state);

    if let Some(d) = p.duplicates.first() {
        return fail("invalid_request", &format!("parameter {d} is repeated"));
    }
    if p.get("request").is_some() {
        return fail("request_not_supported", "request objects are not supported");
    }
    if p.get("request_uri").is_some() {
        return fail("request_uri_not_supported", "request_uri is not supported");
    }
    match p.get("response_type") {
        None => return fail("invalid_request", "response_type is missing"),
        Some("code") => {}
        Some(_) => {
            return fail(
                "unsupported_response_type",
                "only response_type=code is supported",
            );
        }
    }
    if !client.grant_types.contains(&GrantType::AuthorizationCode) {
        return fail(
            "unauthorized_client",
            "the client may not use the code flow",
        );
    }
    if let Some(mode) = p.get("response_mode")
        && mode != "query"
    {
        return fail("invalid_request", "only response_mode=query is supported");
    }

    let requested: Vec<&str> = p
        .get("scope")
        .unwrap_or("")
        .split_ascii_whitespace()
        .collect();
    if !requested.contains(&"openid") {
        return fail("invalid_scope", "the openid scope is required");
    }
    let mut scope: Vec<String> = Vec::new();
    for s in requested {
        if SCOPES.contains(&s) && client.scopes.contains(s) && !scope.iter().any(|g| g == s) {
            scope.push(s.to_owned());
        }
    }

    let mut prompt = Prompt::default();
    for v in p.get("prompt").unwrap_or("").split_ascii_whitespace() {
        match v {
            "none" => prompt.none = true,
            "login" => prompt.login = true,
            "consent" => prompt.consent = true,
            "select_account" => prompt.select_account = true,
            _ => {} // unknown values are ignored
        }
    }
    if prompt.none && (prompt.login || prompt.consent || prompt.select_account) {
        return fail(
            "invalid_request",
            "prompt=none cannot be combined with other values",
        );
    }

    let max_age = match p.get("max_age").map(str::parse::<i64>) {
        None => None,
        Some(Ok(v)) if v >= 0 => Some(v),
        Some(_) => return fail("invalid_request", "max_age must be a non-negative integer"),
    };

    let claims = match p.get("claims").map(ClaimsRequest::parse) {
        None => ClaimsRequest::default(),
        Some(Ok(c)) => c,
        Some(Err(e)) => return fail("invalid_request", e),
    };

    // PKCE (RFC 7636). Only S256; a missing method means `plain`, which is refused.
    let code_challenge = match (p.get("code_challenge"), p.get("code_challenge_method")) {
        (None, Some(_)) => {
            return fail(
                "invalid_request",
                "code_challenge_method without code_challenge",
            );
        }
        (Some(c), m) => {
            if m != Some("S256") {
                return fail("invalid_request", "code_challenge_method must be S256");
            }
            if !is_valid_pkce_value(c) {
                return fail("invalid_request", "code_challenge is malformed");
            }
            Some(c.to_owned())
        }
        (None, None) if client.require_pkce => {
            return fail("invalid_request", "PKCE (S256) is required for this client");
        }
        (None, None) => None,
    };

    let id_token_hint_sub = match p.get("id_token_hint") {
        None => None,
        Some(hint) => match st.0.keys.verify(hint) {
            // Expiry is not checked: a hint is usually an old ID token.
            Ok(c) if c.get("iss").and_then(Value::as_str) == Some(st.issuer()) => {
                c.get("sub").and_then(Value::as_str).map(str::to_owned)
            }
            _ => {
                return fail(
                    "invalid_request",
                    "id_token_hint is not an ID token from this issuer",
                );
            }
        },
    };

    let request = AuthorizationRequest {
        client_id: client.client_id.clone(),
        redirect_uri: redirect_uri.to_owned(),
        scope,
        state: state.map(str::to_owned),
        nonce: p.get("nonce").map(str::to_owned),
        prompt,
        max_age,
        login_hint: p.get("login_hint").map(str::to_owned),
        id_token_hint_sub,
        acr_requested: p.get("acr_values").is_some() || claims.id_token.iter().any(|c| c == "acr"),
        claims,
        code_challenge,
    };

    // ── 3. session ──
    let session = session_id(headers).and_then(|sid| {
        st.0.store
            .touch_session(&sid, st.settings().session_idle_ttl)
    });
    let need_login = match &session {
        None => true,
        Some(s) => {
            request.prompt.login
                || request.prompt.select_account
                // max_age=0 is equivalent to prompt=login (OIDC Core 3.1.2.1, errata 2).
                || request
                    .max_age
                    .is_some_and(|m| m == 0 || now_ms() - s.auth_time_ms > m * 1000)
                || request.id_token_hint_sub.as_deref().is_some_and(|h| h != s.sub)
        }
    };

    match session {
        Some(s) if !need_login => issue_code(st, &request, &s),
        _ if request.prompt.none => fail("login_required", "the user must sign in"),
        _ => {
            let id =
                st.0.store
                    .put_pending(request, st.settings().pending_login_ttl);
            let mut login =
                url::Url::parse(&format!("{}/login", st.issuer())).expect("issuer is a valid URL");
            login.query_pairs_mut().append_pair("auth_request", &id);
            found(login.as_str())
        }
    }
}

/// Mint a code for a signed-in session and send the browser back to the client.
pub fn issue_code(st: &AppState, req: &AuthorizationRequest, session: &Session) -> Response {
    let record = CodeRecord {
        grant: Grant {
            client_id: req.client_id.clone(),
            sub: session.sub.clone(),
            scope: req.scope.clone(),
            auth_time: session.auth_time(),
            sid: session.sid.clone(),
            claims: req.claims.clone(),
            acr: req
                .acr_requested
                .then(|| st.settings().password_acr.clone()),
            family: random_token(),
        },
        redirect_uri: req.redirect_uri.clone(),
        nonce: req.nonce.clone(),
        code_challenge: req.code_challenge.clone(),
        expires_at: now() + st.settings().authorization_code_ttl,
        used: false,
    };
    let code = st.0.store.put_code(record);
    let mut pairs = vec![("code", code.as_str())];
    if let Some(s) = &req.state {
        pairs.push(("state", s));
    }
    pairs.push(("iss", st.issuer()));
    found(&with_query(&req.redirect_uri, &pairs))
}

fn redirect_error(
    st: &AppState,
    redirect_uri: &str,
    code: &str,
    description: &str,
    state: Option<&str>,
) -> Response {
    tracing::info!(error = code, description, "authorization error");
    let mut pairs = vec![("error", code), ("error_description", description)];
    if let Some(s) = state {
        pairs.push(("state", s));
    }
    pairs.push(("iss", st.issuer()));
    found(&with_query(redirect_uri, &pairs))
}

/// Append parameters to a registered redirect URI, keeping its own query (RFC 6749 3.1.2).
fn with_query(base: &str, pairs: &[(&str, &str)]) -> String {
    let mut url = url::Url::parse(base).expect("registered redirect URIs are validated URLs");
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in pairs {
            q.append_pair(k, v);
        }
    }
    url.into()
}

fn found(location: &str) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, location),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response()
}
