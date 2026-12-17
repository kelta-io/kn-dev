//! Back-channel logout (OpenID Connect Back-Channel Logout 1.0; kn-dev spec p10/14 R18 to R27):
//! `POST I/federation/backchannel-logout/<provider>`, the relying-party endpoint a provider posts
//! a signed `logout_token` to when a person ends their session there (or the directory removes
//! them). A **security path** (all of kn-identity).
//!
//! The endpoint is public (no cookie is read, no CORS). Every failure answers the same `400
//! {"error":"invalid_request"}` after the failure floor, so nothing tells which check failed or
//! whether a user exists. A token that names no known identity or session is a success that
//! changes nothing. Ending a session is the revoke procedure by `Session(public_sid)` with the
//! reason `idp-logout`, under the user's lock, with the markers the edge reads; the user, the
//! link and every other session are untouched.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use kn_service::RequestId;
use serde_json::json;
use tokio::time::Instant;
use uuid::Uuid;

use super::{idtoken, jwks};
use crate::audit::Staged;
use crate::audit::attempt::{Attempt, detach};
use crate::audit::coalesce::Extra;
use crate::audit::events;
use crate::core_client::sign_in::{OIDC_KIND, OidcProvider, SignInMethod};
use crate::oidc::signin::form_data;
use crate::session::{self, Session};
use crate::store::kv::{Bucket, KvError};
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql;
use crate::web::{AppState, TenantCtx, resolve};

/// `I/federation/backchannel-logout/<provider name>`.
pub const PATH: &str = "/federation/backchannel-logout/";

/// The reason a refused token is audited under (`sign-in.failed`).
pub const REFUSED: &str = "backchannel-logout-invalid";

/// The most pointers of one tenant's sessions a `sid`-only token may read before it stops: a bound
/// on the tenant listing (R22).
const SID_SCAN_USERS: usize = 100_000;

/// The KV key of a seen `jti` (R20): `bl.<sha256(jti)>`.
pub fn replay_key(jti: &str) -> String {
    format!("bl.{}", crate::util::sha256_hex(jti.as_bytes()))
}

/// `POST I/federation/backchannel-logout/{provider}` (form `logout_token`).
pub async fn logout(
    State(state): State<AppState>,
    Path((slug, provider)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let task = state.clone();
    detach(&state, started, &request_id, answer_unavailable, move |attempt| {
        attempt_logout(task, attempt, ctx, headers, provider, body)
    })
    .await
}

/// Any storage failure is the `503` answer; the cause is not told.
fn failed<E>(_: E) {}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Every refusal: one `400` with no detail.
fn invalid() -> Response {
    no_store(
        (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            json!({"error": "invalid_request"}).to_string(),
        )
            .into_response(),
    )
}

/// A KV or database failure.
fn answer_unavailable() -> Response {
    no_store(StatusCode::SERVICE_UNAVAILABLE.into_response())
}

fn ok() -> Response {
    no_store(StatusCode::OK.into_response())
}

/// The provider's `oidc` method (any user type: the endpoint serves a provider, not a page).
fn provider_of<'a>(
    data: &'a crate::core_client::sign_in::SignInData,
    name: &str,
) -> Option<(&'a SignInMethod, &'a OidcProvider)> {
    data.methods
        .iter()
        .filter(|m| m.kind == OIDC_KIND && m.provider.as_deref() == Some(name))
        .find_map(|m| m.oidc.as_ref().map(|p| (m, p)))
}

