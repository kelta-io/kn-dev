//! The realtime service of one core replica: the handshake, each socket's task, the delivery of
//! record events, the scope recompute, expiry and revocation, and shutdown.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use axum::extract::{FromRef, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use core_api::records::ViewDecision;
use core_api::{ApiError, Gate, ReadDecisions, read_decisions};
use core_events::{ConfigDelivery, ConfigDispatcher, ConfigRegistry, ConfigSubscription};
use core_query::Engine;
use core_settings::api::RequestHead;
use futures::{SinkExt as _, StreamExt as _};
use kn_config::Live;
use kn_db::{Db, TenantId};
use kn_nats::streams::{KELTA_RECORDS, KN_INVAL};
use kn_nats::{Broadcast, BroadcastSettings, Delivery, Nats, Owner, Received};
use kn_revocation::{Follower, RevocationView, jwt_key, now_ms};
use kn_service::{BackgroundTask, BoxError, RequestId, Routes, StartupTask};
use kn_settings::Settings;
use tokio::sync::Notify;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::check::{self, Images, Verdict};
use crate::consumer::{self, ORG_NODE_SUBJECTS, PRINCIPAL_SUBJECTS, RECORD_SUBJECTS, RecordEvent};
use crate::metrics::{Filtered, Metrics};
use crate::protocol::{self, ClientMessage, ErrorMessage, SUBPROTOCOL, close};
use crate::registry::{Held, Registry, SocketId, Subscription, Target};
use crate::settings as keys;
use crate::socket::{Liveness, NotificationGuard, Outgoing, Pushed, Rate, SendQueue};
use crate::watches::{Admitted, Refused, Watches};

/// One access token's sockets: its tenant, user and `jti` (kn-dev spec p9/02 R32).
type TokenKey = (TenantId, Uuid, String);

/// The span of one closure probe (kn-dev spec p9/05 R19): one per tenant of a delivery batch
/// whose events of a `node` collection have targets below the root, one read statement, bound
/// `NodeBinding::root("realtime-reach")`. Its attribute `kn.realtime.events` counts the events
/// it answers.
pub const PROBE_SPAN: &str = "realtime.reach.probe";

/// The socket's route, after the tenant's slug (spec p2/02; core's `realtime.socket` route).
pub const ROUTE_PATH: &str = "/{slug}/ws/realtime";

/// The permission a socket's user must keep (the route's permission).
const API_ACCESS: &str = "API_ACCESS";

/// How many times one subscribe is decided while the socket's scope keeps changing.
const SUBSCRIBE_ATTEMPTS: usize = 8;

/// How often the sweep checks every socket's token against the revocation view (the
/// revocation bound is 1 s, spec p1/09b).
const SWEEP_EVERY: Duration = Duration::from_millis(250);

/// The longest a shutdown waits for the sockets' close frames.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

/// The library's frame limit; a frame between the setting and this is refused by the socket's
/// own check with `1009` and a clean close.
const LIBRARY_MAX_MESSAGE: usize = 65_536;

/// The span of one record event's work for its tenant's subscribers.
pub(crate) const DELIVERY_SPAN: &str = "kn.realtime.delivery";
/// The span of one socket, from its admission to its close.
pub(crate) const SOCKET_SPAN: &str = "kn.realtime.socket";
/// The span of one user's scope recompute.
pub(crate) const RECOMPUTE_SPAN: &str = "kn.realtime.recompute";
/// The span of one tenant's coalesced `manifest.changed`.
pub(crate) const MANIFEST_SPAN: &str = "kn.realtime.manifest";

/// How long a burst of manifest inputs of one tenant waits for one frame (spec p2/33 R26).
const MANIFEST_COALESCE: Duration = Duration::from_millis(250);

/// Whether a tenant's `collection` feeds `GET /api/ui/manifest` (spec p2/33 R26): its rows, the
/// views its routes target, the catalog, the collections a menu lists, and every authorization
/// input a caller's route table depends on, and `ui-messages`, whose catalog the manifest's
/// `messagesVersion` hashes (spec p2/41, X14).
pub fn manifest_input(collection: &str) -> bool {
    matches!(
        collection,
        "ui-routes"
            | "ui-setup-categories"
            | "ui-menus"
            | "ui-themes"
            | "ui-messages"
            | "ui-slot-assignments"
            | "ui-record-actions"
            | "ui-views"
            | "components"
            | "collections"
            | "profiles"
            | "profile-system-permissions"
            | "profile-object-permissions"
            | "permissions"
            // Kn-dev spec p4/12 C34: an install's apply, disable or settle changes `moduleRoutes`
            // (the routes of `active` installs). Kn-dev spec p4/16 C12 removed `moduleBundles`,
            // but the manifest still depends on installs through this member, so the input stays.
            | "tenant-modules"
    )
}

/// What [`Realtime`] is built from.
pub struct Parts<G> {
    /// The record routes' gate: the same identity, caller and access stage.
    pub gate: G,
    /// The record engine: the collection lookup and the re-read.
    pub engine: Engine,
    /// The pool.
    pub db: Db,
    /// The settings.
    pub settings: Settings,
    /// Whether a tenant is routable (the tenant registry's answer).
    pub routable: Arc<dyn Fn(TenantId) -> bool + Send + Sync>,
}

/// The recomputes queued by config deliveries, and whether a runner serves them.
#[derive(Debug, Default)]
struct Dirty {
    every: bool,
    tenants: BTreeSet<TenantId>,
    running: bool,
}

/// One pass of the runner.
#[derive(Debug, PartialEq, Eq)]
enum Work {
    Every,
    Tenants(BTreeSet<TenantId>),
}

impl Dirty {
    /// Queues `tenant`, or every socket on `None`. True when the caller must start the runner.
    fn mark(&mut self, tenant: Option<TenantId>) -> bool {
        match tenant {
            Some(tenant) => {
                self.tenants.insert(tenant);
            }
            None => self.every = true,
        }
        !std::mem::replace(&mut self.running, true)
    }

    /// The next pass, all that is queued; `None` ends the runner.
    fn take(&mut self) -> Option<Work> {
        if std::mem::take(&mut self.every) {
            self.tenants.clear();
            return Some(Work::Every);
        }
        if self.tenants.is_empty() {
            self.running = false;
            return None;
        }
        Some(Work::Tenants(std::mem::take(&mut self.tenants)))
    }
}

/// Lets the next delivery start a runner if this one panics.
struct Runner<'a>(&'a Mutex<Dirty>);

impl Drop for Runner<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).running = false;
        }
    }
}

struct Inner<G: Gate> {
    gate: G,
    engine: Engine,
    db: Db,
    settings: Settings,
    routable: Arc<dyn Fn(TenantId) -> bool + Send + Sync>,
    registry: Registry<G::Identity>,
    watches: Watches,
    revocations: RevocationView,
    reads: Bounded,
    metrics: Metrics,
    shutdown: CancellationToken,
    slots: Mutex<Slots>,
    /// Held for the whole of a scope recompute: the config and principal handlers run on separate
    /// tasks, and a recompute that read before a commit must not apply its scopes after one that
    /// read after it.
    recomputing: tokio::sync::Mutex<()>,
    /// The tenants with a `manifest.changed` waiting out [`MANIFEST_COALESCE`].
    manifest_pending: Mutex<HashSet<TenantId>>,
    /// The ordinary, local-echo and route-notice followers share the config event duplicate window.
    route_notices: ConfigRegistry<()>,
    dirty: Mutex<Dirty>,
}

#[derive(Default)]
struct Slots {
    records: Option<Broadcast>,
    principals: Option<Broadcast>,
    routes: Option<ConfigSubscription>,
    follower: Option<Follower>,
}

/// One record event of a delivery batch, planned before the batch's probe (kn-dev spec p9/05
/// R19 → Batching).
struct Planned<I> {
    tenant: TenantId,
    collection: String,
    event: RecordEvent,
    /// Any target's identity when it was planned: it names the tenant a probe reads in.
    identity: Arc<I>,
    /// The distinct nodes of its bindings whose subscription held a reach when it was planned:
    /// empty, no batch probe. Its targets themselves are read again when it is decided.
    probed: BTreeSet<Uuid>,
    /// The nodes its images name (`data`'s and `previousData`'s).
    nodes: Vec<Uuid>,
    /// Its delivery span (kn-dev spec p5/17 C5).
    span: tracing::Span,
}

