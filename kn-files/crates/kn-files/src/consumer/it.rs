//! The record-delete consumer against the integration stack (kn-dev spec p6/04 C11).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::RecordDeletes;
use crate::it::{PDF, Stack};
use bytes::Bytes;
use kn_nats::headers::TENANT_ID;
use kn_nats::work::WorkMessage;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

fn change(tenant: Uuid, collection: &str, record: &str, kind: &str, event: Uuid) -> WorkMessage {
    WorkMessage {
        subject: format!("kelta.record.changed.{tenant}.{collection}"),
        headers: vec![(TENANT_ID.to_owned(), tenant.to_string())],
        payload: Bytes::from(
            serde_json::to_vec(&json!({
                "eventId": event,
                "tenantId": tenant,
                "payload": {"collectionName": collection, "recordId": record, "changeType": kind},
            }))
            .unwrap(),
        ),
        message_id: Some(event),
        stream_seq: 1,
        deliveries: 1,
    }
}

async fn counts(s: &Stack) -> (i64, i64) {
    let mut admin = s.tdb.admin().await;
    let deleting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM files.attachment WHERE status = 'DELETING'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    let events: i64 = sqlx::query_scalar("SELECT count(*) FROM files.outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    (deleting, events)
}

/// C11: a `DELETED` change moves every row of its parent, and only those, to `DELETING` with an
/// event each, in the event's tenant; a redelivery finds nothing left to change.
#[sqlx::test(migrations = false)]
async fn a_deleted_record_marks_its_rows_deleting_once(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = Stack::new(pool, connect).await;
    let (r1, r2) = (Uuid::now_v7().to_string(), Uuid::now_v7().to_string());
    let a = s.stored("cases", &r1, PDF).await;
    let b = s.create("cases", &r1, PDF).await;
    let other = s.stored("cases", &r2, PDF).await;
    let elsewhere = s.stored("notes", &r1, PDF).await;
    let handler = RecordDeletes::new(s.files.clone());
    let (_, before) = counts(&s).await;
    let message = change(s.tenant.as_uuid(), "cases", &r1, "DELETED", Uuid::now_v7());
    let mut ids = handler.handle_one(&message).await.unwrap();
    ids.sort();
    let mut expected = vec![a.id, b.id];
    expected.sort();
    assert_eq!(ids, expected);
    for id in [a.id, b.id] {
        assert_eq!(s.status(id).await.as_deref(), Some("DELETING"));
    }
    for id in [other.id, elsewhere.id] {
        assert_eq!(s.status(id).await.as_deref(), Some("STORED"));
    }
    let (deleting, after) = counts(&s).await;
    assert_eq!((deleting, after - before), (2, 2));
    let again = WorkMessage {
        deliveries: 2,
        ..message
    };
    assert!(handler.handle_one(&again).await.unwrap().is_empty());
    assert_eq!(counts(&s).await, (2, after));
    // Another tenant's delete of the same ids changes nothing here.
    let foreign = change(s.other.as_uuid(), "cases", &r2, "DELETED", Uuid::now_v7());
    assert!(handler.handle_one(&foreign).await.unwrap().is_empty());
    assert_eq!(s.status(other.id).await.as_deref(), Some("STORED"));
}

/// C11: `CREATED`, `UPDATED` and a message whose tenant does not agree are acked with no table
/// touched.
#[sqlx::test(migrations = false)]
async fn other_changes_touch_no_table(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let r1 = Uuid::now_v7().to_string();
    let row = s.stored("cases", &r1, PDF).await;
    let handler = RecordDeletes::new(s.files.clone());
    let before = counts(&s).await;
    let tenant = s.tenant.as_uuid();
    let mut disagreeing = change(tenant, "cases", &r1, "DELETED", Uuid::now_v7());
    disagreeing.headers = vec![(TENANT_ID.to_owned(), s.other.as_uuid().to_string())];
    let mut unreadable = change(tenant, "cases", &r1, "DELETED", Uuid::now_v7());
    unreadable.payload = Bytes::from_static(b"{");
    for message in [
        change(tenant, "cases", &r1, "CREATED", Uuid::now_v7()),
        change(tenant, "cases", &r1, "UPDATED", Uuid::now_v7()),
        disagreeing,
        unreadable,
    ] {
        assert!(handler.handle_one(&message).await.unwrap().is_empty());
    }
    assert_eq!(counts(&s).await, before);
    assert_eq!(s.status(row.id).await.as_deref(), Some("STORED"));
}

fn records_message(kind: &str, tenant: Uuid, collection: &str, ids: &[&str]) -> WorkMessage {
    let event = Uuid::now_v7();
    WorkMessage {
        subject: format!("kelta.record.{kind}.{tenant}.{collection}"),
        headers: vec![(TENANT_ID.to_owned(), tenant.to_string())],
        payload: Bytes::from(
            serde_json::to_vec(&json!({
                "eventId": event,
                "eventType": format!("records.{kind}"),
                "tenantId": tenant,
                "orgNodeId": tenant,
                "occurredAt": "2026-12-13T00:00:00Z",
                "payload": {"collection": collection, "ids": ids, "offboarding": Uuid::now_v7()},
            }))
            .unwrap(),
        ),
        message_id: Some(event),
        stream_seq: 1,
        deliveries: 1,
    }
}

/// p9/12 R47: a `records.erased` with two ids of one collection moves both parents' rows to
/// `DELETING` with an event each, as a `DELETED` change of each would, and nothing else; a
/// redelivery finds nothing left to change.
#[sqlx::test(migrations = false)]
async fn records_erased_deletes_each_parent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let s = Stack::new(pool, connect).await;
    let (r1, r2, r3) = (
        Uuid::now_v7().to_string(),
        Uuid::now_v7().to_string(),
        Uuid::now_v7().to_string(),
    );
    let a = s.stored("cases", &r1, PDF).await;
    let b = s.create("cases", &r1, PDF).await;
    let c = s.stored("cases", &r2, PDF).await;
    let kept = s.stored("cases", &r3, PDF).await;
    let elsewhere = s.stored("notes", &r1, PDF).await;
    let handler = RecordDeletes::new(s.files.clone());
    let (_, before) = counts(&s).await;
    let message = records_message("erased", s.tenant.as_uuid(), "cases", &[&r1, &r2]);
    let mut ids = handler.handle_one(&message).await.unwrap();
    ids.sort();
    let mut expected = vec![a.id, b.id, c.id];
    expected.sort();
    assert_eq!(ids, expected);
    for id in [a.id, b.id, c.id] {
        assert_eq!(s.status(id).await.as_deref(), Some("DELETING"));
    }
    for id in [kept.id, elsewhere.id] {
        assert_eq!(s.status(id).await.as_deref(), Some("STORED"));
    }
    let mut admin = s.tdb.admin().await;
    let reasons: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT delete_reason FROM files.attachment WHERE status = 'DELETING'",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(reasons, ["parent-deleted"]);
    let (deleting, after) = counts(&s).await;
    assert_eq!((deleting, after - before), (3, 3));
    let again = WorkMessage {
        deliveries: 2,
        ..message
    };
    assert!(handler.handle_one(&again).await.unwrap().is_empty());
    assert_eq!(counts(&s).await, (3, after));
    // Another tenant's erasure of the same ids changes nothing here.
    let foreign = records_message("erased", s.other.as_uuid(), "cases", &[&r3]);
    assert!(handler.handle_one(&foreign).await.unwrap().is_empty());
    assert_eq!(s.status(kept.id).await.as_deref(), Some("STORED"));
}

