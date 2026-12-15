//! Runtime queue settlement and durable intent recovery. Malformed inputs require durable
//! secret-free quarantine before TERM; dependency/full-store failures retain source work.
use super::{
    automatic, dispatch,
    quarantine::{self, Category, Reason},
    queue,
    trigger::Candidate,
};
use async_nats::jetstream::{self, AckKind};
use futures::StreamExt as _;
use kn_db::TenantId;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

// Retain payload bytes through the closed envelope decoder: decoding into Value first would
// silently collapse duplicate members before the strict creation/wake decoders see them.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Frame {
    event_id: Uuid,
    event_type: String,
    tenant_id: Option<Uuid>,
    #[serde(rename = "correlationId")]
    _correlation_id: Option<String>,
    #[serde(rename = "userId")]
    _user_id: Option<Uuid>,
    // The node the event is about (kn-dev spec p9/06 R36): every tenant envelope carries it. It is
    // not authority here, like the rest of the source context, but the closed decoder must admit
    // it or every creation and wake is quarantined.
    #[serde(rename = "orgNodeId")]
    _org_node_id: Option<Uuid>,
    #[serde(rename = "timestamp")]
    _timestamp: jiff::Timestamp,
    payload: Box<serde_json::value::RawValue>,
}
#[derive(Clone, Copy)]
enum Outcome {
    Done,
    Retry,
    Quarantine(Category, Reason),
}
async fn handle(state: &crate::web::Identity, message: &jetstream::Message, deadline: Instant) -> Outcome {
    let creation = message.subject.starts_with("kn.identity.invitation-requested.");
    let (category, bad) = if creation {
        (Category::Creation, Reason::BadCreationEnvelope)
    } else {
        (Category::Delivery, Reason::BadDeliveryEnvelope)
    };
    let controls = state.settings.platform().delivery();
    if message.payload.len() > controls.max_request_bytes {
        return Outcome::Quarantine(category, bad);
    }
    let parsed = || {
        let event: Frame = serde_json::from_slice(&message.payload).ok()?;
        if event.event_id.is_nil() {
            return None;
        }
        let tenant = event.tenant_id.filter(|id| !id.is_nil())?;
        let header = message.headers.as_ref()?.get(kn_nats::headers::TENANT_ID)?.as_str();
        let header = Uuid::parse_str(header).ok().filter(|id| !id.is_nil())?;
        Some((event, tenant, header))
    };
    let Some((event, tenant, header)) = parsed() else {
        return Outcome::Quarantine(category, bad);
    };
    let bytes = event.payload.get().as_bytes();
    if creation {
        let candidate = match Candidate::parse(
            bytes,
            controls.max_request_bytes,
            &event.event_type,
            tenant,
            header,
            &message.subject,
        ) {
            Ok(value) => value,
            Err(_) => return Outcome::Quarantine(category, bad),
        };
        // Kn-dev spec p9/07 R22: a node invitation's receipt is core's invitation row.
        let receipt = if candidate.origin() == crate::core_client::security::Origin::NodeInvitation {
            state
                .core
                .node_invitation(candidate.tenant(), candidate.operation(), deadline)
                .await
        } else {
            state
                .core
                .creation_receipt(candidate.tenant(), candidate.user(), candidate.operation(), deadline)
                .await
        };
        let receipt = match receipt {
            Ok(value) => value,
            Err(crate::core_client::security::Error::NotFound) => {
                return Outcome::Quarantine(category, Reason::UnknownCreationReceipt);
            }
            Err(_) => return Outcome::Retry,
        };
        let trigger = match candidate.verify(receipt) {
            Ok(value) => value,
            Err(_) => return Outcome::Quarantine(category, Reason::CreationBindingMismatch),
        };
        // Source envelope context is not authority/provenance and is never copied to durable
        // work. Only the receipt-bound closed initiator supplies authenticated source identity.
        match automatic::decide(state, &trigger, deadline, &kn_nats::EventContext::default()).await {
            Ok(_) => Outcome::Done,
            Err(_) => Outcome::Retry,
        }
    } else {
        let wake: queue::Wake = match serde_json::from_slice(bytes) {
            Ok(value) => value,
            Err(_) => return Outcome::Quarantine(category, bad),
        };
        if event.event_type != "identity.delivery-requested"
            || wake.schema_version != 1
            || wake.tenant_id != tenant
            || tenant != header
            || wake.intent_id.is_nil()
            || message.subject.as_str() != format!("kn.identity.delivery-requested.{tenant}")
        {
            return Outcome::Quarantine(category, bad);
        }
        let Ok(tenant) = TenantId::from_uuid(tenant) else {
            return Outcome::Quarantine(category, bad);
        };
        match dispatch::attempt(state, tenant, wake.intent_id, deadline).await {
            Ok(()) => Outcome::Done,
            Err(_) => Outcome::Retry,
        }
    }
}
/// Runs one shared durable consumer plus the retained-intent poller. Cancellation owns/drops
/// the entire in-flight operation, including its SQL transaction; no detached handoff task.
pub async fn run(
    state: &crate::web::Identity,
    js: &jetstream::Context,
    cancel: CancellationToken,
) -> Result<(), &'static str> {
    tokio::try_join!(consume(state, js, cancel.clone()), recover_loop(state, cancel))?;
    Ok(())
}
async fn consume(
    state: &crate::web::Identity,
    js: &jetstream::Context,
    cancel: CancellationToken,
) -> Result<(), &'static str> {
    use jetstream::consumer::{AckPolicy, DeliverPolicy, pull};
    let controls = state.settings.platform().delivery();
    let stream = js
        .get_stream(queue::NAME)
        .await
        .map_err(|_| "identity work stream unavailable")?;
    let wanted = pull::Config {
        durable_name: Some(queue::CONSUMER.to_owned()),
        ack_policy: AckPolicy::Explicit,
        deliver_policy: DeliverPolicy::All,
        ack_wait: controls.decision_deadline.saturating_add(controls.retry_delay),
        max_ack_pending: i64::try_from(controls.batch_size).map_err(|_| "identity work consumer bounds")?,
        ..Default::default()
    };
    let mut consumer = stream
        .get_or_create_consumer(queue::CONSUMER, wanted.clone())
        .await
        .map_err(|_| "identity work consumer unavailable")?;
    let found = &consumer.cached_info().config;
    if found.ack_policy != AckPolicy::Explicit
        || found.deliver_policy != DeliverPolicy::All
        || found.durable_name.as_deref() != Some(queue::CONSUMER)
        || !found.filter_subject.is_empty()
        || !found.filter_subjects.is_empty()
        || found.max_deliver > 0
        || !found.inactive_threshold.is_zero()
    {
        return Err("identity work consumer requires preserving operator repair");
    }
    // These mutable operational bounds can be repaired without replacing/deleting work.
    if found.max_ack_pending != wanted.max_ack_pending || found.ack_wait != wanted.ack_wait {
        consumer = stream
            .update_consumer(wanted.clone())
            .await
            .map_err(|_| "identity work consumer bounds unavailable")?;
    }
    let mut messages = consumer
        .messages()
        .await
        .map_err(|_| "identity work consumer unavailable")?;
    loop {
        let controls = state.settings.platform().delivery();
        if i64::try_from(controls.batch_size).ok() != Some(wanted.max_ack_pending)
            || controls.decision_deadline.saturating_add(controls.retry_delay) != wanted.ack_wait
        {
            return Err("identity work consumer operational bounds changed");
        }
        tokio::select! {
            ()=cancel.cancelled()=>return Ok(()),
            next=messages.next()=> {
                let message=next.ok_or("identity work consumer ended")?.map_err(|_|"identity work consumer unavailable")?;
                // No broker identity => no ACK/TERM, even for an otherwise valid envelope.
                if quarantine::BrokerIdentity::from_message(&message).is_err() { continue; }
                let deadline=Instant::now()+controls.decision_deadline;
                let outcome=tokio::select! {
                    ()=cancel.cancelled()=>return Ok(()),
                    result=tokio::time::timeout_at(deadline,handle(state,&message,deadline))=>result.unwrap_or(Outcome::Retry),
                };
                match outcome {
                    Outcome::Done=> { let _=tokio::time::timeout_at(deadline,message.double_ack()).await; }
                    Outcome::Retry=> { let _=tokio::time::timeout_at(deadline,message.ack_with(AckKind::Nak(Some(controls.retry_delay)))).await; }
                    Outcome::Quarantine(category,reason)=> { let _=quarantine::settle(js,&message,category,reason,&controls,deadline).await; }
                }
            }
        }
    }
}
// Recovery owns a separate cancellable future so one bounded slow dependency cannot block
// broker progress. One intent per tick and a per-tenant rotating ID cursor prevent the same
// low-ID retry set from monopolizing later tenants or later intents.
async fn recover_loop(state: &crate::web::Identity, cancel: CancellationToken) -> Result<(), &'static str> {
    let mut cursor = std::collections::HashMap::<Uuid, Uuid>::new();
    let mut tenant_after = Uuid::nil();
    loop {
        let mut tenants = state.tenants.all();
        tenants.sort_unstable_by_key(|t| t.id);
        cursor.retain(|id, _| tenants.binary_search_by_key(id, |t| t.id).is_ok());
        let next = tenants.iter().find(|t| t.id > tenant_after).or_else(|| tenants.first());
        if let Some(next) = next {
            tenant_after = next.id;
            if let Ok(tenant) = TenantId::from_uuid(next.id) {
                let after = cursor.get(&next.id).copied().unwrap_or_default();
                let operation = recover_one(state, tenant, after);
                let id = tokio::select! { ()=cancel.cancelled()=>return Ok(()), id=operation=>id };
                cursor.insert(next.id, id.unwrap_or_default());
            }
        }
        tokio::select! { ()=cancel.cancelled()=>return Ok(()), ()=tokio::time::sleep(state.settings.platform().delivery().poll)=>{} }
    }
}
async fn recover_one(state: &crate::web::Identity, tenant: TenantId, after: Uuid) -> Option<Uuid> {
    let controls = state.settings.platform().delivery();
    let deadline = Instant::now() + controls.decision_deadline;
    let row=tokio::time::timeout_at(deadline,async {
        let scope=crate::store::scope(tenant);
        let mut tx=state.db.begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:delivery/worker")).await.map_err(|_|())?;
        tx.bound_security_deadline(deadline).map_err(|_|())?;
        let id:Option<Uuid>=sqlx::query_scalar("SELECT id FROM identity.delivery_intent WHERE tenant_id=$1 AND id>$2 AND ((state IN ('PENDING','RETRYING') AND (next_attempt_at<=clock_timestamp() OR expires_at<=clock_timestamp())) OR (state='ACCEPTED' AND sealed_request IS NOT NULL)) ORDER BY id LIMIT 1")
            .bind(tenant.as_uuid()).bind(after).fetch_optional(tx.conn()).await.map_err(|_|())?;
        tx.rollback().await.map_err(|_|())?;
        Ok::<_,()>(id)
    }).await.ok()?.ok()??;
    // A failed/slow row advances the cursor as well: retry never excludes it permanently,
    // and wrapping the tenant's cursor on the next empty range eventually retries it.
    let _ = dispatch::attempt(state, tenant, row, deadline).await;
    Some(row)
}

