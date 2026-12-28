//! Tenant snapshot publication barrier (p2/14).
//!
//! This state machine is independent of SQL and NATS. The config follower owns mutation;
//! requests may raise a durable generation fence and evaluate through [`Snapshots::with_current`]. A retained snapshot
//! is diagnostic data after invalidation, never an authorization fallback.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use kn_db::TenantId;

/// Largest revision JSON can transport without loss.
pub const MAX_GENERATION: u64 = 9_007_199_254_740_991;

/// A durable committed tenant revision, bounded by the protocol.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Generation(u64);

impl Generation {
    /// Refuses negative and non-JSON-safe database values.
    pub fn new(value: i64) -> Option<Self> {
        u64::try_from(value).ok().filter(|v| *v <= MAX_GENERATION).map(Self)
    }

    /// The wire value.
    pub fn value(self) -> u64 {
        self.0
    }
}

/// Fingerprint of the complete authorization-relevant input and served metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputHash(pub [u8; 32]);

/// The registry metadata served with an authorization generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MetadataVersion {
    /// Durable revision read in the same repeatable snapshot.
    pub generation: Generation,
    /// Complete deterministic authorization input fingerprint.
    pub input_hash: InputHash,
}

/// A build's captured tenant, follower epoch and minimum revision. Only this registry
/// creates tickets; a request path cannot manufacture a usable generation.
#[derive(Clone, Copy, Debug)]
pub struct BuildTicket {
    tenant: TenantId,
    epoch: u64,
    watermark: Generation,
    build_epoch: u64,
}

/// Captured loss epoch before authoritative reload and transport verification.
#[derive(Clone, Copy, Debug)]
pub struct RecoveryTicket(u64);

