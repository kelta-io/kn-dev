//! Tenant resolution (spec p1/10 → Tenant resolution; pipeline step 6). The slug is the segment
//! after the base when it matches `^[a-z][a-z0-9-]{1,61}[a-z0-9]$` (spec 06 R2). The registry is
//! spec 06's: loaded from `GET /internal/tenants` at startup, updated from
//! `GET /internal/tenants/{id}` on a `kn.config.tenants.>` delivery, reloaded whole on `reloaded`.
//! It changes only in that handler (rule 3). A slug that is unknown or whose tenant is not
//! `ACTIVE` answers `404 TENANT_NOT_FOUND` before any credential is read.

use std::collections::HashMap;
use std::sync::Arc;

use arc_swap::ArcSwapOption;
use jiff::Timestamp;
use kn_nats::config::ConfigDelivery;
use kn_service::TenantStatus;
use kn_service::tenancy::Parent;
use serde::Deserialize;
use uuid::Uuid;

use crate::clients::{CallError, CoreApi};

/// The config collection of tenants.
pub const TENANTS: &str = "tenants";

/// A tenant of `/internal/tenants`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TenantDoc {
    /// The tenant id.
    pub id: Uuid,
    /// Its slug.
    pub slug: String,
    /// `PROVISIONING`, `ACTIVE`, `SUSPENDED`, `DECOMMISSIONED`.
    pub status: String,
    /// When `status` last changed (spec 09b X17): access tokens issued before it are refused.
    pub status_changed_at: Timestamp,
    /// The parent of a sandbox (kn-dev spec p6/03), `None` for every other tenant.
    #[serde(default)]
    pub parent_tenant_id: Option<Uuid>,
}

impl TenantDoc {
    /// Whether its own status answers requests (`TenantStatus::is_routable`; an unknown status
    /// is not). A sandbox also needs its parent: [`Snapshot::routable`].
    pub fn is_routable(&self) -> bool {
        status_of(&self.status).is_some_and(TenantStatus::is_routable)
    }
}

fn status_of(text: &str) -> Option<TenantStatus> {
    TenantStatus::ALL.into_iter().find(|s| s.as_str() == text)
}

/// The body of `GET /internal/tenants`.
#[derive(Clone, Debug, Deserialize)]
pub struct TenantList {
    /// Every tenant.
    pub tenants: Vec<TenantDoc>,
}

/// `true` when `segment` is slug-shaped (spec 06 R2).
pub fn is_slug(segment: &str) -> bool {
    let b = segment.as_bytes();
    (3..=63).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[1..b.len() - 1]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && (b[b.len() - 1].is_ascii_lowercase() || b[b.len() - 1].is_ascii_digit())
}

/// One snapshot of the registry.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    by_id: HashMap<Uuid, TenantDoc>,
    by_slug: HashMap<String, Uuid>,
}

impl Snapshot {
    fn of(tenants: Vec<TenantDoc>) -> Self {
        let mut snapshot = Self::default();
        for tenant in tenants {
            snapshot.upsert(tenant);
        }
        snapshot
    }

    fn upsert(&mut self, tenant: TenantDoc) {
        if let Some(old) = self.by_id.get(&tenant.id) {
            self.by_slug.remove(&old.slug);
        }
        self.by_slug.insert(tenant.slug.clone(), tenant.id);
        self.by_id.insert(tenant.id, tenant);
    }

    fn remove(&mut self, id: Uuid) {
        if let Some(old) = self.by_id.remove(&id) {
            self.by_slug.remove(&old.slug);
        }
    }

    /// The tenant with `id`, whatever its status (a custom host names its tenant by id, kn-dev
    /// spec p9/10 R20).
    pub fn by_id(&self, id: Uuid) -> Option<&TenantDoc> {
        self.by_id.get(&id)
    }

    /// The tenant with `slug`, whatever its status.
    pub fn by_slug(&self, slug: &str) -> Option<&TenantDoc> {
        self.by_slug.get(slug).and_then(|id| self.by_id.get(id))
    }

