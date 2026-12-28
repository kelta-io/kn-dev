//! Core's own view of the connected apps (kn-dev spec p10/15 R13, R17): whether an app is active,
//! may open the realtime socket, and its per-minute budget. Filled and changed **only** in its
//! `ConfigChanged` handler on `connected-apps` (CLAUDE.md rule 3), by tenant; a pod that missed a
//! change refreshes through the broadcast, never by a read of its own.

use std::collections::HashMap;
use std::sync::Arc;

use core_authz::records::AppRealtime;
use core_events::{ConfigDelivery, ConfigDispatcher, ConfigRegistry};
use core_tenancy::TenantRegistry;
use kn_db::{Db, NodeBinding, TenantId, TenantScope};

/// The collection the handler follows.
pub const CONNECTED_APPS: &str = "connected-apps";

/// What core keeps of one app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// An inactive app is unknown: nothing it holds is admitted.
    pub active: bool,
    /// `realtime`: its token may open the socket (R11, R13).
    pub realtime: bool,
    /// `signsDocuments` on a first-party app: a person may review and sign in it (kn-dev spec
    /// p6/17 R18).
    pub signs_documents: bool,
    /// `rateLimitPerMinute`: the app's own budget (R16); `None` defers to the setting.
    pub rate_limit_per_minute: Option<u32>,
}

type TenantApps = HashMap<String, AppEntry>;
type Apps = HashMap<TenantId, Arc<TenantApps>>;

/// The registry.
#[derive(Clone)]
pub struct AppRegistry {
    apps: Arc<ConfigRegistry<Apps>>,
    db: Db,
    tenants: TenantRegistry,
}

impl std::fmt::Debug for AppRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppRegistry").finish_non_exhaustive()
    }
}

const ROWS: &str = "SELECT client_id, active, realtime, signs_documents AND first_party, rate_limit_per_minute \
                    FROM connected_app WHERE tenant_id = $1";

impl AppRegistry {
    /// Empty until the first delivery (the subscription's initial reload).
    pub fn new(db: Db, tenants: TenantRegistry) -> Self {
        Self {
            apps: Arc::new(ConfigRegistry::new(HashMap::new())),
            db,
            tenants,
        }
    }

    /// `tenant`'s app `client_id`, from memory.
    pub fn get(&self, tenant: TenantId, client_id: &str) -> Option<AppEntry> {
        self.apps.get().get(&tenant)?.get(client_id).copied()
    }

    async fn read(&self, scope: &TenantScope) -> Result<Arc<TenantApps>, kn_service::BoxError> {
        let mut tx = self
            .db
            .begin_tenant(scope, NodeBinding::root("kn-core:app_registry"))
            .await?;
        let rows: Vec<(String, bool, bool, bool, Option<i32>)> = sqlx::query_as(ROWS)
            .bind(tx.tenant().as_uuid())
            .fetch_all(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(Arc::new(
            rows.into_iter()
                .map(|(client, active, realtime, signs_documents, limit)| {
                    (
                        client,
                        AppEntry {
                            active,
                            realtime,
                            signs_documents,
                            rate_limit_per_minute: limit.and_then(|n| u32::try_from(n).ok()),
                        },
                    )
                })
                .collect(),
        ))
    }

    /// The handler: a change re-reads its tenant; a reload re-reads the tenant it names or all.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), kn_service::BoxError> {
        let reloaded = delivery.is_reloaded();
        let named = if reloaded {
            delivery.requested_reload().and_then(|reload| reload.tenant())
        } else {
            delivery.tenant()
        };
        self.apps
            .apply(delivery, |current, _| async move {
                let mut next: Apps = (*current).clone();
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

    /// Adds the handler to `dispatcher`.
    pub fn follow(&self, dispatcher: ConfigDispatcher) -> ConfigDispatcher {
        let registry = self.clone();
        dispatcher.on(CONNECTED_APPS, move |delivery| {
            let registry = registry.clone();
            async move { registry.apply(&delivery).await }
        })
    }
}

/// Whether a person may review and sign a form in the app (kn-dev spec p6/17 R18).
pub(crate) fn signs(entry: Option<AppEntry>) -> bool {
    entry.is_some_and(|app| app.active && app.signs_documents)
}

/// Whether an app's entry admits its token to the socket (R13).
fn admits(entry: Option<AppEntry>) -> bool {
    entry.is_some_and(|app| app.active && app.realtime)
}

impl AppRealtime for AppRegistry {
    fn admits(&self, tenant: TenantId, client_id: &str) -> bool {
        admits(self.get(tenant, client_id))
    }
}

/// Kn-dev spec p10/15 R17: the admission ledger reads an app's own budget from this registry.
impl crate::admission::ledger::AppBudgets for AppRegistry {
    fn rate_limit_per_minute(&self, tenant: uuid::Uuid, client_id: &str) -> Option<u32> {
        let tenant = TenantId::from_uuid(tenant).ok()?;
        self.get(tenant, client_id)?.rate_limit_per_minute
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p10/15 R13: only an active app with `realtime` is admitted; an inactive app, a
    /// non-realtime app and an unknown one are refused.
    #[test]
    fn admits_only_an_active_realtime_app() {
        let entry = |active, realtime| {
            Some(AppEntry {
                active,
                realtime,
                signs_documents: false,
                rate_limit_per_minute: None,
            })
        };
        assert!(admits(entry(true, true)));
        assert!(!admits(entry(false, true)));
        assert!(!admits(entry(true, false)));
        assert!(!admits(None));
    }

    /// Kn-dev spec p6/17 R18: a person signs only in an active app that says so.
    #[test]
    fn signs_only_in_an_active_signing_app() {
        let entry = |active, signs_documents| {
            Some(AppEntry {
                active,
                realtime: true,
                signs_documents,
                rate_limit_per_minute: None,
            })
        };
        assert!(signs(entry(true, true)));
        assert!(!signs(entry(false, true)));
        assert!(!signs(entry(true, false)));
        assert!(!signs(None));
    }
}
