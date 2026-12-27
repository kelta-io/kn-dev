//! The audit writer (spec p2/11 → Durable transfer): the one durable consumer of `KN_AUDIT`. It
//! checks each event against its subject, headers and catalog entry, then stores the row, its
//! receipt and the tenant's usage in one transaction, and only then acks. A receipt means every row
//! of the event is committed, so `STORED` is the source's proof.
//!
//! An event of a triggerable `event-types` entry (spec p3/09 C5, D1) is also copied to
//! `KELTA_EVENTS` through the outbox, in the `TenantTx` that stores its row, with the same
//! `eventId`: a replay or a refused event stores nothing and copies nothing. Whether an entry is
//! triggerable is the tenant's `event_type` row, read in that transaction.
//!
//! The catalog it checks against is `kn_audit`'s embedded const, not a registry: nothing here can
//! go stale, so no `ConfigChanged` handler is needed. No normal write pipeline, history or realtime
//! event runs for this immutable log.

use std::sync::Arc;

use futures::future::BoxFuture;
use kn_audit::{AuditEnvelope, PlatformActor, Scope, check_received, digest, headers};
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::headers::{OUTBOX_SEQ, TENANT_ID};
use kn_nats::streams::KN_AUDIT;
use kn_nats::work::{DeadLetter, Start, WorkFailure, WorkHandler, WorkMessage, WorkSubscription};
use kn_outbox::{Outbox, OutboxMessage, PartitionKey, Subject};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use core_tenancy::TenantRegistry;

use crate::audit::{AuditMetrics, DetailsSchemas, scope_of, window_of};
use crate::audit_chain;

/// The durable consumer group.
pub const CONSUMER: &str = "kn-core-audit-writer";

/// What a receipt counts toward `audit_storage_usage`, beside the event's own bytes.
pub(crate) const RECEIPT_BYTES: i64 = 96;

/// The writer's subscription: a WorkQueue stream takes its first message first.
pub const SUBSCRIPTION: WorkSubscription = WorkSubscription {
    stream: &KN_AUDIT,
    consumer: CONSUMER,
    filter_subjects: &[],
    start: Start::First,
};

/// The label of a platform write.
const PLATFORM_TX: &str = "audit-writer";

const RECEIPT: &str = "SELECT digest FROM audit_receipt WHERE tenant_id = $1 AND event_id = $2";

const INSERT_RECEIPT: &str = "INSERT INTO audit_receipt (event_id, tenant_id, producer, digest, window_id, phase, stored_at) \
     VALUES ($1, $2, $3, $4, $5, $6, now()) ON CONFLICT DO NOTHING RETURNING 1";

/// `payload_bytes` is what the usage is charged beside the receipt: the audit sweep lowers the
/// usage by it (spec p3/04 C10).
const INSERT_EVENT: &str = "INSERT INTO audit_event (id, tenant_id, occurred_at, event_type, category, severity, \
     actor_type, actor_id, actor_login, user_id, target_type, target_id, target_name, client_ip, user_agent, \
     correlation_id, details, payload_bytes, actor_via_id, actor_org_node_id, actor_org_assignment_id, \
     actor_kind, actor_via_module, actor_via_kind, retention_class, leaf, salt, commitments) \
     VALUES ($1, $2, $3::text::timestamptz, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, \
     $20, $21, $22, $23, $24, $25, $26, $27, $28)";

/// The install behind a service principal (spec p10/19 R3): its module id and the distribution
/// version's manifest `actorKind` (`integration` when the manifest names none). A version
/// registered by the tenant is read from its own table.
const INSTALL_OF: &str = "SELECT m.module_id, COALESCE(v.manifest ->> 'actorKind', t.manifest ->> 'actorKind', 'integration') \
     FROM tenant_module m \
     LEFT JOIN module_version v ON v.id = m.module_version_id \
     LEFT JOIN tenant_module_version t ON t.id = m.tenant_module_version_id \
     WHERE m.tenant_id = $1 AND m.principal_id = $2";

const USAGE: &str = "INSERT INTO audit_storage_usage (tenant_id, stored_bytes, stored_rows, updated_at) \
     VALUES ($1, $2, 1, now()) ON CONFLICT (tenant_id) DO UPDATE SET \
     stored_bytes = audit_storage_usage.stored_bytes + $2, \
     stored_rows = audit_storage_usage.stored_rows + 1, updated_at = now()";

