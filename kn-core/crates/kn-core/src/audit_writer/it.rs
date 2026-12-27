//! Writer integration tests (spec p2/11 → Test map, C4, C11, C15).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use kn_audit::details::{PlatformAdminGranted, TenantCreated};
use kn_audit::{Actor, AuditEvent, PlatformActor, Target};
use kn_nats::headers::{OUTBOX_SEQ, TENANT_ID};
use kn_nats::work::{DeadLetter, WorkFailure, WorkHandler, WorkMessage};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::{CONSUMER, RECEIPT_BYTES};
use crate::audit::it::{Fixture, admin_revoke, pat_created, platform_admin_event};

/// Hands `message` to the writer as the runtime would: a permanent failure is filed.
async fn settle(f: &Fixture, message: &WorkMessage) -> Result<(), String> {
    match f.writer.handle(message).await {
        Ok(()) => Ok(()),
        Err(WorkFailure::Permanent(error)) => {
            let letter = DeadLetter {
                consumer: CONSUMER.to_owned(),
                stream: "KN_AUDIT",
                message: message.clone(),
                last_error: error.clone(),
            };
            f.writer.dead_letter(&letter).await.unwrap();
            Err(error)
        }
        Err(WorkFailure::Transient(error) | WorkFailure::Retry { error, .. }) => panic!("transient: {error}"),
    }
}

fn set_header(message: &mut WorkMessage, name: &str, value: Option<&str>) {
    message.headers.retain(|(key, _)| key != name);
    if let Some(value) = value {
        message.headers.push((name.to_owned(), value.to_owned()));
    }
}

fn edit(message: &mut WorkMessage, change: impl FnOnce(&mut Value)) {
    let mut body: Value = serde_json::from_slice(&message.payload).unwrap();
    change(&mut body);
    message.payload = serde_json::to_vec(&body).unwrap().into();
}

async fn one(f: &Fixture) -> WorkMessage {
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    f.messages(&f.a).await.remove(0)
}

async fn dead_tenant(f: &Fixture) -> i64 {
    f.count("SELECT count(*) FROM event_dead_letter").await
}

async fn dead_platform(f: &Fixture) -> i64 {
    f.count("SELECT count(*) FROM platform_event_dead_letter").await
}

#[sqlx::test(migrations = false)]
async fn duplicate_event_is_stored_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let message = one(&f).await;
    settle(&f, &message).await.unwrap();
    settle(&f, &message).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 1);
    assert_eq!(f.count("SELECT count(*) FROM audit_receipt").await, 1);
}

/// Kn-dev spec p5/01 C18: an event a delegated request caused stores `actor.via`'s principal
/// in `actor_via_id`; one without `via` stores `NULL`.
#[sqlx::test(migrations = false)]
async fn a_delegated_event_stores_actor_via(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let plain = one(&f).await;
    settle(&f, &plain).await.unwrap();
    let principal = Uuid::now_v7();
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    let mut delegated = f.messages(&f.a).await.pop().unwrap();
    edit(&mut delegated, |body| {
        body["payload"]["actor"]["via"] = json!({"type": "module", "userId": principal});
    });
    settle(&f, &delegated).await.unwrap();
    assert_eq!(
        f.count("SELECT count(*) FROM audit_event WHERE actor_via_id IS NULL")
            .await,
        1
    );
    let stored: Vec<Option<Uuid>> =
        sqlx::query_scalar("SELECT actor_via_id FROM audit_event WHERE actor_via_id IS NOT NULL")
            .fetch_all(&mut f.tdb.admin().await)
            .await
            .unwrap();
    assert_eq!(stored, vec![Some(principal)]);
}

/// A second body under a stored id is refused and overwrites nothing.
#[sqlx::test(migrations = false)]
async fn conflicting_replay_is_dead_lettered_without_overwrite(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let message = one(&f).await;
    settle(&f, &message).await.unwrap();
    let mut other = message.clone();
    edit(&mut other, |body| body["correlationId"] = json!("another"));
    other.stream_seq += 1;
    settle(&f, &other).await.unwrap_err();
    assert_eq!(dead_tenant(&f).await, 1);
    assert_eq!(
        f.count("SELECT count(*) FROM audit_event WHERE correlation_id IS NULL")
            .await,
        1
    );
}

