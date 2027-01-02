//! The sign-in form (spec p1/09a → Sign-in form) and the password check it shares with direct
//! login (Passwords: equal work, equal timing, lockout, rehash).

use crate::assignments::Verdict;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::{TenantScope, TenantTx};
use kn_service::RequestId;
use tokio::time::Instant;
use url::Url;
use uuid::Uuid;

use super::claims::Subject;
use super::{Pending, pending_key};
use crate::audit::Staged;
use crate::audit::attempt::{self, Attempt, Decided, detach};
use crate::audit::events;
use crate::audit::outcome::{self, Failure, Purpose, Reason};
use crate::core_client::sign_in::{SignInData, SignInMethod};
use crate::core_client::{CoreError, LoginMatch};
use crate::mfa::{Decision, SecondFactorDone};
use crate::pages::copy::Key;
use crate::pages::read::{request_locales, tenant_pages, ui_locales_of};
use crate::pages::{SignInForm, restart_location};
use crate::session::{self, CookieSpec, CookieValue, Session};
use crate::settings::Values;
use crate::store::kv::{Bucket, KvError};
use crate::store::sql::{self, NO_USER, UserLock};
use crate::util::random_token;
use crate::web::{AppState, Identity, TenantCtx, pairs, redirect, resolve, set_cookie, single};

pub use crate::session::SESSION_MAX_BYTES;

/// The outcome of one password check.
#[derive(Debug)]
pub enum Checked<'a> {
    /// The password matched: the user, and the open transaction that proved it under the user
    /// lock. The caller writes the session or grant under that lock, then commits.
    Ok(Box<LoginMatch>, Box<Proven<'a>>),
    /// The password matched a credential flagged `force_change` (spec p1/09b → Forced change at
    /// sign-in) or expired (kn-dev spec p5/04 C7, the `bool`): no session, no code and no token
    /// until the user changes it. Not a failure.
    MustChange(Box<LoginMatch>, i64, bool, Option<Box<SecondFactorDone>>),
    /// The password matched and the user's MFA step is a challenge or an enrolment (kn-dev spec
    /// p5/05 C6): nothing written, no `sign-in.succeeded`; direct login wrote `sign-in.failed`
    /// `mfa-required` (C9). Wins over a flagged or expired credential (C6 → Order).
    Step(Box<LoginMatch>, StepDue),
    /// Any failure: unknown login, no credential, locked, wrong password. Answered at the floor,
    /// after its outcome write committed.
    Failed,
    /// The check could not run (core, the database, a full hashing queue, a closed lane, an outcome
    /// write that failed or outran the floor): `503`.
    Unavailable,
    /// A right password, over the member limit: `429` after the hash, nothing committed.
    Limited(std::time::Duration),
    /// The tenant offers no `password` method to `INTERNAL` users (kn-dev spec p5/02 C12): no
    /// lookup, no hash, nothing counted; `sign-in.failed` `method-not-offered` recorded at the
    /// floor. The form re-renders the page; direct login answers its failure.
    NotOffered,
}

/// The MFA step a password sign-in stopped at (kn-dev spec p5/05 C6).
#[derive(Clone, Copy, Debug)]
pub struct StepDue {
    /// The user's factor (a challenge), or `None` (an enrolment).
    pub factor: Option<Uuid>,
    /// The credential epoch read under the user lock.
    pub credential_epoch: i64,
    /// A forced (`false`) or expired (`true`) password change still due after the step.
    pub then_change: Option<bool>,
}

/// A sign-in's proof (spec p1/09b, review finding 7): the open transaction that took the user
/// lock, found the stored hash still the one verified, reset the failure count and rehashed. A
/// password change or a sweep runs under the same lock, so the session or grant the caller
/// writes before the commit is either seen and ended by it, or refused here. Dropping it rolls
/// back and releases the lock.
#[derive(Debug)]
pub struct Proven<'a> {
    /// The transaction.
    pub tx: TenantTx<'a>,
    /// The user lock it holds.
    pub lock: UserLock,
    /// Its `now()` (a new session's `createdAt`, a grant's `iat`).
    pub db_now: Timestamp,
    /// The `sign-in.succeeded` it wrote: the commit goes through [`Staged::commit`].
    pub audit: Staged,
    /// The MFA step is behind the sign-in (kn-dev spec p5/05 C6): `None` on a federated link's
    /// confirmation, whose caller decides the step with the oidc method.
    pub done: Option<SecondFactorDone>,
}

/// A credential whose password matched.
#[derive(Debug)]
pub struct Matched {
    /// The credential as read: its `password_hash` is the guard of the next write.
    pub credential: sql::Credential,
    /// A new hash of current parameters, when the stored one is not.
    pub rehash: Option<Secret<String>>,
    /// The attempt's lane decision, for a failure found after the match.
    pub decided: Decided,
}

