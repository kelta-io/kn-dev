//! The tenant registry (spec p1/06 → Terms): every tenant row by id and by slug. The startup load
//! reads the `tenant` table in one `PlatformTx` labelled `tenant-registry` (a read of the tenant
//! list, X9); afterwards only a `kn.config.tenants.>` delivery changes it, re-reading that one row
//! (rule 3). A `reloaded` delivery re-reads every row.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use core_settings::TenantScopes;
use futures::future::BoxFuture;
use kn_db::{Db, DbError, PlatformTx, SchemaName, TenantId, TenantScope};
use kn_nats::config::{ConfigDelivery, ConfigRegistry};
use kn_service::TenantStatus;
use kn_settings::SettingsError;
use uuid::Uuid;

use crate::TENANTS;

/// The label of the registry's platform transactions.
pub const REGISTRY_TX: &str = "tenant-registry";

/// One tenant row, as the registry holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tenant {
    /// The tenant id.
    pub id: TenantId,
    /// The URL slug.
    pub slug: String,
    /// The display name.
    pub name: String,
    /// The tier code.
    pub edition: String,
    /// The lifecycle status.
    pub status: TenantStatus,
    /// The Postgres schema of its user collections (`t_` and the id's hex, C7).
    pub data_schema: SchemaName,
    /// When `status` last changed, on the database's clock (spec p1/09b X17).
    pub status_changed_at: jiff::Timestamp,
    /// A sandbox's parent and the parent's status when this row was read (kn-dev spec p6/03 C5);
    /// `None` for every other tenant. A parent's status change emits a `ConfigChanged` per sandbox,
    /// so the row is read again with it.
    pub parent: Option<ParentTenant>,
}

/// A sandbox's parent as the registry read it (kn-dev spec p6/03 C5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParentTenant {
    /// The parent tenant.
    pub id: TenantId,
    /// Its status; `None` when the row was not found.
    pub status: Option<TenantStatus>,
}

impl Tenant {
    /// The scope a tenant transaction of this tenant binds, whatever its status.
    pub fn scope(&self) -> TenantScope {
        TenantScope::new(self.id, self.data_schema.clone())
    }

    /// Whether it answers requests: `ACTIVE`, and for a sandbox its parent `ACTIVE` too
    /// ([`kn_service::tenancy::routable`], kn-dev spec p6/03 C5).
    pub fn is_routable(&self) -> bool {
        kn_service::tenancy::routable(self.status, self.parent_link())
    }

    /// The parent as [`kn_service::tenancy::routable`] reads it.
    pub fn parent_link(&self) -> kn_service::tenancy::Parent {
        use kn_service::tenancy::Parent;
        match self.parent {
            None => Parent::None,
            Some(ParentTenant {
                status: Some(status), ..
            }) => Parent::Present(status),
            Some(ParentTenant { status: None, .. }) => Parent::Missing,
        }
    }

    /// The parent's id, for a sandbox.
    pub fn parent_tenant_id(&self) -> Option<TenantId> {
        self.parent.map(|parent| parent.id)
    }
}

