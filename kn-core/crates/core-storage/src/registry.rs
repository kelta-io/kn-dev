//! The user-collection registry (Q17): every tenant's user collection definitions, the ones
//! slice p1/08 serves records of. The startup load reads every tenant (one [`TenantTx`] each);
//! afterwards only a config delivery changes it (rule 3): a `collections` event re-reads that
//! collection, a `fields` event re-reads its parent collection, a `field-types` event re-reads
//! the tenant (its collections resolve against its own field types, spec p2/05), a
//! `validation-rules` event re-reads its parent collection (spec p2/26), `reloaded` re-reads
//! everything.
//! A tenant created later has none until its first event.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use core_model::kernel::{COLLECTIONS, FIELD_TYPES, FIELDS};
use core_model::{LIFECYCLES, SEAL_RULES, VALIDATION_RULES};
use futures::future::BoxFuture;
use kn_db::{Db, DbError, TenantId, TenantScope};
use kn_nats::config::{ConfigChange, ConfigDelivery, ConfigRegistry};
use uuid::Uuid;

use crate::definition::{self, UserCollection};

/// The config collection whose `ConfigChanged` says a tenant's currencies changed (kn-dev spec
/// p10/03 R12): its `MONEY` fields read them with their collection's definition.
const CURRENCIES: &str = "currencies";

/// The label-free reads the registry needs of the tenant registry.
pub trait TenantSource: Send + Sync {
    /// Every tenant whose user collections are loaded at startup and on `reloaded`.
    fn all(&self) -> BoxFuture<'_, Result<Vec<TenantScope>, String>>;
    /// The scope of `tenant`, if it exists.
    fn scope(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<TenantScope>, String>>;
}

/// Why the registry could not read.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    /// The transaction or a query failed.
    #[error("user collections: {0}")]
    Db(#[from] DbError),
    /// The tenant list could not be read.
    #[error("user collections: tenants: {0}")]
    Tenants(String),
}

/// A snapshot: tenant → collection name → definition.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    by_tenant: BTreeMap<TenantId, BTreeMap<String, Arc<UserCollection>>>,
}

impl Snapshot {
    /// User collection `name` of `tenant`, active or not.
    pub fn get(&self, tenant: TenantId, name: &str) -> Option<&Arc<UserCollection>> {
        self.by_tenant.get(&tenant).and_then(|c| c.get(name))
    }

    /// Every user collection of `tenant`, by name.
    pub fn of(&self, tenant: TenantId) -> impl Iterator<Item = &Arc<UserCollection>> {
        self.by_tenant.get(&tenant).into_iter().flat_map(BTreeMap::values)
    }

    /// The tenants it holds collections of.
    pub fn tenants(&self) -> impl Iterator<Item = TenantId> + '_ {
        self.by_tenant.keys().copied()
    }

    fn set_tenant(&mut self, tenant: TenantId, collections: Vec<UserCollection>) {
        let map: BTreeMap<String, Arc<UserCollection>> =
            collections.into_iter().map(|c| (c.name.clone(), Arc::new(c))).collect();
        if map.is_empty() {
            self.by_tenant.remove(&tenant);
        } else {
            self.by_tenant.insert(tenant, map);
        }
    }

    fn set_one(&mut self, tenant: TenantId, id: Uuid, collection: Option<UserCollection>) {
        let map = self.by_tenant.entry(tenant).or_default();
        map.retain(|_, c| c.id != id);
        if let Some(collection) = collection {
            map.insert(collection.name.clone(), Arc::new(collection));
        }
        if map.is_empty() {
            self.by_tenant.remove(&tenant);
        }
    }
}

/// The tenant's authorization head.
const HEAD: &str = "SELECT revision FROM authz_revision WHERE tenant_id = $1";

/// The registry of one process. Clones share it.
#[derive(Clone)]
pub struct UserCollections {
    inner: Arc<Inner>,
}

