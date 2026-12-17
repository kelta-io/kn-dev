//! Atomic linkless transition notices. They carry no authorization link and have no automatic
//! expiry. Current subject/credential fences still govern every eventual dispatch attempt.
use super::{
    crypto::{FrozenRequest, Identity, Purpose},
    fence::Current,
    store,
};
use crate::store::sql::UserLock;
use jiff::Timestamp;
use kn_db::TenantTx;
use std::collections::BTreeMap;
use uuid::Uuid;

/// One actual committed transition; ACCOUNT_LOCKED never means "still locked at dispatch".
pub enum Transition {
    /// The password mutation committed at this fresh database time.
    PasswordChanged(Timestamp),
    /// This actual lock transition selected this fixed unlock time.
    AccountLocked(Timestamp),
    /// An admin unlock lifted a lock in force at this fresh database time (kn-dev spec p5/04 C10).
    AccountUnlocked(Timestamp),
    /// A second factor was enrolled at this time (kn-dev spec p5/05 C12).
    MfaEnrolled(Timestamp),
    /// An admin or an operator reset the second factor at this time (C12).
    MfaReset(Timestamp),
    /// The second factor locked at the first time, until the second (C7, C12).
    MfaLocked(Timestamp, Timestamp),
    /// A staff impersonation of the user opened at the first time, ending at the second, in the
    /// mode (`read-only` or `read-write`) (kn-dev spec p10/14 R52).
    ImpersonationOpened(Timestamp, Timestamp, &'static str),
}
/// Inserts one sealed immutable intent and ID-only wake in the SAME transaction as the actual
/// password/lock transition. Call only after determining the SQL transition really occurred.
/// The returned receipt must be committed with the caller's other outbox effects.
pub async fn enqueue(
    state: &crate::web::Identity,
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    current: &Current,
    transition: Transition,
) -> Result<kn_outbox::PendingReceipt, store::Error> {
    lock.check(tx)?;
    if current.row.tenant_id != tx.tenant() || current.row.user_id != lock.user() || !current.active_password_user() {
        return Err(store::Error::Invalid);
    }
    let Some(recipient) = current.recipient() else {
        return Err(store::Error::Invalid);
    };
    let mut notice_mode = None;
    let (purpose, key, at, until) = match transition {
        Transition::ImpersonationOpened(at, until, mode) => {
            notice_mode = Some(mode);
            (Purpose::ImpersonationNotice, "openedAt", at, Some(until.to_string()))
        }
        Transition::PasswordChanged(at) => (Purpose::PasswordChanged, "changedAt", at, None),
        Transition::AccountLocked(at) => (Purpose::AccountLocked, "unlockAt", at, None),
        Transition::AccountUnlocked(at) => (Purpose::AccountUnlocked, "unlockedAt", at, None),
        Transition::MfaEnrolled(at) => (Purpose::MfaEnrolled, "changedAt", at, None),
        Transition::MfaReset(at) => (Purpose::MfaReset, "changedAt", at, None),
        Transition::MfaLocked(at, until) => (Purpose::MfaLocked, "changedAt", at, Some(until.to_string())),
    };
    let id = Uuid::now_v7();
    let identity =
        Identity::new(tx.tenant().as_uuid(), id, lock.user(), None, purpose).map_err(|_| store::Error::Invalid)?;
    let timestamp = at.to_string();
    let mut variables = BTreeMap::from([(key, timestamp.as_str())]);
    if let Some(until) = until.as_deref() {
        if let Some(mode) = notice_mode {
            variables.insert("until", until);
            variables.insert("mode", mode);
        } else {
            variables.insert("lockedUntil", until);
        }
    }
    if let Some(name) = current.row.first_name.as_deref().filter(|name| !name.trim().is_empty()) {
        variables.insert("firstName", name);
    }
    // Kn-dev spec p9/08 R17: the recipient's node.
    let node = super::node::of_recipient(tx, lock).await?;
    let request = FrozenRequest::freeze(
        identity,
        recipient,
        variables,
        node,
        state.settings.platform().delivery().max_request_bytes,
    )
    .map_err(|_| store::Error::Invalid)?;
    let envelope = state
        .delivery_key
        .seal(identity, &request)
        .map_err(|_| store::Error::Invalid)?;
    let epoch = store::credential_epoch(tx, lock).await?;
    store::insert_intent(
        tx,
        lock,
        store::NewIntent {
            identity,
            work: None,
            generation: &current.generation,
            credential_epoch: epoch,
            protected: current.protected,
            envelope: &envelope,
            expires_at: None,
            org_node: node,
        },
    )
    .await?;
    super::queue::wake(&state.outbox, tx, lock, id, &kn_nats::EventContext::default()).await
}
