//! Lifecycle-owned complete authorization bundles. Public request paths only read a usable
//! bundle; loading and compilation are explicit startup/config operations.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_identity_data::me::Principal;
use core_model::{AuthorizationVersion, SystemCollectionRegistry};
use core_query::{CollectionSnapshotSource, MetadataSnapshot};
use kn_db::{Db, TenantId, TenantScope};
use uuid::Uuid;

use crate::access::Action;
use crate::compiler::{Compiled, Input, Refused};
use crate::snapshot::{Generation, MetadataVersion, RecoveryTicket, Snapshots};
use crate::tenant_edge::PolicyDocument;

#[derive(Debug)]
struct Bundle {
    compiled: Compiled,
    input: Input,
    metadata: Arc<MetadataSnapshot>,
    edge: PolicyDocument,
    served: BTreeMap<String, (Uuid, core_model::Collection)>,
}

/// The same gate owns policies, grants, and the exact served metadata. No request can fill
/// this cache or keep a compiled authorizer after the follower invalidates it.
#[derive(Debug)]
pub struct TenantAuthorization {
    db: Db,
    nats: kn_nats::Nats,
    registry: SystemCollectionRegistry,
    snapshots: Snapshots<Bundle>,
    deliveries: kn_nats::config::ConfigRegistry<()>,
    /// True while [`Self::load_all`] runs: a delivery that finds the follower closed then leaves
    /// its tenant to the resynchronization's final sweep instead of failing.
    resyncing: std::sync::atomic::AtomicBool,
    /// Test seam: called once per tenant build, after its ticket and before its inputs load, so
    /// a test can supersede the build the way a config event would.
    #[cfg(any(test, feature = "testing"))]
    mid_build: std::sync::Mutex<Option<BuildHook>>,
    #[cfg(any(test, feature = "testing"))]
    full_builds: std::sync::Mutex<BTreeMap<TenantId, u64>>,
}

/// A tenant superseded during a resynchronization is built again this many times, and the final
/// sweep of still-closed tenants runs this many passes, before the newer observations own them.
const RESYNC_ATTEMPTS: u32 = 3;
const RESYNC_SWEEPS: u32 = 3;

/// The test seam of [`TenantAuthorization::on_build`].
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

impl TenantAuthorization {
    /// Explicit service wiring; construction begins closed until follower resynchronization.
    pub fn new(db: Db, registry: SystemCollectionRegistry, nats: kn_nats::Nats) -> Self {
        Self {
            db,
            nats,
            registry,
            snapshots: Snapshots::default(),
            deliveries: kn_nats::config::ConfigRegistry::new(()),
            resyncing: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(test, feature = "testing"))]
            mid_build: Default::default(),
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
    /// or past it costs nothing. Otherwise the tenant is closed to that minimum, exactly as a
    /// config event closes it, and the call waits up to `wait` for the matching publication.
    /// `true` when the bundle is usable at `head` or newer.
    pub async fn at_least(&self, tenant: TenantId, head: i64, wait: std::time::Duration) -> bool {
        let Some(minimum) = Generation::new(head) else {
            return true;
        };
        if self
            .snapshots
            .with_usable(tenant, |_, version| version.generation >= minimum)
            .unwrap_or(false)
        {
            return true;
        }
        // Closed to this revision already: a second invalidation would only cancel the rebuild
        // that is publishing it, and every waiting request would do it again.
        if !self.snapshots.watermark(tenant).is_some_and(|closed| closed >= minimum) {
            self.invalidate(tenant, minimum);
        }
        self.settled(tenant, wait).await
    }

