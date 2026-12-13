//! The principal (spec p1/10 → Principal; spec 06's rules; pipeline step 11).
//!
//! `GET /internal/principals/{tenantId}/{userId}?orgAssignment=<id>`, bounded by
//! `edge.internal-call.timeout-ms`: a user credential's principal is read with the assignment it
//! is bound to (kn-dev spec p9/02 R25, C14), so the profile, permissions and platform-admin flag
//! are that assignment's; a delegated token's acting principal is read without one (its status
//! fields only). A `404` or a status other than `ACTIVE` answers `401 User is not active`; a
//! failed call answers `503`. Answers are cached per `(tenantId, userId, assignment)` for
//! `edge.principal-cache.ttl-seconds`, a `404` for `edge.principal-cache.negative-ttl-seconds`,
//! at most `edge.principal-cache.max-entries` entries; concurrent misses make one call.
//!
//! Invalidation (spec 06 Q4): `kn.inval.principal.<userId>` drops the user's entries, every
//! assignment; `kn.inval.org-node.<nodeId>` drops every entry of the event's tenant (kn-dev spec
//! p9/02 C7: a node's status change or move changes the assignments below it);
//! `kn.config.profile-system-permissions.changed.<tenantId>` drops the tenant;
//! `kn.config.platform-admins.changed` drops everything; `reloaded` on any of them, and so every
//! NATS reconnect, drops everything. The principal is never sent upstream.

use std::sync::Arc;

use jiff::Timestamp;
use kn_config::Live;
use kn_nats::Owner;
use kn_nats::config::ConfigDelivery;
use kn_nats::streams::KN_INVAL;
use kn_nats::{Broadcast, BroadcastSettings, Delivery, Nats};
use kn_service::assertion::Binding;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::cache::TtlCache;
use crate::clients::{CallError, CoreApi};
use crate::errors::EdgeError;
use crate::metrics::metrics;
use crate::settings::{PRINCIPAL_MAX, PRINCIPAL_NEGATIVE_TTL, PRINCIPAL_TTL, Values};

/// The config resource of profile permission changes (tenant events).
pub const PROFILE_SYSTEM_PERMISSIONS: &str = "profile-system-permissions";
/// The config resource of platform-admin grants.
pub const PLATFORM_ADMINS: &str = "platform-admins";
/// The invalidation subjects of principals, `kn.inval.principal.<userId>`.
pub const INVAL_FILTER: &str = "kn.inval.principal.>";
/// The invalidation subjects of org nodes, `kn.inval.org-node.<nodeId>` (kn-dev spec p9/02 C7).
pub const ORG_NODE_FILTER: &str = "kn.inval.org-node.>";
/// The broadcast consumer of principal invalidations.
pub const INVAL_CONSUMER: &str = "kn-edge-principal-inval";

const INVAL_PREFIX: &str = "kn.inval.principal.";
const ORG_NODE_PREFIX: &str = "kn.inval.org-node.";

/// The status of a live assignment.
const ACTIVE: &str = "ACTIVE";

/// The assignment a principal read named (`principal.v1` `assignment`, kn-dev spec p9/02 C14).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    /// The assignment.
    pub id: Uuid,
    /// Its node; the tenant's root has the tenant's id.
    pub org_node_id: Uuid,
    /// `ACTIVE` or `SUSPENDED`.
    pub status: String,
    /// The node or an ancestor is `SUSPENDED` (kn-dev spec p9/01 R14).
    pub effectively_suspended: bool,
    /// The effective cutoff (R34): a credential bound at or before it is dead.
    pub access_cutoff_at: Option<Timestamp>,
}

/// Why a credential's binding is refused (kn-dev spec p9/02 R25, R34). Every one answers `401`
/// with the reason `revoked`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingRefusal {
    /// The assignment is missing, or another user's (`assignment` null, or another id).
    Missing,
    /// The assignment is at another node than the credential's `org_node`.
    OtherNode,
    /// The assignment is not `ACTIVE`, or its node is effectively suspended.
    Suspended,
    /// The credential was issued at or before the assignment's cutoff.
    Cutoff,
}