/// A tenant-defined type's facts (spec p10/19 R18).
const CUSTOM_TYPE: &str =
    "SELECT category, severity, retention_class FROM audit_custom_type WHERE tenant_id = $1 AND name = $2";

/// Whether the tenant's entry is copied to `KELTA_EVENTS` (spec p3/09 C2).
const TRIGGERABLE: &str = "SELECT triggerable FROM event_type WHERE tenant_id = $1 AND name = $2";

const PLATFORM_RECEIPT: &str = "SELECT digest FROM platform_audit_receipt WHERE event_id = $1";

const INSERT_PLATFORM_RECEIPT: &str = "INSERT INTO platform_audit_receipt (event_id, producer, digest, window_id, phase, stored_at) \
     VALUES ($1, $2, $3, $4, $5, now()) ON CONFLICT DO NOTHING RETURNING 1";

const INSERT_PLATFORM_EVENT: &str = "INSERT INTO platform_audit_event (id, occurred_at, event_type, category, severity, \
     actor_type, actor_user_id, actor_tenant_id, target_tenant_id, target_type, target_id, target_name, client_ip, \
     user_agent, correlation_id, details, actor_kind, retention_class, leaf, salt, commitments) \
     VALUES ($1, $2::text::timestamptz, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, \
     $20, $21) \
     ON CONFLICT (id) DO NOTHING";

const DEAD_TENANT: &str = "INSERT INTO event_dead_letter (id, tenant_id, consumer, stream, stream_seq, subject, event_id, \
     headers, payload, deliveries, last_error, fingerprint) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
     ON CONFLICT (tenant_id, consumer, fingerprint) WHERE fingerprint IS NOT NULL DO UPDATE SET \
     attempts = event_dead_letter.attempts + 1, last_attempt_at = now(), stream_seq = EXCLUDED.stream_seq, \
     deliveries = EXCLUDED.deliveries, last_error = EXCLUDED.last_error \
     WHERE event_dead_letter.stream_seq <> EXCLUDED.stream_seq";

const DEAD_PLATFORM: &str = "INSERT INTO platform_event_dead_letter (id, consumer, stream, stream_seq, subject, event_id, \
     headers, payload, deliveries, last_error, fingerprint) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
     ON CONFLICT (consumer, fingerprint) WHERE fingerprint IS NOT NULL DO UPDATE SET \
     attempts = platform_event_dead_letter.attempts + 1, last_attempt_at = now(), stream_seq = EXCLUDED.stream_seq, \
     deliveries = EXCLUDED.deliveries, last_error = EXCLUDED.last_error \
     WHERE platform_event_dead_letter.stream_seq <> EXCLUDED.stream_seq";

fn transient(error: impl std::fmt::Display) -> WorkFailure {
    WorkFailure::Transient(error.to_string())
}

fn permanent(reason: &str) -> WorkFailure {
    WorkFailure::Permanent(reason.to_owned())
}

/// One checked event.
struct Received<'a> {
    envelope: AuditEnvelope,
    /// The envelope as received: the copy on `KELTA_EVENTS` carries it unchanged.
    raw: bytes::Bytes,
    entry: &'static kn_audit::CatalogEntry,
    producer: &'a str,
    digest: Vec<u8>,
    platform_actor: Option<PlatformActor>,
    details: Value,
    bytes: i64,
}

/// `KN_AUDIT`'s work handler.
#[derive(Clone)]
pub struct AuditWriter {
    db: Db,
    tenants: TenantRegistry,
    metrics: AuditMetrics,
    details: DetailsSchemas,
    outbox: Outbox,
}

impl std::fmt::Debug for AuditWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuditWriter").finish_non_exhaustive()
    }
}

impl AuditWriter {
    /// A writer on `db` that copies triggerable events through `outbox` (core's).
    pub fn new(
        db: Db,
        tenants: TenantRegistry,
        metrics: AuditMetrics,
        details: DetailsSchemas,
        outbox: Outbox,
    ) -> Self {
        Self {
            db,
            tenants,
            metrics,
            details,
            outbox,
        }
    }

