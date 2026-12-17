//! Refresh tokens, the refresh grant and the refresh cookie (spec p1/09b → Refresh grant,
//! Refresh tokens, Refresh cookie).
//!
//! A refresh token is 32 bytes from the OS CSPRNG, base64url; only its SHA-256 is stored, and it
//! works exactly once (Q5). Spending one issues the next generation of its grant (rotation);
//! presenting a spent one revokes the grant (reuse, C1). A client with `refreshTokenCookie` gets
//! its token in an `HttpOnly` cookie on the tenant issuer's `/oauth2/` path instead of the body.

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use jiff::Timestamp;
use kn_config::Secret;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::audit::{Staged, events};
use crate::clients::Client;
use crate::config::IssuerBase;
use crate::core_client::{CoreError, LoginMatch};
use crate::oidc::claims::{Issue, Issued, Subject, issue};
use crate::oidc::token::TokenError;
use crate::session::{self, read_cookie};
use crate::settings::Values;
use crate::store::revoke::{Reason, Revocations, RevokeError, Selector};
use crate::store::sql::{self, NextGeneration, RefreshRow};
use crate::util::{b64url, random_bytes, sha256};
use crate::web::{Identity, TenantCtx, json_no_store};

/// The refresh cookie's name on an `https` issuer base.
pub const COOKIE_SECURE: &str = "__Secure-kn_rt";
/// Its name on an `http` loopback issuer base (dev and test stacks, 09a C30).
pub const COOKIE_PLAIN: &str = "kn_rt";

/// The one body of a dead, foreign or unknown refresh token (finding 11): the answer does not
/// tell a live family from a dead one.
pub const DEAD_TOKEN: &str = "The refresh token is not valid.";

/// A new refresh token: its value, sent once, and the hash that is stored.
pub struct NewToken {
    /// The value (43 characters, base64url).
    pub value: Secret<String>,
    /// SHA-256 of the value.
    pub hash: Secret<[u8; 32]>,
}

impl std::fmt::Debug for NewToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NewToken(..)")
    }
}

/// A new token from the OS CSPRNG.
pub fn new_token() -> NewToken {
    let value = b64url(&random_bytes::<32>());
    let hash = sha256(value.as_bytes());
    NewToken {
        value: Secret::new(value),
        hash: Secret::new(hash),
    }
}

/// The stored hash of a presented token.
pub fn hash_of(presented: &Secret<String>) -> Secret<[u8; 32]> {
    Secret::new(sha256(presented.expose().as_bytes()))
}

/// A refresh token's lifetimes when issued at `now`: `(token, family)`. The family ends at
/// `family_end`, or now + `identity.refresh.max-age-seconds` for a new family; the token at the
/// earlier of now + `identity.refresh.idle-timeout-seconds` and the family's end (R6, C3).
pub fn lifetimes(values: &Values, now: Timestamp, family_end: Option<Timestamp>) -> (Timestamp, Timestamp) {
    lifetimes_of(values, None, now, family_end)
}

/// [`lifetimes`] for `client`: a connected app's own limits (kn-dev spec p10/15 R5) shorten the
/// tenant's, never lengthen them. A family already started keeps the end it has.
pub fn lifetimes_for(
    values: &Values,
    client: &Client,
    now: Timestamp,
    family_end: Option<Timestamp>,
) -> (Timestamp, Timestamp) {
    lifetimes_of(values, client.app.as_ref(), now, family_end)
}

fn lifetimes_of(
    values: &Values,
    app: Option<&crate::clients::AppLink>,
    now: Timestamp,
    family_end: Option<Timestamp>,
) -> (Timestamp, Timestamp) {
    let shorter = |tenant: std::time::Duration, own: Option<u64>| {
        own.map_or(tenant, |seconds| tenant.min(std::time::Duration::from_secs(seconds)))
    };
    let max_age = shorter(values.refresh_max_age(), app.and_then(|a| a.refresh_max_age_seconds));
    let idle_limit = shorter(values.refresh_idle(), app.and_then(|a| a.refresh_idle_seconds));
    let family = family_end.unwrap_or_else(|| now + max_age);
    let idle = now + idle_limit;
    (idle.min(family), family)
}

fn seconds_until(at: Timestamp, now: Timestamp) -> u64 {
    u64::try_from(at.as_second().saturating_sub(now.as_second())).unwrap_or(0)
}

/// The refresh cookie of one tenant issuer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshCookie {
    /// `__Secure-kn_rt`, or `kn_rt` on an `http` issuer base.
    pub name: &'static str,
    /// `Secure`.
    pub secure: bool,
    /// `<path of I>/oauth2/`, or `/oauth2/` on a custom host (kn-dev spec p9/10 R28).
    pub path: String,
}

impl RefreshCookie {
    /// The cookie of `ctx`'s issuer. A request the edge forwarded from an `ACTIVE` custom host of
    /// the issuer's tenant (`ctx.custom_host`, kn-dev spec p9/10 R28) gets the same cookie at
    /// `Path=/oauth2/` on that host: the browser sent the call to `https://<host>/oauth2/…`, so
    /// the cookie lives on that host only (no `Domain`, as everywhere).
    pub fn of(state: &Identity, ctx: &TenantCtx) -> Self {
        if ctx.custom_host.is_some() {
            Self::new(&state.issuer, "")
        } else {
            Self::new(&state.issuer, &ctx.issuer_path)
        }
    }

    /// The cookie of the tenant issuer whose path is `issuer_path`, under `base`: its name and
    /// `Secure` come from the base's scheme only, never from a forwarded header (09a C30).
    pub fn new(base: &IssuerBase, issuer_path: &str) -> Self {
        let secure = base.is_secure();
        Self {
            name: if secure { COOKIE_SECURE } else { COOKIE_PLAIN },
            secure,
            path: format!("{issuer_path}/oauth2/"),
        }
    }

    fn attributes(&self, max_age: u64) -> String {
        let mut out = format!("; Path={}; Max-Age={max_age}; HttpOnly; SameSite=Strict", self.path);
        if self.secure {
            out.push_str("; Secure");
        }
        out
    }

    /// `Set-Cookie` holding `token` until `expires_at`.
    pub fn set(&self, token: &Secret<String>, expires_at: Timestamp, now: Timestamp) -> String {
        format!(
            "{}={}{}",
            self.name,
            token.expose(),
            self.attributes(seconds_until(expires_at, now))
        )
    }

    /// `Set-Cookie` that clears it.
    pub fn clear(&self) -> String {
        format!("{}={}", self.name, self.attributes(0))
    }

