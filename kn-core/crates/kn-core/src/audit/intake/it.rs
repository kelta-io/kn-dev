//! Edge report tests (spec p2/11 → Edge reports, C6, M2, D2).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use kn_audit::{CapacitySettings, Lane, Levels};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::audit::it::Fixture;

fn denial(tenant: Uuid, user: Uuid) -> Value {
    json!({
        "eventId": Uuid::now_v7(),
        "eventType": "access.denied",
        "tenantId": tenant,
        "correlationId": null,
        "occurredAt": "2026-11-02T12:00:00.123456Z",
        "payload": {
            "actor": { "type": "user", "kind": "person", "userId": user, "tenantId": null, "login": null },
            "user": user,
            "target": { "type": "route", "id": "core.api", "name": null },
            "client": { "ip": "203.0.113.7", "userAgent": "curl/8.9.1" },
            "details": {
                "method": "GET",
                "permission": "API_ACCESS",
                "authMethod": "jwt",
                "coalescing": {
                    "windowId": Uuid::now_v7(),
                    "phase": "first",
                    "windowEndsAt": "2026-11-02T12:05:00.000000Z"
                }
            }
        }
    })
}

async fn report(f: &Fixture, events: Vec<Value>) -> StatusCode {
    let body = Bytes::from(serde_json::to_vec(&json!({ "events": events })).unwrap());
    super::report(State(f.state.clone()), Fixture::internal(), body)
        .await
        .status()
}

async fn stored(f: &Fixture) -> i64 {
    f.count("SELECT count(*) FROM audit_pending WHERE producer = 'kn-edge'")
        .await
}

fn close_intake(f: &Fixture, tenant: Uuid) {
    let seeded = CapacitySettings::default();
    f.queue.capacity().record_levels(
        tenant,
        Levels {
            intake: seeded.intake_bytes,
            ..Levels::default()
        },
        seeded,
    );
}

#[sqlx::test(migrations = false)]
async fn closed_intake_lane_drops_counts_and_answers_204(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    close_intake(&f, f.a.uuid());
    assert_eq!(
        report(&f, vec![denial(f.a.uuid(), f.a.admin)]).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(stored(&f).await, 0);
    assert_eq!(f.count("SELECT count(*) FROM audit_intake_key").await, 0);
}

#[sqlx::test(migrations = false)]
async fn summary_without_an_accepted_first_is_labelled_incomplete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut item = denial(f.a.uuid(), f.a.admin);
    item["payload"]["details"]["coalescing"]["phase"] = json!("closed");
    item["payload"]["details"]["coalescing"]["firstEventId"] = json!(Uuid::now_v7());
    assert_eq!(report(&f, vec![item]).await, StatusCode::NO_CONTENT);
    let message = f.messages(&f.a).await.remove(0);
    let body: Value = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(body["payload"]["details"]["coalescing"]["incomplete"], json!(true));
}

/// `access.denied` is `intake`, whatever its actor: the member limit never meets it.
#[sqlx::test(migrations = false)]
async fn a_member_over_the_limit_keeps_denials_recorded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let limit = CapacitySettings {
        member_per_minute: 1,
        ..CapacitySettings::default()
    };
    f.queue.capacity().record_levels(f.a.uuid(), Levels::default(), limit);
    let items = (0..4).map(|_| denial(f.a.uuid(), f.a.admin)).collect();
    assert_eq!(report(&f, items).await, StatusCode::NO_CONTENT);
    assert_eq!(stored(&f).await, 4);
}

/// A bad item is skipped alone: the rest of its group commits.
#[sqlx::test(migrations = false)]
async fn a_dropped_item_keeps_the_rest_of_its_group(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut bad = denial(f.a.uuid(), f.a.admin);
    bad["payload"]["target"]["type"] = json!("user");
    let good = denial(f.a.uuid(), f.a.admin);
    assert_eq!(report(&f, vec![bad, good]).await, StatusCode::NO_CONTENT);
    assert_eq!(stored(&f).await, 1);
}

#[sqlx::test(migrations = false)]
async fn intake_never_charges_ordinary(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    report(&f, vec![denial(f.a.uuid(), f.a.admin)]).await;
    assert_eq!(
        f.count("SELECT count(*) FROM audit_pending WHERE lane = 'intake'")
            .await,
        1
    );
    assert_eq!(
        f.count("SELECT count(*) FROM audit_pending WHERE lane = 'ordinary'")
            .await,
        0
    );
    assert!(f.queue.capacity().is_open(f.a.uuid(), Lane::Ordinary));
}

/// D2: an entry that does not list `kn-edge` is refused, whatever the item claims.
#[sqlx::test(migrations = false)]
async fn refuses_type_without_edge_producer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut item = denial(f.a.uuid(), f.a.admin);
    item["eventType"] = json!("pat.created");
    assert_eq!(report(&f, vec![item]).await, StatusCode::NO_CONTENT);
    assert_eq!(f.count("SELECT count(*) FROM audit_pending").await, 0);
}

#[sqlx::test(migrations = false)]
async fn skips_unknown_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let unknown = denial(Uuid::now_v7(), f.a.admin);
    let known = denial(f.a.uuid(), f.a.admin);
    assert_eq!(report(&f, vec![unknown, known]).await, StatusCode::NO_CONTENT);
    assert_eq!(stored(&f).await, 1);
}

/// The key makes a retry idempotent; a changed body under a known id is refused.
#[sqlx::test(migrations = false)]
async fn retried_batch_stores_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let item = denial(f.a.uuid(), f.a.admin);
    report(&f, vec![item.clone()]).await;
    report(&f, vec![item.clone()]).await;
    assert_eq!(stored(&f).await, 1);
    let mut conflict = item;
    conflict["payload"]["client"]["ip"] = json!("203.0.113.8");
    report(&f, vec![conflict]).await;
    assert_eq!(stored(&f).await, 1);
    assert_eq!(f.count("SELECT count(*) FROM audit_intake_key").await, 1);
}

#[sqlx::test(migrations = false)]
async fn refuses_an_item_the_edge_cannot_observe(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut other_user = denial(f.a.uuid(), f.a.admin);
    other_user["payload"]["user"] = json!(Uuid::now_v7());
    let mut anonymous = denial(f.a.uuid(), f.a.admin);
    anonymous["payload"]["actor"] = json!({ "type": "anonymous", "userId": null, "tenantId": null, "login": null });
    let mut not_route = denial(f.a.uuid(), f.a.admin);
    not_route["payload"]["target"]["type"] = json!("user");
    assert_eq!(
        report(&f, vec![other_user, anonymous, not_route]).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(stored(&f).await, 0);
}

/// A malformed body is `400`, more than the limit too, and a wrong token `401`.
#[sqlx::test(migrations = false)]
async fn a_malformed_report_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let too_many = (0..=super::MAX_ITEMS).map(|_| denial(f.a.uuid(), f.a.admin)).collect();
    assert_eq!(report(&f, too_many).await, StatusCode::BAD_REQUEST);
    assert_eq!(report(&f, Vec::new()).await, StatusCode::BAD_REQUEST);
    let response = super::report(
        State(f.state.clone()),
        axum::http::HeaderMap::new(),
        Bytes::from_static(b"{}"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}
