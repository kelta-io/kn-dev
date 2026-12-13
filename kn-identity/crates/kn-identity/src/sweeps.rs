//! Ending access on status changes (spec p1/09b → Ending access, Missed events).
//!
//! **The rule.** A grant or browser session created before its user's or its tenant's last status
//! change (`statusChangedAt`, a database `now()` core stamps) is dead. Three paths apply it:
//!
//! - [`on_principal_event`]: 09a's durable work consumer on `kn.inval.principal.>` (in
//!   [`crate::claim::run_revocations`]) reads the principal and applies the user rule, then 09a's
//!   claim-link rule;
//! - [`run_tenant_sweep`]: the durable work consumer `kn-identity-tenant-sweep` on
//!   `kn.config.tenants.>` reads the tenant and applies the tenant rule; a `reloaded` delivery of
//!   the config broadcast runs the tenant part of the gap sweep ([`tenant_part`]);
//! - [`gap_sweep`]: on start, reconnect and gap, the tenant rule for every tenant of the registry,
//!   then the user rule for every user with a live grant or a session key.
//!
//! Every user's grants and sessions end in one `TenantTx` under that user's lock
//! ([`end_user`]), so a code redemption cannot slip a grant in between. Running any path twice
//! changes nothing.
//!
//! (review finding 1) A sweep never stops on one user or one tenant: a failure is logged with
//! the tenant and user ids only, counted (`identity_sweep_runs_total{outcome="failed"}`) and left
//! for the next run ([`Swept::failed`]). The gap sweep runs beside the invalidation consumer,
//! never before it.

use std::sync::Arc;
use std::time::Duration;

use async_nats::jetstream::AckKind;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::TenantId;
use kn_nats::streams::{KN_CONFIG, KN_INVAL};
use kn_nats::{CacheInvalidated, Owner, PlatformEvent, Verdict, check_tenant};
use serde::Deserialize;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::core_client::{CoreError, Principal, TenantDoc};
use crate::session;
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::{self, Holders};
use crate::web::Identity;

/// The durable work consumer of org-node changes (kn-dev spec p9/02 R30).
pub const NODE_CONSUMER: &str = "kn-identity-org-nodes";
/// Its filter.
pub const NODE_SUBJECTS: &str = "kn.inval.org-node.>";

/// The durable work consumer of tenant status changes (one replica handles each event).
pub const TENANT_CONSUMER: &str = "kn-identity-tenant-sweep";
/// Its filter.
pub const TENANT_SUBJECTS: &str = "kn.config.tenants.>";

/// What ends: everything, or what was created before a status change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cutoff {
    /// Every grant and every session.
    All,
    /// The grants and sessions created before this `statusChangedAt`.
    Before(Timestamp),
}

/// What one user's end changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ended {
    /// Grants revoked now.
    pub grants: usize,
    /// Session keys purged that still held a live value.
    pub sessions: usize,
}

impl std::ops::AddAssign for Ended {
    fn add_assign(&mut self, other: Self) {
        self.grants += other.grants;
        self.sessions += other.sessions;
    }
}

/// What a sweep over many users changed, and what it left for the next run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Grants revoked now.
    pub grants: usize,
    /// Session keys purged that still held a live value.
    pub sessions: usize,
    /// Users and tenants whose rule failed: logged, counted and left for the next run.
    pub failed: usize,
}

impl std::ops::AddAssign<Ended> for Swept {
    fn add_assign(&mut self, ended: Ended) {
        self.grants += ended.grants;
        self.sessions += ended.sessions;
    }
}

impl std::ops::AddAssign for Swept {
    fn add_assign(&mut self, other: Self) {
        self.grants += other.grants;
        self.sessions += other.sessions;
        self.failed += other.failed;
    }
}

/// One user's rule failed inside a sweep: logged (tenant and user ids only), counted, left for
/// the next run.
fn user_failed(tenant: Uuid, user: Uuid, error: &str) {
    crate::metrics::sweep("user", "failed");
    tracing::warn!(tenant_id = %tenant, user_id = %user, %error, "a user's sweep failed; the next run retries it");
}

