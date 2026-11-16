//! Durable ID-only quarantine precedes poison-message settlement. Original event payload,
//! subject text, addresses, supplied IDs, exception text and ciphertext never enter this store.
use super::queue;
use async_nats::jetstream::{
    self, kv,
    stream::{self, DiscardPolicy, RetentionPolicy, StorageType},
};
use serde::{Deserialize, Serialize};

/// Private operator evidence bucket. Canonical work retention does not apply to it.
pub const BUCKET: &str = "KN_IDENTITY_DELIVERY_QUARANTINE";
const STREAM: &str = "KV_KN_IDENTITY_DELIVERY_QUARANTINE";
const SUBJECT: &str = "$KV.KN_IDENTITY_DELIVERY_QUARANTINE.>";
/// Static classifications contain no untrusted source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Category {
    /// Core-origin creation candidate consumer.
    Creation,
    /// Existing-intent wake consumer.
    Delivery,
}
impl Category {
    fn key(self) -> &'static str {
        match self {
            Self::Creation => "creation",
            Self::Delivery => "delivery",
        }
    }
}
/// Closed secret-free reason, not a successful automatic suppression decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Reason {
    /// Malformed/unknown creation payload or transport binding.
    BadCreationEnvelope,
    /// Malformed/unknown delivery wake or transport binding.
    BadDeliveryEnvelope,
    /// Core authoritatively has no matching durable committed creation.
    UnknownCreationReceipt,
    /// A shape-valid event differs from its authoritative immutable source receipt.
    CreationBindingMismatch,
}
impl Reason {
    fn belongs(self, category: Category) -> bool {
        matches!(
            (category, self),
            (
                Category::Creation,
                Self::BadCreationEnvelope | Self::UnknownCreationReceipt | Self::CreationBindingMismatch
            ) | (Category::Delivery, Self::BadDeliveryEnvelope)
        )
    }
}
/// Errors are constant and never retain broker replies or original payload content.
#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum Error {
    /// Configured bounds cannot represent the declared private evidence store.
    #[error("invalid identity quarantine bounds")]
    Bounds,
    /// Missing/incompatible broker configuration needs migration/operator repair.
    #[error("identity quarantine requires migration or preserving operator repair")]
    Configuration,
    /// Broker unavailable/full; the source must remain unacknowledged for retry.
    #[error("identity quarantine unavailable")]
    Broker,
    /// Same broker identity conflicts with existing closed quarantine evidence.
    #[error("conflicting identity quarantine evidence")]
    Integrity,
}
/// Identity derives only from metadata assigned by the owned JetStream broker, never source
/// envelope eventId, claimed producer, supplied tenant/user IDs or message body/header text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrokerIdentity {
    sequence: u64,
    published: i128,
    category: Category,
}
impl BrokerIdentity {
    /// Missing/foreign broker metadata has no fallback random/coerced identity or settlement.
    pub fn from_message(message: &jetstream::Message) -> Result<Self, Error> {
        let info = message.info().map_err(|_| Error::Broker)?;
        if info.stream != queue::NAME || info.stream_sequence == 0 {
            return Err(Error::Integrity);
        }
        let category = if message
            .subject
            .strip_prefix("kn.identity.invitation-requested.")
            .is_some_and(|tail| !tail.is_empty() && !tail.contains('.'))
        {
            Category::Creation
        } else if message
            .subject
            .strip_prefix("kn.identity.delivery-requested.")
            .is_some_and(|tail| !tail.is_empty() && !tail.contains('.'))
        {
            Category::Delivery
        } else {
            return Err(Error::Integrity);
        };
        Ok(Self {
            sequence: info.stream_sequence,
            published: info.published.unix_timestamp_nanos(),
            category,
        })
    }
    fn key(self, category: Category) -> String {
        format!("q.{}.{}.{}", category.key(), self.published, self.sequence)
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u8,
    category: Category,
    stream_sequence: String,
    published_unix_nanos: String,
    reason: Reason,
    recorded_at: String,
}
impl Record {
    fn matches(&self, id: BrokerIdentity, category: Category, reason: Reason) -> bool {
        self.schema_version == 1
            && self.category == category
            && self.reason == reason
            && reason.belongs(category)
            && self.stream_sequence == id.sequence.to_string()
            && self.published_unix_nanos == id.published.to_string()
            && self.recorded_at.len() <= 64
            && self.recorded_at.ends_with('Z')
            && self.recorded_at.parse::<jiff::Timestamp>().is_ok()
    }
}
/// Only a successful durable create or matching existing receipt can construct this value.
/// Its settlement method verifies the exact broker identity again before sending TERM.
#[derive(Debug)]
pub struct Durable {
    identity: BrokerIdentity,
}
impl Durable {
    /// Poison settlement is categorically separate from a successful suppression decision.
    pub async fn term(self, message: &jetstream::Message) -> Result<(), Error> {
        if BrokerIdentity::from_message(message)? != self.identity {
            return Err(Error::Integrity);
        }
        message
            .ack_with(jetstream::AckKind::Term)
            .await
            .map_err(|_| Error::Broker)
    }
}
/// Backing KV stream config is explicit: no automatic expiry, rollup or discard of earlier
/// evidence. A full stream rejects unique-key creates. Operator removal is separate.
pub fn config(max_bytes: u64, max_value_bytes: usize) -> Result<stream::Config, Error> {
    if !(1_048_576..=268_435_456).contains(&max_bytes) || !(1024..=1_048_576).contains(&max_value_bytes) {
        return Err(Error::Bounds);
    }
    Ok(stream::Config {
        name: STREAM.to_owned(),
        subjects: vec![SUBJECT.to_owned()],
        retention: RetentionPolicy::Limits,
        storage: StorageType::File,
        discard: DiscardPolicy::New,
        max_bytes: i64::try_from(max_bytes).map_err(|_| Error::Bounds)?,
        max_messages_per_subject: 1,
        max_message_size: i32::try_from(max_value_bytes).map_err(|_| Error::Bounds)?,
        allow_rollup: false,
        allow_message_ttl: false,
        allow_direct: true,
        deny_delete: true,
        deny_purge: true,
        ..Default::default()
    })
}
fn preserving(found: &stream::Config) -> bool {
    found.subjects == [SUBJECT]
        && found.retention == RetentionPolicy::Limits
        && found.storage == StorageType::File
        && found.discard == DiscardPolicy::New
        && found.max_age.is_zero()
        && found.max_messages <= 0
        && found.max_messages_per_subject == 1
        && !found.allow_rollup
        && !found.allow_message_ttl
        && found.subject_delete_marker_ttl.is_none()
        && found.allow_direct
        && found.deny_delete
        && found.deny_purge
        && !found.sealed
        && found.mirror.is_none()
        && found.sources.is_none()
        && found.republish.is_none()
}
/// Migration only. Incompatible structural controls are refused without deleting/recreating
/// the stream, truncating history or resetting existing durability/replication settings.
pub async fn provision(js: &jetstream::Context, max_bytes: u64, max_value_bytes: usize) -> Result<(), Error> {
    let wanted = config(max_bytes, max_value_bytes)?;
    match js.get_stream(STREAM).await {
        Ok(stream) => {
            let found = &stream.cached_info().config;
            if !preserving(found) {
                return Err(Error::Configuration);
            }
            if found.max_bytes != wanted.max_bytes || found.max_message_size != wanted.max_message_size {
                let mut updated = found.clone();
                updated.max_bytes = wanted.max_bytes;
                updated.max_message_size = wanted.max_message_size;
                js.update_stream(updated).await.map_err(|_| Error::Broker)?;
            }
        }
        Err(error) => {
            use jetstream::context::GetStreamErrorKind;
            if !matches!(error.kind(),GetStreamErrorKind::JetStream(error) if error.error_code()==jetstream::ErrorCode::STREAM_NOT_FOUND)
            {
                return Err(Error::Broker);
            }
            js.create_stream(wanted).await.map_err(|_| Error::Broker)?;
        }
    }
    Ok(())
}
/// Readiness only, including byte/value ceilings and all non-expiry/non-eviction controls.
pub async fn check(js: &jetstream::Context, max_bytes: u64, max_value_bytes: usize) -> Result<(), Error> {
    let wanted = config(max_bytes, max_value_bytes)?;
    let stream = js.get_stream(STREAM).await.map_err(|_| Error::Configuration)?;
    let found = &stream.cached_info().config;
    if preserving(found) && found.max_bytes == wanted.max_bytes && found.max_message_size == wanted.max_message_size {
        Ok(())
    } else {
        Err(Error::Configuration)
    }
}
/// Create-only persistence. Failure/full/conflict provides no Durable receipt and therefore
/// no successful ACK/TERM path. The first recordedAt is retained on an identical replay.
pub async fn persist(
    js: &jetstream::Context,
    id: BrokerIdentity,
    category: Category,
    reason: Reason,
    max_bytes: u64,
    max_value_bytes: usize,
) -> Result<Durable, Error> {
    if !reason.belongs(category) || id.category != category {
        return Err(Error::Integrity);
    }
    let wanted = config(max_bytes, max_value_bytes)?;
    let store = js.get_key_value(BUCKET).await.map_err(|_| Error::Broker)?;
    let found = &store.stream.cached_info().config;
    if !preserving(found) || found.max_bytes != wanted.max_bytes || found.max_message_size != wanted.max_message_size {
        return Err(Error::Configuration);
    }
    let record = Record {
        schema_version: 1,
        category,
        stream_sequence: id.sequence.to_string(),
        published_unix_nanos: id.published.to_string(),
        reason,
        recorded_at: jiff::Timestamp::now().to_string(),
    };
    let bytes = serde_json::to_vec(&record).map_err(|_| Error::Integrity)?;
    if bytes.len() > max_value_bytes {
        return Err(Error::Bounds);
    }
    let key = id.key(category);
    match store.create(&key, bytes.into()).await {
        Ok(_) => {}
        Err(error) if error.kind() == kv::CreateErrorKind::AlreadyExists => {
            let entry = store
                .entry(key)
                .await
                .map_err(|_| Error::Broker)?
                .ok_or(Error::Broker)?;
            if entry.operation != kv::Operation::Put || entry.value.len() > max_value_bytes {
                return Err(Error::Integrity);
            }
            let previous: Record = serde_json::from_slice(&entry.value).map_err(|_| Error::Integrity)?;
            if !previous.matches(id, category, reason) {
                return Err(Error::Integrity);
            }
        }
        Err(_) => return Err(Error::Broker),
    }
    Ok(Durable { identity: id })
}

/// Persist before TERM; full/unavailable/conflicting evidence receives only a best-effort
/// NAK within this same bounded attempt. On an expired budget it remains unacknowledged for
/// broker redelivery. This never reports a successful suppressed canonical work decision.
pub async fn settle(
    js: &jetstream::Context,
    message: &jetstream::Message,
    category: Category,
    reason: Reason,
    controls: &crate::settings::Delivery,
    deadline: tokio::time::Instant,
) -> Result<(), Error> {
    let result = tokio::time::timeout_at(deadline, async {
        let identity = BrokerIdentity::from_message(message)?;
        persist(
            js,
            identity,
            category,
            reason,
            controls.quarantine_max_bytes,
            controls.max_request_bytes,
        )
        .await?
        .term(message)
        .await
    })
    .await
    .unwrap_or(Err(Error::Broker));
    if result.is_err() {
        let _ = tokio::time::timeout_at(
            deadline,
            message.ack_with(jetstream::AckKind::Nak(Some(controls.retry_delay))),
        )
        .await;
    }
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use futures::StreamExt as _;
    use std::time::Duration;
    use tokio::time::{Instant, timeout};
    fn controls() -> crate::settings::Delivery {
        let mut controls = crate::settings::Values::of_registry(kn_settings::Registry::fallback(Vec::new())).delivery();
        controls.quarantine_max_bytes = 1_048_576;
        controls.retry_delay = Duration::from_millis(10);
        controls
    }
    async fn empty(stream: &mut jetstream::stream::Stream) {
        timeout(Duration::from_secs(3), async {
            loop {
                if stream.info().await.unwrap().state.messages == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn durable_create_precedes_term_and_full_quarantine_never_evicts_or_acks_new_source() {
        let server = kn_nats::testing::NatsServer::start();
        let client = async_nats::connect(server.url()).await.unwrap();
        let js = jetstream::new(client.clone());
        let mut controls = controls();
        assert!(
            check(&js, controls.quarantine_max_bytes, controls.max_request_bytes)
                .await
                .is_err()
        );
        assert!(js.get_stream(STREAM).await.is_err());
        provision(&js, controls.quarantine_max_bytes, controls.max_request_bytes)
            .await
            .unwrap();
        provision(&js, controls.quarantine_max_bytes, controls.max_request_bytes)
            .await
            .unwrap();
        check(&js, controls.quarantine_max_bytes, controls.max_request_bytes)
            .await
            .unwrap();
        queue::provision(&js, u64::try_from(controls.stream_max_bytes).unwrap())
            .await
            .unwrap();
        let mut source = js.get_stream(queue::NAME).await.unwrap();
        let consumer = source
            .create_consumer(jetstream::consumer::pull::Config {
                durable_name: Some("quarantine-boundary-test".to_owned()),
                filter_subject: "kn.identity.invitation-requested.*".to_owned(),
                ack_policy: jetstream::consumer::AckPolicy::Explicit,
                ..Default::default()
            })
            .await
            .unwrap();
        let mut messages = consumer.messages().await.unwrap();
        let subject = "kn.identity.invitation-requested.00000000-0000-0000-0000-000000000001";
        let marker = "untrusted-payload-recipient@example.test-and-original-token";
        js.publish(subject, marker.into()).await.unwrap().await.unwrap();
        let first = timeout(Duration::from_secs(3), messages.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let identity = BrokerIdentity::from_message(&first).unwrap();
        let durable = persist(
            &js,
            identity,
            Category::Creation,
            Reason::BadCreationEnvelope,
            controls.quarantine_max_bytes,
            controls.max_request_bytes,
        )
        .await
        .unwrap();
        assert_eq!(
            source.info().await.unwrap().state.messages,
            1,
            "persist alone never ACKs source"
        );
        let kv = js.get_key_value(BUCKET).await.unwrap();
        let first_value = kv.entry(identity.key(Category::Creation)).await.unwrap().unwrap().value;
        let decoded: serde_json::Value = serde_json::from_slice(&first_value).unwrap();
        assert_eq!(decoded.as_object().unwrap().len(), 6);
        assert!(!std::str::from_utf8(&first_value).unwrap().contains(marker));
        persist(
            &js,
            identity,
            Category::Creation,
            Reason::BadCreationEnvelope,
            controls.quarantine_max_bytes,
            controls.max_request_bytes,
        )
        .await
        .unwrap();
        assert!(matches!(
            persist(
                &js,
                identity,
                Category::Creation,
                Reason::UnknownCreationReceipt,
                controls.quarantine_max_bytes,
                controls.max_request_bytes
            )
            .await,
            Err(Error::Integrity)
        ));
        assert!(matches!(
            persist(
                &js,
                identity,
                Category::Delivery,
                Reason::BadDeliveryEnvelope,
                controls.quarantine_max_bytes,
                controls.max_request_bytes
            )
            .await,
            Err(Error::Integrity)
        ));
        assert_eq!(
            kv.entry(identity.key(Category::Creation)).await.unwrap().unwrap().value,
            first_value,
            "duplicate retained first evidence"
        );
        durable.term(&first).await.unwrap();
        empty(&mut source).await;
        // Capacity filler is private broker-identity model data; the ACK boundary below uses
        // another actual broker-delivered message. Every filler value is closed real evidence.
        let minimum = first_value.len().saturating_sub(16).max(1);
        let bound = usize::try_from(controls.quarantine_max_bytes).unwrap() / minimum + 2;
        let mut full = false;
        for index in 2..=bound {
            let id = BrokerIdentity {
                sequence: u64::try_from(index).unwrap(),
                published: identity.published,
                category: Category::Creation,
            };
            match persist(
                &js,
                id,
                Category::Creation,
                Reason::BadCreationEnvelope,
                controls.quarantine_max_bytes,
                controls.max_request_bytes,
            )
            .await
            {
                Ok(_) => {}
                Err(Error::Broker) => {
                    full = true;
                    break;
                }
                Err(error) => panic!("unexpected closed quarantine error: {error}"),
            }
        }
        assert!(full, "bounded evidence store failed to reject new writes");
        js.publish(subject, marker.into()).await.unwrap().await.unwrap();
        let second = timeout(Duration::from_secs(3), messages.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            settle(
                &js,
                &second,
                Category::Creation,
                Reason::BadCreationEnvelope,
                &controls,
                Instant::now() + Duration::from_secs(3)
            )
            .await
            .is_err()
        );
        assert_eq!(
            source.info().await.unwrap().state.messages,
            1,
            "failed quarantine did not ACK/TERM source"
        );
        let redelivered = timeout(Duration::from_secs(3), messages.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            redelivered.info().unwrap().delivered >= 2,
            "failed source remained redeliverable"
        );
        assert_eq!(
            kv.entry(identity.key(Category::Creation)).await.unwrap().unwrap().value,
            first_value,
            "full store retained earlier evidence"
        );
        controls.quarantine_max_bytes = 2_097_152;
        provision(&js, controls.quarantine_max_bytes, controls.max_request_bytes)
            .await
            .unwrap();
        settle(
            &js,
            &redelivered,
            Category::Creation,
            Reason::BadCreationEnvelope,
            &controls,
            Instant::now() + Duration::from_secs(3),
        )
        .await
        .unwrap();
        empty(&mut source).await;
        let identity = BrokerIdentity::from_message(&redelivered).unwrap();
        let entry = kv.entry(identity.key(Category::Creation)).await.unwrap().unwrap();
        assert!(!std::str::from_utf8(&entry.value).unwrap().contains(marker));
    }
    #[tokio::test]
    async fn missing_broker_identity_or_unsafe_expiry_config_has_no_fallback_receipt() {
        let server = kn_nats::testing::NatsServer::start();
        let client = async_nats::connect(server.url()).await.unwrap();
        let js = jetstream::new(client.clone());
        let controls = controls();
        provision(&js, controls.quarantine_max_bytes, controls.max_request_bytes)
            .await
            .unwrap();
        let mut sub = client.subscribe("bare.quarantine.test").await.unwrap();
        client.flush().await.unwrap();
        client
            .publish("bare.quarantine.test", "marker-must-not-persist".into())
            .await
            .unwrap();
        let raw = timeout(Duration::from_secs(3), sub.next()).await.unwrap().unwrap();
        let message = jetstream::Message {
            message: raw,
            context: js.clone(),
        };
        assert!(
            settle(
                &js,
                &message,
                Category::Creation,
                Reason::BadCreationEnvelope,
                &controls,
                Instant::now() + Duration::from_secs(3)
            )
            .await
            .is_err()
        );
        let mut stream = js.get_stream(STREAM).await.unwrap();
        assert_eq!(stream.info().await.unwrap().state.messages, 0);
        let mut drift = config(controls.quarantine_max_bytes, controls.max_request_bytes).unwrap();
        drift.allow_message_ttl = true;
        js.update_stream(drift).await.unwrap();
        assert!(
            check(&js, controls.quarantine_max_bytes, controls.max_request_bytes)
                .await
                .is_err()
        );
        assert!(matches!(
            provision(&js, controls.quarantine_max_bytes, controls.max_request_bytes).await,
            Err(Error::Configuration)
        ));
    }
}
