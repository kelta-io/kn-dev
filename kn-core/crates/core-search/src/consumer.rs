//! The `kn-core-search-indexer` work consumer on `KELTA_RECORDS` (spec p2/32 §9.5). Each message
//! only names a record: the indexer re-reads it, so a slim event, a replay and events out of order
//! all end on the latest committed row. The body never leaves the stream: a record whose
//! deliveries run out becomes a `search_retry` row of ids and an error class, retried by the
//! `search reindex` task; a message with no usable tenant stores nothing, counts
//! `kn.search.unparsable` and acks, and coverage finds any record it concerned.

use std::sync::Arc;

use core_storage::TenantSource;
use futures::future::BoxFuture;
use kn_db::{Db, TenantId, TenantScope};
use kn_nats::headers::TENANT_ID;
use kn_nats::streams::KELTA_RECORDS;
use kn_nats::work::{DeadLetter, Start, WorkFailure, WorkHandler, WorkMessage, WorkSubscription};
use kn_settings::Settings;
use serde::Deserialize;
use uuid::Uuid;

use crate::indexer::Indexer;
use crate::settings::{IndexSettings, text_config};

/// The background task's label.
pub const LABEL: &str = "search indexer";

/// The durable consumer group.
pub const CONSUMER: &str = "kn-core-search-indexer";

/// The record subjects.
pub const SUBJECTS: &str = "kelta.record.changed.>";

/// The consumer's subscription: it starts at "new", so existing records come from the
/// `enqueue-search-reindex` migrate step's jobs.
pub const SUBSCRIPTION: WorkSubscription = WorkSubscription {
    stream: &KELTA_RECORDS,
    consumer: CONSUMER,
    filter_subjects: &[SUBJECTS],
    start: Start::New,
};

/// The error classes a `search_retry` row may hold: never a value.
pub mod error_class {
    /// The database refused or failed.
    pub const DATABASE: &str = "database";
    /// The handler ran out of time.
    pub const TIMEOUT: &str = "timeout";
    /// Anything else.
    pub const OTHER: &str = "other";
    /// Coverage found the record missing or stale.
    pub const COVERAGE: &str = "coverage";
}

/// What a message names: its tenant, collection and record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// The tenant subject, header and envelope agree on.
    pub tenant: TenantId,
    /// The collection's name.
    pub collection: String,
    /// The record.
    pub record: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    tenant_id: Option<Uuid>,
    payload: Payload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    collection_name: String,
    record_id: Uuid,
}

/// Step 1: the tenant the subject, `X-Tenant-Id` and the envelope all name, and the record.
/// `None`: the message has no usable tenant.
pub fn named(message: &WorkMessage) -> Option<Named> {
    let rest = message.subject.strip_prefix("kelta.record.changed.")?;
    let (subject_tenant, subject_collection) = rest.split_once('.')?;
    let tenant = TenantId::parse(subject_tenant).ok()?;
    let header = TenantId::parse(message.header(TENANT_ID)?).ok()?;
    let envelope: Envelope = serde_json::from_slice(&message.payload).ok()?;
    let body = TenantId::from_uuid(envelope.tenant_id?).ok()?;
    (tenant == header && header == body && envelope.payload.collection_name == subject_collection).then_some(Named {
        tenant,
        collection: envelope.payload.collection_name,
        record: envelope.payload.record_id,
    })
}

/// The span of one delivery: a root of its own, stamped with the delivery's tenant once its
/// tenant is checked (kn-dev spec p5/17 C5).
pub const DELIVERY_SPAN: &str = "kn.search.delivery";

/// `KELTA_RECORDS`' search handler.
#[derive(Clone)]
pub struct SearchIndexer {
    db: Db,
    tenants: Arc<dyn TenantSource>,
    settings: Settings,
    indexer: Indexer,
}

impl std::fmt::Debug for SearchIndexer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchIndexer").finish_non_exhaustive()
    }
}

