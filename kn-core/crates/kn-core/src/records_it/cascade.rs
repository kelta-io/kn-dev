//! Kn-dev spec p9/03 R32: a delete's cascade below the root.

use super::*;

/// `gadgets`, the `parts` that look them up, and the tree; a gadget at A referenced by a part at
/// A and a part at the root (R28 allows both: each part's node reads A).
async fn referenced(h: &Harness) -> (super::tree::Tree, String, String, String) {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.define(
        "parts",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "gadget", "type": "LOOKUP", "reference": {"collection": "gadgets"}},
        ]),
        true,
    )
    .await;
    let t = h.tree().await;
    let gadget = h.at("gadgets", t.a, json!({"name": "g"})).await;
    let link = [("gadget", "gadgets", Some(gadget.as_str()))];
    let at_a = h.at_linked("parts", t.a, json!({"name": "pa"}), &link).await;
    let at_root = h.at_linked("parts", t.root, json!({"name": "pr"}), &link).await;
    (t, gadget, at_a, at_root)
}

/// The `gadget` a part names, read by the root.
async fn gadget_of(h: &Harness, part: &str) -> Value {
    let (status, body) = h.call(Method::GET, &format!("parts/{part}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    related(&body["data"], "gadget").clone()
}

/// R32: a node's delete cascades through what it reads: its master-detail children go, and the
/// lookups in its reach are cleared through the pipeline; the cascade never refuses for a row
/// it cannot see.
#[sqlx::test(migrations = false)]
async fn cascade_stays_in_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (t, gadget, at_a, _) = referenced(&h).await;
    h.define(
        "bolts",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "gadget", "type": "MASTER_DETAIL", "reference": {"collection": "gadgets"}},
        ]),
        true,
    )
    .await;
    let doc = linked(json!({"name": "bolt"}), &[("gadget", "gadgets", Some(gadget.as_str()))]);
    let bolt = h.create_document("bolts", doc).await["id"].as_str().unwrap().to_owned();
    h.bind(Some(t.a));
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{gadget}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    h.bind(None);
    let (status, _) = h.call(Method::GET, &format!("bolts/{bolt}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(gadget_of(&h, &at_a).await, Value::Null);
    h.stop().await;
}

/// R32: the database's `ON DELETE SET NULL` clears a lookup out of the deleter's reach.
#[sqlx::test(migrations = false)]
async fn lookup_set_null_crosses_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (t, gadget, _, at_root) = referenced(&h).await;
    h.bind(Some(t.a));
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{gadget}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    h.bind(None);
    assert_eq!(gadget_of(&h, &at_root).await, Value::Null);
    h.stop().await;
}
