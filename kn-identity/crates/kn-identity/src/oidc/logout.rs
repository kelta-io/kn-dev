//! End-session, `GET` or `POST I/connect/logout` (OIDC RP-Initiated Logout 1.0; spec p1/09b →
//! End-session, R8–R11, C5–C8, Q12, Q19).
//!
//! Every check runs before any effect: the request size, a repeated parameter, the
//! `id_token_hint` (it must verify with the provider's keys, have `iss` = `I` and no `typ`
//! header, so an access token is refused; expiry is ignored and a revoked grant does not matter),
//! `client_id` in the hint's `aud`, and the `post_logout_redirect_uri` against the client's
//! post-logout rule. A refusal is the 400 "Sign-out error" page, never a redirect.
//!
//! Then, in one `TenantTx` under the user lock of the hint's `sub`: revoke the grants of the
//! hint's `sid` and of the browser's own session when it is the same user's (`sign-out`), purge
//! those sessions' keys unconditionally, commit. The session cookie and the refresh cookie are
//! cleared only when the session cookie holds an anonymous id or a session of the hint's `sub`
//! (finding 12). The hint is a token: it is never logged.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use uuid::Uuid;

use super::authorize::redirect_with;
use super::refresh::RefreshCookie;
use crate::clients;
use crate::keys::Typ;
use crate::pages::security_headers;
use crate::session::{self, CookieSpec, CookieValue};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql;
use crate::web::{AppState, Identity, TenantCtx, found, pairs, resolve, set_cookie, single, take_secret};

/// The error texts: fixed, never a request value.
const NOT_VALID: &str = "The sign-out request is not valid.";
const NO_HINT: &str = "The sign-out request has no id_token_hint.";
const BAD_HINT: &str = "The id_token_hint is not valid.";
const BAD_CLIENT: &str = "The client_id does not match the id_token_hint.";
const BAD_REDIRECT: &str = "The post-logout redirect URI is not allowed for this client.";

/// A checked end-session request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The hint's `sub`.
    pub user: Uuid,
    /// The hint's `sid`, when it names a browser session.
    pub sid: Option<Uuid>,
    /// The client: `client_id`, else the hint's `azp`.
    pub client_id: Option<String>,
    /// The checked `post_logout_redirect_uri`.
    pub redirect_uri: Option<String>,
    /// `state`.
    pub state: Option<String>,
}

/// The hint's claims that end-session reads, once its signature, header and issuer checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// `sub`.
    pub sub: Uuid,
    /// `sid`.
    pub sid: Option<Uuid>,
    /// `aud`, a string or an array.
    pub aud: Vec<String>,
    /// `azp`.
    pub azp: Option<String>,
}

/// Verifies `hint` as an ID token of `issuer` (spec 09b step 3, Q19): the provider's keys, no
/// `typ` (an `at+jwt` access token is refused), `iss` = `issuer`, a UUID `sub`. Expiry is
/// ignored.
pub fn verify_hint(keys: &crate::keys::SigningKeys, issuer: &str, hint: &str) -> Option<Hint> {
    let claims = keys.verify(Typ::None, hint).ok()?;
    if claims.get("iss").and_then(Value::as_str) != Some(issuer) {
        return None;
    }
    let sub = claims
        .get("sub")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())?;
    let sid = match claims.get("sid") {
        None | Some(Value::Null) => None,
        Some(sid) => Some(sid.as_str().and_then(|s| Uuid::parse_str(s).ok())?),
    };
    let aud = match claims.get("aud") {
        Some(Value::String(a)) => vec![a.clone()],
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    let azp = claims.get("azp").and_then(Value::as_str).map(str::to_owned);
    Some(Hint { sub, sid, aud, azp })
}