/// How a sign-in signs in: what its events name.
#[derive(Clone, Copy, Debug)]
pub struct SignInHow<'a> {
    /// The client.
    pub client_id: &'a str,
    /// `sign-in.succeeded`'s `method`: [`PASSWORD`] or [`DIRECT_LOGIN`].
    pub method: &'static str,
    /// The tenant's `password` method for `INTERNAL` users, from the sign-in data read before the
    /// check (kn-dev spec p5/02 → Password post and direct login); `None` when it offers none.
    pub password_method: Option<&'a SignInMethod>,
    /// A federated link's confirmation (kn-dev spec p5/06 C12): `sign-in.succeeded` is then
    /// `method` `federation` with the oidc method and its provider, and a wrong password is
    /// `link-confirm-failed`.
    pub federation: Option<&'a crate::audit::outcome::Federation>,
    /// The assignment the sign-in is for, picked before it (kn-dev spec p9/02 R33): its profile
    /// decides the MFA step. `None`: the default pick's (R11 (b), (c)), else the root profile's.
    pub assignment: Option<Uuid>,
}

/// The sign-in form's `method`.
pub const PASSWORD: &str = "password";
/// Direct login's `method`.
pub const DIRECT_LOGIN: &str = "direct-login";
/// A federated sign-in's `method` (kn-dev spec p5/06 C17).
pub const FEDERATION: &str = "federation";

/// The outcome of [`check_credential`].
#[derive(Debug)]
pub enum CredentialCheck {
    /// The password matched; nothing is written yet.
    Matched(Box<Matched>),
    /// Wrong, locked or no credential (a wrong password of a usable credential is counted).
    Failed,
    /// The hashing queue is full: `503` with `Retry-After: 1`, counted nowhere.
    Busy,
    /// The database could not be reached: `503`, counted nowhere.
    Unavailable,
}

/// One check of `password` against the credential of `user` (`None`: an unknown login, which
/// reads [`NO_USER`]). Every attempt reads one credential row and runs one argon2id and one
/// bcrypt computation; a failed outcome then goes through the outcome write and answers at the
/// floor (spec p2/11 → One answer for every failure). A match writes nothing: the caller decides
/// (sign-in resets the count and rehashes; a password change writes the new hash).
///
/// A loopback-only credential (kn-dev spec ops/dev-quickstart C2) away from a loopback issuer's own
/// address is a wrong password whatever was typed: only the dummy hashes run, and the failure is
/// counted and recorded as any wrong password.
///
/// `offered` [`Verdict::NotOffered`] (kn-dev spec p5/02 C12, review finding 4): the user's type
/// is not one the password method signs in. The credential row is read all the same, but only the
/// dummy hashes run, never the user's own, so no branch is taken whatever the password: the
/// attempt is a failure, counted like a wrong password, recorded as `method-not-offered`.
/// [`Verdict::NotAllowed`] (kn-dev spec p9/09 R26): the method is allowed at none of the user's
/// live assignments' nodes. The same read and dummy hashes, then the floor, recorded as
/// `method-not-allowed` and never counted toward lockout: it tells nothing about the password.
#[allow(clippy::too_many_arguments)]
pub async fn check_credential(
    attempt: &Attempt,
    decided: Decided,
    purpose: Purpose,
    scope: &TenantScope,
    values: &Values,
    user: Option<Uuid>,
    password: Secret<String>,
    offered: Verdict,
) -> CredentialCheck {
    let state = attempt.state();
    attempt.set_floor(values.min_failure());
    let credential = async {
        let mut tx = state
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-identity:oidc/signin"))
            .await
            .ok()?;
        let credential = sql::credential(&mut tx, user.unwrap_or(NO_USER)).await.ok()?;
        tx.commit().await.ok()?;
        Some(credential)
    }
    .await;
    let Some(credential) = credential else {
        return CredentialCheck::Unavailable;
    };
    if offered != Verdict::Allowed && user.is_some() {
        let checked = match state
            .hasher
            .check(password, None, values.argon2(), values.hash_queue())
            .await
        {
            Ok(checked) => checked,
            Err(_) => return CredentialCheck::Busy,
        };
        attempt.add_queue_wait(checked.queue_wait);
        let failure = match offered {
            Verdict::NotAllowed => Failure::Other(Reason::MethodNotAllowed),
            _ => Failure::NotOffered(credential.map(Box::new)),
        };
        return if outcome::settle(attempt, decided, purpose, failure, values).await {
            CredentialCheck::Failed
        } else {
            CredentialCheck::Unavailable
        };
    }
    let now = state.clock.now();
    let (usable, unusable): (Option<sql::Credential>, Option<Reason>) = match credential {
        _ if user.is_none() => (None, Some(Reason::UnknownLogin)),
        None => (None, Some(Reason::NoCredential)),
        Some(c) if c.is_locked(now) => (None, Some(Reason::Locked)),
        Some(c) => (Some(c), None),
    };
    let refused = usable.as_ref().filter(|c| c.loopback_only && !attempt.at_loopback());
    if let Some(credential) = refused {
        tracing::warn!(
            target: "security",
            action = "credential.loopback-only-refused",
            tenant_id = %scope.id(),
            user_id = %credential.user_id,
            "the password of a local stack was used away from this computer's own address"
        );
    }
    let stored = match refused {
        Some(_) => None,
        None => usable.as_ref().map(|c| Secret::new(c.password_hash.expose().clone())),
    };
    let checked = match state
        .hasher
        .check(password, stored, values.argon2(), values.hash_queue())
        .await
    {
        Ok(checked) => checked,
        Err(_) => return CredentialCheck::Busy,
    };
    attempt.add_queue_wait(checked.queue_wait);
    let failure = match usable {
        Some(credential) if checked.matched => {
            return CredentialCheck::Matched(Box::new(Matched {
                credential,
                rehash: checked.rehash,
                decided,
            }));
        }
        Some(credential) => Failure::Wrong(Box::new(credential)),
        None => Failure::Other(unusable.unwrap_or(Reason::UnknownLogin)),
    };
    if outcome::settle(attempt, decided, purpose, failure, values).await {
        CredentialCheck::Failed
    } else {
        CredentialCheck::Unavailable
    }
}