    /// The checks a message must pass before anything is written.
    fn receive<'a>(&self, message: &'a WorkMessage) -> Result<Received<'a>, WorkFailure> {
        let envelope: AuditEnvelope =
            serde_json::from_slice(&message.payload).map_err(|_| permanent("the envelope is malformed"))?;
        if message.message_id.is_some_and(|id| id != envelope.event_id) {
            return Err(permanent("Nats-Msg-Id and eventId differ"));
        }
        let producer = message.header(headers::PRODUCER);
        let schema_version = message.header(headers::SCHEMA_VERSION);
        let platform_actor = message.header(headers::PLATFORM_ACTOR);
        let entry = check_received(
            &envelope,
            &message.subject,
            message.header(TENANT_ID),
            producer,
            schema_version,
            platform_actor,
        )
        .map_err(permanent)?;
        let details: Value =
            serde_json::from_str(envelope.payload.details.get()).map_err(|_| permanent("details are malformed"))?;
        if entry.name == kn_audit::catalog::CUSTOM.name {
            // A tenant-defined type: the route validated `details` against the tenant's schema
            // (spec p10/19 R17); the writer holds the size bound (R17: at most 8 KiB).
            if !details.is_object() || envelope.payload.details.get().len() > 8 * 1024 {
                return Err(permanent("details of a custom type are an object of at most 8 KiB"));
            }
        } else if !self.details.accepts(entry.name, &details) {
            return Err(permanent("details do not fit the entry's schema"));
        }
        let (Some(producer), Some(schema_version)) = (producer, schema_version) else {
            return Err(permanent("missing producer header"));
        };
        let digest = digest(producer, schema_version, platform_actor, &message.payload);
        Ok(Received {
            entry,
            producer,
            digest: digest.as_bytes().to_vec(),
            platform_actor: platform_actor.and_then(PlatformActor::parse),
            details,
            bytes: i64::try_from(message.payload.len()).unwrap_or(i64::MAX),
            raw: message.payload.clone(),
            envelope,
        })
    }

    async fn store(&self, message: &WorkMessage) -> Result<(), WorkFailure> {
        let event = self.receive(message)?;
        match event.entry.scope {
            Scope::Platform => self.store_platform(&event).await,
            Scope::Tenant => self.store_tenant(&event).await,
        }
    }

    /// The platform row, keyed by the event id: first, in its own transaction, since one
    /// transaction cannot write both tables. A crash after it replays onto this row.
    async fn store_paired(&self, event: &Received<'_>, actor: PlatformActor, tenant: Uuid) -> Result<(), WorkFailure> {
        let mut tx = self.db.begin_platform(PLATFORM_TX).await.map_err(transient)?;
        insert_platform_row(
            tx.conn(),
            event,
            Some(actor.user),
            Some(actor.home_tenant),
            Some(tenant),
        )
        .await
        .map_err(transient)?;
        tx.commit().await.map_err(transient)
    }

    async fn store_tenant(&self, event: &Received<'_>) -> Result<(), WorkFailure> {
        let envelope = &event.envelope;
        let tenant = envelope
            .tenant_id
            .ok_or_else(|| permanent("a tenant entry has no tenant"))?;
        let id = TenantId::from_uuid(tenant).map_err(|_| permanent("not a tenant id"))?;
        let scope = scope_of(&self.db, &self.tenants, id)
            .await
            .map_err(transient)?
            .ok_or_else(|| permanent("unknown tenant"))?;
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:audit_writer"))
            .await
            .map_err(transient)?;
        let known: Option<Vec<u8>> = sqlx::query_scalar(RECEIPT)
            .bind(tenant)
            .bind(envelope.event_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(transient)?;
        tx.rollback().await.map_err(transient)?;
        if let Some(digest) = known {
            return self.replayed(&digest, event);
        }
        if let Some(actor) = event.platform_actor {
            self.store_paired(event, actor, tenant).await?;
        }
        let (window, phase) = window_of(&event.details);
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:audit_writer"))
            .await
            .map_err(transient)?;
        // Spec p10/19 R18: a tenant-defined type is the tenant's row, read here by `(tenant, name)`.
        let custom = if event.entry.name == kn_audit::catalog::CUSTOM.name {
            let found: Option<(String, String, String)> = sqlx::query_as(CUSTOM_TYPE)
                .bind(tenant)
                .bind(&envelope.event_type)
                .fetch_optional(tx.conn())
                .await
                .map_err(transient)?;
            match found {
                Some((category, severity, retention_class)) => Some(audit_chain::CustomType {
                    category,
                    severity,
                    retention_class,
                }),
                None => return Err(permanent("not a type of this tenant")),
            }
        } else {
            None
        };
        let inserted: Option<i32> = sqlx::query_scalar(INSERT_RECEIPT)
            .bind(envelope.event_id)
            .bind(tenant)
            .bind(event.producer)
            .bind(event.digest.as_slice())
            .bind(window)
            .bind(phase.as_deref())
            .fetch_optional(tx.conn())
            .await
            .map_err(transient)?;
        if inserted.is_none() {
            tx.rollback().await.map_err(transient)?;
            // A racing copy stored it (the next delivery finds the receipt), or another event holds
            // this window phase, which no delivery can fix.
            return if window.is_some() {
                Err(permanent("a second event for one window phase"))
            } else {
                Err(transient("the receipt raced another delivery"))
            };
        }
        let payload = &envelope.payload;
        let target = payload.target.as_ref();
        let client = payload.client.as_ref();
        // Spec p10/19 R3: the install behind a delegated actor, from the tenant's own rows.
        let via_install = match payload.actor.via.as_ref() {
            Some(via) => match (via.module.clone(), via.kind) {
                (Some(module), Some(kind)) => Some((module, kind.as_str().to_owned())),
                _ => sqlx::query_as::<_, (String, String)>(INSTALL_OF)
                    .bind(tenant)
                    .bind(via.user_id)
                    .fetch_optional(tx.conn())
                    .await
                    .map_err(transient)?,
            },
            None => None,
        };
        let sealed = audit_chain::Stored::tenant(
            &event.envelope,
            &event.details,
            event.entry,
            tenant,
            via_install.as_ref(),
            custom.as_ref(),
        );
        sqlx::query(INSERT_EVENT)
            .bind(envelope.event_id)
            .bind(tenant)
            .bind(&sealed.occurred_at)
            .bind(&envelope.event_type)
            .bind(custom.as_ref().map_or(event.entry.category, |c| c.category.as_str()))
            .bind(
                custom
                    .as_ref()
                    .map_or(event.entry.severity.as_str(), |c| c.severity.as_str()),
            )
            .bind(payload.actor.actor_type.as_str())
            .bind(payload.actor.user_id)
            .bind(payload.actor.login.as_deref())
            .bind(payload.user)
            .bind(target.map(|t| t.target_type.as_str()))
            .bind(target.map(|t| t.id.as_str()))
            .bind(target.and_then(|t| t.name.as_deref()))
            .bind(client.and_then(|c| c.ip.as_deref()))
            .bind(client.and_then(|c| c.user_agent.as_deref()))
            .bind(envelope.correlation_id.as_deref())
            .bind(&event.details)
            .bind(event.bytes)
            // Kn-dev spec p5/01 C18: the module a delegated request came through.
            .bind(payload.actor.via.as_ref().map(|via| via.user_id))
            // Kn-dev spec p9/06 R56: the actor's node, the root when the producer named none.
            .bind(payload.actor.org_node.unwrap_or(tenant))
            .bind(payload.actor.org_assignment)
            .bind(payload.actor.kind.as_str())
            .bind(via_install.as_ref().map(|(module, _)| module.as_str()))
            .bind(via_install.as_ref().map(|(_, kind)| kind.as_str()))
            .bind(&sealed.class)
            .bind(sealed.leaf.as_slice())
            .bind(sealed.salt.as_slice())
            .bind(&sealed.commitments)
            .execute(tx.conn())
            .await
            .map_err(transient)?;
        sqlx::query(USAGE)
            .bind(tenant)
            .bind(event.bytes.saturating_add(RECEIPT_BYTES))
            .execute(tx.conn())
            .await
            .map_err(transient)?;
        let copy = self.copy(&mut tx, event, event.raw.clone()).await?;
        self.outbox
            .commit(tx, copy.into_iter().collect())
            .await
            .map(drop)
            .map_err(transient)
    }

    /// Enqueues the copy of a triggerable event on `KELTA_EVENTS` (spec p3/09 C4, C5): the
    /// envelope as received, on `kelta.event.<tenantId>.<eventType>`, `Nats-Msg-Id` its `eventId`.
    async fn copy(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        event: &Received<'_>,
        payload: bytes::Bytes,
    ) -> Result<Option<kn_outbox::PendingReceipt>, WorkFailure> {
        let tenant = tx.tenant().as_uuid();
        let triggerable: Option<bool> = sqlx::query_scalar(TRIGGERABLE)
            .bind(tenant)
            .bind(&event.envelope.event_type)
            .fetch_optional(tx.conn())
            .await
            .map_err(transient)?;
        if triggerable != Some(true) {
            return Ok(None);
        }
        let subject =
            Subject::new(crate::streams::event_subject(tenant, &event.envelope.event_type)).map_err(transient)?;
        let key = PartitionKey::new([tenant.as_bytes().as_slice(), event.envelope.event_type.as_bytes()]);
        // Kn-dev spec p9/06 R37: the copy keeps the node its envelope names.
        let message = OutboxMessage::new(subject, payload, key)
            .with_id(event.envelope.event_id)
            .with_org_node(event.envelope.org_node_id);
        self.outbox.enqueue(tx, message).await.map(Some).map_err(transient)
    }

    async fn store_platform(&self, event: &Received<'_>) -> Result<(), WorkFailure> {
        let envelope = &event.envelope;
        let mut tx = self.db.begin_platform(PLATFORM_TX).await.map_err(transient)?;
        let known: Option<Vec<u8>> = sqlx::query_scalar(PLATFORM_RECEIPT)
            .bind(envelope.event_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(transient)?;
        if let Some(digest) = known {
            tx.rollback().await.map_err(transient)?;
            return self.replayed(&digest, event);
        }
        let (window, phase) = window_of(&event.details);
        let inserted: Option<i32> = sqlx::query_scalar(INSERT_PLATFORM_RECEIPT)
            .bind(envelope.event_id)
            .bind(event.producer)
            .bind(event.digest.as_slice())
            .bind(window)
            .bind(phase.as_deref())
            .fetch_optional(tx.conn())
            .await
            .map_err(transient)?;
        if inserted.is_none() {
            tx.rollback().await.map_err(transient)?;
            return Err(transient("the receipt raced another delivery"));
        }
        let actor = &envelope.payload.actor;
        insert_platform_row(tx.conn(), event, actor.user_id, actor.tenant_id, None)
            .await
            .map_err(transient)?;
        tx.commit().await.map_err(transient)
    }

    /// An event whose id has a receipt: an identical replay is done, a different digest is never
    /// written over.
    fn replayed(&self, stored: &[u8], event: &Received<'_>) -> Result<(), WorkFailure> {
        if stored == event.digest.as_slice() {
            return Ok(());
        }
        self.metrics.conflict();
        Err(permanent("the event id is stored with another digest"))
    }

    /// The tenant a dead letter may be filed under: only when subject, header and envelope agree
    /// and it exists. Anything else goes to the platform table.
    async fn trusted(&self, message: &WorkMessage) -> Result<Option<TenantScope>, String> {
        let Some(tenant) = tenant_claimed(message) else {
            return Ok(None);
        };
        scope_of(&self.db, &self.tenants, tenant).await
    }

    async fn file(&self, letter: &DeadLetter) -> Result<(), String> {
        let scope = self.trusted(&letter.message).await?;
        file_dead_letter(&self.db, scope, letter).await
    }
}

/// Files `letter` in `event_dead_letter` under `scope`, the tenant its consumer trusts, else in
/// `platform_event_dead_letter`; `kn events dead` lists both (spec p2/11). The flow events
/// consumer (spec p3/09 C6) files its letters here too.
///
/// A message refused before keeps its one row (spec p2/11 → One dead letter per refused event): a
/// source re-publishes an event until it has a receipt, so a row per copy would never stop growing.
pub(crate) async fn file_dead_letter(db: &Db, scope: Option<TenantScope>, letter: &DeadLetter) -> Result<(), String> {
    let message = &letter.message;
    let headers = serde_json::to_value(
        message
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect::<serde_json::Map<String, Value>>(),
    )
    .map_err(|e| e.to_string())?;
    let id = Uuid::now_v7();
    let seq = i64::try_from(message.stream_seq).unwrap_or(i64::MAX);
    let deliveries = i32::try_from(message.deliveries).unwrap_or(i32::MAX);
    let event_id = event_id_of(message);
    let fingerprint = fingerprint(message);
    match scope {
        Some(scope) => {
            let mut tx = db
                .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:audit_writer"))
                .await
                .map_err(|e| e.to_string())?;
            sqlx::query(DEAD_TENANT)
                .bind(id)
                .bind(scope.id().as_uuid())
                .bind(&letter.consumer)
                .bind(letter.stream)
                .bind(seq)
                .bind(&message.subject)
                .bind(event_id)
                .bind(&headers)
                .bind(message.payload.as_ref())
                .bind(deliveries)
                .bind(&letter.last_error)
                .bind(fingerprint.as_slice())
                .execute(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())
        }
        None => {
            let mut tx = db.begin_platform(PLATFORM_TX).await.map_err(|e| e.to_string())?;
            sqlx::query(DEAD_PLATFORM)
                .bind(id)
                .bind(&letter.consumer)
                .bind(letter.stream)
                .bind(seq)
                .bind(&message.subject)
                .bind(event_id)
                .bind(&headers)
                .bind(message.payload.as_ref())
                .bind(deliveries)
                .bind(&letter.last_error)
                .bind(fingerprint.as_slice())
                .execute(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            tx.commit().await.map_err(|e| e.to_string())
        }
    }
}

/// What a dead letter is identified by: the SHA-256 of the message as its source sent it, each part
/// behind its length. `Kelta-Outbox-Seq` is left out: the relay writes it anew on every publication.
/// Every other header counts, so two different messages under one event id differ.
fn fingerprint(message: &WorkMessage) -> [u8; 32] {
    let mut headers: Vec<(String, &str)> = message
        .headers
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case(OUTBOX_SEQ))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.as_str()))
        .collect();
    headers.sort_unstable();
    let mut hash = Sha256::new();
    let mut part = |bytes: &[u8]| {
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    };
    part(message.subject.as_bytes());
    part(&message.payload);
    for (name, value) in &headers {
        part(name.as_bytes());
        part(value.as_bytes());
    }
    hash.finalize().into()
}

