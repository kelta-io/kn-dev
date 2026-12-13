//! The custom-host registry (kn-dev spec p9/10 R19, R20).
//!
//! The edge loads core's `GET /internal/custom-hosts` (every host, in cursor pages) in a startup
//! task, and the edge is not ready before that load completes. After it, the registry changes only
//! in the `ConfigChanged` handler of the `custom-hosts` collection (rule 3): a delivery names the
//! domain whose holding changed, the handler reads `GET /internal/custom-hosts?filter[domain]=D`,
//! then upserts the one host that comes back and drops every other entry of that domain, or drops
//! every entry of the domain when none comes back. `reloaded` reloads everything. Every read is
//! bounded by `edge.custom-hosts.read-timeout-ms` (rule 8); a failed read returns the error, so the
//! dispatcher redelivers `reloaded`.
//!
//! A host in the registry is a custom host: its tenant comes from the registry, never from the
//! path. Every other host is a platform host.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use kn_config::Live;
use kn_nats::config::ConfigDelivery;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::clients::{CallError, CoreApi};

/// The `ConfigChanged` collection of the custom-host registry (`kn.config.custom-hosts.changed`).
pub const CUSTOM_HOSTS: &str = "custom-hosts";

/// The largest page of `GET /internal/custom-hosts` (the internal contract's page size).
pub const PAGE_SIZE: u32 = 500;

/// One host of core's `custom_host` table, as `GET /internal/custom-hosts` serves it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomHost {
    /// The host: an ASCII A-label name, lower case, no port.
    pub host: String,
    /// The tenant that holds it.
    pub tenant_id: Uuid,
    /// The domain row of that tenant that holds it.
    pub domain_id: Uuid,
    /// The org node the host serves (the assertion's `hnid`, kn-dev spec p9/10 R23).
    pub org_node_id: Uuid,
    /// Grows at each change of holder; a certificate belongs to one generation.
    pub generation: i64,
}

/// One page of `GET /internal/custom-hosts`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CustomHostPage {
    /// The hosts, ordered by host.
    pub data: Vec<CustomHost>,
    /// The host to pass as `page[after]` for the next page; `None` on the last.
    pub next: Option<String>,
}

/// The registry's contents.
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

    /// The custom host `host` (normalized), if it is one.
    pub fn get(&self, host: &str) -> Option<&CustomHost> {
        self.by_host.get(host)
    }

    /// The number of hosts.
    pub fn len(&self) -> usize {
        self.by_host.len()
    }

    /// `true` with no host.
    pub fn is_empty(&self) -> bool {
        self.by_host.is_empty()
    }

    /// Every host name, sorted.
    pub fn hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self.by_host.keys().cloned().collect();
        hosts.sort();
        hosts
    }
}

/// What a handler run changed: the hosts it touched, or everything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Touched {
    /// These hosts were added, changed or dropped.
    Hosts(Vec<String>),
    /// The whole registry was reloaded.
    All,
}

/// The custom-host registry.
#[derive(Clone)]
pub struct HostRegistry {
    core: Arc<dyn CoreApi>,
    timeout: Live<Duration>,
    current: Arc<ArcSwapOption<Snapshot>>,
    apply: Arc<tokio::sync::Mutex<()>>,
}

impl std::fmt::Debug for HostRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostRegistry")
            .field("hosts", &self.current.load().as_ref().map(|s| s.len()))
            .finish_non_exhaustive()
    }
}

