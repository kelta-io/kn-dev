//! Open module route streams on this replica (kn-dev spec p4/06 C18–C20): each `sse` response
//! and each `ws` socket is registered with its tenant, install, route and caller, and ends with
//! what admitted it.
//!
//! - `kn.config.tenant-modules.changed.<tenantId>` and any other `ConfigChanged` of the tenant
//!   (rule 3: [`Streams::on_config`], registered after every other handler): the install is still
//!   `active`, the route is served unchanged, the caller is `ACTIVE` and holds `API_ACCESS` and
//!   the route's permission. A `reloaded` delivery checks every stream.
//! - `kn.inval.principal.<userId>`: that user's streams are checked again.
//! - A tenant that is no longer routable ends all its streams.
//! - The caller's access token: its expiry is each stream's own timer, and the revocation sweep
//!   (every 250 ms, core's realtime revocation view) ends a stream whose `j.<cjti>` (or, for a PAT on an acting route, `pid.<cpid>`) is held.
//! - Shutdown ends every stream.
//!
//! A check that cannot run now (the database is busy, the tenant's authorization is converging
//! after the very change that caused the check) is run again shortly; a stream whose check has
//! not run for 2 s ends: closed is the safe side, and the client reconnects.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use core_api::records::Gate as _;
use core_authz::RecordGate;
use core_authz::records::Identity;
use core_events::{ConfigDelivery, ConfigDispatcher};
use core_model::SystemCollectionRegistry;
use core_tenancy::TenantRegistry;
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::streams::KN_INVAL;
use kn_nats::{Broadcast, BroadcastSettings, Delivery, Nats};
use kn_revocation::{RevocationView, now_ms};
use kn_routes::Route;
use kn_service::{BackgroundTask, BoxError};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// The permission every caller of a `required` module route holds (R4).
pub(crate) const API_ACCESS: &str = "API_ACCESS";

/// The background task: principal invalidations, the revocation sweep and the shutdown.
pub const LABEL: &str = "module route streams";

/// The broadcast consumer of `kn.inval.principal.>`.
const CONSUMER: &str = "kn-core-module-route-streams";
const PRINCIPAL_FILTER: &str = "kn.inval.principal.>";
const PRINCIPAL_PREFIX: &str = "kn.inval.principal.";
const SWEEP_EVERY: Duration = Duration::from_millis(250);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

/// Why a stream is ended from outside its own task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// The caller: the credential expired or was revoked, the user is not `ACTIVE` or lost
    /// `API_ACCESS` or the route's permission, or the tenant is not routable (`4001` on a socket).
    Caller,
    /// The install is not `active`, or the route is no longer served unchanged (`1001`).
    Install,
    /// Core is shutting down (`1012`).
    Shutdown,
}

/// What admitted a stream.
#[derive(Clone)]
pub(crate) struct Admitted {
    pub(crate) scope: TenantScope,
    pub(crate) module_id: String,
    pub(crate) install: Uuid,
    pub(crate) key: String,
    pub(crate) route: Route,
    pub(crate) identity: Arc<Identity>,
    pub(crate) user: Uuid,
    /// The revocation key of the credential behind the stream: `j.<cjti>` for an access token,
    /// `pid.<cpid>` for a PAT on an acting `sse` route (kn-dev spec p5/01 C13).
    pub(crate) marker: String,
}

struct Entry {
    admitted: Admitted,
    end: watch::Sender<Option<End>>,
    /// Since when this stream's check could not run.
    unchecked_since: Option<tokio::time::Instant>,
}

/// What a check found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Keep,
    End(End),
    /// The check could not run now.
    Unknown,
}

/// How long a stream may stay open while its check cannot run.
const UNCHECKED_LIMIT: Duration = Duration::from_secs(2);
const RETRY_AFTER: Duration = Duration::from_millis(100);

/// What a recheck covers.
#[derive(Default)]
struct Dirty {
    all: bool,
    tenants: HashSet<TenantId>,
    users: HashSet<Uuid>,
    running: bool,
}

struct Inner {
    gate: RecordGate,
    db: Db,
    tenants: TenantRegistry,
    revocations: RevocationView,
    entries: Mutex<HashMap<u64, Entry>>,
    next: Mutex<u64>,
    dirty: Mutex<Dirty>,
    shutdown: CancellationToken,
}