    /// Whether `tenant` answers requests: kn-sdk-rust's one rule (kn-dev spec p6/03 C5), its own
    /// status and, for a sandbox, its parent's in this snapshot.
    pub fn routable(&self, tenant: &TenantDoc) -> bool {
        let Some(status) = status_of(&tenant.status) else {
            return false;
        };
        let parent = match tenant.parent_tenant_id {
            None => Parent::None,
            Some(id) => match self.by_id.get(&id) {
                Some(parent) => status_of(&parent.status).map_or(Parent::Missing, Parent::Present),
                None => Parent::Missing,
            },
        };
        kn_service::tenancy::routable(status, parent)
    }

    /// Every tenant.
    pub fn all(&self) -> impl Iterator<Item = &TenantDoc> {
        self.by_id.values()
    }
}

/// What [`Tenants::learn`] found out about a slug.
#[derive(Debug, Clone, PartialEq)]
pub enum Learned {
    /// Core knows the slug and the tenant is routable.
    Found(TenantDoc),
    /// Core answered: no such slug, or a tenant that is not routable (`404 TENANT_NOT_FOUND`).
    NotFound,
    /// No answer: core failed or timed out, or the registry is not loaded
    /// (`503` with `Retry-After: 1`, never a `404`).
    Unavailable,
}

/// The tenant registry.
#[derive(Clone)]
pub struct Tenants {
    core: Arc<dyn CoreApi>,
    current: Arc<ArcSwapOption<Snapshot>>,
    apply: Arc<tokio::sync::Mutex<()>>,
    /// Slugs core answered unknown, and when ([`Self::learn`]).
    unknown: Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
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
            current: Arc::new(ArcSwapOption::empty()),
            apply: Arc::new(tokio::sync::Mutex::new(())),
            unknown: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    /// The startup load (startup task 3). It builds the registry once; a second call does
    /// nothing, so it never overwrites what a handler applied.
    pub async fn load(&self) -> Result<(), CallError> {
        let _apply = self.apply.lock().await;
        if self.current.load().is_some() {
            return Ok(());
        }
        let tenants = self.core.tenants().await?;
        self.current.store(Some(Arc::new(Snapshot::of(tenants))));
        Ok(())
    }

    /// Whether the first load succeeded.
    pub fn is_loaded(&self) -> bool {
        self.current.load().is_some()
    }