#[cfg(test)]
mod tests {
    #[test]
    fn envelope_preserves_duplicate_payload_members_for_closed_decoder() {
        let tenant = uuid::Uuid::from_u128(1);
        let raw = format!(
            r#"{{"eventId":"{}","eventType":"identity.delivery-requested","tenantId":"{tenant}","correlationId":null,"userId":null,"timestamp":"2026-11-03T00:00:00Z","payload":{{"schemaVersion":1,"tenantId":"{tenant}","intentId":"{}","intentId":"{}"}}}}"#,
            uuid::Uuid::now_v7(),
            uuid::Uuid::from_u128(2),
            uuid::Uuid::from_u128(3)
        );
        let frame: super::Frame = serde_json::from_str(&raw).unwrap_or_else(|_| panic!("closed envelope fixture"));
        assert!(serde_json::from_str::<super::queue::Wake>(frame.payload.get()).is_err());
    }

    #[test]
    fn envelope_admits_the_event_node_and_still_refuses_an_unknown_member() {
        let tenant = uuid::Uuid::from_u128(1);
        let at = |extra: &str| {
            format!(
                r#"{{"eventId":"{}","eventType":"identity.delivery-requested","tenantId":"{tenant}","orgNodeId":"{tenant}","correlationId":null,"userId":null,"timestamp":"2026-11-03T00:00:00Z"{extra},"payload":{{}}}}"#,
                uuid::Uuid::now_v7(),
            )
        };
        assert!(serde_json::from_str::<super::Frame>(&at("")).is_ok());
        assert!(serde_json::from_str::<super::Frame>(&at(r#","unknown":1"#)).is_err());
    }
}
