//! Module event deliveries (kn-dev spec p4/05 C8, C10–C16): a work consumer per install on
//! `KN_MODULE_DELIVERIES`, and the supervisor that holds them.
//!
//! - **The consumer** of install `I` of tenant `T` is the durable `kn-module-<I>`, filter
//!   `kn.module.delivery.<T>.<I>.>`, from the first message (a work queue's messages are the work),
//!   `max_ack_pending` = `modules.events.max-in-flight`, ack wait and handler timeout from
//!   `events.consumer.kn-module-deliveries.*`, and `max_deliver` the backoff list's length plus
//!   one. [`DeliveryHandler`] makes each attempt through `core_modules::deliveries`: admission,
//!   the stale check (C8), the subscription the installed version still declares, the record as
//!   the install's principal reads it now (C12), the signed call (C11) and its verdict (C13).
//! - **A dead letter** (C16) is an `event_dead_letter` row written in the install's `TenantTx`
//!   before the ack, with the install, the subscription and the event type; `event_id` is the
//!   source event's (the delivery's `Nats-Msg-Id` is the delivery id) and `last_error` a code.
//! - **The supervisor** ([`Supervisor`], the critical task [`LABEL`]) holds one pull loop per
//!   install that is `active` and has a subscription row. The startup task [`STARTUP`] loads that
//!   set and deletes every `kn-module-*` durable whose install no longer exists; afterwards the set
//!   changes only in its `ConfigChanged` handler for `kn.config.tenant-modules.changed.<tenantId>`
//!   (rule 3). An install that stops being active keeps its durable; an uninstalled one's durable
//!   is deleted and its subject purged. A platform settings change updates every durable in place.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use core_api::RecordsState;
use core_authz::RecordGate;
use core_events::{ConfigDelivery, ConfigDispatcher};
use core_metadata::store::{self, Record, Tx};
use core_modules::deliveries::{
    self as sent, Admitted, Attempt, Deliveries, Event, NO_SUBSCRIPTION, NOT_READABLE, STALE, Verdict,
};
use core_query::{EngineError, Fresh};
use core_tenancy::TenantRegistry;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_config::Live;
use kn_db::{Db, TenantId, TenantScope, TenantTx};
use kn_nats::Nats;
use kn_nats::streams::KN_MODULE_DELIVERIES;
use kn_nats::work::{self, DeadLetter, OwnedSubscription, Start, Work, WorkFailure, WorkHandler, WorkMessage};
use kn_service::{BoxError, StartupTask};
use kn_settings::Settings;
use opentelemetry::metrics::{Counter, Histogram};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::audit::{PRODUCER, scope_of};
use crate::module_fanout::DELIVERY_ID;
use crate::record_tools;

/// The supervisor's background task.
pub const LABEL: &str = "module deliveries";

/// The startup task that loads the consumers and removes orphan durables.
pub const STARTUP: &str = "module delivery consumers";

/// The durables' name prefix.
pub const PREFIX: &str = "kn-module-";

/// A replay's header (C18): when it was replayed; C8 compares it instead of the event's time.
pub const REPLAYED_AT: &str = "Kn-Replayed-At";

/// `events.consumer.kn-module-deliveries.ack-wait-ms`.
const ACK_WAIT_MS: &str = "events.consumer.kn-module-deliveries.ack-wait-ms";
/// `events.consumer.kn-module-deliveries.handler-timeout-ms`.
const HANDLER_TIMEOUT_MS: &str = "events.consumer.kn-module-deliveries.handler-timeout-ms";

/// The durable of install `install`.
pub fn consumer(install: Uuid) -> String {
    format!("{PREFIX}{install}")
}

/// The subjects of install `install`'s deliveries.
pub fn filter(tenant: Uuid, install: Uuid) -> String {
    format!("kn.module.delivery.{tenant}.{install}.>")
}

