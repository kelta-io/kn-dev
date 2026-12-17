//! [`core_connectors::call::Store`] over `TenantTx` (kn-dev spec p10/16 R11, R12, R18, R27, R31–R33).
//!
//! One short transaction per method; nothing remote happens inside one (rule 8). The request row
//! is the only place a call's state lives, so a second pod, or a restart, finds it.

use core_connectors::call::{Admission, Claim, NewRow, Row, Store, StoreError, Update};
use core_connectors::limits::{Limits, Usage};
use core_connectors::status::Status;
use core_outbox::{Emitter, Event};
use kn_db::{Db, NodeBinding, TenantScope, TenantTx};
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, PendingReceipt, Subject};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{REQUEST_COMPLETED, REQUEST_CREATED, REQUEST_UPDATED};

/// The settings a store reads once per call (R19, R32, R33).
#[derive(Clone, Copy, Debug)]
pub struct StoreSettings {
    /// `connectors.requests.retention-days`.
    pub retention_days: u32,
    /// `connectors.call.max-per-minute`.
    pub tenant_per_minute: u64,
    /// `connectors.call.honor-retry-after`.
    pub honor_pause: bool,
}

impl Default for StoreSettings {
    fn default() -> Self {
        Self {
            retention_days: 90,
            tenant_per_minute: 3000,
            honor_pause: true,
        }
    }
}

/// A tenant's request store.
#[derive(Clone)]
pub struct TenantStore {
    db: Db,
    tenant: TenantScope,
    emitter: Emitter,
    settings: StoreSettings,
    queue: kn_jobs::JobQueue,
}

impl std::fmt::Debug for TenantStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TenantStore").finish_non_exhaustive()
    }
}

fn store_error(error: impl std::fmt::Display) -> StoreError {
    tracing::warn!(error = %error, "a connector request could not be stored");
    StoreError("the request store failed".into())
}

impl TenantStore {
    /// A store of `tenant`.
    pub fn new(
        db: Db,
        tenant: TenantScope,
        emitter: Emitter,
        settings: StoreSettings,
        queue: kn_jobs::JobQueue,
    ) -> Self {
        Self {
            db,
            tenant,
            emitter,
            settings,
            queue,
        }
    }

