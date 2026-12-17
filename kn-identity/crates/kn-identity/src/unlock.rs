//! `POST I/account-unlocks` (kn-dev spec p5/04 C10, C11): an administrator lifts a user's lockout.
//!
//! The caller is admitted as spec p2/17's commands are ([`crate::delivery::commands`]): only a
//! user's code-flow access token ([`code_flow_caller`]), then core's admission for
//! `ACCOUNT_UNLOCK` (current `MANAGE_USERS` for the target tenant; a platform admin across tenants
//! and for a platform-admin grant holder), all before the target is looked up. The decision is one
//! `TenantTx` of the target tenant under the user lock: `wasLocked` is `locked_until > now()`, and
//! only then are the count and the lock cleared and the linkless notice `user.account_unlocked`
//! staged. Every unlock writes `account.unlocked`. An unlock of a user who is not locked changes
//! nothing: a running count is not zeroed (review finding 3).

use axum::http::StatusCode;
use jiff::Timestamp;
use kn_jsonapi::{ErrorObject, Source};
use uuid::Uuid;

use crate::audit::links::Acting;
use crate::audit::{Staged, events};
use crate::core_client::security::{Action, AdmissionRequest, CallerAdmission, Resource};
use crate::delivery::commands::{Failure, Target, code_flow_caller, parse_as};
use crate::delivery::{fence, notices};
use crate::store::revoke::Revocations;
use crate::store::sql::{self, UserLock};

/// The JSON:API type of the request and the answer.
pub const TYPE: &str = "account-unlocks";

/// A committed unlock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unlocked {
    /// The command's id (UUIDv7), kept only in the answer.
    pub id: Uuid,
    /// The target user.
    pub user: Uuid,
    /// A lock was lifted.
    pub was_locked: bool,
    /// The database clock of the decision.
    pub unlocked_at: Timestamp,
}

/// Why an unlock did not commit: spec p2/17's command refusals, and a `SERVICE` user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A refusal shared with spec p2/17's commands.
    Command(Failure),
    /// A `SERVICE` user has no password: `400` `INVALID_PAYLOAD` at `userId`.
    Service,
}

impl From<Failure> for Refused {
    fn from(failure: Failure) -> Self {
        Self::Command(failure)
    }
}

impl From<crate::core_client::security::Error> for Refused {
    fn from(error: crate::core_client::security::Error) -> Self {
        Self::Command(error.into())
    }
}

impl Refused {
    fn object(self) -> ErrorObject {
        match self {
            Self::Command(failure) => failure.object(),
            Self::Service => ErrorObject::new(
                StatusCode::BAD_REQUEST,
                "INVALID_PAYLOAD",
                "A SERVICE user has no password to unlock",
            )
            .with_source(Source::Pointer("/data/attributes/userId".to_owned())),
        }
    }
}

/// The decision under the user lock (C10 steps 1–5).
async fn commit(
    state: &crate::web::Identity,
    admission: &CallerAdmission,
    tenant: Uuid,
    mut tx: kn_db::TenantTx<'_>,
    lock: UserLock,
    current: fence::Current,
) -> Result<Unlocked, Refused> {
    let user = lock.user();
    if !admission.current(
        Action::AccountUnlock,
        tenant,
        Resource::User { user_id: user },
        current.now,
    ) {
        return Err(Failure::Unavailable.into());
    }
    admission
        .bind_deadline(&mut tx, current.now, current.clock_started)
        .map_err(|_| Failure::Unavailable)?;
    if !admission.permits_protection(current.protected) {
        return Err(Failure::Forbidden.into());
    }
    if current.row.user_type == "SERVICE" {
        return Err(Refused::Service);
    }
    let credential = sql::credential_for_update(&mut tx, &lock)
        .await
        .map_err(|_| Failure::Unavailable)?
        .ok_or(Failure::CredentialMissing)?;
    let now = sql::fresh_now(&mut tx).await.map_err(|_| Failure::Unavailable)?;
    let was_locked = credential.is_locked(now);
    let mut wakes = Vec::new();
    if was_locked {
        if !sql::unlock(&mut tx, &lock, credential.id)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            return Err(Failure::CredentialMissing.into());
        }
        // The user is told; a user that cannot sign in (not ACTIVE, a tenant that is not) has no
        // mail to receive, and the lock is lifted all the same (the status does not matter).
        if current.active_password_user() {
            let notice = notices::enqueue(
                state,
                &mut tx,
                &lock,
                &current,
                notices::Transition::AccountUnlocked(now),
            )
            .await
            .map_err(|_| Failure::Unavailable)?;
            wakes.push(notice);
        }
    }
    let acting = Acting::caller(tenant, admission.actor());
    let event = acting
        .on(events::account_unlocked(user, was_locked, None))
        .build()
        .map_err(|_| Failure::Unavailable)?;
    let mut audit = Staged::new();
    audit
        .enqueue(&state.audit, &mut tx, event)
        .await
        .map_err(|_| Failure::Unavailable)?;
    Revocations::new()
        .commit_audited(&state.outbox, tx, wakes, audit, &state.audit)
        .await
        .map_err(|_| Failure::Unavailable)?;
    tracing::info!(
        target: "security",
        action = "account.unlocked",
        tenant_id = %tenant,
        user_id = %user,
        was_locked,
        "account unlocked"
    );
    Ok(Unlocked {
        id: Uuid::now_v7(),
        user,
        was_locked,
        unlocked_at: now,
    })
}