impl BuildTicket {
    /// The local follower epoch captured before asynchronous work. Metadata provenance and
    /// realtime scopes retain it so recovery cannot reuse a pre-loss authorization lease.
    pub fn follower_epoch(self) -> u64 {
        self.epoch
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Publication {
    Partial,
    Complete,
    InitialComplete,
}

#[derive(Debug)]
struct Installed<T> {
    metadata: MetadataVersion,
    value: Arc<T>,
    epoch: u64,
    complete: bool,
}

#[derive(Debug)]
struct TenantState<T> {
    watermark: Generation,
    build_epoch: u64,
    usable: bool,
    installed: Option<Installed<T>>,
    served_metadata: Option<MetadataVersion>,
    #[cfg(any(test, feature = "testing"))]
    publications: u64,
}

impl<T> Default for TenantState<T> {
    fn default() -> Self {
        Self {
            watermark: Generation::default(),
            build_epoch: 0,
            usable: false,
            installed: None,
            served_metadata: None,
            #[cfg(any(test, feature = "testing"))]
            publications: 0,
        }
    }
}

#[derive(Debug)]
struct State<T> {
    epoch: u64,
    follower_ready: bool,
    tenants: BTreeMap<TenantId, TenantState<T>>,
}

/// Shared publication and decision gate. Mutation belongs exclusively to config handlers
/// and their startup/reconnect lifecycle; no lazy/request-side loader exists.
#[derive(Debug)]
pub struct Snapshots<T> {
    state: RwLock<State<T>>,
}

impl<T> Default for Snapshots<T> {
    fn default() -> Self {
        Self {
            state: RwLock::new(State {
                epoch: 0,
                follower_ready: false,
                tenants: BTreeMap::new(),
            }),
        }
    }
}

impl<T> Snapshots<T> {
    /// Marks an observed transport disconnect or replay gap. This closes all decisions
    /// before any rebuild can run. Poison or epoch exhaustion stays permanently closed.
    pub fn follower_lost(&self) {
        if let Ok(mut state) = self.state.write() {
            state.follower_ready = false;
            if let Some(epoch) = state.epoch.checked_add(1) {
                state.epoch = epoch;
            }
            for tenant in state.tenants.values_mut() {
                tenant.usable = false;
            }
        }
    }

    /// Whether no loss was observed since the last resynchronization: the follower is ready and
    /// can still move to a new epoch. A `reloaded` delivery that finds it ready is the periodic
    /// backstop, since every observed loss closes the follower before its `reloaded` arrives.
    pub fn is_ready(&self) -> bool {
        self.state
            .read()
            .is_ok_and(|state| state.follower_ready && state.epoch != u64::MAX)
    }

    /// Captures the current observed-loss epoch. The lifecycle must verify a connected,
    /// subscribed transport after capturing this ticket and before resuming builds.
    pub fn recovery_ticket(&self) -> Option<RecoveryTicket> {
        let state = self.state.read().ok()?;
        (state.epoch != u64::MAX).then_some(RecoveryTicket(state.epoch))
    }

    /// Resumes builds only if no loss was observed during authoritative resynchronization.
    pub fn resume(&self, ticket: RecoveryTicket) -> bool {
        let Ok(mut state) = self.state.write() else {
            return false;
        };
        if state.epoch == u64::MAX || state.epoch != ticket.0 {
            return false;
        }
        state.follower_ready = true;
        true
    }

    /// Whether the follower is still in the recovery epoch `ticket` captured and ready: no loss
    /// was observed since. A rebuild that fails in such an epoch was superseded by a newer
    /// observation of its tenant, not by a lost follower.
    pub fn recovery_holds(&self, ticket: RecoveryTicket) -> bool {
        self.state
            .read()
            .is_ok_and(|state| state.epoch != u64::MAX && state.epoch == ticket.0 && state.follower_ready)
    }

    /// Whether `ticket`'s follower and tenant epochs still hold and `version` is still the
    /// usable bundle: no invalidation, loss or newer publication since the ticket.
    pub fn still_current(&self, tenant: TenantId, ticket: BuildTicket, version: MetadataVersion) -> bool {
        let Ok(state) = self.state.read() else {
            return false;
        };
        let Some(current) = state.tenants.get(&tenant) else {
            return false;
        };
        state.follower_ready
            && state.epoch == ticket.epoch
            && ticket.tenant == tenant
            && current.build_epoch == ticket.build_epoch
            && current.usable
            && current
                .installed
                .as_ref()
                .is_some_and(|installed| installed.metadata == version)
    }

    /// Whether `tenant` has a usable published bundle.
    pub fn is_usable(&self, tenant: TenantId) -> bool {
        self.with_usable(tenant, |_, _| ()).is_some()
    }

    /// Opens compilation after the transport has resynchronized. This never makes old
    /// snapshots usable: each tenant still needs authoritative input and metadata publication.
    pub fn follower_resynchronized(&self) {
        if let Ok(mut state) = self.state.write() {
            // At exhaustion no old ticket can ever safely be reused.
            if state.epoch != u64::MAX {
                state.follower_ready = true;
            }
        }
    }

    /// Whether `tenant` ever had a complete value installed in this follower epoch's state, usable
    /// or not: `false` for a tenant this replica has not built yet.
    pub fn has_installed(&self, tenant: TenantId) -> bool {
        self.state
            .read()
            .ok()
            .and_then(|state| state.tenants.get(&tenant).map(|t| t.installed.is_some()))
            .unwrap_or(false)
    }

    /// Observes an invalidation before starting any asynchronous work. Duplicate/older
    /// deliveries cannot lower a watermark or reopen a previously invalidated generation.
    pub fn invalidate(&self, tenant: TenantId, generation: Generation) {
        if let Ok(mut state) = self.state.write() {
            let tenant = state.tenants.entry(tenant).or_default();
            tenant.watermark = tenant.watermark.max(generation);
            tenant.build_epoch = tenant.build_epoch.saturating_add(1);
            tenant.usable = false;
        }
    }

    /// Raises the minimum observed durable revision atomically. Unlike a config event, this
    /// observation does not supersede an in-flight build: publication already checks the current
    /// watermark, so a build at this revision can still complete and an older one cannot.
    /// Returns true only when the currently usable bundle meets the requested minimum.
    pub fn require_generation(&self, tenant: TenantId, minimum: Generation) -> bool {
        let Ok(mut state) = self.state.write() else {
            return false;
        };
        let ready = state.follower_ready;
        let tenant = state.tenants.entry(tenant).or_default();
        if ready
            && tenant.usable
            && tenant.installed.as_ref().is_some_and(|installed| {
                tenant.served_metadata == Some(installed.metadata)
                    && installed.metadata.generation >= tenant.watermark.max(minimum)
            })
        {
            return true;
        }
        tenant.watermark = tenant.watermark.max(minimum);
        tenant.usable = false;
        false
    }

    /// Captures the build barrier in a ready follower epoch. Startup/new-tenant lifecycle
    /// must first observe its authoritative revision through [`Self::invalidate`].
    pub fn begin_build(&self, tenant: TenantId) -> Option<BuildTicket> {
        let state = self.state.read().ok()?;
        if !state.follower_ready {
            return None;
        }
        let current = state.tenants.get(&tenant)?;
        if current.build_epoch == u64::MAX {
            return None;
        }
        Some(BuildTicket {
            tenant,
            epoch: state.epoch,
            watermark: current.watermark,
            build_epoch: current.build_epoch,
        })
    }

    /// Retickets only an obsolete initial build in the same ready follower epoch. The candidate's
    /// generation must still meet the observed minimum; the caller must freshly read the durable
    /// head and routable status after receiving this ticket before trying to publish it.
    pub(crate) fn begin_initial_retry(&self, previous: BuildTicket, generation: Generation) -> Option<BuildTicket> {
        let state = self.state.read().ok()?;
        if !state.follower_ready || state.epoch != previous.epoch {
            return None;
        }
        let tenant = state.tenants.get(&previous.tenant)?;
        if tenant.installed.is_some()
            || tenant.build_epoch <= previous.build_epoch
            || tenant.build_epoch == u64::MAX
            || generation < tenant.watermark
        {
            return None;
        }
        Some(BuildTicket {
            tenant: previous.tenant,
            epoch: state.epoch,
            watermark: tenant.watermark,
            build_epoch: tenant.build_epoch,
        })
    }

    /// Retickets an obsolete same-head revalidation for the currently installed complete value.
    /// A fresh authoritative head and routable status must be read after this ticket is taken;
    /// [`Self::revalidate_complete`] then checks the publication barriers again.
    pub(crate) fn begin_complete_retry(&self, previous: BuildTicket, head: Generation) -> Option<BuildTicket> {
        let state = self.state.read().ok()?;
        if !state.follower_ready || state.epoch != previous.epoch {
            return None;
        }
        let tenant = state.tenants.get(&previous.tenant)?;
        let installed = tenant.installed.as_ref()?;
        if tenant.build_epoch <= previous.build_epoch
            || tenant.build_epoch == u64::MAX
            || head < previous.watermark
            || head < tenant.watermark
            || installed.metadata.generation != head
            || installed.epoch != previous.epoch
            || !installed.complete
            || tenant.served_metadata != Some(installed.metadata)
        {
            return None;
        }
        Some(BuildTicket {
            tenant: previous.tenant,
            epoch: state.epoch,
            watermark: tenant.watermark,
            build_epoch: tenant.build_epoch,
        })
    }

    /// Records the actual served registry pair. A change immediately closes authorization
    /// until the matching complete snapshot is published.
    pub fn metadata_served(&self, tenant: TenantId, metadata: MetadataVersion) {
        if let Ok(mut state) = self.state.write() {
            let tenant = state.tenants.entry(tenant).or_default();
            if tenant.served_metadata != Some(metadata) {
                tenant.usable = false;
                tenant.served_metadata = Some(metadata);
            }
        }
    }

    /// Atomically publishes a complete schema/entities/policy value only when its snapshot
    /// revision meets every current barrier. Refusal leaves admission closed.
    pub fn publish(&self, ticket: BuildTicket, metadata: MetadataVersion, value: T) -> bool {
        self.publish_inner(ticket, metadata, Arc::new(value), Publication::Partial)
    }

    /// Publishes metadata and policies together when the served registry is contained in the
    /// value itself. An obsolete build cannot replace either half of a newer usable bundle.
    pub fn publish_complete(&self, ticket: BuildTicket, metadata: MetadataVersion, value: T) -> bool {
        self.publish_inner(ticket, metadata, Arc::new(value), Publication::Complete)
    }

    /// Publish the complete initial candidate only after the durable generation is verified and
    /// only if no competing bundle has been installed. The usual epoch and watermark gates still
    /// apply, atomically with the competing-installation check.
    pub(crate) fn publish_initial_complete(
        &self,
        ticket: BuildTicket,
        metadata: MetadataVersion,
        observed_head: Generation,
        value: Arc<T>,
    ) -> bool {
        observed_head == metadata.generation
            && self.publish_inner(ticket, metadata, value, Publication::InitialComplete)
    }

    fn publish_inner(
        &self,
        ticket: BuildTicket,
        metadata: MetadataVersion,
        value: Arc<T>,
        publication: Publication,
    ) -> bool {
        let complete = publication != Publication::Partial;
        let Ok(mut state) = self.state.write() else {
            return false;
        };
        if !state.follower_ready || state.epoch != ticket.epoch {
            return false;
        }
        let Some(tenant) = state.tenants.get_mut(&ticket.tenant) else {
            return false;
        };
        if ticket.build_epoch != tenant.build_epoch
            || metadata.generation < ticket.watermark
            || metadata.generation < tenant.watermark
            || (!complete && tenant.served_metadata != Some(metadata))
            || (publication == Publication::InitialComplete && tenant.installed.is_some())
            || tenant
                .installed
                .as_ref()
                .is_some_and(|old| metadata.generation < old.metadata.generation)
        {
            return false;
        }
        if complete {
            tenant.served_metadata = Some(metadata);
        }
        tenant.installed = Some(Installed {
            metadata,
            value,
            epoch: ticket.epoch,
            complete,
        });
        tenant.usable = true;
        #[cfg(any(test, feature = "testing"))]
        {
            tenant.publications = tenant.publications.saturating_add(1);
        }
        true
    }

    /// Ordinary config lifecycle only: reopen the identical complete value after an
    /// authoritative same-head read. This never moves a bundle across follower epochs.
    /// Full recovery must use publish_complete after loading all inputs again.
    pub(crate) fn revalidate_complete(&self, ticket: BuildTicket, head: Generation) -> bool {
        let Ok(mut state) = self.state.write() else {
            return false;
        };
        if !state.follower_ready || state.epoch != ticket.epoch {
            return false;
        }
        let Some(tenant) = state.tenants.get_mut(&ticket.tenant) else {
            return false;
        };
        let Some(installed) = tenant.installed.as_ref() else {
            return false;
        };
        if ticket.build_epoch != tenant.build_epoch
            || head < ticket.watermark
            || head < tenant.watermark
            || installed.metadata.generation != head
            || installed.epoch != ticket.epoch
            || !installed.complete
            || tenant.served_metadata != Some(installed.metadata)
        {
            return false;
        }
        tenant.usable = true;
        #[cfg(any(test, feature = "testing"))]
        {
            tenant.publications = tenant.publications.saturating_add(1);
        }
        true
    }

    /// Test-only observation at the actual successful install point. It never changes
    /// admission, tickets, retry timing or publication order, and observes closed entries too.
    #[cfg(any(test, feature = "testing"))]
    pub fn publication_count(&self, tenant: TenantId) -> Option<u64> {
        let state = self.state.read().ok()?;
        Some(state.tenants.get(&tenant)?.publications)
    }

    /// Reads a usable complete bundle without request-side filling. Intended to extract
    /// immutable served metadata or reports; authorization itself still rechecks the resolved
    /// bundle stamp through [`Self::with_current`]. No reference to the bundle can escape.
    pub fn with_usable<R>(&self, tenant: TenantId, read: impl FnOnce(&T, MetadataVersion) -> R) -> Option<R> {
        let state = self.state.read().ok()?;
        if !state.follower_ready {
            return None;
        }
        let tenant = state.tenants.get(&tenant)?;
        let installed = tenant.installed.as_ref()?;
        if !tenant.usable
            || tenant.served_metadata != Some(installed.metadata)
            || installed.metadata.generation < tenant.watermark
        {
            return None;
        }
        Some(read(&installed.value, installed.metadata))
    }

    /// Evaluates only while the follower and tenant remain usable and the resolved
    /// collection's metadata matches. The read lock covers the decision itself, so an Arc
    /// fetched before invalidation cannot authorize afterwards. No snapshot escapes.
    pub fn with_current<R>(
        &self,
        tenant: TenantId,
        metadata: MetadataVersion,
        decide: impl FnOnce(&T) -> R,
    ) -> Option<R> {
        let state = self.state.read().ok()?;
        if !state.follower_ready {
            return None;
        }
        let tenant = state.tenants.get(&tenant)?;
        let installed = tenant.installed.as_ref()?;
        if !tenant.usable
            || installed.metadata != metadata
            || tenant.served_metadata != Some(metadata)
            || installed.metadata.generation < tenant.watermark
        {
            return None;
        }
        Some(decide(&installed.value))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use uuid::Uuid;

    fn tenant() -> TenantId {
        TenantId::from_uuid(Uuid::now_v7()).unwrap()
    }

    fn metadata(revision: i64, hash: u8) -> MetadataVersion {
        MetadataVersion {
            generation: Generation::new(revision).unwrap(),
            input_hash: InputHash([hash; 32]),
        }
    }

    fn install(snapshots: &Snapshots<bool>, tenant: TenantId, pair: MetadataVersion, allowed: bool) {
        snapshots.invalidate(tenant, pair.generation);
        let ticket = snapshots.begin_build(tenant).unwrap();
        snapshots.metadata_served(tenant, pair);
        assert!(snapshots.publish(ticket, pair, allowed));
    }

    #[test]
    fn generation_refuses_negative_and_non_json_safe_values() {
        assert!(Generation::new(-1).is_none());
        assert_eq!(Generation::new(0).unwrap().value(), 0);
        assert_eq!(Generation::new(MAX_GENERATION as i64).unwrap().value(), MAX_GENERATION);
        assert!(Generation::new(MAX_GENERATION as i64 + 1).is_none());
    }

    #[test]
    fn older_build_cannot_reopen_revoked_generation() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let old = metadata(4, 1);
        install(&snapshots, tenant, old, true);
        let slow = snapshots.begin_build(tenant).unwrap();
        snapshots.invalidate(tenant, Generation::new(5).unwrap());
        assert_eq!(snapshots.with_current(tenant, old, |v| *v), None);
        assert!(!snapshots.publish(slow, old, true));
        let current = metadata(5, 2);
        install(&snapshots, tenant, current, false);
        assert!(!snapshots.publish(slow, old, true));
        assert_eq!(snapshots.with_current(tenant, current, |v| *v), Some(false));
    }

    #[test]
    fn a_durable_minimum_does_not_cancel_a_matching_in_flight_build() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let old = metadata(4, 1);
        install(&snapshots, tenant, old, true);
        snapshots.invalidate(tenant, Generation::default());
        let matching = snapshots.begin_build(tenant).unwrap();
        let current = metadata(5, 2);
        assert!(!snapshots.require_generation(tenant, current.generation));
        assert_eq!(snapshots.with_current(tenant, old, |v| *v), None);
        assert!(snapshots.publish_complete(matching, current, false));
        assert!(snapshots.require_generation(tenant, current.generation));
        assert_eq!(snapshots.with_current(tenant, current, |v| *v), Some(false));
    }

    #[test]
    fn a_newer_durable_minimum_refuses_a_stale_build_and_cannot_reopen_after_loss() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let old = metadata(4, 1);
        install(&snapshots, tenant, old, true);
        let stale = snapshots.begin_build(tenant).unwrap();
        let next = metadata(5, 2);
        assert!(!snapshots.require_generation(tenant, next.generation));
        assert!(!snapshots.publish_complete(stale, old, true));
        let matching = snapshots.begin_build(tenant).unwrap();
        snapshots.follower_lost();
        assert!(!snapshots.require_generation(tenant, next.generation));
        assert!(!snapshots.publish_complete(matching, next, false));
        assert_eq!(snapshots.with_usable(tenant, |v, _| *v), None);
    }

