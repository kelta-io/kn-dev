//! The catalog cache (kn-dev spec p8/37 R7–R15; a security path): the parts of
//! [`crate::parts::Part`] a call read, kept in this process per delegated token until a broadcast
//! says they changed.
//!
//! - **The key is the authority** (R9): the digest of the call's delegated token, the tenant and
//!   the install settings that shape a part. No two tokens share an entry.
//! - **Only catalog parts** (R7): a [`Part`] is the only thing an entry can hold, and only a whole
//!   successful read is stored.
//! - **Broadcasts drop entries** (R11, R11a, R12): [`CatalogCache::on_config`],
//!   [`CatalogCache::on_invalidation`], [`CatalogCache::discarded`] and [`CatalogCache::lost`] are
//!   called by [`crate::wiring`]'s two catalog followers and nowhere else. While either follower is not
//!   synchronized the cache holds nothing and stores nothing.
//! - **A race never stores an old part** (R13): one clock orders every read and every drop. A read
//!   takes a tick before it is sent; a drop marks its tenant, its user or the process with a later
//!   one. A read is stored only when none of its three marks is later than its own tick, in one
//!   step under the lock with the check that both followers are synchronized. Marks outlive the
//!   entries: they go only when no read is running.
//!
//! A stale entry never widens access (R15): core decides every platform read and write with the
//! caller's token on its current state.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::future::BoxFuture;
use kn_nats::Delivery;
use kn_nats::config::ConfigDelivery;
use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

use crate::metrics::{CacheOutcome, Metrics};
use crate::parts::{Part, PartKey};
use crate::platform::ApiError;
use crate::settings::CacheLimits;

/// The authorization revision of a tenant: profiles, grants, permissions, collections, fields and
/// picklists all advance it in the writing transaction.
pub const AUTHZ_GENERATIONS: &str = "authz-generations";
/// A tenant's module installs.
pub const TENANT_MODULES: &str = "tenant-modules";
/// The published module versions.
pub const MODULE_VERSIONS: &str = "module-versions";
/// The tenant's flows.
pub const FLOWS: &str = "flows";
/// The `KN_CONFIG` collections the cache follows (R11).
pub const CONFIG_NAMES: [&str; 4] = [AUTHZ_GENERATIONS, TENANT_MODULES, MODULE_VERSIONS, FLOWS];

const PRINCIPAL_PREFIX: &str = "kn.inval.principal.";
const ORG_NODE_PREFIX: &str = "kn.inval.org-node.";
/// The `KN_INVAL` subjects the cache follows (R11).
pub const INVALIDATION_FILTERS: [&str; 2] = ["kn.inval.principal.>", "kn.inval.org-node.>"];

/// What one part costs beside its value: its keys and its place in the maps.
const PART_OVERHEAD: usize = 384;
/// The most marks kept while reads run; past it the process mark stands for them all, which only
/// keeps more reads out.
const MAX_MARKS: usize = 4_096;

/// The two subscriptions the cache needs (R12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follower {
    /// `KN_CONFIG`.
    Config,
    /// `KN_INVAL`.
    Invalidations,
}

/// The install settings that shape a part (R9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shape {
    /// `max-collections`.
    pub max_collections: usize,
    /// `max-flows`.
    pub max_flows: usize,
    /// `max-action-tools`.
    pub max_action_tools: usize,
}

/// Whose parts (R9).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    /// `PlatformClient::authority_digest`: the SHA-256 of the call's delegated token.
    pub token: [u8; 32],
    /// The call's tenant.
    pub tenant: Uuid,
    /// The call's user, for `kn.inval.principal.<userId>`. One token has one user.
    pub user: Uuid,
    /// The install's bounds.
    pub shape: Shape,
}

impl std::fmt::Debug for Key {
    /// Never the digest, which names a credential.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Key")
            .field("tenant", &self.tenant)
            .finish_non_exhaustive()
    }
}

/// What one request reads: the parts it answers are stored one by one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum What {
    /// One part.
    One(PartKey),
    /// The definitions of these collections, sorted (one `filter[name][in]`).
    Definitions(Vec<String>),
    /// Every definition (R3's last check).
    EveryDefinition,
}

/// The parts one request answered.
pub type Parts = Arc<Vec<(PartKey, Part)>>;

/// Which entries a drop takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    All,
    Tenant(Uuid),
    User(Uuid),
    /// The flows parts of a tenant.
    Flows(Uuid),
    /// Every actions part.
    Actions,
}

impl Scope {
    fn takes(self, key: &Key, part: &PartKey) -> bool {
        match self {
            Self::All => true,
            Self::Tenant(tenant) => key.tenant == tenant,
            Self::User(user) => key.user == user,
            Self::Flows(tenant) => key.tenant == tenant && *part == PartKey::Flows,
            Self::Actions => *part == PartKey::Actions,
        }
    }
}

/// How a shared read ended, for the calls that joined it (R13a).
#[derive(Clone)]
enum Landed {
    /// The platform answered: a part or an error.
    Answer(Result<Parts, ApiError>),
    /// Its caller was cancelled, or reached its own deadline: another sends the read again.
    Abandoned,
}

struct Flight {
    /// The clock when it was sent.
    at: u64,
    landed: watch::Sender<Option<Landed>>,
}

struct Stored {
    part: Part,
    bytes: usize,
    /// The clock when its read was sent.
    at: u64,
    /// When its read was sent.
    read_at: Instant,
    /// Its place in [`State::order`].
    used: u64,
}

/// Whether one subscription hears every event.
#[derive(Clone, Copy, Default)]
struct Hearing {
    now: bool,
    /// The losses seen so far, and how many there were when the last reload began: a loss during
    /// a reload leaves it unsynchronized.
    losses: u64,
    reloaded_at: u64,
}