/// One tenant's rule failed inside a sweep: logged (tenant id only), counted, left for the next
/// run.
fn tenant_failed(tenant: Uuid, error: &str) {
    crate::metrics::sweep("tenant", "failed");
    tracing::warn!(tenant_id = %tenant, %error, "a tenant's sweep failed; the next run retries it");
}

/// Keeps a work consumer's message from redelivery while its work runs (review finding 8): the
/// tenant rule reports progress before its listing and before each user, so a large tenant never
/// outlives the consumer's `ack_wait`.
pub trait Progress: Sync {
    /// Tells NATS the work goes on.
    fn progress(&self) -> BoxFuture<'_, ()>;
}

impl Progress for async_nats::jetstream::Message {
    fn progress(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Err(error) = self.ack_with(AckKind::Progress).await {
                tracing::debug!(%error, "progress ack not sent");
            }
        })
    }
}

/// No message to keep alive (the sweeps).
impl Progress for () {
    fn progress(&self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Whether a change at `changed_at` can predate a live session: a session lives at most the
/// platform `identity.session.max-age-seconds` (a tenant can only shorten it), so an older
/// change has none to end and the listing is skipped (finding 21).
fn may_predate_a_session(state: &Identity, changed_at: Timestamp) -> bool {
    let max_age = state.settings.platform().session_max_age();
    let horizon = state
        .clock
        .now()
        .checked_sub(jiff::SignedDuration::try_from(max_age).unwrap_or(jiff::SignedDuration::MAX))
        .unwrap_or(Timestamp::MIN);
    changed_at >= horizon
}

/// Ends `user`'s grants and sessions that `cutoff` names, in one `TenantTx` of `tenant` under the
/// user lock: the revoke procedure (`reason`), then, when `list_sessions`, a listing of the
/// user's session keys and an unconditional purge of each one `cutoff` names (and of each dead
/// one), then the commit. A failure rolls back; the caller retries.
///
/// # Errors
///
/// Database, outbox or KV failure.
pub async fn end_user(
    state: &Identity,
    tenant: TenantId,
    user: Uuid,
    cutoff: Cutoff,
    reason: Reason,
    list_sessions: bool,
) -> Result<Ended, String> {
    end_user_with(state, tenant, user, cutoff, reason, list_sessions, Gone::No).await
}

/// What of a user who is gone the user rule deletes beside ending their access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gone {
    /// The user is still there: nothing.
    No,
    /// Core answers `404`: the user's app consents (kn-dev spec p5/09 C12).
    NotFound,
    /// Anonymized: every credential and capability of the user (kn-dev spec p9/12 R50,
    /// [`sql::erase::anonymized`]: the password and its history, the MFA factor and its recovery
    /// codes, the federated identities (spec p5/06), the app consents, every link and link-code,
    /// the delivery work and intents).
    Anonymized,
}

/// The status of an anonymized user (spec p1/06): only core's anonymization sets it.
pub const ANONYMIZED: &str = "ANONYMIZED";

/// [`end_user`], and for a user who is [`Gone`] the user's app consents (kn-dev spec p5/09 C12)
/// deleted in the same transaction; when anonymized, every credential and capability of the user
/// erased in it instead (kn-dev spec p9/12 R50, [`sql::erase::anonymized`]).
async fn end_user_with(
    state: &Identity,
    tenant: TenantId,
    user: Uuid,
    cutoff: Cutoff,
    reason: Reason,
    list_sessions: bool,
    gone: Gone,
) -> Result<Ended, String> {
    let mut tx = state
        .db
        .begin_tenant(
            &crate::store::scope(tenant),
            kn_db::NodeBinding::root("kn-identity:sweeps"),
        )
        .await
        .map_err(|e| e.to_string())?;
    let lock = sql::lock_user(&mut tx, user).await.map_err(|e| e.to_string())?;
    let selector = match cutoff {
        Cutoff::All => Selector::User,
        Cutoff::Before(at) => Selector::UserCreatedBefore(at),
    };
    let mut revocations = Revocations::new();
    let grants = revocations
        .revoke(&state.outbox, &mut tx, &lock, selector, reason)
        .await
        .map_err(|e| e.to_string())?;
    let mut sessions = 0;
    if list_sessions {
        let now = state.clock.now();
        for listed in session::list(&state.kv, tenant.as_uuid(), user, now)
            .await
            .map_err(|e| e.to_string())?
        {
            let ends = match (&listed.value, cutoff) {
                (None, _) | (Some(_), Cutoff::All) => true,
                (Some(value), Cutoff::Before(at)) => value.created_at < at,
            };
            if ends {
                session::purge(&state.kv, &tx, &lock, &listed.key)
                    .await
                    .map_err(|e| e.to_string())?;
                sessions += usize::from(listed.value.is_some());
            }
        }
    }
    let erased = match gone {
        Gone::No => None,
        Gone::NotFound => {
            // kn-dev spec p5/09 C12: a user who is gone loses their app consents.
            sql::consent::delete_of_user(&mut tx, user)
                .await
                .map_err(|e| e.to_string())?;
            None
        }
        // Kn-dev spec p9/12 R50: an anonymized user keeps no credential.
        Gone::Anonymized => Some(
            sql::erase::anonymized(&mut tx, &lock)
                .await
                .map_err(|e| e.to_string())?,
        ),
    };
    revocations.commit(&state.outbox, tx).await.map_err(|e| e.to_string())?;
    if let Some(erased) = erased {
        if erased.federated > 0 {
            crate::metrics::federated_identities_unlinked("anonymized", erased.federated);
        }
        if erased != sql::erase::Erased::default() {
            tracing::info!(
                target: "security",
                action = "user.credentials_erased",
                tenant_id = %tenant,
                user_id = %user,
                credentials = erased.credentials,
                history = erased.history,
                mfa_factors = erased.mfa_factors,
                federated_identities = erased.federated,
                consents = erased.consents,
                links = erased.links,
                intents = erased.intents,
                works = erased.works,
                "an anonymized user's credentials erased"
            );
        }
    }
    if sessions > 0 {
        tracing::info!(
            target: "security",
            action = "session.ended",
            tenant_id = %tenant,
            user_id = %user,
            reason = reason.as_str(),
            sessions,
            "sessions ended"
        );
        crate::metrics::sessions_ended(reason.as_str(), sessions);
    }
    Ok(Ended { grants, sessions })
}

/// The user rule for a principal read (or its absence): `404` or not `ACTIVE` ends everything
/// (`user-inactive`); `ANONYMIZED` ends everything (`user-anonymized`) and erases the user's
/// credentials in the same transaction (kn-dev spec p9/12 R50); `ACTIVE` ends what was created
/// before `statusChangedAt`, listing sessions only when the change may predate one.
///
/// # Errors
///
/// Core unavailable, or [`end_user`] failed.
pub async fn apply_user_rule(
    state: &Identity,
    tenant: TenantId,
    user: Uuid,
    principal: Result<Principal, CoreError>,
) -> Result<Ended, String> {
    let gone = match &principal {
        Err(CoreError::NotFound) => Gone::NotFound,
        Ok(p) if p.status == ANONYMIZED => Gone::Anonymized,
        _ => Gone::No,
    };
    let (cutoff, list) = match principal {
        Err(CoreError::NotFound) => (Cutoff::All, true),
        Err(CoreError::Unavailable(e)) => return Err(e),
        Ok(p) if p.status != "ACTIVE" => (Cutoff::All, true),
        Ok(p) => (
            Cutoff::Before(p.status_changed_at),
            may_predate_a_session(state, p.status_changed_at),
        ),
    };
    let reason = if gone == Gone::Anonymized {
        Reason::UserAnonymized
    } else {
        Reason::UserInactive
    };
    let mut ended = end_user_with(state, tenant, user, cutoff, reason, list, gone).await?;
    if let Cutoff::Before(_) = cutoff {
        ended.grants += assignment_rule(state, tenant, user).await?;
    }
    Ok(ended)
}

/// Kn-dev spec p9/02 R29: every live grant of `user` bound to a missing assignment, or bound at
/// or before its assignment's (effective) cutoff, ends (`assignment-removed`,
/// `assignment-suspended`, `node-suspended`). It reads cutoffs, not the current status, so its
/// outcome does not depend on when it runs; a node's cutoff is in the effective one, so the gap
/// sweep's user rule also ends what a missed node event would have (R30). The assignments are read
/// from core between two transactions under the user lock: no core call holds the lock.
///
/// # Errors
///
/// Core unavailable, or the database.
pub async fn assignment_rule(state: &Identity, tenant: TenantId, user: Uuid) -> Result<usize, String> {
    let scope = crate::store::scope(tenant);
    let bound = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:sweeps"))
            .await
            .map_err(|e| e.to_string())?;
        let lock = sql::lock_user(&mut tx, user).await.map_err(|e| e.to_string())?;
        let bound = sql::bound_assignments(&mut tx, &lock)
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        bound
    };
    let mut ends = Vec::new();
    for id in bound {
        let read = match state
            .core
            .principal_at(tenant.as_uuid(), user, crate::core_client::At::Assignment(id))
            .await
        {
            Ok(read) => read.assignment.filter(|a| a.id == id),
            Err(CoreError::NotFound) => None,
            Err(CoreError::Unavailable(e)) => return Err(e),
        };
        match read {
            None => ends.push((id, None, Reason::AssignmentRemoved)),
            Some(a) => {
                if let Some(cutoff) = a.access_cutoff_at {
                    let reason = if a.effectively_suspended {
                        Reason::NodeSuspended
                    } else {
                        Reason::AssignmentSuspended
                    };
                    ends.push((id, Some(cutoff), reason));
                }
            }
        }
    }
    if ends.is_empty() {
        return Ok(0);
    }
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:sweeps"))
        .await
        .map_err(|e| e.to_string())?;
    let lock = sql::lock_user(&mut tx, user).await.map_err(|e| e.to_string())?;
    let mut revocations = Revocations::new();
    let mut grants = 0;
    for (id, cutoff, reason) in ends {
        grants += revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::Assignment { id, cutoff },
                reason,
            )
            .await
            .map_err(|e| e.to_string())?;
    }
    revocations.commit(&state.outbox, tx).await.map_err(|e| e.to_string())?;
    Ok(grants)
}