/// One tenant's probe answer for a batch: the binding nodes it covered, and the pairs it read
/// (`None` when it failed or timed out).
type Answer = (BTreeSet<Uuid>, Option<core_org_tree::ReachPairs>);

/// One tenant's probe of a batch: the union of its planned events' nodes and probed targets.
struct Probe<'a, I> {
    /// Any target's identity: it names the tenant.
    identity: &'a I,
    targets: BTreeSet<Uuid>,
    nodes: BTreeSet<Uuid>,
    events: usize,
}

/// The realtime service. Cheap to clone; every clone is the same service.
pub struct Realtime<G: Gate> {
    inner: Arc<Inner<G>>,
}

impl<G: Gate> Clone for Realtime<G> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<G: Gate> std::fmt::Debug for Realtime<G> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Realtime")
            .field("sockets", &self.inner.registry.sockets())
            .finish_non_exhaustive()
    }
}

/// At most `limit` re-reads in flight (`realtime.delivery.max-concurrent-reads`, read at each
/// acquire).
#[derive(Default)]
struct Bounded {
    in_flight: AtomicUsize,
    freed: Notify,
}

struct Permit<'a>(&'a Bounded);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
        self.0.freed.notify_one();
    }
}

impl Bounded {
    async fn acquire(&self, limit: usize) -> Permit<'_> {
        loop {
            let freed = self.freed.notified();
            let current = self.in_flight.load(Ordering::Acquire);
            if current < limit
                && self
                    .in_flight
                    .compare_exchange(current, current + 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                return Permit(self);
            }
            freed.await;
        }
    }
}

/// What a socket's handshake established.
struct Admission<I> {
    identity: Arc<I>,
    tenant: TenantId,
    user: Uuid,
    expires_at: i64,
    jti: String,
}

/// How a socket's task ended.
enum Ended {
    /// A close frame was sent or received with this code.
    Closed(u16),
    /// No frame for two ping intervals: the connection is dropped (`closes{code="timeout"}`).
    Timeout,
    /// The connection failed or ended without a close frame.
    Gone,
}

impl Ended {
    fn label(&self) -> String {
        match self {
            Ended::Closed(code) => code.to_string(),
            Ended::Timeout => "timeout".into(),
            Ended::Gone => "1006".into(),
        }
    }
}

/// The `error` message of a list read's refusal, when it is one (`404` or `403`).
fn refusal(error: &ApiError, collection: &str) -> Option<ErrorMessage> {
    let code = match error.status() {
        StatusCode::NOT_FOUND => protocol::NOT_FOUND,
        StatusCode::FORBIDDEN => protocol::FORBIDDEN,
        _ => return None,
    };
    let detail = error
        .errors()
        .first()
        .and_then(|e| e["detail"].as_str())
        .unwrap_or_default()
        .to_owned();
    Some(ErrorMessage {
        code,
        detail,
        collection: Some(collection.to_owned()),
    })
}

/// Whether the handshake offers `kn.realtime.v1` (every `Sec-WebSocket-Protocol` header read as
/// one comma-separated list).
fn offers_subprotocol(head: &RequestHead) -> bool {
    head.headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|entry| entry.trim() == SUBPROTOCOL)
}

