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

async fn reads(h: &Harness, expected: usize) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..100 {
        let mut admin = h.tdb.admin().await;
        last = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = 'touch.record-read' ORDER BY occurred_at, id",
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

async fn get(h: &Harness, id: &str) -> StatusCode {
    let path = format!("{}/{id}", api_path(&h.b, "widgets"));
    h.call(Method::GET, &path, &h.b, Some(h.b.admin), None).await.0
}

/// R12: a record get under `reads-and-writes` writes one `touch.record-read` per window, the reads
/// after it only count; a list, a 404 and an unmarked profile write none; the first read after the
/// deadline closes the old window with its `repeats` and opens the next.
#[sqlx::test(migrations = false)]
async fn a_record_get_coalesces_to_one_touch_per_window(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    let id = write(&h, "one").await;
    // An unmarked profile and a `writes` profile read without a touch.
    assert_eq!(get(&h, &id).await, StatusCode::OK);
    mark(&h, "writes").await;
    assert_eq!(get(&h, &id).await, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(reads(&h, 0).await.is_empty());

    mark(&h, "reads-and-writes").await;
    for _ in 0..3 {
        assert_eq!(get(&h, &id).await, StatusCode::OK);
    }
    // A list and a get of a record that does not exist are no touch.
    let (status, _) = h
        .call(Method::GET, &api_path(&h.b, "widgets"), &h.b, Some(h.b.admin), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(get(&h, &Uuid::now_v7().to_string()).await, StatusCode::NOT_FOUND);
    let found = reads(&h, 1).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["collection"], "widgets");
    assert_eq!(found[0]["recordId"], id);
    assert_eq!(found[0]["coalescing"]["phase"], "first");

    // The window elapses: the next read closes it (`repeats` 2) and opens a new one.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE audit_touch_window SET window_ends_at = now() - interval '1 second' WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(get(&h, &id).await, StatusCode::OK);
    let found = reads(&h, 3).await;
    assert_eq!(found.len(), 3, "{found:?}");
    let closed: Vec<&Value> = found.iter().filter(|d| d["coalescing"]["phase"] == "closed").collect();
    assert_eq!(closed.len(), 1, "{found:?}");
    assert_eq!(closed[0]["repeats"], 2);
    assert!(closed[0]["coalescing"]["firstEventId"].is_string());
}

/// R20: a record's trail (`audit-events` filtered to `targetType` `record`, the record's collection
/// and id) is served when the caller can read the record, and is `404` for a record the caller
/// cannot read (here one that does not exist), as for one in a collection it cannot read.
#[sqlx::test(migrations = false)]
async fn a_records_trail_needs_read_of_the_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    widgets(&h).await;
    mark(&h, "writes").await;
    let id = write(&h, "traced").await;
    let _ = touches(&h, 1).await;
    let trail = |id: &str, name: &str| {
        format!(
            "{}?filter[targetType]=record&filter[targetId]={id}&filter[targetName]={name}",
            api_path(&h.b, "audit-events")
        )
    };
    let (status, body) = h
        .call(Method::GET, &trail(&id, "widgets"), &h.b, Some(h.b.admin), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["data"].as_array().is_some_and(|rows| !rows.is_empty()),
        "the record's touch is in its trail: {body}"
    );
    let (status, _) = h
        .call(
            Method::GET,
            &trail(&Uuid::now_v7().to_string(), "widgets"),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            Method::GET,
            &trail(&id, "no-such-collection"),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