#[sqlx::test(migrations = false)]
async fn unknown_type_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut message = one(&f).await;
    edit(&mut message, |body| body["eventType"] = json!("not.a-type"));
    message.subject = format!("kn.audit.{}.not.a-type", f.a.uuid());
    settle(&f, &message).await.unwrap_err();
    assert_eq!(dead_tenant(&f).await, 1);
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 0);
}

/// A catalog entry that is not an audit entry never reaches the log.
#[sqlx::test(migrations = false)]
async fn non_audit_type_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let entry = kn_audit::catalog::file_entries()
        .unwrap()
        .into_iter()
        .find(|entry| !entry.audit)
        .unwrap();
    let mut message = one(&f).await;
    edit(&mut message, |body| body["eventType"] = json!(entry.event_type));
    message.subject = format!("kn.audit.{}.{}", f.a.uuid(), entry.event_type);
    settle(&f, &message).await.unwrap_err();
    assert_eq!(dead_tenant(&f).await, 1);
}

/// The copy the pending pass publishes `interval` intervals later: the same event under a new stream
/// sequence and a new relay sequence.
fn republished(message: &WorkMessage, interval: u64) -> WorkMessage {
    let mut copy = message.clone();
    copy.stream_seq += interval;
    set_header(&mut copy, OUTBOX_SEQ, Some(&(1000 + interval).to_string()));
    copy
}

/// A refused event has no receipt, so its source re-publishes it every interval: that adds attempts
/// to its one dead letter, never a row, and the source's evidence stays.
#[sqlx::test(migrations = false)]
async fn a_refused_event_keeps_one_dead_letter_across_republications(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut message = one(&f).await;
    edit(&mut message, |body| {
        body["payload"]["details"] = json!({"unknown": true})
    });
    for interval in 0..5 {
        settle(&f, &republished(&message, interval)).await.unwrap_err();
    }
    assert_eq!(dead_tenant(&f).await, 1);
    let (attempts, seq, retried): (i32, i64, bool) =
        sqlx::query_as("SELECT attempts, stream_seq, last_attempt_at IS NOT NULL FROM event_dead_letter")
            .fetch_one(&mut f.tdb.admin().await)
            .await
            .unwrap();
    assert_eq!((attempts, retried), (5, true));
    assert_eq!(seq, i64::try_from(message.stream_seq).unwrap() + 4);
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 1);
}

/// The same in the platform table.
#[sqlx::test(migrations = false)]
async fn a_refused_platform_event_keeps_one_dead_letter(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut message = f.platform_messages().await.remove(0);
    edit(&mut message, |body| {
        body["payload"]["details"] = json!({"unknown": true})
    });
    for interval in 0..5 {
        settle(&f, &republished(&message, interval)).await.unwrap_err();
    }
    assert_eq!(dead_platform(&f).await, 1);
    assert_eq!(
        f.count("SELECT attempts::bigint FROM platform_event_dead_letter").await,
        5
    );
}

/// The ack lost after the insert: the same stream message comes back and changes nothing.
#[sqlx::test(migrations = false)]
async fn a_redelivered_refusal_is_counted_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut message = one(&f).await;
    edit(&mut message, |body| {
        body["payload"]["details"] = json!({"unknown": true})
    });
    settle(&f, &message).await.unwrap_err();
    settle(&f, &message).await.unwrap_err();
    assert_eq!(f.count("SELECT attempts::bigint FROM event_dead_letter").await, 1);
}

/// A tenant that does not agree cannot be trusted, so the evidence goes to the platform table.
#[sqlx::test(migrations = false)]
async fn tenant_mismatch_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut message = one(&f).await;
    let other = f.b.uuid().to_string();
    set_header(&mut message, TENANT_ID, Some(&other));
    settle(&f, &message).await.unwrap_err();
    assert_eq!(dead_platform(&f).await, 1);
    assert_eq!(dead_tenant(&f).await, 0);
}