/// The sign-in check of `login` and `password` in `ctx`'s tenant ([`check_credential`]). Step 2 of
/// One answer for every failure comes first. A match takes the user lock and re-reads the
/// credential: a hash that changed since it was verified (a password change, a claim, another
/// rehash) fails the attempt and counts nothing. Then the count is reset, the hash rehashed and
/// `sign-in.succeeded` enqueued. A flagged credential commits that and answers
/// [`Checked::MustChange`]; any other answers [`Checked::Ok`] with the transaction still open.
pub async fn check_password<'a>(
    state: &'a Identity,
    attempt: &Attempt,
    ctx: &TenantCtx,
    values: &Values,
    login: &str,
    password: Secret<String>,
    how: SignInHow<'_>,
) -> Checked<'a> {
    let Some(scope) = ctx.scope() else {
        return Checked::Unavailable;
    };
    let Ok(decided) = attempt.decide() else {
        return Checked::Unavailable;
    };
    let Some(password_method) = how.password_method else {
        // No password method for INTERNAL users: check nothing, count nothing (C12).
        attempt.set_floor(values.min_failure());
        let purpose = Purpose::SignIn {
            login: login.to_owned(),
            user: None,
            client_id: Some(how.client_id.to_owned()),
            auth_method: None,
            federation: how.federation.cloned(),
        };
        let failure = Failure::Other(Reason::MethodNotOffered);
        return if outcome::settle(attempt, decided, purpose, failure, values).await {
            Checked::NotOffered
        } else {
            Checked::Unavailable
        };
    };
    let found = match state.core.lookup(ctx.id(), login).await {
        Ok(m) => Some(m),
        Err(CoreError::NotFound) => None,
        Err(CoreError::Unavailable(_)) => return Checked::Unavailable,
    };
    let user = found.as_ref().map(|m| m.user_id);
    let purpose = Purpose::SignIn {
        login: login.to_owned(),
        user,
        client_id: Some(how.client_id.to_owned()),
        auth_method: Some(password_method.name.clone()),
        federation: how.federation.cloned(),
    };
    // The type and profiles checks run right after the lookup, before every credential branch
    // (kn-dev spec p5/02 C12, p5/06 C15).
    // Kn-dev spec p9/02 R33, p9/09 R26: the method allows at least one live assignment (its
    // profile, its node on the assignment's path, the node's allowed methods), judged on the
    // lookup before the password is verified.
    let offered = found.as_ref().map_or(Verdict::Allowed, |m| {
        crate::assignments::verdict(password_method, &m.user_type, &m.assignments)
    });
    let checked = check_credential(
        attempt,
        decided,
        purpose.clone(),
        &scope,
        values,
        user,
        password,
        offered,
    )
    .await;
    let matched = match checked {
        CredentialCheck::Matched(matched) => matched,
        CredentialCheck::Failed => return Checked::Failed,
        CredentialCheck::Busy | CredentialCheck::Unavailable => return Checked::Unavailable,
    };
    let Some(found) = found else {
        return Checked::Unavailable;
    };
    let Matched {
        credential: verified,
        rehash,
        decided,
    } = *matched;
    let Ok(mut tx) = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:oidc/signin"))
        .await
    else {
        return Checked::Unavailable;
    };
    let Ok(lock) = sql::lock_user(&mut tx, found.user_id).await else {
        return Checked::Unavailable;
    };
    let stale = |reason| async move {
        if outcome::settle(attempt, decided, purpose, Failure::Other(reason), values).await {
            Checked::Failed
        } else {
            Checked::Unavailable
        }
    };
    let current = match sql::credential_for_update(&mut tx, &lock).await {
        Ok(Some(current)) => current,
        Ok(None) => {
            drop(tx);
            return stale(Reason::NoCredential).await;
        }
        Err(_) => return Checked::Unavailable,
    };
    if current.id != verified.id || current.password_hash.expose() != verified.password_hash.expose() {
        drop(tx);
        return stale(Reason::StaleCredential).await;
    }
    let Ok(db_now) = sql::now(&mut tx).await else {
        return Checked::Unavailable;
    };
    // kn-dev spec p5/04 C7: after every other check, on the database clock. A federated sign-in
    // that confirmed a link with the password signs in with the IdP, not the password.
    // Kn-dev spec p9/09 R29: the shortest non-zero age of the tenant and the user's nodes.
    let max_age = crate::password::expiry::max_age_for(values.max_age(), &found.assignments);
    let expired =
        how.federation.is_none() && crate::password::expiry::expired(current.password_set_at, max_age, db_now);
    // kn-dev spec p5/05 C4, C6: the MFA step, before the forced or expired change (C6 → Order).
    // A federated confirmation decides it with the oidc method (`federation::flow`).
    let done = if how.federation.is_none() {
        let profile = crate::assignments::mfa_profile(
            password_method,
            &found.user_type,
            &found.assignments,
            how.assignment,
            true,
            found.profile_name.as_deref(),
        );
        match crate::mfa::decide(
            &mut tx,
            &lock,
            password_method,
            profile,
            crate::mfa::rule::Idp::default(),
        )
        .await
        {
            Ok(Decision::Done(done)) => Some(done),
            Ok(Decision::Step(factor)) => {
                let Ok(epoch) = crate::delivery::store::credential_epoch(&mut tx, &lock).await else {
                    return Checked::Unavailable;
                };
                let due = StepDue {
                    factor,
                    credential_epoch: epoch,
                    then_change: (current.force_change || expired).then_some(expired),
                };
                if how.method != DIRECT_LOGIN {
                    // Nothing of the sign-in is written at the step: the completion resets and
                    // records (C6). The commit keeps only the credential epoch's first row, when
                    // this read created it, so the epoch the ticket holds is the one the
                    // completion reads.
                    if tx.commit().await.is_err() {
                        return Checked::Unavailable;
                    }
                    return Checked::Step(Box::new(found), due);
                }
                // C9: not a failure for lockout, no reset of the count; `mfa-required` recorded.
                let mut audit = Staged::new();
                let event = events::mfa_failed(
                    "mfa-required",
                    found.user_id,
                    Some(how.client_id),
                    &password_method.name,
                );
                let Ok(event) = attempt.stamp(event).build() else {
                    return Checked::Unavailable;
                };
                match audit.enqueue(&state.audit, &mut tx, event).await {
                    Ok(()) => {}
                    Err(kn_audit::AuditError::MemberLimited { retry_after }) => return Checked::Limited(retry_after),
                    Err(_) => return Checked::Unavailable,
                }
                return match audit.commit(&state.audit, tx).await {
                    Ok(()) => Checked::Step(Box::new(found), due),
                    Err(_) => Checked::Unavailable,
                };
            }
            Err(_) => return Checked::Unavailable,
        }
    } else {
        None
    };
    let second = done.as_ref().map(events::second_of).unwrap_or((None, None));
    // An expired password is neither a failure nor a reset of the count (C8).
    let written = async {
        if !expired {
            sql::reset_failures(&mut tx, current.id).await.ok()?;
            if let Some(new) = &rehash {
                sql::rehash(&mut tx, current.id, &current.password_hash, new)
                    .await
                    .ok()?;
            }
        }
        Some(())
    }
    .await;
    if written.is_none() {
        return Checked::Unavailable;
    }
    // Direct login answers 403 to a flagged credential: it signed nobody in. An expired one
    // writes `password.expired` only (C8, review finding 14).
    let mut audit = Staged::new();
    if expired {
        let Ok(event) = attempt
            .stamp(events::password_expired(
                found.user_id,
                how.client_id,
                current.password_set_at,
            ))
            .build()
        else {
            return Checked::Unavailable;
        };
        match audit.enqueue(&state.audit, &mut tx, event).await {
            Ok(()) => {}
            Err(kn_audit::AuditError::MemberLimited { retry_after }) => return Checked::Limited(retry_after),
            Err(_) => return Checked::Unavailable,
        }
    } else if how.federation.is_none() && (!current.force_change || how.method != DIRECT_LOGIN) {
        // A federated confirmation's `sign-in.succeeded` is written by its completion, after the
        // MFA step (kn-dev spec p5/05 C15).
        let event = events::sign_in_succeeded(
            found.user_id,
            how.client_id,
            how.method,
            &password_method.name,
            None,
            current.force_change,
            second,
        );
        let Ok(event) = attempt.stamp(event).build() else {
            return Checked::Unavailable;
        };
        match audit.enqueue(&state.audit, &mut tx, event).await {
            Ok(()) => {}
            Err(kn_audit::AuditError::MemberLimited { retry_after }) => return Checked::Limited(retry_after),
            Err(_) => return Checked::Unavailable,
        }
    }
    if current.force_change || expired {
        let Ok(epoch) = crate::delivery::store::credential_epoch(&mut tx, &lock).await else {
            return Checked::Unavailable;
        };
        return match audit.commit(&state.audit, tx).await {
            Ok(()) => Checked::MustChange(Box::new(found), epoch, expired, done.map(Box::new)),
            Err(_) => Checked::Unavailable,
        };
    }
    Checked::Ok(
        Box::new(found),
        Box::new(Proven {
            tx,
            lock,
            db_now,
            audit,
            done,
        }),
    )
}

