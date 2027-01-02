//! Lifecycle-owned complete authorization bundles. Public request paths only read a usable
//! bundle; loading and compilation are explicit startup/config operations.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_identity_data::me::Principal;
use core_model::{AuthorizationVersion, SystemCollectionRegistry};
use core_query::{CollectionSnapshotSource, MetadataSnapshot};
use kn_db::{Db, TenantId, TenantScope};
use uuid::Uuid;

use crate::access::Action;
use crate::compiler::{Compiled, CreateScope, Decision, Input, Refused, Subject};
use crate::field_access::{self, FieldAccess, FieldTable};
use crate::snapshot::{Generation, MetadataVersion, RecoveryTicket, Snapshots};
use crate::tenant_edge::PolicyDocument;

pub mod public_media;

/// How often [`TenantAuthorization::settled_definition_view`] looks at the bundle again.
const SETTLE_POLL: std::time::Duration = std::time::Duration::from_millis(25);

/// The answer of the guest preflight (spec p2/25 → Guest answers, step 3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuestPreflight {
    /// The bundle's Guest decision allows this action.
    Admit,
    /// Every other case: the `401`.
    Refuse,
    /// The bundle is closed and the last known `guest.enabled` was true: an immediate `503`.
    Closed,
}

/// What C24 needs of one reference target, from one bundle.
#[derive(Clone, Debug)]
pub struct TargetDecision {
    /// The target as the bundle serves it.
    pub collection: core_model::Collection,
    /// Whether the subject may read it.
    pub read: bool,
    /// The subject's `edit` decision on it.
    pub edit: Decision,
    /// Whether the subject is one of its custodians (kn-dev spec p6/02 C7b): its owner scope does
    /// not narrow them.
    pub custodian: bool,
}

#[derive(Debug)]
struct Bundle {
    compiled: Compiled,
    input: Input,
    metadata: Arc<MetadataSnapshot>,
    edge: PolicyDocument,
    served: BTreeMap<String, (Uuid, core_model::Collection)>,
    fields: Arc<FieldTable>,
}

/// One evaluation of the object action and the field decision, in one snapshot (spec p2/24 P3).
#[derive(Clone, Debug)]
pub struct FieldDecision {
    /// The object decision: on some rows at least.
    pub allowed: bool,
    /// The same decision, with its row scope (spec p2/25).
    pub decision: Decision,
    /// The caller's access to the collection.
    pub access: FieldAccess,
    /// Collection READ, by the same bundle.
    pub read: bool,
    /// The `fields` rows removed from this caller's reads (D3). Empty on every other collection.
    pub removed_rows: Vec<Uuid>,
    /// Whether the caller is in the governance tier.
    pub governance: bool,
    /// The collection's field identities the caller may read.
    pub readable_identities: std::collections::BTreeSet<Uuid>,
    /// For a collection with `readThrough` (spec p2/28 C13): the ids of the collections the
    /// caller may read, by the same bundle. `None` on every other collection.
    pub readable_collections: Option<Vec<Uuid>>,
    /// Of [`Self::readable_collections`], the ids of the collections whose `treeScope` is `root`
    /// (kn-dev spec p9/05 R25): a binding below the root reads none of them, so `read_scope`
    /// takes them out there. Empty on every other collection.
    pub root_collections: Vec<Uuid>,
    /// For `approval-requests` and `approval-assignments` (kn-dev spec p3/11 C13): whether the
    /// caller is an approvals admin, and the user collections it reads every row of. `None` on
    /// every other collection.
    pub approvals: Option<crate::approvals::ApprovalReach>,
}

/// What a caller's definition reads leave out (spec p2/24 §6).
#[derive(Clone, Debug)]
pub struct CallerDefinitions {
    /// The governance tier: nothing is left out.
    pub complete: bool,
    /// The named collection's view.
    pub view: core_metadata::collection_schema::DefinitionView,
    /// The `fields` rows removed from the caller's reads.
    pub removed_rows: std::collections::BTreeSet<Uuid>,
    /// What the caller reads of a `collections` row.
    pub collections: Option<std::collections::BTreeSet<String>>,
    /// What the caller reads of a `fields` row.
    pub fields: Option<std::collections::BTreeSet<String>>,
}

/// The bundle's table for one profile: a cascade's child entries (spec p2/24 → Writer ownership).
#[derive(Debug)]
struct BundleAdmissions {
    table: Arc<FieldTable>,
    profile: Option<Uuid>,
    /// A delegated request's delegation profile (kn-dev spec p5/01 C11): each entry is the
    /// stricter of both profiles'.
    delegation: Option<Uuid>,
    /// The profile's owner exemptions, which hold on every collection (spec p2/25 R2): a
    /// cascade's delete of an `ADMIN_ONLY` locked child is the exempt caller's (kn-dev spec p3/11
    /// C11). No other owner decision carries into a child.
    exempt: core_metadata::OwnerAdmission,
    /// The system permissions the request holds (kn-dev spec p2/47 C3): on a delegated request,
    /// those both profiles hold.
    held: BTreeSet<String>,
}

impl core_metadata::AdmissionSource for BundleAdmissions {
    fn entry(&self, collection: &str) -> Option<core_metadata::WriteAdmission> {
        let fields = self.table.profile(self.profile?)?;
        let (access, reads) = match self.delegation {
            None => (fields.access(collection), fields.reads(collection)),
            Some(delegation) => {
                let empty = field_access::ProfileFields::default();
                let side = self.table.profile(delegation).unwrap_or(&empty);
                (
                    fields.access(collection).meet(&side.access(collection)),
                    fields.reads(collection) && side.reads(collection),
                )
            }
        };
        Some(access.owned_admission(reads, self.exempt, self.held.clone()))
    }

    fn knows(&self, collection: &str) -> bool {
        self.table.knows(collection)
    }
}

/// The same gate owns policies, grants, and the exact served metadata. No request can fill
/// this cache or keep a compiled authorizer after the follower invalidates it.
#[derive(Debug)]
pub struct TenantAuthorization {
    db: Db,
    /// Kn-dev spec p4/16: the routes distribution platform modules serve every tenant, for a
    /// view's `module-route` sources and the manifest's `moduleRoutes`; `None` in tests that
    /// wire no module host.
    platform_routes: Option<Arc<dyn crate::views::PlatformModuleRoutes>>,
    nats: kn_nats::Nats,
    registry: SystemCollectionRegistry,
    /// The hooks' declared stored reads (spec p2/24 §1). Bound after construction, because the
    /// hooks hold this value; a production build refuses to compile without them.
    hooks: std::sync::OnceLock<Arc<core_metadata::hooks::Hooks>>,
    host: std::sync::OnceLock<Arc<dyn core_metadata::lookups::HostSource>>,
    snapshots: Snapshots<Bundle>,
    /// Each tenant's last published `guest.enabled`, which survives a closed snapshot.
    guests_seen: std::sync::Mutex<BTreeMap<TenantId, bool>>,
    deliveries: kn_nats::config::ConfigRegistry<()>,
    /// True while [`Self::load_all`] runs: a delivery that finds the follower closed then leaves
    /// its tenant to the resynchronization's final sweep instead of failing.
    resyncing: std::sync::atomic::AtomicBool,
    /// The tenants an edge document is compiling for now ([`Self::edge_document`]): one build per
    /// tenant, however many edge calls wait for it.
    edge_builds: std::sync::Mutex<std::collections::BTreeSet<TenantId>>,
    /// Test seam: called once per tenant build, after its ticket and before its inputs load, so
    /// a test can supersede the build the way a config event would.
    #[cfg(any(test, feature = "testing"))]
    mid_build: std::sync::Mutex<Option<BuildHook>>,
    /// Test seam: supersedes an ordinary delivery ticket after its authoritative head read.
    #[cfg(any(test, feature = "testing"))]
    mid_revalidation: std::sync::Mutex<Option<BuildHook>>,
    #[cfg(any(test, feature = "testing"))]
    full_builds: std::sync::Mutex<BTreeMap<TenantId, u64>>,
}

/// A tenant superseded during a resynchronization is built again this many times, and the final
/// sweep of still-closed tenants runs this many passes, before the newer observations own them.
const RESYNC_ATTEMPTS: u32 = 3;
const RESYNC_SWEEPS: u32 = 3;
const SAME_HEAD_RETRIES: u32 = 3;

/// Test seam for the ordinary build and delivery revalidation paths.
#[cfg(any(test, feature = "testing"))]
#[derive(Clone)]
struct BuildHook(std::sync::Arc<dyn Fn(TenantId) + Send + Sync>);

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Debug for BuildHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BuildHook")
    }
}

fn refused(error: impl std::fmt::Display) -> Refused {
    Refused(error.to_string().chars().take(1024).collect())
}

/// The captured local epoch and bundle stamp of one view admission.
#[derive(Clone, Copy, Debug)]
pub struct ViewTicket {
    build: crate::snapshot::BuildTicket,
    version: MetadataVersion,
    stamp: core_model::AuthorizationVersion,
}