/// The per-install consumers' knobs (C10, C13).
pub fn work_settings(settings: &Settings) -> Live<work::WorkSettings> {
    let settings = settings.clone();
    Live::from_fn(move || {
        let view = settings.platform();
        let in_flight = view.u64_or(sent::MAX_IN_FLIGHT, 8).clamp(1, 256);
        work::WorkSettings {
            ack_wait: Duration::from_millis(view.u64_or(ACK_WAIT_MS, 45_000)),
            handler_timeout: Duration::from_millis(view.u64_or(HANDLER_TIMEOUT_MS, 40_000)),
            max_deliver: sent::backoff(&view).max_deliver(),
            nak_delay: Duration::from_secs(5),
            concurrency: usize::try_from(in_flight).unwrap_or(8),
            max_ack_pending: i64::try_from(in_flight).ok(),
        }
    })
}

/// One delivery as the stream carries it.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    /// The tenant.
    pub tenant: TenantId,
    /// The install.
    pub install: Uuid,
    /// The subscription key.
    pub key: String,
    /// `Kn-Delivery-Id`.
    pub delivery_id: Uuid,
    /// `Kn-Replayed-At`.
    pub replayed_at: Option<Timestamp>,
    /// The source event.
    pub event: Source,
}

/// The source event of a delivery: the envelope as the fan-out copied it.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// `eventId`.
    pub id: Uuid,
    /// `eventType`.
    pub event_type: String,
    /// `timestamp`.
    pub occurred_at: Timestamp,
    /// `userId`.
    pub user_id: Option<Uuid>,
    /// `orgNodeId` (kn-dev spec p9/06 R36); `None` from an envelope written before it.
    pub org_node: Option<Uuid>,
    /// `payload`.
    pub payload: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    event_id: Uuid,
    event_type: String,
    tenant_id: Option<Uuid>,
    timestamp: Timestamp,
    user_id: Option<String>,
    #[serde(default)]
    org_node_id: Option<Uuid>,
    #[serde(default)]
    payload: Value,
}

/// The delivery of `message`, when its subject, delivery id and envelope agree.
pub fn delivery(message: &WorkMessage) -> Option<Delivery> {
    let rest = message.subject.strip_prefix("kn.module.delivery.")?;
    let mut parts = rest.splitn(3, '.');
    let tenant = Uuid::parse_str(parts.next()?).ok()?;
    let install = Uuid::parse_str(parts.next()?).ok()?;
    let key = parts.next()?.to_owned();
    let delivery_id = Uuid::parse_str(message.header(DELIVERY_ID)?).ok()?;
    let envelope: Envelope = serde_json::from_slice(&message.payload).ok()?;
    if envelope.tenant_id != Some(tenant) {
        return None;
    }
    let replayed_at = message.header(REPLAYED_AT).and_then(|at| at.parse().ok());
    Some(Delivery {
        tenant: TenantId::from_uuid(tenant).ok()?,
        install,
        key,
        delivery_id,
        replayed_at,
        event: Source {
            id: envelope.event_id,
            event_type: envelope.event_type,
            occurred_at: envelope.timestamp,
            user_id: envelope.user_id.as_deref().and_then(|id| Uuid::parse_str(id).ok()),
            org_node: envelope.org_node_id,
            payload: envelope.payload,
        },
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordPayload {
    collection_name: String,
    record_id: Uuid,
    change_type: String,
    data: Option<Record>,
    #[serde(default)]
    previous_data: Option<Record>,
    #[serde(default)]
    changed_fields: Vec<String>,
    #[serde(default)]
    payload_omitted: bool,
}

/// A record event's members as `projection` reads them (C12), over `values`, the stored record.
fn record_members(
    payload: &RecordPayload,
    wire_id: &str,
    values: &Record,
    projection: &core_api::records::ToolProjection,
) -> serde_json::Map<String, Value> {
    let change = payload.change_type.to_ascii_lowercase();
    let changed: Vec<&String> = payload
        .changed_fields
        .iter()
        .filter(|field| projection.reads(field))
        .collect();
    let (record, previous) = if payload.payload_omitted {
        (json!({"type": payload.collection_name, "id": wire_id}), Value::Null)
    } else {
        let previous = match (&payload.previous_data, change.as_str()) {
            (Some(previous), "updated") => projection.previous(previous),
            _ => Value::Null,
        };
        (projection.resource(values), previous)
    };
    let mut members = serde_json::Map::new();
    members.insert("record".to_owned(), record);
    members.insert("change".to_owned(), Value::String(change));
    members.insert("changedFields".to_owned(), json!(changed));
    members.insert("previous".to_owned(), previous);
    members.insert("payloadOmitted".to_owned(), Value::Bool(payload.payload_omitted));
    members
}

const DEAD: &str = "INSERT INTO event_dead_letter (id, tenant_id, consumer, stream, stream_seq, subject, event_id, \
     headers, payload, deliveries, last_error, tenant_module_id, subscription, event_type) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
     ON CONFLICT (tenant_id, consumer, stream, stream_seq) WHERE fingerprint IS NULL DO NOTHING";

/// The metrics (C15).
#[derive(Clone)]
struct Metrics {
    outcomes: Counter<u64>,
    duration: Histogram<f64>,
}

impl Metrics {
    fn new() -> Self {
        let meter = opentelemetry::global::meter(PRODUCER);
        Self {
            outcomes: meter
                .u64_counter("kn.module.deliveries")
                .with_description("Module event delivery attempts, by outcome")
                .build(),
            duration: meter
                .f64_histogram("kn.module.delivery.duration")
                .with_unit("s")
                .with_description("Module event delivery attempts' duration")
                .build(),
        }
    }

    fn record(&self, outcome: &'static str, duration: Duration) {
        let labels = [opentelemetry::KeyValue::new("outcome", outcome)];
        self.outcomes.add(1, &labels);
        self.duration.record(duration.as_secs_f64(), &labels);
    }
}

/// The outcome label of a verdict (C15) on attempt `deliveries` of `max_deliver`.
pub fn outcome_of(verdict: &Verdict, deliveries: u32, max_deliver: u32) -> &'static str {
    match verdict {
        Verdict::Ack(outcome) => outcome,
        Verdict::Retry { .. } if deliveries < max_deliver => "retried",
        Verdict::Retry { .. } | Verdict::Dead(_) => "dead_lettered",
    }
}

/// The per-install consumers' handler: one for every install, since a delivery names its own.
#[derive(Clone)]
pub struct DeliveryHandler {
    db: Db,
    tenants: TenantRegistry,
    settings: Settings,
    records: RecordsState<RecordGate>,
    deliveries: Deliveries,
    metrics: Metrics,
}

impl std::fmt::Debug for DeliveryHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeliveryHandler").finish_non_exhaustive()
    }
}

