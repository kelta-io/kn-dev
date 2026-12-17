//! The private durable work queue. Pending mail never expires or evicts older unacked work.
use crate::store::Queued;
use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, pull},
    stream::{self, DiscardPolicy, RetentionPolicy, StorageType},
};
use kn_db::TenantId;
use kn_nats::{
    Owner, PlatformEvent, Verdict, check_tenant,
    streams::{MIN_DUPLICATE_WINDOW, StreamDecl, Tenancy},
};
use std::time::Duration;
/// Work-queue stream owned/provisioned by the notification migration job.
pub const NAME: &str = "KN_NOTIFY";
/// One durable pull consumer shared by delivery processes.
pub const CONSUMER: &str = "kn-notify-delivery";
/// The push consumer (kn-dev spec p8/02 R52), on `kn.notify.push.queued.*` only.
pub const PUSH_CONSUMER: &str = "kn-notify-push";
/// The channel consumer (kn-dev spec p10/13 R26), on `kn.notify.channel.queued.*` only.
pub const CHANNEL_CONSUMER: &str = "kn-notify-channels";
/// Tenant-check declaration only. Generic stream provisioning imposes a nonzero retention
/// age and Limits retention; this module intentionally uses its own WorkQueue configuration.
pub const DECL: StreamDecl = StreamDecl {
    name: NAME,
    subjects: &["kn.notify.>"],
    tenancy: &[
        ("kn.notify.email.queued.*", Tenancy::Tenant),
        ("kn.notify.push.queued.*", Tenancy::Tenant),
        ("kn.notify.channel.queued.*", Tenancy::Tenant),
    ],
    max_age: Duration::ZERO,
    duplicate_window: MIN_DUPLICATE_WINDOW,
};
/// Static broker/configuration errors; never retain a payload or server reply.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Configured bounds are not representable or preserve no work capacity.
    #[error("Invalid notification work queue bounds")]
    Bounds,
    /// The migration-owned stream is absent or different; serve must not provision it.
    #[error("Notification work queue requires migration")]
    Configuration,
    /// Broker unavailable, or it refused an operation.
    #[error("Notification broker unavailable")]
    Broker,
}
/// No max age/message count; stream-full publication fails and the transactional outbox
/// retains the work for retry instead of silently losing older queued mail.
pub fn config(max_bytes: u64) -> Result<stream::Config, Error> {
    if !(1_048_576..=4_294_967_296).contains(&max_bytes) {
        return Err(Error::Bounds);
    }
    Ok(stream::Config {
        name: NAME.to_owned(),
        subjects: vec!["kn.notify.>".to_owned()],
        retention: RetentionPolicy::WorkQueue,
        storage: StorageType::File,
        discard: DiscardPolicy::New,
        max_bytes: i64::try_from(max_bytes).map_err(|_| Error::Bounds)?,
        max_age: Duration::ZERO,
        duplicate_window: MIN_DUPLICATE_WINDOW,
        ..Default::default()
    })
}
fn matches(found: &stream::Config, wanted: &stream::Config) -> bool {
    found.subjects == wanted.subjects
        && found.retention == wanted.retention
        && found.storage == wanted.storage
        && found.discard == wanted.discard
        && found.max_bytes == wanted.max_bytes
        && found.max_age.is_zero()
        && found.max_messages <= 0
        && found.max_messages_per_subject <= 0
        && found.duplicate_window >= MIN_DUPLICATE_WINDOW
}
/// Creates/updates only in migrate. Incompatible immutable retention/storage is refused, never
/// deleted/recreated; existing messages must not disappear during a configuration change.
pub async fn provision(js: &jetstream::Context, max_bytes: u64) -> Result<(), Error> {
    let wanted = config(max_bytes)?;
    match js.get_stream(NAME).await {
        Ok(stream) => {
            let found = &stream.cached_info().config;
            if found.retention != wanted.retention || found.storage != wanted.storage {
                return Err(Error::Configuration);
            }
            if matches(found, &wanted) {
                return Ok(());
            }
            js.update_stream(wanted).await.map_err(|_| Error::Broker)?;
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
/// Readiness check only; creates/updates nothing.
pub async fn check(js: &jetstream::Context, max_bytes: u64) -> Result<(), Error> {
    let wanted = config(max_bytes)?;
    let stream = js
        .get_stream(NAME)
        .await
        .map_err(|_| Error::Configuration)?;
    if matches(&stream.cached_info().config, &wanted) {
        Ok(())
    } else {
        Err(Error::Configuration)
    }
}
/// Establishes/updates the durable explicit-ack consumer; no broker MaxDeliver limit discards
/// mail independently of the durable attempt policy. Process semaphore bounds actual fetches.
pub async fn consumer(
    js: &jetstream::Context,
    lease: Duration,
) -> Result<jetstream::consumer::Consumer<pull::Config>, Error> {
    durable(js, lease, CONSUMER, "kn.notify.email.queued.*").await
}
/// The push consumer: the same explicit-ack, unlimited-delivery shape as mail's.
pub async fn push_consumer(
    js: &jetstream::Context,
    lease: Duration,
) -> Result<jetstream::consumer::Consumer<pull::Config>, Error> {
    durable(js, lease, PUSH_CONSUMER, "kn.notify.push.queued.*").await
}
/// The channel consumer: the same explicit-ack, unlimited-delivery shape as mail's.
pub async fn channel_consumer(
    js: &jetstream::Context,
    lease: Duration,
) -> Result<jetstream::consumer::Consumer<pull::Config>, Error> {
    durable(js, lease, CHANNEL_CONSUMER, "kn.notify.channel.queued.*").await
}
async fn durable(
    js: &jetstream::Context,
    lease: Duration,
    name: &str,
    filter: &str,
) -> Result<jetstream::consumer::Consumer<pull::Config>, Error> {
    if lease.is_zero() {
        return Err(Error::Bounds);
    }
    let stream = js
        .get_stream(NAME)
        .await
        .map_err(|_| Error::Configuration)?;
    stream
        .create_consumer(pull::Config {
            durable_name: Some(name.to_owned()),
            ack_policy: AckPolicy::Explicit,
            ack_wait: lease.saturating_add(Duration::from_secs(30)),
            filter_subject: filter.to_owned(),
            max_deliver: -1,
            ..Default::default()
        })
        .await
        .map_err(|_| Error::Broker)
}
/// Verifies tenant agreement and strict ID-only envelope before the delivery store is touched.
/// A malformed event is discarded/acknowledged with a static diagnostic counter, never retried.
pub fn decode(
    subject: &str,
    tenant_header: Option<&str>,
    node_header: Option<&str>,
    payload: &[u8],
) -> Option<(TenantId, Queued)> {
    decode_as(
        subject,
        tenant_header,
        node_header,
        payload,
        "kn.notify.email.queued",
    )
    .filter(|(_, queued): &(TenantId, Queued)| !queued.message_id.is_nil())
}
/// A push work message (kn-dev spec p8/02 R52), checked like mail's.
pub fn decode_push(
    subject: &str,
    tenant_header: Option<&str>,
    node_header: Option<&str>,
    payload: &[u8],
) -> Option<(TenantId, crate::push::store::Queued)> {
    decode_as(
        subject,
        tenant_header,
        node_header,
        payload,
        crate::push::store::QUEUED,
    )
    .filter(|(_, queued): &(TenantId, crate::push::store::Queued)| !queued.push_id.is_nil())
}
/// A channel work message (kn-dev spec p10/13 R26), checked like mail's.
pub fn decode_channel(
    subject: &str,
    tenant_header: Option<&str>,
    node_header: Option<&str>,
    payload: &[u8],
) -> Option<(TenantId, crate::notifications::Queued)> {
    decode_as(
        subject,
        tenant_header,
        node_header,
        payload,
        crate::notifications::QUEUED,
    )
    .filter(|(_, queued): &(TenantId, crate::notifications::Queued)| !queued.delivery_id.is_nil())
}
fn decode_as<T: serde::de::DeserializeOwned>(
    subject: &str,
    tenant_header: Option<&str>,
    node_header: Option<&str>,
    payload: &[u8],
    event_type: &str,
) -> Option<(TenantId, T)> {
    if payload.len() > 4096 {
        return None;
    }
    let Verdict::Accept(Owner::Tenant(tenant)) =
        check_tenant(&DECL, subject, tenant_header, node_header, payload)
    else {
        return None;
    };
    let suffix = subject.strip_prefix(event_type)?.strip_prefix('.')?;
    if TenantId::parse(suffix).ok() != Some(tenant) {
        return None;
    }
    let shape: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let object = shape.as_object()?;
    const FIELDS: [&str; 8] = [
        "eventId",
        "eventType",
        "tenantId",
        "orgNodeId",
        "correlationId",
        "userId",
        "timestamp",
        "payload",
    ];
    if object.len() != FIELDS.len() || !FIELDS.iter().all(|field| object.contains_key(*field)) {
        return None;
    }
    let event: PlatformEvent<T> = serde_json::from_slice(payload).ok()?;
    if event.event_type != event_type || event.event_id.is_nil() {
        return None;
    }
    Some((tenant, event.payload))
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use futures::StreamExt as _;
    use kn_nats::{EventContext, testing::NatsServer};
    #[test]
    fn tenant_subject_header_and_envelope_must_all_agree() {
        let a = TenantId::generate();
        let b = TenantId::generate();
        let queued = Queued {
            message_id: uuid::Uuid::now_v7(),
        };
        let event = PlatformEvent::new(
            "kn.notify.email.queued",
            Some(a.as_uuid()),
            &EventContext::default(),
            queued,
        );
        let payload = event.to_bytes().unwrap();
        assert!(
            decode(
                &format!("kn.notify.email.queued.{a}"),
                Some(&a.to_string()),
                Some(&a.to_string()),
                &payload
            )
            .is_some()
        );
        assert!(
            decode(
                &format!("kn.notify.email.queued.{b}"),
                Some(&a.to_string()),
                Some(&a.to_string()),
                &payload
            )
            .is_none()
        );
        assert!(
            decode(
                &format!("kn.notify.email.queued.{a}"),
                Some(&b.to_string()),
                Some(&a.to_string()),
                &payload
            )
            .is_none()
        );
        assert!(
            decode(
                &format!("kn.notify.email.queued.{a}"),
                None,
                Some(&a.to_string()),
                &payload
            )
            .is_none()
        );
        let mut outer: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        outer["recipient"] = "PII@example.com".into();
        assert!(
            decode(
                &format!("kn.notify.email.queued.{a}"),
                Some(&a.to_string()),
                Some(&a.to_string()),
                &serde_json::to_vec(&outer).unwrap()
            )
            .is_none()
        );
        let mut invalid: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        invalid["payload"]["to"] = "PII@example.com".into();
        assert!(
            decode(
                &format!("kn.notify.email.queued.{a}"),
                Some(&a.to_string()),
                Some(&a.to_string()),
                &serde_json::to_vec(&invalid).unwrap()
            )
            .is_none()
        );
    }
    #[tokio::test]
    async fn real_work_queue_retains_until_ack_and_full_stream_does_not_evict() {
        let server = NatsServer::start();
        let client = async_nats::connect(server.url()).await.unwrap();
        let js = jetstream::new(client.clone());
        assert!(check(&js, 1_048_576).await.is_err());
        assert!(js.get_stream(NAME).await.is_err());
        provision(&js, 1_048_576).await.unwrap();
        provision(&js, 1_048_576).await.unwrap();
        check(&js, 1_048_576).await.unwrap();
        let mut stream = js.get_stream(NAME).await.unwrap();
        assert_eq!(
            stream.info().await.unwrap().config.retention,
            RetentionPolicy::WorkQueue
        );
        // Two 600KiB jobs cannot both fit. DiscardNew refuses the second and retains the first.
        let bytes = vec![b'x'; 600 * 1024];
        js.publish("kn.notify.email.queued.test", bytes.clone().into())
            .await
            .unwrap()
            .await
            .unwrap();
        assert!(
            js.publish("kn.notify.email.queued.test", bytes.into())
                .await
                .unwrap()
                .await
                .is_err()
        );
        assert_eq!(stream.info().await.unwrap().state.messages, 1);
        let consumer = consumer(&js, Duration::from_secs(120)).await.unwrap();
        let mut batch = consumer
            .fetch()
            .max_messages(1)
            .expires(Duration::from_secs(2))
            .messages()
            .await
            .unwrap();
        let message = batch.next().await.unwrap().unwrap();
        message
            .ack_with(jetstream::AckKind::Nak(Some(Duration::from_millis(20))))
            .await
            .unwrap();
        assert_eq!(stream.info().await.unwrap().state.messages, 1);
        let mut retry = consumer
            .fetch()
            .max_messages(1)
            .expires(Duration::from_secs(2))
            .messages()
            .await
            .unwrap();
        let message = retry.next().await.unwrap().unwrap();
        message.double_ack().await.unwrap();
        assert_eq!(stream.info().await.unwrap().state.messages, 0);
        client.drain().await.unwrap();
    }
    #[tokio::test]
    async fn lowering_stream_capacity_retains_accepted_work_above_the_new_limit() {
        let server = NatsServer::start();
        let client = async_nats::connect(server.url()).await.unwrap();
        let js = jetstream::new(client.clone());
        provision(&js, 2_097_152).await.unwrap();
        for _ in 0..2 {
            js.publish("kn.notify.email.queued.test", vec![b'x'; 600 * 1024].into())
                .await
                .unwrap()
                .await
                .unwrap();
        }
        let mut stream = js.get_stream(NAME).await.unwrap();
        assert!(stream.info().await.unwrap().state.bytes > 1_048_576);
        provision(&js, 1_048_576).await.unwrap();
        check(&js, 1_048_576).await.unwrap();
        assert_eq!(
            stream.info().await.unwrap().state.messages,
            2,
            "migrate must not evict pending deliveries"
        );
        assert!(
            js.publish("kn.notify.email.queued.test", vec![b'y'; 1024].into())
                .await
                .unwrap()
                .await
                .is_err()
        );
        let consumer = consumer(&js, Duration::from_secs(120)).await.unwrap();
        let mut messages = consumer
            .fetch()
            .max_messages(2)
            .expires(Duration::from_secs(2))
            .messages()
            .await
            .unwrap();
        for _ in 0..2 {
            messages
                .next()
                .await
                .unwrap()
                .unwrap()
                .double_ack()
                .await
                .unwrap();
        }
        assert_eq!(stream.info().await.unwrap().state.messages, 0);
        client.drain().await.unwrap();
    }
}
