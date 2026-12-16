//! The inbound decision (kn-dev spec p10/16 R22, R23): after the signature verified, one `TenantTx`
//! stores the event, matches it by external reference and finishes the request. An event for no
//! request is kept as an orphan; a redelivery of one event id changes nothing.

use std::collections::BTreeMap;

use core_connectors::inbound::{Decision, Matching};
use core_connectors::record;
use core_connectors::status::Status;
use core_outbox::{Emitter, Event};
use kn_db::{Db, NodeBinding, TenantScope};
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, Subject};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{REQUEST_COMPLETED, REQUEST_UPDATED};

/// What the delivery did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The event id was seen before: nothing changed (R22).
    Duplicate,
    /// No request has the reference: stored as an orphan (R23).
    Orphan,
    /// The request was terminal: stored, nothing changed (R18).
    Ignored(Uuid),
    /// A progress notice or an unmapped status: stored, nothing changed.
    NoChange(Uuid),
    /// The request moved.
    Applied(Uuid, Status),
}

impl Outcome {
    /// The `kn_connector_inbound_total` outcome label (R41).
    pub fn label(self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::Orphan => "orphan",
            Self::Ignored(_) => "ignored",
            Self::NoChange(_) | Self::Applied(..) => "matched",
        }
    }
}

/// One verified message.
#[derive(Debug)]
pub struct Delivery<'a> {
    /// The connector's name.
    pub connector: &'a str,
    /// Its pointers and status map.
    pub matching: &'a Matching,
    /// `vendor`, `double` or `module`.
    pub source: &'static str,
    /// The parsed body.
    pub body: &'a Value,
    /// The raw bytes (the SHA-256 fallback for the delivery id).
    pub raw: &'a [u8],
    /// Each operation's response allowlist, by operation key (R17).
    pub response_pointers: &'a BTreeMap<String, Vec<String>>,
    /// Every secret of the connector, for the stored text.
    pub secrets: &'a [String],
    /// `connectors.record.max-bytes`.
    pub max_bytes: usize,
    /// `connectors.events.max-orphans`.
    pub max_orphans: i64,
}

fn failed(error: impl std::fmt::Display) -> core_connectors::call::StoreError {
    tracing::warn!(error = %error, "a connector event could not be stored");
    core_connectors::call::StoreError("the event store failed".into())
}

