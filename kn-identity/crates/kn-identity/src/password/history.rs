//! Password history (kn-dev spec p5/04 C5, C6): a new password is refused when it is the current
//! one or one of the newest `identity.password.history-depth - 1` replaced ones.
//!
//! **The order** (C6). Every set first checks the rules ([`super::policy`]); only a password that
//! passes them reaches [`prepare`], which reads the history. [`prepare`]:
//!
//! 1. refuses at once (`429`) when the user's history refusals reached
//!    `identity.password.history-refusal-limit` this hour (the KV key `h.<tenantId>.<userId>` in
//!    `KN_IDENTITY_PENDING`), before any hash;
//! 2. reads, in a short `TenantTx` under the user lock, the credential's hash and the newest
//!    `depth - 1` entries, then commits: no hash runs under the lock;
//! 3. verifies the new password against every one of them, whatever matched, and hashes it when
//!    none did: one hashing job of `entries + 1` queue units ([`super::Hasher::hash_unless_used`]).
//!
//! The final write takes the user lock again and commits only when [`Snapshot::unchanged`]: the
//! credential's hash is the one read and no entry is newer than those read. The write itself
//! (`sql::change_password`) inserts the replaced hash and prunes in the same transaction.

use std::time::Duration;

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::{TenantId, TenantTx};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use uuid::Uuid;

use super::verify::{self, Scheme};
use crate::settings::Argon2Params;
use crate::store::kv::{Bucket, Expires, KvError, KvStore};
use crate::store::sql::{self, UserLock};

/// How long a history-refusal count lives, from its first refusal (C6).
pub const REFUSAL_WINDOW: Duration = Duration::from_secs(3_600);
/// The largest refusal-count value.
const REFUSAL_MAX_BYTES: usize = 256;

/// `identity.password.argon2`'s schema bounds (C6: an entry outside them is never computed).
const MEMORY_KIB: std::ops::RangeInclusive<u32> = 19_456..=1_048_576;
const ITERATIONS: std::ops::RangeInclusive<u32> = 2..=10;
const PARALLELISM: std::ops::RangeInclusive<u32> = 1..=8;
/// spec p1/09a's bcrypt verify bounds.
const BCRYPT_COST: std::ops::RangeInclusive<u32> = 4..=14;

/// The scheme of a stored hash the check may compute, or `None`: an `{argon2}` hash whose
/// parameters are within `identity.password.argon2`'s schema bounds and no larger than
/// `current`, or a bcrypt hash of cost 4–14. Anything else never matches and costs nothing
/// (review finding 1).
pub fn verifiable(stored: &str, current: Argon2Params) -> Option<Scheme<'_>> {
    match verify::scheme(stored) {
        Scheme::Argon2(phc) => {
            let params = verify::argon2_params_of(phc)?;
            (MEMORY_KIB.contains(&params.memory_kib)
                && ITERATIONS.contains(&params.iterations)
                && PARALLELISM.contains(&params.parallelism)
                && params.memory_kib <= current.memory_kib
                && params.iterations <= current.iterations
                && params.parallelism <= current.parallelism)
                .then_some(Scheme::Argon2(phc))
        }
        Scheme::Bcrypt(hash) => {
            let cost: u32 = hash.get(4..6)?.parse().ok()?;
            BCRYPT_COST.contains(&cost).then_some(Scheme::Bcrypt(hash))
        }
        Scheme::Never => None,
    }
}

/// What the set read before verifying: its guard at the final write.
#[derive(Debug)]
pub struct Snapshot {
    current: Option<Secret<String>>,
    newest: Option<Uuid>,
}

impl Snapshot {
    /// Whether the locked user's credential still has the hash read and no entry is newer than
    /// those read (C6). A miss answers `409` `CONFLICT` and counts nothing.
    pub async fn unchanged(
        &self,
        tx: &mut TenantTx<'_>,
        lock: &UserLock,
        current: Option<&Secret<String>>,
    ) -> Result<bool, sqlx::Error> {
        if self.current.as_ref().map(Secret::expose) != current.map(Secret::expose) {
            return Ok(false);
        }
        Ok(sql::history::newest_id(tx, lock).await? == self.newest)
    }
}