impl<G: Gate> Realtime<G>
where
    G::Identity: std::fmt::Debug,
{
    /// The service of one replica.
    pub fn new(parts: Parts<G>) -> Self {
        let Parts {
            gate,
            engine,
            db,
            settings,
            routable,
        } = parts;
        Self {
            inner: Arc::new(Inner {
                gate,
                engine,
                db,
                settings,
                routable,
                registry: Registry::default(),
                watches: Watches::default(),
                revocations: RevocationView::new(),
                reads: Bounded::default(),
                metrics: Metrics::new(),
                shutdown: CancellationToken::new(),
                slots: Mutex::new(Slots::default()),
                recomputing: tokio::sync::Mutex::new(()),
                manifest_pending: Mutex::default(),
                route_notices: ConfigRegistry::new(()),
                dirty: Mutex::default(),
            }),
        }
    }

    /// Adds `GET /{slug}/ws/realtime`.
    pub fn add<S>(routes: Routes<S>) -> Routes<S>
    where
        S: Clone + Send + Sync + 'static,
        Realtime<G>: FromRef<S>,
    {
        routes.get(ROUTE_PATH, handshake::<G>)
    }

    /// Sockets open on this replica.
    pub fn sockets(&self) -> usize {
        self.inner.registry.sockets()
    }

    /// The revocation view the sweep reads.
    pub fn revocations(&self) -> &RevocationView {
        &self.inner.revocations
    }

    // --- the handshake and the socket's task ---

    async fn admit(&self, head: &RequestHead) -> Result<Admission<G::Identity>, ApiError> {
        let inner = &self.inner;
        let identity = inner.gate.identify(head).await?;
        let (credential, jti, user) = socket_holder(&inner.gate, &identity)?;
        inner.gate.admit_socket(&identity)?;
        let decided = read_decisions(&inner.gate, &inner.engine, &inner.db, &identity, &[], API_ACCESS).await?;
        if !decided.holds {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "Insufficient permissions",
            ));
        }
        Ok(Admission {
            tenant: inner.gate.scope(&identity).id(),
            identity: Arc::new(identity),
            user,
            expires_at: credential.expires_at(),
            jti,
        })
    }

    async fn serve(self, socket: WebSocket, admission: Admission<G::Identity>) {
        // One socket is one tenant's unit of work, its tenant from the verified assertion.
        let span = tracing::info_span!(parent: None, SOCKET_SPAN);
        kn_telemetry::tenant::record(&span, admission.tenant.as_uuid());
        tracing::Instrument::instrument(self.serve_socket(socket, admission), span).await;
    }

    async fn serve_socket(self, socket: WebSocket, admission: Admission<G::Identity>) {
        let inner = &self.inner;
        let platform = inner.settings.platform();
        let tenant_view = match inner.settings.tenant(admission.tenant).await {
            Ok(view) => view,
            Err(_) => platform.clone(),
        };
        let queue = Arc::new(SendQueue::new(keys::send_queue_messages(&platform)));
        let admitted = inner.registry.admit(
            admission.tenant,
            admission.user,
            admission.jti.clone(),
            admission.identity.clone(),
            queue.clone(),
            keys::limits(&tenant_view, &platform),
        );
        let id = match admitted {
            Ok(id) => id,
            Err(refused) => {
                tracing::debug!(tenant = %admission.tenant, user = %admission.user, ?refused, "realtime socket over a connection limit");
                let mut socket = socket;
                let _ = socket
                    .send(Message::Close(Some(CloseFrame {
                        code: close::TRY_AGAIN_LATER,
                        reason: "connection limit".into(),
                    })))
                    .await;
                inner.metrics.refused("1013");
                return;
            }
        };
        inner.metrics.opened();
        tracing::debug!(tenant = %admission.tenant, user = %admission.user, socket = id, "realtime socket open");
        let ended = self.run(id, socket, &admission, &queue).await;
        let removed = inner.registry.remove(id);
        inner.watches.remove(id);
        inner.metrics.closed(&ended.label(), removed);
        tracing::debug!(tenant = %admission.tenant, user = %admission.user, socket = id, code = %ended.label(), "realtime socket closed");
    }

    async fn run(
        &self,
        id: SocketId,
        socket: WebSocket,
        admission: &Admission<G::Identity>,
        queue: &Arc<SendQueue>,
    ) -> Ended {
        let inner = &self.inner;
        let (mut sink, mut stream) = socket.split();
        let ping_every = keys::ping_interval(&inner.settings.platform());
        let mut ping = tokio::time::interval_at(Instant::now() + ping_every, ping_every);
        ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut liveness = Liveness::new(Instant::now());
        let mut rate = Rate::new();
        let expires_in = Duration::from_millis(u64::try_from(admission.expires_at * 1000 - now_ms()).unwrap_or(0));
        let expiry = tokio::time::sleep(expires_in);
        tokio::pin!(expiry);
        let closing = |code: u16, reason: &str| {
            Message::Close(Some(CloseFrame {
                code,
                reason: reason.into(),
            }))
        };
        loop {
            tokio::select! {
                biased;
                () = inner.shutdown.cancelled() => {
                    let _ = sink.send(closing(close::RESTART, "service restart")).await;
                    return Ended::Closed(close::RESTART);
                }
                () = &mut expiry => {
                    let _ = sink.send(closing(close::REAUTHENTICATE, "token expired")).await;
                    return Ended::Closed(close::REAUTHENTICATE);
                }
                out = queue.next() => match out {
                    Outgoing::Text(text) => {
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            return Ended::Gone;
                        }
                    }
                    Outgoing::GuardedText(text, guard) => {
                        if guard.current() {
                            if sink.send(Message::Text(text.into())).await.is_err() { return Ended::Gone; }
                        } else {
                            // The frame was already dequeued when its scope closed. Signal
                            // the missed notification without exposing it or losing controls.
                            queue.invalidate();
                        }
                    }
                    Outgoing::Close(code, reason) => {
                        let _ = sink.send(closing(code, &reason)).await;
                        return Ended::Closed(code);
                    }
                },
                _ = ping.tick() => {
                    if liveness.is_dead(Instant::now(), ping_every) {
                        return Ended::Timeout;
                    }
                    if sink.send(Message::Ping(Default::default())).await.is_err() {
                        return Ended::Gone;
                    }
                }
                frame = stream.next() => {
                    let Some(frame) = frame else { return Ended::Gone };
                    let platform = inner.settings.platform();
                    let frame = match frame {
                        Ok(frame) => frame,
                        Err(error) => {
                            tracing::debug!(socket = id, %error, "realtime socket read failed");
                            // The library refuses a frame over its own limit; say why when it can.
                            let _ = sink.send(closing(close::TOO_BIG, "message too big")).await;
                            return Ended::Closed(close::TOO_BIG);
                        }
                    };
                    liveness.seen(Instant::now());
                    match frame {
                        Message::Text(text) => {
                            if rate.over(Instant::now(), keys::client_messages_per_minute(&platform)) {
                                let _ = sink.send(closing(close::POLICY, "message rate limit")).await;
                                return Ended::Closed(close::POLICY);
                            }
                            if text.len() > keys::max_message_bytes(&platform) {
                                let _ = sink.send(closing(close::TOO_BIG, "message too big")).await;
                                return Ended::Closed(close::TOO_BIG);
                            }
                            self.on_message(id, admission, queue, text.as_str()).await;
                        }
                        Message::Binary(_) => {
                            let _ = sink.send(closing(close::UNSUPPORTED, "binary frames are not supported")).await;
                            return Ended::Closed(close::UNSUPPORTED);
                        }
                        Message::Close(frame) => {
                            return Ended::Closed(frame.map_or(close::NORMAL, |f| f.code));
                        }
                        Message::Ping(_) | Message::Pong(_) => {}
                    }
                }
            }
        }
    }

    async fn on_message(&self, id: SocketId, admission: &Admission<G::Identity>, queue: &Arc<SendQueue>, text: &str) {
        match protocol::parse(text) {
            Err(error) => {
                queue.push_control(error.text());
            }
            Ok(ClientMessage::Unsubscribe(name)) => {
                if self.inner.registry.unsubscribe(id, &name) {
                    self.inner.metrics.subscriptions(-1);
                }
                queue.push_control(protocol::unsubscribed(&name));
            }
            Ok(ClientMessage::Subscribe(name)) => self.subscribe(id, admission, queue, name).await,
            Ok(ClientMessage::ViewSubscribe { subscription, view }) => {
                self.watch(id, admission, queue, subscription, &view).await;
            }
            Ok(ClientMessage::ViewUnsubscribe(subscription)) => self.inner.watches.retire(id, subscription),
        }
    }

    /// `view.subscribe`: the watch is registered first, so an event during the admission reaches
    /// it. The admission is the render's own (spec p2/29 annex §2); nothing is taken from the
    /// client but the name.
    async fn watch(
        &self,
        id: SocketId,
        admission: &Admission<G::Identity>,
        queue: &Arc<SendQueue>,
        subscription: Uuid,
        view: &str,
    ) {
        let inner = &self.inner;
        let most = match inner.settings.tenant(admission.tenant).await {
            Ok(settings) => keys::max_subscriptions(&settings),
            Err(_) => 0,
        };
        match inner
            .watches
            .begin(id, admission.tenant, admission.user, queue, subscription, most)
        {
            Ok(_) => {}
            Err(Refused::Reused) => {
                queue.push_control(ErrorMessage::invalid_id().text());
                return;
            }
            Err(Refused::Limit) => {
                queue.push_control(ErrorMessage::watch_limit().text());
                return;
            }
        }
        match inner.gate.admit_view(&admission.identity, view).await {
            ViewDecision::Admitted { view, setup } => {
                inner.watches.admitted(id, subscription, Admitted { view, setup });
            }
            ViewDecision::Denied => inner.watches.refused(id, subscription, true),
            ViewDecision::Unavailable => inner.watches.refused(id, subscription, false),
            ViewDecision::Reauthenticate => queue.close(close::REAUTHENTICATE, "access lost"),
        }
    }

    /// Every subscribe is answered. A decision the socket's scope epoch outran is made again on the
    /// new epoch; a socket whose scope keeps changing is told to try again later.
    async fn subscribe(&self, id: SocketId, admission: &Admission<G::Identity>, queue: &SendQueue, name: String) {
        for _ in 0..SUBSCRIBE_ATTEMPTS {
            if self.decide_subscribe(id, admission, queue, &name).await {
                return;
            }
        }
        queue.close(close::TRY_AGAIN_LATER, "scope changing");
    }

    /// The subscribe decision: the list path's read decision for the socket's caller; the
    /// subscription is in the routing index before `subscribed` is queued. `false` when the scope
    /// epoch moved during the decision, so nothing was answered.
    async fn decide_subscribe(
        &self,
        id: SocketId,
        admission: &Admission<G::Identity>,
        queue: &SendQueue,
        name: &str,
    ) -> bool {
        let inner = &self.inner;
        let Some(epoch) = inner.registry.scope_epoch(id) else {
            return true;
        };
        let names = [name.to_owned()];
        let decided = read_decisions(
            &inner.gate,
            &inner.engine,
            &inner.db,
            &admission.identity,
            &names,
            API_ACCESS,
        )
        .await;
        if !inner.registry.epoch_current(id, epoch) {
            return false;
        }
        let decision = match decided {
            Ok(ReadDecisions { holds: false, .. }) => {
                queue.close(close::REAUTHENTICATE, "access revoked");
                return true;
            }
            Ok(ReadDecisions { collections, .. }) => collections.into_iter().next(),
            Err(error) if error.status() == StatusCode::UNAUTHORIZED => {
                queue.close(close::REAUTHENTICATE, "access revoked");
                return true;
            }
            Err(error) => Some(Err(error)),
        };
        match decision {
            Some(Ok(decision)) => {
                let max = match inner.settings.tenant(admission.tenant).await {
                    Ok(view) => keys::max_subscriptions(&view),
                    Err(_) => keys::max_subscriptions(&inner.settings.platform()),
                };
                let before = inner.registry.collections(id).len();
                // Kn-dev spec p9/05 R19: the subscription holds no reach.
                let Some(subscription) = Subscription::of(decision.collection, decision.scope) else {
                    tracing::warn!(socket = id, collection = %name, "realtime subscribe: a reach nested in the scope");
                    queue.close(close::INTERNAL, "internal error");
                    return true;
                };
                match inner.registry.subscribe_at(id, epoch, name, subscription, max) {
                    Some(Ok(())) => {
                        let after = inner.registry.collections(id).len();
                        inner
                            .metrics
                            .subscriptions(i64::try_from(after).unwrap_or(0) - i64::try_from(before).unwrap_or(0));
                        queue.push_control(protocol::subscribed(name));
                    }
                    Some(Err(_)) => {
                        queue.push_control(protocol::subscription_limit(name).text());
                    }
                    None => return false,
                }
            }
            Some(Err(error)) => match refusal(&error, name) {
                Some(message) => {
                    queue.push_control(message.text());
                }
                None => {
                    tracing::warn!(socket = id, collection = %name, status = %error.status(), "realtime subscribe failed");
                    queue.close(close::INTERNAL, "internal error");
                }
            },
            None => {}
        }
        true
    }

    // --- delivery ---

    /// Hands a batch of `KELTA_RECORDS` messages, in the consumer's order, to the subscriptions
    /// of their tenants and collections (kn-dev spec p9/05 R19 → Batching). Each event is
    /// planned (the nodes its probe needs), then one closure probe per tenant of the batch
    /// answers every planned event that needs one, then each event is decided and queued in
    /// order: an event's deliveries (re-reads included) finish before the next event's start, so
    /// a socket sees a record's changes in commit order.
    async fn deliver(&self, batch: &[Received]) {
        let planned: Vec<_> = batch.iter().filter_map(|received| self.plan(received)).collect();
        if planned.is_empty() {
            return;
        }
        let answers = self.probe_batch(&planned).await;
        for planned in planned {
            let span = planned.span.clone();
            let answer = answers.get(&planned.tenant);
            tracing::Instrument::instrument(self.decide(planned, answer), span).await;
        }
    }

    /// One message's plan: its event and the nodes the batch's probe reads for it (R19). `None`
    /// for a message nobody on the replica subscribes to (dropped before its payload is decoded)
    /// or one that is not a record event.
    fn plan(&self, received: &Received) -> Option<Planned<G::Identity>> {
        let inner = &self.inner;
        let (tenant, collection) = consumer::record_subject(&received.subject)?;
        // Nobody subscribes: dropped before the payload is decoded.
        if !inner.registry.has_subscribers(tenant, collection) {
            return None;
        }
        // The event's work for its tenant's subscribers (kn-dev spec p5/17 C5).
        let span = tracing::info_span!(parent: None, DELIVERY_SPAN, collection);
        kn_telemetry::tenant::record(&span, tenant.as_uuid());
        let entered = span.enter();
        let event = consumer::decode(&received.payload)?;
        if event.collection != collection {
            tracing::warn!(subject = %received.subject, "realtime: a record event whose collection is not its subject's is skipped");
            return None;
        }
        // R19: the nodes of every binding whose subscription holds a reach. The targets are read
        // again when the event is decided, so their scope and its epoch are current then.
        let targets = inner.registry.targets(tenant, collection);
        let identity = targets.first()?.identity.clone();
        let probed = self.probed(&targets);
        let nodes = check::event_nodes(Images {
            data: event.data.as_ref(),
            previous: event.previous.as_ref(),
        });
        drop(entered);
        Some(Planned {
            tenant,
            collection: collection.to_owned(),
            event,
            identity,
            probed,
            nodes,
            span,
        })
    }

    /// The distinct nodes of `targets`' bindings whose subscription holds a reach (R19).
    fn probed(&self, targets: &[Target<G::Identity>]) -> BTreeSet<Uuid> {
        targets
            .iter()
            .filter(|target| target.subscription.reach)
            .filter_map(|target| self.inner.gate.bound(&target.identity).map(|(node, _)| node))
            .collect()
    }

    /// R19 → Batching: one probe per tenant of the batch, over the union of its planned events'
    /// nodes and of their probed bindings' nodes, all run before any event of the batch is
    /// decided.
    async fn probe_batch(&self, planned: &[Planned<G::Identity>]) -> HashMap<TenantId, Answer> {
        let mut probes: BTreeMap<TenantId, Probe<'_, G::Identity>> = BTreeMap::new();
        for planned in planned {
            if planned.probed.is_empty() || planned.nodes.is_empty() {
                continue;
            }
            let probe = probes.entry(planned.tenant).or_insert_with(|| Probe {
                identity: &planned.identity,
                targets: BTreeSet::new(),
                nodes: BTreeSet::new(),
                events: 0,
            });
            probe.targets.extend(&planned.probed);
            probe.nodes.extend(&planned.nodes);
            probe.events += 1;
        }
        let runs = probes.into_iter().map(|(tenant, probe)| async move {
            let targets: Vec<Uuid> = probe.targets.iter().copied().collect();
            let nodes: Vec<Uuid> = probe.nodes.into_iter().collect();
            let pairs = self.probe(tenant, probe.identity, &targets, &nodes, probe.events).await;
            (tenant, (probe.targets, pairs))
        });
        futures::future::join_all(runs).await.into_iter().collect()
    }

    /// The reach answers of one event for `probed`, its reach bindings' nodes as read when it is
    /// decided: `None` when there are none; `Some(None)` when its probe failed. A node the
    /// batch's probe did not cover (a binding subscribed since the event was planned) is read by
    /// a probe of its own, so no binding is decided without an answer.
    async fn reach_answers(
        &self,
        tenant: TenantId,
        identity: Option<&G::Identity>,
        probed: &BTreeSet<Uuid>,
        nodes: &[Uuid],
        answer: Option<&Answer>,
    ) -> Option<Option<core_org_tree::ReachPairs>> {
        if probed.is_empty() {
            return None;
        }
        if nodes.is_empty() {
            // No image names a node: the reach has no answer (re-read, R20).
            return Some(Some(core_org_tree::ReachPairs::default()));
        }
        let (covered, pairs) = match answer {
            Some((covered, pairs)) => (Some(covered), pairs.clone()),
            None => (None, Some(core_org_tree::ReachPairs::default())),
        };
        // A failed or timed-out batch probe delivers nothing for the events it covers.
        let mut pairs = pairs?;
        let missing: Vec<Uuid> = probed
            .iter()
            .filter(|node| !covered.is_some_and(|covered| covered.contains(node)))
            .copied()
            .collect();
        if !missing.is_empty() {
            let extra = match identity {
                Some(identity) => self.probe(tenant, identity, &missing, nodes, 1).await,
                None => None,
            };
            pairs.extend(extra?);
        }
        Some(Some(pairs))
    }

    /// Decides one planned event for each of its bindings and queues it, with its targets read
    /// now. `answer`: its tenant's batch probe, if one ran.
    async fn decide(&self, planned: Planned<G::Identity>, answer: Option<&Answer>) {
        let inner = &self.inner;
        let Planned {
            tenant,
            collection,
            event,
            nodes,
            ..
        } = planned;
        let targets = inner.registry.targets(tenant, &collection);
        let probed = self.probed(&targets);
        let identity = targets.first().map(|target| target.identity.clone());
        let pairs = self
            .reach_answers(tenant, identity.as_deref(), &probed, &nodes, answer)
            .await;
        let pairs = pairs.as_ref().map(Option::as_ref);
        // Kn-dev spec p9/05 R18: one decision per (event, user, binding): the sockets of one
        // user's one binding share it; one user's two bindings are decided apart.
        let mut by_binding: BTreeMap<(Uuid, Option<Uuid>), Vec<_>> = BTreeMap::new();
        for target in targets {
            let assignment = inner.gate.bound(&target.identity).map(|(_, assignment)| assignment);
            by_binding.entry((target.user, assignment)).or_default().push(target);
        }
        let collection = event.collection.as_str();
        let text = protocol::record_changed(
            collection,
            event.change.as_str(),
            // Kn-dev spec p10/09 R36: a frame carries the record's wire id.
            &inner.engine.wire_id(tenant, collection, &event.record_id),
            &protocol::timestamp(event.timestamp),
        );
        let images = Images {
            data: event.data.as_ref(),
            previous: event.previous.as_ref(),
        };
        let mut deliver = Vec::new();
        let mut reread = Vec::new();
        for (_, targets) in by_binding {
            let first = &targets[0];
            let subscription = &first.subscription;
            if !check::field_admits(
                &subscription.scope,
                &subscription.collection,
                event.change,
                &event.changed,
            ) {
                for _ in &targets {
                    inner.metrics.filtered(Filtered::NoAccess);
                }
                continue;
            }
            let reach = if subscription.reach {
                let node = inner.gate.bound(&first.identity).map(|(node, _)| node);
                match (pairs, node) {
                    (Some(Some(pairs)), Some(node)) => Some(check::InReach::of(
                        pairs,
                        node,
                        subscription.collection.tree.up(),
                        images,
                    )),
                    // A failed or timed-out probe delivers nothing for the events it covers (R19).
                    _ => {
                        for _ in &targets {
                            inner.metrics.filtered(Filtered::Error);
                        }
                        continue;
                    }
                }
            } else {
                None
            };
            match check::check(&subscription.scope, reach, event.change, images) {
                Verdict::Deliver => deliver.extend(targets),
                Verdict::NoAccess => {
                    for _ in &targets {
                        inner.metrics.filtered(Filtered::NoAccess);
                    }
                }
                Verdict::Undecidable if event.change == check::Change::Deleted => {
                    for _ in &targets {
                        inner.metrics.filtered(Filtered::Undecidable);
                    }
                }
                Verdict::Undecidable => reread.push(targets),
            }
        }
        if !reread.is_empty() {
            let event = &event;
            let reads = reread.into_iter().map(|targets| async move {
                let readable = self.reread(&targets[0].identity, &targets[0].subscription, event).await;
                (targets, readable)
            });
            for (targets, readable) in futures::future::join_all(reads).await {
                match readable {
                    Some(true) => deliver.extend(targets),
                    Some(false) => {
                        for _ in &targets {
                            inner.metrics.filtered(Filtered::Undecidable);
                        }
                    }
                    None => {
                        for _ in &targets {
                            inner.metrics.filtered(Filtered::Error);
                        }
                    }
                }
            }
        }
        let latency = (jiff::Timestamp::now() - event.timestamp)
            .total(jiff::Unit::Second)
            .unwrap_or_default();
        for target in deliver {
            // A target/re-read may have been captured before a revoke or principal move.
            // Retain the guard through queueing and check again at the actual socket send.
            let weak = Arc::downgrade(&self.inner);
            let identity = target.identity.clone();
            let collection = target.subscription.collection.clone();
            let (socket, epoch) = (target.socket, target.scope_epoch);
            let guard = NotificationGuard::new(move || {
                weak.upgrade().is_some_and(|inner| {
                    inner.registry.delivery_current(socket, epoch) && inner.gate.current(&identity, &collection)
                })
            });
            if !guard.current() {
                target.queue.invalidate();
                inner.metrics.filtered(Filtered::NoAccess);
                continue;
            }
            match target.queue.push_authorized(text.clone(), guard) {
                Pushed::Queued => inner.metrics.delivered(latency),
                Pushed::Overflowed(dropped) => inner.metrics.dropped(dropped),
                Pushed::Closing => {}
            }
        }
    }

    /// Kn-dev spec p9/05 R19's probe: the closure rows between `nodes` (the images' nodes of the
    /// batch's events of one tenant) and `targets` (the distinct nodes of their bindings whose
    /// subscription holds a reach), in one statement, in a read `TenantTx` bound at the root
    /// (the closure is the tree's, read for many bindings at once), under the delivery reads'
    /// permit and the transaction's statement timeout. `None` when it failed or timed out:
    /// nothing is delivered below the root for the events it covers.
    async fn probe(
        &self,
        tenant: TenantId,
        identity: &G::Identity,
        targets: &[Uuid],
        nodes: &[Uuid],
        events: usize,
    ) -> Option<core_org_tree::ReachPairs> {
        let inner = &self.inner;
        let _permit = inner
            .reads
            .acquire(keys::max_concurrent_reads(&inner.settings.platform()))
            .await;
        let scope = inner.gate.scope(identity);
        let read = async {
            let mut tx = inner
                .db
                .begin_tenant_read(&scope, kn_db::NodeBinding::root("realtime-reach"))
                .await
                .ok()?;
            let pairs = core_org_tree::reach_pairs(&mut tx, targets, nodes).await.ok()?;
            tx.commit().await.ok()?;
            Some(pairs)
        };
        let span = tracing::info_span!(
            parent: None,
            PROBE_SPAN,
            kn.realtime.targets = targets.len(),
            kn.realtime.event_nodes = nodes.len(),
            kn.realtime.events = events
        );
        kn_telemetry::tenant::record(&span, tenant.as_uuid());
        let pairs = tracing::Instrument::instrument(read, span).await;
        if pairs.is_none() {
            tracing::warn!(
                events,
                "realtime reach probe failed; its events are not delivered below the root"
            );
        }
        pairs
    }

    /// The re-read of an event the images cannot decide: the record by id as the subscriber, in
    /// one read `TenantTx` bound to the subscriber's binding (kn-dev spec p9/05 R20). A
    /// subscription that holds a reach reads with a scope the access stage answers in that
    /// transaction, so its reach is the closure as it is then; any other with its own scope.
    /// `None` when it failed.
    async fn reread(&self, identity: &G::Identity, subscription: &Subscription, event: &RecordEvent) -> Option<bool> {
        let inner = &self.inner;
        let id = Uuid::try_parse(&event.record_id).ok()?;
        let _permit = inner
            .reads
            .acquire(keys::max_concurrent_reads(&inner.settings.platform()))
            .await;
        let scope = inner.gate.scope(identity);
        let read = async {
            let mut tx = inner
                .db
                .begin_tenant_read(&scope, inner.gate.binding(identity))
                .await
                .ok()?;
            let fresh;
            let read_scope = if subscription.reach {
                let caller = inner.gate.caller(identity, &mut tx).await.ok()?;
                fresh = match inner
                    .gate
                    .access(&caller, &mut tx, &subscription.collection, core_api::Operation::Read)
                    .await
                {
                    Ok(scope) => scope,
                    // Refused at the binding now: not readable.
                    Err(error) if error.is_denial() => return Some(false),
                    Err(_) => return None,
                };
                &fresh
            } else {
                &subscription.scope
            };
            let readable = inner
                .engine
                .readable(&mut tx, &subscription.collection, read_scope, id)
                .await
                .ok()?;
            tx.commit().await.ok()?;
            Some(readable)
        };
        let readable = read.await;
        if readable.is_none() {
            tracing::warn!(collection = %event.collection, "realtime re-read failed; the event is not delivered");
        }
        readable
    }

    /// The record consumer's `reloaded`: events may have been missed, so every socket resyncs.
    fn resync_all(&self) {
        let held = self.inner.registry.held(|_| true);
        for socket in &held {
            if let Pushed::Overflowed(dropped) = socket.queue.push_control(protocol::resync()) {
                self.inner.metrics.dropped(dropped);
            }
        }
        self.inner.metrics.reloaded(held.len());
    }

    // --- scope changes (rule 3: only from the config and principal handlers) ---

    /// The `ConfigChanged` handler, registered after every registry's own on each config name, so
    /// it runs once the replica applied the change: a tenant event recomputes that tenant's
    /// scopes, `reloaded` every scope; any delivery closes the sockets of tenants no longer
    /// routable (`4001`).
    pub async fn on_config(&self, delivery: ConfigDelivery) -> Result<(), BoxError> {
        if let Some(reload) = delivery.requested_reload() {
            self.on_reload(&reload.collection, reload.tenant());
            return Ok(());
        }
        self.suspend_config(&delivery);
        let route_change = delivery.collection() == Some("ui-routes");
        if route_change {
            self.route_notice(&delivery).await?;
        } else {
            self.on_view_input(&delivery);
        }
        self.close_unroutable();
        if delivery.is_reloaded() {
            self.schedule(None);
        } else if let Some(tenant) = delivery.tenant() {
            self.schedule(Some(tenant));
            if !route_change && delivery.collection().is_some_and(manifest_input) {
                self.manifest_changed(tenant);
            }
        } else {
            self.schedule(None);
            keys::warn_on_ping_interval(&self.inner.settings.platform());
        }
        Ok(())
    }

    /// A committed route change needs no registry rebuild before notifying an open shell:
    /// the manifest and setup access are read from committed SQL. The independent consumer
    /// and ordinary follower/local echo share the existing config duplicate window.
    async fn route_notice(&self, delivery: &ConfigDelivery) -> Result<(), BoxError> {
        if let Some(tenant) = delivery.tenant()
            && delivery.collection() == Some("ui-routes")
        {
            self.inner
                .route_notices
                .apply(delivery, |_, _| async {
                    self.inner
                        .watches
                        .on_change(tenant, crate::watches::Effect::SetupAccess);
                    self.manifest_changed(tenant);
                    Ok::<(), BoxError>(())
                })
                .await?;
        }
        Ok(())
    }

    /// `kn.config.reload` of `collection` for `tenant`, or every tenant (spec p2/41, R13): the
    /// handler of that one name. It suspends and queues a recompute of only the sockets it reaches, ends
    /// the view watches the type feeds ([`crate::watches::Watches::on_reload`]: a `ui-*` type
    /// closes every app watch, a setup watch only on its own inputs), and for a `ui-*` type or
    /// another manifest input sends `manifest.changed`, so an open shell re-reads and re-admits.
    fn on_reload(&self, collection: &str, tenant: Option<TenantId>) {
        let reaches = move |socket_tenant: TenantId| tenant.is_none_or(|tenant| tenant == socket_tenant);
        self.inner.registry.suspend_input(|socket| reaches(socket.tenant));
        self.inner.watches.on_reload(tenant, collection);
        self.close_unroutable();
        self.schedule(tenant);
        if collection.starts_with("ui-") || manifest_input(collection) {
            let tenants: HashSet<TenantId> = self
                .inner
                .registry
                .held(|socket| reaches(socket.tenant))
                .iter()
                .map(|socket| socket.tenant)
                .collect();
            tenants.into_iter().for_each(|tenant| self.manifest_changed(tenant));
        }
        if tenant.is_none() && collection.starts_with("setting") {
            keys::warn_on_ping_interval(&self.inner.settings.platform());
        }
    }

    /// Tells every socket of `tenant`, once per burst, to re-read the manifest (spec p2/33 R26).
    /// The frame says nothing about what changed, so it needs no per-caller check.
    fn manifest_changed(&self, tenant: TenantId) {
        let first = self.manifest_pending().insert(tenant);
        if !first {
            return;
        }
        let this = self.clone();
        let span = tracing::info_span!(parent: None, MANIFEST_SPAN);
        kn_telemetry::tenant::record(&span, tenant.as_uuid());
        tokio::spawn(tracing::Instrument::instrument(
            async move {
                tokio::select! {
                    () = tokio::time::sleep(MANIFEST_COALESCE) => {}
                    () = this.inner.shutdown.cancelled() => {}
                }
                this.manifest_pending().remove(&tenant);
                for socket in this.inner.registry.held(|socket| socket.tenant == tenant) {
                    if let Pushed::Overflowed(dropped) = socket.queue.push_control(protocol::manifest_changed()) {
                        this.inner.metrics.dropped(dropped);
                    }
                }
            },
            span,
        ));
    }

    /// Queues a recompute of `tenant`, or of every socket (spec p2/31 R35). Deliveries run one at
    /// a time, so one recompute per delivery would cost a burst's length: the handler returns
    /// here, and a single runner serves what arrived meanwhile in one pass. Reached sockets stay
    /// suspended until that pass, so a queued recompute never serves an old scope.
    fn schedule(&self, tenant: Option<TenantId>) {
        if self.dirty().mark(tenant) {
            let hub = self.clone();
            kn_telemetry::spawn_detached("realtime recompute", async move { hub.drain().await });
        }
    }

    fn dirty(&self) -> std::sync::MutexGuard<'_, Dirty> {
        self.inner.dirty.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn drain(&self) {
        let _runner = Runner(&self.inner.dirty);
        loop {
            let work = self.dirty().take();
            match work {
                Some(Work::Every) => self.recompute(|_| true).await,
                Some(Work::Tenants(tenants)) => self.recompute(|socket| tenants.contains(&socket.tenant)).await,
                None => return,
            }
        }
    }

    /// Ends the view watches `delivery` reaches, before any recompute.
    fn on_view_input(&self, delivery: &ConfigDelivery) {
        let watches = &self.inner.watches;
        if delivery.is_reloaded() {
            watches.resync();
        } else if let Some(tenant) = delivery.tenant() {
            let id = delivery.changed().map(|changed| changed.record_id);
            watches.on_change(
                tenant,
                crate::watches::effect(delivery.collection().unwrap_or_default(), id),
            );
        } else if delivery.collection().is_some_and(|name| name.starts_with("setting")) {
            watches.on_platform();
        }
    }

    /// Synchronous pre-handler/loss transition: no SQL or async recompute can emit using old
    /// scopes after this returns. Recovery only resumes matching recomputation epochs.
    pub fn suspend_all(&self) {
        self.inner.watches.resync();
        self.inner.registry.suspend(|_| true);
    }

    /// Called before config handler SQL; platform/reload deliveries conservatively suspend
    /// all sockets, tenant deliveries only that tenant.
    pub fn suspend_config(&self, delivery: &ConfigDelivery) {
        if delivery.is_reloaded() {
            self.suspend_all();
        } else if let Some(tenant) = delivery.tenant() {
            self.inner.registry.suspend_input(|socket| socket.tenant == tenant);
        } else {
            self.inner.registry.suspend_input(|_| true);
        }
    }

    fn close_unroutable(&self) {
        let routable = &self.inner.routable;
        for socket in self.inner.registry.held(|socket| !routable(socket.tenant)) {
            socket.queue.close(close::REAUTHENTICATE, "tenant unavailable");
        }
    }

    /// `kn.inval.principal.<userId>`: recompute that user's sockets.
    async fn on_principal(&self, user: Uuid) {
        self.inner.registry.suspend_input(|socket| socket.user == user);
        self.inner.watches.on_principal(user);
        self.recompute(|socket| socket.user == user).await;
        let tenants: HashSet<TenantId> = self
            .inner
            .registry
            .held(|socket| socket.user == user)
            .iter()
            .map(|socket| socket.tenant)
            .collect();
        tenants.into_iter().for_each(|tenant| self.manifest_changed(tenant));
    }

    /// `kn.inval.org-node.<nodeId>` (kn-dev spec p9/02 R32): a node's status or place changed, so
    /// any socket of its tenant may have lost its assignment; recompute them all. The caller read
    /// refuses a binding that is no longer live, which closes the socket with `4001`.
    async fn on_org_node(&self, owner: Owner) {
        let Owner::Tenant(tenant) = owner else {
            return;
        };
        self.inner.registry.suspend_input(|socket| socket.tenant == tenant);
        self.recompute(|socket| socket.tenant == tenant).await;
    }

    /// Recomputes the scope of every subscription of the sockets `filter` selects: per user and token, one
    /// read snapshot through [`read_decisions`]. A user no longer `ACTIVE` or without
    /// `API_ACCESS` closes with `4001`; a collection the user lost read on (`FORBIDDEN`) or that
    /// is gone (`NOT_FOUND`) sends that `error` and ends the subscription (C15). Recomputes run
    /// one at a time, so each reads after every earlier one applied its scopes.
    async fn recompute(&self, filter: impl Fn(&crate::registry::Socket<G::Identity>) -> bool) {
        let inner = &self.inner;
        let _one_at_a_time = inner.recomputing.lock().await;
        let held = inner.registry.held(filter);
        // One read per access token: a token's `jti` fixes its org assignment (kn-dev spec p9/02
        // R32), so two sockets of one user on different assignments are judged apart.
        let mut users: HashMap<TokenKey, Vec<Held<G::Identity>>> = HashMap::new();
        for socket in held {
            users
                .entry((socket.tenant, socket.user, socket.jti.clone()))
                .or_default()
                .push(socket);
        }
        let limit = keys::max_concurrent_reads(&inner.settings.platform());
        futures::stream::iter(users.into_values())
            .for_each_concurrent(limit, |sockets| self.recompute_user(sockets))
            .await;
    }

    async fn recompute_user(&self, sockets: Vec<Held<G::Identity>>) {
        let Some(first) = sockets.first() else { return };
        // One user's sockets are one tenant's (kn-dev spec p5/17 C5).
        let span = tracing::info_span!(parent: None, RECOMPUTE_SPAN);
        kn_telemetry::tenant::record(&span, first.tenant.as_uuid());
        tracing::Instrument::instrument(self.recompute_sockets(sockets), span).await;
    }

    async fn recompute_sockets(&self, sockets: Vec<Held<G::Identity>>) {
        let inner = &self.inner;
        let Some(first) = sockets.first() else { return };
        let names: Vec<String> = sockets
            .iter()
            .flat_map(|s| s.collections.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let decided = read_decisions(
            &inner.gate,
            &inner.engine,
            &inner.db,
            &first.identity,
            &names,
            API_ACCESS,
        )
        .await;
        let decisions = match decided {
            Ok(ReadDecisions {
                holds: true,
                collections,
            }) => collections,
            Ok(_) => return self.close_current(&sockets, "access revoked"),
            Err(error) if error.status() == StatusCode::UNAUTHORIZED => {
                return self.close_current(&sockets, "access revoked");
            }
            Err(error) => {
                tracing::warn!(status = %error.status(), "realtime scope recompute failed; scopes remain suspended");
                return;
            }
        };
        let by_name: HashMap<&str, &Result<core_api::ReadDecision, ApiError>> =
            names.iter().map(String::as_str).zip(decisions.iter()).collect();
        for socket in &sockets {
            let mut complete = true;
            for name in &socket.collections {
                match by_name.get(name.as_str()) {
                    Some(Ok(decision)) => {
                        // Kn-dev spec p9/05 R19: re-scoped without the reach, as at subscribe.
                        match Subscription::of(decision.collection.clone(), decision.scope.clone()) {
                            Some(subscription) => {
                                inner
                                    .registry
                                    .rescope_at(socket.socket, socket.scope_epoch, name, subscription);
                            }
                            None => complete = false,
                        }
                    }
                    Some(Err(error)) => {
                        // The refusal ends a subscription the socket still holds, once: a
                        // subscription the client ended meanwhile gets no message.
                        match refusal(error, name) {
                            Some(message) => {
                                if inner.registry.unsubscribe_at(socket.socket, socket.scope_epoch, name) {
                                    inner.metrics.subscriptions(-1);
                                    socket.queue.push_control(message.text());
                                }
                            }
                            None => complete = false,
                        }
                    }
                    None => complete = false,
                }
            }
            if complete {
                inner.registry.resume(socket.socket, socket.scope_epoch);
            }
        }
    }

    fn close_current(&self, sockets: &[Held<G::Identity>], reason: &str) {
        for socket in sockets {
            if self.inner.registry.epoch_current(socket.socket, socket.scope_epoch) {
                socket.queue.close(close::REAUTHENTICATE, reason);
            }
        }
    }

    /// Closes every socket whose token the revocation view holds.
    fn sweep(&self) {
        let now = now_ms();
        let view = &self.inner.revocations;
        for socket in self.inner.registry.held(|s| view.is_revoked(&jwt_key(&s.jti), now)) {
            socket.queue.close(close::REAUTHENTICATE, "token revoked");
        }
    }

    // --- tasks ---

    /// The startup tasks (readiness waits for them) and the background tasks of the realtime
    /// service: the record consumer, principal invalidations, route notices (one broadcast
    /// consumer each on this replica), and the revocation view.
    pub fn tasks(&self, nats: Nats, broadcast: Live<BroadcastSettings>) -> (Vec<StartupTask>, Vec<BackgroundTask>) {
        let consumers = {
            let (rt, nats, broadcast) = (self.clone(), nats.clone(), broadcast.clone());
            StartupTask::new("realtime consumers", move || {
                let (rt, nats, broadcast) = (rt.clone(), nats.clone(), broadcast.clone());
                async move {
                    let missing = rt.slots().records.is_none();
                    if missing {
                        let never = CancellationToken::new();
                        let records = Broadcast::subscribe(
                            &nats,
                            KELTA_RECORDS,
                            vec![RECORD_SUBJECTS.to_owned()],
                            "core-realtime-records",
                            broadcast.clone(),
                            &never,
                        )
                        .await?;
                        let suspended = Arc::downgrade(&rt.inner);
                        let principals = Broadcast::subscribe(
                            &nats,
                            KN_INVAL,
                            vec![PRINCIPAL_SUBJECTS.to_owned(), ORG_NODE_SUBJECTS.to_owned()],
                            "core-realtime-principals",
                            broadcast.clone(),
                            &never,
                        )
                        .await?
                        .with_invalidation(Arc::new(move || {
                            if let Some(inner) = suspended.upgrade() {
                                inner.registry.suspend(|_| true);
                            }
                        }));
                        // Route notices cannot wait for the primary config follower's other
                        // registry handlers (p2/33 R28). Only committed route events do work
                        // here; the primary still owns full reloads and scope recomputation.
                        let route_hub = Arc::downgrade(&rt.inner);
                        let routes = ConfigDispatcher::new()
                            .on("ui-routes", move |delivery| {
                                let route_hub = route_hub.clone();
                                async move {
                                    if let Some(inner) = route_hub.upgrade() {
                                        Realtime { inner }.route_notice(&delivery).await?;
                                    }
                                    Ok(())
                                }
                            })
                            .subscribe(&nats, "core-realtime-route-notices", broadcast.clone(), &never)
                            .await?;
                        let mut slots = rt.slots();
                        slots.records = Some(records);
                        slots.principals = Some(principals);
                        slots.routes = Some(routes);
                    }
                    keys::warn_on_ping_interval(&rt.inner.settings.platform());
                    Ok::<(), BoxError>(())
                }
            })
        };
        let view = {
            let (rt, nats) = (self.clone(), nats.clone());
            StartupTask::new("realtime revocation view", move || {
                let (rt, nats) = (rt.clone(), nats.clone());
                async move {
                    let follower = rt.inner.revocations.replay(&nats).await?;
                    rt.slots().follower = Some(follower);
                    Ok::<(), BoxError>(())
                }
            })
        };
        let events = {
            let rt = self.clone();
            BackgroundTask::critical("realtime events", move |cancel| {
                let rt = rt.clone();
                async move { rt.run_events(cancel).await }
            })
        };
        let follower = {
            let rt = self.clone();
            BackgroundTask::critical("realtime revocation", move |cancel| {
                let (rt, nats) = (rt.clone(), nats.clone());
                async move {
                    let follower = rt.slots().follower.take();
                    match follower {
                        Some(follower) => {
                            follower.run(nats, cancel).await;
                            Ok(())
                        }
                        None => Err(BoxError::from("the realtime revocation view was not replayed")),
                    }
                }
            })
        };
        let route_notices = {
            let rt = self.clone();
            BackgroundTask::critical("realtime route notices", move |cancel| {
                let rt = rt.clone();
                async move {
                    let routes = rt.slots().routes.take();
                    match routes {
                        Some(routes) => {
                            routes.run(cancel.clone()).await;
                            if cancel.is_cancelled() {
                                Ok(())
                            } else {
                                Err(BoxError::from("the realtime route notices consumer stopped"))
                            }
                        }
                        None => Err(BoxError::from("the realtime route notices consumer was not subscribed")),
                    }
                }
            })
        };
        (vec![consumers, view], vec![events, follower, route_notices])
    }

    fn manifest_pending(&self) -> std::sync::MutexGuard<'_, HashSet<TenantId>> {
        self.inner
            .manifest_pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.inner.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs both consumers and the revocation sweep until `cancel`; then closes every socket with
    /// `1012` and waits (bounded) for them to end.
    async fn run_events(&self, cancel: CancellationToken) -> Result<(), BoxError> {
        let (records, principals) = {
            let mut slots = self.slots();
            (slots.records.take(), slots.principals.take())
        };
        let (Some(mut records), Some(mut principals)) = (records, principals) else {
            return Err(BoxError::from("the realtime consumers were not subscribed"));
        };
        let mut sweep = tokio::time::interval(SWEEP_EVERY);
        sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = cancel.cancelled() => break,
                delivery = records.next(&cancel) => match delivery {
                    Some(Delivery::Message(received)) => {
                        // Kn-dev spec p9/05 R19 → Batching: the events already queued behind
                        // this one join its batch, up to the setting; it never waits for more.
                        let max = keys::max_batch_events(&self.inner.settings.platform());
                        let mut batch = vec![received];
                        let mut reloaded = false;
                        while batch.len() < max {
                            match records.next_held(&cancel).await {
                                Some(Delivery::Message(received)) => batch.push(received),
                                Some(Delivery::Reloaded) => {
                                    reloaded = true;
                                    break;
                                }
                                None => break,
                            }
                        }
                        self.deliver(&batch).await;
                        if reloaded {
                            self.resync_all();
                        }
                    }
                    Some(Delivery::Reloaded) => self.resync_all(),
                    None => break,
                },
                delivery = principals.next(&cancel) => match delivery {
                    Some(Delivery::Message(received)) => {
                        if let Some(user) = consumer::principal_subject(&received.subject) {
                            self.on_principal(user).await;
                        } else if consumer::is_org_node_subject(&received.subject) {
                            self.on_org_node(received.owner).await;
                        }
                    }
                    Some(Delivery::Reloaded) => { self.suspend_all(); self.recompute(|_| true).await; },
                    None => break,
                },
                _ = sweep.tick() => self.sweep(),
            }
        }
        self.shutdown().await;
        Ok(())
    }

    /// Closes every socket with `1012` and waits up to 5 s for their tasks to end.
    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        while self.inner.registry.sockets() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// `GET /{slug}/ws/realtime`: the assertion (the edge's `ws` route, with `cexp` and `cjti`),