/// Admission outside every lock, then the decision under the original request budget; a changed
/// observation replans after rollback, as spec p2/17's commands do.
pub async fn execute(
    state: &crate::web::Identity,
    ctx: &crate::web::TenantCtx,
    target: Target,
) -> Result<Unlocked, Refused> {
    let deadline = tokio::time::Instant::now() + state.settings.platform().delivery().decision_deadline;
    let tenant = target.tenant.unwrap_or(ctx.id());
    let resource = Resource::User { user_id: target.user };
    let request = AdmissionRequest::for_context(ctx, Action::AccountUnlock, tenant, resource)?;
    let admission = state.core.security_admit(request, deadline).await?;
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(|_| Failure::Unavailable)?;
    let scope = crate::store::scope(tenant_id);
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(Failure::Unavailable.into());
        }
        let observed = match state.core.security_subject(tenant, target.user, deadline).await {
            Ok(observed) => Some(observed),
            Err(crate::core_client::security::Error::NotFound) => None,
            Err(error) => return Err(error.into()),
        };
        let mut tx = tokio::time::timeout_at(
            deadline,
            state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:unlock")),
        )
        .await
        .map_err(|_| Failure::Unavailable)?
        .map_err(|_| Failure::Unavailable)?;
        let lock = fence::lock(&mut tx, target.user, deadline)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let found = match observed {
            Some(observed) => match fence::target(&mut tx, &lock, &observed, deadline).await {
                Ok(found) => found,
                Err(fence::Error::Replan) => {
                    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                    continue;
                }
                Err(fence::Error::Unavailable) => return Err(Failure::Unavailable.into()),
            },
            None => {
                // A 404 observation discloses nothing until absence is proven under the locks with
                // a still-current admission.
                let row = core_identity_data::security::target(&mut tx, target.user)
                    .await
                    .map_err(|_| Failure::Unavailable)?;
                if row.is_some() {
                    tx.rollback().await.map_err(|_| Failure::Unavailable)?;
                    continue;
                }
                None
            }
        };
        let Some(current) = found else {
            let clock_started = tokio::time::Instant::now();
            let now = sql::fresh_now(&mut tx).await.map_err(|_| Failure::Unavailable)?;
            if !admission.current(Action::AccountUnlock, tenant, resource, now) {
                return Err(Failure::Unavailable.into());
            }
            admission
                .bind_deadline(&mut tx, now, clock_started)
                .map_err(|_| Failure::Unavailable)?;
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            return Err(Failure::NotFound.into());
        };
        let effective = admission
            .effective_deadline(current.now, current.clock_started)
            .map_err(|_| Failure::Unavailable)?
            .min(current.deadline);
        return tokio::time::timeout_at(effective, commit(state, &admission, tenant, tx, lock, current))
            .await
            .map_err(|_| Failure::Unavailable)?;
    }
}

/// `POST I/account-unlocks`.
pub async fn unlock(
    axum::extract::State(state): axum::extract::State<crate::web::AppState>,
    axum::extract::Path(slug): axum::extract::Path<String>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    request_id: kn_service::RequestId,
    headers: axum::http::HeaderMap,
    body: String,
) -> axum::response::Response {
    use crate::web::{api_created, api_error};
    use axum::response::IntoResponse as _;
    let ctx = match crate::web::resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let path = uri.path();
    let mut response = async {
        if let Err(failure) = code_flow_caller(&ctx.assertion) {
            return api_error(&request_id, path, failure.object());
        }
        let target = match parse_as(&body, TYPE) {
            Ok(target) => target,
            Err(error) => return api_error(&request_id, path, error),
        };
        match execute(&state, &ctx, target).await {
            Err(refused) => api_error(&request_id, path, refused.object()),
            Ok(done) => {
                let resource = kn_jsonapi::Resource::new(TYPE, crate::wire::wire(crate::wire::UNLOCK, done.id))
                    .attribute("userId", crate::wire::wire(crate::wire::USER, done.user))
                    .attribute("wasLocked", done.was_locked)
                    .attribute("unlockedAt", done.unlocked_at.to_string());
                api_created(&request_id, path, resource)
            }
        }
    }
    .await;
    crate::pages::security_headers(response.headers_mut());
    crate::web::cors(
        &headers,
        &state.settings.platform().cors_origins(),
        false,
        &mut response,
    );
    response
}

#[cfg(test)]
mod it;
