//! The hooks of `flow-signals` (spec p3/08 C8–C14), bound by [`crate::hooks::bind`]:
//!
//! - access: a client only creates a signal; the platform deletes them with their run (C13).
//! - defaults: a send is checked under its root run's lock, in this order: the run exists
//!   (`400 reference` at `/data/relationships/run`), the payload's size (`400 maxBytes`) and its
//!   declaration's `payloadSchema` (`400` at `/data/attributes/payload/…`), the name declared by
//!   the run's pinned version (`422 FLOW_SIGNAL_UNDECLARED`), a root run (`422
//!   FLOW_RUN_NOT_ROOT`), a run not final (`409 FLOW_RUN_FINAL`). Then the wait of the run tree
//!   that started waiting first for its name and key takes it (`DELIVERED`, C9); without one it is
//!   `PENDING`, unless the run already holds `flows.signal.max-pending-per-run` (`409
//!   FLOW_SIGNAL_BUFFER_FULL`). A refused signal writes nothing.
//! - effect: a delivered signal marks its wait and enqueues the wait's resume job in the same
//!   transaction, so no other signal and no timeout ends that wait (C9, C11).

use std::sync::Arc;

use core_metadata::hooks::{
    Access, AccessHook, DefaultsHook, EffectHook, HookContext, HooksBuilder, StoredRead, Trigger,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::TenantTx;
use kn_jobs::{JobQueue, NewJob};
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::store::{self, Run};
use crate::{
    FLOW_RUN_FINAL, FLOW_RUN_NOT_ROOT, FLOW_RUNS, FLOW_SIGNAL_BUFFER_FULL, FLOW_SIGNALS, MAX_PENDING_SIGNALS_KEY,
    MAX_SIGNAL_PAYLOAD_KEY, STEP_KIND,
};

/// `flows.signal.max-payload-bytes`' seeded default.
const DEFAULT_MAX_PAYLOAD: u64 = 65_536;
/// `flows.signal.max-pending-per-run`'s seeded default.
const DEFAULT_MAX_PENDING: u64 = 100;

/// Binds the `flow-signals` hooks on `builder`.
pub(crate) fn bind(builder: HooksBuilder, settings: &Settings, queue: JobQueue) -> HooksBuilder {
    builder
        .access(FLOW_SIGNALS, "signal-writes", Arc::new(SignalWrites))
        .defaults(
            FLOW_SIGNALS,
            "send",
            Arc::new(SendSignal {
                settings: settings.clone(),
            }),
        )
        .effect(FLOW_SIGNALS, "deliver", Arc::new(Deliver { queue }))
}

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::parse_str(id).ok())
}

fn tenant_tx<'t, 'db>(tx: &'t mut Tx<'_, 'db>) -> Result<&'t mut TenantTx<'db>, WriteError> {
    match tx {
        Tx::Tenant(t) => Ok(t),
        _ => Err(WriteError::Internal(
            "flow signals are written in a tenant transaction".into(),
        )),
    }
}

fn internal(what: &str) -> impl Fn(sqlx::Error) -> WriteError + '_ {
    move |e| WriteError::Internal(format!("{what}: {e}"))
}

/// A `422` with `code` at `field`, as a definition's refusal is (spec p3/02 D3).
fn refusal(field: &str, code: &str, message: &str) -> WriteError {
    WriteError::View {
        status: 422,
        errors: vec![FieldError::new(field, code, message)],
    }
}