/// How the new password is compared with the current one (C6 step 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Current {
    /// The caller typed the current password (the change routes): step 2 compared the plain
    /// texts already, so the current hash is not verified again.
    Compared,
    /// A link: the new password is verified against the current hash, if there is one.
    ByHash,
}

/// Why [`prepare`] gave no hash.
#[derive(Debug)]
pub enum Refused {
    /// The password is the current one or in the history: "Password was recently used".
    Used,
    /// The refusal limit: `429` `TOO_MANY_ATTEMPTS`, `Retry-After` the count's remaining life.
    Limited(Duration),
    /// The hashing queue lacks the units: `503` with `Retry-After: 1`.
    Busy,
    /// The database, KV or the hash failed: `503`.
    Unavailable,
}

/// The new password's hash, and the guard of the final write.
#[derive(Debug)]
pub struct Prepared {
    /// The new `{argon2}` hash.
    pub hash: Secret<String>,
    /// What the set read.
    pub snapshot: Snapshot,
}

/// The values one set checks with.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `identity.password.history-depth`.
    pub depth: u32,
    /// `identity.password.history-refusal-limit`.
    pub refusal_limit: u32,
    /// The current `identity.password.argon2`: the new hash's and the entries' upper bound.
    pub argon2: Argon2Params,
    /// `identity.password.hash-queue`.
    pub queue: usize,
}

/// Steps 2 and 3 of C6 for `user`'s new `password`, which passed the rules: see the module
/// documentation.
pub async fn prepare(
    state: &crate::web::Identity,
    tenant: TenantId,
    user: Uuid,
    password: &Secret<String>,
    current: Current,
    limits: Limits,
    deadline: Instant,
) -> Result<Prepared, Refused> {
    let refusals = Refusals::new(&state.kv, tenant.as_uuid(), user);
    if let Some(retry) = refusals
        .limited(limits.refusal_limit, state.clock.now())
        .await
        .map_err(|_| Refused::Unavailable)?
    {
        return Err(Refused::Limited(retry));
    }
    let scope = crate::store::scope(tenant);
    let (snapshot, entries) = async {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:password/history"))
            .await
            .ok()?;
        let lock = crate::delivery::fence::lock(&mut tx, user, deadline).await.ok()?;
        let credential = sql::credential_for_update(&mut tx, &lock).await.ok()?;
        let entries = sql::history::newest(&mut tx, &lock, limits.depth.saturating_sub(1))
            .await
            .ok()?;
        tx.commit().await.ok()?;
        let snapshot = Snapshot {
            current: credential.map(|c| c.password_hash),
            newest: entries.first().map(|entry| entry.id),
        };
        Some((snapshot, entries))
    }
    .await
    .ok_or(Refused::Unavailable)?;
    let mut used = Vec::with_capacity(entries.len() + 1);
    if current == Current::ByHash
        && let Some(hash) = &snapshot.current
    {
        used.push(hash.clone());
    }
    used.extend(entries.into_iter().map(|entry| entry.hash));
    match state
        .hasher
        .hash_unless_used(password.clone(), used, limits.argon2, limits.queue)
        .await
    {
        Ok(Some(Some(hash))) => Ok(Prepared { hash, snapshot }),
        Ok(Some(None)) => Err(Refused::Unavailable),
        Ok(None) => {
            refusals
                .count(state.clock.now())
                .await
                .map_err(|_| Refused::Unavailable)?;
            Err(Refused::Used)
        }
        Err(super::Busy) => Err(Refused::Busy),
    }
}

/// Counts a refusal by the plain-text comparison of step 2 (the change routes), as [`prepare`]
/// counts one of step 3.
pub async fn count_refusal(state: &crate::web::Identity, tenant: TenantId, user: Uuid) -> Result<(), KvError> {
    Refusals::new(&state.kv, tenant.as_uuid(), user)
        .count(state.clock.now())
        .await
}