impl ViewTicket {
    /// The bundle stamp, the write's evidence.
    pub fn version(&self) -> core_model::AuthorizationVersion {
        self.stamp
    }
}

/// P6 (spec p2/24 §4): holds the tenant's revision shared up to the commit. `FOR SHARE`, not `FOR
/// KEY SHARE`: a bump is a non-key update and must conflict. `Err` names the mismatch, which the
/// request answers as the retryable `503`.
pub async fn write_fence(tx: &mut kn_db::TenantTx<'_>, stamp: AuthorizationVersion) -> Result<(), String> {
    let tenant = tx.tenant().as_uuid();
    let head: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1 FOR SHARE")
        .bind(tenant)
        .fetch_one(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
    if u64::try_from(head).ok() == Some(stamp.generation) {
        Ok(())
    } else {
        Err("authorization revision changed before commit".to_owned())
    }
}

impl TenantAuthorization {
    /// The system collections this runtime builds bundles from: also the source of the
    /// setup-grade names (`SystemCollectionRegistry::setup_grade`).
    pub(crate) fn registry(&self) -> &SystemCollectionRegistry {
        &self.registry
    }

    /// Wiring (kn-dev spec p4/16): the platform module routes views and the manifest read.
    #[must_use]
    pub fn with_platform_module_routes(mut self, routes: Arc<dyn crate::views::PlatformModuleRoutes>) -> Self {
        self.platform_routes = Some(routes);
        self
    }

    /// The platform module routes, when wired.
    pub fn platform_module_routes(&self) -> Option<&Arc<dyn crate::views::PlatformModuleRoutes>> {
        self.platform_routes.as_ref()
    }

    /// Explicit service wiring; construction begins closed until follower resynchronization.
    pub fn new(db: Db, registry: SystemCollectionRegistry, nats: kn_nats::Nats) -> Self {
        Self {
            db,
            platform_routes: None,
            nats,
            registry,
            hooks: std::sync::OnceLock::new(),
            host: std::sync::OnceLock::new(),
            snapshots: Snapshots::default(),
            guests_seen: Default::default(),
            deliveries: kn_nats::config::ConfigRegistry::new(()),
            resyncing: std::sync::atomic::AtomicBool::new(false),
            edge_builds: Default::default(),
            #[cfg(any(test, feature = "testing"))]
            mid_build: Default::default(),
            #[cfg(any(test, feature = "testing"))]
            mid_revalidation: Default::default(),
            #[cfg(any(test, feature = "testing"))]
            full_builds: Default::default(),
        }
    }

    /// Test-only successful-install count, including retained closed entries. This is
    /// diagnostic instrumentation; no production request or admission path reads it.
    #[cfg(any(test, feature = "testing"))]
    pub fn publication_count(&self, tenant: TenantId) -> Option<u64> {
        self.snapshots.publication_count(tenant)
    }

    /// Installs the seam called once per tenant build, before its inputs load (tests only).
    #[cfg(any(test, feature = "testing"))]
    pub fn on_build(&self, hook: impl Fn(TenantId) + Send + Sync + 'static) {
        if let Ok(mut slot) = self.mid_build.lock() {
            *slot = Some(BuildHook(std::sync::Arc::new(hook)));
        }
    }

    /// Installs a test hook after the ordinary delivery's head read, before revalidation.
    #[cfg(any(test, feature = "testing"))]
    pub fn on_delivery_revalidation(&self, hook: impl Fn(TenantId) + Send + Sync + 'static) {
        if let Ok(mut slot) = self.mid_revalidation.lock() {
            *slot = Some(BuildHook(std::sync::Arc::new(hook)));
        }
    }

    /// Actual full SQL-load/compiler attempts; revalidation never increments this.
    #[cfg(any(test, feature = "testing"))]
    pub fn full_build_count(&self, tenant: TenantId) -> u64 {
        self.full_builds
            .lock()
            .ok()
            .and_then(|counts| counts.get(&tenant).copied())
            .unwrap_or(0)
    }

    /// Waits, up to `wait`, until `tenant`'s bundle is usable: a config change closes it
    /// synchronously and the rebuild publishes it again, so a request that arrives in between
    /// is a replica converging, not a failure (spec p2/14 → the convergence window). `true`
    /// when usable now or when it became so; `false` when `wait` ran out first.
    pub async fn settled(&self, tenant: TenantId, wait: std::time::Duration) -> bool {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if self.snapshots.with_usable(tenant, |_, _| ()).is_some() {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// Makes the tenant's bundle at least as new as `head`, the durable revision a request's own
    /// transaction just read (spec p2/14 → Read-your-writes across replicas). A bundle already at
    /// or past it costs nothing. Otherwise the tenant is closed to that minimum without
    /// cancelling a matching lifecycle build, and the call waits up to `wait` for publication.
    /// `true` when the bundle is usable at `head` or newer.
    pub async fn at_least(&self, tenant: TenantId, head: i64, wait: std::time::Duration) -> bool {
        if self.require_committed_generation(tenant, head) {
            return true;
        }
        if Generation::new(head).is_none() {
            return false;
        }
        self.settled(tenant, wait).await
    }

    /// A durable revision read by a request is a minimum publication fence. It must not cancel
    /// a lifecycle build that already reads that head, nor reopen a closed follower.
    pub(crate) fn require_committed_generation(&self, tenant: TenantId, head: i64) -> bool {
        Generation::new(head).is_some_and(|minimum| self.snapshots.require_generation(tenant, minimum))
    }

    /// Whether the primary follower is ready to accept live generation notifications.
    pub fn follower_ready(&self) -> bool {
        self.snapshots.is_ready() && self.nats.is_connected()
    }

    /// Observed disconnect, gap, or failed resynchronization closes admission synchronously.
    pub fn follower_lost(&self) {
        self.snapshots.follower_lost();
    }

    /// Called before any asynchronous handler work, including ordinary metadata events
    /// whose durable revision notification has not yet arrived (minimum zero).
    pub fn invalidate(&self, tenant: TenantId, minimum: Generation) {
        self.snapshots.invalidate(tenant, minimum);
    }

    /// Names followed explicitly by service wiring. Only the first name handles a full
    /// reload, because the shared dispatcher delivers reload to every registered handler.
    pub const INPUT_NAMES: [&'static str; 12] = [
        "authz-generations",
        "tenants",
        "profiles",
        "profile-system-permissions",
        "profile-object-permissions",
        "profile-field-permissions",
        "permissions",
        "collections",
        "fields",
        "field-types",
        "global-picklists",
        // Spec p4/06 C8: the installs decide the edge document's `moduleRoutes`.
        core_events::authz::TENANT_MODULES,
    ];

    /// Closes the affected tenant synchronously before SQL work in any config handler.
    /// Malformed authorization notifications close the follower and cannot reopen it.
    ///
    /// A `reloaded` delivery closes nothing while the follower is ready (spec p2/14 → The
    /// backstop refreshes in place): every observed loss (a reconnect, a replay gap, a failed
    /// delivery, a failed backstop) has already closed the follower through the subscription's
    /// invalidation hook before its `reloaded` arrives, so a ready follower's `reloaded` is the
    /// periodic backstop, and [`Self::load_all`] refreshes each bundle in place.
    pub fn observe(&self, delivery: &core_events::ConfigDelivery) -> Result<(), Refused> {
        self.observe_with(delivery, || ()).map(|_| ())
    }

    /// Observe a live event and synchronously suspend dependent scopes before closing the bundle.
    /// The suspension and invalidation are atomic with deduplication of the delivery's apply.
    pub fn observe_with(
        &self,
        delivery: &core_events::ConfigDelivery,
        before_close: impl FnOnce(),
    ) -> Result<bool, Refused> {
        if delivery.is_reloaded() {
            if !self.snapshots.is_ready() {
                self.follower_lost();
            }
            return Ok(false);
        }
        match target(delivery) {
            Ok(Some((tenant, minimum))) => Ok(self.deliveries.observe_unseen(delivery, || {
                before_close();
                self.invalidate(tenant, minimum);
            })),
            Ok(None) => Ok(false),
            Err(error) => {
                self.follower_lost();
                Err(error)
            }
        }
    }

    /// Startup/full resynchronization reads the authoritative tenant list, including each
    /// tenant's current scope. It never publishes a partial tenant bundle.
    ///
    /// A tenant whose build is superseded by a newer observation does not fail the
    /// resynchronization: that observation's own handler rebuilds it, and the final sweep rebuilds
    /// any tenant still closed when the loop ends. Failing it instead would restart the consumer
    /// and the whole resynchronization, which under a stream of events never completes.
    ///
    /// On a ready follower (no loss observed: the backstop) it refreshes instead: each tenant's
    /// bundle stays usable while its replacement compiles, and the replacement publishes only if
    /// nothing closed the tenant meanwhile ([`Self::refresh_all`]).
    pub async fn load_all(&self) -> Result<(), Refused> {
        if self.snapshots.is_ready() {
            return self.refresh_all().await;
        }
        self.resyncing.store(true, std::sync::atomic::Ordering::SeqCst);
        let outcome = self.resynchronize().await;
        self.resyncing.store(false, std::sync::atomic::Ordering::SeqCst);
        outcome
    }

    /// The backstop on a ready follower (spec p2/14 → The backstop refreshes in place): every
    /// routable tenant is compiled again from authoritative SQL, as a resynchronization does,
    /// but no tenant is closed first. The bundle being served stays usable until its replacement
    /// publishes; an identical replacement keeps its stamp, so evidence taken before it stays
    /// current. A build that an event's invalidation superseded is not published (its ticket's
    /// tenant epoch moved), and that event's own handler rebuilds the tenant. A loss observed
    /// during the refresh closes the follower and fails the refresh, which the subscription
    /// answers with a full resynchronization. A tenant no longer routable is closed.
    async fn refresh_all(&self) -> Result<(), Refused> {
        let ticket = self
            .snapshots
            .recovery_ticket()
            .ok_or_else(|| refused("authorization follower exhausted"))?;
        if !self.nats.is_connected() {
            self.follower_lost();
            return Err(refused("authorization transport disconnected"));
        }
        let mut tx = self.db.begin_platform("authz-refresh").await.map_err(refused)?;
        let tenants = core_tenancy::registry::read_all(&mut tx).await.map_err(refused)?;
        tx.commit().await.map_err(refused)?;
        for tenant in &tenants {
            if !tenant.is_routable() {
                self.invalidate(tenant.id, Generation::default());
                continue;
            }
            self.refresh(&tenant.scope()).await?;
            if !self.snapshots.recovery_holds(ticket) {
                return Err(refused("authorization follower lost during the backstop refresh"));
            }
        }
        Ok(())
    }

    /// One tenant of [`Self::refresh_all`]: built under a ticket taken on the open bundle, never
    /// closing it. A tenant this replica holds no entry for (created since the last
    /// resynchronization) has nothing open to keep, so it is closed and built as a rebuild is.
    /// A refresh that fails (its load or compile) closes the tenant, as a failed rebuild leaves it
    /// closed: the bundle stays open only while its replacement may still publish. `true` when
    /// the new bundle published.
    pub async fn refresh(&self, scope: &TenantScope) -> Result<bool, Refused> {
        let ticket = match self.snapshots.begin_build(scope.id()) {
            Some(ticket) => ticket,
            None => {
                self.invalidate(scope.id(), Generation::default());
                self.snapshots
                    .begin_build(scope.id())
                    .ok_or_else(|| refused("authorization follower unavailable"))?
            }
        };
        let built = self.build(scope, ticket).await;
        if built.is_err() {
            self.invalidate(scope.id(), Generation::default());
        }
        built
    }

    async fn resynchronize(&self) -> Result<(), Refused> {
        self.follower_lost();
        let ticket = self
            .snapshots
            .recovery_ticket()
            .ok_or_else(|| refused("authorization follower exhausted"))?;
        if !self.nats.is_connected() {
            return Err(refused("authorization transport disconnected"));
        }
        let mut tx = self.db.begin_platform("authz-resynchronize").await.map_err(refused)?;
        let tenants = core_tenancy::registry::read_all(&mut tx).await.map_err(refused)?;
        tx.commit().await.map_err(refused)?;
        if !self.nats.is_connected() || !self.snapshots.resume(ticket) {
            return Err(refused("authorization transport changed during resynchronization"));
        }
        for tenant in &tenants {
            if !tenant.is_routable() {
                self.invalidate(tenant.id, Generation::default());
                continue;
            }
            self.rebuild_resynchronized(&tenant.scope(), ticket).await?;
        }
        // An event observed during the loop closed a tenant the loop had already passed.
        for _ in 0..RESYNC_SWEEPS {
            let closed: Vec<_> = tenants
                .iter()
                .filter(|tenant| tenant.is_routable() && !self.snapshots.is_usable(tenant.id))
                .collect();
            if closed.is_empty() {
                break;
            }
            for tenant in closed {
                self.rebuild_resynchronized(&tenant.scope(), ticket).await?;
            }
        }
        Ok(())
    }

    /// One tenant of a resynchronization. A build superseded while the recovery epoch still holds
    /// is tried again a few times and then left to the newer observation's handler; a lost
    /// follower is the only failure.
    async fn rebuild_resynchronized(&self, scope: &TenantScope, ticket: RecoveryTicket) -> Result<(), Refused> {
        for _ in 0..RESYNC_ATTEMPTS {
            if self.rebuild(scope).await? {
                return Ok(());
            }
            if !self.snapshots.recovery_holds(ticket) {
                return Err(refused(
                    "authorization publication invalidated during resynchronization",
                ));
            }
            let routable = core_tenancy::reads::tenant(&self.db, scope.id())
                .await
                .map_err(refused)?
                .is_some_and(|tenant| tenant.is_routable());
            if !routable {
                return Ok(());
            }
        }
        tracing::debug!(tenant = %scope.id(), "tenant superseded through a resynchronization; its own delivery rebuilds it");
        Ok(())
    }

    /// Config lifecycle rebuild after other handlers. Independently validates notifications,
    /// since the dispatcher continues calling handlers after an earlier handler fails.
    pub async fn apply(&self, delivery: &core_events::ConfigDelivery) -> Result<(), Refused> {
        // Validate before the duplicate check: malformed notifications always fail closed.
        target(delivery).inspect_err(|_| self.follower_lost())?;
        self.deliveries
            .apply(delivery, |_, _| async { self.apply_delivery(delivery).await })
            .await?;
        Ok(())
    }

    async fn apply_delivery(&self, delivery: &core_events::ConfigDelivery) -> Result<(), Refused> {
        if delivery.is_reloaded() {
            return self.load_all().await;
        }
        let Some((tenant, _)) = target(delivery).inspect_err(|_| self.follower_lost())? else {
            return Ok(());
        };
        let current = core_tenancy::reads::tenant(&self.db, tenant).await.map_err(refused)?;
        if let Some(tenant) = current {
            if !tenant.is_routable() {
                self.invalidate(tenant.id, Generation::default());
                return Ok(());
            }
            if !self.rebuild_delivery(&tenant.scope()).await? {
                // A newer observation superseded this normal row delivery. Discard the
                // obsolete publication and leave the tenant closed for that newer work.
                // This is not a compiler/reload failure: triggering global loss here could
                // close a newer successful local-echo build after its write already committed.
                tracing::debug!(tenant = %tenant.id, "discarded superseded authorization delivery");
            }
        }
        Ok(())
    }

    async fn rebuild_delivery(&self, scope: &TenantScope) -> Result<bool, Refused> {
        self.invalidate(scope.id(), Generation::default());
        let Some(ticket) = self.snapshots.begin_build(scope.id()) else {
            // A resynchronization that has closed the follower rebuilds this tenant in its final
            // sweep: this delivery's observation already closed it. Otherwise nothing will.
            if self.resyncing.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(false);
            }
            return Err(refused("authorization follower unavailable"));
        };
        let (head, status) = crate::loader::head(&self.db, scope).await?;
        if !status.is_routable() {
            return Ok(false);
        }
        #[cfg(any(test, feature = "testing"))]
        {
            let hook = self.mid_revalidation.lock().ok().and_then(|slot| slot.clone());
            if let Some(BuildHook(hook)) = hook {
                hook(scope.id());
            }
        }
        if self.revalidate_delivery(scope, ticket, head).await? {
            return Ok(true);
        }
        // A mismatch is not permission to reuse an old bundle. Only the first complete value
        // of a tenant may be reticketed, after a fresh same-head read within the same epoch.
        if !self.snapshots.has_installed(scope.id()) {
            self.build_candidate(scope, ticket, true).await
        } else {
            self.rebuild(scope).await
        }
    }

    /// A same-head ordinary delivery can be superseded by the next committed notification
    /// while reading SQL. Reuse only the installed complete value under a fresh ticket, with
    /// a new authoritative head/status read after taking it. A different durable head or an
    /// observed loss leaves the ordinary full rebuild/refusal path to resolve the delivery.
    async fn revalidate_delivery(
        &self,
        scope: &TenantScope,
        mut ticket: crate::snapshot::BuildTicket,
        head: Generation,
    ) -> Result<bool, Refused> {
        if self.snapshots.revalidate_complete(ticket, head) {
            return Ok(true);
        }
        for _ in 0..SAME_HEAD_RETRIES {
            let Some(next) = self.snapshots.begin_complete_retry(ticket, head) else {
                return Ok(false);
            };
            let (observed, status) = crate::loader::head(&self.db, scope).await?;
            if observed != head || !status.is_routable() {
                return Ok(false);
            }
            if self.snapshots.revalidate_complete(next, observed) {
                return Ok(true);
            }
            ticket = next;
        }
        Ok(false)
    }

    /// Loads and validates one complete bundle. An invalidation during either await or pure
    /// compilation makes the captured ticket obsolete and prevents publication.
    pub async fn rebuild(&self, scope: &TenantScope) -> Result<bool, Refused> {
        self.invalidate(scope.id(), Generation::default());
        let ticket = self
            .snapshots
            .begin_build(scope.id())
            .ok_or_else(|| refused("authorization follower unavailable"))?;
        self.build(scope, ticket).await
    }

    /// Loads, compiles and publishes one complete bundle under `ticket`: [`Self::rebuild`]'s on
    /// a closed tenant, [`Self::refresh`]'s on an open one. `false` when the ticket went stale
    /// (an invalidation or a loss since) or the tenant is not routable.
    async fn build(&self, scope: &TenantScope, ticket: crate::snapshot::BuildTicket) -> Result<bool, Refused> {
        self.build_candidate(scope, ticket, false).await
    }

    async fn build_candidate(
        &self,
        scope: &TenantScope,
        ticket: crate::snapshot::BuildTicket,
        initial_delivery: bool,
    ) -> Result<bool, Refused> {
        #[cfg(any(test, feature = "testing"))]
        {
            let hook = self.mid_build.lock().ok().and_then(|slot| slot.clone());
            if let Some(BuildHook(hook)) = hook {
                hook(scope.id());
            }
        }
        #[cfg(any(test, feature = "testing"))]
        {
            if let Ok(mut counts) = self.full_builds.lock() {
                let count = counts.entry(scope.id()).or_default();
                *count = count.saturating_add(1);
            }
        }
        let mut loaded = crate::loader::load(&self.db, scope, &self.registry).await?;
        if !loaded.status.is_routable() {
            // Closed for a rebuild already; a refresh must not leave the old bundle open.
            self.invalidate(scope.id(), Generation::default());
            return Ok(false);
        }
        // Kn-dev spec p10/05 R2, R26: a formula over reference data compiles against the tenant's
        // tables, here as in every other plan of the collection.
        if let Some(source) = self.host.get() {
            let data = source.data(scope.id()).await;
            for collection in loaded
                .served
                .values_mut()
                .filter(|c| c.origin == core_model::Origin::User)
            {
                collection.host_data = data.clone().slot();
            }
        }
        let mut input = loaded.input;
        let closure = self.closure(&loaded.served)?;
        let fields = Arc::new(field_access::compile(&mut input, &loaded.served, &closure)?);
        let compiled = Compiled::compile(&input)?;
        let version = compiled.metadata();
        let metadata = Arc::new(MetadataSnapshot {
            version: AuthorizationVersion {
                follower_epoch: ticket.follower_epoch(),
                generation: version.generation.value(),
                input_hash: version.input_hash.0,
            },
            collections: loaded
                .user_collections
                .into_iter()
                .map(|collection| (collection.name.clone(), Arc::new(collection)))
                .collect(),
        });
        let mut served = loaded.served;
        for collection in served.values_mut().filter(|c| c.origin == core_model::Origin::User) {
            collection.to_many = metadata.to_many(collection.name());
        }
        let edge = PolicyDocument::compile(&input, version)?;
        let guests = compiled.guest_enabled();
        let bundle = Bundle {
            compiled,
            input,
            metadata,
            edge,
            fields,
            served: served
                .into_iter()
                .map(|(id, collection)| (collection.name().to_owned(), (id, collection)))
                .collect(),
        };
        let published = if initial_delivery {
            self.publish_initial_delivery(scope, ticket, version, Arc::new(bundle))
                .await?
        } else {
            self.snapshots.publish_complete(ticket, version, bundle)
        };
        if published && let Ok(mut seen) = self.guests_seen.lock() {
            seen.insert(scope.id(), guests);
        }
        Ok(published)
    }

    /// During a tenant's first committed seed burst, local and broadcast observations can
    /// supersede a compiled candidate at the same revision. Retry publication at most three
    /// times, obtaining a new barrier before each authoritative head read. No initial candidate
    /// crosses follower loss, a different durable revision, or a competing installation.
    async fn publish_initial_delivery(
        &self,
        scope: &TenantScope,
        mut ticket: crate::snapshot::BuildTicket,
        version: MetadataVersion,
        bundle: Arc<Bundle>,
    ) -> Result<bool, Refused> {
        let mut observed_head = version.generation;
        for _ in 0..SAME_HEAD_RETRIES {
            if self
                .snapshots
                .publish_initial_complete(ticket, version, observed_head, Arc::clone(&bundle))
            {
                return Ok(true);
            }
            let Some(next) = self.snapshots.begin_initial_retry(ticket, version.generation) else {
                return Ok(false);
            };
            let (head, status) = crate::loader::head(&self.db, scope).await?;
            if head != version.generation || !status.is_routable() {
                return Ok(false);
            }
            ticket = next;
            observed_head = head;
        }
        Ok(self
            .snapshots
            .publish_initial_complete(ticket, version, observed_head, bundle))
    }

    /// Binds the source of the reference data a bundle's formulas compile against (once, in `main()`).
    pub fn bind_host(&self, host: Arc<dyn core_metadata::lookups::HostSource>) {
        let _ = self.host.set(host);
    }

    /// Binds the hooks whose declared reads every bundle compiles (once, in `main()`).
    pub fn bind_hooks(&self, hooks: Arc<core_metadata::hooks::Hooks>) {
        let _ = self.hooks.set(hooks);
    }

    /// Each served collection's declared stored reads (spec p2/24 §1).
    fn closure(
        &self,
        served: &BTreeMap<Uuid, core_model::Collection>,
    ) -> Result<BTreeMap<String, Vec<core_metadata::hooks::StoredRead>>, Refused> {
        let Some(hooks) = self.hooks.get() else {
            // A test that exercises no hook reads compiles with none declared.
            #[cfg(any(test, feature = "testing"))]
            return Ok(BTreeMap::new());
            #[cfg(not(any(test, feature = "testing")))]
            return Err(Refused("no hooks bound to the authorization compile".to_owned()));
        };
        Ok(served
            .values()
            .map(|collection| (collection.name().to_owned(), hooks.reads(collection)))
            .collect())
    }

    /// A decision is covered by the invalidation read lock and checks the immutable stamp
    /// carried by the resolved collection, including the local follower epoch.
    pub fn decision(
        &self,
        principal: &Principal,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
        action: Action,
    ) -> Option<bool> {
        self.field_decision(principal, stamp, collection, action)
            .map(|decided| decided.allowed)
    }

    /// [`Self::decision`] with its row scope (spec p2/25 → One decision for all four actions).
    pub fn row_decision(
        &self,
        tenant: TenantId,
        subject: Subject<'_>,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
        action: Action,
    ) -> Option<Decision> {
        self.subject_decision(tenant, subject, stamp, collection, action)
            .map(|decided| decided.decision)
    }

    /// Whether the bundle `stamp` names writes `collection` only through module principals: a
    /// user collection `writableBy: module` (kn-dev spec p4/12 C32) or a core collection
    /// `writableBy: modules` (spec p4/13 C2), i.e. its input has `writers`. A cascade member there
    /// is not clamped (spec p4/13 C2, p6/05 R1). `None` exactly when [`Self::row_decision`] is.
    pub fn module_written(
        &self,
        tenant: TenantId,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
    ) -> Option<bool> {
        let Some(generation) = i64::try_from(stamp.generation).ok().and_then(Generation::new) else {
            return Some(false);
        };
        let metadata = MetadataVersion {
            generation,
            input_hash: crate::snapshot::InputHash(stamp.input_hash),
        };
        self.snapshots
            .with_current(tenant, metadata, |bundle| {
                if bundle.metadata.version != stamp {
                    return None;
                }
                let (id, expected) = bundle.served.get(collection.name())?;
                if !same_metadata(expected, collection) {
                    return None;
                }
                Some(
                    bundle
                        .input
                        .collections
                        .iter()
                        .any(|input| input.id == *id && input.access.writers.is_some()),
                )
            })
            .flatten()
    }

    /// Whether `subject`'s profile is owner-exempt for `action` in the tenant's usable bundle
    /// (spec p2/25 R2); `None` while no bundle is usable.
    pub fn owner_exempt(&self, tenant: TenantId, subject: Subject<'_>, action: Action) -> Option<bool> {
        self.snapshots
            .with_usable(tenant, |bundle, _| bundle.compiled.owner_exempt(subject, action))
    }

    /// Whether the tenant's usable bundle has an enabled Guest entry.
    pub fn guest_enabled(&self, tenant: TenantId) -> bool {
        self.snapshots
            .with_usable(tenant, |bundle, _| bundle.compiled.guest_enabled())
            .unwrap_or(false)
    }

    /// Step 3 of a subject-less request, from the bundle alone: no statement, no wait, no lock.
    pub fn guest_preflight(
        &self,
        tenant: TenantId,
        collection: &str,
        route: core_api::records::GuestRoute,
    ) -> GuestPreflight {
        let last_known = || self.guests_seen.lock().ok().and_then(|seen| seen.get(&tenant).copied());
        let action = match route {
            core_api::records::GuestRoute::History => None,
            core_api::records::GuestRoute::Records(operation) => Some(match operation {
                core_api::Operation::Read => Action::Read,
                core_api::Operation::Create => Action::Create,
                core_api::Operation::Update => Action::Edit,
                core_api::Operation::Delete => Action::Delete,
            }),
        };
        let allowed = self.snapshots.with_usable(tenant, |bundle, _| {
            let (Some(action), Some((id, _))) = (action, bundle.served.get(collection)) else {
                return false;
            };
            bundle.compiled.guest_profile().is_some()
                && bundle
                    .compiled
                    .decide(Subject::Guest, *id, action)
                    .is_ok_and(|decision| decision.allows())
        });
        match allowed {
            Some(true) => GuestPreflight::Admit,
            Some(false) => GuestPreflight::Refuse,
            None if last_known() == Some(true) => GuestPreflight::Closed,
            None => GuestPreflight::Refuse,
        }
    }

    /// Whether the installed bundle is at least `head`, the durable revision a guest's own
    /// transaction read. Above it the tenant closes to that minimum and the caller answers at
    /// once, with no wait: an anonymous flood must not hold connections (spec p2/25 → Revocation).
    pub fn guest_converged(&self, tenant: TenantId, head: i64) -> bool {
        self.require_committed_generation(tenant, head)
    }

    /// C24's view of a reference target under the bundle `stamp` names: `None` while that bundle
    /// is not the usable one, `Some(None)` for a target it does not serve.
    pub fn target_decision(
        &self,
        tenant: TenantId,
        subject: Subject<'_>,
        stamp: AuthorizationVersion,
        target: &str,
    ) -> Option<Option<TargetDecision>> {
        let collection = self
            .snapshots
            .with_usable(tenant, |bundle, _| {
                (bundle.metadata.version == stamp).then(|| {
                    bundle
                        .served
                        .get(target)
                        .map(|(id, c)| (c.clone(), bundle.compiled.custodian_of(subject, *id)))
                })
            })
            .flatten()?;
        let Some((mut collection, custodian)) = collection else {
            return Some(None);
        };
        collection.authorization_version = Some(stamp);
        let decided = self.subject_decision(tenant, subject, stamp, &collection, Action::Edit)?;
        Some(Some(TargetDecision {
            read: decided.read,
            edit: decided.decision,
            collection,
            custodian,
        }))
    }

    /// The write admissions of one collection, from the bundle `stamp` names; `None` while that
    /// bundle is not the usable one.
    pub fn admissions(
        &self,
        principal: &Principal,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
    ) -> Option<core_metadata::Admissions> {
        self.subject_admissions(principal.tenant_id, Subject::User(principal), stamp, collection)
    }

    /// [`Self::admissions`] for any subject, with the owner decisions stage 5b reads.
    pub fn subject_admissions(
        &self,
        tenant: TenantId,
        subject: Subject<'_>,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
    ) -> Option<core_metadata::Admissions> {
        let decided = self.subject_decision(tenant, subject, stamp, collection, Action::Read)?;
        let create = self.row_decision(tenant, subject, stamp, collection, Action::Create)?;
        let edit = self.row_decision(tenant, subject, stamp, collection, Action::Edit)?;
        let exempt = |action| {
            self.snapshots
                .with_usable(tenant, |bundle, _| bundle.compiled.owner_exempt(subject, action))
        };
        let owner = core_metadata::OwnerAdmission {
            create: match create {
                Decision::All(scope) => scope,
                Decision::Deny | Decision::Conditions(_) => CreateScope::Free,
            },
            edit_narrowed: edit.condition().is_some(),
            edit_exempt: exempt(Action::Edit)?,
            delete_exempt: exempt(Action::Delete)?,
        };
        // Kn-dev spec p8/19 R5: a signed-in user's launch goes to the member launch decision.
        let launch = matches!(create, Decision::Deny)
            && matches!(subject, Subject::User(_))
            && collection.name() == crate::flow_launch::FLOW_RUNS;
        let profile = self.subject_profile(tenant, subject)?;
        let delegation = match subject {
            Subject::User(principal) => principal.delegation.map(|delegation| delegation.profile_id),
            Subject::Guest => None,
        };
        let held = self.held_permissions(tenant, profile, delegation)?;
        // Kn-dev spec p8/25 R10: an entry has no grants of its own; its record decides the write
        // (`record_entries::judge`) and the field rules its values.
        let entries = collection.name() == crate::record_entries::RECORD_ENTRIES && matches!(subject, Subject::User(_));
        let entry = if entries {
            crate::field_access::FieldAccess::default().owned_admission(true, owner, held.clone())
        } else if launch {
            decided
                .access
                .launch_open()
                .owned_admission(decided.allowed, owner, held.clone())
        } else {
            decided.access.owned_admission(decided.allowed, owner, held.clone())
        };
        let table = self.table(tenant)?;
        let exempt = core_metadata::OwnerAdmission {
            edit_exempt: owner.edit_exempt,
            delete_exempt: owner.delete_exempt,
            ..core_metadata::OwnerAdmission::default()
        };
        let source = Arc::new(BundleAdmissions {
            table,
            profile,
            delegation,
            exempt,
            held,
        });
        Some(core_metadata::Admissions::from_access_stage(Some(stamp), Some(source)).with(collection.name(), entry))
    }

    /// The system permissions a request holds (kn-dev spec p2/47 C3): its profile's, and on a
    /// delegated request only those the delegation profile holds too. `None` while the bundle is
    /// not usable.
    fn held_permissions(
        &self,
        tenant: TenantId,
        profile: Option<Uuid>,
        delegation: Option<Uuid>,
    ) -> Option<BTreeSet<String>> {
        self.snapshots.with_usable(tenant, |bundle, _| {
            let mut held = profile.map(|id| bundle.compiled.held(id)).unwrap_or_default();
            if let Some(delegation) = delegation {
                let side = bundle.compiled.held(delegation);
                held.retain(|name| side.contains(name));
            }
            held
        })
    }

    /// The profile `subject` decides with, from the usable bundle.
    fn subject_profile(&self, tenant: TenantId, subject: Subject<'_>) -> Option<Option<Uuid>> {
        match subject {
            Subject::User(principal) => Some(principal.profile_id),
            Subject::Guest => self
                .snapshots
                .with_usable(tenant, |bundle, _| bundle.compiled.guest_profile()),
        }
    }

    /// The admissions of a request that writes several collections under one stamp: the
    /// definition route's `collections` and `fields` (spec p2/24 → Writer ownership).
    pub fn admissions_of(
        &self,
        principal: &Principal,
        stamp: AuthorizationVersion,
        collections: &[&core_model::Collection],
    ) -> Option<core_metadata::Admissions> {
        let table = self.table(principal.tenant_id)?;
        // Definition writes reach system collections only, which no approval locks.
        let source = Arc::new(BundleAdmissions {
            table,
            profile: principal.profile_id,
            delegation: principal.delegation.map(|delegation| delegation.profile_id),
            exempt: core_metadata::OwnerAdmission::default(),
            held: BTreeSet::new(),
        });
        let mut admissions = core_metadata::Admissions::from_access_stage(Some(stamp), Some(source));
        for collection in collections {
            let decided = self.field_decision(principal, stamp, collection, Action::Read)?;
            admissions = admissions.with(collection.name(), decided.access.admission(decided.allowed));
        }
        Some(admissions)
    }

    /// One caller's view of definitions (spec p2/24 D2, D3, D4), from the bundle of `stamp`.
    /// `None` while that bundle is not usable; a view with `complete` set leaves nothing out.
    pub fn definition_view(&self, principal: &Principal, name: &str) -> Option<CallerDefinitions> {
        self.snapshots.with_usable(principal.tenant_id, |bundle, _| {
            let fields = crate::delegated::fields(&bundle.fields, principal);
            let fields = fields.as_deref();
            let complete = fields.is_none_or(|fields| fields.governance());
            let access = fields.map(|fields| fields.access(name)).unwrap_or_default();
            let named = |wanted: crate::access::Visibility| {
                access
                    .restricted()
                    .iter()
                    .filter(|(_, visibility)| **visibility == wanted)
                    .map(|(name, _)| name.clone())
                    .collect()
            };
            let readable = |kind: &str| -> Option<std::collections::BTreeSet<String>> {
                let (_, collection) = bundle.served.get(kind)?;
                let access = fields.map(|fields| fields.access(kind)).unwrap_or_default();
                Some(access.readable(collection))
            };
            // Kn-dev spec p8/16 R18: what the caller may not read elsewhere, for the sources of
            // a derivation's lookups.
            let elsewhere = fields
                .filter(|_| !complete)
                .map(|fields| {
                    bundle
                        .served
                        .keys()
                        .filter(|kind| kind.as_str() != name)
                        .filter_map(|kind| {
                            if !fields.reads(kind) {
                                return Some((kind.clone(), None));
                            }
                            let hidden: std::collections::BTreeSet<String> = fields
                                .access(kind)
                                .restricted()
                                .iter()
                                .filter(|(_, visibility)| **visibility == crate::access::Visibility::Hidden)
                                .map(|(field, _)| field.clone())
                                .collect();
                            (!hidden.is_empty()).then(|| (kind.clone(), Some(hidden)))
                        })
                        .collect()
                })
                .unwrap_or_default();
            CallerDefinitions {
                complete,
                view: core_metadata::collection_schema::DefinitionView {
                    hidden: named(crate::access::Visibility::Hidden),
                    read_only: named(crate::access::Visibility::ReadOnly),
                    unreadable: fields.is_some_and(|fields| !fields.reads(name)),
                    elsewhere,
                },
                removed_rows: fields.map(|fields| fields.removed_rows().clone()).unwrap_or_default(),
                collections: readable(core_model::kernel::COLLECTIONS),
                fields: readable(core_model::kernel::FIELDS),
            }
        })
    }

    /// [`Self::definition_view`], waiting until `deadline` for a bundle a config change just
    /// invalidated: an export begun during an apply waits for it, then answers (spec p2/31 A3).
    pub async fn settled_definition_view(
        &self,
        principal: &Principal,
        name: &str,
        deadline: tokio::time::Instant,
    ) -> Option<CallerDefinitions> {
        loop {
            let view = self.definition_view(principal, name);
            if view.is_some() || tokio::time::Instant::now() >= deadline {
                return view;
            }
            tokio::time::sleep(SETTLE_POLL).await;
        }
    }

    /// The hidden names of every collection for this caller, outside the governance tier.
    pub fn hidden_by_collection(&self, principal: &Principal) -> Option<BTreeMap<String, Vec<String>>> {
        self.snapshots.with_usable(principal.tenant_id, |bundle, _| {
            let Some(fields) = crate::delegated::fields(&bundle.fields, principal) else {
                return BTreeMap::new();
            };
            if fields.governance() {
                return BTreeMap::new();
            }
            bundle
                .served
                .keys()
                .filter_map(|name| {
                    let access = fields.access(name);
                    let hidden: Vec<String> = access
                        .restricted()
                        .iter()
                        .filter(|(_, visibility)| **visibility == crate::access::Visibility::Hidden)
                        // A path (kn-dev spec p8/40 R46) is no field to name.
                        .filter(|(name, _)| !core_metadata::related::is_path(name))
                        .map(|(name, _)| name.clone())
                        .collect();
                    (!hidden.is_empty()).then(|| (name.clone(), hidden))
                })
                .collect()
        })
    }

    /// The tenant's usable field table.
    fn table(&self, tenant: TenantId) -> Option<Arc<FieldTable>> {
        self.snapshots.with_usable(tenant, |bundle, _| bundle.fields.clone())
    }

    /// The object decision and the field decision of one evaluation: the same closure, the same
    /// stamp checks (spec p2/24 P3), so a request cannot pair a current policy with a stale
    /// definition. `None` is the existing retry.
    pub fn field_decision(
        &self,
        principal: &Principal,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
        action: Action,
    ) -> Option<FieldDecision> {
        self.subject_decision(principal.tenant_id, Subject::User(principal), stamp, collection, action)
    }

    /// [`Self::field_decision`] for any subject of `tenant`.
    pub fn subject_decision(
        &self,
        tenant: TenantId,
        subject: Subject<'_>,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
        action: Action,
    ) -> Option<FieldDecision> {
        let denied = FieldDecision {
            allowed: false,
            decision: Decision::Deny,
            access: FieldAccess::default(),
            read: false,
            removed_rows: Vec::new(),
            governance: false,
            readable_identities: Default::default(),
            readable_collections: None,
            root_collections: Vec::new(),
            approvals: None,
        };
        let Some(generation) = i64::try_from(stamp.generation).ok().and_then(Generation::new) else {
            return Some(denied);
        };
        let metadata = MetadataVersion {
            generation,
            input_hash: crate::snapshot::InputHash(stamp.input_hash),
        };
        // A bundle other than the one the collection was resolved against (another generation, a
        // changed field definition) is a replica still converging, not a denial: `None`, which
        // callers answer as retryable. Only the compiled decision itself is a stable `false`.
        self.snapshots
            .with_current(tenant, metadata, |bundle| {
                if bundle.metadata.version != stamp {
                    return None;
                }
                let (id, expected) = bundle.served.get(collection.name())?;
                if !same_metadata(expected, collection) {
                    return None;
                }
                // A refusal denies, but never silently: it is not a policy that said no.
                let settled = |decided: Result<Decision, Refused>| {
                    decided.unwrap_or_else(|error| {
                        tracing::error!(
                            target: "security",
                            event = "authz.error",
                            tenant = %tenant,
                            collection = collection.name(),
                            diagnostics = %error,
                            "authorization decision errored; denied"
                        );
                        Decision::Deny
                    })
                };
                let read = settled(bundle.compiled.decide(subject, *id, Action::Read));
                let decision = if matches!(action, Action::Read) {
                    read.clone()
                } else {
                    settled(bundle.compiled.decide(subject, *id, action))
                };
                let fields = match subject {
                    Subject::User(principal) => crate::delegated::fields(&bundle.fields, principal),
                    Subject::Guest => bundle
                        .compiled
                        .guest_profile()
                        .and_then(|profile| bundle.fields.profile(profile))
                        .map(std::borrow::Cow::Borrowed),
                };
                let fields = fields.as_deref();
                let governance = fields.is_some_and(|fields| fields.governance());
                let removed_rows = fields
                    .filter(|_| collection.name() == core_model::kernel::FIELDS)
                    .map(|fields| fields.removed_rows().iter().copied().collect())
                    .unwrap_or_default();
                let access = fields
                    .map(|fields| fields.access(collection.name()))
                    .unwrap_or_default();
                let readable_identities = bundle.fields.readable_identities(collection.name(), &access);
                let readable: Option<Vec<&crate::compiler::CollectionInput>> =
                    collection.spec.read_through.as_ref().map(|_| {
                        bundle
                            .input
                            .collections
                            .iter()
                            .filter(|other| settled(bundle.compiled.decide(subject, other.id, Action::Read)).allows())
                            .collect()
                    });
                // Kn-dev spec p9/05 R25: a system collection is `root` unless its served
                // definition says otherwise; a user collection never is.
                let root_collections = readable
                    .iter()
                    .flatten()
                    .filter(|other| {
                        other.access.system
                            && bundle
                                .served
                                .get(&other.access.name)
                                .is_none_or(|(_, served)| served.tree.scope == core_model::TreeScope::Root)
                    })
                    .map(|other| other.id)
                    .collect();
                let readable_collections =
                    readable.map(|readable| readable.into_iter().map(|other| other.id).collect());
                let approvals = crate::approvals::is_scoped(collection.name()).then(|| {
                    let admin = match subject {
                        Subject::User(principal) => {
                            crate::delegated::holds(&bundle.input, principal, crate::approvals::MANAGE_APPROVALS)
                        }
                        Subject::Guest => false,
                    };
                    let collections = bundle
                        .input
                        .collections
                        .iter()
                        .filter(|other| !other.access.system)
                        .filter(|other| {
                            matches!(
                                settled(bundle.compiled.decide(subject, other.id, Action::Read)),
                                Decision::All(_)
                            )
                        })
                        .map(|other| other.access.name.clone())
                        .collect();
                    crate::approvals::ApprovalReach { admin, collections }
                });
                Some(FieldDecision {
                    allowed: decision.allows(),
                    decision,
                    access,
                    read: read.allows(),
                    removed_rows,
                    governance,
                    readable_identities,
                    readable_collections,
                    root_collections,
                    approvals,
                })
            })
            .flatten()
    }

    /// A fail-closed write/metadata predicate; read scopes use decision to preserve temporary
    /// unavailability separately from a stable deny during realtime recomputation.
    pub fn allowed(
        &self,
        principal: &Principal,
        stamp: AuthorizationVersion,
        collection: &core_model::Collection,
        action: Action,
    ) -> bool {
        self.decision(principal, stamp, collection, action).unwrap_or(false)
    }

    /// A realtime read scope was already admitted at this immutable bundle. Invalidation,
    /// loss, a new fingerprint or a changed field definition ends that admission lease.
    pub fn current(&self, tenant: TenantId, collection: &core_model::Collection) -> bool {
        let Some(stamp) = collection.authorization_version else {
            return false;
        };
        let Some(generation) = i64::try_from(stamp.generation).ok().and_then(Generation::new) else {
            return false;
        };
        let metadata = MetadataVersion {
            generation,
            input_hash: crate::snapshot::InputHash(stamp.input_hash),
        };
        self.snapshots
            .with_current(tenant, metadata, |bundle| {
                bundle.metadata.version == stamp
                    && bundle
                        .served
                        .get(collection.name())
                        .is_some_and(|(_, expected)| same_metadata(expected, collection))
            })
            .unwrap_or(false)
    }

    /// Extracts a report while the same complete bundle is usable; cached principal permission
    /// bags are never the report's grant source.
    pub fn with_input<R>(&self, tenant: TenantId, read: impl FnOnce(&Input) -> R) -> Option<R> {
        self.snapshots.with_usable(tenant, |bundle, _| read(&bundle.input))
    }

    /// The view admission's bundle check (spec p2/29 annex §2 step 4): the authoritative revision
    /// `revision` must equal the installed generation, not merely reach it, and the SQL profile
    /// must be a compiled profile. A `None` profile is valid and inherits nothing.
    pub fn inspect_view(&self, tenant: TenantId, revision: i64, profile: Option<Uuid>) -> Option<ViewTicket> {
        let build = self.snapshots.begin_build(tenant)?;
        let version = self
            .snapshots
            .with_usable(tenant, |bundle, version| {
                profile
                    .is_none_or(|profile| bundle.input.profiles.contains_key(&profile))
                    .then_some((version, bundle.metadata.version))
            })
            .flatten();
        let (version, stamp) = version?;
        (i64::try_from(version.generation.value()).ok() == Some(revision)).then_some(ViewTicket {
            build,
            version,
            stamp,
        })
    }

    /// Whether nothing invalidated the bundle since [`Self::inspect_view`]: a synchronous check,
    /// with no await under the registry's lock.
    pub fn view_ticket_holds(&self, tenant: TenantId, ticket: &ViewTicket) -> bool {
        self.snapshots.still_current(tenant, ticket.build, ticket.version)
    }

    /// Current profile, API_ACCESS and this served collection's existing system write gate,
    /// observed together with the usable complete bundle stamp.
    pub fn identity_security_write(
        &self,
        tenant: TenantId,
        profile: uuid::Uuid,
        collection: &str,
    ) -> Option<(core_model::AuthorizationVersion, bool)> {
        self.snapshots
            .with_usable(tenant, |bundle, _| {
                let profile = bundle.input.profiles.get(&profile)?;
                let (_, collection) = bundle.served.get(collection)?;
                let permitted = collection
                    .spec
                    .write_permission
                    .as_deref()
                    .is_none_or(|needed| needed.iter().any(|name| profile.permissions.contains(name)));
                Some((
                    bundle.metadata.version,
                    profile.permissions.contains("API_ACCESS") && permitted,
                ))
            })
            .flatten()
    }

    /// P2/17 admission: current profile membership/permissions and their complete bundle
    /// stamp are observed under one publication lock. Never rebuilds or uses cached bags.
    pub fn identity_admission(&self, tenant: TenantId, profile: uuid::Uuid) -> Option<(MetadataVersion, bool, bool)> {
        self.snapshots
            .with_usable(tenant, |bundle, version| {
                bundle.input.profiles.get(&profile).map(|p| {
                    (
                        version,
                        p.permissions.contains("MANAGE_USERS"),
                        p.permissions.contains("API_ACCESS"),
                    )
                })
            })
            .flatten()
    }

    /// Whether a definition write would touch what the bundle removed from this caller's view
    /// (spec p2/24 §6). The governance tier is never refused. `None` while no bundle is usable:
    /// the request's access stage used one a moment ago, and the revision has moved since, so the
    /// answer is not a refusal but a request to try again (`503`), never `403`: a caller who is
    /// allowed must not be told otherwise by a bundle that is only being rebuilt (found by kn-dev
    /// spec p4/11's tests: a module install advances the revision, and the next write raced it).
    pub fn definition_refused(
        &self,
        principal: &Principal,
        collection: &str,
        id: Option<Uuid>,
        sent: Option<&core_metadata::store::Record>,
    ) -> Option<bool> {
        self.snapshots.with_usable(principal.tenant_id, |bundle, _| {
            let Some(fields) = crate::delegated::fields(&bundle.fields, principal) else {
                return true;
            };
            let fields = &*fields;
            if fields.governance() {
                return false;
            }
            let served = |id: Uuid| bundle.served.values().find(|(row, _)| *row == id).map(|(_, c)| c);
            match collection {
                core_model::kernel::FIELDS => {
                    let owner = id
                        .and_then(|row| bundle.input.field_rows.iter().find(|field| field.id == row))
                        .map(|field| field.collection)
                        .or_else(|| {
                            sent.and_then(|sent| sent.get("collectionId"))
                                .and_then(serde_json::Value::as_str)
                                .and_then(|id| Uuid::try_parse(id).ok())
                        })
                        .and_then(served);
                    owner.is_some_and(|owner| {
                        field_access::dependency_refused(fields, owner, sent)
                            || field_access::condition_refused(fields, owner, sent)
                    })
                }
                core_model::kernel::COLLECTIONS => id
                    .and_then(served)
                    .is_some_and(|target| field_access::keys_refused(fields, target, sent)),
                "global-picklists" => {
                    sent.is_none_or(|sent| sent.contains_key("values"))
                        && fields.removed_rows().iter().any(|row| {
                            bundle
                                .input
                                .fields
                                .get(row)
                                .is_some_and(|field| field.pointer("/picklist/global").is_some())
                        })
                }
                _ => false,
            }
        })
    }

    /// Whether `principal` may do `action` on some rows of the collection `name`, as the record gate
    /// and `/api/me/permissions` decide it from this usable compiled bundle: a delegated request
    /// passes only where the caller passes as themself and the delegation side grants the action
    /// (kn-dev spec p5/01 C11). `None` without a usable bundle; `Some(false)` for a collection
    /// the bundle does not serve.
    pub fn allows(&self, principal: &Principal, name: &str, action: Action) -> Option<bool> {
        self.read_fields(principal, &[(name, None)], action)
            .map(|answers| answers[0])
    }

    /// For each `(collection, field)` of `items`: whether `principal` may do `action` on some rows
    /// of the collection ([`Self::allows`]) and, when a field is named, the field is not hidden
    /// to them (the field table's meet for a delegated request). The related lists of a
    /// collection definition are decided this way. `None` without a usable bundle.
    pub fn read_fields(
        &self,
        principal: &Principal,
        items: &[(&str, Option<&str>)],
        action: Action,
    ) -> Option<Vec<bool>> {
        self.snapshots.with_usable(principal.tenant_id, |bundle, _| {
            let mut current = principal.clone();
            current.system_permissions = crate::delegated::held(&bundle.input, principal)
                .into_iter()
                .map(|name| (name, true))
                .collect();
            let table = crate::delegated::fields(&bundle.fields, principal);
            items
                .iter()
                .map(|(name, field)| {
                    let allowed = bundle
                        .input
                        .collections
                        .iter()
                        .find(|collection| collection.access.name == *name)
                        .is_some_and(|collection| {
                            bundle
                                .compiled
                                .decide(Subject::User(&current), collection.id, action)
                                .is_ok_and(|decided| decided.allows())
                        });
                    let hidden = field.is_some_and(|field| {
                        table.as_deref().is_some_and(|table| {
                            table.access(name).restricted().get(field) == Some(&crate::access::Visibility::Hidden)
                        })
                    });
                    allowed && !hidden
                })
                .collect()
        })
    }

    /// Current system/object maps and the field map are decisions from this same usable compiled
    /// bundle: what `/api/me/permissions` reports is what requests enforce.
    pub fn permissions(&self, principal: &Principal) -> Option<serde_json::Value> {
        self.snapshots.with_usable(principal.tenant_id, |bundle, _| {
            let mut current = principal.clone();
            current.system_permissions = crate::delegated::held(&bundle.input, principal)
                .into_iter()
                .map(|name| (name, true))
                .collect();
            let mut objects = serde_json::Map::new();
            let mut fields = serde_json::Map::new();
            let table = crate::delegated::fields(&bundle.fields, principal);
            // `All` or `Conditions`: the caller may do it on some rows, what the shell's buttons
            // need (spec p2/25). A row's own answer comes from the request. One batch for every
            // collection; a refused batch falls back to one decision each.
            let ids: Vec<Uuid> = bundle.input.collections.iter().map(|c| c.id).collect();
            let batch = bundle.compiled.allowed_all(Subject::User(&current), &ids).ok();
            for (at, collection) in bundle.input.collections.iter().enumerate() {
                // `Action::ALL`'s order: create, read, edit, delete.
                let [create, read, edit, delete] = match &batch {
                    Some(batch) => batch[at],
                    None => Action::ALL.map(|action| {
                        bundle
                            .compiled
                            .decide(Subject::User(&current), collection.id, action)
                            .is_ok_and(|decided| decided.allows())
                    }),
                };
                // Kn-dev spec p8/25 R10: entries have no grant; a signed-in user may use them,
                // and each record decides. An agent needs its own grant of the action too.
                let [create, read, edit, delete] = if collection.access.name == crate::record_entries::RECORD_ENTRIES
                    && current.has(crate::delegated::API_ACCESS)
                {
                    match crate::delegated::side(&current) {
                        None => [true; 4],
                        Some(side) => Action::ALL.map(|action| {
                            bundle
                                .compiled
                                .decide(Subject::User(&side), collection.id, action)
                                .is_ok_and(|decided| decided.allows())
                        }),
                    }
                } else {
                    [create, read, edit, delete]
                };
                objects.insert(
                    collection.access.name.clone(),
                    crate::access::Crud {
                        create,
                        read,
                        edit,
                        delete,
                    }
                    .to_json(),
                );
                let Some(served) = bundle.served.get(&collection.access.name).map(|(_, c)| c) else {
                    continue;
                };
                let restricted: serde_json::Map<_, _> = table
                    .as_deref()
                    .map(|table| table.access(&collection.access.name))
                    .unwrap_or_default()
                    .restricted()
                    .iter()
                    .filter(|(name, _)| served.field(name).is_some())
                    .map(|(name, visibility)| (name.clone(), visibility.as_str().into()))
                    .collect();
                if read && !restricted.is_empty() {
                    fields.insert(collection.access.name.clone(), restricted.into());
                }
            }
            let grantable: Vec<_> = bundle
                .input
                .catalog
                .iter()
                .filter(|entry| !entry.platform_only)
                .map(|entry| entry.name.as_str())
                .collect();
            core_identity_data::me::permissions(&current, &grantable, objects, fields)
        })
    }

    /// The internal lifecycle RPC checks the authoritative revision head, rather than using
    /// an old complete cache after another replica has observed a committed revocation.
    ///
    /// A closed bundle is the convergence window after a config event, not an answer (kn-dev
    /// gate run 43640217369: every new tenant's and module install's first seconds answered the
    /// edge `503`, which it turned into denials). Within `wait`, the edge's own call budget:
    ///
    /// 1. A usable bundle at the durable head (and `minimum`) answers.
    /// 2. The identical complete bundle reopens when the head is still its revision, as an
    ///    ordinary config delivery reopens it ([`Snapshots::revalidate_complete`]).
    /// 3. A tenant this replica never built (one provisioned elsewhere a moment ago) is compiled
    ///    once here, one build per tenant however many calls wait for it.
    /// 4. Otherwise the call waits for the follower's own publication.
    ///
    /// `None` when none of it gives a bundle in time.
    pub async fn edge_document(
        &self,
        scope: &TenantScope,
        minimum: Generation,
        wait: std::time::Duration,
    ) -> Result<Option<PolicyDocument>, Refused> {
        let deadline = tokio::time::Instant::now() + wait;
        let (head, status) = crate::loader::head(&self.db, scope).await?;
        if !status.is_routable() {
            return Ok(None);
        }
        // An uncommitted requested generation is not a valid reason to close admission.
        if minimum > head {
            return Ok(None);
        }
        let wanted = head;
        let tenant = scope.id();
        self.snapshots.require_generation(tenant, wanted);
        let serve = || {
            self.snapshots
                .with_usable(tenant, |bundle, metadata| {
                    (metadata.generation >= wanted).then(|| bundle.edge.clone())
                })
                .flatten()
        };
        if let Some(document) = serve() {
            return Ok(Some(document));
        }
        if let Some(ticket) = self.snapshots.begin_build(tenant)
            && self.snapshots.revalidate_complete(ticket, head)
            && let Some(document) = serve()
        {
            return Ok(Some(document));
        }
        if !self.snapshots.has_installed(tenant) {
            let first = self
                .edge_builds
                .lock()
                .is_ok_and(|mut building| building.insert(tenant));
            if first {
                let built = self.rebuild(scope).await;
                if let Ok(mut building) = self.edge_builds.lock() {
                    building.remove(&tenant);
                }
                if let Err(error) = built {
                    tracing::debug!(%tenant, %error, "an edge document's build failed; the follower's own build follows");
                }
            }
        }
        loop {
            if let Some(document) = serve() {
                return Ok(Some(document));
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(None);
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

impl CollectionSnapshotSource for TenantAuthorization {
    fn snapshot(&self, tenant: TenantId) -> Option<Arc<MetadataSnapshot>> {
        self.snapshots.with_usable(tenant, |bundle, _| bundle.metadata.clone())
    }
}

fn same_metadata(expected: &core_model::Collection, actual: &core_model::Collection) -> bool {
    if expected.origin != actual.origin
        || expected.to_many != actual.to_many
        || expected.fields.len() != actual.fields.len()
        || expected.unique_keys != actual.unique_keys
        || expected.range_keys != actual.range_keys
    {
        return false;
    }
    let same = |left, right| match (serde_json::to_value(left), serde_json::to_value(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    };
    if !same(&expected.spec, &actual.spec) {
        return false;
    }
    expected.fields.iter().zip(&actual.fields).all(|(left, right)| {
        match (
            serde_json::to_value((&left.spec, &left.entry)),
            serde_json::to_value((&right.spec, &right.entry)),
        ) {
            (Ok(left), Ok(right)) => left == right,
            _ => false,
        }
    })
}

fn target(delivery: &core_events::ConfigDelivery) -> Result<Option<(TenantId, Generation)>, Refused> {
    let Some(changed) = delivery.changed() else {
        return Ok(None);
    };
    if changed.collection == core_tenancy::TENANTS {
        let tenant = TenantId::from_uuid(changed.record_id).map_err(refused)?;
        if delivery.tenant().is_some_and(|bound| bound != tenant) {
            return Err(refused("tenant lifecycle notification binding mismatch"));
        }
        return Ok(Some((tenant, Generation::default())));
    }
    if changed.collection == core_events::authz::AUTHZ_GENERATIONS {
        let tenant = delivery
            .tenant()
            .ok_or_else(|| refused("authorization revision missing tenant binding"))?;
        if changed.record_id != tenant.as_uuid() {
            return Err(refused("authorization revision tenant mismatch"));
        }
        let generation = changed
            .version
            .and_then(Generation::new)
            .ok_or_else(|| refused("invalid authorization revision notification"))?;
        return Ok(Some((tenant, generation)));
    }
    if core_events::authz::follower_input(&changed.collection) {
        let tenant = delivery
            .tenant()
            .ok_or_else(|| refused("authorization input missing tenant binding"))?;
        return Ok(Some((tenant, Generation::default())));
    }
    Ok(None)
}

#[cfg(test)]
mod notification_tests {
    use super::*;
    use kn_nats::config::ConfigChange;

    #[test]
    fn tenant_lifecycle_requires_matching_explicit_binding() {
        let tenant = TenantId::generate();
        let foreign = TenantId::generate();
        for envelope in [Some(tenant), None] {
            let delivery = kn_nats::testing::config_delivery(
                core_tenancy::TENANTS,
                envelope,
                tenant.as_uuid(),
                ConfigChange::Updated,
            );
            assert_eq!(target(&delivery).unwrap(), Some((tenant, Generation::default())));
        }
        let mismatched = kn_nats::testing::config_delivery(
            core_tenancy::TENANTS,
            Some(tenant),
            foreign.as_uuid(),
            ConfigChange::Updated,
        );
        assert!(
            target(&mismatched).is_err(),
            "foreign record identity cannot invalidate or restore a tenant"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kn_nats::config::ConfigChange;

    /// Spec p4/06 C8: an install's change reaches the follower, bound to its tenant, so the edge
    /// document's `moduleRoutes` follow `kn.config.tenant-modules.changed.<tenantId>` (rule 3).
    #[test]
    fn tenant_modules_is_an_input() {
        assert!(TenantAuthorization::INPUT_NAMES.contains(&"tenant-modules"));
        assert_eq!(
            TenantAuthorization::INPUT_NAMES[0],
            core_events::authz::AUTHZ_GENERATIONS,
            "the first name handles a full reload"
        );
        let tenant = TenantId::generate();
        let install = uuid::Uuid::now_v7();
        let delivery =
            kn_nats::testing::config_delivery("tenant-modules", Some(tenant), install, ConfigChange::Updated);
        assert_eq!(target(&delivery).unwrap(), Some((tenant, Generation::default())));
        let unbound = kn_nats::testing::config_delivery("tenant-modules", None, install, ConfigChange::Updated);
        assert!(target(&unbound).is_err(), "an install's change names its tenant");
        // It is no compiler input: only the transactions that change the served set advance the
        // revision, with `core_events::authz::advance`.
        assert!(!core_events::authz::compiler_input("tenant-modules"));
    }
}
