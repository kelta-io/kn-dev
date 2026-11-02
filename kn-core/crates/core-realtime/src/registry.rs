//! The replica's sockets and their subscriptions (spec p2/02 → Terms, Handshake, The subscribe
//! decision): the connection limits, counted on this replica, and the routing index
//! tenant → collection → subscriptions that the consumer hands each record event to.
//!
//! Runtime state, never config: it changes on a handshake, a subscribe or unsubscribe, a close,
//! and a scope recompute (which only the `ConfigChanged` and principal handlers run, rule 3).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use core_model::Collection;
use core_query::ReadScope;
use kn_db::TenantId;
use uuid::Uuid;

use crate::socket::SendQueue;

/// A socket's id on this replica.
pub type SocketId = u64;

/// The connection limits a handshake is admitted under (read from the settings per handshake).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `realtime.socket.max-per-tenant`.
    pub per_tenant: usize,
    /// `realtime.socket.max-per-user`.
    pub per_user: usize,
    /// `realtime.socket.max-per-process`.
    pub per_process: usize,
}

/// Which connection limit refused a socket (it closes with `1013`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// `realtime.socket.max-per-tenant`.
    Tenant,
    /// `realtime.socket.max-per-user`.
    User,
    /// `realtime.socket.max-per-process`.
    Process,
}

/// Over `realtime.socket.max-subscriptions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubscriptionLimit;

/// One subscription: the collection as its read decision resolved it and the read scope.
#[derive(Clone, Debug)]
pub struct Subscription {
    /// The collection.
    pub collection: Arc<Collection>,
    /// What the subscriber may read of it.
    pub scope: ReadScope,
}

/// One socket as the registry holds it. `I` is the gate's verified identity.
#[derive(Debug)]
pub struct Socket<I> {
    /// The tenant.
    pub tenant: TenantId,
    /// The user.
    pub user: Uuid,
    /// The access token's `jti` (revocation).
    pub jti: String,
    /// The identity every decision of this socket runs for.
    pub identity: Arc<I>,
    /// The socket's send queue.
    pub queue: Arc<SendQueue>,
    subscriptions: BTreeMap<String, Subscription>,
}

/// A subscription the consumer delivers to.
#[derive(Clone, Debug)]
pub struct Target<I> {
    /// The socket.
    pub socket: SocketId,
    /// Its user.
    pub user: Uuid,
    /// Its identity.
    pub identity: Arc<I>,
    /// Its queue.
    pub queue: Arc<SendQueue>,
    /// The subscription.
    pub subscription: Subscription,
}

/// A socket as a recompute or a sweep sees it.
#[derive(Clone, Debug)]
pub struct Held<I> {
    /// The socket.
    pub socket: SocketId,
    /// Its tenant.
    pub tenant: TenantId,
    /// Its user.
    pub user: Uuid,
    /// Its token's `jti`.
    pub jti: String,
    /// Its identity.
    pub identity: Arc<I>,
    /// Its queue.
    pub queue: Arc<SendQueue>,
    /// The collections it subscribes to.
    pub collections: Vec<String>,
}

#[derive(Debug)]
struct Inner<I> {
    next: SocketId,
    sockets: HashMap<SocketId, Socket<I>>,
    per_tenant: HashMap<TenantId, usize>,
    per_user: HashMap<(TenantId, Uuid), usize>,
    index: HashMap<(TenantId, String), BTreeSet<SocketId>>,
    subscriptions: usize,
}

/// The replica's sockets.
#[derive(Debug)]
pub struct Registry<I> {
    inner: Mutex<Inner<I>>,
}

impl<I> Default for Registry<I> {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                next: 1,
                sockets: HashMap::new(),
                per_tenant: HashMap::new(),
                per_user: HashMap::new(),
                index: HashMap::new(),
                subscriptions: 0,
            }),
        }
    }
}

impl<I> Registry<I> {
    fn lock(&self) -> MutexGuard<'_, Inner<I>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a socket of `user` in `tenant` unless a limit is reached (per tenant, then per
    /// user, then per process). A limit lowered at runtime applies to new sockets only.
    pub fn admit(
        &self,
        tenant: TenantId,
        user: Uuid,
        jti: String,
        identity: Arc<I>,
        queue: Arc<SendQueue>,
        limits: Limits,
    ) -> Result<SocketId, Refused> {
        let mut inner = self.lock();
        if inner.per_tenant.get(&tenant).copied().unwrap_or(0) >= limits.per_tenant {
            return Err(Refused::Tenant);
        }
        if inner.per_user.get(&(tenant, user)).copied().unwrap_or(0) >= limits.per_user {
            return Err(Refused::User);
        }
        if inner.sockets.len() >= limits.per_process {
            return Err(Refused::Process);
        }
        let id = inner.next;
        inner.next += 1;
        *inner.per_tenant.entry(tenant).or_default() += 1;
        *inner.per_user.entry((tenant, user)).or_default() += 1;
        inner.sockets.insert(
            id,
            Socket {
                tenant,
                user,
                jti,
                identity,
                queue,
                subscriptions: BTreeMap::new(),
            },
        );
        Ok(id)
    }