/// Kn-dev spec p9/02 R30: the node rule for `node` of `tenant`: core's subtree (node ids and
/// effective cutoffs), then user by user, each under its lock, every live grant bound at one of
/// them at or before its cutoff ends (`node-suspended`). A node without a cutoff ends nothing.
///
/// # Errors
///
/// Core unavailable, or the database.
pub async fn node_rule(state: &Identity, tenant: TenantId, node: Uuid) -> Result<usize, String> {
    let subtree = match state.core.org_node_subtree(tenant.as_uuid(), node).await {
        Ok(nodes) => nodes,
        Err(CoreError::NotFound) => return Ok(0),
        Err(CoreError::Unavailable(e)) => return Err(e),
    };
    let cut: Vec<(Uuid, Timestamp)> = subtree
        .iter()
        .filter_map(|n| n.access_cutoff_at.map(|at| (n.id, at)))
        .collect();
    if cut.is_empty() {
        return Ok(0);
    }
    let scope = crate::store::scope(tenant);
    let ids: Vec<Uuid> = cut.iter().map(|(id, _)| *id).collect();
    let users = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:sweeps"))
            .await
            .map_err(|e| e.to_string())?;
        let users = sql::users_bound_at(&mut tx, &ids).await.map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        users
    };
    let mut grants = 0;
    for user in users {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:sweeps"))
            .await
            .map_err(|e| e.to_string())?;
        let lock = sql::lock_user(&mut tx, user).await.map_err(|e| e.to_string())?;
        let mut revocations = Revocations::new();
        grants += revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &lock,
                Selector::Nodes(&cut),
                Reason::NodeSuspended,
            )
            .await
            .map_err(|e| e.to_string())?;
        revocations.commit(&state.outbox, tx).await.map_err(|e| e.to_string())?;
    }
    Ok(grants)
}