/// Whether `user`'s refusals reached `limit`: the remaining life of the count when so.
pub async fn limited(
    state: &crate::web::Identity,
    tenant: TenantId,
    user: Uuid,
    limit: u32,
) -> Result<Option<Duration>, KvError> {
    Refusals::new(&state.kv, tenant.as_uuid(), user)
        .limited(limit, state.clock.now())
        .await
}

/// After a successful set: the count starts again. A failure leaves the key to expire.
pub async fn clear_refusals(state: &crate::web::Identity, tenant: TenantId, user: Uuid) {
    let refusals = Refusals::new(&state.kv, tenant.as_uuid(), user);
    if state.kv.remove(Bucket::Pending, &refusals.key).await.is_err() {
        tracing::warn!(target: "security", tenant_id = %tenant.as_uuid(), "history refusal count not cleared");
    }
}

/// A user's history-refusal count (C6), in `KN_IDENTITY_PENDING`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    count: u32,
    expires_at: Timestamp,
}

impl Expires for Count {
    fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

struct Refusals<'a> {
    kv: &'a KvStore,
    key: String,
}

impl<'a> Refusals<'a> {
    fn new(kv: &'a KvStore, tenant: Uuid, user: Uuid) -> Self {
        Self {
            kv,
            key: format!("h.{tenant}.{user}"),
        }
    }

    async fn limited(&self, limit: u32, now: Timestamp) -> Result<Option<Duration>, KvError> {
        let Some(read) = self.kv.read::<Count>(Bucket::Pending, &self.key, now).await? else {
            return Ok(None);
        };
        if read.value.count < limit {
            return Ok(None);
        }
        let left = read.value.expires_at.duration_since(now);
        Ok(Some(
            Duration::try_from(left)
                .unwrap_or(Duration::from_secs(1))
                .max(Duration::from_secs(1)),
        ))
    }

    /// Adds one, creating the count with [`REFUSAL_WINDOW`] at its first refusal.
    async fn count(&self, now: Timestamp) -> Result<(), KvError> {
        for _ in 0..4 {
            let result = match self.kv.read::<Count>(Bucket::Pending, &self.key, now).await? {
                None => {
                    let value = Count {
                        count: 1,
                        expires_at: now + REFUSAL_WINDOW,
                    };
                    self.kv
                        .create(Bucket::Pending, &self.key, &value, REFUSAL_WINDOW, REFUSAL_MAX_BYTES)
                        .await
                        .map(drop)
                }
                Some(read) => {
                    let left = Duration::try_from(read.value.expires_at.duration_since(now))
                        .unwrap_or(Duration::from_secs(1))
                        .max(Duration::from_secs(1));
                    let value = Count {
                        count: read.value.count.saturating_add(1),
                        expires_at: read.value.expires_at,
                    };
                    self.kv
                        .update(
                            Bucket::Pending,
                            &self.key,
                            &value,
                            read.revision,
                            left,
                            REFUSAL_MAX_BYTES,
                        )
                        .await
                        .map(drop)
                }
            };
            match result {
                Ok(()) => return Ok(()),
                // Another refusal won: read again.
                Err(KvError::Exists | KvError::Conflict) => {}
                Err(error) => return Err(error),
            }
        }
        Err(KvError::Unavailable("history refusal count contended".into()))
    }
}

/// The tenant prunes a lowered `identity.password.history-depth` asks for (C5, review finding 9).
/// The settings `ConfigChanged` handler only enqueues ([`Prunes::enqueue`]: the tenant of a tenant
/// event, every tenant for a platform or tier one); the background task `history prune` runs
/// them, one `TenantTx` per tenant. A tenant is pruned when its effective depth is lower than the
/// one this process last saw, or the first time it sees the tenant (a depth lowered while it was
/// down). The pending set holds each tenant once, so it is bounded by the tenant count.
#[derive(Clone, Default)]
pub struct Prunes {
    pending: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<Option<Uuid>>>>,
    wake: std::sync::Arc<tokio::sync::Notify>,
    seen: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<Uuid, u32>>>,
}

