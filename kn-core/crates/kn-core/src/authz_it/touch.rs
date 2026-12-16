//! Kn-dev spec p10/19 R10, R11, R14: a record write under a profile marked `touchMode` is a touch
//! event in the write's own transaction, naming ids and field names and never a value; an unmarked
//! profile writes none.

use std::time::Duration;

use super::*;

async fn widgets(h: &Harness) {
    let fields = json!([{"name": "title", "type": "STRING"}, {"name": "secret", "type": "STRING"}]);
    let path = definitions_path(&h.b, None);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("widgets", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn mark(h: &Harness, mode: &str) {
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE profile SET touch_mode = $3 WHERE tenant_id = $1 AND id IN \
         (SELECT profile_id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND status = 'ACTIVE')",
    )
    .bind(h.b.uuid())
    .bind(h.b.admin)
    .bind(mode)
    .execute(&mut admin)
    .await
    .unwrap();
}

async fn write(h: &Harness, title: &str) -> String {
    let body = json!({"data": {"type": "widgets", "attributes": {"title": title, "secret": "s3cret-value"}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "widgets"),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

async fn touches(h: &Harness, expected: usize) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..100 {
        let mut admin = h.tdb.admin().await;
        last = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = 'touch.record-written' ORDER BY occurred_at, id",
        )
        .bind(h.b.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if last.len() >= expected {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    last
}

/// R10, R11 (a): a marked profile's create is one `touch.record-written` with field names only; an
/// unmarked profile's write is none.
#[sqlx::test(migrations = false)]
async fn a_marked_profile_writes_touch_events_with_names_never_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    write(&h, "before").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(touches(&h, 0).await.is_empty(), "an unmarked profile is no touch");
    mark(&h, "writes").await;
    let id = write(&h, "marked").await;
    let found = touches(&h, 1).await;
    assert_eq!(found.len(), 1, "{found:?}");
    let details = &found[0];
    assert_eq!(details["collection"], "widgets");
    assert_eq!(details["recordId"], id);
    assert_eq!(details["operation"], "create");
    let changed: Vec<&str> = details["changedFields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(changed.contains(&"title") && changed.contains(&"secret"), "{details}");
    assert!(!details.to_string().contains("s3cret-value") && !details.to_string().contains("marked"));
}

/// R14, `a_touch_rolls_back_with_its_write`: a write the pipeline refuses leaves no touch, because the
/// event is enqueued in the write's own transaction.
#[sqlx::test(migrations = false)]
async fn a_touch_rolls_back_with_its_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    mark(&h, "writes").await;
    let body = json!({"data": {"type": "widgets", "attributes": {"title": "x", "nope": 1}}});
    let (status, _) = h
        .call(
            Method::POST,
            &api_path(&h.b, "widgets"),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert!(status.is_client_error());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(touches(&h, 0).await.is_empty());
}
