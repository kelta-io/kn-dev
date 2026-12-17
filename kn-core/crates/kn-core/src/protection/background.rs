//! The key hierarchy's background work (spec p10/18 R16, R19, R23): the `kn.inval.data-key.>`
//! broadcast evicts a pod's unwrapped keys (rule 3: the cache mutates only here and on its own
//! expiry); the seal counters flush to the key rows; and the platform's keys (the platform vault,
//! module signing, certificate and audit keys) are refreshed before they expire, so the
//! synchronous platform paths always find them.

use std::sync::Arc;
use std::time::Duration;

use core_metadata::WriteError;
use core_outbox::Event;
use core_protection::{FieldKeys, Owner};
use kn_config::Live;
use kn_nats::streams::KN_INVAL;
use kn_nats::{Broadcast, BroadcastSettings, CacheInvalidated, Delivery, Nats, event_types};
use kn_outbox::{PartitionKey, Subject};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::keys::DbDirectory;

/// The supervised task's label.
pub const LABEL: &str = "protection-keys";
/// The invalidation cache name (`kn.inval.data-key.<tenantId|platform>`, R19).
pub const CACHE: &str = "data-key";
/// The consumer's filter.
pub const INVAL_FILTER: &str = "kn.inval.data-key.>";
const INVAL_PREFIX: &str = "kn.inval.data-key.";
const CONSUMER: &str = "kn-core-data-key-inval";
/// The key `platform` takes in the subject.
const PLATFORM: &str = "platform";

/// The `kn.inval.data-key.<tenantId|platform>` event of `owner` (R19): enqueued in the same
/// transaction as the state change it announces.
pub fn inval(owner: Owner) -> Result<Event<CacheInvalidated>, WriteError> {
    let key = match owner {
        Owner::Tenant(tenant) => tenant.to_string(),
        Owner::Platform => PLATFORM.to_owned(),
    };
    Ok(Event {
        subject: Subject::new(format!("kn.inval.{CACHE}.{key}")).map_err(|e| WriteError::Internal(e.to_string()))?,
        key: PartitionKey::new([CACHE, key.as_str()]),
        event_type: event_types::CACHE_INVALIDATED,
        org_node: None,
        payload: CacheInvalidated {
            cache: CACHE.to_owned(),
            key,
        },
    })
}

/// The owner a subject names; `None` for a subject that names none (drop everything: fail safe).
fn owner_of(subject: &str) -> Option<Owner> {
    let key = subject.strip_prefix(INVAL_PREFIX)?;
    if key == PLATFORM {
        return Some(Owner::Platform);
    }
    Uuid::try_parse(key).ok().map(Owner::Tenant)
}

/// Applies one delivery to `keys`: a tenant's or the platform's keys are evicted; a `reloaded`
/// delivery (the consumer was reset) or an unreadable subject drops everything.
pub fn on_inval(keys: &FieldKeys, delivery: &Delivery) {
    match delivery {
        Delivery::Reloaded => keys.cache().clear(),
        Delivery::Message(message) => match owner_of(&message.subject) {
            Some(owner) => keys.cache().evict_owner(owner),
            None => keys.cache().clear(),
        },
    }
}

/// The supervised task: the broadcast, the counter flush and the platform refresh.
pub async fn run(
    nats: Nats,
    settings: Live<BroadcastSettings>,
    keys: Arc<FieldKeys>,
    directory: Arc<DbDirectory>,
    cancel: CancellationToken,
) -> Result<(), kn_service::BoxError> {
    let broadcast = Broadcast::subscribe(
        &nats,
        KN_INVAL,
        vec![INVAL_FILTER.to_owned()],
        CONSUMER,
        settings,
        &cancel,
    )
    .await?;
    let on_loss = keys.clone();
    let apply = keys.clone();
    let follow = broadcast
        .with_invalidation(Arc::new(move || on_loss.cache().clear()))
        .run(cancel.clone(), move |delivery| {
            on_inval(&apply, &delivery);
            async { Ok::<(), std::convert::Infallible>(()) }
        });
    directory.warn_local_wrapped().await;
    let tick = maintain(keys, directory, cancel.clone());
    tokio::join!(follow, tick);
    Ok(())
}

/// Flushes the seal counters (R23) and keeps the platform's keys warm, every tick.
async fn maintain(keys: Arc<FieldKeys>, directory: Arc<DbDirectory>, cancel: CancellationToken) {
    loop {
        let flush = directory.flush_seconds();
        tokio::select! {
            () = cancel.cancelled() => {
                directory.flush_seal_counts(keys.drain_seal_counts()).await;
                return;
            }
            () = tokio::time::sleep(Duration::from_secs(flush.max(1))) => {}
        }
        directory.flush_seal_counts(keys.drain_seal_counts()).await;
        // A KMS that is down leaves the cached platform keys to serve until their stale limit.
        if let Err(error) = keys.ensure_owner(Owner::Platform).await {
            tracing::warn!(?error, "the platform's keys could not be refreshed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_names_the_owner_and_the_subject_parses_back() {
        let tenant = Uuid::from_u128(7);
        let event = inval(Owner::Tenant(tenant)).unwrap();
        assert_eq!(event.subject.as_str(), format!("kn.inval.data-key.{tenant}"));
        assert_eq!(owner_of(event.subject.as_str()), Some(Owner::Tenant(tenant)));
        assert_eq!(owner_of("kn.inval.data-key.platform"), Some(Owner::Platform));
        assert_eq!(owner_of("kn.inval.data-key.nope"), None);
        assert_eq!(owner_of("kn.inval.principal.x"), None);
    }
}