/// A message's `X-Tenant-Id` and `X-Org-Node-Id` (kn-dev spec p9/06 R37), for [`check_tenant`].
pub(crate) fn relay_headers(message: &async_nats::jetstream::Message) -> (Option<String>, Option<String>) {
    let get = |name: &str| {
        message
            .headers
            .as_ref()
            .and_then(|h| h.get(name))
            .map(|v| v.as_str().to_owned())
    };
    (get(kn_nats::headers::TENANT_ID), get(kn_nats::headers::ORG_NODE_ID))
}

/// Handles one `kn.inval.org-node.<nodeId>` event (kn-dev spec p9/02 R30): the tenant check, then
/// [`node_rule`]. A message that is not a tenant's node event is dropped.
pub async fn on_node_event(
    state: &Identity,
    subject: &str,
    tenant_header: Option<&str>,
    node_header: Option<&str>,
    payload: &[u8],
) -> Handled {
    let tenant = match check_tenant(&KN_INVAL, subject, tenant_header, node_header, payload) {
        Verdict::Accept(Owner::Tenant(tenant)) => tenant,
        Verdict::Accept(Owner::Platform) => return Handled::Done,
        Verdict::Discard(reason) => {
            tracing::warn!(subject, reason, "invalidation discarded");
            return Handled::Done;
        }
    };
    let Ok(event) = serde_json::from_slice::<PlatformEvent<CacheInvalidated>>(payload) else {
        tracing::warn!(subject, "invalidation discarded: not a cache invalidation");
        return Handled::Done;
    };
    let Ok(node) = Uuid::parse_str(&event.payload.key) else {
        return Handled::Done;
    };
    match node_rule(state, tenant, node).await {
        Ok(_) => {
            crate::metrics::sweep("node", "ok");
            Handled::Done
        }
        Err(error) => {
            crate::metrics::sweep("node", "failed");
            tracing::warn!(tenant_id = %tenant, org_node_id = %node, %error, "org-node event failed; redelivering");
            Handled::Retry
        }
    }
}

