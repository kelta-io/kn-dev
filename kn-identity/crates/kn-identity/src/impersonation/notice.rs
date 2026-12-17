//! The notice to the impersonated user (kn-dev spec p10/14 R52). **Security path.**
//!
//! With `identity.impersonation.notify-user` true, one linkless message goes to the target through
//! spec p2/17's delivery intents (`IMPERSONATION_NOTICE`, the system template
//! `user.impersonation_notice`): when the session opened, how long it lasts and whether it can
//! change data. It never names the staff user or the stated reason. The template is data
//! (`message-templates`), so a tenant may word it differently.
//!
//! It runs after the impersonation's own transaction has committed, in its own, under the target's
//! user lock and the same fence as every other notice ([`crate::delivery::fence`]): a failure to
//! stage it never undoes or delays the impersonation, and is audited `impersonation.notice-failed`
//! with a closed reason. A crash between the two commits loses the notice and leaves the
//! `impersonation.started` entry as the record.

use jiff::Timestamp;
use uuid::Uuid;

use crate::audit::{Staged, events};
use crate::delivery::{fence, notices};
use crate::store::revoke::Revocations;
use crate::web::Identity;

/// Why the notice was not staged (the audit entry's closed `reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// The target has no address (a `SERVICE` user has none).
    RecipientMissing,
    /// The target is not one a notice may go to now (not `ACTIVE`, the tenant is not).
    NotDeliverable,
    /// Core, the database or the outbox failed.
    Unavailable,
}

impl Skipped {
    /// The reason the audit entry carries.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RecipientMissing => "recipient-missing",
            Self::NotDeliverable => "not-deliverable",
            Self::Unavailable => "unavailable",
        }
    }
}

fn unavailable<E>(_: E) -> Skipped {
    Skipped::Unavailable
}

/// What a notice tells (R52).
#[derive(Clone, Copy, Debug)]
pub struct Opened {
    /// When the session opened.
    pub at: Timestamp,
    /// When its token ends.
    pub until: Timestamp,
    /// `read-only` or `read-write`.
    pub mode: &'static str,
}

/// Stages the notice for `user` and writes `impersonation.notice-failed` when it cannot. Never
/// fails: the impersonation it announces is already committed.
pub async fn send(state: &Identity, tenant: Uuid, user: Uuid, opened: Opened) {
    let Err(skipped) = stage(state, tenant, user, opened).await else {
        return;
    };
    crate::metrics::impersonation("notice-failed");
    tracing::warn!(
        target: "security",
        action = "impersonation.notice-failed",
        tenant_id = %tenant,
        user_id = %user,
        reason = skipped.as_str(),
        "impersonation notice not staged"
    );
    let _ = record_failure(state, tenant, user, skipped).await;
}

async fn stage(state: &Identity, tenant: Uuid, user: Uuid, opened: Opened) -> Result<(), Skipped> {
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(unavailable)?;
    let scope = crate::store::scope(tenant_id);
    let deadline = tokio::time::Instant::now() + state.settings.platform().delivery().decision_deadline;
    // Core's observation first: no remote call with the transaction open.
    let observed = state
        .core
        .security_subject(tenant, user, deadline)
        .await
        .map_err(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation-notice"))
        .await
        .map_err(unavailable)?;
    let lock = fence::lock(&mut tx, user, deadline).await.map_err(unavailable)?;
    let current = fence::target(&mut tx, &lock, &observed, deadline)
        .await
        .map_err(unavailable)?
        .ok_or(Skipped::NotDeliverable)?;
    if current.recipient().is_none() {
        return Err(Skipped::RecipientMissing);
    }
    if !current.admits(crate::delivery::crypto::Purpose::ImpersonationNotice) {
        return Err(Skipped::NotDeliverable);
    }
    let wake = notices::enqueue(
        state,
        &mut tx,
        &lock,
        &current,
        notices::Transition::ImpersonationOpened(opened.at, opened.until, opened.mode),
    )
    .await
    .map_err(unavailable)?;
    Revocations::new()
        .commit_audited(&state.outbox, tx, vec![wake], Staged::new(), &state.audit)
        .await
        .map_err(unavailable)?;
    Ok(())
}

async fn record_failure(state: &Identity, tenant: Uuid, user: Uuid, skipped: Skipped) -> Result<(), ()> {
    let tenant_id = kn_db::TenantId::from_uuid(tenant).map_err(|_| ())?;
    let scope = crate::store::scope(tenant_id);
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation-notice"))
        .await
        .map_err(|_| ())?;
    let event = events::impersonation_notice_failed(user, skipped.as_str())
        .build()
        .map_err(|_| ())?;
    let mut staged = Staged::new();
    staged.enqueue(&state.audit, &mut tx, event).await.map_err(|_| ())?;
    staged.commit(&state.audit, tx).await.map_err(|_| ())?;
    Ok(())
}
