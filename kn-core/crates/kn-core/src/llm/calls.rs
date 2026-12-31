//! The `llm-calls` rows (kn-dev spec p10/12 R15, R17): the only writer of the collection, as
//! `PlatformWriter::LLM_CALLS` through the pipeline. A call's row is committed `STARTED` in its own
//! transaction before the provider is asked, then settled, so a crash leaves the attempt visible.

use core_api::RecordsState;
use core_authz::RecordGate;
use core_metadata::store::{Record, Tx};
use core_metadata::{PlatformWriter, Request, WriteError};
use kn_db::{Db, NodeBinding, TenantScope, TenantTx};
use kn_outbox::{Outbox, PendingReceipt};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The collection.
pub const LLM_CALLS: &str = "llm-calls";
/// The recordings collection.
pub const LLM_RECORDINGS: &str = "llm-recordings";

/// Writes call rows and recordings.
#[derive(Clone)]
pub struct Calls {
    db: Db,
    pub(super) records: RecordsState<RecordGate>,
    pub(super) outbox: Outbox,
    emitter: core_outbox::Emitter,
}

/// What identifies a call row: who asked, and for a flow's step its run.
#[derive(Clone, Debug)]
pub struct Identity {
    /// The run, for a flow's step.
    pub run: Option<Uuid>,
    /// The run's flow.
    pub flow: Option<Uuid>,
    /// The acting user.
    pub actor: Option<Uuid>,
    /// The step's call id, or the report job's subject: the correlation of every row of one visit.
    pub call_id: Uuid,
}

fn write_failed(error: WriteError) -> String {
    format!("an llm call row could not be written: {error}")
}

impl Calls {
    /// The writer over the record pipeline.
    pub fn new(db: Db, records: RecordsState<RecordGate>, outbox: Outbox, emitter: core_outbox::Emitter) -> Self {
        Self {
            db,
            records,
            outbox,
            emitter,
        }
    }

    async fn collection(&self, name: &str) -> Result<core_model::Collection, String> {
        self.records
            .engine()
            .pipeline()
            .registry()
            .get(name)
            .cloned()
            .ok_or_else(|| format!("{name} is not in the registry"))
    }

    /// Commits a `STARTED` row for attempt `attempt` and answers its id (R15).
    pub async fn started(
        &self,
        tenant: &TenantScope,
        binding: NodeBinding,
        who: &Identity,
        attempt: i32,
        facts: Map<String, Value>,
    ) -> Result<Uuid, String> {
        let collection = self.collection(LLM_CALLS).await?;
        let mut body: Record = facts;
        body.insert("status".into(), json!("STARTED"));
        body.insert("attempt".into(), json!(attempt));
        body.insert("queuedAt".into(), json!(jiff::Timestamp::now().to_string()));
        if let Some(run) = who.run {
            body.insert("run".into(), json!(run));
        }
        if let Some(flow) = who.flow {
            body.insert("flow".into(), json!(flow));
        }
        if let Some(actor) = who.actor {
            body.insert("actor".into(), json!(actor));
        }
        let mut tx = self.db.begin_tenant(tenant, binding).await.map_err(|e| e.to_string())?;
        let correlation = who.call_id.to_string();
        let request = Request::platform(PlatformWriter::LLM_CALLS, Some(&correlation), None);
        let written = self
            .records
            .engine()
            .pipeline()
            .create(&mut Tx::Tenant(&mut tx), &request, &collection, body)
            .await
            .map_err(write_failed)?;
        let id = written
            .record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| "the call row has no id".to_owned())?;
        self.outbox
            .commit(tx, written.pending)
            .await
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// Settles row `id` with its final facts (`status` among them) in its own transaction.
    pub async fn settle(
        &self,
        tenant: &TenantScope,
        binding: NodeBinding,
        who: &Identity,
        id: Uuid,
        facts: Map<String, Value>,
    ) -> Result<(), String> {
        let mut tx = self.db.begin_tenant(tenant, binding).await.map_err(|e| e.to_string())?;
        let pending = self.settle_in(&mut tx, who, id, facts).await?;
        self.outbox.commit(tx, pending).await.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) async fn settle_in(
        &self,
        tx: &mut TenantTx<'_>,
        who: &Identity,
        id: Uuid,
        facts: Map<String, Value>,
    ) -> Result<Vec<PendingReceipt>, String> {
        let collection = self.collection(LLM_CALLS).await?;
        let mut body: Record = facts;
        body.insert("finishedAt".into(), json!(jiff::Timestamp::now().to_string()));
        let correlation = who.call_id.to_string();
        let request = Request::platform(PlatformWriter::LLM_CALLS, Some(&correlation), None);
        let written = self
            .records
            .engine()
            .pipeline()
            .update(&mut Tx::Tenant(tx), &request, &collection, id, body)
            .await
            .map_err(write_failed)?;
        let mut pending = written.pending;
        // R21: the audit event of a finished call, in the settling transaction.
        if let Some(status) = written.record.get("status").and_then(Value::as_str)
            && !matches!(status, "STARTED" | "PENDING_REVIEW")
            && let Some(queue) = self.emitter.audit()
        {
            let mut details = Map::new();
            for key in [
                "purpose",
                "model",
                "promptName",
                "promptVersion",
                "status",
                "inputTokens",
                "outputTokens",
                "cost",
                "currency",
                "replayed",
                "errorName",
            ] {
                if let Some(v) = written.record.get(key).filter(|v| !v.is_null()) {
                    details.insert(key.to_owned(), v.clone());
                }
            }
            details.entry("model").or_insert_with(|| json!(""));
            let actor = match who.actor {
                Some(user) => core_metadata::Actor::User {
                    tenant_id: tx.tenant(),
                    user_id: user,
                    via: None,
                    credential: None,
                },
                None => *request.actor,
            };
            let event = core_metadata::audit::builder("llm.call", &actor, Some(&correlation), None)
                .target(Some(kn_audit::Target::new("llm-call", id.to_string(), None)))
                .details(&Value::Object(details))
                .build()
                .map_err(|e| e.to_string())?;
            pending.push(kn_audit::enqueue(queue, tx, event).await.map_err(|e| e.to_string())?);
        }
        Ok(pending)
    }

    /// Stores a recording (R31) in record mode, unless one of that hash exists.
    pub async fn record(
        &self,
        tenant: &TenantScope,
        binding: NodeBinding,
        who: &Identity,
        body: Record,
    ) -> Result<(), String> {
        let collection = self.collection(LLM_RECORDINGS).await?;
        let mut tx = self.db.begin_tenant(tenant, binding).await.map_err(|e| e.to_string())?;
        let correlation = who.call_id.to_string();
        let request = Request::platform(PlatformWriter::LLM_CALLS, Some(&correlation), None);
        let written = self
            .records
            .engine()
            .pipeline()
            .create(&mut Tx::Tenant(&mut tx), &request, &collection, body)
            .await
            .map_err(write_failed)?;
        self.outbox
            .commit(tx, written.pending)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