#[derive(Default)]
struct State {
    config: Hearing,
    invalidations: Hearing,
    /// Orders reads and drops.
    clock: u64,
    /// The last drop that was not limited to a tenant or a user, or loss of synchronization.
    process_mark: u64,
    tenant_marks: HashMap<Uuid, u64>,
    user_marks: HashMap<Uuid, u64>,
    /// The reads running now that noted the clock.
    running: usize,
    entries: HashMap<Key, HashMap<PartKey, Stored>>,
    /// Every stored part, the least recently used first.
    order: BTreeMap<u64, (Key, PartKey)>,
    uses: u64,
    bytes: usize,
    flights: HashMap<(Key, What), Arc<Flight>>,
}

impl State {
    fn synchronized(&self) -> bool {
        self.config.now && self.invalidations.now
    }

    fn hearing(&mut self, follower: Follower) -> &mut Hearing {
        match follower {
            Follower::Config => &mut self.config,
            Follower::Invalidations => &mut self.invalidations,
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Whether nothing that `key` depends on was dropped since `at`.
    fn stands(&self, key: &Key, at: u64) -> bool {
        self.process_mark < at
            && self.tenant_marks.get(&key.tenant).is_none_or(|m| *m < at)
            && self.user_marks.get(&key.user).is_none_or(|m| *m < at)
    }

    fn mark(&mut self, scope: Scope) {
        let now = self.tick();
        if self.running == 0 {
            // No read is out that a mark could keep from being stored.
            return;
        }
        match scope {
            Scope::All | Scope::Actions => self.process_mark = now,
            Scope::Tenant(tenant) | Scope::Flows(tenant) => {
                self.tenant_marks.insert(tenant, now);
            }
            Scope::User(user) => {
                self.user_marks.insert(user, now);
            }
        }
        if self.tenant_marks.len() + self.user_marks.len() > MAX_MARKS {
            self.process_mark = now;
            self.forget_marks();
        }
    }

    fn forget_marks(&mut self) {
        self.tenant_marks.clear();
        self.user_marks.clear();
    }

    fn remove(&mut self, key: &Key, part: &PartKey) {
        let Some(parts) = self.entries.get_mut(key) else {
            return;
        };
        if let Some(stored) = parts.remove(part) {
            self.bytes = self.bytes.saturating_sub(stored.bytes);
            self.order.remove(&stored.used);
        }
        if parts.is_empty() {
            self.entries.remove(key);
        }
    }

    fn drop_scope(&mut self, scope: Scope) {
        self.mark(scope);
        if scope == Scope::All {
            self.clear();
            return;
        }
        let gone: Vec<(Key, PartKey)> = self
            .order
            .values()
            .filter(|(key, part)| scope.takes(key, part))
            .cloned()
            .collect();
        for (key, part) in gone {
            self.remove(&key, &part);
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// Drops `key`'s entry once its oldest part is older than `limits.max_age` (R14).
    fn expire(&mut self, key: &Key, limits: CacheLimits, now: Instant) {
        let old = self.entries.get(key).is_some_and(|parts| {
            parts
                .values()
                .any(|stored| now.duration_since(stored.read_at) > limits.max_age)
        });
        if old {
            let parts: Vec<PartKey> = self
                .entries
                .get(key)
                .map(|parts| parts.keys().cloned().collect())
                .unwrap_or_default();
            for part in parts {
                self.remove(key, &part);
            }
        }
    }

    fn get(&mut self, key: &Key, part: &PartKey) -> Option<Part> {
        self.uses += 1;
        let used = self.uses;
        let stored = self.entries.get_mut(key)?.get_mut(part)?;
        let place = self.order.remove(&stored.used)?;
        stored.used = used;
        self.order.insert(used, place);
        Some(stored.part.clone())
    }

    fn put(
        &mut self,
        key: &Key,
        part: &PartKey,
        value: &Part,
        at: u64,
        read_at: Instant,
        limits: CacheLimits,
    ) {
        // A read sent later already stored this part.
        if self
            .entries
            .get(key)
            .and_then(|parts| parts.get(part))
            .is_some_and(|stored| stored.at > at)
        {
            return;
        }
        self.remove(key, part);
        let bytes = value.weight() + part.weight() + PART_OVERHEAD;
        if bytes > limits.max_bytes / 4 {
            return;
        }
        self.trim(limits.max_bytes - bytes);
        self.uses += 1;
        let used = self.uses;
        self.order.insert(used, (*key, part.clone()));
        self.entries.entry(*key).or_default().insert(
            part.clone(),
            Stored {
                part: value.clone(),
                bytes,
                at,
                read_at,
                used,
            },
        );
        self.bytes += bytes;
    }

    /// Drops the least recently used parts until at most `max_bytes` are held.
    fn trim(&mut self, max_bytes: usize) {
        while self.bytes > max_bytes {
            let Some((_, (key, part))) = self.order.first_key_value() else {
                return;
            };
            let (key, part) = (*key, part.clone());
            self.remove(&key, &part);
        }
    }
}

struct Inner {
    state: Mutex<State>,
    limits: watch::Receiver<CacheLimits>,
    metrics: Metrics,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn limits(&self) -> CacheLimits {
        *self.limits.borrow()
    }
}

/// One process's catalog cache. Clones share it.
#[derive(Clone)]
pub struct CatalogCache(Arc<Inner>);

impl std::fmt::Debug for CatalogCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogCache")
            .field("bytes", &self.bytes())
            .finish_non_exhaustive()
    }
}

impl CatalogCache {
    /// An empty cache bounded by `limits`' current value. It holds nothing until both followers
    /// are [`Self::synchronized`].
    pub fn new(limits: watch::Receiver<CacheLimits>, metrics: Metrics) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            limits,
            metrics,
        }))
    }

    /// The bytes held now.
    pub fn bytes(&self) -> usize {
        self.0.state().bytes
    }

    fn changed(&self, state: &State) {
        self.0.metrics.catalog_cache_bytes(state.bytes);
    }

    // The handlers (rule 3): called from `wiring` alone.

    /// `follower` handled its reload: every event after it reaches this process, unless the
    /// subscription was [`Self::lost`] since the reload began.
    pub fn synchronized(&self, follower: Follower) {
        let mut state = self.0.state();
        let hearing = state.hearing(follower);
        hearing.now = hearing.reloaded_at == hearing.losses;
    }

    /// `follower` begins a reload: everything goes.
    fn reloading(&self, follower: Follower) {
        let mut state = self.0.state();
        let hearing = state.hearing(follower);
        hearing.reloaded_at = hearing.losses;
        state.drop_scope(Scope::All);
        self.changed(&state);
    }

    /// `follower` saw a disconnect or a gap, or stopped (R12): everything goes, and nothing is
    /// kept until it is [`Self::synchronized`] again.
    pub fn lost(&self, follower: Follower) {
        let mut state = self.0.state();
        let hearing = state.hearing(follower);
        hearing.now = false;
        hearing.losses += 1;
        state.drop_scope(Scope::All);
        self.changed(&state);
    }

    /// kn-nats discarded an event it could not read (R11a): it may have been any of R11's.
    pub fn discarded(&self) {
        self.drop_scope(Scope::All);
    }

    /// One `KN_CONFIG` delivery of [`CONFIG_NAMES`] (R11).
    pub fn on_config(&self, delivery: &ConfigDelivery) {
        if delivery.is_reloaded() && delivery.requested_reload().is_none() {
            return self.reloading(Follower::Config);
        }
        let tenant = delivery.tenant().map(|tenant| tenant.as_uuid());
        let name = delivery
            .collection()
            .filter(|_| delivery.requested_reload().is_none());
        self.drop_scope(match (name, tenant) {
            (Some(AUTHZ_GENERATIONS | TENANT_MODULES), Some(tenant)) => Scope::Tenant(tenant),
            (Some(FLOWS), Some(tenant)) => Scope::Flows(tenant),
            (Some(MODULE_VERSIONS), Some(_)) => Scope::Actions,
            // A requested reload, a platform event, or a name this match does not know.
            _ => Scope::All,
        });
    }

    /// One `KN_INVAL` delivery of [`INVALIDATION_FILTERS`] (R11). A subject that names no user, or
    /// a node event of no tenant, drops everything.
    pub fn on_invalidation(&self, delivery: &Delivery) {
        let scope = match delivery {
            Delivery::Reloaded => return self.reloading(Follower::Invalidations),
            Delivery::Message(message) => {
                let subject = message.subject.as_str();
                if let Some(user) = subject.strip_prefix(PRINCIPAL_PREFIX) {
                    Uuid::try_parse(user).map_or(Scope::All, Scope::User)
                } else if subject.starts_with(ORG_NODE_PREFIX)
                    && let kn_nats::Owner::Tenant(tenant) = message.owner
                {
                    Scope::Tenant(tenant.as_uuid())
                } else {
                    Scope::All
                }
            }
        };
        self.drop_scope(scope);
    }

    /// The bounds changed (`McpSettings::apply` ran): what is over them goes now.
    pub fn on_limits(&self) {
        let limits = self.0.limits();
        let mut state = self.0.state();
        if limits.is_off() {
            state.clear();
        } else {
            state.trim(limits.max_bytes);
        }
        self.changed(&state);
    }

    fn drop_scope(&self, scope: Scope) {
        let mut state = self.0.state();
        state.drop_scope(scope);
        self.changed(&state);
    }

    // The calls.

    /// The definitions of `names` that are held for `key`.
    pub fn held_definitions(&self, key: &Key, names: &[String]) -> Vec<(PartKey, Part)> {
        let limits = self.0.limits();
        let mut state = self.0.state();
        if limits.is_off() || !state.synchronized() {
            return Vec::new();
        }
        state.expire(key, limits, Instant::now());
        names
            .iter()
            .filter_map(|name| {
                let part = PartKey::Definition(name.clone());
                state.get(key, &part).map(|value| (part, value))
            })
            .collect()
    }

    /// `what` for `key`: the held part, the answer of the same read already running, or a read
    /// this call sends with `send` (R13a). With `fresh` (R8, R10) it always sends, and stores what
    /// it read. A call that joins waits no longer than its own `deadline`.
    pub async fn read<'a, F>(
        &self,
        key: &Key,
        what: &What,
        fresh: bool,
        deadline: Option<Instant>,
        send: F,
    ) -> (Result<Parts, ApiError>, CacheOutcome)
    where
        F: Fn() -> BoxFuture<'a, Result<Vec<(PartKey, Part)>, ApiError>>,
    {
        loop {
            let mut joined = match self.step(key, what, fresh) {
                Step::Hit(parts) => return (Ok(parts), CacheOutcome::Hit),
                Step::Bypass => return (send().await.map(Arc::new), CacheOutcome::Bypass),
                Step::Lead(lead) => {
                    let outcome = if fresh {
                        CacheOutcome::Recheck
                    } else {
                        CacheOutcome::Miss
                    };
                    return (lead.land(send().await.map(Arc::new)), outcome);
                }
                Step::Join(joined) => joined,
            };
            let landed = async {
                joined
                    .wait_for(Option::is_some)
                    .await
                    .map_or(Landed::Abandoned, |landed| {
                        landed.clone().unwrap_or(Landed::Abandoned)
                    })
            };
            let landed = match deadline {
                Some(deadline) => match tokio::time::timeout_at(deadline, landed).await {
                    Ok(landed) => landed,
                    Err(_) => return (Err(ApiError::Timeout), CacheOutcome::Joined),
                },
                None => landed.await,
            };
            if let Landed::Answer(answer) = landed {
                return (answer, CacheOutcome::Joined);
            }
        }
    }

    fn step(&self, key: &Key, what: &What, fresh: bool) -> Step {
        let limits = self.0.limits();
        let mut state = self.0.state();
        if limits.is_off() || !state.synchronized() {
            return Step::Bypass;
        }
        let now = Instant::now();
        let flight = (*key, what.clone());
        if !fresh {
            state.expire(key, limits, now);
            if let What::One(part) = what
                && let Some(value) = state.get(key, part)
            {
                return Step::Hit(Arc::new(vec![(part.clone(), value)]));
            }
            if let Some(running) = state.flights.get(&flight)
                && state.stands(key, running.at)
            {
                return Step::Join(running.landed.subscribe());
            }
        }
        let started = Arc::new(Flight {
            at: state.tick(),
            landed: watch::Sender::new(None),
        });
        state.running += 1;
        // A later read takes the place of one that calls may no longer join.
        state.flights.insert(flight.clone(), started.clone());
        Step::Lead(Lead {
            cache: self.clone(),
            name: flight,
            flight: started,
            read_at: now,
            landed: None,
        })
    }
}

