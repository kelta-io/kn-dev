//! A module delivery's dead letter (kn-dev spec p4/05 C16–C19): replay and discard, the one pair
//! of functions `kn events dead` and the routes `POST /api/tenant-module-dead-letter-replays` and
//! `DELETE /api/tenant-module-dead-letters/{id}` share.
//!
//! A replay is an outbox row in the transaction that deletes the dead letter, so the delivery is
//! enqueued exactly when the row goes (rule 8): the stored body to the stored subject (only that
//! install's consumer reads it), the stored headers with `Kn-Delivery-Id` kept, `Kn-Replayed-At`
//! set, and a new `Nats-Msg-Id` (the outbox row's id), so the stream's duplicate window never drops
//! a replay made soon after the original. The replayed delivery starts at attempt 1 with the same
//! `Idempotency-Key`.

use jiff::Timestamp;
use kn_db::TenantTx;
use kn_outbox::{Headers, Outbox, OutboxMessage, PartitionKey, PendingReceipt, Subject};
use serde_json::Value;
use uuid::Uuid;

/// The delivery id header (kn-core's fan-out sets it).
pub const DELIVERY_ID: &str = "Kn-Delivery-Id";

/// When a replay was made; the stale check compares it instead of the event's time (C19).
pub const REPLAYED_AT: &str = "Kn-Replayed-At";

/// What a dead letter of a module delivery is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeadLetter {
    /// Its id.
    pub id: Uuid,
    /// The install.
    pub install: Uuid,
    /// The subscription key.
    pub subscription: String,
    /// The event type.
    pub event_type: String,
    /// The source event's id.
    pub event_id: Option<Uuid>,
}

/// What a replay enqueued: commit `receipt` with the transaction.
#[derive(Debug)]
pub struct Replayed {
    /// The dead letter.
    pub letter: DeadLetter,
    /// Its delivery id: the module's `Idempotency-Key`.
    pub delivery_id: Uuid,
    /// The outbox row's receipt.
    pub receipt: PendingReceipt,
}

/// Why a replay or a discard did nothing.
#[derive(Debug, thiserror::Error)]
pub enum DeadError {
    /// No module delivery's dead letter of the transaction's tenant has that id.
    #[error("no such dead letter")]
    NotFound,
    /// The stored row cannot be published again (a header or subject the outbox refuses).
    #[error("the dead letter cannot be replayed: {0}")]
    Invalid(String),
    /// The database.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    /// The outbox.
    #[error(transparent)]
    Outbox(#[from] kn_outbox::OutboxError),
}

const FIND: &str = "SELECT id, tenant_module_id, subscription, event_type, event_id, subject, headers, payload \
     FROM event_dead_letter WHERE id = $1 AND tenant_module_id IS NOT NULL FOR UPDATE";

const DELETE: &str = "DELETE FROM event_dead_letter WHERE id = $1 AND tenant_module_id IS NOT NULL";

type Row = (Uuid, Uuid, String, String, Option<Uuid>, String, Value, Vec<u8>);

/// The module delivery's dead letter `id` of `tx`'s tenant, locked.
///
/// # Errors
/// The database's.
pub async fn find(
    tx: &mut TenantTx<'_>,
    id: Uuid,
) -> Result<Option<(DeadLetter, String, Value, Vec<u8>)>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(FIND).bind(id).fetch_optional(tx.conn()).await?;
    Ok(row.map(
        |(id, install, subscription, event_type, event_id, subject, headers, payload)| {
            (
                DeadLetter {
                    id,
                    install,
                    subscription,
                    event_type,
                    event_id,
                },
                subject,
                headers,
                payload,
            )
        },
    ))
}

/// The `X-Org-Node-Id` stored with a dead delivery (kn-dev spec p9/06 R37): `None`, the tenant's
/// root, when it has none.
pub fn stored_node(stored: &Value) -> Option<Uuid> {
    let Value::Object(entries) = stored else { return None };
    entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(kn_outbox::headers::ORG_NODE_ID))
        .and_then(|(_, value)| value.as_str())
        .and_then(|value| Uuid::parse_str(value).ok())
}