/// Reads `user`'s principal and applies the user rule.
///
/// # Errors
///
/// As [`apply_user_rule`].
pub async fn user_rule(state: &Identity, tenant: TenantId, user: Uuid) -> Result<Ended, String> {
    let principal = state.core.principal(tenant.as_uuid(), user).await;
    apply_user_rule(state, tenant, user, principal).await
}

/// The tenant rule for `tenant`'s document (`None`: gone): gone or not `ACTIVE` ends everything of
/// every user; `ACTIVE` ends what was created before `statusChangedAt`. User by user, one
/// `TenantTx` under that user's lock each: the users with an unrevoked grant the cutoff names and
/// the users of the tenant's session keys (one listing, skipped for an old change). A user that
/// fails is counted in [`Swept::failed`] and the others still run; `progress` hears of each step.
///
/// # Errors
///
/// The users could not be listed (database or KV failure): the caller retries the whole rule,
/// which is idempotent.
pub async fn tenant_rule(
    state: &Identity,
    tenant: Uuid,
    doc: Option<&TenantDoc>,
    progress: &dyn Progress,
) -> Result<Swept, String> {
    let tenant_id = TenantId::from_uuid(tenant).map_err(|e| e.to_string())?;
    let (cutoff, list) = match doc {
        Some(doc) if doc.is_routable() => (
            Cutoff::Before(doc.status_changed_at),
            may_predate_a_session(state, doc.status_changed_at),
        ),
        _ => (Cutoff::All, true),
    };
    let holders = match cutoff {
        Cutoff::All => Holders::All,
        Cutoff::Before(at) => Holders::CreatedBefore(at),
    };
    let mut users = {
        let mut tx = state
            .db
            .begin_tenant(
                &crate::store::scope(tenant_id),
                kn_db::NodeBinding::root("kn-identity:sweeps"),
            )
            .await
            .map_err(|e| e.to_string())?;
        let users = sql::grant_holders(&mut tx, holders).await.map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        users
    };
    if list {
        progress.progress().await;
        users.extend(
            session::users_with_sessions(&state.kv, tenant)
                .await
                .map_err(|e| e.to_string())?,
        );
    }
    users.sort_unstable();
    users.dedup();
    let mut swept = Swept::default();
    for user in users {
        progress.progress().await;
        match end_user(state, tenant_id, user, cutoff, Reason::TenantInactive, list).await {
            Ok(ended) => swept += ended,
            Err(error) => {
                user_failed(tenant, user, &error);
                swept.failed += 1;
            }
        }
    }
    Ok(swept)
}