enum Step {
    Hit(Parts),
    Bypass,
    Lead(Lead),
    Join(watch::Receiver<Option<Landed>>),
}

/// The read this call sends for every call that joins it. Dropped before it landed (the call was
/// cancelled), the others send it again.
struct Lead {
    cache: CatalogCache,
    name: (Key, What),
    flight: Arc<Flight>,
    read_at: Instant,
    landed: Option<Landed>,
}

impl Lead {
    /// Stores a whole answer when nothing it depends on was dropped since it was sent (R13), and
    /// hands the answer on.
    fn land(mut self, answer: Result<Parts, ApiError>) -> Result<Parts, ApiError> {
        if let Ok(parts) = &answer {
            let limits = self.cache.0.limits();
            let key = &self.name.0;
            let mut state = self.cache.0.state();
            if !limits.is_off() && state.synchronized() && state.stands(key, self.flight.at) {
                for (part, value) in parts.iter() {
                    state.put(key, part, value, self.flight.at, self.read_at, limits);
                }
                self.cache.changed(&state);
            }
        }
        self.landed = Some(match &answer {
            // This call's own deadline, or its connection: nothing the platform answered.
            Err(ApiError::Timeout | ApiError::Unavailable) => Landed::Abandoned,
            answer => Landed::Answer(answer.clone()),
        });
        answer
    }
}