    /// A request's status, external reference and creation time (Unix seconds); `None` when gone.
    pub async fn peek(&self, id: Uuid) -> Result<Option<(Status, Option<String>, i64)>, StoreError> {
        let mut tx = self.begin().await?;
        let row: Option<(String, Option<String>, i64)> = sqlx::query_as(
            "SELECT status, external_reference, EXTRACT(EPOCH FROM created_at)::bigint FROM connector_request \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(store_error)?;
        tx.rollback().await.map_err(store_error)?;
        Ok(row.and_then(|(status, reference, at)| Some((Status::parse(&status)?, reference, at))))
    }

    /// R31: one inbound delivery of `connector`, counted in its row under the lock; `Wait` is the
    /// seconds to the next window. Called after authentication only.
    pub async fn admit_inbound(&self, connector: &str, limits: &Limits, now: i64) -> Result<Admission, StoreError> {
        let mut tx = self.begin().await?;
        let tenant = tx.tenant().as_uuid();
        sqlx::query("INSERT INTO connector_usage (tenant_id, connector) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(tenant)
            .bind(connector)
            .execute(tx.conn())
            .await
            .map_err(store_error)?;
        let (started, count): (i64, i32) = sqlx::query_as(
            "SELECT EXTRACT(EPOCH FROM inbound_started_at)::bigint, inbound_count FROM connector_usage \
             WHERE tenant_id = $1 AND connector = $2 FOR UPDATE",
        )
        .bind(tenant)
        .bind(connector)
        .fetch_one(tx.conn())
        .await
        .map_err(store_error)?;
        let mut usage = Usage {
            inbound_started: started,
            inbound_count: u32::try_from(count).unwrap_or(0),
            ..Usage::default()
        };
        if let Err(seconds) = usage.admit_inbound(limits, now) {
            return Ok(Admission::Wait(seconds));
        }
        sqlx::query(
            "UPDATE connector_usage SET inbound_started_at = to_timestamp($3), inbound_count = $4 \
             WHERE tenant_id = $1 AND connector = $2",
        )
        .bind(tenant)
        .bind(connector)
        .bind(usage.inbound_started)
        .bind(i32::try_from(usage.inbound_count).unwrap_or(i32::MAX))
        .execute(tx.conn())
        .await
        .map_err(store_error)?;
        tx.commit().await.map_err(store_error)?;
        Ok(Admission::Granted)
    }

    /// `QUEUED → SENDING`, attempts + 1, for a `connector.attempt` job (R15, R18); `false` when
    /// the request is no longer queued (a cancel or another worker won).
    pub async fn begin_attempt(&self, id: Uuid) -> Result<bool, StoreError> {
        let mut tx = self.begin().await?;
        let moved = sqlx::query(
            "UPDATE connector_request SET status = 'SENDING', attempts = attempts + 1, next_attempt_at = NULL, \
             updated_at = now() WHERE tenant_id = $1 AND id = $2 AND status = 'QUEUED'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(store_error)?
        .rows_affected()
            == 1;
        tx.commit().await.map_err(store_error)?;
        Ok(moved)
    }

    async fn begin(&self) -> Result<TenantTx<'_>, StoreError> {
        self.db
            .begin_tenant(&self.tenant, NodeBinding::root("kn-core:connectors/store"))
            .await
            .map_err(store_error)
    }

    async fn emit(
        &self,
        tx: &mut TenantTx<'_>,
        event_type: &'static str,
        id: Uuid,
        (connector, operation): (&str, &str),
        status: Status,
        error: Option<&str>,
    ) -> Result<PendingReceipt, StoreError> {
        let kind = event_type.rsplit('.').next().unwrap_or("updated");
        let tenant = tx.tenant();
        let event = Event {
            subject: Subject::new(format!("kelta.event.{tenant}.connector-request.{kind}")).map_err(store_error)?,
            key: PartitionKey::new([tenant.to_string(), connector.to_owned(), id.to_string()]),
            event_type,
            org_node: None,
            payload: json!({
                "requestId": id, "connector": connector, "operation": operation,
                "status": status.as_str(), "error": error,
            }),
        };
        self.emitter
            .emit(tx, &EventContext::default(), event)
            .await
            .map_err(store_error)
    }

    async fn commit(&self, tx: TenantTx<'_>, pending: Vec<PendingReceipt>) -> Result<(), StoreError> {
        self.emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map(|_| ())
            .map_err(store_error)
    }
}

type Stored = (Uuid, String, String, Value, Option<String>, Option<Value>, bool, i32);

const SELECT_EXISTING: &str = "SELECT id, status, input_hash, response, external_reference, error, \
     key_reaches_vendor, attempts FROM connector_request \
     WHERE tenant_id = $1 AND connector = $2 AND operation = $3 AND idempotency_key = $4";

fn row_of(stored: Stored) -> Result<Row, StoreError> {
    let (id, status, input_hash, response, external_reference, error, key_reaches_vendor, attempts) = stored;
    let status = Status::parse(&status).ok_or_else(|| store_error("a stored status is unknown"))?;
    let error = error.map(|e| {
        (
            e.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
            e.get("cause").and_then(Value::as_str).unwrap_or_default().to_owned(),
        )
    });
    Ok(Row {
        id,
        status,
        input_hash,
        output: Some(response).filter(|r| r.as_object().is_some_and(|m| !m.is_empty())),
        external_reference,
        error,
        key_reaches_vendor,
        attempts: u32::try_from(attempts).unwrap_or(0),
    })
}

fn error_json(error: &core_connectors::errors::Failure) -> Value {
    let mut value = json!({"name": error.name.as_str(), "cause": error.cause()});
    if let Some(code) = &error.vendor_code {
        value["vendorCode"] = json!(code);
    }
    value
}

impl Store for TenantStore {
    async fn claim(&self, row: NewRow) -> Result<Claim, StoreError> {
        let mut tx = self.begin().await?;
        let tenant = tx.tenant().as_uuid();
        let id = Uuid::now_v7();
        let terminal = row.status.is_terminal();
        let attempts = i32::from(row.status == Status::Sending);
        let inserted: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO connector_request (id, tenant_id, connector, operation, status, idempotency_key, \
             input_hash, key_reaches_vendor, correlation, caller_kind, caller, mode, attempts, error, request, \
             request_bytes, sent_at, completed_at, expires_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                     CASE WHEN $5 = 'SENDING' THEN now() END, CASE WHEN $17 THEN now() END, \
                     now() + make_interval(days => $18), now()) \
             ON CONFLICT (tenant_id, connector, operation, idempotency_key) DO NOTHING RETURNING id",
        )
        .bind(id)
        .bind(tenant)
        .bind(&row.connector)
        .bind(&row.operation)
        .bind(row.status.as_str())
        .bind(&row.idempotency_key)
        .bind(&row.input_hash)
        .bind(row.key_reaches_vendor)
        .bind(row.correlation.as_ref().map(|c| json!({"kind": c.kind, "id": c.id})))
        .bind(row.caller_kind.as_str())
        .bind(&row.caller)
        .bind(match row.mode {
            core_connectors::config::Mode::Live => "live",
            core_connectors::config::Mode::Double => "double",
        })
        .bind(attempts)
        .bind(row.error.as_ref().map(error_json))
        .bind(&row.request)
        .bind(i32::try_from(row.request_bytes).unwrap_or(i32::MAX))
        .bind(terminal)
        .bind(i32::try_from(self.settings.retention_days).unwrap_or(90))
        .fetch_optional(tx.conn())
        .await
        .map_err(store_error)?;
        if inserted.is_none() {
            let stored: Stored = sqlx::query_as(SELECT_EXISTING)
                .bind(tenant)
                .bind(&row.connector)
                .bind(&row.operation)
                .bind(&row.idempotency_key)
                .fetch_one(tx.conn())
                .await
                .map_err(store_error)?;
            return Ok(Claim::Existing(row_of(stored)?));
        }
        let mut pending = vec![
            self.emit(
                &mut tx,
                REQUEST_CREATED,
                id,
                (&row.connector, &row.operation),
                row.status,
                None,
            )
            .await?,
        ];
        if terminal {
            let name = row.error.as_ref().map(|e| e.name.as_str());
            pending.push(
                self.emit(
                    &mut tx,
                    REQUEST_COMPLETED,
                    id,
                    (&row.connector, &row.operation),
                    row.status,
                    name,
                )
                .await?,
            );
        }
        if let Some(input) = &row.input {
            // R15: the attempt's job exists if and only if the request row commits.
            let payload = json!({
                "requestId": id, "connector": row.connector, "operation": row.operation,
                "idempotencyKey": row.idempotency_key, "input": input, "timeoutMs": row.timeout_ms,
                "callerKind": row.caller_kind.as_str(), "caller": row.caller,
                "correlation": row.correlation.as_ref().map(|c| json!({"kind": c.kind, "id": c.id})),
            });
            let context = kn_jobs::NodeContext::system(tx.tenant(), "core.connectors.attempt");
            self.queue
                .enqueue(&mut tx, &context, kn_jobs::NewJob::new(super::ATTEMPT_KIND, payload))
                .await
                .map_err(store_error)?;
        }
        self.commit(tx, pending).await?;
        Ok(Claim::Inserted(id))
    }

    async fn resume(&self, id: Uuid) -> Result<bool, StoreError> {
        let mut tx = self.begin().await?;
        let moved = sqlx::query(
            "UPDATE connector_request SET status = 'SENDING', attempts = attempts + 1, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2 AND status = 'UNKNOWN'",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(store_error)?
        .rows_affected()
            == 1;
        tx.commit().await.map_err(store_error)?;
        Ok(moved)
    }

    async fn finish(&self, id: Uuid, from: Status, update: Update) -> Result<bool, StoreError> {
        if !from.can_move_to(update.status) {
            return Ok(false);
        }
        let mut tx = self.begin().await?;
        let terminal = update.status.is_terminal();
        let row: Option<(String, String)> = sqlx::query_as(
            "UPDATE connector_request SET status = $4, http_status = $5, \
                 external_reference = COALESCE($6, external_reference), error = $7, response = $8, \
                 response_bytes = $9, duration_ms = $10, sent_at = COALESCE(sent_at, now()), \
                 completed_at = CASE WHEN $11 THEN now() ELSE completed_at END, \
                 next_attempt_at = CASE WHEN $12::int IS NULL THEN NULL ELSE now() + make_interval(secs => $12) END, \
                 updated_at = now() \
             WHERE tenant_id = $1 AND id = $2 AND status = $3 RETURNING connector, operation",
        )
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(from.as_str())
        .bind(update.status.as_str())
        .bind(update.http_status.map(i32::from))
        .bind(update.external_reference.as_deref())
        .bind(update.error.as_ref().map(error_json))
        .bind(&update.response)
        .bind(i32::try_from(update.response_bytes).unwrap_or(i32::MAX))
        .bind(i32::try_from(update.duration_ms).unwrap_or(i32::MAX))
        .bind(terminal)
        .bind(update.next_attempt_after.map(|s| i32::try_from(s).unwrap_or(i32::MAX)))
        .fetch_optional(tx.conn())
        .await
        .map_err(store_error)?;
        let Some((connector, operation)) = row else {
            return Ok(false);
        };
        let name = update.error.as_ref().map(|e| e.name.as_str());
        let mut pending = vec![
            self.emit(
                &mut tx,
                REQUEST_UPDATED,
                id,
                (&connector, &operation),
                update.status,
                name,
            )
            .await?,
        ];
        if terminal {
            pending.push(
                self.emit(
                    &mut tx,
                    REQUEST_COMPLETED,
                    id,
                    (&connector, &operation),
                    update.status,
                    name,
                )
                .await?,
            );
        }
        // R26: the run that waits for this request gets its result in the same transaction.
        if terminal {
            super::flow_tool::deliver(&mut tx, &self.queue, id).await?;
        }
        self.commit(tx, pending).await?;
        Ok(true)
    }

    async fn admit(&self, connector: &str, limits: &Limits, now: i64) -> Result<Admission, StoreError> {
        let mut tx = self.begin().await?;
        let tenant = tx.tenant().as_uuid();
        sqlx::query("INSERT INTO connector_usage (tenant_id, connector) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(tenant)
            .bind(connector)
            .execute(tx.conn())
            .await
            .map_err(store_error)?;
        let (minute_started, minute_count, day_started, day_count, in_flight, inbound_started, inbound_count, paused): (
            i64,
            i32,
            i64,
            i32,
            i32,
            i64,
            i32,
            Option<i64>,
        ) = sqlx::query_as(
            "SELECT EXTRACT(EPOCH FROM minute_started_at)::bigint, minute_count, \
                    EXTRACT(EPOCH FROM day_started_at)::bigint, day_count, in_flight, \
                    EXTRACT(EPOCH FROM inbound_started_at)::bigint, inbound_count, \
                    EXTRACT(EPOCH FROM paused_until)::bigint \
             FROM connector_usage WHERE tenant_id = $1 AND connector = $2 FOR UPDATE",
        )
        .bind(tenant)
        .bind(connector)
        .fetch_one(tx.conn())
        .await
        .map_err(store_error)?;
        let mut usage = Usage {
            minute_started,
            minute_count: u32::try_from(minute_count).unwrap_or(0),
            day_started,
            day_count: u32::try_from(day_count).unwrap_or(0),
            in_flight: u32::try_from(in_flight).unwrap_or(0),
            inbound_started,
            inbound_count: u32::try_from(inbound_count).unwrap_or(0),
            paused_until: paused,
        };
        if let Err(seconds) = usage.admit(limits, now, self.settings.honor_pause) {
            // Nothing is counted for a refusal.
            return Ok(Admission::Wait(seconds));
        }
        if let Err(seconds) = take_tenant_budget(&mut tx, self.settings.tenant_per_minute).await? {
            return Ok(Admission::Wait(seconds));
        }
        sqlx::query(
            "UPDATE connector_usage SET minute_started_at = to_timestamp($3), minute_count = $4, \
                 day_started_at = to_timestamp($5), day_count = $6, in_flight = $7, \
                 paused_until = CASE WHEN $8::bigint IS NULL THEN NULL ELSE to_timestamp($8) END \
             WHERE tenant_id = $1 AND connector = $2",
        )
        .bind(tenant)
        .bind(connector)
        .bind(usage.minute_started)
        .bind(i32::try_from(usage.minute_count).unwrap_or(i32::MAX))
        .bind(usage.day_started)
        .bind(i32::try_from(usage.day_count).unwrap_or(i32::MAX))
        .bind(i32::try_from(usage.in_flight).unwrap_or(i32::MAX))
        .bind(usage.paused_until)
        .execute(tx.conn())
        .await
        .map_err(store_error)?;
        tx.commit().await.map_err(store_error)?;
        Ok(Admission::Granted)
    }

    async fn release(&self, connector: &str) -> Result<(), StoreError> {
        let mut tx = self.begin().await?;
        sqlx::query(
            "UPDATE connector_usage SET in_flight = GREATEST(in_flight - 1, 0) WHERE tenant_id = $1 AND connector = $2",
        )
        .bind(tx.tenant().as_uuid())
        .bind(connector)
        .execute(tx.conn())
        .await
        .map_err(store_error)?;
        tx.commit().await.map_err(store_error)
    }

    async fn pause(&self, connector: &str, now: i64, seconds: u64) -> Result<(), StoreError> {
        let mut tx = self.begin().await?;
        let until = now.saturating_add(i64::try_from(seconds).unwrap_or(0));
        sqlx::query(
            "UPDATE connector_usage SET paused_until = GREATEST(COALESCE(paused_until, to_timestamp($3)), to_timestamp($3)) \
             WHERE tenant_id = $1 AND connector = $2",
        )
        .bind(tx.tenant().as_uuid())
        .bind(connector)
        .bind(until)
        .execute(tx.conn())
        .await
        .map_err(store_error)?;
        tx.commit().await.map_err(store_error)
    }
}

/// R32: one call of the tenant's `connectors.call.max-per-minute`, under the row's lock. `Err` is
/// the seconds to wait.
async fn take_tenant_budget(tx: &mut TenantTx<'_>, max: u64) -> Result<Result<(), u64>, StoreError> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(
        "INSERT INTO connector_call_budget (tenant_id, calls, window_started_at) VALUES ($1, 0, clock_timestamp()) \
         ON CONFLICT (tenant_id) DO NOTHING",
    )
    .bind(tenant)
    .execute(tx.conn())
    .await
    .map_err(store_error)?;
    let (calls, elapsed): (i32, f64) = sqlx::query_as(
        "SELECT calls, EXTRACT(EPOCH FROM clock_timestamp() - window_started_at)::float8 \
         FROM connector_call_budget WHERE tenant_id = $1 FOR UPDATE",
    )
    .bind(tenant)
    .fetch_one(tx.conn())
    .await
    .map_err(store_error)?;
    if !(0.0..60.0).contains(&elapsed) {
        sqlx::query(
            "UPDATE connector_call_budget SET calls = 1, window_started_at = clock_timestamp() WHERE tenant_id = $1",
        )
        .bind(tenant)
        .execute(tx.conn())
        .await
        .map_err(store_error)?;
        return Ok(Ok(()));
    }
    if u64::try_from(calls).unwrap_or(u64::MAX) < max {
        sqlx::query("UPDATE connector_call_budget SET calls = calls + 1 WHERE tenant_id = $1")
            .bind(tenant)
            .execute(tx.conn())
            .await
            .map_err(store_error)?;
        return Ok(Ok(()));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Err(((60.0 - elapsed).ceil().max(1.0)) as u64))
}