/// Every `check_tenant` discard shape is evidence here, never a silent ack.
#[sqlx::test(migrations = false)]
async fn every_discard_verdict_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let base = one(&f).await;
    let mut cases = Vec::new();
    let mut missing = base.clone();
    set_header(&mut missing, TENANT_ID, None);
    cases.push(missing);
    let mut not_uuid = base.clone();
    set_header(&mut not_uuid, TENANT_ID, Some("not-a-uuid"));
    cases.push(not_uuid);
    let mut no_body_tenant = base.clone();
    edit(&mut no_body_tenant, |body| body["tenantId"] = Value::Null);
    cases.push(no_body_tenant);
    let mut not_envelope = base.clone();
    not_envelope.payload = b"not json".to_vec().into();
    cases.push(not_envelope);
    let mut undeclared = base.clone();
    undeclared.subject = "kn.other.subject".to_owned();
    cases.push(undeclared);
    let count = cases.len() as i64;
    for (seq, mut case) in cases.into_iter().enumerate() {
        case.stream_seq = 100 + seq as u64;
        settle(&f, &case).await.unwrap_err();
    }
    assert_eq!(dead_platform(&f).await + dead_tenant(&f).await, count);
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 0);
}

#[sqlx::test(migrations = false)]
async fn platform_event_goes_to_the_platform_table(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // Provisioning the fixture's two tenants wrote `tenant.created`, by the operator.
    for message in f.platform_messages().await {
        settle(&f, &message).await.unwrap();
    }
    assert_eq!(
        f.count(
            "SELECT count(*) FROM platform_audit_event WHERE event_type = 'tenant.created' AND actor_type = 'operator'"
        )
        .await,
        2
    );
    assert_eq!(f.count("SELECT count(*) FROM platform_audit_receipt").await, 2);
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 0);
}

#[sqlx::test(migrations = false)]
async fn producer_not_in_the_entry_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut message = one(&f).await;
    set_header(&mut message, kn_audit::headers::PRODUCER, Some("kn-identity"));
    settle(&f, &message).await.unwrap_err();
    assert_eq!(dead_tenant(&f).await, 1);
}

#[sqlx::test(migrations = false)]
async fn missing_producer_or_schema_version_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let base = one(&f).await;
    let mut no_producer = base.clone();
    set_header(&mut no_producer, kn_audit::headers::PRODUCER, None);
    settle(&f, &no_producer).await.unwrap_err();
    let mut no_schema = base;
    no_schema.stream_seq += 1;
    set_header(&mut no_schema, kn_audit::headers::SCHEMA_VERSION, None);
    settle(&f, &no_schema).await.unwrap_err();
    assert_eq!(dead_tenant(&f).await, 2);
}

/// The paired row is keyed by the event: a crash after it replays onto it. A receipt exists only
/// after both rows, so `STORED` implies both.
#[sqlx::test(migrations = false)]
async fn paired_row_survives_a_crash_between_the_two_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, platform_admin_event(f.b.uuid(), f.b.admin, f.a.admin))
        .await;
    let message = f.messages(&f.a).await.remove(0);
    let received = f.writer.receive(&message).unwrap();
    let actor = received.platform_actor.unwrap();
    f.writer.store_paired(&received, actor, f.a.uuid()).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_receipt").await, 0);
    settle(&f, &message).await.unwrap();
    assert_eq!(
        f.count("SELECT count(*) FROM platform_audit_event WHERE event_type = 'user.status-changed'")
            .await,
        1
    );
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 1);
    assert_eq!(f.count("SELECT count(*) FROM audit_receipt").await, 1);
    // The tenant's row names no platform admin; the platform row does.
    assert_eq!(
        f.count("SELECT count(*) FROM audit_event WHERE actor_type = 'platform-admin' AND actor_id IS NULL")
            .await,
        1
    );
}

#[sqlx::test(migrations = false)]
async fn platform_actor_header_on_another_actor_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut message = one(&f).await;
    let header = PlatformActor {
        home_tenant: f.b.uuid(),
        user: f.b.admin,
    }
    .header();
    set_header(&mut message, kn_audit::headers::PLATFORM_ACTOR, Some(&header));
    settle(&f, &message).await.unwrap_err();
    assert_eq!(dead_tenant(&f).await, 1);
}

#[sqlx::test(migrations = false)]
async fn platform_admin_without_the_header_is_dead_lettered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, platform_admin_event(f.b.uuid(), f.b.admin, f.a.admin))
        .await;
    let mut message = f.messages(&f.a).await.remove(0);
    set_header(&mut message, kn_audit::headers::PLATFORM_ACTOR, None);
    settle(&f, &message).await.unwrap_err();
    assert_eq!(dead_tenant(&f).await, 1);
    assert_eq!(
        f.count("SELECT count(*) FROM platform_audit_event WHERE event_type = 'user.status-changed'")
            .await,
        0
    );
}