impl Drop for Lead {
    fn drop(&mut self) {
        let mut state = self.cache.0.state();
        if state
            .flights
            .get(&self.name)
            .is_some_and(|flight| Arc::ptr_eq(flight, &self.flight))
        {
            state.flights.remove(&self.name);
        }
        state.running = state.running.saturating_sub(1);
        if state.running == 0 {
            state.forget_marks();
        }
        drop(state);
        self.flight
            .landed
            .send_replace(Some(self.landed.take().unwrap_or(Landed::Abandoned)));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use bytes::Bytes;
    use kn_db::TenantId;
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::{config_delivery, reloaded_delivery, requested_reload_delivery};
    use kn_nats::{Owner, Received};
    use serde_json::json;

    use super::*;
    use crate::fixture::{cache_of, key};

    fn schema(text: &str) -> Part {
        Part::Definition(Arc::new(json!({"title": text})))
    }

    fn one(name: &str) -> What {
        What::One(PartKey::Definition(name.to_owned()))
    }

    /// Reads `part` for `key`, answered `value` when it is sent; whether it was sent.
    async fn read_part(cache: &CatalogCache, key: &Key, part: PartKey, value: Part) -> bool {
        let sent = AtomicUsize::new(0);
        let what = What::One(part.clone());
        let (answer, outcome) = cache
            .read(key, &what, false, None, || {
                sent.fetch_add(1, Ordering::Relaxed);
                let answer = vec![(part.clone(), value.clone())];
                Box::pin(async move { Ok(answer) })
            })
            .await;
        assert!(answer.is_ok());
        let sent = sent.load(Ordering::Relaxed) == 1;
        assert_eq!(sent, outcome != CacheOutcome::Hit, "{outcome:?}");
        sent
    }

    async fn sent(cache: &CatalogCache, key: &Key) -> bool {
        read_part(cache, key, PartKey::Permissions, permissions()).await
    }

    fn permissions() -> Part {
        Part::Permissions(Arc::new(json!({"systemPermissions": {}})))
    }

    fn flows() -> Part {
        Part::Flows(Arc::default())
    }

    fn actions() -> Part {
        Part::Actions(Arc::default())
    }

    fn holds(cache: &CatalogCache, key: &Key, part: &PartKey) -> bool {
        cache
            .0
            .state()
            .entries
            .get(key)
            .is_some_and(|parts| parts.contains_key(part))
    }

    fn message(subject: String, owner: Owner) -> Delivery {
        Delivery::Message(Received {
            subject,
            payload: Bytes::new(),
            owner,
            message_id: None,
            outbox_seq: None,
            stream_seq: 1,
        })
    }

    fn tenant(id: Uuid) -> TenantId {
        TenantId::from_uuid(id).unwrap()
    }

    fn changed(name: &str, tenant_id: Uuid) -> ConfigDelivery {
        config_delivery(
            name,
            Some(tenant(tenant_id)),
            Uuid::now_v7(),
            ConfigChange::Updated,
        )
    }

    type Drop = Box<dyn Fn(&CatalogCache)>;

    /// Every drop of R11, R11a and R12 that touches the entries of `of`.
    fn drops(of: Key) -> Vec<(&'static str, Drop)> {
        let config = move |name: &'static str| -> Drop {
            Box::new(move |cache| cache.on_config(&changed(name, of.tenant)))
        };
        vec![
            (AUTHZ_GENERATIONS, config(AUTHZ_GENERATIONS)),
            (TENANT_MODULES, config(TENANT_MODULES)),
            (MODULE_VERSIONS, config(MODULE_VERSIONS)),
            (FLOWS, config(FLOWS)),
            (
                "principal",
                Box::new(move |cache| {
                    cache.on_invalidation(&message(
                        format!("kn.inval.principal.{}", of.user),
                        Owner::Platform,
                    ));
                }),
            ),
            (
                "org-node",
                Box::new(move |cache| {
                    cache.on_invalidation(&message(
                        format!("kn.inval.org-node.{}", Uuid::now_v7()),
                        Owner::Tenant(tenant(of.tenant)),
                    ));
                }),
            ),
            (
                "requested reload",
                Box::new(|cache| cache.on_config(&requested_reload_delivery(FLOWS, None))),
            ),
            (
                "platform event",
                Box::new(|cache| {
                    cache.on_config(&config_delivery(
                        AUTHZ_GENERATIONS,
                        None,
                        Uuid::now_v7(),
                        ConfigChange::Updated,
                    ));
                }),
            ),
            ("discarded", Box::new(CatalogCache::discarded)),
            (
                "resynchronized",
                Box::new(|cache| {
                    cache.on_config(&reloaded_delivery());
                    cache.synchronized(Follower::Config);
                }),
            ),
        ]
    }