impl HostRegistry {
    /// An empty, unloaded registry over `core`; `timeout` bounds each read
    /// (`edge.custom-hosts.read-timeout-ms`).
    pub fn new(core: Arc<dyn CoreApi>, timeout: Live<Duration>) -> Self {
        Self {
            core,
            timeout,
            current: Arc::new(ArcSwapOption::empty()),
            apply: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// One read under `edge.custom-hosts.read-timeout-ms`.
    async fn bounded<T>(&self, what: &str, read: impl Future<Output = Result<T, CallError>>) -> Result<T, CallError> {
        let timeout = self.timeout.get();
        tokio::time::timeout(timeout, read).await.unwrap_or_else(|_| {
            Err(CallError::Unavailable(format!(
                "{what}: no answer within {} ms",
                timeout.as_millis()
            )))
        })
    }

    /// Every host, page by page.
    async fn read_all(&self) -> Result<Vec<CustomHost>, CallError> {
        let mut hosts = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = self
                .bounded(
                    "custom-hosts",
                    self.core.custom_hosts(after.as_deref(), PAGE_SIZE, None),
                )
                .await?;
            hosts.extend(page.data);
            match page.next {
                // A cursor that does not move on would loop forever.
                Some(next) if after.as_deref().is_none_or(|a| next.as_str() > a) => after = Some(next),
                Some(_) => {
                    return Err(CallError::Unavailable(
                        "custom-hosts: the cursor did not advance".into(),
                    ));
                }
                None => return Ok(hosts),
            }
        }
    }

    /// The startup load. It builds the registry once; a second call does nothing, so it never
    /// overwrites what a handler applied.
    pub async fn load(&self) -> Result<(), CallError> {
        let _apply = self.apply.lock().await;
        if self.current.load().is_some() {
            return Ok(());
        }
        let hosts = self.read_all().await?;
        self.current.store(Some(Arc::new(Snapshot::of(hosts))));
        Ok(())
    }

    /// Whether the first load completed (the edge is not ready before it).
    pub fn is_loaded(&self) -> bool {
        self.current.load().is_some()
    }

    /// The `custom-hosts` handler: the only mutation after the load. It answers what changed, so
    /// the TLS listener drops those hosts' certificates.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<Touched, CallError> {
        let _apply = self.apply.lock().await;
        let Some(current) = self.current.load_full() else {
            // Not loaded: the startup load reads the change.
            return Ok(Touched::Hosts(Vec::new()));
        };
        if delivery.is_reloaded() {
            let hosts = self.read_all().await?;
            self.current.store(Some(Arc::new(Snapshot::of(hosts))));
            return Ok(Touched::All);
        }
        let Some(changed) = delivery.changed().filter(|c| c.collection == CUSTOM_HOSTS) else {
            return Ok(Touched::Hosts(Vec::new()));
        };
        let domain = changed.record_id;
        let page = self
            .bounded("custom-hosts", self.core.custom_hosts(None, PAGE_SIZE, Some(domain)))
            .await?;
        let mut next = (*current).clone();
        let mut touched: Vec<String> = next
            .by_host
            .values()
            .filter(|h| h.domain_id == domain)
            .map(|h| h.host.clone())
            .collect();
        next.by_host.retain(|_, h| h.domain_id != domain);
        // A domain holds at most one host; core answers 0 or 1.
        for host in page.data.into_iter().filter(|h| h.domain_id == domain).take(1) {
            touched.push(host.host.clone());
            next.by_host.insert(host.host.clone(), host);
        }
        touched.sort();
        touched.dedup();
        self.current.store(Some(Arc::new(next)));
        Ok(Touched::Hosts(touched))
    }

    /// The custom host `host` (normalized), if it is one. `None` before the load.
    pub fn get(&self, host: &str) -> Option<CustomHost> {
        self.current.load().as_ref().and_then(|s| s.get(host).cloned())
    }