    /// Adds (or, when already held, re-scopes) the socket's subscription of `name`, unless it
    /// holds `max` others. It is in the routing index when this returns, so a change committed
    /// after the reply is not missed.
    pub fn subscribe(
        &self,
        socket: SocketId,
        name: &str,
        subscription: Subscription,
        max: usize,
    ) -> Result<(), SubscriptionLimit> {
        let mut inner = self.lock();
        let Some(entry) = inner.sockets.get_mut(&socket) else {
            return Ok(());
        };
        if let Some(held) = entry.subscriptions.get_mut(name) {
            *held = subscription;
            return Ok(());
        }
        if entry.subscriptions.len() >= max {
            return Err(SubscriptionLimit);
        }
        entry.subscriptions.insert(name.to_owned(), subscription);
        let tenant = entry.tenant;
        inner.index.entry((tenant, name.to_owned())).or_default().insert(socket);
        inner.subscriptions += 1;
        Ok(())
    }

    /// Re-scopes a held subscription (a recompute); nothing when it is no longer held.
    pub fn rescope(&self, socket: SocketId, name: &str, subscription: Subscription) {
        let mut inner = self.lock();
        if let Some(held) = inner
            .sockets
            .get_mut(&socket)
            .and_then(|entry| entry.subscriptions.get_mut(name))
        {
            *held = subscription;
        }
    }

    /// Ends the socket's subscription of `name`; `true` when it held one.
    pub fn unsubscribe(&self, socket: SocketId, name: &str) -> bool {
        let mut inner = self.lock();
        let Some(entry) = inner.sockets.get_mut(&socket) else {
            return false;
        };
        if entry.subscriptions.remove(name).is_none() {
            return false;
        }
        let key = (entry.tenant, name.to_owned());
        if let Some(set) = inner.index.get_mut(&key) {
            set.remove(&socket);
            if set.is_empty() {
                inner.index.remove(&key);
            }
        }
        inner.subscriptions -= 1;
        true
    }

    /// Removes a closed socket and every subscription it held (R15); the count of those.
    pub fn remove(&self, socket: SocketId) -> usize {
        let mut inner = self.lock();
        let Some(entry) = inner.sockets.remove(&socket) else {
            return 0;
        };
        for name in entry.subscriptions.keys() {
            let key = (entry.tenant, name.clone());
            if let Some(set) = inner.index.get_mut(&key) {
                set.remove(&socket);
                if set.is_empty() {
                    inner.index.remove(&key);
                }
            }
        }
        let removed = entry.subscriptions.len();
        inner.subscriptions -= removed;
        decrement(&mut inner.per_tenant, entry.tenant);
        decrement(&mut inner.per_user, (entry.tenant, entry.user));
        removed
    }

    /// `true` when some socket subscribes to `collection` of `tenant` (checked before an event
    /// is decoded).
    pub fn has_subscribers(&self, tenant: TenantId, collection: &str) -> bool {
        self.lock().index.contains_key(&(tenant, collection.to_owned()))
    }

    /// Every subscription of `collection` of `tenant`.
    pub fn targets(&self, tenant: TenantId, collection: &str) -> Vec<Target<I>> {
        let inner = self.lock();
        let Some(ids) = inner.index.get(&(tenant, collection.to_owned())) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| {
                let socket = inner.sockets.get(id)?;
                Some(Target {
                    socket: *id,
                    user: socket.user,
                    identity: socket.identity.clone(),
                    queue: socket.queue.clone(),
                    subscription: socket.subscriptions.get(collection)?.clone(),
                })
            })
            .collect()
    }

    /// The sockets `filter` selects, as a recompute or a sweep sees them.
    pub fn held(&self, filter: impl Fn(&Socket<I>) -> bool) -> Vec<Held<I>> {
        self.lock()
            .sockets
            .iter()
            .filter(|(_, socket)| filter(socket))
            .map(|(id, socket)| Held {
                socket: *id,
                tenant: socket.tenant,
                user: socket.user,
                jti: socket.jti.clone(),
                identity: socket.identity.clone(),
                queue: socket.queue.clone(),
                collections: socket.subscriptions.keys().cloned().collect(),
            })
            .collect()
    }

    /// Sockets held.
    pub fn sockets(&self) -> usize {
        self.lock().sockets.len()
    }

    /// Subscriptions held, over every socket.
    pub fn subscriptions(&self) -> usize {
        self.lock().subscriptions
    }

    /// The collections `socket` subscribes to.
    pub fn collections(&self, socket: SocketId) -> Vec<String> {
        self.lock()
            .sockets
            .get(&socket)
            .map(|s| s.subscriptions.keys().cloned().collect())
            .unwrap_or_default()
    }
}

