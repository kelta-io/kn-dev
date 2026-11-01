//! The sign-in form (spec p1/09a → Sign-in form) and the password check it shares with direct
//! login (Passwords: equal work, equal timing, lockout, rehash).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_config::Secret;
use tokio::time::Instant;
use url::Url;

use super::authorize::issue_code;
use super::claims::Subject;
use super::{Pending, pending_key};
use crate::core_client::{CoreError, LoginMatch};
use crate::pages::{SignInForm, restart_location};
use crate::password::pad_failure;
use crate::session::{self, CookieSpec, CookieValue, Session};
use crate::settings::Values;
use crate::store::kv::{Bucket, KvError};
use crate::store::sql::{self, NO_USER};
use crate::util::random_token;
use crate::web::{AppState, Identity, TenantCtx, pairs, redirect, resolve, set_cookie, single};

/// The largest session value.
pub const SESSION_MAX_BYTES: usize = 4096;

/// The outcome of one password check.
#[derive(Debug)]
pub enum Checked {
    /// The password matched: the user, and the database's `now()` of the check's write.
    Ok(Box<LoginMatch>, Timestamp),
    /// Any failure: unknown login, no credential, locked, wrong password.
    Failed,
    /// The check could not run (core, the database, a full hashing queue): `503`, counted
    /// nowhere.
    Unavailable,
}

/// The sign-in check of `login` and `password` in `ctx`'s tenant. Every attempt reads one
/// credential row and runs one argon2id and one bcrypt computation; a failure of a user with a
/// credential is counted (R12) before this answers; a success resets the count and rehashes.
pub async fn check_password(
    state: &Identity,
    ctx: &TenantCtx,
    values: &Values,
    login: &str,
    password: Secret<String>,
) -> Checked {
    let Some(scope) = ctx.scope() else {
        return Checked::Unavailable;
    };
    let found = match state.core.lookup(ctx.id(), login).await {
        Ok(m) => Some(m),
        Err(CoreError::NotFound) => None,
        Err(CoreError::Unavailable(_)) => return Checked::Unavailable,
    };
    let user = found.as_ref().map_or(NO_USER, |m| m.user_id);
    let credential = async {
        let mut tx = state.db.begin_tenant(&scope).await.ok()?;
        let credential = sql::credential(&mut tx, user).await.ok()?;
        tx.commit().await.ok()?;
        Some(credential)
    }
    .await;
    let Some(credential) = credential else {
        return Checked::Unavailable;
    };
    let now = state.clock.now();
    let usable = credential.as_ref().filter(|c| !c.is_locked(now) && found.is_some());
    let stored = usable.map(|c| Secret::new(c.password_hash.expose().clone()));
    let checked = match state
        .hasher
        .check(password, stored, values.argon2(), values.hash_queue())
        .await
    {
        Ok(checked) => checked,
        Err(_) => return Checked::Unavailable,
    };
    let (Some(found), Some(credential)) = (found, usable) else {
        return Checked::Failed;
    };
    let write = async {
        let mut tx = state.db.begin_tenant(&scope).await.ok()?;
        if checked.matched {
            sql::reset_failures(&mut tx, credential.id).await.ok()?;
            if let Some(new) = &checked.rehash {
                sql::rehash(&mut tx, credential.id, &credential.password_hash, new)
                    .await
                    .ok()?;
            }
        } else {
            let duration = values.lockout_duration().as_secs();
            sql::count_failure(&mut tx, credential.id, values.lockout_threshold(), duration)
                .await
                .ok()?;
        }
        let db_now = sql::now(&mut tx).await.ok()?;
        tx.commit().await.ok()?;
        Some(db_now)
    }
    .await;
    match (write, checked.matched) {
        (None, _) => Checked::Unavailable,
        (Some(db_now), true) => Checked::Ok(Box::new(found), db_now),
        (Some(_), false) => Checked::Failed,
    }
}

/// The token subject of a lookup match.
pub fn subject_of_match(m: &LoginMatch) -> Subject {
    Subject {
        user_id: m.user_id,
        email: m.email.clone(),
        profile_id: m.profile_id,
        profile_name: m.profile_name.clone(),
        user_type: m.user_type.clone(),
        display_name: m.display_name.clone(),
    }
}

fn origin_of(uri: &str) -> String {
    Url::parse(uri)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}

fn cookie_spec(state: &Identity, ctx: &TenantCtx, values: &Values) -> CookieSpec {
    CookieSpec::new(
        &values.cookie_name(),
        ctx.id(),
        state.issuer.is_secure(),
        values.same_site(),
    )
}

const NO_REQUEST: &str = "The sign-in request expired or is not valid.";
const OTHER_BROWSER: &str = "This sign-in form belongs to another browser.";

