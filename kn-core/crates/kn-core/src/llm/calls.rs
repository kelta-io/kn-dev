//! The `llm-calls` rows (kn-dev spec p10/12 R15, R17): the only writer of the collection, as
//! `PlatformWriter::LLM_CALLS` through the pipeline. A call's row is committed `STARTED` in its own
//! transaction before the provider is asked, then settled, so a crash leaves the attempt visible.

use core_api::RecordsState;
use core_authz::RecordGate;
use core_metadata::store::{Record, Tx};
use core_metadata::{PlatformWriter, Request, WriteError};
use kn_db::{Db, NodeBinding, TenantScope};
use kn_outbox::Outbox;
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
    records: RecordsState<RecordGate>,
    outbox: Outbox,
}

/// What identifies a call row: the run, the step and the prompt.
#[derive(Clone, Debug)]
pub struct Identity {
    /// The run.
    pub run: Uuid,
    /// The run's flow.
    pub flow: Option<Uuid>,
    /// The acting user.
    pub actor: Option<Uuid>,
    /// The step's call id, the correlation of every row of one visit.
    pub call_id: Uuid,
}

fn write_failed(error: WriteError) -> String {
    format!("an llm call row could not be written: {error}")
}

impl Calls {
    /// The writer over the record pipeline.
    pub fn new(db: Db, records: RecordsState<RecordGate>, outbox: Outbox) -> Self {
        Self { db, records, outbox }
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
        body.insert("run".into(), json!(who.run));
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
        let collection = self.collection(LLM_CALLS).await?;
        let mut body: Record = facts;
        body.insert("finishedAt".into(), json!(jiff::Timestamp::now().to_string()));
        let mut tx = self.db.begin_tenant(tenant, binding).await.map_err(|e| e.to_string())?;
        let correlation = who.call_id.to_string();
        let request = Request::platform(PlatformWriter::LLM_CALLS, Some(&correlation), None);
        let written = self
            .records
            .engine()
            .pipeline()
            .update(&mut Tx::Tenant(&mut tx), &request, &collection, id, body)
            .await
            .map_err(write_failed)?;
        self.outbox
            .commit(tx, written.pending)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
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