/// p10/08 R15: an erasure's `records.erased` acts only when `attachments` is `true`; `false` leaves
/// the parent's attachments in place, still stored.
#[sqlx::test(migrations = false)]
async fn records_erased_acts_only_when_attachments_is_true(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let s = Stack::new(pool, connect).await;
    let (keep, go) = (Uuid::now_v7().to_string(), Uuid::now_v7().to_string());
    let kept = s.stored("cases", &keep, PDF).await;
    let gone = s.stored("cases", &go, PDF).await;
    let handler = RecordDeletes::new(s.files.clone());
    let erasure = |ids: &[&str], attachments: bool| {
        let mut message = records_message("erased", s.tenant.as_uuid(), "cases", ids);
        let mut value: serde_json::Value = serde_json::from_slice(&message.payload).unwrap();
        value["payload"] = json!({"collection": "cases", "ids": ids, "mode": "anonymize", "attachments": attachments,
            "request": Uuid::now_v7()});
        message.payload = Bytes::from(serde_json::to_vec(&value).unwrap());
        message
    };
    assert!(
        handler
            .handle_one(&erasure(&[&keep], false))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(s.status(kept.id).await.as_deref(), Some("STORED"));
    let ids = handler.handle_one(&erasure(&[&go], true)).await.unwrap();
    assert_eq!(ids, vec![gone.id]);
    assert_eq!(s.status(gone.id).await.as_deref(), Some("DELETING"));
    assert_eq!(s.status(kept.id).await.as_deref(), Some("STORED"));
}

/// p9/12 R47: the durable's filter subjects are `changed` and `erased`, never `purged`, so the
/// broker never delivers a `records.purged`; and one handed to the handler anyway is acked with
/// no table touched.
#[sqlx::test(migrations = false)]
async fn records_purged_is_not_subscribed(pool: PgPoolOptions, connect: PgConnectOptions) {
    use kn_nats::streams::{KELTA_RECORDS, subject_matches};
    let filters = super::SUBSCRIPTION.filter_subjects;
    assert_eq!(filters, ["kelta.record.changed.>", "kelta.record.erased.>"]);
    let tenant = Uuid::now_v7();
    let purged = format!("kelta.record.purged.{tenant}.cases");
    assert!(
        !filters
            .iter()
            .any(|filter| subject_matches(filter, &purged))
    );
    for subject in [
        format!("kelta.record.changed.{tenant}.cases"),
        format!("kelta.record.erased.{tenant}.cases"),
    ] {
        assert!(
            filters
                .iter()
                .any(|filter| subject_matches(filter, &subject))
        );
    }
    for filter in filters {
        assert!(KELTA_RECORDS.subjects.contains(filter), "{filter}");
    }

    let s = Stack::new(pool, connect).await;
    let r1 = Uuid::now_v7().to_string();
    let row = s.stored("cases", &r1, PDF).await;
    let handler = RecordDeletes::new(s.files.clone());
    let before = counts(&s).await;
    let message = records_message("purged", s.tenant.as_uuid(), "cases", &[&r1]);
    assert!(handler.handle_one(&message).await.unwrap().is_empty());
    assert_eq!(counts(&s).await, before);
    assert_eq!(s.status(row.id).await.as_deref(), Some("STORED"));
}