/// The `auth-methods` row name a form sign-in used: an expired change's `sign-in.succeeded`
/// names it (kn-dev spec p5/04 C8).
fn how_method_name(data: &SignInData) -> String {
    data.password_method().map(|m| m.name.clone()).unwrap_or_default()
}

/// The token subject of a lookup match.
pub fn subject_of_match(m: &LoginMatch) -> Subject {
    Subject {
        user_id: m.user_id,
        email: Some(m.email.clone()),
        profile_id: m.profile_id,
        profile_name: m.profile_name.clone(),
        user_type: m.user_type.clone(),
        display_name: m.display_name.clone(),
        email_verified: m.email_verified,
        binding: None,
    }
}

/// The origin of `uri` (the `form-action` of the sign-in and change forms).
pub(crate) fn origin_of(uri: &str) -> String {
    Url::parse(uri)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}

/// The browser cookie of `ctx`'s tenant.
pub(crate) fn cookie_spec(state: &Identity, ctx: &TenantCtx, values: &Values) -> CookieSpec {
    CookieSpec::new(
        &values.cookie_name(),
        ctx.id(),
        state.issuer.is_secure(),
        values.same_site(),
    )
}

/// The "Sign-in error" text of a request that cannot restart.
pub(crate) const NO_REQUEST: Key = Key("module.kn-identity.sign-in.request-expired");
/// The "Sign-in error" text of a form posted by another browser.
pub(crate) const OTHER_BROWSER: Key = Key("module.kn-identity.sign-in.other-browser");