fn transient(error: impl std::fmt::Display) -> WorkFailure {
    WorkFailure::Transient(error.to_string())
}

impl DeliveryHandler {
    /// The handler.
    pub fn new(
        db: Db,
        tenants: TenantRegistry,
        settings: Settings,
        records: RecordsState<RecordGate>,
        deliveries: Deliveries,
    ) -> Self {
        Self {
            db,
            tenants,
            settings,
            records,
            deliveries,
            metrics: Metrics::new(),
        }
    }

    /// The event's members after the common four, as `principal` reads them now; `None` when the
    /// principal may not read the record (C12).
    async fn members(
        &self,
        scope: &TenantScope,
        principal: Uuid,
        event: &Source,
    ) -> Result<Option<serde_json::Map<String, Value>>, WorkFailure> {
        let Ok(payload) = serde_json::from_value::<RecordPayload>(event.payload.clone()) else {
            let mut members = serde_json::Map::new();
            members.insert("payload".to_owned(), event.payload.clone());
            return Ok(Some(members));
        };
        // The principal reads through the tenant's authorization bundle: right after a config
        // change (an install, a grant) a replica may still be rebuilding it. Wait as a request's
        // caller check does, so the event is not retried for it.
        let wait = self
            .settings
            .platform()
            .millis_or(core_api::records::AUTHZ_REFRESH_WAIT, Duration::from_millis(5000));
        self.records.gate().settled(scope.id(), wait).await;
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:module_deliveries"))
            .await
            .map_err(transient)?;
        let members = self.record(&mut tx, scope.id(), principal, &payload).await;
        tx.commit().await.map_err(transient)?;
        members
    }

