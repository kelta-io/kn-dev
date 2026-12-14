//! `POST I/portal-signups` (kn-dev spec p5/11 → Self-signup): steps 1–3 as the headless request
//! (the challenge always), then one `202` at the floor whatever the work has done. The work runs
//! detached on a bounded pool with its own deadline:
//!
//! 5. the app has no `selfSignup`: `signup-off`;
//! 6. the read-only throttles, before core; then the user by email: an `ACTIVE` portal user goes
//!    on as a sign-in, staff is `staff-account`, any other non-signup user `inactive-user`, and a
//!    signup profile the magic-link method is not offered to `method-not-offered`;
//! 7. core's create (no transaction open);
//! 8. the mint under the tenant's signup lock and the user's lock, the counts again.
//!
//! Every refusal is a coalesced `portal-signup.refused`; no reason reaches a log line at `INFO` or
//! above or a metric label.

use std::sync::atomic::Ordering;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use kn_service::RequestId;
use tokio::time::Instant;
use uuid::Uuid;

use super::core::{NewSignup, Refused};
use super::{Checked, PORTAL_SIGNUPS, Requested, Unavailable, accepted, check, early, observe};
use crate::audit::attempt::{Attempt, Decided, detach};
use crate::audit::coalesce::{Extra, SIGNUP_REFUSED};
use crate::audit::outcome::{Failure, Purpose as Outcome, settle};
use crate::core_client::security;
use crate::delivery::crypto::Purpose;
use crate::delivery::fence;
use crate::web::{AppState, Identity, TenantCtx, resolve};

/// The refusal reasons of `portal-signup.refused`.
pub mod reason {
    /// The app has no `selfSignup`, or core says so.
    pub const SIGNUP_OFF: &str = "signup-off";
    /// The address's window or the tenant's hour is spent.
    pub const THROTTLED: &str = "throttled";
    /// The address is a staff user's.
    pub const STAFF_ACCOUNT: &str = "staff-account";
    /// A user that is neither active nor a signup user has the address.
    pub const INACTIVE_USER: &str = "inactive-user";
    /// The magic-link method is not offered to the signup profile.
    pub const METHOD_NOT_OFFERED: &str = "method-not-offered";
    /// `quota.max-portal-users`.
    pub const SEAT_LIMIT: &str = "seat-limit";
    /// `identity.portal-signup.max-pending`.
    pub const PENDING_LIMIT: &str = "pending-limit";
    /// A race with another create took the address.
    pub const EMAIL_TAKEN: &str = "email-taken";
    /// Core was unreachable or late, or the pool was full.
    pub const UNAVAILABLE: &str = "unavailable";
}

/// `POST I/portal-signups`.
pub async fn portal_signups(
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
    let tenant = ctx.id();
    let task = state.clone();
    let id = request_id.clone();
    let lost_id = request_id.clone();
    let forwarded = headers.clone();
    let mut response = detach(
        &state,
        started,
        &request_id,
        move || crate::bot_challenge::unavailable(&lost_id, PORTAL_SIGNUPS),
        move |attempt| signup_attempt(task, attempt, ctx, forwarded, body, id),
    )
    .await;
    crate::web::portal_cors(&state, tenant, &headers, false, &mut response);
    response
}

async fn signup_attempt(
    state: AppState,
    attempt: Attempt,
    ctx: TenantCtx,
    headers: HeaderMap,
    body: String,
    request_id: RequestId,
) -> Response {
    let unavailable = || crate::bot_challenge::unavailable(&request_id, PORTAL_SIGNUPS);
    if !attempt.admit(&ctx, &headers).await {
        return unavailable();
    }
    let Ok(decided) = attempt.decide() else {
        return unavailable();
    };
    let checked = match check(&state, &attempt, &decided, &ctx, PORTAL_SIGNUPS, &body, true).await {
        Ok(checked) => checked,
        Err(answer) => return early(&request_id, PORTAL_SIGNUPS, answer),
    };
    // Step 4: the work detached on the bounded pool; the answer waits only for the floor.
    let limit = checked.values.portal_signup_max_concurrent();
    let work = state.signup_work.clone();
    let reserved = work
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < limit).then_some(n + 1))
        .is_ok();
    let task = state.clone();
    let worker = attempt.clone();
    if reserved {
        let deadline = checked.values.portal_signup_work_timeout();
        state.attempts.spawn(async move {
            let _slot = Slot(work);
            let done = tokio::time::timeout(deadline, run(&task, &worker, decided, &ctx, &checked)).await;
            match done {
                Ok(Ok(())) => {}
                Ok(Err(Unavailable)) => tracing::warn!("portal signup work failed"),
                Err(_) => tracing::warn!("portal signup work passed its deadline"),
            }
        });
    } else {
        crate::metrics::portal_signup_work_dropped();
        state.attempts.spawn(async move {
            let _ = refuse(&task, &worker, &decided, &ctx, &checked, reason::UNAVAILABLE, None).await;
        });
    }
    attempt.pad().await;
    accepted()
}