    /// The token the browser sent, if sent once.
    pub fn read(&self, headers: &HeaderMap) -> Option<Secret<String>> {
        read_cookie(headers, self.name)
            .filter(|v| !v.is_empty())
            .map(Secret::new)
    }
}

/// The cookie client's `Origin` rule: the request carries an `Origin` that is `I`'s own, listed
/// in `identity.cors.allowed-origins`, or `https://<host>` of an `ACTIVE` custom host of `ctx`'s
/// tenant (kn-dev spec p9/10 R28; never another tenant's); otherwise nothing is read, redeemed or
/// spent.
pub fn origin_allowed(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) else {
        return false;
    };
    origin == state.issuer.origin()
        || state.settings.platform().cors_origins().iter().any(|o| o == origin)
        || state.hosts.is_origin_of(ctx.id(), origin)
}

/// A response's `Set-Cookie`.
pub fn with_cookie(mut response: Response, cookie: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// The token answer (R2, R7, C19): `refresh_token` in the body, or for a cookie client the
/// cookie and `refresh_expires_in`. `id_token` only when the scope holds `openid`.
pub fn token_answer(
    client: &Client,
    cookie: &RefreshCookie,
    tokens: &Issued,
    scope: &[String],
    refresh: Option<(&NewToken, Timestamp)>,
    now: Timestamp,
) -> Response {
    let mut body = json!({
        "access_token": tokens.access_token,
        "token_type": "Bearer",
        "expires_in": tokens.expires_in,
        "scope": scope.join(" "),
    });
    if scope.iter().any(|s| s == "openid")
        && let Value::Object(map) = &mut body
    {
        map.insert("id_token".into(), Value::String(tokens.id_token.clone()));
    }
    let mut set_cookie = None;
    if let (Some((token, expires_at)), Value::Object(map)) = (refresh, &mut body) {
        if client.refresh_token_cookie {
            map.insert("refresh_expires_in".into(), json!(seconds_until(expires_at, now)));
            set_cookie = Some(cookie.set(&token.value, expires_at, now));
        } else {
            map.insert("refresh_token".into(), Value::String(token.value.expose().clone()));
        }
    }
    let response = json_no_store(StatusCode::OK, &body);
    match set_cookie {
        Some(c) => with_cookie(response, &c),
        None => response,
    }
}

/// A refused refresh: the answer and the metric's outcome. Every `invalid_grant` also clears
/// a cookie client's refresh cookie.
#[derive(Debug)]
enum Refused {
    /// The answer and its outcome label.
    Error { error: TokenError, outcome: &'static str },
}

fn dead() -> Refused {
    Refused::Error {
        error: TokenError::BadRequest("invalid_grant", DEAD_TOKEN),
        outcome: "invalid_grant",
    }
}

fn unavailable() -> Refused {
    Refused::Error {
        error: TokenError::Unavailable,
        outcome: "unavailable",
    }
}

fn bad_request(error: &'static str, description: &'static str) -> Refused {
    Refused::Error {
        error: TokenError::BadRequest(error, description),
        outcome: error,
    }
}

/// What a refresh request asks beyond its token.
#[derive(Clone, Copy, Debug, Default)]
pub struct Asked<'a> {
    /// `scope`.
    pub scope: Option<&'a str>,
    /// `resource`, normalized (kn-dev spec p8/07 C13).
    pub resource: Option<&'a str>,
    /// `org_assignment`: the switch (kn-dev spec p9/02 R19).
    pub org_assignment: Option<&'a str>,
}

/// R20's one description for every target that is not a live assignment of the grant's user.
const NOT_A_TARGET: &str = "The assignment is not one of the user's.";

/// The refresh grant, after client authentication named and authenticated `client` (steps
/// 2–10). Every `invalid_grant` clears the refresh cookie of a cookie client.
pub async fn grant(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    client: &Client,
    presented_param: Option<Secret<String>>,
    asked: Asked<'_>,
) -> Response {
    let cookie = RefreshCookie::of(state, ctx);
    match run(state, ctx, headers, client, &cookie, presented_param, asked).await {
        Ok((response, retried)) => {
            crate::metrics::refresh(if retried { "retried" } else { "rotated" });
            response
        }
        Err(Refused::Error { error, outcome }) => {
            crate::metrics::refresh(outcome);
            let clear = client.refresh_token_cookie && matches!(error, TokenError::BadRequest("invalid_grant", _));
            let response = error.into_response();
            if clear {
                with_cookie(response, &cookie.clear())
            } else {
                response
            }
        }
    }
}

#[allow(clippy::too_many_lines, reason = "the spec's ten steps, in order")]
async fn run(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    client: &Client,
    cookie: &RefreshCookie,
    presented_param: Option<Secret<String>>,
    asked: Asked<'_>,
) -> Result<(Response, bool), Refused> {
    let scope_param = asked.scope;
    // 2. The client may refresh.
    if !client.refresh_tokens {
        return Err(bad_request(
            "unauthorized_client",
            "The client may not use refresh tokens.",
        ));
    }
    // 2a. Kn-dev spec p9/02 R19: only a first-party client switches; a target that is no id is
    // no assignment of the user (R20). Nothing is spent.
    let switch = match asked.org_assignment {
        None => None,
        Some(_) if !client.first_party => {
            return Err(bad_request(
                "invalid_request",
                "This client may not switch assignments; re-authorize with prompt=select_account.",
            ));
        }
        Some(text) => Some(Uuid::parse_str(text).map_err(|_| bad_request("invalid_target", NOT_A_TARGET))?),
    };
    // 3. The token: the cookie for a cookie client (its Origin already checked), else the body.
    let presented = if client.refresh_token_cookie {
        if presented_param.is_some() {
            return Err(bad_request(
                "invalid_request",
                "This client's refresh token is a cookie, never a parameter.",
            ));
        }
        cookie
            .read(headers)
            .ok_or_else(|| bad_request("invalid_request", "The refresh cookie is missing."))?
    } else {
        match presented_param.filter(|t| !t.expose().is_empty()) {
            Some(token) => token,
            None => return Err(bad_request("invalid_request", "refresh_token is required.")),
        }
    };
    let hash = hash_of(&presented);
    drop(presented);
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let now = state.clock.now();

    // 4. Find it, without a lock.
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/refresh"))
        .await
        .map_err(|_| unavailable())?;
    let found = sql::refresh_token(&mut tx, &hash).await.map_err(|_| unavailable())?;
    tx.commit().await.map_err(|_| unavailable())?;
    let Some(row) = found else {
        return Err(dead());
    };
    let grant = &row.grant;
    // 5. Another client's token: nothing revoked.
    if grant.client_id != client.client_id {
        tracing::info!(target: "security", action = "refresh.client_mismatch", tenant_id = %ctx.id(), user_id = %grant.user_id, client_id = %crate::clients::url::log_id(&client.client_id), grant_id = %grant.id, "a refresh token was presented by another client");
        return Err(dead());
    }
    // 6. Revoked, spent (reuse) or expired.
    if grant.revoked_at.is_some() {
        tracing::info!(target: "security", action = "refresh.revoked_grant_presented", tenant_id = %ctx.id(), user_id = %grant.user_id, client_id = %crate::clients::url::log_id(&grant.client_id), grant_id = %grant.id, "a refresh token of a revoked grant was presented");
        return Err(dead());
    }
    // 6a. A bound family's proof (kn-dev spec p8/03 R8), before anything is spent: none, or a
    // bad one, spends nothing; another key's on a live, unspent token ends the family.
    let same_key = match grant.dpop_jkt.as_deref() {
        None => None,
        Some(jkt) => {
            let presented = super::token::dpop_proof(state, ctx, headers)
                .await
                .map_err(|error| Refused::Error {
                    outcome: error.outcome(),
                    error,
                })?;
            Some(crate::util::ct_eq(presented.as_bytes(), jkt.as_bytes()))
        }
    };
    if same_key == Some(false) && row.rotated_at.is_none() && !expired(&row, now) {
        mismatch(state, ctx, &row).await?;
        return Err(Refused::Error {
            error: TokenError::BadRequest("invalid_grant", DEAD_TOKEN),
            outcome: "dpop_mismatch",
        });
    }
    // 6b. A spent token is reuse, except a bound family's retry by its own key (R9), which
    // step 9 decides under the lock.
    let window = state.settings.platform().refresh_retry_window();
    let retry = same_key == Some(true) && row.rotated_at.is_some() && !window.is_zero();
    if row.rotated_at.is_some() && !retry {
        reuse(state, ctx, &row).await?;
        return Err(Refused::Error {
            error: TokenError::BadRequest("invalid_grant", DEAD_TOKEN),
            outcome: "reuse",
        });
    }
    if expired(&row, now) {
        return Err(dead());
    }
    // 7. A narrower scope, never a wider one.
    let token_scope = match scope_param {
        None => grant.scope.clone(),
        Some(text) => {
            let asked: Vec<String> = text.split(' ').filter(|s| !s.is_empty()).map(str::to_owned).collect();
            if asked.is_empty() || !asked.iter().all(|s| grant.scope.contains(s)) {
                return Err(bad_request("invalid_scope", "The scope is wider than the grant's."));
            }
            asked
        }
    };
    // 7b. A connected app's grant still fits its app (kn-dev spec p5/08 C10): a scope the app no
    // longer lists ends the family. A missing or inactive app is no client here (step 1), and
    // its reconciliation revokes the family.
    if client.app.is_some() && !grant.scope.iter().all(|s| client.scopes.contains(s)) {
        revoke(
            state,
            ctx,
            grant.user_id,
            Selector::Grant(grant.id),
            Reason::ClientChanged,
        )
        .await?;
        return Err(dead());
    }
    // 7c. Kn-dev spec p8/07 C13: a resource grant keeps its resource; another is
    // `invalid_target`.
    if let Some(asked) = asked.resource
        && grant.resource.as_deref() != Some(asked)
    {
        return Err(bad_request("invalid_target", "The resource is not the grant's."));
    }
    // 8. The user, from current data; no database lock is held during these calls.
    // Kn-dev spec p8/07 C13: a resource grant's route, by core's read without the caller: gone
    // ends the family (`resource-gone`), core down revokes nothing.
    if let Some(resource) = grant.resource.as_deref() {
        match crate::consent::read_resource(state, ctx.id(), resource, None).await {
            crate::consent::ResourceRead::Found(_) => {}
            crate::consent::ResourceRead::Refused(_) => {
                revoke(
                    state,
                    ctx,
                    grant.user_id,
                    Selector::Grant(grant.id),
                    Reason::ResourceGone,
                )
                .await?;
                return Err(dead());
            }
            crate::consent::ResourceRead::Unavailable => return Err(unavailable()),
        }
    }
    let subject = match current_user(state, ctx, grant.user_id, grant.created_at).await {
        Ok(Ok(subject)) => subject,
        Ok(Err(reason)) => {
            revoke(state, ctx, grant.user_id, Selector::Grant(grant.id), reason).await?;
            return Err(dead());
        }
        Err(()) => return Err(unavailable()),
    };
    // 9. Rotate under the user lock.
    let values = state
        .settings
        .tenant(ctx.tenant_id().ok_or_else(unavailable)?)
        .await
        .map_err(|_| unavailable())?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/refresh"))
        .await
        .map_err(|_| unavailable())?;
    let lock = sql::lock_user(&mut tx, grant.user_id)
        .await
        .map_err(|_| unavailable())?;
    let Some(locked) = sql::refresh_token_for_update(&mut tx, &lock, row.token_id)
        .await
        .map_err(|_| unavailable())?
    else {
        return Err(dead());
    };
    if locked.grant.revoked_at.is_some() {
        return Err(dead());
    }
    let issued_at = sql::now(&mut tx).await.map_err(|_| unavailable())?;
    // The generation this rotation spends: the presented one, or a retry's unused successor.
    let mut spent = (row.token_id, locked.generation);
    if locked.rotated_at.is_some() {
        let successor = if retry {
            retry_successor(&mut tx, &lock, &locked, issued_at, window).await?
        } else {
            None
        };
        let Some(successor) = successor else {
            // A concurrent rotation won, or the retry's conditions do not hold: this is a reuse.
            reuse_locked(state, ctx, &locked, tx, lock).await?;
            return Err(Refused::Error {
                error: TokenError::BadRequest("invalid_grant", DEAD_TOKEN),
                outcome: "reuse",
            });
        };
        sql::supersede(&mut tx, &lock, successor.token_id)
            .await
            .map_err(|_| unavailable())?;
        spent = (successor.token_id, successor.generation);
    }
    // The expiry again, idle and absolute, on the database clock under the lock: step 6 read
    // it on this process's clock before the core calls of step 8.
    if expired(&locked, issued_at) {
        return Err(dead());
    }
    // 9a. Kn-dev spec p9/02 R23: the grant's binding, re-read with the user under the lock; not
    // live, or bound at or before its cutoff, ends the grant. R20: a switch's target too.
    let held = locked.grant.binding;
    let read = bound_principal(state, ctx, grant.user_id, held.assignment).await?;
    let judged = read.as_ref().map_or(Err(Reason::AssignmentRemoved), |read| {
        crate::assignments::judge_principal(read, held, locked.grant.bound_at)
    });
    let (Ok(()), Some(read)) = (judged, read) else {
        let reason = judged.err().unwrap_or(Reason::AssignmentRemoved);
        let mut revocations = Revocations::new();
        revocations
            .revoke(&state.outbox, &mut tx, &lock, Selector::Grant(grant.id), reason)
            .await
            .map_err(|_| unavailable())?;
        revocations.commit(&state.outbox, tx).await.map_err(|_| unavailable())?;
        return Err(dead());
    };
    let (read, binding) = match switch {
        None => (read, held),
        Some(target) => {
            let Some(read) = bound_principal(state, ctx, grant.user_id, target).await? else {
                return Err(bad_request("invalid_target", NOT_A_TARGET));
            };
            let target = match read.assignment.as_ref() {
                Some(a) if a.id == target => crate::assignments::Bound {
                    assignment: a.id,
                    node: a.org_node_id,
                },
                _ => return Err(bad_request("invalid_target", NOT_A_TARGET)),
            };
            if crate::assignments::judge_principal(&read, target, issued_at).is_err() {
                return Err(bad_request("invalid_target", NOT_A_TARGET));
            }
            // R20, R33 with kn-dev spec p9/09 R26 to R28: the grant's sign-in method (R34: the one
            // it recorded) allows the target (its profile, node path and `allowedMethods`, from
            // core's lookup), and the grant's `amr` meets its MFA rule and its node's.
            let method = crate::assignments::picker::method_of(state, ctx, locked.grant.method_record())
                .await
                .map_err(|_| unavailable())?;
            let live = crate::assignments::live_of_user(state, ctx.id(), grant.user_id)
                .await
                .map_err(|_| unavailable())?;
            let satisfied = match (method.as_ref(), live.iter().find(|a| a.id == target.assignment)) {
                (Some(method), Some(assignment)) => {
                    crate::assignments::allowed(method, &read.user_type, assignment)
                        && !crate::assignments::needs_step_up(
                            method,
                            crate::mfa::rule::Target::assignment(assignment),
                            &grant.amr,
                        )
                }
                _ => false,
            };
            if !satisfied {
                return Err(bad_request(
                    "insufficient_user_authentication",
                    "The sign-in does not satisfy this assignment; re-authorize with prompt=select_account.",
                ));
            }
            (read, target)
        }
    };
    let subject = subject.bound(
        crate::assignments::Pick {
            assignment: binding.assignment,
            node: binding.node,
            at: issued_at,
        },
        read.profile_id,
        read.profile_name.clone(),
    );
    // 9b. Consent (kn-dev spec p5/09 C9): an app that requires it holds the user's consent for
    // the grant's scopes, read under the lock. A family without it (a withdrawal, consent turned
    // on, a family older than the consent) ends here, reason `consent-missing`.
    // 9c (kn-dev spec p8/07 C13): a URL client's setting and hosts, read under the lock: off or
    // outside ends the family, reason `client-not-allowed`.
    if client.url.is_some()
        && crate::clients::url::admit(
            &client.client_id,
            values.url_clients_enabled(),
            &state.settings.platform().url_client_hosts(),
            &values.url_client_hosts(),
        )
        .is_err()
    {
        let mut revocations = Revocations::new();
        revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::Grant(grant.id),
                Reason::ClientNotAllowed,
            )
            .await
            .map_err(|_| unavailable())?;
        revocations.commit(&state.outbox, tx).await.map_err(|_| unavailable())?;
        return Err(dead());
    }
    if client.consent
        && !crate::consent::consented(
            &mut tx,
            grant.user_id,
            &client.client_id,
            &grant.scope,
            grant.resource.as_deref(),
        )
        .await
        .map_err(|_| unavailable())?
    {
        let mut revocations = Revocations::new();
        revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::Grant(grant.id),
                Reason::ConsentMissing,
            )
            .await
            .map_err(|_| unavailable())?;
        revocations.commit(&state.outbox, tx).await.map_err(|_| unavailable())?;
        return Err(dead());
    }
    // R21: a switch rebinds the grant and revokes its live access tokens by token (and the
    // delegated grants sourced from them) before the rotation inserts the new one.
    let switched = if switch.is_some() {
        sql::rebind(&mut tx, &lock, grant.id, binding)
            .await
            .map_err(|_| unavailable())?;
        let mut revocations = Revocations::new();
        revocations
            .revoke_tokens(
                &state.outbox,
                &mut tx,
                &lock,
                grant.id,
                crate::store::revoke::TokenReason::AssignmentSwitch,
            )
            .await
            .map_err(|_| unavailable())?;
        Some(revocations)
    } else {
        None
    };
    let request = Issue {
        issuer: &ctx.issuer,
        tenant_id: ctx.id(),
        client,
        scope: &token_scope,
        subject: &subject,
        auth_time: grant.auth_time,
        nonce: None,
        sid: grant.session_sid,
        acr: grant.acr.as_deref(),
        amr: &grant.amr,
        issued_at,
    };
    let tokens = match grant.resource.as_deref() {
        Some(resource) => super::claims::issue_resource(&state.keys, &request, resource),
        None => issue(&state.keys, &request),
    };
    let next = new_token();
    let (refresh_expires_at, _) = lifetimes_for(&values, client, issued_at, grant.refresh_expires_at);
    sql::rotate(
        &mut tx,
        &lock,
        &NextGeneration {
            spent: spent.0,
            grant: grant.id,
            generation: spent.1 + 1,
            access_jti: tokens.access_jti,
            access_expires_at: tokens.access_expires_at,
            refresh_hash: Secret::new(*next.hash.expose()),
            refresh_expires_at,
        },
    )
    .await
    .map_err(|_| unavailable())?;
    let issue = crate::connected_apps::audit::UserIssue {
        grant_id: grant.id,
        jti: tokens.access_jti,
        grant_type: "refresh_token",
        scope: &token_scope,
        exp: tokens.access_expires_at,
        subject: grant.user_id,
    };
    if let Some(revocations) = switched {
        // R22's audit and the issue, one commit with the switch's revocations.
        let mut staged = Staged::new();
        let event = events::assignment_switched(
            grant.user_id,
            grant.id,
            &client.client_id,
            held.assignment,
            binding.assignment,
        )
        .build()
        .map_err(|_| unavailable())?;
        staged
            .enqueue(&state.audit, &mut tx, event)
            .await
            .map_err(|_| unavailable())?;
        let staged = crate::connected_apps::audit::stage_user_issue(
            &state.audit,
            &mut tx,
            client,
            &issue,
            values.app_audit_window(),
            staged,
        )
        .await
        .map_err(|_| unavailable())?;
        revocations
            .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
            .await
            .map_err(|_| unavailable())?;
        // R16.
        crate::assignments::record_use(state, ctx.id(), binding.assignment).await;
    } else {
        crate::connected_apps::audit::commit_user_issue(&state.audit, tx, client, &issue, values.app_audit_window())
            .await
            .map_err(|_| unavailable())?;
    }
    if client.app.is_some() {
        crate::metrics::connected_app_token("refresh_token", "issued");
    }
    // 10. The answer.
    let retried = spent.0 != row.token_id;
    Ok((
        token_answer(
            client,
            cookie,
            &tokens,
            &token_scope,
            Some((&next, refresh_expires_at)),
            issued_at,
        ),
        retried,
    ))
}