struct Inner {
    db: Db,
    tenants: Arc<dyn TenantSource>,
    registry: OnceLock<ConfigRegistry<Snapshot>>,
    init: tokio::sync::Mutex<()>,
    /// Per tenant, the `authz_revision` head read before its last whole-tenant read.
    heads: Mutex<BTreeMap<TenantId, i64>>,
    /// Whole-tenant reads since the process started.
    tenant_reads: AtomicU64,
}

impl std::fmt::Debug for UserCollections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserCollections")
            .field("loaded", &self.is_loaded())
            .finish_non_exhaustive()
    }
}

impl UserCollections {
    /// A registry over `db`, empty until [`UserCollections::load`].
    pub fn new(db: Db, tenants: Arc<dyn TenantSource>) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                tenants,
                registry: OnceLock::new(),
                init: tokio::sync::Mutex::new(()),
                heads: Mutex::new(BTreeMap::new()),
                tenant_reads: AtomicU64::new(0),
            }),
        }
    }

    /// The startup load: every tenant, one `TenantTx` each. Subscribe the handlers first: an
    /// event that arrives during the load is applied after it. A second call does nothing.
    pub async fn load(&self) -> Result<(), RegistryError> {
        let _init = self.inner.init.lock().await;
        if self.inner.registry.get().is_some() {
            return Ok(());
        }
        let snapshot = self.read_all().await?;
        let _ = self.inner.registry.set(ConfigRegistry::new(snapshot));
        Ok(())
    }

    /// Whether the startup load has succeeded.
    pub fn is_loaded(&self) -> bool {
        self.inner.registry.get().is_some()
    }

    /// The current snapshot (empty before the load).
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.inner
            .registry
            .get()
            .map_or_else(|| Arc::new(Snapshot::default()), ConfigRegistry::get)
    }

    /// User collection `name` of `tenant`, active or not.
    pub fn get(&self, tenant: TenantId, name: &str) -> Option<Arc<UserCollection>> {
        self.snapshot().get(tenant, name).cloned()
    }

    /// The `ConfigChanged` handler of `collections`, `fields`, `validation-rules`, `seal-rules` and
    /// `tenant-modules` (and of `reloaded`): the only way the registry changes (rule 3).
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), RegistryError> {
        let registry = match self.inner.registry.get() {
            Some(registry) => registry,
            None => {
                let _init = self.inner.init.lock().await;
                match self.inner.registry.get() {
                    Some(registry) => registry,
                    None => return Ok(()),
                }
            }
        };
        if delivery.is_reloaded() {
            registry.apply(delivery, |_, _| async { self.read_all().await }).await?;
            return Ok(());
        }
        let Some(tenant) = delivery.tenant() else {
            return Ok(());
        };
        let Some(changed) = delivery.changed() else {
            return Ok(());
        };
        // Kn-dev spec p4/11: an install's bindings are part of every collection they bind, and a
        // `*` binding of every user collection. The whole tenant is read again, whatever the
        // authorization head says: an enable or a disable need not move it.
        if matches!(
            delivery.collection(),
            Some(core_model::module_bindings::TENANT_MODULES | CURRENCIES)
        ) {
            registry
                .apply(delivery, |current, _| async move {
                    let mut next = (*current).clone();
                    if let Some(scope) = self.scope(tenant).await? {
                        let mut tx = self
                            .inner
                            .db
                            .begin_tenant(&scope, kn_db::NodeBinding::root("core-storage:registry"))
                            .await?;
                        let collections = definition::load_all(&mut tx).await?;
                        tx.commit().await?;
                        self.inner.tenant_reads.fetch_add(1, Ordering::Relaxed);
                        next.set_tenant(tenant, collections);
                    }
                    Ok::<_, RegistryError>(next)
                })
                .await?;
            return Ok(());
        }
        let collection = match delivery.collection() {
            Some(COLLECTIONS) => Some(changed.record_id),
            // Spec p2/26: a rule belongs to its collection's definition.
            Some(FIELDS) | Some(VALIDATION_RULES) | Some(SEAL_RULES) => changed.parents.get("collectionId").copied(),
            // Kn-dev spec p10/01: a lifecycle names its collection, so a change reloads the tenant.
            Some(FIELD_TYPES) | Some("global-picklists") | Some(LIFECYCLES) => None,
            _ => return Ok(()),
        };
        let deleted = delivery.collection() == Some(COLLECTIONS) && delivery.change() == ConfigChange::Deleted;
        registry
            .apply(delivery, |current, _| async move {
                let mut next = (*current).clone();
                match collection {
                    Some(id) if deleted => next.set_one(tenant, id, None),
                    Some(id) => {
                        let found = self.read_one(tenant, id).await?;
                        next.set_one(tenant, id, found);
                    }
                    None => {
                        if let Some(all) = self.reload_tenant(tenant).await? {
                            next.set_tenant(tenant, all);
                        }
                    }
                }
                Ok::<_, RegistryError>(next)
            })
            .await?;
        Ok(())
    }

    async fn read_all(&self) -> Result<Snapshot, RegistryError> {
        let scopes = self.inner.tenants.all().await.map_err(RegistryError::Tenants)?;
        let mut snapshot = Snapshot::default();
        for scope in scopes {
            let mut tx = self
                .inner
                .db
                .begin_tenant(&scope, kn_db::NodeBinding::root("core-storage:registry"))
                .await?;
            let collections = definition::load_all(&mut tx).await?;
            tx.commit().await?;
            snapshot.set_tenant(scope.id(), collections);
        }
        Ok(snapshot)
    }

    async fn scope(&self, tenant: TenantId) -> Result<Option<TenantScope>, RegistryError> {
        self.inner.tenants.scope(tenant).await.map_err(RegistryError::Tenants)
    }

    /// The tenant's collections, or `None` when the last read already holds this event (spec
    /// p2/31 R35: a burst of events reloads a tenant once; the event stays per row).
    ///
    /// Every input of this reload bumps `authz_revision` in the writing transaction, and an event
    /// is delivered after its commit. So a head equal to the one read before the last reload means
    /// that reload saw this event's write. A tenant with no head always reads.
    async fn reload_tenant(&self, tenant: TenantId) -> Result<Option<Vec<UserCollection>>, RegistryError> {
        let Some(scope) = self.scope(tenant).await? else {
            return Ok(Some(Vec::new()));
        };
        let mut tx = self
            .inner
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-storage:registry"))
            .await?;
        let head: Option<i64> = sqlx::query_scalar(HEAD)
            .bind(tenant.as_uuid())
            .fetch_optional(tx.conn())
            .await
            .map_err(DbError::from)?;
        if head.is_some() && self.heads().get(&tenant).copied() == head {
            tx.commit().await?;
            return Ok(None);
        }
        let collections = definition::load_all(&mut tx).await?;
        tx.commit().await?;
        self.inner.tenant_reads.fetch_add(1, Ordering::Relaxed);
        if let Some(head) = head {
            self.heads().insert(tenant, head);
        }
        Ok(Some(collections))
    }

    fn heads(&self) -> std::sync::MutexGuard<'_, BTreeMap<TenantId, i64>> {
        self.inner.heads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whole-tenant reads of this registry since the process started.
    pub fn tenant_reads(&self) -> u64 {
        self.inner.tenant_reads.load(Ordering::Relaxed)
    }

    async fn read_one(&self, tenant: TenantId, id: Uuid) -> Result<Option<UserCollection>, RegistryError> {
        let Some(scope) = self.scope(tenant).await? else {
            return Ok(None);
        };
        let mut tx = self
            .inner
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-storage:registry"))
            .await?;
        let collection = definition::load_one(&mut tx, id).await?;
        tx.commit().await?;
        Ok(collection)
    }
}