const RETRY: &str = "INSERT INTO search_retry (id, tenant_id, collection_id, record_id, error_class, attempts, \
     next_attempt_at, first_failed_at, updated_at) \
     SELECT $2, $1, c.id, $4, $5, 0, now(), now(), now() FROM collection c WHERE c.tenant_id = $1 AND c.name = $3 \
     AND c.system_collection IS NOT TRUE \
     ON CONFLICT (tenant_id, collection_id, record_id) DO UPDATE SET error_class = EXCLUDED.error_class, \
     updated_at = now()";

/// The error class of a failure's text.
pub fn class_of(error: &str) -> &'static str {
    if error.contains("timed out") {
        error_class::TIMEOUT
    } else if error.starts_with("database") {
        error_class::DATABASE
    } else {
        error_class::OTHER
    }
}

fn transient(error: impl std::fmt::Display) -> WorkFailure {
    WorkFailure::Transient(format!("database: {error}"))
}

impl SearchIndexer {
    /// A handler on `db`.
    pub fn new(db: Db, tenants: Arc<dyn TenantSource>, settings: Settings, indexer: Indexer) -> Self {
        Self {
            db,
            tenants,
            settings,
            indexer,
        }
    }

    async fn scope(&self, tenant: TenantId) -> Result<Option<TenantScope>, WorkFailure> {
        self.tenants
            .scope(tenant)
            .await
            .map_err(|e| WorkFailure::Transient(format!("tenants: {e}")))
    }

    async fn index(&self, message: &WorkMessage) -> Result<(), WorkFailure> {
        let Some(named) = named(message) else {
            return Err(WorkFailure::Permanent("no usable tenant".to_owned()));
        };
        // An unknown tenant retries: another replica may have just created it.
        let Some(scope) = self.scope(named.tenant).await? else {
            return Err(WorkFailure::Transient("unknown tenant".to_owned()));
        };
        // Checked: the subject, the header and the envelope name one known tenant.
        kn_telemetry::tenant::record(&tracing::Span::current(), named.tenant.as_uuid());
        let view = self.settings.tenant(named.tenant).await.map_err(transient)?;
        let config = text_config(&view);
        let limits = IndexSettings::of(&self.settings.platform());
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-search:consumer"))
            .await
            .map_err(transient)?;
        self.indexer
            .index(
                &mut tx,
                &named.collection,
                named.record,
                &config,
                limits.max_field_bytes,
            )
            .await
            .map_err(transient)?;
        tx.commit().await.map_err(transient)
    }

    /// Deliveries ran out: one `search_retry` row of ids and an error class, or, with no usable
    /// tenant, nothing but the count.
    async fn give_up(&self, letter: &DeadLetter) -> Result<(), String> {
        let message = &letter.message;
        let scope = match named(message) {
            Some(named) => self.tenants.scope(named.tenant).await?.map(|scope| (scope, named)),
            None => None,
        };
        let Some((scope, named)) = scope else {
            self.indexer.metrics().unparsable.add(1, &[]);
            tracing::warn!(
                stream_seq = message.stream_seq,
                "search: a record event with no usable tenant is skipped"
            );
            return Ok(());
        };
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("core-search:consumer"))
            .await
            .map_err(|e| e.to_string())?;
        sqlx::query(RETRY)
            .bind(scope.id().as_uuid())
            .bind(Uuid::now_v7())
            .bind(&named.collection)
            .bind(named.record)
            .bind(class_of(&letter.last_error))
            .execute(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())
    }
}

impl WorkHandler for SearchIndexer {
    fn handle<'a>(&'a self, message: &'a WorkMessage) -> BoxFuture<'a, Result<(), WorkFailure>> {
        let span = tracing::info_span!(parent: None, DELIVERY_SPAN, stream_seq = message.stream_seq);
        Box::pin(tracing::Instrument::instrument(self.index(message), span))
    }

    fn dead_letter<'a>(&'a self, letter: &'a DeadLetter) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(self.give_up(letter))
    }
}

/// The handler as the work runtime takes it.
pub fn handler(indexer: SearchIndexer) -> Arc<dyn WorkHandler> {
    Arc::new(indexer)
}