/// One reserved place on the signup pool, given back when the work ends, a panic included.
struct Slot(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// `portal-signup.refused`.
async fn refuse(
    state: &Identity,
    attempt: &Attempt,
    decided: &Decided,
    ctx: &TenantCtx,
    checked: &Checked,
    why: &'static str,
    user: Option<Uuid>,
) -> Result<(), Unavailable> {
    let tenant = ctx.tenant_id().ok_or(Unavailable)?;
    let extra = Extra {
        client_id: Some(checked.app.client_id.clone()),
        ..Extra::default()
    };
    observe(
        state,
        attempt,
        decided,
        tenant,
        SIGNUP_REFUSED,
        why,
        Some(checked.ask.email.clone()),
        user,
        extra,
        &checked.values,
    )
    .await
}

/// Steps 5 to 8.
async fn run(
    state: &Identity,
    attempt: &Attempt,
    decided: Decided,
    ctx: &TenantCtx,
    checked: &Checked,
) -> Result<(), Unavailable> {
    // 5.
    if !checked.app.offers_signup() {
        return refuse(state, attempt, &decided, ctx, checked, reason::SIGNUP_OFF, None).await;
    }
    let tenant = ctx.tenant_id().ok_or(Unavailable)?;
    let scope = crate::store::scope(tenant);
    let email = checked.ask.email.as_str();
    let values = &checked.values;
    // 6. The read-only throttles, then the user.
    let (found, (mine, all)) = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless/signup"))
            .await?;
        let counts = super::store::signup_counts(&mut tx, email, values.magic_link_window()).await?;
        let found = core_identity_data::signin::by_email(&mut tx, email).await?;
        tx.commit().await?;
        (found, counts)
    };
    if mine >= values.magic_link_max_per_window() || all >= values.portal_signup_tenant_max_per_hour() {
        return refuse(
            state,
            attempt,
            &decided,
            ctx,
            checked,
            reason::THROTTLED,
            found.as_ref().map(|(row, _)| row.user_id),
        )
        .await;
    }
    if let Some((row, status)) = &found {
        match (row.user_type.as_str(), status.as_str()) {
            ("PORTAL", "ACTIVE") => return sign_in(state, attempt, decided, ctx, checked).await,
            ("INTERNAL", _) => {
                return refuse(
                    state,
                    attempt,
                    &decided,
                    ctx,
                    checked,
                    reason::STAFF_ACCOUNT,
                    Some(row.user_id),
                )
                .await;
            }
            // A `PENDING_ACTIVATION` portal user may be a signup user: core decides (step 7).
            ("PORTAL", "PENDING_ACTIVATION") => {}
            _ => {
                return refuse(
                    state,
                    attempt,
                    &decided,
                    ctx,
                    checked,
                    reason::INACTIVE_USER,
                    Some(row.user_id),
                )
                .await;
            }
        }
    }
    let data = crate::pages::read::sign_in_data(state, ctx, &[])
        .await
        .map_err(|_| Unavailable)?;
    // The new user's one assignment is its root one, of the app's signup profile (kn-dev spec p9/02
    // R33).
    if data
        .magic_link_for_profile("PORTAL", checked.app.signup_profile.as_str())
        .is_none()
    {
        return refuse(
            state,
            attempt,
            &decided,
            ctx,
            checked,
            reason::METHOD_NOT_OFFERED,
            found.as_ref().map(|(row, _)| row.user_id),
        )
        .await;
    }
    // 7. Core's create, no transaction open.
    let expires_at = jiff::Timestamp::now() + values.portal_signup_ttl();
    let request = NewSignup {
        client_id: &checked.app.client_id,
        email,
        first_name: checked.ask.first_name.as_deref(),
        last_name: checked.ask.last_name.as_deref(),
        expires_at,
    };
    let timeout = state.settings.platform().core_timeout();
    let signed = match state.signups.create(tenant.as_uuid(), &request, timeout).await {
        Ok(signed) => signed,
        Err(refusal) => {
            let why = match refusal {
                Refused::SeatLimit => reason::SEAT_LIMIT,
                Refused::PendingLimit => reason::PENDING_LIMIT,
                Refused::EmailTaken => reason::EMAIL_TAKEN,
                Refused::SignupOff => reason::SIGNUP_OFF,
                Refused::Unavailable => {
                    tracing::warn!(tenant_id = %tenant.as_uuid(), "core's signup route did not answer");
                    reason::UNAVAILABLE
                }
            };
            return refuse(state, attempt, &decided, ctx, checked, why, None).await;
        }
    };
    // 8. The mint.
    let user = signed.user_id;
    let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
    loop {
        let observation = match state.core.security_subject(tenant.as_uuid(), user, deadline).await {
            Ok(observation) => observation,
            Err(security::Error::NotFound) => {
                return refuse(state, attempt, &decided, ctx, checked, reason::UNAVAILABLE, Some(user)).await;
            }
            Err(_) => return Err(Unavailable),
        };
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:headless/signup"))
            .await?;
        super::store::lock_signups(&mut tx).await?;
        let lock = fence::lock(&mut tx, user, deadline).await?;
        let current = match fence::target(&mut tx, &lock, &observation, deadline).await {
            Ok(Some(current)) => current,
            Ok(None) => {
                tx.rollback().await?;
                return refuse(state, attempt, &decided, ctx, checked, reason::UNAVAILABLE, Some(user)).await;
            }
            Err(fence::Error::Replan) => {
                tx.rollback().await?;
                continue;
            }
            Err(fence::Error::Unavailable) => return Err(Unavailable),
        };
        // Core's write is the generation the link is minted against; a later change of the user
        // means another request took over.
        if !current.admits(Purpose::PortalSignup)
            || current.generation.as_str() != signed.subject_generation
            || current.recipient() != Some(email)
        {
            tx.rollback().await?;
            return refuse(state, attempt, &decided, ctx, checked, reason::UNAVAILABLE, Some(user)).await;
        }
        let (mine, all) = super::store::signup_counts(&mut tx, email, values.magic_link_window()).await?;
        if mine >= values.magic_link_max_per_window() || all >= values.portal_signup_tenant_max_per_hour() {
            tx.rollback().await?;
            return refuse(state, attempt, &decided, ctx, checked, reason::THROTTLED, Some(user)).await;
        }
        super::mint(
            state,
            ctx,
            tx,
            lock,
            &current,
            &checked.ask,
            Purpose::PortalSignup,
            expires_at,
        )
        .await?;
        return Ok(());
    }
}

/// Step 6's sign-in branch: `POST I/sign-in-links` step 5, its refusals `sign-in.failed`.
async fn sign_in(
    state: &Identity,
    attempt: &Attempt,
    decided: Decided,
    ctx: &TenantCtx,
    checked: &Checked,
) -> Result<(), Unavailable> {
    match super::sign_in(state, attempt, ctx, checked).await? {
        Requested::Minted => Ok(()),
        Requested::Refused(user, why, auth_method) => {
            let outcome = Outcome::SignIn {
                login: checked.ask.email.clone(),
                user,
                client_id: Some(checked.app.client_id.clone()),
                auth_method,
                federation: None,
            };
            if settle(attempt, decided, outcome, Failure::Other(why), &checked.values).await {
                Ok(())
            } else {
                Err(Unavailable)
            }
        }
    }
}