    async fn record(
        &self,
        tx: &mut TenantTx<'_>,
        tenant: TenantId,
        principal: Uuid,
        payload: &RecordPayload,
    ) -> Result<Option<serde_json::Map<String, Value>>, WorkFailure> {
        let collection = match self
            .records
            .engine()
            .resolve(tx, &payload.collection_name, Fresh::Registry)
            .await
        {
            Ok(resolved) => resolved.collection,
            Err(EngineError::CollectionNotFound(_)) => return Ok(None),
            Err(error) => return Err(transient(error)),
        };
        let Some(projection) = record_tools::principal_projection(&self.records, tenant, principal, tx, &collection)
            .await
            .map_err(|error| transient(format!("{} {}", error.status(), error.code())))?
        else {
            return Ok(None);
        };
        // The check a read through the API makes, over the event's stored values; a slim event's
        // record is read again, and one gone is outside every narrowed scope.
        let values = match (&payload.data, payload.payload_omitted) {
            (Some(values), false) => values.clone(),
            _ => store::find(&mut Tx::Tenant(tx), &collection, payload.record_id, false)
                .await
                .map_err(transient)?
                .unwrap_or_else(|| Record::from_iter([("id".to_owned(), json!(payload.record_id))])),
        };
        if !projection.admits(&values) {
            return Ok(None);
        }
        let wire = collection
            .prefixes
            .wire(collection.name(), &payload.record_id.to_string());
        Ok(Some(record_members(payload, &wire, &values, &projection)))
    }

    /// One attempt's verdict.
    async fn attempt(
        &self,
        message: &WorkMessage,
        delivery: &Delivery,
        scope: &TenantScope,
    ) -> Result<Verdict, WorkFailure> {
        let backoff = sent::backoff(&self.settings.platform());
        let delay = sent::delay_of(&backoff, message.deliveries);
        let (install, deliveries_from) = match self
            .deliveries
            .admit(scope, delivery.install, delay)
            .await
            .map_err(WorkFailure::Transient)?
        {
            Admitted::Ended(verdict) => return Ok(verdict),
            Admitted::Call {
                install,
                deliveries_from,
            } => (install, deliveries_from),
        };
        if sent::stale(delivery.event.occurred_at, delivery.replayed_at, deliveries_from) {
            return Ok(Verdict::Ack(STALE));
        }
        let Some(subscription) = sent::subscription_of(&install, &delivery.key, &delivery.event.event_type) else {
            return Ok(Verdict::Ack(NO_SUBSCRIPTION));
        };
        let Some(rest) = self
            .members(scope, install.install.principal_id, &delivery.event)
            .await?
        else {
            return Ok(Verdict::Ack(NOT_READABLE));
        };
        let event = Event {
            // Kn-dev spec p10/09 R35: a module receives wire ids.
            id: core_model::prefixes::register_wire("event", delivery.event.id),
            event_type: delivery.event.event_type.clone(),
            occurred_at: delivery.event.occurred_at,
            user_id: delivery.event.user_id.map(|user| self.records.wire_id("users", user)),
            // Kn-dev spec p9/06 R40: the node the event is about, the root for none.
            org_node_id: self.records.wire_id(
                "org-nodes",
                delivery.event.org_node.unwrap_or_else(|| scope.id().as_uuid()),
            ),
            rest,
        };
        let attempt = Attempt {
            tenant: scope,
            install: delivery.install,
            subscription: &subscription,
            delivery_id: delivery.delivery_id,
            attempt: message.deliveries,
            event: &event,
        };
        Ok(self.deliveries.send(&attempt, &install, delay).await)
    }

    async fn handle_one(&self, message: &WorkMessage) -> Result<(), WorkFailure> {
        let started = std::time::Instant::now();
        let Some(delivery) = delivery(message) else {
            self.metrics.record(NO_SUBSCRIPTION, started.elapsed());
            return Ok(());
        };
        let Some(scope) = scope_of(&self.db, &self.tenants, delivery.tenant)
            .await
            .map_err(WorkFailure::Transient)?
        else {
            self.metrics.record(NO_SUBSCRIPTION, started.elapsed());
            return Ok(());
        };
        // Checked: the delivery names its install's existing tenant.
        kn_telemetry::tenant::record(&tracing::Span::current(), scope.id().as_uuid());
        let verdict = self.attempt(message, &delivery, &scope).await?;
        let max_deliver = sent::backoff(&self.settings.platform()).max_deliver();
        let outcome = outcome_of(&verdict, message.deliveries, max_deliver);
        let code = match &verdict {
            Verdict::Ack(_) => None,
            Verdict::Retry { code, .. } | Verdict::Dead(code) => Some(code.as_str()),
        };
        tracing::info!(
            delivery = %delivery.delivery_id,
            install = %delivery.install,
            subscription = %delivery.key,
            event_type = %delivery.event.event_type,
            event = %delivery.event.id,
            attempt = message.deliveries,
            outcome,
            code,
            "module event delivery"
        );
        self.metrics.record(outcome, started.elapsed());
        sent::settle(verdict).map(drop)
    }

