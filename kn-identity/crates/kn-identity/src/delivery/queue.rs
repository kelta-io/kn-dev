//! The private durable work queue. Canonical creation and delivery work never expires or evicts older unacked work.
use async_nats::jetstream::{
    self,
    stream::{self, DiscardPolicy, RetentionPolicy, StorageType},
};
use kn_nats::streams::{MIN_DUPLICATE_WINDOW, StreamDecl, Tenancy};
use std::time::Duration;
/// Work-queue stream owned/provisioned by the identity delivery migration job.
pub const NAME: &str = "KN_IDENTITY_WORK";
/// One durable pull consumer shared by delivery processes.
pub const CONSUMER: &str = "kn-identity-delivery";
/// Tenant-check declaration only. Generic stream provisioning imposes a nonzero retention
/// age and Limits retention; this module intentionally uses its own WorkQueue configuration.
pub const DECL: StreamDecl = StreamDecl {
    name: NAME,
    subjects: &["kn.identity.invitation-requested.*", "kn.identity.delivery-requested.*"],
    tenancy: &[
        ("kn.identity.invitation-requested.*", Tenancy::Tenant),
        ("kn.identity.delivery-requested.*", Tenancy::Tenant),
    ],
    max_age: Duration::ZERO,
    duplicate_window: MIN_DUPLICATE_WINDOW,
};
/// Static broker/configuration errors; never retain a payload or server reply.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Configured bounds are not representable or preserve no work capacity.
    #[error("Invalid identity delivery work queue bounds")]
    Bounds,
    /// The migration-owned stream is absent or different; serve must not provision it.
    #[error("Identity delivery work queue requires migration")]
    Configuration,
    /// Broker unavailable, or it refused an operation.
    #[error("Identity delivery broker unavailable")]
    Broker,
}
/// No max age/message count; stream-full publication fails and the transactional outbox
/// retains the work for retry instead of silently losing older queued work.
pub fn config(max_bytes: u64) -> Result<stream::Config, Error> {
    if !(1_048_576..=1_073_741_824).contains(&max_bytes) {
        return Err(Error::Bounds);
    }
    Ok(stream::Config {
        name: NAME.to_owned(),
        subjects: vec![
            "kn.identity.invitation-requested.*".to_owned(),
            "kn.identity.delivery-requested.*".to_owned(),
        ],
        retention: RetentionPolicy::WorkQueue,
        storage: StorageType::File,
        discard: DiscardPolicy::New,
        max_bytes: i64::try_from(max_bytes).map_err(|_| Error::Bounds)?,
        max_age: Duration::ZERO,
        allow_rollup: false,
        allow_message_ttl: false,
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
        && !found.allow_rollup
        && !found.allow_message_ttl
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
            if found.retention != wanted.retention || found.storage != wanted.storage || found.allow_message_ttl {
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
    let stream = js.get_stream(NAME).await.map_err(|_| Error::Configuration)?;
    if matches(&stream.cached_info().config, &wanted) {
        Ok(())
    } else {
        Err(Error::Configuration)
    }
}

/// Closed ID-only wake body; possession can only request revalidation of an existing intent.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Wake {
    /// Current wire version.
    pub schema_version: u8,
    /// Exact payload/envelope/header/subject tenant.
    pub tenant_id: uuid::Uuid,
    /// Existing sealed intent, never request bytes or credential material.
    pub intent_id: uuid::Uuid,
}
/// Writes the ID-only event on Identity's own outbox in the link/intent decision transaction.
/// It cannot mint a capability and requires the same transaction/user lock as the intent.
pub async fn wake(
    outbox: &kn_outbox::Outbox,
    tx: &mut kn_db::TenantTx<'_>,
    lock: &crate::store::sql::UserLock,
    intent: uuid::Uuid,
    context: &kn_nats::EventContext,
) -> Result<kn_outbox::PendingReceipt, crate::delivery::store::Error> {
    use crate::delivery::store::Error;
    use kn_outbox::{OutboxMessage, PartitionKey, Subject};
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2 AND id=$3)",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(intent)
    .fetch_one(tx.conn())
    .await?;
    if !exists || intent.is_nil() {
        return Err(Error::Invalid);
    }
    let event = kn_nats::PlatformEvent::new(
        "identity.delivery-requested",
        Some(tenant),
        context,
        Wake {
            schema_version: 1,
            tenant_id: tenant,
            intent_id: intent,
        },
    );
    let subject = Subject::new(format!("kn.identity.delivery-requested.{tenant}")).map_err(|_| Error::Invalid)?;
    let message = OutboxMessage::new(
        subject,
        event.to_bytes().map_err(|_| Error::Invalid)?,
        PartitionKey::new([tenant.as_bytes().as_slice(), lock.user().as_bytes().as_slice()]),
    )
    .with_id(event.event_id)
    // Kn-dev spec p9/06 R37: the row names the envelope's node.
    .with_org_node(event.org_node_id);
    outbox.enqueue(tx, message).await.map_err(|_| Error::Database)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn missing_stream_check_is_read_only_and_full_queue_preserves_existing_work() {
        let server = kn_nats::testing::NatsServer::start();
        let client = async_nats::connect(server.url()).await.unwrap();
        let js = jetstream::new(client);
        assert!(check(&js, 1_048_576).await.is_err());
        assert!(js.get_stream(NAME).await.is_err());
        provision(&js, 1_048_576).await.unwrap();
        provision(&js, 1_048_576).await.unwrap();
        check(&js, 1_048_576).await.unwrap();
        let bytes = vec![b'x'; 600 * 1024];
        let subject = "kn.identity.invitation-requested.00000000-0000-0000-0000-000000000001";
        js.publish(subject, bytes.clone().into()).await.unwrap().await.unwrap();
        assert!(js.publish(subject, bytes.into()).await.unwrap().await.is_err());
        let mut stream = js.get_stream(NAME).await.unwrap();
        let info = stream.info().await.unwrap();
        assert_eq!(info.state.messages, 1);
        assert_eq!(info.config.discard, DiscardPolicy::New);
        assert!(info.config.max_age.is_zero());
    }
    #[tokio::test]
    async fn unsafe_rollup_and_per_message_ttl_drift_never_pass_readiness_or_erase_work() {
        let server = kn_nats::testing::NatsServer::start();
        let client = async_nats::connect(server.url()).await.unwrap();
        let js = jetstream::new(client);
        provision(&js, 1_048_576).await.unwrap();
        js.publish(
            "kn.identity.delivery-requested.00000000-0000-0000-0000-000000000001",
            "synthetic-existing-work".into(),
        )
        .await
        .unwrap()
        .await
        .unwrap();
        let mut drift = config(1_048_576).unwrap();
        drift.allow_rollup = true;
        js.update_stream(drift).await.unwrap();
        assert!(check(&js, 1_048_576).await.is_err());
        provision(&js, 1_048_576).await.unwrap();
        check(&js, 1_048_576).await.unwrap();
        let mut drift = config(1_048_576).unwrap();
        drift.allow_message_ttl = true;
        js.update_stream(drift).await.unwrap();
        assert!(check(&js, 1_048_576).await.is_err());
        assert!(matches!(provision(&js, 1_048_576).await, Err(Error::Configuration)));
        let mut stream = js.get_stream(NAME).await.unwrap();
        assert_eq!(stream.info().await.unwrap().state.messages, 1);
    }

    #[test]
    fn wake_is_closed_and_never_accepts_a_payload_or_credential() {
        let good = serde_json::json!({"schemaVersion":1,"tenantId":uuid::Uuid::from_u128(1),"intentId":uuid::Uuid::from_u128(2)});
        assert!(serde_json::from_value::<Wake>(good.clone()).is_ok());
        for member in ["token", "recipient", "variables", "sealedRequest", "producer"] {
            let mut bad = good.clone();
            bad[member] = serde_json::json!("synthetic");
            assert!(serde_json::from_value::<Wake>(bad).is_err());
        }
    }
}
