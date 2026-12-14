//! The outcome write of a failed attempt (spec p2/11 → One answer for every failure, step 4): one
//! `security_subject` call, then one transaction, under `identity.delivery.decision-deadline-ms`,
//! in a task of its own that shutdown joins. The attempt answers at the floor whatever the write
//! is doing: `401` when it committed, `503` when it failed or has not finished. An unfinished
//! write may still commit, so a wrong guess stays counted.

use std::future::Future;

use kn_config::Secret;
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use super::Staged;
use super::attempt::{Attempt, Decided};
use super::coalesce::{self, Extra, Observation, REDEEM_FAILED, SIGN_IN_FAILED};
use super::events;
use crate::core_client::security;
use crate::delivery::fence;
use crate::settings::Values;
use crate::store::sql::{self, Credential, UserLock};

/// `password.change-failed`'s `policy`: the rules or a reused password.
pub const POLICY: &str = "policy";
/// `password.change-failed`'s `conflict`.
pub const CONFLICT: &str = "conflict";

/// Why a sign-in failed, other than a wrong password of a usable credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// No active user has this login.
    UnknownLogin,
    /// The user has no credential.
    NoCredential,
    /// Reclassified at the fence: the user or tenant stopped being usable.
    InactiveUser,
    /// The account is locked.
    Locked,
    /// The hash changed since it was read.
    StaleCredential,
    /// The tenant offers no password method to the user's type, or none at all (kn-dev spec
    /// p5/02 C12).
    MethodNotOffered,
    /// A magic-link request past `identity.magic-link.max-links` (kn-dev spec p5/10).
    Throttled,
    /// A magic-link redeem whose landing cookie does not match its `csrf` (kn-dev spec p5/10).
    MagicLinkInvalid,
    /// A magic link of a user with a second factor (kn-dev spec p5/05 C1).
    MfaRequired,
    /// The method is offered to the user but allowed at none of their live assignments' nodes
    /// (kn-dev spec p9/09 R18, R26 (b), (c)): a wrong password's work, never counted.
    MethodNotAllowed,
}

impl Reason {
    /// The catalog's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownLogin => "unknown-login",
            Self::NoCredential => "no-credential",
            Self::InactiveUser => "inactive-user",
            Self::Locked => "locked",
            Self::StaleCredential => "stale-credential",
            Self::MethodNotOffered => "method-not-offered",
            Self::Throttled => "throttled",
            Self::MagicLinkInvalid => "magic-link-invalid",
            Self::MfaRequired => "mfa-required",
            Self::MethodNotAllowed => "method-not-allowed",
        }
    }
}

/// A failed credential check.
#[derive(Debug)]
pub enum Failure {
    /// A wrong password of a usable credential: counted, with an individual event.
    Wrong(Box<Credential>),
    /// Anything else: a window, on a sign-in.
    Other(Reason),
    /// A known user whose type the password method does not sign in (kn-dev spec p5/02 C12): with a
    /// credential it is counted like a wrong password, with an individual `method-not-offered`
    /// event; without one, a window of that reason.
    NotOffered(Option<Box<Credential>>),
}

/// The federated sign-in a password attempt confirms (kn-dev spec p5/06 C12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Federation {
    /// The `oidc-providers` row.
    pub provider: String,
    /// The `oidc` `auth-methods` row.
    pub auth_method: String,
}

/// What the attempt was for: its callers name their outcome.
#[derive(Clone, Debug)]
pub enum Purpose {
    /// A sign-in.
    SignIn {
        /// The typed login.
        login: String,
        /// The account, `None` for an unknown login.
        user: Option<Uuid>,
        /// The client signing in.
        client_id: Option<String>,
        /// The `auth-methods` row the attempt used, when known (kn-dev spec p5/06 C17).
        auth_method: Option<String>,
        /// A federated link's confirmation (kn-dev spec p5/06 C12): a wrong password is
        /// `link-confirm-failed`, and every entry names the provider and the oidc method.
        federation: Option<Federation>,
    },
    /// A password change or forced change by `user`: never a window, never `sign-in.failed`.
    Change {
        /// The caller.
        user: Uuid,
    },
}

impl Purpose {
    fn user(&self) -> Option<Uuid> {
        match self {
            Self::SignIn { user, .. } => *user,
            Self::Change { user } => Some(*user),
        }
    }
}