/// R9 of kn-dev spec p8/03, under the user lock: the successor a spent token of a bound family
/// may rotate from, when the presented token was never superseded, every later generation but the
/// newest was superseded by a retry, and the newest was never presented and was issued less than
/// `window` before `now` (database clock). `None` means the presentation is reuse.
async fn retry_successor(
    tx: &mut kn_db::TenantTx<'_>,
    lock: &sql::UserLock,
    presented: &RefreshRow,
    now: Timestamp,
    window: std::time::Duration,
) -> Result<Option<sql::Successor>, Refused> {
    let (superseded, later) = sql::successors_for_update(tx, lock, presented.grant.id, presented.generation)
        .await
        .map_err(|_| unavailable())?;
    let Some((newest, between)) = later.split_last() else {
        return Ok(None);
    };
    let fresh = now.duration_since(newest.created_at) < jiff::SignedDuration::try_from(window).unwrap_or_default();
    let holds = superseded.is_none()
        && newest.rotated_at.is_none()
        && newest.superseded_at.is_none()
        && between.iter().all(|s| s.superseded_at.is_some())
        && fresh;
    Ok(holds.then(|| newest.clone()))
}

/// The token's own expiry or its family's end has passed.
fn expired(row: &RefreshRow, now: Timestamp) -> bool {
    row.expires_at.is_none_or(|at| at <= now) || row.grant.refresh_expires_at.is_none_or(|at| at <= now)
}