/// Why a tenant row could not be read.
#[derive(Debug, thiserror::Error)]
pub enum TenantReadError {
    /// The transaction or the query failed.
    #[error("tenant read: {0}")]
    Db(#[from] DbError),
    /// The query failed.
    #[error("tenant read: {0}")]
    Sql(#[from] sqlx::Error),
    /// A stored value that breaks the table's contract.
    #[error("tenant {id}: {problem}")]
    Row {
        /// The row.
        id: Uuid,
        /// What is wrong.
        problem: String,
    },
}

/// Every tenant row, in [`row`]'s column order.
const READ_ALL: &str = "SELECT t.id, t.slug, t.name, t.edition, t.status, t.data_schema, \
     (extract(epoch FROM t.status_changed_at) * 1000000)::bigint, t.parent_tenant_id, p.status \
     FROM tenant t LEFT JOIN tenant p ON p.id = t.parent_tenant_id ORDER BY t.slug";

/// One tenant row, in [`row`]'s column order.
const READ_ONE: &str = "SELECT t.id, t.slug, t.name, t.edition, t.status, t.data_schema, \
     (extract(epoch FROM t.status_changed_at) * 1000000)::bigint, t.parent_tenant_id, p.status \
     FROM tenant t LEFT JOIN tenant p ON p.id = t.parent_tenant_id WHERE t.id = $1";

/// One tenant row by slug, in [`row`]'s column order.
const READ_BY_SLUG: &str = "SELECT t.id, t.slug, t.name, t.edition, t.status, t.data_schema, \
     (extract(epoch FROM t.status_changed_at) * 1000000)::bigint, t.parent_tenant_id, p.status \
     FROM tenant t LEFT JOIN tenant p ON p.id = t.parent_tenant_id WHERE t.slug = $1";

/// The tenant row with `slug`, if there is one.
pub async fn read_by_slug(tx: &mut PlatformTx<'_>, slug: &str) -> Result<Option<Tenant>, TenantReadError> {
    let found: Option<Row> = sqlx::query_as(READ_BY_SLUG)
        .bind(slug)
        .fetch_optional(tx.conn())
        .await?;
    found.map(row).transpose()
}

/// One `tenant` row as [`READ_ALL`] selects it.
pub(crate) type Row = (
    Uuid,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<Uuid>,
    Option<String>,
);

/// A [`Row`] as a [`Tenant`].
pub(crate) fn row(row: Row) -> Result<Tenant, TenantReadError> {
    let (id, slug, name, edition, status, data_schema, changed, parent_id, parent_status) = row;
    let problem = |problem: String| TenantReadError::Row { id, problem };
    Ok(Tenant {
        id: TenantId::from_uuid(id).map_err(|e| problem(e.to_string()))?,
        slug,
        name,
        edition,
        status: status
            .parse()
            .map_err(|e: kn_service::UnknownTenantStatus| problem(e.to_string()))?,
        data_schema: SchemaName::parse(&data_schema).map_err(|e| problem(e.to_string()))?,
        status_changed_at: jiff::Timestamp::from_microsecond(changed).map_err(|e| problem(e.to_string()))?,
        parent: parent_id
            .map(|parent| -> Result<ParentTenant, TenantReadError> {
                Ok(ParentTenant {
                    id: TenantId::from_uuid(parent).map_err(|e| problem(e.to_string()))?,
                    status: parent_status
                        .as_deref()
                        .map(str::parse)
                        .transpose()
                        .map_err(|e: kn_service::UnknownTenantStatus| problem(e.to_string()))?,
                })
            })
            .transpose()?,
    })
}

/// Every tenant row, by slug.
pub async fn read_all(tx: &mut PlatformTx<'_>) -> Result<Vec<Tenant>, TenantReadError> {
    let rows: Vec<Row> = sqlx::query_as(READ_ALL).fetch_all(tx.conn()).await?;
    rows.into_iter().map(row).collect()
}

/// The tenant row `id`, if there is one.
pub async fn read_one(tx: &mut PlatformTx<'_>, id: TenantId) -> Result<Option<Tenant>, TenantReadError> {
    let found: Option<Row> = sqlx::query_as(READ_ONE)
        .bind(id.as_uuid())
        .fetch_optional(tx.conn())
        .await?;
    found.map(row).transpose()
}

/// A snapshot of the registry.
#[derive(Clone, Debug, Default)]
pub struct Tenants {
    by_id: BTreeMap<TenantId, Arc<Tenant>>,
    by_slug: BTreeMap<String, TenantId>,
}

impl Tenants {
    /// A snapshot of `tenants`.
    pub fn of(tenants: impl IntoIterator<Item = Tenant>) -> Self {
        let mut snapshot = Self::default();
        for tenant in tenants {
            snapshot.upsert(tenant);
        }
        snapshot
    }

    fn upsert(&mut self, tenant: Tenant) {
        if let Some(old) = self.by_id.get(&tenant.id) {
            self.by_slug.remove(&old.slug);
        }
        self.by_slug.insert(tenant.slug.clone(), tenant.id);
        self.by_id.insert(tenant.id, Arc::new(tenant));
    }

    fn remove(&mut self, id: TenantId) {
        if let Some(old) = self.by_id.remove(&id) {
            self.by_slug.remove(&old.slug);
        }
    }

    /// The tenant `id`, whatever its status.
    pub fn get(&self, id: TenantId) -> Option<&Arc<Tenant>> {
        self.by_id.get(&id)
    }

    /// The tenant with `slug`, whatever its status.
    pub fn by_slug(&self, slug: &str) -> Option<&Arc<Tenant>> {
        self.by_slug.get(slug).and_then(|id| self.by_id.get(id))
    }

    /// Every tenant, by slug.
    pub fn iter(&self) -> impl Iterator<Item = &Arc<Tenant>> {
        self.by_slug.values().filter_map(|id| self.by_id.get(id))
    }

    /// The routable tenants (`ACTIVE`), by slug.
    pub fn routable(&self) -> impl Iterator<Item = &Arc<Tenant>> {
        self.iter().filter(|t| t.is_routable())
    }

    /// How many tenants it holds.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

/// The tenant registry of one process. Clones share it.
#[derive(Clone)]
pub struct TenantRegistry {
    inner: Arc<Inner>,
}

struct Inner {
    db: Db,
    registry: OnceLock<ConfigRegistry<Tenants>>,
    init: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for TenantRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TenantRegistry")
            .field("loaded", &self.is_loaded())
            .finish_non_exhaustive()
    }
}

impl TenantRegistry {
    /// A registry over `db`, empty until [`TenantRegistry::load`].
    pub fn new(db: Db) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                registry: OnceLock::new(),
                init: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// The startup load. Subscribe the `tenants` handler first: an event that arrives during the
    /// load is applied after it. A second call does nothing.
    pub async fn load(&self) -> Result<(), TenantReadError> {
        let _init = self.inner.init.lock().await;
        if self.inner.registry.get().is_some() {
            return Ok(());
        }
        let tenants = self.read_all().await?;
        let _ = self.inner.registry.set(ConfigRegistry::new(Tenants::of(tenants)));
        Ok(())
    }

    /// Whether the startup load has succeeded.
    pub fn is_loaded(&self) -> bool {
        self.inner.registry.get().is_some()
    }

    /// The current snapshot (empty before the load).
    pub fn snapshot(&self) -> Arc<Tenants> {
        self.inner
            .registry
            .get()
            .map_or_else(|| Arc::new(Tenants::default()), ConfigRegistry::get)
    }

    /// The tenant `id`, whatever its status.
    pub fn get(&self, id: TenantId) -> Option<Arc<Tenant>> {
        self.snapshot().get(id).cloned()
    }

    /// The tenant with `slug`, whatever its status.
    pub fn by_slug(&self, slug: &str) -> Option<Arc<Tenant>> {
        self.snapshot().by_slug(slug).cloned()
    }

    /// The `ConfigChanged` handler of `tenants` (and of `reloaded`): re-reads the delivered
    /// tenant's row, or every row on `reloaded`. The only way the registry changes (rule 3).
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), TenantReadError> {
        let registry = match self.inner.registry.get() {
            Some(registry) => registry,
            None => {
                // A load may be running: let it finish, so this event is not lost under it.
                let _init = self.inner.init.lock().await;
                match self.inner.registry.get() {
                    Some(registry) => registry,
                    // Not loaded: the startup load will read the change.
                    None => return Ok(()),
                }
            }
        };
        if delivery.is_reloaded() {
            registry
                .apply(delivery, |_, _| async {
                    Ok::<_, TenantReadError>(Tenants::of(self.read_all().await?))
                })
                .await?;
            return Ok(());
        }
        if delivery.collection() != Some(TENANTS) {
            return Ok(());
        }
        let Some(id) = delivery.tenant().or_else(|| {
            delivery
                .changed()
                .and_then(|change| TenantId::from_uuid(change.record_id).ok())
        }) else {
            return Ok(());
        };
        registry
            .apply(delivery, |current, _| async move {
                let mut next = (*current).clone();
                match self.read_one(id).await? {
                    Some(tenant) => next.upsert(tenant),
                    None => next.remove(id),
                }
                Ok::<_, TenantReadError>(next)
            })
            .await?;
        Ok(())
    }

    async fn read_all(&self) -> Result<Vec<Tenant>, TenantReadError> {
        let mut tx = self.inner.db.begin_platform(REGISTRY_TX).await?;
        let tenants = read_all(&mut tx).await?;
        tx.commit().await?;
        Ok(tenants)
    }

    async fn read_one(&self, id: TenantId) -> Result<Option<Tenant>, TenantReadError> {
        let mut tx = self.inner.db.begin_platform(REGISTRY_TX).await?;
        let tenant = read_one(&mut tx, id).await?;
        tx.commit().await?;
        Ok(tenant)
    }
}

/// A tenant's scope never changes (its data schema is derived from its id, C7), so a tenant the
/// registry has not heard of yet (created on another pod a moment ago) is read from the table,
/// without changing the registry.
impl TenantScopes for TenantRegistry {
    fn status(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<(TenantScope, TenantStatus)>, SettingsError>> {
        Box::pin(async move {
            if let Some(found) = self.get(tenant) {
                return Ok(Some((found.scope(), found.status)));
            }
            self.read_one(tenant)
                .await
                .map(|found| found.map(|t| (t.scope(), t.status)))
                .map_err(SettingsError::source)
        })
    }

    fn scope(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<TenantScope>, SettingsError>> {
        Box::pin(async move {
            if let Some(found) = self.get(tenant) {
                return Ok(Some(found.scope()));
            }
            self.read_one(tenant)
                .await
                .map(|found| found.map(|t| t.scope()))
                .map_err(SettingsError::source)
        })
    }
}