/// The write failed: nothing committed.
#[derive(Debug)]
struct Unwritten;

impl From<sqlx::Error> for Unwritten {
    fn from(_: sqlx::Error) -> Self {
        Self
    }
}
impl From<kn_audit::AuditError> for Unwritten {
    fn from(_: kn_audit::AuditError) -> Self {
        Self
    }
}
impl From<kn_outbox::OutboxError> for Unwritten {
    fn from(_: kn_outbox::OutboxError) -> Self {
        Self
    }
}
impl From<kn_db::DbError> for Unwritten {
    fn from(_: kn_db::DbError) -> Self {
        Self
    }
}

enum Step {
    Done,
    Replan,
    Reclassified(Reason),
}

/// Runs `write` in a task of its own, holding the attempt's permit, and answers at the floor: `true`
/// when it committed by then. A write still running goes on, and may still commit.
async fn at_floor(attempt: &Attempt, write: impl Future<Output = Result<(), Unwritten>> + Send + 'static) -> bool {
    let mut write = attempt.state().attempts.spawn(write);
    tokio::select! {
        written = &mut write => {
            attempt.pad().await;
            matches!(written, Ok(Ok(())))
        }
        () = attempt.pad() => write.is_finished() && matches!((&mut write).await, Ok(Ok(()))),
    }
}

/// The outcome write of a failed credential check.
pub async fn settle(attempt: &Attempt, decided: Decided, purpose: Purpose, failure: Failure, values: &Values) -> bool {
    let (task, values) = (attempt.clone(), values.clone());
    at_floor(attempt, async move {
        write(&task, &decided, &purpose, failure, &values).await
    })
    .await
}

async fn write(
    attempt: &Attempt,
    decided: &Decided,
    purpose: &Purpose,
    failure: Failure,
    values: &Values,
) -> Result<(), Unwritten> {
    let state = attempt.state();
    let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
    let written = timeout_at(deadline, async {
        let mut failure = failure;
        loop {
            let step = match observe(attempt, purpose, deadline).await? {
                Subject::Gone => {
                    failure = Failure::Other(Reason::InactiveUser);
                    window(attempt, decided, purpose, Reason::InactiveUser, values, deadline).await?
                }
                Subject::Unknown => match &failure {
                    Failure::Other(reason) => window(attempt, decided, purpose, *reason, values, deadline).await?,
                    Failure::NotOffered(_) => {
                        window(attempt, decided, purpose, Reason::MethodNotOffered, values, deadline).await?
                    }
                    Failure::Wrong(_) => return Err(Unwritten),
                },
                Subject::Known(observed) => match &failure {
                    Failure::Wrong(credential) => {
                        count(
                            attempt, decided, purpose, credential, &observed, values, deadline, false,
                        )
                        .await?
                    }
                    Failure::NotOffered(Some(credential)) => {
                        count(attempt, decided, purpose, credential, &observed, values, deadline, true).await?
                    }
                    Failure::NotOffered(None) => {
                        window(attempt, decided, purpose, Reason::MethodNotOffered, values, deadline).await?
                    }
                    Failure::Other(reason) => window(attempt, decided, purpose, *reason, values, deadline).await?,
                },
            };
            match step {
                Step::Done => return Ok(()),
                Step::Replan => {}
                Step::Reclassified(reason) => {
                    window(attempt, decided, purpose, reason, values, deadline).await?;
                    return Ok(());
                }
            }
        }
    })
    .await;
    written.unwrap_or(Err(Unwritten))
}

enum Subject {
    Known(security::SubjectObservation),
    /// An unknown login: the fresh id was not found.
    Unknown,
    /// A known id core no longer has.
    Gone,
}

/// The `security_subject` call every outcome makes, so a slow or failed core stalls all alike.
async fn observe(attempt: &Attempt, purpose: &Purpose, deadline: Instant) -> Result<Subject, Unwritten> {
    let state = attempt.state();
    let tenant = attempt.tenant_uuid().ok_or(Unwritten)?;
    let known = purpose.user();
    let id = known.unwrap_or_else(Uuid::new_v4);
    match (state.core.security_subject(tenant, id, deadline).await, known) {
        (Ok(observed), Some(_)) => Ok(Subject::Known(observed)),
        (Err(security::Error::NotFound), None) => Ok(Subject::Unknown),
        (Err(security::Error::NotFound), Some(_)) => Ok(Subject::Gone),
        _ => Err(Unwritten),
    }
}

