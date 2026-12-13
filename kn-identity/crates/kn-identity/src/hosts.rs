//! The custom-host registry (kn-dev spec p9/10 R19, R27–R29): every `ACTIVE` custom host, its
//! tenant and its host node, read from core's `GET /internal/custom-hosts`.
//!
//! It changes only in its `kn.config.custom-hosts.changed` handler ([`Hosts::apply`], rule 3): a
//! delivery names the domain whose holding changed (`recordId`), and the handler re-reads the
//! one host that domain holds (`filter[domain]`): an answer replaces that host's entry and drops
//! any other entry of the domain; no answer drops every entry of the domain. A `reloaded`
//! delivery reloads it whole. Until the first load succeeds, kn-identity is not ready, so a
//! custom host's redirect URI is never judged against an empty registry (R29).
//!
//! What it decides: a custom host is a redirect, post-logout and origin host only **of its own
//! tenant** ([`Hosts::node_of`] takes the issuer's tenant, R27, R28), and its node is the
//! authorization's `host_node` (R29). It never makes a host an issuer (C7) and never decides what
//! a signed-in caller may reach (R25).

use std::collections::HashMap;
use std::sync::Arc;

use kn_nats::config::{ConfigDelivery, ConfigRegistry};
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

use crate::core_client::{CoreApi, CoreError, CustomHost};

/// The platform resource of the custom-host events (`kn.config.custom-hosts.changed`).
pub const CUSTOM_HOSTS: &str = "custom-hosts";

/// The most pages one load reads: 500 hosts each.
const MAX_PAGES: usize = 10_000;

/// One snapshot of the registry, by host.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    by_host: HashMap<String, CustomHost>,
}

impl Snapshot {
    fn of(hosts: Vec<CustomHost>) -> Self {
        Self {
            by_host: hosts.into_iter().map(|h| (h.host.clone(), h)).collect(),
        }
    }

    /// The entries of `domain` replaced by `read` (the one host it now holds, if any).
    fn with_domain(&self, domain: Uuid, read: Option<CustomHost>) -> Self {
        let mut by_host = self.by_host.clone();
        by_host.retain(|_, entry| entry.domain_id != domain);
        if let Some(host) = read {
            by_host.insert(host.host.clone(), host);
        }
        Self { by_host }
    }
}

/// The registry.
#[derive(Clone)]
pub struct Hosts {
    core: Arc<dyn CoreApi>,
    registry: Arc<OnceCell<ConfigRegistry<Snapshot>>>,
    init: Arc<Mutex<()>>,
}

impl std::fmt::Debug for Hosts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hosts")
            .field("loaded", &self.is_loaded())
            .finish_non_exhaustive()
    }
}

