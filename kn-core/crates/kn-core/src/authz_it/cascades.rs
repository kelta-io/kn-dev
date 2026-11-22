//! Spec p1/08 C22 and p2/25 → Cascades on the core process: an admin's delete of a master takes
//! its details with it when a detail collection is itself a master with a to-many relationship.

use super::*;

/// `mailboxes` ← `threads` (`MASTER_DETAIL`, inverse `threads`) ← `messages` (`MASTER_DETAIL`,
/// inverse `messages`), defined by the admin of `b`.
async fn chain(h: &Harness) {
    let define = |name: &str, fields: Value| {
        let body = definition(name, fields);
        async move {
            let (status, body) = h
                .call(
                    Method::POST,
                    &definitions_path(&h.b, None),
                    &h.b,
                    Some(h.b.admin),
                    Some(body),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
    };
    define("mailboxes", json!([{"name": "title", "type": "STRING"}])).await;
    define(
        "threads",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "mailbox", "type": "MASTER_DETAIL",
             "reference": {"collection": "mailboxes", "inverseName": "threads"}},
        ]),
    )
    .await;
    define(
        "messages",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "thread", "type": "MASTER_DETAIL",
             "reference": {"collection": "threads", "inverseName": "messages"}},
        ]),
    )
    .await;
}

/// Creates a record of `collection` whose `field` points at `parent` of `target`.
async fn child(h: &Harness, collection: &str, field: &str, target: &str, parent: &str) -> String {
    let mut body = create_body(collection, json!({"title": collection}));
    body["data"]["relationships"] = json!({ field: {"data": {"type": target, "id": parent}} });
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, collection),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// C22: deleting a master whose detail has details of its own deletes the whole chain. The
/// cascade's members carry the to-many relationships the bundle served them with, so the
/// authorization decision on each is the bundle's, never `503 authorization snapshot unavailable`.
#[sqlx::test(migrations = false)]
async fn a_master_delete_takes_its_details_details(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    chain(&h).await;
    let (status, body) = h.post(&h.b, h.b.admin, "mailboxes", json!({"title": "inbox"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mailbox = resource_id(&body);
    let thread = child(&h, "threads", "mailbox", "mailboxes", &mailbox).await;
    let message = child(&h, "messages", "thread", "threads", &thread).await;

    let (status, body) = h.delete(&h.b, h.b.admin, "mailboxes", &mailbox).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for (collection, id) in [("threads", &thread), ("messages", &message)] {
        let (status, body) = h
            .get(&api_path(&h.b, &format!("{collection}/{id}")), &h.b, h.b.admin)
            .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{collection} went with the mailbox: {body}"
        );
    }
}
