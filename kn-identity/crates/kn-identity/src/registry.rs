//! The tenant registry (spec p1/09a → Internal calls): slug ↔ id, status and `statusChangedAt`,
//! read from core's `/internal/tenants`. It changes only in its `kn.config.tenants.>` handler
//! ([`Tenants::apply`], rule 3); a `reloaded` delivery reloads it. Until the first load
//! succeeds, kn-identity is not ready.

use std::collections::HashMap;
use std::sync::Arc;

use kn_nats::config::{ConfigDelivery, ConfigRegistry};
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

use crate::core_client::{CoreApi, CoreError, TenantDoc};

/// The config collection of tenants.
pub const TENANTS: &str = "tenants";

/// One snapshot of the registry.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    by_id: HashMap<Uuid, TenantDoc>,
}

impl Snapshot {
    fn of(tenants: Vec<TenantDoc>) -> Self {
        Self {
            by_id: tenants.into_iter().map(|t| (t.id, t)).collect(),
        }
    }

    fn upsert(&mut self, tenant: TenantDoc) {
        self.by_id.insert(tenant.id, tenant);
    }

    fn remove(&mut self, id: Uuid) {
        self.by_id.remove(&id);
    }

    /// `tenant` with its parent's status from this snapshot (kn-dev spec p6/03 C5).
    fn resolved(&self, tenant: &TenantDoc) -> TenantDoc {
        let parent = tenant.parent_tenant_id.and_then(|id| self.by_id.get(&id));
        tenant.clone().with_parent(parent)
    }
}

/// The registry.
#[derive(Clone)]
pub struct Tenants {
    core: Arc<dyn CoreApi>,
    registry: Arc<OnceCell<ConfigRegistry<Snapshot>>>,
    init: Arc<Mutex<()>>,
}

impl std::fmt::Debug for Tenants {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tenants")
            .field("loaded", &self.is_loaded())
            .finish_non_exhaustive()
    }
}