/// The checks before any effect (spec 09b → End-session steps 1–5). `Err` is the error page's
/// fixed text.
/// `id_token_hint` leaves the parsed form as a [`Secret`] (review finding 6).
fn check(state: &Identity, ctx: &TenantCtx, mut pairs: Vec<(String, String)>) -> Result<Request, &'static str> {
    let mut names = BTreeSet::new();
    if !pairs.iter().all(|(name, _)| names.insert(name.as_str())) {
        return Err(NOT_VALID);
    }
    let hint = take_secret(&mut pairs, "id_token_hint").map_err(|_| NOT_VALID)?;
    let one = |name: &str| single(&pairs, name).map_err(|_| NOT_VALID);
    let client_id = one("client_id")?;
    let redirect_uri = one("post_logout_redirect_uri")?;
    let state_param = one("state")?;
    let Some(hint) = hint.filter(|h| !h.expose().is_empty()) else {
        return Err(NO_HINT);
    };
    let hint = verify_hint(&state.keys, &ctx.issuer, hint.expose()).ok_or(BAD_HINT)?;
    let client = match client_id {
        Some(id) if !hint.aud.iter().any(|a| a == id) => return Err(BAD_CLIENT),
        Some(id) => Some(id.to_owned()),
        None => hint.azp.clone(),
    };
    if let Some(uri) = redirect_uri {
        let allowed = client
            .as_deref()
            .and_then(|id| state.settings.platform().client(id))
            .is_some_and(|c| clients::post_logout_allowed(&c, uri));
        if !allowed {
            return Err(BAD_REDIRECT);
        }
    }
    Ok(Request {
        user: hint.sub,
        sid: hint.sid,
        client_id: client,
        redirect_uri: redirect_uri.map(str::to_owned),
        state: state_param.map(str::to_owned),
    })
}

/// Whether end-session clears this browser's cookies: only when the session cookie holds an
/// anonymous id or a session of the hint's `sub` (finding 12). Another user's session cookie, an
/// unreadable one and none at all are left alone.
pub fn clears_cookies(cookie: Option<&CookieValue>, user: Uuid) -> bool {
    match cookie {
        Some(CookieValue::Anonymous(_)) => true,
        Some(CookieValue::Session { user: owner, .. }) => *owner == user,
        None => false,
    }
}

/// What a finished sign-out ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signed {
    /// The `sid`s whose grants were revoked.
    pub sids: Vec<Uuid>,
    /// Grants revoked now.
    pub grants: usize,
    /// Session keys purged that still held a value.
    pub sessions: usize,
}

/// The effect (spec 09b → End-session): one `TenantTx` of the issuer's tenant under the user lock
/// of the hint's `sub`. The sessions to end are the hint's `sid` session (found by listing the
/// user's keys, so a cross-site `POST` without the cookie still ends it) and the browser's own
/// session when it is the same user's. Their grants are revoked (`sign-out`), their keys purged
/// unconditionally before the commit (Q12, finding 7).
///
/// # Errors
///
/// A database, KV or outbox failure: nothing is revoked, and a retry with the same hint finishes
/// it.
pub async fn end(
    state: &Identity,
    ctx: &TenantCtx,
    request: &Request,
    cookie: Option<&CookieValue>,
) -> Result<Signed, String> {
    let scope = ctx.scope().ok_or("no tenant scope")?;
    let mut tx = state.db.begin_tenant(&scope).await.map_err(|e| e.to_string())?;
    let lock = sql::lock_user(&mut tx, request.user).await.map_err(|e| e.to_string())?;
    let cookie_key = match cookie {
        Some(CookieValue::Session { user, id }) if *user == request.user => {
            Some(session::session_key(ctx.id(), *user, id))
        }
        _ => None,
    };
    let now = state.clock.now();
    let listed = session::list(&state.kv, ctx.id(), request.user, now)
        .await
        .map_err(|e| e.to_string())?;
    let mut sids: BTreeSet<Uuid> = request.sid.into_iter().collect();
    let mut keys: Vec<String> = Vec::new();
    let mut sessions = 0;
    for entry in &listed {
        let sid = entry.value.as_ref().map(|v| v.public_sid);
        let is_hint = sid.is_some() && sid == request.sid;
        let is_cookie = cookie_key.as_deref() == Some(entry.key.as_str());
        if is_hint || is_cookie {
            keys.push(entry.key.clone());
            sids.extend(sid);
            sessions += usize::from(sid.is_some());
        }
    }
    if let Some(key) = cookie_key
        && !keys.contains(&key)
    {
        // Not listed (gone, or written after the listing): purge it anyway.
        keys.push(key);
    }
    let mut revocations = Revocations::new();
    for sid in &sids {
        revocations
            .revoke(&state.outbox, &mut tx, &lock, Selector::Session(*sid), Reason::SignOut)
            .await
            .map_err(|e| e.to_string())?;
    }
    for key in &keys {
        session::purge(&state.kv, &tx, &lock, key)
            .await
            .map_err(|e| e.to_string())?;
    }
    let grants = revocations
        .commit(&state.outbox, tx)
        .await
        .map_err(|e| e.to_string())?
        .len();
    let sids: Vec<Uuid> = sids.into_iter().collect();
    tracing::info!(
        target: "security",
        action = "end_session.completed",
        tenant_id = %ctx.id(),
        user_id = %request.user,
        client_id = request.client_id.as_deref().unwrap_or_default(),
        sids = ?sids,
        grants,
        "end-session completed"
    );
    if sessions > 0 {
        crate::metrics::sessions_ended(Reason::SignOut.as_str(), sessions);
    }
    Ok(Signed { sids, grants, sessions })
}