/// This replica's open module route streams.
#[derive(Clone)]
pub struct Streams {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Streams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streams").field("open", &self.open()).finish()
    }
}

/// A registered stream: it leaves the registry on drop.
pub(crate) struct Registration {
    inner: Arc<Inner>,
    id: u64,
    /// Set when the stream must end.
    pub(crate) end: watch::Receiver<Option<End>>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.inner
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

impl Registration {
    /// Resolves when the stream must end, with why.
    pub(crate) async fn ended(&mut self) -> End {
        loop {
            if let Some(end) = *self.end.borrow_and_update() {
                return end;
            }
            if self.end.changed().await.is_err() {
                return End::Shutdown;
            }
        }
    }
}

impl Streams {
    /// The registry over the record routes' gate (the caller checks), the tenant registry (the
    /// routable answer) and core's realtime revocation view.
    pub fn new(gate: RecordGate, db: Db, tenants: TenantRegistry, revocations: RevocationView) -> Self {
        Self {
            inner: Arc::new(Inner {
                gate,
                db,
                tenants,
                revocations,
                entries: Mutex::new(HashMap::new()),
                next: Mutex::new(0),
                dirty: Mutex::new(Dirty::default()),
                shutdown: CancellationToken::new(),
            }),
        }
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Entry>> {
        self.inner.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many streams are open.
    pub fn open(&self) -> usize {
        self.entries().len()
    }

    /// Registers a stream. `None` while core shuts down.
    pub(crate) fn register(&self, admitted: Admitted) -> Option<Registration> {
        if self.inner.shutdown.is_cancelled() {
            return None;
        }
        let (end, receiver) = watch::channel(None);
        let id = {
            let mut next = self.inner.next.lock().unwrap_or_else(PoisonError::into_inner);
            *next += 1;
            *next
        };
        self.entries().insert(
            id,
            Entry {
                admitted,
                end,
                unchecked_since: None,
            },
        );
        Some(Registration {
            inner: self.inner.clone(),
            id,
            end: receiver,
        })
    }

    fn end_where(&self, reason: End, filter: impl Fn(&Admitted) -> bool) {
        for entry in self.entries().values() {
            if filter(&entry.admitted) {
                entry.end.send_if_modified(|current| {
                    let first = current.is_none();
                    if first {
                        *current = Some(reason);
                    }
                    first
                });
            }
        }
    }

    /// Whether the revocation view holds `marker` now (kn-dev spec p5/01 C10 (4): an acting
    /// route call's source).
    pub(crate) fn is_revoked(&self, marker: &str) -> bool {
        self.inner.revocations.is_revoked(marker, now_ms())
    }

    /// Ends every stream whose token the revocation view holds.
    fn sweep(&self) {
        let now = now_ms();
        let view = &self.inner.revocations;
        self.end_where(End::Caller, |admitted| view.is_revoked(&admitted.marker, now));
    }

    /// `ConfigChanged` (rule 3): a tenant delivery checks that tenant's streams again, a
    /// `reloaded` or platform delivery every stream. It queues the check and returns.
    pub async fn on_config(&self, delivery: ConfigDelivery) -> Result<(), BoxError> {
        if self.open() == 0 {
            return Ok(());
        }
        let tenant = match delivery.requested_reload() {
            Some(reload) => reload.tenant(),
            None => delivery.tenant(),
        };
        self.schedule(|dirty| match tenant {
            Some(tenant) => {
                dirty.tenants.insert(tenant);
            }
            None => dirty.all = true,
        });
        Ok(())
    }

    /// `kn.inval.principal.<userId>`, or the consumer's `reloaded`.
    fn on_inval(&self, delivery: &Delivery) {
        if self.open() == 0 {
            return;
        }
        let user = match delivery {
            Delivery::Reloaded => None,
            Delivery::Message(message) => message
                .subject
                .strip_prefix(PRINCIPAL_PREFIX)
                .and_then(|id| Uuid::try_parse(id).ok()),
        };
        self.schedule(|dirty| match user {
            Some(user) => {
                dirty.users.insert(user);
            }
            None => dirty.all = true,
        });
    }

    fn schedule(&self, mark: impl FnOnce(&mut Dirty)) {
        let start = {
            let mut dirty = self.inner.dirty.lock().unwrap_or_else(PoisonError::into_inner);
            mark(&mut dirty);
            !std::mem::replace(&mut dirty.running, true)
        };
        if start {
            let streams = self.clone();
            tokio::spawn(async move { streams.drain().await });
        }
    }

    /// One runner serves what arrived meanwhile in one pass, so a burst is not one check per row.
    async fn drain(&self) {
        loop {
            let (all, tenants, users) = {
                let mut dirty = self.inner.dirty.lock().unwrap_or_else(PoisonError::into_inner);
                if !dirty.all && dirty.tenants.is_empty() && dirty.users.is_empty() {
                    dirty.running = false;
                    return;
                }
                (
                    std::mem::take(&mut dirty.all),
                    std::mem::take(&mut dirty.tenants),
                    std::mem::take(&mut dirty.users),
                )
            };
            self.recheck(|admitted| all || tenants.contains(&admitted.scope.id()) || users.contains(&admitted.user))
                .await;
        }
    }

    /// Checks the streams `filter` selects against the database, tenant by tenant, and ends
    /// each that fails.
    async fn recheck(&self, filter: impl Fn(&Admitted) -> bool) {
        let mut by_tenant: HashMap<TenantId, Vec<(u64, Admitted)>> = HashMap::new();
        for (id, entry) in self.entries().iter() {
            if filter(&entry.admitted) {
                by_tenant
                    .entry(entry.admitted.scope.id())
                    .or_default()
                    .push((*id, entry.admitted.clone()));
            }
        }
        let mut retry: HashSet<TenantId> = HashSet::new();
        for (tenant, streams) in by_tenant {
            let routable = self.inner.tenants.get(tenant).is_some_and(|t| t.is_routable());
            let verdicts = if routable {
                self.verdicts(&streams).await
            } else {
                streams.iter().map(|(id, _)| (*id, Verdict::End(End::Caller))).collect()
            };
            let now = tokio::time::Instant::now();
            let mut entries = self.entries();
            for (id, verdict) in verdicts {
                let Some(entry) = entries.get_mut(&id) else {
                    continue;
                };
                let reason = match verdict {
                    Verdict::Keep => {
                        entry.unchecked_since = None;
                        continue;
                    }
                    Verdict::End(reason) => reason,
                    Verdict::Unknown => {
                        let since = *entry.unchecked_since.get_or_insert(now);
                        if now.duration_since(since) < UNCHECKED_LIMIT {
                            retry.insert(tenant);
                            continue;
                        }
                        tracing::warn!("a module route stream could not be checked for 2 s; it ends");
                        End::Install
                    }
                };
                entry.end.send_if_modified(|current| {
                    let first = current.is_none();
                    if first {
                        *current = Some(reason);
                    }
                    first
                });
            }
        }
        if !retry.is_empty() {
            let streams = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(RETRY_AFTER).await;
                streams.schedule(|dirty| dirty.tenants.extend(retry));
            });
        }
    }