/// The sign-in data of a sign-in form render or post, read before any password work (kn-dev spec
/// p5/02 C7): `None` when it cannot be read, or the tenant has no method row at all. The caller
/// then answers the `503` page: which methods are offered is never guessed (fail closed).
/// `branding` names the request's authorize URL (its `ui_locales`) and what brands the page
/// (kn-dev spec p9/08 R15: [`crate::pages::branding_node`]); the methods are the tenant's at any
/// node (R16).
pub(crate) async fn form_data(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    branding: crate::pages::Branding<'_>,
) -> Option<SignInData> {
    form_data_with(state, ctx, headers, branding, None).await
}

/// [`form_data`] asking core for an email domain's home realm too (kn-dev spec p9/09 R21, R22:
/// only the domain is sent). Core answers the methods of every node; the page shows only those
/// on the discovery path ([`SignInData::page_methods`]), while a start, a discovery or
/// `idp_hint` may name any enabled one (R20: showing a button grants nothing).
pub(crate) async fn form_data_with(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    branding: crate::pages::Branding<'_>,
    home_realm_domain: Option<&str>,
) -> Option<SignInData> {
    let ui_locales = branding.authorize_url.and_then(ui_locales_of);
    let locales = request_locales(headers, ui_locales.as_deref());
    let query = crate::core_client::sign_in::Query {
        org_node: crate::pages::branding_node(ctx.id(), branding),
        discovery_node: crate::pages::discovery_node(ctx.id(), branding),
        home_realm_domain,
    };
    crate::pages::read::sign_in_data_for(state, ctx, query, &locales)
        .await
        .ok()
        .filter(|data| data.seeded)
}