    /// C16: the row, in the install's tenant, before the ack; an error naks the delivery.
    async fn file(&self, letter: &DeadLetter) -> Result<(), String> {
        let message = &letter.message;
        let Some(delivery) = delivery(message) else {
            return crate::audit_writer::file_dead_letter(&self.db, None, letter).await;
        };
        let Some(scope) = scope_of(&self.db, &self.tenants, delivery.tenant).await? else {
            return crate::audit_writer::file_dead_letter(&self.db, None, letter).await;
        };
        let headers: serde_json::Map<String, Value> = message
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect();
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:module_deliveries"))
            .await
            .map_err(|e| e.to_string())?;
        sqlx::query(DEAD)
            .bind(Uuid::now_v7())
            .bind(scope.id().as_uuid())
            .bind(&letter.consumer)
            .bind(letter.stream)
            .bind(i64::try_from(message.stream_seq).unwrap_or(i64::MAX))
            .bind(&message.subject)
            .bind(delivery.event.id)
            .bind(Value::Object(headers))
            .bind(message.payload.as_ref())
            .bind(i32::try_from(message.deliveries).unwrap_or(i32::MAX))
            .bind(&letter.last_error)
            .bind(delivery.install)
            .bind(&delivery.key)
            .bind(&delivery.event.event_type)
            .execute(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())
    }
}

/// The span of one delivery: a root of its own, stamped with the delivery's tenant once the
/// message names it consistently and it exists (kn-dev spec p5/17 C5).
pub const DELIVERY_SPAN: &str = "kn.module.event-delivery";

impl WorkHandler for DeliveryHandler {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        let span = tracing::info_span!(parent: None, DELIVERY_SPAN, stream_seq = message.stream_seq);
        Box::pin(tracing::Instrument::instrument(
            async move {
                let handled = self.handle_one(message).await;
                // A failure before the verdict (the tenant, the install, the principal's read) is
                // retried with no outcome line of its own: say so, or the next attempt's number is
                // all that shows of it.
                if let Err(WorkFailure::Transient(error)) = &handled {
                    tracing::warn!(attempt = message.deliveries, %error, "module event delivery failed before its verdict");
                }
                handled
            },
            span,
        ))
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.file(letter))
    }
}

/// The installs of one tenant: every one, and those that get a consumer.
const INSTALLS: &str = "SELECT m.id, m.status = 'active' AND EXISTS (SELECT 1 FROM tenant_module_subscription s \
     WHERE s.tenant_id = m.tenant_id AND s.tenant_module_id = m.id) FROM tenant_module m WHERE m.tenant_id = $1";

struct Running {
    tenant: Uuid,
    work: Arc<Work>,
    stop: CancellationToken,
}

/// The handler, set once the module host's state exists (it is built after the config dispatcher
/// the supervisor follows); a delivery before then is retried.
#[derive(Default)]
struct Late(std::sync::OnceLock<DeliveryHandler>);

impl WorkHandler for Late {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        match self.0.get() {
            Some(handler) => handler.handle(message),
            None => Box::pin(async { Err(WorkFailure::Transient("the module host is starting".to_owned())) }),
        }
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        match self.0.get() {
            Some(handler) => handler.dead_letter(letter),
            None => Box::pin(async { Err("the module host is starting".to_owned()) }),
        }
    }
}

struct Inner {
    db: Db,
    tenants: TenantRegistry,
    nats: Nats,
    handler: Arc<Late>,
    settings: Live<work::WorkSettings>,
    root: CancellationToken,
    running: Mutex<HashMap<Uuid, Running>>,
    /// Installs this replica knows that keep a durable without a loop: `install → tenant`.
    stopped: Mutex<HashMap<Uuid, Uuid>>,
}