impl Tenants {
    /// An empty, unloaded registry over `core`.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            registry: Arc::new(OnceCell::new()),
            init: Arc::new(Mutex::new(())),
        }
    }

    /// The startup load (not a mutation: it builds the registry once).
    pub async fn load(&self) -> Result<(), CoreError> {
        let _init = self.init.lock().await;
        if self.registry.get().is_some() {
            return Ok(());
        }
        let tenants = self.core.tenants().await?;
        let _ = self.registry.set(ConfigRegistry::new(Snapshot::of(tenants)));
        Ok(())
    }

    /// Whether the first load succeeded.
    pub fn is_loaded(&self) -> bool {
        self.registry.get().is_some()
    }

    /// The `kn.config.tenants.>` handler: the only mutation.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), CoreError> {
        let registry = match self.registry.get() {
            Some(registry) => registry,
            None => {
                let _init = self.init.lock().await;
                match self.registry.get() {
                    Some(registry) => registry,
                    // Not loaded: the startup load reads the change.
                    None => return Ok(()),
                }
            }
        };
        if delivery.is_reloaded() {
            registry
                .apply(delivery, |_, _| async {
                    Ok::<_, CoreError>(Snapshot::of(self.core.tenants().await?))
                })
                .await?;
            return Ok(());
        }
        if delivery.collection() != Some(TENANTS) {
            return Ok(());
        }
        let Some(id) = delivery.tenant() else {
            return Ok(());
        };
        let id = id.as_uuid();
        registry
            .apply(delivery, |current, _| async move {
                let mut next = (*current).clone();
                match self.core.tenant(id).await {
                    Ok(tenant) => next.upsert(tenant),
                    Err(CoreError::NotFound) => next.remove(id),
                    Err(e) => return Err(e),
                }
                Ok(next)
            })
            .await?;
        Ok(())
    }

    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.registry.get().map(ConfigRegistry::get)
    }

    /// The tenant with `slug`, whatever its status.
    pub fn by_slug(&self, slug: &str) -> Option<TenantDoc> {
        let snapshot = self.snapshot()?;
        snapshot
            .by_id
            .values()
            .find(|t| t.slug == slug)
            .map(|t| snapshot.resolved(t))
    }

    /// The tenant `id`, whatever its status.
    pub fn by_id(&self, id: Uuid) -> Option<TenantDoc> {
        let snapshot = self.snapshot()?;
        snapshot.by_id.get(&id).map(|t| snapshot.resolved(t))
    }

    /// Every tenant of the registry, whatever its status (the gap sweep, spec 09b → Missed
    /// events).
    pub fn all(&self) -> Vec<TenantDoc> {
        self.snapshot()
            .map(|s| s.by_id.values().map(|t| s.resolved(t)).collect())
            .unwrap_or_default()
    }

    /// Every routable tenant (the claim-link sweep).
    pub fn routable(&self) -> Vec<TenantDoc> {
        self.snapshot()
            .map(|s| {
                s.by_id
                    .values()
                    .map(|t| s.resolved(t))
                    .filter(TenantDoc::is_routable)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_db::TenantId;
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery};

    use super::*;
    use crate::testing::StubCore;

    /// C22: not ready (no tenant answers) before the first load.
    #[tokio::test]
    async fn not_ready_before_first_load() {
        let core = Arc::new(StubCore::default());
        let tenant = core.add_tenant("acme");
        let tenants = Tenants::new(core.clone());
        assert!(!tenants.is_loaded());
        assert!(tenants.by_slug("acme").is_none());
        // An event before the load changes nothing (the load reads it).
        let delivery = config_delivery(
            TENANTS,
            Some(TenantId::from_uuid(tenant).unwrap()),
            tenant,
            ConfigChange::Updated,
        );
        tenants.apply(&delivery).await.unwrap();
        assert!(!tenants.is_loaded());
        tenants.load().await.unwrap();
        assert!(tenants.is_loaded());
        assert_eq!(tenants.by_slug("acme").unwrap().id, tenant);
    }

    /// Rule 3: core changes reach the registry only through a delivery.
    #[tokio::test]
    async fn mutates_only_in_the_config_changed_handler() {
        let core = Arc::new(StubCore::default());
        let tenant = core.add_tenant("acme");
        let tenants = Tenants::new(core.clone());
        tenants.load().await.unwrap();
        core.set_status(tenant, "SUSPENDED");
        assert!(tenants.by_id(tenant).unwrap().is_routable(), "no delivery yet");
        let delivery = config_delivery(
            TENANTS,
            Some(TenantId::from_uuid(tenant).unwrap()),
            tenant,
            ConfigChange::Updated,
        );
        tenants.apply(&delivery).await.unwrap();
        assert!(!tenants.by_id(tenant).unwrap().is_routable());
        let other = core.add_tenant("beta");
        assert!(tenants.by_id(other).is_none());
        tenants.apply(&reloaded_delivery()).await.unwrap();
        assert!(tenants.by_slug("beta").is_some());
    }

    /// Kn-dev spec p6/03 C5: a sandbox answers only while its parent does, read from this
    /// registry.
    #[tokio::test]
    async fn a_sandbox_follows_its_parent() {
        let core = Arc::new(StubCore::default());
        let parent = core.add_tenant("acme");
        let sandbox = core.add_tenant("acme--dev");
        core.set_parent(sandbox, parent);
        let tenants = Tenants::new(core.clone());
        tenants.load().await.unwrap();
        assert!(tenants.by_slug("acme--dev").unwrap().is_routable());
        core.set_status(parent, "SUSPENDED");
        let delivery = config_delivery(
            TENANTS,
            Some(TenantId::from_uuid(parent).unwrap()),
            parent,
            ConfigChange::Updated,
        );
        tenants.apply(&delivery).await.unwrap();
        assert!(!tenants.by_id(sandbox).unwrap().is_routable());
        assert!(tenants.routable().iter().all(|t| t.id != sandbox));
        // A document read on its own knows no parent: it fails closed.
        let alone = tenants.by_id(sandbox).unwrap().with_parent(None);
        assert!(!alone.is_routable());
    }
}