/// The principal read with `assignment` (kn-dev spec p9/02 C14), under the caller's user lock:
/// `None` for a user core no longer has (no assignment of it is live); core down is `503`.
async fn bound_principal(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    assignment: Uuid,
) -> Result<Option<crate::core_client::Principal>, Refused> {
    match state
        .core
        .principal_at(ctx.id(), user, crate::core_client::At::Assignment(assignment))
        .await
    {
        Ok(read) => Ok(Some(read)),
        Err(CoreError::NotFound) => Ok(None),
        Err(_) => Err(unavailable()),
    }
}

/// Step 8: the principal (`ACTIVE`, no status change since the grant began), the tenant's
/// status change, then the lookup by the principal's current email for the claims (C4). `Ok(Err)`
/// names the revoke reason; `Err` is a core failure or timeout. The subject has no profile and
/// no binding: the caller binds it (kn-dev spec p9/02 R18).
pub(crate) async fn current_user(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    grant_created: Timestamp,
) -> Result<Result<Subject, Reason>, ()> {
    let principal = match state.core.principal(ctx.id(), user).await {
        Ok(p) => p,
        Err(CoreError::NotFound) => return Ok(Err(Reason::UserInactive)),
        Err(_) => return Err(()),
    };
    if principal.status != "ACTIVE" || principal.status_changed_at > grant_created {
        return Ok(Err(Reason::UserInactive));
    }
    let tenant_changed = state
        .tenants
        .by_id(ctx.id())
        .map_or(ctx.tenant.status_changed_at, |t| t.status_changed_at);
    if tenant_changed > grant_created {
        return Ok(Err(Reason::TenantInactive));
    }
    // Only a principal with a login has a refresh grant; one without (a service) is ended.
    let Some(email) = principal.email.as_deref() else {
        return Ok(Err(Reason::UserInactive));
    };
    let found: LoginMatch = match state.core.lookup(ctx.id(), email).await {
        Ok(m) => m,
        Err(CoreError::NotFound) => return Ok(Err(Reason::UserInactive)),
        Err(_) => return Err(()),
    };
    if found.user_id != user {
        return Ok(Err(Reason::UserInactive));
    }
    Ok(Ok(Subject {
        user_id: found.user_id,
        email: Some(found.email),
        profile_id: None,
        profile_name: None,
        user_type: found.user_type,
        display_name: found.display_name,
        email_verified: found.email_verified,
        binding: None,
    }))
}