/// `GET I/connect/logout`.
pub async fn get(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let raw = uri.query().unwrap_or_default().to_owned();
    run(&state, &slug, &method, &uri, &headers, &raw).await
}

/// `POST I/connect/logout` (form body; kn-shell signs out this way, finding 17).
pub async fn post(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    run(&state, &slug, &method, &uri, &headers, &body).await
}

async fn run(state: &Identity, slug: &str, method: &Method, uri: &Uri, headers: &HeaderMap, raw: &str) -> Response {
    let ctx = match resolve(state, headers, method, uri, slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let values = state.settings.platform();
    if raw.len() > values.max_request_bytes() {
        return state.pages.sign_out_error(NOT_VALID);
    }
    let request = match check(state, &ctx, pairs(raw)) {
        Ok(request) => request,
        Err(message) => return state.pages.sign_out_error(message),
    };
    let spec = CookieSpec::new(
        &values.cookie_name(),
        ctx.id(),
        state.issuer.is_secure(),
        values.same_site(),
    );
    let cookie = session::read_cookie(headers, &spec.name).and_then(|v| session::parse(&v));
    if let Err(error) = end(state, &ctx, &request, cookie.as_ref()).await {
        tracing::warn!(tenant_id = %ctx.id(), user_id = %request.user, %error, "end-session did not finish");
        return state.pages.sign_out_unfinished();
    }
    let mut response = match &request.redirect_uri {
        Some(target) => {
            let location = match &request.state {
                Some(s) => redirect_with(target, &[("state", s)]),
                None => target.clone(),
            };
            let mut response = found(&location);
            security_headers(response.headers_mut());
            response
        }
        None => state.pages.signed_out(),
    };
    if clears_cookies(cookie.as_ref(), request.user) {
        set_cookie(&mut response, &spec.set("", std::time::Duration::ZERO));
        set_cookie(&mut response, &RefreshCookie::of(state, &ctx).clear());
    }
    response
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::clients::{Client, PostLogoutRule, RedirectRule};
    use crate::keys::SigningKeys;
    use crate::keys::testing::jwk_set;
    use crate::testing::{Served, harness, lazy_db};

    const ISSUER: &str = "https://auth.test/acme";

    fn keys() -> SigningKeys {
        SigningKeys::from_jwk_set(&jwk_set()).unwrap()
    }

    fn id_token(keys: &SigningKeys, exp_offset: i64) -> (String, Uuid, Uuid) {
        let (sub, sid) = (Uuid::now_v7(), Uuid::now_v7());
        let now = jiff::Timestamp::now().as_second();
        let token = keys.sign(
            Typ::None,
            &json!({
                "iss": ISSUER, "sub": sub.to_string(), "aud": ["spa"], "azp": "spa",
                "iat": now - 3600, "exp": now + exp_offset, "sid": sid,
            }),
        );
        (token, sub, sid)
    }

    /// R10, Q19: an expired hint still names its user and session.
    #[test]
    fn expired_hint_is_accepted() {
        let keys = keys();
        let (token, sub, sid) = id_token(&keys, -60);
        let hint = verify_hint(&keys, ISSUER, &token).unwrap();
        assert_eq!((hint.sub, hint.sid), (sub, Some(sid)));
        assert_eq!(hint.aud, ["spa"]);
        assert_eq!(hint.azp.as_deref(), Some("spa"));
        assert!(
            verify_hint(&keys, "https://auth.test/other", &token).is_none(),
            "another issuer"
        );
    }

    /// R10: a changed signature or payload is refused.
    #[test]
    fn modified_hint_is_refused() {
        let keys = keys();
        let (token, ..) = id_token(&keys, 600);
        let (head, rest) = token.split_once('.').unwrap();
        let (body, signature) = rest.split_once('.').unwrap();
        let flipped = format!(
            "{head}.{body}.{}{}",
            &signature[..signature.len() - 2],
            if signature.ends_with("AA") { "BB" } else { "AA" }
        );
        assert!(verify_hint(&keys, ISSUER, &flipped).is_none());
        let other_body =
            crate::util::b64url(br#"{"iss":"https://auth.test/acme","sub":"00000000-0000-0000-0000-000000000001"}"#);
        assert!(verify_hint(&keys, ISSUER, &format!("{head}.{other_body}.{signature}")).is_none());
        assert!(verify_hint(&keys, ISSUER, "not.a.token").is_none());
    }

    /// R10, Q19: an access token (`typ` `at+jwt`) is not a hint.
    #[test]
    fn access_token_hint_is_refused() {
        let keys = keys();
        let token = keys.sign(
            Typ::AccessToken,
            &json!({ "iss": ISSUER, "sub": Uuid::now_v7().to_string(), "aud": ["spa"] }),
        );
        assert!(verify_hint(&keys, ISSUER, &token).is_none());
    }

    fn client(rule: Option<PostLogoutRule>, post_logout: &[&str]) -> Client {
        let mut client: Client = serde_json::from_value(json!({
            "clientId": "spa", "name": "SPA", "type": "public", "redirectRule": RedirectRule::OriginTenantCallback,
            "redirectUris": ["https://app.test/acme/auth/callback"], "scopes": ["openid"],
            "accessTokenTtlSeconds": 900, "idTokenTtlSeconds": 900,
        }))
        .unwrap();
        client.post_logout_redirect_rule = rule;
        client.post_logout_redirect_uris = post_logout.iter().map(|u| (*u).to_owned()).collect();
        client
    }

    /// R11: `redirect-origin` takes any path and query on the origin of a redirect or
    /// post-logout URI, nothing on another origin.
    #[test]
    fn redirect_origin_rule() {
        let c = client(Some(PostLogoutRule::RedirectOrigin), &["https://bye.test/done"]);
        for ok in [
            "https://app.test/acme/login",
            "https://app.test/",
            "https://app.test",
            "https://app.test/x?y=1",
            "https://bye.test/elsewhere",
        ] {
            assert!(clients::post_logout_allowed(&c, ok), "{ok}");
        }
        for bad in [
            "https://evil.test/acme/login",
            "http://app.test/acme/login",
            "https://app.test:8443/",
            "https://app.test.evil.test/",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
    }

    /// R11: `exact` compares the raw strings; no rule refuses every URI (C8).
    #[test]
    fn exact_rule() {
        let c = client(Some(PostLogoutRule::Exact), &["https://app.test/bye"]);
        assert!(clients::post_logout_allowed(&c, "https://app.test/bye"));
        for bad in [
            "https://app.test/bye/",
            "https://app.test/bye?x=1",
            "https://app.test/acme/login",
            "https://app.test/Bye",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
        let none = client(None, &["https://app.test/bye"]);
        assert!(!clients::post_logout_allowed(&none, "https://app.test/bye"));
        assert!(!clients::post_logout_allowed(
            &none,
            "https://app.test/acme/auth/callback"
        ));
    }

    /// R11: absolute `http(s)` only, with no userinfo and no fragment.
    #[test]
    fn refuses_userinfo_fragment_and_relative() {
        let c = client(Some(PostLogoutRule::RedirectOrigin), &[]);
        for bad in [
            "https://user@app.test/",
            "https://user:pw@app.test/",
            "https://app.test/#x",
            "https://app.test/acme#",
            "/acme/login",
            "//app.test/acme",
            "app.test/acme",
            "javascript:alert(1)",
            "ftp://app.test/",
            "",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
    }

    /// Finding 16: 09a's refusal list, refused rather than normalized.
    #[test]
    fn refuses_ambiguous_spellings() {
        let c = client(Some(PostLogoutRule::RedirectOrigin), &[]);
        for bad in [
            "HTTPS://app.test/",
            "https://APP.test/",
            "https://app.test:443/",
            "https://app.test./",
            "https://app.test\\@evil.test/",
            "https://app.test/a%2Fb",
            "https://app.test/a%5cb",
            "https://app.test/a/../b",
            "https://app.test/./b",
            "https://app.test/a/%2e%2e/b",
        ] {
            assert!(!clients::post_logout_allowed(&c, bad), "{bad}");
        }
    }

    /// C6, finding 12: another user's session cookie is kept (no `Set-Cookie`); this user's and
    /// an anonymous one are cleared; with no cookie nothing is set.
    #[test]
    fn cookie_session_of_another_user_is_kept() {
        let (me, other) = (Uuid::now_v7(), Uuid::now_v7());
        let id = crate::util::random_token();
        assert!(!clears_cookies(
            Some(&CookieValue::Session {
                user: other,
                id: id.clone()
            }),
            me
        ));
        assert!(clears_cookies(
            Some(&CookieValue::Session {
                user: me,
                id: id.clone()
            }),
            me
        ));
        assert!(clears_cookies(Some(&CookieValue::Anonymous(id)), me));
        assert!(!clears_cookies(None, me));
    }

    /// R10, R11, C7: every refusal is the 400 "Sign-out error" page with no `Location`, decided
    /// before any effect (the pool here never connects).
    #[tokio::test]
    async fn errors_are_pages_never_redirects() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let now = jiff::Timestamp::now().as_second();
        let issuer = format!("{}/acme", crate::testing::ISSUER_BASE);
        let sub = Uuid::now_v7().to_string();
        let hint = h.state.keys.sign(
            Typ::None,
            &json!({ "iss": issuer, "sub": sub, "aud": ["kelta-platform"], "azp": "kelta-platform",
                     "iat": now, "exp": now + 600, "sid": Uuid::now_v7() }),
        );
        let cli_hint = h.state.keys.sign(
            Typ::None,
            &json!({ "iss": issuer, "sub": sub, "aud": ["kelta-cli"], "azp": "kelta-cli",
                     "iat": now, "exp": now + 600 }),
        );
        let access = h.state.keys.sign(
            Typ::AccessToken,
            &json!({ "iss": issuer, "sub": sub, "aud": ["kelta-platform"], "iat": now, "exp": now + 600 }),
        );
        let target = "http://localhost:5173/acme/login";
        let query = |pairs: &[(&str, &str)]| {
            form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish()
        };
        let cases: Vec<(&str, String)> = vec![
            ("no hint", query(&[("post_logout_redirect_uri", target)])),
            (
                "access token",
                query(&[("id_token_hint", &access), ("post_logout_redirect_uri", target)]),
            ),
            (
                "garbage",
                query(&[("id_token_hint", "x.y.z"), ("post_logout_redirect_uri", target)]),
            ),
            (
                "client not in aud",
                query(&[
                    ("id_token_hint", &hint),
                    ("client_id", "kelta-cli"),
                    ("post_logout_redirect_uri", target),
                ]),
            ),
            (
                "repeated",
                query(&[("id_token_hint", &hint), ("state", "a"), ("state", "b")]),
            ),
            (
                "another origin",
                query(&[
                    ("id_token_hint", &hint),
                    ("post_logout_redirect_uri", "https://evil.test/acme/login"),
                ]),
            ),
            (
                "no rule",
                query(&[
                    ("id_token_hint", &cli_hint),
                    ("post_logout_redirect_uri", "http://127.0.0.1:8400/acme/auth/callback"),
                ]),
            ),
            (
                "too large",
                query(&[("id_token_hint", &hint), ("state", &"s".repeat(70_000))]),
            ),
        ];
        for (name, q) in &cases {
            for method in ["GET", "POST"] {
                if *name == "too large" && method == "GET" {
                    // The edge's assertion signs the path and query: no header can carry this one.
                    continue;
                }
                let (status, headers, body) = if method == "GET" {
                    h.call(&served, tenant, "GET", &format!("/acme/connect/logout?{q}"), None)
                        .await
                } else {
                    h.call(
                        &served,
                        tenant,
                        "POST",
                        "/acme/connect/logout",
                        Some(("application/x-www-form-urlencoded", q.clone())),
                    )
                    .await
                };
                assert_eq!(status, 400, "{name} {method}: {body}");
                assert!(headers.get("location").is_none(), "{name} {method}");
                assert!(headers.get("set-cookie").is_none(), "{name} {method}");
                assert!(body.contains("<title>Sign-out error</title>"), "{name} {method}");
                assert!(body.contains(r#"<p id="error">"#), "{name} {method}");
                assert!(
                    !body.contains(&hint) && !body.contains(&access),
                    "no request value on the page"
                );
            }
        }
        served.stop().await;
    }
}
