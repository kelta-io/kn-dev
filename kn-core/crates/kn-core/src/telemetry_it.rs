//! Kn-dev spec p5/17 C5: tenant work outside a request is stamped where it starts. The job run
//! and delivery bodies are `records_it::telemetry`'s, the internal call's
//! `authz_it::telemetry`'s; the cross-tenant loop is the outbox relay's, here.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::testing::TestOutbox;
use kn_outbox::{
    AckFuture, EventScope, OutboxMessage, OutgoingMessage, PUBLISH_SPAN, PartitionKey, PublishAck, PublishFailure,
    Publisher, Relay, RelaySettings, Subject,
};
use kn_telemetry::testing::Traced;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

#[sqlx::test(migrations = false)]
async fn job_run_span_carries_its_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::records_it::telemetry::job_run_span_carries_its_tenant(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn consumer_delivery_spans_carry_their_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::records_it::telemetry::consumer_delivery_spans_carry_their_tenant(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_report_run_is_stamped(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::records_it::telemetry::a_report_run_is_stamped(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_report_ai_job_is_stamped(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::report_ai::a_report_ai_job_is_stamped(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn internal_call_naming_a_tenant_is_stamped_after_its_check(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::telemetry::internal_call_naming_a_tenant_is_stamped_after_its_check(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_mail_preview_leaves_nothing_in_a_span(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::telemetry::a_mail_preview_leaves_nothing_in_a_span(pool, connect).await;
}

/// A publisher that acknowledges every message.
#[derive(Default)]
struct Acks(Mutex<usize>);

impl Publisher for Acks {
    fn send(&self, _msg: OutgoingMessage) -> BoxFuture<'_, Result<AckFuture, PublishFailure>> {
        *self.0.lock().unwrap() += 1;
        let ack: AckFuture = futures::future::ready(Ok(PublishAck { duplicate: false })).boxed();
        futures::future::ready(Ok(ack)).boxed()
    }
}

fn message(key: &str) -> OutboxMessage {
    OutboxMessage::new(
        Subject::new("kn.test.telemetry").unwrap(),
        &b"{}"[..],
        PartitionKey::new([key]),
    )
}

/// The relay's batch runs in one platform transaction across tenants; each row's publish span
/// carries its own row's tenant, and a platform row's none.
#[sqlx::test(migrations = false)]
async fn cross_tenant_loop_stamps_each_unit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let traced = Traced::new();
    let _default = tracing::dispatcher::set_default(traced.dispatch());
    let t = TestOutbox::provision(pool, connect).await;
    let (a, b) = (t.tenant("telemetry-a").await, t.tenant("telemetry-b").await);
    for scope in [&a, &b] {
        let mut tx =
            t.db.begin_tenant(scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        // One partition key: both rows in one batch of one partition.
        let pending = t.outbox.enqueue(&mut tx, message("one")).await.unwrap();
        t.outbox.commit(tx, vec![pending]).await.unwrap();
    }
    let mut tx = t.db.begin_platform("test: platform enqueue").await.unwrap();
    let pending = t
        .outbox
        .enqueue_platform(&mut tx, EventScope::Platform, message("one"))
        .await
        .unwrap();
    t.outbox.commit_platform(tx, vec![pending]).await.unwrap();

    let acks = Arc::new(Acks::default());
    let relay = Relay::new(&t.db, t.outbox.clone(), acks.clone(), RelaySettings::default());
    let barrier = relay.capture_startup().await.unwrap();
    relay.drain_startup(barrier).await.unwrap();
    assert_eq!(*acks.0.lock().unwrap(), 3);

    let tenants: Vec<Option<String>> = traced
        .spans()
        .into_iter()
        .filter(|span| span.name == PUBLISH_SPAN)
        .map(|span| {
            span.attributes
                .iter()
                .find(|kv| kv.key.as_str() == kn_telemetry::tenant::ATTRIBUTE)
                .map(|kv| kv.value.to_string())
        })
        .collect();
    assert_eq!(tenants.len(), 3, "{tenants:?}");
    let stamped: BTreeSet<_> = tenants.iter().flatten().cloned().collect();
    let expected: BTreeSet<_> = [a.id().as_uuid().to_string(), b.id().as_uuid().to_string()].into();
    assert_eq!(stamped, expected);
    assert_eq!(
        tenants.iter().filter(|t| t.is_none()).count(),
        1,
        "the platform row has none"
    );
    assert_eq!(kn_telemetry::tenant::conflicts(), 0, "no span saw two tenants");
}