/// The tenant part of the gap sweep: the tenant rule for every tenant of the registry, from the
/// registry's values (a `reloaded` delivery of `kn.config.tenants.>` runs it). A tenant that
/// fails is counted in [`Swept::failed`] and the others still run.
pub async fn tenant_part(state: &Identity) -> Swept {
    let mut swept = Swept::default();
    for tenant in state.tenants.all() {
        swept += tenant_sweep(state, &tenant).await;
    }
    swept
}

/// The tenant rule of one registry tenant inside a sweep; a failure is counted, not returned.
async fn tenant_sweep(state: &Identity, tenant: &TenantDoc) -> Swept {
    match tenant_rule(state, tenant.id, Some(tenant), &()).await {
        Ok(swept) => swept,
        Err(error) => {
            tenant_failed(tenant.id, &error);
            Swept {
                failed: 1,
                ..Swept::default()
            }
        }
    }
}

/// The gap sweep (start, reconnect and gap of 09a's invalidation consumer; spec 09b → Missed
/// events): for each tenant of the registry, the tenant rule from the registry's values; then,
/// for each routable tenant, the user rule for the users with an unrevoked grant whose
/// `expires_at` is ahead and the users of the tenant's session keys, at most
/// `identity.sweep.principal-reads-in-flight` principal reads in flight; then 09a's claim-link sweep. A user
/// or a tenant that fails is logged, counted and left for the next run (review finding 1); the
/// sweep goes on.
pub async fn gap_sweep(state: &Identity) -> Swept {
    let swept = gap_sweep_once(state).await;
    crate::metrics::sweep("gap", if swept.failed == 0 { "ok" } else { "failed" });
    swept
}

async fn gap_sweep_once(state: &Identity) -> Swept {
    let in_flight = state.settings.platform().sweep_reads();
    let mut swept = Swept::default();
    for tenant in state.tenants.all() {
        swept += tenant_sweep(state, &tenant).await;
        if !tenant.is_routable() {
            continue;
        }
        let users = match gap_users(state, tenant.id).await {
            Ok(users) => users,
            Err(error) => {
                tenant_failed(tenant.id, &error);
                swept.failed += 1;
                continue;
            }
        };
        let core = state.core.clone();
        let mut principals = futures::stream::iter(users)
            .map(|(tenant_id, user)| {
                let core = core.clone();
                async move { (tenant_id, user, core.principal(tenant_id.as_uuid(), user).await) }
            })
            .buffer_unordered(in_flight);
        while let Some((tenant_id, user, principal)) = principals.next().await {
            match apply_user_rule(state, tenant_id, user, principal).await {
                Ok(ended) => swept += ended,
                Err(error) => {
                    user_failed(tenant.id, user, &error);
                    swept.failed += 1;
                }
            }
        }
    }
    let links = match crate::claim::sweep(state).await {
        Ok(links) => links,
        Err(error) => {
            tracing::warn!(%error, "the claim-link sweep failed; the next run retries it");
            swept.failed += 1;
            0
        }
    };
    tracing::info!(
        grants = swept.grants,
        sessions = swept.sessions,
        failed = swept.failed,
        links,
        "gap sweep done"
    );
    swept
}