/// A principal of spec 06 (`/internal/principals/…`). Unknown fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    /// The user.
    pub user_id: Uuid,
    /// The user's tenant.
    pub tenant_id: Uuid,
    /// `INTERNAL`, `PORTAL` or `SERVICE` (a module's service principal, kn-dev spec p4/02).
    pub user_type: String,
    /// `ACTIVE` or another status.
    pub status: String,
    /// When `status` last changed (spec 09b X17).
    pub status_changed_at: Timestamp,
    /// Authenticated profile identity from Core; never selected from token/custom headers.
    pub profile_id: Option<Uuid>,
    /// The profile's system permissions.
    #[serde(default)]
    pub system_permissions: Vec<String>,
    /// A platform admin.
    #[serde(default)]
    pub platform_admin: bool,
    /// When a `SERVICE` principal's install was uninstalled (kn-dev spec p4/02 C16); such a
    /// principal never acts again.
    #[serde(default)]
    pub retired_at: Option<Timestamp>,
    /// The install a `SERVICE` principal belongs to (kn-dev spec p5/01 C8 (9)).
    #[serde(default)]
    pub tenant_module_id: Option<Uuid>,
    /// A `SERVICE` principal's install's delegation profile (kn-dev spec p5/01 C6): the second
    /// side of the route check of a delegated token whose `act` is this principal. Read here,
    /// server-side, never from the token and never from [`Principal::profile_id`].
    #[serde(default)]
    pub delegation_profile_id: Option<Uuid>,
    /// The assignment the read named (kn-dev spec p9/02 C14): `None` when it is missing or
    /// another user's, and on a read that named none.
    #[serde(default)]
    pub assignment: Option<Assignment>,
}

impl Principal {
    /// `true` when the user may call.
    pub fn is_active(&self) -> bool {
        self.status == ACTIVE
    }

    /// Checks a credential bound to `binding` and issued at `issued_at` (Unix seconds: an access
    /// token's `iat`, a PAT's `createdAt`) against the assignment this principal was read with
    /// (kn-dev spec p9/02 R25, R34): the assignment exists and is `binding`'s, sits at
    /// `binding`'s node, is `ACTIVE` on a node that is not effectively suspended, and the
    /// credential was issued after its cutoff (whole seconds; equal is refused).
    pub fn check_binding(&self, binding: Binding, issued_at: i64) -> Result<(), BindingRefusal> {
        let assignment = self
            .assignment
            .as_ref()
            .filter(|assignment| assignment.id == binding.assignment)
            .ok_or(BindingRefusal::Missing)?;
        if assignment.org_node_id != binding.node {
            return Err(BindingRefusal::OtherNode);
        }
        if assignment.status != ACTIVE || assignment.effectively_suspended {
            return Err(BindingRefusal::Suspended);
        }
        if assignment
            .access_cutoff_at
            .is_some_and(|cutoff| issued_at <= cutoff.as_second())
        {
            return Err(BindingRefusal::Cutoff);
        }
        Ok(())
    }
}

/// The cache key: the tenant, the user, and the assignment the read named.
type Key = (Uuid, Uuid, Option<Uuid>);

/// The principal cache.
#[derive(Clone)]
pub struct Principals {
    core: Arc<dyn CoreApi>,
    cache: Arc<TtlCache<Key, Principal, CallError>>,
}

impl std::fmt::Debug for Principals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Principals")
            .field("entries", &self.cache.len())
            .finish()
    }
}

