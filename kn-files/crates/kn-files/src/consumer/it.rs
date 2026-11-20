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
