//! A node-bound sign-in method removed (kn-dev spec p9/09 R34): every grant that recorded it is
//! revoked, and every session it signed in purged, through the revoke procedure under each user's
//! lock, reason `method-removed`. It runs only from the `auth-methods` `ConfigChanged` handler
//! (rule 3), on a `Deleted` delivery.
//!
//! A provider an `auth-methods` row names cannot be deleted (core's `provider` reference is
//! `restrict`), so a node-bound provider's removal always follows its methods' removal: their
//! deliveries end what it signed in. A tenant-wide method's grants and sessions (recorded at the
//! tenant's node) are left: a later switch or silent sign-in finds no method by their id and
//! allows nothing (R34).
//!
//! Every pod runs the handler: the revoke and the purge are idempotent (a grant already revoked
//! and a key already purged change nothing).

use std::collections::BTreeSet;

use kn_db::TenantId;
use uuid::Uuid;

use crate::audit::Staged;
use crate::session;
use crate::store::revoke::{Reason, Revocations, RevokeError, Selector};
use crate::store::sql;
use crate::web::Identity;

/// The collection whose deletions revoke.
pub const AUTH_METHODS: &str = "auth-methods";

/// What one removal ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ended {
    /// Grants revoked (delegated cascades included).
    pub grants: usize,
    /// Sessions purged.
    pub sessions: usize,
}

/// Ends what the node-bound method `method` of `tenant` signed in. One `TenantTx` per user, under
/// that user's lock, in user id order.
///
/// # Errors
///
/// A database, KV or outbox failure: the handler fails and the delivery is retried.
pub async fn ended(state: &Identity, tenant: Uuid, method: Uuid) -> Result<Ended, RevokeError> {
    let tenant_id = TenantId::from_uuid(tenant).map_err(|_| RevokeError::NoTenant)?;
    let scope = crate::store::scope(tenant_id);
    let mut users: BTreeSet<Uuid> = BTreeSet::new();
    {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:method_removal"))
            .await?;
        users.extend(sql::users_of_method(&mut tx, method).await?);
        tx.commit().await.map_err(RevokeError::Begin)?;
    }
    let storage = |e: &dyn std::fmt::Display| RevokeError::Db(sqlx::Error::Protocol(e.to_string()));
    users.extend(
        session::users_with_sessions(&state.kv, tenant)
            .await
            .map_err(|e| storage(&e))?,
    );
    let mut done = Ended::default();
    for user in users {
        let now = state.clock.now();
        let listed = session::list(&state.kv, tenant, user, now)
            .await
            .map_err(|e| storage(&e))?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:method_removal"))
            .await?;
        let lock = sql::lock_user(&mut tx, user).await?;
        let mut revocations = Revocations::new();
        let mut keys = Vec::new();
        for listed in listed {
            let Some(found) = listed.value else { continue };
            let signed_in_here =
                found.auth_method_id == Some(method) && found.auth_method_node.is_some_and(|node| node != tenant);
            if signed_in_here {
                done.grants += revocations
                    .revoke(
                        &state.outbox,
                        &mut tx,
                        &lock,
                        Selector::Session(found.public_sid),
                        Reason::MethodRemoved,
                    )
                    .await?;
                keys.push(listed.key);
            }
        }
        done.grants += revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::Method(method),
                Reason::MethodRemoved,
            )
            .await?;
        for key in &keys {
            session::purge(&state.kv, &tx, &lock, key)
                .await
                .map_err(|e| storage(&e))?;
        }
        revocations
            .commit_audited(&state.outbox, tx, Vec::new(), Staged::new(), &state.audit)
            .await?;
        if !keys.is_empty() {
            crate::metrics::sessions_ended(Reason::MethodRemoved.as_str(), keys.len());
        }
        done.sessions += keys.len();
    }
    Ok(done)
}