/// The restart of an expired or used form (R9): `303` to the checked `authorize_url` with the
/// notice cookie, or the "Sign-in error" page when the URL fails the check.
pub(crate) async fn restart_sign_in(
    state: &Identity,
    ctx: &TenantCtx,
    headers: &HeaderMap,
    spec: &CookieSpec,
    authorize_url: &str,
) -> Response {
    match restart_location(&ctx.issuer, &ctx.issuer_path, authorize_url) {
        Some(location) => {
            let mut response = redirect(StatusCode::SEE_OTHER, &location);
            set_cookie(&mut response, &spec.set_notice());
            response
        }
        None => tenant_pages(state, ctx, headers).await.sign_in_error(NO_REQUEST),
    }
}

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
        return tenant_pages(&state, &ctx, &headers).await.sign_in_error(NO_REQUEST);
    };
    let values = state.settings.platform();
    let pending = match state
        .kv
        .read::<Pending>(Bucket::Pending, &pending_key(id), state.clock.now())
        .await
    {
        Ok(Some(read)) if read.value.tenant_id == ctx.id() => read.value,
        Ok(_) => return tenant_pages(&state, &ctx, &headers).await.sign_in_error(NO_REQUEST),
        Err(_) => return tenant_pages(&state, &ctx, &headers).await.unavailable(),
    };
    let Some(data) = form_data(&state, &ctx, &headers, pending.branding()).await else {
        return state.pages.for_tenant(&ctx.tenant.name).unavailable();
    };
    let spec = cookie_spec(&state, &ctx, &values);
    let expired = session::read_cookie(&headers, &spec.notice_name()).as_deref() == Some("expired");
    let action = ctx.path("/login");
    let start = ctx.path(crate::federation::flow::START);
    let Some(tenant_id) = ctx.tenant_id() else {
        return state.pages.for_data(&ctx.tenant.name, &data).unavailable();
    };
    let Ok(tenant_values) = state.settings.tenant(tenant_id).await else {
        return state.pages.for_data(&ctx.tenant.name, &data).unavailable();
    };
    let forgot = crate::recovery::forgot_url(&ctx, &tenant_values, id, data.org_node_id);
    let magic_link_action = ctx.path(crate::magic_link::REQUEST);
    let form = SignInForm {
        action: &action,
        auth_request: id,
        authorize_url: &pending.authorize_url,
        login_hint: pending.login_hint.as_deref().unwrap_or_default(),
        failed: false,
        expired,
        start_action: &start,
        federation_failed: None,
        federation_pending: false,
        forgot_url: &forgot,
        password_reset: pending.password_reset,
        magic_link_action: &magic_link_action,
        magic_link: crate::pages::MagicLinkNotice::None,
        changed: false,
        home_realm_action: &crate::federation::discover::action(&ctx, &data),
        home_realm_none: false,
    };
    let mut response = state.pages.for_data(&ctx.tenant.name, &data).sign_in_data(
        &data,
        &form,
        &origin_of(&pending.grant.redirect_uri),
    );
    if expired {
        set_cookie(&mut response, &spec.clear_notice());
    }
    response
}

/// `POST I/login`: one attempt, detached from the request.
pub async fn submit(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let started = Instant::now();
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let tenant_name = ctx.tenant.name.clone();
    let task = state.clone();
    detach(
        &state,
        started,
        &request_id,
        || state.pages.for_tenant(&tenant_name).unavailable(),
        move |attempt| submit_attempt(task, attempt, ctx, headers, body),
    )
    .await
}

