//! The inbound registry (kn-dev spec p10/16 R21 b): the enabled connectors that take inbound
//! messages, by tenant and name. Filled and changed **only** in its `ConfigChanged` handler on
//! `connectors` (rule 3); an unknown, disabled or foreign name reads no database and answers as a
//! bad signature does.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use core_events::{ConfigDelivery, ConfigRegistry};
use core_tenancy::TenantRegistry;
use core_vault::capabilities::Scheme;
use kn_db::{Db, NodeBinding, TenantId, TenantScope};
use serde_json::Value;

/// An enabled, inbound-capable connector, as the receiver needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The `connector-webhook-secret` credential's name.
    pub secret: String,
    /// The scheme of `signature-schemes`.
    pub scheme: Scheme,
    /// The header holding the signature.
    pub signature_header: String,
    /// The header holding the timestamp, when the scheme has one.
    pub timestamp_header: Option<String>,
    /// The clock tolerance, seconds.
    pub tolerance: u64,
}

/// One tenant's inbound connectors, by name.
pub type TenantEntries = BTreeMap<String, Entry>;
type Entries = HashMap<TenantId, Arc<TenantEntries>>;

/// The registry.
#[derive(Clone)]
pub struct Registry {
    entries: Arc<ConfigRegistry<Entries>>,
    db: Db,
    tenants: TenantRegistry,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry").finish_non_exhaustive()
    }
}

async fn read_entries(tx: &mut kn_db::TenantTx<'_>) -> Result<TenantEntries, sqlx::Error> {
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "SELECT name, inbound FROM connector WHERE tenant_id = $1 AND enabled AND (inbound->>'enabled')::boolean",
    )
    .bind(tx.tenant().as_uuid())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(name, inbound)| {
            let text = |key: &str| inbound.get(key).and_then(Value::as_str).map(str::to_owned);
            Some((
                name,
                Entry {
                    secret: text("secret")?,
                    scheme: Scheme::parse(&text("scheme")?)?,
                    signature_header: text("signatureHeader")?,
                    timestamp_header: text("timestampHeader"),
                    tolerance: inbound.get("toleranceSeconds").and_then(Value::as_u64).unwrap_or(300),
                },
            ))
        })
        .collect())
}

impl Registry {
    /// Empty until the first delivery (the subscription's initial reload).
    pub fn new(db: Db, tenants: TenantRegistry) -> Self {
        Self {
            entries: Arc::new(ConfigRegistry::new(HashMap::new())),
            db,
            tenants,
        }
    }

    /// `tenant`'s connector `name`, from memory.
    pub fn get(&self, tenant: TenantId, name: &str) -> Option<Entry> {
        self.entries.get().get(&tenant)?.get(name).cloned()
    }

    async fn read(&self, scope: &TenantScope) -> Result<Arc<TenantEntries>, kn_service::BoxError> {
        let mut tx = self
            .db
            .begin_tenant(scope, NodeBinding::root("kn-core:connectors/registry"))
            .await?;
        let entries = read_entries(&mut tx).await?;
        tx.commit().await?;
        Ok(Arc::new(entries))
    }

    /// The handler: a change re-reads its tenant; a reload re-reads the tenant it names or all.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), kn_service::BoxError> {
        let reloaded = delivery.is_reloaded();
        let named = if reloaded {
            delivery.requested_reload().and_then(|reload| reload.tenant())
        } else {
            delivery.tenant()
        };
        self.entries
            .apply(delivery, |current, _| async move {
                let mut next: Entries = (*current).clone();
                match named {
                    Some(id) => match self.tenants.get(id) {
                        Some(tenant) => {
                            next.insert(id, self.read(&tenant.scope()).await?);
                        }
                        None => {
                            next.remove(&id);
                        }
                    },
                    None if reloaded => {
                        next.clear();
                        for tenant in self.tenants.snapshot().iter() {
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
}