/// The supervisor of the per-install consumers (C10).
#[derive(Clone)]
pub struct Supervisor {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor")
            .field("running", &self.running())
            .finish_non_exhaustive()
    }
}

impl Supervisor {
    /// The supervisor; [`Self::set_handler`] gives it the handler of every install's deliveries.
    pub fn new(db: Db, tenants: TenantRegistry, nats: Nats, settings: &Settings) -> Self {
        Self {
            inner: Arc::new(Inner {
                db,
                tenants,
                nats,
                handler: Arc::new(Late::default()),
                settings: work_settings(settings),
                root: CancellationToken::new(),
                running: Mutex::new(HashMap::new()),
                stopped: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Sets the handler; a second call changes nothing.
    pub fn set_handler(&self, handler: DeliveryHandler) {
        if self.inner.handler.0.set(handler).is_err() {
            tracing::warn!("the module delivery handler was already set");
        }
    }

    /// The installs with a running loop, sorted.
    pub fn running(&self) -> Vec<Uuid> {
        let running = self.inner.running.lock().unwrap_or_else(PoisonError::into_inner);
        let mut ids: Vec<Uuid> = running.keys().copied().collect();
        ids.sort();
        ids
    }

    fn work(&self, tenant: Uuid, install: Uuid) -> Work {
        Work::owned(
            &self.inner.nats,
            OwnedSubscription {
                stream: &KN_MODULE_DELIVERIES,
                consumer: consumer(install),
                filter_subjects: vec![filter(tenant, install)],
                start: Start::First,
            },
            self.inner.handler.clone() as Arc<dyn WorkHandler>,
            self.inner.settings.clone(),
        )
    }

    /// One tenant's installs: `(every install, those that get a consumer)`.
    async fn installs(&self, scope: &TenantScope) -> Result<(BTreeSet<Uuid>, BTreeSet<Uuid>), BoxError> {
        let mut tx = self
            .inner
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:module_deliveries"))
            .await?;
        let rows: Vec<(Uuid, Option<bool>)> = sqlx::query_as(INSTALLS)
            .bind(scope.id().as_uuid())
            .fetch_all(tx.conn())
            .await?;
        tx.commit().await?;
        let all = rows.iter().map(|(id, _)| *id).collect();
        let wanted = rows
            .into_iter()
            .filter(|(_, wanted)| wanted.unwrap_or(false))
            .map(|(id, _)| id)
            .collect();
        Ok((all, wanted))
    }

    /// Makes tenant `scope`'s loops match its installs.
    async fn reconcile(&self, scope: &TenantScope) -> Result<(), BoxError> {
        let tenant = scope.id().as_uuid();
        let (all, wanted) = self.installs(scope).await?;
        let mut start = Vec::new();
        let mut gone = Vec::new();
        {
            let mut running = self.inner.running.lock().unwrap_or_else(PoisonError::into_inner);
            let mut stopped = self.inner.stopped.lock().unwrap_or_else(PoisonError::into_inner);
            let ours: Vec<Uuid> = running
                .iter()
                .filter(|(_, r)| r.tenant == tenant)
                .map(|(id, _)| *id)
                .collect();
            for install in ours {
                if !wanted.contains(&install)
                    && let Some(old) = running.remove(&install)
                {
                    old.stop.cancel();
                    stopped.insert(install, tenant);
                }
            }
            for install in &wanted {
                if !running.contains_key(install) {
                    start.push(*install);
                }
                stopped.remove(install);
            }
            stopped.retain(|install, owner| {
                if *owner == tenant && !all.contains(install) {
                    gone.push(*install);
                    false
                } else {
                    true
                }
            });
        }
        for install in gone {
            self.remove(tenant, install).await?;
        }
        for install in start {
            self.start(tenant, install).await?;
        }
        Ok(())
    }

    /// Creates the durable, or updates it in place, and starts the loop.
    async fn start(&self, tenant: Uuid, install: Uuid) -> Result<(), BoxError> {
        let work = Arc::new(self.work(tenant, install));
        work.durable().await?;
        let stop = self.inner.root.child_token();
        {
            let mut running = self.inner.running.lock().unwrap_or_else(PoisonError::into_inner);
            if running.contains_key(&install) {
                return Ok(());
            }
            running.insert(
                install,
                Running {
                    tenant,
                    work: work.clone(),
                    stop: stop.clone(),
                },
            );
        }
        kn_telemetry::spawn_detached("module delivery consumer", async move {
            if let Err(error) = work.run(stop).await {
                tracing::warn!(%install, %error, "module delivery consumer ended");
            }
        });
        Ok(())
    }

    /// An uninstalled install: its durable and its subject go (C10, C19).
    async fn remove(&self, tenant: Uuid, install: Uuid) -> Result<(), BoxError> {
        work::delete(&self.inner.nats, KN_MODULE_DELIVERIES.name, &consumer(install)).await?;
        purge(&self.inner.nats, &filter(tenant, install)).await
    }

    /// The startup task's work: every tenant's loops, and the orphan durables deleted.
    ///
    /// # Errors
    /// A database or NATS error, or the tenant registry not loaded yet; the startup task retries.
    pub async fn load(&self) -> Result<(), BoxError> {
        // Startup tasks run together: before `settings load` fills the registry it names no
        // tenant, and every install's durable would look like an orphan.
        if !self.inner.tenants.is_loaded() {
            return Err("the tenant registry is not loaded yet".into());
        }
        let mut known = BTreeMap::new();
        let scopes: Vec<TenantScope> = self.inner.tenants.snapshot().iter().map(|t| t.scope()).collect();
        for scope in &scopes {
            let (all, _) = self.installs(scope).await?;
            for install in all {
                known.insert(install, scope.id().as_uuid());
            }
            self.reconcile(scope).await?;
        }
        {
            let running = self.inner.running.lock().unwrap_or_else(PoisonError::into_inner);
            let mut stopped = self.inner.stopped.lock().unwrap_or_else(PoisonError::into_inner);
            for (install, tenant) in &known {
                if !running.contains_key(install) {
                    stopped.insert(*install, *tenant);
                }
            }
        }
        for name in work::durables(&self.inner.nats, KN_MODULE_DELIVERIES.name, PREFIX).await? {
            let install = name.strip_prefix(PREFIX).and_then(|id| Uuid::parse_str(id).ok());
            if install.is_none_or(|install| !known.contains_key(&install)) {
                work::delete(&self.inner.nats, KN_MODULE_DELIVERIES.name, &name).await?;
                tracing::info!(consumer = %name, "orphan module delivery durable deleted");
            }
        }
        Ok(())
    }

    /// `kn.config.tenant-modules.changed.<tenantId>` (rule 3): that tenant's loops; a `reloaded`
    /// delivery reconciles every tenant.
    ///
    /// # Errors
    /// A database or NATS error.
    pub async fn on_installs(&self, delivery: ConfigDelivery) -> Result<(), BoxError> {
        let tenant = match delivery.requested_reload() {
            Some(reload) => reload.tenant(),
            None => delivery.tenant(),
        };
        let scopes: Vec<TenantScope> = match tenant {
            Some(tenant) => self.inner.tenants.get(tenant).map(|t| t.scope()).into_iter().collect(),
            None => self.inner.tenants.snapshot().iter().map(|t| t.scope()).collect(),
        };
        for scope in &scopes {
            self.reconcile(scope).await?;
        }
        Ok(())
    }

    /// A platform settings change: every running durable is updated in place.
    ///
    /// # Errors
    /// A NATS error.
    pub async fn on_settings(&self, delivery: ConfigDelivery) -> Result<(), BoxError> {
        if delivery.tenant().is_some() {
            return Ok(());
        }
        let works: Vec<Arc<Work>> = {
            let running = self.inner.running.lock().unwrap_or_else(PoisonError::into_inner);
            running.values().map(|r| r.work.clone()).collect()
        };
        for work in works {
            work.durable().await?;
        }
        Ok(())
    }

    /// The critical task: holds the loops until `cancel`, then stops them.
    pub async fn run(&self, cancel: CancellationToken) -> Result<(), BoxError> {
        cancel.cancelled().await;
        self.inner.root.cancel();
        Ok(())
    }

    /// The startup task [`STARTUP`].
    pub fn startup(&self) -> StartupTask {
        let supervisor = self.clone();
        StartupTask::new(STARTUP, move || {
            let supervisor = supervisor.clone();
            async move { supervisor.load().await }
        })
    }

    /// Registers the supervisor on `tenant-modules`, and on every settings name after the settings
    /// handler (rule 3).
    pub fn follow(&self, mut dispatcher: ConfigDispatcher) -> ConfigDispatcher {
        let supervisor = self.clone();
        dispatcher = dispatcher.on(core_events::authz::TENANT_MODULES, move |delivery| {
            let supervisor = supervisor.clone();
            async move { supervisor.on_installs(delivery).await }
        });
        for name in kn_settings::CONFIG_NAMES {
            let supervisor = self.clone();
            dispatcher = dispatcher.on(name, move |delivery| {
                let supervisor = supervisor.clone();
                async move { supervisor.on_settings(delivery).await }
            });
        }
        dispatcher
    }
}

/// Purges `subject`'s messages from `KN_MODULE_DELIVERIES`.
async fn purge(nats: &Nats, subject: &str) -> Result<(), BoxError> {
    let stream = match nats.jetstream().get_stream(KN_MODULE_DELIVERIES.name).await {
        Ok(stream) => stream,
        Err(error) => return Err(format!("stream {}: {error}", KN_MODULE_DELIVERIES.name).into()),
    };
    stream
        .purge()
        .filter(subject)
        .await
        .map(drop)
        .map_err(|error| format!("purge {subject}: {error}").into())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn message(subject: &str, headers: Vec<(&str, String)>, body: Value) -> WorkMessage {
        WorkMessage {
            subject: subject.to_owned(),
            headers: headers.into_iter().map(|(n, v)| (n.to_owned(), v)).collect(),
            payload: serde_json::to_vec(&body).unwrap().into(),
            message_id: None,
            stream_seq: 1,
            deliveries: 1,
        }
    }

    /// C10, C18: a delivery names its install and key in its subject, and a replay its time.
    #[test]
    fn a_delivery_names_its_install_key_and_replay() {
        let (tenant, install, id, event) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let body = json!({"eventId": event, "eventType": "record.created", "tenantId": tenant,
            "timestamp": "2026-11-12T10:00:00Z", "userId": null, "payload": {}});
        let subject = format!("kn.module.delivery.{tenant}.{install}.orders");
        let found = delivery(&message(&subject, vec![(DELIVERY_ID, id.to_string())], body.clone())).unwrap();
        assert_eq!(
            (found.install, found.key.as_str(), found.delivery_id),
            (install, "orders", id)
        );
        assert_eq!(found.replayed_at, None);
        let replayed = delivery(&message(
            &subject,
            vec![
                (DELIVERY_ID, id.to_string()),
                (REPLAYED_AT, "2026-11-12T11:00:00Z".to_owned()),
            ],
            body.clone(),
        ))
        .unwrap();
        assert_eq!(replayed.replayed_at, Some("2026-11-12T11:00:00Z".parse().unwrap()));
        assert!(
            delivery(&message(&subject, Vec::new(), body.clone())).is_none(),
            "no delivery id"
        );
        let other = format!("kn.module.delivery.{}.{install}.orders", Uuid::now_v7());
        assert!(delivery(&message(&other, vec![(DELIVERY_ID, id.to_string())], body)).is_none());
        assert_eq!(consumer(install), format!("kn-module-{install}"));
        assert_eq!(
            filter(tenant, install),
            format!("kn.module.delivery.{tenant}.{install}.>")
        );
    }

    /// C15: the outcome labels.
    #[test]
    fn outcome_labels() {
        let retry = Verdict::Retry {
            code: "MODULE_TIMEOUT".to_owned(),
            after: Duration::from_secs(5),
        };
        assert_eq!(outcome_of(&retry, 1, 6), "retried");
        assert_eq!(outcome_of(&retry, 6, 6), "dead_lettered");
        assert_eq!(
            outcome_of(&Verdict::Dead("MODULE_STATUS_400".to_owned()), 1, 6),
            "dead_lettered"
        );
        assert_eq!(outcome_of(&Verdict::Ack(STALE), 1, 6), "stale");
    }
}