/// `host` as the registry keys it: lower case, without a port or a trailing dot (as the edge
/// normalizes `Host`).
pub fn normalize(host: &str) -> String {
    let host = match host.rsplit_once(':') {
        Some((name, port)) if !name.contains(']') && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    host.trim_end_matches('.').to_ascii_lowercase()
}

impl Hosts {
    /// An empty, unloaded registry over `core`.
    pub fn new(core: Arc<dyn CoreApi>) -> Self {
        Self {
            core,
            registry: Arc::new(OnceCell::new()),
            init: Arc::new(Mutex::new(())),
        }
    }

    async fn read_all(&self) -> Result<Vec<CustomHost>, CoreError> {
        let mut hosts = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let page = self.core.custom_hosts(after.as_deref(), None).await?;
            hosts.extend(page.data);
            match page.next {
                // A cursor that does not move would loop: the answer is refused.
                Some(next) if after.as_deref() != Some(next.as_str()) => after = Some(next),
                Some(_) => return Err(CoreError::Unavailable("the custom-host cursor did not move".to_owned())),
                None => return Ok(hosts),
            }
        }
        Err(CoreError::Unavailable("too many custom-host pages".to_owned()))
    }

    /// The startup load (not a mutation: it builds the registry once).
    ///
    /// # Errors
    ///
    /// Core could not be read; the registry stays unloaded and kn-identity not ready.
    pub async fn load(&self) -> Result<(), CoreError> {
        let _init = self.init.lock().await;
        if self.registry.get().is_some() {
            return Ok(());
        }
        let hosts = self.read_all().await?;
        let _ = self.registry.set(ConfigRegistry::new(Snapshot::of(hosts)));
        Ok(())
    }

    /// Whether the first load succeeded.
    pub fn is_loaded(&self) -> bool {
        self.registry.get().is_some()
    }

    /// The `kn.config.custom-hosts.changed` handler: the only mutation.
    ///
    /// # Errors
    ///
    /// Core could not be read; the delivery is retried.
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
                    Ok::<_, CoreError>(Snapshot::of(self.read_all().await?))
                })
                .await?;
            return Ok(());
        }
        if delivery.collection() != Some(CUSTOM_HOSTS) {
            return Ok(());
        }
        let Some(domain) = delivery.changed().map(|c| c.record_id) else {
            return Ok(());
        };
        registry
            .apply(delivery, |current, _| async move {
                let page = self.core.custom_hosts(None, Some(domain)).await?;
                let read = page.data.into_iter().find(|h| h.domain_id == domain);
                Ok(current.with_domain(domain, read))
            })
            .await?;
        Ok(())
    }

    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.registry.get().map(ConfigRegistry::get)
    }

    /// The custom host `host` when **`tenant`** holds it (R27, R28): any other tenant's host, or
    /// a host not in the registry, is `None`.
    pub fn of_tenant(&self, tenant: Uuid, host: &str) -> Option<CustomHost> {
        let snapshot = self.snapshot()?;
        snapshot
            .by_host
            .get(&normalize(host))
            .filter(|entry| entry.tenant_id == tenant)
            .cloned()
    }

    /// The host node of `host` when `tenant` holds it (R29).
    pub fn node_of(&self, tenant: Uuid, host: &str) -> Option<Uuid> {
        self.of_tenant(tenant, host).map(|entry| entry.org_node_id)
    }

    /// `https://<host>` of every custom host `tenant` holds (R28): the tenant's extra origins.
    pub fn origins_of(&self, tenant: Uuid) -> Vec<String> {
        self.snapshot()
            .map(|s| {
                let mut origins: Vec<String> = s
                    .by_host
                    .values()
                    .filter(|entry| entry.tenant_id == tenant)
                    .map(|entry| format!("https://{}", entry.host))
                    .collect();
                origins.sort();
                origins
            })
            .unwrap_or_default()
    }

    /// Whether `origin` is `https://<host>` of a custom host `tenant` holds (R28).
    pub fn is_origin_of(&self, tenant: Uuid, origin: &str) -> bool {
        origin
            .strip_prefix("https://")
            .filter(|host| {
                !host.is_empty() && !host.contains(['/', ':', '?', '#', '@']) && *host == host.to_ascii_lowercase()
            })
            .is_some_and(|host| self.of_tenant(tenant, host).is_some())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery};

    use super::*;
    use crate::testing::StubCore;

    /// Rule 3: core's changes reach the registry only through a delivery, re-reading the one host
    /// the delivery's domain holds; a takeover replaces the entry, a release drops it.
    #[tokio::test]
    async fn changes_only_in_the_handler() {
        let core = Arc::new(StubCore::default());
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let (node_a, node_b) = (Uuid::now_v7(), Uuid::now_v7());
        let (domain_a, domain_b) = (Uuid::now_v7(), Uuid::now_v7());
        let hosts = Hosts::new(core.clone());
        hosts.load().await.unwrap();
        core.put_custom_host("portal.customer.example", a, domain_a, node_a);
        assert!(
            hosts.of_tenant(a, "portal.customer.example").is_none(),
            "no delivery yet"
        );
        hosts
            .apply(&config_delivery(CUSTOM_HOSTS, None, domain_a, ConfigChange::Created))
            .await
            .unwrap();
        assert_eq!(hosts.node_of(a, "PORTAL.customer.example."), Some(node_a));
        assert_eq!(
            hosts.node_of(b, "portal.customer.example"),
            None,
            "another tenant's host"
        );
        // Tenant B takes the host over: its domain's delivery replaces the entry.
        core.put_custom_host("portal.customer.example", b, domain_b, node_b);
        hosts
            .apply(&config_delivery(CUSTOM_HOSTS, None, domain_b, ConfigChange::Updated))
            .await
            .unwrap();
        assert_eq!(hosts.node_of(b, "portal.customer.example"), Some(node_b));
        assert_eq!(hosts.node_of(a, "portal.customer.example"), None);
        // The release: no host for the domain, so its entries go.
        core.remove_custom_host("portal.customer.example");
        hosts
            .apply(&config_delivery(CUSTOM_HOSTS, None, domain_b, ConfigChange::Deleted))
            .await
            .unwrap();
        assert!(hosts.of_tenant(b, "portal.customer.example").is_none());
        // `reloaded` reads everything.
        core.put_custom_host("shop.customer.example", a, domain_a, node_a);
        hosts.apply(&reloaded_delivery()).await.unwrap();
        assert_eq!(hosts.origins_of(a), vec!["https://shop.customer.example".to_owned()]);
        assert!(hosts.is_origin_of(a, "https://shop.customer.example"));
        assert!(!hosts.is_origin_of(b, "https://shop.customer.example"));
        assert!(!hosts.is_origin_of(a, "http://shop.customer.example"));
        assert!(!hosts.is_origin_of(a, "https://shop.customer.example:8443"));
    }

    /// The load follows the cursor to the last page.
    #[tokio::test]
    async fn the_load_reads_every_page() {
        let core = Arc::new(StubCore::default());
        let tenant = Uuid::now_v7();
        for n in 0..1_203 {
            core.put_custom_host(&format!("h{n:04}.customer.example"), tenant, Uuid::now_v7(), tenant);
        }
        let hosts = Hosts::new(core.clone());
        hosts.load().await.unwrap();
        assert_eq!(hosts.origins_of(tenant).len(), 1_203);
    }

    #[test]
    fn hosts_are_normalized_as_the_edge_does() {
        assert_eq!(normalize("Portal.Customer.Example."), "portal.customer.example");
        assert_eq!(normalize("portal.customer.example:443"), "portal.customer.example");
    }
}