/// A wrong password of a usable credential under the user fence: the count, its event and the lock
/// transition's, in one commit. A case the fence reclassifies counts nothing. `not_offered`: the
/// attempt named a user whose type the password method does not sign in (kn-dev spec p5/02 C12),
/// counted alike; its event's reason is `method-not-offered`, and so is a reclassified one's,
/// unless the user is gone.
#[allow(clippy::too_many_arguments)]
async fn count(
    attempt: &Attempt,
    decided: &Decided,
    purpose: &Purpose,
    credential: &Credential,
    observed: &security::SubjectObservation,
    values: &Values,
    deadline: Instant,
    not_offered: bool,
) -> Result<Step, Unwritten> {
    let step = count_once(
        attempt,
        decided,
        purpose,
        credential,
        observed,
        values,
        deadline,
        not_offered,
    )
    .await?;
    Ok(match step {
        Step::Reclassified(reason) if not_offered && reason != Reason::InactiveUser => {
            Step::Reclassified(Reason::MethodNotOffered)
        }
        step => step,
    })
}

#[allow(clippy::too_many_arguments)]
async fn count_once(
    attempt: &Attempt,
    decided: &Decided,
    purpose: &Purpose,
    credential: &Credential,
    observed: &security::SubjectObservation,
    values: &Values,
    deadline: Instant,
    not_offered: bool,
) -> Result<Step, Unwritten> {
    let state = attempt.state();
    let scope = attempt.scope().ok_or(Unwritten)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:audit/outcome"))
        .await?;
    let lock = fence::lock(&mut tx, credential.user_id, deadline)
        .await
        .map_err(|_| Unwritten)?;
    let current = match fence::target(&mut tx, &lock, observed, deadline).await {
        Ok(Some(current)) if current.active_password_user() => current,
        Ok(_) => return Ok(Step::Reclassified(Reason::InactiveUser)),
        Err(fence::Error::Replan) => return Ok(Step::Replan),
        Err(fence::Error::Unavailable) => return Err(Unwritten),
    };
    let Some(before) = sql::credential_for_update(&mut tx, &lock).await? else {
        return Ok(Step::Reclassified(Reason::NoCredential));
    };
    let now = sql::fresh_now(&mut tx).await?;
    // A stale verification may not update a newer password's failure history. Repeated attempts
    // during an existing lock do not create another committed transition.
    if before.id != credential.id || before.password_hash != credential.password_hash {
        return Ok(Step::Reclassified(Reason::StaleCredential));
    }
    if before.is_locked(now) {
        return Ok(Step::Reclassified(Reason::Locked));
    }
    let duration = values.lockout_duration().as_secs();
    sql::count_failure(&mut tx, credential.id, values.lockout_threshold(), duration).await?;
    let mut staged = Staged::new();
    let event = match purpose {
        Purpose::SignIn {
            login,
            client_id,
            federation,
            ..
        } if not_offered => {
            events::method_not_offered(credential.user_id, login, client_id.as_deref(), federation.as_ref())
        }
        Purpose::SignIn {
            login,
            client_id,
            federation: Some(federation),
            ..
        } => events::link_confirm_failed(credential.user_id, login, client_id.as_deref(), federation),
        Purpose::SignIn { login, client_id, .. } => {
            events::wrong_password(credential.user_id, login, client_id.as_deref())
        }
        Purpose::Change { user } => events::password_change_failed(*user, "current-password-invalid"),
    };
    let event = attempt.stamp(event).build()?;
    staged
        .enqueue_decided(&state.audit, &mut tx, event, decided.token(attempt))
        .await?;
    let after = sql::credential_for_update(&mut tx, &lock).await?.ok_or(Unwritten)?;
    let now = sql::fresh_now(&mut tx).await?;
    if let Some(unlock_at) = after.locked_until.filter(|until| *until > now) {
        locked(attempt, decided, &mut tx, &mut staged, &lock, &after, unlock_at).await?;
        let notice = crate::delivery::notices::enqueue(
            state,
            &mut tx,
            &lock,
            &current,
            crate::delivery::notices::Transition::AccountLocked(unlock_at),
        )
        .await
        .map_err(|_| Unwritten)?;
        staged
            .commit_with(&state.audit, &state.outbox, vec![notice], tx)
            .await?;
    } else {
        staged.commit(&state.audit, tx).await?;
    }
    Ok(Step::Done)
}

