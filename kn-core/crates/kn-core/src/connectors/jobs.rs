//! The `connector.attempt` queue job and the retention sweep (kn-dev spec p10/16 R14, R15, R18,
//! R19, R35). One job kind, five tasks, told apart by the payload's `task`:
//!
//! - none: **an attempt** of an asynchronous call (`QUEUED → SENDING`, then R11 steps 5, 7, 8). A
//!   retryable failure re-queues itself at the backoff, in one transaction with the end of this job.
//! - `poll`: the named read operation runs every `everySeconds` until its answer maps to a
//!   terminal status or `maxSeconds` pass (`EXPIRED`).
//! - `expire`: a `PENDING` or `UNKNOWN` request past `callbackTimeoutSeconds` is `EXPIRED`.
//! - `double-callback`: a double's delivery to itself through R22-R23, no HTTP.
//!
//! A request is moved only by a conditional update on its old status (R18), so a second worker, a
//! cancel or a callback that won the race makes the task end quietly.

use core_connectors::call::{Call, Caller, Deps, Update};
use core_connectors::config::CallerKind;
use core_connectors::errors::{ErrorName, Failure};
use core_connectors::inbound::Decision;
use core_connectors::record;
use core_connectors::status::Status;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, NewJob, Outcome};
use serde_json::{Value, json};
use uuid::Uuid;

use super::ATTEMPT_KIND;
use super::runtime::{Connectors, Loaded, validate};

/// The handler of [`ATTEMPT_KIND`].
#[derive(Clone)]
pub struct Attempts(pub Connectors);

fn text<'a>(payload: &'a Value, name: &str) -> Option<&'a str> {
    payload.get(name).and_then(Value::as_str)
}

fn unit() -> f64 {
    f64::from(Uuid::new_v4().as_u128() as u32) / f64::from(u32::MAX)
}

/// Sets `value` at the JSON pointer `pointer` of `body`, making the objects on the way.
pub(super) fn set_pointer(body: &mut Value, pointer: &str, value: Value) {
    let mut at = body;
    for token in pointer.split('/').skip(1) {
        let token = token.replace("~1", "/").replace("~0", "~");
        if !at.is_object() {
            *at = Value::Object(serde_json::Map::new());
        }
        let Some(map) = at.as_object_mut() else { return };
        at = map.entry(token).or_insert(Value::Null);
    }
    *at = value;
}

impl Attempts {
    /// One run of the job; `Err` is a transient failure the queue retries.
    async fn run_task(&self, job: &Job) -> Result<(), kn_service::BoxError> {
        match text(&job.payload, "task") {
            None => self.attempt(job).await,
            Some("poll") => self.poll(job).await,
            Some("expire") => self.expire(job).await,
            Some("double-callback") => self.double_callback(job).await,
            Some(super::refused::CLOSE_TASK) => match text(&job.payload, "connector") {
                Some(connector) => Ok(super::refused::close(&self.0, &job.tenant, connector).await?),
                None => Ok(()),
            },
            Some(_) => Ok(()),
        }
    }