    /// [`Self::at_least`] for a revision somebody else asked for (the edge's `minGeneration`):
    /// only a revision the database actually holds is waited for. One above the durable head
    /// does not exist yet; closing the tenant to it could never be reopened, so it answers
    /// `false` and changes nothing.
    pub async fn at_least_requested(
        &self,
        scope: &kn_db::TenantScope,
        minimum: i64,
        wait: std::time::Duration,
    ) -> bool {
        let Ok((head, _)) = crate::loader::head(&self.db, scope).await else {
            return false;
        };
        if i64::try_from(head.value()).map_or(true, |head| minimum > head) {
            return false;
        }
        self.at_least(scope.id(), minimum, wait).await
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
    pub const INPUT_NAMES: [&'static str; 10] = [
        "authz-generations",
        "tenants",
        "profiles",
        "profile-system-permissions",
        "profile-object-permissions",
        "permissions",
        "collections",
        "fields",
        "field-types",
        "global-picklists",
    ];

    /// Closes the affected tenant synchronously before SQL work in any config handler.
    /// Malformed authorization notifications close the follower and cannot reopen it.
    pub fn observe(&self, delivery: &core_events::ConfigDelivery) -> Result<(), Refused> {
        if delivery.is_reloaded() {
            self.follower_lost();
            return Ok(());
        }
        match target(delivery) {
            Ok(Some((tenant, minimum))) => {
                if !self.deliveries.has_applied_or_pending(delivery) {
                    self.invalidate(tenant, minimum);
                }
            }
            Ok(None) => {}
            Err(error) => {
                self.follower_lost();
                return Err(error);
            }
        }
        Ok(())
    }

    /// Startup/full resynchronization reads the authoritative tenant list, including each
    /// tenant's current scope. It never publishes a partial tenant bundle.
    ///
    /// A tenant whose build is superseded by a newer observation does not fail the
    /// resynchronization: that observation's own handler rebuilds it, and the final sweep rebuilds
    /// any tenant still closed when the loop ends. Failing it instead would restart the consumer
    /// and the whole resynchronization, which under a stream of events never completes.
    pub async fn load_all(&self) -> Result<(), Refused> {
        self.resyncing.store(true, std::sync::atomic::Ordering::SeqCst);
        let outcome = self.resynchronize().await;
        self.resyncing.store(false, std::sync::atomic::Ordering::SeqCst);
        outcome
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
        if self.snapshots.revalidate_complete(ticket, head) {
            return Ok(true);
        }
        // A mismatch is not permission to reuse an old bundle. The existing full build
        // captures its own ticket and publishes only complete authoritative SQL inputs.
        self.rebuild(scope).await
    }

    /// Loads and validates one complete bundle. An invalidation during either await or pure
    /// compilation makes the captured ticket obsolete and prevents publication.
    pub async fn rebuild(&self, scope: &TenantScope) -> Result<bool, Refused> {
        self.invalidate(scope.id(), Generation::default());
        let ticket = self
            .snapshots
            .begin_build(scope.id())
            .ok_or_else(|| refused("authorization follower unavailable"))?;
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
        let loaded = crate::loader::load(&self.db, scope, &self.registry).await?;
        if !loaded.status.is_routable() {
            return Ok(false);
        }
        let compiled = Compiled::compile(&loaded.input)?;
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
        let edge = PolicyDocument::compile(&loaded.input, version)?;
        Ok(self.snapshots.publish_complete(
            ticket,
            version,
            Bundle {
                compiled,
                input: loaded.input,
                metadata,
                edge,
                served: served
                    .into_iter()
                    .map(|(id, collection)| (collection.name().to_owned(), (id, collection)))
                    .collect(),
            },
        ))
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
        let Some(generation) = i64::try_from(stamp.generation).ok().and_then(Generation::new) else {
            return Some(false);
        };
        let metadata = MetadataVersion {
            generation,
            input_hash: crate::snapshot::InputHash(stamp.input_hash),
        };
        // A bundle other than the one the collection was resolved against (another generation, a
        // changed field definition) is a replica still converging, not a denial: `None`, which
        // callers answer as retryable. Only the compiled decision itself is a stable `false`.
        self.snapshots
            .with_current(principal.tenant_id, metadata, |bundle| {
                if bundle.metadata.version != stamp {
                    return None;
                }
                let (id, expected) = bundle.served.get(collection.name())?;
                if !same_metadata(expected, collection) {
                    return None;
                }
                let decided = if matches!(action, Action::Read) {
                    bundle.compiled.read_allowed(principal, *id)
                } else {
                    bundle.compiled.allowed(principal, *id, action)
                };
                // A refusal denies, but never silently: it is not a policy that said no.
                Some(decided.unwrap_or_else(|error| {
                    tracing::error!(
                        target: "security",
                        event = "authz.error",
                        tenant = %principal.tenant_id,
                        collection = collection.name(),
                        diagnostics = %error,
                        "authorization decision errored; denied"
                    );
                    false
                }))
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

    /// Current system/object maps are decisions from this same usable compiled bundle.
    /// Field grant reporting retains p2/04's display contract until the separate FLS slice.
    pub fn permissions(
        &self,
        principal: &Principal,
        fields: serde_json::Map<String, serde_json::Value>,
    ) -> Option<serde_json::Value> {
        self.snapshots.with_usable(principal.tenant_id, |bundle, _| {
            let mut current = principal.clone();
            current.system_permissions = principal
                .profile_id
                .and_then(|id| bundle.input.profiles.get(&id))
                .map(|profile| profile.permissions.iter().map(|name| (name.clone(), true)).collect())
                .unwrap_or_default();
            let mut objects = serde_json::Map::new();
            let mut fields = fields;
            for collection in &bundle.input.collections {
                let allowed = |action| {
                    bundle
                        .compiled
                        .allowed(&current, collection.id, action)
                        .unwrap_or(false)
                };
                let read = bundle.compiled.read_allowed(&current, collection.id).unwrap_or(false);
                objects.insert(
                    collection.access.name.clone(),
                    crate::access::Crud {
                        create: allowed(Action::Create),
                        read,
                        edit: allowed(Action::Edit),
                        delete: allowed(Action::Delete),
                    }
                    .to_json(),
                );
                if !read {
                    fields.remove(&collection.access.name);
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
    /// This performs no compilation or request-side cache fill.
    pub async fn edge_document(
        &self,
        scope: &TenantScope,
        minimum: Generation,
    ) -> Result<Option<PolicyDocument>, Refused> {
        let mut tx = self.db.begin_tenant_read(scope).await.map_err(refused)?;
        let (head, status): (i64, String) = sqlx::query_as("SELECT a.revision, t.status FROM authz_revision a JOIN tenant t ON t.id = a.tenant_id WHERE a.tenant_id = $1")
            .bind(scope.id().as_uuid())
            .fetch_one(tx.conn())
            .await
            .map_err(refused)?;
        let status: kn_service::TenantStatus = status.parse().map_err(refused)?;
        let head = Generation::new(head).ok_or_else(|| refused("invalid durable authorization revision"))?;
        tx.rollback().await.map_err(refused)?;
        if !status.is_routable() {
            return Ok(None);
        }
        Ok(self
            .snapshots
            .with_usable(scope.id(), |bundle, metadata| {
                (metadata.generation >= minimum.max(head)).then(|| bundle.edge.clone())
            })
            .flatten())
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
    if core_events::authz::compiler_input(&changed.collection) {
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