async fn locked(
    attempt: &Attempt,
    decided: &Decided,
    tx: &mut kn_db::TenantTx<'_>,
    staged: &mut Staged,
    lock: &UserLock,
    after: &Credential,
    unlock_at: jiff::Timestamp,
) -> Result<(), Unwritten> {
    let attempts = u32::try_from(after.failed_attempts).unwrap_or(0);
    let event = events::account_locked(lock.user(), attempts, unlock_at.to_string());
    let event = attempt.stamp(event).build()?;
    let queue = &attempt.state().audit;
    staged.enqueue_decided(queue, tx, event, decided.token(attempt)).await?;
    Ok(())
}

/// Every other failure: the window upsert on a sign-in, `conflict` on a change.
async fn window(
    attempt: &Attempt,
    decided: &Decided,
    purpose: &Purpose,
    reason: Reason,
    values: &Values,
    deadline: Instant,
) -> Result<Step, Unwritten> {
    let state = attempt.state();
    let scope = attempt.scope().ok_or(Unwritten)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:audit/outcome"))
        .await?;
    tx.bound_security_deadline(deadline).map_err(|_| Unwritten)?;
    let mut staged = Staged::new();
    match purpose {
        Purpose::SignIn {
            login,
            user,
            client_id,
            auth_method,
            federation,
        } => {
            let extra = Extra {
                provider: federation.as_ref().map(|f| f.provider.clone()),
                auth_method: federation
                    .as_ref()
                    .map(|f| f.auth_method.clone())
                    .or_else(|| auth_method.clone()),
                ..Extra::default()
            };
            let observation = Observation {
                event_type: SIGN_IN_FAILED,
                reason: reason.as_str(),
                login: Some(login.clone()),
                user: if reason == Reason::UnknownLogin { None } else { *user },
                target: client_id.as_deref().map(events::oauth_client),
                ip: attempt.client_ip(),
                extra,
            };
            coalesce::observe(attempt, decided, &mut tx, &mut staged, &observation, values).await?;
        }
        Purpose::Change { user } => {
            let event = attempt.stamp(events::password_change_failed(*user, CONFLICT)).build()?;
            staged
                .enqueue_decided(&state.audit, &mut tx, event, decided.token(attempt))
                .await?;
        }
    }
    staged.commit(&state.audit, tx).await?;
    Ok(Step::Done)
}

/// Runs `write` to its end, inside its own deadline, and answers no sooner than the floor.
async fn past_floor(attempt: &Attempt, write: impl Future<Output = Result<(), Unwritten>> + Send + 'static) -> bool {
    let written = attempt.state().attempts.spawn(write).await;
    attempt.pad().await;
    matches!(written, Ok(Ok(())))
}

/// A refused change that did not reach the credential write (`policy`, or a `conflict` found after
/// the hash): one `password.change-failed`, through the same write and floor. A `conflict` follows
/// a right current password and the wait for the user lock, which may outlast the floor and has no
/// failure to look like, so its write runs to its end: the loser of a race answers `409`.
pub async fn settle_change(attempt: &Attempt, decided: Decided, user: Uuid, reason: &'static str) -> bool {
    let task = attempt.clone();
    let write = async move {
        let state = task.state();
        let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
        timeout_at(deadline, async {
            let scope = task.scope().ok_or(Unwritten)?;
            let mut tx = state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:audit/outcome"))
                .await?;
            tx.bound_security_deadline(deadline).map_err(|_| Unwritten)?;
            let event = task.stamp(events::password_change_failed(user, reason)).build()?;
            let mut staged = Staged::new();
            staged
                .enqueue_decided(&state.audit, &mut tx, event, decided.token(&task))
                .await?;
            staged.commit(&state.audit, tx).await?;
            Ok(())
        })
        .await
        .unwrap_or(Err(Unwritten))
    };
    if reason == CONFLICT {
        past_floor(attempt, write).await
    } else {
        at_floor(attempt, write).await
    }
}