    /// The `kn.config.tenants.>` handler: the only mutation after the load. A failed fetch
    /// returns the error, so the dispatcher redelivers `reloaded` (finding 19).
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), CallError> {
        let _apply = self.apply.lock().await;
        let Some(current) = self.current.load_full() else {
            // Not loaded: the startup load reads the change.
            return Ok(());
        };
        if delivery.is_reloaded() {
            let tenants = self.core.tenants().await?;
            self.current.store(Some(Arc::new(Snapshot::of(tenants))));
            return Ok(());
        }
        if delivery.collection() != Some(TENANTS) {
            return Ok(());
        }
        // Tenant lifecycle writes are platform-scoped: the record identity is the
        // tenant being changed. Legacy tenant-scoped deliveries retain their binding.
        let Some(id) = delivery
            .tenant()
            .map(|t| t.as_uuid())
            .or_else(|| delivery.changed().map(|change| change.record_id))
        else {
            return Ok(());
        };
        let mut next = (*current).clone();
        match self.core.tenant(id).await {
            Ok(tenant) => next.upsert(tenant),
            Err(CallError::NotFound) => next.remove(id),
            Err(e) => return Err(e),
        }
        self.current.store(Some(Arc::new(next)));
        Ok(())
    }

    /// Spec p2/14 → Read-your-writes across replicas. A slug this registry does not know asks
    /// core once before the `404`: a tenant created through another replica is routable at once.
    /// What core does not know is remembered for 100 ms, so unknown slugs cost core at most ten
    /// calls a second each. Only core's confirmed answer is [`Learned::NotFound`]: a call that
    /// failed or timed out, or a registry not loaded yet, is [`Learned::Unavailable`] (a `503`,
    /// never a `404`) and is not remembered.
    pub async fn learn(&self, slug: &str) -> Learned {
        const UNKNOWN_FOR: std::time::Duration = std::time::Duration::from_millis(100);
        if !self.is_loaded() {
            return Learned::Unavailable;
        }
        if let Ok(unknown) = self.unknown.lock()
            && unknown.get(slug).is_some_and(|at| at.elapsed() < UNKNOWN_FOR)
        {
            return Learned::NotFound;
        }
        match self.core.tenant_by_slug(slug).await {
            Ok(tenant) if tenant.is_routable() => {
                let _apply = self.apply.lock().await;
                let Some(current) = self.current.load_full() else {
                    return Learned::Unavailable;
                };
                let mut next = (*current).clone();
                next.upsert(tenant.clone());
                let routable = next.routable(&tenant);
                self.current.store(Some(Arc::new(next)));
                if routable {
                    Learned::Found(tenant)
                } else {
                    Learned::NotFound
                }
            }
            Ok(_) | Err(CallError::NotFound) => {
                if let Ok(mut unknown) = self.unknown.lock() {
                    unknown.retain(|_, at| at.elapsed() < UNKNOWN_FOR);
                    if unknown.len() < 1024 {
                        unknown.insert(slug.to_owned(), std::time::Instant::now());
                    }
                }
                Learned::NotFound
            }
            Err(error) => {
                tracing::warn!(%error, "tenant lookup by slug failed; answering 503");
                Learned::Unavailable
            }
        }
    }

    /// The current snapshot (`None` before the first load).
    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.current.load_full()
    }

    /// The routable tenant with `slug`.
    pub fn routable(&self, slug: &str) -> Option<TenantDoc> {
        let snapshot = self.snapshot()?;
        snapshot.by_slug(slug).filter(|t| snapshot.routable(t)).cloned()
    }

    /// The routable tenant with `id` (a custom host's holder, kn-dev spec p9/10 R20).
    pub fn routable_by_id(&self, id: Uuid) -> Option<TenantDoc> {
        let snapshot = self.snapshot()?;
        snapshot.by_id(id).filter(|t| snapshot.routable(t)).cloned()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_db::TenantId;
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery};

    use super::*;
    use crate::testing::FakeCore;

    #[test]
    fn slug_pattern_matches_spec_06() {
        for good in [
            "acme",
            "abc",
            "a1b",
            "acme-co",
            "a-b-c",
            &format!("a{}z", "b".repeat(61)),
        ] {
            assert!(is_slug(good), "{good}");
        }
        for bad in [
            "ab",
            "Acme",
            "1acme",
            "-acme",
            "acme-",
            "ac_me",
            "ac.me",
            "acme%20",
            "",
            &format!("a{}z", "b".repeat(62)),
        ] {
            assert!(!is_slug(bad), "{bad}");
        }
    }

    fn delivery(id: Uuid) -> ConfigDelivery {
        config_delivery(
            TENANTS,
            Some(TenantId::from_uuid(id).unwrap()),
            id,
            ConfigChange::Updated,
        )
    }

    /// Kn-dev spec p6/03 C5: a sandbox is routed only while its parent is.
    #[tokio::test]
    async fn a_sandbox_of_a_suspended_parent_is_not_routed() {
        let core = Arc::new(FakeCore::default());
        let acme = core.add_tenant("acme", "ACTIVE");
        let dev = core.add_tenant_under("acme--dev", "ACTIVE", Some(acme));
        let tenants = Tenants::new(core.clone());
        tenants.load().await.unwrap();
        assert_eq!(tenants.routable("acme--dev").unwrap().id, dev);

        // The parent's change alone stops the sandbox: no write to the sandbox's row.
        core.set_tenant_status(acme, "SUSPENDED");
        tenants.apply(&delivery(acme)).await.unwrap();
        assert!(tenants.routable("acme").is_none());
        assert!(tenants.routable("acme--dev").is_none());

        core.set_tenant_status(acme, "ACTIVE");
        tenants.apply(&delivery(acme)).await.unwrap();
        assert_eq!(tenants.routable("acme--dev").unwrap().id, dev);

        // A parent the registry does not hold: not routed.
        core.remove_tenant(acme);
        tenants.apply(&delivery(acme)).await.unwrap();
        assert!(tenants.routable("acme--dev").is_none());
    }

    #[tokio::test]
    async fn loads_then_changes_only_in_the_handler() {
        let core = Arc::new(FakeCore::default());
        let acme = core.add_tenant("acme", "ACTIVE");
        let tenants = Tenants::new(core.clone());
        assert!(tenants.routable("acme").is_none());
        // A delivery before the load changes nothing.
        tenants.apply(&delivery(acme)).await.unwrap();
        assert!(!tenants.is_loaded());
        tenants.load().await.unwrap();
        assert_eq!(tenants.routable("acme").unwrap().id, acme);

        // Suspended: not routable after the handler, and only after it.
        core.set_tenant_status(acme, "SUSPENDED");
        assert!(tenants.routable("acme").is_some());
        tenants.apply(&delivery(acme)).await.unwrap();
        assert!(tenants.routable("acme").is_none());
        assert!(tenants.snapshot().unwrap().by_slug("acme").is_some());

        // A second load does not overwrite the handler's state.
        core.set_tenant_status(acme, "ACTIVE");
        tenants.load().await.unwrap();
        assert!(tenants.routable("acme").is_none());

        // Removed at core: gone.
        core.remove_tenant(acme);
        tenants.apply(&delivery(acme)).await.unwrap();
        assert!(tenants.snapshot().unwrap().by_slug("acme").is_none());

        // reloaded reads the whole list.
        let beta = core.add_tenant("beta", "ACTIVE");
        tenants.apply(&reloaded_delivery()).await.unwrap();
        assert_eq!(tenants.routable("beta").unwrap().id, beta);
    }

    #[tokio::test]
    async fn failed_fetch_returns_the_error_and_keeps_the_state() {
        let core = Arc::new(FakeCore::default());
        let acme = core.add_tenant("acme", "ACTIVE");
        let tenants = Tenants::new(core.clone());
        tenants.load().await.unwrap();
        core.set_tenant_status(acme, "SUSPENDED");
        core.fail_calls(true);
        assert!(tenants.apply(&delivery(acme)).await.is_err());
        assert!(tenants.apply(&reloaded_delivery()).await.is_err());
        assert!(tenants.routable("acme").is_some());
        core.fail_calls(false);
        tenants.apply(&reloaded_delivery()).await.unwrap();
        assert!(tenants.routable("acme").is_none());
    }

    #[test]
    fn only_active_is_routable() {
        let doc = |status: &str| TenantDoc {
            id: Uuid::now_v7(),
            slug: "acme".into(),
            status: status.into(),
            status_changed_at: Timestamp::UNIX_EPOCH,
            parent_tenant_id: None,
        };
        assert!(doc("ACTIVE").is_routable());
        for status in ["PROVISIONING", "SUSPENDED", "DECOMMISSIONED", "active", "OTHER"] {
            assert!(!doc(status).is_routable(), "{status}");
        }
    }

    #[tokio::test]
    async fn an_unknown_slug_is_asked_of_core_once_and_a_tenant_created_elsewhere_is_routable() {
        let core = Arc::new(FakeCore::default());
        let tenants = Tenants::new(core.clone());
        tenants.load().await.unwrap();
        assert!(tenants.routable("later").is_none());
        assert_eq!(
            tenants.learn("later").await,
            Learned::NotFound,
            "core does not know it either"
        );
        let asked = core.tenant_calls();
        assert_eq!(tenants.learn("later").await, Learned::NotFound);
        assert_eq!(core.tenant_calls(), asked, "unknown is remembered for 100 ms");
        let id = core.add_tenant("later", "ACTIVE");
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        assert!(matches!(tenants.learn("later").await, Learned::Found(t) if t.id == id));
        assert!(tenants.routable("later").is_some(), "now in the registry");
    }

    /// Gate diagnostic 2: a starved core timed out on `learn`, and the edge answered
    /// `404 TENANT_NOT_FOUND` for a tenant that exists. A failed call is unavailable, never
    /// not-found, and it is not remembered as unknown.
    #[tokio::test]
    async fn a_core_failure_during_learn_is_unavailable_and_not_remembered() {
        let core = Arc::new(FakeCore::default());
        let tenants = Tenants::new(core.clone());
        assert_eq!(tenants.learn("later").await, Learned::Unavailable, "not loaded yet");
        tenants.load().await.unwrap();
        let id = core.add_tenant("later", "ACTIVE");
        core.fail_endpoint("tenants", true);
        assert_eq!(tenants.learn("later").await, Learned::Unavailable);
        core.fail_endpoint("tenants", false);
        assert!(
            matches!(tenants.learn("later").await, Learned::Found(t) if t.id == id),
            "the failure was not cached as unknown"
        );
    }
}