    /// One tenant's streams, in one read snapshot: each module's served routes once, each
    /// caller once.
    async fn verdicts(&self, streams: &[(u64, Admitted)]) -> Vec<(u64, Verdict)> {
        let Some((_, first)) = streams.first() else {
            return Vec::new();
        };
        let unknown = || streams.iter().map(|(id, _)| (*id, Verdict::Unknown)).collect();
        let Ok(mut tx) = self
            .inner
            .db
            .begin_tenant_read(&first.scope, kn_db::NodeBinding::root("kn-core:module_routes/streams"))
            .await
        else {
            return unknown();
        };
        let mut served: HashMap<&str, Option<core_modules::routes::Served>> = HashMap::new();
        let mut callers: HashMap<(Uuid, &str), Verdict> = HashMap::new();
        let mut out = Vec::with_capacity(streams.len());
        for (id, admitted) in streams {
            if !served.contains_key(admitted.module_id.as_str()) {
                let Ok(read) = core_modules::routes::served_of(&mut tx, &admitted.module_id).await else {
                    return unknown();
                };
                served.insert(&admitted.module_id, read);
            }
            let unchanged = served
                .get(admitted.module_id.as_str())
                .and_then(Option::as_ref)
                .is_some_and(|served| {
                    served.install_id == admitted.install
                        && served
                            .routes
                            .iter()
                            .any(|route| route.key == admitted.key && route.route == admitted.route)
                });
            if !unchanged {
                out.push((*id, Verdict::End(End::Install)));
                continue;
            }
            let permission = admitted.route.permission.as_deref().unwrap_or(API_ACCESS);
            let key = (admitted.user, permission);
            let verdict = match callers.get(&key) {
                Some(verdict) => *verdict,
                None => {
                    let verdict = self.caller(&admitted.identity, permission, &mut tx).await;
                    callers.insert(key, verdict);
                    verdict
                }
            };
            out.push((*id, verdict));
        }
        out
    }