async fn submit_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
) -> Response {
    // The built-in 503 page: the sign-in data is not read, or could not be (fail closed).
    let unavailable = || state.pages.for_tenant(&ctx.tenant.name).unavailable();
    if !attempt.admit(&ctx, &headers).await {
        return unavailable();
    }
    let form = pairs(&body);
    let field = |name: &str| single(&form, name).ok().flatten().unwrap_or_default().to_owned();
    let (auth_request, authorize_url) = (field("auth_request"), field("authorize_url"));
    let values = state.settings.platform();
    let Some(tenant_id) = ctx.tenant_id() else {
        return unavailable();
    };
    let tenant_values = match state.settings.tenant(tenant_id).await {
        Ok(v) => v,
        Err(_) => return unavailable(),
    };
    let spec = cookie_spec(&state, &ctx, &values);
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
            Err(_) => return unavailable(),
        }
    };
    let Some(pending) = pending else {
        return restart_sign_in(&state, &ctx, &headers, &spec, &authorize_url).await;
    };
    let cookie = session::read_cookie(&headers, &spec.name);
    if cookie.as_deref().map(session::binding).as_deref() != Some(pending.value.binding.as_str()) {
        // Finding 14: another tab signed in and replaced the anonymous cookie.
        if let Some(CookieValue::Session { user, id }) = cookie.as_deref().and_then(session::parse) {
            let key = session::session_key(ctx.id(), user, &id);
            match state.kv.read::<Session>(Bucket::Sessions, &key, now).await {
                Ok(Some(_)) => return restart_sign_in(&state, &ctx, &headers, &spec, &authorize_url).await,
                Ok(None) => {}
                Err(_) => return unavailable(),
            }
        }
        return tenant_pages(&state, &ctx, &headers).await.sign_in_error(OTHER_BROWSER);
    }
    // Before any password work: which methods are offered is never guessed (kn-dev spec p5/02 C7).
    let Some(data) = form_data(&state, &ctx, &headers, pending.value.branding()).await else {
        return unavailable();
    };
    let pages = state.pages.for_data(&ctx.tenant.name, &data);
    let password = Secret::new(field("password"));
    let login = field("username");
    let how = SignInHow {
        client_id: &pending.value.grant.client_id,
        method: PASSWORD,
        password_method: data.password_method(),
        federation: None,
        assignment: pending.value.org_assignment,
    };
    let checked = check_password(&state, &attempt, &ctx, &tenant_values, &login, password, how).await;
    let render = |failed: bool| {
        let action = ctx.path("/login");
        let start = ctx.path(crate::federation::flow::START);
        let forgot = crate::recovery::forgot_url(&ctx, &tenant_values, &auth_request, data.org_node_id);
        let magic_link_action = ctx.path(crate::magic_link::REQUEST);
        let form = SignInForm {
            action: &action,
            auth_request: &auth_request,
            authorize_url: &pending.value.authorize_url,
            login_hint: "",
            failed,
            expired: false,
            start_action: &start,
            federation_failed: None,
            federation_pending: false,
            forgot_url: &forgot,
            password_reset: false,
            magic_link_action: &magic_link_action,
            magic_link: crate::pages::MagicLinkNotice::None,
            changed: false,
            home_realm_action: &crate::federation::discover::action(&ctx, &data),
            home_realm_none: false,
        };
        pages.sign_in_data(&data, &form, &origin_of(&pending.value.grant.redirect_uri))
    };
    let (found, proven, credential_epoch, step) = match checked {
        Checked::Unavailable => return pages.unavailable(),
        Checked::Limited(retry_after) => {
            return attempt::limited(pages.unavailable(), retry_after);
        }
        Checked::Failed => return render(true),
        Checked::NotOffered => return render(false),
        Checked::MustChange(found, epoch, expired, done) => (found, done.map(Err), (epoch, expired), None),
        Checked::Ok(found, proven) => (found, Some(Ok(proven)), (0, false), None),
        Checked::Step(found, due) => (found, None, (0, false), Some(due)),
    };
    let (credential_epoch, expired) = credential_epoch;
    // Taken under the user lock when the password proved a sign-in; a restart or a failure
    // rolls the proof back.
    match state
        .kv
        .take(Bucket::Pending, &pending_key(&auth_request), pending.revision)
        .await
    {
        Ok(()) => {}
        Err(KvError::Conflict) => return restart_sign_in(&state, &ctx, &headers, &spec, &authorize_url).await,
        Err(_) => return pages.unavailable(),
    }
    if let (Some(password_method), Some(due)) = (data.password_method(), step) {
        // kn-dev spec p5/05 C6: the pending request moves into the MFA ticket.
        let cookie = cookie.as_deref().unwrap_or_default();
        let step = crate::mfa::flow::Begin {
            found: &found,
            method: password_method,
            factor: due.factor,
            credential_epoch: Some(due.credential_epoch),
            then_change: due.then_change,
            federation: None,
        };
        return crate::mfa::flow::start(
            &state,
            &ctx,
            &values,
            &tenant_values,
            step,
            pending.value,
            cookie,
            &pages,
        )
        .await;
    }
    let Some(proven) = proven else {
        return pages.unavailable();
    };
    match proven {
        Ok(proven) => {
            let Proven {
                tx,
                lock,
                db_now,
                audit,
                done,
            } = *proven;
            let Some(done) = done else {
                return pages.unavailable();
            };
            let Ok(started) = start_session(&state, &ctx, &tenant_values, &found, &done, &tx, &lock, db_now).await
            else {
                return pages.unavailable();
            };
            if audit.commit(&state.audit, tx).await.is_err() {
                return pages.unavailable();
            }
            finish_sign_in(
                &state,
                &ctx,
                &tenant_values,
                &spec,
                &pending.value,
                &found,
                started,
                &pages,
            )
            .await
        }
        Err(done) => {
            let cookie = cookie.as_deref().unwrap_or_default();
            crate::password::forced::start(
                &state,
                &ctx,
                &values,
                &found,
                pending.value,
                cookie,
                credential_epoch,
                expired.then(|| how_method_name(&data)),
                &done,
                &pages,
            )
            .await
        }
    }
}