/// C15 (storage): the row, the receipt and the usage land in one transaction, and a replay adds
/// nothing.
#[sqlx::test(migrations = false)]
async fn usage_counts_rows_receipts_and_keys_in_the_insert_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let message = one(&f).await;
    settle(&f, &message).await.unwrap();
    settle(&f, &message).await.unwrap();
    let expected = message.payload.len() as i64 + RECEIPT_BYTES;
    assert_eq!(f.count("SELECT stored_bytes FROM audit_storage_usage").await, expected);
    assert_eq!(f.count("SELECT stored_rows FROM audit_storage_usage").await, 1);
    let _ = admin_revoke(f.a.admin, Uuid::now_v7());
}

/// The typed platform details the writer accepts, as the grant path builds them.
#[test]
fn platform_entries_build() {
    let id = Uuid::now_v7();
    AuditEvent::builder("tenant.created")
        .actor(Actor::operator())
        .target(Some(Target::new("tenant", id.to_string(), None)))
        .details(&TenantCreated { parent_tenant_id: None })
        .build_platform()
        .unwrap();
    AuditEvent::builder("platform-admin.granted")
        .actor(Actor::platform_admin_of(id, id))
        .target(Some(Target::new("user", id.to_string(), None)))
        .details(&PlatformAdminGranted { grantee_tenant_id: id })
        .build_platform()
        .unwrap();
}

/// The copies on `KELTA_EVENTS` waiting in core's outbox (spec p3/09 C5).
async fn copies(f: &Fixture) -> Vec<(Uuid, Uuid, String, Vec<u8>)> {
    let mut admin = f.tdb.admin().await;
    sqlx::query_as("SELECT id, tenant_id, kind, payload FROM outbox WHERE kind LIKE 'kelta.event.%' ORDER BY seq")
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

/// Spec p3/09 C5, D1: the stored event of a triggerable entry is enqueued on `KELTA_EVENTS`, as
/// received and under its own id, in the transaction that stores its row: when the copy fails,
/// the row is not stored either.
#[sqlx::test(migrations = false)]
async fn a_triggerable_event_is_copied_in_the_storing_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let message = one(&f).await;
    f.admin("ALTER TABLE event_type RENAME COLUMN triggerable TO triggerable_gone")
        .await;
    assert!(matches!(
        f.writer.handle(&message).await,
        Err(WorkFailure::Transient(_))
    ));
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 0);
    assert_eq!(f.count("SELECT count(*) FROM audit_receipt").await, 0);
    assert!(copies(&f).await.is_empty());
    f.admin("ALTER TABLE event_type RENAME COLUMN triggerable_gone TO triggerable")
        .await;
    settle(&f, &message).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 1);
    let copies = copies(&f).await;
    assert_eq!(copies.len(), 1);
    let (id, tenant, subject, payload) = &copies[0];
    assert_eq!(Some(*id), message.message_id);
    assert_eq!(*tenant, f.a.uuid());
    assert_eq!(subject, &format!("kelta.event.{}.pat.created", f.a.uuid()));
    assert_eq!(payload.as_slice(), message.payload.as_ref());
}

/// Spec p3/09 C5: a replay stores nothing and copies nothing; neither does a refused event.
#[sqlx::test(migrations = false)]
async fn a_duplicate_or_refused_event_is_not_copied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let message = one(&f).await;
    settle(&f, &message).await.unwrap();
    settle(&f, &message).await.unwrap();
    let mut conflicting = message.clone();
    edit(&mut conflicting, |body| body["correlationId"] = json!("another"));
    conflicting.stream_seq += 1;
    settle(&f, &conflicting).await.unwrap_err();
    let mut foreign = one(&f).await;
    set_header(&mut foreign, TENANT_ID, Some(&f.b.uuid().to_string()));
    settle(&f, &foreign).await.unwrap_err();
    assert_eq!(copies(&f).await.len(), 1);
}

/// Spec p3/09 C2, C5: the tenant's `event_type` row decides; an entry that is not triggerable is
/// stored and not copied.
#[sqlx::test(migrations = false)]
async fn an_entry_that_is_not_triggerable_is_not_copied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.admin("UPDATE event_type SET triggerable = false WHERE name = 'pat.created'")
        .await;
    let message = one(&f).await;
    settle(&f, &message).await.unwrap();
    assert_eq!(f.count("SELECT count(*) FROM audit_event").await, 1);
    assert!(copies(&f).await.is_empty());
}