impl std::fmt::Debug for Prunes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prunes").finish_non_exhaustive()
    }
}

impl Prunes {
    /// Asks for a check of `tenant`'s depth (`None`: every tenant).
    pub fn enqueue(&self, tenant: Option<Uuid>) {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(tenant);
        self.wake.notify_one();
    }

    /// Runs the pending checks until `cancel`.
    pub async fn run(&self, state: &crate::web::Identity, cancel: tokio_util::sync::CancellationToken) {
        // The first pass (every tenant, enqueued at start) waits for the tenant registry.
        while !state.tenants.is_loaded() {
            tokio::select! {
                () = cancel.cancelled() => return,
                () = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
            }
        }
        loop {
            self.run_once(state).await;
            tokio::select! {
                () = cancel.cancelled() => return,
                () = self.wake.notified() => {}
            }
        }
    }

    /// Runs every pending check once. A tenant that failed is enqueued again for the next change.
    pub async fn run_once(&self, state: &crate::web::Identity) {
        let pending = std::mem::take(&mut *self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        let mut tenants = std::collections::BTreeSet::new();
        for entry in pending {
            match entry {
                Some(tenant) => {
                    tenants.insert(tenant);
                }
                None => tenants.extend(state.tenants.all().into_iter().map(|doc| doc.id)),
            }
        }
        for tenant in tenants {
            let Ok(id) = TenantId::from_uuid(tenant) else {
                continue;
            };
            let Ok(values) = state.settings.tenant(id).await else {
                self.enqueue_later(tenant);
                continue;
            };
            let depth = values.history_depth();
            let last = self
                .seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&tenant)
                .copied();
            if last.is_some_and(|last| depth >= last) {
                self.remember(tenant, depth);
                continue;
            }
            match prune_tenant(state, id, depth).await {
                Ok(deleted) => {
                    self.remember(tenant, depth);
                    if deleted > 0 {
                        tracing::info!(target: "security", tenant_id = %tenant, depth, deleted, "password history pruned");
                    }
                }
                Err(error) => {
                    tracing::warn!(tenant_id = %tenant, %error, "password history prune failed");
                    self.enqueue_later(tenant);
                }
            }
        }
    }

    fn remember(&self, tenant: Uuid, depth: u32) {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(tenant, depth);
    }

    fn enqueue_later(&self, tenant: Uuid) {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(Some(tenant));
    }
}

/// Kn-dev spec p9/09 R29: the depth the tenant's prune keeps for a user: the deeper of the
/// tenant's `depth` and the node depth the user's last set recorded (the deepest of their non-root
/// assignments' policies then, `None` when they had none). `sql::history::prune_tenant` computes
/// the same in its statement. kn-identity reads no node setting value (kn-dev spec p9/08 R21), so
/// the record is the one place a node's depth reaches the prune: a node that raised its depth
/// since never lost an entry (each set keeps the person's depth), and one that lowered it keeps
/// the older, deeper history until the person's next set.
pub fn kept(depth: u32, node_depth: Option<u32>) -> u32 {
    node_depth.map_or(depth, |node| depth.max(node))
}

/// Deletes every entry of `tenant` beyond each user's newest `depth - 1`, in one `TenantTx`.
pub async fn prune_tenant(state: &crate::web::Identity, tenant: TenantId, depth: u32) -> Result<u64, sqlx::Error> {
    let mut tx = state
        .db
        .begin_tenant(
            &crate::store::scope(tenant),
            kn_db::NodeBinding::root("kn-identity:password/history"),
        )
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let deleted = sql::history::prune_tenant(&mut tx, depth).await?;
    tx.commit()
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    Ok(deleted)
}

#[cfg(test)]
pub(crate) mod it;
#[cfg(test)]
mod tests;