/// `GET I/login?auth_request=…`.
pub async fn page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let query = pairs(uri.query().unwrap_or_default());
    let Ok(Some(id)) = single(&query, "auth_request") else {
        return state.pages.sign_in_error(NO_REQUEST);
    };
    let values = state.settings.platform();
    let pending = match state
        .kv
        .read::<Pending>(Bucket::Pending, &pending_key(id), state.clock.now())
        .await
    {
        Ok(Some(read)) if read.value.tenant_id == ctx.id() => read.value,
        Ok(_) => return state.pages.sign_in_error(NO_REQUEST),
        Err(_) => return state.pages.unavailable(),
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let expired = session::read_cookie(&headers, &spec.notice_name()).as_deref() == Some("expired");
    let action = ctx.path("/login");
    let form = SignInForm {
        action: &action,
        auth_request: id,
        authorize_url: &pending.authorize_url,
        login_hint: pending.login_hint.as_deref().unwrap_or_default(),
        failed: false,
        expired,
    };
    let mut response = state.pages.sign_in(&form, &origin_of(&pending.grant.redirect_uri));
    if expired {
        set_cookie(&mut response, &spec.clear_notice());
    }
    response
}

/// `POST I/login`.
pub async fn submit(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let (auth_request, authorize_url) = (field("auth_request"), field("authorize_url"));
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        return state.pages.unavailable();
    };
    let tenant_values = match state.settings.tenant(tenant_id).await {
        Ok(v) => v,
        Err(_) => return state.pages.unavailable(),
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let restart = || match restart_location(&ctx.issuer, &ctx.issuer_path, &authorize_url) {
        Some(location) => {
            let mut response = redirect(StatusCode::SEE_OTHER, &location);
            set_cookie(&mut response, &spec.set_notice());
            response
        }
        None => state.pages.sign_in_error(NO_REQUEST),
    };
    let now = state.clock.now();
    let pending = if auth_request.is_empty() {
        None
    } else {
        match state
            .kv
            .read::<Pending>(Bucket::Pending, &pending_key(&auth_request), now)
            .await
        {
            Ok(read) => read.filter(|r| r.value.tenant_id == ctx.id()),
            Err(_) => return state.pages.unavailable(),
        }
    };
    let Some(pending) = pending else {
        return restart();
    };
    let cookie = session::read_cookie(&headers, &spec.name);
    if cookie.as_deref().map(session::binding).as_deref() != Some(pending.value.binding.as_str()) {
        // Finding 14: another tab signed in and replaced the anonymous cookie.
        if let Some(CookieValue::Session { user, id }) = cookie.as_deref().and_then(session::parse) {
            let key = session::session_key(ctx.id(), user, &id);
            match state.kv.read::<Session>(Bucket::Sessions, &key, now).await {
                Ok(Some(_)) => return restart(),
                Ok(None) => {}
                Err(_) => return state.pages.unavailable(),
            }
        }
        return state.pages.sign_in_error(OTHER_BROWSER);
    }
    let password = Secret::new(field("password"));
    let login = field("username");
    let checked = check_password(&state, &ctx, &tenant_values, &login, password).await;
    let found = match checked {
        Checked::Unavailable => return state.pages.unavailable(),
        Checked::Failed => {
            pad_failure(started, tenant_values.min_failure()).await;
            let action = ctx.path("/login");
            let form = SignInForm {
                action: &action,
                auth_request: &auth_request,
                authorize_url: &pending.value.authorize_url,
                login_hint: "",
                failed: true,
                expired: false,
            };
            return state
                .pages
                .sign_in(&form, &origin_of(&pending.value.grant.redirect_uri));
        }
        Checked::Ok(found, db_now) => (found, db_now),
    };
    let (found, db_now) = found;
    match state
        .kv
        .take(Bucket::Pending, &pending_key(&auth_request), pending.revision)
        .await
    {
        Ok(()) => {}
        Err(KvError::Conflict) => return restart(),
        Err(_) => return state.pages.unavailable(),
    }
    let max_age = tenant_values.session_max_age();
    let id = random_token();
    let key = session::session_key(ctx.id(), found.user_id, &id);
    let new_session = Session::new(now, db_now, found.user_type.clone(), max_age);
    if state
        .kv
        .create(Bucket::Sessions, &key, &new_session, max_age, SESSION_MAX_BYTES)
        .await
        .is_err()
    {
        return state.pages.unavailable();
    }
    if let Err(error) = state.core.record_login(ctx.id(), found.user_id).await {
        tracing::warn!(%error, "recording the login failed; the sign-in stands");
    }
    tracing::info!(
        target: "security",
        action = "sign_in.succeeded",
        tenant_id = %ctx.id(),
        user_id = %found.user_id,
        "sign-in"
    );
    let location = match issue_code(
        &state,
        &ctx,
        &pending.value.grant,
        subject_of_match(&found),
        &new_session,
        key,
    )
    .await
    {
        Ok(location) => location,
        Err(_) => return state.pages.unavailable(),
    };
    let mut response = redirect(StatusCode::SEE_OTHER, &location);
    set_cookie(&mut response, &spec.set(&format!("{}.{id}", found.user_id), max_age));
    response
}