    /// Whether the caller is still `ACTIVE` and holds `API_ACCESS` and `permission`.
    async fn caller(&self, identity: &Arc<Identity>, permission: &str, tx: &mut kn_db::TenantTx<'_>) -> Verdict {
        let gate = &self.inner.gate;
        let identity = match gate.refresh_identity(identity).await {
            Ok(Some(refreshed)) => Arc::new(refreshed),
            Ok(None) => identity.clone(),
            Err(_) => return Verdict::Unknown,
        };
        let caller = match gate.caller(&identity, tx).await {
            Ok(caller) => caller,
            // Not `ACTIVE`, or gone.
            Err(error) if error.status().is_client_error() => return Verdict::End(End::Caller),
            Err(_) => return Verdict::Unknown,
        };
        match (
            gate.permission_result(&caller, API_ACCESS),
            gate.permission_result(&caller, permission),
        ) {
            (Ok(true), Ok(true)) => Verdict::Keep,
            (Ok(_), Ok(_)) => Verdict::End(End::Caller),
            _ => Verdict::Unknown,
        }
    }

    /// Ends every stream (`1012` on a socket) and waits up to 5 s for them to leave.
    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        self.end_where(End::Shutdown, |_| true);
        let deadline = tokio::time::Instant::now() + SHUTDOWN_WAIT;
        while self.open() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The background task [`LABEL`]: follows `kn.inval.principal.>` (a lost connection checks
    /// every stream), sweeps the revocation view, and ends every stream at shutdown.
    pub fn task(&self, nats: Nats, broadcast: kn_config::Live<BroadcastSettings>) -> BackgroundTask {
        let streams = self.clone();
        BackgroundTask::critical(LABEL, move |cancel| {
            let (streams, nats, broadcast) = (streams.clone(), nats.clone(), broadcast.clone());
            async move {
                let subscription = Broadcast::subscribe(
                    &nats,
                    KN_INVAL,
                    vec![PRINCIPAL_FILTER.to_owned()],
                    CONSUMER,
                    broadcast,
                    &cancel,
                )
                .await
                .map_err(BoxError::from)?;
                let on_loss = streams.clone();
                let principals = subscription
                    .with_invalidation(Arc::new(move || on_loss.schedule(|dirty| dirty.all = true)))
                    .run(cancel.clone(), |delivery| {
                        streams.on_inval(&delivery);
                        async { Ok::<(), std::convert::Infallible>(()) }
                    });
                let sweep = async {
                    let mut tick = tokio::time::interval(SWEEP_EVERY);
                    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        tokio::select! {
                            () = cancel.cancelled() => break,
                            _ = tick.tick() => streams.sweep(),
                        }
                    }
                };
                tokio::join!(principals, sweep);
                streams.shutdown().await;
                Ok(())
            }
        })
    }
}

/// Registers the stream check last on every config name the realtime handler follows, and on
/// `tenant-modules`, so it runs after this replica applied the change (rule 3).
pub fn follow(
    mut dispatcher: ConfigDispatcher,
    registry: &SystemCollectionRegistry,
    streams: &Streams,
) -> ConfigDispatcher {
    let mut names = crate::realtime::config_names(&dispatcher, registry);
    names.insert(core_events::authz::TENANT_MODULES.to_owned());
    for name in names {
        let streams = streams.clone();
        dispatcher = dispatcher.on(&name, move |delivery| {
            let streams = streams.clone();
            async move { streams.on_config(delivery).await }
        });
    }
    dispatcher
}
