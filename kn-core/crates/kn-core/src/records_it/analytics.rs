//! Kn-dev spec p10/17 R16, R17: the tombstone of a hard delete, and the write-time `updatedAt`.

use super::*;

async fn tombstones(h: &Harness, collection: &str) -> Vec<(String, Option<String>)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT record_id::text, node_id::text FROM record_tombstone WHERE collection = $1 ORDER BY deleted_at",
    )
    .bind(collection)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// R16: a delete of a user collection's record writes one tombstone naming the collection, the
/// record and its node, and no value; a failed delete (404) writes none.
#[sqlx::test(migrations = false)]
async fn tombstone_is_written_in_the_delete_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let t = h.tree().await;
    let gadget = h.at("gadgets", t.a, json!({"name": "g"})).await;
    assert!(tombstones(&h, "gadgets").await.is_empty());
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{gadget}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let found = tombstones(&h, "gadgets").await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, gadget);
    assert_eq!(found[0].1.as_deref(), Some(t.a.to_string().as_str()));
    let (status, _) = h.call(Method::DELETE, &format!("gadgets/{gadget}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(tombstones(&h, "gadgets").await.len(), 1);
    h.stop().await;
}

/// R17: `updatedAt` is stamped when the write runs, not when the session began, so it never
/// precedes the instant the request started and moves on every update.
#[sqlx::test(migrations = false)]
async fn updated_at_is_taken_at_the_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let before = jiff::Timestamp::now();
    let gadget = h.create("gadgets", json!({"name": "g"})).await;
    let stamp: jiff::Timestamp = gadget["attributes"]["updatedAt"].as_str().unwrap().parse().unwrap();
    assert!(
        stamp
            >= before
                .round(
                    jiff::TimestampRound::new()
                        .smallest(jiff::Unit::Microsecond)
                        .mode(jiff::RoundMode::Trunc)
                )
                .unwrap()
    );
    assert!(stamp <= jiff::Timestamp::now());
    h.stop().await;
}