/// Reuse of a spent token (C1): revoke the grant and say so.
/// The catalog name of the reuse event.
const TOKEN_REUSE: &str = "token.reuse-detected";

async fn reuse(state: &Identity, ctx: &TenantCtx, row: &RefreshRow) -> Result<(), Refused> {
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/refresh"))
        .await
        .map_err(|_| unavailable())?;
    let lock = sql::lock_user(&mut tx, row.grant.user_id)
        .await
        .map_err(|_| unavailable())?;
    reuse_locked(state, ctx, row, tx, lock).await
}

/// Reuse under the user lock, in one transaction (spec p1/09b step 6, p2/11 C19): revoke every grant
/// bound to the grant's session, or the grant alone without one; enqueue; purge the session;
/// commit. If the revoke found no live grant a concurrent presentation won, and this one writes
/// no event and no line. The purge cannot roll back, so it follows the lane check. Any failure
/// answers `503` with the grant live, and the next presentation of the spent token retries.
async fn reuse_locked(
    state: &Identity,
    ctx: &TenantCtx,
    row: &RefreshRow,
    mut tx: kn_db::TenantTx<'_>,
    lock: sql::UserLock,
) -> Result<(), Refused> {
    let grant = &row.grant;
    let selector = grant.session_sid.map_or(Selector::Grant(grant.id), Selector::Session);
    let mut revocations = Revocations::new();
    let revoked = revocations
        .revoke(&state.outbox, &mut tx, &lock, selector, Reason::RefreshReuse)
        .await
        .map_err(|_| unavailable())?;
    if revoked == 0 {
        tx.rollback().await.map_err(|_| unavailable())?;
        return Ok(());
    }
    // A closed lane counts and logs in `enqueue`; every other failure of the action does so here.
    let refused = || {
        state.audit.capacity().containment_refused(ctx.id(), TOKEN_REUSE);
        unavailable()
    };
    let event = events::token_reuse(
        grant.user_id,
        grant.id,
        &grant.client_id,
        u32::try_from(revoked).unwrap_or(u32::MAX),
    )
    .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
    .build()
    .map_err(|_| refused())?;
    let mut audit = Staged::new();
    match audit.enqueue(&state.audit, &mut tx, event).await {
        Ok(()) => {}
        Err(kn_audit::AuditError::LaneClosed(_)) => return Err(unavailable()),
        Err(_) => return Err(refused()),
    }
    if let Some(sid) = grant.session_sid {
        let listed = session::list(&state.kv, ctx.id(), grant.user_id, state.clock.now())
            .await
            .map_err(|_| refused())?;
        for entry in listed {
            if entry.value.as_ref().is_some_and(|session| session.public_sid == sid) {
                session::purge(&state.kv, &tx, &lock, &entry.key)
                    .await
                    .map_err(|_| refused())?;
            }
        }
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), audit, &state.audit)
        .await
        .map_err(|_| refused())?;
    log_reuse(ctx, row);
    Ok(())
}