#[allow(clippy::too_many_lines)]
async fn attempt_logout(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    provider_name: String,
    body: axum::body::Bytes,
) -> Response {
    if !attempt.admit(&ctx, &headers).await {
        return answer_unavailable();
    }
    let Some(tenant_id) = ctx.tenant_id() else {
        return answer_unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        return answer_unavailable();
    };
    let values = state.settings.platform();
    let backchannel = values.backchannel();
    let refuse = |why: &'static str| {
        let (attempt, tenant_values, provider_name) = (&attempt, &tenant_values, &provider_name);
        async move {
            crate::metrics::backchannel(why);
            let extra = Extra {
                provider: Some(provider_name.clone()),
                ..Extra::default()
            };
            if !super::flow::refused(attempt, tenant_values, REFUSED, None, None, extra).await {
                return answer_unavailable();
            }
            invalid()
        }
    };
    if body.len() > backchannel.max_bytes {
        return refuse("too-large").await;
    }
    let Ok(text) = std::str::from_utf8(&body) else {
        return refuse("malformed").await;
    };
    let form = crate::web::pairs(text);
    let Some(token) = crate::web::single(&form, "logout_token")
        .ok()
        .flatten()
        .filter(|t| !t.is_empty())
    else {
        return refuse("malformed").await;
    };
    // R20: the provider is ready, enabled by a method, and has `backchannelLogout: true`.
    let Some(data) = form_data(&state, &ctx, &headers, Default::default()).await else {
        return answer_unavailable();
    };
    let Some((_, provider)) = provider_of(&data, &provider_name).filter(|(_, p)| p.backchannel_logout) else {
        return refuse("not-enabled").await;
    };
    let parsed = match idtoken::parse(token, &provider.id_token_signing_algs) {
        Ok(parsed) => parsed,
        Err(_) => return refuse("alg").await,
    };
    let Some(kty) = idtoken::kty_of(&parsed.alg) else {
        return refuse("alg").await;
    };
    let federation = tenant_values.federation();
    let out = state
        .federation
        .outbound(values.egress_policy(), federation.timeout, federation.max_bytes);
    let now = state.clock.now();
    let ages = jwks::Ages {
        max_age: federation.jwks_max_age,
        min_refetch: federation.jwks_min_refetch,
    };
    let key = match state
        .federation
        .jwks
        .key(
            &out,
            ctx.id(),
            &provider.jwks_uri,
            parsed.kid.as_deref(),
            kty,
            &parsed.alg,
            now,
            ages,
        )
        .await
    {
        Ok(key) => key,
        // R21: a provider that cannot be reached is not a verdict on the token, but the answer
        // does not tell either: the provider may post again.
        Err(_) => return refuse("keys").await,
    };
    let logout = match idtoken::check_logout(
        parsed,
        key.as_ref(),
        &provider.issuer,
        &provider.client_id,
        now,
        federation.skew,
        backchannel.max_age,
    ) {
        Ok(logout) => logout,
        Err(check) => return refuse(check).await,
    };
    // R20: the `jti` is taken once; a replay is a failure.
    let ttl = backchannel.max_age.saturating_mul(2);
    let seen = json!({"expiresAt": now.as_second().saturating_add(i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX))});
    match state
        .kv
        .create(Bucket::Challenges, &replay_key(logout.jti.expose()), &seen, ttl, 128)
        .await
    {
        Ok(_) => {}
        Err(KvError::Exists | KvError::Conflict) => return refuse("replay").await,
        Err(_) => return answer_unavailable(),
    }
    // R22: the sessions the token names.
    let sub = logout.subject.as_ref().map(|s| s.expose().as_str());
    let sid = logout.sid.as_ref().map(|s| s.expose().as_str());
    match end_sessions(&state, &ctx, &attempt, &provider_name, &provider.issuer, sub, sid).await {
        Ok(ended) => {
            crate::metrics::backchannel(if ended > 0 { "ended" } else { "none" });
            ok()
        }
        Err(()) => answer_unavailable(),
    }
}

/// Ends the sessions of the link of (`issuer`, `sub`) whose `sid` matches (or every one without a
/// `sid`), or with `sid` only every session of the provider with that `sid`. Returns how many.
async fn end_sessions(
    state: &AppState,
    ctx: &TenantCtx,
    attempt: &Attempt,
    provider: &str,
    issuer: &str,
    sub: Option<&str>,
    sid: Option<&str>,
) -> Result<usize, ()> {
    let scope = ctx.scope().ok_or(())?;
    // The users to look at: the link's user, or (sid only) every user with a session.
    let mut users: Vec<Uuid> = Vec::new();
    if let Some(sub) = sub {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:federation/backchannel"))
            .await
            .map_err(failed)?;
        let found = crate::store::sql::federation::by_subject(&mut tx, issuer, sub)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        match found {
            Some(link) if link.provider == provider => users.push(link.user_id),
            _ => return Ok(0),
        }
    } else {
        let all = session::users_with_sessions(&state.kv, ctx.id())
            .await
            .map_err(failed)?;
        users.extend(all.into_iter().take(SID_SCAN_USERS));
    }
    let mut total = 0;
    for user in users {
        total += end_for_user(state, ctx, attempt, &scope, provider, issuer, user, sub, sid).await?;
    }
    Ok(total)
}

