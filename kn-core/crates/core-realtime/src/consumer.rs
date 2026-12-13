//! What the record-event consumer reads from a `KELTA_RECORDS` message (spec p1/05 → Record
//! events; kn-protocol `record-changed.v1`): the subject's tenant and collection first (a message
//! nobody subscribes to is dropped before its payload is decoded), then the payload.

use core_query::eval::Image;
use kn_db::TenantId;
use serde::Deserialize;
use uuid::Uuid;

use crate::check::Change;

/// The record subjects: `kelta.record.changed.<tenantId>.<collection>`.
pub(crate) const RECORD_SUBJECTS: &str = "kelta.record.changed.>";

/// The principal invalidations: `kn.inval.principal.<userId>` (spec p1/06 C16).
pub(crate) const PRINCIPAL_SUBJECTS: &str = "kn.inval.principal.>";

/// The node invalidations: `kn.inval.org-node.<nodeId>` (kn-dev spec p9/02 C7, R32).
pub(crate) const ORG_NODE_SUBJECTS: &str = "kn.inval.org-node.>";

/// Whether `subject` is a node invalidation.
pub(crate) fn is_org_node_subject(subject: &str) -> bool {
    subject
        .strip_prefix("kn.inval.org-node.")
        .is_some_and(|node| Uuid::try_parse(node).is_ok())
}

/// The tenant and collection of a record subject.
pub(crate) fn record_subject(subject: &str) -> Option<(TenantId, &str)> {
    let rest = subject.strip_prefix("kelta.record.changed.")?;
    let (tenant, collection) = rest.split_once('.')?;
    if collection.is_empty() {
        return None;
    }
    Some((TenantId::parse(tenant).ok()?, collection))
}

/// The user of a principal invalidation subject.
pub(crate) fn principal_subject(subject: &str) -> Option<Uuid> {
    Uuid::try_parse(subject.strip_prefix("kn.inval.principal.")?).ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    timestamp: String,
    payload: Payload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    collection_name: String,
    record_id: String,
    change_type: String,
    #[serde(default)]
    data: Option<Image>,
    #[serde(default)]
    previous_data: Option<Image>,
    #[serde(default)]
    payload_omitted: bool,
    #[serde(default)]
    changed_fields: Vec<String>,
}

/// One record event, as the check needs it.
#[derive(Debug)]
pub(crate) struct RecordEvent {
    /// When the write committed.
    pub(crate) timestamp: jiff::Timestamp,
    /// The collection.
    pub(crate) collection: String,
    /// The record.
    pub(crate) record_id: String,
    /// What happened.
    pub(crate) change: Change,
    /// `data`; `None` in a slim event.
    pub(crate) data: Option<Image>,
    /// `previousData`; `None` in a slim event and when not an update.
    pub(crate) previous: Option<Image>,
    /// `changedFields`, present in a slim event too (spec p2/24 §5.5).
    pub(crate) changed: Vec<String>,
}

/// Decodes a record event; `None` (logged) when it is not one.
pub(crate) fn decode(payload: &[u8]) -> Option<RecordEvent> {
    let envelope: Envelope = match serde_json::from_slice(payload) {
        Ok(envelope) => envelope,
        Err(error) => {
            tracing::warn!(%error, "realtime: a record event that does not decode is skipped");
            return None;
        }
    };
    let Payload {
        collection_name,
        record_id,
        change_type,
        data,
        previous_data,
        payload_omitted,
        changed_fields: changed,
    } = envelope.payload;
    let change = Change::parse(&change_type)?;
    let (data, previous) = if payload_omitted {
        (None, None)
    } else {
        (data, previous_data)
    };
    Some(RecordEvent {
        timestamp: envelope.timestamp.parse().unwrap_or_else(|_| jiff::Timestamp::now()),
        collection: collection_name,
        record_id,
        change,
        data,
        previous,
        changed,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn subjects_name_tenant_collection_and_user() {
        let tenant = TenantId::generate();
        let subject = format!("kelta.record.changed.{tenant}.orders");
        let (t, c) = record_subject(&subject).unwrap();
        assert_eq!((t, c), (tenant, "orders"));
        assert!(record_subject("kelta.record.changed.nope.orders").is_none());
        assert!(record_subject(&format!("kelta.record.changed.{tenant}")).is_none());
        let user = Uuid::now_v7();
        assert_eq!(principal_subject(&format!("kn.inval.principal.{user}")), Some(user));
        assert_eq!(principal_subject("kn.inval.principal.x"), None);
        assert!(is_org_node_subject(&format!("kn.inval.org-node.{user}")));
        assert!(!is_org_node_subject("kn.inval.org-node.x"));
    }

    #[test]
    fn a_slim_event_has_no_images() {
        let event = json!({
            "eventId": Uuid::now_v7(), "eventType": "record.updated", "tenantId": Uuid::now_v7(),
            "timestamp": "2026-11-02T10:15:30.123456Z",
            "payload": {"collectionName": "orders", "recordId": "r1", "changeType": "UPDATED",
                        "changedFields": [], "containsMaskedFields": false, "ownerScoped": false,
                        "payloadOmitted": true}
        });
        let decoded = decode(event.to_string().as_bytes()).unwrap();
        assert_eq!(decoded.change, Change::Updated);
        assert!(decoded.data.is_none() && decoded.previous.is_none());
        let full = json!({
            "timestamp": "2026-11-02T10:15:30Z",
            "payload": {"collectionName": "orders", "recordId": "r1", "changeType": "CREATED",
                        "data": {"id": "r1"}, "previousData": null}
        });
        let decoded = decode(full.to_string().as_bytes()).unwrap();
        assert!(decoded.data.is_some() && decoded.previous.is_none());
    }
}