    /// Ends `job` and enqueues `next` after `delay`, in one transaction.
    async fn replace(&self, job: &Job, next: Value, delay: u64) -> Result<(), kn_service::BoxError> {
        let mut tx = self.0.db().begin_tenant(&job.tenant, job.binding()).await?;
        job.complete(&mut tx).await?;
        let context = kn_jobs::NodeContext::system(tx.tenant(), "core.connectors.attempt");
        self.0
            .queue()
            .enqueue(
                &mut tx,
                &context,
                NewJob::new(ATTEMPT_KIND, next).after(std::time::Duration::from_secs(delay)),
            )
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn attempt(&self, job: &Job) -> Result<(), kn_service::BoxError> {
        let payload = &job.payload;
        let (Some(id), Some(connector), Some(operation_key)) = (
            text(payload, "requestId").and_then(|s| Uuid::parse_str(s).ok()),
            text(payload, "connector"),
            text(payload, "operation"),
        ) else {
            return Ok(());
        };
        let tenant = &job.tenant;
        let store = self.0.store_of(tenant).await;
        let Some(loaded) = self.0.load(tenant, connector).await? else {
            return Ok(());
        };
        let Some(operation) = loaded.operation(operation_key) else {
            return Ok(());
        };
        // QUEUED → SENDING; false: a cancel or another worker won.
        if !store.begin_attempt(id).await? {
            return Ok(());
        }
        let sender = match self.0.sender_of(tenant, &loaded) {
            Ok(sender) => sender,
            Err(failure) => {
                self.fail(&store, id, failure).await?;
                return Ok(());
            }
        };
        let deps = Deps {
            store: &store,
            sender: &sender,
            validate,
            settings: self.0.call_settings(tenant).await,
            unit,
        };
        let attempt = payload
            .get("attempt")
            .and_then(Value::as_u64)
            .and_then(|a| u32::try_from(a).ok())
            .unwrap_or(1);
        let kind = match text(payload, "callerKind") {
            Some("module") => CallerKind::Module,
            Some("system") => CallerKind::System,
            _ => CallerKind::Flow,
        };
        let input = payload.get("input").cloned().unwrap_or(Value::Null);
        let call = Call {
            connector: &loaded.connector,
            operation,
            caller: Caller {
                kind,
                id: text(payload, "caller").unwrap_or_default(),
            },
            system_callers: &[],
            input,
            idempotency_key: text(payload, "idempotencyKey").unwrap_or_default().to_owned(),
            correlation: None,
            asynchronous: true,
            timeout_ms: payload.get("timeoutMs").and_then(Value::as_u64),
            now: jiff::Timestamp::now().as_second(),
            secrets: &[],
        };
        let outcome = match core_connectors::call::execute(&deps, &call, id, attempt).await {
            Ok(outcome) => outcome,
            Err(error) => return Err(error.to_string().into()),
        };
        if outcome.status == Status::Queued {
            // A retry at the backoff, or a wait for a limit's window: the same job again.
            let mut next = payload.clone();
            next["attempt"] = json!(if outcome.failure.as_ref().is_some_and(|f| f.cause() == "limit") {
                attempt
            } else {
                attempt + 1
            });
            return self.replace(job, next, outcome.requeue_after.unwrap_or(1).max(1)).await;
        }
        self.0.follow_up(tenant, &loaded, operation, &outcome).await
    }

    async fn fail(
        &self,
        store: &super::store::TenantStore,
        id: Uuid,
        failure: Failure,
    ) -> Result<(), kn_service::BoxError> {
        use core_connectors::call::Store as _;
        store
            .finish(
                id,
                Status::Sending,
                Update {
                    status: Status::Failed,
                    http_status: None,
                    external_reference: None,
                    error: Some(failure),
                    response: json!({}),
                    response_bytes: 0,
                    duration_ms: 0,
                    output: None,
                    next_attempt_after: None,
                },
            )
            .await?;
        Ok(())
    }

    /// R18: a request that waited past `callbackTimeoutSeconds` is `EXPIRED`.
    async fn expire(&self, job: &Job) -> Result<(), kn_service::BoxError> {
        use core_connectors::call::Store as _;
        let Some(id) = text(&job.payload, "requestId").and_then(|s| Uuid::parse_str(s).ok()) else {
            return Ok(());
        };
        let store = self.0.store_of(&job.tenant).await;
        let Some((status, ..)) = store.peek(id).await? else {
            return Ok(());
        };
        if matches!(status, Status::Pending | Status::Unknown) {
            store
                .finish(
                    id,
                    status,
                    Update {
                        status: Status::Expired,
                        http_status: None,
                        external_reference: None,
                        error: None,
                        response: json!({}),
                        response_bytes: 0,
                        duration_ms: 0,
                        output: None,
                        next_attempt_after: None,
                    },
                )
                .await?;
        }
        Ok(())
    }

    /// R15: one poll of a `PENDING` request.
    async fn poll(&self, job: &Job) -> Result<(), kn_service::BoxError> {
        use core_connectors::call::{SendInput, Sender as _, Store as _};
        let payload = &job.payload;
        let (Some(id), Some(connector), Some(poll_key)) = (
            text(payload, "requestId").and_then(|s| Uuid::parse_str(s).ok()),
            text(payload, "connector"),
            text(payload, "pollOperation"),
        ) else {
            return Ok(());
        };
        let tenant = &job.tenant;
        let store = self.0.store_of(tenant).await;
        let Some((Status::Pending, Some(reference), _)) = store.peek(id).await? else {
            return Ok(());
        };
        let Some(loaded) = self.0.load(tenant, connector).await? else {
            return Ok(());
        };
        let (Some(poll_operation), Some(inbound)) = (loaded.operation(poll_key), loaded.connector.inbound.as_ref())
        else {
            return Ok(());
        };
        let every = payload.get("everySeconds").and_then(Value::as_u64).unwrap_or(60);
        let max = payload.get("maxSeconds").and_then(Value::as_u64).unwrap_or(86_400);
        let started = payload.get("startedAt").and_then(Value::as_i64).unwrap_or(0);
        let now = jiff::Timestamp::now().as_second();
        // A poll counts against the limits like a call (R15).
        let call_settings = self.0.call_settings(tenant).await;
        if let core_connectors::call::Admission::Wait(seconds) = store
            .admit(&loaded.connector.name, &loaded.connector.limits, now)
            .await?
        {
            return self.replace(job, payload.clone(), seconds.max(1)).await;
        }
        let sender = self.0.sender_of(tenant, &loaded).map_err(|f| f.cause().to_owned())?;
        let input = match loaded.connector.kind {
            Some(core_connectors::config::Kind::Api) => json!({"path": {"reference": reference}}),
            _ => json!({"reference": reference}),
        };
        let key = format!("poll-{id}-{now}");
        let answer = sender
            .send(&SendInput {
                connector: &loaded.connector.name,
                operation: poll_operation,
                input: &input,
                idempotency_key: &key,
                request_id: id,
                timeout: std::time::Duration::from_secs(call_settings.default_timeout),
            })
            .await;
        store.release(&loaded.connector.name).await?;
        if let Ok(answer) = answer {
            let matching = inbound.matching();
            let mut event = matching.read(&answer.body, answer.body.to_string().as_bytes());
            event.reference = Some(reference.clone());
            if let Decision::Apply(to) = core_connectors::inbound::decide(&event, Some(Status::Pending)) {
                let response = record::stored_side(
                    &answer.body,
                    &poll_operation.record.response,
                    &[],
                    call_settings.record_max_bytes,
                );
                store
                    .finish(
                        id,
                        Status::Pending,
                        Update {
                            status: to,
                            http_status: Some(answer.status),
                            external_reference: None,
                            error: (to == Status::Failed)
                                .then(|| Failure::new(ErrorName::Rejected, "vendor-reported-failure")),
                            response,
                            response_bytes: answer.bytes,
                            duration_ms: 0,
                            output: Some(answer.body),
                            next_attempt_after: None,
                        },
                    )
                    .await?;
                return Ok(());
            }
        }
        if i64::try_from(max).is_ok_and(|max| now.saturating_sub(started) >= max) {
            return self.expire(job).await;
        }
        self.replace(job, payload.clone(), every).await
    }

    /// R35: the double's callback, delivered to itself through R22-R23.
    async fn double_callback(&self, job: &Job) -> Result<(), kn_service::BoxError> {
        let payload = &job.payload;
        let (Some(id), Some(connector)) = (
            text(payload, "requestId").and_then(|s| Uuid::parse_str(s).ok()),
            text(payload, "connector"),
        ) else {
            return Ok(());
        };
        let tenant = &job.tenant;
        let store = self.0.store_of(tenant).await;
        let Some((_, Some(reference), _)) = store.peek(id).await? else {
            return Ok(());
        };
        let Some(loaded) = self.0.load(tenant, connector).await? else {
            return Ok(());
        };
        let Some(inbound) = loaded.connector.inbound.as_ref() else {
            return Ok(());
        };
        let mut body = payload.get("body").cloned().unwrap_or_else(|| json!({}));
        set_pointer(&mut body, &inbound.reference_path, Value::String(reference));
        if let (Some(pointer), Some(status)) = (inbound.status_path.as_deref(), text(payload, "status")) {
            set_pointer(&mut body, pointer, Value::String(status.to_owned()));
        }
        if let Some(pointer) = inbound.event_id_path.as_deref() {
            let delivery = text(payload, "deliveryId").map_or_else(|| format!("double-{id}"), str::to_owned);
            set_pointer(&mut body, pointer, Value::String(delivery));
        }
        let raw = body.to_string();
        self.0
            .receive(tenant, &loaded, "double", &body, raw.as_bytes())
            .await
            .map(|_| ())
            .map_err(Into::into)
    }
}

impl Handler for Attempts {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.run_task(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "connector attempt: a run failed");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        _tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // The request row keeps its state: `QUEUED` past its time shows in the log; the expiry
        // task ends a pending one. Nothing is lost silently (R15).
        Box::pin(async move {
            tracing::warn!(job = %job.id, why = ?why, "connector attempt: the queue gave up");
            Ok(())
        })
    }
}