    fn tenant_key(n: u8) -> Key {
        Key {
            tenant: Uuid::now_v7(),
            ..key(n, 1)
        }
    }

    /// R7: what can be stored is a [`Part`]: the closed list of the catalog's parts, none of which
    /// is a record, an answer or a permission decision.
    #[test]
    fn only_catalog_parts_are_storable() {
        // A new variant is named here, and in R7, before it compiles.
        let name = |part: &Part| match part {
            Part::Index(_) => "index",
            Part::Permissions(_) => "permissions",
            Part::Definition(_) => "definition",
            Part::Me(_) => "me",
            Part::Flows(_) => "flows",
            Part::Actions(_) => "actions",
            Part::ConfigTypes(_) => "config-types",
        };
        assert_eq!(name(&permissions()), "permissions");
        let source = include_str!("cache.rs");
        let stored = source
            .split("struct Stored {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .unwrap();
        assert!(stored.contains("part: Part,"), "{stored}");
        assert!(!stored.contains("Value"), "{stored}");
    }

    /// R7: a refused or failed read stores nothing, and neither does one page of a list whose next
    /// page failed.
    #[tokio::test]
    async fn a_failed_or_partial_read_is_not_stored() {
        let cache = cache_of(CacheLimits::default());
        let who = key(1, 1);
        for error in [
            ApiError::Timeout,
            ApiError::Answer,
            crate::fixture::refused(http::StatusCode::FORBIDDEN),
        ] {
            let failed = error.clone();
            let (answer, outcome) = cache
                .read(&who, &one("orders"), false, None, move || {
                    let error = failed.clone();
                    Box::pin(async move { Err(error) })
                })
                .await;
            assert_eq!(answer.unwrap_err(), error);
            assert_eq!(outcome, CacheOutcome::Miss);
        }
        assert_eq!(cache.bytes(), 0);

        // 201 collections are two pages; the second fails.
        struct SecondPageFails;
        impl crate::platform::Api for SecondPageFails {
            fn send<'a>(
                &'a self,
                call: crate::platform::ApiCall,
            ) -> BoxFuture<'a, Result<serde_json::Value, ApiError>> {
                let first = call
                    .query
                    .contains(&("page[number]".to_owned(), "1".to_owned()));
                Box::pin(async move {
                    if !first {
                        return Err(ApiError::Unavailable);
                    }
                    let rows: Vec<_> = (0..200)
                        .map(|n| {
                            crate::catalog::tests::definition(&format!("c{n}"), false, json!({}))
                        })
                        .collect();
                    Ok(json!({"data": rows, "links": {"next": "x"}}))
                })
            }
        }
        let kept = crate::fixture::kept(&cache);
        let metrics = Metrics::global();
        let source = crate::parts::Source::new(
            &SecondPageFails,
            crate::catalog::tests::bounds(),
            crate::tree::Reach::ROOT,
            &metrics,
        )
        .with_cache(Some(&kept), None);
        assert!(source.read(crate::parts::Needs::INDEX, None).await.is_err());
        assert!(!holds(&cache, &kept.key, &PartKey::Index));
    }

    /// R9: another token, tenant or bound never sees an entry.
    #[tokio::test]
    async fn another_token_tenant_or_limit_is_another_entry() {
        let cache = cache_of(CacheLimits::default());
        let mine = key(1, 1);
        assert!(sent(&cache, &mine).await);
        assert!(!sent(&cache, &mine).await);
        let shape = |change: fn(&mut Shape)| {
            let mut other = mine;
            change(&mut other.shape);
            other
        };
        for other in [
            Key {
                token: [2; 32],
                ..mine
            },
            Key {
                tenant: Uuid::from_u128(2),
                ..mine
            },
            shape(|s| s.max_collections = 10),
            shape(|s| s.max_flows = 10),
            shape(|s| s.max_action_tools = 10),
        ] {
            assert!(sent(&cache, &other).await, "{other:?}");
        }
        assert!(!sent(&cache, &mine).await, "and none replaced mine");
        let shown = format!("{mine:?} {cache:?}");
        assert!(
            !shown.contains("token") && !shown.contains("1, 1"),
            "{shown}"
        );
    }

    /// R11: each broadcast drops the entries it names and no other.
    #[tokio::test]
    async fn each_broadcast_drops_its_entries_only() {
        let (mine, colleague, stranger) = (tenant_key(1), tenant_key(2), tenant_key(3));
        let colleague = Key {
            tenant: mine.tenant,
            ..colleague
        };
        // Which of (mine: permissions, flows, actions; colleague's; stranger's) each drop takes.
        let expected = |name: &str| -> [[bool; 3]; 3] {
            let (all, none) = ([true; 3], [false; 3]);
            match name {
                AUTHZ_GENERATIONS | TENANT_MODULES | "org-node" => [all, all, none],
                MODULE_VERSIONS => [[false, false, true]; 3],
                FLOWS => [[false, true, false], [false, true, false], none],
                "principal" => [all, none, none],
                _ => [all, all, all],
            }
        };
        for (name, drop) in drops(mine) {
            let cache = cache_of(CacheLimits::default());
            for who in [&mine, &colleague, &stranger] {
                sent(&cache, who).await;
                read_part(&cache, who, PartKey::Flows, flows()).await;
                read_part(&cache, who, PartKey::Actions, actions()).await;
            }
            drop(&cache);
            let gone = [&mine, &colleague, &stranger].map(|who| {
                [PartKey::Permissions, PartKey::Flows, PartKey::Actions]
                    .map(|part| !holds(&cache, who, &part))
            });
            assert_eq!(gone, expected(name), "{name}");
        }
    }

    /// R11: a reload of either stream, a subject that names no user, and an event of no tenant
    /// drop everything.
    #[tokio::test]
    async fn a_reload_drops_everything() {
        let cases: Vec<Drop> = vec![
            Box::new(|cache| cache.on_config(&reloaded_delivery())),
            Box::new(|cache| cache.on_config(&requested_reload_delivery(AUTHZ_GENERATIONS, None))),
            Box::new(|cache| cache.on_invalidation(&Delivery::Reloaded)),
            Box::new(|cache| {
                cache.on_invalidation(&message(
                    "kn.inval.principal.someone".to_owned(),
                    Owner::Platform,
                ));
            }),
            Box::new(|cache| {
                cache.on_invalidation(&message(
                    format!("kn.inval.org-node.{}", Uuid::now_v7()),
                    Owner::Platform,
                ));
            }),
            Box::new(|cache| cache.on_config(&changed("profiles", Uuid::now_v7()))),
        ];
        for (n, drop) in cases.into_iter().enumerate() {
            let cache = cache_of(CacheLimits::default());
            sent(&cache, &key(1, 1)).await;
            sent(&cache, &key(2, 2)).await;
            assert!(cache.bytes() > 0);
            drop(&cache);
            assert_eq!(cache.bytes(), 0, "case {n}");
        }
    }

    /// R11a: an event kn-nats could not read may have been any of R11's.
    #[tokio::test]
    async fn a_discarded_event_drops_everything() {
        let cache = cache_of(CacheLimits::default());
        sent(&cache, &key(1, 1)).await;
        sent(&cache, &key(2, 2)).await;
        cache.discarded();
        assert_eq!(cache.bytes(), 0);
        assert!(sent(&cache, &key(1, 1)).await);
        assert!(!sent(&cache, &key(1, 1)).await, "it is still synchronized");
    }

    /// R12: until both followers are synchronized, every read is sent and nothing is stored.
    #[tokio::test]
    async fn unsynchronized_reads_and_stores_nothing() {
        let (_fixed, limits) = watch::channel(CacheLimits::default());
        let cache = CatalogCache::new(limits, Metrics::global());
        let who = key(1, 1);
        for follower in [None, Some(Follower::Config), Some(Follower::Invalidations)] {
            if let Some(follower) = follower {
                cache.synchronized(follower);
            }
            if follower != Some(Follower::Invalidations) {
                assert!(sent(&cache, &who).await);
                assert!(sent(&cache, &who).await, "{follower:?}");
                assert!(
                    cache
                        .held_definitions(&who, &["orders".to_owned()])
                        .is_empty()
                );
                assert_eq!(cache.bytes(), 0);
            }
        }
        assert!(sent(&cache, &who).await);
        assert!(!sent(&cache, &who).await);
    }

    /// R12: a lost subscription drops everything, and stays bypassed until its own reload; a
    /// loss during that reload counts.
    #[tokio::test]
    async fn a_lost_subscription_drops_everything() {
        let who = key(1, 1);
        for follower in [Follower::Config, Follower::Invalidations] {
            let cache = cache_of(CacheLimits::default());
            let reload = || match follower {
                Follower::Config => cache.on_config(&reloaded_delivery()),
                Follower::Invalidations => cache.on_invalidation(&Delivery::Reloaded),
            };
            sent(&cache, &who).await;
            cache.lost(follower);
            assert_eq!(cache.bytes(), 0);
            // Without a reload since the loss, nothing says every event is heard.
            cache.synchronized(follower);
            assert!(sent(&cache, &who).await && sent(&cache, &who).await);
            reload();
            cache.lost(follower);
            cache.synchronized(follower);
            assert!(sent(&cache, &who).await && sent(&cache, &who).await);
            reload();
            cache.synchronized(follower);
            assert!(sent(&cache, &who).await);
            assert!(!sent(&cache, &who).await);
        }
    }

    /// Runs `meanwhile` while a read of `part` for `who` is out; whether the read was stored.
    async fn stored_after(
        cache: &CatalogCache,
        who: &Key,
        (part, value): (PartKey, Part),
        meanwhile: impl FnOnce(&CatalogCache),
    ) -> bool {
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        let wait = Mutex::new(Some(wait));
        let what = What::One(part.clone());
        let read = cache.read(who, &what, false, None, || {
            let wait = wait.lock().unwrap().take();
            let answer = vec![(part.clone(), value.clone())];
            Box::pin(async move {
                if let Some(wait) = wait {
                    wait.await.unwrap();
                }
                Ok(answer)
            })
        });
        let drop_it = async {
            tokio::task::yield_now().await;
            meanwhile(cache);
            go.send(()).unwrap();
        };
        let ((answer, _), ()) = tokio::join!(read, drop_it);
        assert!(answer.is_ok(), "the call itself is answered");
        holds(cache, who, &part)
    }

    /// R13: a read overtaken by a drop of what it depends on is not stored, for every drop; one
    /// of another tenant or user leaves it.
    #[tokio::test]
    async fn a_drop_during_a_read_keeps_it_out() {
        let mine = tenant_key(1);
        for (name, drop) in drops(mine) {
            let part = match name {
                FLOWS => (PartKey::Flows, flows()),
                MODULE_VERSIONS => (PartKey::Actions, actions()),
                _ => (PartKey::Permissions, permissions()),
            };
            let cache = cache_of(CacheLimits::default());
            assert!(
                !stored_after(&cache, &mine, part.clone(), |cache| drop(cache)).await,
                "{name}"
            );
            assert!(
                stored_after(&cache, &mine, part, |_| {}).await,
                "{name}: the next read is kept"
            );
        }
        let other = tenant_key(2);
        for (name, drop) in drops(other) {
            if ![
                AUTHZ_GENERATIONS,
                TENANT_MODULES,
                FLOWS,
                "principal",
                "org-node",
            ]
            .contains(&name)
            {
                continue;
            }
            let cache = cache_of(CacheLimits::default());
            let part = (PartKey::Permissions, permissions());
            assert!(
                stored_after(&cache, &mine, part, |cache| drop(cache)).await,
                "another's {name}"
            );
        }
    }

    /// R13: synchronized before and after is not enough: the gap between may have hidden a drop.
    #[tokio::test]
    async fn a_lost_and_regained_subscription_during_a_read_keeps_it_out() {
        for follower in [Follower::Config, Follower::Invalidations] {
            let cache = cache_of(CacheLimits::default());
            let part = (PartKey::Permissions, permissions());
            let stored = stored_after(&cache, &key(1, 1), part, |cache| {
                cache.lost(follower);
                match follower {
                    Follower::Config => cache.on_config(&reloaded_delivery()),
                    Follower::Invalidations => cache.on_invalidation(&Delivery::Reloaded),
                }
                cache.synchronized(follower);
            })
            .await;
            assert!(!stored, "{follower:?}");
        }
    }

    /// R13: a drop counts for a tenant and a user the cache holds nothing of, and still counts
    /// when so many follow that the marks are folded into one.
    #[tokio::test]
    async fn a_counter_outlives_its_entries() {
        let mine = tenant_key(1);
        let cache = cache_of(CacheLimits::default());
        let part = || (PartKey::Permissions, permissions());
        let stored = stored_after(&cache, &mine, part(), |cache| {
            assert!(cache.0.state().entries.is_empty());
            cache.on_config(&changed(AUTHZ_GENERATIONS, mine.tenant));
            for _ in 0..=MAX_MARKS {
                cache.on_config(&changed(AUTHZ_GENERATIONS, Uuid::now_v7()));
            }
            let state = cache.0.state();
            assert!(state.tenant_marks.len() <= MAX_MARKS);
        })
        .await;
        assert!(!stored);
        assert!(cache.0.state().tenant_marks.is_empty(), "no read is out");
        assert!(stored_after(&cache, &mine, part(), |_| {}).await);
    }

    /// A read of [`one`]`("orders")` that takes `wait` and counts itself in `count`.
    async fn slow(
        cache: CatalogCache,
        who: Key,
        count: Arc<AtomicUsize>,
        wait: Duration,
        deadline: Option<Instant>,
    ) -> (Result<Parts, ApiError>, CacheOutcome) {
        cache
            .read(&who, &one("orders"), false, deadline, || {
                let nth = count.fetch_add(1, Ordering::Relaxed);
                Box::pin(async move {
                    let read = async {
                        tokio::time::sleep(wait).await;
                        Ok(vec![(
                            PartKey::Definition("orders".to_owned()),
                            schema(&nth.to_string()),
                        )])
                    };
                    match deadline {
                        Some(deadline) => tokio::time::timeout_at(deadline, read)
                            .await
                            .unwrap_or(Err(ApiError::Timeout)),
                        None => read.await,
                    }
                })
            })
            .await
    }

    fn title(answer: &Result<Parts, ApiError>) -> String {
        match &answer.as_ref().unwrap()[0].1 {
            Part::Definition(schema) => schema["title"].as_str().unwrap().to_owned(),
            other => panic!("{other:?}"),
        }
    }

    const WAIT: Duration = Duration::from_millis(100);

    /// R13a: calls that miss the same part at once send one read; another key's call sends its
    /// own.
    #[tokio::test(start_paused = true)]
    async fn concurrent_misses_send_one_read() {
        let cache = cache_of(CacheLimits::default());
        let count = Arc::new(AtomicUsize::new(0));
        let call = |who| slow(cache.clone(), who, count.clone(), WAIT, None);
        let mine = key(1, 1);
        let (a, b, c, other) = tokio::join!(call(mine), call(mine), call(mine), call(key(2, 1)));
        assert_eq!(count.load(Ordering::Relaxed), 2);
        assert_eq!(a.1, CacheOutcome::Miss);
        assert_eq!((b.1, c.1), (CacheOutcome::Joined, CacheOutcome::Joined));
        assert_eq!(other.1, CacheOutcome::Miss);
        assert_eq!(title(&a.0), title(&b.0));
        assert_ne!(title(&a.0), title(&other.0));
    }

    /// R13a: a call that begins after a drop joins no read sent before it.
    #[tokio::test(start_paused = true)]
    async fn a_call_after_a_drop_joins_no_older_read() {
        let mine = tenant_key(1);
        for (name, drop) in drops(mine) {
            let cache = cache_of(CacheLimits::default());
            let count = Arc::new(AtomicUsize::new(0));
            let call = || slow(cache.clone(), mine, count.clone(), WAIT, None);
            let late = async {
                tokio::time::sleep(WAIT / 2).await;
                drop(&cache);
                call().await
            };
            let (first, late) = tokio::join!(call(), late);
            assert_eq!(late.1, CacheOutcome::Miss, "{name}");
            assert_eq!((title(&first.0), title(&late.0)), ("0".into(), "1".into()));
            // What stays is the later read.
            let held = call().await;
            assert_eq!((held.1, title(&held.0)), (CacheOutcome::Hit, "1".into()));
        }
    }

    /// R13a: the call that sent a shared read is cancelled, or reaches its own deadline: the calls
    /// that joined it send it again. A joiner waits no longer than its own deadline.
    #[tokio::test(start_paused = true)]
    async fn a_cancelled_or_late_leader_fails_no_other_call() {
        let mine = key(1, 1);
        let cache = cache_of(CacheLimits::default());
        let count = Arc::new(AtomicUsize::new(0));
        let call = |deadline| slow(cache.clone(), mine, count.clone(), WAIT, deadline);
        let leader = tokio::spawn(call(None));
        tokio::task::yield_now().await;
        let cancel = async {
            tokio::time::sleep(WAIT / 2).await;
            leader.abort();
        };
        let (b, c, ()) = tokio::join!(call(None), call(None), cancel);
        assert!(b.0.is_ok() && c.0.is_ok());
        assert_eq!(
            count.load(Ordering::Relaxed),
            2,
            "sent again once, not twice"
        );

        cache.discarded();
        count.store(0, Ordering::Relaxed);
        let soon = Instant::now() + WAIT / 2;
        let (late, joined) = tokio::join!(call(Some(soon)), call(None));
        assert_eq!(late.0.unwrap_err(), ApiError::Timeout);
        assert!(joined.0.is_ok());

        cache.discarded();
        let soon = Instant::now() + WAIT / 2;
        let begun = Instant::now();
        let (leader, impatient) = tokio::join!(call(None), async {
            tokio::task::yield_now().await;
            let answer = call(Some(soon)).await;
            (answer, begun.elapsed())
        });
        assert!(leader.0.is_ok());
        assert_eq!(impatient.0.0.unwrap_err(), ApiError::Timeout);
        assert!(impatient.1 < WAIT, "{:?}", impatient.1);
        assert_eq!(cache.0.state().running, 0);
        assert!(cache.0.state().flights.is_empty());
    }

    /// R14: an entry goes when its oldest part is too old; the least recently used go when the
    /// bytes are over the bound, which is never exceeded.
    #[tokio::test(start_paused = true)]
    async fn max_age_and_bytes_hold() {
        let age = Duration::from_secs(30);
        let cache = cache_of(CacheLimits {
            max_bytes: 10_000,
            max_age: age,
        });
        let mine = key(1, 1);
        sent(&cache, &mine).await;
        tokio::time::sleep(age / 2).await;
        read_part(&cache, &mine, PartKey::Flows, flows()).await;
        tokio::time::sleep(age / 2).await;
        assert!(!sent(&cache, &mine).await, "just as old as allowed");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(
            read_part(&cache, &mine, PartKey::Flows, flows()).await,
            "the entry is as old as its oldest part"
        );

        cache.discarded();
        let text = "x".repeat(1_000);
        let name = |n: usize| PartKey::Definition(format!("c{n}"));
        for n in 0..5 {
            read_part(&cache, &mine, name(n), schema(&text)).await;
            assert!(cache.bytes() <= 10_000);
        }
        // `c0` is used again, so `c1` is the oldest when the bound is reached.
        assert!(!read_part(&cache, &mine, name(0), schema(&text)).await);
        for n in 5..8 {
            read_part(&cache, &mine, name(n), schema(&text)).await;
            assert!(cache.bytes() <= 10_000, "{}", cache.bytes());
        }
        assert!(holds(&cache, &mine, &name(0)));
        assert!(!holds(&cache, &mine, &name(1)));
        let state = cache.0.state();
        assert_eq!(
            state.bytes,
            state
                .entries
                .values()
                .flat_map(HashMap::values)
                .map(|stored| stored.bytes)
                .sum::<usize>()
        );
        assert_eq!(
            state.order.len(),
            state.entries.values().map(HashMap::len).sum::<usize>()
        );
    }

    /// R14: 0 for either bound turns the cache off, and a bound lowered while running takes effect
    /// at once.
    #[tokio::test]
    async fn zero_turns_it_off() {
        let on = CacheLimits::default();
        for off in [
            CacheLimits { max_bytes: 0, ..on },
            CacheLimits {
                max_age: Duration::ZERO,
                ..on
            },
        ] {
            let (set, limits) = watch::channel(on);
            let cache = CatalogCache::new(limits, Metrics::global());
            cache.synchronized(Follower::Config);
            cache.synchronized(Follower::Invalidations);
            let who = key(1, 1);
            sent(&cache, &who).await;
            assert!(cache.bytes() > 0);
            set.send(off).unwrap();
            cache.on_limits();
            assert_eq!(cache.bytes(), 0);
            assert!(sent(&cache, &who).await && sent(&cache, &who).await);
        }
    }

    /// R14: a part over a quarter of the bound is not stored, so one tenant's catalog never
    /// empties the cache.
    #[tokio::test]
    async fn a_large_part_is_not_stored() {
        let cache = cache_of(CacheLimits {
            max_bytes: 8_000,
            ..CacheLimits::default()
        });
        let who = key(1, 1);
        sent(&cache, &who).await;
        let large = PartKey::Definition("large".to_owned());
        read_part(&cache, &who, large.clone(), schema(&"x".repeat(2_000))).await;
        assert!(!holds(&cache, &who, &large));
        assert!(holds(&cache, &who, &PartKey::Permissions));
        let small = PartKey::Definition("small".to_owned());
        read_part(&cache, &who, small.clone(), schema(&"x".repeat(1_000))).await;
        assert!(holds(&cache, &who, &small));
    }
}