/// The tenant subject, header and envelope all name.
fn tenant_claimed(message: &WorkMessage) -> Option<TenantId> {
    let token = message.subject.strip_prefix("kn.audit.")?.split('.').next()?;
    let subject = Uuid::parse_str(token).ok()?;
    let header = Uuid::parse_str(message.header(TENANT_ID)?).ok()?;
    let body: Value = serde_json::from_slice(&message.payload).ok()?;
    let envelope = Uuid::parse_str(body.get("tenantId")?.as_str()?).ok()?;
    (subject == header && header == envelope)
        .then(|| TenantId::from_uuid(subject).ok())
        .flatten()
}

fn event_id_of(message: &WorkMessage) -> Option<Uuid> {
    message.message_id.or_else(|| {
        let body: Value = serde_json::from_slice(&message.payload).ok()?;
        Uuid::parse_str(body.get("eventId")?.as_str()?).ok()
    })
}

async fn insert_platform_row<'c, C>(
    conn: C,
    event: &Received<'_>,
    actor_user: Option<Uuid>,
    actor_tenant: Option<Uuid>,
    target_tenant: Option<Uuid>,
) -> Result<(), sqlx::Error>
where
    C: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    let envelope = &event.envelope;
    let payload = &envelope.payload;
    let target = payload.target.as_ref();
    let client = payload.client.as_ref();
    let sealed = audit_chain::Stored::platform(
        &event.envelope,
        &event.details,
        event.entry,
        actor_user,
        actor_tenant,
        target_tenant,
    );
    sqlx::query(INSERT_PLATFORM_EVENT)
        .bind(envelope.event_id)
        .bind(&sealed.occurred_at)
        .bind(event.entry.name)
        .bind(event.entry.category)
        .bind(event.entry.severity.as_str())
        .bind(payload.actor.actor_type.as_str())
        .bind(actor_user)
        .bind(actor_tenant)
        .bind(target_tenant)
        .bind(target.map(|t| t.target_type.as_str()))
        .bind(target.map(|t| t.id.as_str()))
        .bind(target.and_then(|t| t.name.as_deref()))
        .bind(client.and_then(|c| c.ip.as_deref()))
        .bind(client.and_then(|c| c.user_agent.as_deref()))
        .bind(envelope.correlation_id.as_deref())
        .bind(&event.details)
        .bind(payload.actor.kind.as_str())
        .bind(&sealed.class)
        .bind(sealed.leaf.as_slice())
        .bind(sealed.salt.as_slice())
        .bind(&sealed.commitments)
        .execute(conn)
        .await?;
    Ok(())
}

impl WorkHandler for AuditWriter {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        Box::pin(self.store(message))
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.file(letter))
    }
}

/// The handler as the work runtime takes it.
pub fn handler(writer: AuditWriter) -> Arc<dyn WorkHandler> {
    Arc::new(writer)
}

pub mod dead;

#[cfg(test)]
mod it;