/// The run `id` after its tree's root, both locked, `None` when the caller cannot see it.
async fn lock_run(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Run>, WriteError> {
    let Some(root) = store::root_of(tx, id).await.map_err(internal("run"))? else {
        return Ok(None);
    };
    if root != id {
        store::lock(tx, root).await.map_err(internal("run"))?;
    }
    store::lock(tx, id).await.map_err(internal("run"))
}

struct SignalWrites;

impl AccessHook for SignalWrites {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        access: Access,
        _stored: Option<&'a Record>,
        _body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            match (access, context.actor) {
                (Access::Create, _) | (_, Actor::Platform(_)) => Ok(()),
                _ => Err(WriteError::ReadOnly(FLOW_SIGNALS.to_owned())),
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

struct SendSignal {
    settings: Settings,
}

impl SendSignal {
    async fn send(
        &self,
        context: HookContext<'_>,
        tx: &mut TenantTx<'_>,
        record: &mut Record,
    ) -> Result<(), WriteError> {
        let Some(run_id) = id_of(record, "run") else {
            return Err(WriteError::Validation(vec![FieldError::new(
                "run",
                "required",
                "a signal names its run",
            )]));
        };
        let Some(run) = lock_run(tx, run_id).await? else {
            return Err(WriteError::Validation(vec![FieldError::new(
                "run",
                "reference",
                "no flow run has that id",
            )]));
        };
        let view = self
            .settings
            .tenant(tx.tenant())
            .await
            .unwrap_or_else(|_| self.settings.platform());
        let payload = record.get("payload").cloned().unwrap_or(Value::Null);
        let limit = view.u64_or(MAX_SIGNAL_PAYLOAD_KEY, DEFAULT_MAX_PAYLOAD);
        let bytes = serde_json::to_string(&payload).map_or(u64::MAX, |text| text.len() as u64);
        if bytes > limit {
            return Err(WriteError::Validation(vec![FieldError::new(
                "payload",
                "maxBytes",
                format!("the payload is {bytes} bytes; flows.signal.max-payload-bytes is {limit}"),
            )]));
        }
        let name = text(record, "name").unwrap_or_default().to_owned();
        let declaration = match run.flow_id {
            Some(flow) => store::version(tx, flow, run.flow_version)
                .await
                .map_err(internal("flow version"))?
                .and_then(|snapshot| snapshot.get("signals")?.get(&name).cloned()),
            None => None,
        };
        if let Some(schema) = declaration
            .as_ref()
            .and_then(|d| d.get("payloadSchema"))
            .filter(|s| !s.is_null())
        {
            let errors: Vec<FieldError> = core_jobs::catalog::parameter_violations(schema, &payload)
                .into_iter()
                .map(|v| FieldError::new(&format!("payload{}", v.path), v.code, v.message))
                .collect();
            if !errors.is_empty() {
                return Err(WriteError::Validation(errors));
            }
        }
        if declaration.is_none() {
            return Err(refusal(
                "name",
                core_flows::FLOW_SIGNAL_UNDECLARED,
                "the run's flow version declares no signal of that name",
            ));
        }
        if run.parent_run_id.is_some() {
            return Err(refusal(
                "run",
                FLOW_RUN_NOT_ROOT,
                "another run started this run; send the signal to its root run",
            ));
        }
        if run.is_final() {
            return Err(WriteError::Conflict {
                code: FLOW_RUN_FINAL,
                detail: "the run has ended; it takes no signal".into(),
                meta: Map::new(),
            });
        }
        let key = text(record, "key").map(str::to_owned);
        match store::waiting_for(tx, run.id, &name, key.as_deref())
            .await
            .map_err(internal("waiting run"))?
        {
            Some(waiter) => {
                record.insert("status".into(), json!("DELIVERED"));
                record.insert(
                    "deliveredTo".into(),
                    waiter.step_id.map_or(Value::Null, |s| json!(s.to_string())),
                );
                record.insert("deliveredAt".into(), json!(Timestamp::now().to_string()));
            }
            None => {
                let held = store::pending_signals(tx, run.id).await.map_err(internal("signals"))?;
                let limit = view.u64_or(MAX_PENDING_SIGNALS_KEY, DEFAULT_MAX_PENDING);
                if u64::try_from(held).unwrap_or(u64::MAX) >= limit {
                    let mut meta = Map::new();
                    meta.insert("limit".into(), json!(limit));
                    meta.insert("setting".into(), json!(MAX_PENDING_SIGNALS_KEY));
                    return Err(WriteError::Conflict {
                        code: FLOW_SIGNAL_BUFFER_FULL,
                        detail: format!("the run holds {held} signals no wait has taken"),
                        meta,
                    });
                }
                record.insert("status".into(), json!("PENDING"));
            }
        }
        record.insert("payload".into(), payload);
        // Kn-dev spec p9/06 R9, R19: a signal sits at its run's node, which the sender's binding
        // reaches (the run was read under it).
        record.insert("orgNode".into(), json!(run.org_node_id.to_string()));
        if let Actor::User { user_id, .. } = context.actor {
            record.insert("sentBy".into(), json!(user_id.to_string()));
        }
        Ok(())
    }
}

impl DefaultsHook for SendSignal {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let tx = tenant_tx(tx)?;
            self.send(context, tx, record).await
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A send reads its run, the run's flow version and the run tree's waits and signals.
        let mut reads = StoredRead::each(
            &Trigger::AnyCreate,
            FLOW_RUNS,
            &["status", "parentRun", "flow", "flowVersion", "waiting"],
        );
        reads.extend(StoredRead::each(
            &Trigger::AnyCreate,
            FLOW_SIGNALS,
            &["run", "name", "key", "status"],
        ));
        reads
    }
}

struct Deliver {
    queue: JobQueue,
}

impl Deliver {
    async fn deliver(&self, tx: &mut TenantTx<'_>, stored: &Record) -> Result<(), WriteError> {
        let (Some(signal), Some(root), Some(step)) =
            (id_of(stored, "id"), id_of(stored, "run"), id_of(stored, "deliveredTo"))
        else {
            return Ok(());
        };
        let name = text(stored, "name").unwrap_or_default();
        // The send holds the root's lock: the wait it chose is still the first.
        let Some(waiter) = store::waiting_for(tx, root, name, text(stored, "key"))
            .await
            .map_err(internal("waiting run"))?
            .filter(|w| w.step_id == Some(step))
        else {
            return Err(WriteError::Internal(
                "the signal's wait moved on under the run's lock".into(),
            ));
        };
        let Some(wait) = waiter.awaiting.as_ref().and_then(|a| a.get("id")).cloned() else {
            return Err(WriteError::Internal("a waiting run without its wait".into()));
        };
        store::mark_delivered(tx, waiter.id, signal)
            .await
            .map_err(internal("waiting run"))?;
        let payload = json!({"runId": waiter.id, "wait": wait, "signal": signal});
        crate::engine::enqueue_for(&self.queue, tx, &waiter, NewJob::new(STEP_KIND, payload))
            .await
            .map_err(|e| WriteError::Internal(format!("resume the waiting run: {e}")))?;
        Ok(())
    }
}

impl EffectHook for Deliver {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if previous.is_none() && text(stored, "status") == Some("DELIVERED") {
                let tx = tenant_tx(tx)?;
                self.deliver(tx, stored).await?;
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

/// Delivers `payload` as the signal `name` with `key` to the run tree of `run` (kn-dev spec p10/16
/// R26, p3/08 C9) as the platform: no flow declares it. The first wait of the tree for that name
/// and key takes it and its resume job is enqueued; with none the signal is held `PENDING` for a
/// wait that starts later (the task parks after its call). A tree that ended takes nothing.
///
/// # Errors
/// The statements', or the queue's.
pub async fn deliver(
    tx: &mut TenantTx<'_>,
    queue: &JobQueue,
    run: Uuid,
    name: &str,
    key: &str,
    payload: &Value,
) -> Result<bool, WriteError> {
    let Some(root) = store::root_of(tx, run).await.map_err(internal("run"))? else {
        return Ok(false);
    };
    let Some(root_run) = store::lock(tx, root).await.map_err(internal("run"))? else {
        return Ok(false);
    };
    if root_run.is_final() {
        return Ok(false);
    }
    let waiter = store::waiting_for(tx, root, name, Some(key))
        .await
        .map_err(internal("waiting run"))?;
    let signal = Uuid::now_v7();
    let (status, step) = match &waiter {
        Some(w) => ("DELIVERED", w.step_id),
        None => ("PENDING", None),
    };
    sqlx::query(
        "INSERT INTO flow_signal (id, tenant_id, run_id, name, key, payload, status, delivered_to_id, delivered_at, \
                org_node_id, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CASE WHEN $7 = 'DELIVERED' THEN now() END, $9, now())",
    )
    .bind(signal)
    .bind(tx.tenant().as_uuid())
    .bind(root)
    .bind(name)
    .bind(key)
    .bind(payload)
    .bind(status)
    .bind(step)
    .bind(root_run.org_node_id)
    .execute(tx.conn())
    .await
    .map_err(internal("signal"))?;
    if let Some(waiter) = waiter {
        let Some(wait) = waiter.awaiting.as_ref().and_then(|a| a.get("id")).cloned() else {
            return Err(WriteError::Internal("a waiting run without its wait".into()));
        };
        store::mark_delivered(tx, waiter.id, signal)
            .await
            .map_err(internal("waiting run"))?;
        let payload = json!({"runId": waiter.id, "wait": wait, "signal": signal});
        crate::engine::enqueue_for(queue, tx, &waiter, NewJob::new(STEP_KIND, payload))
            .await
            .map_err(|e| WriteError::Internal(format!("resume the waiting run: {e}")))?;
    }
    Ok(true)
}