/// the URL's tenant, an `ACTIVE` user with `API_ACCESS`, then the subprotocol `kn.realtime.v1`
/// (`400` without it) and the upgrade. The connection limits apply after the `101` (`1013`).
async fn handshake<G>(
    State(rt): State<Realtime<G>>,
    request_id: RequestId,
    head: RequestHead,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response
where
    G: Gate,
    G::Identity: std::fmt::Debug,
{
    let ctx = core_api::records::context(request_id, &head, &rt.inner.settings);
    let admission = match rt.admit(&head).await {
        Ok(admission) => admission,
        Err(error) => return ctx.error(error),
    };
    if !offers_subprotocol(&head) {
        return ctx.error(ApiError::new(
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
            protocol::SUBPROTOCOL_REQUIRED,
        ));
    }
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(_) => {
            return ctx.error(ApiError::new(
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                "WebSocket upgrade required",
            ));
        }
    };
    let max = keys::max_message_bytes(&rt.inner.settings.platform()).max(LIBRARY_MAX_MESSAGE);
    upgrade
        .protocols([SUBPROTOCOL])
        .max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |socket| rt.serve(socket, admission))
}

/// The handshake's checks on a verified identity, before anything is read: the access token's
/// claims, which only the edge's `ws` route sets, and its user. Answers the token's claims and
/// `jti`, and the user. A binding below the root opens a socket (kn-dev spec p9/05 R17): each
/// event is decided at its binding (R18–R20).
fn socket_holder<G: Gate>(
    gate: &G,
    identity: &G::Identity,
) -> Result<(kn_service::assertion::Credential, String, Uuid), ApiError> {
    let credential = gate.credential(identity).ok_or_else(ApiError::unauthorized)?;
    // Only an access token opens the socket (a PAT's `cpid` is an acting route's).
    let jti = credential.jti().map(str::to_owned).ok_or_else(ApiError::unauthorized)?;
    let user = gate.subject(identity).ok_or_else(ApiError::unauthorized)?;
    if credential.expires_at() * 1000 <= now_ms() {
        return Err(ApiError::unauthorized());
    }
    Ok((credential, jti, user))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn tenant() -> TenantId {
        TenantId::from_uuid(Uuid::now_v7()).unwrap()
    }

    /// Spec p2/33 R26: what the manifest reads sends the frame; a data collection does not.
    #[test]
    fn manifest_inputs_are_the_rows_the_document_reads() {
        for input in [
            "ui-routes",
            "ui-setup-categories",
            "ui-menus",
            "ui-slot-assignments",
            "ui-record-actions",
            "ui-views",
            "ui-messages",
            "components",
            "tenant-modules",
        ] {
            assert!(manifest_input(input), "{input}");
        }
        assert!(!manifest_input("accounts"));
        assert!(
            !manifest_input("module-versions"),
            "the registry changes no tenant's manifest"
        );
    }

    #[test]
    fn a_burst_of_one_tenant_is_one_pass() {
        let (mut dirty, a) = (Dirty::default(), tenant());
        assert!(dirty.mark(Some(a)), "the first delivery starts the runner");
        for _ in 0..100 {
            assert!(!dirty.mark(Some(a)), "a runner already serves the rest");
        }
        assert_eq!(dirty.take(), Some(Work::Tenants(BTreeSet::from([a]))));
        assert_eq!(dirty.take(), None);
        assert!(dirty.mark(Some(a)), "the runner ended, so the next delivery starts one");
    }

    #[test]
    fn a_delivery_during_a_pass_gets_its_own_pass() {
        let (mut dirty, a, b) = (Dirty::default(), tenant(), tenant());
        dirty.mark(Some(a));
        assert_eq!(dirty.take(), Some(Work::Tenants(BTreeSet::from([a]))));
        assert!(!dirty.mark(Some(b)), "the runner is mid-pass");
        assert_eq!(dirty.take(), Some(Work::Tenants(BTreeSet::from([b]))));
        assert_eq!(dirty.take(), None);
    }

    #[test]
    fn every_socket_covers_the_tenants() {
        let (mut dirty, a) = (Dirty::default(), tenant());
        dirty.mark(Some(a));
        dirty.mark(None);
        assert_eq!(dirty.take(), Some(Work::Every));
        assert_eq!(dirty.take(), None);
    }

    /// A gate whose `identify` admits any binding: the record gate's own `identify` already
    /// refuses one below the root, so this isolates the socket's own check.
    struct AnyBinding;

    /// The identity [`AnyBinding`] answers: a signed-in access token, at the root or not.
    struct Bound {
        at_root: bool,
    }

    impl Gate for AnyBinding {
        type Identity = Bound;
        type Caller = ();

        fn at_root(&self, identity: &Bound) -> bool {
            identity.at_root
        }

        fn identify<'a>(&'a self, _head: &'a RequestHead) -> futures::future::BoxFuture<'a, Result<Bound, ApiError>> {
            Box::pin(async { Err(ApiError::unauthorized()) })
        }

        fn scope(&self, _identity: &Bound) -> kn_db::TenantScope {
            let id = tenant();
            kn_db::TenantScope::new(
                id,
                kn_db::SchemaName::parse(&format!("t_{}", id.as_uuid().simple())).unwrap(),
            )
        }

        fn caller<'a>(
            &'a self,
            _identity: &'a Bound,
            _tx: &'a mut kn_db::TenantTx<'_>,
        ) -> futures::future::BoxFuture<'a, Result<(), ApiError>> {
            Box::pin(async { Ok(()) })
        }

        fn access<'a>(
            &'a self,
            _caller: &'a (),
            _tx: &'a mut kn_db::TenantTx<'_>,
            collection: &'a core_model::Collection,
            operation: core_api::Operation,
        ) -> futures::future::BoxFuture<'a, Result<core_query::ReadScope, ApiError>> {
            Box::pin(async move { Err(ApiError::forbidden(operation.action(), collection.name())) })
        }

        fn admissions(
            &self,
            _caller: &(),
            collection: &core_model::Collection,
            operation: core_api::Operation,
        ) -> Result<core_metadata::Admissions, ApiError> {
            Err(ApiError::forbidden(operation.action(), collection.name()))
        }

        fn holds(&self, _caller: &(), _permission: &str) -> bool {
            true
        }

        fn subject(&self, _identity: &Bound) -> Option<Uuid> {
            Some(Uuid::nil())
        }

        fn credential(&self, _identity: &Bound) -> Option<kn_service::assertion::Credential> {
            Some(kn_service::assertion::Credential::AccessToken {
                expires_at: now_ms() / 1000 + 300,
                jti: "jti-1".into(),
            })
        }

        fn actor(&self, _caller: &()) -> Option<core_metadata::Actor> {
            None
        }
    }

    /// Kn-dev spec p9/05 R17: a binding below the root opens a socket as a root binding does;
    /// each event is decided at the binding (R18–R20), so the handshake checks only the token.
    #[test]
    fn non_root_socket_is_admitted() {
        for at_root in [false, true] {
            let (credential, jti, user) = socket_holder(&AnyBinding, &Bound { at_root }).unwrap();
            assert_eq!(jti, "jti-1");
            assert_eq!(user, Uuid::nil());
            assert!(credential.expires_at() * 1000 > now_ms());
        }
    }
}