fn decrement<K: std::hash::Hash + Eq>(counts: &mut HashMap<K, usize>, key: K) {
    if let Some(count) = counts.get_mut(&key) {
        *count -= 1;
        if *count == 0 {
            counts.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const LIMITS: Limits = Limits {
        per_tenant: 100,
        per_user: 20,
        per_process: 10_000,
    };

    fn tenant(n: u128) -> TenantId {
        TenantId::from_uuid(Uuid::from_u128(n)).unwrap()
    }

    fn queue() -> Arc<SendQueue> {
        Arc::new(SendQueue::new(16))
    }

    fn admit(r: &Registry<()>, t: TenantId, user: Uuid, limits: Limits) -> Result<SocketId, Refused> {
        r.admit(t, user, "j".into(), Arc::new(()), queue(), limits)
    }

    fn subscription() -> Subscription {
        let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(
            &files,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        let registry = core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        Subscription {
            collection: Arc::new(registry.get(core_model::kernel::USERS).unwrap().clone()),
            scope: ReadScope::testing_all(),
        }
    }

    /// R9: the 51st subscription of a socket is refused; a held one may be subscribed again.
    #[test]
    fn fifty_first_subscription_is_refused() {
        let r = Registry::default();
        let s = admit(&r, tenant(1), Uuid::from_u128(1), LIMITS).unwrap();
        for n in 0..50 {
            r.subscribe(s, &format!("c{n}"), subscription(), 50).unwrap();
        }
        assert_eq!(r.subscribe(s, "c50", subscription(), 50), Err(SubscriptionLimit));
        assert_eq!(r.subscribe(s, "c7", subscription(), 50), Ok(()), "R14: idempotent");
        assert_eq!(r.subscriptions(), 50);
        assert!(r.unsubscribe(s, "c0"));
        assert!(!r.unsubscribe(s, "c0"));
        assert_eq!(r.subscribe(s, "c50", subscription(), 50), Ok(()));
    }

    /// R10: the tenant's, the user's and the process's socket counts are each a limit; a closed
    /// socket frees its place.
    #[test]
    fn tenant_user_and_process_limits_close_1013() {
        let r = Registry::default();
        let limits = Limits {
            per_tenant: 3,
            per_user: 2,
            per_process: 4,
        };
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let first = admit(&r, tenant(1), a, limits).unwrap();
        admit(&r, tenant(1), a, limits).unwrap();
        assert_eq!(admit(&r, tenant(1), a, limits), Err(Refused::User));
        admit(&r, tenant(1), b, limits).unwrap();
        assert_eq!(admit(&r, tenant(1), b, limits), Err(Refused::Tenant));
        admit(&r, tenant(2), a, limits).unwrap();
        assert_eq!(admit(&r, tenant(3), a, limits), Err(Refused::Process));
        r.remove(first);
        assert!(admit(&r, tenant(1), a, limits).is_ok());
        // The protocol's close for any limit.
        assert_eq!(crate::protocol::close::TRY_AGAIN_LATER, 1013);
    }

    /// R15: closing a socket ends every subscription it held, in the index too.
    #[test]
    fn close_removes_every_subscription() {
        let r = Registry::default();
        let t = tenant(1);
        let s = admit(&r, t, Uuid::from_u128(1), LIMITS).unwrap();
        let other = admit(&r, t, Uuid::from_u128(2), LIMITS).unwrap();
        r.subscribe(s, "orders", subscription(), 50).unwrap();
        r.subscribe(s, "users", subscription(), 50).unwrap();
        r.subscribe(other, "orders", subscription(), 50).unwrap();
        assert_eq!(r.targets(t, "orders").len(), 2);
        assert_eq!(r.remove(s), 2);
        assert_eq!(
            r.targets(t, "orders").iter().map(|t| t.socket).collect::<Vec<_>>(),
            [other]
        );
        assert!(!r.has_subscribers(t, "users"));
        assert_eq!((r.sockets(), r.subscriptions()), (1, 1));
        assert_eq!(r.remove(s), 0);
    }

    /// R5, R6: an event reaches the subscriptions of its own tenant and collection only.
    #[test]
    fn routing_is_by_tenant_and_collection() {
        let r = Registry::default();
        let s = admit(&r, tenant(1), Uuid::from_u128(1), LIMITS).unwrap();
        r.subscribe(s, "orders", subscription(), 50).unwrap();
        assert!(r.has_subscribers(tenant(1), "orders"));
        assert!(!r.has_subscribers(tenant(2), "orders"));
        assert!(!r.has_subscribers(tenant(1), "invoices"));
    }
}