/// A session written under the user lock, before its transaction commits ([`start_session`]).
pub(crate) struct StartedSession {
    pub(crate) id: String,
    pub(crate) key: String,
    pub(crate) session: Session,
}

/// Writes the new session of `found` while `tx` holds `lock` (spec p1/09b, review finding 7):
/// `session::create` before the commit, so a password change or a sweep, which purges under the
/// same lock, cannot miss it. `db_now` is the transaction's clock (the session's `createdAt`).
/// A commit that then fails leaves a session no cookie names; its TTL removes it.
///
/// `done` is the proof that the user's MFA step is behind the sign-in (kn-dev spec p5/05 C6): only
/// the step's decision or its completion builds one. The session records its `amr` (C18).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_session(
    state: &Identity,
    ctx: &TenantCtx,
    tenant_values: &Values,
    found: &LoginMatch,
    done: &SecondFactorDone,
    tx: &TenantTx<'_>,
    lock: &UserLock,
    db_now: Timestamp,
) -> Result<StartedSession, session::LockedWriteError> {
    let now = state.clock.now();
    let new_session = Session::new(now, db_now, found.user_type.clone(), tenant_values.session_max_age());
    start_session_with(state, ctx, tenant_values, found.user_id, new_session, done, tx, lock).await
}

/// [`start_session`] of a session already built (a federated one, kn-dev spec p5/06 → Success).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_session_with(
    state: &Identity,
    ctx: &TenantCtx,
    tenant_values: &Values,
    user: Uuid,
    mut new_session: Session,
    done: &SecondFactorDone,
    tx: &TenantTx<'_>,
    lock: &UserLock,
) -> Result<StartedSession, session::LockedWriteError> {
    new_session.amr = done.amr().to_vec();
    // Kn-dev spec p9/09 R34: the method the sign-in proved, by id and node.
    if let Some(method) = done.method() {
        new_session.record_method(method, ctx.id());
    }
    let now = state.clock.now();
    let id = random_token();
    let key = session::session_key(ctx.id(), user, &id);
    // The KV TTL is min(idle, expiresAt − now): cleanup only (spec 09b → Browser sessions).
    let ttl = new_session.ttl(now, tenant_values.session_idle());
    session::create(&state.kv, tx, lock, &key, &new_session, ttl).await?;
    Ok(StartedSession {
        id,
        key,
        session: new_session,
    })
}

/// The end of every interactive sign-in (09a's, and the forced change's, C16), after the
/// transaction that wrote `started` committed: the login recorded, the consent step (kn-dev spec
/// p5/09 C3: a code, or the consent page), and `303` there with the session cookie.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn finish_sign_in(
    state: &Identity,
    ctx: &TenantCtx,
    tenant_values: &Values,
    spec: &CookieSpec,
    pending: &Pending,
    found: &LoginMatch,
    started: StartedSession,
    pages: &crate::pages::Pages,
) -> Response {
    let StartedSession { id, key, session } = started;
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
    let cookie_value = format!("{}.{id}", found.user_id);
    let input = crate::consent::StepInput {
        grant: &pending.grant,
        prompt_none: false,
        prompt_consent: pending.prompt_consent,
        max_age: pending.max_age,
        session: &session,
        session_key: &key,
        cookie_value: &cookie_value,
        select_account: pending.select_account,
        pick: pending.org_assignment,
        authorize_url: &pending.authorize_url,
    };
    let location = match crate::consent::step(state, ctx, subject_of_match(found), input).await {
        Ok(location) => location,
        Err(crate::consent::StepError::UnknownClient) => {
            return pages.sign_in_error(crate::oidc::authorize::NOT_VALID);
        }
        Err(crate::consent::StepError::Unavailable) => return pages.unavailable(),
    };
    let mut response = redirect(StatusCode::SEE_OTHER, &location);
    set_cookie(&mut response, &spec.set(&cookie_value, tenant_values.session_max_age()));
    response
}