    /// The current snapshot (`None` before the first load).
    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.current.load_full()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery};

    use super::*;
    use crate::testing::FakeCore;

    fn registry(core: &Arc<FakeCore>) -> HostRegistry {
        HostRegistry::new(core.clone(), Duration::from_millis(5000).into())
    }

    fn delivery(domain: Uuid) -> ConfigDelivery {
        config_delivery(CUSTOM_HOSTS, None, domain, ConfigChange::Updated)
    }

    /// R19, rule 3: after the load, a change of core's table reaches the registry only through
    /// the handler; a delivery re-reads one domain, `reloaded` re-reads everything, and a second
    /// load never overwrites what a handler applied.
    #[tokio::test]
    async fn changes_only_in_the_handler() {
        let core = Arc::new(FakeCore::default());
        let tenant = Uuid::now_v7();
        let first = core.add_custom_host("app.example.test", tenant);
        // More than one page: the load follows the cursor.
        for n in 0..(PAGE_SIZE + 3) {
            core.add_custom_host(&format!("h{n:04}.example.test"), tenant);
        }
        let hosts = registry(&core);
        assert!(hosts.get("app.example.test").is_none());
        hosts.load().await.unwrap();
        assert_eq!(hosts.snapshot().unwrap().len(), PAGE_SIZE as usize + 4);
        assert_eq!(hosts.get("app.example.test").unwrap().domain_id, first.domain_id);

        // Core's table changes: nothing moves until a delivery.
        let second = core.add_custom_host("portal.example.test", tenant);
        core.remove_custom_host("app.example.test");
        hosts.load().await.unwrap();
        assert!(hosts.get("portal.example.test").is_none());
        assert!(hosts.get("app.example.test").is_some());

        // The new holder's domain: upserted.
        let touched = hosts.apply(&delivery(second.domain_id)).await.unwrap();
        assert_eq!(touched, Touched::Hosts(vec!["portal.example.test".into()]));
        assert!(hosts.get("portal.example.test").is_some());
        // The released domain: dropped.
        let touched = hosts.apply(&delivery(first.domain_id)).await.unwrap();
        assert_eq!(touched, Touched::Hosts(vec!["app.example.test".into()]));
        assert!(hosts.get("app.example.test").is_none());

        // A domain that moved to another host: the old entry goes, the new one comes.
        core.move_custom_host(&second, "moved.example.test");
        let touched = hosts.apply(&delivery(second.domain_id)).await.unwrap();
        assert_eq!(
            touched,
            Touched::Hosts(vec!["moved.example.test".into(), "portal.example.test".into()])
        );
        assert!(hosts.get("portal.example.test").is_none());
        assert_eq!(hosts.get("moved.example.test").unwrap().domain_id, second.domain_id);

        // Another collection changes nothing.
        let other = config_delivery("tenants", None, second.domain_id, ConfigChange::Updated);
        assert_eq!(hosts.apply(&other).await.unwrap(), Touched::Hosts(Vec::new()));

        // `reloaded` reads everything again.
        core.add_custom_host("late.example.test", tenant);
        assert_eq!(hosts.apply(&reloaded_delivery()).await.unwrap(), Touched::All);
        assert!(hosts.get("late.example.test").is_some());

        // A failed read keeps the registry and returns the error (the dispatcher redelivers).
        core.fail_endpoint("custom-hosts", true);
        assert!(hosts.apply(&delivery(second.domain_id)).await.is_err());
        assert!(hosts.get("moved.example.test").is_some());
    }

    /// R19: the edge is not ready before the first load completes; a failed load leaves it
    /// unloaded, so the startup task retries.
    #[tokio::test]
    async fn not_ready_before_the_first_load() {
        let core = Arc::new(FakeCore::default());
        core.add_custom_host("app.example.test", Uuid::now_v7());
        let hosts = registry(&core);
        assert!(!hosts.is_loaded());
        // A delivery before the load changes nothing: the load reads it.
        assert_eq!(
            hosts.apply(&reloaded_delivery()).await.unwrap(),
            Touched::Hosts(Vec::new())
        );
        assert!(!hosts.is_loaded());
        core.fail_endpoint("custom-hosts", true);
        assert!(hosts.load().await.is_err());
        assert!(!hosts.is_loaded());
        core.fail_endpoint("custom-hosts", false);
        hosts.load().await.unwrap();
        assert!(hosts.is_loaded());

        // The edge answers 503 until then.
        let builder = crate::testing::EdgeBuilder::new();
        let edge = builder.build_loaded_without_hosts().await;
        let decision = edge
            .decide(
                &crate::testing::head("GET", "/acme/api/users", &[]),
                crate::pipeline::Phase::Ready,
            )
            .await;
        let crate::pipeline::Decision::Reply(reply) = decision else {
            panic!("{decision:?}");
        };
        assert_eq!(reply.status, http::StatusCode::SERVICE_UNAVAILABLE);
    }

    /// R19, rule 8: each read is bounded by `edge.custom-hosts.read-timeout-ms`.
    #[tokio::test(start_paused = true)]
    async fn reads_are_bounded() {
        let core = Arc::new(FakeCore::default());
        core.add_custom_host("app.example.test", Uuid::now_v7());
        core.delay_custom_hosts(Duration::from_secs(3600));
        let hosts = HostRegistry::new(core.clone(), Duration::from_millis(250).into());
        let started = tokio::time::Instant::now();
        let error = hosts.load().await.unwrap_err();
        assert!(
            matches!(error, CallError::Unavailable(ref m) if m.contains("250 ms")),
            "{error}"
        );
        assert_eq!(started.elapsed(), Duration::from_millis(250));
        assert!(!hosts.is_loaded());

        core.delay_custom_hosts(Duration::ZERO);
        hosts.load().await.unwrap();
        core.delay_custom_hosts(Duration::from_secs(3600));
        let started = tokio::time::Instant::now();
        assert!(hosts.apply(&reloaded_delivery()).await.is_err());
        assert_eq!(started.elapsed(), Duration::from_millis(250));
        assert!(hosts.get("app.example.test").is_some());
    }
}