/// R22, R23. The caller verified the signature (or is the platform); this binds the tenant's root
/// under the labelled `connector-inbound` site (R39).
pub async fn receive(
    db: &Db,
    tenant: &TenantScope,
    emitter: &Emitter,
    queue: &kn_jobs::JobQueue,
    delivery: &Delivery<'_>,
) -> Result<Outcome, core_connectors::call::StoreError> {
    let event = delivery.matching.read(delivery.body, delivery.raw);
    let mut tx = db
        .begin_tenant(tenant, NodeBinding::root("kn-core:connectors/inbound"))
        .await
        .map_err(failed)?;
    let tenant_id = tx.tenant().as_uuid();
    // The request with this reference: a non-terminal one first.
    let request: Option<(Uuid, String, String)> = match &event.reference {
        Some(reference) => sqlx::query_as(
            "SELECT id, status, operation FROM connector_request \
             WHERE tenant_id = $1 AND connector = $2 AND external_reference = $3 \
             ORDER BY (status IN ('SUCCEEDED', 'FAILED', 'EXPIRED', 'CANCELLED')), created_at DESC LIMIT 1 FOR UPDATE",
        )
        .bind(tenant_id)
        .bind(delivery.connector)
        .bind(reference)
        .fetch_optional(tx.conn())
        .await
        .map_err(failed)?,
        None => None,
    };
    let status = request.as_ref().and_then(|(_, status, _)| Status::parse(status));
    let decision = core_connectors::inbound::decide(&event, status);
    let operation = request.as_ref().map(|(_, _, op)| op.as_str());
    let pointers: &[String] = operation
        .and_then(|op| delivery.response_pointers.get(op))
        .map_or(&[], Vec::as_slice);
    let redacted = record::stored_side(delivery.body, pointers, delivery.secrets, delivery.max_bytes);
    let request_id = request.as_ref().map(|(id, _, _)| *id);
    let ignored = matches!(decision, Decision::Ignored);
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO connector_event (id, tenant_id, connector, event_id, reference, status_raw, matched, ignored, \
         request_id, source, redacted, received_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now(), now()) \
         ON CONFLICT (tenant_id, connector, event_id) DO NOTHING RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(tenant_id)
    .bind(delivery.connector)
    .bind(&event.event_id)
    .bind(event.reference.as_deref())
    .bind(event.status_raw.as_deref())
    .bind(request_id.is_some())
    .bind(ignored)
    .bind(request_id)
    .bind(delivery.source)
    .bind(&redacted)
    .fetch_optional(tx.conn())
    .await
    .map_err(failed)?;
    if inserted.is_none() {
        // A redelivery changes nothing (R22).
        return Ok(Outcome::Duplicate);
    }
    let outcome = match (decision, request_id) {
        (Decision::Orphan, _) | (_, None) => {
            // Bounded: the oldest orphans of the connector are dropped (R23).
            sqlx::query(
                "DELETE FROM connector_event WHERE tenant_id = $1 AND id IN (SELECT id FROM connector_event \
                 WHERE tenant_id = $1 AND connector = $2 AND NOT matched ORDER BY received_at DESC, id DESC OFFSET $3)",
            )
            .bind(tenant_id)
            .bind(delivery.connector)
            .bind(delivery.max_orphans)
            .execute(tx.conn())
            .await
            .map_err(failed)?;
            Outcome::Orphan
        }
        (Decision::Ignored, Some(id)) => Outcome::Ignored(id),
        (Decision::NoChange, Some(id)) => Outcome::NoChange(id),
        (Decision::Apply(to), Some(id)) => {
            let from = status.map_or("PENDING", Status::as_str);
            let moved = sqlx::query(
                "UPDATE connector_request SET status = $4, response = $5, completed_at = now(), updated_at = now() \
                 WHERE tenant_id = $1 AND id = $2 AND status = $3",
            )
            .bind(tenant_id)
            .bind(id)
            .bind(from)
            .bind(to.as_str())
            .bind(&redacted)
            .execute(tx.conn())
            .await
            .map_err(failed)?
            .rows_affected()
                == 1;
            if moved {
                let mut pending = Vec::new();
                for event_type in [REQUEST_UPDATED, REQUEST_COMPLETED] {
                    let kind = event_type.rsplit('.').next().unwrap_or("updated");
                    let event = Event {
                        subject: Subject::new(format!("kelta.event.{}.connector-request.{kind}", tx.tenant()))
                            .map_err(failed)?,
                        key: PartitionKey::new([
                            tx.tenant().to_string(),
                            delivery.connector.to_owned(),
                            id.to_string(),
                        ]),
                        event_type,
                        org_node: None,
                        payload: json!({
                            "requestId": id, "connector": delivery.connector,
                            "operation": operation, "status": to.as_str(), "error": Value::Null,
                        }),
                    };
                    pending.push(
                        emitter
                            .emit(&mut tx, &EventContext::default(), event)
                            .await
                            .map_err(failed)?,
                    );
                }
                // R26: the run that waits for this request gets its result in the same transaction.
                if to.is_terminal() {
                    super::flow_tool::deliver(&mut tx, queue, id).await?;
                }
                emitter.outbox().commit(tx, pending).await.map_err(failed)?;
                return Ok(Outcome::Applied(id, to));
            }
            Outcome::Ignored(id)
        }
    };
    tx.commit().await.map_err(failed)?;
    Ok(outcome)
}
