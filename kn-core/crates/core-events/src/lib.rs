//! Config broadcast for the core (spec p1/05 → `ConfigChanged` transport contract): what slices
//! p1/03 and p1/04 use to tell every process that a config row or a platform resource changed.
//!
//! The writing path, in the write's transaction:
//!
//! 1. write the config row(s);
//! 2. [`emit_config_changed`] (a tenant's config rows, in its `TenantTx`) or
//!    [`emit_platform_config_changed`] (`migrate` and platform services, in a `PlatformTx`, with
//!    an explicit [`EventScope`]);
//! 3. `kn_outbox::Outbox::commit` / `commit_platform`;
//! 4. [`ConfigDispatcher::echo`] with each receipt, so the writing process sees its own write at
//!    once (R22). Every other process gets the same `eventId` from `KN_CONFIG`; a
//!    [`ConfigRegistry`] applies it once.
//!
//! Registries mutate only through [`ConfigRegistry::apply`] with a [`ConfigDelivery`], which
//! only the dispatcher and [`local_echo`] make (agent guide rule 3).

pub mod authz;
pub mod invitations;

use core_outbox::{EmitError, Emitter, Event, record_key};
use kn_db::{PlatformTx, TenantId, TenantTx};
use kn_nats::config::subject;
use kn_nats::{EventContext, event_types};
use kn_outbox::{EventScope, PartitionKey, PendingReceipt, Subject};

pub use kn_nats::config::{
    ConfigChange, ConfigChanged, ConfigDelivery, ConfigDispatcher, ConfigRegistry, ConfigSubscription, HandlerError,
    local_echo,
};
pub use kn_outbox::OutboxReceipt;

/// Enqueues `changed` as a tenant event of `tx`'s tenant on
/// `kn.config.<collection>.changed.<tenantId>`, partitioned like the write's record event
/// (tenant, collection, recordId). Over `events.max-payload-bytes` it fails, and so does the
/// write (C10).
pub async fn emit_config_changed(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    context: &EventContext,
    changed: ConfigChanged,
) -> Result<PendingReceipt, EmitError> {
    let tenant = tx.tenant();
    let event = Event {
        subject: Subject::new(subject(&changed.collection, Some(tenant)))?,
        key: record_key(tenant, &changed.collection, changed.record_id),
        event_type: event_types::CONFIG_CHANGED,
        org_node: None,
        payload: changed,
    };
    emitter.emit(tx, context, event).await
}

/// [`emit_config_changed`] from a platform transaction (C25, C27): `EventScope::Tenant(t)` is
/// tenant `t`'s event, the same one its own write would emit; `EventScope::Platform` is one
/// platform event on `kn.config.<resource>.changed` (no tenant token, `tenantId` `null`),
/// partitioned by (resource, recordId).
pub async fn emit_platform_config_changed(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    scope: EventScope,
    context: &EventContext,
    changed: ConfigChanged,
) -> Result<PendingReceipt, EmitError> {
    let (tenant, key) = match scope {
        EventScope::Tenant(tenant) => (Some(tenant), record_key(tenant, &changed.collection, changed.record_id)),
        EventScope::Platform => (
            None,
            PartitionKey::new([changed.collection.clone(), changed.record_id.to_string()]),
        ),
    };
    let event = Event {
        subject: Subject::new(subject(&changed.collection, tenant))?,
        key,
        event_type: event_types::CONFIG_CHANGED,
        org_node: None,
        payload: changed,
    };
    emitter.emit_platform(tx, scope, context, event).await
}

/// [`emit_platform_config_changed`] of many events of `tenant`, in order: the same events, written
/// in a few statements.
pub async fn emit_platform_config_changes(
    emitter: &Emitter,
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    context: &EventContext,
    changes: Vec<ConfigChanged>,
) -> Result<Vec<PendingReceipt>, EmitError> {
    let events = changes
        .into_iter()
        .map(|changed| {
            Ok(Event {
                subject: Subject::new(subject(&changed.collection, Some(tenant)))?,
                key: record_key(tenant, &changed.collection, changed.record_id),
                event_type: event_types::CONFIG_CHANGED,
                org_node: None,
                payload: changed,
            })
        })
        .collect::<Result<Vec<_>, EmitError>>()?;
    emitter.emit_platform_all(tx, tenant, context, events).await
}