impl Principals {
    /// An empty cache over `core`.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            cache: Arc::new(TtlCache::new()),
        }
    }

    #[cfg(test)]
    async fn get(&self, tenant: Uuid, user: Uuid, values: &Values) -> Result<Principal, EdgeError> {
        let (answer, _) = self.fetch_bound((tenant, user, None), values).await;
        Self::validate(answer, tenant, user)
    }

    async fn fetch_bound(&self, key: Key, values: &Values) -> (Result<Principal, CallError>, u64) {
        let (tenant, user, assignment) = key;
        let ttl = values.seconds(PRINCIPAL_TTL);
        let negative = values.seconds(PRINCIPAL_NEGATIVE_TTL);
        let max = usize::try_from(values.u64(PRINCIPAL_MAX)).unwrap_or(usize::MAX);
        let core = self.core.clone();
        let (answer, hit, epoch) = self
            .cache
            .get_or_fetch_with_epoch(
                key,
                max,
                |answer| match answer {
                    Ok(_) => Some(ttl),
                    Err(CallError::NotFound) => Some(negative),
                    Err(CallError::Unavailable(_)) => None,
                },
                move || Box::pin(async move { core.principal(tenant, user, assignment).await }),
            )
            .await;
        metrics().principal_cache(hit);
        (answer, epoch)
    }

    fn validate(answer: Result<Principal, CallError>, tenant: Uuid, user: Uuid) -> Result<Principal, EdgeError> {
        match answer {
            Ok(principal) if principal.is_active() && principal.tenant_id == tenant && principal.user_id == user => {
                Ok(principal)
            }
            Ok(_) | Err(CallError::NotFound) => Err(EdgeError::UserNotActive),
            Err(CallError::Unavailable(problem)) => {
                tracing::warn!(%problem, "principal call failed");
                Err(EdgeError::UNAVAILABLE)
            }
        }
    }

    /// Loads through the bounded principal client, then evaluates only while no invalidation of
    /// that binding landed since. At most one refresh follows a raced invalidation; another
    /// race/fetch failure denies. An old in-flight RPC answer cannot authorize even when it
    /// was correctly refused cache insertion. Status checks share the same decision barrier.
    /// `assignment` is the credential's bound assignment (kn-dev spec p9/02 R25).
    pub async fn authorize<R>(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
        values: &Values,
        mut decide: impl FnMut(&Principal) -> Result<R, EdgeError>,
    ) -> Result<R, EdgeError> {
        let key = (tenant, user, assignment);
        for _ in 0..2 {
            let (answer, epoch) = self.fetch_bound(key, values).await;
            if let Some(decision) = self.cache.with_epoch(&key, epoch, || {
                let principal = Self::validate(answer, tenant, user)?;
                decide(&principal)
            }) {
                return decision;
            }
        }
        Err(EdgeError::UNAVAILABLE)
    }

    /// [`Principals::authorize`] for a delegated token (kn-dev spec p5/01 C14): the caller
    /// `user`, read with the token's `assignment` (kn-dev spec p9/02 R25), and the acting
    /// principal `actor`, read without one (only its status fields and delegation profile are
    /// read), each through the cache and its own `kn.inval.principal.<id>`. `decide` runs only while neither binding was invalidated since
    /// its answer was fetched, and gets the caller (validated as [`Principals::authorize`] does)
    /// and the actor's own validation, so the caller decides how an inactive actor is refused. At
    /// most one refresh follows a raced invalidation; another race denies.
    pub async fn authorize_pair<R>(
        &self,
        tenant: Uuid,
        user: Uuid,
        assignment: Option<Uuid>,
        actor: Uuid,
        values: &Values,
        mut decide: impl FnMut(&Principal, Result<&Principal, EdgeError>) -> Result<R, EdgeError>,
    ) -> Result<R, EdgeError> {
        let (key, actor_key) = ((tenant, user, assignment), (tenant, actor, None));
        for _ in 0..2 {
            let (answer, epoch) = self.fetch_bound(key, values).await;
            let (actor_answer, actor_epoch) = self.fetch_bound(actor_key, values).await;
            if let Some(decision) = self.cache.with_epochs(&[(&key, epoch), (&actor_key, actor_epoch)], || {
                let principal = Self::validate(answer, tenant, user)?;
                let acting = Self::validate(actor_answer, tenant, actor);
                decide(&principal, acting.as_ref().map_err(Clone::clone))
            }) {
                return decision;
            }
        }
        Err(EdgeError::UNAVAILABLE)
    }

    /// Drops `user`'s entries, every assignment's.
    pub fn drop_user(&self, user: Uuid) {
        self.cache.remove_where(move |(_, u, _)| *u == user);
    }

    /// Drops `tenant`'s entries.
    pub fn drop_tenant(&self, tenant: Uuid) {
        self.cache.remove_where(move |(t, _, _)| *t == tenant);
    }

    /// Drops everything.
    pub fn drop_all(&self) {
        self.cache.clear();
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    /// The handler of the `kn.inval.principal.>` and `kn.inval.org-node.>` broadcast. A
    /// principal subject drops its user; an org-node subject drops every entry of the event's
    /// tenant (kn-dev spec p9/02 C7: the node's assignments are not known here). A principal
    /// subject without a user id, and an org-node event that is not a tenant's, drop everything
    /// (fail safe).
    pub fn on_inval(&self, delivery: &Delivery) {
        match delivery {
            Delivery::Reloaded => self.drop_all(),
            Delivery::Message(message) if message.subject.starts_with(ORG_NODE_PREFIX) => match message.owner {
                Owner::Tenant(tenant) => self.drop_tenant(tenant.as_uuid()),
                Owner::Platform => {
                    tracing::warn!(subject = %message.subject, "org-node invalidation without a tenant; dropping every entry");
                    self.drop_all();
                }
            },
            Delivery::Message(message) => match message
                .subject
                .strip_prefix(INVAL_PREFIX)
                .and_then(|id| Uuid::try_parse(id).ok())
            {
                Some(user) => self.drop_user(user),
                None => {
                    tracing::warn!(subject = %message.subject, "principal invalidation without a user id; dropping every entry");
                    self.drop_all();
                }
            },
        }
    }

    /// The config handler of `profile-system-permissions` and `platform-admins` (and
    /// `reloaded`).
    pub fn on_config(&self, delivery: &ConfigDelivery) {
        if delivery.is_reloaded() {
            self.drop_all();
            return;
        }
        match delivery.collection() {
            Some(PROFILE_SYSTEM_PERMISSIONS) => match delivery.tenant() {
                Some(tenant) => self.drop_tenant(tenant.as_uuid()),
                None => self.drop_all(),
            },
            Some(PLATFORM_ADMINS) => self.drop_all(),
            _ => {}
        }
    }
}