/// The retention job type (R19): finished requests past `expiresAt` are deleted, dry-run until
/// the scheduled job's `armed` parameter is true.
pub const RETENTION_TYPE: &str = "core.connectors.retention";

/// The handler of [`RETENTION_TYPE`].
pub struct Retention {
    db: kn_db::Db,
}

impl Retention {
    /// The handler over the process's database.
    pub fn new(db: kn_db::Db) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self { db })
    }
}

impl core_jobs::run::TypeHandler for Retention {
    fn run<'a>(
        &'a self,
        run: core_jobs::run::TypeRun<'a>,
    ) -> BoxFuture<'a, Result<core_jobs::run::TypeOutput, core_jobs::run::TypeFailure>> {
        Box::pin(async move {
            let transient = |e: &dyn std::fmt::Display| {
                core_jobs::run::TypeFailure::Transient(format!("connectors retention: {e}"))
            };
            let armed = run.parameters.get("armed").and_then(Value::as_bool).unwrap_or(false);
            let mut tx = self
                .db
                .begin_tenant(run.tenant, kn_db::NodeBinding::root("kn-core:connectors/retention"))
                .await
                .map_err(|e| transient(&e))?;
            let count = sweep(&mut tx, armed).await.map_err(|e| transient(&e))?;
            tx.commit().await.map_err(|e| transient(&e))?;
            Ok(core_jobs::run::TypeOutput {
                output: json!({
                    "dryRun": !armed,
                    "cutoff": jiff::Timestamp::now().to_string(),
                    "matched": count,
                    "deleted": if armed { count } else { 0 },
                    "remaining": false,
                }),
                dry_run: Some(!armed),
            })
        })
    }
}

/// Counts or deletes the finished requests of one tenant past their expiry; never a non-terminal
/// row. `armed` false only counts (the dry run of spec p3/04).
pub async fn sweep(tx: &mut TenantTx<'_>, armed: bool) -> Result<u64, sqlx::Error> {
    if armed {
        let removed = sqlx::query(
            "DELETE FROM connector_request WHERE tenant_id = $1 AND expires_at < now() \
             AND status IN ('SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED')",
        )
        .bind(tx.tenant().as_uuid())
        .execute(tx.conn())
        .await?
        .rows_affected();
        Ok(removed)
    } else {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM connector_request WHERE tenant_id = $1 AND expires_at < now() \
             AND status IN ('SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED')",
        )
        .bind(tx.tenant().as_uuid())
        .fetch_one(tx.conn())
        .await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }
}

impl Loaded {
    /// Whether the connector is wired for polling.
    pub fn can_poll(&self) -> bool {
        self.connector.inbound.is_some()
    }
}