#[allow(clippy::too_many_arguments)]
async fn end_for_user(
    state: &AppState,
    ctx: &TenantCtx,
    attempt: &Attempt,
    scope: &kn_db::TenantScope,
    provider: &str,
    issuer: &str,
    user: Uuid,
    sub: Option<&str>,
    sid: Option<&str>,
) -> Result<usize, ()> {
    let now = state.clock.now();
    let mut tx = state
        .db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:federation/backchannel"))
        .await
        .map_err(failed)?;
    let lock = sql::lock_user(&mut tx, user).await.map_err(failed)?;
    // The user's links to this provider's issuer: a session is the provider's when its identity
    // is one of them.
    let links: Vec<Uuid> = crate::store::sql::federation::of_user(&mut tx, user)
        .await
        .map_err(failed)?
        .into_iter()
        .filter(|l| l.provider == provider && l.issuer == issuer)
        .map(|l| l.id)
        .collect();
    let listed = session::list(&state.kv, ctx.id(), user, now).await.map_err(failed)?;
    let mut revocations = Revocations::new();
    let mut keys = Vec::new();
    for listed in listed {
        let Some(found) = listed.value else { continue };
        if !named(&found, &links, sub.is_some(), sid) {
            continue;
        }
        revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::Session(found.public_sid),
                Reason::IdpLogout,
            )
            .await
            .map_err(failed)?;
        keys.push(listed.key);
    }
    if keys.is_empty() {
        tx.commit().await.map_err(failed)?;
        return Ok(0);
    }
    let mut staged = Staged::new();
    let event = attempt
        .stamp(events::backchannel_logout(
            user,
            provider,
            u32::try_from(keys.len()).unwrap_or(u32::MAX),
            sid.is_some(),
        ))
        .build()
        .map_err(failed)?;
    staged.enqueue(&state.audit, &mut tx, event).await.map_err(failed)?;
    for key in &keys {
        session::purge(&state.kv, &tx, &lock, key).await.map_err(failed)?;
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(failed)?;
    crate::metrics::sessions_ended(Reason::IdpLogout.as_str(), keys.len());
    Ok(keys.len())
}

/// Whether the token names `session` (R22, R27): it was opened by one of the provider's links,
/// and either the token carries `sub` and no `sid` (every session of the link), or its `sid`
/// equals the session's `idpSid`. A `sid`-only token ends only a session that recorded a `sid`.
fn named(session: &Session, links: &[Uuid], has_sub: bool, sid: Option<&str>) -> bool {
    if !session.federated_identity.is_some_and(|id| links.contains(&id)) {
        return false;
    }
    match sid {
        Some(sid) => session.idp_sid.as_deref() == Some(sid),
        None => has_sub,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(link: Option<Uuid>, sid: Option<&str>) -> Session {
        let now = jiff::Timestamp::UNIX_EPOCH;
        let mut s = Session::new(now, now, "INTERNAL".to_owned(), std::time::Duration::from_secs(60));
        s.federated_identity = link;
        s.idp_sid = sid.map(str::to_owned);
        s
    }

    /// R22, R27: which sessions a token names.
    #[test]
    fn a_token_names_only_its_providers_sessions() {
        let link = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let links = [link];
        // sub only: every session of the link, whatever its sid.
        assert!(named(&session(Some(link), Some("a")), &links, true, None));
        assert!(named(&session(Some(link), None), &links, true, None));
        // sub and sid: only that sid.
        assert!(named(&session(Some(link), Some("a")), &links, true, Some("a")));
        assert!(!named(&session(Some(link), Some("b")), &links, true, Some("a")));
        assert!(!named(&session(Some(link), None), &links, true, Some("a")));
        // sid only: a session with no recorded sid ends nothing (R27).
        assert!(!named(&session(Some(link), None), &links, false, Some("a")));
        assert!(named(&session(Some(link), Some("a")), &links, false, Some("a")));
        // Another link, a password session: never.
        assert!(!named(&session(Some(other), Some("a")), &links, true, None));
        assert!(!named(&session(None, Some("a")), &links, true, Some("a")));
    }

    #[test]
    fn the_replay_key_hides_the_jti() {
        let key = replay_key("abc");
        assert!(key.starts_with("bl."));
        assert!(!key.contains("abc"));
        assert_eq!(key.len(), 3 + 64);
    }
}