/// Subscribes to principal and org-node invalidations on `KN_INVAL`. Call before serving:
/// changes that arrive meanwhile wait on the consumer.
pub async fn subscribe(
    nats: &Nats,
    settings: Live<BroadcastSettings>,
    cancel: &CancellationToken,
) -> kn_nats::Result<Broadcast> {
    Broadcast::subscribe(
        nats,
        KN_INVAL,
        vec![INVAL_FILTER.to_owned(), ORG_NODE_FILTER.to_owned()],
        INVAL_CONSUMER,
        settings,
        cancel,
    )
    .await
}

/// Applies invalidations until `cancel` fires.
pub async fn run(broadcast: Broadcast, principals: Principals, cancel: CancellationToken) {
    broadcast
        .run(cancel, |delivery| {
            principals.on_inval(&delivery);
            async { Ok::<(), std::convert::Infallible>(()) }
        })
        .await;
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use kn_db::TenantId;
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{NatsServer, config_delivery, reloaded_delivery};
    use kn_nats::{NatsOptions, Received};
    use serde_json::Value;

    use super::*;
    use crate::testing::{self, FakeCore};

    fn values() -> Values {
        testing::values_with(&[])
    }

    #[tokio::test]
    async fn not_active_is_401() {
        let core = Arc::new(FakeCore::default());
        let tenant = Uuid::now_v7();
        let user = core.add_principal(tenant, "INACTIVE", &["API_ACCESS"]);
        let principals = Principals::new(core.clone());
        assert_eq!(
            principals.get(tenant, user, &values()).await.unwrap_err(),
            EdgeError::UserNotActive
        );
        // A principal of another tenant is not this tenant's.
        let other = core.add_principal(Uuid::now_v7(), "ACTIVE", &[]);
        core.move_principal(other, tenant);
        assert_eq!(
            principals.get(tenant, other, &values()).await.unwrap_err(),
            EdgeError::UserNotActive
        );
    }

    #[tokio::test]
    async fn missing_is_401_and_cached() {
        let core = Arc::new(FakeCore::default());
        let principals = Principals::new(core.clone());
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        for _ in 0..3 {
            assert_eq!(
                principals.get(tenant, user, &values()).await.unwrap_err(),
                EdgeError::UserNotActive
            );
        }
        assert_eq!(core.principal_calls(), 1);
    }

    #[tokio::test]
    async fn core_down_is_503() {
        let core = Arc::new(FakeCore::default());
        let tenant = Uuid::now_v7();
        let user = core.add_principal(tenant, "ACTIVE", &["API_ACCESS"]);
        core.fail_calls(true);
        let principals = Principals::new(core.clone());
        assert_eq!(
            principals.get(tenant, user, &values()).await.unwrap_err(),
            EdgeError::UNAVAILABLE
        );
        // A failure is not cached.
        core.fail_calls(false);
        assert!(principals.get(tenant, user, &values()).await.is_ok());
        assert_eq!(core.principal_calls(), 2);
    }

    #[tokio::test]
    async fn capacity_is_bounded() {
        let core = Arc::new(FakeCore::default());
        let principals = Principals::new(core.clone());
        let tenant = Uuid::now_v7();
        // The schema's smallest capacity.
        let values = testing::values_with(&[(PRINCIPAL_MAX, Value::from(1_000))]);
        let users: Vec<Uuid> = (0..1_002).map(|_| core.add_principal(tenant, "ACTIVE", &[])).collect();
        for user in &users {
            principals.get(tenant, *user, &values).await.unwrap();
        }
        assert_eq!(principals.len(), 1_000);
        // The oldest went first.
        principals.get(tenant, users[1_001], &values).await.unwrap();
        assert_eq!(core.principal_calls(), 1_002);
        principals.get(tenant, users[0], &values).await.unwrap();
        assert_eq!(core.principal_calls(), 1_003);
    }

    #[tokio::test(start_paused = true)]
    async fn negative_entries_use_the_negative_ttl() {
        let core = Arc::new(FakeCore::default());
        let principals = Principals::new(core.clone());
        let (tenant, user) = (Uuid::now_v7(), Uuid::now_v7());
        let values = testing::values_with(&[
            (PRINCIPAL_TTL, Value::from(300)),
            (PRINCIPAL_NEGATIVE_TTL, Value::from(30)),
        ]);
        principals.get(tenant, user, &values).await.unwrap_err();
        tokio::time::advance(Duration::from_secs(29)).await;
        principals.get(tenant, user, &values).await.unwrap_err();
        assert_eq!(core.principal_calls(), 1);
        tokio::time::advance(Duration::from_secs(2)).await;
        principals.get(tenant, user, &values).await.unwrap_err();
        assert_eq!(core.principal_calls(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn entries_expire_after_the_ttl() {
        let core = Arc::new(FakeCore::default());
        let principals = Principals::new(core.clone());
        let tenant = Uuid::now_v7();
        let user = core.add_principal(tenant, "ACTIVE", &[]);
        let values = testing::values_with(&[(PRINCIPAL_TTL, Value::from(60))]);
        principals.get(tenant, user, &values).await.unwrap();
        tokio::time::advance(Duration::from_secs(59)).await;
        principals.get(tenant, user, &values).await.unwrap();
        assert_eq!(core.principal_calls(), 1);
        tokio::time::advance(Duration::from_secs(2)).await;
        principals.get(tenant, user, &values).await.unwrap();
        assert_eq!(core.principal_calls(), 2);
    }

    async fn filled() -> (Arc<FakeCore>, Principals, [(Uuid, Uuid); 3]) {
        let core = Arc::new(FakeCore::default());
        let principals = Principals::new(core.clone());
        let (t1, t2) = (Uuid::now_v7(), Uuid::now_v7());
        let a = core.add_principal(t1, "ACTIVE", &[]);
        let b = core.add_principal(t1, "ACTIVE", &[]);
        let c = core.add_principal(t2, "ACTIVE", &[]);
        let keys = [(t1, a), (t1, b), (t2, c)];
        for (tenant, user) in keys {
            principals.get(tenant, user, &values()).await.unwrap();
        }
        assert_eq!(principals.len(), 3);
        (core, principals, keys)
    }

    fn inval(subject: &str) -> Delivery {
        Delivery::Message(Received {
            subject: subject.to_owned(),
            payload: bytes::Bytes::new(),
            owner: kn_nats::Owner::Platform,
            message_id: None,
            outbox_seq: None,
            stream_seq: 1,
        })
    }

    #[tokio::test]
    async fn inval_principal_drops_the_user() {
        let (_core, principals, [_, (_, b), _]) = filled().await;
        principals.on_inval(&inval(&format!("kn.inval.principal.{b}")));
        assert_eq!(principals.len(), 2);
        principals.on_inval(&inval("kn.inval.principal.not-a-uuid"));
        assert!(principals.is_empty());
    }

    #[tokio::test]
    async fn profile_permissions_change_drops_the_tenant() {
        let (_core, principals, [(t1, _), _, _]) = filled().await;
        principals.on_config(&config_delivery(
            PROFILE_SYSTEM_PERMISSIONS,
            Some(TenantId::from_uuid(t1).unwrap()),
            Uuid::now_v7(),
            ConfigChange::Updated,
        ));
        assert_eq!(principals.len(), 1);
    }

    #[tokio::test]
    async fn platform_admins_change_drops_everything() {
        let (_core, principals, _) = filled().await;
        principals.on_config(&config_delivery(
            PLATFORM_ADMINS,
            None,
            Uuid::now_v7(),
            ConfigChange::Updated,
        ));
        assert!(principals.is_empty());
    }

    #[tokio::test]
    async fn reloaded_drops_everything() {
        let (_core, principals, _) = filled().await;
        principals.on_config(&reloaded_delivery());
        assert!(principals.is_empty());
        let (_core, principals, _) = filled().await;
        principals.on_inval(&Delivery::Reloaded);
        assert!(principals.is_empty());
    }

    /// A real reconnect: the broadcast consumer is recreated and hands `reloaded` to the handler.
    #[tokio::test]
    async fn reconnect_drops_everything() {
        let server = NatsServer::start();
        let nats = Nats::connect(&server.config(), "kn-edge-test", NatsOptions::default()).unwrap();
        nats.wait_connected(Duration::from_secs(10)).await.unwrap();
        kn_nats::streams::provision(&nats, &kn_nats::streams::CORE_STREAMS, |d| d.defaults())
            .await
            .unwrap();
        let (_core, principals, keys) = filled().await;
        let cancel = CancellationToken::new();
        let settings = Live::fixed(BroadcastSettings {
            idle_heartbeat: Duration::from_secs(1),
            subscribe_retry: Duration::from_millis(200),
        });
        let broadcast = subscribe(&nats, settings, &cancel).await.unwrap();
        let task = tokio::spawn(run(broadcast, principals.clone(), cancel.clone()));
        let emptied = |principals: Principals, within: Duration| async move {
            tokio::time::timeout(within, async {
                while !principals.is_empty() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .is_ok()
        };
        // A live invalidation without a user id drops everything.
        nats.client()
            .publish("kn.inval.principal.unknown".to_owned(), "{}".into())
            .await
            .unwrap();
        assert!(emptied(principals.clone(), Duration::from_secs(20)).await);
        // Refill, then restart the server: the reconnect drops everything.
        for (tenant, user) in keys {
            principals.get(tenant, user, &values()).await.unwrap();
        }
        assert_eq!(principals.len(), 3);
        server.restart();
        assert!(emptied(principals.clone(), Duration::from_secs(30)).await);
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn profile_move_rejects_pre_invalidation_rpc_answer() {
        let core = Arc::new(FakeCore::default());
        let tenant = Uuid::now_v7();
        let user = core.add_principal(tenant, "ACTIVE", &["API_ACCESS"]);
        let root = core.root_assignment(user);
        let old_profile = Uuid::now_v7();
        let new_profile = Uuid::now_v7();
        core.set_principal_profile(user, Some(old_profile));
        let principals = Principals::new(core.clone());
        let (observed, release) = core.pause_next_principal();
        let deciding = principals.clone();
        let request = tokio::spawn(async move {
            deciding
                .authorize(tenant, user, Some(root), &values(), |principal| {
                    assert_eq!(
                        principal.profile_id,
                        Some(new_profile),
                        "old binding never reaches policy evaluation"
                    );
                    if principal.system_permissions.iter().any(|name| name == "API_ACCESS") {
                        Ok(())
                    } else {
                        Err(EdgeError::AccessDenied)
                    }
                })
                .await
        });
        observed.notified().await;
        core.set_principal_profile(user, Some(new_profile));
        core.set_principal_permissions(user, &[]);
        principals.drop_user(user);
        release.notify_one();
        assert_eq!(request.await.unwrap(), Err(EdgeError::AccessDenied));
        assert_eq!(core.principal_calls(), 2, "one bounded refresh obtains the new binding");
    }

    /// Milestone p2-b8: a new tenant's bundle drops that tenant once per grant, and each drop
    /// cancelled every tenant's decision in flight, so an unrelated request lost both attempts
    /// (`503`). Only an invalidation of the binding itself refuses its answer.
    #[tokio::test]
    async fn another_bindings_invalidation_does_not_cancel_a_decision() {
        let core = Arc::new(FakeCore::default());
        let tenant = Uuid::now_v7();
        let user = core.add_principal(tenant, "ACTIVE", &["API_ACCESS"]);
        let root = core.root_assignment(user);
        let principals = Principals::new(core.clone());
        let (observed, release) = core.pause_next_principal();
        let deciding = principals.clone();
        let request = tokio::spawn(async move {
            deciding
                .authorize(tenant, user, Some(root), &values(), |_| Ok::<_, EdgeError>(()))
                .await
        });
        observed.notified().await;
        for _ in 0..29 {
            principals.drop_tenant(Uuid::now_v7());
            principals.drop_user(Uuid::now_v7());
        }
        release.notify_one();
        assert_eq!(request.await.unwrap(), Ok(()));
        assert_eq!(core.principal_calls(), 1, "no refresh for another binding's change");
        assert_eq!(principals.len(), 1, "the answer is cached");
    }

    #[tokio::test]
    async fn raced_binding_refresh_failure_never_authorizes_old_principal() {
        let core = Arc::new(FakeCore::default());
        let tenant = Uuid::now_v7();
        let user = core.add_principal(tenant, "ACTIVE", &["API_ACCESS"]);
        let root = core.root_assignment(user);
        let principals = Principals::new(core.clone());
        let (observed, release) = core.pause_next_principal();
        let deciding = principals.clone();
        let request = tokio::spawn(async move {
            deciding
                .authorize(tenant, user, Some(root), &values(), |_| -> Result<(), EdgeError> {
                    panic!("stale binding or failed refresh must not reach policy evaluation")
                })
                .await
        });
        observed.notified().await;
        core.fail_endpoint("principals", true);
        principals.drop_user(user);
        release.notify_one();
        assert_eq!(request.await.unwrap(), Err(EdgeError::UNAVAILABLE));
        assert_eq!(core.principal_calls(), 2);
        assert!(principals.is_empty());
    }

    #[test]
    fn principal_deserializes_authenticated_nullable_profile_identity() {
        let tenant = Uuid::now_v7();
        let user = Uuid::now_v7();
        let profile = Uuid::now_v7();
        let mut document = serde_json::json!({"userId": user, "tenantId": tenant, "userType": "INTERNAL",
            "status": "ACTIVE", "statusChangedAt": "1970-01-01T00:00:00Z", "profileId": profile,
            "systemPermissions": ["API_ACCESS"], "platformAdmin": false});
        assert_eq!(
            serde_json::from_value::<Principal>(document.clone())
                .unwrap()
                .profile_id,
            Some(profile)
        );
        document["profileId"] = serde_json::Value::Null;
        assert_eq!(
            serde_json::from_value::<Principal>(document.clone())
                .unwrap()
                .profile_id,
            None
        );
        document["profileId"] = serde_json::json!("not-a-profile-uuid");
        assert!(serde_json::from_value::<Principal>(document).is_err());
    }
}