/// The catalog name of the DPoP mismatch event.
const DPOP_MISMATCH: &str = "token.dpop-mismatch";

/// R8 of kn-dev spec p8/03: a bound family's live token with another key's proof left its
/// device. Under the user lock, in one transaction: the grant revoked (`dpop-mismatch`) and
/// `token.dpop-mismatch` on the containment lane. If the revoke found no live grant a concurrent
/// presentation won, and this one writes nothing. Any failure answers `503` with the grant live.
async fn mismatch(state: &Identity, ctx: &TenantCtx, row: &RefreshRow) -> Result<(), Refused> {
    let grant = &row.grant;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/refresh"))
        .await
        .map_err(|_| unavailable())?;
    let lock = sql::lock_user(&mut tx, grant.user_id)
        .await
        .map_err(|_| unavailable())?;
    let mut revocations = Revocations::new();
    let revoked = revocations
        .revoke(
            &state.outbox,
            &mut tx,
            &lock,
            Selector::Grant(grant.id),
            Reason::DpopMismatch,
        )
        .await
        .map_err(|_| unavailable())?;
    if revoked == 0 {
        tx.rollback().await.map_err(|_| unavailable())?;
        return Ok(());
    }
    let refused = || {
        state.audit.capacity().containment_refused(ctx.id(), DPOP_MISMATCH);
        unavailable()
    };
    let event = events::dpop_mismatch(
        grant.user_id,
        grant.id,
        &grant.client_id,
        u32::try_from(revoked).unwrap_or(u32::MAX),
    )
    .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
    .build()
    .map_err(|_| refused())?;
    let mut audit = Staged::new();
    match audit.enqueue(&state.audit, &mut tx, event).await {
        Ok(()) => {}
        Err(kn_audit::AuditError::LaneClosed(_)) => return Err(unavailable()),
        Err(_) => return Err(refused()),
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), audit, &state.audit)
        .await
        .map_err(|_| refused())?;
    tracing::warn!(target: "security", action = "refresh.dpop_key_mismatch", tenant_id = %ctx.id(), user_id = %grant.user_id, client_id = %crate::clients::url::log_id(&grant.client_id), grant_id = %grant.id, "a bound refresh token was presented with another key's proof; its grant is revoked");
    Ok(())
}

fn log_reuse(ctx: &TenantCtx, row: &RefreshRow) {
    tracing::warn!(target: "security", action = "refresh.reuse_detected", tenant_id = %ctx.id(), user_id = %row.grant.user_id, client_id = %crate::clients::url::log_id(&row.grant.client_id), grant_id = %row.grant.id, generation = row.generation, "a spent refresh token was presented again; its grant is revoked");
}

/// Revokes in a new transaction of its own, under `user`'s lock.
async fn revoke(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    selector: Selector<'_>,
    reason: Reason,
) -> Result<(), Refused> {
    revoke_in_own_tx(state, ctx, user, selector, reason)
        .await
        .map_err(|_| unavailable())
}