/// The users the gap sweep reads in one routable tenant: those with an unrevoked grant whose
/// `expires_at` is ahead, and those of the tenant's session keys.
async fn gap_users(state: &Identity, tenant: Uuid) -> Result<Vec<(TenantId, Uuid)>, String> {
    let tenant_id = TenantId::from_uuid(tenant).map_err(|e| e.to_string())?;
    let mut users = {
        let mut tx = state
            .db
            .begin_tenant(
                &crate::store::scope(tenant_id),
                kn_db::NodeBinding::root("kn-identity:sweeps"),
            )
            .await
            .map_err(|e| e.to_string())?;
        let users = sql::grant_holders(&mut tx, Holders::Unexpired)
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        users
    };
    users.extend(
        session::users_with_sessions(&state.kv, tenant)
            .await
            .map_err(|e| e.to_string())?,
    );
    users.sort_unstable();
    users.dedup();
    Ok(users.into_iter().map(|user| (tenant_id, user)).collect())
}

/// What a consumer does with a message after its handler ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    /// Applied, or dropped as not ours: ack.
    Done,
    /// A transient failure: nak for redelivery.
    Retry,
}

/// Handles one `kn.inval.principal.<userId>` event (spec 09b → User status): the tenant check
/// (the tenant is the event's `X-Tenant-Id`), the user rule in one `TenantTx` under the user lock,
/// then 09a's claim-link rule. A message that is not a tenant's principal event is dropped.
pub async fn on_principal_event(
    state: &Identity,
    subject: &str,
    tenant_header: Option<&str>,
    node_header: Option<&str>,
    payload: &[u8],
) -> Handled {
    let tenant = match check_tenant(&KN_INVAL, subject, tenant_header, node_header, payload) {
        Verdict::Accept(Owner::Tenant(tenant)) => tenant,
        Verdict::Accept(Owner::Platform) => return Handled::Done,
        Verdict::Discard(reason) => {
            tracing::warn!(subject, reason, "invalidation discarded");
            return Handled::Done;
        }
    };
    let Ok(event) = serde_json::from_slice::<PlatformEvent<CacheInvalidated>>(payload) else {
        tracing::warn!(subject, "invalidation discarded: not a cache invalidation");
        return Handled::Done;
    };
    let Ok(user) = Uuid::parse_str(&event.payload.key) else {
        return Handled::Done;
    };
    let result = async {
        user_rule(state, tenant, user).await?;
        crate::claim::revoke_for_event(state, tenant.as_uuid(), user, event.timestamp).await
    }
    .await;
    match result {
        Ok(_) => {
            crate::metrics::sweep("user", "ok");
            Handled::Done
        }
        Err(error) => {
            crate::metrics::sweep("user", "failed");
            tracing::warn!(tenant_id = %tenant, user_id = %user, %error, "user status event failed; redelivering");
            Handled::Retry
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordOf {
    record_id: Uuid,
}

/// Handles one `kn.config.tenants.>` event (spec 09b → Tenant status): reads
/// `/internal/tenants/{id}` and applies the tenant rule. The tenant is the event's tenant, or the
/// changed record of a platform event.
pub async fn on_tenant_event(
    state: &Identity,
    subject: &str,
    tenant_header: Option<&str>,
    node_header: Option<&str>,
    payload: &[u8],
    progress: &dyn Progress,
) -> Handled {
    let tenant = match check_tenant(&KN_CONFIG, subject, tenant_header, node_header, payload) {
        Verdict::Accept(Owner::Tenant(tenant)) => tenant.as_uuid(),
        Verdict::Accept(Owner::Platform) => match serde_json::from_slice::<PlatformEvent<RecordOf>>(payload) {
            Ok(event) => event.payload.record_id,
            Err(_) => {
                tracing::warn!(subject, "tenant event discarded: no record id");
                return Handled::Done;
            }
        },
        Verdict::Discard(reason) => {
            tracing::warn!(subject, reason, "tenant event discarded");
            return Handled::Done;
        }
    };
    let result = async {
        let doc = match state.core.tenant(tenant).await {
            Ok(doc) => Some(doc),
            Err(CoreError::NotFound) => None,
            Err(CoreError::Unavailable(e)) => return Err(e),
        };
        // Kn-dev spec p6/03 C5: a sandbox ends with its parent. Core sends one derived change per
        // sandbox when the parent's status changes, and this reads the parent fresh.
        let doc = match doc {
            Some(doc) => match doc.parent_tenant_id {
                None => Some(doc),
                Some(parent) => match state.core.tenant(parent).await {
                    Ok(parent) => Some(doc.with_parent(Some(&parent))),
                    Err(CoreError::NotFound) => Some(doc.with_parent(None)),
                    Err(CoreError::Unavailable(e)) => return Err(e),
                },
            },
            None => None,
        };
        tenant_rule(state, tenant, doc.as_ref(), progress).await
    }
    .await;
    match result {
        Ok(swept) if swept.failed == 0 => {
            crate::metrics::sweep("tenant", "ok");
            Handled::Done
        }
        // Some users failed (each counted): the redelivery runs the idempotent rule again.
        Ok(_) => Handled::Retry,
        Err(error) => {
            crate::metrics::sweep("tenant", "failed");
            tracing::warn!(tenant_id = %tenant, %error, "tenant status event failed; redelivering");
            Handled::Retry
        }
    }
}

/// Acks or naks `message` as `handled` says.
///
/// # Errors
///
/// The ack did not reach NATS.
pub async fn settle(message: &async_nats::jetstream::Message, handled: Handled, retry: Duration) -> Result<(), String> {
    let kind = match handled {
        Handled::Done => AckKind::Ack,
        Handled::Retry => AckKind::Nak(Some(retry)),
    };
    message.ack_with(kind).await.map_err(|e| e.to_string())
}

/// The tenant-sweep task (restartable): the durable work consumer `kn-identity-tenant-sweep` on
/// `KN_CONFIG`'s `kn.config.tenants.>`, and the tenant part of the gap sweep each time
/// `reloaded` fires (the config broadcast's `reloaded` delivery). Each handled event is acked; a
/// failed one is nakked for redelivery. While an event's work runs, its message gets a progress
/// ack before each user (review finding 8).
///
/// # Errors
///
/// The consumer could not be made or ended; the restartable task starts it again.
pub async fn run_tenant_sweep(
    state: &Identity,
    jetstream: &async_nats::jetstream::Context,
    reloaded: Arc<Notify>,
    cancel: CancellationToken,
) -> Result<(), String> {
    use async_nats::jetstream::consumer::{AckPolicy, DeliverPolicy, pull};

    let stream = jetstream.get_stream(KN_CONFIG.name).await.map_err(|e| e.to_string())?;
    let consumer = stream
        .get_or_create_consumer(
            TENANT_CONSUMER,
            pull::Config {
                durable_name: Some(TENANT_CONSUMER.to_owned()),
                filter_subject: TENANT_SUBJECTS.to_owned(),
                ack_policy: AckPolicy::Explicit,
                deliver_policy: DeliverPolicy::New,
                ack_wait: Duration::from_secs(30),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut messages = consumer.messages().await.map_err(|e| e.to_string())?;
    loop {
        tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            () = reloaded.notified() => {
                // A tenant that fails is counted and left for the next run; the consumer goes on.
                if tenant_part(state).await.failed == 0 {
                    crate::metrics::sweep("tenant", "ok");
                }
            }
            next = messages.next() => {
                let Some(message) = next else {
                    return Err("the tenant-sweep consumer ended".to_owned());
                };
                let message = message.map_err(|e| e.to_string())?;
                let (header, node) = relay_headers(&message);
                let handled = on_tenant_event(
                    state,
                    &message.subject,
                    header.as_deref(),
                    node.as_deref(),
                    &message.payload,
                    &message,
                )
                .await;
                settle(&message, handled, state.settings.platform().sweep_retry()).await?;
            }
        }
    }
}
