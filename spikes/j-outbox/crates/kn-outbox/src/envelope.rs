//! The reference's event envelope, byte-for-byte in field names and order: `PlatformEvent<T>`
//! (`runtime-events/.../PlatformEvent.java`) carrying a `RecordChangedPayload`, serialized the
//! way Jackson 3 does it (camelCase, nulls written, `payloadOmitted` only when true, `Instant`
//! as an ISO-8601 string).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The reference header that carries the tenant (`NatsEventPublisher.TENANT_ID_HEADER`).
pub const TENANT_ID_HEADER: &str = "X-Tenant-Id";

/// New in Kelta Next: the outbox `seq`, monotonic per aggregate (see `RESULT.md`, ordering).
/// Consumers that must apply events in order compare it per record and drop stale ones.
pub const OUTBOX_SEQ_HEADER: &str = "Kelta-Outbox-Seq";

/// The reference's default room under the server's `max_payload` (`PAYLOAD_HEADROOM_BYTES`).
pub const PAYLOAD_HEADROOM_BYTES: usize = 64 * 1024;

/// NATS server default `max_payload`.
pub const DEFAULT_SERVER_MAX_PAYLOAD: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChangeType {
    Created,
    Updated,
    Deleted,
}

impl ChangeType {
    /// The reference's `eventType` strings (`DefaultQueryEngine`).
    pub fn event_type(self) -> &'static str {
        match self {
            Self::Created => "record.created",
            Self::Updated => "record.updated",
            Self::Deleted => "record.deleted",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformEvent<T> {
    pub event_id: String,
    pub event_type: String,
    pub tenant_id: Option<String>,
    pub correlation_id: Option<String>,
    pub user_id: Option<String>,
    pub timestamp: String,
    pub payload: T,
}

/// `RecordChangedPayload`, full form.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordChangedPayload {
    pub collection_name: String,
    pub record_id: String,
    pub change_type: ChangeType,
    pub data: Option<Map<String, Value>>,
    pub previous_data: Option<Map<String, Value>>,
    pub changed_fields: Vec<String>,
    pub contains_masked_fields: bool,
    pub owner_scoped: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub payload_omitted: bool,
}

/// The slim form the reference publishes when the full event exceeds the threshold: `data`
/// and `previousData` keys removed (not null) and `payloadOmitted: true`. Consumers re-read
/// the record by id.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SlimRecordChangedPayload<'a> {
    collection_name: &'a str,
    record_id: &'a str,
    change_type: ChangeType,
    changed_fields: &'a [String],
    contains_masked_fields: bool,
    owner_scoped: bool,
    payload_omitted: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum EnvelopeError {
    #[error("event {event_id}: slim form is still {size} bytes, over the {limit}-byte threshold")]
    TooLarge {
        event_id: String,
        size: usize,
        limit: usize,
    },
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Serialized event body, plus whether the slim rule fired.
pub struct Body {
    pub bytes: Vec<u8>,
    pub slim: bool,
}

/// Serializes a record event, applying the reference's large-payload rule at **write** time
/// (the reference applies it at publish time): over `limit` bytes, publish the slim form; if
/// even that is over, refuse. The reference logs and drops the event in that case; here the
/// business write fails instead, because a dropped event is exactly what the outbox exists to
/// prevent.
pub fn serialize_record_event(
    event: &PlatformEvent<RecordChangedPayload>,
    limit: usize,
) -> Result<Body, EnvelopeError> {
    let full = serde_json::to_vec(event)?;
    if full.len() <= limit {
        return Ok(Body {
            bytes: full,
            slim: false,
        });
    }
    let p = &event.payload;
    let slim = PlatformEvent {
        event_id: event.event_id.clone(),
        event_type: event.event_type.clone(),
        tenant_id: event.tenant_id.clone(),
        correlation_id: event.correlation_id.clone(),
        user_id: event.user_id.clone(),
        timestamp: event.timestamp.clone(),
        payload: SlimRecordChangedPayload {
            collection_name: &p.collection_name,
            record_id: &p.record_id,
            change_type: p.change_type,
            changed_fields: &p.changed_fields,
            contains_masked_fields: p.contains_masked_fields,
            owner_scoped: p.owner_scoped,
            payload_omitted: true,
        },
    };
    let bytes = serde_json::to_vec(&slim)?;
    if bytes.len() > limit {
        return Err(EnvelopeError::TooLarge {
            event_id: event.event_id.clone(),
            size: bytes.len(),
            limit,
        });
    }
    Ok(Body { bytes, slim: true })
}

/// `kelta.record.changed.<tenantId>.<collectionName>` (root `CLAUDE.md` Messaging table).
/// The collection name is a validated identifier, so it carries no `.`, `*`, `>` or space.
pub fn record_changed_subject(tenant: &str, collection: &str) -> String {
    format!("kelta.record.changed.{tenant}.{collection}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(data_len: usize) -> PlatformEvent<RecordChangedPayload> {
        let mut data = Map::new();
        data.insert("note".into(), Value::String("x".repeat(data_len)));
        PlatformEvent {
            event_id: "0190d1a2-0000-7000-8000-000000000001".into(),
            event_type: "record.created".into(),
            tenant_id: Some("00000000-0000-4000-8000-000000000001".into()),
            correlation_id: None,
            user_id: Some("u1".into()),
            timestamp: "2026-10-31T12:00:00.123456Z".into(),
            payload: RecordChangedPayload {
                collection_name: "orders".into(),
                record_id: "r1".into(),
                change_type: ChangeType::Created,
                data: Some(data),
                previous_data: None,
                changed_fields: vec![],
                contains_masked_fields: false,
                owner_scoped: false,
                payload_omitted: false,
            },
        }
    }

    #[test]
    fn full_form_matches_the_jackson_shape() {
        let body = serialize_record_event(&event(3), 1 << 20).unwrap();
        assert!(!body.slim);
        assert_eq!(
            String::from_utf8(body.bytes).unwrap(),
            r#"{"eventId":"0190d1a2-0000-7000-8000-000000000001","eventType":"record.created","tenantId":"00000000-0000-4000-8000-000000000001","correlationId":null,"userId":"u1","timestamp":"2026-10-31T12:00:00.123456Z","payload":{"collectionName":"orders","recordId":"r1","changeType":"CREATED","data":{"note":"xxx"},"previousData":null,"changedFields":[],"containsMaskedFields":false,"ownerScoped":false}}"#
        );
    }

    #[test]
    fn oversized_event_becomes_slim_without_data_keys() {
        let body = serialize_record_event(&event(2000), 1000).unwrap();
        assert!(body.slim);
        let v: Value = serde_json::from_slice(&body.bytes).unwrap();
        let p = v["payload"].as_object().unwrap();
        assert!(!p.contains_key("data") && !p.contains_key("previousData"));
        assert_eq!(p["payloadOmitted"], Value::Bool(true));
        assert_eq!(p["recordId"], "r1");
        assert_eq!(v["eventId"], "0190d1a2-0000-7000-8000-000000000001");
    }

    #[test]
    fn slim_form_over_the_limit_is_refused() {
        assert!(matches!(
            serialize_record_event(&event(2000), 100),
            Err(EnvelopeError::TooLarge { .. })
        ));
    }

    #[test]
    fn subject_matches_the_reference() {
        assert_eq!(
            record_changed_subject("t1", "orders"),
            "kelta.record.changed.t1.orders"
        );
    }
}