    /// Spec p2/14 → The backstop refreshes in place: only a follower with no observed loss is
    /// ready, so only its `reloaded` is the backstop.
    #[test]
    fn ready_means_resynchronized_with_no_loss_since() {
        let snapshots = Snapshots::<bool>::default();
        assert!(!snapshots.is_ready(), "a new follower has not loaded");
        snapshots.follower_resynchronized();
        assert!(snapshots.is_ready());
        snapshots.follower_lost();
        assert!(!snapshots.is_ready(), "an observed loss closes it until it resumes");
        assert!(snapshots.resume(snapshots.recovery_ticket().unwrap()));
        assert!(snapshots.is_ready());
    }

    /// Spec p2/14 → The backstop refreshes in place: a build begun on an open tenant keeps the old
    /// bundle usable until the new one publishes, and a close observed meanwhile refuses it.
    #[test]
    fn an_in_place_build_keeps_the_bundle_until_it_publishes() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let old = metadata(4, 1);
        install(&snapshots, tenant, old, true);
        let refresh = snapshots.begin_build(tenant).unwrap();
        assert_eq!(
            snapshots.with_current(tenant, old, |v| *v),
            Some(true),
            "open while it compiles"
        );
        snapshots.metadata_served(tenant, old);
        assert!(snapshots.publish(refresh, old, false));
        assert_eq!(snapshots.with_current(tenant, old, |v| *v), Some(false));
        let stale = snapshots.begin_build(tenant).unwrap();
        snapshots.invalidate(tenant, Generation::new(5).unwrap());
        assert!(
            !snapshots.publish(stale, old, true),
            "the close stands over the older build"
        );
        assert_eq!(snapshots.with_current(tenant, old, |v| *v), None);
    }

    #[test]
    fn loss_during_recovery_cannot_be_undone_by_old_reload_completion() {
        let snapshots = Snapshots::<bool>::default();
        let old = snapshots.recovery_ticket().unwrap();
        snapshots.follower_lost();
        assert!(!snapshots.resume(old));
        let tenant = tenant();
        snapshots.invalidate(tenant, Generation::default());
        assert!(snapshots.begin_build(tenant).is_none());
        let current = snapshots.recovery_ticket().unwrap();
        assert!(snapshots.resume(current));
        assert!(snapshots.begin_build(tenant).is_some());
    }

    #[test]
    fn complete_bundle_publication_rejects_old_work_without_replacing_current_metadata() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        snapshots.invalidate(tenant, Generation::new(1).unwrap());
        let old = snapshots.begin_build(tenant).unwrap();
        assert!(snapshots.publish_complete(old, metadata(1, 1), true));
        snapshots.invalidate(tenant, Generation::new(2).unwrap());
        let new = snapshots.begin_build(tenant).unwrap();
        assert!(snapshots.publish_complete(new, metadata(2, 2), false));
        assert!(!snapshots.publish_complete(old, metadata(1, 1), true));
        assert_eq!(snapshots.with_current(tenant, metadata(2, 2), |v| *v), Some(false));
        snapshots.follower_lost();
        assert!(!snapshots.publish_complete(new, metadata(2, 2), true));
        assert_eq!(snapshots.with_current(tenant, metadata(2, 2), |v| *v), None);
    }

    #[test]
    fn matching_registry_is_required_before_publication_and_each_decision() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let pair = metadata(3, 1);
        snapshots.invalidate(tenant, pair.generation);
        let ticket = snapshots.begin_build(tenant).unwrap();
        assert!(!snapshots.publish(ticket, pair, true));
        snapshots.metadata_served(tenant, metadata(3, 2));
        assert!(!snapshots.publish(ticket, pair, true));
        snapshots.metadata_served(tenant, pair);
        assert!(snapshots.publish(ticket, pair, true));
        assert_eq!(snapshots.with_current(tenant, metadata(3, 2), |v| *v), None);
        snapshots.metadata_served(tenant, metadata(4, 1));
        assert_eq!(snapshots.with_current(tenant, pair, |v| *v), None);
    }

    #[test]
    fn disconnect_before_revoke_denies_until_current_resync() {
        let snapshots = Snapshots::default();
        let tenant = tenant();
        let pair = metadata(1, 1);
        assert!(snapshots.begin_build(tenant).is_none());
        snapshots.follower_resynchronized();
        install(&snapshots, tenant, pair, true);
        let old_epoch = snapshots.begin_build(tenant).unwrap();
        snapshots.follower_lost();
        assert_eq!(snapshots.with_current(tenant, pair, |v| *v), None);
        assert!(!snapshots.publish(old_epoch, pair, true));
        snapshots.invalidate(tenant, Generation::new(2).unwrap());
        snapshots.follower_resynchronized();
        assert!(!snapshots.publish(old_epoch, pair, true));
        assert_eq!(snapshots.with_current(tenant, pair, |v| *v), None);
        install(&snapshots, tenant, metadata(2, 2), false);
        assert_eq!(snapshots.with_current(tenant, metadata(2, 2), |v| *v), Some(false));
    }

    #[test]
    fn duplicate_and_out_of_order_notifications_never_lower_watermark() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        snapshots.invalidate(tenant, Generation::new(9).unwrap());
        snapshots.invalidate(tenant, Generation::new(8).unwrap());
        let ticket = snapshots.begin_build(tenant).unwrap();
        snapshots.metadata_served(tenant, metadata(8, 1));
        assert!(!snapshots.publish(ticket, metadata(8, 1), true));
        install(&snapshots, tenant, metadata(9, 2), false);
        snapshots.invalidate(tenant, Generation::new(9).unwrap());
        assert_eq!(snapshots.with_current(tenant, metadata(9, 2), |v| *v), None);
        assert!(!snapshots.publish(ticket, metadata(8, 1), true));
    }

    #[test]
    fn tenant_invalidation_does_not_rebuild_or_authorize_another_tenant() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let a = tenant();
        let b = tenant();
        let pair = metadata(1, 1);
        install(&snapshots, a, pair, true);
        install(&snapshots, b, pair, false);
        snapshots.invalidate(a, Generation::new(2).unwrap());
        assert_eq!(snapshots.with_current(a, pair, |v| *v), None);
        assert_eq!(snapshots.with_current(b, pair, |v| *v), Some(false));
        assert_eq!(snapshots.with_current(tenant(), pair, |v| *v), None);
    }

    #[test]
    fn a_standard_config_invalidation_cancels_work_before_durable_notification_arrives() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let old = metadata(4, 1);
        install(&snapshots, tenant, old, true);
        let old_work = snapshots.begin_build(tenant).unwrap();
        // A profiles/fields event has a metadata version, not the shared tenant revision.
        // Invalidate immediately while the authoritative revision notification is in flight.
        snapshots.invalidate(tenant, Generation::default());
        assert!(!snapshots.publish(old_work, old, true));
        assert_eq!(snapshots.with_current(tenant, old, |v| *v), None);
        let current = metadata(5, 2);
        install(&snapshots, tenant, current, false);
        assert_eq!(snapshots.with_current(tenant, current, |v| *v), Some(false));
    }
    #[test]
    fn same_head_revalidation_preserves_complete_value_and_rejects_stale_tickets() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let pair = metadata(4, 1);
        snapshots.invalidate(tenant, pair.generation);
        let first = snapshots.begin_build(tenant).unwrap();
        assert!(snapshots.publish_complete(first, pair, vec![1u8, 2]));
        let pointer = snapshots.with_current(tenant, pair, |v| v.as_ptr()).unwrap();
        snapshots.invalidate(tenant, Generation::default());
        let ticket = snapshots.begin_build(tenant).unwrap();
        assert!(!snapshots.revalidate_complete(ticket, Generation::new(5).unwrap()));
        assert!(!snapshots.revalidate_complete(ticket, Generation::new(3).unwrap()));
        assert_eq!(snapshots.with_current(tenant, pair, |_| ()), None);
        assert!(snapshots.revalidate_complete(ticket, pair.generation));
        assert_eq!(snapshots.with_current(tenant, pair, |v| v.as_ptr()), Some(pointer));
        assert!(snapshots.begin_complete_retry(ticket, pair.generation).is_none());
        snapshots.invalidate(tenant, pair.generation);
        assert!(!snapshots.revalidate_complete(ticket, pair.generation));
        let retry = snapshots.begin_complete_retry(ticket, pair.generation).unwrap();
        assert_eq!(snapshots.with_current(tenant, pair, |_| ()), None);
        assert!(!snapshots.revalidate_complete(retry, Generation::new(5).unwrap()));
        snapshots.invalidate(tenant, pair.generation);
        assert!(!snapshots.revalidate_complete(retry, pair.generation));
        let retry_again = snapshots.begin_complete_retry(retry, pair.generation).unwrap();
        assert!(snapshots.revalidate_complete(retry_again, pair.generation));
        assert_eq!(snapshots.with_current(tenant, pair, |v| v.as_ptr()), Some(pointer));
        snapshots.invalidate(tenant, pair.generation);
        let pending = snapshots.begin_build(tenant).unwrap();
        snapshots.invalidate(tenant, Generation::new(5).unwrap());
        assert!(!snapshots.revalidate_complete(pending, pair.generation));
        assert!(snapshots.begin_complete_retry(pending, pair.generation).is_none());
        assert!(
            snapshots
                .begin_complete_retry(pending, Generation::new(5).unwrap())
                .is_none()
        );
        let current = snapshots.begin_build(tenant).unwrap();
        assert!(!snapshots.revalidate_complete(current, pair.generation));
    }

    #[test]
    fn initial_retry_checks_head_epoch_and_competing_installation() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let initial = metadata(4, 1);
        let newer = metadata(5, 2);
        snapshots.invalidate(tenant, initial.generation);
        let first = snapshots.begin_build(tenant).unwrap();
        let candidate = Arc::new("initial");

        // An obsolete ticket cannot publish. A refreshed ticket is still closed while SQL is read.
        snapshots.invalidate(tenant, initial.generation);
        assert!(!snapshots.publish_initial_complete(first, initial, initial.generation, candidate.clone()));
        let reticket = snapshots.begin_initial_retry(first, initial.generation).unwrap();
        assert_eq!(snapshots.with_current(tenant, initial, |_| ()), None);
        assert!(!snapshots.publish_initial_complete(reticket, initial, newer.generation, candidate.clone()));

        // A later observation invalidates the new ticket and the newer watermark rejects the
        // older candidate, even if an authoritative read returned the old generation earlier.
        snapshots.invalidate(tenant, newer.generation);
        assert!(!snapshots.publish_initial_complete(reticket, initial, initial.generation, candidate.clone()));
        assert!(snapshots.begin_initial_retry(reticket, initial.generation).is_none());
        let current = snapshots.begin_build(tenant).unwrap();
        snapshots.invalidate(tenant, newer.generation);
        let fresh = snapshots.begin_initial_retry(current, newer.generation).unwrap();
        assert!(snapshots.publish_initial_complete(fresh, newer, newer.generation, Arc::new("matching")));
        assert_eq!(snapshots.with_current(tenant, newer, |value| *value), Some("matching"));

        // Initial-only publication cannot replace a complete bundle, even at the same head.
        assert!(!snapshots.publish_initial_complete(fresh, newer, newer.generation, Arc::new("competing")));
        assert!(snapshots.begin_initial_retry(current, newer.generation).is_none());
        assert_eq!(snapshots.with_current(tenant, newer, |value| *value), Some("matching"));

        let uninstalled = TenantId::generate();
        snapshots.invalidate(uninstalled, initial.generation);
        let before_loss = snapshots.begin_build(uninstalled).unwrap();
        snapshots.invalidate(uninstalled, initial.generation);
        let before_loss_retry = snapshots.begin_initial_retry(before_loss, initial.generation).unwrap();
        snapshots.follower_lost();
        assert!(!snapshots.publish_initial_complete(before_loss_retry, initial, initial.generation, candidate.clone()));
        let recovery = snapshots.recovery_ticket().unwrap();
        assert!(snapshots.resume(recovery));
        assert!(
            snapshots
                .begin_initial_retry(before_loss_retry, initial.generation)
                .is_none()
        );
        assert!(!snapshots.publish_initial_complete(before_loss_retry, initial, initial.generation, candidate));
    }

    #[test]
    fn reuse_cannot_cross_loss_or_restore_partial_or_changed_metadata() {
        let snapshots = Snapshots::default();
        snapshots.follower_resynchronized();
        let tenant = tenant();
        let pair = metadata(4, 1);
        snapshots.invalidate(tenant, pair.generation);
        let first = snapshots.begin_build(tenant).unwrap();
        assert!(!snapshots.revalidate_complete(first, pair.generation));
        assert!(snapshots.publish_complete(first, pair, true));
        snapshots.invalidate(tenant, pair.generation);
        let before_loss = snapshots.begin_build(tenant).unwrap();
        snapshots.invalidate(tenant, pair.generation);
        let retry = snapshots.begin_complete_retry(before_loss, pair.generation).unwrap();
        snapshots.follower_lost();
        assert!(!snapshots.revalidate_complete(before_loss, pair.generation));
        assert!(!snapshots.revalidate_complete(retry, pair.generation));
        assert!(snapshots.begin_complete_retry(before_loss, pair.generation).is_none());
        let recovery = snapshots.recovery_ticket().unwrap();
        assert!(snapshots.resume(recovery));
        assert!(snapshots.begin_complete_retry(before_loss, pair.generation).is_none());
        let after_loss = snapshots.begin_build(tenant).unwrap();
        assert!(!snapshots.revalidate_complete(after_loss, pair.generation));
        assert!(snapshots.publish_complete(after_loss, pair, true));
        snapshots.metadata_served(tenant, metadata(4, 2));
        assert!(!snapshots.revalidate_complete(after_loss, pair.generation));
        snapshots.invalidate(tenant, pair.generation);
        assert!(snapshots.begin_complete_retry(after_loss, pair.generation).is_none());
        snapshots.metadata_served(tenant, pair);
        let partial = snapshots.begin_build(tenant).unwrap();
        assert!(snapshots.publish(partial, pair, true));
        assert!(
            !snapshots.revalidate_complete(partial, pair.generation),
            "partial publication is not complete"
        );
        snapshots.invalidate(tenant, pair.generation);
        assert!(snapshots.begin_complete_retry(partial, pair.generation).is_none());
    }
}