/// What a refused redeem presented.
#[derive(Debug)]
pub enum Refused {
    /// A token that cannot be a link: `unknown`.
    Malformed,
    /// A token: the failed-link read names the reason.
    Token(Secret<[u8; 32]>),
    /// An open link the policy refused.
    Policy {
        /// The link.
        link: Uuid,
        /// Its user.
        user: Uuid,
        /// Its purpose.
        purpose: String,
    },
}

/// A refused redeem's outcome write: the window upsert, without the Core call (a secret link
/// decides, not a login), after the read that tells a link's states apart.
pub async fn settle_redeem(attempt: &Attempt, decided: Decided, refused: Refused, values: &Values) -> bool {
    let (task, values) = (attempt.clone(), values.clone());
    at_floor(attempt, async move {
        let state = task.state();
        let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
        timeout_at(deadline, async {
            let scope = task.scope().ok_or(Unwritten)?;
            let mut tx = state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:audit/outcome"))
                .await?;
            tx.bound_security_deadline(deadline).map_err(|_| Unwritten)?;
            // Kn-dev spec p5/10 C17: a known link's entry carries its purpose.
            let (reason, link, user, purpose) = match &refused {
                Refused::Malformed => ("unknown", None, None, None),
                Refused::Policy { link, user, purpose } => ("policy", Some(*link), Some(*user), Some(purpose.clone())),
                Refused::Token(hash) => match sql::failed_link(&mut tx, hash).await? {
                    Some(failed) => (
                        failed.reason,
                        Some(failed.id),
                        Some(failed.user_id),
                        Some(failed.purpose),
                    ),
                    None => ("unknown", None, None, None),
                },
            };
            let observation = Observation {
                event_type: REDEEM_FAILED,
                reason,
                login: None,
                user,
                target: link.map(events::claim_link),
                ip: task.client_ip(),
                extra: Extra {
                    purpose,
                    ..Extra::default()
                },
            };
            let mut staged = Staged::new();
            coalesce::observe(&task, &decided, &mut tx, &mut staged, &observation, &values).await?;
            staged.commit(&state.audit, tx).await?;
            Ok(())
        })
        .await
        .unwrap_or(Err(Unwritten))
    })
    .await
}

/// A federated sign-in's refusal (kn-dev spec p5/06 → Callback, C17): its reason and details.
/// The IdP's email is never its login; `user` is set once an account was identified.
#[derive(Clone, Debug)]
pub struct FederationRefusal {
    /// The `sign-in.failed` reason.
    pub reason: &'static str,
    /// The identified account.
    pub user: Option<Uuid>,
    /// The client of the pending request.
    pub client_id: Option<String>,
    /// The provider, the method, `idpError` and `check`.
    pub extra: Extra,
}

/// Writes `refusal` through its coalescing window (per tenant, address and reason, and per user
/// when one is known), then waits for the floor like a failed password. Counts no password
/// failure. `false`: the write failed or outran the floor (the caller answers `503`).
pub async fn settle_federation(
    attempt: &Attempt,
    decided: Decided,
    refusal: FederationRefusal,
    values: &Values,
) -> bool {
    attempt.set_floor(values.min_failure());
    let (task, values) = (attempt.clone(), values.clone());
    at_floor(attempt, async move {
        let state = task.state();
        let deadline = Instant::now() + state.settings.platform().delivery().decision_deadline;
        timeout_at(deadline, async {
            let scope = task.scope().ok_or(Unwritten)?;
            let mut tx = state
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:audit/outcome"))
                .await?;
            tx.bound_security_deadline(deadline).map_err(|_| Unwritten)?;
            let observation = Observation {
                event_type: SIGN_IN_FAILED,
                reason: refusal.reason,
                login: None,
                user: refusal.user,
                target: refusal.client_id.as_deref().map(events::oauth_client),
                ip: task.client_ip(),
                extra: refusal.extra,
            };
            let mut staged = Staged::new();
            coalesce::observe(&task, &decided, &mut tx, &mut staged, &observation, &values).await?;
            staged.commit(&state.audit, tx).await?;
            Ok(())
        })
        .await
        .unwrap_or(Err(Unwritten))
    })
    .await
}