/// The headers of a replay of a delivery stored with `stored`: every stored header but the ones
/// the relay sets (a new `Nats-Msg-Id` among them), and `Kn-Replayed-At` = `now`.
///
/// # Errors
/// A stored header the outbox refuses, or no `Kn-Delivery-Id`.
pub fn replay_headers(stored: &Value, now: Timestamp) -> Result<(Headers, Uuid), DeadError> {
    let mut headers = Headers::new();
    let mut delivery = None;
    if let Value::Object(entries) = stored {
        for (name, value) in entries {
            let Value::String(value) = value else { continue };
            if kn_outbox::headers::RELAY_SET
                .iter()
                .any(|set| set.eq_ignore_ascii_case(name))
                || name.eq_ignore_ascii_case(REPLAYED_AT)
            {
                continue;
            }
            if name.eq_ignore_ascii_case(DELIVERY_ID) {
                delivery = Uuid::parse_str(value).ok();
            }
            headers
                .insert(name.as_str(), value.as_str())
                .map_err(|e| DeadError::Invalid(e.to_string()))?;
        }
    }
    let delivery = delivery.ok_or_else(|| DeadError::Invalid(format!("no {DELIVERY_ID}")))?;
    headers
        .insert(REPLAYED_AT, now.to_string())
        .map_err(|e| DeadError::Invalid(e.to_string()))?;
    Ok((headers, delivery))
}

/// C18: enqueues the stored delivery again on `outbox` and deletes the row, in `tx`; the caller
/// commits the receipt with `tx` (`Outbox::commit`).
///
/// # Errors
/// [`DeadError::NotFound`] for an unknown id, another tenant's or another consumer's row.
pub async fn replay(tx: &mut TenantTx<'_>, outbox: &Outbox, id: Uuid) -> Result<Replayed, DeadError> {
    let (letter, subject, letter_headers, payload) = find(tx, id).await?.ok_or(DeadError::NotFound)?;
    let (headers, delivery_id) = replay_headers(&letter_headers, Timestamp::now())?;
    let subject = Subject::new(subject).map_err(|e| DeadError::Invalid(e.to_string()))?;
    let key = PartitionKey::new([letter.install.as_bytes().as_slice(), letter.subscription.as_bytes()]);
    // Kn-dev spec p9/06 R5, R37: a replay keeps the node the delivery's event named.
    let message = OutboxMessage::new(subject, payload, key)
        .with_headers(headers)
        .with_org_node(stored_node(&letter_headers));
    let receipt = outbox.enqueue(tx, message).await?;
    sqlx::query(DELETE).bind(id).execute(tx.conn()).await?;
    Ok(Replayed {
        letter,
        delivery_id,
        receipt,
    })
}

/// C18: deletes the row, in `tx`.
///
/// # Errors
/// [`DeadError::NotFound`] for an unknown id, another tenant's or another consumer's row.
pub async fn discard(tx: &mut TenantTx<'_>, id: Uuid) -> Result<DeadLetter, DeadError> {
    let (letter, ..) = find(tx, id).await?.ok_or(DeadError::NotFound)?;
    sqlx::query(DELETE).bind(id).execute(tx.conn()).await?;
    Ok(letter)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    /// C18: a replay keeps `Kn-Delivery-Id` and the other stored headers, drops the relay's own
    /// (so the outbox row's new id is its `Nats-Msg-Id`) and any earlier `Kn-Replayed-At`, and
    /// sets `Kn-Replayed-At`.
    #[test]
    fn a_replay_keeps_the_delivery_id_and_gets_a_new_message_id() {
        let delivery = Uuid::now_v7();
        let stored = json!({
            "Kn-Delivery-Id": delivery.to_string(),
            "Nats-Msg-Id": delivery.to_string(),
            "X-Tenant-Id": Uuid::now_v7().to_string(),
            "Kelta-Outbox-Seq": "7",
            "Kn-Replayed-At": "2026-11-01T00:00:00Z",
            "traceparent": "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        });
        let now: Timestamp = "2026-11-12T10:00:00Z".parse().unwrap();
        let (headers, id) = replay_headers(&stored, now).unwrap();
        assert_eq!(id, delivery);
        let names: Vec<(&str, &str)> = headers.iter().collect();
        assert_eq!(
            names,
            [
                ("Kn-Delivery-Id", delivery.to_string().as_str()),
                ("Kn-Replayed-At", "2026-11-12T10:00:00Z"),
                ("traceparent", "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"),
            ]
        );
        assert!(replay_headers(&json!({}), now).is_err(), "no delivery id");
    }
}
