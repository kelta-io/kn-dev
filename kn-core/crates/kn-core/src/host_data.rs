//! The reference data a tenant's formulas read (kn-dev spec p10/05 R2, R26): the lookup tables,
//! derived from the user-collection registry, and the decision tables, held in a registry filled
//! and changed only in its `ConfigChanged` handler on `decision-tables` (CLAUDE.md rule 3).
//!
//! A pod serves a request from what it holds; a pod that missed a change refreshes through the
//! broadcast, never by a read of its own.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use core_catalogs::money::CurrencyTable;
use core_events::{ConfigDelivery, ConfigDispatcher, ConfigRegistry};
use core_metadata::decisions::{self, DECISION_TABLES, DecisionTables};
use core_metadata::lookups::{HostData, HostSource, LookupLimits, LookupTables};
use core_metadata::related::{Definitions, Related, RelatedLimits};
use core_model::SystemCollectionRegistry;
use core_storage::UserCollections;
use core_tenancy::TenantRegistry;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, TenantId, TenantScope};
use kn_settings::Settings;

type Tables = HashMap<TenantId, Arc<DecisionTables>>;

/// The host data of every tenant: lookups from the collections, decisions from their registry.
#[derive(Clone)]
pub struct HostRegistry {
    inner: Arc<Inner>,
}

struct Inner {
    decisions: ConfigRegistry<Tables>,
    db: Db,
    tenants: TenantRegistry,
    settings: Settings,
    system: Arc<SystemCollectionRegistry>,
    users: OnceLock<UserCollections>,
    /// The lookup tables last derived, with the identity of the collection snapshot they came from.
    lookups: Mutex<HashMap<TenantId, (usize, Arc<LookupTables>)>>,
    /// The collections a formula's path reaches (kn-dev spec p8/40), by the same identity.
    definitions: Mutex<HashMap<TenantId, (usize, Arc<Definitions>)>>,
}

impl std::fmt::Debug for HostRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostRegistry").finish_non_exhaustive()
    }
}

impl HostRegistry {
    /// Empty until the first delivery (the subscription's initial reload).
    pub fn new(db: Db, tenants: TenantRegistry, settings: Settings, system: Arc<SystemCollectionRegistry>) -> Self {
        Self {
            inner: Arc::new(Inner {
                decisions: ConfigRegistry::new(HashMap::new()),
                db,
                tenants,
                settings,
                system,
                users: OnceLock::new(),
                lookups: Mutex::new(HashMap::new()),
                definitions: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Binds the user-collection registry the lookup tables derive from (once, in `main()`).
    pub fn bind_users(&self, users: UserCollections) {
        let _ = self.inner.users.set(users);
    }

    /// The tenant's lookup tables as the collection registry holds its collections now.
    fn lookups(&self, tenant: TenantId) -> Arc<LookupTables> {
        let Some(users) = self.inner.users.get() else {
            return Arc::new(LookupTables::default());
        };
        let snapshot = users.snapshot();
        let identity = Arc::as_ptr(&snapshot) as usize;
        let mut memo = self.inner.lookups.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((seen, tables)) = memo.get(&tenant)
            && *seen == identity
        {
            return tables.clone();
        }
        let resolved: Vec<core_model::Collection> = snapshot
            .of(tenant)
            .filter(|user| user.active)
            .filter(|user| !user.range_keys.is_empty() || !user.unique_constraints.is_empty())
            .filter_map(|user| user.resolve(&self.inner.system).ok())
            .collect();
        let system = self
            .inner
            .system
            .collections()
            .iter()
            .filter(|c| !c.range_keys.is_empty() || !c.unique_keys.is_empty());
        let tables = Arc::new(LookupTables::of(system.chain(resolved.iter())));
        memo.insert(tenant, (identity, tables.clone()));
        tables
    }

    /// The tenant's collections as the collection registry holds them now, for formula paths.
    fn definitions(&self, tenant: TenantId) -> Option<Arc<Definitions>> {
        let snapshot = self.inner.users.get()?.snapshot();
        let identity = Arc::as_ptr(&snapshot) as usize;
        let mut memo = self.inner.definitions.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((seen, definitions)) = memo.get(&tenant)
            && *seen == identity
        {
            return Some(definitions.clone());
        }
        let definitions = Arc::new(Definitions::new(
            snapshot.of(tenant).cloned(),
            self.inner.system.clone(),
        ));
        memo.insert(tenant, (identity, definitions.clone()));
        Some(definitions)
    }

    async fn read(&self, scope: &TenantScope) -> Result<Arc<DecisionTables>, kn_service::BoxError> {
        let view = self.inner.settings.tenant(scope.id()).await?;
        let limits = decisions::limits_of(&view);
        let mut tx = self
            .inner
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:decision-tables"))
            .await?;
        let loaded = decisions::load_all(&mut tx, &limits, CurrencyTable::current()).await?;
        tx.commit().await?;
        Ok(Arc::new(DecisionTables::new(loaded)))
    }

    /// The handler: a change on `decision-tables` re-reads its tenant; a reload re-reads the tenant
    /// it names, or every tenant (rule 3: the only place the tables change).
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), kn_service::BoxError> {
        let reloaded = delivery.is_reloaded();
        let named = if reloaded {
            delivery.requested_reload().and_then(|reload| reload.tenant())
        } else {
            delivery.tenant()
        };
        self.inner
            .decisions
            .apply(delivery, |current, _| async move {
                let mut next: Tables = (*current).clone();
                match named {
                    Some(id) => match self.inner.tenants.get(id) {
                        Some(tenant) => {
                            next.insert(id, self.read(&tenant.scope()).await?);
                        }
                        None => {
                            next.remove(&id);
                        }
                    },
                    None if reloaded => {
                        next.clear();
                        for tenant in self.inner.tenants.snapshot().iter() {
                            next.insert(tenant.id, self.read(&tenant.scope()).await?);
                        }
                    }
                    None => {}
                }
                Ok::<_, kn_service::BoxError>(next)
            })
            .await?;
        Ok(())
    }

    /// Adds the handler to `dispatcher`.
    pub fn follow(&self, dispatcher: ConfigDispatcher) -> ConfigDispatcher {
        let registry = self.clone();
        dispatcher.on(DECISION_TABLES, move |delivery| {
            let registry = registry.clone();
            async move { registry.apply(&delivery).await }
        })
    }

    /// The tenant's decision tables, from memory.
    pub fn decisions(&self, tenant: TenantId) -> Arc<DecisionTables> {
        self.inner.decisions.get().get(&tenant).cloned().unwrap_or_default()
    }
}

impl HostSource for HostRegistry {
    fn data(&self, tenant: TenantId) -> BoxFuture<'_, HostData> {
        async move {
            let (limits, related_limits) = match self.inner.settings.tenant(tenant).await {
                Ok(view) => (LookupLimits::of(&view), RelatedLimits::of(&view)),
                Err(_) => (LookupLimits::default(), RelatedLimits::default()),
            };
            HostData {
                lookups: self.lookups(tenant),
                decisions: self.decisions(tenant),
                limits,
                calendars: Some(Arc::new(core_calendars::formula::FormulaCalendars::new(
                    self.inner.settings.clone(),
                ))),
                related: self.definitions(tenant).map(|definitions| Related::stored(definitions)),
                related_limits,
            }
        }
        .boxed()
    }
}
