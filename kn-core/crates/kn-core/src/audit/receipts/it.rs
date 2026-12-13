//! Receipt lookup tests (spec p2/11 → Durable transfer).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use kn_audit::receipts::{LookupItem, LookupRequest, LookupResponse, MAX_ITEMS, ReceiptState};
use kn_nats::work::WorkHandler;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::audit::it::{Fixture, T, pat_created};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The digest of a pending record.
async fn digest(f: &Fixture, t: &T, id: Uuid) -> String {
    let mut tx =
        f.db.begin_tenant(&t.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let digest: Vec<u8> = sqlx::query_scalar("SELECT digest FROM audit_pending WHERE event_id = $1")
        .bind(id)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    hex(&digest)
}

async fn ask(f: &Fixture, request: &LookupRequest) -> (StatusCode, Option<LookupResponse>) {
    let body = Bytes::from(serde_json::to_vec(request).unwrap());
    let response = super::lookup(State(f.state.clone()), Fixture::internal(), body).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).ok())
}

async fn stored(f: &Fixture) -> (Uuid, String) {
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    let message = f.messages(&f.a).await.remove(0);
    let id = message.message_id.unwrap();
    let digest = digest(f, &f.a, id).await;
    f.writer.handle(&message).await.unwrap();
    (id, digest)
}

#[sqlx::test(migrations = false)]
async fn stored_only_for_a_matching_digest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (id, digest) = stored(&f).await;
    let request = |source: &str, digest: String, event_id: Uuid| LookupRequest {
        tenant_id: f.a.uuid(),
        source: source.to_owned(),
        items: vec![LookupItem { event_id, digest }],
    };
    let state = |answer: (StatusCode, Option<LookupResponse>)| answer.1.unwrap().items[0].state;
    assert_eq!(
        state(ask(&f, &request("kn-core", digest.clone(), id)).await),
        ReceiptState::Stored
    );
    assert_eq!(
        state(ask(&f, &request("kn-core", "0".repeat(64), id)).await),
        ReceiptState::Missing
    );
    assert_eq!(
        state(ask(&f, &request("kn-identity", digest.clone(), id)).await),
        ReceiptState::Missing
    );
    assert_eq!(
        state(ask(&f, &request("kn-core", digest, Uuid::now_v7())).await),
        ReceiptState::Missing
    );
}

#[sqlx::test(migrations = false)]
async fn lookup_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.enqueue(&f.a, pat_created(f.a.admin)).await;
    let id = f.messages(&f.a).await.remove(0).message_id.unwrap();
    let digest = digest(&f, &f.a, id).await;
    let request = LookupRequest {
        tenant_id: f.a.uuid(),
        source: "kn-core".to_owned(),
        items: vec![LookupItem { event_id: id, digest }],
    };
    let (status, answer) = ask(&f, &request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer.unwrap().items[0].state, ReceiptState::Missing);
    assert_eq!(f.count("SELECT count(*) FROM audit_receipt").await, 0);
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 1);
}

#[sqlx::test(migrations = false)]
async fn batch_limits_are_enforced(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let item = || LookupItem {
        event_id: Uuid::now_v7(),
        digest: "0".repeat(64),
    };
    let request = LookupRequest {
        tenant_id: f.a.uuid(),
        source: "kn-core".to_owned(),
        items: (0..=MAX_ITEMS).map(|_| item()).collect(),
    };
    assert_eq!(ask(&f, &request).await.0, StatusCode::BAD_REQUEST);
    let bad = LookupRequest {
        items: vec![LookupItem {
            event_id: Uuid::now_v7(),
            digest: "NOT-HEX".to_owned(),
        }],
        ..request
    };
    assert_eq!(ask(&f, &bad).await.0, StatusCode::BAD_REQUEST);
    let response = super::lookup(
        State(f.state.clone()),
        axum::http::HeaderMap::new(),
        Bytes::from_static(b"{}"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// An empty lookup still answers both states, so a raised limit reopens a source's lanes.
#[sqlx::test(migrations = false)]
async fn answer_carries_both_storage_states(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let tenant = f.a.uuid();
    let mut admin = f.tdb.admin().await;
    sqlx::query("INSERT INTO audit_storage_usage (tenant_id, stored_bytes, stored_rows) VALUES ($1, $2, 1)")
        .bind(tenant)
        .bind(1_i64 << 40)
        .execute(&mut admin)
        .await
        .unwrap();
    let request = LookupRequest {
        tenant_id: tenant,
        source: "kn-identity".to_owned(),
        items: Vec::new(),
    };
    let (status, answer) = ask(&f, &request).await;
    assert_eq!(status, StatusCode::OK);
    let storage = answer.unwrap().storage;
    assert!(storage.at_watermark && storage.past_containment_margin);
    let other = LookupRequest {
        tenant_id: f.b.uuid(),
        ..request
    };
    let storage = ask(&f, &other).await.1.unwrap().storage;
    assert!(!storage.at_watermark && !storage.past_containment_margin);
}