/// Runs the revoke procedure in a `TenantTx` of its own under `user`'s lock and commits it
/// through kn-identity's outbox.
///
/// # Errors
///
/// Any database or outbox failure: nothing was revoked.
pub async fn revoke_in_own_tx(
    state: &Identity,
    ctx: &TenantCtx,
    user: Uuid,
    selector: Selector<'_>,
    reason: Reason,
) -> Result<(), RevokeError> {
    let scope = ctx.scope().ok_or(RevokeError::NoTenant)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/refresh"))
        .await?;
    let lock = sql::lock_user(&mut tx, user).await?;
    let mut revocations = Revocations::new();
    revocations
        .revoke(&state.outbox, &mut tx, &lock, selector, reason)
        .await?;
    revocations.commit(&state.outbox, tx).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    //! The unit cases of spec p1/09b's `identity_refresh::tests` and `identity_cookie::tests`
    //! that need no database; the others are `it::refresh`.

    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::oidc::claims::tests::client;
    use crate::settings::tests::values_with;
    use crate::settings::{CLIENTS, REFRESH_IDLE, REFRESH_MAX_AGE};
    use crate::testing::{
        BODY_CLIENT, ISSUER_BASE, NO_REFRESH_CLIENT, Served, harness, harness_with, lazy_db, test_clients,
    };

    const DAY: Duration = Duration::from_secs(86_400);

    /// Kn-dev spec p10/14 R59 (W11): the refresh grant has no federation step. The source of the
    /// grant, its token-endpoint dispatch and the family store names no provider, outbound client
    /// or key cache, so a broker outage ends no live session and `kn_identity_refresh_total` has no
    /// `provider` outcome.
    #[test]
    fn no_provider_call() {
        for (name, source) in [
            ("oidc/refresh.rs", include_str!("refresh.rs")),
            ("oidc/token.rs", include_str!("token.rs")),
        ] {
            let code = source.split("#[cfg(test)]").next().unwrap_or_default();
            for call in [
                "federation::",
                ".federation.",
                "Outbound",
                "outbound(",
                "kn_egress",
                "jwks::",
            ] {
                assert!(!code.contains(call), "{name} names {call}");
            }
        }
        let code = include_str!("refresh.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or_default();
        assert!(!code.contains("\"provider"), "a refresh outcome named for a provider");
    }

    /// C19: `__Secure-kn_rt` with `Secure` on an `https` base, `kn_rt` without it on an `http`
    /// loopback base; `Path=<path of I>/oauth2/`, `HttpOnly`, `SameSite=Strict`, no `Domain`,
    /// `Max-Age` = the seconds until the refresh expiry; the clear has `Max-Age=0`.
    #[tokio::test]
    async fn name_and_attributes() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let cookie = RefreshCookie::of(&h.state, &h.ctx(tenant, "acme"));
        assert_eq!(
            cookie,
            RefreshCookie {
                name: "__Secure-kn_rt",
                secure: true,
                path: "/acme/oauth2/".into(),
            }
        );
        let now = Timestamp::now();
        let token = Secret::new("t0ken".to_owned());
        assert_eq!(
            cookie.set(&token, now + Duration::from_secs(3600), now),
            "__Secure-kn_rt=t0ken; Path=/acme/oauth2/; Max-Age=3600; HttpOnly; SameSite=Strict; Secure"
        );
        assert_eq!(
            cookie.clear(),
            "__Secure-kn_rt=; Path=/acme/oauth2/; Max-Age=0; HttpOnly; SameSite=Strict; Secure"
        );
        assert!(
            cookie
                .set(&token, now - Duration::from_secs(5), now)
                .contains("Max-Age=0;"),
            "a past expiry is never a negative Max-Age"
        );

        let loopback = IssuerBase::parse("http://localhost:8080").unwrap();
        let plain = RefreshCookie::new(&loopback, "/acme");
        assert_eq!(
            plain.set(&token, now + Duration::from_secs(60), now),
            "kn_rt=t0ken; Path=/acme/oauth2/; Max-Age=60; HttpOnly; SameSite=Strict"
        );
        assert_eq!(
            plain.clear(),
            "kn_rt=; Path=/acme/oauth2/; Max-Age=0; HttpOnly; SameSite=Strict"
        );

        let based = IssuerBase::parse("https://auth.example.test/id").unwrap();
        let issuer_path = format!("{}/acme", based.path());
        assert_eq!(RefreshCookie::new(&based, &issuer_path).path, "/id/acme/oauth2/");
        for set in [cookie.set(&token, now, now), plain.clear()] {
            assert!(!set.to_ascii_lowercase().contains("domain"), "{set}");
        }
    }

    /// C19: the cookie is read only when sent once and not empty.
    #[test]
    fn cookie_is_read_only_when_sent_once() {
        let cookie = RefreshCookie::new(&IssuerBase::parse(ISSUER_BASE).unwrap(), "/acme");
        let read = |values: &[&str]| {
            let mut headers = HeaderMap::new();
            for value in values {
                headers.append(header::COOKIE, value.parse().unwrap());
            }
            cookie.read(&headers).map(|t| t.expose().clone())
        };
        assert_eq!(read(&["a=1; __Secure-kn_rt=abc"]), Some("abc".into()));
        assert_eq!(read(&["__Secure-kn_rt=abc", "__Secure-kn_rt=def"]), None, "sent twice");
        assert_eq!(read(&["__Secure-kn_rt="]), None, "empty");
        assert_eq!(read(&["kn_rt=abc"]), None, "the plain name on an https issuer");
        assert_eq!(read(&[]), None);
    }

    /// R6: a new family ends at now + max-age; a token at the earlier of now + idle and the
    /// family's end. A rotation starts a new idle window inside the same family.
    #[test]
    fn rotation_starts_a_new_idle_window() {
        let values = values_with(&[]);
        let t0 = Timestamp::now();
        let (token, family) = lifetimes(&values, t0, None);
        assert_eq!(family, t0 + 90 * DAY);
        assert_eq!(token, t0 + 30 * DAY);
        let t1 = t0 + 29 * DAY;
        let (next, same_family) = lifetimes(&values, t1, Some(family));
        assert_eq!(same_family, family, "a rotation never moves the family's end");
        assert_eq!(next, t1 + 30 * DAY, "a fresh idle window");
        assert!(next > token);
    }

    /// C3: no token outlives its family, however often it rotates.
    #[test]
    fn absolute_limit_bounds_every_rotation() {
        let values = values_with(&[]);
        let t0 = Timestamp::now();
        let (_, family) = lifetimes(&values, t0, None);
        let mut now = t0;
        let mut last = t0;
        while now < family {
            let (token, kept) = lifetimes(&values, now, Some(family));
            assert_eq!(kept, family);
            assert!(token <= family, "{token} past {family}");
            assert!(token >= last);
            last = token;
            now += 7 * DAY;
        }
        assert_eq!(last, family, "the last rotations end exactly at the family's end");
    }

    /// C3, finding 22: the limits are read when a token is issued. A shorter idle value applies
    /// to the next token; a family keeps the end it started with.
    #[test]
    fn limits_are_read_at_issue() {
        let t0 = Timestamp::now();
        let (_, family) = lifetimes(&values_with(&[]), t0, None);
        let shorter = values_with(&[(REFRESH_IDLE, json!(3600)), (REFRESH_MAX_AGE, json!(7200))]);
        let (token, kept) = lifetimes(&shorter, t0 + DAY, Some(family));
        assert_eq!(token, t0 + DAY + Duration::from_secs(3600));
        assert_eq!(kept, family, "an existing family keeps its end");
        let (token, new_family) = lifetimes(&shorter, t0, None);
        assert_eq!(new_family, t0 + Duration::from_secs(7200));
        assert_eq!(token, t0 + Duration::from_secs(3600));
    }

    /// Kn-dev spec p10/15 R5: an app's limits shorten the tenant's and never lengthen them, and an
    /// existing family keeps its end.
    #[test]
    fn app_limits_are_shortened_only() {
        let link = |idle, max| crate::clients::AppLink {
            app_id: Uuid::nil(),
            tenant_id: Uuid::nil(),
            name: "mobile".into(),
            principal_id: None,
            grant_types: Vec::new(),
            loopback_any_port: true,
            description: None,
            refresh_idle_seconds: idle,
            refresh_max_age_seconds: max,
        };
        let t0 = Timestamp::now();
        let tenant = values_with(&[(REFRESH_IDLE, json!(3600)), (REFRESH_MAX_AGE, json!(7200))]);
        let (token, family) = lifetimes_of(&tenant, Some(&link(Some(600), Some(1800))), t0, None);
        assert_eq!(token, t0 + Duration::from_secs(600));
        assert_eq!(family, t0 + Duration::from_secs(1800));
        // Longer than the tenant's: the tenant's wins.
        let (token, family) = lifetimes_of(&tenant, Some(&link(Some(99_999), Some(99_999))), t0, None);
        assert_eq!(token, t0 + Duration::from_secs(3600));
        assert_eq!(family, t0 + Duration::from_secs(7200));
        // None: the tenant's.
        let (_, same) = lifetimes_of(&tenant, Some(&link(None, None)), t0, None);
        assert_eq!(same, t0 + Duration::from_secs(7200));
        // A family already started keeps its end; the token never outlives it.
        let end = t0 + DAY + DAY;
        let (token, kept) = lifetimes_of(&tenant, Some(&link(Some(600), Some(60))), t0 + DAY, Some(end));
        assert_eq!(kept, end);
        assert_eq!(token, t0 + DAY + Duration::from_secs(600));
    }

    fn issued() -> Issued {
        Issued {
            access_token: "access".into(),
            id_token: "id".into(),
            access_jti: Uuid::now_v7(),
            access_expires_at: Timestamp::now(),
            expires_in: 3600,
        }
    }

    async fn body_of(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// R2, R7, C19: `id_token` only when the scope holds `openid`; the refresh token in the body,
    /// or for a cookie client in the cookie with `refresh_expires_in` in the body.
    #[tokio::test]
    async fn token_answer_shapes() {
        let cookie = RefreshCookie::new(&IssuerBase::parse(ISSUER_BASE).unwrap(), "/acme");
        let now = Timestamp::now();
        let token = new_token();
        let scope = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        let mut body_client = client(true, &[]);
        body_client.refresh_tokens = true;
        let mut cookie_client = body_client.clone();
        cookie_client.refresh_token_cookie = true;

        let answer = token_answer(
            &body_client,
            &cookie,
            &issued(),
            &scope(&["openid", "email"]),
            Some((&token, now + DAY)),
            now,
        );
        assert!(answer.headers().get(header::SET_COOKIE).is_none());
        assert_eq!(answer.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(answer.headers()[header::PRAGMA], "no-cache");
        let body = body_of(answer).await;
        assert_eq!(body["refresh_token"], json!(token.value.expose()));
        assert_eq!(body["id_token"], "id");
        assert_eq!(body["scope"], "openid email");
        assert_eq!(body["token_type"], "Bearer");
        assert!(body.get("refresh_expires_in").is_none());

        let answer = token_answer(
            &cookie_client,
            &cookie,
            &issued(),
            &scope(&["email"]),
            Some((&token, now + DAY)),
            now,
        );
        let set = answer.headers()[header::SET_COOKIE].to_str().unwrap().to_owned();
        assert!(
            set.starts_with(&format!("__Secure-kn_rt={};", token.value.expose())),
            "{set}"
        );
        let body = body_of(answer).await;
        assert!(body.get("refresh_token").is_none(), "{body}");
        assert!(body.get("id_token").is_none(), "no openid, no ID token: {body}");
        assert_eq!(body["refresh_expires_in"], 86_400);

        let cli = client(true, &[]);
        let body = body_of(token_answer(&cli, &cookie, &issued(), &scope(&["openid"]), None, now)).await;
        assert!(body.get("refresh_token").is_none() && body.get("refresh_expires_in").is_none());
    }

    async fn post(
        served: &Served,
        h: &crate::testing::Harness,
        tenant: Uuid,
        body: &str,
        cookie: Option<&str>,
    ) -> (u16, HeaderMap, String) {
        let path = "/acme/oauth2/token";
        let mut request = reqwest::Client::new()
            .post(format!("http://{}{path}", served.addr))
            .header("kn-assertion", h.assertion(tenant, None, "POST", path))
            .header("origin", ISSUER_BASE)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body.to_owned());
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let mut headers = HeaderMap::new();
        for (name, value) in response.headers() {
            headers.append(name, value.clone());
        }
        (status, headers, response.text().await.unwrap())
    }

    /// R5: no client, or an unknown one, is `401` `invalid_client` before any token is read.
    #[tokio::test]
    async fn unknown_client_is_401() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        for body in [
            "grant_type=refresh_token&refresh_token=x",
            "grant_type=refresh_token&client_id=nobody&refresh_token=x",
            "grant_type=refresh_token&client_id=&refresh_token=x",
        ] {
            let (status, headers, answer) = post(&served, &h, tenant, body, None).await;
            assert_eq!(status, 401, "{body}: {answer}");
            assert_eq!(headers[header::WWW_AUTHENTICATE], "Basic");
            assert_eq!(
                serde_json::from_str::<Value>(&answer).unwrap()["error"],
                "invalid_client"
            );
        }
        served.stop().await;
    }

    /// R5: a repeated `client_id` is `400` `invalid_request`.
    #[tokio::test]
    async fn repeated_client_id_is_invalid_request() {
        let h = harness(lazy_db()).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let (status, _, answer) = post(
            &served,
            &h,
            tenant,
            "grant_type=refresh_token&client_id=kelta-platform&client_id=kelta-platform",
            Some("__Secure-kn_rt=x"),
        )
        .await;
        assert_eq!(status, 400, "{answer}");
        assert_eq!(
            serde_json::from_str::<Value>(&answer).unwrap()["error"],
            "invalid_request"
        );
        served.stop().await;
    }

    /// R5: a client without `refreshTokens` is `400` `unauthorized_client` before any token is
    /// read: the lazy database is never reached.
    #[tokio::test]
    async fn client_without_refresh_tokens_is_unauthorized_client() {
        let h = harness_with(lazy_db(), vec![(CLIENTS, test_clients())], false).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let body = format!("grant_type=refresh_token&client_id={NO_REFRESH_CLIENT}&refresh_token=some-token");
        let (status, headers, answer) = post(&served, &h, tenant, &body, None).await;
        assert_eq!(status, 400, "{answer}");
        assert_eq!(
            serde_json::from_str::<Value>(&answer).unwrap()["error"],
            "unauthorized_client"
        );
        assert!(headers.get(header::SET_COOKIE).is_none());
        served.stop().await;
    }

    /// R4: a store that cannot be reached is `503` `temporarily_unavailable` with `Retry-After`,
    /// never `invalid_grant`, and a cookie client keeps its cookie. (Core's failures:
    /// `it::refresh::core_timeout_is_503_and_spends_nothing`.)
    #[tokio::test]
    async fn no_transient_failure_answers_invalid_grant() {
        let h = harness_with(lazy_db(), vec![(CLIENTS, test_clients())], false).await;
        let tenant = h.tenant("acme").await;
        let served = Served::start(h.state.clone()).await;
        let body_case = format!("grant_type=refresh_token&client_id={BODY_CLIENT}&refresh_token=some-token");
        for (body, cookie) in [
            (body_case.as_str(), None),
            (
                "grant_type=refresh_token&client_id=kelta-platform",
                Some("__Secure-kn_rt=some-token"),
            ),
        ] {
            let (status, headers, answer) = post(&served, &h, tenant, body, cookie).await;
            assert_eq!(status, 503, "{body}: {answer}");
            assert_eq!(answer, r#"{"error":"temporarily_unavailable"}"#);
            assert_eq!(headers[header::RETRY_AFTER], "1");
            assert!(headers.get(header::SET_COOKIE).is_none(), "a 503 keeps the cookie");
        }
        served.stop().await;
    }
}
